using System;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    // SceneVisibilityManager owns editor-local eye and picking flags. Never
    // toggle activeSelf, serialize a lock, change camera masks or edit a prefab.
    internal static class EditorHierarchyView
    {
        const string Stale = "Hierarchy or Unity Scene flags changed. Refresh the selection.";
        const string Unconfirmed = "Scene flag not confirmed. Check the eye and picking state in Unity.";
        const HideFlags Protected = HideFlags.NotEditable | HideFlags.HideInHierarchy |
            HideFlags.HideInInspector | HideFlags.DontSaveInEditor;
        static long generation = 1;

        static EditorHierarchyView()
        {
            SceneVisibilityManager.visibilityChanged += Changed;
            SceneVisibilityManager.pickingChanged += Changed;
        }

        static void Changed() => ++generation;

        static JObject Blocked(string reason) => new JObject { ["version"]=1, ["reason"]=reason };

        // Evaluate the selected object only, never scan the entire open scene on a status poll.
        internal static JObject Read(GameObject go, string sceneSet)
        {
            try
            {
                if (!go || !go.scene.IsValid() || !go.scene.isLoaded || EditorUtility.IsPersistent(go) ||
                    go.scene != SceneManager.GetActiveScene() || Selection.count != 1 || Selection.activeGameObject != go)
                    return Blocked("Select one object in the active scene.");
                if (string.IsNullOrEmpty(go.scene.path) || !EditorObjects.Id(go).StartsWith("GlobalObjectId_V1-2-", StringComparison.Ordinal))
                    return Blocked("Save the scene in Unity to use its eye and picking controls.");
                if (string.IsNullOrEmpty(sceneSet)) return Blocked("Return to the main stage in Edit Mode.");
                return Describe(go);
            }
            catch (Exception) { return Blocked("Check visibility in Unity."); }
        }

        static JObject Describe(GameObject go)
        {
            var view = SceneVisibilityManager.instance;
            if (!go || view == null || !go.scene.isLoaded || EditorUtility.IsPersistent(go) ||
                EditorSceneManager.IsPreviewScene(go.scene) || PrefabStageUtility.GetCurrentPrefabStage() != null ||
                !StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()) ||
                EditorApplication.isPlayingOrWillChangePlaymode || EditorApplication.isCompiling ||
                EditorApplication.isUpdating || BuildPipeline.isBuildingPlayer || view.IsCurrentStageIsolated())
                return Blocked("Exit isolation or Prefab Mode in Unity.");
            int depth=0;
            for (var t=go.transform; t; t=t.parent)
            {
                if (++depth>65 || ((t.hideFlags | t.gameObject.hideFlags) & Protected) != 0)
                    return Blocked("Unity protects this object or a parent.");
                if (t.gameObject == go) continue;
                if (view.IsHidden(t.gameObject, false)) return Blocked("Show the hidden parent in Unity first.");
                if (view.IsPickingDisabled(t.gameObject, false)) return Blocked("Enable picking on the parent first.");
            }
            return new JObject {
                ["version"]=1, ["id"]=EditorObjects.Id(go), ["objectKey"]=EditorInspector.Key(go.transform),
                ["parent"]=go.transform.parent ? EditorInspector.Key(go.transform.parent) : "",
                ["generation"]=generation, ["hidden"]=view.IsHidden(go, false),
                ["pickingDisabled"]=view.IsPickingDisabled(go, false), ["reason"]=""
            };
        }

        internal static void Apply(GameObject go, JObject args, JObject state)
        {
            long now = DateTimeOffset.UtcNow.ToUnixTimeMilliseconds();
            if ((string)state["hierarchyView"]?["reason"]!="" || args["issuedMs"]?.Type != JTokenType.Integer || (long)args["issuedMs"] < now-2500 ||
                (long)args["issuedMs"] > now+250 || (string)args["expectedEpoch"] != Bridge.Epoch ||
                args["treeRevision"]?.Type != JTokenType.Integer || !JToken.DeepEquals(args["treeRevision"],state["treeRevision"]) ||
                string.IsNullOrEmpty((string)state["sceneSet"]) || (string)args["sceneSet"] != (string)state["sceneSet"] ||
                (string)args["scene"] != go.scene.path || (string)args["id"] != EditorObjects.Id(go) ||
                !JToken.DeepEquals(args["expected"],Read(go,(string)state["sceneSet"])))
                throw new CliException(Stale);
            ApplyCurrent(go, args);
        }

        static void ApplyCurrent(GameObject go, JObject args)
        {
            var before = Describe(go);
            string field = (string)args["field"];
            if (Selection.count!=1 || Selection.activeGameObject!=go || (string)before["reason"]!="" ||
                !JToken.DeepEquals(before,args["expected"]) || (field!="hidden" && field!="pickingDisabled") ||
                args["value"]?.Type!=JTokenType.Boolean || (bool)args["value"]==(bool)before[field])
                throw new CliException(Stale);
            var scene = go.scene;
            bool dirty = scene.isDirty, active = go.activeSelf, wanted = (bool)args["value"];
            var view = SceneVisibilityManager.instance;
            // Each native operation already records its own Undo. Do not collapse
            // it into a pending user edit or attempt a speculative rollback.
            Undo.IncrementCurrentGroup();
            try
            {
                if (field=="hidden")
                {
                    if (wanted) view.Hide(go, false);
                    else view.Show(go, false);
                }
                else
                {
                    if (wanted) view.DisablePicking(go, false);
                    else view.EnablePicking(go, false);
                }
                Changed();
                Undo.FlushUndoRecordObjects();
            }
            finally { Undo.IncrementCurrentGroup(); }
            if (!go || go.scene!=scene || scene.isDirty!=dirty || go.activeSelf!=active ||
                Selection.count!=1 || Selection.activeGameObject!=go)
                throw new CliException(Unconfirmed);
            var after = Describe(go);
            string other = field=="hidden" ? "pickingDisabled" : "hidden";
            if ((string)after["reason"]!="" || (bool?)after[field]!=wanted ||
                !JToken.DeepEquals(after[other],before[other]) ||
                !JToken.DeepEquals(after["objectKey"],before["objectKey"]) ||
                !JToken.DeepEquals(after["parent"],before["parent"]))
                throw new CliException(Unconfirmed);
        }

        // Hierarchy selection stays available to let the user reverse a flag.
        // A Scene ray must never resolve a visible child back to a protected root.
        internal static bool Pickable(GameObject go)
        {
            var view = SceneVisibilityManager.instance;
            return go && view != null && !view.IsHidden(go, false) && !view.IsPickingDisabled(go, false);
        }

        internal static GameObject PickTarget(GameObject hit)
        {
            if (!Pickable(hit)) return null;
            var root=PrefabUtility.GetOutermostPrefabInstanceRoot(hit);
            if (!root) return hit;
            return Pickable(root) ? root : null;
        }
    }
}
