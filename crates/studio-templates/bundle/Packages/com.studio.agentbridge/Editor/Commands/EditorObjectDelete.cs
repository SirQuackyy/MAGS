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
    // A short-lived read-only offer for one attached Editor selection. Never
    // resolve a deletion by name, file, hierarchy position or a recreated ID.
    internal static class EditorObjectDelete
    {
        sealed class Offer
        {
            internal GameObject target;
            internal Scene scene;
            internal string token, epoch, id, name, parent;
            internal long revision, tree;
            internal string owner;
            internal string[] fields, hierarchy;
            internal double expires;
        }

        static Offer pending;
        static bool applying;
        const HideFlags Protected=HideFlags.NotEditable|HideFlags.HideInHierarchy|
            HideFlags.HideInInspector|HideFlags.DontSaveInEditor;

        // A same-name sibling can move into the reviewed row before Unity
        // posts hierarchyChanged. Pin the displayed ancestry and ordinal too.
        static string[] Hierarchy(Transform leaf)
        {
            // Hierarchy-eye state and picking locks live outside serialized
            // HideFlags. Resolve them for every ancestor on every Capture,
            // including the final verification after Undo callbacks.
            var visibility=SceneVisibilityManager.instance;
            if (visibility==null) throw new CliException("Unity visibility is unavailable. Review again.");
            var path=new List<string>();
            for (var t=leaf;t;t=t.parent)
            {
                var node=t.gameObject;
                if (visibility.IsHidden(node) || visibility.IsPickingDisabled(node))
                    throw new CliException("Show and unlock this object and its parents in Unity before reviewing Delete.");
                if (path.Count>=65*3 || ((node.hideFlags|t.hideFlags)&Protected)!=0 ||
                    PrefabUtility.IsPartOfPrefabInstance(node) || PrefabUtility.IsPartOfImmutablePrefab(node))
                    throw new CliException("Open protected or prefab hierarchies in Unity.");
                path.Add(EditorObjects.Id(node));
                path.Add(node.name);
                path.Add(t.GetSiblingIndex().ToString(System.Globalization.CultureInfo.InvariantCulture));
            }
            return path.ToArray();
        }

        static Offer Capture(GameObject go,long revision,long tree)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode || EditorApplication.isCompiling ||
                EditorApplication.isUpdating || PrefabStageUtility.GetCurrentPrefabStage()!=null ||
                !go || Selection.objects.Length!=1 || Selection.activeGameObject!=go ||
                go.scene!=SceneManager.GetActiveScene() || !go.scene.isLoaded ||
                EditorSceneManager.IsPreviewScene(go.scene) || EditorUtility.IsPersistent(go) ||
                go.transform.childCount!=0)
                throw new CliException("Select one editable non-prefab leaf in the active scene in Edit Mode.");
            var parts=go.GetComponents<Component>();
            if (parts.Length>64 || parts.Any(c=>!c || (c.hideFlags&Protected)!=0 || EditorUtility.IsPersistent(c)))
                throw new CliException("Open this object in Unity to review its protected or missing components.");
            var parent=go.transform.parent;
            return new Offer {
                target=go, scene=go.scene, epoch=Bridge.Epoch, id=EditorObjects.Id(go), name=go.name,
                parent=parent ? EditorObjects.Id(parent.gameObject) : "", revision=revision, tree=tree,
                hierarchy=Hierarchy(go.transform), owner=EditorInspector.ObjectSignature(go),
                fields=parts.Select(c=>EditorInspector.Signature(go,EditorInspector.Key(c))).ToArray()
            };
        }

        internal static JObject Review(GameObject go,long revision,long tree)
        {
            if (applying) throw new CliException("A deletion is in progress.");
            pending=null;
            var next=Capture(go,revision,tree);
            next.token=Guid.NewGuid().ToString("N");
            next.expires=EditorApplication.timeSinceStartup+60;
            pending=next;
            return new JObject {
                ["token"]=next.token, ["id"]=next.id, ["componentCount"]=next.fields.Length,
                ["parent"]=next.parent, ["parentName"]=go.transform.parent ? go.transform.parent.name : ""
            };
        }

        internal static void Confirm(GameObject go,long revision,long tree,string token)
        {
            var shown=pending;
            if (applying || shown==null || shown.token!=token)
                throw new CliException("Delete review is no longer available. Review again.");
            // Consume before invoking anything that can call back into the Editor.
            pending=null;
            void Verify()
            {
                var now=Capture(go,revision,tree);
                if (EditorApplication.timeSinceStartup>=shown.expires || !shown.target || shown.target!=go ||
                    shown.scene!=now.scene || shown.epoch!=now.epoch || shown.id!=now.id ||
                    shown.name!=now.name || shown.parent!=now.parent || shown.revision!=now.revision ||
                    shown.tree!=now.tree || shown.owner!=now.owner || !shown.hierarchy.SequenceEqual(now.hierarchy) ||
                    !shown.fields.SequenceEqual(now.fields))
                    throw new CliException("The reviewed object changed or expired. Nothing was deleted.");
            }
            Verify();

            applying=true;
            int? group=null;
            try
            {
                Undo.IncrementCurrentGroup();
                group=Undo.GetCurrentGroup();
                Undo.SetCurrentGroupName("MAGS Delete GameObject");
                // IncrementCurrentGroup can flush unrelated records and invoke callbacks.
                Verify();
                if (Undo.GetCurrentGroup()!=group.Value) throw new CliException("Undo history changed. Review again.");
                Undo.DestroyObjectImmediate(go);
                if (Undo.GetCurrentGroup()!=group.Value || go)
                    throw new CliException("Deletion unconfirmed. Inspect Unity before acting again.");
                Undo.FlushUndoRecordObjects();
                if (Undo.GetCurrentGroup()!=group.Value || !shown.scene.isLoaded)
                    throw new CliException("Undo history changed. Inspect Unity before acting again.");
                if (!shown.scene.isDirty) EditorSceneManager.MarkSceneDirty(shown.scene);
            }
            finally
            {
                try
                {
                    if (group.HasValue && Undo.GetCurrentGroup()==group.Value) Undo.IncrementCurrentGroup();
                }
                finally { applying=false; }
            }
        }
    }
}
