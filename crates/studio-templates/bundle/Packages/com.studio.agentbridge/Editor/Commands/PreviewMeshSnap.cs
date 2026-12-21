#if UNITY_6000_0_OR_NEWER && STUDIO_HAS_URP && (UNITY_EDITOR_OSX || UNITY_EDITOR_LINUX)
using System;
using System.Collections.Generic;
using System.Threading;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    // Internal proof only. No command registration, camera rendering, physics,
    // scene mutation or transfer of geometry to a client. Unlike Pick, bounds
    // are never evidence that a surface exists.
    [InitializeOnLoad]
    internal sealed partial class PreviewMeshSnap
    {
        static readonly int editorThread;
        static PreviewMeshSnap() { editorThread = Thread.CurrentThread.ManagedThreadId; }

        const int ObjectLimit = 512, MeshLimit = 64, VertexLimit = 24000, IndexLimit = 72000;
        const int CandidateLimit = 16, IntersectionLimit = 160000;
        const float RadiusPixels = 10, Epsilon = 0.00001f;
        public enum Kind { SourceVertex, TargetVertex, Surface }

        public sealed class Hit
        {
            public readonly string Issue;
            public readonly MeshRenderer Renderer;
            public readonly Vector3 Point;
            public readonly int Vertex, Triangle;
            internal Hit(string issue)
            {
                Issue = issue;
                Vertex = Triangle = -1;
            }
            internal Hit(MeshRenderer renderer, Vector3 point, int triangle, int vertex = -1)
            {
                Issue = "";
                Renderer = renderer;
                Point = point;
                Triangle = triangle;
                Vertex = vertex;
            }
        }

        sealed class Part
        {
            public MeshRenderer renderer;
            public MeshFilter filter;
            public Mesh mesh;
            public Material material;
            public Transform parent;
            public Matrix4x4 matrix;
            public bool source, pickable;
            public Vector3[] vertices;
            public int[] indices;

            public bool Matches(Part other)
            {
                if (!renderer || renderer != other.renderer || !filter || filter != other.filter ||
                    !mesh || mesh != other.mesh || !material || material != other.material ||
                    !ReferenceEquals(parent, other.parent) || !matrix.Equals(other.matrix) ||
                    source != other.source || pickable != other.pickable ||
                    vertices.Length != other.vertices.Length || indices.Length != other.indices.Length)
                    return false;
                // Mesh identity alone is insufficient for an in-place edit.
                for (int i = 0; i < vertices.Length; i++)
                    if (!vertices[i].Equals(other.vertices[i])) return false;
                for (int i = 0; i < indices.Length; i++)
                    if (indices[i] != other.indices[i]) return false;
                return true;
            }
        }

        readonly List<Part> parts = new List<Part>();
        Camera camera;
        GameObject selected;
        Scene scene;
        Matrix4x4 view, projection, culling, sourceMatrix;
        float near, far;
        Transform sourceParent;
        int mask, width, height;
        long revision, stamp;
        public string Issue { get; private set; }

        readonly ViewportCommand stream;
        PreviewMeshSnap(ViewportCommand stream) { this.stream = stream; }

        public static PreviewMeshSnap Capture(Camera camera, GameObject selected, long revision,
            long projection, int width, int height) =>
            CaptureCore(camera, selected, revision, projection, width, height, null);

        internal static PreviewMeshSnap CaptureForViewport(Camera camera, GameObject selected, long revision,
            long projection, int width, int height, ViewportCommand stream) =>
            CaptureCore(camera, selected, revision, projection, width, height,
                stream ?? throw new ArgumentNullException(nameof(stream)));

        static PreviewMeshSnap CaptureCore(Camera camera, GameObject selected, long revision,
            long projection, int width, int height, ViewportCommand stream)
        {
            var query = new PreviewMeshSnap(stream);
            if (Thread.CurrentThread.ManagedThreadId != editorThread)
                query.Issue = "thread";
            else
            {
                try { query.Issue = query.Read(camera, selected, revision, projection, width, height); }
                catch (MissingReferenceException) { query.Issue = "stale"; }
                catch (UnityException) { query.Issue = "unavailable"; }
            }
            return query;
        }

        internal static bool Opaque(MeshRenderer renderer)
        {
            // Bound the slot count before reading a material. sharedMaterials
            // would allocate a caller-sized array even for rejected geometry.
            using (var state = new SerializedObject(renderer))
            {
                var slots = state.FindProperty("m_Materials");
                if (slots == null || !slots.isArray || slots.arraySize != 1) return false;
            }
            var material = renderer.sharedMaterial;
            if (!material || !material.shader || material.renderQueue > 2500 ||
                material.IsKeywordEnabled("_ALPHATEST_ON")) return false;
            var name = material.shader.name;
            return (name == "Universal Render Pipeline/Lit" || name == "Universal Render Pipeline/Simple Lit" ||
                name == "Universal Render Pipeline/Unlit") &&
                material.HasProperty("_Surface") && material.GetFloat("_Surface") == 0 &&
                material.HasProperty("_Cull") && material.GetFloat("_Cull") == (float)CullMode.Back &&
                (!material.HasProperty("_AlphaClip") || material.GetFloat("_AlphaClip") == 0);
        }

        static bool Finite(Vector3 p) => float.IsFinite(p.x) && float.IsFinite(p.y) && float.IsFinite(p.z);

        static bool SupportedLens(Camera cam)
        {
            if (cam.stereoEnabled || !cam.rect.Equals(new Rect(0, 0, 1, 1)) ||
                !float.IsFinite(cam.nearClipPlane) || !float.IsFinite(cam.farClipPlane) ||
                cam.nearClipPlane >= cam.farClipPlane) return false;
            foreach (float distance in cam.layerCullDistances) if (distance != 0) return false;
            return true;
        }

        string Read(Camera cam, GameObject root, long revision, long stamp, int width, int height)
        {
            if (!cam || !root || revision <= 0 || stamp <= 0 || width < 1 || height < 1 ||
                width > 4096 || height > 4096 || !root.activeInHierarchy ||
                EditorApplication.isPlayingOrWillChangePlaymode || EditorApplication.isCompiling ||
                !root.scene.IsValid() || !root.scene.isLoaded) return "scope";
            if (stream == null)
            {
                if (root.scene != cam.gameObject.scene) return "cameraScene";
            }
            else if (!stream.OwnsSnapCamera(cam, root.scene)) return "cameraOwner";
            if (!SupportedLens(cam)) return "unsupported";
            scene = root.scene;
            bool preview = EditorSceneManager.IsPreviewScene(scene);
            // The first proof deliberately refuses additive stages. Do not
            // silently omit a second loaded scene that could obscure the hit.
            if (!preview && (SceneManager.sceneCount != 1 || SceneManager.GetActiveScene() != scene ||
                !StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()))) return "stage";
            if (scene.rootCount > ObjectLimit) return "limit";
            camera = cam;
            selected = root;
            this.width = width;
            this.height = height;
            this.revision = revision;
            this.stamp = stamp;
            mask = cam.cullingMask;
            view = cam.worldToCameraMatrix;
            projection = cam.projectionMatrix;
            culling = cam.cullingMatrix;
            near = cam.nearClipPlane;
            far = cam.farClipPlane;
            sourceMatrix = root.transform.localToWorldMatrix;
            sourceParent = root.transform.parent;
            move = new MoveBasis(root.transform);
            var queue = new List<GameObject>(ObjectLimit + 1);
            scene.GetRootGameObjects(queue);
            int verticesLeft = VertexLimit, indicesLeft = IndexLimit;
            for (int i = 0; i < queue.Count; i++)
            {
                var go = queue[i];
                if (!go) return "stale";
                if (!go.activeInHierarchy) continue;
                var t = go.transform;
                if (t.childCount > ObjectLimit - queue.Count) return "limit";
                for (int j = 0; j < t.childCount; j++) queue.Add(t.GetChild(j).gameObject);
                if ((mask & (1 << go.layer)) == 0) continue;
                if (go.TryGetComponent<Terrain>(out var terrain) && terrain.enabled ||
                    go.TryGetComponent<CanvasRenderer>(out _)) return "unsupported";
                if (!go.TryGetComponent<Renderer>(out var r) || !r.enabled || r.forceRenderingOff ||
                    r.shadowCastingMode == ShadowCastingMode.ShadowsOnly) continue;
                if (parts.Count >= MeshLimit) return "limit";
                if (!(r is MeshRenderer renderer) || r.isPartOfStaticBatch ||
                    r.GetComponentInParent<LODGroup>() || r.GetComponentInParent<Animator>() ||
                    r.GetComponentInParent<Animation>() || r.GetComponentInParent<Rigidbody>() ||
                    r.GetComponentInParent<Rigidbody2D>() ||
                    !go.TryGetComponent<MeshFilter>(out var filter) || !filter.sharedMesh) return "dynamic";
                var mesh = filter.sharedMesh;
                if (!mesh.isReadable) return "unreadable";
                if (mesh.subMeshCount != 1 || mesh.GetTopology(0) != MeshTopology.Triangles ||
                    r.HasPropertyBlock() || !Opaque(renderer)) return "unsupported";
                var count = mesh.GetIndexCount(0);
                if (mesh.vertexCount > verticesLeft || count > indicesLeft) return "limit";
                if (mesh.vertexCount < 3 || count < 3 || count % 3 != 0) return "invalid";
                verticesLeft -= mesh.vertexCount;
                indicesLeft -= (int)count;
                var matrix = r.localToWorldMatrix;
                if (!float.IsFinite(matrix.determinant) || matrix.determinant <= 1e-9f) return "singular";
                var vertices = mesh.vertices;
                var indices = mesh.triangles;
                if (vertices.Length != mesh.vertexCount || indices.Length != count) return "invalid";
                for (int j = 0; j < vertices.Length; j++)
                {
                    vertices[j] = matrix.MultiplyPoint3x4(vertices[j]);
                    if (!Finite(vertices[j])) return "invalid";
                }
                foreach (int index in indices) if ((uint)index >= vertices.Length) return "invalid";
                bool pickable = (go.hideFlags & (HideFlags.HideInHierarchy | HideFlags.NotEditable)) == 0 &&
                    (preview || (!SceneVisibilityManager.instance.IsPickingDisabled(go) &&
                        !SceneVisibilityManager.instance.IsHidden(go)));
                parts.Add(new Part { renderer = renderer, filter = filter, mesh = mesh, material = r.sharedMaterial,
                    parent = t.parent, matrix = matrix, source = t == root.transform || t.IsChildOf(root.transform),
                    pickable = pickable, vertices = vertices, indices = indices });
            }
            return "";
        }

        // A temporarily changed lens can produce a different image even if
        // its settings have been restored by the time the request arrives.
        // Once observed, a mismatch retires this proof until a fresh begin.
        public bool ObserveCamera(Camera cam)
        {
            if (Thread.CurrentThread.ManagedThreadId != editorThread || Issue != "") return false;
            if (cam && cam == camera && cam.cullingMask == mask && SupportedLens(cam) &&
                (stream == null ? cam.gameObject.scene == scene : stream.OwnsSnapCamera(cam, scene)) &&
                near == cam.nearClipPlane && far == cam.farClipPlane &&
                view.Equals(cam.worldToCameraMatrix) && projection.Equals(cam.projectionMatrix) &&
                culling.Equals(cam.cullingMatrix)) return true;
            Issue = "stale";
            return false;
        }

        Hit Invalidate(string reason)
        {
            Issue = reason;
            return new Hit(reason);
        }

        bool Matches(PreviewMeshSnap fresh)
        {
            if (!camera || !selected || camera != fresh.camera || selected != fresh.selected ||
                scene != fresh.scene || revision != fresh.revision || stamp != fresh.stamp ||
                !view.Equals(fresh.view) || !projection.Equals(fresh.projection) || !culling.Equals(fresh.culling) ||
                near != fresh.near || far != fresh.far ||
                mask != fresh.mask || !ReferenceEquals(sourceParent, fresh.sourceParent) || !sourceMatrix.Equals(fresh.sourceMatrix) ||
                parts.Count != fresh.parts.Count || !move.Matches(fresh.move)) return false;
            for (int i = 0; i < parts.Count; i++) if (!parts[i].Matches(fresh.parts[i])) return false;
            return true;
        }

        // Rays are against the front faces of actual opaque triangles.
        // Non-pickable foreground objects still occlude farther surfaces.
        Hit Trace(Vector2 uv, bool includeSource, ref int remaining)
        {
            var ray = camera.ViewportPointToRay(new Vector3(uv.x, 1 - uv.y, 0));
            float best = float.PositiveInfinity;
            Part nearest = null;
            int triangle = -1;
            bool ambiguous = false;
            foreach (var part in parts)
            {
                if (part.source && !includeSource) continue;
                var indices = part.indices;
                var v = part.vertices;
                for (int i = 0; i < indices.Length; i += 3)
                {
                    if (--remaining < 0) return new Hit("limit");
                    var a = v[indices[i]];
                    var b = v[indices[i+1]] - a;
                    var c = v[indices[i+2]] - a;
                    var p = Vector3.Cross(ray.direction, c);
                    float det = Vector3.Dot(b, p);
                    if (!(det > 1e-8f)) continue;
                    var t = ray.origin - a;
                    float u = Vector3.Dot(t, p) / det;
                    if (u < -Epsilon || u > 1 + Epsilon) continue;
                    var q = Vector3.Cross(t, b);
                    float w = Vector3.Dot(ray.direction, q) / det;
                    if (w < -Epsilon || w + u > 1 + Epsilon) continue;
                    float distance = Vector3.Dot(c, q) / det;
                    if (!float.IsFinite(distance) || distance < 0 || distance > best + Epsilon) continue;
                    if (Mathf.Abs(distance - best) <= Epsilon)
                    {
                        if (nearest != part) ambiguous = true;
                        continue;
                    }
                    float z = camera.WorldToViewportPoint(ray.GetPoint(distance)).z;
                    if (!(z >= camera.nearClipPlane && z <= camera.farClipPlane)) continue;
                    nearest = part;
                    triangle = i / 3;
                    best = distance;
                    ambiguous = false;
                }
            }
            if (ambiguous) return new Hit("ambiguous");
            if (nearest == null) return new Hit("miss");
            if (!nearest.pickable) return new Hit("occluded");
            return new Hit(nearest.renderer, ray.GetPoint(best), triangle);
        }

        struct Candidate
        {
            public Part part;
            public int vertex;
            public Vector2 uv;
            public float pixels, depth;
        }

        Hit Vertex(Vector2 pointer, bool source, ref int remaining)
        {
            var candidates = new List<Candidate>(CandidateLimit);
            foreach (var part in parts)
            {
                if (!part.pickable || part.source != source) continue;
                var seen = new bool[part.vertices.Length];
                foreach (int index in part.indices)
                {
                    if (seen[index]) continue;
                    seen[index] = true;
                    var p = camera.WorldToViewportPoint(part.vertices[index]);
                    if (!(p.z >= camera.nearClipPlane && p.z <= camera.farClipPlane &&
                        p.x >= 0 && p.y >= 0 && p.x <= 1 && p.y <= 1)) continue;
                    var uv = new Vector2(p.x, 1 - p.y);
                    float pixels = Vector2.Scale(uv - pointer, new Vector2(width, height)).sqrMagnitude;
                    if (pixels > RadiusPixels * RadiusPixels) continue;
                    if (candidates.Count == CandidateLimit) return new Hit("limit");
                    candidates.Add(new Candidate { part = part, vertex = index, uv = uv, pixels = pixels, depth = p.z });
                }
            }
            candidates.Sort((a,b) => a.pixels == b.pixels ? a.depth.CompareTo(b.depth) : a.pixels.CompareTo(b.pixels));
            foreach (var c in candidates)
            {
                var hit = Trace(c.uv, source, ref remaining);
                if (hit.Issue == "limit" || hit.Issue == "ambiguous") return hit;
                if (hit.Renderer != c.part.renderer || hit.Triangle < 0) continue;
                // A coplanar back face can contribute a vertex at exactly
                // the same depth as a visible wall in the same MeshFilter.
                // The actual winning front triangle must own this index.
                int first = hit.Triangle * 3;
                var indices = c.part.indices;
                if (indices[first] != c.vertex && indices[first+1] != c.vertex &&
                    indices[first+2] != c.vertex) continue;
                var point = c.part.vertices[c.vertex];
                if ((hit.Point - point).sqrMagnitude <= 1e-8f)
                    return new Hit(c.part.renderer, point, hit.Triangle, c.vertex);
            }
            return new Hit(candidates.Count == 0 ? "miss" : "occluded");
        }

        // UVs are relative to the actual painted image with a top-left origin.
        // Rebuild the bounded snapshot before every use. This deliberately
        // trades throughput for a strict proof, outside the live camera path.
        public Hit Query(Camera camera, GameObject selected, long revision, long projection, Vector2 uv, Kind kind)
        {
            if (Thread.CurrentThread.ManagedThreadId != editorThread) return new Hit("thread");
            if (Issue != "") return new Hit(Issue);
            // Only one ordered pair may be used for a candidate. A miss,
            // rejected sample or replacement must not revive an older target.
            latestDestination = null;
            if (kind == Kind.SourceVertex) latestSource = null;
            if (!camera || !selected || camera != this.camera || selected != this.selected ||
                revision != this.revision || projection != stamp) return Invalidate("stale");
            if (!(uv.x >= 0 && uv.x <= 1 && uv.y >= 0 && uv.y <= 1)) return new Hit("outside");
            var fresh = CaptureCore(camera, selected, revision, projection, width, height, stream);
            if (fresh.Issue != "") return Invalidate(fresh.Issue);
            if (!Matches(fresh)) return Invalidate("stale");
            int remaining = IntersectionLimit;
            Hit hit;
            switch (kind)
            {
                case Kind.Surface: hit = Trace(uv, false, ref remaining); break;
                case Kind.SourceVertex: hit = Vertex(uv, true, ref remaining); break;
                case Kind.TargetVertex: hit = Vertex(uv, false, ref remaining); break;
                default: return new Hit("unsupported");
            }
            if (hit.Issue == "")
            {
                if (kind == Kind.SourceVertex) latestSource = hit;
                else if (latestSource != null) latestDestination = hit;
            }
            return hit;
        }
    }
}
#endif
