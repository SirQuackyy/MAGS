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
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    internal static partial class LightingCommands
    {
        const string ProbeConflict = "Probe ownership or contents changed. Inspect the existing roots in Unity.";
        const string ProbeStale = "The active scene or probe review changed. Review the scene again.";
        static string pendingProbes;
        static JObject reviewedProbes;


        // Names identify potential collisions, never permission to destroy.
        // Check both roots and every child before touching either hierarchy.
        internal static GameObject[] ProbeNodes(Scene scene)
        {
            var roots = scene.GetRootGameObjects();
            var nodes = new List<GameObject>();
            foreach (var name in new[] { ProbesName, ReflectionRootName })
            {
                var matches = roots.Where(r => r.name == name).Take(2).ToArray();
                if (matches.Length > 1) throw new CliException(ProbeConflict);
                if (matches.Length == 0) continue;
                var go = matches[0];
                bool light = name == ProbesName;
                if (light ? go.transform.childCount != 0 || !go.GetComponent<LightProbeGroup>() ||
                    go.GetComponents<Component>().Length != 2 :
                    go.transform.childCount < 1 || go.transform.childCount > 64 || go.GetComponents<Component>().Length != 1)
                    throw new CliException(ProbeConflict);
                nodes.Add(go);
                for (int i = 0; i < go.transform.childCount; i++)
                {
                    var child = go.transform.GetChild(i).gameObject;
                    if (child.name != "Reflection Probe " + (i + 1) || child.transform.childCount != 0 ||
                        !child.GetComponent<ReflectionProbe>() || child.GetComponents<Component>().Length != 2)
                        throw new CliException(ProbeConflict);
                    nodes.Add(child);
                }
            }
            return nodes.ToArray();
        }

        // A scene save may run arbitrary callbacks. Compare both references and
        // the pre-save values before authorizing later replacement. Fresh scene
        // objects may not yet have a stable local file ID before SaveScene.
        static Action<GameObject[]> CaptureLightingWrite(GameObject[] nodes)
        {
            var original = nodes.ToArray();
            var components = original.SelectMany(n => n.GetComponents<Component>()).ToArray();
            string values = LightingSeal(original, false);
            return current =>
            {
                if (original.Any(n => !n) || components.Any(c => !c) ||
                    !current.SequenceEqual(original) ||
                    !current.SelectMany(n => n.GetComponents<Component>()).SequenceEqual(components) ||
                    values != LightingSeal(current, false))
                    throw new CliException("Lighting objects changed during save. Ownership was not assigned. Inspect Unity.");
            };
        }

        // Persist only a local proof, never tags, scripts, userData or new
        // project assets. Reopening works with the original scene GUID and
        // object IDs. Missing Library data or edits require manual review.
        static string LightingSeal(GameObject[] nodes, bool stableIds)
        {
            using var stream = new MemoryStream();
            using var writer = new BinaryWriter(stream, Encoding.UTF8, true);
            void Identity(UnityEngine.Object obj)
            {
                var id = GlobalObjectId.GetGlobalObjectIdSlow(obj);
                if (id.targetObjectId == 0 || id.identifierType == 0)
                    throw new CliException(ProbeConflict);
                writer.Write(id.ToString());
            }
            foreach (var go in nodes)
            {
                if (stableIds) Identity(go);
                writer.Write(go.name);
                writer.Write(go.tag);
                writer.Write(go.layer);
                writer.Write(go.activeSelf);
                writer.Write((int)GameObjectUtility.GetStaticEditorFlags(go));
                foreach (var component in go.GetComponents<Component>())
                {
                    CheckOwner(component);
                    if (stableIds) Identity(component);
                    writer.Write(component.GetType().FullName);
                    if (!stableIds && component is LightProbeGroup group)
                    {
                        // Compare the native position array directly as well as
                        // serialized data. Keep existing saved probe seals valid.
                        var points = group.probePositions;
                        writer.Write(points.Length);
                        foreach (var p in points) { writer.Write(p.x); writer.Write(p.y); writer.Write(p.z); }
                    }
#if STUDIO_HAS_URP
                    if (component is UnityEngine.Rendering.Volume volume) Identity(volume.sharedProfile);
#endif
                    using var so = new SerializedObject(component);
                    using var prop = so.GetIterator();
                    bool first = true;
                    while (prop.Next(first))
                    {
                        first = false;
                        // These references contain transient instance IDs.
                        // Checked by the ordered shape and stable IDs above.
                        if (prop.propertyPath == "m_GameObject" || prop.propertyPath == "m_Father" ||
                            prop.propertyPath == "m_Children") continue;
                        writer.Write(prop.propertyPath);
#if STUDIO_HAS_URP
                        // A Volume's script is identified by the component type.
                        // Use persistent IDs for its serialized asset references.
                        if (component is UnityEngine.Rendering.Volume &&
                            prop.propertyType == SerializedPropertyType.ObjectReference && prop.objectReferenceValue)
                        {
                            if (prop.propertyPath != "m_Script") Identity(prop.objectReferenceValue);
                            continue;
                        }
#endif
                        writer.Write(prop.contentHash.ToString());
                    }
                }
            }
            writer.Flush();
            stream.Position = 0;
            using var sha = SHA256.Create();
            return Hex(sha.ComputeHash(stream));
        }

        static string ProbeOwnership(Scene scene, bool register = false)
        {
            var nodes = ProbeNodes(scene);
            if (nodes.Length == 0) return "";
            if (string.IsNullOrEmpty(scene.path)) throw new CliException(ProbeConflict);
            string seal = LightingSeal(nodes, true);
            LightingProof("owned-probes-", seal, register, ProbeConflict);
            return seal;
        }

        static void LightingProof(string prefix, string seal, bool register, string conflict)
        {
            string dir = ProjectPaths.Root;
            foreach (string part in new[] { "Library", "AgentBridge" })
            {
                dir = Path.Combine(dir, part);
                if (!Directory.Exists(dir) || (File.GetAttributes(dir) & FileAttributes.ReparsePoint) != 0)
                    throw new CliException(conflict);
            }
            string path = Path.Combine(dir, prefix + seal);
            if (register && !File.Exists(path))
            {
                using var output = new FileStream(path, FileMode.CreateNew, FileAccess.Write, FileShare.None);
                byte[] bytes = Encoding.ASCII.GetBytes(seal);
                output.Write(bytes, 0, bytes.Length);
            }
            if (!File.Exists(path) || (File.GetAttributes(path) & FileAttributes.ReparsePoint) != 0 ||
                new FileInfo(path).Length != 64 || File.ReadAllText(path) != seal)
                throw new CliException(conflict);
        }

        // A batch role may receive separate Editor processes for bounds and
        // placement. Only an explicit saved scene can cross that boundary.
        // The desktop also pins the exact Editor epoch and open scene set.
        static JObject ProbeReview(Scene scene, bool clear, JObject args)
        {
            if (EditorApplication.isCompiling || EditorApplication.isUpdating || EditorApplication.isPlayingOrWillChangePlaymode ||
                Lightmapping.isRunning || AnimationMode.InAnimationMode() || SceneManager.sceneCount != 1 ||
                !scene.IsValid() || !scene.isLoaded || scene != SceneManager.GetActiveScene() || scene.isDirty ||
                EditorSceneManager.IsPreviewScene(scene) || !StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()) ||
                !scene.path.StartsWith("Assets/", StringComparison.Ordinal) || !scene.path.EndsWith(".unity", StringComparison.Ordinal) ||
                !AssetDatabase.IsOpenForEdit(scene.path) || (Application.isBatchMode && (string)args["scenePath"] != scene.path))
                throw new CliException("Open one clean, saved scene and finish other edits before changing probes.");
            string path = CheckLightingPath(scene.path);
            if ((File.GetAttributes(path) & FileAttributes.ReadOnly) != 0 ||
                (File.GetAttributes(path + ".meta") & FileAttributes.ReparsePoint) != 0)
                throw new CliException(ProbeStale);
            string scope = Application.isBatchMode ? "batch" : EditorSceneDocuments.Scope();
            string guid = AssetDatabase.AssetPathToGUID(scene.path);
            if (scope.Length == 0 || guid.Length != 32 || AssetDatabase.GUIDToAssetPath(guid) != scene.path)
                throw new CliException(ProbeStale);
            string owned = ProbeOwnership(scene);
            if (clear && owned.Length == 0) throw new CliException("No verified Studio probes in the scene.");
            using var bytes = File.OpenRead(path);
            if (bytes.Length == 0 || bytes.Length > 128L * 1024 * 1024) throw new CliException(ProbeStale);
            using var sha = SHA256.Create();
            return new JObject {
                ["file"] = Hex(sha.ComputeHash(bytes)),
                ["ticket"] = Application.isBatchMode ? "batch" : pendingProbes,
                ["scene"] = scene.path, ["scope"] = scope, ["guid"] = guid, ["owned"] = owned,
                ["dependency"] = AssetDatabase.GetAssetDependencyHash(scene.path).ToString(),
                ["op"] = clear ? "clear" : "place", ["save"] = CliArgs.Bool(args, "save", true)
            };
        }

        internal static void MatchProbeReview(JObject expected, JToken received)
        {
            if (expected == null || !JToken.DeepEquals(expected, received))
                throw new CliException(ProbeStale);
        }

        static void CheckProbeGrid(JObject plan)
        {
            bool Scalar(JToken value)
            {
                if (value == null || (value.Type != JTokenType.Integer && value.Type != JTokenType.Float)) return false;
                double n = (double)value;
                return n >= -10000000 && n <= 10000000;
            }
            bool Vector(JToken v, int n) => v is JArray a && a.Count == n && a.All(Scalar);
            if (!(plan["columns"] is JArray columns) || columns.Count == 0 || columns.Count > 10000 ||
                columns.Any(c => !Vector(c, 2)) || !(plan["heights"] is JArray heights) ||
                heights.Count == 0 || heights.Count > 8 || heights.Any(h => !Scalar(h)) ||
                !(plan["reflection"] is JArray boxes) || boxes.Count > 64 ||
                boxes.Any(b => !(b is JObject box) || !Vector(box["center"], 3) || !Vector(box["size"], 3)))
                throw new CliException("Use a bounded Studio probe grid.");
        }

        static bool SaveProbes(Scene scene, JObject args, JArray assets)
        {
            // Explicit dirty marking survives Undo. An unsaved placement must
            // rely on Unity's own object Undo records to restore clean state.
            Undo.FlushUndoRecordObjects();
            return CliArgs.Bool(args, "save", true) && SaveScene(scene, args, assets);
        }

        static JObject ManageProbes(JObject args, string action)
        {
            bool clear = action == "reviewClear" || action == "clearReviewed";
            bool inspect = action == "reviewClear" || action == "reviewPlace";
            if (!inspect && action != "placeReviewed" && action != "clearReviewed")
                throw new CliException("Review probe ownership and scene identity with the current Studio before changing probes.");
            // Live requests never open a different scene over the user.
            var scene = SceneManager.GetActiveScene();
            if (scene.isDirty || args["force"] != null) throw new CliException(ProbeStale);
            if (Application.isBatchMode) scene = ResolveScene(args);
            else if (args["scenePath"] != null && (string)args["scenePath"] != scene.path)
                throw new CliException(ProbeStale);
            if (inspect && !Application.isBatchMode) pendingProbes = Guid.NewGuid().ToString("N");
            if (!Application.isBatchMode && string.IsNullOrEmpty(pendingProbes)) throw new CliException(ProbeStale);
            var review = ProbeReview(scene, clear, args);
            if (inspect)
            {
                var info = clear ? new JObject() : (JObject)Probes(new JObject { ["action"] = "bounds" });
                if (!Application.isBatchMode) reviewedProbes = (JObject)review.DeepClone();
                info["review"] = review;
                return info;
            }
            MatchProbeReview(review, args["review"]);
            if (!Application.isBatchMode) MatchProbeReview(reviewedProbes, args["review"]);
            var assets = new JArray();
            JObject result;
            Undo.IncrementCurrentGroup();
            int group = Undo.GetCurrentGroup();
            try
            {
                Undo.SetCurrentGroupName(clear ? "Remove Studio probes" : "Place Studio probes");
                if (clear)
                {
                    pendingProbes = null;
                    var roots = ProbeNodes(scene).Where(go => !go.transform.parent).ToArray();
                    foreach (var root in roots) Undo.DestroyObjectImmediate(root);
                    result = new JObject { ["removed"] = roots.Length, ["saved"] = SaveProbes(scene, args, assets), ["assets"] = assets };
                }
                else result = Place(scene, args, assets);
                Undo.FlushUndoRecordObjects();
                if (Undo.GetCurrentGroup() != group) throw new CliException("Probe Undo isolation changed. Inspect Unity.");
                Undo.CollapseUndoOperations(group);
            }
            finally
            {
                if (Undo.GetCurrentGroup() == group) Undo.IncrementCurrentGroup();
            }
            if ((bool)review["save"] && ((bool)result["saved"] != true || scene.isDirty))
                throw new CliException("Probe save unconfirmed. Inspect the scene in Unity before continuing.");
            result["review"] = review;
            return result;
        }
    }
}
