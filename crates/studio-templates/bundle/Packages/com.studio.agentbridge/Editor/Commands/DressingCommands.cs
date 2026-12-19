using System;
using System.Collections.Generic;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.AI;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Scene dressing assistant (0.10.0). <c>dress_scene_probe</c> measures the area to dress —
    /// floor/ceiling heights (ray-casts), walls and door openings (horizontal ray-casts along each
    /// side), host surfaces (tables, shelves…), existing obstacles, a walkable grid from the NavMesh
    /// (or ray-casts + capsule checks when there is no NavMesh) — and lists candidate prefabs with
    /// their bounds, triangle and renderer counts. The studio plans the placements
    /// (studio-core <c>scene_dressing.rs</c>); <c>dress_scene</c> instantiates them under
    /// <c>Dressing_&lt;id&gt;</c> with Undo (or removes / lists dressing groups).
    /// </summary>
    internal static class DressingCommands
    {
        const string GroupPrefix = "Dressing_";
        const int MaxPrefabs = 600;
        const int MaxItems = 600;
        static readonly string[] DefaultSurfaceKeywords = { "table", "desk", "counter", "shelf", "bench", "workbench", "bar" };

        static long revision;

        static DressingCommands()
        {
            ObjectChangeEvents.changesPublished += (ref ObjectChangeEventStream stream) => revision++;
            EditorApplication.projectChanged += () => revision++;
            Undo.undoRedoPerformed += () => revision++;
        }

        static string ActiveScope()
        {
            string document = EditorSceneDocuments.Scope();
            if (string.IsNullOrEmpty(document) || string.IsNullOrEmpty(SceneManager.GetActiveScene().path))
                return "";
            return Hash128.Compute(document + ":" + revision).ToString();
        }

        static JArray V2(float x, float z) => new JArray(Math.Round(x, 3), Math.Round(z, 3));

        static Bounds TargetBounds(Scene scene, JObject args)
        {
            if (args["bounds"] is JObject b && b["min"] is JArray mn && b["max"] is JArray mx && mn.Count >= 3 && mx.Count >= 3)
            {
                if (!string.IsNullOrEmpty(CliArgs.Str(args, "targetId")))
                    throw new CliException("Use the selected room or manual bounds.");
                var min = new Vector3((float)JUtil.Double(mn[0], 0), (float)JUtil.Double(mn[1], 0), (float)JUtil.Double(mn[2], 0));
                var max = new Vector3((float)JUtil.Double(mx[0], 0), (float)JUtil.Double(mx[1], 0), (float)JUtil.Double(mx[2], 0));
                var bounds = new Bounds();
                bounds.SetMinMax(Vector3.Min(min, max), Vector3.Max(min, max));
                return bounds;
            }
            string target = CliArgs.Str(args, "target");
            if (string.IsNullOrEmpty(target)) throw new CliException("pass bounds {min:[x,y,z], max:[x,y,z]} or target (a room object / volume)");
            GameObject go;
            string targetId = CliArgs.Str(args, "targetId");
            if (string.IsNullOrEmpty(targetId))
                go = SceneContainer.ForScene(scene).Find(target);
            else
            {
                if (!GlobalObjectId.TryParse(targetId, out var id) ||
                    !(GlobalObjectId.GlobalObjectIdentifierToObjectSlow(id) is GameObject exact) ||
                    exact.scene != scene || exact.name != target)
                    throw new CliException("The selected room changed. Select it again in the active scene.");
                go = exact;
            }
            bool found = false;
            Bounds result = new Bounds(go.transform.position, Vector3.zero);
            foreach (Collider c in go.GetComponentsInChildren<Collider>(false))
            {
                if (!found) { result = c.bounds; found = true; } else result.Encapsulate(c.bounds);
            }
            foreach (Renderer r in go.GetComponentsInChildren<Renderer>(false))
            {
                if (!found) { result = r.bounds; found = true; } else result.Encapsulate(r.bounds);
            }
            if (!found) throw new CliException("'" + target + "' has no colliders or renderers to take bounds from");
            return result;
        }

        static bool IsDressing(Transform t)
        {
            for (Transform p = t; p != null; p = p.parent)
            {
                if (p.parent == null && p.name.StartsWith(GroupPrefix, StringComparison.Ordinal)) return true;
            }
            return false;
        }

        static bool Hit(Vector3 origin, Vector3 dir, float dist, out RaycastHit hit)
        {
            return Physics.Raycast(origin, dir, out hit, dist, Physics.DefaultRaycastLayers, QueryTriggerInteraction.Ignore);
        }

        // ------------------------------------------------------------------ probe

        [CliCommand("dress_scene_probe",
            Description = "Measure an area to dress: floor/ceiling, walls, door openings, host surfaces, obstacles, a NavMesh walkable grid, and candidate prefabs with bounds / triangles / renderers.")]
        public static object Probe(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode before probing for scene dressing");
            Scene scene = LightingCommands.ResolveScene(args);
            Bounds b = TargetBounds(scene, args);
            float cell = Mathf.Clamp(CliArgs.Float(args, "cell", 0.5f), 0.1f, 4f);
            Physics.SyncTransforms();

            // floor & ceiling at the centre
            Vector3 c = b.center;
            float floorY = b.min.y;
            if (Hit(new Vector3(c.x, b.max.y + 0.5f, c.z), Vector3.down, b.size.y + 3f, out RaycastHit fh)) floorY = fh.point.y;
            float? ceilingY = null;
            if (Hit(new Vector3(c.x, floorY + 0.5f, c.z), Vector3.up, Mathf.Max(b.size.y, 2f) + 5f, out RaycastHit ch)) ceilingY = ch.point.y;

            // walls: shrink each side to the nearest hit, then scan for openings along it
            float probeY = floorY + 1.1f;
            float minX = b.min.x, maxX = b.max.x, minZ = b.min.z, maxZ = b.max.z;
            Vector3 mid = new Vector3(c.x, probeY, c.z);
            float reachX = b.extents.x + 0.5f, reachZ = b.extents.z + 0.5f;
            bool wallW = Hit(mid, Vector3.left, reachX, out RaycastHit hw);
            bool wallE = Hit(mid, Vector3.right, reachX, out RaycastHit he);
            bool wallS = Hit(mid, Vector3.back, reachZ, out RaycastHit hs);
            bool wallN = Hit(mid, Vector3.forward, reachZ, out RaycastHit hn);
            if (wallW) minX = Mathf.Max(minX, hw.point.x);
            if (wallE) maxX = Mathf.Min(maxX, he.point.x);
            if (wallS) minZ = Mathf.Max(minZ, hs.point.z);
            if (wallN) maxZ = Mathf.Min(maxZ, hn.point.z);
            if (maxX - minX < 0.5f || maxZ - minZ < 0.5f) throw new CliException("the area is smaller than 0.5 m on a side after ray-casting to its walls");

            var walls = new JArray();
            var doors = new JArray();
            var sides = new[]
            {
                // a, b, inward normal, outward direction
                new { a = new Vector2(minX, minZ), b = new Vector2(maxX, minZ), n = new Vector2(0, 1), o = Vector3.back },
                new { a = new Vector2(maxX, minZ), b = new Vector2(maxX, maxZ), n = new Vector2(-1, 0), o = Vector3.right },
                new { a = new Vector2(maxX, maxZ), b = new Vector2(minX, maxZ), n = new Vector2(0, -1), o = Vector3.forward },
                new { a = new Vector2(minX, maxZ), b = new Vector2(minX, minZ), n = new Vector2(1, 0), o = Vector3.left },
            };
            int solidSides = 0;
            foreach (var s in sides)
            {
                walls.Add(new JObject { ["a"] = V2(s.a.x, s.a.y), ["b"] = V2(s.b.x, s.b.y), ["normal"] = new JArray(s.n.x, s.n.y) });
                float len = Vector2.Distance(s.a, s.b);
                int samples = Mathf.Max(2, Mathf.CeilToInt(len / 0.5f));
                bool anySolid = false;
                int runStart = -1;
                var open = new bool[samples];
                for (int i = 0; i < samples; i++)
                {
                    float t = (i + 0.5f) / samples;
                    Vector2 p = Vector2.Lerp(s.a, s.b, t) + s.n * 0.3f;
                    open[i] = !Hit(new Vector3(p.x, probeY, p.y), s.o, 0.9f, out RaycastHit _);
                    if (!open[i]) anySolid = true;
                }
                if (!anySolid) continue; // an open edge (clearing, open-plan): no wall, no door
                solidSides++;
                for (int i = 0; i <= samples; i++)
                {
                    bool o = i < samples && open[i];
                    if (o && runStart < 0) runStart = i;
                    if (!o && runStart >= 0)
                    {
                        float width = (i - runStart) * len / samples;
                        if (width >= 0.8f)
                        {
                            float tMid = (runStart + i) * 0.5f / samples;
                            Vector2 p = Vector2.Lerp(s.a, s.b, tMid);
                            doors.Add(new JObject { ["center"] = V2(p.x, p.y), ["width"] = Math.Round(width, 3) });
                        }
                        runStart = -1;
                    }
                }
            }
            // named doors inside the area count too
            var keywords = new List<string>(DefaultSurfaceKeywords);
            string[] extra = CliArgs.StrArray(args, "surfaceKeywords");
            if (extra != null && extra.Length > 0) keywords = new List<string>(extra);

            var surfaces = new JArray();
            var obstacles = new JArray();
            var inner = new Bounds();
            inner.SetMinMax(new Vector3(minX, floorY - 0.2f, minZ), new Vector3(maxX, (ceilingY ?? b.max.y) + 0.2f, maxZ));
            float roomFoot = Mathf.Min(maxX - minX, maxZ - minZ);
            foreach (GameObject root in scene.GetRootGameObjects())
            {
                foreach (Renderer r in root.GetComponentsInChildren<Renderer>(false))
                {
                    if (!r.enabled || IsDressing(r.transform)) continue;
                    Bounds rb = r.bounds;
                    if (!inner.Intersects(rb)) continue;
                    string lower = r.name.ToLowerInvariant();
                    if (lower.Contains("door"))
                    {
                        doors.Add(new JObject { ["center"] = V2(rb.center.x, rb.center.z), ["width"] = Math.Round(Mathf.Max(rb.size.x, rb.size.z), 3) });
                        continue;
                    }
                    // floors, walls and ceilings are part of the room, not obstacles
                    if (rb.size.y < 0.05f || Mathf.Max(rb.size.x, rb.size.z) > roomFoot * 0.8f) continue;
                    if (rb.min.y > floorY + 1.8f) continue; // hanging above head height
                    bool isSurface = false;
                    foreach (string k in keywords)
                    {
                        if (!string.IsNullOrEmpty(k) && lower.Contains(k.ToLowerInvariant())) { isSurface = true; break; }
                    }
                    if (isSurface)
                    {
                        surfaces.Add(new JObject
                        {
                            ["name"] = r.name,
                            ["center"] = new JArray(Math.Round(rb.center.x, 3), Math.Round(rb.max.y, 3), Math.Round(rb.center.z, 3)),
                            ["size"] = new JArray(Math.Round(rb.size.x, 3), Math.Round(rb.size.z, 3)),
                            ["yaw"] = 0,
                        });
                    }
                    obstacles.Add(new JObject { ["x"] = Math.Round(rb.center.x, 3), ["z"] = Math.Round(rb.center.z, 3), ["radius"] = Math.Round(Mathf.Max(rb.extents.x, rb.extents.z), 3) });
                }
            }

            // walkable grid: NavMesh samples when the scene has a NavMesh, else ray-casts + capsule checks
            NavMeshTriangulation tri = NavMesh.CalculateTriangulation();
            bool hasNav = tri.vertices != null && tri.vertices.Length > 0;
            int cols = Mathf.Clamp(Mathf.CeilToInt((maxX - minX) / cell), 1, 500);
            int rows = Mathf.Clamp(Mathf.CeilToInt((maxZ - minZ) / cell), 1, 500);
            var sb = new System.Text.StringBuilder(cols * rows);
            int walkable = 0;
            for (int rr = 0; rr < rows; rr++)
            {
                for (int cc = 0; cc < cols; cc++)
                {
                    var p = new Vector3(minX + (cc + 0.5f) * cell, floorY, minZ + (rr + 0.5f) * cell);
                    bool ok;
                    if (hasNav)
                    {
                        ok = NavMesh.SamplePosition(p, out NavMeshHit nh, Mathf.Max(cell * 0.75f, 0.3f), NavMesh.AllAreas) && Mathf.Abs(nh.position.y - floorY) < 0.5f;
                    }
                    else
                    {
                        ok = Hit(p + Vector3.up * 1.5f, Vector3.down, 2.5f, out RaycastHit gh) && Mathf.Abs(gh.point.y - floorY) < 0.5f && Vector3.Angle(gh.normal, Vector3.up) < 35f
                             && !Physics.CheckCapsule(p + Vector3.up * 0.3f, p + Vector3.up * 1.6f, cell * 0.35f, Physics.DefaultRaycastLayers, QueryTriggerInteraction.Ignore);
                    }
                    if (ok) walkable++;
                    sb.Append(ok ? '1' : '0');
                }
            }

            // candidate prefabs (filtered by keywords when given)
            string[] folders = CliArgs.StrArray(args, "prefabFolders");
            if (folders == null || folders.Length == 0) folders = new[] { "Assets" };
            string[] want = CliArgs.StrArray(args, "keywords") ?? new string[0];
            int maxPrefabs = Mathf.Clamp(CliArgs.Int(args, "maxPrefabs", 300), 1, MaxPrefabs);
            var prefabs = new JArray();
            foreach (string guid in AssetDatabase.FindAssets("t:Prefab", folders))
            {
                if (prefabs.Count >= maxPrefabs) break;
                string path = AssetDatabase.GUIDToAssetPath(guid);
                if (string.IsNullOrEmpty(path) || path.StartsWith("Packages/", StringComparison.Ordinal)) continue;
                GameObject prefab = AssetDatabase.LoadAssetAtPath<GameObject>(path);
                if (prefab == null) continue;
                string[] labels = AssetDatabase.GetLabels(prefab);
                if (want.Length > 0)
                {
                    string hay = (path + " " + string.Join(" ", labels)).ToLowerInvariant();
                    bool any = false;
                    foreach (string w in want)
                    {
                        if (!string.IsNullOrEmpty(w) && hay.Contains(w.ToLowerInvariant())) { any = true; break; }
                    }
                    if (!any) continue;
                }
                prefabs.Add(PrefabInfo(path, prefab, labels));
            }

            return new JObject
            {
                ["room"] = new JObject
                {
                    ["id"] = CliArgs.Str(args, "id", "area"),
                    ["min"] = V2(minX, minZ),
                    ["max"] = V2(maxX, maxZ),
                    ["floorY"] = Math.Round(floorY, 3),
                    ["ceilingY"] = ceilingY.HasValue ? (JToken)Math.Round(ceilingY.Value, 3) : JValue.CreateNull(),
                    ["walls"] = walls,
                    ["doors"] = doors,
                    ["surfaces"] = surfaces,
                    ["obstacles"] = obstacles,
                    ["walkable"] = new JObject { ["origin"] = V2(minX, minZ), ["cell"] = cell, ["cols"] = cols, ["rows"] = rows, ["cells"] = sb.ToString() },
                },
                ["navMesh"] = hasNav,
                ["walkableCells"] = walkable,
                ["solidSides"] = solidSides,
                ["prefabs"] = prefabs,
                ["scene"] = scene.path,
                ["targetId"] = CliArgs.Str(args, "targetId"),
                ["dressingScope"] = scene == SceneManager.GetActiveScene() ? ActiveScope() : "",
            };
        }

        static JObject PrefabInfo(string path, GameObject prefab, string[] labels)
        {
            long tris = 0;
            int renderers = 0;
            bool have = false;
            var bounds = new Bounds(Vector3.zero, Vector3.zero);
            Matrix4x4 toRoot = prefab.transform.worldToLocalMatrix;
            foreach (Renderer r in prefab.GetComponentsInChildren<Renderer>(true))
            {
                Mesh mesh = null;
                if (r is SkinnedMeshRenderer smr) mesh = smr.sharedMesh;
                else
                {
                    MeshFilter mf = r.GetComponent<MeshFilter>();
                    if (mf != null) mesh = mf.sharedMesh;
                }
                renderers++;
                if (mesh == null) continue;
                for (int s = 0; s < mesh.subMeshCount; s++) tris += mesh.GetIndexCount(s) / 3;
                Matrix4x4 m = toRoot * r.transform.localToWorldMatrix;
                Bounds mb = mesh.bounds;
                for (int i = 0; i < 8; i++)
                {
                    var corner = new Vector3((i & 1) == 0 ? mb.min.x : mb.max.x, (i & 2) == 0 ? mb.min.y : mb.max.y, (i & 4) == 0 ? mb.min.z : mb.max.z);
                    Vector3 w = m.MultiplyPoint3x4(corner);
                    if (!have) { bounds = new Bounds(w, Vector3.zero); have = true; } else bounds.Encapsulate(w);
                }
            }
            Vector3 scale = prefab.transform.localScale;
            Vector3 size = Vector3.Scale(bounds.size, new Vector3(Mathf.Abs(scale.x), Mathf.Abs(scale.y), Mathf.Abs(scale.z)));
            return new JObject
            {
                ["path"] = path,
                ["name"] = prefab.name,
                ["labels"] = new JArray(labels),
                ["size"] = have ? new JArray(Math.Round(size.x, 3), Math.Round(size.y, 3), Math.Round(size.z, 3)) : (JToken)JValue.CreateNull(),
                ["triangles"] = tris,
                ["renderers"] = Mathf.Max(renderers, 1),
            };
        }

        // ------------------------------------------------------------------ apply / remove / list

        [CliCommand("dress_scene_reviewed",
            Description = "Apply or remove a reviewed dressing plan in the same active scene without saving.")]
        public static object DressReviewed(JObject args)
        {
            string action = CliArgs.Str(args, "action");
            if (string.IsNullOrEmpty(CliArgs.Str(args, "expectedDressingScope")) ||
                (action != "apply" && action != "remove"))
                throw new CliException("A reviewed plan and action are required.");
            return Dress(args);
        }

        [CliCommand("dress_scene",
            Description = "Instantiate a scene-dressing plan under Dressing_<id> (Undo-able), remove a dressing group, or list the dressing groups in the scene.")]
        public static object Dress(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode before dressing the scene");
            string action = CliArgs.Str(args, "action", "apply");
            if (action != "apply" && action != "remove" && action != "list")
                throw new CliException("action must be apply, remove or list");

            bool guarded = args.Property("expectedDressingScope") != null;
            var cache = new Dictionary<string, GameObject>(StringComparer.Ordinal);
            JArray items = args["items"] as JArray;
            if (action == "apply" && (items == null || items.Count > MaxItems))
                throw new CliException("items are required, with at most " + MaxItems + " entries");
            if (guarded)
            {
                string scope = ActiveScope();
                if (string.IsNullOrEmpty(scope) || scope != CliArgs.Str(args, "expectedDressingScope") ||
                    args.Property("scenePath") != null || CliArgs.Bool(args, "save", true))
                    throw new CliException("The scene changed. Probe the active scene again before applying the plan.");
                if (action == "apply")
                {
                    if (items.Count == 0) throw new CliException("The reviewed plan has no placements.");
                    foreach (JToken item in items)
                    {
                        if (!(item is JObject entry) || !(entry["position"] is JArray position) ||
                            position.Count != 3 || !Finite(position[0], -float.MaxValue, float.MaxValue) ||
                            !Finite(position[1], -float.MaxValue, float.MaxValue) ||
                            !Finite(position[2], -float.MaxValue, float.MaxValue) ||
                            !Finite(entry["yaw"], -float.MaxValue, float.MaxValue) ||
                            !Finite(entry["scale"], 0.01f, 100f))
                            throw new CliException("A planned transform is invalid. Review the plan again.");
                        string path = ProjectPaths.NormalizeAssetPath(CliArgs.Str(entry, "prefab", ""));
                        if (cache.ContainsKey(path)) continue;
                        GameObject prefab = string.IsNullOrEmpty(path) ? null : AssetDatabase.LoadAssetAtPath<GameObject>(path);
                        if (prefab == null || !PrefabUtility.IsPartOfPrefabAsset(prefab))
                            throw new CliException("A planned prefab is missing. Probe and review the plan again.");
                        cache.Add(path, prefab);
                    }
                }
            }
            Scene scene = LightingCommands.ResolveScene(args);
            if (action == "list")
            {
                var list = new JArray();
                foreach (GameObject root in scene.GetRootGameObjects())
                {
                    if (!root.name.StartsWith(GroupPrefix, StringComparison.Ordinal)) continue;
                    list.Add(new JObject { ["id"] = root.name.Substring(GroupPrefix.Length), ["objects"] = root.GetComponentsInChildren<Transform>(true).Length - 1 });
                }
                return new JObject { ["groups"] = list, ["scene"] = scene.path };
            }
            string id = SafeId(CliArgs.RequireStr(args, "id"));
            string groupName = GroupPrefix + id;
            var previous = new List<GameObject>();
            foreach (GameObject root in scene.GetRootGameObjects())
                if (root.name == groupName) previous.Add(root);
            if (guarded && action == "apply" && previous.Count != 0)
                throw new CliException("That dressing group already exists. Review a new plan to add another group.");
            if (guarded && action == "remove" &&
                (previous.Count != 1 || GroupIdentity(previous[0]) != CliArgs.Str(args, "expectedGroup", "") ||
                    CliArgs.Str(args, "expectedEpoch") != Bridge.Epoch))
                throw new CliException("The applied dressing group no longer matches this Unity session.");
            // Consume the witness before mutating Unity. Both requests cannot
            // replace a group against the same reviewed scene.
            if (guarded) revision++;
            Undo.IncrementCurrentGroup();
            Undo.SetCurrentGroupName(action == "remove" ? "Studio remove dressing" : "Studio scene dressing");
            int undoGroup = Undo.GetCurrentGroup();
            int removed = 0, placed = 0;
            string groupInstance = null;
            var missing = new JArray();
            bool saved;
            try
            {
                if (action == "apply")
                    placed = PlaceItems(scene, groupName, items, cache, missing, out groupInstance);
                foreach (GameObject root in previous)
                {
                    removed += root.GetComponentsInChildren<Transform>(true).Length - 1;
                    Undo.DestroyObjectImmediate(root);
                }
                Undo.CollapseUndoOperations(undoGroup);
                EditorSceneManager.MarkSceneDirty(scene);
                saved = CliArgs.Bool(args, "save", true) && !string.IsNullOrEmpty(scene.path) && EditorSceneManager.SaveScene(scene);
            }
            catch
            {
                if (guarded) Undo.RevertAllDownToGroup(undoGroup);
                throw;
            }
            if (action == "remove")
                return new JObject { ["removed"] = removed, ["scene"] = scene.path, ["group"] = groupName, ["saved"] = saved, ["assets"] = string.IsNullOrEmpty(scene.path) ? new JArray() : new JArray(scene.path) };
            return new JObject
            {
                ["placed"] = placed,
                ["scene"] = scene.path,
                ["groupInstance"] = groupInstance,
                ["epoch"] = Bridge.Epoch,
                ["replaced"] = removed,
                ["missing"] = missing,
                ["group"] = groupName,
                ["saved"] = saved,
                ["undo"] = "Edit > Undo 'Studio scene dressing' removes the whole group; dress_scene {action:\"remove\", id} does the same.",
                ["assets"] = string.IsNullOrEmpty(scene.path) ? new JArray() : new JArray(scene.path),
            };
        }

        static string GroupIdentity(GameObject value)
        {
#if UNITY_6000_5_OR_NEWER
            return value.GetEntityId().ToString();
#else
            return value.GetInstanceID().ToString(System.Globalization.CultureInfo.InvariantCulture);
#endif
        }

        static bool Finite(JToken token, float min, float max)
        {
            if (token == null || (token.Type != JTokenType.Float && token.Type != JTokenType.Integer))
                return false;
            float value = (float)JUtil.Double(token, double.NaN);
            return value >= min && value <= max;
        }

        static int PlaceItems(Scene scene, string name, JArray items, Dictionary<string, GameObject> cache, JArray missing, out string groupInstance)
        {
            var group = new GameObject(name);
            groupInstance = GroupIdentity(group);
            SceneManager.MoveGameObjectToScene(group, scene);
            Undo.RegisterCreatedObjectUndo(group, "Studio scene dressing");
            var sets = new Dictionary<string, Transform>(StringComparer.Ordinal);
            int placed = 0;
            foreach (JToken t in items)
            {
                if (!(t is JObject it)) continue;
                string path = ProjectPaths.NormalizeAssetPath(CliArgs.Str(it, "prefab", ""));
                if (!cache.TryGetValue(path, out GameObject prefab))
                {
                    prefab = string.IsNullOrEmpty(path) ? null : AssetDatabase.LoadAssetAtPath<GameObject>(path);
                    cache[path] = prefab;
                    if (prefab == null) missing.Add(path);
                }
                if (prefab == null) continue;
                string setName = CliArgs.Str(it, "set", "props");
                if (!sets.TryGetValue(setName, out Transform parent))
                {
                    parent = new GameObject(setName).transform;
                    parent.SetParent(group.transform, false);
                    Undo.RegisterCreatedObjectUndo(parent.gameObject, "Studio scene dressing");
                    sets[setName] = parent;
                }
                Vector3 pos = Vector3.zero;
                if (it["position"] is JArray p && p.Count >= 3) pos = new Vector3((float)JUtil.Double(p[0], 0), (float)JUtil.Double(p[1], 0), (float)JUtil.Double(p[2], 0));
                float yaw = (float)JUtil.Double(it["yaw"], 0);
                float scale = Mathf.Clamp((float)JUtil.Double(it["scale"], 1), 0.01f, 100f);
                var go = (GameObject)PrefabUtility.InstantiatePrefab(prefab, scene);
                go.transform.SetParent(parent, true);
                go.transform.SetPositionAndRotation(pos, Quaternion.Euler(0f, yaw, 0f) * prefab.transform.rotation);
                go.transform.localScale = prefab.transform.localScale * scale;
                PrefabUtility.RecordPrefabInstancePropertyModifications(go.transform);
                Undo.RegisterCreatedObjectUndo(go, "Studio scene dressing");
                placed++;
            }
            return placed;
        }

        static string SafeId(string id)
        {
            var sb = new System.Text.StringBuilder();
            foreach (char ch in id)
            {
                if (char.IsLetterOrDigit(ch) || ch == '-' || ch == '_') sb.Append(ch);
                if (sb.Length >= 48) break;
            }
            if (sb.Length == 0) throw new CliException("id must contain letters or digits");
            return sb.ToString();
        }
    }
}
