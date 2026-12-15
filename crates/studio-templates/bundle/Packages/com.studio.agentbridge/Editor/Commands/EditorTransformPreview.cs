#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
using System;
using System.Collections.Generic;
using UnityEngine;
using Object = UnityEngine.Object;

namespace Studio.AgentBridge
{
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
