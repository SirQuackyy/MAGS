using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;
#if STUDIO_HAS_2D_SPRITE
using UnityEditor.U2D.Sprites;
#endif

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>sprite_slice</c>: put a texture into Multiple sprite mode and define its sprites, either
    /// on a regular grid (sprite sheets / animation strips) or from explicit rects (atlas JSON from
    /// the studio's <c>sprite_tool pack_atlas</c>). Rect coordinates are pixels from the TOP-left
    /// unless <c>origin</c> is "bottom-left" (Unity's convention). Re-slicing keeps the sprite IDs of
    /// sprites whose names are unchanged, so existing references survive.
    /// </summary>
    internal static class SpriteSliceCommand
    {
        struct Spec
        {
            public string Name;
            public Rect Rect;
            public Vector2 Pivot;
        }

        [CliCommand("sprite_slice", Description = "Slice a texture into sprites (grid or explicit rects) using the Sprite Editor data provider.")]
        public static object Run(JObject args) => Slice(args, reviewedSheet: false);

        internal static object Slice(JObject args, bool reviewedSheet)
        {
            string path = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "path"));
            string ext = Path.GetExtension(path).ToLowerInvariant();
            if (ext != ".png" && ext != ".psd" && ext != ".tga" && ext != ".jpg" && ext != ".jpeg")
                throw new CliException("path must be a .png/.psd/.tga/.jpg texture");
            var ti = AssetImporter.GetAtPath(path) as TextureImporter;
            if (ti == null) throw new CliException("not an imported texture: " + path);

            // Unity can initially classify a cross-shaped packed image as a cubemap.
            if (reviewedSheet) ti.textureShape = TextureImporterShape.Texture2D;
            ti.textureType = TextureImporterType.Sprite;
            ti.spriteImportMode = SpriteImportMode.Multiple;
            float ppu = CliArgs.Float(args, "pixelsPerUnit", 0);
            if (ppu > 0) ti.spritePixelsPerUnit = ppu;
            string filter = CliArgs.Str(args, "filterMode");
            if (filter == "point") ti.filterMode = FilterMode.Point;
            else if (filter == "bilinear") ti.filterMode = FilterMode.Bilinear;
            ti.SaveAndReimport();

            ti = (TextureImporter)AssetImporter.GetAtPath(path);
            ti.GetSourceTextureWidthAndHeight(out int width, out int height);
            if (width <= 0 || height <= 0) throw new CliException("could not read the source texture size of " + path);

            bool topLeft = CliArgs.Str(args, "origin", "top-left") != "bottom-left";
            Vector2 defaultPivot = ParsePivot(args["pivot"], new Vector2(0.5f, 0.5f));
            string prefix = CliArgs.Str(args, "namePrefix", Path.GetFileNameWithoutExtension(path));
            List<Spec> specs;
            int skipped = 0;
            if (args["rects"] is JArray rects)
            {
                specs = FromRects(rects, width, height, topLeft, defaultPivot, prefix);
            }
            else if (args["grid"] is JObject grid)
            {
                specs = FromGrid(grid, width, height, defaultPivot, prefix, ProjectPaths.Full(path), out skipped);
            }
            else
            {
                throw new CliException("pass either grid {cellWidth, cellHeight, padding?, offset?, skipEmpty?} or rects [{name, x, y, w, h, pivot?}]");
            }
            if (specs.Count == 0) throw new CliException("no sprites to create (all cells empty or out of bounds)");
            var dupes = specs.GroupBy(s => s.Name).Where(g => g.Count() > 1).Select(g => g.Key).ToList();
            if (dupes.Count > 0) throw new CliException("duplicate sprite names: " + string.Join(", ", dupes));

            string api = Apply(ti, specs);
            ti.SaveAndReimport();

            var names = new JArray();
            foreach (Spec s in specs) names.Add(s.Name);
            return new JObject
            {
                ["path"] = path,
                ["sprites"] = specs.Count,
                ["names"] = names,
                ["skippedEmpty"] = skipped,
                ["textureSize"] = new JArray(width, height),
                ["api"] = api,
            };
        }

        static string Apply(TextureImporter ti, List<Spec> specs)
        {
#if STUDIO_HAS_2D_SPRITE
            var factory = new SpriteDataProviderFactories();
            factory.Init();
            ISpriteEditorDataProvider provider = factory.GetSpriteEditorDataProviderFromObject(ti);
            if (provider == null) throw new CliException("no sprite data provider for " + ti.assetPath);
            provider.InitSpriteEditorDataProvider();
            var previous = new Dictionary<string, GUID>();
            foreach (SpriteRect old in provider.GetSpriteRects())
            {
                if (!string.IsNullOrEmpty(old.name) && !previous.ContainsKey(old.name)) previous[old.name] = old.spriteID;
            }
            var list = new List<SpriteRect>();
            foreach (Spec s in specs)
            {
                list.Add(new SpriteRect
                {
                    name = s.Name,
                    rect = s.Rect,
                    pivot = s.Pivot,
                    alignment = SpriteAlignment.Custom,
                    spriteID = previous.TryGetValue(s.Name, out GUID id) ? id : GUID.Generate(),
                });
            }
            provider.SetSpriteRects(list.ToArray());
            var nameIds = provider.GetDataProvider<ISpriteNameFileIdDataProvider>();
            if (nameIds != null)
                nameIds.SetNameFileIdPairs(list.Select(r => new SpriteNameFileIdPair(r.name, r.spriteID)).ToList());
            provider.Apply();
            return "ISpriteEditorDataProvider";
#else
#pragma warning disable 0618
            var metas = new SpriteMetaData[specs.Count];
            for (int i = 0; i < specs.Count; i++)
            {
                metas[i] = new SpriteMetaData
                {
                    name = specs[i].Name,
                    rect = specs[i].Rect,
                    pivot = specs[i].Pivot,
                    alignment = (int)SpriteAlignment.Custom,
                };
            }
            ti.spritesheet = metas;
#pragma warning restore 0618
            return "TextureImporter.spritesheet (install com.unity.2d.sprite for stable sprite IDs)";
#endif
        }

        static Vector2 ParsePivot(JToken t, Vector2 fallback)
        {
            if (t == null || t.Type == JTokenType.Null) return fallback;
            if (t.Type == JTokenType.String)
            {
                switch ((string)t)
                {
                    case "center": return new Vector2(0.5f, 0.5f);
                    case "bottom-center": return new Vector2(0.5f, 0f);
                    case "bottom-left": return Vector2.zero;
                    case "top-left": return new Vector2(0f, 1f);
                    case "top-center": return new Vector2(0.5f, 1f);
                    default: throw new CliException("pivot must be [x,y] (0..1) or center|bottom-center|bottom-left|top-left|top-center");
                }
            }
            if (t is JArray a && a.Count == 2) return new Vector2(a[0].ToObject<float>(), a[1].ToObject<float>());
            throw new CliException("pivot must be [x,y] (0..1) or a named pivot");
        }

        static List<Spec> FromRects(JArray rects, int width, int height, bool topLeft, Vector2 pivot, string prefix)
        {
            var specs = new List<Spec>();
            int i = 0;
            foreach (JToken t in rects)
            {
                if (!(t is JObject r)) throw new CliException("rects must be objects {name, x, y, w, h}");
                float x = r["x"]?.ToObject<float>() ?? 0, y = r["y"]?.ToObject<float>() ?? 0;
                float w = (r["w"] ?? r["width"])?.ToObject<float>() ?? 0, h = (r["h"] ?? r["height"])?.ToObject<float>() ?? 0;
                if (w <= 0 || h <= 0) throw new CliException($"rect {i}: w and h must be > 0");
                if (x < 0 || y < 0 || x + w > width || y + h > height)
                    throw new CliException($"rect {i} ({x},{y},{w},{h}) is outside the {width}x{height} texture");
                float uy = topLeft ? height - y - h : y;
                specs.Add(new Spec
                {
                    Name = (string)r["name"] ?? prefix + "_" + i,
                    Rect = new Rect(x, uy, w, h),
                    Pivot = ParsePivot(r["pivot"], pivot),
                });
                i++;
            }
            return specs;
        }

        static List<Spec> FromGrid(JObject grid, int width, int height, Vector2 pivot, string prefix, string fullPath, out int skipped)
        {
            skipped = 0;
            int cw = CliArgs.Int(grid, "cellWidth", 0), ch = CliArgs.Int(grid, "cellHeight", 0);
            if (cw <= 0 || ch <= 0) throw new CliException("grid.cellWidth and grid.cellHeight must be > 0 (pixels)");
            int padX = 0, padY = 0, offX = 0, offY = 0;
            if (grid["padding"] is JArray pad && pad.Count == 2) { padX = pad[0].ToObject<int>(); padY = pad[1].ToObject<int>(); }
            else padX = padY = CliArgs.Int(grid, "padding", 0);
            if (grid["offset"] is JArray off && off.Count == 2) { offX = off[0].ToObject<int>(); offY = off[1].ToObject<int>(); }
            bool skipEmpty = CliArgs.Bool(grid, "skipEmpty", true);

            Color32[] pixels = null;
            int pw = 0, ph = 0;
            if (skipEmpty && (fullPath.EndsWith(".png", StringComparison.OrdinalIgnoreCase) || fullPath.EndsWith(".jpg", StringComparison.OrdinalIgnoreCase) ||
                              fullPath.EndsWith(".jpeg", StringComparison.OrdinalIgnoreCase)))
            {
                var tex = new Texture2D(2, 2, TextureFormat.RGBA32, false);
                try
                {
                    if (ImageConversion.LoadImage(tex, File.ReadAllBytes(fullPath), false))
                    {
                        pixels = tex.GetPixels32();
                        pw = tex.width;
                        ph = tex.height;
                    }
                }
                finally
                {
                    UnityEngine.Object.DestroyImmediate(tex);
                }
            }

            var specs = new List<Spec>();
            int index = 0;
            for (int top = offY; top + ch <= height; top += ch + padY)
            {
                for (int left = offX; left + cw <= width; left += cw + padX)
                {
                    int uy = height - top - ch; // Unity rects start bottom-left
                    if (pixels != null && pw == width && ph == height && IsEmpty(pixels, pw, left, uy, cw, ch))
                    {
                        skipped++;
                        continue;
                    }
                    specs.Add(new Spec { Name = prefix + "_" + index, Rect = new Rect(left, uy, cw, ch), Pivot = pivot });
                    index++;
                }
            }
            return specs;
        }

        /// <summary>True when every pixel in the bottom-left-origin rect is (nearly) transparent.</summary>
        static bool IsEmpty(Color32[] px, int width, int x, int y, int w, int h)
        {
            for (int row = y; row < y + h; row++)
            {
                int start = row * width;
                for (int col = x; col < x + w; col++)
                {
                    if (px[start + col].a > 3) return false;
                }
            }
            return true;
        }
    }
}
