using System;
using System.Collections.Generic;
using System.Linq;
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
        public static object Import(JObject args)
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
            object sliced = SpriteSliceCommand.Run(slice);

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
                    object made = SpriteAnimationCommand.Run(clipArgs);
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
