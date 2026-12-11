using System;
using System.Collections.Generic;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Apply import-setting fixes from the studio's size audit. Each item returns the previous
    /// values so the studio can undo the batch by applying them again. Platform-specific settings
    /// (max size, format, compression; audio load type / codec / sample rate) go into that
    /// platform's override. Only assets under Assets/ are touched; never .meta text.
    /// </summary>
    internal static class ImportFixCommand
    {
        static readonly string[] TextureFormats =
        {
            "Automatic", "ASTC_4x4", "ASTC_5x5", "ASTC_6x6", "ASTC_8x8", "ASTC_10x10", "ASTC_12x12",
            "ETC2_RGB4", "ETC2_RGBA8", "DXT1", "DXT5", "BC4", "BC5", "BC6H", "BC7", "RGBA32", "RGB24",
        };
        static readonly string[] TextureTypes = { "Default", "NormalMap", "Sprite" };

        [CliCommand("import_fix", Description = "Apply import-setting fixes (returns previous values for undo).")]
        public static object Run(JObject args)
        {
            string platform = ImportAuditCommand.PlatformName(CliArgs.Str(args, "platform", "standalone"));
            if (!(args["fixes"] is JArray fixes) || fixes.Count == 0) throw new CliException("fixes must be a non-empty array of {path, kind, settings}");
            if (fixes.Count > 2000) throw new CliException("at most 2000 fixes per call");
            bool dryRun = CliArgs.Bool(args, "dryRun", false);

            var applied = new JArray();
            var errors = new JArray();
            var importers = new List<AssetImporter>();
            foreach (JToken t in fixes)
            {
                string path = null;
                try
                {
                    if (!(t is JObject fx)) throw new CliException("each fix must be an object");
                    path = ProjectPaths.NormalizeAssetPath((string)fx["path"]);
                    if (!path.StartsWith("Assets/", StringComparison.Ordinal)) throw new CliException("only assets under Assets/ can be changed");
                    var settings = fx["settings"] as JObject ?? throw new CliException("settings must be an object");
                    string kind = (string)fx["kind"] ?? "";
                    AssetImporter importer = AssetImporter.GetAtPath(path);
                    if (importer == null) throw new CliException("no importer (is the asset imported?)");
                    var previous = new JObject();
                    switch (kind)
                    {
                        case "texture":
                            if (!(importer is TextureImporter ti)) throw new CliException("not a texture");
                            ApplyTexture(ti, platform, settings, previous, dryRun);
                            break;
                        case "audio":
                            if (!(importer is AudioImporter ai)) throw new CliException("not an audio clip");
                            ApplyAudio(ai, platform, settings, previous, dryRun);
                            break;
                        case "model":
                            if (!(importer is ModelImporter mi)) throw new CliException("not a model");
                            ApplyModel(mi, settings, previous, dryRun);
                            break;
                        default:
                            throw new CliException("kind must be texture, audio or model");
                    }
                    if (!dryRun) importers.Add(importer);
                    applied.Add(new JObject { ["path"] = path, ["kind"] = kind, ["previous"] = previous, ["applied"] = settings });
                }
                catch (Exception e)
                {
                    errors.Add(new JObject { ["path"] = path, ["error"] = e.Message });
                }
            }

            if (!dryRun && importers.Count > 0)
            {
                AssetDatabase.StartAssetEditing();
                try
                {
                    foreach (AssetImporter imp in importers) imp.SaveAndReimport();
                }
                finally
                {
                    AssetDatabase.StopAssetEditing();
                }
            }
            return new JObject { ["platform"] = platform, ["dryRun"] = dryRun, ["applied"] = applied, ["errors"] = errors };
        }

        static T ParseEnum<T>(JToken v, string[] allowed, string what) where T : struct
        {
            string s = (string)v;
            if (allowed != null && Array.IndexOf(allowed, s) < 0) throw new CliException(what + " '" + s + "' is not allowed (" + string.Join(", ", allowed) + ")");
            if (string.IsNullOrEmpty(s) || char.IsDigit(s[0]) || s[0] == '-' || !Enum.TryParse(s, false, out T e) || !Enum.IsDefined(typeof(T), e))
                throw new CliException("unknown " + what + " '" + s + "'");
            return e;
        }

        static void ApplyTexture(TextureImporter ti, string platform, JObject s, JObject previous, bool dryRun)
        {
            bool platformKeys = s["maxSize"] != null || s["format"] != null || s["compression"] != null || s["overridden"] != null;
            if (platformKeys)
            {
                TextureImporterPlatformSettings ps = ti.GetPlatformTextureSettings(platform);
                TextureImporterPlatformSettings def = ti.GetDefaultPlatformTextureSettings();
                previous["overridden"] = ps.overridden;
                previous["maxSize"] = ps.overridden ? ps.maxTextureSize : def.maxTextureSize;
                previous["format"] = ps.overridden ? ps.format.ToString() : "Automatic";
                previous["compression"] = (ps.overridden ? ps.textureCompression : def.textureCompression).ToString();
                if (!ps.overridden)
                {
                    ps.maxTextureSize = def.maxTextureSize;
                    ps.textureCompression = def.textureCompression;
                }
                ps.overridden = s["overridden"] == null || JUtil.Bool(s["overridden"], true);
                if (s["maxSize"] != null)
                {
                    int size = JUtil.Int(s["maxSize"], 0);
                    if (size < 32 || size > 16384 || (size & (size - 1)) != 0) throw new CliException("maxSize must be a power of two between 32 and 16384");
                    ps.maxTextureSize = size;
                }
                if (s["format"] != null) ps.format = ParseEnum<TextureImporterFormat>(s["format"], TextureFormats, "format");
                if (s["compression"] != null) ps.textureCompression = ParseEnum<TextureImporterCompression>(s["compression"], null, "compression");
                if (!dryRun) ti.SetPlatformTextureSettings(ps);
            }
            if (s["mipmaps"] != null)
            {
                previous["mipmaps"] = ti.mipmapEnabled;
                if (!dryRun) ti.mipmapEnabled = JUtil.Bool(s["mipmaps"], ti.mipmapEnabled);
            }
            if (s["srgb"] != null)
            {
                previous["srgb"] = ti.sRGBTexture;
                if (!dryRun) ti.sRGBTexture = JUtil.Bool(s["srgb"], ti.sRGBTexture);
            }
            if (s["readable"] != null)
            {
                previous["readable"] = ti.isReadable;
                if (!dryRun) ti.isReadable = JUtil.Bool(s["readable"], ti.isReadable);
            }
            if (s["textureType"] != null)
            {
                previous["textureType"] = ti.textureType.ToString();
                TextureImporterType type = ParseEnum<TextureImporterType>(s["textureType"], TextureTypes, "textureType");
                if (!dryRun) ti.textureType = type;
            }
            if (s["npotScale"] != null)
            {
                previous["npotScale"] = ti.npotScale.ToString();
                TextureImporterNPOTScale np = ParseEnum<TextureImporterNPOTScale>(s["npotScale"], null, "npotScale");
                if (!dryRun) ti.npotScale = np;
            }
        }

        static void ApplyAudio(AudioImporter ai, string platform, JObject s, JObject previous, bool dryRun)
        {
            bool platformKeys = s["loadType"] != null || s["compressionFormat"] != null || s["quality"] != null || s["sampleRateSetting"] != null || s["sampleRate"] != null || s["overridden"] != null;
            if (platformKeys)
            {
                bool had = ai.ContainsSampleSettingsOverride(platform);
                AudioImporterSampleSettings ss = had ? ai.GetOverrideSampleSettings(platform) : ai.defaultSampleSettings;
                previous["overridden"] = had;
                previous["loadType"] = ss.loadType.ToString();
                previous["compressionFormat"] = ss.compressionFormat.ToString();
                previous["quality"] = Math.Round(ss.quality, 3);
                previous["sampleRateSetting"] = ss.sampleRateSetting.ToString();
                previous["sampleRate"] = (long)ss.sampleRateOverride;
                if (s["loadType"] != null) ss.loadType = ParseEnum<AudioClipLoadType>(s["loadType"], null, "loadType");
                if (s["compressionFormat"] != null) ss.compressionFormat = ParseEnum<AudioCompressionFormat>(s["compressionFormat"], new[] { "PCM", "Vorbis", "ADPCM", "AAC" }, "compressionFormat");
                if (s["quality"] != null) ss.quality = Mathf.Clamp01((float)JUtil.Double(s["quality"], ss.quality));
                if (s["sampleRateSetting"] != null) ss.sampleRateSetting = ParseEnum<AudioSampleRateSetting>(s["sampleRateSetting"], null, "sampleRateSetting");
                if (s["sampleRate"] != null) ss.sampleRateOverride = (uint)Math.Max(8000, Math.Min(JUtil.Int(s["sampleRate"], 44100), 192000));
                if (!dryRun)
                {
                    // undo of a batch that created the override: remove it again
                    if (s["overridden"] != null && !JUtil.Bool(s["overridden"], true)) ai.ClearSampleSettingOverride(platform);
                    else ai.SetOverrideSampleSettings(platform, ss);
                }
            }
            if (s["forceToMono"] != null)
            {
                previous["forceToMono"] = ai.forceToMono;
                if (!dryRun) ai.forceToMono = JUtil.Bool(s["forceToMono"], ai.forceToMono);
            }
        }

        static void ApplyModel(ModelImporter mi, JObject s, JObject previous, bool dryRun)
        {
            if (s["readable"] != null)
            {
                previous["readable"] = mi.isReadable;
                if (!dryRun) mi.isReadable = JUtil.Bool(s["readable"], mi.isReadable);
            }
            if (s["meshCompression"] != null)
            {
                previous["meshCompression"] = mi.meshCompression.ToString();
                ModelImporterMeshCompression c = ParseEnum<ModelImporterMeshCompression>(s["meshCompression"], null, "meshCompression");
                if (!dryRun) mi.meshCompression = c;
            }
        }
    }
}
