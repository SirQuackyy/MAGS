using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.RegularExpressions;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Applies named importer presets (textures, models, audio) plus optional SerializedObject
    /// overrides, then reimports. Never touches .meta files as text.
    /// </summary>
    internal static class ImportSettingsCommand
    {
        static readonly Regex LoopingClipName = new Regex("idle|walk|run|loop|cycle", RegexOptions.IgnoreCase | RegexOptions.CultureInvariant);

        static readonly string[] Presets =
        {
            "sprite-2d", "sprite-ui", "sprite-pixel", "texture-albedo", "texture-normal", "texture-mask", "texture-hdri",
            "model-prop", "model-character", "model-animation",
            "audio-sfx", "audio-music", "audio-ui",
        };

        [CliCommand("import_settings", Description = "Apply an importer preset (sprite/texture/model/audio) with optional overrides and clips.")]
        public static object Run(JObject args)
        {
            string path = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "path"));
            string preset = CliArgs.RequireStr(args, "preset");
            if (!Presets.Contains(preset)) throw new CliException("unknown preset '" + preset + "'. Presets: " + string.Join(", ", Presets));

            AssetImporter importer = AssetImporter.GetAtPath(path);
            if (importer == null) throw new CliException("no importer for " + path + " (is the asset imported?)");

            var applied = new JObject();
            if (preset.StartsWith("sprite-", StringComparison.Ordinal) || preset.StartsWith("texture-", StringComparison.Ordinal))
            {
                if (!(importer is TextureImporter ti)) throw new CliException($"{path} is not a texture (importer: {importer.GetType().Name})");
                ApplyTexturePreset(ti, preset, args, applied);
            }
            else if (preset.StartsWith("model-", StringComparison.Ordinal))
            {
                if (!(importer is ModelImporter mi)) throw new CliException($"{path} is not a model (importer: {importer.GetType().Name})");
                ApplyModelPreset(mi, preset, args, applied);
            }
            else
            {
                if (!(importer is AudioImporter ai)) throw new CliException($"{path} is not an audio clip (importer: {importer.GetType().Name})");
                ApplyAudioPreset(ai, path, preset, applied);
            }

            if (args["overrides"] is JObject overrides && overrides.Count > 0)
                applied["overrides"] = AssetFieldWriter.Apply(importer, overrides);

            importer.SaveAndReimport();
            return new JObject
            {
                ["path"] = path,
                ["importer"] = importer.GetType().Name,
                ["preset"] = preset,
                ["applied"] = applied,
            };
        }

        // ------------------------------------------------------------ textures

        static void ApplyTexturePreset(TextureImporter ti, string preset, JObject args, JObject applied)
        {
            switch (preset)
            {
                case "sprite-2d":
                    ti.textureType = TextureImporterType.Sprite;
                    ti.spriteImportMode = SpriteImportMode.Single;
                    ti.spritePixelsPerUnit = 100f;
                    ti.mipmapEnabled = false;
                    ti.filterMode = FilterMode.Bilinear;
                    ti.textureCompression = TextureImporterCompression.Compressed;
                    ti.alphaIsTransparency = true;
                    break;
                case "sprite-pixel":
                    // Pixel art: nearest-neighbour, no compression artefacts, no mips. Keeps an
                    // existing Multiple (sliced) sheet sliced so this can run after sprite_slice.
                    ti.textureType = TextureImporterType.Sprite;
                    if (ti.spriteImportMode != SpriteImportMode.Multiple)
                        ti.spriteImportMode = SpriteImportMode.Single;
                    float ppu = CliArgs.Float(args, "pixelsPerUnit", 0f);
                    if (ppu > 0f) ti.spritePixelsPerUnit = ppu;
                    ti.mipmapEnabled = false;
                    ti.filterMode = FilterMode.Point;
                    ti.textureCompression = TextureImporterCompression.Uncompressed;
                    ti.alphaIsTransparency = true;
                    ti.wrapMode = TextureWrapMode.Clamp;
                    applied["wrapMode"] = ti.wrapMode.ToString();
                    break;
                case "sprite-ui":
                    ti.textureType = TextureImporterType.Sprite;
                    ti.spriteImportMode = SpriteImportMode.Single;
                    ti.mipmapEnabled = false;
                    ti.filterMode = FilterMode.Bilinear;
                    ti.textureCompression = TextureImporterCompression.CompressedHQ;
                    ti.alphaIsTransparency = true;
                    break;
                case "texture-albedo":
                    ti.textureType = TextureImporterType.Default;
                    ti.sRGBTexture = true;
                    ti.mipmapEnabled = true;
                    ti.textureCompression = TextureImporterCompression.Compressed;
                    break;
                case "texture-normal":
                    ti.textureType = TextureImporterType.NormalMap;
                    ti.mipmapEnabled = true;
                    ti.textureCompression = TextureImporterCompression.Compressed;
                    break;
                case "texture-mask":
                    // Linear data: roughness / metallic / AO / height / packed mask maps.
                    ti.textureType = TextureImporterType.Default;
                    ti.textureShape = TextureImporterShape.Texture2D;
                    ti.sRGBTexture = false;
                    ti.mipmapEnabled = true;
                    ti.textureCompression = TextureImporterCompression.Compressed;
                    break;
                case "texture-hdri":
                    // Equirectangular .hdr/.exr -> cubemap for skyboxes and reflection probes.
                    // CompressedHQ picks an HDR format (BC6H on desktop) instead of clamping to LDR.
                    ti.textureType = TextureImporterType.Default;
                    ti.textureShape = TextureImporterShape.TextureCube;
                    ti.generateCubemap = TextureImporterGenerateCubemap.AutoCubemap;
                    ti.sRGBTexture = false;
                    ti.mipmapEnabled = true;
                    ti.textureCompression = TextureImporterCompression.CompressedHQ;
                    break;
            }
            applied["textureType"] = ti.textureType.ToString();
            if (ti.textureType == TextureImporterType.Sprite)
            {
                applied["spriteImportMode"] = ti.spriteImportMode.ToString();
                applied["spritePixelsPerUnit"] = ti.spritePixelsPerUnit;
                applied["alphaIsTransparency"] = ti.alphaIsTransparency;
            }
            applied["sRGBTexture"] = ti.sRGBTexture;
            applied["mipmapEnabled"] = ti.mipmapEnabled;
            applied["filterMode"] = ti.filterMode.ToString();
            applied["textureCompression"] = ti.textureCompression.ToString();
            applied["textureShape"] = ti.textureShape.ToString();
        }

        // ------------------------------------------------------------ models

        static void ApplyModelPreset(ModelImporter mi, string preset, JObject args, JObject applied)
        {
            bool humanoid = CliArgs.Bool(args, "humanoid", false);
            mi.globalScale = 1f;
            mi.bakeAxisConversion = true;
            mi.addCollider = false;
            applied["globalScale"] = 1f;
            applied["bakeAxisConversion"] = true;
            applied["addCollider"] = false;

            switch (preset)
            {
                case "model-prop":
                    mi.animationType = ModelImporterAnimationType.None;
                    mi.importAnimation = false;
                    mi.materialImportMode = ModelImporterMaterialImportMode.ImportViaMaterialDescription;
                    applied["materialImportMode"] = mi.materialImportMode.ToString();
                    break;

                case "model-character":
                    mi.animationType = humanoid ? ModelImporterAnimationType.Human : ModelImporterAnimationType.Generic;
                    mi.avatarSetup = ModelImporterAvatarSetup.CreateFromThisModel;
                    applied["avatarSetup"] = mi.avatarSetup.ToString();
                    break;

                case "model-animation":
                {
                    mi.animationType = humanoid ? ModelImporterAnimationType.Human : ModelImporterAnimationType.Generic;
                    string sourceModel = CliArgs.Str(args, "sourceModel");
                    if (!string.IsNullOrEmpty(sourceModel))
                    {
                        sourceModel = ProjectPaths.NormalizeAssetPath(sourceModel);
                        Avatar avatar = AssetDatabase.LoadAllAssetsAtPath(sourceModel).OfType<Avatar>().FirstOrDefault();
                        if (avatar == null) throw new CliException("no Avatar found in sourceModel " + sourceModel + " (import it with model-character first)");
                        mi.avatarSetup = ModelImporterAvatarSetup.CopyFromOther;
                        mi.sourceAvatar = avatar;
                        applied["sourceAvatar"] = sourceModel;
                    }
                    else
                    {
                        mi.avatarSetup = ModelImporterAvatarSetup.CreateFromThisModel;
                    }
                    applied["avatarSetup"] = mi.avatarSetup.ToString();
                    mi.importAnimation = true;
                    applied["clips"] = ApplyClips(mi, args["clips"] as JArray);
                    break;
                }
            }
            applied["animationType"] = mi.animationType.ToString();
            applied["importAnimation"] = mi.importAnimation;
        }

        /// <summary>
        /// Starts from the file's default takes; loopTime follows the clip name unless the caller
        /// lists the clip in <paramref name="clips"/>. Extra named clips split the first take.
        /// Root-motion settings keep their defaults.
        /// </summary>
        static JArray ApplyClips(ModelImporter mi, JArray clips)
        {
            List<ModelImporterClipAnimation> result = mi.defaultClipAnimations.ToList();
            foreach (ModelImporterClipAnimation clip in result) clip.loopTime = LoopingClipName.IsMatch(clip.name);

            if (clips != null)
            {
                foreach (JToken token in clips)
                {
                    if (!(token is JObject c)) throw new CliException("clips[] entries must be objects");
                    string name = (string)c["name"];
                    if (string.IsNullOrEmpty(name)) throw new CliException("clips[].name is required");
                    ModelImporterClipAnimation clip = result.FirstOrDefault(x => x.name == name);
                    if (clip == null)
                    {
                        if (result.Count == 0 && mi.defaultClipAnimations.Length == 0)
                            throw new CliException("the model has no animation takes to split into clips");
                        ModelImporterClipAnimation template = mi.defaultClipAnimations[0];
                        clip = new ModelImporterClipAnimation
                        {
                            name = name,
                            takeName = template.takeName,
                            firstFrame = template.firstFrame,
                            lastFrame = template.lastFrame,
                        };
                        result.Add(clip);
                    }
                    if (!JUtil.IsNull(c["firstFrame"])) clip.firstFrame = c["firstFrame"].ToObject<float>();
                    if (!JUtil.IsNull(c["lastFrame"])) clip.lastFrame = c["lastFrame"].ToObject<float>();
                    clip.loopTime = JUtil.IsNull(c["loop"]) ? LoopingClipName.IsMatch(name) : c["loop"].ToObject<bool>();
                }
            }

            mi.clipAnimations = result.ToArray();
            var summary = new JArray();
            foreach (ModelImporterClipAnimation clip in result)
            {
                summary.Add(new JObject
                {
                    ["name"] = clip.name,
                    ["takeName"] = clip.takeName,
                    ["firstFrame"] = clip.firstFrame,
                    ["lastFrame"] = clip.lastFrame,
                    ["loop"] = clip.loopTime,
                });
            }
            return summary;
        }

        // ------------------------------------------------------------ audio

        static void ApplyAudioPreset(AudioImporter ai, string path, string preset, JObject applied)
        {
            AudioImporterSampleSettings s = ai.defaultSampleSettings;
            switch (preset)
            {
                case "audio-sfx":
                {
                    var clip = AssetDatabase.LoadAssetAtPath<AudioClip>(path);
                    bool shortClip = clip != null && clip.length < 1f;
                    s.loadType = AudioClipLoadType.DecompressOnLoad;
                    s.compressionFormat = shortClip ? AudioCompressionFormat.PCM : AudioCompressionFormat.Vorbis;
                    s.quality = 0.7f;
                    ai.forceToMono = false;
                    applied["clipLengthS"] = clip != null ? Math.Round(clip.length, 3) : -1.0;
                    break;
                }
                case "audio-music":
                    s.loadType = AudioClipLoadType.Streaming;
                    s.compressionFormat = AudioCompressionFormat.Vorbis;
                    s.quality = 0.5f;
                    ai.loadInBackground = true;
                    break;
                case "audio-ui":
                    s.loadType = AudioClipLoadType.DecompressOnLoad;
                    s.compressionFormat = AudioCompressionFormat.PCM;
                    break;
            }
            ai.defaultSampleSettings = s;
            applied["loadType"] = s.loadType.ToString();
            applied["compressionFormat"] = s.compressionFormat.ToString();
            applied["quality"] = Math.Round(s.quality, 2);
            applied["forceToMono"] = ai.forceToMono;
            applied["loadInBackground"] = ai.loadInBackground;
        }
    }
}
