using System;
using System.IO;
using System.Linq;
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
            const string name = "Studio Lighting Volume";
            if ((string)spec["name"] != name) throw new CliException("Unexpected lighting Volume.");
            var roots = scene.GetRootGameObjects().Where(go => go.name == name).ToArray();
            if (roots.Length > 1) throw new CliException("Resolve duplicate lighting Volume names in Unity.");
            var existing = roots.FirstOrDefault();
            Volume volume = null;
            if (existing)
            {
                volume = existing.GetComponent<Volume>();
                if (!volume || existing.GetComponents<Component>().Length != 2 ||
                    existing.transform.childCount > 0 || !volume.sharedProfile || !volume.isGlobal ||
                    !AssetDatabase.GetAssetPath(volume.sharedProfile).StartsWith(ProfileDir + "/", StringComparison.Ordinal))
                    throw new CliException("An unrelated object uses the lighting Volume name. Inspect it in Unity.");
                CheckOwner(volume);
            }
            if (spec["enabled"]?.Type != JTokenType.Boolean) throw new CliException("Invalid lighting Volume switch.");
            if (!(bool)spec["enabled"]) return;
            string path = ProjectPaths.NormalizeAssetPath((string)spec["profilePath"]);
            if (path != (string)spec["profilePath"] || !path.StartsWith(ProfileDir + "/", StringComparison.Ordinal) ||
                !path.EndsWith("_Volume.asset", StringComparison.Ordinal) || path.LastIndexOf('/') != ProfileDir.Length)
                throw new CliException("Use a profile inside the Studio lighting directory.");
            string full = ProjectPaths.Root;
            foreach (string part in path.Split('/'))
            {
                full = Path.Combine(full, part);
                if ((Directory.Exists(full) || File.Exists(full)) &&
                    (File.GetAttributes(full) & FileAttributes.ReparsePoint) != 0)
                    throw new CliException("A lighting path is linked outside the project.");
            }
            var profile = AssetDatabase.LoadAssetAtPath<VolumeProfile>(path);
            if (File.Exists(full) || profile)
            {
                if (!profile || !volume || volume.sharedProfile != profile || !AssetDatabase.IsOpenForEdit(path) ||
                    AssetDatabase.LoadAllAssetsAtPath(path).Any(asset => asset && EditorUtility.IsDirty(asset)) ||
                    SceneComponents<Volume>(scene).Any(other => other != volume && other.sharedProfile == profile))
                    throw new CliException("The target profile is shared, modified or unowned. Save a new preset name.");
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
                ["settings"] = stagedLighting.settings.DeepClone() };
        }

        [CliCommand("lighting_apply_reviewed", Description = "Apply one attached desktop plan to its unchanged saved scene.")]
        public static object ApplyReviewed(JObject args)
        {
            Scene scene = SceneManager.GetActiveScene();
            Reviewable(scene, args);
            var review = stagedLighting ?? throw new CliException("Lighting plan expired. Review it again.");
            review.Check(scene, args);
            CheckLightingTargets(scene, review.payload);
            stagedLighting = appliedLighting = null;
            var result = (JObject)Apply(review.payload);
            if ((bool?)result["saved"] != true || scene != SceneManager.GetActiveScene() ||
                scene.path != review.path || scene.isDirty)
                throw new CliException("Lighting save unconfirmed. Inspect Unity before proceeding.");
            appliedLighting = new SettingsReview(scene, review.settings);
            result["settings"] = appliedLighting.settings.DeepClone();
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
