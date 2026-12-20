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
    /// <c>blockout</c>: greybox a level from an ASCII grid. Row 0 is the far/top edge.
    /// 3D: floor tiles, walls, raised platforms and marker objects built from primitives with
    /// colliders and flat-colour materials (Assets/_Project/Art/Materials/Blockout/).
    /// 2D: SpriteRenderer squares with BoxCollider2D, one-way platforms via PlatformEffector2D.
    /// Horizontal runs of the same tile are merged into one object. Undoable.
    /// </summary>
    internal static class BlockoutCommand
    {
        [CliCommand("blockout", Description = "Greybox a level from an ASCII grid (3D primitives or 2D sprites) with colliders, markers and flat colours.")]
        public static object Run(JObject args)
        {
            string[] grid = CliArgs.StrArray(args, "grid");
            if (grid == null || grid.Length == 0) throw new CliException("grid must be a non-empty array of strings (one per row)");
            var opts = new BlockoutBuilder.Settings
            {
                CellSize = Mathf.Clamp(CliArgs.Float(args, "cellSize", 2f), 0.1f, 100f),
                WallHeight = Mathf.Clamp(CliArgs.Float(args, "wallHeight", 3f), 0.1f, 100f),
                PlatformHeight = Mathf.Clamp(CliArgs.Float(args, "platformHeight", 1f), 0.05f, 100f),
                Mode2D = string.Equals(CliArgs.Str(args, "mode", "3d"), "2d", StringComparison.OrdinalIgnoreCase),
                RootName = CliArgs.Str(args, "name", "Blockout"),
            };
            string mode = CliArgs.Str(args, "mode", "3d");
            if (mode != "3d" && mode != "2d") throw new CliException("mode must be 3d or 2d");
            if (args["legend"] is JObject legend)
            {
                foreach (KeyValuePair<string, JToken> kv in legend)
                {
                    if (kv.Key.Length != 1) throw new CliException("legend keys must be single characters, got '" + kv.Key + "'");
                    string type = ((string)kv.Value ?? "").Trim().ToLowerInvariant();
                    if (!BlockoutBuilder.IsKnownType(type))
                        throw new CliException($"legend '{kv.Key}': unknown type '{type}' (floor, wall, platform, spawn, pickup, enemy, goal, hazard, empty)");
                    opts.Legend[kv.Key[0]] = type;
                }
            }
            if (args["materialColors"] is JObject colors)
            {
                foreach (KeyValuePair<string, JToken> kv in colors)
                {
                    if (!ColorUtility.TryParseHtmlString((string)kv.Value ?? "", out Color c))
                        throw new CliException($"materialColors.{kv.Key} must be \"#RRGGBB\"");
                    opts.Colors[kv.Key.ToLowerInvariant()] = c;
                }
            }
            if (args["origin"] is JArray o && o.Count == 3)
                opts.Origin = new Vector3(o[0].ToObject<float>(), o[1].ToObject<float>(), o[2].ToObject<float>());

            Transform parent = null;
            string parentPath = CliArgs.Str(args, "parent");
            if (!string.IsNullOrEmpty(parentPath))
            {
                GameObject p = GameObject.Find(parentPath);
                if (p == null) throw new CliException("parent not found (must be an active object): " + parentPath);
                parent = p.transform;
            }

            bool replace = CliArgs.Bool(args, "replace", true);
            Transform existing = parent != null ? parent.Find(opts.RootName) : FindRoot(opts.RootName);
            if (existing != null)
            {
                if (!replace) throw new CliException($"'{opts.RootName}' already exists; pass replace:true or a different name");
                Undo.DestroyObjectImmediate(existing.gameObject);
            }

            BlockoutBuilder.Result built = BlockoutBuilder.Build(grid, opts);
            if (parent != null) built.Root.transform.SetParent(parent, false);
            Undo.RegisterCreatedObjectUndo(built.Root, "Blockout");
            Selection.activeGameObject = built.Root;

            Scene scene = built.Root.scene;
            EditorSceneManager.MarkSceneDirty(scene);
            bool saved = false;
            if (CliArgs.Bool(args, "save", true) && !string.IsNullOrEmpty(scene.path)) saved = EditorSceneManager.SaveScene(scene);

            var counts = new JObject();
            foreach (KeyValuePair<string, int> kv in built.Counts) counts[kv.Key] = kv.Value;
            return new JObject
            {
                ["root"] = StudioRequests.HierarchyPath(built.Root.transform),
                ["mode"] = opts.Mode2D ? "2d" : "3d",
                ["rows"] = grid.Length,
                ["objects"] = built.Objects,
                ["counts"] = counts,
                ["spawn"] = built.Spawn.HasValue ? new JArray(built.Spawn.Value.x, built.Spawn.Value.y, built.Spawn.Value.z) : null,
                ["bounds"] = new JArray(built.Size.x, built.Size.y, built.Size.z),
                ["scene"] = scene.path,
                ["saved"] = saved,
            };
        }

        static Transform FindRoot(string name)
        {
            Scene scene = SceneManager.GetActiveScene();
            foreach (GameObject go in scene.GetRootGameObjects())
            {
                if (go.name == name) return go.transform;
            }
            return null;
        }
    }

    /// <summary>Grid → greybox geometry. Also used by <c>starter_scene</c>.</summary>
    internal static class BlockoutBuilder
    {
        internal const string MaterialFolder = "Assets/_Project/Art/Materials/Blockout";
        const int SquarePixels = 32;

        static readonly string[] KnownTypes = { "floor", "wall", "platform", "spawn", "pickup", "enemy", "goal", "hazard", "empty" };

        internal sealed class Settings
        {
            public float CellSize = 2f;
            public float WallHeight = 3f;
            public float PlatformHeight = 1f;
            public bool Mode2D;
            public string RootName = "Blockout";
            public string AssetFolder = MaterialFolder;
            public string SquareSpritePath => AssetFolder + "/BlockoutSquare.png";
            public Vector3 Origin = Vector3.zero;
            public readonly Dictionary<char, string> Legend = DefaultLegend();
            public readonly Dictionary<string, Color> Colors = DefaultColors();
        }

        internal sealed class Result
        {
            public GameObject Root;
            public int Objects;
            public readonly Dictionary<string, int> Counts = new Dictionary<string, int>();
            public Vector3? Spawn;
            public Vector3 Size;
        }

        internal static bool IsKnownType(string t) => Array.IndexOf(KnownTypes, t) >= 0;

        static Dictionary<char, string> DefaultLegend()
        {
            return new Dictionary<char, string>
            {
                { '#', "wall" }, { '.', "floor" }, { ' ', "empty" }, { '_', "floor" }, { '=', "platform" },
                { 'S', "spawn" }, { 'P', "pickup" }, { 'C', "pickup" }, { 'E', "enemy" }, { 'G', "goal" },
                { 'X', "goal" }, { 'H', "hazard" }, { '^', "hazard" }, { '~', "hazard" },
            };
        }

        static Dictionary<string, Color> DefaultColors()
        {
            return new Dictionary<string, Color>
            {
                { "floor", Hex("#8F9399") }, { "wall", Hex("#5A6270") }, { "platform", Hex("#B48A4F") },
                { "spawn", Hex("#3CB371") }, { "pickup", Hex("#F2C230") }, { "enemy", Hex("#D9534F") },
                { "goal", Hex("#4A90E2") }, { "hazard", Hex("#E8590C") },
                { "door", Hex("#A0522D") }, { "water", Hex("#3B7DD8") },
            };
        }

        static Color Hex(string s)
        {
            ColorUtility.TryParseHtmlString(s, out Color c);
            return c;
        }

        internal static Result Build(string[] grid, Settings s)
        {
            var result = new Result { Root = new GameObject(string.IsNullOrEmpty(s.RootName) ? "Blockout" : s.RootName) };
            result.Root.transform.position = s.Origin;
            int rows = grid.Length;
            int cols = 0;
            foreach (string row in grid) cols = Math.Max(cols, row != null ? row.Length : 0);
            result.Size = s.Mode2D
                ? new Vector3(cols * s.CellSize, rows * s.CellSize, 0)
                : new Vector3(cols * s.CellSize, s.WallHeight, rows * s.CellSize);

            for (int r = 0; r < rows; r++)
            {
                string line = grid[r] ?? "";
                int c = 0;
                while (c < cols)
                {
                    string type = TypeAt(line, c, s);
                    string tile = TileFor(type, s.Mode2D);
                    if (tile == null)
                    {
                        c++;
                        continue;
                    }
                    int start = c;
                    while (c < cols && TileFor(TypeAt(line, c, s), s.Mode2D) == tile) c++;
                    if (s.Mode2D) Tile2D(result, s, tile, r, rows, start, c - start);
                    else Tile3D(result, s, tile, r, rows, start, c - start);
                }
                for (int col = 0; col < cols; col++)
                {
                    string type = TypeAt(line, col, s);
                    if (type == "spawn" || type == "pickup" || type == "enemy" || type == "goal")
                    {
                        if (s.Mode2D) Marker2D(result, s, type, r, rows, col);
                        else Marker3D(result, s, type, r, rows, col);
                    }
                }
            }
            return result;
        }

        static string TypeAt(string line, int col, Settings s)
        {
            char ch = col < line.Length ? line[col] : ' ';
            return s.Legend.TryGetValue(ch, out string t) ? t : "empty";
        }

        /// <summary>The tile drawn in a cell (markers stand on floor in 3D; float in empty space in 2D).</summary>
        static string TileFor(string type, bool mode2D)
        {
            switch (type)
            {
                case "wall": return "wall";
                case "platform": return "platform";
                case "hazard": return "hazard";
                case "floor": return mode2D ? "wall" : "floor";
                case "spawn":
                case "pickup":
                case "enemy":
                case "goal":
                    return mode2D ? null : "floor";
                default:
                    return null;
            }
        }

        static void Count(Result r, string type)
        {
            r.Counts.TryGetValue(type, out int n);
            r.Counts[type] = n + 1;
            r.Objects++;
        }

        // ------------------------------------------------------------------ 3D

        static void Tile3D(Result result, Settings s, string tile, int row, int rows, int col, int run)
        {
            float cs = s.CellSize;
            float x = (col + run * 0.5f) * cs;
            float z = (rows - 1 - row + 0.5f) * cs;
            Vector3 pos, scale;
            switch (tile)
            {
                case "wall":
                    pos = new Vector3(x, s.WallHeight * 0.5f, z);
                    scale = new Vector3(run * cs, s.WallHeight, cs);
                    break;
                case "platform":
                    pos = new Vector3(x, s.PlatformHeight * 0.5f, z);
                    scale = new Vector3(run * cs, s.PlatformHeight, cs);
                    break;
                default: // floor, hazard
                    pos = new Vector3(x, -0.1f, z);
                    scale = new Vector3(run * cs, 0.2f, cs);
                    break;
            }
            GameObject go = GameObject.CreatePrimitive(PrimitiveType.Cube);
            go.name = Capitalize(tile) + (run > 1 ? "_x" + run : "");
            go.transform.SetParent(result.Root.transform, false);
            go.transform.localPosition = pos;
            go.transform.localScale = scale;
            go.GetComponent<Renderer>().sharedMaterial = MaterialFor(tile, s);
            if (tile == "hazard")
            {
                var trigger = new GameObject("HazardVolume");
                trigger.transform.SetParent(go.transform, false);
                trigger.transform.localPosition = new Vector3(0, 0.5f + 0.25f / Mathf.Max(0.01f, scale.y), 0);
                var box = trigger.AddComponent<BoxCollider>();
                box.isTrigger = true;
                box.size = new Vector3(1, 0.5f / Mathf.Max(0.01f, scale.y), 1);
            }
            Count(result, tile);
        }

        internal static void Marker3D(Result result, Settings s, string type, int row, int rows, int col)
        {
            float cs = s.CellSize;
            var basePos = new Vector3((col + 0.5f) * cs, 0, (rows - 1 - row + 0.5f) * cs);
            GameObject go;
            switch (type)
            {
                case "spawn":
                    go = new GameObject("PlayerSpawn");
                    go.tag = "Respawn";
                    go.transform.SetParent(result.Root.transform, false);
                    go.transform.localPosition = basePos;
                    GameObject pad = GameObject.CreatePrimitive(PrimitiveType.Cylinder);
                    pad.name = "SpawnPad";
                    UnityEngine.Object.DestroyImmediate(pad.GetComponent<Collider>());
                    pad.transform.SetParent(go.transform, false);
                    pad.transform.localPosition = new Vector3(0, 0.01f, 0);
                    pad.transform.localScale = new Vector3(cs * 0.6f, 0.01f, cs * 0.6f);
                    pad.GetComponent<Renderer>().sharedMaterial = MaterialFor("spawn", s);
                    result.Spawn = result.Root.transform.TransformPoint(basePos);
                    break;
                case "pickup":
                    go = GameObject.CreatePrimitive(PrimitiveType.Sphere);
                    go.name = "Pickup";
                    go.transform.SetParent(result.Root.transform, false);
                    go.transform.localPosition = basePos + new Vector3(0, 0.75f, 0);
                    go.transform.localScale = Vector3.one * 0.5f;
                    go.GetComponent<Collider>().isTrigger = true;
                    go.GetComponent<Renderer>().sharedMaterial = MaterialFor("pickup", s);
                    break;
                case "enemy":
                    go = GameObject.CreatePrimitive(PrimitiveType.Capsule);
                    go.name = "Enemy";
                    go.transform.SetParent(result.Root.transform, false);
                    go.transform.localPosition = basePos + new Vector3(0, 1f, 0);
                    go.GetComponent<Renderer>().sharedMaterial = MaterialFor("enemy", s);
                    break;
                default: // goal
                    go = GameObject.CreatePrimitive(PrimitiveType.Cube);
                    go.name = "Goal";
                    go.tag = "Finish";
                    go.transform.SetParent(result.Root.transform, false);
                    go.transform.localPosition = basePos + new Vector3(0, 1f, 0);
                    go.transform.localScale = new Vector3(cs * 0.6f, 2f, cs * 0.6f);
                    go.GetComponent<Collider>().isTrigger = true;
                    go.GetComponent<Renderer>().sharedMaterial = MaterialFor("goal", s);
                    break;
            }
            Count(result, type);
        }

        static string Capitalize(string s) => string.IsNullOrEmpty(s) ? s : char.ToUpperInvariant(s[0]) + s.Substring(1);

        internal static string MaterialPath(string type, Settings s) =>
            s.AssetFolder + "/Blockout_" + Capitalize(type) + ".mat";

        internal static Material MaterialFor(string type, Settings s)
        {
            AssetFolders.Ensure(s.AssetFolder);
            string path = MaterialPath(type, s);
            Color color = s.Colors.TryGetValue(type, out Color c) ? c : Color.gray;
            var m = AssetDatabase.LoadAssetAtPath<Material>(path);
            bool created = false;
            if (m == null)
            {
                Shader shader = Shader.Find(CreateMaterialCommand.DefaultShaderName()) ?? Shader.Find("Standard");
                if (shader == null) throw new CliException("no Lit/Standard shader found for blockout materials");
                m = new Material(shader) { name = "Blockout_" + Capitalize(type) };
                created = true;
            }
            if (m.HasProperty("_BaseColor")) m.SetColor("_BaseColor", color);
            if (m.HasProperty("_Color")) m.SetColor("_Color", color);
            if (m.HasProperty("_Smoothness")) m.SetFloat("_Smoothness", 0.1f);
            if (m.HasProperty("_Glossiness")) m.SetFloat("_Glossiness", 0.1f);
            if (created) AssetDatabase.CreateAsset(m, path);
            else EditorUtility.SetDirty(m);
            return m;
        }

        // ------------------------------------------------------------------ 2D

        static void Tile2D(Result result, Settings s, string tile, int row, int rows, int col, int run)
        {
            float cs = s.CellSize;
            bool platform = tile == "platform";
            float height = platform ? cs * 0.25f : cs;
            float x = (col + run * 0.5f) * cs;
            float y = (rows - 1 - row) * cs + (platform ? cs - height * 0.5f : cs * 0.5f);
            GameObject go = Sprite2D(result.Root.transform, Capitalize(tile == "wall" ? "ground" : tile) + (run > 1 ? "_x" + run : ""),
                new Vector3(x, y, 0), new Vector3(run * cs, height, 1), Color2D(tile, s), s);
            var box = go.AddComponent<BoxCollider2D>();
            if (platform)
            {
                box.usedByEffector = true;
                var effector = go.AddComponent<PlatformEffector2D>();
                effector.useOneWay = true;
            }
            else if (tile == "hazard")
            {
                box.isTrigger = true;
            }
            Count(result, tile == "wall" ? "ground" : tile);
        }

        internal static void Marker2D(Result result, Settings s, string type, int row, int rows, int col)
        {
            float cs = s.CellSize;
            var center = new Vector3((col + 0.5f) * cs, (rows - 1 - row + 0.5f) * cs, 0);
            switch (type)
            {
                case "spawn":
                {
                    var go = new GameObject("PlayerSpawn");
                    go.tag = "Respawn";
                    go.transform.SetParent(result.Root.transform, false);
                    go.transform.localPosition = center;
                    Sprite2D(go.transform, "SpawnMarker", Vector3.zero, new Vector3(cs * 0.6f, cs * 0.1f, 1), Color2D("spawn", s), s);
                    result.Spawn = result.Root.transform.TransformPoint(center);
                    break;
                }
                case "pickup":
                {
                    GameObject go = Sprite2D(result.Root.transform, "Pickup", center, Vector3.one * cs * 0.4f, Color2D("pickup", s), s);
                    go.AddComponent<CircleCollider2D>().isTrigger = true;
                    break;
                }
                case "enemy":
                {
                    GameObject go = Sprite2D(result.Root.transform, "Enemy", center, Vector3.one * cs * 0.8f, Color2D("enemy", s), s);
                    go.AddComponent<BoxCollider2D>();
                    break;
                }
                default:
                {
                    GameObject go = Sprite2D(result.Root.transform, "Goal", center, new Vector3(cs * 0.6f, cs, 1), Color2D("goal", s), s);
                    go.tag = "Finish";
                    go.AddComponent<BoxCollider2D>().isTrigger = true;
                    break;
                }
            }
            Count(result, type);
        }

        static Color Color2D(string tile, Settings s)
        {
            string key = tile == "wall" ? "wall" : tile;
            return s.Colors.TryGetValue(key, out Color c) ? c : Color.gray;
        }

        internal static GameObject Sprite2D(Transform parent, string name, Vector3 localPos, Vector3 scale, Color color, Settings s = null)
        {
            var go = new GameObject(name);
            go.transform.SetParent(parent, false);
            go.transform.localPosition = localPos;
            go.transform.localScale = scale;
            var sr = go.AddComponent<SpriteRenderer>();
            sr.sprite = SquareSprite(s ?? new Settings());
            sr.color = color;
            return go;
        }

        /// <summary>A white 1×1-unit square sprite asset (created on first use).</summary>
        internal static Sprite SquareSprite(Settings s)
        {
            string path = s.SquareSpritePath;
            var existing = AssetDatabase.LoadAssetAtPath<Sprite>(path);
            if (existing != null) return existing;
            AssetFolders.Ensure(s.AssetFolder);
            var tex = new Texture2D(SquarePixels, SquarePixels, TextureFormat.RGBA32, false);
            try
            {
                var pixels = new Color32[SquarePixels * SquarePixels];
                for (int i = 0; i < pixels.Length; i++) pixels[i] = new Color32(255, 255, 255, 255);
                tex.SetPixels32(pixels);
                tex.Apply(false);
                File.WriteAllBytes(ProjectPaths.Full(path), tex.EncodeToPNG());
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(tex);
            }
            AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceSynchronousImport);
            if (AssetImporter.GetAtPath(path) is TextureImporter ti)
            {
                ti.textureType = TextureImporterType.Sprite;
                ti.spriteImportMode = SpriteImportMode.Single;
                ti.spritePixelsPerUnit = SquarePixels;
                ti.filterMode = FilterMode.Point;
                ti.mipmapEnabled = false;
                ti.SaveAndReimport();
            }
            Sprite sprite = AssetDatabase.LoadAssetAtPath<Sprite>(path);
            if (sprite == null) throw new CliException("could not create " + path);
            return sprite;
        }
    }
}
