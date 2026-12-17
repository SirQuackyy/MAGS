using System;
using System.Collections.Generic;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using Object=UnityEngine.Object;

namespace Studio.AgentBridge
{
    // Called synchronously from EditorObjects. A group never supplies a
    // single-object edit target, even to an older consumer of this package.
    internal static class EditorSelectionGroup
    {
        const int Limit=16;

        static bool Available(GameObject go)
        {
            if (!go || EditorUtility.IsPersistent(go) || !go.scene.isLoaded ||
                EditorSceneManager.IsPreviewScene(go.scene)) return false;
            for (var t=go.transform; t; t=t.parent)
                if ((t.gameObject.hideFlags & HideFlags.HideInHierarchy)!=0) return false;
            return true;
        }

        internal static JObject Snapshot()
        {
            EditorSelectionLights.Observe();
            int count=Selection.count;
            if (count<=1) return null;
            JObject Unsupported(string reason) => new JObject {
                ["count"]=count, ["reason"]=reason, ["members"]=new JArray()
            };
            if (count>Limit) return Unsupported("Compare up to 16 objects. Narrow your selection in Unity.");
            if (PrefabStageUtility.GetCurrentPrefabStage()!=null)
                return Unsupported("Inspect this prefab selection in Unity.");
            var primary=Selection.activeObject as GameObject;
            var objects=Selection.objects;
            if (!Available(primary) || objects.Length!=count || !objects.Contains(primary) ||
                objects.Any(o=>!Available(o as GameObject)))
                return Unsupported("Select only visible objects in the main scene hierarchy.");
            // Unity defines the active member, but not a stable order for the rest.
            var members=objects.Cast<GameObject>().Select(go=>{
                var item=EditorObjects.SelectionState(go);
                item["activeSelf"]=go.activeSelf;
                EditorSelectionLights.Describe(go,item);
                return item;
            }).ToArray();
            string id=EditorObjects.Id(primary);
            if (members.Select(item=>(string)item["id"]).Distinct().Count()!=count)
                return Unsupported("Ambiguous selection. Refresh the hierarchy.");
            return new JObject {
                ["count"]=count, ["primary"]=id,
                ["members"]=new JArray(members.OrderBy(item=>(string)item["id"]!=id)
                    .ThenBy(item=>(string)item["id"],StringComparer.Ordinal))
            };
        }

        static string[] Ids(JToken value)
        {
            if (!(value is JArray rows) || rows.Count>Limit ||
                rows.Any(id=>id.Type!=JTokenType.String || string.IsNullOrWhiteSpace((string)id)))
                throw new CliException("Select up to 16 distinct scene objects.");
            var ids=rows.Values<string>().ToArray();
            if (ids.Distinct().Count()!=ids.Length)
                throw new CliException("Duplicate selection. Refresh the hierarchy.");
            return ids;
        }

        internal static void Select(JObject args,JObject state,Dictionary<string,GameObject> map,long snapshotRevision)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode || EditorApplication.isCompiling ||
                EditorApplication.isUpdating || PrefabStageUtility.GetCurrentPrefabStage()!=null)
                throw new CliException("Select objects on the main stage in Edit Mode.");
            if (args["expectedEpoch"]?.Type!=JTokenType.String || (string)args["expectedEpoch"]!=Bridge.Epoch ||
                args["treeRevision"]?.Type!=JTokenType.Integer || (long)args["treeRevision"]!=snapshotRevision ||
                (long)state["treeRevision"]!=snapshotRevision || args["revision"]?.Type!=JTokenType.Integer ||
                (long)args["revision"]!=(long)state["revision"])
                throw new CliException("Editor or hierarchy changed. Refresh before selecting.");
            var expected=Ids(args["expected"]);
            var current=state["selectionGroup"] is JObject group
                ? ((JArray)group["members"]).Select(m=>(string)m["id"]).ToArray()
                : state["selection"] is JObject single ? new[]{(string)single["id"]} : Array.Empty<string>();
            if (expected.Length!=Selection.count || !current.SequenceEqual(expected))
                throw new CliException("Selection changed. Refresh before selecting.");
            var ids=Ids(args["ids"]);
            if (ids.Length==0 && current.Length!=1)
                throw new CliException("Only the last selected member can be toggled off.");
            GameObject Resolve(string id)
            {
                if (!map.TryGetValue(id,out var go) || !Available(go) || EditorObjects.Id(go)!=id)
                    throw new CliException("Object changed. Refresh the hierarchy.");
                return go;
            }
            // Check both sides before touching Selection. Selecting a Light
            // without URP data can cause the Unity Inspector to *edit* it.
            if (!new HashSet<Object>(current.Select(Resolve)).SetEquals(Selection.objects))
                throw new CliException("Objects changed. Refresh before selecting.");
            Object[] requested=ids.Select(id=>(Object)EditorObjects.Inspectable(Resolve(id))).ToArray();
            Selection.objects=requested;
            if (Selection.count!=requested.Length || !new HashSet<Object>(requested).SetEquals(Selection.objects) ||
                (requested.Length!=0 && !requested.Contains(Selection.activeObject)))
                throw new CliException("Selection unconfirmed. Check the current objects in Unity.");
        }
    }
}
