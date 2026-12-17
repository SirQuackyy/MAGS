using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Lighting &amp; post-processing assistant (0.8.0): <c>lighting_apply</c> (sun, ambient, fog,
    /// reflections, a URP global Volume + VolumeProfile), <c>lighting_probes</c> (light-probe grid
    /// ray-cast onto floors + reflection probes), <c>lighting_bake</c> (async
    /// Lightmapping.BakeAsync with a LightingSettings asset), <c>lighting_bake_status</c> and
    /// <c>lighting_snapshot</c> (main camera + orbit renders, light list). The studio computes the
    /// plans (studio-core <c>lighting.rs</c>); these commands only execute them.
    /// </summary>
    internal static partial class LightingCommands
    {
        internal const string ProbesName = "Studio Light Probes";
        internal const string ReflectionRootName = "Studio Reflection Probes";
        const string ProfileDir = "Assets/_Project/Lighting";

        // ------------------------------------------------------------------ helpers

        internal static Color Col(JToken t, Color fallback)
        {
            if (t is JArray a && a.Count >= 3)
            {
                float alpha = a.Count > 3 ? (float)JUtil.Double(a[3], 1) : 1f;
                return new Color((float)JUtil.Double(a[0], fallback.r), (float)JUtil.Double(a[1], fallback.g), (float)JUtil.Double(a[2], fallback.b), alpha);
            }
            return fallback;
        }

        static JArray Arr(Color c) => new JArray(Math.Round(c.r, 4), Math.Round(c.g, 4), Math.Round(c.b, 4), Math.Round(c.a, 4));

        static JArray V3(Vector3 v) => new JArray(Math.Round(v.x, 3), Math.Round(v.y, 3), Math.Round(v.z, 3));

        /// <summary>The active scene, or <c>scenePath</c> opened as the single scene (refuses to drop unsaved edits elsewhere).</summary>
        internal static Scene ResolveScene(JObject args)
        {
            string scenePath = CliArgs.Str(args, "scenePath");
            if (string.IsNullOrEmpty(scenePath)) return SceneManager.GetActiveScene();
            scenePath = ProjectPaths.NormalizeAssetPath(scenePath);
            if (!scenePath.EndsWith(".unity", StringComparison.OrdinalIgnoreCase)) throw new CliException("scenePath must end with .unity");
            if (SceneManager.GetActiveScene().path == scenePath) return SceneManager.GetActiveScene();
            if (!File.Exists(ProjectPaths.Full(scenePath))) throw new CliException("scene not found: " + scenePath);
            for (int i = 0; i < SceneManager.sceneCount; i++)
            {
                Scene open = SceneManager.GetSceneAt(i);
                if (open.isDirty && open.path != scenePath && !CliArgs.Bool(args, "force", false))
                    throw new CliException($"scene '{(string.IsNullOrEmpty(open.path) ? open.name : open.path)}' has unsaved changes; save it first or pass force:true");
            }
            return EditorSceneManager.OpenScene(scenePath, OpenSceneMode.Single);
        }

        internal static List<T> SceneComponents<T>(Scene scene) where T : Component
        {
            var list = new List<T>();
            foreach (GameObject root in scene.GetRootGameObjects()) list.AddRange(root.GetComponentsInChildren<T>(true));
            return list;
        }

        static GameObject FindRoot(Scene scene, string name)
        {
            foreach (GameObject go in scene.GetRootGameObjects())
            {
                if (go.name == name) return go;
            }
            return null;
        }

        internal static Camera MainCamera(Scene scene)
        {
            foreach (Camera c in SceneComponents<Camera>(scene))
            {
                if (c.enabled && c.gameObject.activeInHierarchy && c.CompareTag("MainCamera")) return c;
            }
            foreach (Camera c in SceneComponents<Camera>(scene))
            {
                if (c.enabled && c.gameObject.activeInHierarchy && c.hideFlags == HideFlags.None) return c;
            }
            return null;
        }

        static bool SkipRenderer(Renderer r)
        {
            if (!r.enabled || !r.gameObject.activeInHierarchy) return true;
            if (r is ParticleSystemRenderer || r is TrailRenderer || r is LineRenderer || r is BillboardRenderer) return true;
            return r.bounds.size.sqrMagnitude <= 0f;
        }

        /// <summary>Union of collider bounds (or renderer bounds when there are no colliders).</summary>
        internal static bool SceneBounds(Scene scene, out Bounds bounds, out int colliders, out int renderers)
        {
            bounds = new Bounds();
            bool any = false;
            colliders = 0;
            renderers = 0;
            foreach (Collider c in SceneComponents<Collider>(scene))
            {
                if (!c.enabled || !c.gameObject.activeInHierarchy || c.isTrigger) continue;
                colliders++;
                if (!any) { bounds = c.bounds; any = true; }
                else bounds.Encapsulate(c.bounds);
            }
            foreach (Renderer r in SceneComponents<Renderer>(scene))
            {
                if (SkipRenderer(r)) continue;
                renderers++;
                if (colliders > 0) continue;
                if (!any) { bounds = r.bounds; any = true; }
                else bounds.Encapsulate(r.bounds);
            }
            return any;
        }

        static JObject BoundsJson(Bounds b) => new JObject { ["min"] = V3(b.min), ["max"] = V3(b.max) };

        static JObject CaptureRenderSettings(bool exact = false)
        {
            JArray ColorValue(Color c) => exact ? new JArray(c.r, c.g, c.b, c.a) : Arr(c);
            return new JObject
            {
                ["ambientMode"] = RenderSettings.ambientMode.ToString(),
                ["ambientSky"] = ColorValue(RenderSettings.ambientSkyColor),
                ["ambientEquator"] = ColorValue(RenderSettings.ambientEquatorColor),
                ["ambientGround"] = ColorValue(RenderSettings.ambientGroundColor),
                ["ambientIntensity"] = RenderSettings.ambientIntensity,
                ["fog"] = RenderSettings.fog,
                ["fogMode"] = RenderSettings.fogMode.ToString(),
                ["fogColor"] = ColorValue(RenderSettings.fogColor),
                ["fogDensity"] = RenderSettings.fogDensity,
                ["fogStart"] = RenderSettings.fogStartDistance,
                ["fogEnd"] = RenderSettings.fogEndDistance,
                ["reflectionIntensity"] = RenderSettings.reflectionIntensity,
                ["reflectionBounces"] = RenderSettings.reflectionBounces,
            };
        }

        static void RestoreRenderSettings(JObject p)
        {
            if (Enum.TryParse((string)p["ambientMode"] ?? "", out AmbientMode am)) RenderSettings.ambientMode = am;
            RenderSettings.ambientSkyColor = Col(p["ambientSky"], RenderSettings.ambientSkyColor);
            RenderSettings.ambientEquatorColor = Col(p["ambientEquator"], RenderSettings.ambientEquatorColor);
            RenderSettings.ambientGroundColor = Col(p["ambientGround"], RenderSettings.ambientGroundColor);
            RenderSettings.ambientIntensity = (float)JUtil.Double(p["ambientIntensity"], RenderSettings.ambientIntensity);
            RenderSettings.fog = JUtil.Bool(p["fog"], RenderSettings.fog);
            if (Enum.TryParse((string)p["fogMode"] ?? "", out FogMode fm)) RenderSettings.fogMode = fm;
            RenderSettings.fogColor = Col(p["fogColor"], RenderSettings.fogColor);
            RenderSettings.fogDensity = (float)JUtil.Double(p["fogDensity"], RenderSettings.fogDensity);
            RenderSettings.fogStartDistance = (float)JUtil.Double(p["fogStart"], RenderSettings.fogStartDistance);
            RenderSettings.fogEndDistance = (float)JUtil.Double(p["fogEnd"], RenderSettings.fogEndDistance);
            RenderSettings.reflectionIntensity = (float)JUtil.Double(p["reflectionIntensity"], RenderSettings.reflectionIntensity);
            RenderSettings.reflectionBounces = Math.Max(1, Math.Min(5, JUtil.Int(p["reflectionBounces"], RenderSettings.reflectionBounces)));
        }

        static bool SaveScene(Scene scene, JObject args, JArray assets)
        {
            EditorSceneManager.MarkSceneDirty(scene);
            if (!CliArgs.Bool(args, "save", true) || string.IsNullOrEmpty(scene.path)) return false;
            bool saved = EditorSceneManager.SaveScene(scene);
            if (saved) assets.Add(scene.path);
            return saved;
        }

        // ------------------------------------------------------------------ apply

        [CliCommand("lighting_apply",
            Description = "Apply a studio lighting plan: directional sun, ambient, fog, reflections and (URP) a global Volume profile; or restore previous RenderSettings.")]
        public static object Apply(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode before changing lighting");
            Scene scene = ResolveScene(args);
            var assets = new JArray();
            var warnings = new JArray();
            JObject previous = CaptureRenderSettings();
            if (args["restore"] is JObject restore)
            {
                RestoreRenderSettings(restore);
                DynamicGI.UpdateEnvironment();
                bool savedR = SaveScene(scene, args, assets);
                return new JObject { ["scene"] = scene.path, ["restored"] = true, ["previous"] = previous, ["saved"] = savedR, ["assets"] = assets };
            }

            var volumeSpec = args["volume"] as JObject;
            var volumeRoot = OwnedVolume(scene, volumeSpec);
            var isolatedProfile = PrepareProfile(scene, volumeSpec);
            JObject sunResult = null;
            if (args["sun"] is JObject sun) sunResult = ApplySun(scene, sun);

            if (args["ambient"] is JObject amb)
            {
                string mode = (string)amb["mode"] ?? "trilight";
                switch (mode)
                {
                    case "skybox":
                        RenderSettings.ambientMode = AmbientMode.Skybox;
                        RenderSettings.ambientIntensity = Mathf.Clamp((float)JUtil.Double(amb["intensity"], 1), 0f, 8f);
                        if (RenderSettings.skybox == null) warnings.Add("ambient mode skybox but the scene has no skybox material; ambient may be black");
                        break;
                    case "flat":
                        RenderSettings.ambientMode = AmbientMode.Flat;
                        RenderSettings.ambientSkyColor = Col(amb["color"], RenderSettings.ambientSkyColor);
                        break;
                    default:
                        RenderSettings.ambientMode = AmbientMode.Trilight;
                        RenderSettings.ambientSkyColor = Col(amb["sky"], RenderSettings.ambientSkyColor);
                        RenderSettings.ambientEquatorColor = Col(amb["equator"], RenderSettings.ambientEquatorColor);
                        RenderSettings.ambientGroundColor = Col(amb["ground"], RenderSettings.ambientGroundColor);
                        break;
                }
            }

            if (args["fog"] is JObject fog)
            {
                RenderSettings.fog = JUtil.Bool(fog["enabled"], false);
                switch ((string)fog["mode"] ?? "exponentialSquared")
                {
                    case "linear": RenderSettings.fogMode = FogMode.Linear; break;
                    case "exponential": RenderSettings.fogMode = FogMode.Exponential; break;
                    default: RenderSettings.fogMode = FogMode.ExponentialSquared; break;
                }
                RenderSettings.fogColor = Col(fog["color"], RenderSettings.fogColor);
                RenderSettings.fogDensity = Mathf.Clamp((float)JUtil.Double(fog["density"], 0.01), 0f, 1f);
                RenderSettings.fogStartDistance = Mathf.Max(0f, (float)JUtil.Double(fog["start"], 0));
                RenderSettings.fogEndDistance = Mathf.Max(RenderSettings.fogStartDistance + 0.01f, (float)JUtil.Double(fog["end"], 300));
            }

            if (args["reflection"] is JObject refl)
            {
                RenderSettings.reflectionIntensity = Mathf.Clamp((float)JUtil.Double(refl["intensity"], 1), 0f, 5f);
                RenderSettings.reflectionBounces = Math.Max(1, Math.Min(5, JUtil.Int(refl["bounces"], 1)));
            }

            JObject volume = ApplyVolume(scene, volumeSpec, assets, warnings, isolatedProfile, volumeRoot, out var verifyVolume);
            DynamicGI.UpdateEnvironment();
            // RecordObject normally flushes at end of frame. The Camera's
            // URP post switch is the last edit, after the profile save. Let
            // its diff land before the one scene save or the next update
            // marks the just-saved scene dirty and blocks guarded restore.
            Undo.FlushUndoRecordObjects();
#if STUDIO_HAS_URP
            if (verifyVolume != null) verifyVolume(VolumeNodes(scene));
#endif
            bool saved = SaveScene(scene, args, assets);
#if STUDIO_HAS_URP
            if (saved && verifyVolume != null) ConfirmVolume(scene, verifyVolume);
#endif
            return new JObject
            {
                ["scene"] = scene.path,
                ["name"] = (string)args["name"],
                ["sun"] = sunResult,
                ["volume"] = volume,
                ["renderSettings"] = CaptureRenderSettings(),
                ["previous"] = previous,
                ["saved"] = saved,
                ["assets"] = assets,
                ["warnings"] = warnings,
                ["undo"] = "Sun light and Volume edits are on the Undo stack; RenderSettings can be restored with lighting_apply {restore: previous}.",
            };
        }

        static JObject ApplySun(Scene scene, JObject sun)
        {
            Light light = RenderSettings.sun != null && RenderSettings.sun.gameObject.scene == scene ? RenderSettings.sun : null;
            if (light == null)
            {
                foreach (Light l in SceneComponents<Light>(scene))
                {
                    if (l.type == LightType.Directional) { light = l; break; }
                }
            }
            bool created = false;
            if (light == null)
            {
                var go = new GameObject("Sun");
                SceneManager.MoveGameObjectToScene(go, scene);
                light = go.AddComponent<Light>();
                light.type = LightType.Directional;
                Undo.RegisterCreatedObjectUndo(go, "Studio lighting sun");
                created = true;
            }
            Undo.RecordObject(light, "Studio lighting sun");
            Undo.RecordObject(light.transform, "Studio lighting sun");
            light.enabled = JUtil.Bool(sun["enabled"], true);
            if (sun["rotation"] is JArray rot && rot.Count >= 2)
                light.transform.rotation = Quaternion.Euler((float)JUtil.Double(rot[0], 50), (float)JUtil.Double(rot[1], -30), rot.Count > 2 ? (float)JUtil.Double(rot[2], 0) : 0f);
            light.color = Col(sun["color"], light.color);
            light.intensity = Mathf.Clamp((float)JUtil.Double(sun["intensity"], 1), 0f, 20f);
            switch ((string)sun["shadows"] ?? "soft")
            {
                case "none": light.shadows = LightShadows.None; break;
                case "hard": light.shadows = LightShadows.Hard; break;
                default: light.shadows = LightShadows.Soft; break;
            }
            light.shadowStrength = Mathf.Clamp01((float)JUtil.Double(sun["shadowStrength"], 0.9));
            RenderSettings.sun = light;
            return new JObject { ["object"] = JsonValue.HierarchyPath(light.transform), ["created"] = created };
        }

        static JObject ApplyVolume(Scene scene, JObject spec, JArray assets, JArray warnings, UnityEngine.Object isolatedProfile,
            GameObject expectedRoot, out Action<GameObject[]> verify)
        {
            verify = null;
            if (spec == null) return null;
#if STUDIO_HAS_URP
            string name = LightingVolumeName;
            GameObject go = OwnedVolume(scene, spec);
            if (!ReferenceEquals(expectedRoot, go)) throw new CliException(VolumeConflict);
            if (!JUtil.Bool(spec["enabled"], true))
            {
                if (go != null) Undo.DestroyObjectImmediate(go);
                return new JObject { ["enabled"] = false };
            }
            var profile = isolatedProfile as VolumeProfile;
            if (!profile) throw new CliException("The new lighting profile is missing.");
            string profilePath = AssetDatabase.GetAssetPath(profile);
            if (go == null)
            {
                go = new GameObject(name);
                SceneManager.MoveGameObjectToScene(go, scene);
                Undo.RegisterCreatedObjectUndo(go, "Studio lighting volume");
            }
            Volume vol = go.GetComponent<Volume>();
            if (vol == null) vol = Undo.AddComponent<Volume>(go);
            Undo.RecordObject(vol, "Studio lighting volume");
            vol.isGlobal = true;
            vol.priority = 10f;
            vol.weight = 1f;
            vol.sharedProfile = profile;
            verify = CaptureLightingWrite(new[] { go });
            Undo.RecordObject(profile, "Studio lighting volume");
            var applied = new JArray();
            if (spec["components"] is JArray comps)
            {
                foreach (JToken t in comps)
                {
                    if (!(t is JObject c)) continue;
                    string typeName = (string)c["type"];
                    Type type = OverrideType(typeName);
                    if (type == null)
                    {
                        warnings.Add("unknown volume override '" + typeName + "'");
                        continue;
                    }
                    VolumeComponent comp;
                    if (!profile.TryGet<VolumeComponent>(type, out comp))
                    {
                        comp = profile.Add(type, false);
                        AssetDatabase.AddObjectToAsset(comp, profile);
                    }
                    Undo.RecordObject(comp, "Studio lighting volume");
                    comp.active = true;
                    int set = 0;
                    if (c["params"] is JObject ps)
                    {
                        foreach (KeyValuePair<string, JToken> kv in ps)
                        {
                            if (SetParam(comp, kv.Key, kv.Value, warnings)) set++;
                        }
                    }
                    EditorUtility.SetDirty(comp);
                    applied.Add(typeName + " (" + set + ")");
                }
            }
            EditorUtility.SetDirty(profile);
            // Keep the profile and override diffs on the saved side of
            // the boundary too. Never save other dirty assets here.
            Undo.FlushUndoRecordObjects();
            AssetDatabase.SaveAssetIfDirty(profile);
            assets.Add(profilePath);
            bool cameraPost = false;
            Camera main = MainCamera(scene);
            if (main != null)
            {
                var data = UnityEngine.Rendering.Universal.CameraExtensions.GetUniversalAdditionalCameraData(main);
                if (data != null)
                {
                    if (!data.renderPostProcessing)
                    {
                        Undo.RecordObject(data, "Studio lighting volume");
                        data.renderPostProcessing = true;
                    }
                    cameraPost = true;
                }
            }
            else
            {
                warnings.Add("no camera in the scene: enable Post Processing on your camera to see the volume");
            }
            string rendererPost = RendererPostData(main);
            if (rendererPost == "missing")
                warnings.Add("The main camera's URP renderer has no Post Process Data. Assign it in Unity to see post effects.");
            else if (rendererPost == "tileOnly")
                warnings.Add("The main camera uses a Tile-Only renderer. Check built-in post-processing support in Unity.");
            return new JObject { ["object"] = name, ["profile"] = profilePath, ["overrides"] = applied,
                ["cameraPostProcessing"] = cameraPost, ["rendererPostData"] = rendererPost };
#else
            warnings.Add("built-in render pipeline: the post-processing volume was skipped (install URP to use the post settings)");
            return new JObject { ["skipped"] = "built-in render pipeline" };
#endif
        }

#if STUDIO_HAS_URP
        static Type OverrideType(string name)
        {
            switch (name)
            {
                case "Bloom": return typeof(UnityEngine.Rendering.Universal.Bloom);
                case "Tonemapping": return typeof(UnityEngine.Rendering.Universal.Tonemapping);
                case "ColorAdjustments": return typeof(UnityEngine.Rendering.Universal.ColorAdjustments);
                case "Vignette": return typeof(UnityEngine.Rendering.Universal.Vignette);
                case "WhiteBalance": return typeof(UnityEngine.Rendering.Universal.WhiteBalance);
                case "LiftGammaGain": return typeof(UnityEngine.Rendering.Universal.LiftGammaGain);
                case "DepthOfField": return typeof(UnityEngine.Rendering.Universal.DepthOfField);
                default: return null;
            }
        }

        static PropertyInfo ValueProperty(Type t)
        {
            PropertyInfo best = null;
            foreach (PropertyInfo p in t.GetProperties(BindingFlags.Public | BindingFlags.Instance))
            {
                if (p.Name != "value" || !p.CanWrite || p.GetIndexParameters().Length > 0) continue;
                if (best == null || best.DeclaringType.IsAssignableFrom(p.DeclaringType)) best = p;
            }
            return best;
        }

        /// <summary>Sets <c>component.field.value</c> (any VolumeParameter&lt;T&gt;) and turns its override on.</summary>
        static bool SetParam(VolumeComponent comp, string field, JToken value, JArray warnings)
        {
            FieldInfo f = comp.GetType().GetField(field, BindingFlags.Public | BindingFlags.Instance);
            if (f == null || !typeof(VolumeParameter).IsAssignableFrom(f.FieldType))
            {
                warnings.Add(comp.GetType().Name + "." + field + " is not a volume parameter in this URP version");
                return false;
            }
            var p = (VolumeParameter)f.GetValue(comp);
            PropertyInfo vp = p == null ? null : ValueProperty(p.GetType());
            if (vp == null)
            {
                warnings.Add(comp.GetType().Name + "." + field + " has no settable value");
                return false;
            }
            if (!TryConvert(value, vp.PropertyType, out object v))
            {
                warnings.Add(comp.GetType().Name + "." + field + ": cannot use " + value.ToString(Newtonsoft.Json.Formatting.None) + " for " + vp.PropertyType.Name);
                return false;
            }
            vp.SetValue(p, v);
            p.overrideState = true;
            return true;
        }
#endif

        internal static bool TryConvert(JToken v, Type t, out object result)
        {
            result = null;
            try
            {
                if (t == typeof(float)) { result = (float)JUtil.Double(v, 0); return v.Type == JTokenType.Float || v.Type == JTokenType.Integer; }
                if (t == typeof(int)) { result = (int)Math.Round(JUtil.Double(v, 0)); return v.Type == JTokenType.Float || v.Type == JTokenType.Integer; }
                if (t == typeof(bool)) { result = JUtil.Bool(v, false); return v.Type == JTokenType.Boolean; }
                if (t.IsEnum)
                {
                    string s = (string)v;
                    if (string.IsNullOrEmpty(s)) return false;
                    result = Enum.Parse(t, s, true);
                    return true;
                }
                if (v is JArray a)
                {
                    if (t == typeof(Color)) { result = Col(a, Color.white); return a.Count >= 3; }
                    if (t == typeof(Vector2) && a.Count >= 2) { result = new Vector2((float)JUtil.Double(a[0], 0), (float)JUtil.Double(a[1], 0)); return true; }
                    if (t == typeof(Vector3) && a.Count >= 3) { result = new Vector3((float)JUtil.Double(a[0], 0), (float)JUtil.Double(a[1], 0), (float)JUtil.Double(a[2], 0)); return true; }
                    if (t == typeof(Vector4) && a.Count >= 4) { result = new Vector4((float)JUtil.Double(a[0], 0), (float)JUtil.Double(a[1], 0), (float)JUtil.Double(a[2], 0), (float)JUtil.Double(a[3], 0)); return true; }
                }
            }
            catch (ArgumentException)
            {
                return false;
            }
            return false;
        }

        // ------------------------------------------------------------------ probes

        [CliCommand("lighting_probes",
            Description = "Light probes / reflection probes: bounds (scene + room bounds for planning), place (studio probe plan, ray-cast onto floors) or clear.")]
        public static object Probes(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode before placing probes");
            string action = CliArgs.Str(args, "action", "bounds");
            if (action != "bounds") return ManageProbes(args, action);
            Scene scene = ResolveScene(args);
            if (!SceneBounds(scene, out Bounds b, out int cols, out int rends)) throw new CliException("the scene has no colliders or renderers to place probes on");
            var rooms = new JArray();
            foreach (Transform t in SceneComponents<Transform>(scene))
            {
                if (rooms.Count >= 64) break;
                string n = t.name;
                bool isRoom = n.StartsWith("Room", StringComparison.OrdinalIgnoreCase) || n.StartsWith("Area", StringComparison.OrdinalIgnoreCase) || t.tag == "Room";
                if (!isRoom) continue;
                bool any = false;
                var rb = new Bounds();
                foreach (Renderer r in t.GetComponentsInChildren<Renderer>(false))
                {
                    if (SkipRenderer(r)) continue;
                    if (!any) { rb = r.bounds; any = true; }
                    else rb.Encapsulate(r.bounds);
                }
                foreach (Collider c in t.GetComponentsInChildren<Collider>(false))
                {
                    if (!any) { rb = c.bounds; any = true; }
                    else rb.Encapsulate(c.bounds);
                }
                if (any) rooms.Add(BoundsJson(rb));
            }
            return new JObject { ["bounds"] = BoundsJson(b), ["rooms"] = rooms, ["colliders"] = cols, ["renderers"] = rends, ["scene"] = scene.path };
        }

        static JObject Place(Scene scene, JObject args, JArray assets)
        {
            if (!(args["plan"] is JObject plan)) throw new CliException("plan is required (from the studio's probe planner)");
            CheckProbeGrid(plan);
            if (!SceneBounds(scene, out Bounds b, out int colliders, out _)) throw new CliException("the scene has no colliders or renderers to place probes on");
            var heights = new List<float>();
            if (plan["heights"] is JArray hs) foreach (JToken h in hs) heights.Add(Mathf.Clamp((float)JUtil.Double(h, 1), 0f, 50f));
            if (heights.Count == 0) heights.Add(1f);
            int maxProbes = Math.Max(1, Math.Min(10000, JUtil.Int(plan["maxProbes"], 3000)));
            float top = b.max.y + 1f;
            float depth = b.size.y + 2f;
            Physics.SyncTransforms();
            var positions = new List<Vector3>();
            int missed = 0, columns = 0, maxFloors = 0;
            var ys = new List<float>();
            if (plan["columns"] is JArray cols)
            {
                foreach (JToken c in cols)
                {
                    if (!(c is JArray xz) || xz.Count < 2) continue;
                    columns++;
                    float x = (float)JUtil.Double(xz[0], 0), z = (float)JUtil.Double(xz[1], 0);
                    RaycastHit[] hits = colliders > 0 ? Physics.RaycastAll(new Vector3(x, top, z), Vector3.down, depth, Physics.DefaultRaycastLayers, QueryTriggerInteraction.Ignore) : new RaycastHit[0];
                    if (hits.Length == 0)
                    {
                        missed++;
                        continue;
                    }
                    Array.Sort(hits, (h1, h2) => h1.distance.CompareTo(h2.distance)); // top-down
                    ys.Clear();
                    foreach (RaycastHit h in hits) ys.Add(h.point.y);
                    ys.Sort();
                    int floors = 0;
                    float lastFloor = float.PositiveInfinity;
                    foreach (RaycastHit h in hits)
                    {
                        if (h.normal.y < 0.5f) continue;
                        float fy = h.point.y;
                        if (lastFloor - fy < 1.5f) continue; // same storey as the floor above
                        // ceiling = the nearest surface above this floor
                        float ceiling = float.PositiveInfinity;
                        foreach (float y in ys)
                        {
                            if (y > fy + 0.05f) { ceiling = y; break; }
                        }
                        bool placed = false;
                        foreach (float off in heights)
                        {
                            float py = fy + off;
                            if (py >= ceiling - 0.2f) continue;
                            if (positions.Count >= maxProbes) break;
                            positions.Add(new Vector3(x, py, z));
                            placed = true;
                        }
                        if (placed) { floors++; lastFloor = fy; }
                    }
                    maxFloors = Math.Max(maxFloors, floors);
                    if (positions.Count >= maxProbes) break;
                }
            }
            bool fallback = false;
            if (positions.Count == 0 && plan["columns"] is JArray cols2)
            {
                // no collider hits: a flat grid at the bottom of the scene bounds
                fallback = true;
                foreach (JToken c in cols2)
                {
                    if (!(c is JArray xz) || xz.Count < 2) continue;
                    foreach (float off in heights)
                    {
                        if (positions.Count >= maxProbes) break;
                        positions.Add(new Vector3((float)JUtil.Double(xz[0], 0), b.min.y + off, (float)JUtil.Double(xz[1], 0)));
                    }
                }
            }
            if (positions.Count == 0) throw new CliException("No safe probe positions were found.");
            MatchProbeReview(ProbeReview(scene, false, args), args["review"]);
            pendingProbes = null;
            GameObject old = FindRoot(scene, ProbesName);
            GameObject oldR = FindRoot(scene, ReflectionRootName);
            if (old != null) Undo.DestroyObjectImmediate(old);
            if (oldR != null) Undo.DestroyObjectImmediate(oldR);
            var go = new GameObject(ProbesName);
            SceneManager.MoveGameObjectToScene(go, scene);
            var group = go.AddComponent<LightProbeGroup>();
            group.probePositions = positions.ToArray();
            Undo.RegisterCreatedObjectUndo(go, "Studio light probes");

            var created = new List<GameObject> { go };
            int reflections = 0;
            if (plan["reflection"] is JArray rs && rs.Count > 0)
            {
                var root = new GameObject(ReflectionRootName);
                created.Add(root);
                SceneManager.MoveGameObjectToScene(root, scene);
                foreach (JToken r in rs)
                {
                    if (reflections >= 64) break;
                    if (!(r is JObject box) || !(box["center"] is JArray c) || !(box["size"] is JArray s) || c.Count < 3 || s.Count < 3) continue;
                    var p = new GameObject("Reflection Probe " + (reflections + 1));
                    created.Add(p);
                    p.transform.SetParent(root.transform, false);
                    p.transform.position = new Vector3((float)JUtil.Double(c[0], 0), (float)JUtil.Double(c[1], 0), (float)JUtil.Double(c[2], 0));
                    var probe = p.AddComponent<ReflectionProbe>();
                    probe.mode = ReflectionProbeMode.Baked;
                    probe.boxProjection = true;
                    probe.size = new Vector3(Mathf.Max(0.5f, (float)JUtil.Double(s[0], 10)), Mathf.Max(0.5f, (float)JUtil.Double(s[1], 10)), Mathf.Max(0.5f, (float)JUtil.Double(s[2], 10)));
                    probe.center = Vector3.zero;
                    probe.resolution = 128;
                    reflections++;
                }
                Undo.RegisterCreatedObjectUndo(root, "Studio reflection probes");
            }
            if (!ProbeNodes(scene).SequenceEqual(created)) throw new CliException(ProbeConflict);
            var verify = CliArgs.Bool(args, "save", true) ? CaptureLightingWrite(created.ToArray()) : null;
            bool saved = SaveProbes(scene, args, assets);
            if (saved)
            {
                if (scene != SceneManager.GetActiveScene() || scene.isDirty || verify == null)
                    throw new CliException("Probe ownership after save is unconfirmed. Inspect the scene in Unity.");
                verify(ProbeNodes(scene));
                ProbeOwnership(scene, register: true);
            }
            var warnings = new JArray();
            if (!saved) warnings.Add("Unsaved probes have no ownership receipt. Manage them in Unity.");
            if (fallback) warnings.Add("no collider was hit: probes were placed on a flat grid at the bottom of the scene — add colliders to floors for floor-following probes");
            else if (missed > 0) warnings.Add(missed + " of " + columns + " columns hit no collider (outside the level or holes)");
            if (positions.Count >= maxProbes) warnings.Add("probe cap (" + maxProbes + ") reached");
            return new JObject
            {
                ["lightProbes"] = positions.Count,
                ["reflectionProbes"] = reflections,
                ["columns"] = columns,
                ["missedColumns"] = missed,
                ["maxFloors"] = maxFloors,
                ["objects"] = new JArray(ProbesName, ReflectionRootName),
                ["saved"] = saved,
                ["assets"] = assets,
                ["warnings"] = warnings,
            };
        }

        // ------------------------------------------------------------------ bake

        [CliCommand("lighting_bake",
            Description = "Bake lighting for the active scene (Lightmapping.BakeAsync) with studio LightingSettings: mode realtime|mixed|baked, sample counts and lightmap size.")]
        public static object Bake(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode before baking");
            if (Lightmapping.isRunning) throw new CliException("a lighting bake is already running");
            Scene scene = SceneManager.GetActiveScene();
            if (string.IsNullOrEmpty(scene.path)) throw new CliException("save the scene before baking (baked data is stored next to the scene)");
            if (scene.isDirty)
            {
                if (!CliArgs.Bool(args, "save", true)) throw new CliException("the scene has unsaved changes; save it or pass save:true");
                if (!EditorSceneManager.SaveScene(scene)) throw new CliException("failed to save " + scene.path);
            }
            var assets = new JArray();
            var warnings = new JArray();
            LightingSettings ls = null;
            try
            {
                ls = Lightmapping.lightingSettings;
            }
            catch (Exception)
            {
                ls = null;
            }
            if (ls == null)
            {
                AssetFolders.Ensure(ProfileDir);
                string p = ProfileDir + "/" + scene.name + ".lighting";
                ls = AssetDatabase.LoadAssetAtPath<LightingSettings>(p);
                if (ls == null)
                {
                    ls = new LightingSettings { name = scene.name + " Lighting" };
                    AssetDatabase.CreateAsset(ls, p);
                }
                Lightmapping.lightingSettings = ls;
                assets.Add(p);
            }
            Undo.RecordObject(ls, "Studio lighting bake");
            ls.bakedGI = CliArgs.Bool(args, "bakedGI", true);
            ls.mixedBakeMode = MixedLightingMode.Shadowmask;
            ls.lightmapResolution = Mathf.Clamp(CliArgs.Float(args, "lightmapResolution", 10f), 1f, 200f);
            ls.lightmapMaxSize = Mathf.ClosestPowerOfTwo(Math.Max(32, Math.Min(4096, CliArgs.Int(args, "lightmapMaxSize", 1024))));
            ls.directSampleCount = Math.Max(1, Math.Min(4096, CliArgs.Int(args, "directSampleCount", 32)));
            ls.indirectSampleCount = Math.Max(8, Math.Min(8192, CliArgs.Int(args, "indirectSampleCount", 256)));
            EditorUtility.SetDirty(ls);

            LightmapBakeType bakeType;
            switch (CliArgs.Str(args, "lightBakeType", "Mixed"))
            {
                case "Realtime": bakeType = LightmapBakeType.Realtime; break;
                case "Baked": bakeType = LightmapBakeType.Baked; break;
                default: bakeType = LightmapBakeType.Mixed; break;
            }
            int lights = 0;
            foreach (Light l in SceneComponents<Light>(scene))
            {
                if (l.type != LightType.Directional && l.type != LightType.Point && l.type != LightType.Spot) continue;
                if (l.lightmapBakeType == bakeType) continue;
                Undo.RecordObject(l, "Studio lighting bake");
                l.lightmapBakeType = bakeType;
                lights++;
            }
            int giStatic = 0;
            foreach (MeshRenderer r in SceneComponents<MeshRenderer>(scene))
            {
                if ((GameObjectUtility.GetStaticEditorFlags(r.gameObject) & StaticEditorFlags.ContributeGI) != 0) giStatic++;
            }
            if (ls.bakedGI && giStatic == 0) warnings.Add("no MeshRenderer is marked Contribute GI (static): lightmaps will be empty — mark level geometry static");
            if (lights > 0 || scene.isDirty) EditorSceneManager.SaveScene(scene);
            return CliAsync.Start<LightingBakeJob>(new JObject
            {
                ["phase"] = "init",
                ["mode"] = CliArgs.Str(args, "mode", "mixed"),
                ["assets"] = assets,
                ["warnings"] = warnings,
                ["lightsChanged"] = lights,
                ["giStatic"] = giStatic,
            });
        }

        [CliCommand("lighting_bake_status", AllowWhilePlaying = true, Description = "Whether a lighting bake is running and its progress (0..1).")]
        public static object BakeStatus(JObject args)
        {
#if UNITY_6000_0_OR_NEWER
            if (args["ticket"] != null) return ReviewedProgress((string)args["ticket"]);
#else
            if (args["ticket"] != null) throw new CliException("Update Unity to review this bake.");
#endif
            return new JObject { ["running"] = Lightmapping.isRunning, ["progress"] = Math.Round(Lightmapping.buildProgress, 4) };
        }

        // ------------------------------------------------------------------ snapshot

        static JArray LightingList(Scene scene)
        {
            var lights = new JArray();
            foreach (Light l in SceneComponents<Light>(scene))
            {
                if (!l.enabled || !l.gameObject.activeInHierarchy) continue;
                lights.Add(new JObject
                {
                    ["name"] = JsonValue.HierarchyPath(l.transform),
                    ["kind"] = l.type.ToString(),
                    ["mode"] = l.lightmapBakeType.ToString(),
                    ["shadows"] = l.shadows.ToString(),
                    ["position"] = V3(l.transform.position),
                    ["range"] = l.type == LightType.Directional ? 0f : l.range,
                    ["intensity"] = l.intensity,
                });
            }
            return lights;
        }

        [CliCommand("lighting_snapshot",
            Description = "Render the main camera and up to 4 orbit viewpoints of the active scene to PNGs and list every light (type, bake mode, shadows, range).")]
        public static object Snapshot(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode before taking lighting snapshots");
            Scene scene = SceneManager.GetActiveScene();
            if (args["reviewFrame"] != null) return ReviewFrame(scene, args);
            if (args["reviewPlan"] != null) return StageLighting(scene, args);
            int views = Math.Max(0, Math.Min(4, CliArgs.Int(args, "views", 2)));
            int width = Math.Max(256, Math.Min(1920, CliArgs.Int(args, "size", 960)));
            int height = Math.Max(144, width * 9 / 16);
            string label = CliArgs.Str(args, "label", "snapshot");
            var safe = new System.Text.StringBuilder();
            foreach (char ch in label) if (char.IsLetterOrDigit(ch) || ch == '-' || ch == '_') safe.Append(ch);
            label = safe.Length == 0 ? "snapshot" : safe.ToString();
            if (label.Length > 32) label = label.Substring(0, 32);
            Directory.CreateDirectory(BridgePaths.Shots);
            string id = Bridge.CurrentRequestId;
            if (!BridgeRequest.IsSafeId(id)) id = Guid.NewGuid().ToString("N");
            var shots = new JArray();
            Camera main = MainCamera(scene);
            if (main != null)
            {
                string p = Path.Combine(BridgePaths.Shots, id + "_" + label + "_main.png");
                ScreenshotCommand.RenderToPng(main, width, height, p);
                shots.Add(new JObject { ["path"] = Path.GetFullPath(p).Replace('\\', '/'), ["view"] = "main" });
            }
            bool hasBounds = SceneBounds(scene, out Bounds b, out _, out _);
            if (views > 0 && hasBounds)
            {
                var go = new GameObject("__StudioLightingSnapshot") { hideFlags = HideFlags.HideAndDontSave };
                try
                {
                    Camera cam = go.AddComponent<Camera>();
                    if (main != null) cam.CopyFrom(main);
                    cam.enabled = false;
                    if (SceneManager.sceneCount > 1) cam.scene = scene;
#if STUDIO_HAS_URP
                    var data = UnityEngine.Rendering.Universal.CameraExtensions.GetUniversalAdditionalCameraData(cam);
                    if (data != null) data.renderPostProcessing = true;
#endif
                    float radius = Mathf.Max(2f, b.extents.magnitude);
                    float dist = radius / Mathf.Tan(cam.fieldOfView * 0.5f * Mathf.Deg2Rad) * 0.9f;
                    cam.nearClipPlane = Mathf.Max(0.05f, dist * 0.01f);
                    cam.farClipPlane = Mathf.Max(cam.farClipPlane, dist + radius * 3f);
                    for (int i = 0; i < views; i++)
                    {
                        float yaw = 45f + i * 360f / views;
                        Quaternion rot = Quaternion.Euler(32f, yaw, 0f);
                        go.transform.SetPositionAndRotation(b.center - rot * Vector3.forward * dist, rot);
                        string p = Path.Combine(BridgePaths.Shots, id + "_" + label + "_view" + (i + 1) + ".png");
                        ScreenshotCommand.RenderToPng(cam, width, height, p);
                        shots.Add(new JObject { ["path"] = Path.GetFullPath(p).Replace('\\', '/'), ["view"] = "orbit " + Mathf.RoundToInt(yaw) + "°" });
                    }
                }
                finally
                {
                    UnityEngine.Object.DestroyImmediate(go);
                }
            }
            if (shots.Count == 0) throw new CliException("nothing to render: add a camera or some geometry");
            return new JObject
            {
                ["scene"] = scene.path,
                ["shots"] = shots,
                ["lights"] = LightingList(scene),
                ["renderSettings"] = CaptureRenderSettings(),
                ["bounds"] = hasBounds ? BoundsJson(b) : null,
                ["probes"] = new JObject { ["lightProbeGroups"] = SceneComponents<LightProbeGroup>(scene).Count, ["reflectionProbes"] = SceneComponents<ReflectionProbe>(scene).Count },
            };
        }
    }

    /// <summary>Async <c>lighting_bake</c>: starts Lightmapping.BakeAsync and completes when it stops.</summary>
    internal sealed class LightingBakeJob : ICliJob
    {
        public void Tick(CliJobContext job)
        {
            switch (job.Phase)
            {
                case "init":
                    if (!Lightmapping.BakeAsync())
                    {
                        job.Fail("Unity refused to start the bake (another bake running, or no lighting settings)");
                        return;
                    }
                    job.State["startedMs"] = Bridge.UtcNowMs();
                    job.Phase = "baking";
                    job.Save();
                    return;
                case "baking":
                {
                    if (Lightmapping.isRunning) return;
                    var assets = job.State["assets"] as JArray ?? new JArray();
                    LightingDataAsset data = Lightmapping.lightingDataAsset;
                    if (data != null)
                    {
                        string p = AssetDatabase.GetAssetPath(data);
                        if (!string.IsNullOrEmpty(p)) assets.Add(p);
                    }
                    long started = JUtil.Long(job.State["startedMs"], Bridge.UtcNowMs());
                    job.Complete(new JObject
                    {
                        ["mode"] = job.State["mode"],
                        ["seconds"] = Math.Round((Bridge.UtcNowMs() - started) / 1000.0, 1),
                        ["lightmaps"] = LightmapSettings.lightmaps != null ? LightmapSettings.lightmaps.Length : 0,
                        ["lightsChanged"] = job.State["lightsChanged"],
                        ["giStaticRenderers"] = job.State["giStatic"],
                        ["assets"] = assets,
                        ["warnings"] = job.State["warnings"],
                    });
                    return;
                }
                default:
                    job.Fail("unexpected phase " + job.Phase);
                    return;
            }
        }

        public void Abort(CliJobContext job, string reason)
        {
            if (Lightmapping.isRunning) Lightmapping.Cancel();
        }
    }
}
