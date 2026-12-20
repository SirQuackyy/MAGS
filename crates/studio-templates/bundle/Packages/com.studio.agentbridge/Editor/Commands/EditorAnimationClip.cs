using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

namespace Studio.AgentBridge
{
    internal static partial class EditorAssets
    {
        static void RequireAnimationInspection(JObject args)
        {
            if (Application.isBatchMode || EditorApplication.isPlayingOrWillChangePlaymode ||
                EditorApplication.isCompiling || EditorApplication.isUpdating || AnimationMode.InAnimationMode() ||
                !StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()) ||
                args?["editorEpoch"]?.Type != JTokenType.String || (string)args["editorEpoch"] != Bridge.Epoch)
                throw new CliException("Stop playback and animation preview in the attached Unity Editor, then try again.");
        }

        [CliCommand("animation_source_clips", Description = "List the AnimationClips currently imported for a model.")]
        public static object ReadImportedClips(JObject args)
        {
            RequireAnimationInspection(args);
            if (args.Count != 3 || args["path"]?.Type != JTokenType.String || args["guid"]?.Type != JTokenType.String)
                throw new CliException("Select a saved FBX or GLB model in Project.");
            string path = (string)args["path"];
            CheckParts(path);
            if (!path.EndsWith(".fbx", StringComparison.OrdinalIgnoreCase) &&
                !path.EndsWith(".glb", StringComparison.OrdinalIgnoreCase))
                throw new CliException("Select a saved FBX or GLB model in Project.");
            CheckLocal(path);
            string guid = GuidAt(path);
            if (guid != (string)args["guid"])
                throw new CliException("The model moved or was replaced. Refresh Project.");
            string sha = Hash(path), metadata = CleanImporterHash(path);
            var dependency = AssetDatabase.GetAssetDependencyHash(path);
            if (!dependency.isValid)
                throw new CliException("Unity has not finished importing this model.");

            var clips = new JArray();
            var identities = new HashSet<long>();
            foreach (var clip in AssetDatabase.LoadAllAssetsAtPath(path).OfType<AnimationClip>())
            {
                if (!AssetDatabase.IsSubAsset(clip) || (clip.hideFlags & HideFlags.HideInHierarchy) != 0)
                    continue;
                if (clips.Count == 64)
                    throw new CliException("Inspect models with over 64 imported clips in Unity.");
                if (EditorUtility.IsDirty(clip) ||
                    !AssetDatabase.TryGetGUIDAndLocalFileIdentifier(clip, out string clipGuid, out long localId) ||
                    clipGuid != guid || localId == 0 || !identities.Add(localId))
                    throw new CliException("Unity could not identify a saved imported clip. Check its import settings.");
                if (string.IsNullOrWhiteSpace(clip.name) || clip.name.Length > 160 || clip.name.Any(char.IsControl) ||
                    !ValidClipTiming(clip.length, clip.frameRate))
                    throw new CliException("Inspect this model's full clip list in Unity.");
                clips.Add(new JObject {
                    ["name"] = clip.name, ["localId"] = localId.ToString(CultureInfo.InvariantCulture),
                    ["duration"] = clip.length, ["frameRate"] = clip.frameRate
                });
            }
            if (guid != GuidAt(path) || dependency != AssetDatabase.GetAssetDependencyHash(path) ||
                sha != Hash(path) || metadata != CleanImporterHash(path))
                throw new CliException("The model or its import settings changed. Refresh Project and read again.");

            return new JObject {
                ["epoch"] = Bridge.Epoch, ["assetRevision"] = Revision, ["path"] = path, ["guid"] = guid,
                ["sha256"] = sha, ["metadataSha256"] = metadata, ["dependency"] = dependency.ToString(),
                ["clips"] = new JArray(clips.OrderBy(c => (string)c["name"], StringComparer.Ordinal)
                                          .ThenBy(c => (string)c["localId"], StringComparer.Ordinal))
            };
        }

        static bool ValidClipTiming(float duration, float frameRate) =>
            !float.IsNaN(duration) && !float.IsInfinity(duration) && duration >= 0 && duration <= 86400 &&
            !float.IsNaN(frameRate) && !float.IsInfinity(frameRate) && frameRate > 0 && frameRate <= 1000;

        // Read saved asset identity and the keys Unity currently sees. No
        // AnimationMode sampling, rig binding, import or asset writes.
        [CliCommand("animation_clip_read", Description = "Inspect key times from a saved standalone AnimationClip.")]
        public static object ReadAnimationClip(JObject args)
        {
            RequireAnimationInspection(args);
            if (args.Count != 3 || args["path"]?.Type != JTokenType.String || args["guid"]?.Type != JTokenType.String)
                throw new CliException("Select a saved standalone Unity animation clip in Project.");

            string path = (string)args["path"];
            CheckParts(path);
            if (!path.EndsWith(".anim", StringComparison.OrdinalIgnoreCase))
                throw new CliException("Select a standalone .anim asset.");
            CheckLocal(path);
            CheckLocal(path + ".meta");
            string guid = GuidAt(path);
            if (guid != (string)args["guid"])
                throw new CliException("The animation clip moved or was replaced. Refresh Project.");
            if (new FileInfo(ProjectPaths.Full(path)).Length > 16 * 1024 * 1024)
                throw new CliException("Inspect clips larger than 16 MiB in Unity.");
            string sha = Hash(path), metadata = Hash(path + ".meta");

            var clip = AssetDatabase.LoadMainAssetAtPath(path) as AnimationClip;
            if (!clip || EditorUtility.IsDirty(clip) ||
                !AssetDatabase.TryGetGUIDAndLocalFileIdentifier(clip, out string clipGuid, out long localId) ||
                clipGuid != guid || localId == 0)
                throw new CliException("Open a saved AnimationClip and resolve unsaved changes in Unity.");
            float duration = clip.length, frameRate = clip.frameRate;
            if (!ValidClipTiming(duration, frameRate))
                throw new CliException("This clip's timing is outside the supported range.");

            var valueBindings = AnimationUtility.GetCurveBindings(clip);
            var referenceBindings = AnimationUtility.GetObjectReferenceCurveBindings(clip);
            if (valueBindings.Length + referenceBindings.Length > 512)
                throw new CliException("Inspect clips with over 512 curves in Unity.");

            var times = new SortedDictionary<float, int>();
            int remaining = 32768;
            void Add(float time)
            {
                if (--remaining < 0 || float.IsNaN(time) || float.IsInfinity(time) ||
                    time < 0 || time > duration + 0.0001f)
                    throw new CliException("Inspect this clip's full key range in Unity.");
                times.TryGetValue(time, out int count);
                times[time] = count + 1;
                if (times.Count > 512)
                    throw new CliException("Inspect clips with over 512 distinct key times in Unity.");
            }
            foreach (var binding in valueBindings)
            {
                var curve = AnimationUtility.GetEditorCurve(clip, binding);
                if (curve == null || curve.length > remaining)
                    throw new CliException("Inspect this clip's full key range in Unity.");
                for (int i = 0; i < curve.length; i++) Add(curve[i].time);
            }
            foreach (var binding in referenceBindings)
            {
                var keys = AnimationUtility.GetObjectReferenceCurve(clip, binding);
                if (keys == null || keys.Length > remaining)
                    throw new CliException("Inspect this clip's full key range in Unity.");
                foreach (var key in keys) Add(key.time);
            }
            if (EditorUtility.IsDirty(clip) || guid != GuidAt(path) || sha != Hash(path) ||
                metadata != Hash(path + ".meta"))
                throw new CliException("The clip changed during inspection. Refresh Project and read again.");

            return new JObject {
                ["epoch"] = Bridge.Epoch, ["assetRevision"] = Revision, ["path"] = path, ["guid"] = guid,
                ["localId"] = localId.ToString(CultureInfo.InvariantCulture),
                ["sha256"] = sha, ["metadataSha256"] = metadata, ["duration"] = duration,
                ["frameRate"] = frameRate, ["curves"] = valueBindings.Length + referenceBindings.Length,
                ["keys"] = new JArray(times.Select(pair => new JObject { ["time"] = pair.Key, ["count"] = pair.Value }))
            };
        }
    }
}
