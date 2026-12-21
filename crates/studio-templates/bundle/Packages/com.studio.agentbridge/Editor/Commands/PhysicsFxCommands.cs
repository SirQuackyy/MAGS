using System;
using System.Collections.Generic;
using System.IO;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Physics FX (0.10.0): <c>ragdoll_build</c> (a scripted Ragdoll wizard for Humanoid avatars:
    /// Rigidbody + Box/Capsule/Sphere collider + CharacterJoint per body from the studio's bone
    /// table), <c>cloth_setup</c> (Unity Cloth with the studio's stiffness preset, per-vertex max
    /// distances from an anchor gradient and capsule/sphere colliders on the character's bones) and
    /// <c>destructible_build</c> (an intact + fractured prefab pair wired to the physics-fx kit's
    /// <c>Destructible</c> component). The plans come from studio-core <c>physics_fx.rs</c>.
    /// </summary>
    internal static class PhysicsFxCommands
    {
        const string KitHint = "install the physics-fx starter kit first (unity_starter_kit_install {kit:\"physics-fx\"}) and let Unity compile";

        /// <summary>Edit a scene object, or a prefab asset's contents when <c>prefab</c> is given.</summary>
        sealed class EditTarget : IDisposable
        {
            public GameObject Root;
            public GameObject Target;
            public Scene Scene;
            string _prefabPath;

            public static EditTarget Open(JObject args)
            {
                var t = new EditTarget();
                string prefab = CliArgs.Str(args, "prefab");
                if (!string.IsNullOrEmpty(prefab))
                {
                    t._prefabPath = ProjectPaths.NormalizeAssetPath(prefab);
                    if (!t._prefabPath.EndsWith(".prefab", StringComparison.OrdinalIgnoreCase)) throw new CliException("prefab must be an Assets/….prefab");
                    t.Root = PrefabUtility.LoadPrefabContents(t._prefabPath);
                    string inner = CliArgs.Str(args, "target", "");
                    t.Target = string.IsNullOrEmpty(inner) ? t.Root : SceneContainer.ForPrefab(t.Root).Find(inner);
                    return t;
                }
                if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode first");
                t.Scene = LightingCommands.ResolveScene(args);
                t.Target = SceneContainer.ForScene(t.Scene).Find(CliArgs.RequireStr(args, "target"));
                t.Root = t.Target;
                return t;
            }

            public bool IsPrefab => _prefabPath != null;

            /// <summary>Saves the prefab or the scene; returns the changed asset path.</summary>
            public string Save(bool saveScene)
            {
                if (IsPrefab)
                {
                    PrefabUtility.SaveAsPrefabAsset(Root, _prefabPath, out bool ok);
                    if (!ok) throw new CliException("SaveAsPrefabAsset failed for " + _prefabPath);
                    return _prefabPath;
                }
                EditorSceneManager.MarkSceneDirty(Scene);
                if (saveScene && !string.IsNullOrEmpty(Scene.path)) EditorSceneManager.SaveScene(Scene);
                return Scene.path;
            }

            public void Dispose()
            {
                if (IsPrefab && Root != null) PrefabUtility.UnloadPrefabContents(Root);
            }
        }

        static T AddComp<T>(GameObject go, bool undo) where T : Component
        {
            return undo ? Undo.AddComponent<T>(go) : go.AddComponent<T>();
        }

        static void Remove(Component c, bool undo)
        {
            if (c == null) return;
            if (undo) Undo.DestroyObjectImmediate(c);
            else UnityEngine.Object.DestroyImmediate(c, true);
        }

        static HumanBodyBones? ParseBone(string name)
        {
            if (string.IsNullOrEmpty(name)) return null;
            if (Enum.TryParse(name, true, out HumanBodyBones b) && b != HumanBodyBones.LastBone) return b;
            return null;
        }

        static void SetDamping(Rigidbody rb, float drag, float angular)
        {
#if UNITY_6000_0_OR_NEWER
            rb.linearDamping = drag;
            rb.angularDamping = angular;
#else
            rb.drag = drag;
            rb.angularDrag = angular;
#endif
        }

        static SoftJointLimit Limit(float deg)
        {
            var l = new SoftJointLimit();
            l.limit = deg;
            return l;
        }

        // ------------------------------------------------------------------ ragdoll

        [CliCommand("ragdoll_build",
            Description = "Build a ragdoll on a Humanoid character (scene object or prefab): Rigidbody + collider + CharacterJoint per body from the studio's bone table; replaces previous ragdoll components on those bones.")]
        public static object Ragdoll(JObject args)
        {
            if (!(args["bones"] is JArray bones) || bones.Count == 0) throw new CliException("bones are required (studio ragdoll plan)");
            using (EditTarget et = EditTarget.Open(args))
            {
                bool undo = !et.IsPrefab;
                Animator anim = et.Target.GetComponentInChildren<Animator>(true);
                if (anim == null || anim.avatar == null || !anim.isHuman)
                    throw new CliException("'" + et.Target.name + "' needs an Animator with a Humanoid avatar (set the model's Rig to Humanoid)");
                float total = Mathf.Clamp(CliArgs.Float(args, "totalMass", 70f), 1f, 2000f);
                float drag = CliArgs.Float(args, "drag", 0f), angular = CliArgs.Float(args, "angularDrag", 0.05f);
                bool projection = CliArgs.Bool(args, "enableProjection", true);
                bool continuous = CliArgs.Bool(args, "continuousCollision", true);
                if (undo)
                {
                    Undo.IncrementCurrentGroup();
                    Undo.SetCurrentGroupName("Studio ragdoll");
                }
                int group = Undo.GetCurrentGroup();

                var bodies = new Dictionary<string, Rigidbody>(StringComparer.OrdinalIgnoreCase);
                var built = new JArray();
                var skipped = new JArray();
                foreach (JToken tok in bones)
                {
                    if (!(tok is JObject b)) continue;
                    string boneName = CliArgs.Str(b, "bone", "");
                    HumanBodyBones? hb = ParseBone(boneName);
                    Transform t = hb.HasValue ? anim.GetBoneTransform(hb.Value) : null;
                    if (t == null && boneName == "Spine") t = anim.GetBoneTransform(HumanBodyBones.Chest);
                    if (t == null) { skipped.Add(boneName); continue; }

                    // replace earlier ragdoll parts on this bone
                    Remove(t.GetComponent<CharacterJoint>(), undo);
                    foreach (Collider old in t.GetComponents<Collider>()) Remove(old, undo);
                    Rigidbody rb = t.GetComponent<Rigidbody>();
                    if (rb == null) rb = AddComp<Rigidbody>(t.gameObject, undo);
                    rb.mass = Mathf.Max(0.01f, (float)JUtil.Double(b["massFraction"], 0.05) * total);
                    SetDamping(rb, drag, angular);
                    rb.collisionDetectionMode = continuous ? CollisionDetectionMode.ContinuousSpeculative : CollisionDetectionMode.Discrete;

                    string kind = CliArgs.Str(b, "collider", "capsule");
                    float radiusScale = (float)JUtil.Double(b["radiusScale"], 0.25);
                    Transform end = null;
                    HumanBodyBones? eb = ParseBone(CliArgs.Str(b, "end", ""));
                    if (eb.HasValue) end = anim.GetBoneTransform(eb.Value);
                    if (kind == "capsule")
                    {
                        Vector3 local = end != null ? t.InverseTransformPoint(end.position) : t.InverseTransformDirection(Vector3.down) * 0.3f;
                        var cap = AddComp<CapsuleCollider>(t.gameObject, undo);
                        int axis = LargestAxis(local);
                        float len = local.magnitude;
                        cap.direction = axis;
                        cap.center = local * 0.5f;
                        cap.radius = Mathf.Max(0.01f, len * radiusScale);
                        // spans the bone to its end bone, overlapping each neighbour by half a radius
                        cap.height = len + cap.radius;
                    }
                    else if (kind == "sphere")
                    {
                        Transform below = anim.GetBoneTransform(HumanBodyBones.Neck);
                        if (below == null) below = anim.GetBoneTransform(HumanBodyBones.Chest);
                        if (below == null) below = t.parent;
                        float r = below != null ? Mathf.Clamp(Vector3.Distance(t.position, below.position) * 0.9f, 0.05f, 0.3f) : 0.11f;
                        var sph = AddComp<SphereCollider>(t.gameObject, undo);
                        float s = Mathf.Max(MaxScale(t), 1e-4f);
                        sph.radius = r / s;
                        sph.center = t.InverseTransformDirection(Vector3.up) * (r * 0.6f / s);
                    }
                    else
                    {
                        AddComp<BoxCollider>(t.gameObject, undo).size = BoxSize(anim, boneName, t);
                    }

                    string parent = CliArgs.Str(b, "parent", "");
                    if (!string.IsNullOrEmpty(parent) && bodies.TryGetValue(parent, out Rigidbody prb))
                    {
                        var j = AddComp<CharacterJoint>(t.gameObject, undo);
                        j.connectedBody = prb;
                        j.enableProjection = projection;
                        if (b["joint"] is JObject jl)
                        {
                            j.lowTwistLimit = Limit((float)JUtil.Double(jl["lowTwist"], -20));
                            j.highTwistLimit = Limit((float)JUtil.Double(jl["highTwist"], 20));
                            j.swing1Limit = Limit((float)JUtil.Double(jl["swing1"], 30));
                            j.swing2Limit = Limit((float)JUtil.Double(jl["swing2"], 0));
                        }
                        // twist around the bone's length, swing sideways (as the Ragdoll wizard does)
                        Vector3 along = end != null ? t.InverseTransformPoint(end.position) : t.InverseTransformDirection(Vector3.up);
                        j.axis = AxisVector(LargestAxis(along));
                        j.swingAxis = AxisVector((LargestAxis(along) + 1) % 3);
                    }
                    bodies[boneName] = rb;
                    built.Add(new JObject { ["bone"] = boneName, ["transform"] = t.name, ["mass"] = Math.Round(rb.mass, 3), ["collider"] = kind });
                }
                if (undo) Undo.CollapseUndoOperations(group);
                string asset = et.Save(CliArgs.Bool(args, "save", true));
                return new JObject
                {
                    ["bodies"] = built,
                    ["skipped"] = skipped,
                    ["totalMass"] = total,
                    ["next"] = "Add the physics-fx kit's RagdollController to the character root to switch between animation and ragdoll at runtime.",
                    ["assets"] = string.IsNullOrEmpty(asset) ? new JArray() : new JArray(asset),
                };
            }
        }

        static int LargestAxis(Vector3 v)
        {
            Vector3 a = new Vector3(Mathf.Abs(v.x), Mathf.Abs(v.y), Mathf.Abs(v.z));
            if (a.x >= a.y && a.x >= a.z) return 0;
            return a.y >= a.z ? 1 : 2;
        }

        static Vector3 AxisVector(int axis) => axis == 0 ? Vector3.right : axis == 1 ? Vector3.up : Vector3.forward;

        static float MaxScale(Transform t)
        {
            Vector3 s = t.lossyScale;
            return Mathf.Max(Mathf.Abs(s.x), Mathf.Max(Mathf.Abs(s.y), Mathf.Abs(s.z)));
        }

        /// <summary>Box for hips / chest / feet / hands from the surrounding bones (local space).</summary>
        static Vector3 BoxSize(Animator anim, string boneName, Transform t)
        {
            var pts = new List<Vector3> { Vector3.zero };
            void Add(HumanBodyBones b)
            {
                Transform x = anim.GetBoneTransform(b);
                if (x != null) pts.Add(t.InverseTransformPoint(x.position));
            }
            switch (boneName)
            {
                case "Hips":
                    Add(HumanBodyBones.LeftUpperLeg); Add(HumanBodyBones.RightUpperLeg); Add(HumanBodyBones.Spine);
                    break;
                case "Spine":
                    Add(HumanBodyBones.LeftUpperArm); Add(HumanBodyBones.RightUpperArm); Add(HumanBodyBones.Neck); Add(HumanBodyBones.Chest);
                    break;
                case "LeftFoot": Add(HumanBodyBones.LeftToes); break;
                case "RightFoot": Add(HumanBodyBones.RightToes); break;
                case "LeftHand": Add(HumanBodyBones.LeftMiddleProximal); break;
                case "RightHand": Add(HumanBodyBones.RightMiddleProximal); break;
            }
            var bb = new Bounds(pts[0], Vector3.zero);
            foreach (Vector3 p in pts) bb.Encapsulate(p);
            Vector3 size = bb.size;
            float big = Mathf.Max(size.x, Mathf.Max(size.y, size.z));
            if (big < 1e-3f) big = 0.1f / Mathf.Max(MaxScale(t), 1e-4f);
            // give flat boxes some thickness
            return new Vector3(Mathf.Max(size.x, big * 0.5f), Mathf.Max(size.y, big * 0.5f), Mathf.Max(size.z, big * 0.5f));
        }

        // ------------------------------------------------------------------ cloth

        [CliCommand("cloth_setup",
            Description = "Add Unity Cloth to a SkinnedMeshRenderer with a stiffness preset, per-vertex max distances from an anchor gradient, and capsule/sphere colliders on the character's Humanoid bones.")]
        public static object Cloth(JObject args)
        {
            using (EditTarget et = EditTarget.Open(args))
            {
                bool undo = !et.IsPrefab;
                SkinnedMeshRenderer smr = null;
                string rendererName = CliArgs.Str(args, "renderer");
                foreach (SkinnedMeshRenderer s in et.Target.GetComponentsInChildren<SkinnedMeshRenderer>(true))
                {
                    if (string.IsNullOrEmpty(rendererName) || s.name == rendererName) { smr = s; break; }
                }
                if (smr == null) throw new CliException("no SkinnedMeshRenderer" + (string.IsNullOrEmpty(rendererName) ? "" : " named '" + rendererName + "'") + " under '" + et.Target.name + "' (Cloth needs a skinned mesh — skin the cape/flag to a bone first)");
                if (undo)
                {
                    Undo.IncrementCurrentGroup();
                    Undo.SetCurrentGroupName("Studio cloth");
                }
                int group = Undo.GetCurrentGroup();
                UnityEngine.Cloth cloth = smr.GetComponent<UnityEngine.Cloth>();
                if (cloth == null) cloth = AddComp<UnityEngine.Cloth>(smr.gameObject, undo);
                if (undo) Undo.RecordObject(cloth, "Studio cloth");
                cloth.stretchingStiffness = Mathf.Clamp01(CliArgs.Float(args, "stretchingStiffness", 0.9f));
                cloth.bendingStiffness = Mathf.Clamp01(CliArgs.Float(args, "bendingStiffness", 0.4f));
                cloth.damping = Mathf.Clamp01(CliArgs.Float(args, "damping", 0.15f));
                cloth.friction = Mathf.Clamp01(CliArgs.Float(args, "friction", 0.5f));
                cloth.worldVelocityScale = Mathf.Max(0f, CliArgs.Float(args, "worldVelocityScale", 0.5f));
                cloth.worldAccelerationScale = Mathf.Max(0f, CliArgs.Float(args, "worldAccelerationScale", 0.8f));
                cloth.useGravity = CliArgs.Bool(args, "useGravity", true);

                // per-vertex max distance: pinned at the anchor, growing towards the free edge
                Vector3[] verts = cloth.vertices;
                if (verts == null || verts.Length == 0) verts = smr.sharedMesh != null ? smr.sharedMesh.vertices : new Vector3[0];
                ClothSkinningCoefficient[] coeffs = cloth.coefficients;
                int n = Mathf.Min(verts.Length, coeffs.Length);
                bool minX = CliArgs.Str(args, "anchor", "top") == "min_x";
                float pin = Mathf.Clamp(CliArgs.Float(args, "pinFraction", 0.12f), 0f, 0.95f);
                float maxDist = Mathf.Max(0f, CliArgs.Float(args, "maxDistance", 0.5f));
                float expo = Mathf.Clamp(CliArgs.Float(args, "exponent", 1.3f), 0.2f, 5f);
                float lo = float.PositiveInfinity, hi = float.NegativeInfinity;
                for (int i = 0; i < n; i++)
                {
                    float k = minX ? verts[i].x : -verts[i].y;
                    lo = Mathf.Min(lo, k);
                    hi = Mathf.Max(hi, k);
                }
                float span = Mathf.Max(hi - lo, 1e-6f);
                int pinned = 0;
                for (int i = 0; i < n; i++)
                {
                    float t = ((minX ? verts[i].x : -verts[i].y) - lo) / span;
                    float d = 0f;
                    if (t > pin) d = maxDist * Mathf.Pow(Mathf.Clamp01((t - pin) / Mathf.Max(1f - pin, 1e-6f)), expo);
                    else pinned++;
                    coeffs[i].maxDistance = d;
                    coeffs[i].collisionSphereDistance = 0f;
                }
                cloth.coefficients = coeffs;

                // colliders on Humanoid bones (child objects so ragdoll/physics colliders stay separate)
                Animator anim = smr.GetComponentInParent<Animator>();
                var caps = new List<CapsuleCollider>();
                var spheres = new List<ClothSphereColliderPair>();
                var made = new JArray();
                if (anim != null && anim.isHuman)
                {
                    if (args["capsules"] is JArray capList)
                    {
                        foreach (JToken ct in capList)
                        {
                            if (!(ct is JObject c)) continue;
                            HumanBodyBones? fa = ParseBone(CliArgs.Str(c, "from", "")), fb = ParseBone(CliArgs.Str(c, "to", ""));
                            Transform ta = fa.HasValue ? anim.GetBoneTransform(fa.Value) : null;
                            Transform tb = fb.HasValue ? anim.GetBoneTransform(fb.Value) : null;
                            if (ta == null || tb == null) continue;
                            GameObject holder = ColliderHolder(ta, "ClothCollider_" + ta.name, undo);
                            CapsuleCollider cap = holder.GetComponent<CapsuleCollider>();
                            if (cap == null) cap = AddComp<CapsuleCollider>(holder, undo);
                            Vector3 local = holder.transform.InverseTransformPoint(tb.position);
                            float s = Mathf.Max(MaxScale(holder.transform), 1e-4f);
                            cap.direction = LargestAxis(local);
                            cap.center = local * 0.5f;
                            cap.radius = (float)JUtil.Double(c["radius"], 0.1) / s;
                            cap.height = local.magnitude + cap.radius * 2f;
                            cap.isTrigger = true;
                            caps.Add(cap);
                            made.Add(holder.name);
                        }
                    }
                    if (args["spheres"] is JArray sphList)
                    {
                        foreach (JToken st in sphList)
                        {
                            if (!(st is JObject sp)) continue;
                            HumanBodyBones? bb = ParseBone(CliArgs.Str(sp, "bone", ""));
                            Transform bt = bb.HasValue ? anim.GetBoneTransform(bb.Value) : null;
                            if (bt == null) continue;
                            GameObject holder = ColliderHolder(bt, "ClothSphere_" + bt.name, undo);
                            SphereCollider sc = holder.GetComponent<SphereCollider>();
                            if (sc == null) sc = AddComp<SphereCollider>(holder, undo);
                            sc.radius = (float)JUtil.Double(sp["radius"], 0.1) / Mathf.Max(MaxScale(holder.transform), 1e-4f);
                            sc.isTrigger = true;
                            spheres.Add(new ClothSphereColliderPair(sc));
                            made.Add(holder.name);
                        }
                    }
                }
                cloth.capsuleColliders = caps.ToArray();
                cloth.sphereColliders = spheres.ToArray();
                if (undo) Undo.CollapseUndoOperations(group);
                string asset = et.Save(CliArgs.Bool(args, "save", true));
                return new JObject
                {
                    ["renderer"] = smr.name,
                    ["vertices"] = n,
                    ["pinned"] = pinned,
                    ["colliders"] = made,
                    ["humanoid"] = anim != null && anim.isHuman,
                    ["note"] = anim != null && anim.isHuman ? "Press Play to see the cloth move; tune maxDistance / stiffness and run cloth_setup again." : "no Humanoid Animator above the renderer: cloth set up without body colliders.",
                    ["assets"] = string.IsNullOrEmpty(asset) ? new JArray() : new JArray(asset),
                };
            }
        }

        static GameObject ColliderHolder(Transform bone, string name, bool undo)
        {
            Transform existing = bone.Find(name);
            if (existing != null) return existing.gameObject;
            var go = new GameObject(name);
            go.transform.SetParent(bone, false);
            if (undo) Undo.RegisterCreatedObjectUndo(go, "Studio cloth collider");
            return go;
        }

        // ------------------------------------------------------------------ destructible

        [CliCommand("destructible_build_reviewed",
            Description = "Build a new destructible prefab pair from the exact inputs reviewed by the attached desktop.")]
        public static object DestructibleReviewed(JObject args)
        {
            if (!(args["reviewedInputs"] is JObject inputs)) throw new CliException("Preview the prefab plan first.");
            string intact = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "intact"));
            string fractured = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "fractured"));
            if (intact.Equals(fractured, StringComparison.OrdinalIgnoreCase) ||
                !fractured.EndsWith(".fbx", StringComparison.OrdinalIgnoreCase))
                throw new CliException("Choose a separate fractured FBX.");
            VerifyReviewInput(intact, inputs["intact"], 64L << 20, false);
            VerifyReviewInput(fractured, inputs["fractured"], 64L << 20, false);
            VerifyReviewInput(intact + ".meta", inputs["intactMeta"], 1L << 20, true);
            VerifyReviewInput(fractured + ".meta", inputs["fracturedMeta"], 1L << 20, true);
            VerifyReviewInput(Path.ChangeExtension(fractured, "chunks.json"), inputs["chunks"], 1L << 20, true);
            return BuildDestructible(args, true);
        }

        static bool LocalReviewPathExists(string path)
        {
            if (!path.StartsWith("Assets/", StringComparison.Ordinal))
                throw new CliException("Review requires a path inside Assets.");
            string current = ProjectPaths.RootForward;
            foreach (string part in path.Split('/'))
            {
                if (string.IsNullOrWhiteSpace(part) || part == "." || part == "..")
                    throw new CliException("Review requires an ordinary local asset path.");
                current = Path.Combine(current, part);
                FileAttributes attr;
                try { attr = File.GetAttributes(current); }
                catch (FileNotFoundException) { return false; }
                catch (DirectoryNotFoundException) { return false; }
                if ((attr & FileAttributes.ReparsePoint) != 0)
                    throw new CliException("Linked asset paths cannot be used in this review.");
            }
            return true;
        }

        static void VerifyReviewInput(string path, JToken expected, long limit, bool optional)
        {
            if (optional && expected?.Type == JTokenType.Null && !LocalReviewPathExists(path)) return;
            if (expected?.Type != JTokenType.String || !LocalReviewPathExists(path))
                throw new CliException("Reviewed input changed. Preview the prefab plan again: " + path);
            using var file = File.OpenRead(ProjectPaths.Full(path));
            if (file.Length > limit) throw new CliException("Review input is too large: " + path);
            using var sha = System.Security.Cryptography.SHA256.Create();
            string actual = BitConverter.ToString(sha.ComputeHash(file)).Replace("-", "").ToLowerInvariant();
            if (!string.Equals(actual, (string)expected, StringComparison.Ordinal))
                throw new CliException("Reviewed input changed. Preview the prefab plan again: " + path);
        }

        static void RequireNewPrefab(string path)
        {
            if (LocalReviewPathExists(path) || LocalReviewPathExists(path + ".meta") ||
                !string.IsNullOrEmpty(AssetDatabase.AssetPathToGUID(path, AssetPathToGUIDOptions.OnlyExistingAssets)))
                throw new CliException("An output prefab already exists. Move it in Unity or choose a different source name: " + path);
        }

        [CliCommand("destructible_build",
            Description = "Make an intact + fractured prefab pair from two models: chunks get convex MeshColliders and Rigidbodies (masses from the studio's volume table), the intact prefab the physics-fx kit's Destructible component.")]
        public static object Destructible(JObject args) => BuildDestructible(args, false);

        static object BuildDestructible(JObject args, bool requireNew)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode first");
            string name = CliArgs.RequireStr(args, "name");
            foreach (char ch in name)
            {
                if (!(char.IsLetterOrDigit(ch) || ch == '_' || ch == '-')) throw new CliException("name may only contain letters, digits, _ and -");
            }
            string intactPath = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "intact"));
            string fracturedPath = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "fractured"));
            GameObject intactSrc = AssetDatabase.LoadAssetAtPath<GameObject>(intactPath);
            GameObject fracturedSrc = AssetDatabase.LoadAssetAtPath<GameObject>(fracturedPath);
            if (intactSrc == null) throw new CliException("intact model/prefab not found: " + intactPath);
            if (fracturedSrc == null) throw new CliException("fractured model not found: " + fracturedPath + " (run fracture_mesh, then accept the FBX in review)");
            if (requireNew)
            {
                foreach (string input in new[] { intactPath, fracturedPath })
                {
                    var importer = AssetImporter.GetAtPath(input);
                    if (importer == null || EditorUtility.IsDirty(importer))
                        throw new CliException("Finish importing or save import settings in Unity, then preview again: " + input);
                }
            }
            Type destructibleType;
            try { destructibleType = TypeResolver.ComponentType("Game.Starter.PhysicsFx.Destructible"); }
            catch (CliException) { throw new CliException("the Destructible component is missing — " + KitHint); }

            string outDir = ProjectPaths.NormalizeAssetPath(CliArgs.Str(args, "outDir", "Assets/_Project/Prefabs/Destructibles"));
            string frPath = outDir + "/" + name + "_Fractured.prefab";
            string itPath = outDir + "/" + name + ".prefab";
            if (requireNew)
            {
                RequireNewPrefab(frPath);
                RequireNewPrefab(itPath);
            }
            var masses = new Dictionary<string, float>(StringComparer.Ordinal);
            if (args["chunkMasses"] is JArray cm)
            {
                foreach (JToken t in cm)
                {
                    if (t is JObject o) masses[CliArgs.Str(o, "name", "")] = (float)JUtil.Double(o["mass"], 1);
                }
            }
            float defaultMass = Mathf.Max(0.001f, CliArgs.Float(args, "defaultChunkMass", 0.5f));

            if (requireNew && masses.Count > 0)
            {
                var meshNames = new HashSet<string>(StringComparer.Ordinal);
                int count = 0;
                foreach (var mesh in fracturedSrc.GetComponentsInChildren<MeshFilter>(true))
                {
                    if (mesh.sharedMesh == null) continue;
                    meshNames.Add(mesh.gameObject.name);
                    count++;
                }
                if (count != meshNames.Count || !meshNames.SetEquals(masses.Keys))
                    throw new CliException("Imported mesh chunks differ from the reviewed metadata. Review the exact fractured FBX and its matching sidecar.");
            }
            AssetFolders.Ensure(outDir);

            // fractured prefab: every mesh chunk gets a convex collider + rigidbody
            GameObject fr = UnityEngine.Object.Instantiate(fracturedSrc);
            fr.name = name + "_Fractured";
            int chunks = 0;
            float total = 0f;
            bool attemptedFractured = false, attemptedIntact = false;
            try
            {
                foreach (MeshFilter mf in fr.GetComponentsInChildren<MeshFilter>(true))
                {
                    if (mf.sharedMesh == null) continue;
                    GameObject g = mf.gameObject;
                    MeshCollider mc = g.GetComponent<MeshCollider>();
                    if (mc == null) mc = g.AddComponent<MeshCollider>();
                    mc.sharedMesh = mf.sharedMesh;
                    mc.convex = true;
                    Rigidbody rb = g.GetComponent<Rigidbody>();
                    if (rb == null) rb = g.AddComponent<Rigidbody>();
                    rb.mass = masses.TryGetValue(g.name, out float m) ? Mathf.Max(0.001f, m) : defaultMass;
                    rb.collisionDetectionMode = CollisionDetectionMode.ContinuousSpeculative;
                    total += rb.mass;
                    chunks++;
                }
                if (chunks < 2) throw new CliException("the fractured model has " + chunks + " mesh chunk(s); fracture it into 2+ pieces first");
                attemptedFractured = true;
                GameObject frPrefab = PrefabUtility.SaveAsPrefabAsset(fr, frPath, out bool okF);
                if (!okF || frPrefab == null) throw new CliException("could not save " + frPath);

                // intact prefab: collider + rigidbody + Destructible pointing at the fractured prefab
                GameObject it = UnityEngine.Object.Instantiate(intactSrc);
                it.name = name;
                try
                {
                    if (it.GetComponentInChildren<Collider>(true) == null)
                    {
                        MeshFilter imf = it.GetComponentInChildren<MeshFilter>(true);
                        if (imf != null && imf.sharedMesh != null)
                        {
                            MeshCollider imc = imf.gameObject.AddComponent<MeshCollider>();
                            imc.sharedMesh = imf.sharedMesh;
                            imc.convex = true;
                        }
                        else it.AddComponent<BoxCollider>();
                    }
                    if (CliArgs.Bool(args, "intactRigidbody", true) && it.GetComponent<Rigidbody>() == null)
                    {
                        Rigidbody irb = it.AddComponent<Rigidbody>();
                        irb.mass = Mathf.Max(0.01f, CliArgs.Float(args, "intactMass", total));
                    }
                    Component d = it.GetComponent(destructibleType);
                    if (d == null) d = it.AddComponent(destructibleType);
                    var so = new SerializedObject(d);
                    void Set(string prop, float v)
                    {
                        SerializedProperty p = so.FindProperty(prop);
                        if (p != null) p.floatValue = v;
                    }
                    SerializedProperty fp = so.FindProperty("fracturedPrefab");
                    if (fp == null) throw new CliException("Destructible has no 'fracturedPrefab' field — update the physics-fx kit");
                    fp.objectReferenceValue = frPrefab;
                    Set("health", CliArgs.Float(args, "health", 50f));
                    Set("impactSpeed", CliArgs.Float(args, "impactSpeed", 8f));
                    Set("explosionForce", CliArgs.Float(args, "explosionForce", 250f));
                    Set("explosionRadius", CliArgs.Float(args, "explosionRadius", 2f));
                    Set("chunkLifetime", CliArgs.Float(args, "chunkLifetime", 6f));
                    SerializedProperty pool = so.FindProperty("poolSize");
                    if (pool != null) pool.intValue = Mathf.Clamp(CliArgs.Int(args, "pool", 1), 0, 16);
                    so.ApplyModifiedPropertiesWithoutUndo();
                    attemptedIntact = true;
                    PrefabUtility.SaveAsPrefabAsset(it, itPath, out bool okI);
                    if (!okI) throw new CliException("could not save " + itPath);
                    return new JObject
                    {
                        ["intact"] = itPath,
                        ["fractured"] = frPath,
                        ["chunks"] = chunks,
                        ["chunksMass"] = Math.Round(total, 3),
                        ["assets"] = new JArray(itPath, frPath),
                        ["next"] = "Drop " + name + ".prefab in a scene; it breaks on hard impacts or when something calls Destructible.Damage / Break.",
                    };
                }
                finally
                {
                    UnityEngine.Object.DestroyImmediate(it);
                }
            }
            catch
            {
                if (requireNew)
                {
                    if (attemptedIntact) DeleteIncompletePrefab(itPath);
                    if (attemptedFractured) DeleteIncompletePrefab(frPath);
                }
                throw;
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(fr);
            }
        }

        static void DeleteIncompletePrefab(string path)
        {
            try
            {
                if (File.Exists(ProjectPaths.Full(path)) && !AssetDatabase.DeleteAsset(path))
                    Debug.LogError("Could not remove the incomplete prefab at " + path + ". Inspect it in Unity before retrying.");
            }
            catch (Exception ex)
            {
                Debug.LogError("Could not remove the incomplete prefab at " + path + ": " + ex.Message);
            }
        }
    }
}
