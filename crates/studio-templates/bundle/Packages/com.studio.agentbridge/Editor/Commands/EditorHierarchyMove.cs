#if UNITY_2022_3_OR_NEWER
using System;
using System.Collections.Generic;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    internal static class EditorHierarchyMove
    {
        const string Stale = "Hierarchy changed. Check the selected object and destination.";
        const string UndoName = "MAGS Move Hierarchy Object";

        static bool Editable(GameObject go, Scene scene)
        {
            if (!go || go.scene != scene || !Saved(EditorObjects.Id(go)) ||
                EditorInspectorEdit.HierarchyIssue(go) != "") return false;
            for (var t = go.transform; t; t = t.parent)
                if (PrefabUtility.IsPartOfPrefabInstance(t.gameObject)) return false;
            return true;
        }

        static bool Saved(string id) => id.StartsWith("GlobalObjectId_V1-2-", StringComparison.Ordinal);

        internal static JObject Apply(GameObject source, JObject args, JObject state,
            IReadOnlyDictionary<string, GameObject> objects)
        {
            long now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
            var scene = source.scene;
            var expected = args["expected"];
            if (Selection.count != 1 || Selection.activeGameObject != source ||
                args["issuedMs"]?.Type != JTokenType.Integer || (long)args["issuedMs"] < now - 2500 ||
                (long)args["issuedMs"] > now + 250 || (string)args["expectedEpoch"] != Bridge.Epoch ||
                !JToken.DeepEquals(args["treeRevision"], state["treeRevision"]) ||
                string.IsNullOrEmpty((string)state["sceneSet"]) || (string)args["sceneSet"] != (string)state["sceneSet"] ||
                (string)args["scene"] != scene.path || scene != SceneManager.GetActiveScene() ||
                (string)args["id"] != EditorObjects.Id(source) || !Editable(source, scene) ||
                (string)expected?["reason"] != "" || !JToken.DeepEquals(expected, state["hierarchyView"]) ||
                !JToken.DeepEquals(expected, EditorHierarchyView.Read(source, (string)state["sceneSet"])))
                throw new CliException(Stale);

            var transform = source.transform;
            var originalParent = transform.parent;
            var parent = originalParent;
            int siblingIndex = transform.GetSiblingIndex();
            string mode = CliArgs.RequireStr(args, "mode");
            if (mode == "root")
            {
                if (!originalParent || args["destination"]?.Type != JTokenType.String ||
                    (string)args["destination"] != "" || transform is RectTransform)
                    throw new CliException("Move UI objects or already-root objects in Unity.");
                parent = null;
            }
            else
            {
                string destinationId = CliArgs.RequireStr(args, "destination");
                if (!objects.TryGetValue(destinationId, out var destination) || !Editable(destination, scene) ||
                    destination == source || EditorObjects.Id(destination) != destinationId)
                    throw new CliException(Stale);
                if (mode == "under")
                {
                    parent = destination.transform;
                    if (parent == originalParent || parent.IsChildOf(transform) ||
                        transform is RectTransform || parent is RectTransform)
                        throw new CliException("Choose a different parent outside the object’s own descendants.");
                }
                else
                {
                    int offset = mode == "up" ? -1 : mode == "down" ? 1 : 0;
                    int next = destination.transform.GetSiblingIndex();
                    if (offset == 0 || destination.transform.parent != originalParent || next != siblingIndex + offset)
                        throw new CliException(Stale);
                    siblingIndex = next;
                }
            }

            // A native operation owns the sole Undo group for this move.
            Undo.IncrementCurrentGroup();
            try
            {
                if (parent != originalParent) Undo.SetTransformParent(transform, parent, UndoName);
                else Undo.SetSiblingIndex(transform, siblingIndex, UndoName);
                Undo.FlushUndoRecordObjects();
            }
            finally { Undo.IncrementCurrentGroup(); }
            if (!source || source.scene != scene || transform.parent != parent ||
                (parent == originalParent && transform.GetSiblingIndex() != siblingIndex))
                throw new CliException("Move unconfirmed. Check the Hierarchy in Unity before moving again.");
            EditorSceneManager.MarkSceneDirty(scene);
            return new JObject {
                ["id"]=EditorObjects.Id(source), ["mode"]=mode, ["destination"]=(string)args["destination"],
                ["parent"]=parent ? EditorObjects.Id(parent.gameObject) : "",
                ["sibling"]=transform.GetSiblingIndex()
            };
        }
    }
}
#endif
