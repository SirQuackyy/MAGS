using System;
using System.Collections.Generic;
using System.IO;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.SceneManagement;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Material library (0.9.0): <c>material_pbr_create</c> (a Lit/Standard material from a studio
    /// PBR texture set, with texture importers configured), <c>material_list</c> (every material in
    /// Assets/ with shader, texture slots and cached thumbnails) and <c>material_apply</c> (assign a
    /// material to renderers, Undo-able).
    /// </summary>
    internal static class MaterialLibraryCommands
    {
        const int MaxList = 5000;
        const string ThumbDir = "Library/AgentBridge/thumbs";

        [CliCommand("material_pbr_create", Description = "Create/update a Lit (URP) or Standard material from a PBR texture set; configures the texture importers (normal map type, linear data maps, repeat wrap) and tiling.")]
        public static object PbrCreate(JObject args)
        {
            string path = AssetFieldWriter.RequireAssetPath(args, "path", ".mat");
            var textures = args["textures"] as JObject ?? throw new CliException("textures {baseMap, normalMap?, metallicMap?, occlusionMap?, heightMap?} is required");
            bool configure = CliArgs.Bool(args, "configureImporters", true);
            bool useHeight = CliArgs.Bool(args, "useHeight", false);
            var configured = new JArray();
            var warnings = new JArray();

            // 1. importer settings first so the material binds correctly typed textures
            foreach (KeyValuePair<string, JToken> kv in textures)
            {
                string texPath = ProjectPaths.NormalizeAssetPath((string)kv.Value);
                if (!(AssetImporter.GetAtPath(texPath) is TextureImporter ti))
                {
                    throw new CliException($"textures.{kv.Key}: no texture at {texPath}");
                }
                if (!configure) continue;
                bool changed = false;
                if (kv.Key == "normalMap" && ti.textureType != TextureImporterType.NormalMap)
                {
                    ti.textureType = TextureImporterType.NormalMap;
                    changed = true;
                }
                bool data = kv.Key == "metallicMap" || kv.Key == "occlusionMap" || kv.Key == "heightMap";
                if (data && ti.sRGBTexture)
                {
                    ti.sRGBTexture = false;
                    changed = true;
                }
                if (ti.wrapMode != TextureWrapMode.Repeat)
                {
                    ti.wrapMode = TextureWrapMode.Repeat;
                    changed = true;
                }
                if (changed)
                {
                    ti.SaveAndReimport();
                    configured.Add(texPath);
                }
            }

            // 2. the material itself (shared code path with create_material)
            var createArgs = new JObject
            {
                ["path"] = path,
                ["overwrite"] = CliArgs.Bool(args, "overwrite", true),
                ["metallic"] = CliArgs.Float(args, "metallic", 0f),
                ["smoothness"] = CliArgs.Float(args, "smoothness", 1f),
            };
            if (!string.IsNullOrEmpty(CliArgs.Str(args, "shader"))) createArgs["shader"] = CliArgs.Str(args, "shader");
            var slots = new JObject();
            foreach (KeyValuePair<string, JToken> kv in textures)
            {
                if (kv.Key == "heightMap") continue;
                slots[kv.Key] = kv.Value;
            }
            createArgs["textures"] = slots;
            var created = (JObject)CreateMaterialCommand.Run(createArgs);

            Material m = AssetDatabase.LoadAssetAtPath<Material>(path);
            if (m == null) throw new CliException("material was not created at " + path);
            // smoothness comes from the metallic map's alpha; the float becomes its scale
            if (textures["metallicMap"] != null)
            {
                if (m.HasProperty("_SmoothnessTextureChannel")) m.SetFloat("_SmoothnessTextureChannel", 0f);
                if (m.HasProperty("_GlossMapScale")) m.SetFloat("_GlossMapScale", CliArgs.Float(args, "smoothness", 1f));
            }
            if (useHeight && textures["heightMap"] != null)
            {
                var h = AssetDatabase.LoadAssetAtPath<Texture>(ProjectPaths.NormalizeAssetPath((string)textures["heightMap"]));
                if (h != null && m.HasProperty("_ParallaxMap"))
                {
                    m.SetTexture("_ParallaxMap", h);
                    if (m.HasProperty("_Parallax")) m.SetFloat("_Parallax", Mathf.Clamp(CliArgs.Float(args, "parallax", 0.02f), 0.005f, 0.08f));
                    m.EnableKeyword("_PARALLAXMAP");
                }
                else
                {
                    warnings.Add($"shader {m.shader.name} has no _ParallaxMap; height map not assigned");
                }
            }
            if (args["tiling"] is JArray t && t.Count == 2)
            {
                m.mainTextureScale = new Vector2(t[0].ToObject<float>(), t[1].ToObject<float>());
            }
            EditorUtility.SetDirty(m);
            AssetDatabase.SaveAssets();
            created["importersConfigured"] = configured;
            if (created["warnings"] is JArray w)
            {
                foreach (JToken x in warnings) w.Add(x);
            }
            return created;
        }

        [CliCommand("material_list", Description = "List materials under Assets/ (or a folder) with shader, texture slots (path + GUID) and optional cached thumbnails.")]
        public static object List(JObject args)
        {
            string folder = CliArgs.Str(args, "folder", "Assets");
            if (!folder.StartsWith("Assets", StringComparison.Ordinal)) throw new CliException("folder must be under Assets/");
            int limit = Mathf.Clamp(CliArgs.Int(args, "limit", 1000), 1, MaxList);
            bool thumbs = CliArgs.Bool(args, "thumbnails", false);
            int thumbLimit = Mathf.Clamp(CliArgs.Int(args, "thumbnailLimit", 200), 0, 1000);
            string[] guids = AssetDatabase.FindAssets("t:Material", new[] { folder });
            var list = new JArray();
            int made = 0;
            bool pending = false;
            foreach (string guid in guids)
            {
                if (list.Count >= limit) break;
                string p = AssetDatabase.GUIDToAssetPath(guid);
                if (!p.EndsWith(".mat", StringComparison.OrdinalIgnoreCase)) continue;
                var m = AssetDatabase.LoadAssetAtPath<Material>(p);
                if (m == null) continue;
                var tex = new JObject();
                foreach (string prop in m.GetTexturePropertyNames())
                {
                    Texture t = m.GetTexture(prop);
                    if (t == null) continue;
                    string tp = AssetDatabase.GetAssetPath(t);
                    if (string.IsNullOrEmpty(tp)) continue;
                    tex[prop] = new JObject { ["path"] = tp, ["guid"] = AssetDatabase.AssetPathToGUID(tp) };
                }
                var entry = new JObject
                {
                    ["path"] = p,
                    ["guid"] = guid,
                    ["name"] = m.name,
                    ["shader"] = m.shader != null ? m.shader.name : null,
                    ["textures"] = tex,
                };
                if (thumbs && made < thumbLimit)
                {
                    string file = Thumbnail(m, guid, ref pending);
                    if (file != null)
                    {
                        entry["thumbnail"] = file;
                        made++;
                    }
                }
                list.Add(entry);
            }
            return new JObject { ["materials"] = list, ["total"] = guids.Length, ["thumbnailsPending"] = pending };
        }

        /// <summary>Cached PNG of the asset preview (refreshed when the material file is newer).</summary>
        static string Thumbnail(Material m, string guid, ref bool pending)
        {
            string dir = ProjectPaths.Full(ThumbDir);
            string file = Path.Combine(dir, guid + ".png");
            string matFile = ProjectPaths.Full(AssetDatabase.GUIDToAssetPath(guid));
            if (File.Exists(file) && File.Exists(matFile) && File.GetLastWriteTimeUtc(file) >= File.GetLastWriteTimeUtc(matFile))
            {
                return file.Replace('\\', '/');
            }
            Texture2D preview = AssetPreview.GetAssetPreview(m);
            if (preview == null)
            {
                pending = pending || AssetPreview.IsLoadingAssetPreviews();
                return null;
            }
            Directory.CreateDirectory(dir);
            File.WriteAllBytes(file, EncodeReadable(preview));
            return file.Replace('\\', '/');
        }

        /// <summary>Asset previews are not always CPU-readable: copy through a temporary RenderTexture.</summary>
        internal static byte[] EncodeReadable(Texture2D src)
        {
            RenderTexture rt = RenderTexture.GetTemporary(src.width, src.height, 0, RenderTextureFormat.ARGB32, RenderTextureReadWrite.sRGB);
            RenderTexture previous = RenderTexture.active;
            try
            {
                Graphics.Blit(src, rt);
                RenderTexture.active = rt;
                var copy = new Texture2D(src.width, src.height, TextureFormat.RGBA32, false);
                copy.ReadPixels(new Rect(0, 0, src.width, src.height), 0, 0);
                copy.Apply();
                byte[] png = copy.EncodeToPNG();
                UnityEngine.Object.DestroyImmediate(copy);
                return png;
            }
            finally
            {
                RenderTexture.active = previous;
                RenderTexture.ReleaseTemporary(rt);
            }
        }

        [CliCommand("material_apply", Description = "Assign a material to the renderers of GameObjects (hierarchy paths) or the current Selection; Undo-able.")]
        public static object Apply(JObject args)
        {
            string matPath = AssetFieldWriter.RequireAssetPath(args, "material", ".mat");
            var mat = AssetDatabase.LoadAssetAtPath<Material>(matPath) ?? throw new CliException("material not found: " + matPath);
            int slot = CliArgs.Int(args, "slot", -1);
            var targets = new List<GameObject>();
            if (args["targets"] is JArray paths && paths.Count > 0)
            {
                foreach (JToken p in paths)
                {
                    GameObject go = GameObject.Find((string)p);
                    if (go == null) throw new CliException("no active GameObject at " + (string)p);
                    targets.Add(go);
                }
            }
            else if (CliArgs.Bool(args, "selection", false))
            {
                targets.AddRange(Selection.gameObjects);
                if (targets.Count == 0) throw new CliException("nothing is selected in the Editor");
            }
            else
            {
                throw new CliException("pass targets [hierarchy paths] or selection:true");
            }
            var applied = new JArray();
            var skipped = new JArray();
            int group = Undo.GetCurrentGroup();
            Undo.SetCurrentGroupName("Apply material " + mat.name);
            foreach (GameObject go in targets)
            {
                var renderer = go.GetComponent<Renderer>();
                if (renderer == null)
                {
                    skipped.Add(go.name + " (no Renderer)");
                    continue;
                }
                Undo.RecordObject(renderer, "Apply material");
                Material[] mats = renderer.sharedMaterials;
                if (mats.Length == 0) mats = new Material[1];
                if (slot >= 0)
                {
                    if (slot >= mats.Length)
                    {
                        skipped.Add($"{go.name} (has {mats.Length} slots)");
                        continue;
                    }
                    mats[slot] = mat;
                }
                else
                {
                    for (int i = 0; i < mats.Length; i++) mats[i] = mat;
                }
                renderer.sharedMaterials = mats;
                if (go.scene.IsValid()) EditorSceneManager.MarkSceneDirty(go.scene);
                applied.Add(go.name);
            }
            Undo.CollapseUndoOperations(group);
            return new JObject { ["material"] = matPath, ["applied"] = applied, ["skipped"] = skipped };
        }
    }
}
