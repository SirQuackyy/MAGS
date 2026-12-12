using System;
using System.Reflection;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Surface audio (0.10.0). The <c>surface-audio</c> starter kit's runtime types live in the
    /// project (namespace <c>Game.Starter.SurfaceAudio</c>), so they are looked up by name.
    /// <list type="bullet">
    /// <item><c>surface_audio_build</c>: creates/updates the SurfaceAudioMap asset from the studio's
    /// resolved <c>Design/audio/surfaces.toml</c> (definition JSON + the clip list it indexes).</item>
    /// <item><c>reverb_zones_build</c>: replaces a root object in the open scene with one
    /// AudioReverbZone per room (preset, min/max distance).</item>
    /// </list>
    /// </summary>
    internal static class SurfaceAudioCommands
    {
        const string Ns = "Game.Starter.SurfaceAudio";

        static Type FindKitType(string name)
        {
            foreach (Assembly asm in AppDomain.CurrentDomain.GetAssemblies())
            {
                Type t = asm.GetType(Ns + "." + name, false);
                if (t != null) return t;
            }
            return null;
        }

        [CliCommand("surface_audio_build",
            Description = "Create/update the SurfaceAudioMap asset (surfaces, detection keys, clips per event, settings) from the studio's surface audio map.")]
        public static object Build(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("leave Play Mode first — the surface audio map is built in Edit Mode");
            Type mapType = FindKitType("SurfaceAudioMap");
            if (mapType == null)
                throw new CliException("the surface-audio starter kit is not in this project yet — install it (studio Setup → Starter kits → Surface audio, or unity_starter_kit_install kit=surface-audio), let Unity compile, then build again");
            string asset = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "asset"));
            if (!asset.StartsWith("Assets/", StringComparison.Ordinal) || !asset.EndsWith(".asset", StringComparison.OrdinalIgnoreCase))
                throw new CliException("asset must be an Assets/…/*.asset path");
            if (!(args["definition"] is JObject def)) throw new CliException("missing 'definition'");
            bool force = CliArgs.Bool(args, "force", false);

            var missing = new JArray();
            JArray paths = args["clips"] as JArray ?? new JArray();
            var clips = new AudioClip[paths.Count];
            for (int i = 0; i < paths.Count; i++)
            {
                string p = paths[i]?.Type == JTokenType.String ? ProjectPaths.NormalizeAssetPath((string)paths[i]) : null;
                if (string.IsNullOrEmpty(p)) continue;
                clips[i] = AssetDatabase.LoadAssetAtPath<AudioClip>(p);
                if (clips[i] == null) missing.Add(p);
            }

            var map = AssetDatabase.LoadAssetAtPath(asset, mapType) as ScriptableObject;
            bool created = map == null;
            if (created)
            {
                string folder = asset.Substring(0, asset.LastIndexOf('/'));
                AssetFolders.Ensure(folder);
                map = ScriptableObject.CreateInstance(mapType);
                AssetDatabase.CreateAsset(map, asset);
            }
            else
            {
                SerializedProperty managed = new SerializedObject(map).FindProperty("managedByStudio");
                if (managed != null && !managed.boolValue && !force)
                {
                    return new JObject
                    {
                        ["asset"] = asset,
                        ["skipped"] = true,
                        ["message"] = "“Managed By Studio” is off on this asset — the build left it alone (pass force to overwrite).",
                    };
                }
            }

            MethodInfo apply = mapType.GetMethod("ApplyDefinition", BindingFlags.Public | BindingFlags.Instance);
            if (apply == null) throw new CliException("the surface-audio kit in this project is older than the studio (no ApplyDefinition) — reinstall the starter kit");
            Undo.RecordObject(map, "Build surface audio map");
            try
            {
                apply.Invoke(map, new object[] { def.ToString(Formatting.None), clips });
            }
            catch (TargetInvocationException e)
            {
                throw new CliException("ApplyDefinition failed: " + (e.InnerException != null ? e.InnerException.Message : e.Message));
            }
            EditorUtility.SetDirty(map);
            AssetDatabase.SaveAssets();
            int surfaces = def["surfaces"] is JArray s ? s.Count : 0;
            return new JObject
            {
                ["asset"] = asset,
                ["created"] = created,
                ["surfaces"] = surfaces,
                ["clips"] = paths.Count - missing.Count,
                ["missingClips"] = missing,
                ["next"] = "Assign " + asset + " to Footsteps (player) and ImpactAudio (props); see the kit README for animation events.",
            };
        }

        [CliCommand("reverb_zones_build",
            Description = "Replace a root object in the open scene with AudioReverbZones (one per room: preset, position, min/max distance).")]
        public static object Reverb(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("leave Play Mode first — reverb zones are placed in Edit Mode");
            string rootName = CliArgs.Str(args, "rootName", "ReverbZones");
            if (string.IsNullOrEmpty(rootName) || rootName.Contains("/")) throw new CliException("rootName must be a plain object name");
            if (!(args["zones"] is JArray zones) || zones.Count == 0) throw new CliException("pass zones [{name, position, preset, minDistance, maxDistance}]");
            Scene scene = SceneManager.GetActiveScene();
            if (!scene.IsValid() || !scene.isLoaded) throw new CliException("open a scene first");

            foreach (GameObject r in scene.GetRootGameObjects())
            {
                if (r.name == rootName) Undo.DestroyObjectImmediate(r);
            }
            var root = new GameObject(rootName);
            Undo.RegisterCreatedObjectUndo(root, "Build reverb zones");
            var placed = new JArray();
            var bad = new JArray();
            foreach (JToken t in zones)
            {
                if (!(t is JObject z)) continue;
                string name = CliArgs.Str(z, "name", "Room");
                string presetName = CliArgs.Str(z, "preset", "Generic");
                // the carpeted-hallway member is spelled differently across Unity versions
                bool parsed = Enum.TryParse(presetName, false, out AudioReverbPreset preset)
                    || (presetName.IndexOf("Hallway", StringComparison.Ordinal) > 0 && presetName.StartsWith("Carpet", StringComparison.Ordinal)
                        && (Enum.TryParse("CarpetedHallway", false, out preset) || Enum.TryParse("CarpettedHallway", false, out preset)));
                if (!parsed)
                {
                    bad.Add(name + ": unknown preset " + presetName);
                    continue;
                }
                var go = new GameObject("Reverb_" + name);
                go.transform.SetParent(root.transform, false);
                if (z["position"] is JArray p && p.Count == 3)
                    go.transform.position = new Vector3((float)JUtil.Double(p[0], 0), (float)JUtil.Double(p[1], 0), (float)JUtil.Double(p[2], 0));
                var zone = go.AddComponent<AudioReverbZone>();
                zone.reverbPreset = preset;
                zone.minDistance = Mathf.Max(0f, CliArgs.Float(z, "minDistance", 5f));
                zone.maxDistance = Mathf.Max(zone.minDistance + 0.1f, CliArgs.Float(z, "maxDistance", 15f));
                placed.Add(new JObject { ["name"] = go.name, ["preset"] = presetName, ["minDistance"] = zone.minDistance, ["maxDistance"] = zone.maxDistance });
            }
            EditorSceneManager.MarkSceneDirty(scene);
            return new JObject { ["root"] = rootName, ["scene"] = scene.path, ["zones"] = placed, ["skipped"] = bad, ["note"] = "AudioReverbZones affect sources inside maxDistance; save the scene to keep them." };
        }
    }
}
