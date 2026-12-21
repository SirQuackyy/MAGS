using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
#if STUDIO_HAS_TIMELINE
using UnityEditor.Events;
using UnityEngine.Events;
using UnityEngine.Playables;
using UnityEngine.Timeline;
#endif
#if STUDIO_HAS_TIMELINE && STUDIO_HAS_CINEMACHINE3
using Unity.Cinemachine;
using Unity.Cinemachine.TargetTracking;
#endif

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>cutscene_build</c> / <c>cutscene_preview</c> (0.7.0): executes a cutscene plan made by the
    /// studio (<c>studio-core/src/cutscene.rs</c> — every timing and camera decision is in the plan)
    /// and scrubs the result in Edit Mode for contact sheets.
    /// </summary>
    internal static class CutsceneCommands
    {
        [CliCommand("cutscene_build",
            Description = "Build a cutscene from a studio plan: TimelineAsset + PlayableDirector, per-shot (Cinemachine) cameras with key-framed moves, blends, animation/audio/signal tracks, letterbox and fades.")]
        public static object Build(JObject args)
        {
#if STUDIO_HAS_TIMELINE
            return CutsceneBuilder.Build(args);
#else
            throw new CliException("cutscene_build needs the Timeline package (com.unity.timeline 1.5 or newer) — add it with package_add, then retry.");
#endif
        }

#if STUDIO_HAS_TIMELINE
        // Send non-default plans under a distinct wire name. An older bridge
        // taking a queued request after a reload must reject it, never build
        // the same shots with its default camera movement.
        [CliCommand("cutscene_build_curves",
            Description = "Build a Timeline containing explicit Linear or Hold camera position keys.")]
        public static object BuildCurves(JObject args) => CutsceneBuilder.Build(args, requireCurves: true);

        [CliCommand("cutscene_build_verified", Description = "Build only after checking generated Timeline ownership.")]
        public static object BuildVerified(JObject args)
        {
            CutsceneProvenance.Plan(args, required: true);
            return CutsceneBuilder.Build(args);
        }

        [CliCommand("cutscene_preview_verified", Description = "Preview the Timeline for the current cutscene plan.")]
        public static object PreviewVerified(JObject args)
        {
            CutsceneProvenance.Plan(args, required: true);
            return CutscenePreview.Run(args);
        }
#endif

        [CliCommand("cutscene_preview",
            Description = "Scrub a built cutscene's PlayableDirector in Edit Mode and render frames to PNGs (restores the scene objects afterwards).")]
        public static object Preview(JObject args)
        {
#if STUDIO_HAS_TIMELINE
            return CutscenePreview.Run(args);
#else
            throw new CliException("cutscene_preview needs the Timeline package (com.unity.timeline 1.5 or newer).");
#endif
        }
    }

#if STUDIO_HAS_TIMELINE
    internal static class CutsceneBuilder
    {
        internal const string CamerasName = "Cameras";
        internal const string OverlayName = "Overlay";
        internal const string AudioName = "Audio";
        internal const string OutputCameraName = "OutputCamera";
        internal const string RigName = "Rig";

        sealed class ShotObjects
        {
            public string Id;
            public double Start;
            public double End;
            public double ClipStart;
            public GameObject Holder;
            public Transform Rig;
            public Component Camera;
            public AnimationClip Move;
        }

        sealed class AudioLane
        {
            public AudioTrack Track;
            public double End;
        }

        static string Req(JObject o, string key)
        {
            string s = (string)o[key];
            if (string.IsNullOrEmpty(s)) throw new CliException("cutscene plan is missing '" + key + "'");
            return s;
        }

        static Vector3 Vec3(JToken t)
        {
            if (t is JArray a && a.Count == 3) return new Vector3((float)JUtil.Double(a[0], 0), (float)JUtil.Double(a[1], 0), (float)JUtil.Double(a[2], 0));
            return Vector3.zero;
        }

        internal static void EnsureFolder(string assetPath)
        {
            string[] parts = assetPath.Split('/');
            string cur = parts[0];
            for (int i = 1; i < parts.Length; i++)
            {
                string next = cur + "/" + parts[i];
                if (!AssetDatabase.IsValidFolder(next)) AssetDatabase.CreateFolder(cur, parts[i]);
                cur = next;
            }
        }

        /// <summary>The MainCamera-tagged camera in <paramref name="scene"/> only. Never alter a different loaded scene.</summary>
        internal static Camera FindMainCamera(Scene scene)
        {
            foreach (GameObject r in scene.GetRootGameObjects())
            {
                foreach (Camera c in r.GetComponentsInChildren<Camera>(true))
                {
                    if (c.CompareTag("MainCamera")) return c;
                }
            }
            return null;
        }

        static Transform FindOptional(SceneContainer c, string path, string what, JArray warnings)
        {
            if (string.IsNullOrEmpty(path)) return null;
            GameObject go = c.FindOrNull(path);
            if (go == null) warnings.Add(what + " '" + path + "' not found in the scene — placed relative to the world origin");
            return go != null ? go.transform : null;
        }

        static Quaternion Look(Vector3 dir)
        {
            if (dir.sqrMagnitude < 1e-8f) return Quaternion.identity;
            return Vector3.Cross(dir.normalized, Vector3.up).sqrMagnitude < 1e-8f ? Quaternion.FromToRotation(Vector3.forward, dir) : Quaternion.LookRotation(dir, Vector3.up);
        }

        static Quaternion Yaw(Transform t) => t != null ? Quaternion.Euler(0f, t.eulerAngles.y, 0f) : Quaternion.identity;

        internal static AnimationUtility.TangentMode PositionMode(JObject shot, int index)
        {
            var mode = shot["cameraInterpolation"];
            if (mode == null) return AnimationUtility.TangentMode.ClampedAuto;
            if (mode.Type == JTokenType.String)
            {
                switch ((string)mode)
                {
                    case "auto": return AnimationUtility.TangentMode.ClampedAuto;
                    case "linear": return AnimationUtility.TangentMode.Linear;
                    case "hold": return AnimationUtility.TangentMode.Constant;
                }
            }
            throw new CliException($"Shot {index + 1}: cameraInterpolation must be auto, linear or hold.");
        }

        static void SetCurve(AnimationClip clip, string path, Type type, string prop, IList<float> times,
            Func<int, float> value, AnimationUtility.TangentMode mode = AnimationUtility.TangentMode.ClampedAuto)
        {
            clip.SetCurve(path, type, prop, MakeCurve(times, value, mode));
        }

        // Shared with camera readback. Compare against what Build would
        // actually generate, including two-key Auto and padded boundary holds.
        internal static AnimationCurve MakeCurve(IList<float> times, Func<int, float> value,
            AnimationUtility.TangentMode mode)
        {
            var curve = new AnimationCurve();
            for (int i = 0; i < times.Count; i++) curve.AddKey(new Keyframe(times[i], value(i)));
            // Keep the original ease in/out for two Auto keys. Linear and
            // Hold also govern the padded first and last pose of a shot.
            bool manual = mode != AnimationUtility.TangentMode.ClampedAuto;
            if (manual || curve.length > 2)
            {
                for (int i = 0; i < curve.length; i++)
                {
                    if (manual) AnimationUtility.SetKeyBroken(curve, i, true);
                    AnimationUtility.SetKeyLeftTangentMode(curve, i, mode);
                    AnimationUtility.SetKeyRightTangentMode(curve, i, mode);
                }
            }
            return curve;
        }

        public static JObject Build(JObject args, bool requireCurves = false)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode before building a cutscene");
            var plan = args["plan"] as JObject;
            if (plan == null) throw new CliException("missing plan (the studio builds it from Design/cutscenes/<name>.toml)");
            if (JUtil.Int(plan["version"], 0) != 1) throw new CliException("unsupported cutscene plan version " + plan["version"]);
            string name = Req(plan, "name");
            if (PlaytestRecorder.SafeName(name) != name) throw new CliException("invalid cutscene name: " + name);
            string assetDir = ProjectPaths.NormalizeAssetPath(Req(plan, "assetDir"));
            string timelinePath = ProjectPaths.NormalizeAssetPath(Req(plan, "timelinePath"));
            string signalsDir = ProjectPaths.NormalizeAssetPath(Req(plan, "signalsDir"));
            if (!assetDir.StartsWith("Assets/", StringComparison.Ordinal) ||
                !timelinePath.StartsWith(assetDir + "/", StringComparison.Ordinal) ||
                !timelinePath.EndsWith(".playable", StringComparison.Ordinal) ||
                !signalsDir.StartsWith(assetDir + "/", StringComparison.Ordinal))
                throw new CliException("cutscene assets must live under Assets/ in the cutscene's folder");
            string rootName = Req(plan, "rootName");
            double duration = JUtil.Double(plan["duration"], 0);
            if (duration <= 0 || duration > 3600) throw new CliException("cutscene duration out of range");
            if (!(plan["shots"] is JArray rawShots) || rawShots.Count == 0) throw new CliException("the plan has no shots");
            // Validate the entire plan before opening a scene, replacing a
            // generated director or deleting an existing playable.
            var shots = new List<(JObject shot, AnimationUtility.TangentMode mode)>(rawShots.Count);
            for (int i = 0; i < rawShots.Count; i++)
            {
                if (!(rawShots[i] is JObject shot)) throw new CliException($"Shot {i + 1} must be an object.");
                var mode = PositionMode(shot, i);
                if (mode != AnimationUtility.TangentMode.ClampedAuto &&
                    (!(shot["camera"] is JObject camera) || JUtil.Bool(camera["follow"], false) ||
                     !(camera["keys"] is JArray keys) || keys.Count < 2))
                    throw new CliException($"Shot {i + 1}: cameraInterpolation needs position keys and cannot override Follow.");
                shots.Add((shot, mode));
            }
            if (requireCurves && !shots.Any(s => s.mode != AnimationUtility.TangentMode.ClampedAuto))
                throw new CliException("cutscene_build_curves needs at least one linear or hold cameraInterpolation.");

            string planHash = CutsceneProvenance.Plan(args);
            var prior = CutsceneProvenance.Check(timelinePath, rootName);
            string scenePath = CliArgs.Str(args, "scenePath");
            if (string.IsNullOrEmpty(scenePath)) scenePath = (string)plan["scene"];
            bool save = CliArgs.Bool(args, "save", true);
            SceneHandle handle = null;
            bool openedForBuild = false, saved = false;
            Scene scene;
            if (!string.IsNullOrEmpty(scenePath))
            {
                scenePath = ProjectPaths.NormalizeAssetPath(scenePath);
                Scene loaded = SceneManager.GetSceneByPath(scenePath);
                RequireCleanSave(loaded, save, planHash != null);
                openedForBuild = !loaded.IsValid() || !loaded.isLoaded;
                if (openedForBuild && !save)
                    throw new CliException("Open the target scene in Unity before building with save disabled.");
                handle = SceneHandle.Open(scenePath);
                scene = handle.Scene;
            }
            else
            {
                scene = SceneManager.GetActiveScene();
            }
            try
            {
                if (!scene.IsValid() || !scene.isLoaded) throw new CliException("no scene is open");
                RequireCleanSave(scene, save, planHash != null);
                var result = BuildIn(scene, plan, shots, name, timelinePath, assetDir, signalsDir, rootName, duration, save, prior, planHash);
                saved = (bool)result["saved"];
                return result;
            }
            finally
            {
                // Disposing an additive SceneHandle discards unsaved changes. A failed or
                // interrupted write must leave the scene available for manual recovery.
                if (!openedForBuild || CanReleaseBuiltScene(saved, scene.IsValid() && scene.isLoaded && scene.isDirty))
                    handle?.Dispose();
            }
        }

        static bool CanReleaseBuiltScene(bool saved, bool dirty) => saved && !dirty;

        static void RequireCleanSave(Scene scene, bool save, bool verified)
        {
            if (save && scene.IsValid() && scene.isLoaded && scene.isDirty)
                throw new CliException("Save or resolve the scene's unsaved changes in Unity before building the cutscene.");
            if (save && verified && scene.IsValid() && scene.isLoaded && string.IsNullOrEmpty(scene.path))
                throw new CliException("Save the untitled scene in Unity before building a verified cutscene with save enabled.");
        }

        // Never take ownership of an artist's scene object or an orphaned
        // playable just because its display name matches the script.
        internal static GameObject OwnedRoot(Scene scene, string rootName, string timelinePath)
        {
            if (string.IsNullOrEmpty(rootName) || rootName.Contains("/") || rootName.Contains("\\"))
                throw new CliException("A cutscene must have a single root name.");
            var roots = scene.GetRootGameObjects().Where(r => r.name == rootName).Take(2).ToArray();
            var asset = AssetDatabase.LoadMainAssetAtPath(timelinePath);
            if (roots.Length == 0)
            {
                if (asset != null || File.Exists(timelinePath) || Directory.Exists(timelinePath) || File.Exists(timelinePath + ".meta"))
                    throw new CliException("A playable already exists without its matching scene root. Restore the director or choose another cutscene name.");
                return null;
            }
            if (roots.Length != 1)
                throw new CliException("Multiple scene roots share the cutscene name. Resolve the duplicate before rebuilding.");
            var root = roots[0];
            var directors = root.GetComponents<PlayableDirector>();
            if (!(asset is TimelineAsset) || AssetDatabase.GetAssetPath(asset) != timelinePath ||
                PrefabUtility.IsPartOfPrefabInstance(root) || directors.Length != 1 ||
                directors[0].playableAsset != asset || root.GetComponents<SignalReceiver>().Length != 1 ||
                root.transform.Find(CamerasName) == null)
                throw new CliException("The named root and Timeline do not match a generated rig. Restore the original director or use another cutscene name.");
            // A director can also live on a different, inactive root or
            // in another loaded scene. Replacing its shared asset would break it.
            if (Resources.FindObjectsOfTypeAll<PlayableDirector>().Any(other =>
                    other && other != directors[0] && other.gameObject.scene.IsValid() &&
                    other.gameObject.scene.isLoaded && other.playableAsset == asset))
                throw new CliException("Another loaded director uses this Timeline. Give the cutscene its own asset before rebuilding.");
            if (CutsceneProvenance.Check(timelinePath, rootName) != asset)
                throw new CliException("The generated Timeline changed. Review it in Unity.");
            CutsceneProvenance.RequireRig(timelinePath, root);
            return root;
        }

        static void RequireIndependentInputs(JObject plan, GameObject old)
        {
            void CheckTarget(string path)
            {
                string target = path?.Trim().Trim('/');
                if (target == old.name || (target != null && target.StartsWith(old.name + "/", StringComparison.Ordinal)))
                    throw new CliException("A cue or camera targets the rig being replaced. Choose a separate scene object.");
            }
            var main = FindMainCamera(old.scene);
            if (main && (main.transform == old.transform || main.transform.IsChildOf(old.transform)))
                throw new CliException("Move the Main Camera outside the generated rig before rebuilding.");
            foreach (var shot in (JArray)plan["shots"])
            {
                CheckTarget((string)shot["camera"]?["subject"]);
                CheckTarget((string)shot["camera"]?["lookAt"]);
            }
            foreach (var key in new[] { "animations", "signals" })
                if (plan[key] is JArray cues)
                    foreach (var cue in cues.OfType<JObject>()) CheckTarget((string)cue["target"]);
        }

        static JObject BuildIn(Scene scene, JObject plan, List<(JObject shot, AnimationUtility.TangentMode mode)> shots,
            string name, string timelinePath, string assetDir, string signalsDir, string rootName, double duration, bool save,
            TimelineAsset prior, string planHash)
        {
            var warnings = new JArray();
            if (plan["warnings"] is JArray pw)
            {
                foreach (JToken w in pw) warnings.Add(w);
            }
            var assets = new JArray();
            SceneContainer container = SceneContainer.ForScene(scene);

            // A rebuild replaces the previous one but keeps the signal reactions the developer wired.
            var kept = new List<KeyValuePair<SignalAsset, UnityEvent>>();
            GameObject old = OwnedRoot(scene, rootName, timelinePath);
            if (!ReferenceEquals(prior, old ? old.GetComponent<PlayableDirector>().playableAsset : null))
                throw new CliException("The cutscene destination changed while opening the scene. Review it in Unity.");
            RequireCleanSave(scene, save, planHash != null);
            if (old != null)
            {
                CutsceneProvenance.RequireReusableReactions(old);
                SignalReceiver oldReceiver = old.GetComponent<SignalReceiver>();
                if (oldReceiver != null)
                {
                    if (planHash != null)
                        RequireCompatibleAnimatorLinks(oldReceiver, container, plan["signals"] as JArray, signalsDir);
                    for (int i = 0; i < oldReceiver.Count(); i++)
                    {
                        SignalAsset a = oldReceiver.GetSignalAssetAtIndex(i);
                        UnityEvent r = oldReceiver.GetReactionAtIndex(i);
                        if (a != null && r != null) kept.Add(new KeyValuePair<SignalAsset, UnityEvent>(a, r));
                    }
                }
                RequireIndependentInputs(plan, old);
                CutsceneProvenance.RequirePrivateRig(old, timelinePath);
                CutsceneProvenance.RequirePrivatePlayable(timelinePath, scene.path);
            }

            EnsureFolder(assetDir);
            EnsureFolder(signalsDir);
            if (!ReferenceEquals(CutsceneProvenance.Check(timelinePath, rootName), prior))
                throw new CliException("Timeline changed during the build. Inspect the rig and asset in Unity.");
            using var replacement = prior ? new CutsceneReplacement(old, prior, timelinePath) : null;
            string output = replacement?.StagingPath ?? timelinePath;
            if (CutsceneProvenance.Check(output, rootName))
                throw new CliException("The Timeline destination is occupied. Review the asset in Unity.");
            var timeline = ScriptableObject.CreateInstance<TimelineAsset>();
            AssetDatabase.CreateAsset(timeline, output);
            if (!timeline || AssetDatabase.GetAssetPath(timeline) != output)
                throw new CliException("Unity did not create the requested Timeline.");
            timeline.durationMode = TimelineAsset.DurationMode.FixedLength;
            timeline.fixedDuration = duration;
            assets.Add(timelinePath);

            var root = new GameObject(replacement?.StagingName ?? rootName);
            SceneManager.MoveGameObjectToScene(root, scene);
            Undo.RegisterCreatedObjectUndo(root, replacement?.GroupName ?? "Build cutscene");
            var director = root.AddComponent<PlayableDirector>();
            director.playableAsset = timeline;
            director.playOnAwake = false;
            director.extrapolationMode = DirectorWrapMode.None;
            var receiver = root.AddComponent<SignalReceiver>();
            var camerasGo = new GameObject(CamerasName);
            camerasGo.transform.SetParent(root.transform, false);

            Camera main = FindMainCamera(scene);
            var shotObjs = new List<ShotObjects>();
            foreach (var item in shots)
                shotObjs.Add(CreateShot(item.shot, item.mode, camerasGo.transform, container, main, warnings));

            GroupTrack cams = timeline.CreateTrack<GroupTrack>(null, "Cameras");
            string cameraMode;
#if STUDIO_HAS_CINEMACHINE3
            cameraMode = "cinemachine";
            // The Cinemachine cameras live in an inactive group that is active only while the
            // cutscene plays, so they never take over the gameplay camera.
            camerasGo.SetActive(false);
            ActivationTrack camsActive = timeline.CreateTrack<ActivationTrack>(cams, "Cameras active");
            camsActive.postPlaybackState = ActivationTrack.PostPlaybackState.Inactive;
            TimelineClip ac = camsActive.CreateDefaultClip();
            ac.start = 0;
            ac.duration = duration;
            ac.displayName = "Cutscene";
            director.SetGenericBinding(camsActive, camerasGo);

            CinemachineBrain brain = main != null ? main.GetComponent<CinemachineBrain>() : null;
            if (main == null)
            {
                var outputCamera = new GameObject(OutputCameraName);
                outputCamera.transform.SetParent(camerasGo.transform, false);
                Camera oc = outputCamera.AddComponent<Camera>();
                oc.depth = 100;
                brain = outputCamera.AddComponent<CinemachineBrain>();
                warnings.Add("no MainCamera in the scene: added Cutscene/" + CamerasName + "/" + OutputCameraName + " (active during the cutscene only)");
            }
            else if (brain == null)
            {
                brain = Undo.AddComponent<CinemachineBrain>(main.gameObject);
                warnings.Add("added a CinemachineBrain to '" + main.name + "' — it only moves the camera while a Cinemachine camera is live (during the cutscene)");
            }
            CinemachineTrack cmTrack = timeline.CreateTrack<CinemachineTrack>(cams, "Shots");
            director.SetGenericBinding(cmTrack, brain);
            foreach (ShotObjects so in shotObjs)
            {
                TimelineClip tc = cmTrack.CreateClip<CinemachineShot>();
                tc.start = so.ClipStart;
                tc.duration = Math.Max(0.05, so.End - so.ClipStart);
                tc.displayName = so.Id;
                var shotAsset = (CinemachineShot)tc.asset;
                shotAsset.DisplayName = so.Id;
                shotAsset.VirtualCamera.exposedName = GUID.Generate().ToString();
                director.SetReferenceValue(shotAsset.VirtualCamera.exposedName, so.Camera);
            }
#else
            cameraMode = "cameras";
            warnings.Add("Cinemachine 3 is not installed: plain cameras with hard cuts (add com.unity.cinemachine 3.x for blends and live look-at)");
            foreach (ShotObjects so in shotObjs)
            {
                ActivationTrack at = timeline.CreateTrack<ActivationTrack>(cams, "Shot " + so.Id);
                at.postPlaybackState = ActivationTrack.PostPlaybackState.Inactive;
                TimelineClip tc = at.CreateDefaultClip();
                tc.start = so.Start;
                tc.duration = Math.Max(0.05, so.End - so.Start);
                tc.displayName = so.Id;
                director.SetGenericBinding(at, so.Holder);
            }
#endif
            // camera moves: curves on the Rig child, so Timeline's root-motion offsets never apply
            foreach (ShotObjects so in shotObjs)
            {
                if (so.Move == null) continue;
                AssetDatabase.AddObjectToAsset(so.Move, timeline);
                AnimationTrack mt = timeline.CreateTrack<AnimationTrack>(cams, "Move " + so.Id);
                TimelineClip tc = mt.CreateClip(so.Move);
                tc.start = so.ClipStart;
                tc.duration = Math.Max(0.05, so.End - so.ClipStart);
                tc.displayName = "move " + so.Id;
                if (tc.asset is AnimationPlayableAsset apa) apa.removeStartOffset = false;
                director.SetGenericBinding(mt, so.Holder.GetComponent<Animator>());
            }

            int animClips = AddAnimations(timeline, director, container, plan["animations"] as JArray, duration, warnings);
            int audioClips = AddAudio(timeline, director, root, plan["audio"] as JArray, duration, warnings);

            // kept reactions first: they win over auto-wired triggers
            int keptCount = 0;
            foreach (KeyValuePair<SignalAsset, UnityEvent> kv in kept)
            {
                if (kv.Key != null && receiver.GetReaction(kv.Key) == null)
                {
                    receiver.AddReaction(kv.Key, kv.Value);
                    keptCount++;
                }
            }
            int wired;
            int signals = AddSignals(timeline, director, receiver, container, plan["signals"] as JArray, signalsDir, assets, warnings, out wired);
            bool overlay = AddOverlay(timeline, director, root, (float)JUtil.Double(plan["letterbox"], 0), plan["fadeKeys"] as JArray, duration, warnings);

            EditorUtility.SetDirty(timeline);
            AssetDatabase.SaveAssetIfDirty(timeline);
            replacement?.Publish(root, timeline);
            bool recorded = CutsceneProvenance.Record(timeline, timelinePath, root, planHash);
            if (replacement != null)
            {
                replacement.Retire(recorded);
                assets.Add(replacement.RecoveryPath);
                warnings.Add("Previous Timeline retained for recovery at " + replacement.RecoveryPath + ".");
            }
            if (!recorded)
                warnings.Add("Timeline built without a verified ownership record. Inspect the asset in Unity. An automatic replacement is blocked.");
            EditorSceneManager.MarkSceneDirty(scene);
            bool saved = save && !string.IsNullOrEmpty(scene.path) && EditorSceneManager.SaveScene(scene);
            if (save && !string.IsNullOrEmpty(scene.path) && !CanReleaseBuiltScene(saved, scene.isDirty))
                throw new CliException("The Timeline was generated but a clean scene save was not confirmed. Inspect the open scene in Unity before rebuilding.");
            replacement?.Commit();
            Selection.activeGameObject = root;
            return new JObject
            {
                ["timeline"] = timelinePath,
                ["planVerified"] = recorded && planHash != null,
                ["planSha256"] = planHash,
                ["root"] = StudioRequests.HierarchyPath(root.transform),
                ["scene"] = scene.path,
                ["saved"] = saved,
                ["cameraMode"] = cameraMode,
                ["durationS"] = duration,
                ["shots"] = shotObjs.Count,
                ["tracks"] = timeline.outputTrackCount,
                ["animationClips"] = animClips,
                ["audioClips"] = audioClips,
                ["signals"] = signals,
                ["triggersWired"] = wired,
                ["keptReactions"] = keptCount,
                ["overlay"] = overlay,
                ["assets"] = assets,
                ["warnings"] = warnings,
                ["next"] = "Check framing with cutscene_preview; play it from code with GetComponent<PlayableDirector>().Play() on " + rootName + ".",
            };
        }

        static ShotObjects CreateShot(JObject shot, AnimationUtility.TangentMode positionMode, Transform parent,
            SceneContainer c, Camera main, JArray warnings)
        {
            string id = Req(shot, "id");
            var cam = shot["camera"] as JObject;
            if (cam == null) throw new CliException("shot '" + id + "' has no camera");
            var so = new ShotObjects
            {
                Id = id,
                Start = JUtil.Double(shot["start"], 0),
                End = JUtil.Double(shot["end"], 0),
                ClipStart = JUtil.Double(shot["clipStart"], 0),
            };
            var holder = new GameObject("Shot_" + id);
            holder.transform.SetParent(parent, false);
            holder.AddComponent<Animator>(); // binding for the move track (curves animate the Rig child)
            var rig = new GameObject(RigName).transform;
            rig.SetParent(holder.transform, false);
            so.Holder = holder;
            so.Rig = rig;

            float fov = Mathf.Clamp((float)JUtil.Double(cam["fov"], 40), 5f, 120f);
            bool subjectSpace = ((string)cam["space"] ?? "subject") == "subject";
            Transform subject = FindOptional(c, (string)cam["subject"], "shot " + id + " subject", warnings);
            Transform lookAt = FindOptional(c, (string)cam["lookAt"], "shot " + id + " look_at", warnings);
            bool lookForward = JUtil.Bool(cam["lookForward"], false);
            bool follow = JUtil.Bool(cam["follow"], false) && subject != null;
            float lookHeight = (float)JUtil.Double(cam["lookHeight"], 1.5);
            Transform aim = lookForward ? null : (lookAt != null ? lookAt : subject);

            var times = new List<float>();
            var positions = new List<Vector3>();
            if (cam["keys"] is JArray keys)
            {
                foreach (JToken k in keys)
                {
                    Vector3 o = Vec3(k["offset"]);
                    times.Add((float)JUtil.Double(k["t"], 0));
                    positions.Add(subjectSpace && subject != null ? subject.position + Yaw(subject) * o : o);
                }
            }
            if (positions.Count == 0)
            {
                times.Add(0f);
                positions.Add(Vector3.zero);
            }
            Vector3 AimPoint(int i)
            {
                if (lookForward && subject != null) return subject.position + Yaw(subject) * Vector3.forward * 5f + Vector3.up * lookHeight;
                if (aim != null) return aim.position + Vector3.up * lookHeight;
                return positions[i] + Vector3.forward;
            }
            var rotations = new List<Quaternion>();
            for (int i = 0; i < positions.Count; i++)
            {
                Quaternion q = Look(AimPoint(i) - positions[i]);
                if (i > 0 && Quaternion.Dot(rotations[i - 1], q) < 0f) q = new Quaternion(-q.x, -q.y, -q.z, -q.w);
                rotations.Add(q);
            }
            rig.position = positions[0];
            rig.rotation = rotations[0];

            bool animatePosition = true;
            bool animateRotation = true;
#if STUDIO_HAS_CINEMACHINE3
            CinemachineCamera vcam = rig.gameObject.AddComponent<CinemachineCamera>();
            LensSettings lens = vcam.Lens;
            lens.FieldOfView = fov;
            if (main != null)
            {
                lens.NearClipPlane = main.nearClipPlane;
                lens.FarClipPlane = main.farClipPlane;
            }
            vcam.Lens = lens;
            if (aim != null)
            {
                vcam.LookAt = aim;
                CinemachineHardLookAt look = rig.gameObject.AddComponent<CinemachineHardLookAt>();
                look.LookAtOffset = new Vector3(0f, lookHeight, 0f);
                animateRotation = false; // Cinemachine aims at the (possibly moving) target
            }
            if (follow)
            {
                vcam.Follow = subject;
                CinemachineFollow f = rig.gameObject.AddComponent<CinemachineFollow>();
                f.FollowOffset = cam["keys"] is JArray ks && ks.Count > 0 ? Vec3(ks[0]["offset"]) : new Vector3(0f, 1.8f, -4f);
                TrackerSettings ts = f.TrackerSettings;
                ts.BindingMode = BindingMode.LockToTargetWithWorldUp;
                f.TrackerSettings = ts;
                animatePosition = false;
            }
            so.Camera = vcam;
#else
            Camera pc = rig.gameObject.AddComponent<Camera>();
            if (main != null)
            {
                pc.CopyFrom(main);
                pc.depth = main.depth + 1f;
                pc.targetTexture = null;
            }
            pc.fieldOfView = fov;
            pc.enabled = true;
            holder.SetActive(false); // the shot's activation track turns it on at its cut
            so.Camera = pc;
#endif
            if (animatePosition || animateRotation)
            {
                var clip = new AnimationClip { name = "Camera_" + id, frameRate = 60f };
                if (animatePosition)
                {
                    SetCurve(clip, RigName, typeof(Transform), "m_LocalPosition.x", times, i => positions[i].x, positionMode);
                    SetCurve(clip, RigName, typeof(Transform), "m_LocalPosition.y", times, i => positions[i].y, positionMode);
                    SetCurve(clip, RigName, typeof(Transform), "m_LocalPosition.z", times, i => positions[i].z, positionMode);
                }
                if (animateRotation)
                {
                    SetCurve(clip, RigName, typeof(Transform), "m_LocalRotation.x", times, i => rotations[i].x);
                    SetCurve(clip, RigName, typeof(Transform), "m_LocalRotation.y", times, i => rotations[i].y);
                    SetCurve(clip, RigName, typeof(Transform), "m_LocalRotation.z", times, i => rotations[i].z);
                    SetCurve(clip, RigName, typeof(Transform), "m_LocalRotation.w", times, i => rotations[i].w);
                    clip.EnsureQuaternionContinuity();
                }
                so.Move = clip;
            }
            return so;
        }

        internal static AnimationClip LoadClip(string path)
        {
            int hash = path.IndexOf('#');
            if (hash < 0) return AssetDatabase.LoadAssetAtPath<AnimationClip>(ProjectPaths.NormalizeAssetPath(path));
            string file = ProjectPaths.NormalizeAssetPath(path.Substring(0, hash));
            string clipName = path.Substring(hash + 1);
            return AssetDatabase.LoadAllAssetsAtPath(file).OfType<AnimationClip>()
                .FirstOrDefault(x => x.name == clipName && !x.name.StartsWith("__preview__", StringComparison.Ordinal));
        }

        static string Leaf(string path)
        {
            int i = path.LastIndexOf('/');
            return i >= 0 ? path.Substring(i + 1) : path;
        }

        static int AddAnimations(TimelineAsset timeline, PlayableDirector director, SceneContainer c, JArray list, double duration, JArray warnings)
        {
            if (list == null || list.Count == 0) return 0;
            GroupTrack group = timeline.CreateTrack<GroupTrack>(null, "Animation");
            var byTarget = new Dictionary<string, AnimationTrack>();
            int n = 0;
            foreach (JToken t in list)
            {
                string target = (string)t["target"];
                string clipPath = (string)t["clip"];
                double time = JUtil.Double(t["time"], 0);
                GameObject go = string.IsNullOrEmpty(target) ? null : c.FindOrNull(target);
                if (go == null)
                {
                    warnings.Add("animation target '" + target + "' not found — clip " + clipPath + " skipped");
                    continue;
                }
                AnimationClip clip;
                try
                {
                    clip = LoadClip(clipPath ?? "");
                }
                catch (CliException e)
                {
                    warnings.Add("animation " + clipPath + ": " + e.Message);
                    continue;
                }
                if (clip == null)
                {
                    warnings.Add("animation clip " + clipPath + " not found — skipped");
                    continue;
                }
                Animator animator = go.GetComponent<Animator>();
                if (animator == null)
                {
                    animator = Undo.AddComponent<Animator>(go);
                    warnings.Add("added an Animator to '" + target + "' for its cutscene animation");
                }
                if (!byTarget.TryGetValue(target, out AnimationTrack track))
                {
                    track = timeline.CreateTrack<AnimationTrack>(group, Leaf(target));
                    track.trackOffset = TrackOffset.ApplySceneOffsets; // play where the character stands
                    director.SetGenericBinding(track, animator);
                    byTarget[target] = track;
                }
                TimelineClip tc = track.CreateClip(clip);
                tc.start = time;
                double len = t["duration"] != null && t["duration"].Type != JTokenType.Null ? JUtil.Double(t["duration"], clip.length) : clip.length;
                tc.duration = Math.Max(0.05, Math.Min(len, duration - time));
                n++;
            }
            return n;
        }

        static int AddAudio(TimelineAsset timeline, PlayableDirector director, GameObject root, JArray list, double duration, JArray warnings)
        {
            if (list == null || list.Count == 0) return 0;
            GroupTrack group = timeline.CreateTrack<GroupTrack>(null, "Dialogue");
            var audioRoot = new GameObject(AudioName);
            audioRoot.transform.SetParent(root.transform, false);
            var lanes = new List<AudioLane>();
            int n = 0;
            foreach (JToken t in list)
            {
                string path = (string)t["path"];
                double time = JUtil.Double(t["time"], 0);
                AudioClip clip = null;
                try
                {
                    clip = AssetDatabase.LoadAssetAtPath<AudioClip>(ProjectPaths.NormalizeAssetPath(path ?? ""));
                }
                catch (CliException)
                {
                    clip = null;
                }
                if (clip == null)
                {
                    warnings.Add("voice clip " + path + " not found — line " + (string)t["line"] + " has no audio");
                    continue;
                }
                AudioLane lane = lanes.FirstOrDefault(l => l.End <= time + 1e-6);
                if (lane == null)
                {
                    var src = new GameObject("Lane" + (lanes.Count + 1)).AddComponent<AudioSource>();
                    src.transform.SetParent(audioRoot.transform, false);
                    src.playOnAwake = false;
                    src.spatialBlend = 0f;
                    lane = new AudioLane { Track = timeline.CreateTrack<AudioTrack>(group, "Dialogue " + (lanes.Count + 1)) };
                    director.SetGenericBinding(lane.Track, src);
                    lanes.Add(lane);
                }
                TimelineClip tc = lane.Track.CreateClip(clip);
                tc.start = time;
                tc.duration = Math.Max(0.05, Math.Min(clip.length, duration - time));
                tc.displayName = (string)t["line"] ?? clip.name;
                lane.End = tc.start + tc.duration;
                n++;
            }
            return n;
        }

        static string SignalFileName(string name)
        {
            var sb = new System.Text.StringBuilder();
            foreach (char ch in name)
            {
                sb.Append(char.IsLetterOrDigit(ch) || ch == '-' || ch == '_' || ch == '.' ? ch : '_');
            }
            string s = sb.ToString().Trim('.');
            return s.Length == 0 ? "Signal" : s;
        }

        static string SignalText(JToken cue, string field) =>
            cue is JObject && cue[field]?.Type == JTokenType.String ? (string)cue[field] : "";

        // Each segment must identify one scene object. Transform.Find silently
        // picks one of two same-name siblings, even when both own Animators.
        internal static string ResolveAnimator(SceneContainer container, string path, out Animator animator,
            out UnityEditor.Animations.AnimatorController controller, int remaining = int.MaxValue)
        {
            animator = null;
            controller = null;
            if (string.IsNullOrWhiteSpace(path) || path.Length > 256 || path.Contains("\\") ||
                path.Split('/').Any(s => s.Length == 0 || s == "." || s == ".."))
                return "choose an exact root-to-object hierarchy path";
            Transform parent = null;
            foreach (var part in path.Split('/'))
            {
                remaining -= parent ? parent.childCount : container.PrefabRoot ? 1 : container.Scene.rootCount;
                if (remaining < 0) return "too many siblings to verify this hierarchy path";
                var nodes = parent == null ? container.Roots.Select(g => g.transform) : parent.Cast<Transform>();
                var matches = nodes.Where(t => t.name == part).Take(2).ToArray();
                if (matches.Length == 0) return "target not found. Check the hierarchy path";
                if (matches.Length != 1) return "ambiguous target. Give each sibling a unique name";
                parent = matches[0];
            }
            animator = parent.GetComponent<Animator>();
            if (!animator) return "add an Animator to that exact object";
            RuntimeAnimatorController runtime = animator.runtimeAnimatorController;
            // Animator.parameters may be empty in Edit Mode for an uninitialized
            // or inactive actor. Read the actual controller asset instead.
            for (int i = 0; i < 8 && runtime is AnimatorOverrideController over; i++)
                runtime = over.runtimeAnimatorController;
            controller = runtime as UnityEditor.Animations.AnimatorController;
            return controller ? null : "assign an Animator Controller to the target";
        }

        static string TriggerIssue(SceneContainer container, string path, string parameter, out Animator animator)
        {
            animator = null;
            if (string.IsNullOrWhiteSpace(parameter)) return "choose a named Trigger parameter";
            var issue = ResolveAnimator(container, path, out animator, out var controller);
            if (issue != null) return issue;
            var hash = Animator.StringToHash(parameter);
            var found = controller.parameters.Where(p => p.nameHash == hash).Take(2).ToArray();
            if (found.Length != 1 || found[0].name != parameter)
                return "choose a unique, case-sensitive parameter on the target controller";
            if (found[0].type != AnimatorControllerParameterType.Trigger)
                return "parameter is " + found[0].type + ". Choose a Trigger parameter";
            return null;
        }

        // UnityEvent exposes the persistent method and receiver, but not its
        // static string argument. Read that argument from the serialized
        // receiver. Unknown layouts cannot prove that a prior link still fits.
        static bool CompatibleReaction(SignalReceiver receiver, SignalAsset asset, UnityEvent reaction,
            Animator animator, string parameter, out bool matched)
        {
            matched = false;
            for (int i = 0; i < reaction.GetPersistentEventCount(); i++)
            {
                if (reaction.GetPersistentMethodName(i) != nameof(Animator.SetTrigger)) continue;
                var target = reaction.GetPersistentTarget(i);
                if (target && !(target is Animator)) continue; // a developer's own method
                if (!target || target != animator) return false;
                int index = 0;
                while (index < receiver.Count() && receiver.GetSignalAssetAtIndex(index) != asset) index++;
                if (index >= receiver.Count()) return false;
                using var serialized = new SerializedObject(receiver);
                var calls = serialized.FindProperty("m_Events.m_Events.Array.data[" + index + "].m_PersistentCalls.m_Calls");
                if (calls == null || !calls.isArray || calls.arraySize != reaction.GetPersistentEventCount()) return false;
                var call = calls.GetArrayElementAtIndex(i);
                if (call.FindPropertyRelative("m_Mode")?.intValue != (int)PersistentListenerMode.String ||
                    call.FindPropertyRelative("m_Arguments.m_StringArgument")?.stringValue != parameter) return false;
                matched = reaction.GetPersistentListenerState(i) != UnityEventCallState.Off || matched;
            }
            return true;
        }

        // Two hierarchy paths such as Left/Gate and Right/Gate generate the
        // same Gate.Open.signal. Never replace a working rig and only then
        // discover that its preserved SetTrigger points at the other actor.
        // RequireReusableReactions has already validated the listener objects.
        static void RequireCompatibleAnimatorLinks(SignalReceiver receiver, SceneContainer scene, JArray cues, string signalsDir)
        {
            if (cues == null || cues.Count == 0) return;
            var retained = new Dictionary<string, (SignalAsset asset, UnityEvent reaction)>(StringComparer.OrdinalIgnoreCase);
            for (int i = 0; i < receiver.Count(); i++)
            {
                var asset = receiver.GetSignalAssetAtIndex(i);
                var reaction = receiver.GetReactionAtIndex(i);
                var path = AssetDatabase.GetAssetPath(asset);
                if (string.IsNullOrEmpty(path) || !path.StartsWith(signalsDir + "/", StringComparison.OrdinalIgnoreCase)) continue;
                for (int j = 0; j < reaction.GetPersistentEventCount(); j++)
                {
                    if (reaction.GetPersistentMethodName(j) != nameof(Animator.SetTrigger) ||
                        !(reaction.GetPersistentTarget(j) is Animator)) continue;
                    if (retained.ContainsKey(path))
                        throw new CliException("Multiple retained Animator reactions share a signal path. Review SignalReceiver before rebuilding.");
                    retained.Add(path, (asset, reaction));
                    break;
                }
            }
            if (retained.Count == 0) return;
            var aliases = new Dictionary<string, string>(StringComparer.OrdinalIgnoreCase);
            foreach (var cue in cues)
            {
                var name = SignalText(cue, "name");
                if (string.IsNullOrWhiteSpace(name)) continue;
                var path = signalsDir + "/" + SignalFileName(name) + ".signal";
                if (!retained.TryGetValue(path, out var existing)) continue;
                var parameter = SignalText(cue, "trigger");
                if (SignalText(cue, "kind") != "trigger" || AssetDatabase.GetAssetPath(existing.asset) != path ||
                    AssetDatabase.LoadAssetAtPath<SignalAsset>(path) != existing.asset ||
                    (aliases.TryGetValue(path, out var previous) && previous != name) ||
                    TriggerIssue(scene, SignalText(cue, "target"), parameter, out var actor) != null ||
                    !CompatibleReaction(receiver, existing.asset, existing.reaction, actor, parameter, out _))
                    throw new CliException("Timeline conflict: '" + name + "' would reuse an incompatible Animator link. " +
                        "Review the retained SetTrigger in SignalReceiver or choose a different signal name before rebuilding.");
                aliases[path] = name;
            }
        }

        static int AddSignals(TimelineAsset timeline, PlayableDirector director, SignalReceiver receiver, SceneContainer c, JArray list, string signalsDir, JArray assets, JArray warnings, out int wired)
        {
            wired = 0;
            if (list == null || list.Count == 0) return 0;

            // A SignalAsset is the key, not merely a label. Preflight the
            // whole set before the first marker can attach a wrong listener.
            var triggers = new Dictionary<string, (string name, string target, string parameter)>(StringComparer.OrdinalIgnoreCase);
            var other = new Dictionary<string, (string name, string kind)>(StringComparer.OrdinalIgnoreCase);
            var conflictingTriggers = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            var conflictingOther = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            foreach (var cue in list)
            {
                var name = SignalText(cue, "name");
                if (name.Length == 0) continue;
                var key = SignalFileName(name);
                var kind = SignalText(cue, "kind");
                if (kind == "trigger")
                {
                    var meaning = (name, SignalText(cue, "target"), SignalText(cue, "trigger"));
                    if (triggers.TryGetValue(key, out var prior) && prior != meaning) conflictingTriggers.Add(key);
                    triggers[key] = meaning;
                }
                else
                {
                    var meaning = (name, kind);
                    if (other.TryGetValue(key, out var prior) && prior != meaning) conflictingOther.Add(key);
                    other[key] = meaning;
                }
            }

            SignalTrack track = null;
            // Count distinct working bindings, including those retained from
            // the last build. Several marker times may use the same reaction.
            var linked = new HashSet<SignalAsset>();
            var cache = new Dictionary<string, SignalAsset>(StringComparer.OrdinalIgnoreCase);
            int n = 0;
            foreach (var cue in list)
            {
                string name = SignalText(cue, "name");
                if (string.IsNullOrWhiteSpace(name))
                {
                    warnings.Add("Skipped unnamed signal. Give the cue a unique name.");
                    continue;
                }
                string key = SignalFileName(name);
                bool link = SignalText(cue, "kind") == "trigger";
                if (link ? conflictingTriggers.Contains(key) || other.ContainsKey(key) : conflictingOther.Contains(key))
                {
                    warnings.Add("Skipped '" + name + "': conflicting signal asset names. Rename the cues or their target objects.");
                    continue;
                }
                var target = SignalText(cue, "target");
                var parameter = SignalText(cue, "trigger");
                string label = "Trigger '" + name + "' on '" + target + "' (" + parameter + "): ";
                Animator animator = null;
                if (link)
                {
                    var issue = TriggerIssue(c, target, parameter, out animator);
                    if (issue != null) { warnings.Add(label + issue + ". Link skipped."); continue; }
                }
                if (!cache.TryGetValue(key, out SignalAsset asset))
                {
                    string path = signalsDir + "/" + key + ".signal";
                    asset = AssetDatabase.LoadAssetAtPath<SignalAsset>(path);
                    if ((asset && AssetDatabase.GetAssetPath(asset) != path) ||
                        (!asset && (File.Exists(path) || AssetDatabase.LoadMainAssetAtPath(path) != null)))
                    {
                        warnings.Add("Skipped '" + name + "': another asset occupies " + path + ". Choose a different signal name.");
                        continue;
                    }
                    if (!asset)
                    {
                        asset = ScriptableObject.CreateInstance<SignalAsset>();
                        AssetDatabase.CreateAsset(asset, path);
                        if (AssetDatabase.LoadAssetAtPath<SignalAsset>(path) != asset)
                        {
                            warnings.Add("Could not create " + path + ". Check the signal folder and file name.");
                            continue;
                        }
                    }
                    cache[key] = asset;
                    assets.Add(path);
                }

                var existing = receiver.GetReaction(asset);
                // A former trigger's asset can reappear as an ordinary signal
                // or dialogue marker. Never fire the old Animator by accident.
                // Keep the serialized reaction for the designer to inspect.
                if (existing != null)
                {
                    if (!CompatibleReaction(receiver, asset, existing, animator, parameter, out bool matches))
                    {
                        warnings.Add(link
                            ? "Skipped '" + name + "': existing SetTrigger reaction has a different or unverified target or argument. Review it in SignalReceiver."
                            : "Skipped '" + name + "': SignalReceiver still has a SetTrigger link. Use a different signal name or review the existing reaction in Unity.");
                        continue;
                    }
                    if (link && matches) linked.Add(asset);
                    else if (link)
                        warnings.Add(label + "kept the existing SignalReceiver reaction. No automatic trigger was added.");
                }
                else if (link)
                {
                    var reaction = new UnityEvent();
                    UnityEventTools.AddStringPersistentListener(reaction, animator.SetTrigger, parameter);
                    receiver.AddReaction(asset, reaction);
                    if (!CompatibleReaction(receiver, asset, reaction, animator, parameter, out bool matches) || !matches)
                    {
                        receiver.Remove(asset);
                        warnings.Add(label + "could not verify the persistent listener. Check SignalReceiver.");
                        continue;
                    }
                    linked.Add(asset);
                }
                if (!track)
                {
                    track = timeline.CreateTrack<SignalTrack>(null, "Signals");
                    director.SetGenericBinding(track, receiver);
                }
                var emitter = track.CreateMarker<SignalEmitter>(JUtil.Double(cue["time"], 0));
                emitter.asset = asset;
                emitter.retroactive = false;
                emitter.emitOnce = false;
                n++;
            }
            wired = linked.Count;
            return n;
        }

        static bool AddOverlay(TimelineAsset timeline, PlayableDirector director, GameObject root, float letterbox, JArray fadeKeys, double duration, JArray warnings)
        {
            bool fades = fadeKeys != null && fadeKeys.Count > 0;
            if (letterbox <= 0f && !fades) return false;
            Type imageType = Type.GetType("UnityEngine.UI.Image, UnityEngine.UI");
            if (imageType == null)
            {
                warnings.Add("letterbox/fades need uGUI (com.unity.ugui) — skipped");
                return false;
            }
            var overlay = new GameObject(OverlayName, typeof(RectTransform));
            overlay.transform.SetParent(root.transform, false);
            Canvas canvas = overlay.AddComponent<Canvas>();
            canvas.renderMode = RenderMode.ScreenSpaceOverlay;
            canvas.sortingOrder = 500;
            overlay.AddComponent<Animator>();

            GameObject Bar(string barName, Vector2 min, Vector2 max)
            {
                var go = new GameObject(barName, typeof(RectTransform));
                go.transform.SetParent(overlay.transform, false);
                var rt = (RectTransform)go.transform;
                rt.anchorMin = min;
                rt.anchorMax = max;
                rt.offsetMin = Vector2.zero;
                rt.offsetMax = Vector2.zero;
                Component img = go.AddComponent(imageType);
                imageType.GetProperty("color")?.SetValue(img, Color.black);
                imageType.GetProperty("raycastTarget")?.SetValue(img, false);
                return go;
            }

            float f = Mathf.Clamp(letterbox, 0f, 0.25f);
            if (f > 0f)
            {
                Bar("BarTop", new Vector2(0f, 1f - f), Vector2.one);
                Bar("BarBottom", Vector2.zero, new Vector2(1f, f));
            }
            if (fades)
            {
                GameObject fade = Bar("Fade", Vector2.zero, Vector2.one);
                CanvasGroup cg = fade.AddComponent<CanvasGroup>();
                cg.alpha = 0f;
                cg.blocksRaycasts = false;
                cg.interactable = false;
                var times = new List<float>();
                var alphas = new List<float>();
                foreach (JToken k in fadeKeys)
                {
                    if (!(k is JArray a) || a.Count != 2) continue;
                    times.Add((float)JUtil.Double(a[0], 0));
                    alphas.Add(Mathf.Clamp01((float)JUtil.Double(a[1], 0)));
                }
                var clip = new AnimationClip { name = "Fade", frameRate = 60f };
                var curve = new AnimationCurve();
                for (int i = 0; i < times.Count; i++) curve.AddKey(new Keyframe(times[i], alphas[i]));
                for (int i = 0; i < curve.length; i++)
                {
                    AnimationUtility.SetKeyLeftTangentMode(curve, i, AnimationUtility.TangentMode.Linear);
                    AnimationUtility.SetKeyRightTangentMode(curve, i, AnimationUtility.TangentMode.Linear);
                }
                clip.SetCurve("Fade", typeof(CanvasGroup), "m_Alpha", curve);
                AssetDatabase.AddObjectToAsset(clip, timeline);
                AnimationTrack ft = timeline.CreateTrack<AnimationTrack>(null, "Fade");
                TimelineClip tc = ft.CreateClip(clip);
                tc.start = 0;
                tc.duration = duration;
                director.SetGenericBinding(ft, overlay.GetComponent<Animator>());
            }
            overlay.SetActive(false);
            ActivationTrack act = timeline.CreateTrack<ActivationTrack>(null, "Overlay");
            act.postPlaybackState = ActivationTrack.PostPlaybackState.Inactive;
            TimelineClip ac = act.CreateDefaultClip();
            ac.start = 0;
            ac.duration = duration;
            ac.displayName = f > 0f ? "Letterbox" : "Fades";
            director.SetGenericBinding(act, overlay);
            return true;
        }
    }

    /// <summary>Edit Mode scrub of a built cutscene; puts every touched object back afterwards.</summary>
    internal static class CutscenePreview
    {
#if STUDIO_HAS_CINEMACHINE3
        static int s_frame = 1000000;
        // The assembly also supports Cinemachine 3.0, which lacks the overload
        // that advances a separate frame for each sample in one Editor update.
        static readonly System.Reflection.MethodInfo StepBrain = typeof(CinemachineBrain).GetMethod(
            "ManualUpdate", new[] { typeof(int), typeof(float) });
#endif

        sealed class Snapshot
        {
            readonly List<(Transform t, Vector3 p, Quaternion r, Vector3 s)> _transforms = new List<(Transform, Vector3, Quaternion, Vector3)>();
            readonly List<(GameObject go, bool active)> _active = new List<(GameObject, bool)>();
            Camera _cam;
            float _fov, _near, _far, _ortho;
            bool _orthographic;

            public static Snapshot Capture(PlayableDirector director, GameObject root, Camera main)
            {
                var s = new Snapshot();
                var seen = new HashSet<Transform>();
                void AddTree(Transform tr)
                {
                    foreach (Transform x in tr.GetComponentsInChildren<Transform>(true))
                    {
                        if (seen.Add(x)) s._transforms.Add((x, x.localPosition, x.localRotation, x.localScale));
                    }
                }
                if (director.playableAsset != null)
                {
                    foreach (PlayableBinding b in director.playableAsset.outputs)
                    {
                        UnityEngine.Object bound = b.sourceObject != null ? director.GetGenericBinding(b.sourceObject) : null;
                        if (bound is Animator an) AddTree(an.transform);
                        else if (bound is GameObject go) s._active.Add((go, go.activeSelf));
                    }
                }
                foreach (Transform x in root.GetComponentsInChildren<Transform>(true)) s._active.Add((x.gameObject, x.gameObject.activeSelf));
                AddTree(root.transform);
                if (main != null)
                {
                    if (seen.Add(main.transform)) s._transforms.Add((main.transform, main.transform.localPosition, main.transform.localRotation, main.transform.localScale));
                    s._cam = main;
                    s._fov = main.fieldOfView;
                    s._near = main.nearClipPlane;
                    s._far = main.farClipPlane;
                    s._ortho = main.orthographicSize;
                    s._orthographic = main.orthographic;
                }
                return s;
            }

            public void Restore()
            {
                for (int i = _active.Count - 1; i >= 0; i--)
                {
                    if (_active[i].go != null && _active[i].go.activeSelf != _active[i].active) _active[i].go.SetActive(_active[i].active);
                }
                foreach ((Transform t, Vector3 p, Quaternion r, Vector3 sc) in _transforms)
                {
                    if (t == null) continue;
                    if (!t.localPosition.Equals(p)) t.localPosition = p;
                    if (!t.localRotation.Equals(r)) t.localRotation = r;
                    if (!t.localScale.Equals(sc)) t.localScale = sc;
                }
                if (_cam != null)
                {
                    if (_cam.orthographic != _orthographic) _cam.orthographic = _orthographic;
                    if (_cam.fieldOfView != _fov) _cam.fieldOfView = _fov;
                    if (_cam.nearClipPlane != _near) _cam.nearClipPlane = _near;
                    if (_cam.farClipPlane != _far) _cam.farClipPlane = _far;
                    if (_cam.orthographicSize != _ortho) _cam.orthographicSize = _ortho;
                }
            }
        }

        static Camera ActiveShotCamera(GameObject root)
        {
            Camera best = null;
            foreach (Camera c in root.GetComponentsInChildren<Camera>(false))
            {
                if (c.enabled && (best == null || c.depth > best.depth)) best = c;
            }
            return best;
        }

#if STUDIO_HAS_CINEMACHINE3
        static void RequireOutput(CinemachineBrain brain, Camera output)
        {
            if (CinemachineCore.SoloCamera != null)
                throw new CliException("Exit Cinemachine solo mode before verifying the contact sheet.");
            if (!brain || !brain.enabled || !output || !output.enabled ||
                brain.ControlledObject != brain.gameObject || brain.OutputCamera != output ||
                output.gameObject != brain.gameObject)
                throw new CliException("Check the Cinemachine output camera. Redirected or disabled output cannot be verified.");
            // A physical lens writes sensor, exposure and focus properties outside
            // our pose/FOV snapshot. A lens mode override can switch it on mid-sample.
            if (output.usePhysicalProperties || brain.LensModeOverride.Enabled)
                throw new CliException("Verified previews do not support physical cameras or Cinemachine lens mode overrides.");
        }

        // Timeline derives overlap weights when it compiles the graph. Pin the
        // exact participating rigs first, then check the compiled mix on each seek.
        sealed class CameraMix
        {
            public Camera Output;
            public CinemachineBrain Brain;
            CinemachineTrack _track;
            (TimelineClip clip, CinemachineCamera rig, AnimationTrack move, Animator mover)[] _inputs;

            public static CameraMix Resolve(PlayableDirector director, string id, double time, Camera main)
            {
                var timeline = director.playableAsset as TimelineAsset;
                var group = director.transform.Find(CutsceneBuilder.CamerasName);
                if (!timeline || !group || string.IsNullOrWhiteSpace(id) || id.Contains("/") ||
                    double.IsNaN(time) || time < 0 || time >= director.duration)
                    throw new CliException("Invalid shot or sample time. Check the cutscene script.");
                var tracks = timeline.GetOutputTracks().ToArray();
                var shots = tracks.OfType<CinemachineTrack>().FirstOrDefault(t => t.name == "Shots");
                var brain = shots ? director.GetGenericBinding(shots) as CinemachineBrain : null;
                var active = tracks.OfType<ActivationTrack>().FirstOrDefault(t => t.name == "Cameras active");
                if (!brain || brain.gameObject.scene != director.gameObject.scene || shots.mutedInHierarchy ||
                    !active || active.mutedInHierarchy || director.GetGenericBinding(active) != group.gameObject)
                    throw new CliException("Check the Cinemachine binding for shot '" + id + "' in Unity.");
                var generated = group.Find(CutsceneBuilder.OutputCameraName);
                var output = generated ? generated.GetComponent<Camera>() : main;
                RequireOutput(brain, output);

                // Clips are half-open. Allow only floating-point reconstruction
                // error in start + duration at an exact millisecond cut.
                double at = time + 1e-10;
                var clips = shots.GetClips().Where(c => c.start <= at && at < c.end)
                    .Take(3).OrderBy(c => c.start).ToArray();
                if (clips.Length == 0 || clips.Length > 2 || !clips.Any(c => c.displayName == id))
                    throw new CliException("Check the Cinemachine binding or time for shot '" + id + "' in Unity.");
                var inputs = new (TimelineClip clip, CinemachineCamera rig, AnimationTrack move, Animator mover)[clips.Length];
                for (int i = 0; i < clips.Length; i++)
                {
                    var clip = clips[i];
                    string name = clip.displayName;
                    var holder = group.Find("Shot_" + name);
                    var rig = holder ? holder.Find(CutsceneBuilder.RigName) : null;
                    var vcam = rig ? rig.GetComponent<CinemachineCamera>() : null;
                    if (!vcam || !vcam.enabled || !(clip.asset is CinemachineShot shot) ||
                        shot.VirtualCamera.Resolve(director) != vcam)
                        throw new CliException("Check the Cinemachine binding for shot '" + name + "' in Unity.");
                    var move = tracks.OfType<AnimationTrack>().FirstOrDefault(t => t.name == "Move " + name);
                    var mover = holder.GetComponent<Animator>();
                    if (move && (move.mutedInHierarchy || !mover || !mover.enabled || director.GetGenericBinding(move) != mover))
                        throw new CliException("The camera move for '" + name + "' is muted, disabled or bound to another object.");
                    inputs[i] = (clip, vcam, move, mover);
                }
                return new CameraMix { Output = output, Brain = brain, _track = shots, _inputs = inputs };
            }

            public void CheckLive(PlayableDirector director, double time, string id)
            {
                RequireOutput(Brain, Output);
                var issue = "The evaluated camera does not match shot '" + id + "'. Check the Cinemachine blend in Unity.";
                if (!Brain.isActiveAndEnabled || !Output.isActiveAndEnabled || !_track ||
                    director.GetGenericBinding(_track) != Brain)
                    throw new CliException(issue);
                CinemachineCamera first = null, second = null;
                float incoming = 0;
                bool requestedLive = false;
                foreach (var (clip, rig, move, mover) in _inputs)
                {
                    if (!rig || !(clip.asset is CinemachineShot shot) || shot.VirtualCamera.Resolve(director) != rig)
                        throw new CliException(issue);
                    float weight = clip.EvaluateMixIn(time) * clip.EvaluateMixOut(time);
                    if (weight == 0) continue;
                    if (!(weight > 0 && weight <= 1) || !rig.isActiveAndEnabled ||
                        (!ReferenceEquals(move, null) && (!move || move.mutedInHierarchy || !mover ||
                            !mover.isActiveAndEnabled || director.GetGenericBinding(move) != mover)))
                        throw new CliException(issue);
                    if (clip.displayName == id) requestedLive = true;
                    if (first == null) first = rig;
                    else { second = rig; incoming = weight; }
                }
                var blend = Brain.ActiveBlend;
                // The mixer drops zero-weight inputs. At the very end of a
                // blend, a float weight of one also collapses it to a single cam.
                if (!first || !requestedLive) throw new CliException(issue);
                if (!second || incoming >= 1f)
                {
                    if (blend != null || !ReferenceEquals(Brain.ActiveVirtualCamera, second ? second : first))
                        throw new CliException(issue);
                }
                else if (blend == null || !ReferenceEquals(blend.CamA, first) || !ReferenceEquals(blend.CamB, second) ||
                    !(Mathf.Abs(blend.BlendWeight - incoming) <= 0.0001f))
                    throw new CliException(issue);
            }
        }
#endif

        // Reject the whole protected sheet before evaluating the Director if
        // even one requested shot no longer resolves to its generated rig.
        static Camera RequireShot(PlayableDirector director, string id, double time)
        {
#if STUDIO_HAS_CINEMACHINE3
            return CameraMix.Resolve(director, id, time, CutsceneBuilder.FindMainCamera(director.gameObject.scene)).Output;
#else
            var timeline = director.playableAsset as TimelineAsset;
            Transform group = director.transform.Find(CutsceneBuilder.CamerasName);
            if (!timeline || !group || string.IsNullOrWhiteSpace(id) || id.Contains("/") ||
                double.IsNaN(time) || time < 0 || time >= director.duration)
                throw new CliException("Invalid shot or sample time. Check the cutscene script.");
            Transform holder = group.Find("Shot_" + id);
            Transform rig = holder ? holder.Find(CutsceneBuilder.RigName) : null;
            if (!rig) throw new CliException("Missing camera rig for shot '" + id + "'. Check its Timeline in Unity.");
            var tracks = timeline.GetOutputTracks().ToArray();
            var move = tracks.OfType<AnimationTrack>().FirstOrDefault(t => t.name == "Move " + id);
            var mover = holder.GetComponent<Animator>();
            // Holders can start inactive until their activation clip runs.
            if (move && (move.mutedInHierarchy || !mover || !mover.enabled || director.GetGenericBinding(move) != mover))
                throw new CliException("The camera move for '" + id + "' is muted, disabled or bound to another object.");
            bool Matches(TimelineClip clip) => clip.displayName == id && clip.start <= time && time < clip.end;
            var track = tracks.OfType<ActivationTrack>().FirstOrDefault(t => t.name == "Shot " + id);
            if (!track || track.mutedInHierarchy || director.GetGenericBinding(track) != holder.gameObject ||
                !track.GetClips().Any(Matches))
                throw new CliException("Check the camera activation or time for shot '" + id + "' in Unity.");
            var camera = rig.GetComponent<Camera>();
            if (!camera || !camera.enabled)
                throw new CliException("Missing or disabled camera for shot '" + id + "'.");
            return camera;
#endif
        }

        static string ShotAt(JToken t) => (string)t["shot"] ?? "";

        public static JObject Run(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("previews scrub the timeline in Edit Mode — exit Play Mode first");
            string rootName = CliArgs.RequireStr(args, "root");
            int width = Math.Max(64, Math.Min(1920, CliArgs.Int(args, "width", 480)));
            int height = Math.Max(36, Math.Min(1080, CliArgs.Int(args, "height", 270)));
            if (!(args["times"] is JArray times) || times.Count == 0) throw new CliException("times must be a non-empty array of {t, shot}");
            string planHash = CutsceneProvenance.Plan(args);
            string timelinePath = planHash == null ? null : ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "timelinePath"));
            if (planHash != null && times.Count > 100)
                throw new CliException("A verified contact sheet supports up to 100 samples.");
            var prior = planHash == null ? null : CutsceneProvenance.Check(timelinePath, rootName, planHash);
            string scenePath = CliArgs.Str(args, "scenePath");
            SceneHandle handle = string.IsNullOrEmpty(scenePath) ? null : SceneHandle.Open(ProjectPaths.NormalizeAssetPath(scenePath));
            try
            {
                Scene scene = handle != null ? handle.Scene : SceneManager.GetActiveScene();
                GameObject root = planHash == null ? SceneContainer.ForScene(scene).FindOrNull(rootName)
                    : CutsceneBuilder.OwnedRoot(scene, rootName, timelinePath);
                if (root == null) throw new CliException("'" + rootName + "' not found in " + scene.path + " — build the cutscene first (cutscene_build)");
                PlayableDirector director = root.GetComponent<PlayableDirector>();
                if (director == null || director.playableAsset == null) throw new CliException("'" + rootName + "' has no PlayableDirector with a timeline");
                if (planHash != null && (!ReferenceEquals(director.playableAsset, prior) ||
                    !ReferenceEquals(CutsceneProvenance.Check(timelinePath, rootName, planHash), prior)))
                    throw new CliException("The director or playable changed. Check the current script in Unity.");
                if (AnimationMode.InAnimationMode() || director.state == PlayState.Playing)
                    throw new CliException("Stop playback and exit animation preview in Unity before sampling the Timeline.");
                double previousTime = director.time;
                Camera main = CutsceneBuilder.FindMainCamera(scene);
#if STUDIO_HAS_CINEMACHINE3
                var mixes = planHash == null ? null : times.Select(tt =>
                    CameraMix.Resolve(director, ShotAt(tt), JUtil.Double(tt["t"], -1), main)).ToArray();
                if (mixes != null && StepBrain == null)
                    throw new CliException("Verified previews need Cinemachine with per-frame manual updates. Update Cinemachine in Unity.");
                var expected = mixes?.Select(m => m.Output).ToArray();
                if (expected != null) main = expected[0];
#else
                Camera[] expected = planHash == null ? null : times.Select(tt =>
                    RequireShot(director, ShotAt(tt), JUtil.Double(tt["t"], -1))).ToArray();
#endif
                Snapshot snap = Snapshot.Capture(director, root, main);
#if STUDIO_HAS_CINEMACHINE3
                CinemachineBrain brain = mixes != null ? mixes[0].Brain : main != null ? main.GetComponent<CinemachineBrain>() : null;
                if (brain == null) brain = root.GetComponentInChildren<CinemachineBrain>(true);
                CinemachineBrain.UpdateMethods prevUpdate = brain != null ? brain.UpdateMethod : CinemachineBrain.UpdateMethods.SmartUpdate;
#endif
                Directory.CreateDirectory(BridgePaths.Shots);
                string id = Bridge.CurrentRequestId;
                if (!BridgeRequest.IsSafeId(id)) id = Guid.NewGuid().ToString("N");
                var frames = new JArray();
                try
                {
#if STUDIO_HAS_CINEMACHINE3
                    if (brain != null) brain.UpdateMethod = CinemachineBrain.UpdateMethods.ManualUpdate;
#endif
                    director.RebuildGraph();
                    int i = 0;
                    foreach (JToken tt in times.Take(expected == null ? 64 : 100))
                    {
                        double t = Math.Max(0, Math.Min(director.duration, JUtil.Double(tt["t"], 0)));
#if STUDIO_HAS_CINEMACHINE3
                        if (mixes != null) RequireOutput(brain, expected[i]);
#endif
                        director.time = t;
                        director.Evaluate();
                        Camera cam;
#if STUDIO_HAS_CINEMACHINE3
                        if (mixes != null) RequireOutput(brain, expected[i]);
                        if (brain != null)
                        {
                            // Cinemachine sets this global while invoking project
                            // callbacks. A thrown callback must not leak the override.
                            float previousDelta = CinemachineCore.UniformDeltaTimeOverride;
                            try
                            {
                                if (StepBrain != null) StepBrain.Invoke(brain, new object[] { s_frame++, -1f });
                                else brain.ManualUpdate(); // legacy unverified preview only
                            }
                            finally { CinemachineCore.UniformDeltaTimeOverride = previousDelta; }
                        }
                        if (mixes != null) mixes[i].CheckLive(director, t, ShotAt(tt));
                        cam = brain != null ? brain.GetComponent<Camera>() : (ActiveShotCamera(root) ?? main);
#else
                        cam = ActiveShotCamera(root) ?? main;
#endif
                        if (expected != null && (!expected[i] || cam != expected[i] || !expected[i].isActiveAndEnabled))
                            throw new CliException("The evaluated camera does not match shot '" + ShotAt(tt) + "'. Check the director in Unity.");
                        if (cam == null)
                        {
                            frames.Add(new JObject { ["t"] = t, ["shot"] = ShotAt(tt), ["error"] = "no camera to render" });
                            continue;
                        }
                        string path = Path.Combine(BridgePaths.Shots, id + "_" + i.ToString("00") + ".png");
                        AtomicFile.TryDelete(path);
                        ScreenshotCommand.RenderToPng(cam, width, height, path);
                        frames.Add(new JObject
                        {
                            ["t"] = Math.Round(t, 3),
                            ["shot"] = ShotAt(tt),
                            ["camera"] = cam.name,
                            ["path"] = Path.GetFullPath(path).Replace('\\', '/'),
                        });
                        i++;
                    }
                }
                finally
                {
                    try
                    {
                        if (director) director.Stop();
                    }
                    finally
                    {
                        try
                        {
                            if (director) director.time = previousTime;
                        }
                        finally
                        {
#if STUDIO_HAS_CINEMACHINE3
                            try { if (brain != null) brain.UpdateMethod = prevUpdate; }
                            finally { snap.Restore(); }
#else
                            snap.Restore();
#endif
                        }
                    }
                }
                return new JObject
                {
                    ["root"] = StudioRequests.HierarchyPath(root.transform),
                    ["timeline"] = timelinePath ?? AssetDatabase.GetAssetPath(director.playableAsset),
                    ["scene"] = scene.path,
                    ["planVerified"] = planHash != null,
                    ["planSha256"] = planHash,
                    ["durationS"] = director.duration,
                    ["width"] = width,
                    ["height"] = height,
                    ["frames"] = frames,
                    ["note"] = (planHash == null ? "Unverified script. " : "") +
                        "Camera renders exclude screen-space overlays such as letterbox and fades.",
                };
            }
            finally
            {
                handle?.Dispose();
            }
        }
    }
#endif
}
