using System;
using System.Collections.Generic;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.Animations;
using UnityEngine;

namespace Studio.AgentBridge
{
    internal static class AnimatorCommand
    {
        [CliCommand("create_animator", Description = "Create an AnimatorController with states, parameters, transitions and an optional 1D blend tree.")]
        public static object Run(JObject args)
        {
            string path = AssetFieldWriter.RequireAssetPath(args, "path", ".controller");
            if (AssetDatabase.LoadMainAssetAtPath(path) != null)
            {
                if (!CliArgs.Bool(args, "overwrite", false))
                    throw new CliException("an asset already exists at " + path + " (pass overwrite:true)");
                if (!AssetDatabase.DeleteAsset(path)) throw new CliException("could not replace " + path);
            }

            // Validate and load everything before creating the asset so failures leave nothing behind.
            var clipSpecs = new List<KeyValuePair<string, AnimationClip>>();
            if (args["clips"] is JArray clips)
            {
                foreach (JToken t in clips)
                {
                    if (!(t is JObject c)) throw new CliException("clips[] entries must be objects");
                    string name = (string)c["name"];
                    if (string.IsNullOrEmpty(name)) throw new CliException("clips[].name is required");
                    clipSpecs.Add(new KeyValuePair<string, AnimationClip>(name,
                        LoadClip(CliArgs.RequireStr(c, "clipPath"), (string)c["clipName"])));
                }
            }

            AssetFieldWriter.EnsureParentFolder(path);
            AnimatorController controller = AnimatorController.CreateAnimatorControllerAtPath(path);
            AnimatorStateMachine machine = controller.layers[0].stateMachine;
            var states = new Dictionary<string, AnimatorState>(StringComparer.Ordinal);

            try
            {
                AddParameters(controller, args["parameters"] as JArray);

                foreach (KeyValuePair<string, AnimationClip> spec in clipSpecs)
                {
                    if (states.ContainsKey(spec.Key)) throw new CliException("duplicate state name " + spec.Key);
                    AnimatorState state = machine.AddState(spec.Key);
                    state.motion = spec.Value;
                    states[spec.Key] = state;
                }

                if (args["blendTree"] is JObject blend) AddBlendTree(controller, blend, states);

                string defaultState = CliArgs.Str(args, "defaultState");
                if (!string.IsNullOrEmpty(defaultState))
                {
                    if (!states.TryGetValue(defaultState, out AnimatorState def)) throw new CliException("defaultState not found: " + defaultState);
                    machine.defaultState = def;
                }

                if (args["transitions"] is JArray transitions) AddTransitions(controller, machine, transitions, states);
            }
            catch
            {
                AssetDatabase.DeleteAsset(path);
                throw;
            }

            EditorUtility.SetDirty(controller);
            AssetDatabase.SaveAssets();

            var stateNames = new JArray();
            foreach (string s in states.Keys) stateNames.Add(s);
            var parameters = new JArray();
            foreach (AnimatorControllerParameter p in controller.parameters)
                parameters.Add(new JObject { ["name"] = p.name, ["type"] = p.type.ToString().ToLowerInvariant() });
            return new JObject
            {
                ["path"] = path,
                ["guid"] = AssetDatabase.AssetPathToGUID(path),
                ["states"] = stateNames,
                ["parameters"] = parameters,
                ["defaultState"] = machine.defaultState != null ? machine.defaultState.name : null,
            };
        }

        /// <summary>Loads an AnimationClip from a .anim or a model's sub-assets (skipping "__preview__" clips).</summary>
        internal static AnimationClip LoadClip(string clipPath, string clipName)
        {
            clipPath = ProjectPaths.NormalizeAssetPath(clipPath);
            List<AnimationClip> clips = AssetDatabase.LoadAllAssetsAtPath(clipPath)
                .OfType<AnimationClip>()
                .Where(c => !c.name.StartsWith("__preview__", StringComparison.Ordinal))
                .ToList();
            if (clips.Count == 0) throw new CliException("no AnimationClip in " + clipPath);
            if (string.IsNullOrEmpty(clipName)) return clips[0];
            AnimationClip match = clips.FirstOrDefault(c => c.name == clipName);
            if (match == null)
                throw new CliException($"no clip '{clipName}' in {clipPath}. Clips: {string.Join(", ", clips.Select(c => c.name))}");
            return match;
        }

        static void AddParameters(AnimatorController controller, JArray parameters)
        {
            if (parameters == null) return;
            foreach (JToken t in parameters)
            {
                if (!(t is JObject p)) throw new CliException("parameters[] entries must be objects");
                string name = CliArgs.RequireStr(p, "name");
                string type = CliArgs.Str(p, "type", "float");
                AnimatorControllerParameterType kind;
                switch (type)
                {
                    case "float":
                        kind = AnimatorControllerParameterType.Float;
                        break;
                    case "int":
                        kind = AnimatorControllerParameterType.Int;
                        break;
                    case "bool":
                        kind = AnimatorControllerParameterType.Bool;
                        break;
                    case "trigger":
                        kind = AnimatorControllerParameterType.Trigger;
                        break;
                    default:
                        throw new CliException($"parameter '{name}': type must be float, int, bool or trigger");
                }
                if (controller.parameters.Any(x => x.name == name)) throw new CliException("duplicate parameter " + name);
                controller.AddParameter(name, kind);

                JToken def = p["default"];
                if (JUtil.IsNull(def) || kind == AnimatorControllerParameterType.Trigger) continue;
                AnimatorControllerParameter[] all = controller.parameters;
                AnimatorControllerParameter added = all.First(x => x.name == name);
                switch (kind)
                {
                    case AnimatorControllerParameterType.Float:
                        added.defaultFloat = def.ToObject<float>();
                        break;
                    case AnimatorControllerParameterType.Int:
                        added.defaultInt = def.ToObject<int>();
                        break;
                    case AnimatorControllerParameterType.Bool:
                        added.defaultBool = def.ToObject<bool>();
                        break;
                }
                controller.parameters = all;
            }
        }

        static void AddBlendTree(AnimatorController controller, JObject blend, Dictionary<string, AnimatorState> states)
        {
            string stateName = CliArgs.RequireStr(blend, "state");
            string parameter = CliArgs.RequireStr(blend, "parameter");
            if (states.ContainsKey(stateName)) throw new CliException("duplicate state name " + stateName);
            if (!controller.parameters.Any(x => x.name == parameter))
                controller.AddParameter(parameter, AnimatorControllerParameterType.Float);
            if (!(blend["children"] is JArray children) || children.Count == 0)
                throw new CliException("blendTree.children must be a non-empty array");

            AnimatorState state = controller.CreateBlendTreeInController(stateName, out BlendTree tree);
            tree.blendType = BlendTreeType.Simple1D;
            tree.blendParameter = parameter;
            tree.useAutomaticThresholds = false;
            foreach (JToken t in children)
            {
                if (!(t is JObject c)) throw new CliException("blendTree.children[] entries must be objects");
                AnimationClip clip = LoadClip(CliArgs.RequireStr(c, "clipPath"), (string)c["clipName"]);
                tree.AddChild(clip, CliArgs.Float(c, "threshold", 0f));
            }
            states[stateName] = state;
        }

        static void AddTransitions(AnimatorController controller, AnimatorStateMachine machine, JArray transitions,
            Dictionary<string, AnimatorState> states)
        {
            foreach (JToken t in transitions)
            {
                if (!(t is JObject tr)) throw new CliException("transitions[] entries must be objects");
                string from = CliArgs.RequireStr(tr, "from");
                string to = CliArgs.RequireStr(tr, "to");
                JArray conditions = tr["conditions"] as JArray ?? new JArray();

                if (from == "Entry")
                {
                    AnimatorTransition entry = machine.AddEntryTransition(RequireState(states, to));
                    foreach (JToken c in conditions) AddCondition(controller, entry, c);
                    continue;
                }

                AnimatorStateTransition transition;
                if (from == "Any") transition = machine.AddAnyStateTransition(RequireState(states, to));
                else if (to == "Exit") transition = RequireState(states, from).AddExitTransition();
                else transition = RequireState(states, from).AddTransition(RequireState(states, to));

                transition.hasExitTime = CliArgs.Bool(tr, "hasExitTime", conditions.Count == 0);
                transition.duration = CliArgs.Float(tr, "duration", 0.1f);
                foreach (JToken c in conditions) AddCondition(controller, transition, c);
            }
        }

        static AnimatorState RequireState(Dictionary<string, AnimatorState> states, string name)
        {
            if (states.TryGetValue(name, out AnimatorState s)) return s;
            throw new CliException($"state '{name}' not found. States: {string.Join(", ", states.Keys)} (plus Any, Entry, Exit)");
        }

        static void AddCondition(AnimatorController controller, AnimatorTransitionBase transition, JToken token)
        {
            if (!(token is JObject c)) throw new CliException("conditions[] entries must be objects");
            string parameter = CliArgs.RequireStr(c, "parameter");
            if (!controller.parameters.Any(x => x.name == parameter))
                throw new CliException("condition references unknown parameter " + parameter);
            string mode = CliArgs.RequireStr(c, "mode");
            AnimatorConditionMode m;
            switch (mode)
            {
                case "if":
                    m = AnimatorConditionMode.If;
                    break;
                case "ifNot":
                    m = AnimatorConditionMode.IfNot;
                    break;
                case "greater":
                    m = AnimatorConditionMode.Greater;
                    break;
                case "less":
                    m = AnimatorConditionMode.Less;
                    break;
                case "equals":
                    m = AnimatorConditionMode.Equals;
                    break;
                case "notEqual":
                    m = AnimatorConditionMode.NotEqual;
                    break;
                default:
                    throw new CliException("condition mode must be if, ifNot, greater, less, equals or notEqual");
            }
            transition.AddCondition(m, CliArgs.Float(c, "threshold", 0f), parameter);
        }
    }
}
