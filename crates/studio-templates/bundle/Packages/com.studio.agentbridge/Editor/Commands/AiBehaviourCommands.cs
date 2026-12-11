using System;
using System.IO;
using System.Linq;
using System.Reflection;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Enemy AI (0.8.0) for the <c>ai-behaviour</c> starter kit. The kit lives in the project, so its
    /// types are looked up by name:
    /// <list type="bullet">
    /// <item><c>ai_tree_build {tree, path}</c> — writes a <c>Game.Starter.AI.BehaviourTreeAsset</c>
    /// from the studio-compiled tree JSON (<c>JsonUtility.FromJsonOverwrite</c>; field names match the asset).</item>
    /// <item><c>ai_debug {action: list|watch|stop, agent, since}</c> — the live debugger: running enemies,
    /// and for a watched one the snapshots (running path, node results, blackboard) recorded by
    /// <c>Game.Starter.AI.BTDebug</c> after <c>since</c>. Allowed while playing.</item>
    /// </list>
    /// </summary>
    internal static class AiBehaviourCommands
    {
        const string AssetType = "Game.Starter.AI.BehaviourTreeAsset";
        const string DebugType = "Game.Starter.AI.BTDebug";
        const string KitHint = "the ai-behaviour starter kit is not installed or not compiled — run unity_starter_kit_install kit=ai-behaviour, then unity_compile";

        [CliCommand("ai_tree_build",
            Description = "Create or update a BehaviourTreeAsset (ai-behaviour starter kit) from a studio-compiled behaviour tree.")]
        public static object Build(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("ai_tree_build runs in Edit Mode only");
            JObject tree = args["tree"] as JObject ?? throw new CliException("tree (object) is required — the studio compiles Design/ai/<enemy>.toml into it");
            string path = CliArgs.RequireStr(args, "path").Replace('\\', '/');
            if (!path.StartsWith("Assets/", StringComparison.Ordinal) || !path.EndsWith(".asset", StringComparison.OrdinalIgnoreCase) || path.Contains(".."))
                throw new CliException("path must be Assets/….asset");
            if (!(tree["nodes"] is JArray nodes) || nodes.Count == 0) throw new CliException("tree.nodes is empty");
            if (nodes.Count > 500) throw new CliException("tree has more than 500 nodes");

            Type t = TypeCache.GetTypesDerivedFrom<ScriptableObject>().FirstOrDefault(x => x.FullName == AssetType);
            if (t == null) throw new CliException($"{AssetType} not found: {KitHint}");

            string dir = Path.GetDirectoryName(path)?.Replace('\\', '/');
            if (!string.IsNullOrEmpty(dir) && !AssetDatabase.IsValidFolder(dir)) CreateFolders(dir);

            ScriptableObject asset = AssetDatabase.LoadAssetAtPath(path, t) as ScriptableObject;
            bool created = asset == null;
            if (created)
            {
                if (AssetDatabase.LoadMainAssetAtPath(path) != null) throw new CliException($"{path} exists but is not a BehaviourTreeAsset");
                asset = ScriptableObject.CreateInstance(t);
            }
            else
            {
                Undo.RecordObject(asset, "Build behaviour tree");
            }
            JsonUtility.FromJsonOverwrite(tree.ToString(Formatting.None), asset);
            if (created) AssetDatabase.CreateAsset(asset, path);
            EditorUtility.SetDirty(asset);
            AssetDatabase.SaveAssets();
            return new JObject
            {
                ["path"] = path,
                ["created"] = created,
                ["nodes"] = nodes.Count,
                ["tree"] = tree.Value<string>("treeName") ?? "",
                ["written"] = new JArray(path),
                ["next"] = "Add an EnemyBrain to the enemy (Game/AI/Enemy Brain), assign this asset and its patrol waypoints; a NavMeshAgent is used when the scene has a baked NavMesh.",
            };
        }

        [CliCommand("ai_debug", AllowWhilePlaying = true,
            Description = "Live behaviour-tree debugger: list running enemies, watch one (snapshots of running path, node results and blackboard since a cursor) or stop watching.")]
        public static object DebugTree(JObject args)
        {
            string action = CliArgs.Str(args, "action", "list");
            Type t = FindType(DebugType);
            if (t == null)
            {
                if (action == "list") return new JObject { ["playing"] = EditorApplication.isPlaying, ["agents"] = new JArray(), ["note"] = KitHint };
                throw new CliException($"{DebugType} not found: {KitHint}");
            }
            switch (action)
            {
                case "list":
                    return JObject.Parse(Invoke(t, "ListJson"));
                case "watch":
                {
                    string agent = CliArgs.RequireStr(args, "agent");
                    long since = args["since"] != null ? CliArgs.Long(args["since"], 0) : 0;
                    if (!EditorApplication.isPlaying) return new JObject { ["agent"] = agent, ["playing"] = false, ["cursor"] = since, ["snapshots"] = new JArray() };
                    return JObject.Parse(Invoke(t, "WatchJson", agent, since));
                }
                case "stop":
                {
                    string agent = CliArgs.RequireStr(args, "agent");
                    Invoke(t, "Stop", agent);
                    return new JObject { ["agent"] = agent, ["stopped"] = true };
                }
                default:
                    throw new CliException($"unknown action '{action}' (list, watch or stop)");
            }
        }

        static string Invoke(Type t, string method, params object[] a)
        {
            MethodInfo m = t.GetMethod(method, BindingFlags.Public | BindingFlags.Static);
            if (m == null) throw new CliException($"{t.FullName}.{method} not found — update the ai-behaviour starter kit");
            return m.Invoke(null, a) as string ?? "{}";
        }

        static Type FindType(string fullName)
        {
            foreach (Assembly asm in AppDomain.CurrentDomain.GetAssemblies())
            {
                Type t = asm.GetType(fullName, false);
                if (t != null) return t;
            }
            return null;
        }

        static void CreateFolders(string dir)
        {
            string[] parts = dir.Split('/');
            string cur = parts[0];
            for (int i = 1; i < parts.Length; i++)
            {
                string next = cur + "/" + parts[i];
                if (!AssetDatabase.IsValidFolder(next)) AssetDatabase.CreateFolder(cur, parts[i]);
                cur = next;
            }
        }
    }
}
