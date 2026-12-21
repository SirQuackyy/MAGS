using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using System.Text.RegularExpressions;
using Newtonsoft.Json;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// 2D animation suite (0.10.0).
    /// <list type="bullet">
    /// <item><c>spritesheet_import</c>: slices a studio-packed sheet (rects + per-frame pivots,
    /// via <c>sprite_slice</c>) and creates one AnimationClip per action (via
    /// <c>sprite_animation</c>), optionally adding each as a state of an Animator controller.</item>
    /// <item><c>rig2d_setup</c>: builds a cut-out rig prefab — one bone transform per part with a
    /// child SpriteRenderer offset so the part's joint sits on the bone. Mesh-deform skinning
    /// (SpriteSkin + weights) has no public authoring API and is done in the Skinning Editor.</item>
    /// </list>
    /// </summary>
    internal static class Anim2DCommands
    {
        [CliCommand("spritesheet_import",
            Description = "Slice a studio-packed spritesheet (frames + pivots) and create one AnimationClip per action (+ Animator states).")]
        public static object Import(JObject args) => ImportCore(args, appendClosingKey: true);

        static object ImportCore(JObject args, bool appendClosingKey)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("leave Play Mode first — sheets are imported in Edit Mode");
            string sheet = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "sheet"));
            // the studio may have just written the sheet while the Editor was unfocused
            if (AssetImporter.GetAtPath(sheet) == null && System.IO.File.Exists(ProjectPaths.Full(sheet)))
                AssetDatabase.ImportAsset(sheet, ImportAssetOptions.ForceSynchronousImport);
            if (AssetImporter.GetAtPath(sheet) == null) throw new CliException("not an imported texture: " + sheet + " (accept it in review or copy it into Assets first)");
            if (!(args["rects"] is JArray rects) || rects.Count == 0) throw new CliException("missing 'rects'");
            string clipsFolder = ProjectPaths.NormalizeAssetPath(CliArgs.Str(args, "clipsFolder", "Assets/_Project/Art/Animations"));
            string name = CliArgs.Str(args, "name", System.IO.Path.GetFileNameWithoutExtension(sheet));
            string controller = CliArgs.Str(args, "controllerPath");

            var slice = new JObject
            {
                ["path"] = sheet,
                ["rects"] = rects,
                ["origin"] = "top-left",
                ["filterMode"] = CliArgs.Str(args, "filterMode", "point"),
            };
            float ppu = CliArgs.Float(args, "pixelsPerUnit", 0f);
            if (ppu > 0f) slice["pixelsPerUnit"] = ppu;
            object sliced = SpriteSliceCommand.Slice(slice, reviewedSheet: !appendClosingKey);

            AssetFolders.Ensure(clipsFolder);
            var clips = new JArray();
            bool first = true;
            if (args["animations"] is JArray anims)
            {
                foreach (JToken t in anims)
                {
                    if (!(t is JObject a)) continue;
                    string anim = CliArgs.RequireStr(a, "name");
                    var frames = (a["frames"] as JArray ?? new JArray()).Select(f => (string)f).Where(f => !string.IsNullOrEmpty(f)).ToList();
                    if (frames.Count == 0) continue;
                    var clipArgs = new JObject
                    {
                        ["sprites"] = new JArray(frames.Select(f => sheet + "#" + f)),
                        ["fps"] = CliArgs.Float(a, "fps", 12f),
                        ["loop"] = CliArgs.Bool(a, "loop", true),
                        ["clipPath"] = clipsFolder + "/" + name + "_" + anim + ".anim",
                    };
                    if (!string.IsNullOrEmpty(controller))
                    {
                        clipArgs["controllerPath"] = ProjectPaths.NormalizeAssetPath(controller);
                        clipArgs["stateName"] = anim;
                        clipArgs["setDefault"] = first;
                    }
                    object made = SpriteAnimationCommand.Build(clipArgs, appendClosingKey);
                    clips.Add(made as JObject ?? JObject.FromObject(made));
                    first = false;
                }
            }
            return new JObject
            {
                ["sheet"] = sheet,
                ["slice"] = sliced as JObject ?? JObject.FromObject(sliced),
                ["clips"] = clips,
                ["controller"] = controller,
                ["next"] = "Add a SpriteRenderer + Animator using " + (string.IsNullOrEmpty(controller) ? "the clips" : controller) + "; set the import preset sprite-pixel for pixel art.",
            };
        }

        const string ForgeSheets = "Assets/_Project/Art/Sprites/forge/";
        const long MaxSheetBytes = 32L * 1024 * 1024;
        static readonly Regex SheetName = new Regex(@"\A[A-Za-z][A-Za-z0-9_-]{0,47}\z");

        // A distinct entry point makes a preview request safe with older bridges.
        [CliCommand("sprite_sheet_install_reviewed", Description = "Review or install clips from an approved Atlas and manifest.")]
        public static object InstallReviewed(JObject args) => InstallApprovedSheet(args, false);

        [CliCommand("sprite_sheet_install_role_reviewed", Description = "Review or install clips from a Tier 2 animation sheet in the integrated project.")]
        public static object InstallRoleReviewed(JObject args) => InstallApprovedSheet(args, true);

        static object InstallApprovedSheet(JObject args, bool role)
        {
            string op = CliArgs.RequireStr(args, "op");
            if (op != "review" && op != "apply") throw new CliException("Use review or apply");
            if (Application.isBatchMode || EditorApplication.isPlayingOrWillChangePlaymode)
                throw new CliException("Open this project in Unity Edit Mode");
#if !STUDIO_HAS_2D_SPRITE
            throw new CliException("The attached Editor needs the 2D Sprite package for reviewed sprite IDs");
#else
            string sheet = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "sheet"));
            string manifest = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "manifest"));
            bool approvedDirectory = role
                ? (sheet.StartsWith("Assets/_Project/Art/Sprites/", StringComparison.Ordinal)
                    && !sheet.StartsWith(ForgeSheets, StringComparison.Ordinal))
                    || sheet.StartsWith("Assets/_Project/Art/Animations/", StringComparison.Ordinal)
                : sheet.StartsWith(ForgeSheets, StringComparison.Ordinal);
            if (!approvedDirectory
                || !sheet.EndsWith("_sheet.png", StringComparison.Ordinal)
                || manifest != sheet.Substring(0, sheet.Length - 4) + ".json")
                throw new CliException(role ? "Choose an integrated Tier 2 animation sheet" : "Choose a paired sheet from Asset Forge");

            string sheetHash = CliArgs.RequireStr(args, "sheetSha256");
            string manifestHash = CliArgs.RequireStr(args, "manifestSha256");
            string sheetFile = CheckedProjectFile(sheet);
            string manifestFile = CheckedProjectFile(manifest);
            byte[] atlas = CheckedRead(sheetFile);
            if (Hash(atlas) != sheetHash)
                throw new CliException("The approved atlas changed");
            byte[] manifestBytes = CheckedRead(manifestFile);
            if (Hash(manifestBytes) != manifestHash)
                throw new CliException("The approved manifest changed");

            JObject doc = JObject.Parse(Encoding.UTF8.GetString(manifestBytes));
            string name = CheckedName(doc, "name");
            if ((int?)doc["version"] != 1 || (string)doc["image"] != name + "_sheet.png"
                || Path.GetFileName(sheet) != name + "_sheet.png")
                throw new CliException("The manifest does not describe this atlas");
            // Review the exact PNG even before an unfocused Editor has detected
            // the accepted asset. Only Apply may import it into Unity.
            if (atlas.Length < 24 || atlas[0] != 137 || atlas[1] != 80 || atlas[2] != 78 || atlas[3] != 71
                || atlas[12] != 73 || atlas[13] != 72 || atlas[14] != 68 || atlas[15] != 82)
                throw new CliException("The approved atlas must be a PNG");
            int width = PngInt(atlas, 16), height = PngInt(atlas, 20);
            if (width <= 0 || height <= 0 || (int?)doc["width"] != width || (int?)doc["height"] != height)
                throw new CliException("The approved atlas dimensions differ from the manifest");

            string filter = (string)doc["filterMode"];
            float ppu = (float?)doc["pixelsPerUnit"] ?? 0;
            if ((filter != "point" && filter != "bilinear") || !(ppu > 0) || float.IsInfinity(ppu)
                || !(doc["frames"] is JArray rects) || rects.Count == 0
                || !(doc["animations"] is JArray animations) || animations.Count == 0)
                throw new CliException("Invalid sheet import settings");

            var sprites = new HashSet<string>(StringComparer.Ordinal);
            foreach (var rect in rects.OfType<JObject>())
            {
                int x = (int?)rect["x"] ?? -1, y = (int?)rect["y"] ?? -1;
                int w = (int?)rect["w"] ?? 0, h = (int?)rect["h"] ?? 0;
                if (!sprites.Add(CheckedName(rect, "name")) || x < 0 || y < 0
                    || w <= 0 || h <= 0 || x > width - w || y > height - h
                    || !(rect["pivot"] is JArray pivot) || pivot.Count != 2
                    || pivot.Any(n => !((float)n >= 0 && (float)n <= 1)))
                    throw new CliException("Invalid sheet frame");
            }
            if (sprites.Count != rects.Count) throw new CliException("Invalid sheet frame");

            string folder = sheet.Substring(0, sheet.LastIndexOf('/')) + "/Clips";
            string controller = CliArgs.Bool(args, "controller", false) ? folder + "/" + name + ".controller" : null;
            var clipNames = new HashSet<string>(StringComparer.OrdinalIgnoreCase);
            var clips = new JArray();
            foreach (var action in animations.OfType<JObject>())
            {
                string clip = CheckedName(action, "name");
                float fps = (float?)action["fps"] ?? 0;
                if (!clipNames.Add(clip) || !(fps > 0 && fps <= 240)
                    || !(action["frames"] is JArray keys) || keys.Count == 0
                    || keys.Any(key => key.Type != JTokenType.String || !sprites.Contains((string)key)))
                    throw new CliException("Invalid sheet clip");
                string path = folder + "/" + name + "_" + clip + ".anim";
                RequireUnused(path);
                clips.Add(new JObject { ["path"] = path, ["frames"] = keys.Count, ["fps"] = fps, ["loop"] = (bool?)action["loop"] ?? false });
            }
            if (clips.Count != animations.Count) throw new CliException("Invalid sheet clip");
            if (controller != null) RequireUnused(controller);

            // Bind every write to the displayed bytes, branch-owned asset path,
            // existing importer settings and the exact attached Editor epoch.
            var signature = new JArray(Bridge.Epoch, sheet, sheetHash, manifestHash,
                Hash(CheckedRead(CheckedProjectFile(sheet + ".meta"))),
                controller ?? "");
            if (role) signature.Add("tier2");
            string token = Hash(Encoding.UTF8.GetBytes(signature.ToString(Formatting.None)));
            if (op == "review")
                return new JObject { ["sheet"] = sheet, ["manifest"] = manifest, ["sprites"] = sprites.Count,
                    ["clips"] = clips, ["controller"] = controller, ["token"] = token };
            if (token != CliArgs.RequireStr(args, "expected"))
                throw new CliException("Unity or the importer changed. Review the sheet again.");
            return ImportCore(new JObject
            {
                ["sheet"] = sheet, ["rects"] = rects, ["pixelsPerUnit"] = ppu, ["filterMode"] = filter,
                ["name"] = name, ["animations"] = animations, ["clipsFolder"] = folder, ["controllerPath"] = controller,
            }, appendClosingKey: false);
#endif
        }

        static int PngInt(byte[] bytes, int offset) =>
            bytes[offset] << 24 | bytes[offset + 1] << 16 | bytes[offset + 2] << 8 | bytes[offset + 3];

        static string CheckedName(JObject row, string key)
        {
            string name = CliArgs.RequireStr(row, key);
            if (!SheetName.IsMatch(name)) throw new CliException("Invalid sheet name");
            return name;
        }

        static string CheckedProjectFile(string relative)
        {
            string current = ProjectPaths.Root;
            foreach (string segment in relative.Split('/'))
            {
                if (segment.Length == 0 || segment == ".") throw new CliException("Invalid sheet path");
                current = Path.Combine(current, segment);
                if ((File.Exists(current) || Directory.Exists(current))
                    && (File.GetAttributes(current) & FileAttributes.ReparsePoint) != 0)
                    throw new CliException("Linked sheet assets cannot be installed");
            }
            return current;
        }

        static byte[] CheckedRead(string path)
        {
            using var file = new FileStream(path, FileMode.Open, FileAccess.Read, FileShare.Read);
            if (file.Length <= 0 || file.Length > MaxSheetBytes)
                throw new CliException("Invalid reviewed sheet file size");
            var bytes = new byte[(int)file.Length];
            int offset = 0;
            while (offset < bytes.Length)
            {
                int count = file.Read(bytes, offset, bytes.Length - offset);
                if (count == 0) throw new CliException("A reviewed sheet file changed during reading");
                offset += count;
            }
            return bytes;
        }

        static string Hash(byte[] bytes)
        {
            using var sha = SHA256.Create();
            return BitConverter.ToString(sha.ComputeHash(bytes)).Replace("-", "").ToLowerInvariant();
        }

        static void RequireUnused(string path)
        {
            foreach (string relative in new[] { path, path + ".meta" })
            {
                string full = CheckedProjectFile(relative);
                if (File.Exists(full) || Directory.Exists(full))
                    throw new CliException("An expected clip or controller already exists. Inspect it in Project.");
            }
        }

        static Sprite LoadSprite(string path, out string error)
        {
            error = null;
            string spriteName = null;
            int hash = path.IndexOf('#');
            if (hash >= 0)
            {
                spriteName = path.Substring(hash + 1);
                path = path.Substring(0, hash);
            }
            path = ProjectPaths.NormalizeAssetPath(path);
            Sprite s = AssetDatabase.LoadAllAssetRepresentationsAtPath(path).OfType<Sprite>().FirstOrDefault(x => spriteName == null || x.name == spriteName)
                ?? (spriteName == null ? AssetDatabase.LoadAssetAtPath<Sprite>(path) : null);
            if (s == null) error = "no sprite " + (spriteName ?? "") + " in " + path + " (import it as a Sprite first)";
            return s;
        }

        [CliCommand("rig2d_setup",
            Description = "Build a cut-out 2D rig prefab: bone transforms per part with SpriteRenderers offset so each part's joint sits on its bone.")]
        public static object Rig(JObject args)
        {
            if (EditorApplication.isPlayingOrWillChangePlaymode) throw new CliException("leave Play Mode first — rigs are built in Edit Mode");
            string prefab = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "prefab"));
            if (!prefab.StartsWith("Assets/", StringComparison.Ordinal) || !prefab.EndsWith(".prefab", StringComparison.OrdinalIgnoreCase))
                throw new CliException("prefab must be an Assets/…/*.prefab path");
            if (!(args["parts"] is JArray parts) || parts.Count == 0) throw new CliException("missing 'parts'");
            string name = CliArgs.Str(args, "name", System.IO.Path.GetFileNameWithoutExtension(prefab));

            var root = new GameObject(name);
            var bones = new Dictionary<string, Transform>();
            var missing = new JArray();
            try
            {
                // bones first (parents may be listed after children)
                foreach (JToken t in parts)
                {
                    if (!(t is JObject p)) continue;
                    string pn = CliArgs.RequireStr(p, "name");
                    if (bones.ContainsKey(pn)) throw new CliException("duplicate part " + pn);
                    var bone = new GameObject(pn);
                    bones[pn] = bone.transform;
                }
                foreach (JToken t in parts)
                {
                    var p = (JObject)t;
                    string pn = (string)p["name"];
                    string parent = CliArgs.Str(p, "parent", "");
                    Transform bone = bones[pn];
                    Transform parentT = string.IsNullOrEmpty(parent) ? root.transform : (bones.TryGetValue(parent, out Transform pt) ? pt : null);
                    if (parentT == null) throw new CliException("part " + pn + ": unknown parent " + parent);
                    bone.SetParent(parentT, false);
                    Vector2 pos = Vec2(p["position"]);
                    bone.localPosition = new Vector3(pos.x, pos.y, 0f);

                    Sprite sprite = LoadSprite(CliArgs.RequireStr(p, "sprite"), out string err);
                    if (sprite == null)
                    {
                        missing.Add(err);
                        continue;
                    }
                    var art = new GameObject(pn + "_Sprite");
                    art.transform.SetParent(bone, false);
                    var sr = art.AddComponent<SpriteRenderer>();
                    sr.sprite = sprite;
                    sr.sortingOrder = CliArgs.Int(p, "order", 0);
                    Vector2 joint = Vec2(p["joint"]);
                    Vector2 jointPx = new Vector2(joint.x * sprite.rect.width, joint.y * sprite.rect.height);
                    // the sprite's own pivot is at the renderer origin: shift so the joint lands on the bone
                    Vector2 offset = (sprite.pivot - jointPx) / sprite.pixelsPerUnit;
                    art.transform.localPosition = new Vector3(offset.x, offset.y, 0f);
                }
                string folder = prefab.Substring(0, prefab.LastIndexOf('/'));
                AssetFolders.Ensure(folder);
                GameObject saved = PrefabUtility.SaveAsPrefabAsset(root, prefab, out bool ok);
                if (!ok || saved == null) throw new CliException("could not save " + prefab);
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(root);
            }
            return new JObject
            {
                ["prefab"] = prefab,
                ["parts"] = parts.Count,
                ["missingSprites"] = missing,
                ["next"] = "Animate the bone transforms (rotation) in an AnimationClip; skeletal mesh deformation needs the Skinning Editor (see the studio checklist).",
            };
        }

        static Vector2 Vec2(JToken t)
        {
            if (t is JArray a && a.Count >= 2) return new Vector2((float)JUtil.Double(a[0], 0), (float)JUtil.Double(a[1], 0));
            return Vector2.zero;
        }
    }
}
