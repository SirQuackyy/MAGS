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
            if (args.Count != 3)
                throw new CliException("Select a saved FBX or GLB model in Project.");
            var (path, guid) = ImportedModel(args);
            string sha = Hash(path), metadata = SavedAnimationImporter(path);
            var dependency = AssetDatabase.GetAssetDependencyHash(path);
            if (!dependency.isValid)
                throw new CliException("Unity has not finished importing this model.");

            var clips = new JArray();
            var identities = new HashSet<long>();
            foreach (var clip in VisibleImportedClips(path))
            {
                if (clips.Count == 64)
                    throw new CliException("Inspect models with over 64 imported clips in Unity.");
                long localId = ImportedLocalId(clip, guid);
                if (!identities.Add(localId))
                    throw new CliException("Unity returned duplicate IDs for imported clips.");
                if (string.IsNullOrWhiteSpace(clip.name) || clip.name.Length > 160 || clip.name.Any(char.IsControl) ||
                    !ValidClipTiming(clip.length, clip.frameRate))
                    throw new CliException("Inspect this model's full clip list in Unity.");
                clips.Add(new JObject {
                    ["name"] = clip.name, ["localId"] = localId.ToString(CultureInfo.InvariantCulture),
                    ["duration"] = clip.length, ["frameRate"] = clip.frameRate
                });
            }
            if (guid != GuidAt(path) || dependency != AssetDatabase.GetAssetDependencyHash(path) ||
                sha != Hash(path) || metadata != SavedAnimationImporter(path))
                throw new CliException("The model or its import settings changed. Refresh Project and read again.");

            return new JObject {
                ["epoch"] = Bridge.Epoch, ["assetRevision"] = Revision, ["path"] = path, ["guid"] = guid,
                ["sha256"] = sha, ["metadataSha256"] = metadata, ["dependency"] = dependency.ToString(),
                ["clips"] = new JArray(clips.OrderBy(c => (string)c["name"], StringComparer.Ordinal)
                                          .ThenBy(c => (string)c["localId"], StringComparer.Ordinal))
            };
        }

        static (string path, string guid) ImportedModel(JObject args)
        {
            if (args["path"]?.Type != JTokenType.String || args["guid"]?.Type != JTokenType.String)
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
            if (new FileInfo(ProjectPaths.Full(path)).Length > 16 * 1024 * 1024)
                throw new CliException("Inspect animation sources larger than 16 MiB in Unity.");
            return (path, guid);
        }

        static string SavedAnimationImporter(string path)
        {
            string metadata = path + ".meta";
            CheckLocal(metadata);
            var importer = AssetImporter.GetAtPath(path);
            if (!importer || EditorUtility.IsDirty(importer))
                throw new CliException("Save pending import settings in Unity before reading its clips.");
            return Hash(metadata);
        }

        static IEnumerable<AnimationClip> VisibleImportedClips(string path) =>
            AssetDatabase.LoadAllAssetsAtPath(path).OfType<AnimationClip>()
                .Where(clip => AssetDatabase.IsSubAsset(clip) && (clip.hideFlags & HideFlags.HideInHierarchy) == 0);

        static long ImportedLocalId(AnimationClip clip, string guid)
        {
            if (EditorUtility.IsDirty(clip) ||
                !AssetDatabase.TryGetGUIDAndLocalFileIdentifier(clip, out string clipGuid, out long localId) ||
                clipGuid != guid || localId == 0)
                throw new CliException("Unity could not identify a saved imported clip. Check its import settings.");
            return localId;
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

            var report = ClipKeyTiming(clip);
            if (EditorUtility.IsDirty(clip) || guid != GuidAt(path) || sha != Hash(path) ||
                metadata != Hash(path + ".meta"))
                throw new CliException("The clip changed during inspection. Refresh Project and read again.");

            AddClipIdentity(report, path, guid, sha, metadata, localId);
            return report;
        }

        [CliCommand("animation_source_clip_keys", Description = "Inspect key times for one reviewed imported model clip.")]
        public static object ReadImportedClipKeys(JObject args) => ReadImportedAnimation(args, out _);

        static JObject ReadImportedAnimation(JObject args, out AnimationClip selected)
        {
            RequireAnimationInspection(args);
            if (args.Count != 8 || args["localId"]?.Type != JTokenType.String ||
                !long.TryParse((string)args["localId"], NumberStyles.AllowLeadingSign,
                    CultureInfo.InvariantCulture, out long localId) ||
                localId == 0 || localId.ToString(CultureInfo.InvariantCulture) != (string)args["localId"] ||
                args["assetRevision"]?.Type != JTokenType.Integer || (long)args["assetRevision"] != Revision ||
                args["dependency"]?.Type != JTokenType.String ||
                args["sha256"]?.Type != JTokenType.String || args["metadataSha256"]?.Type != JTokenType.String)
                throw new CliException("Read the current model import before choosing a clip.");

            var (path, guid) = ImportedModel(args);
            string dependency = (string)args["dependency"];
            string sha = (string)args["sha256"], metadata = (string)args["metadataSha256"];
            void RequireSameImport()
            {
                RequireImportedIdentity(path, guid, dependency, sha, metadata);
            }

            RequireSameImport();
            selected = null;
            int reviewedCount = 0;
            foreach (var clip in VisibleImportedClips(path))
            {
                if (++reviewedCount > 64)
                    throw new CliException("Inspect models with over 64 imported clips in Unity.");
                if (ImportedLocalId(clip, guid) != localId) continue;
                if (selected)
                    throw new CliException("Unity returned more than one clip for this asset ID.");
                selected = clip;
            }
            if (!selected)
                throw new CliException("Unity could not find the reviewed imported clip. Read Unity clips again.");

            var report = ClipKeyTiming(selected);
            RequireSameImport();
            if (ImportedLocalId(selected, guid) != localId)
                throw new CliException("The imported clip changed. Read Unity clips again.");

            AddClipIdentity(report, path, guid, sha, metadata, localId);
            report["dependency"] = dependency;
            return report;
        }

        static void RequireImportedIdentity(string path, string guid, string dependency, string sha, string metadata)
        {
            var actual = AssetDatabase.GetAssetDependencyHash(path);
            if (!actual.isValid || actual.ToString() != dependency || guid != GuidAt(path) ||
                sha != Hash(path) || metadata != SavedAnimationImporter(path))
                throw new CliException("The model import changed. Read Unity clips again.");
        }

        static void AddClipIdentity(JObject report, string path, string guid, string sha, string metadata, long localId)
        {
            report["epoch"] = Bridge.Epoch;
            report["assetRevision"] = Revision;
            report["path"] = path;
            report["guid"] = guid;
            report["localId"] = localId.ToString(CultureInfo.InvariantCulture);
            report["sha256"] = sha;
            report["metadataSha256"] = metadata;
        }

        static JObject ClipKeyTiming(AnimationClip clip)
        {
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
            return new JObject {
                ["duration"] = duration, ["frameRate"] = frameRate,
                ["curves"] = valueBindings.Length + referenceBindings.Length,
                ["keys"] = new JArray(times.Select(pair => new JObject { ["time"] = pair.Key, ["count"] = pair.Value }))
            };
        }
    }
}
