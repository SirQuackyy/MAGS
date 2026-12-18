using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.RegularExpressions;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.Animations;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// <c>sprite_animation</c>: build a frame-by-frame <see cref="AnimationClip"/> from the sprites of
    /// a sliced texture (or an explicit sprite list) — the standard way to play pixel-art VFX and
    /// character sheets. Keys the <c>m_Sprite</c> property of a <see cref="SpriteRenderer"/> (or of a
    /// uGUI <c>Image</c>, looked up by name so the bridge does not depend on uGUI) at <c>1/fps</c>
    /// intervals, plus a closing key so the last frame is shown for a full frame. Optionally creates
    /// or extends an <see cref="AnimatorController"/> with a state for the clip.
    /// </summary>
    internal static class SpriteAnimationCommand
    {
        const string DefaultFolder = "Assets/_Project/Art/Animations";

        [CliCommand("sprite_animation", Description = "Create an AnimationClip (and optionally an Animator state) from a sliced sprite sheet or a sprite list.")]
        public static object Run(JObject args) => Build(args, appendClosingKey: true);

        internal static object Build(JObject args, bool appendClosingKey)
        {
            List<Sprite> sprites = LoadSprites(args, out string sourceName);
            if (sprites.Count == 0) throw new CliException("no sprites found (slice the texture first with sprite_slice)");

            float fps = CliArgs.Float(args, "fps", 12f);
            if (fps <= 0f || fps > 240f) throw new CliException("fps must be in (0, 240]");
            bool loop = CliArgs.Bool(args, "loop", true);
            string property = CliArgs.Str(args, "property", "SpriteRenderer");
            string targetPath = CliArgs.Str(args, "targetPath", "") ?? "";

            Type componentType;
            if (property == "SpriteRenderer") componentType = typeof(SpriteRenderer);
            else if (property == "Image")
            {
                componentType = Type.GetType("UnityEngine.UI.Image, UnityEngine.UI");
                if (componentType == null) throw new CliException("property \"Image\" needs the uGUI package (com.unity.ugui)");
            }
            else throw new CliException("property must be \"SpriteRenderer\" or \"Image\"");

            string clipPath = CliArgs.Str(args, "clipPath");
            if (string.IsNullOrEmpty(clipPath)) clipPath = DefaultFolder + "/" + sourceName + ".anim";
            clipPath = ProjectPaths.NormalizeAssetPath(clipPath);
            if (!clipPath.StartsWith("Assets/", StringComparison.Ordinal) || !clipPath.EndsWith(".anim", StringComparison.OrdinalIgnoreCase))
                throw new CliException("clipPath must be an Assets/.../*.anim path");

            bool overwrite = CliArgs.Bool(args, "overwrite", true);
            var clip = AssetDatabase.LoadAssetAtPath<AnimationClip>(clipPath);
            bool created = clip == null;
            if (clip != null && !overwrite) throw new CliException("a clip already exists at " + clipPath + " (pass overwrite:true)");
            if (clip == null)
            {
                if (AssetDatabase.LoadMainAssetAtPath(clipPath) != null)
                    throw new CliException(clipPath + " exists and is not an AnimationClip");
                AssetFieldWriter.EnsureParentFolder(clipPath);
                clip = new AnimationClip();
                AssetDatabase.CreateAsset(clip, clipPath);
            }
            else
            {
                // Rebuild in place so the clip's GUID (and every reference to it) is kept.
                clip.ClearCurves();
                foreach (EditorCurveBinding b in AnimationUtility.GetObjectReferenceCurveBindings(clip))
                    AnimationUtility.SetObjectReferenceCurve(clip, b, null);
            }

            clip.frameRate = fps;
            var keys = new ObjectReferenceKeyframe[sprites.Count + (appendClosingKey ? 1 : 0)];
            for (int i = 0; i < sprites.Count; i++)
                keys[i] = new ObjectReferenceKeyframe { time = i / fps, value = sprites[i] };
            // Unity includes the final sample when it evaluates the reviewed
            // clip duration. Keep the explicit closing key for legacy callers.
            if (appendClosingKey)
                keys[sprites.Count] = new ObjectReferenceKeyframe { time = sprites.Count / fps, value = sprites[sprites.Count - 1] };
            EditorCurveBinding binding = EditorCurveBinding.PPtrCurve(targetPath, componentType, "m_Sprite");
            AnimationUtility.SetObjectReferenceCurve(clip, binding, keys);

            var so = new SerializedObject(clip);
            SerializedProperty loopProp = so.FindProperty("m_AnimationClipSettings.m_LoopTime");
            if (loopProp != null)
            {
                loopProp.boolValue = loop;
                so.ApplyModifiedPropertiesWithoutUndo();
            }
            EditorUtility.SetDirty(clip);

            var result = new JObject
            {
                ["clip"] = clipPath,
                ["created"] = created,
                ["frames"] = sprites.Count,
                ["fps"] = fps,
                ["loop"] = loop,
                ["lengthSeconds"] = Math.Round(sprites.Count / fps, 4),
                ["binding"] = new JObject { ["path"] = targetPath, ["type"] = componentType.FullName, ["property"] = "m_Sprite" },
                ["sprites"] = new JArray(sprites.Select(s => s.name)),
            };

            string controllerPath = CliArgs.Str(args, "controllerPath");
            if (!string.IsNullOrEmpty(controllerPath))
                result["controller"] = AddToController(controllerPath, clip, CliArgs.Str(args, "stateName", clip.name), CliArgs.Bool(args, "setDefault", false));

            AssetDatabase.SaveAssets();
            if (loopProp == null) result["warning"] = "could not set loop time (m_AnimationClipSettings not found); set it in the clip inspector";
            return result;
        }

        static List<Sprite> LoadSprites(JObject args, out string sourceName)
        {
            var list = new List<Sprite>();
            if (args["sprites"] is JArray arr && arr.Count > 0)
            {
                foreach (JToken t in arr)
                {
                    string p = (string)t;
                    if (string.IsNullOrEmpty(p)) throw new CliException("sprites[] entries must be asset paths (optionally \"path#spriteName\")");
                    string spriteName = null;
                    int hash = p.IndexOf('#');
                    if (hash >= 0) { spriteName = p.Substring(hash + 1); p = p.Substring(0, hash); }
                    p = ProjectPaths.NormalizeAssetPath(p);
                    Sprite s = AssetDatabase.LoadAllAssetRepresentationsAtPath(p).OfType<Sprite>()
                        .FirstOrDefault(x => spriteName == null || x.name == spriteName)
                        ?? (spriteName == null ? AssetDatabase.LoadAssetAtPath<Sprite>(p) : null);
                    if (s == null) throw new CliException("no sprite " + (spriteName ?? "") + " in " + p);
                    list.Add(s);
                }
                sourceName = list[0].name;
                return list;
            }

            string path = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "path"));
            var sprites = AssetDatabase.LoadAllAssetRepresentationsAtPath(path).OfType<Sprite>().ToList();
            if (sprites.Count == 0)
            {
                Sprite single = AssetDatabase.LoadAssetAtPath<Sprite>(path);
                if (single != null) sprites.Add(single);
            }
            string prefix = CliArgs.Str(args, "namePrefix");
            if (!string.IsNullOrEmpty(prefix)) sprites = sprites.Where(s => s.name.StartsWith(prefix, StringComparison.Ordinal)).ToList();
            sprites.Sort(CompareNatural);
            int from = CliArgs.Int(args, "from", 0), to = CliArgs.Int(args, "to", sprites.Count - 1);
            if (from < 0 || to >= sprites.Count || from > to)
            {
                if (sprites.Count > 0) throw new CliException($"frame range {from}..{to} is outside 0..{sprites.Count - 1}");
            }
            else sprites = sprites.GetRange(from, to - from + 1);
            sourceName = System.IO.Path.GetFileNameWithoutExtension(path);
            return sprites;
        }

        static readonly Regex Digits = new Regex(@"\d+", RegexOptions.Compiled);

        /// <summary>"fx_2" before "fx_10": compare names with their digit runs as numbers.</summary>
        static int CompareNatural(Sprite a, Sprite b)
        {
            string x = a.name, y = b.name;
            int i = 0, j = 0;
            while (i < x.Length && j < y.Length)
            {
                if (char.IsDigit(x[i]) && char.IsDigit(y[j]))
                {
                    Match mx = Digits.Match(x, i), my = Digits.Match(y, j);
                    int c = long.Parse(mx.Value.Length > 18 ? mx.Value.Substring(0, 18) : mx.Value)
                        .CompareTo(long.Parse(my.Value.Length > 18 ? my.Value.Substring(0, 18) : my.Value));
                    if (c != 0) return c;
                    i += mx.Length;
                    j += my.Length;
                }
                else
                {
                    int c = x[i].CompareTo(y[j]);
                    if (c != 0) return c;
                    i++;
                    j++;
                }
            }
            return (x.Length - i).CompareTo(y.Length - j);
        }

        static JObject AddToController(string controllerPath, AnimationClip clip, string stateName, bool setDefault)
        {
            controllerPath = ProjectPaths.NormalizeAssetPath(controllerPath);
            if (!controllerPath.StartsWith("Assets/", StringComparison.Ordinal) || !controllerPath.EndsWith(".controller", StringComparison.OrdinalIgnoreCase))
                throw new CliException("controllerPath must be an Assets/.../*.controller path");
            var controller = AssetDatabase.LoadAssetAtPath<AnimatorController>(controllerPath);
            bool created = false;
            if (controller == null)
            {
                if (AssetDatabase.LoadMainAssetAtPath(controllerPath) != null)
                    throw new CliException(controllerPath + " exists and is not an AnimatorController");
                AssetFieldWriter.EnsureParentFolder(controllerPath);
                controller = AnimatorController.CreateAnimatorControllerAtPath(controllerPath);
                created = true;
            }
            AnimatorStateMachine machine = controller.layers[0].stateMachine;
            AnimatorState state = null;
            foreach (ChildAnimatorState child in machine.states)
            {
                if (child.state != null && child.state.name == stateName) { state = child.state; break; }
            }
            bool added = state == null;
            if (state == null) state = machine.AddState(stateName);
            state.motion = clip;
            if (setDefault || created) machine.defaultState = state;
            EditorUtility.SetDirty(controller);
            return new JObject
            {
                ["path"] = controllerPath,
                ["created"] = created,
                ["state"] = stateName,
                ["stateAdded"] = added,
                ["isDefault"] = machine.defaultState == state,
            };
        }
    }
}
