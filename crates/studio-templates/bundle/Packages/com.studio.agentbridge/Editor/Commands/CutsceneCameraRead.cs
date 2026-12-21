#if STUDIO_HAS_TIMELINE
using System;
using System.Globalization;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Playables;
using UnityEngine.SceneManagement;
using UnityEngine.Timeline;

namespace Studio.AgentBridge
{
    // Read saved curve samples only. Do not evaluate the director, activate
    // cameras, update importer metadata or give an edited asset Build rights.
    internal static class CutsceneCameraRead
    {
        const string Unsupported = "Use a generated camera move with its original shot binding, timing and XYZ keys.";

        [CliCommand("cutscene_camera_read", Description = "Read saved XYZ keys from one generated Timeline camera track.")]
        public static object Read(JObject args) => Inspect(SavedScene(args), args);

        internal static Scene SavedScene(JObject args)
        {
            if (Application.isBatchMode || EditorApplication.isPlayingOrWillChangePlaymode ||
                EditorApplication.isUpdating || EditorApplication.isCompiling || AnimationMode.InAnimationMode() ||
                !StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()) ||
                args?["editorEpoch"]?.Type != JTokenType.String || (string)args["editorEpoch"] != Bridge.Epoch)
                throw new CliException("Stop playback and Timeline preview in the attached Editor, then try again.");
            var scene = SceneManager.GetActiveScene();
            string expected = (string)args["scenePath"];
            if (!scene.IsValid() || !scene.isLoaded || EditorSceneManager.IsPreviewScene(scene) ||
                scene.isDirty || string.IsNullOrEmpty(scene.path) ||
                (!string.IsNullOrEmpty(expected) && expected != scene.path))
                throw new CliException("Open the matching saved scene and resolve unsaved changes in Unity.");
            return scene;
        }

        internal static Transform Unique(Scene scene, string path)
        {
            if (string.IsNullOrEmpty(path) || path.Length > 512) throw new CliException(Unsupported);
            Transform current = null;
            foreach (string part in path.Split('/'))
            {
                if (part.Length == 0 || part == "." || part == "..") throw new CliException(Unsupported);
                var nodes = current ? current.Cast<Transform>() : scene.GetRootGameObjects().Select(g => g.transform);
                var found = nodes.Where(t => t.name == part).Take(2).ToArray();
                if (found.Length != 1)
                    throw new CliException("Camera rig or subject missing or ambiguous in the active scene.");
                current = found[0];
            }
            return current;
        }

        internal static string Id(UnityEngine.Object value)
        {
            if (!value) return "-";
#if UNITY_6000_5_OR_NEWER
            return value.GetEntityId().ToString();
#else
            return value.GetInstanceID().ToString(CultureInfo.InvariantCulture);
#endif
        }

        static double Number(JToken value)
        {
            if (value?.Type != JTokenType.Float && value?.Type != JTokenType.Integer)
                throw new CliException(Unsupported);
            double n = (double)value;
            if (double.IsNaN(n) || double.IsInfinity(n) || Math.Abs(n) > 10000000)
                throw new CliException(Unsupported);
            return n;
        }

        // Classify only curves the script can reproduce exactly. A matching
        // first/last point, or just one linear XYZ axis, proves nothing about
        // the transition between keys. Do not sample the Director or modify
        // imported curves to infer the artist's intent.
        static string PositionCurve(AnimationCurve[] axes)
        {
            var times = axes[0].keys.Select(k => k.time).ToArray();
            bool Matches(AnimationCurve curve, AnimationUtility.TangentMode mode)
            {
                var expected = CutsceneBuilder.MakeCurve(times, i => curve[i].value, mode);
                if (curve.length != expected.length) return false;
                for (int i = 0; i < curve.length; i++)
                {
                    var key = curve[i];
                    if (key.weightedMode != WeightedMode.None) return false;
                    if (i != 0 && (key.inTangent != expected[i].inTangent ||
                        AnimationUtility.GetKeyLeftTangentMode(curve, i) != AnimationUtility.GetKeyLeftTangentMode(expected, i)))
                        return false;
                    if (i + 1 != curve.length && (key.outTangent != expected[i].outTangent ||
                        AnimationUtility.GetKeyRightTangentMode(curve, i) != AnimationUtility.GetKeyRightTangentMode(expected, i)))
                        return false;
                }
                return true;
            }
            if (axes.All(c => Matches(c, AnimationUtility.TangentMode.Linear))) return "linear";
            if (axes.All(c => Matches(c, AnimationUtility.TangentMode.Constant))) return "hold";
            if (axes.All(c => Matches(c, AnimationUtility.TangentMode.ClampedAuto))) return "auto";
            return "custom";
        }

        internal static JObject Inspect(Scene scene, JObject args)
        {
            string plan = CutsceneProvenance.Plan(args, required: true);
            string name = (string)args["root"], path = (string)args["timelinePath"];
            if (string.IsNullOrEmpty(name) || name.Contains("/") || string.IsNullOrEmpty(path) ||
                path.Length > 512 || path.Contains("\\") || path.Contains(":") ||
                !(args["shot"] is JObject shot) || !(shot["camera"] is JObject camera) ||
                !(camera["keys"] is JArray keys) || keys.Count < 2 || keys.Count > 258 ||
                (bool?)camera["follow"] == true)
                throw new CliException(Unsupported);
            string id = (string)shot["id"];
            if (string.IsNullOrEmpty(id) || id.Length > 64 || id.Contains("/") || id.Contains("\\"))
                throw new CliException(Unsupported);
            var root = Unique(scene, name).gameObject;
            var directors = root.GetComponents<PlayableDirector>();
            if (directors.Length != 1 || directors[0].state == PlayState.Playing ||
                !(directors[0].playableAsset is TimelineAsset timeline))
                throw new CliException(Unsupported);
            var director = directors[0];
            string stamp = CutsceneProvenance.CameraRevision(path, root, plan, out bool changed);
            var rig = Unique(scene, name + "/Cameras/Shot_" + id + "/Rig");
            for (var t = rig.parent; t; t = t.parent)
                if (!t.localPosition.Equals(Vector3.zero) || !t.localRotation.Equals(Quaternion.identity) ||
                    !t.localScale.Equals(Vector3.one))
                    throw new CliException("A camera parent transform changed. Resolve it before importing XYZ values.");
            var holder = rig.parent.GetComponent<Animator>();
            var tracks = timeline.GetOutputTracks().OfType<AnimationTrack>()
                .Where(t => t.name == "Move " + id || (holder && director.GetGenericBinding(t) == holder))
                .Take(2).ToArray();
            if (tracks.Length != 1 || !holder || !holder.enabled || director.GetGenericBinding(tracks[0]) != holder ||
                tracks[0].name != "Move " + id || tracks[0].mutedInHierarchy ||
                !(tracks[0].parent is GroupTrack group) || group.name != "Cameras" ||
                tracks[0].GetChildTracks().Any() || tracks[0].infiniteClip)
                throw new CliException(Unsupported);
            var moves = tracks[0].GetClips().Take(2).ToArray();
            double start = Number(shot["clipStart"]), end = Number(shot["end"]);
            if (moves.Length != 1 || moves[0].displayName != "move " + id ||
                Math.Abs(moves[0].start - start) > 1e-6 || Math.Abs(moves[0].end - end) > 1e-6 ||
                moves[0].clipIn != 0 || moves[0].timeScale != 1 ||
                !(moves[0].asset is AnimationPlayableAsset move) || move.removeStartOffset ||
                !move.clip || move.clip.name != "Camera_" + id || AssetDatabase.GetAssetPath(move.clip) != path)
                throw new CliException(Unsupported);

            var axes = new AnimationCurve[3];
            foreach (var binding in AnimationUtility.GetCurveBindings(move.clip))
            {
                if (binding.type != typeof(Transform) || binding.path != "Rig" ||
                    !binding.propertyName.StartsWith("m_LocalPosition.", StringComparison.Ordinal)) continue;
                int axis = Array.IndexOf(new[] { "m_LocalPosition.x", "m_LocalPosition.y", "m_LocalPosition.z" }, binding.propertyName);
                if (axis < 0 || axes[axis] != null) throw new CliException(Unsupported);
                axes[axis] = AnimationUtility.GetEditorCurve(move.clip, binding);
            }
            if (axes.Any(a => a == null || a.length != keys.Count))
                throw new CliException("XYZ key counts changed. Only matching position key times can be imported.");
            string space = (string)camera["space"];
            if (space != "subject" && space != "world") throw new CliException(Unsupported);
            var subject = space == "subject" ? Unique(scene, (string)camera["subject"]) : null;
            var origin = subject ? subject.position : Vector3.zero;
            var yaw = subject ? Quaternion.Euler(0f, subject.eulerAngles.y, 0f) : Quaternion.identity;
            // Older desktops request positions only. An opt-in caller can
            // read synchronized, exact millisecond times inside the same clip.
            bool readTimes = args["readKeyTimes"]?.Type == JTokenType.Boolean && (bool)args["readKeyTimes"];
            var result = new JArray();
            for (int i = 0; i < keys.Count; i++)
            {
                var key = keys[i];
                double time = Number(key["t"]);
                float actual = axes[0][i].time;
                if (axes.Any(a => a[i].time != actual) || !(key["offset"] is JArray values) || values.Count != 3)
                    throw new CliException("Keep XYZ keys together at the same time in Unity.");
                if (actual != (float)time)
                {
                    double ms = Math.Round((double)actual * 1000, MidpointRounding.AwayFromZero) / 1000;
                    if (!readTimes || !changed || i == 0 || i == keys.Count - 1 ||
                        !(ms > 0 && ms < end - start) || (float)ms != actual)
                        throw new CliException("Keep XYZ endpoints unchanged and move interior keys together to whole milliseconds.");
                    time = ms;
                }
                var original = new Vector3((float)Number(values[0]), (float)Number(values[1]), (float)Number(values[2]));
                var world = new Vector3(axes[0][i].value, axes[1][i].value, axes[2][i].value);
                var expected = origin + yaw * original;
                var offset = Quaternion.Inverse(yaw) * (world - origin);
                if (!changed && !world.Equals(expected))
                    throw new CliException("The subject or camera basis has changed since Build. Inspect it in Unity.");
                // Preserve script precision for unedited points and world axes.
                var local = new JArray();
                for (int axis = 0; axis < 3; axis++)
                {
                    bool same = world.Equals(expected) || (!subject && world[axis] == expected[axis]);
                    local.Add(same ? Number(values[axis]) : Number(new JValue((double)offset[axis])));
                }
                result.Add(new JObject { ["t"] = time, ["offset"] = local });
            }
            string proof = string.Join(":", stamp, Id(root), Id(director), Id(holder), Id(rig),
                Id(tracks[0]), Id(move.clip), Id(subject), origin.ToString("R", CultureInfo.InvariantCulture),
                yaw.ToString("R", CultureInfo.InvariantCulture));
            using var sha = SHA256.Create();
            string revision = BitConverter.ToString(sha.ComputeHash(Encoding.UTF8.GetBytes(proof))).Replace("-", "").ToLowerInvariant();
            var receipt = new JObject { ["epoch"] = Bridge.Epoch, ["scenePath"] = scene.path, ["shot"] = id,
                ["planSha256"] = plan, ["revision"] = revision, ["keys"] = result };
            // Older desktops deserialize the exact original set of fields.
            if (args["readInterpolation"]?.Type == JTokenType.Boolean && (bool)args["readInterpolation"])
            {
                // Unity may normalize tangent metadata when serializing a
                // multi-key Transform track. Only an unmodified, sealed build
                // with the original plan digest and identical XYZ values and
                // times can retain its authored mode by provenance. Any change
                // to the playable requires all three saved curves to match.
                if (changed) receipt["positionCurve"] = PositionCurve(axes);
                else
                {
                    var authored = CutsceneBuilder.PositionMode(shot, 0);
                    receipt["positionCurve"] = authored == AnimationUtility.TangentMode.Linear ? "linear" :
                        authored == AnimationUtility.TangentMode.Constant ? "hold" : "auto";
                }
            }
            return receipt;
        }
    }
}
#endif
