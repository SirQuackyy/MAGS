using System;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    internal static class CoreCommands
    {
        [CliCommand("ping", AllowWhilePlaying = true, Description = "Liveness check; lists available commands.")]
        public static object Ping(JObject args)
        {
            var commands = new JArray();
            foreach (string name in CommandRegistry.All.Keys.OrderBy(k => k, StringComparer.Ordinal)) commands.Add(name);
            return new JObject
            {
                ["bridgeVersion"] = Bridge.BridgeVersion,
                ["pid"] = Bridge.EditorPid,
                ["epoch"] = Bridge.Epoch,
                ["unityVersion"] = Application.unityVersion,
                ["projectPath"] = ProjectPaths.RootForward,
                ["projectName"] = Bridge.ProjectName,
                ["productName"] = PlayerSettings.productName,
                ["isPlaying"] = EditorApplication.isPlaying,
                ["commands"] = commands,
            };
        }
    }

    internal static class SceneGraphCommand
    {
        sealed class Options
        {
            public int MaxDepth;
            public bool Components;
            public bool Fields;
            public int MaxNodes;
            public int Nodes;
        }

        [CliCommand("scene_graph", AllowWhilePlaying = true,
            Description = "Hierarchy of a scene, a prefab, or all loaded scenes, with components and (optionally) serialized fields.")]
        public static object Run(JObject args)
        {
            string scenePath = CliArgs.Str(args, "scenePath");
            string prefabPath = CliArgs.Str(args, "prefabPath");
            var opt = new Options
            {
                MaxDepth = Math.Max(0, CliArgs.Int(args, "maxDepth", 8)),
                Components = CliArgs.Bool(args, "includeComponents", true),
                Fields = CliArgs.Bool(args, "includeFields", false),
                MaxNodes = Math.Max(1, CliArgs.Int(args, "maxNodes", 5000)),
            };

            if (!string.IsNullOrEmpty(prefabPath))
            {
                prefabPath = ProjectPaths.NormalizeAssetPath(prefabPath);
                if (AssetDatabase.LoadAssetAtPath<GameObject>(prefabPath) == null)
                    throw new CliException("prefab not found: " + prefabPath);
                GameObject root = PrefabUtility.LoadPrefabContents(prefabPath);
                try
                {
                    return new JObject
                    {
                        ["source"] = "prefab:" + prefabPath,
                        ["roots"] = new JArray { BuildNode(root, root.name, 0, opt) },
                        ["truncated"] = opt.Nodes >= opt.MaxNodes,
                    };
                }
                finally
                {
                    PrefabUtility.UnloadPrefabContents(root);
                }
            }

            if (!string.IsNullOrEmpty(scenePath))
            {
                scenePath = ProjectPaths.NormalizeAssetPath(scenePath);
                using (SceneHandle handle = SceneHandle.Open(scenePath))
                {
                    var roots = new JArray();
                    foreach (GameObject go in handle.Scene.GetRootGameObjects()) roots.Add(BuildNode(go, go.name, 0, opt));
                    return new JObject
                    {
                        ["source"] = "scene:" + scenePath,
                        ["roots"] = roots,
                        ["truncated"] = opt.Nodes >= opt.MaxNodes,
                    };
                }
            }

            var scenes = new JArray();
            var allRoots = new JArray();
            Scene active = SceneManager.GetActiveScene();
            for (int i = 0; i < SceneManager.sceneCount; i++)
            {
                Scene s = SceneManager.GetSceneAt(i);
                if (!s.isLoaded) continue;
                scenes.Add(new JObject
                {
                    ["name"] = s.name,
                    ["path"] = s.path,
                    ["isDirty"] = s.isDirty,
                    ["isActive"] = s == active,
                });
                foreach (GameObject go in s.GetRootGameObjects())
                {
                    JObject node = BuildNode(go, go.name, 0, opt);
                    node["scene"] = s.path;
                    allRoots.Add(node);
                }
            }
            return new JObject
            {
                ["source"] = "loadedScenes",
                ["scenes"] = scenes,
                ["roots"] = allRoots,
                ["truncated"] = opt.Nodes >= opt.MaxNodes,
            };
        }

        static JObject BuildNode(GameObject go, string path, int depth, Options opt)
        {
            opt.Nodes++;
            var node = new JObject
            {
                ["name"] = go.name,
                ["path"] = path,
                ["active"] = go.activeSelf,
                ["tag"] = SafeTag(go),
                ["layer"] = LayerMask.LayerToName(go.layer),
                ["layerIndex"] = go.layer,
            };
            if (PrefabUtility.IsAnyPrefabInstanceRoot(go))
                node["prefabSource"] = PrefabUtility.GetPrefabAssetPathOfNearestInstanceRoot(go);

            if (opt.Components)
            {
                var comps = new JArray();
                foreach (Component c in go.GetComponents<Component>()) comps.Add(DescribeComponent(c, opt.Fields));
                node["components"] = comps;
            }

            var children = new JArray();
            Transform t = go.transform;
            if (t.childCount > 0 && (depth >= opt.MaxDepth || opt.Nodes >= opt.MaxNodes))
            {
                node["childCount"] = t.childCount;
                node["truncated"] = true;
            }
            else
            {
                for (int i = 0; i < t.childCount; i++)
                {
                    if (opt.Nodes >= opt.MaxNodes)
                    {
                        node["truncated"] = true;
                        break;
                    }
                    GameObject child = t.GetChild(i).gameObject;
                    children.Add(BuildNode(child, path + "/" + child.name, depth + 1, opt));
                }
            }
            node["children"] = children;
            return node;
        }

        static JObject DescribeComponent(Component c, bool includeFields)
        {
            if (c == null) return new JObject { ["type"] = "<Missing Script>", ["missing"] = true };
            Type type = c.GetType();
            var j = new JObject { ["type"] = type.Name, ["fullType"] = type.FullName };
            if (c is Behaviour b) j["enabled"] = b.enabled;
            if (includeFields)
            {
                try
                {
                    using (var so = new SerializedObject(c)) j["fields"] = SerializedValueUtil.ReadAll(so);
                }
                catch (Exception e)
                {
                    j["fields"] = "<unreadable: " + e.Message + ">";
                }
            }
            return j;
        }

        static string SafeTag(GameObject go)
        {
            try
            {
                return go.tag;
            }
            catch (Exception)
            {
                return "Untagged";
            }
        }
    }
}
