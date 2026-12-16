#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
using System;
using System.Collections.Generic;
using UnityEngine;
using UnityEditor;
using Newtonsoft.Json.Linq;
using Object = UnityEngine.Object;

namespace Studio.AgentBridge
{
    // Main-thread state belonging to one authenticated hidden camera. The
    // projection stamp changes for both object and tool-setting changes, so a
    // delayed frame cannot acquire different hit semantics under the pointer.
    internal sealed class PreviewHandles
    {
        static long next=1L<<48;
        GameObject source;
        long revision;
        Vector3 anchor;
        public long Projection { get; private set; }
        public bool Center { get; private set; }
        public bool Global { get; private set; }
        public string Blocked { get; private set; }
        public string CenterIssue { get; private set; }
        public string RotationIssue { get; private set; }

        public static bool Finite(Vector3 v) => float.IsFinite(v.x) && float.IsFinite(v.y) && float.IsFinite(v.z);

        static string CenterOf(GameObject go,out Vector3 local)
        {
            local=default;
            var parts=go.GetComponentsInChildren<Renderer>();
            if (parts.Length>128) return "complex";
            Bounds bounds=default;
            bool found=false;
            foreach (var r in parts)
            {
                if (!r.enabled || r.forceRenderingOff) continue;
                if (!(r is MeshRenderer) || r.isPartOfStaticBatch ||
                    !r.TryGetComponent<MeshFilter>(out var filter) || !filter.sharedMesh ||
                    r.GetComponentInParent<LODGroup>()) return "dynamic";
                if (!found) bounds=r.bounds;
                else bounds.Encapsulate(r.bounds);
                found=true;
            }
            if (!found) return "bounds";
            local=go.transform.InverseTransformPoint(bounds.center);
            return Finite(local) ? "" : "singular";
        }

        // A rotated TRS below nonuniform scale cannot, in general, reproduce
        // a rigid rotation in world coordinates without introducing shear.
        static bool SupportsWorldRotation(Transform t)
        {
            for (var p=t.parent;p;p=p.parent)
            {
                var s=p.localScale;
                if (s.x<=0 || !Mathf.Approximately(s.x,s.y) || !Mathf.Approximately(s.y,s.z)) return false;
            }
            return true;
        }

        public void Sync(GameObject go,long rev)
        {
            if (source==go && revision==rev && Projection>0) return;
            source=go;
            revision=rev;
            Projection=++next;
            Blocked=CenterIssue=RotationIssue="";
            if (!go || !go.scene.isLoaded) Blocked="selection";
            else if (((go.hideFlags|go.transform.hideFlags)&HideFlags.NotEditable)!=0 ||
                UnityEditor.SceneManagement.PrefabStageUtility.GetCurrentPrefabStage()!=null) Blocked="readonly";
            else
            {
                var determinant=go.transform.localToWorldMatrix.determinant;
                if (!float.IsFinite(determinant) || Mathf.Abs(determinant)<1e-9f) Blocked="singular";
                else
                {
                    CenterIssue=CenterOf(go,out anchor);
                    if (!SupportsWorldRotation(go.transform)) RotationIssue="shear";
                }
            }
            if (Blocked!="" || CenterIssue!="") Center=false;
        }

        public bool Ready(GameObject go,long rev) =>
            go && go==source && revision==rev && Projection!=0 && Blocked=="";

        public JObject Status(string id) => new JObject {
            ["version"]=1,["projection"]=Projection,["revision"]=revision,["target"]=id,
            ["center"]=Center,["global"]=Global,["blocked"]=Blocked,
            ["centerIssue"]=CenterIssue,["rotationIssue"]=RotationIssue
        };

        public bool Configure(long stamp,string mode,bool value,int tool)
        {
            if (stamp!=Projection || Blocked!="" || tool<1 || tool>3) return false;
            if (mode=="center" && (!value || CenterIssue=="")) Center=value;
            else if (mode=="global" && tool!=3 && (!value || tool!=2 || RotationIssue=="")) Global=value;
            else return false;
            Projection=++next;
            return true;
        }

        public Vector3 Point(Transform t) => Center ? t.TransformPoint(anchor) : t.position;

        // Local distance is expressed in parent-space units. Normalize after
        // inverse projection so a scaled parent does not skew the visible axis.
        public static Vector3 LocalDirection(Transform t,Vector3 axis,bool global)
        {
            var world=global ? axis : t.rotation*axis;
            var local=t.parent ? t.parent.InverseTransformVector(world) : world;
            return global ? local : local.normalized;
        }

        public Vector3 Direction(Transform t,Vector3 axis)
        {
            var local=LocalDirection(t,axis,Global);
            return t.parent ? t.parent.TransformVector(local) : local;
        }

        public PreviewHandleEdit Begin(GameObject go,long stamp,int field,int axis)
        {
            if (!go || go!=source || Blocked!="" || stamp!=Projection || field<1 || field>3 ||
                axis<0 || axis>2 || (field==2 && Global && RotationIssue!="")) return null;
            if (Center && (CenterOf(go,out var current)!="" || (current-anchor).sqrMagnitude>1e-8f)) return null;
            return new PreviewHandleEdit(go.transform,field,axis,Center ? anchor : Vector3.zero,Global);
        }
    }

    // A gesture owns one immutable pose and one axis. Every preview sample
    // and the sole Undo-recorded release are computed from that same pose.
    internal sealed class PreviewHandleEdit
    {
        readonly Transform source;
        readonly int field,axis;
        readonly Vector3 position,scale,anchor,direction;
        readonly Quaternion rotation;
        readonly float initial;

        public PreviewHandleEdit(Transform t,int field,int axis,Vector3 anchor,bool global)
        {
            source=t;
            this.field=field;
            this.axis=axis;
            this.anchor=anchor;
            position=t.localPosition;
            rotation=t.localRotation;
            scale=t.localScale;
            initial=(field==1 ? position : field==2 ? t.localEulerAngles : scale)[axis];
            var unit=axis==0 ? Vector3.right : axis==1 ? Vector3.up : Vector3.forward;
            direction=field==1 ? PreviewHandles.LocalDirection(t,unit,global) :
                global ? Quaternion.Inverse(t.rotation)*unit : unit;
        }

        public bool Apply(Transform t,int kind,int index,float value,bool commit)
        {
            if (!source || !t || (t==source)!=commit || kind!=field || axis!=index ||
                !float.IsFinite(value) || Mathf.Abs(value)>100000f) return false;
            var p=position;
            var r=rotation;
            var s=scale;
            if (field==1) p+=direction*(value-initial);
            else
            {
                if (field==2) r=rotation*Quaternion.AngleAxis(value-initial,direction);
                else s[axis]=value;
                // Keep the captured center fixed in parent coordinates.
                p+=rotation*Vector3.Scale(scale,anchor)-r*Vector3.Scale(s,anchor);
            }
            if (!PreviewHandles.Finite(p) || !PreviewHandles.Finite(s)) return false;
            if (commit)
            {
                Undo.IncrementCurrentGroup();
                Undo.RecordObject(t,field==1 ? "MAGS Move" : field==2 ? "MAGS Rotate" : "MAGS Scale");
            }
            if (field==2) t.localRotation=r;
            if (field==3) t.localScale=s;
            t.localPosition=p;
            if (commit)
            {
                if (PrefabUtility.IsPartOfPrefabInstance(t)) PrefabUtility.RecordPrefabInstancePropertyModifications(t);
                Undo.FlushUndoRecordObjects();
                Undo.IncrementCurrentGroup();
            }
            return true;
        }
    }

    // Render-only copies of the selected mesh subtree. Never instantiate a
    // prefab, copy scripts or touch the serialized Transform during a drag.
    internal sealed class EditorTransformPreview : IDisposable
    {
        readonly Dictionary<Transform,Transform> nodes=new Dictionary<Transform,Transform>();
        readonly List<(MeshRenderer source, MeshRenderer copy)> parts=new List<(MeshRenderer,MeshRenderer)>();
        int switched;
        GameObject root;
        Transform handle;
        public readonly string token;
        public readonly long revision;
        internal Transform Handle => handle;
        public long Stamp { get; private set; }

        public EditorTransformPreview(GameObject go,string gesture,long expected)
        {
            token=gesture;
            revision=expected;
            try
            {
                handle=Mirror(go.transform,0);
                foreach (var renderer in go.GetComponentsInChildren<Renderer>())
                {
                    if (!renderer.enabled || renderer.forceRenderingOff) continue;
                    if (!(renderer is MeshRenderer mesh) || mesh.isPartOfStaticBatch ||
                        !mesh.TryGetComponent<MeshFilter>(out var filter) || !filter.sharedMesh ||
                        parts.Count>=128 || mesh.GetComponentInParent<LODGroup>())
                        throw new NotSupportedException();
                    var part=Mirror(mesh.transform,0).gameObject;
                    part.AddComponent<MeshFilter>().sharedMesh=filter.sharedMesh;
                    var copy=part.AddComponent<MeshRenderer>();
                    copy.enabled=false;
                    copy.sharedMaterials=mesh.sharedMaterials;
                    copy.renderingLayerMask=mesh.renderingLayerMask;
                    copy.shadowCastingMode=mesh.shadowCastingMode;
                    copy.receiveShadows=mesh.receiveShadows;
                    copy.lightProbeUsage=mesh.lightProbeUsage;
                    copy.reflectionProbeUsage=mesh.reflectionProbeUsage;
                    copy.lightmapIndex=mesh.lightmapIndex;
                    copy.lightmapScaleOffset=mesh.lightmapScaleOffset;
                    if (mesh.HasPropertyBlock())
                    {
                        var props=new MaterialPropertyBlock();
                        mesh.GetPropertyBlock(props);
                        copy.SetPropertyBlock(props);
                        for (int i=0;i<mesh.sharedMaterials.Length;i++)
                        {
                            mesh.GetPropertyBlock(props,i);
                            if (!props.isEmpty) copy.SetPropertyBlock(props,i);
                        }
                    }
                    parts.Add((mesh,copy));
                }
                if (parts.Count==0) throw new NotSupportedException();
            }
            catch { Dispose(); throw; }
        }

        Transform Mirror(Transform source,int depth)
        {
            if (nodes.TryGetValue(source,out var known)) return known;
            if (depth>=64 || nodes.Count>=256) throw new NotSupportedException();
            var parent=source.parent ? Mirror(source.parent,depth+1) : null;
            var go=new GameObject("MAGS transform preview") { hideFlags=HideFlags.HideAndDontSave,layer=source.gameObject.layer };
            if (!parent) root=go;
            var t=go.transform;
            t.SetParent(parent,false);
            t.localPosition=source.localPosition;
            t.localRotation=source.localRotation;
            t.localScale=source.localScale;
            nodes.Add(source,t);
            return t;
        }

        public bool Set(GameObject source,int field,int axis,float value,long stamp)
        {
            if (!handle || stamp<=Stamp || axis<0 || axis>2 || !float.IsFinite(value) || Mathf.Abs(value)>100000f)
                return false;
            if (!source || !nodes.TryGetValue(source.transform,out var current) || current!=handle) return false;
            if (EditorObjects.PendingHandle!=null)
            {
                if (!EditorObjects.PendingHandle.Apply(handle,field,axis,value,false)) return false;
                Stamp=stamp;
                return true;
            }
            var t=source.transform;
            var v=field==1 ? t.localPosition : field==2 ? t.localEulerAngles : t.localScale;
            v[axis]=value;
            if (field==1) handle.localPosition=v;
            else if (field==2) handle.localEulerAngles=v;
            else if (field==3) handle.localScale=v;
            else return false;
            Stamp=stamp;
            return true;
        }

        public bool Show()
        {
            foreach (var part in parts)
                if (!part.source || !part.copy || !part.source.enabled || part.source.forceRenderingOff ||
                    !part.source.gameObject.activeInHierarchy) return false;
            foreach (var part in parts)
            {
                switched++;
                part.source.forceRenderingOff=true;
                part.copy.enabled=true;
            }
            return true;
        }
        public void Hide()
        {
            while (switched>0)
            {
                var part=parts[--switched];
                if (part.copy) part.copy.enabled=false;
                if (part.source) part.source.forceRenderingOff=false;
            }
        }
        public void Dispose()
        {
            Hide();
            if (root) Object.DestroyImmediate(root);
            root=null;
        }
    }
}
#endif
