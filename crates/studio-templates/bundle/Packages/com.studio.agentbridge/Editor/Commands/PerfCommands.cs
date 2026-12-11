using System;
using System.Collections.Generic;
using System.Linq;
using System.Reflection;
using System.Text;
using Newtonsoft.Json.Linq;
using Unity.Profiling;
using Unity.Profiling.LowLevel.Unsafe;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Facts for the studio's Perf fixer (the rules live in the studio): <c>perf_scene_audit</c>
    /// (renderers, materials, lights, rigidbodies of the open scenes), <c>perf_capture_detail</c>
    /// (Play Mode capture with render thread / batches / SetPass / GC / physics / animation /
    /// script timings and Update() instance counts) and <c>perf_fix</c> (Undo-able Editor fixes
    /// that return the previous values so the studio can revert them).
    /// Objects are addressed by <see cref="GlobalObjectId"/> strings (hierarchy names aren't unique).
    /// </summary>
    internal static class PerfCommands
    {
        internal static string ObjectId(UnityEngine.Object o) => GlobalObjectId.GetGlobalObjectIdSlow(o).ToString();

        internal static UnityEngine.Object Resolve(string id)
        {
            if (string.IsNullOrEmpty(id) || !GlobalObjectId.TryParse(id, out GlobalObjectId gid)) return null;
            return GlobalObjectId.GlobalObjectIdentifierToObjectSlow(gid);
        }

        static string MaterialKey(Material m)
        {
            string p = AssetDatabase.GetAssetPath(m);
            return string.IsNullOrEmpty(p) ? "instance:" + m.name : p;
        }

        static string Pipeline()
        {
            RenderPipelineAsset rp = GraphicsSettings.currentRenderPipeline;
            if (rp == null) return "builtin";
            string n = rp.GetType().Name;
            if (n.Contains("Universal")) return "URP";
            if (n.Contains("HDRender")) return "HDRP";
            return "custom:" + n;
        }

        /// <summary>Shader + every property value + keywords → a hash; equal hashes = duplicate materials.</summary>
        static string Signature(Material m)
        {
            Shader s = m.shader;
            if (s == null) return "";
            var sb = new StringBuilder(s.name);
            int n = s.GetPropertyCount();
            for (int i = 0; i < n; i++)
            {
                string prop = s.GetPropertyName(i);
                sb.Append('|').Append(prop).Append('=');
                switch (s.GetPropertyType(i))
                {
                    case ShaderPropertyType.Color:
                        sb.Append(m.GetColor(prop).ToString("F4"));
                        break;
                    case ShaderPropertyType.Vector:
                        sb.Append(m.GetVector(prop).ToString("F4"));
                        break;
                    case ShaderPropertyType.Texture:
                        Texture t = m.GetTexture(prop);
                        sb.Append(t == null ? "-" : AssetDatabase.GetAssetPath(t) + ":" + t.name);
                        sb.Append(m.GetTextureScale(prop).ToString("F4")).Append(m.GetTextureOffset(prop).ToString("F4"));
                        break;
                    default:
                        sb.Append(m.GetFloat(prop).ToString("F4"));
                        break;
                }
            }
            string[] kw = m.shaderKeywords;
            Array.Sort(kw, StringComparer.Ordinal);
            sb.Append("|kw=").Append(string.Join(",", kw)).Append("|q=").Append(m.renderQueue);
            return Hash128.Compute(sb.ToString()).ToString();
        }

        static readonly Dictionary<Transform, string> s_moving = new Dictionary<Transform, string>();

        /// <summary>Why this object (or a parent) probably moves; empty when nothing suggests it.</summary>
        static string MovingReason(Transform t)
        {
            if (t == null) return "";
            if (s_moving.TryGetValue(t, out string cached)) return cached;
            string reason = "";
            foreach (Component c in t.GetComponents<Component>())
            {
                if (c == null || c is Transform) continue;
                Type ty = c.GetType();
                if (c is Rigidbody || c is Rigidbody2D) reason = "Rigidbody";
                else if (c is Animator || c is Animation) reason = ty.Name;
                else if (ty.Name == "NavMeshAgent" || ty.Name == "PlayableDirector") reason = ty.Name;
                else if (c is MonoBehaviour)
                {
                    string ns = ty.Namespace ?? "";
                    if (!ns.StartsWith("UnityEngine", StringComparison.Ordinal) && !ns.StartsWith("TMPro", StringComparison.Ordinal) && !ns.StartsWith("Unity.", StringComparison.Ordinal))
                        reason = "script " + ty.Name;
                }
                if (reason.Length > 0) break;
            }
            if (reason.Length == 0 && t.parent != null)
            {
                string parent = MovingReason(t.parent);
                if (parent.Length > 0) reason = parent + " on " + t.parent.name;
            }
            s_moving[t] = reason;
            return reason;
        }

        static int Triangles(Mesh mesh)
        {
            if (mesh == null) return 0;
            long n = 0;
            for (int i = 0; i < mesh.subMeshCount; i++)
            {
                if (mesh.GetTopology(i) == MeshTopology.Triangles) n += (long)mesh.GetIndexCount(i) / 3;
            }
            return (int)Math.Min(n, int.MaxValue);
        }

        static List<Scene> Scenes(string scenePath, List<SceneHandle> opened)
        {
            var scenes = new List<Scene>();
            if (!string.IsNullOrEmpty(scenePath))
            {
                SceneHandle h = SceneHandle.Open(ProjectPaths.NormalizeAssetPath(scenePath));
                opened.Add(h);
                scenes.Add(h.Scene);
                return scenes;
            }
            for (int i = 0; i < SceneManager.sceneCount; i++)
            {
                Scene s = SceneManager.GetSceneAt(i);
                if (s.IsValid() && s.isLoaded) scenes.Add(s);
            }
            if (scenes.Count == 0) throw new CliException("no scene is open — pass scenePath");
            return scenes;
        }

        [CliCommand("perf_scene_audit", Description = "Perf fixer facts: renderers, materials, lights and rigidbodies of the open scene(s) (or scenePath).")]
        public static object SceneAudit(JObject args)
        {
            int limit = Math.Max(100, Math.Min(CliArgs.Int(args, "limit", 20000), 100000));
            var opened = new List<SceneHandle>();
            s_moving.Clear();
            try
            {
                List<Scene> scenes = Scenes(CliArgs.Str(args, "scenePath"), opened);
                var renderers = new JArray();
                var materials = new Dictionary<string, JObject>();
                var lights = new JArray();
                var bodies = new JArray();
                bool truncated = false;
                foreach (Scene scene in scenes)
                {
                    foreach (GameObject root in scene.GetRootGameObjects())
                    {
                        foreach (Renderer r in root.GetComponentsInChildren<Renderer>(false))
                        {
                            if (renderers.Count >= limit) { truncated = true; break; }
                            if (!r.enabled) continue;
                            Mesh mesh = null;
                            if (r is SkinnedMeshRenderer smr) mesh = smr.sharedMesh;
                            else
                            {
                                MeshFilter mf = r.GetComponent<MeshFilter>();
                                if (mf != null) mesh = mf.sharedMesh;
                            }
                            string meshKey = "";
                            if (mesh != null)
                            {
                                string mp = AssetDatabase.GetAssetPath(mesh);
                                meshKey = (string.IsNullOrEmpty(mp) ? "instance" : mp) + "::" + mesh.name;
                            }
                            var mats = new JArray();
                            foreach (Material m in r.sharedMaterials)
                            {
                                if (m == null) continue;
                                string key = MaterialKey(m);
                                mats.Add(key);
                                if (!materials.TryGetValue(key, out JObject mo))
                                {
                                    string shaderPath = m.shader != null ? AssetDatabase.GetAssetPath(m.shader) : "";
                                    mo = new JObject
                                    {
                                        ["key"] = key,
                                        ["name"] = m.name,
                                        ["shader"] = m.shader != null ? m.shader.name : "",
                                        ["shaderPath"] = shaderPath != null && shaderPath.StartsWith("Assets/", StringComparison.Ordinal) ? shaderPath : "",
                                        ["instancing"] = m.enableInstancing,
                                        ["signature"] = Signature(m),
                                        ["users"] = 0,
                                    };
                                    materials[key] = mo;
                                }
                                mo["users"] = (int)mo["users"] + 1;
                            }
                            string moving = MovingReason(r.transform);
                            Vector3 size = r.bounds.size;
                            renderers.Add(new JObject
                            {
                                ["id"] = ObjectId(r.gameObject),
                                ["path"] = JsonValue.HierarchyPath(r.transform),
                                ["scene"] = scene.path,
                                ["kind"] = r.GetType().Name,
                                ["skinned"] = r is SkinnedMeshRenderer,
                                ["mesh"] = meshKey,
                                ["triangles"] = Triangles(mesh),
                                ["materials"] = mats,
                                ["staticBatching"] = (GameObjectUtility.GetStaticEditorFlags(r.gameObject) & StaticEditorFlags.BatchingStatic) != 0,
                                ["movable"] = moving.Length > 0,
                                ["movingReason"] = moving,
                                ["castsShadows"] = r.shadowCastingMode != ShadowCastingMode.Off,
                                ["size"] = Math.Round(Mathf.Max(size.x, Mathf.Max(size.y, size.z)), 3),
                                ["lodGroup"] = r.GetComponentInParent<LODGroup>() != null,
                            });
                        }
                        foreach (Light l in root.GetComponentsInChildren<Light>(false))
                        {
                            if (!l.enabled) continue;
                            string mode = l.lightmapBakeType == LightmapBakeType.Baked ? "baked" : l.lightmapBakeType == LightmapBakeType.Mixed ? "mixed" : "realtime";
                            lights.Add(new JObject
                            {
                                ["id"] = ObjectId(l.gameObject),
                                ["path"] = JsonValue.HierarchyPath(l.transform),
                                ["kind"] = l.type.ToString(),
                                ["mode"] = mode,
                                ["shadows"] = l.shadows != LightShadows.None,
                                ["range"] = Math.Round(l.range, 2),
                            });
                        }
                        foreach (Rigidbody b in root.GetComponentsInChildren<Rigidbody>(false))
                        {
                            Collider[] cols = b.GetComponentsInChildren<Collider>(false);
                            bool nonConvex = false;
                            foreach (Collider c in cols)
                            {
                                if (c is MeshCollider mc && !mc.convex && !mc.isTrigger) nonConvex = true;
                            }
                            bodies.Add(new JObject
                            {
                                ["id"] = ObjectId(b.gameObject),
                                ["path"] = JsonValue.HierarchyPath(b.transform),
                                ["kinematic"] = b.isKinematic,
                                ["colliders"] = cols.Length,
                                ["nonConvexMesh"] = nonConvex && !b.isKinematic,
                            });
                        }
                    }
                }
                return new JObject
                {
                    ["scenes"] = new JArray(scenes.Select(s => (object)s.path).ToArray()),
                    ["pipeline"] = Pipeline(),
                    ["srpBatcher"] = GraphicsSettings.useScriptableRenderPipelineBatching,
                    ["renderers"] = renderers,
                    ["materials"] = new JArray(materials.Values.ToArray()),
                    ["lights"] = lights,
                    ["bodies"] = bodies,
                    ["truncated"] = truncated,
                };
            }
            finally
            {
                foreach (SceneHandle h in opened) h.Dispose();
                s_moving.Clear();
            }
        }

        [CliCommand("perf_capture_detail", Exclusive = true,
            Description = "Enter play mode and record frame / render thread time, batches, SetPass, draw calls, triangles, GC alloc, physics / animation / script time and Update() instance counts.")]
        public static object CaptureDetail(JObject args)
        {
            string scenePath = CliArgs.Str(args, "scenePath");
            if (!string.IsNullOrEmpty(scenePath) && AssetDatabase.LoadAssetAtPath<SceneAsset>(ProjectPaths.NormalizeAssetPath(scenePath)) == null)
                throw new CliException("scene not found: " + scenePath);
            float seconds = CliArgs.Float(args, "seconds", 5f);
            float warmup = CliArgs.Float(args, "warmupSeconds", 1.5f);
            if (seconds <= 0 || seconds > 300) throw new CliException("seconds must be in (0, 300]");
            if (warmup < 0 || warmup > 120) throw new CliException("warmupSeconds must be in [0, 120]");
            return CliAsync.Start<PerfCaptureJob>(new JObject { ["phase"] = "init", ["seconds"] = seconds, ["warmup"] = warmup });
        }

        // ------------------------------------------------------------------ perf_fix

        static JObject Err(string target, string error) => new JObject { ["target"] = target, ["error"] = error };

        [CliCommand("perf_fix", Description = "Apply Perf fixer Editor fixes (static batching, GPU instancing, shadows off, convex colliders) or revert them; returns previous values.")]
        public static object Fix(JObject args)
        {
            bool dry = CliArgs.Bool(args, "dryRun", false);
            var applied = new JArray();
            var errors = new JArray();
            var dirtyScenes = new HashSet<Scene>();
            bool assetsDirty = false;
            Undo.IncrementCurrentGroup();
            int group = Undo.GetCurrentGroup();
            Undo.SetCurrentGroupName("Perf fixer");

            JArray revert = args["revert"] as JArray;
            if (revert != null)
            {
                foreach (JToken item in revert)
                {
                    string op = (string)item["op"];
                    string target = (string)item["target"];
                    try
                    {
                        Apply(op, target, item["previous"], false, applied, dirtyScenes, ref assetsDirty);
                    }
                    catch (Exception e)
                    {
                        errors.Add(Err(target, e.Message));
                    }
                }
            }
            else
            {
                JArray ops = args["ops"] as JArray;
                if (ops == null || ops.Count == 0) throw new CliException("pass ops [{op, targets|materials}] or revert [items]");
                foreach (JToken o in ops)
                {
                    string op = (string)o["op"];
                    JArray targets = (o["targets"] as JArray) ?? (o["materials"] as JArray) ?? new JArray();
                    foreach (JToken t in targets)
                    {
                        string target = (string)t;
                        try
                        {
                            Apply(op, target, null, dry, applied, dirtyScenes, ref assetsDirty);
                        }
                        catch (Exception e)
                        {
                            errors.Add(Err(target, e.Message));
                        }
                    }
                }
            }
            Undo.CollapseUndoOperations(group);

            var saved = new JArray();
            if (!dry)
            {
                foreach (Scene s in dirtyScenes)
                {
                    if (!s.IsValid() || string.IsNullOrEmpty(s.path)) continue;
                    EditorSceneManager.MarkSceneDirty(s);
                    if (EditorSceneManager.SaveScene(s)) saved.Add(s.path);
                    else errors.Add(Err(s.path, "failed to save the scene"));
                }
                if (assetsDirty) AssetDatabase.SaveAssets();
            }
            return new JObject { ["applied"] = applied, ["errors"] = errors, ["saved"] = saved, ["dryRun"] = dry };
        }

        static GameObject RequireGameObject(string id)
        {
            UnityEngine.Object o = Resolve(id);
            if (o is GameObject go) return go;
            if (o is Component c) return c.gameObject;
            throw new CliException("object not found (is its scene open?)");
        }

        /// <summary>Apply (previous == null) or restore (previous given) one change.</summary>
        static void Apply(string op, string target, JToken previous, bool dry, JArray applied, HashSet<Scene> dirtyScenes, ref bool assetsDirty)
        {
            switch (op)
            {
                case "static_batching":
                {
                    GameObject go = RequireGameObject(target);
                    StaticEditorFlags flags = GameObjectUtility.GetStaticEditorFlags(go);
                    StaticEditorFlags next = previous != null ? (StaticEditorFlags)(int)previous : flags | StaticEditorFlags.BatchingStatic;
                    if (!dry && next != flags)
                    {
                        Undo.RecordObject(go, "Perf fixer: static batching");
                        GameObjectUtility.SetStaticEditorFlags(go, next);
                        dirtyScenes.Add(go.scene);
                    }
                    applied.Add(new JObject { ["op"] = op, ["target"] = target, ["path"] = JsonValue.HierarchyPath(go.transform), ["previous"] = (int)flags });
                    return;
                }
                case "shadows_off":
                {
                    GameObject go = RequireGameObject(target);
                    Renderer r = go.GetComponent<Renderer>();
                    if (r == null) throw new CliException("no Renderer on " + go.name);
                    ShadowCastingMode was = r.shadowCastingMode;
                    ShadowCastingMode next = previous != null ? (ShadowCastingMode)(int)previous : ShadowCastingMode.Off;
                    if (!dry && next != was)
                    {
                        Undo.RecordObject(r, "Perf fixer: shadows off");
                        r.shadowCastingMode = next;
                        dirtyScenes.Add(go.scene);
                    }
                    applied.Add(new JObject { ["op"] = op, ["target"] = target, ["path"] = JsonValue.HierarchyPath(go.transform), ["previous"] = (int)was });
                    return;
                }
                case "enable_instancing":
                {
                    string path = ProjectPaths.NormalizeAssetPath(target);
                    Material m = AssetDatabase.LoadAssetAtPath<Material>(path);
                    if (m == null) throw new CliException("material not found: " + target);
                    bool was = m.enableInstancing;
                    bool next = previous != null ? (bool)previous : true;
                    if (!dry && next != was)
                    {
                        Undo.RecordObject(m, "Perf fixer: GPU instancing");
                        m.enableInstancing = next;
                        EditorUtility.SetDirty(m);
                        assetsDirty = true;
                    }
                    applied.Add(new JObject { ["op"] = op, ["target"] = path, ["path"] = path, ["previous"] = was });
                    return;
                }
                case "convex_colliders":
                {
                    if (previous != null)
                    {
                        // revert items address the collider itself
                        if (!(Resolve(target) is MeshCollider mc)) throw new CliException("collider not found (is its scene open?)");
                        bool before = mc.convex;
                        if (!dry && before != (bool)previous)
                        {
                            Undo.RecordObject(mc, "Perf fixer: convex collider");
                            mc.convex = (bool)previous;
                            dirtyScenes.Add(mc.gameObject.scene);
                        }
                        applied.Add(new JObject { ["op"] = op, ["target"] = target, ["path"] = JsonValue.HierarchyPath(mc.transform), ["previous"] = before });
                        return;
                    }
                    GameObject go = RequireGameObject(target);
                    int n = 0;
                    foreach (MeshCollider c in go.GetComponentsInChildren<MeshCollider>(false))
                    {
                        if (c.convex || c.isTrigger) continue;
                        if (!dry)
                        {
                            Undo.RecordObject(c, "Perf fixer: convex collider");
                            c.convex = true;
                            dirtyScenes.Add(c.gameObject.scene);
                        }
                        applied.Add(new JObject { ["op"] = op, ["target"] = ObjectId(c), ["path"] = JsonValue.HierarchyPath(c.transform), ["previous"] = false });
                        n++;
                    }
                    if (n == 0) throw new CliException("no non-convex MeshCollider under " + go.name);
                    return;
                }
                default:
                    throw new CliException("unknown op '" + op + "' (static_batching, enable_instancing, shadows_off, convex_colliders)");
            }
        }
    }

    internal sealed class PerfCaptureJob : ICliJob
    {
        const double FrameBudgetMs = 1000.0 / 60.0;

        static readonly string[] RenderNames = { "Render Thread" };
        static readonly string[] BatchNames = { "Batches Count" };
        static readonly string[] SetPassNames = { "SetPass Calls Count" };
        static readonly string[] DrawNames = { "Draw Calls Count" };
        static readonly string[] TriNames = { "Triangles Count" };
        static readonly string[] GcNames = { "GC Allocated In Frame" };
        static readonly string[] PhysicsNames = { "Physics.Processing", "FixedUpdate.PhysicsFixedUpdate", "Physics.Simulate", "Physics2D.Simulate" };
        static readonly string[] AnimationNames = { "PreLateUpdate.DirectorUpdateAnimationBegin", "PreLateUpdate.DirectorUpdateAnimationEnd", "Animators.Update", "Director.ProcessFrame" };
        static readonly string[] ScriptNames = { "Update.ScriptRunBehaviourUpdate", "FixedUpdate.ScriptRunBehaviourFixedUpdate", "PreLateUpdate.ScriptRunBehaviourLateUpdate" };

        sealed class Rec : IDisposable
        {
            public readonly List<ProfilerRecorder> Recorders = new List<ProfilerRecorder>();
            public bool Nanoseconds;
            public readonly List<double> Values = new List<double>();
            public string Names = "";

            public bool Valid => Recorders.Any(r => r.Valid);

            public void Sample()
            {
                if (!Valid) return;
                double sum = 0;
                foreach (ProfilerRecorder r in Recorders)
                {
                    if (r.Valid) sum += r.LastValue;
                }
                Values.Add(Nanoseconds ? sum / 1e6 : sum);
            }

            public void Dispose()
            {
                foreach (ProfilerRecorder r in Recorders) r.Dispose();
            }
        }

        sealed class Runtime : IDisposable
        {
            public ProfilerRecorder MainThread;
            public readonly Dictionary<string, Rec> Recs = new Dictionary<string, Rec>();
            public readonly List<double> FrameMs = new List<double>();
            public int LastFrame = -1;
            public int MarkerFrames;

            public void Dispose()
            {
                MainThread.Dispose();
                foreach (Rec r in Recs.Values) r.Dispose();
            }
        }

        static readonly Dictionary<string, Runtime> s_runtime = new Dictionary<string, Runtime>();

        /// <summary>Recorders for the first available names (sum = all found for timing groups).</summary>
        static Rec Make(Dictionary<string, ProfilerRecorderHandle> available, string[] names, bool sumAll)
        {
            var rec = new Rec();
            foreach (string n in names)
            {
                if (!available.TryGetValue(n, out ProfilerRecorderHandle h)) continue;
                ProfilerRecorderDescription d = ProfilerRecorderHandle.GetDescription(h);
                rec.Nanoseconds = d.UnitType == ProfilerMarkerDataUnit.TimeNanoseconds;
                rec.Recorders.Add(new ProfilerRecorder(h, 1, ProfilerRecorderOptions.Default | ProfilerRecorderOptions.StartImmediately));
                rec.Names += (rec.Names.Length > 0 ? "+" : "") + n;
                if (!sumAll) break;
            }
            return rec;
        }

        static Runtime Start()
        {
            var handles = new List<ProfilerRecorderHandle>();
            ProfilerRecorderHandle.GetAvailable(handles);
            var available = new Dictionary<string, ProfilerRecorderHandle>();
            foreach (ProfilerRecorderHandle h in handles)
            {
                string name = ProfilerRecorderHandle.GetDescription(h).Name;
                if (!string.IsNullOrEmpty(name) && !available.ContainsKey(name)) available[name] = h;
            }
            var rt = new Runtime { MainThread = ProfilerRecorder.StartNew(ProfilerCategory.Internal, "Main Thread", 1) };
            rt.Recs["renderThreadMs"] = Make(available, RenderNames, false);
            rt.Recs["batches"] = Make(available, BatchNames, false);
            rt.Recs["setPassCalls"] = Make(available, SetPassNames, false);
            rt.Recs["drawCalls"] = Make(available, DrawNames, false);
            rt.Recs["triangles"] = Make(available, TriNames, false);
            rt.Recs["gcAllocBytesPerFrame"] = Make(available, GcNames, false);
            rt.Recs["physicsMs"] = Make(available, PhysicsNames, false);
            rt.Recs["animationMs"] = Make(available, AnimationNames, true);
            rt.Recs["scriptsMs"] = Make(available, ScriptNames, true);
            return rt;
        }

        public void Tick(CliJobContext job)
        {
            double now = EditorApplication.timeSinceStartup;
            switch (job.Phase)
            {
                case "init":
                    PlayModeHelper.SetStartScene(job, CliArgs.Str(job.Args, "scenePath"));
                    PlayModeHelper.Enter(job);
                    return;
                case "entering":
                    if (PlayModeHelper.CheckEnterFailed(job)) return;
                    if (!PlayModeHelper.IsSettled(job)) return;
                    job.State["warmupUntil"] = now + JUtil.Double(job.State["warmup"], 1.5);
                    job.Phase = "warmup";
                    job.Save();
                    return;
                case "warmup":
                    if (!EditorApplication.isPlaying)
                    {
                        Cleanup(job);
                        job.Fail("play mode ended during warm-up");
                        return;
                    }
                    if (now < JUtil.Double(job.State["warmupUntil"], 0)) return;
                    StartCapture(job, now);
                    return;
                case "capturing":
                    Capture(job, now);
                    return;
                case "exiting":
                    if (!PlayModeHelper.IsStopped) return;
                    PlayModeHelper.RestoreStartScene(job);
                    job.Complete(job.State["result"]);
                    return;
                default:
                    job.Fail("unexpected phase " + job.Phase);
                    return;
            }
        }

        public void Abort(CliJobContext job, string reason)
        {
            Cleanup(job);
            if (EditorApplication.isPlaying) EditorApplication.ExitPlaymode();
        }

        static void Cleanup(CliJobContext job)
        {
            if (s_runtime.TryGetValue(job.Id, out Runtime rt)) rt.Dispose();
            s_runtime.Remove(job.Id);
            PlayModeHelper.RestoreStartScene(job);
        }

        static void StartCapture(CliJobContext job, double now)
        {
            if (s_runtime.TryGetValue(job.Id, out Runtime old)) old.Dispose();
            s_runtime[job.Id] = Start();
            job.State["captureUntil"] = now + JUtil.Double(job.State["seconds"], 5);
            job.Phase = "capturing";
            job.Save();
        }

        static void Capture(CliJobContext job, double now)
        {
            if (!EditorApplication.isPlaying)
            {
                Cleanup(job);
                job.Fail("play mode ended during the capture");
                return;
            }
            if (!s_runtime.TryGetValue(job.Id, out Runtime rt))
            {
                // a domain reload dropped the native recorders: restart the window
                StartCapture(job, now);
                return;
            }
            if (Time.frameCount != rt.LastFrame)
            {
                bool first = rt.LastFrame < 0;
                rt.LastFrame = Time.frameCount;
                if (!first)
                {
                    if (rt.MainThread.Valid && rt.MainThread.LastValue > 0)
                    {
                        rt.FrameMs.Add(rt.MainThread.LastValue / 1e6);
                        rt.MarkerFrames++;
                    }
                    else
                    {
                        rt.FrameMs.Add(Time.unscaledDeltaTime * 1000.0);
                    }
                    foreach (Rec r in rt.Recs.Values) r.Sample();
                }
            }
            if (now < JUtil.Double(job.State["captureUntil"], 0)) return;
            job.State["result"] = Result(job, rt);
            rt.Dispose();
            s_runtime.Remove(job.Id);
            PlayModeHelper.Exit(job);
        }

        static readonly Dictionary<Type, bool> s_hasUpdate = new Dictionary<Type, bool>();

        static bool HasUpdate(Type t)
        {
            if (s_hasUpdate.TryGetValue(t, out bool v)) return v;
            const BindingFlags F = BindingFlags.Instance | BindingFlags.Public | BindingFlags.NonPublic;
            v = t.GetMethod("Update", F, null, Type.EmptyTypes, null) != null
                || t.GetMethod("FixedUpdate", F, null, Type.EmptyTypes, null) != null
                || t.GetMethod("LateUpdate", F, null, Type.EmptyTypes, null) != null;
            s_hasUpdate[t] = v;
            return v;
        }

        static JArray UpdateTypes()
        {
            var counts = new Dictionary<string, int>();
            for (int i = 0; i < SceneManager.sceneCount; i++)
            {
                Scene s = SceneManager.GetSceneAt(i);
                if (!s.isLoaded) continue;
                foreach (GameObject root in s.GetRootGameObjects())
                {
                    foreach (MonoBehaviour mb in root.GetComponentsInChildren<MonoBehaviour>(false))
                    {
                        if (mb == null || !mb.isActiveAndEnabled) continue;
                        Type t = mb.GetType();
                        if (!HasUpdate(t)) continue;
                        counts.TryGetValue(t.Name, out int n);
                        counts[t.Name] = n + 1;
                    }
                }
            }
            var arr = new JArray();
            foreach (KeyValuePair<string, int> kv in counts.OrderByDescending(k => k.Value).Take(30))
                arr.Add(new JObject { ["typeName"] = kv.Key, ["count"] = kv.Value });
            return arr;
        }

        static JObject Result(CliJobContext job, Runtime rt)
        {
            var markers = new JArray();
            if (rt.MainThread.Valid) markers.Add("Main Thread");
            var o = new JObject
            {
                ["frames"] = rt.FrameMs.Count,
                ["scenePath"] = CliArgs.Str(job.Args, "scenePath") ?? "",
                ["frameTimeMs"] = Distribution(rt.FrameMs),
                ["framesOverBudget"] = rt.FrameMs.Count(ms => ms > FrameBudgetMs),
                ["updateTypes"] = UpdateTypes(),
            };
            foreach (KeyValuePair<string, Rec> kv in rt.Recs)
            {
                Rec r = kv.Value;
                if (r.Values.Count == 0) { o[kv.Key] = null; continue; }
                markers.Add(r.Names);
                o[kv.Key] = kv.Key == "renderThreadMs" ? Distribution(r.Values) : AvgMax(r.Values);
            }
            o["markers"] = markers;
            return o;
        }

        static JObject Distribution(List<double> values)
        {
            if (values.Count == 0) return new JObject { ["avg"] = 0, ["p50"] = 0, ["p95"] = 0, ["p99"] = 0, ["max"] = 0 };
            List<double> s = values.OrderBy(v => v).ToList();
            double P(double q) => s[Math.Min(s.Count - 1, (int)Math.Round((s.Count - 1) * q))];
            return new JObject
            {
                ["avg"] = Math.Round(s.Average(), 3),
                ["p50"] = Math.Round(P(0.5), 3),
                ["p95"] = Math.Round(P(0.95), 3),
                ["p99"] = Math.Round(P(0.99), 3),
                ["max"] = Math.Round(s[s.Count - 1], 3),
            };
        }

        static JObject AvgMax(List<double> values)
        {
            return new JObject { ["avg"] = Math.Round(values.Average(), 3), ["max"] = Math.Round(values.Max(), 3) };
        }
    }
}
