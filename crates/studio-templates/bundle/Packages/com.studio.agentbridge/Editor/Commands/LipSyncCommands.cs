using System;
using System.Collections.Generic;
using System.IO;
using System.Text.RegularExpressions;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
#if STUDIO_HAS_LOCALIZATION
using UnityEditor.Localization;
using UnityEngine.Localization;
#endif

namespace Studio.AgentBridge
{
    /// <summary>
    /// Lip-sync and localized voice support for the studio (bridge 0.9.0):
    /// <c>lipsync_blendshapes</c> lists a face's blendshapes (for the viseme auto-mapping),
    /// <c>lipsync_bake</c> bakes viseme tracks to AnimationClips with blendshape curves (for
    /// Timeline cutscenes), <c>voice_library_build</c> registers every voice clip (source +
    /// <c>Voice/&lt;locale&gt;/</c> dubs) in the lipsync starter kit's VoiceLibrary asset and,
    /// with com.unity.localization, in the <c>VoiceLines</c> Asset Table.
    /// </summary>
    internal static class LipSyncCommands
    {
        static readonly string[] s_visemes = { "rest", "aa", "e", "i", "o", "u", "mbp", "fv", "l", "wq" };
        static readonly Regex s_locale = new Regex("^[A-Za-z]{2,3}(-[A-Za-z0-9]{2,8})*$");

        // ------------------------------------------------------------ lipsync_blendshapes

        [CliCommand("lipsync_blendshapes", Description = "Blendshape names of the SkinnedMeshRenderers under a scene object (hierarchy path) or a prefab / model asset.")]
        public static object Blendshapes(JObject args)
        {
            string target = CliArgs.RequireStr(args, "target");
            GameObject root = ResolveTarget(target);
            var renderers = new JArray();
            foreach (SkinnedMeshRenderer r in root.GetComponentsInChildren<SkinnedMeshRenderer>(true))
            {
                Mesh mesh = r.sharedMesh;
                if (mesh == null || mesh.blendShapeCount == 0) continue;
                var names = new JArray();
                for (int i = 0; i < mesh.blendShapeCount; i++) names.Add(mesh.GetBlendShapeName(i));
                renderers.Add(new JObject
                {
                    ["path"] = RelativePath(root.transform, r.transform),
                    ["mesh"] = mesh.name,
                    ["blendShapes"] = names,
                });
            }
            return new JObject { ["target"] = target, ["renderers"] = renderers };
        }

        static GameObject ResolveTarget(string target)
        {
            if (target.StartsWith("Assets/", StringComparison.Ordinal) || target.StartsWith("Packages/", StringComparison.Ordinal))
            {
                var asset = AssetDatabase.LoadAssetAtPath<GameObject>(ProjectPaths.NormalizeAssetPath(target));
                if (asset == null) throw new CliException(target + " is not a prefab or model asset");
                return asset;
            }
            GameObject go = GameObject.Find(target);
            if (go == null) throw new CliException("scene object not found (must be active): " + target);
            return go;
        }

        static string RelativePath(Transform root, Transform t)
        {
            if (t == root) return "";
            var parts = new List<string>();
            for (Transform c = t; c != null && c != root; c = c.parent) parts.Insert(0, c.name);
            return string.Join("/", parts);
        }

        // ------------------------------------------------------------ lipsync_bake

        [CliCommand("lipsync_bake", Description = "Bake viseme tracks (<lineId>.visemes.json) to AnimationClips with blendshape curves for a face mesh (map: viseme -> [{shape, weight}]).")]
        public static object Bake(JObject args)
        {
            if (!(args["tracks"] is JArray tracks) || tracks.Count == 0) throw new CliException("tracks must list {track, out} items");
            if (tracks.Count > 200) throw new CliException("at most 200 tracks per call");
            if (!(args["map"] is JObject map)) throw new CliException("map (viseme -> [{shape, weight}]) is required");
            string rendererPath = CliArgs.Str(args, "rendererPath", "") ?? "";
            float fps = Mathf.Clamp(CliArgs.Float(args, "fps", 30f), 10f, 120f);
            float blend = Mathf.Clamp(CliArgs.Float(args, "blend", 0.06f), 0.01f, 0.3f);
            float lead = Mathf.Clamp(CliArgs.Float(args, "lead", 0.02f), 0f, 0.2f);
            float scale = CliArgs.Float(args, "maxWeight", 100f);

            var shapes = new Dictionary<int, List<KeyValuePair<string, float>>>();
            foreach (var kv in map)
            {
                int v = Array.IndexOf(s_visemes, kv.Key.ToLowerInvariant());
                if (v < 0) throw new CliException("unknown viseme in map: " + kv.Key);
                var list = new List<KeyValuePair<string, float>>();
                if (kv.Value is JArray arr)
                {
                    foreach (JToken s in arr)
                    {
                        string name = (string)s["shape"];
                        if (string.IsNullOrEmpty(name)) continue;
                        list.Add(new KeyValuePair<string, float>(name, Mathf.Clamp01((float)JUtil.Double(s["weight"], 1.0))));
                    }
                }
                shapes[v] = list;
            }

            var results = new JArray();
            foreach (JToken item in tracks)
            {
                string trackRel = ProjectPaths.NormalizeRelative(CliArgs.RequireStr((JObject)item, "track"));
                string outPath = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr((JObject)item, "out"));
                if (!outPath.EndsWith(".anim", StringComparison.Ordinal)) throw new CliException("out must be an Assets/…/*.anim path: " + outPath);
                string abs = Path.Combine(ProjectPaths.Root, trackRel);
                if (!File.Exists(abs)) throw new CliException("track not found: " + trackRel);
                JObject track = JObject.Parse(File.ReadAllText(abs));
                var keys = new List<float[]>(); // t, viseme, w
                if (track["keys"] is JArray ka)
                {
                    foreach (JToken k in ka)
                    {
                        int v = Array.IndexOf(s_visemes, ((string)k["v"] ?? "rest").ToLowerInvariant());
                        keys.Add(new[] { (float)JUtil.Double(k["t"], 0), Mathf.Max(0, v), (float)JUtil.Double(k["w"], 1) });
                    }
                }
                float duration = (float)JUtil.Double(track["durationS"], keys.Count > 0 ? keys[keys.Count - 1][0] : 0);
                var curves = new Dictionary<string, AnimationCurve>();
                foreach (var kv in shapes)
                {
                    foreach (var s in kv.Value)
                    {
                        if (!curves.ContainsKey(s.Key)) curves[s.Key] = new AnimationCurve();
                    }
                }
                var w = new float[s_visemes.Length];
                int frames = Mathf.Max(1, Mathf.CeilToInt(duration * fps));
                var last = new Dictionary<string, float>();
                for (int f = 0; f <= frames; f++)
                {
                    float time = f / fps;
                    Sample(keys, time, blend, lead, w);
                    var values = new Dictionary<string, float>();
                    foreach (string name in curves.Keys) values[name] = 0f;
                    for (int v = 1; v < w.Length; v++)
                    {
                        if (w[v] <= 0f || !shapes.TryGetValue(v, out var list)) continue;
                        foreach (var s in list) values[s.Key] += w[v] * s.Value;
                    }
                    foreach (var kv in values)
                    {
                        float value = Mathf.Clamp01(kv.Value) * scale;
                        bool changed = !last.TryGetValue(kv.Key, out float prev) || Mathf.Abs(prev - value) > 0.25f;
                        if (changed || f == 0 || f == frames)
                        {
                            curves[kv.Key].AddKey(new Keyframe(time, value));
                            last[kv.Key] = value;
                        }
                    }
                }

                var existing = AssetDatabase.LoadAssetAtPath<AnimationClip>(outPath);
                AnimationClip clip = existing != null ? existing : new AnimationClip();
                if (existing != null) clip.ClearCurves();
                clip.frameRate = fps;
                foreach (var kv in curves)
                {
                    var binding = EditorCurveBinding.FloatCurve(rendererPath, typeof(SkinnedMeshRenderer), "blendShape." + kv.Key);
                    AnimationUtility.SetEditorCurve(clip, binding, kv.Value);
                }
                if (existing == null)
                {
                    Directory.CreateDirectory(Path.Combine(ProjectPaths.Root, Path.GetDirectoryName(outPath) ?? "Assets"));
                    AssetDatabase.CreateAsset(clip, outPath);
                }
                else
                {
                    EditorUtility.SetDirty(clip);
                }
                results.Add(new JObject { ["track"] = trackRel, ["out"] = outPath, ["lengthS"] = duration, ["curves"] = curves.Count, ["frames"] = frames + 1 });
            }
            AssetDatabase.SaveAssets();
            return new JObject { ["clips"] = results, ["rendererPath"] = rendererPath, ["fps"] = fps };
        }

        /// <summary>Same rule as the studio preview and the kit's VisemeTrack.Sample.</summary>
        static void Sample(List<float[]> keys, float time, float blend, float lead, float[] w)
        {
            Array.Clear(w, 0, w.Length);
            if (keys.Count == 0)
            {
                w[0] = 1f;
                return;
            }
            int k = -1;
            for (int i = keys.Count - 1; i >= 0; i--)
            {
                if (keys[i][0] - lead <= time)
                {
                    k = i;
                    break;
                }
            }
            if (k < 0)
            {
                w[(int)keys[0][1]] = keys[0][2];
                return;
            }
            float alpha = k == 0 ? 1f : Mathf.Clamp01((time - (keys[k][0] - lead)) / blend);
            w[(int)keys[k][1]] += keys[k][2] * alpha;
            if (k > 0 && alpha < 1f) w[(int)keys[k - 1][1]] += keys[k - 1][2] * (1f - alpha);
        }

        // ------------------------------------------------------------ voice_library_build

        sealed class VoiceEntry
        {
            public string LineId;
            public string Locale;
            public AudioClip Clip;
            public TextAsset Visemes;
            public string Path;
        }

        [CliCommand("voice_library_build", Description = "Register every voice line clip (source + Voice/<locale>/ dubs) in the lipsync starter kit's VoiceLibrary asset; optionally in the VoiceLines Asset Table (com.unity.localization).")]
        public static object BuildLibrary(JObject args)
        {
            string folder = ProjectPaths.NormalizeAssetPath(CliArgs.Str(args, "folder", "Assets/_Project/Audio") ?? "Assets/_Project/Audio");
            string output = ProjectPaths.NormalizeAssetPath(CliArgs.Str(args, "out", "Assets/_Project/Audio/Voice/VoiceLibrary.asset") ?? "Assets/_Project/Audio/Voice/VoiceLibrary.asset");
            if (!output.EndsWith(".asset", StringComparison.Ordinal)) throw new CliException("out must be an Assets/…/*.asset path");
            bool assetTable = CliArgs.Bool(args, "assetTable", false);
            string sourceLocale = CliArgs.Str(args, "sourceLocale", "en") ?? "en";
            Type libType = TypeResolver.ObjectType("Game.Starter.LipSync.VoiceLibrary");
            if (libType == null || !typeof(ScriptableObject).IsAssignableFrom(libType))
                throw new CliException("Game.Starter.LipSync.VoiceLibrary not found — install the `lipsync` starter kit (unity_starter_kit_install kit=lipsync) and let Unity compile");

            List<VoiceEntry> entries = Scan(folder);
            var lib = AssetDatabase.LoadAssetAtPath(output, libType) as ScriptableObject;
            bool created = false;
            if (lib == null)
            {
                lib = ScriptableObject.CreateInstance(libType);
                Directory.CreateDirectory(Path.Combine(ProjectPaths.Root, Path.GetDirectoryName(output) ?? "Assets"));
                AssetDatabase.CreateAsset(lib, output);
                created = true;
            }
            var so = new SerializedObject(lib);
            SerializedProperty list = so.FindProperty("entries");
            if (list == null || !list.isArray) throw new CliException("VoiceLibrary has no serialized `entries` list (kit version mismatch?)");
            list.arraySize = entries.Count;
            for (int i = 0; i < entries.Count; i++)
            {
                SerializedProperty e = list.GetArrayElementAtIndex(i);
                e.FindPropertyRelative("lineId").stringValue = entries[i].LineId;
                e.FindPropertyRelative("locale").stringValue = entries[i].Locale;
                e.FindPropertyRelative("clip").objectReferenceValue = entries[i].Clip;
                e.FindPropertyRelative("visemes").objectReferenceValue = entries[i].Visemes;
            }
            so.ApplyModifiedPropertiesWithoutUndo();
            EditorUtility.SetDirty(lib);
            AssetDatabase.SaveAssets();

            var locales = new SortedSet<string>();
            foreach (VoiceEntry e in entries) locales.Add(e.Locale.Length == 0 ? sourceLocale : e.Locale);
            var result = new JObject
            {
                ["library"] = output,
                ["created"] = created,
                ["clips"] = entries.Count,
                ["locales"] = new JArray(new List<string>(locales).ToArray()),
                ["withVisemes"] = entries.FindAll(e => e.Visemes != null).Count,
            };
            if (assetTable) result["assetTable"] = RegisterAssetTable(entries, sourceLocale, result);
            return result;
        }

        static List<VoiceEntry> Scan(string folder)
        {
            var found = new Dictionary<string, VoiceEntry>();
            string absFolder = Path.Combine(ProjectPaths.Root, folder);
            if (!Directory.Exists(absFolder)) return new List<VoiceEntry>();
            foreach (string abs in Directory.GetFiles(absFolder, "*.*", SearchOption.AllDirectories))
            {
                string ext = Path.GetExtension(abs).ToLowerInvariant();
                if (ext != ".wav" && ext != ".ogg" && ext != ".mp3") continue;
                string rel = abs.Substring(ProjectPaths.Root.Length + 1).Replace('\\', '/');
                string stem = Path.GetFileNameWithoutExtension(abs);
                string dir = Path.GetDirectoryName(abs) ?? "";
                string lineId = null;
                string locale = "";
                string sidecar = Path.Combine(dir, stem + ".provenance.json");
                if (File.Exists(sidecar))
                {
                    try
                    {
                        JObject p = JObject.Parse(File.ReadAllText(sidecar));
                        string kind = (string)p["kind"];
                        if (kind == "voice" || kind == "dub")
                        {
                            lineId = (string)p["lineId"];
                            locale = kind == "dub" ? ((string)p["locale"] ?? "") : "";
                        }
                    }
                    catch (Exception)
                    {
                        // unreadable sidecar: fall back to the folder layout
                    }
                }
                if (string.IsNullOrEmpty(lineId))
                {
                    string parent = Path.GetFileName(dir);
                    string grand = Path.GetFileName(Path.GetDirectoryName(dir) ?? "");
                    if (string.Equals(parent, "Voice", StringComparison.OrdinalIgnoreCase)) lineId = stem;
                    else if (string.Equals(grand, "Voice", StringComparison.OrdinalIgnoreCase) && s_locale.IsMatch(parent))
                    {
                        lineId = stem;
                        locale = parent;
                    }
                }
                if (string.IsNullOrEmpty(lineId)) continue;
                if (locale.Length > 0 && !s_locale.IsMatch(locale)) continue;
                var clip = AssetDatabase.LoadAssetAtPath<AudioClip>(rel);
                if (clip == null) continue;
                string visemesRel = rel.Substring(0, rel.Length - ext.Length) + ".visemes.json";
                var visemes = AssetDatabase.LoadAssetAtPath<TextAsset>(visemesRel);
                string key = locale.ToLowerInvariant() + "\n" + lineId;
                // accepted folders win over agent folders with the same line (Voice/ is the studio's)
                if (found.TryGetValue(key, out VoiceEntry prev) && prev.Path.Contains("/Voice/")) continue;
                found[key] = new VoiceEntry { LineId = lineId, Locale = locale, Clip = clip, Visemes = visemes, Path = rel };
            }
            var list = new List<VoiceEntry>(found.Values);
            list.Sort((a, b) => string.CompareOrdinal(a.Locale + "\n" + a.LineId, b.Locale + "\n" + b.LineId));
            return list;
        }

        static JToken RegisterAssetTable(List<VoiceEntry> entries, string sourceLocale, JObject result)
        {
#if STUDIO_HAS_LOCALIZATION
            if (LocalizationEditorSettings.ActiveLocalizationSettings == null)
            {
                result["assetTableError"] = "no active Localization Settings asset; create one in Project Settings > Localization first";
                return JValue.CreateNull();
            }
            const string tableName = "VoiceLines";
            AssetTableCollection collection = LocalizationEditorSettings.GetAssetTableCollection(tableName);
            if (collection == null)
            {
                const string dir = "Assets/_Project/Localization/Tables";
                Directory.CreateDirectory(Path.Combine(ProjectPaths.Root, dir));
                AssetDatabase.Refresh();
                collection = LocalizationEditorSettings.CreateAssetTableCollection(tableName, dir);
            }
            var byCode = new Dictionary<string, Locale>(StringComparer.OrdinalIgnoreCase);
            foreach (Locale l in LocalizationEditorSettings.GetLocales())
            {
                if (l != null) byCode[l.Identifier.Code] = l;
            }
            int added = 0;
            var missing = new SortedSet<string>();
            foreach (VoiceEntry e in entries)
            {
                string code = e.Locale.Length == 0 ? sourceLocale : e.Locale;
                if (!byCode.TryGetValue(code, out Locale locale))
                {
                    missing.Add(code);
                    continue;
                }
                collection.AddAssetToTable(locale.Identifier, e.LineId, e.Clip);
                added++;
            }
            EditorUtility.SetDirty(collection);
            AssetDatabase.SaveAssets();
            result["assetTableEntries"] = added;
            result["missingLocales"] = new JArray(new List<string>(missing).ToArray());
            return tableName;
#else
            result["assetTableError"] = "com.unity.localization is not installed (the VoiceLibrary asset still works)";
            return JValue.CreateNull();
#endif
        }
    }
}
