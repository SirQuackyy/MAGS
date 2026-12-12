using System;
using System.Collections;
using System.Collections.Generic;
using System.IO;
using System.Reflection;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>golden_capture</c> (0.8.0): deterministic screenshots for golden-image regression tests.
    /// Each view is rendered from a temporary camera (a copy of a scene camera, or a pose) at every
    /// requested resolution into <c>out/&lt;view&gt;@&lt;w&gt;x&lt;h&gt;.png</c>. Determinism: a fixed
    /// <c>Random</c> seed, optional quality level, no MSAA / dynamic resolution, URP post AA and
    /// dithering off, listed volume overrides (motion blur, film grain …) disabled for the capture,
    /// warm-up renders. Edit Mode renders the scene as saved; Play Mode enters it, waits
    /// <c>warmupFrames</c> at a fixed 60 fps <c>captureDeltaTime</c>, captures, exits. Nothing in the
    /// scene is modified: the camera is temporary and every changed setting is restored.
    /// </summary>
    internal static class GoldenCaptureCommand
    {
        public const int MaxViews = 64;
        public const int MaxResolutions = 8;
        public const int MaxSide = 8192;

        [CliCommand("golden_capture", Exclusive = true,
            Description = "Golden-image regression: render named views (scene camera copies or poses) of a scene at given resolutions to PNGs deterministically (Edit Mode, or Play Mode after warm-up frames).")]
        public static object Run(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode before a golden capture");
            string scene = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "scene"));
            if (AssetDatabase.LoadAssetAtPath<SceneAsset>(scene) == null) throw new CliException("scene not found: " + scene);
            JArray views = ValidateViews(args["views"] as JArray);
            JArray resolutions = ValidateResolutions(args["resolutions"] as JArray);
            string id = Bridge.CurrentRequestId;
            if (!BridgeRequest.IsSafeId(id)) id = Guid.NewGuid().ToString("N");
            string outDir = ProjectPaths.FullUnderProject(CliArgs.Str(args, "out", "Library/AgentBridge/golden/" + id));
            JObject settings = args["settings"] as JObject ?? new JObject();
            string mode = CliArgs.Str(args, "mode", "edit");
            if (mode != "edit" && mode != "play") throw new CliException("mode must be edit or play");
            if (mode == "play")
            {
                return CliAsync.Start<GoldenPlayJob>(new JObject
                {
                    ["phase"] = "init",
                    ["scene"] = scene,
                    ["views"] = views,
                    ["resolutions"] = resolutions,
                    ["outDir"] = outDir,
                    ["settings"] = settings,
                });
            }
            SceneHandle handle = SceneHandle.Open(scene);
            try
            {
                return Capture(handle.Scene, views, resolutions, outDir, settings, "edit");
            }
            finally
            {
                handle.Dispose();
            }
        }

        static JArray ValidateViews(JArray views)
        {
            if (views == null || views.Count == 0) throw new CliException("views: at least one view is required");
            if (views.Count > MaxViews) throw new CliException("at most " + MaxViews + " views per capture");
            var names = new HashSet<string>(StringComparer.Ordinal);
            foreach (JToken t in views)
            {
                if (!(t is JObject v)) throw new CliException("views must be objects");
                string name = (string)v["name"];
                if (string.IsNullOrEmpty(name) || name.Length > 64) throw new CliException("every view needs a name (≤ 64 chars)");
                foreach (char c in name)
                {
                    if (!(char.IsLetterOrDigit(c) || c == '-' || c == '_')) throw new CliException("view names may use letters, digits, - and _: " + name);
                }
                if (!names.Add(name)) throw new CliException("duplicate view name: " + name);
                if (string.IsNullOrEmpty((string)v["camera"]) && !(v["position"] is JArray))
                    throw new CliException("view '" + name + "' needs a camera (hierarchy path) or a position");
            }
            return views;
        }

        static JArray ValidateResolutions(JArray res)
        {
            if (res == null || res.Count == 0) throw new CliException("resolutions: at least one [width, height] is required");
            if (res.Count > MaxResolutions) throw new CliException("at most " + MaxResolutions + " resolutions");
            foreach (JToken t in res)
            {
                if (!(t is JArray a) || a.Count != 2) throw new CliException("resolutions must be [width, height] pairs");
                int w = JUtil.Int(a[0], 0), h = JUtil.Int(a[1], 0);
                if (w < 16 || h < 16 || w > MaxSide || h > MaxSide) throw new CliException("resolution out of range (16.." + MaxSide + "): " + w + "x" + h);
            }
            return res;
        }

        internal static JObject Capture(Scene scene, JArray views, JArray resolutions, string outDir, JObject settings, string mode)
        {
            Directory.CreateDirectory(outDir);
            var captures = new JArray();
            var warnings = new JArray();
            int warmup = Math.Max(0, Math.Min(120, JUtil.Int(settings["warmupFrames"], 3)));
            int seed = JUtil.Int(settings["seed"], 1234);
            using (GoldenDeterminism.Apply(settings, warnings))
            {
                foreach (JToken vt in views)
                {
                    var view = (JObject)vt;
                    string name = (string)view["name"];
                    GameObject go = null;
                    try
                    {
                        go = new GameObject("__StudioGoldenCamera") { hideFlags = HideFlags.HideAndDontSave };
                        Camera cam = go.AddComponent<Camera>();
                        if (!SetUpCamera(cam, scene, view, settings, warnings))
                        {
                            captures.Add(new JObject { ["view"] = name, ["error"] = "camera '" + (string)view["camera"] + "' not found in " + scene.path });
                            continue;
                        }
                        foreach (JToken rt in resolutions)
                        {
                            int w = JUtil.Int(rt[0], 1280), h = JUtil.Int(rt[1], 720);
                            string path = Path.Combine(outDir, name + "@" + w + "x" + h + ".png");
                            AtomicFile.TryDelete(path);
                            cam.aspect = (float)w / h;
                            for (int i = 0; i < warmup; i++)
                            {
                                UnityEngine.Random.InitState(seed);
                                RenderDiscard(cam, w, h);
                            }
                            UnityEngine.Random.InitState(seed);
                            ScreenshotCommand.RenderToPng(cam, w, h, path);
                            captures.Add(new JObject
                            {
                                ["view"] = name,
                                ["width"] = w,
                                ["height"] = h,
                                ["path"] = Path.GetFullPath(path).Replace('\\', '/'),
                            });
                        }
                    }
                    finally
                    {
                        if (go != null) UnityEngine.Object.DestroyImmediate(go);
                    }
                }
            }
            return new JObject
            {
                ["scene"] = scene.path,
                ["mode"] = mode,
                ["outDir"] = Path.GetFullPath(outDir).Replace('\\', '/'),
                ["captures"] = captures,
                ["warnings"] = warnings,
                ["unityVersion"] = Application.unityVersion,
                ["renderPipeline"] = UnityEngine.Rendering.GraphicsSettings.currentRenderPipeline != null
                    ? UnityEngine.Rendering.GraphicsSettings.currentRenderPipeline.GetType().Name
                    : "Built-in",
                ["graphicsDevice"] = SystemInfo.graphicsDeviceType.ToString(),
            };
        }

        static void RenderDiscard(Camera cam, int w, int h)
        {
            RenderTexture rt = RenderTexture.GetTemporary(w, h, 24, RenderTextureFormat.ARGB32, RenderTextureReadWrite.sRGB);
            RenderTexture prev = cam.targetTexture;
            try
            {
                cam.targetTexture = rt;
                cam.Render();
            }
            finally
            {
                cam.targetTexture = prev;
                RenderTexture.ReleaseTemporary(rt);
            }
        }

        /// <summary>Copies the named scene camera (or applies a pose) onto <paramref name="cam"/>.</summary>
        static bool SetUpCamera(Camera cam, Scene scene, JObject view, JObject settings, JArray warnings)
        {
            cam.enabled = false;
            string camPath = (string)view["camera"];
            Camera template = null;
            if (!string.IsNullOrEmpty(camPath))
            {
                GameObject found = SceneContainer.ForScene(scene).FindOrNull(camPath);
                if (found == null) return false;
                template = found.GetComponent<Camera>();
                if (template == null)
                {
                    warnings.Add("'" + camPath + "' has no Camera component; using its transform with default camera settings");
                }
                else
                {
                    cam.CopyFrom(template);
                    cam.targetTexture = null;
                }
                cam.transform.SetPositionAndRotation(found.transform.position, found.transform.rotation);
            }
            if (view["position"] is JArray p && p.Count == 3)
                cam.transform.position = new Vector3((float)JUtil.Double(p[0], 0), (float)JUtil.Double(p[1], 0), (float)JUtil.Double(p[2], 0));
            if (view["rotation"] is JArray r && r.Count == 3)
                cam.transform.rotation = Quaternion.Euler((float)JUtil.Double(r[0], 0), (float)JUtil.Double(r[1], 0), (float)JUtil.Double(r[2], 0));
            if (view["fov"] != null && !JUtil.IsNull(view["fov"])) cam.fieldOfView = Mathf.Clamp((float)JUtil.Double(view["fov"], 60), 1f, 179f);
            if (view["orthographicSize"] != null && !JUtil.IsNull(view["orthographicSize"]))
            {
                cam.orthographic = true;
                cam.orthographicSize = Mathf.Max(0.01f, (float)JUtil.Double(view["orthographicSize"], 5));
            }
            cam.allowDynamicResolution = false;
            bool aa = JUtil.Bool(settings["antialiasing"], false);
            cam.allowMSAA = aa;
            if (SceneManager.sceneCount > 1 && !EditorApplication.isPlaying) cam.scene = scene;
            ConfigureUrp(cam, template, aa, JUtil.Bool(settings["postProcessing"], true));
            return true;
        }

        /// <summary>URP camera data by reflection (no package dependency): post AA and dithering off.</summary>
        static void ConfigureUrp(Camera cam, Camera template, bool aa, bool post)
        {
            Type t = GoldenDeterminism.FindType("UnityEngine.Rendering.Universal.UniversalAdditionalCameraData");
            if (t == null) return;
            Component data = cam.GetComponent(t);
            if (data == null) data = cam.gameObject.AddComponent(t);
            Component src = template != null ? template.GetComponent(t) : null;
            bool renderPost = post && (src == null || GetBool(src, "renderPostProcessing", true));
            SetProperty(data, "renderPostProcessing", renderPost);
            SetProperty(data, "dithering", false);
            if (!aa)
            {
                PropertyInfo prop = t.GetProperty("antialiasing", BindingFlags.Public | BindingFlags.Instance);
                if (prop != null && prop.CanWrite && prop.PropertyType.IsEnum) prop.SetValue(data, Enum.ToObject(prop.PropertyType, 0));
            }
        }

        static bool GetBool(object o, string name, bool fallback)
        {
            PropertyInfo p = o.GetType().GetProperty(name, BindingFlags.Public | BindingFlags.Instance);
            return p != null && p.PropertyType == typeof(bool) ? (bool)p.GetValue(o) : fallback;
        }

        static void SetProperty(object o, string name, bool value)
        {
            PropertyInfo p = o.GetType().GetProperty(name, BindingFlags.Public | BindingFlags.Instance);
            if (p != null && p.CanWrite && p.PropertyType == typeof(bool)) p.SetValue(o, value);
        }
    }

    /// <summary>
    /// Settings that make captures repeatable; <see cref="Dispose"/> restores everything: the
    /// quality level, <c>Random</c> state and every volume override that was switched off.
    /// </summary>
    internal sealed class GoldenDeterminism : IDisposable
    {
        static readonly string[] DefaultDisabled = { "MotionBlur", "FilmGrain" };

        readonly List<KeyValuePair<object, FieldInfo>> m_disabled = new List<KeyValuePair<object, FieldInfo>>();
        int m_prevQuality = -1;
        UnityEngine.Random.State m_random;

        public static GoldenDeterminism Apply(JObject settings, JArray warnings)
        {
            var d = new GoldenDeterminism { m_random = UnityEngine.Random.state };
            string quality = (string)settings["quality"];
            if (!string.IsNullOrEmpty(quality))
            {
                int index = Array.IndexOf(QualitySettings.names, quality);
                if (index < 0)
                {
                    warnings.Add("quality level '" + quality + "' not found (" + string.Join(", ", QualitySettings.names) + ")");
                }
                else if (index != QualitySettings.GetQualityLevel())
                {
                    d.m_prevQuality = QualitySettings.GetQualityLevel();
                    QualitySettings.SetQualityLevel(index, true);
                }
            }
            var names = new HashSet<string>(StringComparer.Ordinal);
            if (settings["disableEffects"] is JArray list)
            {
                foreach (JToken n in list)
                {
                    if (n.Type == JTokenType.String) names.Add((string)n);
                }
            }
            else
            {
                foreach (string n in DefaultDisabled) names.Add(n);
            }
            if (names.Count > 0) d.DisableVolumeOverrides(names);
            return d;
        }

        void DisableVolumeOverrides(HashSet<string> names)
        {
            Type volumeType = FindType("UnityEngine.Rendering.Volume");
            if (volumeType == null) return;
            PropertyInfo shared = volumeType.GetProperty("sharedProfile", BindingFlags.Public | BindingFlags.Instance);
            if (shared == null) return;
            var seenProfiles = new HashSet<object>();
            for (int s = 0; s < SceneManager.sceneCount; s++)
            {
                Scene scene = SceneManager.GetSceneAt(s);
                if (!scene.isLoaded) continue;
                foreach (GameObject root in scene.GetRootGameObjects())
                {
                    foreach (Component volume in root.GetComponentsInChildren(volumeType, true))
                    {
                        object profile = shared.GetValue(volume);
                        if (profile == null || !seenProfiles.Add(profile)) continue;
                        FieldInfo componentsField = profile.GetType().GetField("components", BindingFlags.Public | BindingFlags.Instance);
                        if (!(componentsField?.GetValue(profile) is IList components)) continue;
                        foreach (object c in components)
                        {
                            if (c == null || !names.Contains(c.GetType().Name)) continue;
                            FieldInfo active = c.GetType().GetField("active", BindingFlags.Public | BindingFlags.Instance);
                            if (active == null || active.FieldType != typeof(bool) || !(bool)active.GetValue(c)) continue;
                            active.SetValue(c, false);
                            m_disabled.Add(new KeyValuePair<object, FieldInfo>(c, active));
                        }
                    }
                }
            }
        }

        public void Dispose()
        {
            foreach (KeyValuePair<object, FieldInfo> kv in m_disabled)
            {
                try
                {
                    kv.Value.SetValue(kv.Key, true);
                }
                catch (Exception)
                {
                    // the profile was unloaded; nothing to restore
                }
            }
            m_disabled.Clear();
            if (m_prevQuality >= 0) QualitySettings.SetQualityLevel(m_prevQuality, true);
            UnityEngine.Random.state = m_random;
        }

        internal static Type FindType(string fullName)
        {
            foreach (Assembly a in AppDomain.CurrentDomain.GetAssemblies())
            {
                Type t = a.GetType(fullName, false);
                if (t != null) return t;
            }
            return null;
        }
    }

    /// <summary>Play Mode variant: enter, warm up at a fixed timestep, capture every view, exit.</summary>
    internal sealed class GoldenPlayJob : ICliJob
    {
        public void Tick(CliJobContext job)
        {
            switch (job.Phase)
            {
                case "init":
                    PlayModeHelper.SetStartScene(job, (string)job.State["scene"]);
                    PlayModeHelper.Enter(job);
                    return;
                case "entering":
                    if (PlayModeHelper.CheckEnterFailed(job)) return;
                    if (!PlayModeHelper.IsSettled(job)) return;
                    UnityEngine.Random.InitState(JUtil.Int(((JObject)job.State["settings"])["seed"], 1234));
                    job.State["prevCaptureDelta"] = Time.captureDeltaTime;
                    Time.captureDeltaTime = 1f / 60f;
                    job.State["warmupStartFrame"] = Time.frameCount;
                    job.Phase = "warmup";
                    return;
                case "warmup":
                {
                    if (!EditorApplication.isPlaying)
                    {
                        PlayModeHelper.RestoreStartScene(job);
                        job.Fail("play mode ended before the golden capture");
                        return;
                    }
                    var settings = (JObject)job.State["settings"];
                    int warmup = Math.Max(1, Math.Min(600, JUtil.Int(settings["warmupFrames"], 30)));
                    if (Time.frameCount - JUtil.Int(job.State["warmupStartFrame"], Time.frameCount) < warmup) return;
                    try
                    {
                        // warm-up already happened in play; one extra render per view is enough
                        var s = (JObject)settings.DeepClone();
                        s["warmupFrames"] = 1;
                        job.State["result"] = GoldenCaptureCommand.Capture(SceneManager.GetActiveScene(), (JArray)job.State["views"],
                            (JArray)job.State["resolutions"], (string)job.State["outDir"], s, "play");
                    }
                    catch (Exception e)
                    {
                        job.State["error"] = e.Message;
                    }
                    Time.captureDeltaTime = (float)JUtil.Double(job.State["prevCaptureDelta"], 0);
                    PlayModeHelper.Exit(job);
                    return;
                }
                case "exiting":
                    if (!PlayModeHelper.IsStopped) return;
                    PlayModeHelper.RestoreStartScene(job);
                    if (!JUtil.IsNull(job.State["error"])) job.Fail("golden capture failed: " + (string)job.State["error"]);
                    else job.Complete(job.State["result"]);
                    return;
                default:
                    job.Fail("unexpected phase " + job.Phase);
                    return;
            }
        }

        public void Abort(CliJobContext job, string reason)
        {
            if (!JUtil.IsNull(job.State["prevCaptureDelta"])) Time.captureDeltaTime = (float)JUtil.Double(job.State["prevCaptureDelta"], 0);
            if (EditorApplication.isPlaying) EditorApplication.ExitPlaymode();
            PlayModeHelper.RestoreStartScene(job);
        }
    }
}
