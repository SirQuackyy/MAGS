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
    /// Terrain &amp; environment builder (0.8.0). <c>terrain_build</c> turns the studio's exported
    /// data (16-bit RAW heights, layer-major u8 splat weights, u8 detail maps, normalised tree /
    /// prop instances) into a Terrain + TerrainData + TerrainLayers under
    /// <c>Assets/_Project/Terrain/&lt;name&gt;/</c>. <c>prop_scatter</c> ray-casts studio
    /// Poisson-disk points onto any object's colliders and instantiates a prefab there.
    /// </summary>
    internal static class TerrainCommands
    {
        const int MaxProps = 2000;
        const int MaxTrees = 50000;
        static readonly int[] Resolutions = { 129, 257, 513, 1025 };

        static byte[] ReadProjectFile(string rel, long expected, string what)
        {
            string full = ProjectPaths.FullUnderProject(rel);
            if (!File.Exists(full)) throw new CliException(what + " not found: " + rel);
            long len = new FileInfo(full).Length;
            if (expected > 0 && len != expected) throw new CliException(what + " is " + len + " bytes, expected " + expected + " (" + rel + ")");
            return File.ReadAllBytes(full);
        }

        static string Clean(string name)
        {
            var sb = new System.Text.StringBuilder();
            foreach (char c in name ?? "")
            {
                if (char.IsLetterOrDigit(c) || c == '_' || c == '-') sb.Append(c);
            }
            if (sb.Length == 0) throw new CliException("name must contain letters or digits");
            return sb.Length > 64 ? sb.ToString(0, 64) : sb.ToString();
        }

        static Scene OpenOrCreate(JObject args, out bool created)
        {
            created = false;
            string scenePath = CliArgs.Str(args, "scenePath");
            if (string.IsNullOrEmpty(scenePath)) return SceneManager.GetActiveScene();
            scenePath = ProjectPaths.NormalizeAssetPath(scenePath);
            if (!scenePath.EndsWith(".unity", StringComparison.OrdinalIgnoreCase)) throw new CliException("scenePath must end with .unity");
            for (int i = 0; i < SceneManager.sceneCount; i++)
            {
                Scene open = SceneManager.GetSceneAt(i);
                if (open.isDirty && open.path != scenePath && !CliArgs.Bool(args, "force", false))
                    throw new CliException($"scene '{(string.IsNullOrEmpty(open.path) ? open.name : open.path)}' has unsaved changes; save it first or pass force:true");
            }
            if (File.Exists(ProjectPaths.Full(scenePath)))
            {
                if (SceneManager.GetActiveScene().path != scenePath) EditorSceneManager.OpenScene(scenePath, OpenSceneMode.Single);
                return SceneManager.GetActiveScene();
            }
            Scene s = EditorSceneManager.NewScene(NewSceneSetup.DefaultGameObjects, NewSceneMode.Single);
            string dir = Path.GetDirectoryName(scenePath)?.Replace('\\', '/');
            if (!string.IsNullOrEmpty(dir)) AssetFolders.Ensure(dir);
            if (!EditorSceneManager.SaveScene(s, scenePath)) throw new CliException("failed to create " + scenePath);
            created = true;
            return s;
        }

        static void Replace(string path, UnityEngine.Object asset)
        {
            if (AssetDatabase.LoadMainAssetAtPath(path) != null) AssetDatabase.DeleteAsset(path);
            AssetDatabase.CreateAsset(asset, path);
        }

        /// <summary>A 4×4 solid-colour texture asset for layers without a texture.</summary>
        static Texture2D SolidTexture(string path, Color c)
        {
            var tex = new Texture2D(4, 4, TextureFormat.RGBA32, false);
            var px = new Color[16];
            for (int i = 0; i < px.Length; i++) px[i] = c;
            tex.SetPixels(px);
            tex.Apply(false);
            byte[] png = tex.EncodeToPNG();
            UnityEngine.Object.DestroyImmediate(tex);
            File.WriteAllBytes(ProjectPaths.Full(path), png);
            AssetDatabase.ImportAsset(path, ImportAssetOptions.ForceUpdate);
            return AssetDatabase.LoadAssetAtPath<Texture2D>(path);
        }

        static Texture2D LoadTexture(JToken path, JArray warnings, string what)
        {
            string p = (string)path;
            if (string.IsNullOrEmpty(p)) return null;
            p = ProjectPaths.NormalizeAssetPath(p);
            var t = AssetDatabase.LoadAssetAtPath<Texture2D>(p);
            if (t == null) warnings.Add(what + ": no texture at " + p);
            return t;
        }

        static GameObject LoadPrefab(JToken path, JArray warnings, string what)
        {
            string p = (string)path;
            if (string.IsNullOrEmpty(p))
            {
                warnings.Add(what + ": no prefab set — skipped");
                return null;
            }
            p = ProjectPaths.NormalizeAssetPath(p);
            var go = AssetDatabase.LoadAssetAtPath<GameObject>(p);
            if (go == null) warnings.Add(what + ": no prefab/model at " + p + " — skipped");
            return go;
        }

        [CliCommand("terrain_new_destination", Description = "Check whether a new Unity Terrain can be created at the selected destination.")]
        public static object NewDestination(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode before building a terrain");
            string name = Clean(CliArgs.RequireStr(args, "name"));
            string assetDir = ProjectPaths.NormalizeAssetPath(CliArgs.Str(args, "assetDir", "Assets/_Project/Terrain/" + name));
            if (!assetDir.StartsWith("Assets/", StringComparison.Ordinal)) throw new CliException("assetDir must be under Assets/");
            RequireUnusedAssetPath(assetDir);
            string scenePath = CliArgs.Str(args, "scenePath");
            if (!string.IsNullOrEmpty(scenePath))
            {
                scenePath = ProjectPaths.NormalizeAssetPath(scenePath);
                if (!scenePath.EndsWith(".unity", StringComparison.OrdinalIgnoreCase)) throw new CliException("scenePath must end with .unity");
                RequireUnusedAssetPath(scenePath);
                for (int i = 0; i < SceneManager.sceneCount; i++)
                    if (SceneManager.GetSceneAt(i).isDirty) throw new CliException("save or close unsaved scenes before creating a terrain scene");
                return new { editorEpoch = Bridge.Epoch, activeScene = (JObject)null };
            }
            Scene scene = SceneManager.GetActiveScene();
            if (!scene.IsValid() || !scene.isLoaded || string.IsNullOrEmpty(scene.path) || scene.isDirty)
                throw new CliException("save the active Unity scene before adding a terrain");
            foreach (GameObject root in scene.GetRootGameObjects())
                if (root.name == "Terrain_" + name) throw new CliException("a terrain with this name is already in the active scene");
#if UNITY_6000_5_OR_NEWER
            string handle = scene.handle.GetRawData().ToString(System.Globalization.CultureInfo.InvariantCulture);
#else
            string handle = ((int)scene.handle).ToString(System.Globalization.CultureInfo.InvariantCulture);
#endif
            return new { editorEpoch = Bridge.Epoch, activeScene = new JObject { ["path"] = scene.path, ["handle"] = handle } };
        }

        static void RequireUnusedAssetPath(string assetPath)
        {
            string full = ProjectPaths.Full(assetPath);
            if (File.Exists(full) || Directory.Exists(full) || File.Exists(full + ".meta")
                || AssetDatabase.LoadMainAssetAtPath(assetPath) != null)
                throw new CliException(assetPath + " already exists; choose a new terrain name");
        }

        [CliCommand("terrain_build_new", Description = "Create a terrain at a reviewed, unused destination without replacing Unity assets.")]
        public static object BuildNew(JObject args)
        {
            if (CliArgs.Str(args, "editorEpoch") != Bridge.Epoch)
                throw new CliException("Unity reconnected; review the destination and build again");
            JObject destination = JObject.FromObject(NewDestination(args));
            if (destination["activeScene"] is JObject active && !JToken.DeepEquals(active, args["expectedScene"]))
                throw new CliException("the active Unity scene changed; review the destination and build again");
            var buildArgs = (JObject)args.DeepClone();
            buildArgs["replace"] = false;
            buildArgs["force"] = false;
            buildArgs["save"] = true;
            return Build(buildArgs);
        }

        // ------------------------------------------------------------------ terrain_build

        [CliCommand("terrain_build",
            Description = "Build a Unity Terrain from studio terrain exports (RAW heights, splat weights, detail maps, tree/prop instances).")]
        public static object Build(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode before building a terrain");
            string name = Clean(CliArgs.RequireStr(args, "name"));
            int res = CliArgs.Int(args, "resolution", 513);
            if (Array.IndexOf(Resolutions, res) < 0) throw new CliException("resolution must be 129, 257, 513 or 1025");
            if (!(args["size"] is JArray sz) || sz.Count < 3) throw new CliException("size [x, height, z] is required");
            var size = new Vector3((float)JUtil.Double(sz[0], 500), (float)JUtil.Double(sz[1], 60), (float)JUtil.Double(sz[2], 500));
            if (size.x < 1f || size.y < 1f || size.z < 1f || size.x > 100000f || size.z > 100000f) throw new CliException("size is out of range");
            byte[] hb = ReadProjectFile(CliArgs.RequireStr(args, "heightsPath"), (long)res * res * 2, "heightmap");
            JObject am = args["alphamap"] as JObject ?? throw new CliException("alphamap {path, resolution, layers} is required");
            int ar = JUtil.Int(am["resolution"], res - 1);
            int nl = JUtil.Int(am["layers"], 1);
            if (ar < 16 || ar > 2048 || nl < 1 || nl > 8) throw new CliException("alphamap resolution 16..2048 and 1..8 layers");
            byte[] sb = ReadProjectFile((string)am["path"], (long)ar * ar * nl, "splat map");
            JArray layersSpec = args["layers"] as JArray ?? new JArray();
            if (layersSpec.Count != nl) throw new CliException("layers (" + layersSpec.Count + ") must match alphamap.layers (" + nl + ")");

            Scene scene = OpenOrCreate(args, out bool createdScene);
            var warnings = new JArray();
            var assets = new JArray();
            string assetDir = ProjectPaths.NormalizeAssetPath(CliArgs.Str(args, "assetDir", "Assets/_Project/Terrain/" + name));
            if (!assetDir.StartsWith("Assets/", StringComparison.Ordinal)) throw new CliException("assetDir must be under Assets/");
            AssetFolders.Ensure(assetDir + "/Layers");

            string rootName = "Terrain_" + name;
            foreach (GameObject g in scene.GetRootGameObjects())
            {
                if (g.name != rootName) continue;
                if (!CliArgs.Bool(args, "replace", true)) throw new CliException("'" + rootName + "' already exists; pass replace:true");
                Undo.DestroyObjectImmediate(g);
                break;
            }

            // ---- heights
            var td = new TerrainData();
            td.heightmapResolution = res;
            td.size = size;
            string tdPath = assetDir + "/" + name + ".asset";
            Replace(tdPath, td);
            assets.Add(tdPath);
            var heights = new float[res, res];
            for (int z = 0; z < res; z++)
            {
                for (int x = 0; x < res; x++)
                {
                    int i = (z * res + x) * 2;
                    heights[z, x] = (hb[i] | (hb[i + 1] << 8)) / 65535f;
                }
            }
            td.SetHeights(0, 0, heights);

            // ---- layers + splat
            var layers = new TerrainLayer[nl];
            for (int l = 0; l < nl; l++)
            {
                JObject ls = layersSpec[l] as JObject ?? new JObject();
                string lname = Clean((string)ls["name"] ?? ("Layer" + l));
                var layer = new TerrainLayer();
                Texture2D diffuse = LoadTexture(ls["diffuse"], warnings, "layer " + lname);
                if (diffuse == null)
                {
                    string colPath = assetDir + "/Layers/" + lname + "_Color.png";
                    diffuse = SolidTexture(colPath, LightingCommands.Col(ls["color"], Color.gray));
                    assets.Add(colPath);
                }
                layer.diffuseTexture = diffuse;
                Texture2D normal = LoadTexture(ls["normal"], warnings, "layer " + lname + " normal");
                if (normal != null) layer.normalMapTexture = normal;
                float tile = Mathf.Clamp((float)JUtil.Double(ls["tileSize"], 8), 0.1f, 1000f);
                layer.tileSize = new Vector2(tile, tile);
                string lpath = assetDir + "/Layers/" + lname + ".terrainlayer";
                Replace(lpath, layer);
                assets.Add(lpath);
                layers[l] = layer;
            }
            td.terrainLayers = layers;
            td.alphamapResolution = ar;
            int arUsed = td.alphamapResolution;
            if (arUsed != ar) warnings.Add("alphamap resolution clamped by Unity to " + arUsed);
            var alpha = new float[arUsed, arUsed, nl];
            for (int z = 0; z < arUsed; z++)
            {
                for (int x = 0; x < arUsed; x++)
                {
                    int sx = Math.Min(ar - 1, x * ar / arUsed), sz2 = Math.Min(ar - 1, z * ar / arUsed);
                    float sum = 0f;
                    for (int l = 0; l < nl; l++)
                    {
                        float w = sb[l * ar * ar + sz2 * ar + sx] / 255f;
                        alpha[z, x, l] = w;
                        sum += w;
                    }
                    if (sum <= 0f) alpha[z, x, 0] = 1f;
                    else for (int l = 0; l < nl; l++) alpha[z, x, l] /= sum;
                }
            }
            td.SetAlphamaps(0, 0, alpha);

            // ---- trees
            var protos = new List<TreePrototype>();
            var instances = new List<TreeInstance>();
            if (args["trees"] is JArray trees)
            {
                foreach (JToken t in trees)
                {
                    if (!(t is JObject tr)) continue;
                    GameObject prefab = LoadPrefab(tr["prefab"], warnings, "trees '" + (string)tr["name"] + "'");
                    if (prefab == null) continue;
                    int idx = protos.Count;
                    protos.Add(new TreePrototype { prefab = prefab });
                    if (!(tr["instances"] is JArray inst)) continue;
                    foreach (JToken p in inst)
                    {
                        if (instances.Count >= MaxTrees) break;
                        if (!(p is JArray a) || a.Count < 4) continue;
                        float s = Mathf.Clamp((float)JUtil.Double(a[2], 1), 0.01f, 100f);
                        instances.Add(new TreeInstance
                        {
                            position = new Vector3(Mathf.Clamp01((float)JUtil.Double(a[0], 0)), 0f, Mathf.Clamp01((float)JUtil.Double(a[1], 0))),
                            widthScale = s,
                            heightScale = s,
                            rotation = (float)JUtil.Double(a[3], 0) * Mathf.Deg2Rad,
                            color = Color.white,
                            lightmapColor = Color.white,
                            prototypeIndex = idx,
                        });
                    }
                }
            }
            td.treePrototypes = protos.ToArray();
            td.SetTreeInstances(instances.ToArray(), true);

            // ---- details
            int dr = Math.Max(32, Math.Min(1024, CliArgs.Int(args, "detailResolution", 512)));
            var dprotos = new List<DetailPrototype>();
            var dmaps = new List<int[,]>();
            if (args["details"] is JArray details)
            {
                foreach (JToken d in details)
                {
                    if (!(d is JObject de)) continue;
                    string dname = (string)de["name"] ?? "Details";
                    var proto = new DetailPrototype();
                    string prefabPath = (string)de["prefab"];
                    if (!string.IsNullOrEmpty(prefabPath))
                    {
                        GameObject prefab = LoadPrefab(prefabPath, warnings, "details '" + dname + "'");
                        if (prefab == null) continue;
                        proto.prototype = prefab;
                        proto.usePrototypeMesh = true;
                        proto.renderMode = DetailRenderMode.VertexLit;
                        proto.useInstancing = true;
                    }
                    else
                    {
                        Texture2D tex = LoadTexture(de["texture"], warnings, "details '" + dname + "'");
                        if (tex == null)
                        {
                            warnings.Add("details '" + dname + "': set a prefab or grass texture — skipped");
                            continue;
                        }
                        proto.prototypeTexture = tex;
                        proto.usePrototypeMesh = false;
                        proto.renderMode = DetailRenderMode.GrassBillboard;
                    }
                    byte[] db = ReadProjectFile((string)de["path"], (long)dr * dr, "detail map '" + dname + "'");
                    var map = new int[dr, dr];
                    for (int z = 0; z < dr; z++)
                        for (int x = 0; x < dr; x++)
                            map[z, x] = Math.Min(16, (int)db[z * dr + x]);
                    dprotos.Add(proto);
                    dmaps.Add(map);
                }
            }
            if (dprotos.Count > 0)
            {
                td.SetDetailResolution(dr, 32);
                td.SetDetailScatterMode(DetailScatterMode.InstanceCountMode);
                td.detailPrototypes = dprotos.ToArray();
                for (int i = 0; i < dmaps.Count; i++) td.SetDetailLayer(0, 0, i, dmaps[i]);
            }
            EditorUtility.SetDirty(td);

            // ---- GameObject
            GameObject go = Terrain.CreateTerrainGameObject(td);
            go.name = rootName;
            if (go.scene != scene) SceneManager.MoveGameObjectToScene(go, scene);
            Vector3 pos = new Vector3(-size.x * 0.5f, 0f, -size.z * 0.5f);
            if (args["position"] is JArray pa && pa.Count >= 3)
                pos = new Vector3((float)JUtil.Double(pa[0], pos.x), (float)JUtil.Double(pa[1], 0), (float)JUtil.Double(pa[2], pos.z));
            go.transform.position = pos;
            Terrain terrain = go.GetComponent<Terrain>();
            terrain.treeBillboardDistance = 150f;
            terrain.detailObjectDistance = 80f;
            Undo.RegisterCreatedObjectUndo(go, "Studio terrain build");

            // ---- props
            int props = 0;
            if (args["props"] is JArray propSets)
            {
                Transform propsRoot = new GameObject("Props").transform;
                propsRoot.SetParent(go.transform, false);
                foreach (JToken t in propSets)
                {
                    if (!(t is JObject pr)) continue;
                    string pname = (string)pr["name"] ?? "Props";
                    GameObject prefab = LoadPrefab(pr["prefab"], warnings, "props '" + pname + "'");
                    if (prefab == null || !(pr["instances"] is JArray inst)) continue;
                    bool align = JUtil.Bool(pr["alignToNormal"], false);
                    Transform group = new GameObject(Clean(pname)).transform;
                    group.SetParent(propsRoot, false);
                    foreach (JToken p in inst)
                    {
                        if (props >= MaxProps)
                        {
                            warnings.Add("prop cap (" + MaxProps + ") reached");
                            break;
                        }
                        if (!(p is JArray a) || a.Count < 4) continue;
                        float nx = Mathf.Clamp01((float)JUtil.Double(a[0], 0)), nz = Mathf.Clamp01((float)JUtil.Double(a[1], 0));
                        var world = pos + new Vector3(nx * size.x, 0f, nz * size.z);
                        world.y = pos.y + td.GetInterpolatedHeight(nx, nz);
                        Quaternion rot = Quaternion.Euler(0f, (float)JUtil.Double(a[3], 0), 0f);
                        if (align) rot = Quaternion.FromToRotation(Vector3.up, td.GetInterpolatedNormal(nx, nz)) * rot;
                        var inst2 = (GameObject)PrefabUtility.InstantiatePrefab(prefab, scene);
                        inst2.transform.SetParent(group, true);
                        inst2.transform.SetPositionAndRotation(world, rot);
                        float s = Mathf.Clamp((float)JUtil.Double(a[2], 1), 0.01f, 100f);
                        inst2.transform.localScale = inst2.transform.localScale * s;
                        props++;
                    }
                }
            }

            AssetDatabase.SaveAssets();
            EditorSceneManager.MarkSceneDirty(scene);
            bool saved = false;
            if (CliArgs.Bool(args, "save", true) && !string.IsNullOrEmpty(scene.path))
            {
                saved = EditorSceneManager.SaveScene(scene);
                if (saved) assets.Add(scene.path);
            }
            Selection.activeGameObject = go;
            return new JObject
            {
                ["root"] = rootName,
                ["scene"] = scene.path,
                ["createdScene"] = createdScene,
                ["terrainData"] = tdPath,
                ["resolution"] = res,
                ["size"] = new JArray(size.x, size.y, size.z),
                ["layers"] = nl,
                ["treePrototypes"] = protos.Count,
                ["trees"] = instances.Count,
                ["props"] = props,
                ["detailLayers"] = dprotos.Count,
                ["saved"] = saved,
                ["assets"] = assets,
                ["warnings"] = warnings,
            };
        }

        // ------------------------------------------------------------------ prop_scatter

        [CliCommand("prop_scatter",
            Description = "Scatter a prefab on an object's colliders: bounds (for the studio's Poisson-disk planner) or place (ray-cast the planned points and instantiate).")]
        public static object Scatter(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("exit Play Mode before scattering props");
            Scene scene = SceneManager.GetActiveScene();
            GameObject target = SceneContainer.ForScene(scene).Find(CliArgs.RequireStr(args, "target"));
            var cols = new List<Collider>();
            foreach (Collider c in target.GetComponentsInChildren<Collider>(false))
            {
                if (c.enabled && !c.isTrigger) cols.Add(c);
            }
            if (cols.Count == 0) throw new CliException("'" + target.name + "' has no colliders to ray-cast against — add a MeshCollider (or use terrain_build for terrains)");
            Bounds b = cols[0].bounds;
            foreach (Collider c in cols) b.Encapsulate(c.bounds);
            string action = CliArgs.Str(args, "action", "bounds");
            if (action == "bounds")
                return new JObject { ["bounds"] = new JObject { ["min"] = new JArray(b.min.x, b.min.y, b.min.z), ["max"] = new JArray(b.max.x, b.max.y, b.max.z) }, ["colliders"] = cols.Count };
            if (action != "place") throw new CliException("action must be bounds or place");

            GameObject prefab = AssetDatabase.LoadAssetAtPath<GameObject>(ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "prefab")));
            if (prefab == null) throw new CliException("prefab not found: " + CliArgs.Str(args, "prefab"));
            float maxSlope = Mathf.Clamp(CliArgs.Float(args, "maxSlope", 35f), 0f, 90f);
            bool align = CliArgs.Bool(args, "alignToNormal", false);
            if (!(args["points"] is JArray pts)) throw new CliException("points are required");

            // ray-cast everything first so new instances never block later rays
            Physics.SyncTransforms();
            var hits = new List<KeyValuePair<RaycastHit, JArray>>();
            int missed = 0, steep = 0;
            float top = b.max.y + 1f, depth = b.size.y + 2f;
            foreach (JToken t in pts)
            {
                if (hits.Count >= MaxProps) break;
                if (!(t is JArray p) || p.Count < 4) continue;
                var origin = new Vector3((float)JUtil.Double(p[0], 0), top, (float)JUtil.Double(p[1], 0));
                RaycastHit best = default;
                bool found = false;
                foreach (RaycastHit h in Physics.RaycastAll(origin, Vector3.down, depth, Physics.DefaultRaycastLayers, QueryTriggerInteraction.Ignore))
                {
                    if (!h.collider.transform.IsChildOf(target.transform)) continue;
                    if (!found || h.distance < best.distance) { best = h; found = true; }
                }
                if (!found) { missed++; continue; }
                if (Vector3.Angle(best.normal, Vector3.up) > maxSlope) { steep++; continue; }
                hits.Add(new KeyValuePair<RaycastHit, JArray>(best, p));
            }

            string groupName = "Scatter_" + prefab.name;
            Transform old = target.transform.Find(groupName);
            if (old != null) Undo.DestroyObjectImmediate(old.gameObject);
            var group = new GameObject(groupName).transform;
            group.SetParent(target.transform, false);
            Undo.RegisterCreatedObjectUndo(group.gameObject, "Studio prop scatter");
            foreach (KeyValuePair<RaycastHit, JArray> kv in hits)
            {
                JArray p = kv.Value;
                Quaternion rot = Quaternion.Euler(0f, (float)JUtil.Double(p[2], 0), 0f);
                if (align) rot = Quaternion.FromToRotation(Vector3.up, kv.Key.normal) * rot;
                var go = (GameObject)PrefabUtility.InstantiatePrefab(prefab, scene);
                go.transform.SetParent(group, true);
                go.transform.SetPositionAndRotation(kv.Key.point, rot);
                go.transform.localScale = go.transform.localScale * Mathf.Clamp((float)JUtil.Double(p[3], 1), 0.01f, 100f);
            }
            EditorSceneManager.MarkSceneDirty(scene);
            bool saved = CliArgs.Bool(args, "save", true) && !string.IsNullOrEmpty(scene.path) && EditorSceneManager.SaveScene(scene);
            return new JObject
            {
                ["placed"] = hits.Count,
                ["missed"] = missed,
                ["tooSteep"] = steep,
                ["group"] = JsonValue.HierarchyPath(group),
                ["saved"] = saved,
                ["assets"] = string.IsNullOrEmpty(scene.path) ? new JArray() : new JArray(scene.path),
            };
        }
    }
}
