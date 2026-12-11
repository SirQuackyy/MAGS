using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Text;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.Events;
using UnityEngine;
using UnityEngine.Events;
using UnityEngine.Rendering;

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>feel_apply</c> (0.7.0): adds the game-feel ("juice") components of the <c>feel</c>
    /// starter kit to a prefab or scene object and wires them to its events.
    /// <list type="number">
    /// <item>FeelPlayer + a FeelPreset asset (created at <c>presetPath</c>, master intensity set),
    /// SquashStretch / ImpactFlash / ParticleBurst as the events need them, and a CameraShake on the
    /// scene's main camera (scene targets).</item>
    /// <item>Persistent UnityEvent listeners: every serialized UnityEvent on the object whose name
    /// matches an event (onDamaged/onHit → hit, onJump, onLand/onGrounded, onPickup/onCollect,
    /// onDied/onDeath) calls FeelPlayer.PlayHit/PlayJump/…; jump/land without events get a
    /// FeelMotionEvents (watches the controller's IsGrounded).</item>
    /// <item>C# events (e.g. <c>event Action Died</c>) can't be wired persistently: a small hook
    /// script is generated under Assets/_Project/Scripts/Feel/Generated/ (add it after compiling).</item>
    /// </list>
    /// The kit's runtime types live in the project, so they are looked up by name.
    /// </summary>
    internal static class FeelApplyCommand
    {
        static readonly string[] AllEvents = { "hit", "jump", "land", "pickup", "death" };

        static readonly Dictionary<string, string[]> Keywords = new Dictionary<string, string[]>
        {
            ["hit"] = new[] { "damage", "hit", "hurt" },
            ["jump"] = new[] { "jump" },
            ["land"] = new[] { "land", "grounded" },
            ["pickup"] = new[] { "pickup", "pickedup", "collect" },
            ["death"] = new[] { "death", "died", "die", "killed", "dead" },
        };

        static readonly Dictionary<string, string> PlayMethod = new Dictionary<string, string>
        {
            ["hit"] = "PlayHit",
            ["jump"] = "PlayJump",
            ["land"] = "PlayLand",
            ["pickup"] = "PlayPickup",
            ["death"] = "PlayDeath",
        };

        const string FeelNamespace = "Game.Starter.Feel";
        const string MaterialPath = "Assets/_Project/Art/Materials/Feel/FeelParticles.mat";
        const string HookFolder = "Assets/_Project/Scripts/Feel/Generated";

        [CliCommand("feel_apply",
            Description = "Add game-feel (camera shake, hit-stop, squash & stretch, flash, particle bursts) from the feel starter kit to a prefab/scene object and wire it to its hit/jump/land/pickup/death events.")]
        public static object Run(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("feel_apply runs in Edit Mode only");
            string[] events = (CliArgs.StrArray(args, "events") ?? AllEvents).Select(e => e.Trim().ToLowerInvariant()).Distinct().ToArray();
            foreach (string e in events)
            {
                if (!AllEvents.Contains(e)) throw new CliException($"unknown event '{e}' (expected: {string.Join(", ", AllEvents)})");
            }
            if (events.Length == 0) throw new CliException("events is empty");
            float intensity = CliArgs.Float(args, "intensity", 1f);
            if (float.IsNaN(intensity) || intensity < 0f || intensity > 3f) throw new CliException("intensity must be between 0 and 3");
            string prefabPath = CliArgs.Str(args, "prefabPath");
            string scenePath = CliArgs.Str(args, "scenePath");
            if (string.IsNullOrEmpty(prefabPath) == string.IsNullOrEmpty(scenePath))
                throw new CliException("pass exactly one of prefabPath or scenePath");
            string objectPath = CliArgs.Str(args, "objectPath", "");
            bool writeHooks = CliArgs.Bool(args, "writeHooks", true);

            var kit = new Kit();
            var result = new JObject { ["events"] = new JArray(events), ["intensity"] = intensity };
            var written = new List<string>();

            if (!string.IsNullOrEmpty(prefabPath))
            {
                prefabPath = ProjectPaths.NormalizeAssetPath(prefabPath);
                if (!prefabPath.EndsWith(".prefab", StringComparison.OrdinalIgnoreCase)) throw new CliException("prefabPath must be a .prefab");
                if (AssetDatabase.LoadAssetAtPath<GameObject>(prefabPath) == null) throw new CliException("prefab not found: " + prefabPath);
                GameObject root = PrefabUtility.LoadPrefabContents(prefabPath);
                try
                {
                    GameObject go = SceneContainer.ForPrefab(root).Find(objectPath);
                    Apply(go, events, intensity, args, kit, result, written, writeHooks, sceneRoots: null);
                    PrefabUtility.SaveAsPrefabAsset(root, prefabPath, out bool saved);
                    if (!saved) throw new CliException("SaveAsPrefabAsset failed for " + prefabPath);
                }
                finally
                {
                    PrefabUtility.UnloadPrefabContents(root);
                }
                written.Add(prefabPath);
                result["prefabPath"] = prefabPath;
            }
            else
            {
                scenePath = ProjectPaths.NormalizeAssetPath(scenePath);
                if (!scenePath.EndsWith(".unity", StringComparison.OrdinalIgnoreCase)) throw new CliException("scenePath must be a .unity scene");
                using (SceneHandle handle = SceneHandle.Open(scenePath))
                {
                    GameObject go = SceneContainer.ForScene(handle.Scene).Find(objectPath);
                    Apply(go, events, intensity, args, kit, result, written, writeHooks, handle.Scene.GetRootGameObjects());
                    handle.Save();
                }
                written.Add(scenePath);
                result["scenePath"] = scenePath;
            }
            result["written"] = new JArray(written.Distinct().ToArray());
            return result;
        }

        static void Apply(GameObject go, string[] events, float intensity, JObject args, Kit kit, JObject result,
            List<string> written, bool writeHooks, GameObject[] sceneRoots)
        {
            var added = new JArray();
            // ---- preset
            string presetPath = CliArgs.Str(args, "presetPath");
            presetPath = string.IsNullOrEmpty(presetPath)
                ? $"Assets/_Project/Settings/Feel/{Sanitize(go.name)}Feel.asset"
                : ProjectPaths.NormalizeAssetPath(presetPath);
            if (!presetPath.EndsWith(".asset", StringComparison.OrdinalIgnoreCase)) throw new CliException("presetPath must end with .asset");
            ScriptableObject preset = AssetDatabase.LoadAssetAtPath(presetPath, kit.Preset) as ScriptableObject;
            if (preset == null)
            {
                if (AssetDatabase.LoadMainAssetAtPath(presetPath) != null) throw new CliException(presetPath + " exists but is not a FeelPreset");
                AssetFolders.Ensure(Path.GetDirectoryName(presetPath).Replace('\\', '/'));
                preset = ScriptableObject.CreateInstance(kit.Preset);
                AssetDatabase.CreateAsset(preset, presetPath);
                added.Add("FeelPreset " + presetPath);
            }
            using (var so = new SerializedObject(preset))
            {
                SerializedProperty master = so.FindProperty("intensity");
                if (master != null) master.floatValue = intensity;
                so.ApplyModifiedPropertiesWithoutUndo();
            }
            EditorUtility.SetDirty(preset);
            AssetDatabase.SaveAssetIfDirty(preset);
            written.Add(presetPath);

            // ---- components
            bool needSquash = events.Any(e => e == "hit" || e == "jump" || e == "land" || e == "pickup");
            bool needFlash = events.Any(e => e == "hit" || e == "death" || e == "pickup");
            Component player = Ensure(go, kit.Player, added);
            Component squash = needSquash ? Ensure(go, kit.Squash, added) : go.GetComponent(kit.Squash);
            Component flash = needFlash ? Ensure(go, kit.Flash, added) : go.GetComponent(kit.Flash);
            Component burst = Ensure(go, kit.Burst, added);
            Component motion = go.GetComponent(kit.Motion);
            bool wantsMotion = events.Contains("jump") || events.Contains("land");

            var wired = new JArray();
            var unwired = new JArray();
            var hooks = new List<(Component comp, EventInfo ev, string feelEvent)>();

            foreach (string e in events)
            {
                int n = WireUnityEvents(go, e, player, kit, wired);
                if (n == 0 && (e == "jump" || e == "land") && wantsMotion)
                {
                    if (motion == null && GroundedSource(go, kit) != null)
                    {
                        motion = Ensure(go, kit.Motion, added);
                        using (var mso = new SerializedObject(motion))
                        {
                            SerializedProperty src = mso.FindProperty("groundedSource");
                            if (src != null) src.objectReferenceValue = GroundedSource(go, kit);
                            mso.ApplyModifiedPropertiesWithoutUndo();
                        }
                    }
                    if (motion != null) n = WireUnityEvents(go, e, player, kit, wired);
                }
                if (n == 0)
                {
                    List<(Component, EventInfo)> csharp = CSharpEvents(go, e, kit);
                    foreach ((Component c, EventInfo ev) in csharp) hooks.Add((c, ev, e));
                    if (csharp.Count == 0)
                    {
                        unwired.Add(new JObject
                        {
                            ["event"] = e,
                            ["hint"] = $"no matching UnityEvent or C# event on '{go.name}' — call FeelPlayer.{PlayMethod[e]}() from your code (or add a UnityEvent named on{Capitalize(e)})",
                        });
                    }
                }
            }

            // ---- references on FeelPlayer
            using (var pso = new SerializedObject(player))
            {
                Set(pso, "preset", preset);
                Set(pso, "squash", squash);
                Set(pso, "flash", flash);
                Set(pso, "burst", burst);
                Set(pso, "motion", motion);
                pso.ApplyModifiedPropertiesWithoutUndo();
            }

            // ---- particle material (generated systems need one that matches the render pipeline)
            if (burst != null)
            {
                using (var bso = new SerializedObject(burst))
                {
                    SerializedProperty mat = bso.FindProperty("material");
                    if (mat != null && mat.objectReferenceValue == null)
                    {
                        Material m = ParticleMaterial(added);
                        if (m != null)
                        {
                            mat.objectReferenceValue = m;
                            written.Add(MaterialPath);
                        }
                        else
                        {
                            unwired.Add(new JObject { ["event"] = "particles", ["hint"] = "no particle shader found for this render pipeline — assign a particle material to ParticleBurst.material" });
                        }
                    }
                    bso.ApplyModifiedPropertiesWithoutUndo();
                }
            }

            // ---- camera shake on the scene's main camera
            if (sceneRoots != null)
            {
                Camera cam = sceneRoots.SelectMany(r => r.GetComponentsInChildren<Camera>(true))
                    .OrderByDescending(c => c.CompareTag("MainCamera")).FirstOrDefault();
                if (cam != null) Ensure(cam.gameObject, kit.Shake, added);
                else unwired.Add(new JObject { ["event"] = "camera", ["hint"] = "no camera in the scene — add CameraShake to your camera (shake is broadcast to every active CameraShake)" });
            }
            else
            {
                result["cameraShake"] = "prefab target: add CameraShake to the camera in your scenes (feel_apply on the scene, or add the component); FeelPlayer broadcasts to every active CameraShake";
            }

            // ---- hook script for C# events
            if (hooks.Count > 0)
            {
                if (writeHooks)
                {
                    (string path, string cls) = WriteHookScript(go, hooks);
                    written.Add(path);
                    result["hookScript"] = new JObject
                    {
                        ["path"] = path,
                        ["class"] = cls,
                        ["events"] = new JArray(hooks.Select(h => $"{h.comp.GetType().Name}.{h.ev.Name} → {h.feelEvent}").ToArray()),
                        ["next"] = $"run unity_compile, then add component {cls} to '{JsonValue.HierarchyPath(go.transform)}' (unity_prefab_wire op=add_component)",
                    };
                }
                else
                {
                    foreach (var h in hooks) unwired.Add(new JObject { ["event"] = h.feelEvent, ["hint"] = $"C# event {h.comp.GetType().Name}.{h.ev.Name}: subscribe FeelPlayer.{PlayMethod[h.feelEvent]} in code" });
                }
            }

            result["object"] = JsonValue.HierarchyPath(go.transform);
            result["presetPath"] = presetPath;
            result["added"] = added;
            result["wired"] = wired;
            result["unwired"] = unwired;
            result["tweak"] = "every feel value is [Tweakable]: tune it live in the studio's Tweak panel (Feel section) or with tweak_set";
        }

        // ------------------------------------------------------------- wiring

        static int WireUnityEvents(GameObject go, string feelEvent, Component player, Kit kit, JArray wired)
        {
            int n = 0;
            foreach (Component c in go.GetComponents<Component>())
            {
                if (c == null || c == player || kit.IsKitComponentExceptMotion(c)) continue;
                foreach (FieldInfo f in SerializedFields(c.GetType()))
                {
                    if (!typeof(UnityEventBase).IsAssignableFrom(f.FieldType) || !Matches(f.Name, feelEvent)) continue;
                    if (!(f.GetValue(c) is UnityEventBase ev)) continue;
                    string method = PlayMethod[feelEvent];
                    bool exists = false;
                    for (int i = 0; i < ev.GetPersistentEventCount(); i++)
                    {
                        if (ev.GetPersistentTarget(i) == player && ev.GetPersistentMethodName(i) == method) exists = true;
                    }
                    if (!exists)
                    {
                        var action = (UnityAction)Delegate.CreateDelegate(typeof(UnityAction), player, method);
                        Undo.RecordObject(c, "feel_apply");
                        UnityEventTools.AddVoidPersistentListener(ev, action);
                        EditorUtility.SetDirty(c);
                    }
                    wired.Add($"{c.GetType().Name}.{f.Name} → FeelPlayer.{method}{(exists ? " (already wired)" : "")}");
                    n++;
                }
            }
            return n;
        }

        static List<(Component, EventInfo)> CSharpEvents(GameObject go, string feelEvent, Kit kit)
        {
            var list = new List<(Component, EventInfo)>();
            foreach (Component c in go.GetComponents<Component>())
            {
                if (c == null || kit.IsKitComponent(c) || c is Transform) continue;
                foreach (EventInfo ev in c.GetType().GetEvents(BindingFlags.Instance | BindingFlags.Public))
                {
                    if (!Matches(ev.Name, feelEvent) || HookSignature(ev) == null) continue;
                    list.Add((c, ev));
                }
            }
            return list;
        }

        /// <summary>Event names normalised (no "m_"/"on"/"_", lower case) containing one of the keywords.</summary>
        static bool Matches(string name, string feelEvent)
        {
            string raw = name.StartsWith("m_", StringComparison.Ordinal) ? name.Substring(2) : name;
            string n = raw.Replace("_", "").ToLowerInvariant();
            if (n.StartsWith("on", StringComparison.Ordinal)) n = n.Substring(2);
            if (feelEvent == "hit" && (n.Contains("heal") || n.Contains("hitpoint"))) return false;
            return Keywords[feelEvent].Any(k => n.Contains(k));
        }

        static IEnumerable<FieldInfo> SerializedFields(Type t)
        {
            for (; t != null && t != typeof(MonoBehaviour) && t != typeof(Component); t = t.BaseType)
            {
                foreach (FieldInfo f in t.GetFields(BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic | BindingFlags.DeclaredOnly))
                {
                    if (f.IsPublic || f.GetCustomAttribute<SerializeField>() != null) yield return f;
                }
            }
        }

        static Component GroundedSource(GameObject go, Kit kit)
        {
            foreach (Component c in go.GetComponents<Component>())
            {
                if (c == null || kit.IsKitComponent(c)) continue;
                PropertyInfo p = c.GetType().GetProperty("IsGrounded", BindingFlags.Instance | BindingFlags.Public);
                if (p != null && p.PropertyType == typeof(bool) && p.GetGetMethod() != null) return c;
            }
            return null;
        }

        static Component Ensure(GameObject go, Type t, JArray added)
        {
            Component c = go.GetComponent(t);
            if (c != null) return c;
            c = Undo.AddComponent(go, t);
            added.Add($"{t.Name} on {JsonValue.HierarchyPath(go.transform)}");
            return c;
        }

        static void Set(SerializedObject so, string field, UnityEngine.Object value)
        {
            SerializedProperty p = so.FindProperty(field);
            if (p != null && value != null && p.objectReferenceValue == null) p.objectReferenceValue = value;
        }

        static Material ParticleMaterial(JArray added)
        {
            var existing = AssetDatabase.LoadAssetAtPath<Material>(MaterialPath);
            if (existing != null) return existing;
            RenderPipelineAsset pipeline = GraphicsSettings.currentRenderPipeline;
            string typeName = pipeline != null ? pipeline.GetType().Name : "";
            Shader shader = null;
            if (typeName.Contains("Universal")) shader = Shader.Find("Universal Render Pipeline/Particles/Unlit");
            else if (typeName.Contains("HD")) shader = Shader.Find("HDRP/Unlit");
            if (shader == null) shader = Shader.Find("Particles/Standard Unlit");
            if (shader == null) shader = Shader.Find("Sprites/Default");
            if (shader == null) return null;
            AssetFolders.Ensure(Path.GetDirectoryName(MaterialPath).Replace('\\', '/'));
            var m = new Material(shader) { name = "FeelParticles" };
            AssetDatabase.CreateAsset(m, MaterialPath);
            added.Add("Material " + MaterialPath + " (" + shader.name + ")");
            return m;
        }

        // ------------------------------------------------------------- hook script

        static string HookSignature(EventInfo ev)
        {
            Type h = ev.EventHandlerType;
            MethodInfo invoke = h?.GetMethod("Invoke");
            if (invoke == null || invoke.ReturnType != typeof(void)) return null;
            var ps = new List<string>();
            int i = 0;
            foreach (ParameterInfo p in invoke.GetParameters())
            {
                string tn = CSharpName(p.ParameterType);
                if (tn == null) return null;
                ps.Add($"{tn} a{i++}");
            }
            return string.Join(", ", ps);
        }

        static string CSharpName(Type t)
        {
            if (t.IsByRef || t.IsPointer || t.IsGenericType || t.IsGenericParameter || t.FullName == null) return null;
            if (t.IsArray)
            {
                string e = CSharpName(t.GetElementType());
                return e == null ? null : e + "[]";
            }
            return "global::" + t.FullName.Replace('+', '.');
        }

        static (string path, string cls) WriteHookScript(GameObject go, List<(Component comp, EventInfo ev, string feelEvent)> hooks)
        {
            string cls = Sanitize(go.name) + "FeelHooks";
            string path = $"{HookFolder}/{cls}.cs";
            var comps = hooks.Select(h => h.comp.GetType()).Distinct().ToList();
            var sb = new StringBuilder();
            sb.AppendLine("// Generated by GameDev Agent Studio (feel_apply). Safe to edit; re-running feel_apply overwrites it.");
            sb.AppendLine("using UnityEngine;");
            sb.AppendLine();
            sb.AppendLine("namespace Game.Feel.Generated");
            sb.AppendLine("{");
            sb.AppendLine($"    /// <summary>Forwards C# events on '{go.name}' to its FeelPlayer.</summary>");
            sb.AppendLine($"    [RequireComponent(typeof(global::{FeelNamespace}.FeelPlayer))]");
            sb.AppendLine($"    public sealed class {cls} : MonoBehaviour");
            sb.AppendLine("    {");
            sb.AppendLine($"        global::{FeelNamespace}.FeelPlayer _feel;");
            for (int i = 0; i < comps.Count; i++) sb.AppendLine($"        {CSharpName(comps[i])} _c{i};");
            sb.AppendLine();
            sb.AppendLine("        void Awake()");
            sb.AppendLine("        {");
            sb.AppendLine($"            _feel = GetComponent<global::{FeelNamespace}.FeelPlayer>();");
            for (int i = 0; i < comps.Count; i++) sb.AppendLine($"            _c{i} = GetComponent<{CSharpName(comps[i])}>();");
            sb.AppendLine("        }");
            foreach (string phase in new[] { "OnEnable", "OnDisable" })
            {
                string op = phase == "OnEnable" ? "+=" : "-=";
                sb.AppendLine();
                sb.AppendLine($"        void {phase}()");
                sb.AppendLine("        {");
                for (int k = 0; k < hooks.Count; k++)
                {
                    int ci = comps.IndexOf(hooks[k].comp.GetType());
                    sb.AppendLine($"            if (_c{ci} != null) _c{ci}.{hooks[k].ev.Name} {op} Hook{k};");
                }
                sb.AppendLine("        }");
            }
            for (int k = 0; k < hooks.Count; k++)
            {
                sb.AppendLine();
                sb.AppendLine($"        void Hook{k}({HookSignature(hooks[k].ev)}) => _feel.{PlayMethod[hooks[k].feelEvent]}();");
            }
            sb.AppendLine("    }");
            sb.AppendLine("}");
            AssetFolders.Ensure(HookFolder);
            string full = ProjectPaths.Full(path);
            File.WriteAllText(full, sb.ToString(), new UTF8Encoding(false));
            AssetDatabase.ImportAsset(path);
            return (path, cls);
        }

        static string Sanitize(string name)
        {
            var sb = new StringBuilder();
            foreach (char ch in name ?? "")
            {
                if (char.IsLetterOrDigit(ch) && ch < 128) sb.Append(ch);
            }
            string s = sb.ToString();
            if (s.Length == 0 || char.IsDigit(s[0])) s = "Obj" + s;
            return s.Length > 48 ? s.Substring(0, 48) : s;
        }

        static string Capitalize(string s) => s.Length == 0 ? s : char.ToUpperInvariant(s[0]) + s.Substring(1);

        /// <summary>The feel kit's runtime types (installed into the project as source).</summary>
        sealed class Kit
        {
            public readonly Type Player = Find("FeelPlayer");
            public readonly Type Preset = Find("FeelPreset", typeof(ScriptableObject));
            public readonly Type Squash = Find("SquashStretch");
            public readonly Type Flash = Find("ImpactFlash");
            public readonly Type Burst = Find("ParticleBurst");
            public readonly Type Motion = Find("FeelMotionEvents");
            public readonly Type Shake = Find("CameraShake");

            static Type Find(string name, Type baseType = null)
            {
                string full = FeelNamespace + "." + name;
                Type t = TypeCache.GetTypesDerivedFrom(baseType ?? typeof(MonoBehaviour)).FirstOrDefault(x => x.FullName == full);
                if (t == null)
                    throw new CliException($"the feel starter kit is not installed or not compiled ({full} missing) — run unity_starter_kit_install kit=feel, then unity_compile");
                return t;
            }

            public bool IsKitComponent(Component c) => c.GetType().Namespace == FeelNamespace;

            public bool IsKitComponentExceptMotion(Component c) => IsKitComponent(c) && c.GetType() != Motion;
        }
    }
}
