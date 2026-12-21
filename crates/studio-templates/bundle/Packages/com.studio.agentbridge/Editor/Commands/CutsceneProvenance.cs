#if STUDIO_HAS_TIMELINE
using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
using UnityEngine.Events;
using UnityEngine.Playables;
using UnityEngine.SceneManagement;
using UnityEngine.Timeline;

namespace Studio.AgentBridge
{
    // The exact playable bytes include the tracks, clips and markers. Keep
    // their checksum in importer metadata, outside the file being measured.
    // This is change detection for generated content, not a signature.
    internal static class CutsceneProvenance
    {
        const string Tag = "mags.timeline/2:";
        static bool Valid(string s) => s != null && s.Length == 64 &&
            s.All(c => c >= '0' && c <= '9' || c >= 'a' && c <= 'f');

        // The Studio planner supplies this identifier. Reformatting JObject
        // in the Editor would not reproduce the original compact Rust bytes.
        internal static string Plan(JObject args, bool required = false)
        {
            var token = args?["planSha256"];
            if (token == null && !required) return null;
            if (token?.Type != JTokenType.String || !Valid((string)token))
                throw new CliException("Provide the current cutscene planSha256 as a lowercase SHA-256 digest.");
            return (string)token;
        }

        static CliException Conflict(string reason) => new CliException(
            "Timeline conflict: " + reason + " Keep the original and build under a different cutscene name.");

        static string Digest(Stream input)
        {
            using var sha = SHA256.Create();
            return BitConverter.ToString(sha.ComputeHash(input)).Replace("-", "").ToLowerInvariant();
        }

        static bool Present(string file)
        {
            try
            {
                if ((File.GetAttributes(file) & FileAttributes.ReparsePoint) != 0)
                    throw Conflict("Linked files and folders cannot be verified.");
                return true;
            }
            catch (FileNotFoundException) { return false; }
            catch (DirectoryNotFoundException) { return false; }
        }

        static string Prefix(TimelineAsset timeline, string path, string root, out AssetImporter importer)
        {
            importer = AssetImporter.GetAtPath(path);
            if (!timeline || AssetDatabase.GetAssetPath(timeline) != path || !importer || importer.assetPath != path ||
                !AssetDatabase.TryGetGUIDAndLocalFileIdentifier(timeline, out string guid, out long localId) ||
                string.IsNullOrEmpty(guid) || localId == 0 || guid != AssetDatabase.AssetPathToGUID(path) ||
                AssetDatabase.GUIDToAssetPath(guid) != path)
                throw Conflict("The generated playable identity changed.");
            if (EditorUtility.IsDirty(timeline) || EditorUtility.IsDirty(importer) ||
                AssetDatabase.LoadAllAssetsAtPath(path).Any(part => !part || EditorUtility.IsDirty(part)))
                throw Conflict("The playable or one of its tracks, clips, markers or import settings has unsaved edits.");
            if (AssetDatabase.GetLabels(timeline).Length != 0 || !string.IsNullOrEmpty(importer.assetBundleName) ||
                !string.IsNullOrEmpty(importer.assetBundleVariant) || importer.GetExternalObjectMap().Count != 0)
                throw Conflict("The playable has custom import metadata.");
            using var identity = new MemoryStream(Encoding.UTF8.GetBytes(path + "\0" + root));
            using var bytes = File.OpenRead(ProjectPaths.Full(path));
            if (bytes.Length == 0 || bytes.Length > 128L * 1024 * 1024)
                throw Conflict("The playable is empty or too large to verify.");
            return Tag + guid + ":" + localId.ToString(CultureInfo.InvariantCulture) + ":" +
                Digest(identity) + ":" + Digest(bytes) + ":";
        }

        // Shared identity and cleanliness checks. Only read-only Timeline
        // inspection accepts a different saved content hash. Check below always
        // requires the full prefix before authorizing preview or replacement.
        static TimelineAsset Saved(string path, string root, bool vacant, out string prefix, out string data)
        {
            prefix = data = null;
            if (!path.StartsWith("Assets/", StringComparison.Ordinal) ||
                !path.EndsWith(".playable", StringComparison.Ordinal) ||
                path.Split('/').Any(p => string.IsNullOrWhiteSpace(p) || p == "." || p == ".."))
                throw Conflict("Choose a playable inside Assets.");
            string current = ProjectPaths.Root;
            foreach (string segment in path.Split('/'))
            {
                current = Path.Combine(current, segment);
                if (!Present(current)) break;
            }
            string destination = ProjectPaths.Full(path);
            bool file = Present(destination) && File.Exists(destination);
            bool meta = Present(destination + ".meta");
            var main = AssetDatabase.LoadMainAssetAtPath(path);
            if (!main && !file && !meta && !Directory.Exists(destination) && vacant)
                return null;
            if (!file || !meta || !(main is TimelineAsset timeline))
                throw Conflict("The playable, its metadata or its import is missing.");
            prefix = Prefix(timeline, path, root, out var importer);
            data = importer.userData;
            if (string.IsNullOrEmpty(data) || !data.StartsWith(Tag, StringComparison.Ordinal))
                throw Conflict("No generated ownership proof was found for this legacy or custom asset.");
            return timeline;
        }

        internal static string CameraRevision(string path, GameObject root, string expectedPlan, out bool changed)
        {
            try
            {
                if (!Valid(expectedPlan)) throw Conflict("Build a verified script before reading Timeline edits.");
                var timeline = Saved(path, root.name, false, out var prefix, out var data);
                var stamp = data.Split(':');
                var current = prefix.Split(':');
                if (stamp.Length != 8 || !stamp.Take(4).SequenceEqual(current.Take(4)) ||
                    !Valid(stamp[4]) || stamp[5] != expectedPlan ||
                    root.GetComponent<PlayableDirector>().playableAsset != timeline)
                    throw Conflict("This Timeline does not belong to the saved script and playable.");
                RequireRig(path, root);
                changed = stamp[4] != current[4];
                using var proof = new MemoryStream(Encoding.UTF8.GetBytes(data + "\0" + prefix));
                return Digest(proof);
            }
            catch (CliException) { throw; }
            catch (Exception) { throw Conflict("The Timeline source could not be verified."); }
        }

        // Returns null exclusively for a completely vacant destination.
        internal static TimelineAsset Check(string path, string root, string expectedPlan = null)
        {
            try
            {
                var timeline = Saved(path, root, expectedPlan == null, out var prefix, out var data);
                if (!timeline) return null;
                if (!data.StartsWith(prefix, StringComparison.Ordinal))
                    throw Conflict("The playable changed since it was generated.");
                var fields = data.Substring(prefix.Length).Split(':');
                if (fields.Length != 3 || (fields[0] != "-" && !Valid(fields[0])) || !Valid(fields[1]) || !Valid(fields[2]))
                    throw Conflict("Unrecognized ownership metadata.");
                if (expectedPlan != null && fields[0] != expectedPlan)
                    throw new CliException("This Timeline was built from a different or unverified script. Build the current script before previewing.");
                return timeline;
            }
            catch (CliException) { throw; }
            catch (Exception) { throw Conflict("The generated playable could not be checked."); }
        }

        // Replacement deletes the old asset and its GUID. A loaded-object
        // search cannot see a closed scene, an uninstantiated prefab or a
        // serialized field on another asset. Query direct import edges in
        // batches and refuse an incomplete scan. Readback never calls this.
        internal static void RequirePrivatePlayable(string path, string ownerScene)
        {
            const int limit = 65536;
            const int batch = 256;
            const string incomplete = "External Timeline references could not be fully checked.";
            try
            {
                if (EditorApplication.isUpdating || EditorApplication.isCompiling ||
                    !AssetDatabase.IsOpenForEdit(path) || !AssetDatabase.IsOpenForEdit(path + ".meta"))
                    throw Conflict(incomplete);
                var timer = System.Diagnostics.Stopwatch.StartNew();
                var inputs = new List<string>(batch);
                void CheckBatch()
                {
                    if (inputs.Count == 0) return;
                    var dependencies = AssetDatabase.GetDependencies(inputs.ToArray(), false);
                    if (dependencies == null) throw Conflict(incomplete);
                    if (dependencies.Contains(path, StringComparer.OrdinalIgnoreCase))
                        throw Conflict("Another imported asset references this Timeline.");
                    if (timer.ElapsedMilliseconds > 2000) throw Conflict(incomplete);
                    inputs.Clear();
                }

                bool found = false;
                int count = 0;
                foreach (string candidate in AssetDatabase.GetAllAssetPaths())
                {
                    if (candidate == path) { found = true; continue; }
                    if (candidate == ownerScene || !(candidate.StartsWith("Assets/", StringComparison.Ordinal) ||
                        candidate.StartsWith("Packages/", StringComparison.Ordinal))) continue;
                    if (++count > limit || timer.ElapsedMilliseconds > 2000) throw Conflict(incomplete);
                    if (AssetDatabase.IsValidFolder(candidate)) continue;
                    inputs.Add(candidate);
                    if (inputs.Count == batch) CheckBatch();
                }
                if (!found) throw Conflict(incomplete);
                CheckBatch();
            }
            catch (CliException) { throw; }
            catch (Exception) { throw Conflict(incomplete); }
        }

        // The owner scene must be excluded from imported dependencies because
        // its own director references the playable. Inspect actual component
        // fields instead, including nested and hidden references in other
        // loaded scenes whose current state may not have been imported yet.
        internal static void RequirePrivateRig(GameObject root, string path)
        {
            const string incomplete = "Loaded scene references could not be fully checked.";
            var timer = System.Diagnostics.Stopwatch.StartNew();
            int remaining = 262144;
            try
            {
                var pending = new Stack<Transform>();
                void Push(Scene scene)
                {
                    if (!scene.isLoaded) throw Conflict(incomplete);
                    foreach (var go in scene.GetRootGameObjects()) pending.Push(go.transform);
                }
                Push(root.scene);
                for (int i = 0; i < SceneManager.sceneCount; i++)
                {
                    var scene = SceneManager.GetSceneAt(i);
                    if (scene != root.scene && scene.isLoaded) Push(scene);
                }
                while (pending.Count != 0)
                {
                    var node = pending.Pop();
                    if (node == root.transform) continue;
                    if (--remaining < pending.Count + node.childCount || timer.ElapsedMilliseconds > 2000)
                        throw Conflict(incomplete);
                    for (int i = 0; i < node.childCount; i++) pending.Push(node.GetChild(i));
                    foreach (var component in node.GetComponents<Component>())
                    {
                        if (!component) throw Conflict(incomplete);
                        if (component is Transform) continue;
                        using var so = new SerializedObject(component);
                        using var field = so.GetIterator();
                        var visited = new HashSet<long>();
                        bool descend = true;
                        while (field.Next(descend))
                        {
                            if (--remaining <= 0 || timer.ElapsedMilliseconds > 2000) throw Conflict(incomplete);
                            var type = field.propertyType;
                            descend = type == SerializedPropertyType.Generic || type == SerializedPropertyType.ExposedReference ||
                                (type == SerializedPropertyType.ManagedReference && visited.Add(field.managedReferenceId));
                            if (type != SerializedPropertyType.ObjectReference) continue;
                            var value = field.objectReferenceValue;
                            if (!value) continue;
                            var target = value is GameObject go ? go.transform : (value as Component)?.transform;
                            if ((target && (target == root.transform || target.IsChildOf(root.transform))) ||
                                (EditorUtility.IsPersistent(value) && AssetDatabase.GetAssetPath(value) == path))
                                throw Conflict("Another scene component references this Timeline or its generated rig.");
                        }
                    }
                }
            }
            catch (CliException) { throw; }
            catch (Exception) { throw Conflict(incomplete); }
        }

        // A copy made with Save As can keep the same director and asset
        // reference. Never let that copy replace the original scene's asset.
        static string SceneKey(GameObject root)
        {
            var scene = root.scene;
            if (!scene.IsValid() || !scene.isLoaded) throw Conflict("The owning scene is no longer loaded.");
            string identity;
            if (string.IsNullOrEmpty(scene.path))
            {
                // Only an exact attached session can verify a scratch scene.
#if UNITY_6000_5_OR_NEWER
                identity = Bridge.Epoch + ":" + scene.handle.GetRawData().ToString(CultureInfo.InvariantCulture);
#else
                identity = Bridge.Epoch + ":" + ((int)scene.handle).ToString(CultureInfo.InvariantCulture);
#endif
            }
            else
            {
                identity = AssetDatabase.AssetPathToGUID(scene.path);
                if (string.IsNullOrEmpty(identity) || AssetDatabase.GUIDToAssetPath(identity) != scene.path)
                    throw Conflict("The saved owner scene could not be verified.");
            }
            using var input = new MemoryStream(Encoding.UTF8.GetBytes(identity));
            return Digest(input);
        }

        // Hash the ordered tree, including inactive nodes. Reject missing scripts.
        // Omit transient poses, activation, object instance IDs and listener
        // contents. Evaluating Timeline or wiring a reaction can change these.
        static string Layout(GameObject root)
        {
            var nodes = new Stack<Transform>();
            nodes.Push(root.transform);
            int remaining = 8192;
            using var stream = new MemoryStream();
            using var writer = new BinaryWriter(stream, Encoding.UTF8, true);
            while (nodes.Count != 0)
            {
                var node = nodes.Pop();
                if (!node || --remaining < nodes.Count + node.childCount || node.name.Length > 512 ||
                    PrefabUtility.IsPartOfPrefabInstance(node.gameObject))
                    throw Conflict("A generated hierarchy can no longer be verified.");
                var components = node.GetComponents<Component>();
                if (components.Length > 128) throw Conflict("Unexpected rig components.");
                writer.Write(node.name);
                writer.Write(node.childCount);
                writer.Write(components.Length);
                foreach (var component in components)
                {
                    if (!component) throw Conflict("A component is missing from the cutscene rig.");
                    var type = component.GetType();
                    writer.Write(type.Assembly.GetName().Name);
                    writer.Write(type.FullName);
                }
                if (stream.Length > 4 * 1024 * 1024) throw Conflict("The cutscene rig exceeds the verification limit.");
                for (int i = node.childCount - 1; i >= 0; i--) nodes.Push(node.GetChild(i));
            }
            writer.Flush();
            stream.Position = 0;
            return Digest(stream);
        }

        // Called after Check on both replacement and verified preview.
        internal static void RequireRig(string path, GameObject root)
        {
            var importer = AssetImporter.GetAtPath(path);
            var metadata = importer ? importer.userData : null;
            var fields = metadata?.Split(':');
            if (!root || fields == null || fields.Length != 8 || !metadata.StartsWith(Tag, StringComparison.Ordinal) ||
                fields[6] != SceneKey(root))
                throw Conflict("This Timeline was generated for a different scene or Editor session.");
            if (fields[7] != Layout(root))
                throw Conflict("The generated rig hierarchy or its components changed.");
        }

        // A copied UnityEvent still points at the old objects. Refuse to
        // destroy either a persistent listener target or its object argument.
        internal static void RequireReusableReactions(GameObject root)
        {
            var receiver = root.GetComponent<SignalReceiver>();
            var seen = new HashSet<SignalAsset>();
            string playable = AssetDatabase.GetAssetPath(root.GetComponent<PlayableDirector>().playableAsset);
            bool Removed(UnityEngine.Object value)
            {
                if (!value) return false;
                if (EditorUtility.IsPersistent(value)) return AssetDatabase.GetAssetPath(value) == playable;
                var node = value is GameObject go ? go.transform : (value as Component)?.transform;
                return node && (node == root.transform || node.IsChildOf(root.transform));
            }
            using var serialized = new SerializedObject(receiver);
            for (int i = 0; i < receiver.Count(); i++)
            {
                var asset = receiver.GetSignalAssetAtIndex(i);
                var reaction = receiver.GetReactionAtIndex(i);
                if (!asset || !seen.Add(asset) || Removed(asset) || reaction == null)
                    throw Conflict("A SignalReceiver entry would be lost on rebuild.");
                int count = reaction.GetPersistentEventCount();
                if (count == 0) continue;
                var calls = serialized.FindProperty("m_Events.m_Events.Array.data[" + i + "].m_PersistentCalls.m_Calls");
                if (calls == null || !calls.isArray || calls.arraySize != count)
                    throw Conflict("The SignalReceiver listeners could not be verified.");
                for (int j = 0; j < count; j++)
                {
                    var target = reaction.GetPersistentTarget(j);
                    if (!target || Removed(target)) throw Conflict("A signal listener points at a missing or generated object.");
                    var call = calls.GetArrayElementAtIndex(j);
                    var mode = call.FindPropertyRelative("m_Mode");
                    if (mode == null) throw Conflict("The signal listener type could not be verified.");
                    if (mode.intValue != (int)PersistentListenerMode.Object) continue;
                    var argument = call.FindPropertyRelative("m_Arguments.m_ObjectArgument");
                    if (argument == null || Removed(argument.objectReferenceValue))
                        throw Conflict("A signal listener argument points at a generated object.");
                }
            }
        }

        // A failed metadata write is not a failed build. Report that the
        // created output is unverified instead of inviting a second write.
        internal static bool Record(TimelineAsset timeline, string path, GameObject root, string plan)
        {
            AssetImporter importer = null;
            string stamp = null;
            try
            {
                stamp = Prefix(timeline, path, root.name, out importer) + (plan ?? "-") + ":" + SceneKey(root) + ":" + Layout(root);
                if (!string.IsNullOrEmpty(importer.userData)) return false;
                importer.userData = stamp;
                if (AssetDatabase.WriteImportSettingsIfDirty(path) && Check(path, root.name, plan) == timeline)
                {
                    RequireRig(path, root);
                    return true;
                }
            }
            catch (Exception) { /* Never replace someone else's importer data. */ }
            // A cached, unpersisted marker must not authorize a later rebuild.
            if (importer && stamp != null && importer.userData == stamp) importer.userData = "";
            return false;
        }
    }

    // Never delete the current playable to make room. A replacement is
    // authored separately, then two GUID-preserving moves switch the paths.
    // The previous asset remains available even if Unity loses the session.
    internal sealed class CutsceneReplacement : IDisposable
    {
        readonly GameObject original;
        readonly TimelineAsset prior;
        readonly Scene scene;
        readonly string path, oldGuid, parent, directory, name;
        readonly int group;
        string newGuid;
        GameObject next;
        bool exchanging, committed;
        internal readonly string StagingPath, StagingName, RecoveryPath, GroupName;

        internal CutsceneReplacement(GameObject original, TimelineAsset prior, string path)
        {
            this.original = original;
            this.prior = prior;
            this.path = path;
            scene = original.scene;
            name = original.name;
            oldGuid = AssetDatabase.AssetPathToGUID(path);
            parent = path.Substring(0, path.LastIndexOf('/'));
            string token = Guid.NewGuid().ToString("N");
            directory = "MagsPrevious_" + token;
            StagingName = "MagsPending_" + token;
            RecoveryPath = parent + "/" + directory + path.Substring(parent.Length);
            StagingPath = parent + "/" + StagingName + ".playable";
            if (!At(path, oldGuid) || !Vacant(StagingPath) || !Vacant(RecoveryPath))
                throw new CliException("An isolated Timeline workspace is unavailable. Build under a different name.");
            GroupName = "Rebuild cutscene " + token.Substring(0, 8);
            Undo.IncrementCurrentGroup();
            group = Undo.GetCurrentGroup();
            Undo.SetCurrentGroupName(GroupName);
        }

        static bool At(string where, string guid) => !string.IsNullOrEmpty(guid) &&
            AssetDatabase.AssetPathToGUID(where) == guid && AssetDatabase.GUIDToAssetPath(guid) == where;

        static bool Vacant(string where) => !CutsceneProvenance.Check(where, string.Empty);

        static void Move(string from, string to, string guid)
        {
            if (!At(from, guid) || !Vacant(to) || !string.IsNullOrEmpty(AssetDatabase.MoveAsset(from, to)) ||
                !At(to, guid))
                throw new CliException("The Timeline path exchange could not be verified. Inspect the open scene before retrying.");
        }

        bool OwnsGroup() => Undo.GetCurrentGroup() == group && Undo.GetCurrentGroupName() == GroupName;

        internal void Publish(GameObject candidate, TimelineAsset asset)
        {
            next = candidate;
            newGuid = AssetDatabase.AssetPathToGUID(StagingPath);
            if (!OwnsGroup() || !next || next.scene != scene || next.name != StagingName ||
                !asset || asset == prior || newGuid == oldGuid || !At(StagingPath, newGuid) || AssetDatabase.GetAssetPath(asset) != StagingPath ||
                !next.TryGetComponent<PlayableDirector>(out var director) || director.playableAsset != asset ||
                !At(path, oldGuid) || !Vacant(RecoveryPath))
                throw new CliException("The staged Timeline or Undo group changed. Review the scene before rebuilding.");
            string folderGuid = AssetDatabase.CreateFolder(parent, directory);
            if (!At(parent + "/" + directory, folderGuid))
                throw new CliException("Cannot reserve a private Timeline recovery folder.");
            // Re-run all checks after creation/import callbacks, while the
            // original asset, its GUID and the original rig are still intact.
            if (CutsceneBuilder.OwnedRoot(scene, name, path) != original ||
                original.GetComponent<PlayableDirector>().playableAsset != prior)
                throw new CliException("The original cutscene changed while staging its replacement.");
            CutsceneProvenance.RequireReusableReactions(original);
            CutsceneProvenance.RequirePrivateRig(original, path);
            CutsceneProvenance.RequirePrivatePlayable(path, scene.path);
            exchanging = true;
            Move(path, RecoveryPath, oldGuid);
            Move(StagingPath, path, newGuid);
            if (AssetDatabase.GetAssetPath(asset) != path || director.playableAsset != asset)
                throw new CliException("The staged director no longer matches the new Timeline.");
            next.name = name;
        }

        internal void Retire(bool recorded)
        {
            if (!recorded || !OwnsGroup() || !next || !original || original.scene != scene ||
                !At(RecoveryPath, oldGuid) || !At(path, newGuid) ||
                !next.TryGetComponent<PlayableDirector>(out var staged) ||
                staged.playableAsset != CutsceneProvenance.Check(path, name) ||
                !original.TryGetComponent<PlayableDirector>(out var director) || director.playableAsset != prior ||
                scene.GetRootGameObjects().Count(go => go.name == name) != 2)
                throw new CliException("The replacement or previous Timeline could not be verified. Inspect the old rig.");
            CutsceneProvenance.RequireRig(path, next);
            CutsceneProvenance.RequireRig(RecoveryPath, original);
            CutsceneProvenance.RequireReusableReactions(original);
            CutsceneProvenance.RequirePrivateRig(original, RecoveryPath);
            Undo.DestroyObjectImmediate(original);
            Undo.FlushUndoRecordObjects();
            if (!OwnsGroup()) throw new CliException("The Timeline Undo group changed. Inspect the open scene.");
        }

        internal void Commit()
        {
            committed = true;
        }

        public void Dispose()
        {
            try
            {
                if (committed) return;
                // Never move unknown content, overwrite a destination, delete a
                // draft, or rewind another action. Retain both GUIDs for repair.
                bool reverted = false;
                try
                {
                    if (OwnsGroup())
                    {
                        Undo.FlushUndoRecordObjects();
                        if (OwnsGroup())
                        {
                            Undo.RevertAllDownToGroup(group);
                            reverted = true;
                        }
                    }
                }
                finally
                {
                    // A foreign Undo operation must not block safe path repair.
                    if (exchanging && At(path, newGuid)) Move(path, StagingPath, newGuid);
                    if (exchanging && At(RecoveryPath, oldGuid)) Move(RecoveryPath, path, oldGuid);
                }
                if (!reverted || !At(path, oldGuid) || !scene.IsValid() || !scene.isLoaded ||
                    CutsceneBuilder.OwnedRoot(scene, name, path)?.GetComponent<PlayableDirector>().playableAsset != prior)
                    throw new CliException("Recovery requires an inspection.");
            }
            catch (Exception)
            {
                throw new CliException("Timeline replacement interrupted. Inspect the open scene and both Timeline versions " +
                    "before retrying. Previous GUID " + oldGuid + ", recovery location " + RecoveryPath + ".");
            }
            finally
            {
                if (Undo.GetCurrentGroup() == group) Undo.IncrementCurrentGroup();
            }
        }
    }
}
#endif
