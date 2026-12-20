using System;
using System.Collections.Generic;
using System.IO;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.AssetImporters;
using UnityEngine;
using UnityEngine.Rendering;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Read-only report of texture / audio / model import settings for one build platform, used by
    /// the studio's build-size audit (the rules live in the studio; this only reports facts).
    /// </summary>
    internal static class ImportAuditCommand
    {
        /// <summary>Studio platform names -> importer override platform names.</summary>
        internal static string PlatformName(string p)
        {
            switch ((p ?? "").Trim().ToLowerInvariant())
            {
                case "android": return "Android";
                case "ios":
                case "iphone": return "iPhone";
                case "webgl":
                case "web": return "WebGL";
                default: return "Standalone";
            }
        }

        [CliCommand("import_audit", Description = "Report texture/audio/model import settings for one platform (studio size audit).")]
        public static object Run(JObject args)
        {
            string platform = PlatformName(CliArgs.Str(args, "platform", "standalone"));
            int limit = Math.Max(1, Math.Min(CliArgs.Int(args, "limit", 3000), 20000));
            bool includeAudio = CliArgs.Bool(args, "audio", true);
            string[] folders = CliArgs.StrArray(args, "folders");
            string[] paths = CliArgs.StrArray(args, "paths");

            var roots = new List<string>();
            foreach (string f in folders ?? new[] { "Assets" })
            {
                string n = ProjectPaths.NormalizeAssetPath(f);
                if (AssetDatabase.IsValidFolder(n)) roots.Add(n);
            }
            if (roots.Count == 0) roots.Add("Assets");

            var textures = new JArray();
            var audio = new JArray();
            var models = new JArray();
            int count = 0;
            bool truncated = false;

            foreach (string path in Collect(roots, paths, "t:Texture2D"))
            {
                if (count >= limit) { truncated = true; break; }
                if (!(AssetImporter.GetAtPath(path) is TextureImporter ti)) continue;
                textures.Add(Texture(ti, path, platform));
                count++;
            }
            if (includeAudio)
            {
                foreach (string path in Collect(roots, paths, "t:AudioClip"))
                {
                    if (count >= limit) { truncated = true; break; }
                    if (!(AssetImporter.GetAtPath(path) is AudioImporter ai)) continue;
                    audio.Add(Audio(ai, path, platform));
                    count++;
                }
            }
            foreach (string path in CollectModels(roots, paths))
            {
                if (count >= limit) { truncated = true; break; }
                var importer = AssetImporter.GetAtPath(path);
                var root = AssetDatabase.LoadAssetAtPath<GameObject>(path);
                if (root == null || !(importer is ModelImporter || (importer is ScriptedImporter && IsGltf(path))))
                    continue;
                models.Add(Model(importer as ModelImporter, path, root));
                count++;
            }

            return new JObject
            {
                ["platform"] = platform,
                ["textures"] = textures,
                ["audio"] = audio,
                ["models"] = models,
                ["truncated"] = truncated,
            };
        }

        static IEnumerable<string> Collect(List<string> roots, string[] paths, string filter)
        {
            var seen = new HashSet<string>(StringComparer.Ordinal);
            if (paths != null && paths.Length > 0)
            {
                foreach (string p in paths)
                {
                    string n = ProjectPaths.NormalizeAssetPath(p);
                    if (seen.Add(n)) yield return n;
                }
                yield break;
            }
            foreach (string guid in AssetDatabase.FindAssets(filter, roots.ToArray()))
            {
                string p = AssetDatabase.GUIDToAssetPath(guid);
                if (string.IsNullOrEmpty(p) || !p.StartsWith("Assets/", StringComparison.Ordinal)) continue;
                if (p.Contains("/Editor/") || p.Contains("/_Unused/")) continue;
                if (seen.Add(p)) yield return p;
            }
        }

        static bool IsGltf(string path)
        {
            string extension = Path.GetExtension(path);
            return string.Equals(extension, ".glb", StringComparison.OrdinalIgnoreCase)
                || string.Equals(extension, ".gltf", StringComparison.OrdinalIgnoreCase);
        }

        static IEnumerable<string> CollectModels(List<string> roots, string[] paths)
        {
            var seen = new HashSet<string>(StringComparer.Ordinal);
            foreach (string path in Collect(roots, paths, "t:Model"))
                if (seen.Add(path)) yield return path;
            if (paths != null && paths.Length > 0) yield break;
            // Imported glTF scenes are scripted-importer GameObjects, not ModelImporter assets.
            foreach (string path in Collect(roots, null, "t:GameObject"))
                if (IsGltf(path) && seen.Add(path)) yield return path;
        }

        static long FileBytes(string path)
        {
            try { return new FileInfo(ProjectPaths.Full(path)).Length; }
            catch (Exception) { return 0; }
        }

        static JObject Texture(TextureImporter ti, string path, string platform)
        {
            ti.GetSourceTextureWidthAndHeight(out int w, out int h);
            TextureImporterPlatformSettings ps = ti.GetPlatformTextureSettings(platform);
            TextureImporterPlatformSettings def = ti.GetDefaultPlatformTextureSettings();
            bool overridden = ps != null && ps.overridden;
            int maxSize = overridden ? ps.maxTextureSize : def.maxTextureSize;
            TextureImporterCompression compression = overridden ? ps.textureCompression : def.textureCompression;
            string format = overridden ? ps.format.ToString() : "Automatic";
            string auto = "";
            try { auto = ti.GetAutomaticFormat(platform).ToString(); }
            catch (Exception) { /* unknown platform module: leave empty */ }
            return new JObject
            {
                ["path"] = path,
                ["width"] = w,
                ["height"] = h,
                ["maxSize"] = maxSize,
                ["format"] = format,
                ["autoFormat"] = auto,
                ["compression"] = compression.ToString(),
                ["overridden"] = overridden,
                ["mipmaps"] = ti.mipmapEnabled,
                ["textureType"] = ti.textureType.ToString(),
                ["srgb"] = ti.sRGBTexture,
                ["npotScale"] = ti.npotScale.ToString(),
                ["readable"] = ti.isReadable,
                ["filterMode"] = ti.filterMode.ToString(),
                ["fileBytes"] = FileBytes(path),
            };
        }

        static JObject Audio(AudioImporter ai, string path, string platform)
        {
            bool overridden = ai.ContainsSampleSettingsOverride(platform);
            AudioImporterSampleSettings s = overridden ? ai.GetOverrideSampleSettings(platform) : ai.defaultSampleSettings;
            var clip = AssetDatabase.LoadAssetAtPath<AudioClip>(path);
            return new JObject
            {
                ["path"] = path,
                ["length"] = clip != null ? Math.Round(clip.length, 3) : 0.0,
                ["channels"] = clip != null ? clip.channels : 0,
                ["frequency"] = clip != null ? clip.frequency : 0,
                ["loadType"] = s.loadType.ToString(),
                ["compressionFormat"] = s.compressionFormat.ToString(),
                ["quality"] = Math.Round(s.quality, 3),
                ["sampleRateSetting"] = s.sampleRateSetting.ToString(),
                ["sampleRate"] = (long)s.sampleRateOverride,
                ["forceToMono"] = ai.forceToMono,
                ["overridden"] = overridden,
                ["fileBytes"] = FileBytes(path),
            };
        }

        static JObject Model(ModelImporter mi, string path, GameObject root)
        {
            long triangles = 0, vertices = 0;
            int meshes = 0, uvChannels = 0, blendShapes = 0;
            foreach (UnityEngine.Object o in AssetDatabase.LoadAllAssetsAtPath(path))
            {
                if (!(o is Mesh m)) continue;
                meshes++;
                vertices += m.vertexCount;
                for (int i = 0; i < m.subMeshCount; i++)
                    if (m.GetTopology(i) == MeshTopology.Triangles) triangles += m.GetIndexCount(i) / 3;
                blendShapes += m.blendShapeCount;
                int uv = 0;
                for (int c = 0; c < 8; c++)
                {
                    if (m.HasVertexAttribute((VertexAttribute)((int)VertexAttribute.TexCoord0 + c))) uv++;
                }
                uvChannels = Math.Max(uvChannels, uv);
            }
            bool skinned = root.GetComponentInChildren<SkinnedMeshRenderer>(true) != null;
            bool lod = root.GetComponentInChildren<LODGroup>(true) != null;
            if (!lod)
            {
                // a LODGroup prefab made by lod_group_create next to the model
                string dir = Path.GetDirectoryName(path)?.Replace('\\', '/') ?? "Assets";
                string stem = Path.GetFileNameWithoutExtension(path);
                lod = AssetDatabase.LoadAssetAtPath<GameObject>(dir + "/" + stem + "_LODs.prefab") != null;
            }
            return new JObject
            {
                ["path"] = path,
                ["triangles"] = triangles,
                ["vertices"] = vertices,
                ["meshes"] = meshes,
                ["readable"] = mi != null && mi.isReadable,
                ["meshCompression"] = mi == null ? "" : mi.meshCompression.ToString(),
                ["uvChannels"] = uvChannels,
                ["blendShapes"] = blendShapes,
                ["skinned"] = skinned,
                ["hasLodGroup"] = lod,
                ["fileBytes"] = FileBytes(path),
            };
        }
    }
}
