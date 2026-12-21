#if UNITY_6000_0_OR_NEWER
using System;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Security.Cryptography;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    // The desktop never calls the legacy "lighting_bake" with extra arguments.
    // An old Editor could ignore the review and save a different active scene.
    internal static partial class LightingCommands
    {
        const string BakeUnknown = "Bake result unconfirmed. Check the setup and generated files in Unity before continuing.";
        static BakeProposal pendingBake;
        static BakeRun runningBake;

        sealed class BakeProposal
        {
            internal Scene scene;
            internal LightingSettings source;
            internal UnityEngine.Object binding;
            internal Light[] lights;
            internal LightmapBakeType mode;
            internal JObject review;
        }

        static string SceneDigest(string path)
        {
            using var file = File.OpenRead(path);
            if (file.Length == 0 || file.Length > 128L * 1024 * 1024) throw new CliException(BakeStale);
            using var sha = SHA256.Create();
            return Hex(sha.ComputeHash(file));
        }

        static UnityEngine.Object BakeBinding()
        {
            // Capture the scene's settings reference for one Undo, never the
            // shared LightingSettings asset. Fail closed on an unknown Editor.
            var type = typeof(Lightmapping).Assembly.GetType("UnityEditor.LightmapEditorSettings");
            var method = type?.GetMethod("GetLightmapSettings", BindingFlags.Static |
                BindingFlags.Public | BindingFlags.NonPublic, null, Type.EmptyTypes, null);
            var target = method?.Invoke(null, null) as UnityEngine.Object;
            if (!target || EditorUtility.IsPersistent(target))
                throw new CliException("This Editor cannot record the lighting setup for Undo. Bake in Unity.");
            return target;
        }

        static BakeProposal InspectBake(JObject args, JObject plan, string ticket, LightingSettings created = null)
        {
            var scene = SceneManager.GetActiveScene();
            Reviewable(scene, args);
            var mode = MixedBakePlan(plan) ? LightmapBakeType.Mixed : LightmapBakeType.Baked;
            string file = CheckLightingPath(scene.path), scope = EditorSceneDocuments.Scope();
            string guid = AssetDatabase.AssetPathToGUID(scene.path);
            if (EditorSceneDocuments.ProjectAsset(file) != scene.path || scope.Length != 32 ||
                guid.Length != 32 || AssetDatabase.GUIDToAssetPath(guid) != scene.path ||
                (File.GetAttributes(file + ".meta") & FileAttributes.ReparsePoint) != 0)
                throw new CliException(BakeStale);
            Lightmapping.TryGetLightingSettings(out var source);
            if (source && (!EditorUtility.IsPersistent(source) || EditorUtility.IsDirty(source)))
                throw new CliException("Save the current Lighting Settings in Unity first.");
            string folder = scene.path.Substring(0, scene.path.Length - ".unity".Length);
            string settings = scene.path.Substring(0, scene.path.LastIndexOf('/') + 1) + "MAGS-" + ticket + ".lighting";
            string destination = CheckLightingPath(settings);
            if (created ? AssetDatabase.LoadAssetAtPath<LightingSettings>(settings) != created :
                !BakeSlotFree(destination)) throw new CliException(BakeStale);

            var lights = SceneComponents<Light>(scene).Where(l => l.enabled && l.gameObject.activeInHierarchy &&
                (l.type == LightType.Directional || l.type == LightType.Point || l.type == LightType.Spot) &&
                l.lightmapBakeType != mode).ToArray();
            int gi = SceneComponents<MeshRenderer>(scene).Count(r => !SkipRenderer(r) &&
                (GameObjectUtility.GetStaticEditorFlags(r.gameObject) & StaticEditorFlags.ContributeGI) != 0);
            string blocker = "";
            if (Lightmapping.lightingDataAsset || (LightmapSettings.lightmaps?.Length ?? 0) != 0 ||
                !BakeSlotFree(CheckLightingPath(folder)))
                blocker = "Existing lighting data or output folder. Review a replacement bake in Unity.";
            else if (gi == 0)
                blocker = "Mark a visible mesh Contribute GI in Unity and save the scene first.";
            else
            {
                foreach (var light in lights)
                {
                    try { CheckOwner(light); }
                    catch (CliException) { blocker = "A light to change is linked, hidden or locked. Review it in Unity."; break; }
                }
            }
            var review = new JObject {
                ["epoch"] = Bridge.Epoch, ["scene"] = scene.path, ["ticket"] = ticket,
                ["guid"] = guid, ["scope"] = scope, ["file"] = SceneDigest(file),
                ["dependency"] = AssetDatabase.GetAssetDependencyHash(scene.path).ToString(),
                ["plan"] = plan.DeepClone(), ["settings"] = settings, ["output"] = folder,
                ["giStatic"] = gi, ["lightsChanged"] = lights.Length,
                ["copiesSettings"] = source != null, ["blocker"] = blocker
            };
            return new BakeProposal { scene = scene, source = source, mode = mode, lights = lights,
                binding = blocker.Length == 0 ? BakeBinding() : null, review = review };
        }

        // Check actual serialized settings again after import, scene-save
        // callbacks, and at completion. Never recreate or repair a stale asset.
        static bool MatchesSetup(LightingSettings setup, JObject review)
        {
            var plan = (JObject)review["plan"];
            string path = (string)review["settings"];
            return setup && !EditorUtility.IsDirty(setup) && AssetDatabase.GetAssetPath(setup) == path &&
                File.Exists(CheckLightingPath(path)) && AssetDatabase.LoadAssetAtPath<LightingSettings>(path) == setup &&
                setup.bakedGI && setup.mixedBakeMode == MixedLightingMode.Shadowmask &&
                setup.lightmapResolution == (float)plan["lightmapResolution"] &&
                setup.lightmapMaxSize == (int)plan["lightmapMaxSize"] &&
                setup.directSampleCount == (int)plan["directSampleCount"] &&
                setup.indirectSampleCount == (int)plan["indirectSampleCount"];
        }

        static bool SetupAssigned(BakeProposal p, LightingSettings setup) =>
            MatchesSetup(setup, p.review) && Lightmapping.TryGetLightingSettings(out var assigned) &&
            assigned == setup && p.lights.All(l => l && l.gameObject.scene == p.scene && l.lightmapBakeType == p.mode);

        static void CheckBake(BakeProposal prior, JObject args, LightingSettings created = null)
        {
            var live = InspectBake(args, (JObject)prior.review["plan"], (string)prior.review["ticket"], created);
            MatchBakeReview(prior.review, live.review);
            if (live.scene != prior.scene || live.binding != prior.binding || live.source != prior.source ||
                !live.lights.SequenceEqual(prior.lights)) throw new CliException(BakeStale);
        }

        [CliCommand("lighting_bake_reviewed", Exclusive = true,
            Description = "Review or start one first bake for a verified, clean, attached scene.")]
        public static object ReviewedBake(JObject args)
        {
            if (runningBake != null || Application.isBatchMode) throw new CliException(BakeStale);
            if ((string)args["op"] == "review")
            {
                pendingBake = null;
                var proposal = InspectBake(args, args["plan"] as JObject, Guid.NewGuid().ToString("N"));
                if ((string)proposal.review["blocker"] == "") pendingBake = proposal;
                return proposal.review.DeepClone();
            }
            var pending = pendingBake;
            if ((string)args["op"] != "start" || pending == null) throw new CliException(BakeStale);
            MatchBakeReview(pending.review, args["review"]);
            pendingBake = null; // A failed recheck or an uncertain start cannot be replayed.
            CheckBake(pending, args);
            var review = pending.review;
            var plan = (JObject)review["plan"];
            var setup = pending.source ? UnityEngine.Object.Instantiate(pending.source) : new LightingSettings();
            setup.name = "MAGS Lighting";
            setup.bakedGI = true;
            setup.mixedBakeMode = MixedLightingMode.Shadowmask;
            setup.lightmapResolution = (float)plan["lightmapResolution"];
            setup.lightmapMaxSize = (int)plan["lightmapMaxSize"];
            setup.directSampleCount = (int)plan["directSampleCount"];
            setup.indirectSampleCount = (int)plan["indirectSampleCount"];
            string path = (string)review["settings"];
            if (!BakeSlotFree(CheckLightingPath(path))) throw new CliException(BakeStale);
            AssetDatabase.CreateAsset(setup, path);
            // Import callbacks may have changed the scene, settings or lights.
            // Never delete the new file after handing it to the AssetDatabase.
            CheckBake(pending, args, setup);
            if (!MatchesSetup(setup, review)) throw new CliException(BakeStale);

            const string label = "Prepare reviewed lighting bake";
            Undo.IncrementCurrentGroup();
            Undo.SetCurrentGroupName(label);
            Undo.RecordObject(pending.binding, label);
            Lightmapping.lightingSettings = setup;
            foreach (var light in pending.lights)
            {
                Undo.RecordObject(light, label);
                light.lightmapBakeType = pending.mode;
            }
            Undo.FlushUndoRecordObjects();
            Undo.IncrementCurrentGroup();
            var scene = pending.scene;
            string scenePath = (string)review["scene"];
            EditorSceneManager.MarkSceneDirty(scene);
            if (scene != SceneManager.GetActiveScene() || scene.path != scenePath || !SetupAssigned(pending, setup) ||
                SceneDigest(CheckLightingPath(scenePath)) != (string)review["file"] ||
                !EditorSceneManager.SaveScene(scene) || scene.isDirty || scene != SceneManager.GetActiveScene() ||
                scene.path != scenePath || AssetDatabase.AssetPathToGUID(scenePath) != (string)review["guid"] ||
                !SetupAssigned(pending, setup) ||
                Lightmapping.lightingDataAsset || !BakeSlotFree(CheckLightingPath((string)review["output"])))
                throw new CliException(BakeUnknown);
            Reviewable(scene, args);
            var run = runningBake = new BakeRun(pending, setup);
            try
            {
                run.Listen();
                if (!Lightmapping.BakeAsync()) throw new CliException(BakeUnknown);
                return CliAsync.Start<ReviewedBakeJob>(new JObject { ["ticket"] = review["ticket"], ["phase"] = "observing" });
            }
            catch { run.Detach(); throw; }
        }

        sealed class BakeRun
        {
            internal readonly BakeProposal proposal;
            internal readonly LightingSettings setup;
            internal readonly long started = Bridge.UtcNowMs();
            internal bool cancelled, completed;
            internal int starts;
            public BakeRun(BakeProposal p, LightingSettings assigned) { proposal = p; setup = assigned; }
            void Started() { starts++; }
            void Completed() { completed = true; }
            void Cancelled() { cancelled = true; }
            internal void Listen()
            {
                Lightmapping.bakeStarted += Started;
                Lightmapping.bakeCompleted += Completed;
                Lightmapping.bakeCancelled += Cancelled;
            }
            internal void Detach()
            {
                Lightmapping.bakeStarted -= Started;
                Lightmapping.bakeCompleted -= Completed;
                Lightmapping.bakeCancelled -= Cancelled;
                if (runningBake == this) runningBake = null;
            }
            internal bool Owns(string ticket) => (string)proposal.review["ticket"] == ticket &&
                (string)proposal.review["epoch"] == Bridge.Epoch && starts == 1 && !cancelled &&
                SceneManager.sceneCount == 1 && SceneManager.GetActiveScene() == proposal.scene &&
                proposal.scene.path == (string)proposal.review["scene"] && setup &&
                Lightmapping.TryGetLightingSettings(out var assigned) && assigned == setup;
        }

        internal static JObject ReviewedProgress(string ticket)
        {
            if (runningBake == null || !runningBake.Owns(ticket) || !Lightmapping.isRunning)
                throw new CliException(BakeUnknown);
            return new JObject { ["ticket"] = ticket, ["epoch"] = Bridge.Epoch, ["running"] = true,
                ["progress"] = Math.Round(Lightmapping.buildProgress, 4) };
        }

        // No init phase or automatic restart after a reload. An interruption
        // must never cancel a different user's bake or start a second one.
        internal sealed class ReviewedBakeJob : ICliJob
        {
            public void Tick(CliJobContext job)
            {
                var run = runningBake;
                string ticket = (string)job.State["ticket"];
                if (run == null || ticket != (string)run.proposal.review["ticket"])
                {
                    job.Fail(BakeUnknown);
                    return;
                }
                if (Lightmapping.isRunning && !run.cancelled && run.starts <= 1) return;
                try
                {
                    if (!run.Owns(ticket) || !CompletedOnce(run.starts, run.completed, run.cancelled, Lightmapping.isRunning) ||
                        !SetupAssigned(run.proposal, run.setup) ||
                        AssetDatabase.AssetPathToGUID(run.proposal.scene.path) != (string)run.proposal.review["guid"])
                        throw new CliException(BakeUnknown);
                    string data = AssetDatabase.GetAssetPath(Lightmapping.lightingDataAsset);
                    string prefix = (string)run.proposal.review["output"] + "/";
                    var maps = LightmapSettings.lightmaps;
                    bool Produced(string path) => path.StartsWith(prefix, StringComparison.Ordinal) &&
                        File.Exists(CheckLightingPath(path));
                    if (!Produced(data) || maps == null || maps.Length == 0 ||
                        maps.Any(m => m == null || !m.lightmapColor || !Produced(AssetDatabase.GetAssetPath(m.lightmapColor))))
                        throw new CliException(BakeUnknown);
                    job.Complete(new JObject {
                        ["review"] = run.proposal.review.DeepClone(), ["completed"] = true, ["setupSaved"] = true,
                        ["dirty"] = run.proposal.scene.isDirty, ["data"] = data, ["lightmaps"] = maps.Length,
                        ["seconds"] = Math.Round((Bridge.UtcNowMs() - run.started) / 1000.0, 1)
                    });
                }
                finally { run.Detach(); }
            }

            public void Abort(CliJobContext job, string reason)
            {
                if ((string)job.State["ticket"] == (string)runningBake?.proposal.review["ticket"])
                    runningBake?.Detach();
            }
        }
    }
}
#endif
