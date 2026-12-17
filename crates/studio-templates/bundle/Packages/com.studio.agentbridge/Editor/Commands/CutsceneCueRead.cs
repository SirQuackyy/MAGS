#if STUDIO_HAS_TIMELINE
using System;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.Playables;
using UnityEngine.SceneManagement;
using UnityEngine.Timeline;

namespace Studio.AgentBridge
{
    // Read one generated marker, voice pair or animation start. Never sample
    // the director, infer a binding from display order, or authorize Build.
    internal static class CutsceneCueRead
    {
        const string Unsupported = "Keep the original cue name, binding, source, speed and length. Only unique cue starts can be read.";

        [CliCommand("cutscene_cue_read", Description = "Read saved Timeline cue start times for script review.")]
        public static object Read(JObject args) => Inspect(CutsceneCameraRead.SavedScene(args), args);

        static double Seconds(double time)
        {
            double ms = Math.Round(time * 1000, MidpointRounding.AwayFromZero) / 1000;
            if (!(time >= 0 && time <= 10000000) || Math.Abs(time - ms) > 1e-9)
                throw new CliException("Move the selected cue to a whole millisecond in Unity.");
            return ms;
        }

        static string Link(UnityEngine.Object obj, string expected)
        {
            if (!obj || string.IsNullOrEmpty(expected) || expected.Length > 512 ||
                !expected.StartsWith("Assets/", StringComparison.Ordinal) || expected.Contains("\\") || expected.Contains(":") ||
                expected.Split('/').Any(p => string.IsNullOrWhiteSpace(p) || p == "." || p == "..") ||
                AssetDatabase.GetAssetPath(obj) != expected || EditorUtility.IsDirty(obj))
                throw new CliException(Unsupported);
            var local = ProjectPaths.Root;
            foreach (var part in expected.Split('/'))
            {
                local = Path.Combine(local, part);
                if ((File.GetAttributes(local) & FileAttributes.ReparsePoint) != 0) throw new CliException(Unsupported);
            }
            if ((File.GetAttributes(local + ".meta") & FileAttributes.ReparsePoint) != 0 ||
                !AssetDatabase.TryGetGUIDAndLocalFileIdentifier(obj, out string guid, out long id) ||
                string.IsNullOrEmpty(guid) || id == 0 || AssetDatabase.GUIDToAssetPath(guid) != expected)
                throw new CliException(Unsupported);
            var importer = AssetImporter.GetAtPath(expected);
            if (!importer || EditorUtility.IsDirty(importer)) throw new CliException(Unsupported);
            return string.Join(":", guid, id.ToString(CultureInfo.InvariantCulture), CutsceneCameraRead.Id(obj),
                AssetDatabase.GetAssetDependencyHash(expected).ToString());
        }

        static double Start(TimelineClip clip, double length, double total)
        {
            double time = Seconds(clip.start);
            double duration = Math.Max(0.05, Math.Min(length, total - time));
            if (clip.clipIn != 0 || clip.timeScale != 1 || !(length > 0) || !(time <= total) ||
                !(Math.Abs(clip.duration - duration) <= 1e-6)) throw new CliException(Unsupported);
            return time;
        }

        static double Marker(TrackAsset[] tracks, PlayableDirector director, string path, string name, ref string proof)
        {
            var receiver = director.GetComponent<SignalReceiver>();
            var signals = tracks.OfType<SignalTrack>().Where(t => t.name == "Signals").Take(2).ToArray();
            if (!receiver || signals.Length != 1 || director.GetGenericBinding(signals[0]) != receiver ||
                signals[0].mutedInHierarchy || string.IsNullOrEmpty(name) || name.Length > 128 ||
                name.Any(c => !char.IsLetterOrDigit(c) && c != '-' && c != '_' && c != '.'))
                throw new CliException(Unsupported);
            var expected = path.Substring(0, path.LastIndexOf('/')) + "/Signals/" + name + ".signal";
            var markers = signals[0].GetMarkers().OfType<SignalEmitter>()
                .Where(m => m.asset && AssetDatabase.GetAssetPath(m.asset) == expected).Take(2).ToArray();
            if (markers.Length != 1) throw new CliException("Choose a unique marker on the generated Signals track.");
            proof += ":" + Link(markers[0].asset, expected) + ":" + CutsceneCameraRead.Id(receiver)
                + ":" + CutsceneCameraRead.Id(markers[0]);
            return Seconds(markers[0].time);
        }

        static double Voice(TrackAsset[] tracks, PlayableDirector director, JObject audio, double total, ref string proof)
        {
            string line = (string)audio["line"];
            var found = tracks.OfType<AudioTrack>().Where(t => t.parent is GroupTrack group && group.name == "Dialogue")
                .SelectMany(t => t.GetClips().Where(c => c.displayName == line).Select(c => (track: t, clip: c)))
                .Take(2).ToArray();
            if (found.Length != 1) throw new CliException("Choose a unique named voice clip on the generated Dialogue lanes.");
            var lane = found[0].track;
            var clip = found[0].clip;
            var source = director.GetGenericBinding(lane) as AudioSource;
            if (!source || !source.enabled || lane.mutedInHierarchy || !source.transform.parent ||
                source.transform.parent.name != CutsceneBuilder.AudioName || source.transform.parent.parent != director.transform ||
                !source.name.StartsWith("Lane", StringComparison.Ordinal) || lane.name != "Dialogue " + source.name.Substring(4) ||
                !(clip.asset is AudioPlayableAsset voice) || !voice.clip)
                throw new CliException(Unsupported);
            proof += ":" + Link(voice.clip, (string)audio["path"]) + ":" + CutsceneCameraRead.Id(source)
                + ":" + CutsceneCameraRead.Id(voice);
            return Start(clip, voice.clip.length, total);
        }

        static double Motion(TrackAsset[] tracks, PlayableDirector director, JObject animation, double total,
            bool readDuration, bool readSource, ref string proof, out double? length, out double? sourceLength)
        {
            var target = CutsceneCameraRead.Unique(director.gameObject.scene, (string)animation["target"]);
            var animator = target.GetComponent<Animator>();
            string spec = (string)animation["clip"];
            if (!animator || !animator.enabled || string.IsNullOrEmpty(spec)) throw new CliException(Unsupported);
            var parts = spec.Split('#');
            var matching = tracks.OfType<AnimationTrack>().Where(t => t.parent is GroupTrack group && group.name == "Animation"
                && t.name == target.name && director.GetGenericBinding(t) == animator).Take(2).ToArray();
            if (matching.Length != 1 || matching[0].mutedInHierarchy || parts.Length > 2 ||
                matching[0].infiniteClip || matching[0].GetChildTracks().Any()) throw new CliException(Unsupported);
            var found = matching[0].GetClips().Where(c => c.asset is AnimationPlayableAsset a && a.clip &&
                AssetDatabase.GetAssetPath(a.clip) == parts[0] && (parts.Length == 1 || a.clip.name == parts[1])).Take(2).ToArray();
            if (found.Length != 1) throw new CliException("Choose a unique animation clip on the selected actor.");
            var motion = (AnimationPlayableAsset)found[0].asset;
            proof += ":" + Link(motion.clip, parts[0]) + ":" + CutsceneCameraRead.Id(animator)
                + ":" + CutsceneCameraRead.Id(motion);
            if (parts.Length == 1 ? !AssetDatabase.IsMainAsset(motion.clip) :
                AssetDatabase.LoadAllAssetsAtPath(parts[0]).OfType<AnimationClip>().Count(c => c.name == parts[1]) != 1)
                throw new CliException(Unsupported);
            // Legacy clients can only represent an existing duration token.
            // A first trim requires explicit opt-in and the verified source length.
            length = sourceLength = null;
            var clip = found[0];
            double? original = (double?)animation["duration"];
            double expected = original ?? motion.clip.length;
            double projected = Math.Max(.05, Math.Min(expected, total - clip.start));
            if (readDuration && (original.HasValue || readSource) && Math.Abs(clip.duration - projected) > 1e-6)
            {
                double seconds = Seconds(clip.duration);
                if (seconds < .05 || seconds > motion.clip.length + 1e-6 ||
                    clip.end > total + 1e-9 || clip.easeInDuration > 0 || clip.easeOutDuration > 0 ||
                    clip.blendInDuration > 0 || clip.blendOutDuration > 0 ||
                    matching[0].GetClips().Any(c => c != clip && c.start < clip.end - 1e-9 && c.end > clip.start + 1e-9))
                    throw new CliException("Use a plain animation trim inside the source clip without blends or overlaps.");
                if (!original.HasValue)
                {
                    if (!(motion.clip.length > 0 && motion.clip.length <= 10000000 && seconds < projected - 1e-6))
                        throw new CliException("Shorten the original animation without extending or looping it.");
                    sourceLength = (double)motion.clip.length;
                }
                expected = seconds;
                length = seconds;
            }
            return Start(clip, expected, total);
        }

        internal static JObject Inspect(Scene scene, JObject args)
        {
            string plan = CutsceneProvenance.Plan(args, required: true);
            string name = (string)args["root"], path = (string)args["timelinePath"];
            if (string.IsNullOrEmpty(name) || name.Contains("/") || string.IsNullOrEmpty(path) ||
                path.Length > 512 || path.Contains("\\") || path.Contains(":") || !(args["cue"] is JObject cue))
                throw new CliException(Unsupported);
            var root = CutsceneCameraRead.Unique(scene, name).gameObject;
            var directors = root.GetComponents<PlayableDirector>();
            if (directors.Length != 1 || directors[0].state == PlayState.Playing ||
                !(directors[0].playableAsset is TimelineAsset timeline)) throw new CliException(Unsupported);
            var director = directors[0];
            string proof = CutsceneProvenance.CameraRevision(path, root, plan, out bool changed)
                + ":" + CutsceneCameraRead.Id(root) + ":" + CutsceneCameraRead.Id(director);
            if (!string.IsNullOrEmpty(scene.path))
                proof += ":" + AssetDatabase.GetAssetDependencyHash(scene.path).ToString();
            var tracks = timeline.GetOutputTracks().Take(1025).ToArray();
            if (tracks.Length > 1024) throw new CliException(Unsupported);
            double total = Seconds((double)args["duration"]);
            double? marker = null, clip = null, length = null, sourceLength = null;
            double original;
            if (cue["signal"] is JObject signal && cue["animation"] == null)
            {
                string signalName = (string)signal["name"];
                original = Seconds((double)signal["time"]);
                marker = Marker(tracks, director, path, signalName, ref proof);
                if (cue["audio"] is JObject audio)
                {
                    if ((string)signal["kind"] != "line" || signalName != "Line." + (string)audio["line"] ||
                        (string)signal["shot"] != (string)audio["shot"] || original != Seconds((double)audio["time"]))
                        throw new CliException(Unsupported);
                    clip = Voice(tracks, director, audio, total, ref proof);
                }
            }
            else if (cue["animation"] is JObject animation && cue["signal"] == null && cue["audio"] == null)
            {
                original = Seconds((double)animation["time"]);
                bool readDuration = args["readDuration"]?.Type == JTokenType.Boolean && (bool)args["readDuration"];
                bool readSource = args["readSourceDuration"]?.Type == JTokenType.Boolean && (bool)args["readSourceDuration"];
                clip = Motion(tracks, director, animation, total, readDuration, readSource, ref proof, out length, out sourceLength);
            }
            else throw new CliException(Unsupported);
            if (!changed && (length.HasValue || (marker.HasValue && marker != original) || (clip.HasValue && clip != original)))
                throw new CliException("This cue does not match the generated Timeline.");
            using var sha = SHA256.Create();
            string revision = BitConverter.ToString(sha.ComputeHash(Encoding.UTF8.GetBytes(proof))).Replace("-", "").ToLowerInvariant();
            var result = new JObject { ["epoch"] = Bridge.Epoch, ["scenePath"] = scene.path,
                ["planSha256"] = plan, ["revision"] = revision, ["cue"] = cue.DeepClone(),
                ["marker"] = marker, ["clip"] = clip };
            if (length.HasValue) result["clipDuration"] = length.Value;
            if (sourceLength.HasValue) result["sourceDuration"] = sourceLength.Value;
            return result;
        }
    }
}
#endif
