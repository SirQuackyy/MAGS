#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP
using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.Rendering.Universal;
using UnityEngine.SceneManagement;
using Object = UnityEngine.Object;

namespace Studio.AgentBridge
{
    // A camera-matched static study. Only the two explicit, ticket-bound
    // actions below may address the real Light and Transform. Preview never
    // edits a scene object, changes Selection, unlocks anything, or calls Undo.
    internal static partial class LightingStudy
    {
        const int Width = 960, Height = 540;

        struct Sun
        {
            internal bool enabled;
            internal Quaternion local;
            internal Color color;
            internal float intensity, strength;
            internal LightShadows shadows;

            internal static Sun Capture(Light light) => new Sun {
                enabled = light.enabled, local = light.transform.localRotation,
                color = light.color, intensity = light.intensity, strength = light.shadowStrength,
                shadows = light.shadows
            };

            internal static Sun Proposed(Light light, JObject sun)
            {
                float Scalar(JToken v, float min, float max)
                {
                    if (v?.Type == JTokenType.Float || v?.Type == JTokenType.Integer)
                    {
                        float n = (float)v;
                        if (n >= min && n <= max) return n;
                    }
                    throw new CliException("Choose a valid preset sun value.");
                }
                if (sun?["enabled"]?.Type != JTokenType.Boolean || !(sun["rotation"] is JArray angles) ||
                    angles.Count != 3 || !(sun["color"] is JArray c) || c.Count != 4)
                    throw new CliException("Choose a complete sun preset.");
                var world = Quaternion.Euler(Scalar(angles[0], -90, 90), Scalar(angles[1], -360, 360), Scalar(angles[2], 0, 0));
                string shadows = (string)sun["shadows"];
                if (shadows != "none" && shadows != "soft" && shadows != "hard") throw new CliException("Unsupported shadows.");
                return new Sun {
                    enabled = (bool)sun["enabled"],
                    local = light.transform.parent ? Quaternion.Inverse(light.transform.parent.rotation) * world : world,
                    color = new Color(Scalar(c[0], 0, 1), Scalar(c[1], 0, 1), Scalar(c[2], 0, 1), Scalar(c[3], 1, 1)),
                    intensity = Scalar(sun["intensity"], 0, 20), strength = Scalar(sun["shadowStrength"], 0, 1),
                    shadows = shadows == "none" ? LightShadows.None : shadows == "hard" ? LightShadows.Hard : LightShadows.Soft
                };
            }

            internal void Write(Light light)
            {
                light.transform.localRotation = local;
                light.color = color;
                light.intensity = intensity;
                light.shadowStrength = strength;
                light.shadows = shadows;
                light.enabled = enabled;
            }
        }

        sealed class Study
        {
            internal Scene scene;
            internal Camera camera;
            internal Light sun;
            internal LinkedSun instance;
            internal string id, stamp, path;
            internal Sun before, after;
        }

        static Study pending, applied;

        static string Hash(byte[] bytes)
        {
            using var hash = SHA256.Create();
            return BitConverter.ToString(hash.ComputeHash(bytes)).Replace("-", "").ToLowerInvariant();
        }

        static Scene Active(JObject args)
        {
            var scene = SceneManager.GetActiveScene();
            if (Application.isBatchMode || EditorApplication.isPlayingOrWillChangePlaymode ||
                EditorApplication.isCompiling || EditorApplication.isUpdating || AnimationMode.InAnimationMode() ||
                Lightmapping.isRunning || !StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()) ||
                args?["editorEpoch"]?.Type != JTokenType.String || (string)args["editorEpoch"] != Bridge.Epoch ||
                SceneManager.sceneCount != 1 || !scene.isLoaded || EditorSceneManager.IsPreviewScene(scene) ||
                !scene.path.StartsWith("Assets/", StringComparison.Ordinal) || !scene.path.EndsWith(".unity", StringComparison.Ordinal) ||
                !(GraphicsSettings.currentRenderPipeline is UniversalRenderPipelineAsset))
                throw new CliException("Open one saved URP scene on the main stage. Stop animation, baking and Play Mode.");
            return scene;
        }

        static Light Key(Scene scene)
        {
            var lights = LightingCommands.SceneComponents<Light>(scene)
                .Where(l => l.type == LightType.Directional && l.gameObject.activeInHierarchy &&
                    l.gameObject.hideFlags == HideFlags.None && l.hideFlags == HideFlags.None).ToArray();
            Light sun = RenderSettings.sun;
            if (!sun && lights.Length == 1) sun = lights[0];
            if (!sun || !lights.Contains(sun) || sun.lightmapBakeType != LightmapBakeType.Realtime)
                throw new CliException("Assign a realtime directional sun, or keep only one directional light.");
            return sun;
        }

        internal static Camera View(Scene scene)
        {
            var selected = Selection.activeGameObject ? Selection.activeGameObject.GetComponent<Camera>() : null;
            var cameras = LightingCommands.SceneComponents<Camera>(scene)
                .Where(c => c.gameObject.activeInHierarchy && c.hideFlags == HideFlags.None &&
                    c.gameObject.hideFlags == HideFlags.None).ToArray();
            var main = cameras.Where(c => c.enabled && c.CompareTag("MainCamera")).Take(2).ToArray();
            var cam = selected ? selected : main.Length == 1 ? main[0] : null;
            if (!cam || !cameras.Contains(cam) || cam.cameraType != CameraType.Game ||
                cam.clearFlags == CameraClearFlags.Nothing || cam.clearFlags == CameraClearFlags.Depth)
                throw new CliException("Select a scene camera in Unity or use one active MainCamera with a clear background.");
            var data = cam.GetComponent<UniversalAdditionalCameraData>();
            if (data && (data.renderType != CameraRenderType.Base || (data.cameraStack?.Count ?? 0) != 0))
                throw new CliException("Choose a URP base camera without overlays.");
            return cam;
        }

        static string Restricted(Study s)
        {
            var go = s.sun.gameObject;
            if (PrefabUtility.IsPartOfPrefabInstance(go) && s.instance == null)
                return "Complex linked sun · Compare here. Review instance overrides in Unity.";
            if ((go.hideFlags | s.sun.hideFlags | s.sun.transform.hideFlags) != HideFlags.None ||
                SceneVisibilityManager.instance.IsPickingDisabled(go, true) || SceneVisibilityManager.instance.IsHidden(go, true))
                return "Hidden or locked sun · Compare only.";
            if (go.transform.childCount != 0 || go.GetComponents<Component>().Any(c =>
                !(c is Light || c is Transform || c is UniversalAdditionalLightData)))
                return "Shared sun transform · Edit in Unity to review affected objects.";
            if (!AssetDatabase.IsOpenForEdit(s.path) || (File.GetAttributes(ProjectPaths.Full(s.path)) & FileAttributes.ReadOnly) != 0)
                return "Scene is read-only.";
            return "";
        }

        static string Stamp(Study s)
        {
            // Include the full serialized component, local pose and parent
            // matrices. There is no approximate colour/rotation comparison.
            var text = new StringBuilder();
            foreach (var component in new Component[] { s.camera, s.sun })
            {
                text.Append(EditorJsonUtility.ToJson(component)).Append('\n');
                for (var node = component.transform; node; node = node.parent)
                    text.Append(EditorJsonUtility.ToJson(node)).Append('\n');
            }
            if (s.instance != null) text.Append(s.instance.Content()).Append('\n');
            text.Append(AssetDatabase.GetAssetDependencyHash(s.path)).Append('\n');
            return Hash(Encoding.UTF8.GetBytes(text.ToString()));
        }

        static bool Current(Study s, Scene scene)
        {
            return s != null && s.scene == scene && s.path == scene.path && s.sun && s.camera &&
                s.sun == Key(scene) && s.camera == View(scene) &&
                (s.instance == null || s.instance.Current()) &&
                s.stamp == Stamp(s);
        }

        [CliCommand("lighting_study", Description = "Review a matched URP sun study or apply and restore one verified scene instance.")]
        public static object Run(JObject args)
        {
            var scene = Active(args);
            switch ((string)args["op"])
            {
                case "compare": return Compare(scene, args["sun"] as JObject);
                case "apply": return Change(scene, args, false);
                case "restore": return Change(scene, args, true);
                default: throw new CliException("Choose compare, apply or restore.");
            }
        }

        static JObject Change(Scene scene, JObject args, bool restore)
        {
            string ticket = (string)args["ticket"];
            var study = restore ? applied : pending;
            if (study == null || study.id != ticket || scene.isDirty != restore ||
                (study.instance?.Id ?? "") != ((string)args["instanceId"] ?? "") ||
                !Current(study, scene) || Restricted(study) != "")
                throw new CliException("The scene, camera, light or review changed. Inspect Unity before continuing.");
            // Consume first. A lost acknowledgement cannot replay the edit.
            if (restore) applied = null;
            pending = null;
            string label = restore ? "Restore reviewed sun" : "Apply reviewed sun";
            Undo.IncrementCurrentGroup();
            int group = Undo.GetCurrentGroup();
            try
            {
                Undo.SetCurrentGroupName(label);
                // Let Unity tie the dirty state to the serialized delta, as in
                // the Inspector. A second, explicit MarkSceneDirty would survive
                // undoing the last change to a previously clean scene.
                Undo.RecordObjects(new Object[] { study.sun, study.sun.transform }, label);
                (restore ? study.before : study.after).Write(study.sun);
                study.instance?.Record(restore);
                Undo.FlushUndoRecordObjects();
                var stamp = Stamp(study);
                if (Undo.GetCurrentGroup() != group || !scene.isDirty || stamp == study.stamp)
                    throw new CliException("Unity did not record an isolated sun change. Inspect the scene.");
                Undo.CollapseUndoOperations(group);
                study.stamp = stamp;
                study.id = Guid.NewGuid().ToString("N");
                if (!restore) applied = study;
            }
            catch
            {
                if (Undo.GetCurrentGroup() == group)
                {
                    Undo.FlushUndoRecordObjects();
                    Undo.RevertAllDownToGroup(group);
                }
                throw;
            }
            finally { if (Undo.GetCurrentGroup() == group) Undo.IncrementCurrentGroup(); }
            return new JObject { ["epoch"] = Bridge.Epoch, ["scene"] = scene.path, ["ticket"] = ticket,
                ["instanceId"] = study.instance?.Id ?? "",
                ["restore"] = restore ? "" : study.id, ["op"] = restore ? "restore" : "apply", ["saved"] = false };
        }

        static JObject Compare(Scene scene, JObject sun)
        {
            if (scene.isDirty) throw new CliException("Save the scene before comparing the sun.");
            var study = new Study { scene = scene, path = scene.path, camera = View(scene), sun = Key(scene),
                id = Guid.NewGuid().ToString("N") };
            study.instance = LinkedSun.Inspect(study.sun);
            study.before = Sun.Capture(study.sun);
            study.after = Sun.Proposed(study.sun, sun);
            study.stamp = Stamp(study);
            string reason = Restricted(study);
            int undo = Undo.GetCurrentGroup();
            var selection = Selection.objects;
            var preview = EditorSceneManager.NewPreviewScene();
            byte[] before, after;
            int meshes, skipped;
            try
            {
                var copy = new StaticCopy(preview);
                copy.Populate(study, out var cam, out var key);
                meshes = copy.meshes;
                skipped = copy.skipped;
                before = Capture(cam);
                study.after.Write(key);
                after = Capture(cam);
            }
            finally { EditorSceneManager.ClosePreviewScene(preview); }
            if (scene.isDirty || Undo.GetCurrentGroup() != undo || !selection.SequenceEqual(Selection.objects) ||
                SceneManager.GetActiveScene() != scene || !Current(study, scene))
                throw new CliException("The scene changed during comparison. Review the scene again.");
            Save(study.id + "-a.png", before);
            Save(study.id + "-b.png", after);
            pending = study;
            return new JObject { ["epoch"] = Bridge.Epoch, ["scene"] = scene.path, ["ticket"] = study.id,
                ["instance"] = study.instance?.Describe(),
                ["selection"] = Selection.activeGameObject == study.camera.gameObject,
                ["camera"] = JsonValue.HierarchyPath(study.camera.transform), ["sun"] = JsonValue.HierarchyPath(study.sun.transform),
                ["meshes"] = meshes, ["skipped"] = skipped, ["reason"] = reason, ["fixedExposure"] = true,
                ["before"] = Hash(before), ["after"] = Hash(after),
                ["from"] = study.before.intensity, ["to"] = study.after.intensity };
        }

        static void Save(string name, byte[] png)
        {
            var path = ProjectPaths.Root;
            foreach (string part in new[] { "Library", "AgentBridge", "shots" })
            {
                path = Path.Combine(path, part);
                if (!Directory.Exists(path)) Directory.CreateDirectory(path);
                if ((File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0)
                    throw new CliException("Lighting study paths must stay in this project's Library.");
            }
            using var file = new FileStream(Path.Combine(path, name), FileMode.CreateNew, FileAccess.Write, FileShare.None);
            file.Write(png, 0, png.Length);
        }

        internal static byte[] Capture(Camera cam)
        {
            var previous = RenderTexture.active;
            var rt = RenderTexture.GetTemporary(Width, Height, 24, RenderTextureFormat.ARGB32, RenderTextureReadWrite.sRGB);
            Texture2D image = null;
            try
            {
                var request = new UniversalRenderPipeline.SingleCameraRequest { destination = rt };
                if (!RenderPipeline.SupportsRenderRequest(cam, request))
                    throw new CliException("URP cannot render this camera on the current device.");
                RenderPipeline.SubmitRenderRequest(cam, request);
                RenderTexture.active = rt;
                image = new Texture2D(Width, Height, TextureFormat.RGB24, false);
                image.ReadPixels(new Rect(0, 0, Width, Height), 0, 0);
                image.Apply();
                return image.EncodeToPNG();
            }
            finally
            {
                RenderTexture.active = previous;
                RenderTexture.ReleaseTemporary(rt);
                if (image) Object.DestroyImmediate(image);
            }
        }

        sealed class StaticCopy
        {
            readonly Scene scene;
            readonly Dictionary<Transform, Transform> nodes = new Dictionary<Transform, Transform>();
            internal int meshes, skipped;
            internal StaticCopy(Scene scene) { this.scene = scene; }

            Transform Copy(Transform source, int depth = 0)
            {
                if (nodes.TryGetValue(source, out var dest)) return dest;
                if (depth > 64 || nodes.Count >= 4096) throw new CliException("This hierarchy is too large for a static study.");
                var go = EditorUtility.CreateGameObjectWithHideFlags("MAGS study", HideFlags.HideAndDontSave);
                SceneManager.MoveGameObjectToScene(go, scene);
                dest = go.transform;
                nodes.Add(source, dest);
                go.layer = source.gameObject.layer;
                if (source.parent) dest.SetParent(Copy(source.parent, depth + 1), false);
                dest.localPosition = source.localPosition;
                dest.localRotation = source.localRotation;
                dest.localScale = source.localScale;
                return dest;
            }

            internal void Populate(Study s, out Camera cam, out Light key)
            {
                var go = Copy(s.camera.transform).gameObject;
                cam = go.AddComponent<Camera>();
                cam.CopyFrom(s.camera);
                cam.enabled = false;
                cam.scene = scene;
                cam.targetTexture = null;
                cam.aspect = (float)Width / Height;
                cam.rect = new Rect(0, 0, 1, 1);
                cam.allowDynamicResolution = false;
                cam.allowHDR = false;
                cam.allowMSAA = false;
                // The temporary scene has no baked occlusion data. Keep the copied camera
                // independent of the source camera's baked-culling setting while Unity exposes it.
#pragma warning disable CS0618
                cam.useOcclusionCulling = false;
#pragma warning restore CS0618
                var data = cam.GetUniversalAdditionalCameraData();
                data.renderType = CameraRenderType.Base;
                data.renderPostProcessing = false;
                key = null;
                int lights = 0;
                foreach (var l in LightingCommands.SceneComponents<Light>(s.scene))
                {
                    if (l != s.sun && (!l.isActiveAndEnabled || l.lightmapBakeType == LightmapBakeType.Baked)) continue;
                    if (++lights > 64) throw new CliException("Too many scene lights for a static study.");
                    var clone = Copy(l.transform).gameObject.AddComponent<Light>();
                    clone.type = l.type;
                    clone.range = l.range;
                    clone.cullingMask = l.cullingMask;
                    if (l.type == LightType.Spot)
                    {
                        clone.spotAngle = l.spotAngle;
                        clone.innerSpotAngle = l.innerSpotAngle;
                    }
                    clone.cookie = l.cookie;
                    clone.shadowBias = l.shadowBias;
                    clone.shadowNormalBias = l.shadowNormalBias;
                    clone.colorTemperature = l.colorTemperature;
                    clone.useColorTemperature = l.useColorTemperature;
                    Sun.Capture(l).Write(clone);
                    if (l == s.sun) key = clone;
                }
                if (!key) throw new CliException("The scene sun changed.");
                long vertices = 0;
                foreach (var r in LightingCommands.SceneComponents<Renderer>(s.scene))
                {
                    if (!r.enabled || !r.gameObject.activeInHierarchy || r.forceRenderingOff ||
                        (cam.cullingMask & (1 << r.gameObject.layer)) == 0) continue;
                    var source = r.GetComponent<MeshFilter>();
                    var mesh = source ? source.sharedMesh : null;
                    if (!(r is MeshRenderer) || !mesh || r.HasPropertyBlock() || r.GetComponentInParent<LODGroup>())
                    { skipped++; continue; }
                    vertices += mesh.vertexCount;
                    if (++meshes > 2048 || vertices > 5000000)
                        throw new CliException("Too much geometry for a static study.");
                    var node = Copy(r.transform).gameObject;
                    node.AddComponent<MeshFilter>().sharedMesh = mesh;
                    var dest = node.AddComponent<MeshRenderer>();
                    dest.sharedMaterials = r.sharedMaterials;
                    dest.shadowCastingMode = r.shadowCastingMode;
                    dest.receiveShadows = r.receiveShadows;
                    dest.renderingLayerMask = r.renderingLayerMask;
                }
                if (meshes == 0) throw new CliException("No supported static meshes for this camera.");
            }
        }
    }
}
#endif
