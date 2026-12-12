using System;
using System.Collections.Generic;
using System.Globalization;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Adaptive music (0.8.0). The <c>adaptive-music</c> starter kit's runtime types live in the
    /// project (namespace <c>Game.Starter.Music</c>), so they are looked up by name.
    /// <list type="bullet">
    /// <item><c>music_build</c>: creates/updates one MusicCue asset per cue and the MusicSet from the
    /// studio's resolved <c>Design/music/&lt;name&gt;.toml</c> (JSON applied by the kit's
    /// <c>ApplyDefinition</c>). Assets edited in Unity since the last build are reported and left
    /// alone unless <c>force</c>; assets with <c>managedByStudio</c> off are always skipped.</item>
    /// <item><c>music_live</c> (Play Mode): status / set_state / set_intensity / set_parameter /
    /// stinger on <c>MusicDirector.Instance</c>.</item>
    /// </list>
    /// </summary>
    internal static class MusicCommands
    {
        const string Ns = "Game.Starter.Music";

        static Type FindType(string name)
        {
            foreach (Assembly asm in AppDomain.CurrentDomain.GetAssemblies())
            {
                Type t = asm.GetType(Ns + "." + name, false);
                if (t != null) return t;
            }
            return null;
        }

        static Type RequireKit(string name)
        {
            Type t = FindType(name);
            if (t == null)
            {
                throw new CliException("the adaptive-music starter kit is not in this project yet — install it (studio Setup → Starter kits → Adaptive music, or unity_starter_kit_install kit=adaptive-music), let Unity compile, then try again");
            }
            return t;
        }

        [CliCommand("music_build",
            Description = "Create/update the adaptive-music assets (MusicSet + one MusicCue per cue) from the studio's music project; assets edited by hand since the last build are reported unless force is set.")]
        public static object Build(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("leave Play Mode first — music assets are built in Edit Mode");
            Type setType = RequireKit("MusicSet");
            Type cueType = RequireKit("MusicCue");
            string folder = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "folder"));
            bool force = CliArgs.Bool(args, "force", false);
            JArray cueSpecs = args["cues"] as JArray ?? new JArray();
            JObject setSpec = args["set"] as JObject;
            if (setSpec == null) throw new CliException("missing 'set'");
            AssetFolders.Ensure(folder);

            var created = new JArray();
            var updated = new JArray();
            var skipped = new JArray();
            var edited = new JArray();
            var missing = new JArray();

            var plan = new List<KeyValuePair<JObject, string>>();
            foreach (JToken t in cueSpecs)
            {
                if (t is JObject c) plan.Add(new KeyValuePair<JObject, string>(c, AssetPath(c, folder)));
            }
            string setPath = AssetPath(setSpec, folder);

            // 1) refuse to overwrite hand edits unless forced
            var all = new List<KeyValuePair<string, Type>>();
            foreach (var p in plan) all.Add(new KeyValuePair<string, Type>(p.Value, cueType));
            all.Add(new KeyValuePair<string, Type>(setPath, setType));
            foreach (var p in all)
            {
                var existing = AssetDatabase.LoadAssetAtPath(p.Key, p.Value) as ScriptableObject;
                if (existing == null || !Managed(existing)) continue;
                string stored = StringField(existing, "buildFingerprint");
                if (!string.IsNullOrEmpty(stored) && stored != Fingerprint(existing)) edited.Add(p.Key);
            }
            if (edited.Count > 0 && !force)
            {
                return new JObject
                {
                    ["needsForce"] = true,
                    ["edited"] = edited,
                    ["message"] = "These assets were changed in Unity after the last build. Building again replaces those edits with Design/music — confirm to overwrite, or untick “Managed By Studio” on the assets you want to keep.",
                };
            }

            // 2) cues
            Array cueAssets = Array.CreateInstance(cueType, plan.Count);
            for (int i = 0; i < plan.Count; i++)
            {
                JObject spec = plan[i].Key;
                string path = plan[i].Value;
                var so = AssetDatabase.LoadAssetAtPath(path, cueType) as ScriptableObject;
                bool isNew = so == null;
                if (isNew)
                {
                    so = ScriptableObject.CreateInstance(cueType);
                    AssetDatabase.CreateAsset(so, path);
                }
                cueAssets.SetValue(so, i);
                if (!isNew && !Managed(so))
                {
                    skipped.Add(path);
                    continue;
                }
                AudioClip[] clips = LoadClips(spec["clips"] as JArray, missing);
                Invoke(so, "ApplyDefinition", Definition(spec), clips);
                Finish(so);
                (isNew ? created : updated).Add(path);
            }

            // 3) the set
            var set = AssetDatabase.LoadAssetAtPath(setPath, setType) as ScriptableObject;
            bool setNew = set == null;
            if (setNew)
            {
                set = ScriptableObject.CreateInstance(setType);
                AssetDatabase.CreateAsset(set, setPath);
            }
            if (!setNew && !Managed(set))
            {
                skipped.Add(setPath);
            }
            else
            {
                AudioClip[] stingerClips = LoadClips(setSpec["stingerClips"] as JArray, missing);
                Invoke(set, "ApplyDefinition", Definition(setSpec), cueAssets, stingerClips);
                Finish(set);
                (setNew ? created : updated).Add(setPath);
            }
            AssetDatabase.SaveAssets();
            return new JObject
            {
                ["set"] = setPath,
                ["created"] = created,
                ["updated"] = updated,
                ["skipped"] = skipped,
                ["missingClips"] = missing,
                ["next"] = "Add a MusicDirector (Game.Starter.Music) to your first scene and assign " + setPath + ", then call MusicDirector.Instance.SetState(...) from gameplay.",
            };
        }

        static string AssetPath(JObject spec, string folder)
        {
            string p = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(spec, "asset"));
            if (!p.EndsWith(".asset", StringComparison.OrdinalIgnoreCase)) throw new CliException("music assets must end in .asset: " + p);
            if (!p.StartsWith(folder + "/", StringComparison.Ordinal)) throw new CliException("music assets must be inside " + folder + ": " + p);
            return p;
        }

        static string Definition(JObject spec)
        {
            if (!(spec["definition"] is JObject def)) throw new CliException("missing 'definition'");
            return def.ToString(Formatting.None);
        }

        static AudioClip[] LoadClips(JArray paths, JArray missing)
        {
            if (paths == null) return new AudioClip[0];
            var clips = new AudioClip[paths.Count];
            for (int i = 0; i < paths.Count; i++)
            {
                string p = paths[i]?.Type == JTokenType.String ? (string)paths[i] : null;
                if (string.IsNullOrEmpty(p)) continue;
                string norm = ProjectPaths.NormalizeAssetPath(p);
                clips[i] = AssetDatabase.LoadAssetAtPath<AudioClip>(norm);
                if (clips[i] == null) missing.Add(norm);
            }
            return clips;
        }

        static void Invoke(object target, string method, params object[] args)
        {
            MethodInfo m = target.GetType().GetMethod(method, BindingFlags.Public | BindingFlags.Instance);
            if (m == null) throw new CliException("the adaptive-music kit in this project is older than the studio (no " + method + ") — reinstall the starter kit");
            try
            {
                m.Invoke(target, args);
            }
            catch (TargetInvocationException e)
            {
                throw new CliException(method + " failed: " + (e.InnerException != null ? e.InnerException.Message : e.Message));
            }
        }

        static bool Managed(UnityEngine.Object o)
        {
            SerializedProperty p = new SerializedObject(o).FindProperty("managedByStudio");
            return p == null || p.boolValue;
        }

        static string StringField(UnityEngine.Object o, string name)
        {
            SerializedProperty p = new SerializedObject(o).FindProperty(name);
            return p != null ? p.stringValue : "";
        }

        /// <summary>Mark dirty and store the fingerprint of what was just built.</summary>
        static void Finish(UnityEngine.Object o)
        {
            EditorUtility.SetDirty(o);
            string fp = Fingerprint(o);
            var so = new SerializedObject(o);
            SerializedProperty p = so.FindProperty("buildFingerprint");
            if (p != null)
            {
                p.stringValue = fp;
                so.ApplyModifiedPropertiesWithoutUndo();
            }
        }

        /// <summary>Hash of every visible serialized value (object references as asset paths).</summary>
        static string Fingerprint(UnityEngine.Object o)
        {
            var sb = new StringBuilder();
            SerializedProperty it = new SerializedObject(o).GetIterator();
            bool enter = true;
            while (it.NextVisible(enter))
            {
                enter = true;
                if (it.propertyPath == "m_Script" || it.name == "managedByStudio")
                {
                    enter = false;
                    continue;
                }
                sb.Append(it.propertyPath).Append('=');
                switch (it.propertyType)
                {
                    case SerializedPropertyType.Integer: sb.Append(it.longValue.ToString(CultureInfo.InvariantCulture)); break;
                    case SerializedPropertyType.Boolean: sb.Append(it.boolValue ? '1' : '0'); break;
                    case SerializedPropertyType.Float: sb.Append(it.floatValue.ToString("R", CultureInfo.InvariantCulture)); break;
                    case SerializedPropertyType.String: sb.Append(it.stringValue); break;
                    case SerializedPropertyType.Enum: sb.Append(it.enumValueIndex.ToString(CultureInfo.InvariantCulture)); break;
                    case SerializedPropertyType.ObjectReference: sb.Append(it.objectReferenceValue != null ? AssetDatabase.GetAssetPath(it.objectReferenceValue) : "null"); break;
                    case SerializedPropertyType.ArraySize: sb.Append(it.intValue.ToString(CultureInfo.InvariantCulture)); break;
                }
                sb.Append(';');
            }
            using (SHA256 sha = SHA256.Create())
            {
                byte[] h = sha.ComputeHash(Encoding.UTF8.GetBytes(sb.ToString()));
                var hex = new StringBuilder(h.Length * 2);
                foreach (byte b in h) hex.Append(b.ToString("x2", CultureInfo.InvariantCulture));
                return hex.ToString();
            }
        }

        // ------------------------------------------------------------------ live

        [CliCommand("music_live", AllowWhilePlaying = true,
            Description = "Play Mode: read or drive the adaptive-music MusicDirector — action status | set_state {state} | set_intensity {value, smoothing?} | set_parameter {id, value} | stinger {id}.")]
        public static object Live(JObject args)
        {
            string action = CliArgs.Str(args, "action", "status");
            if (!EditorApplication.isPlaying)
            {
                return new JObject { ["playing"] = false, ["director"] = false, ["hint"] = "Enter Play Mode to hear and steer the music." };
            }
            Type t = FindType("MusicDirector");
            if (t == null)
            {
                return new JObject { ["playing"] = true, ["director"] = false, ["hint"] = "The adaptive-music starter kit is not installed." };
            }
            object inst = t.GetProperty("Instance", BindingFlags.Public | BindingFlags.Static)?.GetValue(null);
            if (inst == null)
            {
                return new JObject { ["playing"] = true, ["director"] = false, ["hint"] = "No MusicDirector in the playing scene — add one to your first scene and assign the MusicSet." };
            }
            switch (action)
            {
                case "status":
                    break;
                case "set_state":
                    Call(inst, "SetState", new[] { typeof(string) }, CliArgs.RequireStr(args, "state"));
                    break;
                case "set_intensity":
                {
                    float v = Mathf.Clamp01(CliArgs.Float(args, "value", 0f));
                    float smoothing = CliArgs.Float(args, "smoothing", -1f);
                    if (smoothing >= 0f) Call(inst, "SetIntensity", new[] { typeof(float), typeof(float) }, v, smoothing);
                    else Call(inst, "SetIntensity", new[] { typeof(float) }, v);
                    break;
                }
                case "set_parameter":
                    Call(inst, "SetParameter", new[] { typeof(string), typeof(float) }, CliArgs.RequireStr(args, "id"), Mathf.Clamp01(CliArgs.Float(args, "value", 0f)));
                    break;
                case "stinger":
                    Call(inst, "TriggerStinger", new[] { typeof(string) }, CliArgs.RequireStr(args, "id"));
                    break;
                default:
                    throw new CliException("action must be status, set_state, set_intensity, set_parameter or stinger");
            }
            var status = Call(inst, "StatusJson", Type.EmptyTypes) as string;
            JObject o = string.IsNullOrEmpty(status) ? new JObject() : JObject.Parse(status);
            o["playing"] = true;
            o["director"] = true;
            return o;
        }

        static object Call(object target, string method, Type[] types, params object[] args)
        {
            MethodInfo m = target.GetType().GetMethod(method, BindingFlags.Public | BindingFlags.Instance, null, types, null);
            if (m == null) throw new CliException("MusicDirector." + method + " not found — reinstall the adaptive-music starter kit");
            try
            {
                return m.Invoke(target, args);
            }
            catch (TargetInvocationException e)
            {
                throw new CliException(method + " failed: " + (e.InnerException != null ? e.InnerException.Message : e.Message));
            }
        }
    }
}
