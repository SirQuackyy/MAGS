// Optional extension to the live, desktop-only build_scene_order command.
// BuildPlayerCommand.Preflight verifies the session on Unity's main thread.
// Do not switch targets, load scenes, edit profile assets or start a build.
using System;
using System.Collections.Generic;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    internal static class BuildSceneInclusion
    {
        static bool Local(string path)
        {
            return path != null && path.Length <= 1024 && !path.Contains("..") &&
                !path.Contains("\\") && !path.Contains(":") && !path.Contains("//") &&
                !path.Contains("/./") && !path.Any(char.IsControl) &&
                (path.StartsWith("Assets/", StringComparison.Ordinal) ||
                 path.StartsWith("Packages/", StringComparison.Ordinal)) &&
                path.EndsWith(".unity", StringComparison.Ordinal);
        }

        // Null means enabled-only diagnostics. A rejected edit must not take
        // away the existing scene order, module or host checks.
        internal static JObject Read(EditorBuildSettingsScene[] settings, string target)
        {
#if UNITY_6000_0_OR_NEWER
            if (settings.Length > 256) return null;
            var profile = UnityEditor.Build.Profile.BuildProfile.GetActiveBuildProfile();
            string profilePath = profile == null ? "" : AssetDatabase.GetAssetPath(profile);
            string profileGuid = profile == null || string.IsNullOrEmpty(profilePath)
                ? "" : AssetDatabase.AssetPathToGUID(profilePath);
            string blocked = null;
            if (profile != null && (profile.overrideGlobalScenes || profileGuid.Length != 32))
                blocked = "profile";
            if (BuildPipeline.isBuildingPlayer) blocked = blocked ?? "busy";
            for (int i = 0; i < SceneManager.sceneCount; ++i)
                if (SceneManager.GetSceneAt(i).isDirty) blocked = blocked ?? "dirty";

            var rows = new JArray();
            var seen = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            var paths = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (var entry in settings)
            {
                if (entry == null) return null;
                string path = Local(entry.path) ? entry.path : "";
                bool found = path.Length != 0 && AssetDatabase.LoadAssetAtPath<SceneAsset>(path) != null;
                string guid = found ? AssetDatabase.AssetPathToGUID(path) : "";
                var scene = found ? SceneManager.GetSceneByPath(path) : default;
                bool dirty = scene.IsValid() && scene.isLoaded && scene.isDirty;
                if (!found || !path.StartsWith("Assets/", StringComparison.Ordinal))
                    blocked = blocked ?? "unresolved";
                else if (guid.Length != 32 || !seen.Add(guid) || !paths.Add(path)
                    || !string.Equals(guid, entry.guid.ToString(), StringComparison.OrdinalIgnoreCase)
                    || AssetDatabase.GUIDToAssetPath(guid) != path)
                    blocked = blocked ?? "ambiguous";
                if (dirty) blocked = blocked ?? "dirty";
                rows.Add(new JObject {
                    ["slot"] = rows.Count, ["path"] = path, ["guid"] = guid,
                    ["enabled"] = entry.enabled, ["found"] = found, ["dirty"] = dirty
                });
            }
            string stamp = null;
            if (blocked == null)
            {
                var proof = new JArray { "inclusion-v1", Bridge.Epoch, target, profilePath, profileGuid, rows };
                using (var sha = SHA256.Create())
                    stamp = BitConverter.ToString(sha.ComputeHash(Encoding.UTF8.GetBytes(
                        proof.ToString(Formatting.None)))).Replace("-", "").ToLowerInvariant();
            }
            return new JObject { ["schema"] = 1, ["stamp"] = stamp, ["blocked"] = blocked, ["slots"] = rows };
#else
            return null;
#endif
        }

        internal static object Apply(JObject args)
        {
            if (args.Count != 7 || args["op"]?.Type != JTokenType.String || (string)args["op"] != "setEnabled" ||
                args["slot"]?.Type != JTokenType.Integer || args["enabled"]?.Type != JTokenType.Boolean ||
                args["stamp"]?.Type != JTokenType.String || args["guid"]?.Type != JTokenType.String ||
                args["target"]?.Type != JTokenType.String || args["editorEpoch"]?.Type != JTokenType.String)
                throw new CliException("Review one shared scene before changing inclusion.");
            var before = (JObject)BuildPlayerCommand.Preflight(args);
            string target = (string)args["target"], stamp = (string)args["stamp"];
            var settings = EditorBuildSettings.scenes;
            var current = Read(settings, target);
            int slot = (int)args["slot"];
            bool enabled = (bool)args["enabled"];
            if (string.IsNullOrEmpty(stamp) || stamp != (string)before["sceneInventory"]?["stamp"] ||
                stamp != (string)current?["stamp"] || slot < 0 || slot >= settings.Length ||
                (string)current["slots"][slot]["guid"] != (string)args["guid"])
                throw new CliException("The shared scene list changed or cannot be edited. Check it again.");
            if (settings[slot].enabled == enabled || (!enabled && settings.Count(s => s.enabled) <= 1))
                throw new CliException("Keep at least one enabled scene and review an actual change.");

            // Prepare a new descriptor. No in-place edits to the returned
            // objects, no reordering, no index inferred from a filename.
            settings[slot] = new EditorBuildSettingsScene(settings[slot].path, enabled);
            var expected = Read(settings, target);
            string next = (string)expected?["stamp"];
            if (string.IsNullOrEmpty(next) || next == stamp ||
                (string)expected["slots"][slot]["guid"] != (string)args["guid"] ||
                (bool)expected["slots"][slot]["enabled"] != enabled ||
                stamp != (string)Read(EditorBuildSettings.scenes, target)?["stamp"])
                throw new CliException("The reviewed slot changed. Check the scene list again.");

            EditorBuildSettings.scenes = settings;
            var after = (JObject)BuildPlayerCommand.Preflight(args);
            if (next != (string)after["sceneInventory"]?["stamp"])
                throw new CliException("Scene inclusion unconfirmed. Check the list in Unity before continuing.");
            return after;
        }
    }
}
