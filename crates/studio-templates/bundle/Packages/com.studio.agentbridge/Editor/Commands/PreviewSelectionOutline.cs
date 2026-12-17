#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
using System;
using System.Collections.Generic;
using System.Threading;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;

namespace Studio.AgentBridge
{
    // Bound the selected hierarchy before reading vertex/index data. Never
    // render a second camera, allocate from scene counts or change a renderer.
    // The socket publisher sees only an immutable block of normalized 2D data.
    internal sealed class PreviewSelectionOutline
    {
        const int MaxNodes=32, MaxVertices=384, MaxIndices=576, MaxFaces=96;
        internal const int Bytes=12+MaxFaces*12;
        readonly int mainThread=Thread.CurrentThread.ManagedThreadId;
        readonly List<Transform> parts=new List<Transform>(MaxNodes);
        readonly List<Vector3> vertices=new List<Vector3>(MaxVertices);
        readonly List<int> indices=new List<int>(MaxIndices);
        readonly Vector2Int[] points=new Vector2Int[MaxVertices];

        internal bool Capture(Camera camera,GameObject source,Transform surrogate,long projection,
            byte[] packet,int start)
        {
            if (packet==null || start<0 || start>packet.Length-Bytes) return false;
            Array.Clear(packet,start,Bytes);
            if (projection<=0 || Thread.CurrentThread.ManagedThreadId!=mainThread) return false;
            try
            {
                int count=Project(camera,source,surrogate,packet,start+12);
                if (count>0)
                {
                    for (int i=0;i<8;i++) packet[start+i]=(byte)(projection>>(i*8));
                    packet[start+8]=(byte)count;
                    return true;
                }
            }
            catch (Exception) { /* A transient or unsupported renderer cannot interrupt the stream. */ }
            finally { parts.Clear(); }
            // Never advertise a partial selection or reuse an old contour.
            Array.Clear(packet,start,Bytes);
            return false;
        }

        static void Point(byte[] target,ref int offset,Vector2Int p)
        {
            target[offset++]=(byte)p.x;
            target[offset++]=(byte)(p.x>>8);
            target[offset++]=(byte)p.y;
            target[offset++]=(byte)(p.y>>8);
        }

        static bool Dynamic(Transform t) => t.TryGetComponent<LODGroup>(out _) ||
            t.TryGetComponent<Animator>(out _) || t.TryGetComponent<Animation>(out _);

        int Project(Camera camera,GameObject source,Transform surrogate,byte[] packet,int offset)
        {
            if (!camera || !source || !source.activeInHierarchy || !source.scene.isLoaded ||
                EditorApplication.isPlayingOrWillChangePlaymode || EditorApplication.isCompiling ||
                camera.stereoEnabled || !camera.rect.Equals(new Rect(0,0,1,1)) ||
                !(camera.nearClipPlane>0 && camera.farClipPlane>camera.nearClipPlane) ||
                (source.hideFlags&HideFlags.HideInHierarchy)!=0) return 0;
            bool preview=UnityEditor.SceneManagement.EditorSceneManager.IsPreviewScene(source.scene);
            if (!preview && SceneVisibilityManager.instance.IsHidden(source)) return 0;
            foreach (var distance in camera.layerCullDistances) if (distance!=0) return 0;
            int ancestors=0;
            for (var parent=source.transform.parent;parent;parent=parent.parent)
                if (++ancestors>64 || Dynamic(parent)) return 0;
            parts.Add(surrogate ? surrogate : source.transform);
            int vertexBudget=MaxVertices,indexBudget=MaxIndices,faces=0;
            for (int i=0;i<parts.Count;i++)
            {
                var t=parts[i];
                var go=t.gameObject;
                if (!go.activeInHierarchy) continue;
                if (t.childCount>MaxNodes-parts.Count || Dynamic(t)) return 0;
                for (int j=0;j<t.childCount;j++) parts.Add(t.GetChild(j));
                if ((camera.cullingMask&(1<<go.layer))==0) continue;
                if (go.TryGetComponent<Terrain>(out _) || go.TryGetComponent<CanvasRenderer>(out _)) return 0;
                if (!go.TryGetComponent<Renderer>(out var renderer) || !renderer.enabled ||
                    renderer.forceRenderingOff || renderer.shadowCastingMode==ShadowCastingMode.ShadowsOnly) continue;
                if (!surrogate && ((go.hideFlags&HideFlags.HideInHierarchy)!=0 ||
                    (!preview && SceneVisibilityManager.instance.IsHidden(go)))) return 0;
                if (!(renderer is MeshRenderer mr) || mr.isPartOfStaticBatch || mr.HasPropertyBlock() ||
                    !go.TryGetComponent<MeshFilter>(out var filter) ||
                    !filter.sharedMesh || !PreviewMeshSnap.Opaque(mr)) return 0;
                var mesh=filter.sharedMesh;
                if (!mesh.isReadable || mesh.subMeshCount!=1 || mesh.GetTopology(0)!=MeshTopology.Triangles ||
                    mesh.vertexCount<3 || mesh.vertexCount>vertexBudget) return 0;
                uint n=mesh.GetIndexCount(0);
                if (n<3 || n>indexBudget || n%3!=0) return 0;
                vertexBudget-=mesh.vertexCount;
                indexBudget-=(int)n;
                var matrix=mr.localToWorldMatrix;
                if (!float.IsFinite(matrix.determinant) || matrix.determinant<=1e-9f) return 0;
                mesh.GetVertices(vertices);
                mesh.GetTriangles(indices,0);
                if (vertices.Count!=mesh.vertexCount || indices.Count!=n) return 0;
                for (int j=0;j<vertices.Count;j++)
                {
                    var p=camera.WorldToViewportPoint(matrix.MultiplyPoint3x4(vertices[j]));
                    // Clamping a partial mesh would invent a boundary on the
                    // near plane or letterbox. Keep native handles alone.
                    if (!(p.z>camera.nearClipPlane && p.z<camera.farClipPlane &&
                        p.x>=0 && p.x<=1 && p.y>=0 && p.y<=1)) return 0;
                    points[j]=new Vector2Int(Mathf.RoundToInt(p.x*65535),Mathf.RoundToInt((1-p.y)*65535));
                }
                for (int j=0;j<indices.Count;j+=3)
                {
                    int ia=indices[j],ib=indices[j+1],ic=indices[j+2];
                    if ((uint)ia>=vertices.Count || (uint)ib>=vertices.Count || (uint)ic>=vertices.Count) return 0;
                    var a=points[ia]; var b=points[ib]; var c=points[ic];
                    // Unity front faces are clockwise in the image. Top-down
                    // coordinates give them positive signed area.
                    if ((long)(b.x-a.x)*(c.y-a.y)<=(long)(b.y-a.y)*(c.x-a.x)) continue;
                    if (++faces>MaxFaces) return 0;
                    Point(packet,ref offset,a);
                    Point(packet,ref offset,b);
                    Point(packet,ref offset,c);
                }
            }
            return faces;
        }
    }
}
#endif
