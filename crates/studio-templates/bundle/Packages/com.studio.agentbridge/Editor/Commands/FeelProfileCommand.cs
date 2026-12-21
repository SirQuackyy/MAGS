using System;
using System.IO;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>feel_profile_apply {path, values}</c> (0.8.0): create or update a <c>Game.Starter.CharacterFeel</c>
    /// (core starter kit) from the studio's Feel tuner. <c>values</c> maps the asset's float fields
    /// (jumpHeight, timeToApex, …) to numbers; unknown names are reported, not written. Undoable.
    /// </summary>
    internal static class FeelProfileCommand
    {
        const string FeelType = "Game.Starter.CharacterFeel";

        [CliCommand("feel_profile_apply",
            Description = "Create or update a CharacterFeel asset (core starter kit) from designer values: jump height, time to apex/fall, acceleration, coyote/buffer, dash.")]
        public static object Run(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("feel_profile_apply runs in Edit Mode only — tweak live values with tweak_set while playing");
            string path = CliArgs.RequireStr(args, "path").Replace('\\', '/');
            if (!path.StartsWith("Assets/", StringComparison.Ordinal) || !path.EndsWith(".asset", StringComparison.OrdinalIgnoreCase) || path.Contains(".."))
                throw new CliException("path must be Assets/….asset");
            JObject values = args["values"] as JObject ?? throw new CliException("values (object) is required");

            Type t = TypeCache.GetTypesDerivedFrom<ScriptableObject>().FirstOrDefault(x => x.FullName == FeelType);
            if (t == null) throw new CliException($"{FeelType} not found — install the core starter kit (unity_starter_kit_install kit=core), then unity_compile");

            string dir = Path.GetDirectoryName(path)?.Replace('\\', '/');
            if (!string.IsNullOrEmpty(dir) && !AssetDatabase.IsValidFolder(dir))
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

            ScriptableObject asset = AssetDatabase.LoadAssetAtPath(path, t) as ScriptableObject;
            bool created = asset == null;
            if (created)
            {
                if (AssetDatabase.LoadMainAssetAtPath(path) != null) throw new CliException($"{path} exists but is not a CharacterFeel");
                asset = ScriptableObject.CreateInstance(t);
                AssetDatabase.CreateAsset(asset, path);
            }
            var so = new SerializedObject(asset);
            var applied = new JObject();
            var unknown = new JArray();
            foreach (JProperty p in values.Properties())
            {
                SerializedProperty sp = so.FindProperty(p.Name);
                if (sp == null || sp.propertyType != SerializedPropertyType.Float || (p.Value.Type != JTokenType.Float && p.Value.Type != JTokenType.Integer))
                {
                    unknown.Add(p.Name);
                    continue;
                }
                double v = p.Value.Value<double>();
                if (double.IsNaN(v) || double.IsInfinity(v))
                {
                    unknown.Add(p.Name);
                    continue;
                }
                sp.floatValue = (float)v;
                applied[p.Name] = sp.floatValue;
            }
            so.ApplyModifiedProperties();
            EditorUtility.SetDirty(asset);
            AssetDatabase.SaveAssetIfDirty(asset);
            return new JObject
            {
                ["path"] = path,
                ["created"] = created,
                ["applied"] = applied,
                ["unknown"] = unknown,
                ["written"] = new JArray(path),
                ["next"] = "Assign it to PlatformerController2D / ThirdPersonController (Feel field). Tune live in Play Mode with the Tweak panel.",
            };
        }
    }
}
