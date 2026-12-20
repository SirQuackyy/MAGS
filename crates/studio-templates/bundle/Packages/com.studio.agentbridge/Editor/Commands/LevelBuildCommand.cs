using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Reflection;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.AI;
using UnityEngine.SceneManagement;
using UnityEngine.Tilemaps;

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>level_build</c>: instantiate a studio level layout (the levelgen JSON: an ASCII grid in the
    /// blockout legend, optional per-cell floor levels + ramps, markers) as 3D blockout primitives,
    /// ProBuilder meshes (when com.unity.probuilder is installed) or a 2D Tilemap. 3D builds are checked on
    /// a temporary in-memory NavMesh (NavMesh.CalculatePath from the spawn to every marker, removed again);
    /// with AI Navigation (com.unity.ai.navigation) installed a NavMeshSurface is baked and saved too.
    /// ProBuilder and AI Navigation are reached through reflection so the bridge compiles without them.
    /// </summary>
    internal static class LevelBuildCommand
    {
        const int MaxCells = 40000;
        static readonly string[] Kinds = { "floor", "wall", "ramp", "hazard", "spawn", "goal", "enemy", "pickup", "door", "water" };

        const string SceneFolder = "Assets/_Project/Scenes/Levels";
        const string LayoutFolder = "Assets/_Project/Levels";

        sealed class Destination
        {
            public readonly string Assets, Scene, Layout;
            public Destination(string stem)
            {
                Assets = SceneFolder + "/" + stem;
                Scene = Assets + ".unity";
                Layout = LayoutFolder + "/" + stem + ".level.json";
            }
        }

        static Destination CheckNewDestination(JObject args)
        {
            CheckEditorCanBuild();
            string stem = CliArgs.RequireStr(args, "stem");
            if (stem.Length > 100 || !stem.All(c => (c >= 'A' && c <= 'Z') ||
                (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9') || c == '_'))
                throw new CliException("choose a level name with up to 100 letters, numbers or underscores");
            var destination = new Destination(stem);
            foreach (string path in new[] { destination.Scene, destination.Layout, destination.Assets })
                RequireUnusedDestination(path);
            return destination;
        }

        static void CheckEditorCanBuild()
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode)
                throw new CliException("exit Play Mode before building a level");
            for (int i = 0; i < SceneManager.sceneCount; i++)
                if (SceneManager.GetSceneAt(i).isDirty)
                    throw new CliException("save or close unsaved Unity scenes before building a new level");
        }

        static FileAttributes? Attributes(string path)
        {
            try { return File.GetAttributes(path); }
            catch (FileNotFoundException) { return null; }
            catch (DirectoryNotFoundException) { return null; }
        }

        static void RequireUnusedDestination(string assetPath)
        {
            string file = ProjectPaths.Full(assetPath);
            string parent = ProjectPaths.Root;
            string[] parts = assetPath.Split('/');
            foreach (string part in parts.Take(parts.Length - 1))
            {
                parent = Path.Combine(parent, part);
                if (Attributes(parent) is FileAttributes flags &&
                    ((flags & FileAttributes.ReparsePoint) != 0 || (flags & FileAttributes.Directory) == 0))
                    throw new CliException("level destinations must use project folders without links");
            }
            if (Attributes(file).HasValue || Attributes(file + ".meta").HasValue
                || !string.IsNullOrEmpty(AssetDatabase.AssetPathToGUID(assetPath, AssetPathToGUIDOptions.OnlyExistingAssets)))
                throw new CliException(assetPath + " already exists. Choose a new level name to keep both builds.");
        }

        // A native filesystem write can create a folder before Unity indexes it.
        // Register those parents before asking Unity to create an exact new child.
        static void PrepareLevelFolder(string path)
        {
            if (AssetDatabase.IsValidFolder(path)) return;
            int slash = path.LastIndexOf('/');
            string parent = path.Substring(0, slash);
            PrepareLevelFolder(parent);
            if (Directory.Exists(ProjectPaths.Full(path)))
            {
                AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceSynchronousImport);
                if (AssetDatabase.IsValidFolder(path)) return;
                throw new CliException("Unity could not register level folder " + path);
            }
            RequireUnusedDestination(path);
            string guid = AssetDatabase.CreateFolder(parent, path.Substring(slash + 1));
            if (string.IsNullOrEmpty(guid) || AssetDatabase.GUIDToAssetPath(guid) != path ||
                !AssetDatabase.IsValidFolder(path))
                throw new CliException("Unity could not create the exact level folder " + path);
        }

        [CliCommand("level_new_destination", Description = "Check the unused destinations for a new level scene and layout.")]
        public static object NewDestination(JObject args)
        {
            var destination = CheckNewDestination(args);
            return new { editorEpoch = Bridge.Epoch, scene = destination.Scene, layout = destination.Layout };
        }

        [CliCommand("level_build_new", Description = "Build a new level scene and save its exact reviewed layout in the attached Unity Editor.")]
        public static object BuildNew(JObject args) => BuildNew(args, false);

        [CliCommand("vehicle_track_build_new", Description = "Save a reviewed vehicle track in a new test scene without changing the build list.")]
        public static object BuildTrack(JObject args) => BuildNew(args, true);

        static object BuildNew(JObject args, bool testTrack)
        {
            if (CliArgs.Str(args, "editorEpoch") != Bridge.Epoch)
                throw new CliException("Unity reconnected. Review the level destination and try again.");
            var destination = CheckNewDestination(args);
            var layout = args["layout"] as JObject ?? throw new CliException("layout (object) is required");
            byte[] bytes = Encoding.UTF8.GetBytes(layout.ToString(Newtonsoft.Json.Formatting.Indented) + "\n");
            if (bytes.Length > 1024 * 1024)
                throw new CliException("layout exceeds the 1 MiB saved level limit");
            using var sha = SHA256.Create();
            string digest = BitConverter.ToString(sha.ComputeHash(bytes)).Replace("-", "").ToLowerInvariant();
            var buildArgs = new JObject
            {
                ["layout"] = layout.DeepClone(),
                ["mode"] = testTrack ? "blockout" : CliArgs.Str(args, "mode", "blockout"),
                ["name"] = testTrack ? "TestTrack" : "Level",
                ["scenePath"] = destination.Scene,
                ["replace"] = false,
                ["force"] = false,
                ["addToBuild"] = !testTrack,
                ["bakeNavMesh"] = !testTrack,
            };
            if (testTrack)
            {
                buildArgs["cellSize"] = TrackDimension(args, "cellSize", 0.1f, 100f);
                buildArgs["stepHeight"] = TrackDimension(args, "stepHeight", 0.05f, 50f);
                buildArgs["wallHeight"] = TrackDimension(args, "wallHeight", 0.1f, 100f);
            }
            var result = Build(buildArgs, destination);
            if ((string)result["scene"] != destination.Scene || (bool?)result["saved"] != true)
                throw new CliException("Unity did not save the new level scene. Inspect the current scene before retrying.");
            try
            {
                PublishLayout(destination.Layout, bytes);
                result["layout"] = destination.Layout;
                result["layoutSha256"] = digest;
            }
            catch (Exception error) when (error is IOException || error is UnauthorizedAccessException || error is CliException)
            {
                result["layoutError"] = error.Message;
            }
            return result;
        }

        static float TrackDimension(JObject args, string key, float min, float max)
        {
            float value = CliArgs.Float(args, key, float.NaN);
            if (float.IsNaN(value) || value < min || value > max)
                throw new CliException("invalid vehicle track dimension: " + key);
            return value;
        }

        static void PublishLayout(string path, byte[] bytes)
        {
            RequireUnusedDestination(path);
            string folder = Path.GetDirectoryName(path).Replace('\\', '/');
            AssetFolders.Ensure(folder);
            string destination = ProjectPaths.Full(path);
            string staged = Path.Combine(Path.GetDirectoryName(destination), "." + Guid.NewGuid().ToString("N") + ".tmp");
            try
            {
                using (var file = new FileStream(staged, FileMode.CreateNew, FileAccess.Write, FileShare.None))
                    file.Write(bytes, 0, bytes.Length);
                File.Move(staged, destination);
            }
            finally
            {
                if (File.Exists(staged)) File.Delete(staged);
            }
            AssetDatabase.ImportAsset(path);
        }

        [CliCommand("level_build", Description = "Build a generated level layout as 3D blockout/ProBuilder geometry or a 2D Tilemap and check marker reachability on a temporary NavMesh.")]
        public static object Run(JObject args) => Build(args, null);

        static JObject Build(JObject args, Destination destination)
        {
            if (!(args["layout"] is JObject layoutJson)) throw new CliException("layout (object) is required");
            LevelLayout layout = LevelLayout.Parse(layoutJson);
            string mode = (CliArgs.Str(args, "mode", "blockout") ?? "blockout").ToLowerInvariant();
            if (mode != "blockout" && mode != "tilemap" && mode != "probuilder")
                throw new CliException("mode must be blockout, tilemap or probuilder");
            var opts = new BuildOptions
            {
                Mode = mode,
                CellSize = Mathf.Clamp(CliArgs.Float(args, "cellSize", mode == "tilemap" ? 1f : 2f), 0.1f, 100f),
                StepHeight = Mathf.Clamp(CliArgs.Float(args, "stepHeight", 1f), 0.05f, 50f),
                WallHeight = Mathf.Clamp(CliArgs.Float(args, "wallHeight", 3f), 0.1f, 100f),
                RootName = CliArgs.Str(args, "name", "Level"),
            };
            if (string.IsNullOrWhiteSpace(opts.RootName)) opts.RootName = "Level";
            if (args["tileMap"] is JObject map)
            {
                foreach (KeyValuePair<string, JToken> kv in map)
                    opts.TileMap[NormalizeKey(kv.Key)] = ProjectPaths.NormalizeAssetPath((string)kv.Value ?? "");
            }
            var warnings = new JArray();

            if (destination != null)
            {
                PrepareLevelFolder(SceneFolder);
                PrepareLevelFolder(LayoutFolder);
                RequireUnusedDestination(destination.Assets);
                PrepareLevelFolder(destination.Assets);
                // Asset import callbacks may have changed the editor or claimed either output.
                CheckEditorCanBuild();
                RequireUnusedDestination(destination.Scene);
                RequireUnusedDestination(destination.Layout);
            }

            // target scene: the active one, or open/create scenePath
            string scenePath = CliArgs.Str(args, "scenePath");
            bool createdScene = false;
            if (!string.IsNullOrEmpty(scenePath))
            {
                scenePath = ProjectPaths.NormalizeAssetPath(scenePath);
                if (!scenePath.EndsWith(".unity", StringComparison.OrdinalIgnoreCase)) throw new CliException("scenePath must end with .unity");
                for (int i = 0; i < SceneManager.sceneCount; i++)
                {
                    Scene open = SceneManager.GetSceneAt(i);
                    if (open.isDirty && open.path != scenePath && !CliArgs.Bool(args, "force", false))
                        throw new CliException($"scene '{(string.IsNullOrEmpty(open.path) ? open.name : open.path)}' has unsaved changes; save it first or pass force:true to discard them");
                }
                if (File.Exists(ProjectPaths.Full(scenePath)))
                {
                    if (destination != null)
                        throw new CliException(scenePath + " already exists. Review the destination before trying again.");
                    if (SceneManager.GetActiveScene().path != scenePath) EditorSceneManager.OpenScene(scenePath, OpenSceneMode.Single);
                }
                else
                {
                    EditorSceneManager.NewScene(NewSceneSetup.DefaultGameObjects, NewSceneMode.Single);
                    createdScene = true;
                }
            }

            Transform existing = FindRoot(opts.RootName);
            if (existing != null)
            {
                if (!CliArgs.Bool(args, "replace", true)) throw new CliException($"'{opts.RootName}' already exists; pass replace:true or a different name");
                Undo.DestroyObjectImmediate(existing.gameObject);
            }

            var settings = new BlockoutBuilder.Settings { CellSize = opts.Mode == "tilemap" ? 1f : opts.CellSize, WallHeight = opts.WallHeight, Mode2D = opts.Mode == "tilemap", RootName = opts.RootName };
            if (destination != null) settings.AssetFolder = destination.Assets;
            Built built = opts.Mode == "tilemap" ? BuildTilemap(layout, opts, settings, warnings) : Build3D(layout, opts, settings, warnings);
            Undo.RegisterCreatedObjectUndo(built.Root, "Level build");
            Selection.activeGameObject = built.Root;
            Scene scene = built.Root.scene;
            if (createdScene) FrameCamera(layout, opts);

            JObject navmesh;
            if (opts.Mode == "tilemap") navmesh = new JObject { ["checked"] = false, ["reason"] = "2D tilemap: reachability comes from the studio's grid validator" };
            else navmesh = CheckNavMesh(layout, opts, built);

            JObject bake = null;
            if (opts.Mode != "tilemap" && CliArgs.Bool(args, "bakeNavMesh", true))
            {
                if (createdScene && destination == null) SaveNewScene(scene, scenePath);
                bake = BakeSurface(built, scene, warnings, destination?.Assets);
            }

            EditorSceneManager.MarkSceneDirty(scene);
            bool saved = false;
            if (CliArgs.Bool(args, "save", true))
            {
                if (createdScene && string.IsNullOrEmpty(scene.path))
                {
                    if (destination != null) RequireUnusedDestination(scenePath);
                    SaveNewScene(scene, scenePath);
                    saved = true;
                }
                else if (!string.IsNullOrEmpty(scene.path))
                    saved = EditorSceneManager.SaveScene(scene);
            }
            if (!string.IsNullOrEmpty(scenePath) && CliArgs.Bool(args, "addToBuild", true) && !string.IsNullOrEmpty(scene.path))
            {
                List<EditorBuildSettingsScene> scenes = EditorBuildSettings.scenes.ToList();
                if (!scenes.Any(s => s.path == scene.path))
                {
                    scenes.Add(new EditorBuildSettingsScene(scene.path, true));
                    EditorBuildSettings.scenes = scenes.ToArray();
                }
            }
            if (!string.IsNullOrEmpty(scene.path)) built.Assets.Add(scene.path);

            var counts = new JObject();
            foreach (KeyValuePair<string, int> kv in built.Counts) counts[kv.Key] = kv.Value;
            return new JObject
            {
                ["root"] = StudioRequests.HierarchyPath(built.Root.transform),
                ["mode"] = opts.Mode,
                ["usedProBuilder"] = built.UsedProBuilder,
                ["rows"] = layout.Height,
                ["columns"] = layout.Width,
                ["objects"] = built.Objects,
                ["counts"] = counts,
                ["spawn"] = built.Spawn.HasValue ? new JArray(built.Spawn.Value.x, built.Spawn.Value.y, built.Spawn.Value.z) : null,
                ["navmesh"] = navmesh,
                ["bake"] = bake,
                ["scene"] = scene.path,
                ["saved"] = saved,
                ["assets"] = new JArray(built.Assets.Distinct().Cast<object>().ToArray()),
                ["warnings"] = warnings,
            };
        }

        // ------------------------------------------------------------------ helpers

        internal sealed class BuildOptions
        {
            public string Mode = "blockout";
            public float CellSize = 2f;
            public float StepHeight = 1f;
            public float WallHeight = 3f;
            public string RootName = "Level";
            public readonly Dictionary<string, string> TileMap = new Dictionary<string, string>();
        }

        internal sealed class Built
        {
            public GameObject Root;
            public int Objects;
            public bool UsedProBuilder;
            public Vector3? Spawn;
            public readonly List<GameObject> Blocks = new List<GameObject>();
            public readonly Dictionary<string, int> Counts = new Dictionary<string, int>();
            public readonly List<string> Assets = new List<string>();

            public void Count(string kind)
            {
                Counts.TryGetValue(kind, out int n);
                Counts[kind] = n + 1;
                Objects++;
            }
        }

        static string NormalizeKey(string key)
        {
            string k = key.Length == 1 ? KindOf(key[0]) : (key ?? "").Trim().ToLowerInvariant();
            if (Array.IndexOf(Kinds, k) < 0) throw new CliException("tileMap key '" + key + "' must be one of " + string.Join(", ", Kinds) + " (or its grid character)");
            return k;
        }

        internal static string KindOf(char c)
        {
            switch (c)
            {
                case '#': return "wall";
                case '.':
                case '_': return "floor";
                case '/': return "ramp";
                case 'S': return "spawn";
                case 'G':
                case 'X': return "goal";
                case 'E': return "enemy";
                case 'P':
                case 'C': return "pickup";
                case '^':
                case 'H': return "hazard";
                case 'D': return "door";
                case '~': return "water";
                default: return "empty";
            }
        }

        static bool IsMarker(string k) => k == "spawn" || k == "goal" || k == "enemy" || k == "pickup";

        static bool IsWall(LevelLayout l, int x, int y) => x >= 0 && y >= 0 && x < l.Width && y < l.Height && KindOf(l.At(x, y)) == "wall";

        /// <summary>Water volumes: trigger colliders, so the NavMesh check and players treat them as not walkable.</summary>
        static void MakeTrigger(GameObject go)
        {
            foreach (Collider c in go.GetComponents<Collider>())
            {
                if (c is MeshCollider mc) mc.convex = true;
                c.isTrigger = true;
            }
        }

        static string Capitalize(string s) => string.IsNullOrEmpty(s) ? s : char.ToUpperInvariant(s[0]) + s.Substring(1);

        static Transform FindRoot(string name)
        {
            foreach (GameObject go in SceneManager.GetActiveScene().GetRootGameObjects())
            {
                if (go.name == name) return go.transform;
            }
            return null;
        }

        static void SaveNewScene(Scene scene, string scenePath)
        {
            if (!string.IsNullOrEmpty(scene.path) || string.IsNullOrEmpty(scenePath)) return;
            string dir = Path.GetDirectoryName(scenePath)?.Replace('\\', '/');
            if (!string.IsNullOrEmpty(dir)) AssetFolders.Ensure(dir);
            if (!EditorSceneManager.SaveScene(scene, scenePath)) throw new CliException("failed to save " + scenePath);
        }

        static Material Mat(string type, BlockoutBuilder.Settings s, Built b)
        {
            b.Assets.Add(BlockoutBuilder.MaterialPath(type, s));
            return BlockoutBuilder.MaterialFor(type, s);
        }

        static Vector3 CellCenter(LevelLayout l, BuildOptions o, int x, int y, int level)
        {
            return new Vector3((x + 0.5f) * o.CellSize, level * o.StepHeight, (l.Height - 1 - y + 0.5f) * o.CellSize);
        }

        static GameObject LoadPrefab(BuildOptions o, string kind)
        {
            if (!o.TileMap.TryGetValue(kind, out string path)) return null;
            if (!path.EndsWith(".prefab", StringComparison.OrdinalIgnoreCase)) return null;
            var prefab = AssetDatabase.LoadAssetAtPath<GameObject>(path);
            if (prefab == null) throw new CliException("tileMap." + kind + ": no prefab at " + path);
            return prefab;
        }

        static GameObject Place(GameObject prefab, Transform parent, Vector3 localPos)
        {
            var go = (GameObject)PrefabUtility.InstantiatePrefab(prefab);
            go.transform.SetParent(parent, false);
            go.transform.localPosition = localPos;
            return go;
        }

        // ------------------------------------------------------------------ 3D

        static Built Build3D(LevelLayout l, BuildOptions o, BlockoutBuilder.Settings s, JArray warnings)
        {
            var b = new Built { Root = new GameObject(o.RootName) };
            bool pb = o.Mode == "probuilder";
            if (pb && !ProBuilderShim.Available)
            {
                warnings.Add("ProBuilder (com.unity.probuilder) is not installed or its ShapeGenerator.GenerateCube API was not found; built primitives instead");
                pb = false;
            }
            b.UsedProBuilder = pb;
            float cs = o.CellSize;
            int rows = l.Height;
            var prefabs = new Dictionary<string, GameObject>();
            foreach (string k in Kinds) prefabs[k] = LoadPrefab(o, k);

            for (int y = 0; y < rows; y++)
            {
                int x = 0;
                while (x < l.Width)
                {
                    if (!BlockKey(l, o, x, y, out string tile, out float top))
                    {
                        x++;
                        continue;
                    }
                    if (prefabs[tile] != null)
                    {
                        // modular kit piece per cell (sized for the grid by the artist)
                        GameObject piece = Place(prefabs[tile], b.Root.transform, CellCenter(l, o, x, y, tile == "wall" ? 0 : l.Level(x, y)));
                        b.Blocks.Add(piece);
                        b.Count(tile);
                        x++;
                        continue;
                    }
                    int start = x;
                    while (x < l.Width && BlockKey(l, o, x, y, out string t2, out float top2) && t2 == tile && Mathf.Approximately(top2, top)) x++;
                    int run = x - start;
                    float bottom = tile == "wall" ? 0f : tile == "water" ? top - 1f : -0.2f;
                    var size = new Vector3(run * cs, Mathf.Max(0.05f, top - bottom), cs);
                    var center = new Vector3((start + run * 0.5f) * cs, (top + bottom) * 0.5f, (rows - 1 - y + 0.5f) * cs);
                    GameObject go = CreateBlock(b, Capitalize(tile) + (run > 1 ? "_x" + run : ""), center, size, Quaternion.identity, Mat(tile, s, b), pb);
                    if (tile == "water") MakeTrigger(go);
                    if (tile == "hazard")
                    {
                        var trigger = new GameObject("HazardVolume");
                        trigger.transform.SetParent(go.transform, false);
                        trigger.transform.localPosition = new Vector3(0, 0.5f + 0.25f / Mathf.Max(0.01f, size.y), 0);
                        var box = trigger.AddComponent<BoxCollider>();
                        box.isTrigger = true;
                        box.size = new Vector3(1, 0.5f / Mathf.Max(0.01f, size.y), 1);
                    }
                    b.Count(tile);
                }
            }

            foreach (LevelLayout.Ramp r in l.Ramps.Values) CreateRamp(l, o, s, b, r, pb);

            // doors: a lintel above head height across the passage (walkable underneath), or the door prefab
            for (int y = 0; y < rows; y++)
            {
                for (int x = 0; x < l.Width; x++)
                {
                    if (KindOf(l.At(x, y)) != "door") continue;
                    int level = l.Level(x, y);
                    if (prefabs["door"] != null)
                    {
                        b.Blocks.Add(Place(prefabs["door"], b.Root.transform, CellCenter(l, o, x, y, level)));
                        b.Count("door");
                        continue;
                    }
                    bool wallsEastWest = IsWall(l, x - 1, y) && IsWall(l, x + 1, y);
                    float doorHeight = Mathf.Min(2.4f, Mathf.Max(0.5f, o.WallHeight - 0.3f));
                    float lintel = Mathf.Max(0.1f, Mathf.Min(0.4f, o.WallHeight - doorHeight));
                    Vector3 c = CellCenter(l, o, x, y, level) + new Vector3(0, doorHeight + lintel * 0.5f, 0);
                    Vector3 size = wallsEastWest ? new Vector3(cs, lintel, 0.3f) : new Vector3(0.3f, lintel, cs);
                    CreateBlock(b, "Door", c, size, Quaternion.identity, Mat("door", s, b), pb);
                    b.Count("door");
                }
            }

            // markers stand on their cell's floor level
            var holders = new Dictionary<int, Transform>();
            for (int y = 0; y < rows; y++)
            {
                for (int x = 0; x < l.Width; x++)
                {
                    string kind = KindOf(l.At(x, y));
                    if (!IsMarker(kind)) continue;
                    int level = l.Level(x, y);
                    if (!holders.TryGetValue(level, out Transform holder))
                    {
                        var h = new GameObject("Markers_L" + level);
                        h.transform.SetParent(b.Root.transform, false);
                        h.transform.localPosition = new Vector3(0, level * o.StepHeight, 0);
                        holders[level] = holder = h.transform;
                    }
                    if (prefabs[kind] != null)
                    {
                        GameObject m = Place(prefabs[kind], holder, CellCenter(l, o, x, y, 0));
                        if (kind == "spawn") b.Spawn = m.transform.position;
                        b.Count(kind);
                        continue;
                    }
                    var res = new BlockoutBuilder.Result { Root = holder.gameObject };
                    BlockoutBuilder.Marker3D(res, s, kind, y, rows, x);
                    if (res.Spawn.HasValue) b.Spawn = res.Spawn;
                    b.Assets.Add(BlockoutBuilder.MaterialPath(kind, s));
                    b.Count(kind);
                }
            }
            return b;
        }

        /// <summary>Merge key for a cell: tile type and block top height (false = nothing to build).</summary>
        static bool BlockKey(LevelLayout l, BuildOptions o, int x, int y, out string tile, out float top)
        {
            string k = KindOf(l.At(x, y));
            tile = null;
            top = 0;
            if (k == "empty" || k == "ramp") return false;
            if (k == "wall")
            {
                int max = 0;
                for (int dy = -1; dy <= 1; dy++)
                {
                    for (int dx = -1; dx <= 1; dx++)
                    {
                        int nx = x + dx, ny = y + dy;
                        if (nx < 0 || ny < 0 || nx >= l.Width || ny >= l.Height) continue;
                        string nk = KindOf(l.At(nx, ny));
                        if (nk != "wall" && nk != "empty") max = Math.Max(max, l.Level(nx, ny) + (nk == "ramp" ? 1 : 0));
                    }
                }
                tile = "wall";
                top = max * o.StepHeight + o.WallHeight;
                return true;
            }
            if (k == "water")
            {
                // sunken, non-walkable water volume (trigger collider: not on the NavMesh, players fall in)
                tile = "water";
                top = l.Level(x, y) * o.StepHeight - 0.3f;
                return true;
            }
            tile = k == "hazard" ? "hazard" : "floor";
            top = l.Level(x, y) * o.StepHeight;
            return true;
        }

        static void CreateRamp(LevelLayout l, BuildOptions o, BlockoutBuilder.Settings s, Built b, LevelLayout.Ramp r, bool pb)
        {
            float cs = o.CellSize, step = o.StepHeight;
            var fwd = new Vector3(r.Dir.x, 0, r.Dir.y);
            float angle = Mathf.Atan2(step, cs) * Mathf.Rad2Deg;
            float length = Mathf.Sqrt(cs * cs + step * step);
            const float thickness = 0.2f;
            Quaternion rot = Quaternion.LookRotation(fwd, Vector3.up) * Quaternion.Euler(-angle, 0, 0);
            Vector3 surfaceMid = CellCenter(l, o, r.X, r.Y, 0) + new Vector3(0, (r.From + 0.5f) * step, 0);
            Vector3 center = surfaceMid - rot * Vector3.up * (thickness * 0.5f);
            CreateBlock(b, "Ramp_" + r.DirName.ToUpperInvariant(), center, new Vector3(cs, thickness, length), rot, Mat("platform", s, b), pb);
            b.Count("ramp");
            if (r.From > 0)
            {
                float top = r.From * step;
                var c = CellCenter(l, o, r.X, r.Y, 0) + new Vector3(0, (top - 0.2f) * 0.5f, 0);
                CreateBlock(b, "RampBase", c, new Vector3(cs, top + 0.2f, cs), Quaternion.identity, Mat("floor", s, b), pb);
            }
        }

        static GameObject CreateBlock(Built b, string name, Vector3 center, Vector3 size, Quaternion rot, Material mat, bool pb)
        {
            GameObject go = pb ? ProBuilderShim.Cube(size) : null;
            if (go == null)
            {
                go = GameObject.CreatePrimitive(PrimitiveType.Cube);
                go.transform.localScale = size;
            }
            go.name = name;
            go.transform.SetParent(b.Root.transform, false);
            go.transform.localPosition = center;
            go.transform.localRotation = rot;
            var renderer = go.GetComponent<Renderer>();
            if (renderer != null) renderer.sharedMaterial = mat;
            if (go.GetComponent<Collider>() == null)
            {
                var mc = go.AddComponent<MeshCollider>();
                var mf = go.GetComponent<MeshFilter>();
                if (mf != null) mc.sharedMesh = mf.sharedMesh;
            }
            b.Blocks.Add(go);
            return go;
        }

        // ------------------------------------------------------------------ 2D

        static Built BuildTilemap(LevelLayout l, BuildOptions o, BlockoutBuilder.Settings s, JArray warnings)
        {
            if (l.MaxLevel > 0) warnings.Add("tilemap mode ignores floor levels and ramps (2D top-down)");
            var b = new Built { Root = new GameObject(o.RootName, typeof(Grid)) };
            b.Root.GetComponent<Grid>().cellSize = new Vector3(1f, 1f, 0f);
            b.Root.transform.localScale = new Vector3(o.CellSize, o.CellSize, 1f);
            Tilemap floor = CreateTilemap(b.Root.transform, "Floor", 0, false, false);
            Tilemap walls = CreateTilemap(b.Root.transform, "Walls", 1, true, false);
            Tilemap hazards = CreateTilemap(b.Root.transform, "Hazards", 2, true, true);
            Tilemap water = null;
            TileBase floorTile = TileFor("floor", o, s, Tile.ColliderType.None, b);
            TileBase wallTile = TileFor("wall", o, s, Tile.ColliderType.Grid, b);
            TileBase hazardTile = TileFor("hazard", o, s, Tile.ColliderType.Grid, b);
            var fp = new List<Vector3Int>();
            var wp = new List<Vector3Int>();
            var hp = new List<Vector3Int>();
            var wtp = new List<Vector3Int>();
            int rows = l.Height;
            for (int y = 0; y < rows; y++)
            {
                for (int x = 0; x < l.Width; x++)
                {
                    string k = KindOf(l.At(x, y));
                    var cell = new Vector3Int(x, rows - 1 - y, 0);
                    if (k == "wall") wp.Add(cell);
                    else if (k == "water") wtp.Add(cell);
                    else if (k == "empty") continue;
                    else
                    {
                        fp.Add(cell);
                        if (k == "hazard") hp.Add(cell);
                    }
                }
            }
            SetTiles(floor, fp, floorTile);
            SetTiles(walls, wp, wallTile);
            SetTiles(hazards, hp, hazardTile);
            if (wtp.Count > 0)
            {
                // water blocks walking: solid collider, drawn below the floor layer's markers
                water = CreateTilemap(b.Root.transform, "Water", 1, true, false);
                SetTiles(water, wtp, TileFor("water", o, s, Tile.ColliderType.Grid, b));
                b.Counts["waterTiles"] = wtp.Count;
                b.Objects += 1;
            }
            b.Counts["floorTiles"] = fp.Count;
            b.Counts["wallTiles"] = wp.Count;
            b.Counts["hazardTiles"] = hp.Count;
            b.Objects += 3;

            var holder = new GameObject("Markers");
            holder.transform.SetParent(b.Root.transform, false);
            for (int y = 0; y < rows; y++)
            {
                for (int x = 0; x < l.Width; x++)
                {
                    string kind = KindOf(l.At(x, y));
                    if (!IsMarker(kind)) continue;
                    GameObject prefab = LoadPrefab(o, kind);
                    if (prefab != null)
                    {
                        GameObject m = Place(prefab, holder.transform, new Vector3(x + 0.5f, rows - 1 - y + 0.5f, 0));
                        if (kind == "spawn") b.Spawn = m.transform.position;
                    }
                    else
                    {
                        var res = new BlockoutBuilder.Result { Root = holder };
                        BlockoutBuilder.Marker2D(res, s, kind, y, rows, x);
                        if (res.Spawn.HasValue) b.Spawn = res.Spawn;
                        b.Assets.Add(s.SquareSpritePath);
                    }
                    b.Count(kind);
                }
            }
            return b;
        }

        static void SetTiles(Tilemap map, List<Vector3Int> cells, TileBase tile)
        {
            if (cells.Count == 0) return;
            var tiles = new TileBase[cells.Count];
            for (int i = 0; i < tiles.Length; i++) tiles[i] = tile;
            map.SetTiles(cells.ToArray(), tiles);
        }

        static Tilemap CreateTilemap(Transform parent, string name, int order, bool collider, bool trigger)
        {
            var go = new GameObject(name, typeof(Tilemap), typeof(TilemapRenderer));
            go.transform.SetParent(parent, false);
            go.GetComponent<TilemapRenderer>().sortingOrder = order;
            if (collider)
            {
                var c = go.AddComponent<TilemapCollider2D>();
                c.isTrigger = trigger;
            }
            return go.GetComponent<Tilemap>();
        }

        static TileBase TileFor(string kind, BuildOptions o, BlockoutBuilder.Settings s, Tile.ColliderType collider, Built b)
        {
            if (o.TileMap.TryGetValue(kind, out string path))
            {
                var custom = AssetDatabase.LoadAssetAtPath<TileBase>(path);
                if (custom == null) throw new CliException("tileMap." + kind + ": no TileBase asset at " + path + " (prefabs are used for markers only in tilemap mode)");
                return custom;
            }
            string folder = s.AssetFolder == BlockoutBuilder.MaterialFolder
                ? "Assets/_Project/Art/Tiles/Blockout"
                : s.AssetFolder;
            string assetPath = folder + "/Tile_" + Capitalize(kind) + ".asset";
            b.Assets.Add(assetPath);
            var existing = AssetDatabase.LoadAssetAtPath<Tile>(assetPath);
            if (existing != null) return existing;
            AssetFolders.Ensure(folder);
            var tile = ScriptableObject.CreateInstance<Tile>();
            tile.sprite = BlockoutBuilder.SquareSprite(s);
            tile.color = s.Colors.TryGetValue(kind, out Color c) ? c : Color.gray;
            tile.colliderType = collider;
            AssetDatabase.CreateAsset(tile, assetPath);
            b.Assets.Add(s.SquareSpritePath);
            return tile;
        }

        // ------------------------------------------------------------------ navigation

        static JObject CheckNavMesh(LevelLayout l, BuildOptions o, Built b)
        {
            var result = new JObject { ["method"] = "temporary in-memory NavMesh (Humanoid agent), removed after the check" };
            var sources = new List<NavMeshBuildSource>();
            Bounds bounds = default;
            bool any = false;
            foreach (GameObject go in b.Blocks)
            {
                if (go == null) continue;
                foreach (MeshFilter mf in go.GetComponentsInChildren<MeshFilter>())
                {
                    if (mf.sharedMesh == null) continue;
                    var col = mf.GetComponent<Collider>();
                    if (col != null && col.isTrigger) continue;
                    sources.Add(new NavMeshBuildSource { shape = NavMeshBuildSourceShape.Mesh, sourceObject = mf.sharedMesh, transform = mf.transform.localToWorldMatrix, area = 0 });
                    var r = mf.GetComponent<Renderer>();
                    if (r == null) continue;
                    if (!any) bounds = r.bounds;
                    else bounds.Encapsulate(r.bounds);
                    any = true;
                }
            }
            if (sources.Count == 0 || !any)
            {
                result["checked"] = false;
                result["reason"] = "no walkable geometry";
                return result;
            }
            bounds.Expand(2f);
            NavMeshData data = UnityEngine.AI.NavMeshBuilder.BuildNavMeshData(NavMesh.GetSettingsByID(0), sources, bounds, Vector3.zero, Quaternion.identity);
            if (data == null)
            {
                result["checked"] = false;
                result["reason"] = "NavMeshBuilder returned no data";
                return result;
            }
            NavMeshDataInstance instance = NavMesh.AddNavMeshData(data);
            var unreachable = new JArray();
            try
            {
                float radius = Mathf.Max(0.5f, o.CellSize * 0.5f);
                Vector3? spawn = null;
                var targets = new List<(string kind, int x, int y, Vector3 pos)>();
                for (int y = 0; y < l.Height; y++)
                {
                    for (int x = 0; x < l.Width; x++)
                    {
                        string kind = KindOf(l.At(x, y));
                        if (!IsMarker(kind)) continue;
                        Vector3 pos = b.Root.transform.TransformPoint(CellCenter(l, o, x, y, l.Level(x, y)) + Vector3.up * 0.1f);
                        if (kind == "spawn") spawn = pos;
                        else targets.Add((kind, x, y, pos));
                    }
                }
                if (!spawn.HasValue || !NavMesh.SamplePosition(spawn.Value, out NavMeshHit start, radius, NavMesh.AllAreas))
                {
                    result["checked"] = true;
                    result["ok"] = false;
                    result["reason"] = spawn.HasValue ? "the spawn is not on the NavMesh" : "layout has no spawn";
                    return result;
                }
                var path = new NavMeshPath();
                foreach (var t in targets)
                {
                    if (!NavMesh.SamplePosition(t.pos, out NavMeshHit hit, radius, NavMesh.AllAreas))
                    {
                        unreachable.Add(new JObject { ["kind"] = t.kind, ["x"] = t.x, ["y"] = t.y, ["reason"] = "not on the NavMesh" });
                        continue;
                    }
                    bool found = NavMesh.CalculatePath(start.position, hit.position, NavMesh.AllAreas, path);
                    if (!found || path.status != NavMeshPathStatus.PathComplete)
                    {
                        unreachable.Add(new JObject { ["kind"] = t.kind, ["x"] = t.x, ["y"] = t.y, ["reason"] = found ? path.status.ToString() : "no path" });
                        continue;
                    }
                    if (t.kind == "goal")
                    {
                        float len = 0;
                        Vector3[] corners = path.corners;
                        for (int i = 1; i < corners.Length; i++) len += Vector3.Distance(corners[i - 1], corners[i]);
                        result["goalPathMeters"] = Math.Round(len, 2);
                    }
                }
                result["checked"] = true;
                result["targets"] = targets.Count;
                result["unreachable"] = unreachable;
                result["ok"] = unreachable.Count == 0;
            }
            finally
            {
                instance.Remove();
                UnityEngine.Object.DestroyImmediate(data);
            }
            return result;
        }

        /// <summary>Bake + save a NavMeshSurface when the AI Navigation package is installed.</summary>
        static JObject BakeSurface(Built b, Scene scene, JArray warnings, string assetFolder = null)
        {
            Type surfaceType = ProBuilderShim.FindType("Unity.AI.Navigation.NavMeshSurface");
            if (surfaceType == null) return new JObject { ["baked"] = false, ["reason"] = "AI Navigation (com.unity.ai.navigation) is not installed" };
            try
            {
                Component surface = b.Root.AddComponent(surfaceType);
                PropertyInfo collect = surfaceType.GetProperty("collectObjects");
                if (collect != null && collect.PropertyType.IsEnum) collect.SetValue(surface, Enum.Parse(collect.PropertyType, "Children"));
                MethodInfo build = surfaceType.GetMethod("BuildNavMesh", Type.EmptyTypes);
                if (build == null) return new JObject { ["baked"] = false, ["reason"] = "NavMeshSurface.BuildNavMesh() not found" };
                build.Invoke(surface, null);
                var data = surfaceType.GetProperty("navMeshData")?.GetValue(surface) as NavMeshData;
                if (data == null) return new JObject { ["baked"] = false, ["reason"] = "the bake produced no NavMeshData" };
                string folder = assetFolder ?? (string.IsNullOrEmpty(scene.path)
                    ? "Assets/_Project/Scenes/NavMesh"
                    : (Path.GetDirectoryName(scene.path) ?? "Assets").Replace('\\', '/') + "/" + Path.GetFileNameWithoutExtension(scene.path));
                AssetFolders.Ensure(folder);
                string asset = folder + "/NavMesh-" + b.Root.name + ".asset";
                if (AssetDatabase.LoadAssetAtPath<NavMeshData>(asset) != null) AssetDatabase.DeleteAsset(asset);
                AssetDatabase.CreateAsset(data, asset);
                EditorUtility.SetDirty(surface);
                b.Assets.Add(asset);
                return new JObject { ["baked"] = true, ["asset"] = asset, ["component"] = surfaceType.FullName };
            }
            catch (Exception e)
            {
                Exception inner = e is TargetInvocationException && e.InnerException != null ? e.InnerException : e;
                warnings.Add("NavMeshSurface bake failed: " + inner.Message);
                return new JObject { ["baked"] = false, ["reason"] = inner.Message };
            }
        }

        static void FrameCamera(LevelLayout l, BuildOptions o)
        {
            Camera cam = Camera.main;
            if (cam == null) return;
            float w = l.Width * o.CellSize, h = l.Height * o.CellSize;
            if (o.Mode == "tilemap")
            {
                cam.orthographic = true;
                cam.orthographicSize = h * 0.5f + o.CellSize;
                cam.transform.SetPositionAndRotation(new Vector3(w * 0.5f, h * 0.5f, -10f), Quaternion.identity);
            }
            else
            {
                var center = new Vector3(w * 0.5f, 0, h * 0.5f);
                cam.transform.position = center + new Vector3(0, Mathf.Max(w, h) * 0.6f, -h * 0.6f);
                cam.transform.LookAt(center);
                cam.farClipPlane = Mathf.Max(cam.farClipPlane, Mathf.Max(w, h) * 4f);
            }
        }
    }

    /// <summary>Parsed level layout (studio levelgen JSON).</summary>
    internal sealed class LevelLayout
    {
        internal struct Ramp
        {
            public int X, Y, From;
            public Vector2Int Dir;
            public string DirName;
        }

        public int Width, Height, MaxLevel;
        public string[] Grid;
        public int[] Levels;
        public readonly Dictionary<int, Ramp> Ramps = new Dictionary<int, Ramp>();

        public char At(int x, int y) => x < Grid[y].Length ? Grid[y][x] : ' ';

        public int Level(int x, int y) => Levels == null ? 0 : Levels[y * Width + x];

        public static LevelLayout Parse(JObject j)
        {
            var l = new LevelLayout();
            if (!(j["grid"] is JArray rows) || rows.Count == 0) throw new CliException("layout.grid must be a non-empty array of strings");
            l.Grid = rows.Select(t => t.Type == JTokenType.String ? (string)t : null).ToArray();
            if (l.Grid.Any(r => r == null)) throw new CliException("layout.grid rows must be strings");
            l.Height = l.Grid.Length;
            l.Width = l.Grid.Max(r => r.Length);
            if (l.Width == 0) throw new CliException("layout.grid is empty");
            if (l.Width * l.Height > 40000) throw new CliException("layout has more than 40000 cells");
            if (j["heights"] is JArray hs && hs.Count > 0)
            {
                if (hs.Count != l.Height) throw new CliException("layout.heights must have one row per grid row");
                l.Levels = new int[l.Width * l.Height];
                for (int y = 0; y < l.Height; y++)
                {
                    string row = (string)hs[y] ?? "";
                    if (row.Length != l.Width) throw new CliException($"layout.heights[{y}] must have {l.Width} digits");
                    for (int x = 0; x < l.Width; x++)
                    {
                        char c = row[x];
                        if (c < '0' || c > '9') throw new CliException($"layout.heights[{y}] must contain digits 0-9");
                        l.Levels[y * l.Width + x] = c - '0';
                        l.MaxLevel = Math.Max(l.MaxLevel, c - '0');
                    }
                }
            }
            if (j["ramps"] is JArray ramps)
            {
                foreach (JToken r in ramps)
                {
                    int x = JUtil.Int(r["x"], -1), y = JUtil.Int(r["y"], -1), from = JUtil.Int(r["from"], 0);
                    string dir = ((string)r["dir"] ?? "").ToLowerInvariant();
                    if (x < 0 || y < 0 || x >= l.Width || y >= l.Height) throw new CliException($"ramp ({x}, {y}) is outside the grid");
                    Vector2Int d;
                    switch (dir)
                    {
                        case "n": d = new Vector2Int(0, 1); break; // row - 1 = +Z
                        case "e": d = new Vector2Int(1, 0); break;
                        case "s": d = new Vector2Int(0, -1); break;
                        case "w": d = new Vector2Int(-1, 0); break;
                        default: throw new CliException("ramp dir must be n, e, s or w");
                    }
                    l.Ramps[y * l.Width + x] = new Ramp { X = x, Y = y, From = Math.Max(0, from), Dir = d, DirName = dir };
                    l.MaxLevel = Math.Max(l.MaxLevel, from + 1);
                }
            }
            return l;
        }
    }

    /// <summary>ProBuilder through reflection (the package is optional).</summary>
    internal static class ProBuilderShim
    {
        static bool s_init;
        static MethodInfo s_cube;
        static object s_center;

        static void Init()
        {
            if (s_init) return;
            s_init = true;
            Type generator = FindType("UnityEngine.ProBuilder.ShapeGenerator");
            Type pivot = FindType("UnityEngine.ProBuilder.PivotLocation");
            if (generator == null || pivot == null) return;
            s_cube = generator.GetMethod("GenerateCube", BindingFlags.Public | BindingFlags.Static, null, new[] { pivot, typeof(Vector3) }, null);
            if (s_cube != null) s_center = Enum.Parse(pivot, "Center");
        }

        public static bool Available
        {
            get
            {
                Init();
                return s_cube != null;
            }
        }

        /// <summary>A ProBuilder cube of <paramref name="size"/> centred on its pivot, or null.</summary>
        public static GameObject Cube(Vector3 size)
        {
            Init();
            if (s_cube == null) return null;
            try
            {
                var mesh = s_cube.Invoke(null, new[] { s_center, (object)size }) as Component;
                return mesh != null ? mesh.gameObject : null;
            }
            catch (Exception e)
            {
                Debug.LogWarning("[AgentBridge] ProBuilder GenerateCube failed, using a primitive: " + (e.InnerException ?? e).Message);
                return null;
            }
        }

        internal static Type FindType(string fullName)
        {
            foreach (Assembly a in AppDomain.CurrentDomain.GetAssemblies())
            {
                Type t = a.GetType(fullName, false);
                if (t != null) return t;
            }
            return null;
        }
    }
}
