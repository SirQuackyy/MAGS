using System;
using System.Collections.Generic;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    internal static partial class EditorAssets
    {
        [CliCommand("animation_pose_read", Description = "Sample one saved transform key on an isolated copy of the selected rig.")]
        public static object ReadAnimationPose(JObject args) => ReadPose(args, false);

        [CliCommand("animation_source_clip_pose", Description = "Sample a reviewed model clip key on an isolated rig copy.")]
        public static object ReadImportedClipPose(JObject args) => ReadPose(args, true);

        static object ReadPose(JObject args, bool imported)
        {
            if (args.Count != (imported ? 11 : 10) ||
                (imported && args["dependency"]?.Type != JTokenType.String) ||
                new[] { "path", "guid", "editorEpoch", "localId", "sha256", "metadataSha256", "rig" }
                    .Any(key => args[key]?.Type != JTokenType.String) ||
                new[] { "assetRevision", "revision", "key" }.Any(key => args[key]?.Type != JTokenType.Integer))
                throw new CliException("Choose a saved rig and a current clip key.");

            string path = (string)args["path"];
            var identity = new JObject {
                ["path"] = path, ["guid"] = (string)args["guid"], ["editorEpoch"] = (string)args["editorEpoch"]
            };
            AnimationClip clip;
            JObject timing;
            if (imported)
            {
                foreach (string field in new[] { "localId", "sha256", "metadataSha256", "assetRevision", "dependency" })
                    identity[field] = args[field].DeepClone();
                timing = ReadImportedAnimation(identity, out clip);
            }
            else
            {
                timing = (JObject)ReadAnimationClip(identity);
                clip = AssetDatabase.LoadMainAssetAtPath(path) as AnimationClip;
            }
            if (new[] { "localId", "sha256", "metadataSha256", "assetRevision" }
                .Any(key => !JToken.DeepEquals(timing[key], args[key])))
                throw new CliException("The clip key list expired. Refresh Unity keys.");
            var keys = (JArray)timing["keys"];
            long index = (long)args["key"];
            if (index < 0 || index >= keys.Count)
                throw new CliException("Select a key from the current Unity clip.");
            float time = (float)keys[(int)index]["time"];

            string rigId = (string)args["rig"];
            long revision = (long)args["revision"];
            var source = EditorObjects.AnimationRig(rigId, revision);
            var scene = source.scene;
            if (scene.isDirty || !scene.path.EndsWith(".unity", StringComparison.OrdinalIgnoreCase))
                throw new CliException("Save the selected rig's scene before sampling a pose.");
            CheckParts(scene.path);
            CheckLocal(scene.path);
            CheckLocal(scene.path + ".meta");
            string sceneHash = Hash(scene.path), sceneMeta = Hash(scene.path + ".meta");

            if (!clip || clip.humanMotion || AnimationUtility.GetObjectReferenceCurveBindings(clip).Length != 0)
                throw new CliException("Open this humanoid or object-reference animation in Unity.");
            var nodes = new List<PoseNode>();
            var indices = new Dictionary<string, int>(StringComparer.Ordinal);
            CollectPoseNodes(source.transform, "", -1, 0, nodes, indices);
            var bindings = AnimationUtility.GetCurveBindings(clip);
            if (bindings.Length == 0 || bindings.Any(b => b.type != typeof(Transform) ||
                !PoseProperty(b.propertyName) || !indices.ContainsKey(b.path)))
                throw new CliException("The selected rig does not resolve every transform binding. Inspect this clip in Unity.");
            var animated = new HashSet<string>(bindings.Select(binding => binding.path), StringComparer.Ordinal);

            var active = SceneManager.GetActiveScene();
            var selection = Selection.objects;
            int undo = Undo.GetCurrentGroup();
            int previewCount = EditorSceneManager.previewSceneCount;
            var preview = EditorSceneManager.NewPreviewScene();
            var result = new JArray();
            AnimationClip sample = null;
            try
            {
                if (imported)
                {
                    sample = UnityEngine.Object.Instantiate(clip);
                    sample.hideFlags = HideFlags.HideAndDontSave;
                    var settings = AnimationUtility.GetAnimationClipSettings(sample);
                    settings.loopTime = false;
                    settings.loopBlend = false;
                    AnimationUtility.SetAnimationClipSettings(sample, settings);
                    sample.wrapMode = WrapMode.ClampForever;
                }
                var clones = new List<Transform>(nodes.Count);
                foreach (var node in nodes)
                {
                    var clone = EditorUtility.CreateGameObjectWithHideFlags(
                        node.Source.name, HideFlags.HideAndDontSave);
                    SceneManager.MoveGameObjectToScene(clone, preview);
                    var transform = clone.transform;
                    if (node.Parent >= 0) transform.SetParent(clones[node.Parent], false);
                    transform.localPosition = node.Source.localPosition;
                    transform.localRotation = node.Source.localRotation;
                    transform.localScale = node.Source.localScale;
                    clones.Add(transform);
                }
                (sample != null ? sample : clip).SampleAnimation(clones[0].gameObject, time);
                for (int i = 0; i < nodes.Count; i++)
                {
                    var node = nodes[i];
                    var transform = clones[i];
                    result.Add(new JObject {
                        ["path"] = node.Path, ["parent"] = node.Parent, ["animated"] = animated.Contains(node.Path),
                        ["position"] = PoseVector(transform.position), ["localPosition"] = PoseVector(transform.localPosition)
                    });
                }
            }
            finally
            {
                if (sample) UnityEngine.Object.DestroyImmediate(sample);
                EditorSceneManager.ClosePreviewScene(preview);
            }

            if (scene.isDirty || SceneManager.GetActiveScene() != active ||
                !selection.SequenceEqual(Selection.objects) || Undo.GetCurrentGroup() != undo ||
                EditorSceneManager.previewSceneCount != previewCount ||
                EditorObjects.AnimationRig(rigId, revision) != source ||
                EditorUtility.IsDirty(clip) || Revision != (long)timing["assetRevision"] ||
                (string)timing["sha256"] != Hash(path) || (string)timing["metadataSha256"] != Hash(path + ".meta") ||
                sceneHash != Hash(scene.path) || sceneMeta != Hash(scene.path + ".meta"))
                throw new CliException("Unity changed during the pose read. Refresh the clip and rig.");

            if (imported)
            {
                RequireImportedIdentity(path, (string)timing["guid"], (string)timing["dependency"],
                    (string)timing["sha256"], (string)timing["metadataSha256"]);
                if (ImportedLocalId(clip, (string)timing["guid"]).ToString(System.Globalization.CultureInfo.InvariantCulture) !=
                    (string)timing["localId"])
                    throw new CliException("The imported clip changed during sampling. Read Unity clips again.");
            }
            var pose = new JObject {
                ["epoch"] = Bridge.Epoch, ["assetRevision"] = Revision, ["revision"] = revision,
                ["rig"] = rigId, ["rigName"] = source.name, ["scene"] = scene.path,
                ["sceneSha256"] = sceneHash, ["sceneMetadataSha256"] = sceneMeta,
                ["path"] = path, ["guid"] = (string)timing["guid"], ["localId"] = (string)timing["localId"],
                ["sha256"] = (string)timing["sha256"], ["metadataSha256"] = (string)timing["metadataSha256"],
                ["key"] = index, ["time"] = time, ["nodes"] = result
            };
            if (imported) pose["dependency"] = timing["dependency"].DeepClone();
            return pose;
        }

        readonly struct PoseNode
        {
            internal readonly Transform Source;
            internal readonly string Path;
            internal readonly int Parent;

            internal PoseNode(Transform source, string path, int parent)
            {
                Source = source;
                Path = path;
                Parent = parent;
            }
        }

        static void CollectPoseNodes(Transform source, string path, int parent, int depth,
            List<PoseNode> nodes, Dictionary<string, int> indices)
        {
            if (depth > 32 || nodes.Count >= 256 || path.Length > 512 ||
                source.name.Length > 128 || source.name.Any(c => char.IsControl(c) || c == '/') ||
                source is RectTransform || PrefabUtility.IsPartOfPrefabInstance(source))
                throw new CliException("Use Unity to inspect this prefab, UI or extended hierarchy.");
            int index = nodes.Count;
            if (indices.ContainsKey(path))
                throw new CliException("The selected rig contains ambiguous transform paths.");
            indices.Add(path, index);
            nodes.Add(new PoseNode(source, path, parent));
            foreach (Transform child in source)
            {
                if (string.IsNullOrEmpty(child.name))
                    throw new CliException("The selected rig contains an unnamed transform.");
                CollectPoseNodes(child, path.Length == 0 ? child.name : path + "/" + child.name,
                    index, depth + 1, nodes, indices);
            }
        }

        static bool PoseProperty(string property)
        {
            int dot = property.LastIndexOf('.');
            if (dot < 0 || dot + 2 != property.Length) return false;
            char axis = property[dot + 1];
            bool spatial = axis == 'x' || axis == 'y' || axis == 'z';
            switch (property.Substring(0, dot))
            {
                case "m_LocalPosition":
                case "m_LocalScale":
                case "localEulerAnglesRaw":
                case "localEulerAnglesBaked":
                    return spatial;
                case "m_LocalRotation":
                    return spatial || axis == 'w';
                default:
                    return false;
            }
        }

        static JArray PoseVector(Vector3 value)
        {
            if (!FinitePose(value.x) || !FinitePose(value.y) || !FinitePose(value.z))
                throw new CliException("The sampled pose lies outside the preview range.");
            return new JArray(value.x, value.y, value.z);
        }

        static bool FinitePose(float value) => !float.IsNaN(value) && Mathf.Abs(value) <= 1000000f;
    }
}
