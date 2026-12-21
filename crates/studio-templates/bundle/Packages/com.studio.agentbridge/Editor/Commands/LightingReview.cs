using System;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    // Old clients retain lighting_apply. The desktop uses these dedicated
    // names so an older Editor cannot ignore a new write precondition.
    internal static partial class LightingCommands
    {
        sealed class SettingsReview
        {
            internal readonly string ticket = Guid.NewGuid().ToString("N");
            internal readonly string path;
            internal readonly Scene scene;
            internal readonly Hash128 dependency;
            internal readonly JObject settings;
            internal readonly JObject payload;
            internal Camera source;
            internal string cameraStamp;
            internal bool selected;

            internal void CheckCamera()
            {
                if (cameraStamp != null && (!source || source.gameObject.scene != scene ||
                    CameraStamp(source) != cameraStamp ||
                    (selected ? Selection.activeGameObject != source.gameObject : MainCamera(scene) != source)))
                    throw new CliException("The reviewed camera changed. Inspect the scene and compare again.");
            }

            internal SettingsReview(Scene source, JObject payload)
            {
                scene = source;
                path = source.path;
                dependency = AssetDatabase.GetAssetDependencyHash(path);
                settings = CaptureRenderSettings(true);
                this.payload = payload;
            }

            internal void Check(Scene current, JObject args)
            {
                if (ticket != (string)args["ticket"] || scene != current || path != current.path ||
                    dependency != AssetDatabase.GetAssetDependencyHash(path) ||
                    !JToken.DeepEquals(settings, CaptureRenderSettings(true)))
                    throw new CliException("The scene or lighting changed. Inspect Unity before continuing.");
            }
        }

        static SettingsReview stagedLighting, appliedLighting;

        static void Reviewable(Scene scene, JObject args)
        {
            if (args["editorEpoch"]?.Type != JTokenType.String || (string)args["editorEpoch"] != Bridge.Epoch ||
                Application.isBatchMode || EditorApplication.isPlayingOrWillChangePlaymode ||
                EditorApplication.isCompiling || EditorApplication.isUpdating || Lightmapping.isRunning ||
                AnimationMode.InAnimationMode() || !StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()) ||
                SceneManager.sceneCount != 1 || !scene.IsValid() || !scene.isLoaded || scene.isDirty ||
                !scene.path.StartsWith("Assets/", StringComparison.Ordinal) || !scene.path.EndsWith(".unity", StringComparison.Ordinal) ||
                !AssetDatabase.IsOpenForEdit(scene.path) ||
                (File.GetAttributes(ProjectPaths.Full(scene.path)) & (FileAttributes.ReparsePoint | FileAttributes.ReadOnly)) != 0)
                throw new CliException("Open one saved, writable scene and finish other edits before changing the lighting.");
        }

        static void CheckOwner(Component c)
        {
            if (!c || (c.hideFlags | c.gameObject.hideFlags | c.transform.hideFlags) != HideFlags.None ||
                PrefabUtility.IsPartOfPrefabInstance(c.gameObject) ||
                SceneVisibilityManager.instance.IsPickingDisabled(c.gameObject, true) ||
                SceneVisibilityManager.instance.IsHidden(c.gameObject, true))
                throw new CliException("Review the linked, hidden or locked lighting object in Unity.");
        }

        static string CheckLightingPath(string path)
        {
            string full = ProjectPaths.Root;
            foreach (string part in path.Split('/'))
            {
                full = Path.Combine(full, part);
                if ((Directory.Exists(full) || File.Exists(full)) &&
                    (File.GetAttributes(full) & FileAttributes.ReparsePoint) != 0)
                    throw new CliException("A lighting path is linked outside the project.");
            }
            return full;
        }

#if STUDIO_HAS_URP
        // A scene-local search cannot prove that a prefab or a closed scene
        // does not reference this asset. Never edit an existing profile, even
        // when there is only one visible consumer. A repeat starts from the
        // current revision so unrelated artist overrides follow the scene.
        static bool IsProfileRevision(string original, string assigned)
        {
            if (original == assigned) return true;
            string stem = original.Substring(0, original.Length - ".asset".Length) + "_";
            return assigned.StartsWith(stem, StringComparison.Ordinal) &&
                assigned.EndsWith(".asset", StringComparison.Ordinal) &&
                assigned.Length == stem.Length + 32 + ".asset".Length &&
                Guid.TryParseExact(assigned.Substring(stem.Length, 32), "N", out _);
        }

        static void CheckProfileSource(string path, VolumeProfile profile)
        {
            if (!profile || AssetDatabase.GetAssetPath(profile) != path ||
                (File.GetAttributes(ProjectPaths.Full(path)) & FileAttributes.ReparsePoint) != 0 ||
                AssetDatabase.LoadAllAssetsAtPath(path).Any(a => a && EditorUtility.IsDirty(a)) ||
                profile.components.Any(c => !c || AssetDatabase.GetAssetPath(c) != path))
                throw new CliException("The lighting profile is linked, modified or has external overrides. Inspect it in Unity.");
        }
#endif

        const string LightingVolumeName = "Studio Lighting Volume";
        const string VolumeConflict = "Lighting Volume ownership or contents changed. Inspect the existing root in Unity.";

        // Never infer ownership from a matching name or profile directory.
        // Both the legacy command and the desktop check before any changes,
        // then again at the object write after profile import callbacks.
        static GameObject OwnedVolume(Scene scene, JObject spec)
        {
#if STUDIO_HAS_URP
            if (spec == null) return null;
            if (((string)spec["name"] ?? LightingVolumeName) != LightingVolumeName)
                throw new CliException("Unexpected lighting Volume.");
            var nodes = VolumeNodes(scene);
            if (nodes.Length != 0)
            {
                LightingProof("owned-volume-", LightingSeal(nodes, true), false, VolumeConflict);
                return nodes[0];
            }
#endif
            return null;
        }

#if STUDIO_HAS_URP
        static GameObject[] VolumeNodes(Scene scene)
        {
            var roots = scene.GetRootGameObjects().Where(go => go.name == LightingVolumeName).Take(2).ToArray();
            if (roots.Length == 0) return roots;
            var go = roots[0];
            var volume = go.GetComponent<Volume>();
            if (roots.Length > 1 || !volume || go.GetComponents<Component>().Length != 2 ||
                go.transform.childCount > 0 || !volume.sharedProfile || !volume.isGlobal)
                throw new CliException(VolumeConflict);
            string path = AssetDatabase.GetAssetPath(volume.sharedProfile);
            if (!path.StartsWith("Assets/", StringComparison.Ordinal) ||
                !path.EndsWith(".asset", StringComparison.OrdinalIgnoreCase) || !File.Exists(CheckLightingPath(path)))
                throw new CliException(VolumeConflict);
            CheckOwner(volume);
            return roots;
        }

        static void ConfirmVolume(Scene scene, Action<GameObject[]> verify)
        {
            if (scene != SceneManager.GetActiveScene() || scene.isDirty || string.IsNullOrEmpty(scene.path))
                throw new CliException(VolumeConflict);
            var nodes = VolumeNodes(scene);
            verify(nodes);
            LightingProof("owned-volume-", LightingSeal(nodes, true), true, VolumeConflict);
        }
#endif

        // Prepare the isolated asset before making the first scene edit. Both
        // the reviewed action and the legacy command use this boundary.
        static UnityEngine.Object PrepareProfile(Scene scene, JObject spec)
        {
#if STUDIO_HAS_URP
            if (spec == null || !JUtil.Bool(spec["enabled"], true)) return null;
            string path = ProjectPaths.NormalizeAssetPath((string)spec["profilePath"] ?? (ProfileDir + "/Studio_Volume.asset"));
            if (!path.StartsWith("Assets/", StringComparison.Ordinal) || !path.EndsWith(".asset", StringComparison.OrdinalIgnoreCase))
                throw new CliException("volume.profilePath must be an Assets/… .asset");
            CheckLightingPath(path);
            var source = AssetDatabase.LoadAssetAtPath<VolumeProfile>(path);
            var go = FindRoot(scene, (string)spec["name"] ?? "Studio Lighting Volume");
            var volume = go ? go.GetComponent<Volume>() : null;
            if (volume && volume.sharedProfile && IsProfileRevision(path, AssetDatabase.GetAssetPath(volume.sharedProfile)))
                source = volume.sharedProfile;
            string destination = source
                ? path.Substring(0, path.Length - ".asset".Length) + "_" + Guid.NewGuid().ToString("N") + ".asset"
                : path;
            string full = ProjectPaths.Full(destination);
            if (File.Exists(full) || Directory.Exists(full) || File.Exists(full + ".meta") ||
                AssetDatabase.LoadMainAssetAtPath(destination))
                throw new CliException("The new lighting profile path is occupied. Save a new preset name.");
            if (source)
            {
                string original = AssetDatabase.GetAssetPath(source);
                CheckProfileSource(original, source);
                if (!AssetDatabase.CopyAsset(original, destination))
                    throw new CliException("Could not isolate the lighting profile. Inspect it in Unity.");
                var copy = AssetDatabase.LoadAssetAtPath<VolumeProfile>(destination);
                if (!copy || copy == source || copy.components.Count != source.components.Count ||
                    copy.components.Any(c => !c || AssetDatabase.GetAssetPath(c) != destination))
                    throw new CliException("The copied lighting overrides are not isolated. Inspect the new profile in Unity.");
                return copy;
            }
            string dir = Path.GetDirectoryName(destination)?.Replace('\\', '/');
            if (!string.IsNullOrEmpty(dir)) AssetFolders.Ensure(dir);
            var created = ScriptableObject.CreateInstance<VolumeProfile>();
            AssetDatabase.CreateAsset(created, destination);
            if (AssetDatabase.GetAssetPath(created) != destination)
                throw new CliException("Unable to create the new lighting profile.");
            return created;
#else
            return null;
#endif
        }

        static void CheckLightingTargets(Scene scene, JObject plan)
        {
            if (plan["sun"] is JObject)
            {
                var candidates = SceneComponents<Light>(scene).Where(l => l.type == LightType.Directional).ToArray();
                Light light = RenderSettings.sun;
                if ((light && !candidates.Contains(light)) || (!light && candidates.Length > 1))
                    throw new CliException("Assign the intended directional sun in Unity first.");
                if (!light) light = candidates.FirstOrDefault();
                if (light)
                {
                    CheckOwner(light);
                    if (light.transform.childCount > 0 || light.GetComponents<Component>().Any(c =>
                        !(c is Transform || c is Light) && (!c ||
                            c.GetType().FullName != "UnityEngine.Rendering.Universal.UniversalAdditionalLightData")))
                        throw new CliException("The sun transform is shared. Review affected objects in Unity.");
                }
            }
#if STUDIO_HAS_URP
            if (!(plan["volume"] is JObject spec)) return;
            if ((string)spec["name"] != LightingVolumeName) throw new CliException("Unexpected lighting Volume.");
            var existing = OwnedVolume(scene, spec);
            var volume = existing ? existing.GetComponent<Volume>() : null;
            if (volume && !AssetDatabase.GetAssetPath(volume.sharedProfile).StartsWith(ProfileDir + "/", StringComparison.Ordinal))
                throw new CliException(VolumeConflict);
            if (spec["enabled"]?.Type != JTokenType.Boolean) throw new CliException("Invalid lighting Volume switch.");
            if (!(bool)spec["enabled"]) return;
            string path = ProjectPaths.NormalizeAssetPath((string)spec["profilePath"]);
            if (path != (string)spec["profilePath"] || !path.StartsWith(ProfileDir + "/", StringComparison.Ordinal) ||
                !path.EndsWith("_Volume.asset", StringComparison.Ordinal) || path.LastIndexOf('/') != ProfileDir.Length)
                throw new CliException("Use a profile inside the Studio lighting directory.");
            string full = CheckLightingPath(path);
            var profile = AssetDatabase.LoadAssetAtPath<VolumeProfile>(path);
            if (File.Exists(full) || profile)
            {
                if (!profile || !volume || !IsProfileRevision(path, AssetDatabase.GetAssetPath(volume.sharedProfile)))
                    throw new CliException("The target profile is unowned. Save a new preset name.");
                CheckProfileSource(AssetDatabase.GetAssetPath(volume.sharedProfile), volume.sharedProfile);
            }
            var camera = MainCamera(scene);
            if (camera)
            {
                var data = camera.GetComponent<UnityEngine.Rendering.Universal.UniversalAdditionalCameraData>();
                if (!data) throw new CliException("Prepare the camera's URP data in Unity first.");
                if (!data.renderPostProcessing) CheckOwner(data);
            }
#endif
        }

        static JObject StageLighting(Scene scene, JObject args)
        {
            Reviewable(scene, args);
            if (!(args["reviewPlan"] is JObject plan) || plan["scenePath"] != null ||
                plan["restore"] != null || plan["save"]?.Type != JTokenType.Boolean || !(bool)plan["save"])
                throw new CliException("Review an explicit full preset for the current scene.");
            CheckLightingTargets(scene, plan);
            stagedLighting = new SettingsReview(scene, (JObject)plan.DeepClone());
            return new JObject { ["epoch"] = Bridge.Epoch, ["scene"] = scene.path, ["ticket"] = stagedLighting.ticket,
                ["settings"] = stagedLighting.settings.DeepClone(), ["isolatedProfiles"] = true,
                ["matchedExposureVersion"] = MatchedAvailable() ? 1 : 0 };
        }

        // Retain the real post settings on the ordinary capture. The optional
        // second pass isolates scene lighting on this exact camera at 0 EV.
        // Bind pixels to one verified action, scene and camera pose. Never
        // send a bridge-supplied path for the UI to dereference.
        static JObject ReviewFrame(Scene scene, JObject args)
        {
            Reviewable(scene, args);
            string side = (string)args["reviewFrame"];
            var review = side == "before" ? stagedLighting : side == "after" ? appliedLighting : null;
            if (review == null) throw new CliException("Lighting comparison expired.");
            review.Check(scene, args);
            bool matched = (bool?)args["includeMatchedExposure"] == true && MatchedAvailable();
            Camera camera = MainCamera(scene);
            bool selected = false;
#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP
            if (matched)
            {
                try
                {
                    camera = LightingStudy.View(scene);
                    selected = Selection.activeGameObject == camera.gameObject;
                }
                catch (CliException) { matched = false; }
            }
#endif
            if (!camera) throw new CliException("A scene camera is required for this comparison.");
            string stamp = CameraStamp(camera);
            int undo = Undo.GetCurrentGroup();
            var selection = Selection.objects;
            string dir = ProjectPaths.Root;
            foreach (string part in new[] { "Library", "AgentBridge", "shots" })
            {
                dir = Path.Combine(dir, part);
                if (!Directory.Exists(dir) || (File.GetAttributes(dir) & FileAttributes.ReparsePoint) != 0)
                    throw new CliException("The local shots folder is unavailable.");
            }
            string path = Path.Combine(dir, review.ticket + "-" + side + ".png");
            if (File.Exists(path) || File.Exists(path + ".tmp"))
                throw new CliException("This comparison was already captured.");
            if (matched)
            {
                // Even a failed optional capture must not leave the reviewed
                // camera replaceable between this read and its explicit save.
                review.source = camera;
                review.cameraStamp = stamp;
                review.selected = selected;
            }
            ScreenshotCommand.RenderToPng(camera, 960, 540, path);
            JObject fixedFrame = matched ? MatchedFrame(camera, dir, review.ticket, side, stamp, selected) : null;
            if (!camera || camera.gameObject.scene != scene || stamp != CameraStamp(camera) ||
                (selected ? Selection.activeGameObject != camera.gameObject : camera != MainCamera(scene)) ||
                !selection.SequenceEqual(Selection.objects) || Undo.GetCurrentGroup() != undo)
                throw new CliException("The camera changed during the comparison.");
            Reviewable(SceneManager.GetActiveScene(), args);
            review.Check(SceneManager.GetActiveScene(), args);
            using var file = File.OpenRead(path);
            if (file.Length > 3000000) throw new CliException("Oversized lighting frame.");
            using var hash = SHA256.Create();
            return new JObject { ["ticket"] = review.ticket, ["scene"] = scene.path, ["epoch"] = Bridge.Epoch,
                ["side"] = side, ["camera"] = stamp, ["sha256"] = Hex(hash.ComputeHash(file)),
                ["matched"] = fixedFrame, ["lights"] = LightingList(scene) };
        }

        static string Hex(byte[] bytes) => BitConverter.ToString(bytes).Replace("-", "").ToLowerInvariant();

        static string CameraStamp(Camera camera)
        {
            var culture = System.Globalization.CultureInfo.InvariantCulture;
            string value = GlobalObjectId.GetGlobalObjectIdSlow(camera).ToString() + "|" +
                camera.worldToCameraMatrix.ToString("R", culture) + "|" + camera.projectionMatrix.ToString("R", culture);
            using var hash = SHA256.Create();
            return Hex(hash.ComputeHash(Encoding.UTF8.GetBytes(value)));
        }

        [CliCommand("lighting_apply_reviewed", Description = "Apply one attached desktop plan to its unchanged saved scene.")]
        public static object ApplyReviewed(JObject args)
        {
            Scene scene = SceneManager.GetActiveScene();
            Reviewable(scene, args);
            var review = stagedLighting ?? throw new CliException("Lighting plan expired. Review it again.");
            review.Check(scene, args);
            review.CheckCamera();
            CheckLightingTargets(scene, review.payload);
            stagedLighting = appliedLighting = null;
            var result = (JObject)Apply(review.payload);
            if ((bool?)result["saved"] != true || scene != SceneManager.GetActiveScene() ||
                scene.path != review.path || scene.isDirty)
                throw new CliException("Lighting save unconfirmed. Inspect Unity before proceeding.");
            appliedLighting = new SettingsReview(scene, review.settings);
            result["settings"] = appliedLighting.settings.DeepClone();
            result["lights"] = LightingList(scene);
            result["epoch"] = Bridge.Epoch;
            result["ticket"] = review.ticket;
            result["restoreTicket"] = appliedLighting.ticket;
            return result;
        }

        [CliCommand("lighting_restore_reviewed", Description = "Restore the last verified ambient, fog and reflection settings without saving.")]
        public static object RestoreReviewed(JObject args)
        {
            Scene scene = SceneManager.GetActiveScene();
            Reviewable(scene, args);
            var review = appliedLighting ?? throw new CliException("Lighting restore expired. Inspect Unity.");
            review.Check(scene, args);
            stagedLighting = appliedLighting = null;
            RestoreRenderSettings(review.payload);
            EditorSceneManager.MarkSceneDirty(scene);
            DynamicGI.UpdateEnvironment();
            if (!JToken.DeepEquals(review.payload, CaptureRenderSettings(true)))
                throw new CliException("Some settings did not restore exactly. Check the unsaved scene in Unity.");
            return new JObject { ["epoch"] = Bridge.Epoch, ["scene"] = scene.path,
                ["ticket"] = review.ticket, ["restored"] = true, ["saved"] = false,
                ["settings"] = CaptureRenderSettings(true) };
        }
    }
}
