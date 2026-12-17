using System;
using System.Collections.Generic;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;
using Object=UnityEngine.Object;

namespace Studio.AgentBridge
{
    // Only the enabled property of same-scene built-in Lights. A review is
    // scoped to the exact component instances and consumed before any write.
    internal static class EditorSelectionLights
    {
        const HideFlags Protected=HideFlags.NotEditable|HideFlags.HideInInspector|
            HideFlags.HideInHierarchy|HideFlags.DontSaveInEditor;
        const string Stale="The reviewed lights changed or expired. Refresh the selection before editing.";
        sealed class Offer
        {
            internal string token;
            internal double expires;
            internal Light[] lights;
            internal string[] signatures;
            internal bool value,armed;
            internal JObject group;
            internal long revision,tree;
            internal string epoch;
        }
        static Offer pending;
        static EditorSelectionLights()
        {
            Selection.selectionChanged+=()=>pending=null;
            EditorApplication.update+=Observe;
            Undo.undoRedoPerformed+=()=>pending=null;
            EditorApplication.hierarchyChanged+=()=>pending=null;
        }

        // Unity can defer selectionChanged until the Inspector refresh. An
        // offer must survive that boundary before it can be confirmed. Also
        // invalidate synchronously on every selection observed by the bridge.
        internal static void Observe()
        {
            var offer=pending;
            if (offer==null) return;
            if (EditorApplication.timeSinceStartup>=offer.expires || Selection.count!=offer.lights.Length ||
                offer.lights.Any(l=>!l) || Selection.activeObject!=offer.lights[0].gameObject ||
                !new HashSet<Object>(offer.lights.Select(l=>l.gameObject)).SetEquals(Selection.objects))
                pending=null;
        }

        static bool Ready(string token) => pending!=null && pending.token==token && pending.armed;

        static string Issue(GameObject go,Light light)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode || EditorApplication.isCompiling ||
                EditorApplication.isUpdating || PrefabStageUtility.GetCurrentPrefabStage()!=null ||
                !go || go.scene!=SceneManager.GetActiveScene() || !go.scene.isLoaded ||
                EditorSceneManager.IsPreviewScene(go.scene) || EditorUtility.IsPersistent(go))
                return "Select Lights in one active scene in Edit Mode.";
            if (!light || light.gameObject!=go || (light.hideFlags&Protected)!=0 || EditorUtility.IsPersistent(light) ||
                PrefabUtility.IsPartOfImmutablePrefab(light) || PrefabUtility.IsPartOfImmutablePrefab(go) ||
                PrefabUtility.GetPrefabInstanceStatus(go)==PrefabInstanceStatus.MissingAsset)
                return "Open protected or unresolved Lights in Unity.";
            var visibility=SceneVisibilityManager.instance;
            int depth=0;
            for (var t=go.transform;t;t=t.parent)
            {
                if (++depth>65 || ((t.hideFlags|t.gameObject.hideFlags)&Protected)!=0 || visibility==null ||
                    visibility.IsHidden(t.gameObject) || visibility.IsPickingDisabled(t.gameObject))
                    return "Show and unlock all selected Lights and their parents in Unity.";
            }
            var parts=go.GetComponents<Component>();
            if (parts.Length>64 || parts.Any(c=>!c) || parts.Count(c=>c is Light)!=1)
                return "Select objects with one Light each and no missing scripts.";
            if (EditorUtility.GetObjectEnabled(light)!=(light.enabled ? 1 : 0))
                return "Open this Light in Unity.";
            return "";
        }

        internal static void Describe(GameObject go,JObject item)
        {
            if (!go.TryGetComponent<Light>(out var light)) return;
            item["lightEnabled"]=light.enabled;
            try
            {
                string issue=Issue(go,light);
                if (issue!="") item["lightIssue"]=issue;
                else
                {
                    item["lightKey"]=EditorInspector.Key(light);
                    item["lightStamp"]=InspectorCatalog.Stamp(go);
                }
            }
            catch (Exception) { item["lightIssue"]="Check this Light in Unity."; }
        }

        static string Signature(Light light)
        {
            var path=new JArray();
            for (var t=light.transform;t;t=t.parent)
                path.Add(new JArray(EditorInspector.Key(t),t.name,t.GetSiblingIndex()));
            var source=PrefabUtility.GetCorrespondingObjectFromSource(light);
            path.Add(source ? EditorInspector.Key(source) : "");
            if (source)
            {
                path.Add(source.enabled);
                path.Add(AssetDatabase.GetAssetDependencyHash(AssetDatabase.GetAssetPath(source)).ToString());
            }
            path.Add(EditorInspector.Signature(light.gameObject,EditorInspector.Key(light)));
            return path.ToString(Newtonsoft.Json.Formatting.None);
        }

        static Offer Capture(JObject args,JObject state,Dictionary<string,GameObject> map,long snapshotRevision)
        {
            if (args["expectedEpoch"]?.Type!=JTokenType.String || (string)args["expectedEpoch"]!=Bridge.Epoch ||
                args["revision"]?.Type!=JTokenType.Integer || (long)args["revision"]!=(long)state["revision"] ||
                args["treeRevision"]?.Type!=JTokenType.Integer || (long)args["treeRevision"]!=snapshotRevision ||
                snapshotRevision!=(long)state["treeRevision"] || args["value"]?.Type!=JTokenType.Boolean ||
                !(state["selectionGroup"] is JObject group) || !(group["members"] is JArray members) ||
                !(args["expected"] is JArray expected) || expected.Count!=members.Count ||
                members.Count<2 || members.Count>16 || members.Count!=Selection.count)
                throw new CliException(Stale);
            bool value=(bool)args["value"];
            var lights=new List<Light>();
            for (int i=0;i<members.Count;i++)
            {
                var row=members[i];
                if (!(expected[i] is JObject shown) || shown["id"]?.Type!=JTokenType.String ||
                    shown["key"]?.Type!=JTokenType.String || shown["enabled"]?.Type!=JTokenType.Boolean ||
                    row["lightKey"]?.Type!=JTokenType.String || row["lightEnabled"]?.Type!=JTokenType.Boolean ||
                    (string)shown["id"]!=(string)row["id"] || (string)shown["key"]!=(string)row["lightKey"] ||
                    (bool)shown["enabled"]!=(bool)row["lightEnabled"] ||
                    !map.TryGetValue((string)shown["id"],out var go) || !go || EditorObjects.Id(go)!=(string)shown["id"] ||
                    !go.TryGetComponent<Light>(out var light) || Issue(go,light)!="" ||
                    EditorInspector.Key(light)!=(string)shown["key"] || light.enabled!=(bool)shown["enabled"])
                    throw new CliException(Stale);
                EditorObjects.Inspectable(go);
                using (var record=new SerializedObject(light))
                using (var field=record.FindProperty("m_Enabled"))
                    if (field==null || !field.editable || field.propertyType!=SerializedPropertyType.Boolean ||
                        field.boolValue!=light.enabled) throw new CliException("Open this Light in Unity.");
                lights.Add(light);
            }
            if (lights.Distinct().Count()!=lights.Count || lights.All(l=>l.enabled==value) ||
                !new HashSet<Object>(lights.Select(l=>l.gameObject)).SetEquals(Selection.objects))
                throw new CliException(Stale);
            return new Offer {lights=lights.ToArray(),value=value,signatures=lights.Select(Signature).ToArray(),
                group=(JObject)group.DeepClone(),tree=snapshotRevision,revision=(long)state["revision"],epoch=Bridge.Epoch};
        }

        internal static JObject Run(JObject args,Func<JObject> state,Dictionary<string,GameObject> map,long snapshotRevision)
        {
            string stage=CliArgs.RequireStr(args,"stage");
            if (stage=="review")
            {
                pending=null;
                var next=Capture(args,state(),map,snapshotRevision);
                next.token=Guid.NewGuid().ToString("N");
                next.expires=EditorApplication.timeSinceStartup+60;
                pending=next;
                EditorApplication.delayCall+=()=>
                {
                    if (pending!=next) return;
                    Observe();
                    if (pending==next) next.armed=true;
                };
                return new JObject {["token"]=next.token, ["value"]=next.value,
                    ["changed"]=next.lights.Count(l=>l.enabled!=next.value)};
            }
            var shown=pending;
            if (shown==null || args["token"]?.Type!=JTokenType.String || (string)args["token"]!=shown.token)
                throw new CliException(Stale);
            bool ready=Ready(shown.token);
            pending=null;
            if (stage=="cancel") return new JObject {["cancelled"]=true};
            if (stage!="apply" || !ready) throw new CliException(Stale);
            void Verify()
            {
                var now=Capture(args,state(),map,snapshotRevision);
                if (shown.epoch!=now.epoch || shown.tree!=now.tree || shown.revision!=now.revision ||
                    shown.value!=now.value || !shown.lights.SequenceEqual(now.lights) ||
                    !shown.signatures.SequenceEqual(now.signatures) || !JToken.DeepEquals(shown.group,now.group) ||
                    EditorApplication.timeSinceStartup>=shown.expires)
                    throw new CliException(Stale);
            }
            Verify();
            var changed=shown.lights.Where(l=>l.enabled!=shown.value).Cast<Object>().ToArray();
            var scene=shown.lights[0].gameObject.scene;
            void Readback()
            {
                if (Selection.count!=shown.lights.Length || shown.lights.Any(l=>!l || l.gameObject.scene!=scene ||
                        l.enabled!=shown.value || EditorUtility.GetObjectEnabled(l)!=(shown.value ? 1 : 0)) ||
                    !new HashSet<Object>(shown.lights.Select(l=>l.gameObject)).SetEquals(Selection.objects))
                    throw new CliException("Unity did not confirm the selected Light states.");
            }
            EditorInspectorEdit.GroupChange(shown.lights[0].gameObject,"MAGS Toggle Selected Lights",()=>
            {
                // IncrementCurrentGroup can flush unrelated changes and
                // invoke callbacks. Check again before touching any target.
                Verify();
                using (var record=new SerializedObject(changed))
                using (var field=record.FindProperty("m_Enabled"))
                {
                    if (field==null || !record.isEditingMultipleObjects && changed.Length>1 || !field.editable ||
                        field.propertyType!=SerializedPropertyType.Boolean || field.hasMultipleDifferentValues ||
                        field.boolValue==shown.value) throw new CliException(Stale);
                    field.boolValue=shown.value;
                    if (!record.ApplyModifiedProperties()) throw new CliException("Unity rejected this Light change.");
                }
                Readback();
            },Readback);
            return new JObject {["applied"]=true, ["value"]=shown.value, ["changed"]=changed.Length};
        }
    }
}
