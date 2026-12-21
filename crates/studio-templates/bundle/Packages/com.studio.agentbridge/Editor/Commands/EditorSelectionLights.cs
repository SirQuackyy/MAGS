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
            internal bool value;
            internal int quietUpdates;
            internal void Tick()
            {
                // A replacement can be registered while Unity is still
                // visiting the previous callback list. Never credit it with
                // an earlier offer's update.
                if (pending!=this) return;
                Observe();
                if (pending==this && quietUpdates<2) quietUpdates++;
            }
            internal JObject group;
            internal long revision,tree;
            internal string epoch;
        }
        static Offer pending;
        // Keep only a non-sensitive explanation after invalidation. No expired
        // ticket, object reference, or user-provided value is retained.
        static string closed;
        const string SelectionChanged="The Light selection changed. Review the Lights again.";
        const string Expired="This Light review expired. Review the Lights again.";
        static void Invalidate(string reason)
        {
            if (pending==null) return;
            EditorApplication.update-=pending.Tick;
            pending=null;
            closed=reason;
        }
        static EditorSelectionLights()
        {
            Selection.selectionChanged+=()=>Invalidate(SelectionChanged);
            Undo.undoRedoPerformed+=()=>Invalidate("Undo or Redo changed the scene. Review the Lights again.");
            EditorApplication.hierarchyChanged+=()=>Invalidate("The hierarchy changed. Review the Lights again.");
        }

        // The background Editor may process commands without ever refreshing
        // its Inspector. Require two distinct Editor updates with this exact
        // selection. Status reads also invalidate, but cannot advance a review.
        internal static void Observe()
        {
            var offer=pending;
            if (offer==null) return;
            if (EditorApplication.timeSinceStartup>=offer.expires) Invalidate(Expired);
            else if (Selection.count!=offer.lights.Length ||
                offer.lights.Any(l=>!l) || Selection.activeObject!=offer.lights[0].gameObject ||
                !new HashSet<Object>(offer.lights.Select(l=>l.gameObject)).SetEquals(Selection.objects))
                Invalidate(SelectionChanged);
        }

        static bool Ready(string token) => pending!=null && pending.token==token && pending.quietUpdates==2;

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
                    // Stored values only. Directional Lights have no range.
                    // Keep this in the existing group snapshot so it shares
                    // the selection revision and the reviewed component key.
                    var color=light.color;
                    var kind=light.type;
                    item["lightInfo"]=new JObject {
                        ["version"]=1, ["key"]=item["lightKey"], ["type"]=kind.ToString(),
                        ["range"]=kind==LightType.Directional ? JValue.CreateNull() : new JValue(light.range),
                        ["rgba"]=new JArray(color.r,color.g,color.b,color.a)
                    };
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
                throw new CliException("The Light selection or scene revision changed. Review the Lights again.");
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
                    throw new CliException("The reviewed Light components changed. Review the Lights again.");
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
                Invalidate(null);
                closed=null;
                var next=Capture(args,state(),map,snapshotRevision);
                next.token=Guid.NewGuid().ToString("N");
                next.expires=EditorApplication.timeSinceStartup+60;
                pending=next;
                EditorApplication.update+=next.Tick;
                return new JObject {["token"]=next.token, ["value"]=next.value,
                    ["changed"]=next.lights.Count(l=>l.enabled!=next.value)};
            }
            var shown=pending;
            if (shown==null) throw new CliException(closed ?? "This Light review is no longer active.");
            if (args["token"]?.Type!=JTokenType.String || (string)args["token"]!=shown.token)
                throw new CliException("The Light review token changed. Review the Lights again.");
            bool ready=Ready(shown.token);
            Invalidate(null);
            if (stage=="cancel") return new JObject {["cancelled"]=true};
            if (stage!="apply") throw new CliException(Stale);
            if (!ready) throw new CliException("Unity has not confirmed a stable Light selection yet. Review the Lights again.");
            void Verify()
            {
                var now=Capture(args,state(),map,snapshotRevision);
                if (EditorApplication.timeSinceStartup>=shown.expires) throw new CliException(Expired);
                if (shown.epoch!=now.epoch || shown.tree!=now.tree || shown.revision!=now.revision ||
                    shown.value!=now.value || !shown.lights.SequenceEqual(now.lights))
                    throw new CliException(Stale);
                if (!shown.signatures.SequenceEqual(now.signatures) || !JToken.DeepEquals(shown.group,now.group))
                    throw new CliException("The reviewed Light properties changed. Review the Lights again.");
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
            },Readback,Verify);
            return new JObject {["applied"]=true, ["value"]=shown.value, ["changed"]=changed.Length};
        }
    }
}
