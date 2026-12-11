using System;
using System.Collections.Generic;
using System.Linq;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.Animations;
using UnityEngine;

namespace Studio.AgentBridge
{
    /// <summary>
    /// Animator generator (0.8.0): builds an AnimatorController from the studio's animator plan
    /// (layers, parameters, states, 1D/2D/direct blend trees, sub-state machines, transitions,
    /// generated humanoid avatar masks) and exports an existing controller back to the same plan
    /// shape. Rebuilding keeps the controller asset (and its GUID): every sub-asset is replaced.
    /// </summary>
    internal static class AnimatorGraphCommands
    {
        [CliCommand("animator_build", Description = "Build or update an AnimatorController from a studio animator plan (layers, blend trees, sub-machines, transitions, avatar masks).")]
        public static object Build(JObject args)
        {
            if (!(args["plan"] is JObject plan)) throw new CliException("plan is required (studio animator plan)");
            string path = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(plan, "controllerPath"));
            if (!path.StartsWith("Assets/", StringComparison.Ordinal) || !path.EndsWith(".controller", StringComparison.Ordinal))
                throw new CliException("controllerPath must be an Assets/….controller path");
            if (!(plan["layers"] is JArray layers) || layers.Count == 0) throw new CliException("plan.layers is empty");

            var missing = new JArray();
            var warnings = new JArray();
            var clipCache = new Dictionary<string, AnimationClip>(StringComparer.Ordinal);
            AnimationClip Clip(JToken refTok, string where)
            {
                if (!(refTok is JObject r)) return null;
                string p = (string)r["path"];
                string n = (string)r["clip"] ?? "";
                string key = p + "#" + n;
                if (clipCache.TryGetValue(key, out AnimationClip c)) return c;
                try
                {
                    c = AnimatorCommand.LoadClip(p, n.Length == 0 ? null : n);
                }
                catch (CliException e)
                {
                    c = null;
                    missing.Add(new JObject { ["clip"] = n.Length == 0 ? p : p + "#" + n, ["usedBy"] = where, ["reason"] = e.Message });
                }
                clipCache[key] = c;
                return c;
            }

            AnimatorController controller = AssetDatabase.LoadAssetAtPath<AnimatorController>(path);
            bool created = controller == null;
            if (created)
            {
                if (AssetDatabase.LoadMainAssetAtPath(path) != null) throw new CliException(path + " exists but is not an AnimatorController");
                AssetFieldWriter.EnsureParentFolder(path);
                controller = AnimatorController.CreateAnimatorControllerAtPath(path);
            }

            // Replace every sub-asset (state machines, states, transitions, blend trees); the
            // controller object itself stays so prefabs keep referencing it.
            foreach (UnityEngine.Object o in AssetDatabase.LoadAllAssetsAtPath(path))
            {
                if (o == null || o == controller) continue;
                AssetDatabase.RemoveObjectFromAsset(o);
                UnityEngine.Object.DestroyImmediate(o, true);
            }
            controller.layers = new AnimatorControllerLayer[0];
            controller.parameters = new AnimatorControllerParameter[0];

            AddParameters(controller, plan["parameters"] as JArray);
            int states = 0, transitions = 0, trees = 0;
            var masks = new JArray();
            for (int li = 0; li < layers.Count; li++)
            {
                if (!(layers[li] is JObject lp)) throw new CliException("plan.layers entries must be objects");
                string layerName = CliArgs.RequireStr(lp, "name");
                controller.AddLayer(controller.MakeUniqueLayerName(layerName));
                AnimatorControllerLayer[] all = controller.layers;
                AnimatorControllerLayer layer = all[li];
                AnimatorStateMachine root = layer.stateMachine;
                root.entryPosition = new Vector3(0f, 0f, 0f);
                root.anyStatePosition = new Vector3(0f, 80f, 0f);

                // sub-state machines (parents first)
                var machines = new Dictionary<string, AnimatorStateMachine>(StringComparer.Ordinal) { [""] = root };
                if (lp["machines"] is JArray mps)
                {
                    int mi = 0;
                    foreach (JToken mt in mps)
                    {
                        string mp = (string)mt;
                        if (string.IsNullOrEmpty(mp) || machines.ContainsKey(mp)) continue;
                        int slash = mp.LastIndexOf('/');
                        string parent = slash < 0 ? "" : mp.Substring(0, slash);
                        if (!machines.TryGetValue(parent, out AnimatorStateMachine pm)) pm = root;
                        machines[mp] = pm.AddStateMachine(slash < 0 ? mp : mp.Substring(slash + 1), new Vector3(250f + 260f * mi, -140f, 0f));
                        mi++;
                    }
                }

                var byName = new Dictionary<string, AnimatorState>(StringComparer.Ordinal);
                var machineOf = new Dictionary<string, AnimatorStateMachine>(StringComparer.Ordinal);
                float maxX = 250f;
                foreach (JToken st in lp["states"] as JArray ?? new JArray())
                {
                    if (!(st is JObject sp)) continue;
                    string name = CliArgs.RequireStr(sp, "name");
                    string mp = (string)sp["machine"] ?? "";
                    if (!machines.TryGetValue(mp, out AnimatorStateMachine m)) m = root;
                    JArray posA = sp["position"] as JArray;
                    var pos = new Vector3(posA != null && posA.Count > 0 ? (float)posA[0] : 250f, posA != null && posA.Count > 1 ? (float)posA[1] : 0f, 0f);
                    maxX = Mathf.Max(maxX, pos.x);
                    AnimatorState state = m.AddState(name, pos);
                    state.speed = CliArgs.Float(sp, "speed", 1f);
                    state.tag = (string)sp["tag"] ?? "";
                    string speedParam = (string)sp["speedParam"] ?? "";
                    if (speedParam.Length > 0)
                    {
                        state.speedParameter = speedParam;
                        state.speedParameterActive = true;
                    }
                    if (sp["motion"] is JObject motion)
                    {
                        string kind = (string)motion["kind"] ?? "none";
                        if (kind == "clip") state.motion = Clip(motion, layerName + "/" + name);
                        else if (kind == "blend")
                        {
                            state.motion = BuildTree(controller, path, name, motion, layerName + "/" + name, Clip, warnings);
                            trees++;
                        }
                    }
                    byName[name] = state;
                    machineOf[name] = m;
                    states++;
                }
                root.exitPosition = new Vector3(maxX + 260f, 0f, 0f);

                string def = (string)lp["defaultState"] ?? "";
                if (byName.TryGetValue(def, out AnimatorState defState))
                {
                    AnimatorStateMachine dm = machineOf[def];
                    dm.defaultState = defState;
                    if (dm != root) root.AddEntryTransition(defState);
                }

                foreach (JToken tt in lp["transitions"] as JArray ?? new JArray())
                {
                    if (!(tt is JObject tp)) continue;
                    string from = CliArgs.RequireStr(tp, "from");
                    string to = CliArgs.RequireStr(tp, "to");
                    JArray conds = tp["conditions"] as JArray ?? new JArray();
                    if (from == "Entry")
                    {
                        AnimatorTransition entry = root.AddEntryTransition(Require(byName, to, layerName));
                        foreach (JToken c in conds) AddCondition(entry, c);
                        transitions++;
                        continue;
                    }
                    AnimatorStateTransition t;
                    if (from == "Any") t = root.AddAnyStateTransition(Require(byName, to, layerName));
                    else if (to == "Exit") t = Require(byName, from, layerName).AddExitTransition();
                    else t = Require(byName, from, layerName).AddTransition(Require(byName, to, layerName));
                    t.hasExitTime = CliArgs.Bool(tp, "hasExitTime", false);
                    t.exitTime = CliArgs.Float(tp, "exitTime", 0.75f);
                    t.duration = CliArgs.Float(tp, "duration", 0.1f);
                    t.hasFixedDuration = CliArgs.Bool(tp, "fixedDuration", true);
                    if (from == "Any") t.canTransitionToSelf = CliArgs.Bool(tp, "canTransitionToSelf", false);
                    foreach (JToken c in conds) AddCondition(t, c);
                    transitions++;
                }

                // layer settings (controller.layers returns copies: write them back)
                all = controller.layers;
                if (li > 0)
                {
                    all[li].defaultWeight = CliArgs.Float(lp, "weight", 1f);
                    all[li].blendingMode = (string)lp["blending"] == "additive" ? AnimatorLayerBlendingMode.Additive : AnimatorLayerBlendingMode.Override;
                }
                all[li].iKPass = CliArgs.Bool(lp, "ikPass", false);
                if (lp["mask"] is JObject mask)
                {
                    AvatarMask am = Mask(mask, warnings);
                    all[li].avatarMask = am;
                    if (am != null) masks.Add(AssetDatabase.GetAssetPath(am));
                }
                controller.layers = all;
            }

            EditorUtility.SetDirty(controller);
            AssetDatabase.SaveAssets();
            return new JObject
            {
                ["path"] = path,
                ["guid"] = AssetDatabase.AssetPathToGUID(path),
                ["created"] = created,
                ["layers"] = layers.Count,
                ["states"] = states,
                ["transitions"] = transitions,
                ["blendTrees"] = trees,
                ["parameters"] = controller.parameters.Length,
                ["masks"] = masks,
                ["missingClips"] = missing,
                ["warnings"] = warnings,
            };
        }

        static AnimatorState Require(Dictionary<string, AnimatorState> states, string name, string layer)
        {
            if (states.TryGetValue(name, out AnimatorState s)) return s;
            throw new CliException($"layer '{layer}': state '{name}' not found");
        }

        static void AddParameters(AnimatorController controller, JArray parameters)
        {
            if (parameters == null) return;
            foreach (JToken t in parameters)
            {
                if (!(t is JObject p)) continue;
                string name = CliArgs.RequireStr(p, "name");
                string type = (string)p["type"] ?? "float";
                AnimatorControllerParameterType kind;
                switch (type)
                {
                    case "int": kind = AnimatorControllerParameterType.Int; break;
                    case "bool": kind = AnimatorControllerParameterType.Bool; break;
                    case "trigger": kind = AnimatorControllerParameterType.Trigger; break;
                    default: kind = AnimatorControllerParameterType.Float; break;
                }
                controller.AddParameter(name, kind);
                JToken def = p["default"];
                if (JUtil.IsNull(def) || kind == AnimatorControllerParameterType.Trigger) continue;
                AnimatorControllerParameter[] all = controller.parameters;
                AnimatorControllerParameter added = all.First(x => x.name == name);
                if (kind == AnimatorControllerParameterType.Float) added.defaultFloat = def.ToObject<float>();
                else if (kind == AnimatorControllerParameterType.Int) added.defaultInt = def.ToObject<int>();
                else if (kind == AnimatorControllerParameterType.Bool) added.defaultBool = def.ToObject<bool>();
                controller.parameters = all;
            }
        }

        static BlendTree BuildTree(AnimatorController controller, string path, string name, JObject motion, string where, Func<JToken, string, AnimationClip> clip, JArray warnings)
        {
            var tree = new BlendTree { name = name, hideFlags = HideFlags.HideInHierarchy };
            AssetDatabase.AddObjectToAsset(tree, path);
            string bt = (string)motion["blendType"] ?? "Simple1D";
            switch (bt)
            {
                case "SimpleDirectional2D": tree.blendType = BlendTreeType.SimpleDirectional2D; break;
                case "FreeformDirectional2D": tree.blendType = BlendTreeType.FreeformDirectional2D; break;
                case "FreeformCartesian2D": tree.blendType = BlendTreeType.FreeformCartesian2D; break;
                case "Direct": tree.blendType = BlendTreeType.Direct; break;
                default: tree.blendType = BlendTreeType.Simple1D; break;
            }
            tree.blendParameter = (string)motion["param"] ?? "";
            if (tree.blendType != BlendTreeType.Simple1D && tree.blendType != BlendTreeType.Direct) tree.blendParameterY = (string)motion["paramY"] ?? "";
            tree.useAutomaticThresholds = false;
            var children = new List<ChildMotion>();
            int i = 0;
            foreach (JToken ct in motion["children"] as JArray ?? new JArray())
            {
                if (!(ct is JObject c)) continue;
                AnimationClip m = clip(c["motion"], where + "[" + i + "]");
                JArray pos = c["position"] as JArray;
                children.Add(new ChildMotion
                {
                    motion = m,
                    threshold = CliArgs.Float(c, "threshold", 0f),
                    position = new Vector2(pos != null && pos.Count > 0 ? (float)pos[0] : 0f, pos != null && pos.Count > 1 ? (float)pos[1] : 0f),
                    timeScale = CliArgs.Float(c, "timeScale", 1f),
                    directBlendParameter = (string)c["directParam"] ?? "",
                });
                i++;
            }
            tree.children = children.ToArray();
            if (children.Any(c => c.motion == null)) warnings.Add(where + ": blend tree has children without a clip (see missingClips)");
            return tree;
        }

        static void AddCondition(AnimatorTransitionBase transition, JToken token)
        {
            if (!(token is JObject c)) return;
            AnimatorConditionMode m;
            switch ((string)c["mode"])
            {
                case "if": m = AnimatorConditionMode.If; break;
                case "ifNot": m = AnimatorConditionMode.IfNot; break;
                case "greater": m = AnimatorConditionMode.Greater; break;
                case "less": m = AnimatorConditionMode.Less; break;
                case "equals": m = AnimatorConditionMode.Equals; break;
                case "notEqual": m = AnimatorConditionMode.NotEqual; break;
                default: throw new CliException("unknown condition mode " + (string)c["mode"]);
            }
            transition.AddCondition(m, CliArgs.Float(c, "threshold", 0f), CliArgs.RequireStr(c, "parameter"));
        }

        static AvatarMask Mask(JObject mask, JArray warnings)
        {
            string path = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(mask, "path"));
            JArray parts = mask["parts"] as JArray;
            AvatarMask am = AssetDatabase.LoadAssetAtPath<AvatarMask>(path);
            if (parts == null || parts.Count == 0)
            {
                if (am == null) warnings.Add("mask " + path + " not found — the layer has no mask");
                return am;
            }
            if (am == null)
            {
                AssetFieldWriter.EnsureParentFolder(path);
                am = new AvatarMask();
                AssetDatabase.CreateAsset(am, path);
            }
            var active = new HashSet<string>(parts.Select(p => (string)p), StringComparer.Ordinal);
            for (int i = 0; i < (int)AvatarMaskBodyPart.LastBodyPart; i++)
            {
                var part = (AvatarMaskBodyPart)i;
                am.SetHumanoidBodyPartActive(part, active.Contains(part.ToString()));
            }
            EditorUtility.SetDirty(am);
            return am;
        }

        // ------------------------------------------------------------------ inspect

        [CliCommand("animator_inspect", Description = "Export an AnimatorController as a studio animator plan (parameters, layers, states, blend trees, transitions).")]
        public static object Inspect(JObject args)
        {
            string path = ProjectPaths.NormalizeAssetPath(CliArgs.RequireStr(args, "path"));
            var controller = AssetDatabase.LoadAssetAtPath<AnimatorController>(path);
            if (controller == null) throw new CliException("no AnimatorController at " + path);
            string name = CliArgs.Str(args, "name", controller.name);

            var parameters = new JArray();
            foreach (AnimatorControllerParameter p in controller.parameters)
            {
                JToken def;
                string type;
                switch (p.type)
                {
                    case AnimatorControllerParameterType.Int: type = "int"; def = p.defaultInt; break;
                    case AnimatorControllerParameterType.Bool: type = "bool"; def = p.defaultBool; break;
                    case AnimatorControllerParameterType.Trigger: type = "trigger"; def = JValue.CreateNull(); break;
                    default: type = "float"; def = p.defaultFloat; break;
                }
                parameters.Add(new JObject { ["name"] = p.name, ["type"] = type, ["default"] = def });
            }

            var clips = new SortedSet<string>(StringComparer.Ordinal);
            var layers = new JArray();
            var notes = new JArray();
            foreach (AnimatorControllerLayer layer in controller.layers)
            {
                var states = new JArray();
                var transitions = new JArray();
                var machines = new JArray();
                var nameOf = new Dictionary<AnimatorState, string>();
                var statesWithMachine = new List<KeyValuePair<string, ChildAnimatorState>>();
                Collect(layer.stateMachine, "", statesWithMachine, machines);
                foreach (var kv in statesWithMachine) nameOf[kv.Value.state] = kv.Value.state.name;

                foreach (var kv in statesWithMachine)
                {
                    AnimatorState s = kv.Value.state;
                    states.Add(new JObject
                    {
                        ["name"] = s.name,
                        ["machine"] = kv.Key,
                        ["position"] = new JArray(kv.Value.position.x, kv.Value.position.y),
                        ["speed"] = s.speed,
                        ["speedParam"] = s.speedParameterActive ? s.speedParameter : "",
                        ["tag"] = s.tag ?? "",
                        ["motion"] = MotionJson(s.motion, clips, notes, s.name),
                    });
                    foreach (AnimatorStateTransition t in s.transitions)
                    {
                        string to = t.isExit ? "Exit" : t.destinationState != null && nameOf.ContainsKey(t.destinationState) ? nameOf[t.destinationState] : null;
                        if (to == null)
                        {
                            notes.Add(s.name + ": a transition to a state machine was skipped (target states only)");
                            continue;
                        }
                        transitions.Add(TransitionJson(s.name, to, t));
                    }
                }
                foreach (AnimatorStateTransition t in layer.stateMachine.anyStateTransitions)
                {
                    if (t.destinationState == null || !nameOf.ContainsKey(t.destinationState)) continue;
                    transitions.Add(TransitionJson("Any", nameOf[t.destinationState], t));
                }
                foreach (AnimatorTransition t in layer.stateMachine.entryTransitions)
                {
                    if (t.destinationState == null || !nameOf.ContainsKey(t.destinationState)) continue;
                    var conds = Conditions(t.conditions);
                    transitions.Add(new JObject { ["from"] = "Entry", ["to"] = nameOf[t.destinationState], ["conditions"] = conds, ["hasExitTime"] = false, ["exitTime"] = 0, ["duration"] = 0, ["fixedDuration"] = true, ["canTransitionToSelf"] = false });
                }

                JObject mask = null;
                if (layer.avatarMask != null)
                {
                    string mp = AssetDatabase.GetAssetPath(layer.avatarMask);
                    var parts = new JArray();
                    for (int i = 0; i < (int)AvatarMaskBodyPart.LastBodyPart; i++)
                    {
                        var part = (AvatarMaskBodyPart)i;
                        if (layer.avatarMask.GetHumanoidBodyPartActive(part)) parts.Add(part.ToString());
                    }
                    // a mask with every part on is treated as an existing asset (no generated parts)
                    mask = new JObject { ["path"] = mp, ["parts"] = parts.Count == (int)AvatarMaskBodyPart.LastBodyPart ? new JArray() : parts };
                }
                AnimatorState def = layer.stateMachine.defaultState;
                layers.Add(new JObject
                {
                    ["name"] = layer.name,
                    ["weight"] = layer.defaultWeight,
                    ["blending"] = layer.blendingMode == AnimatorLayerBlendingMode.Additive ? "additive" : "override",
                    ["mask"] = mask,
                    ["ikPass"] = layer.iKPass,
                    ["defaultState"] = def != null ? def.name : (states.Count > 0 ? (string)states[0]["name"] : ""),
                    ["machines"] = machines,
                    ["states"] = states,
                    ["transitions"] = transitions,
                });
            }
            var plan = new JObject
            {
                ["version"] = 1,
                ["name"] = name,
                ["controllerPath"] = path,
                ["parameters"] = parameters,
                ["layers"] = layers,
                ["clips"] = new JArray(clips.ToArray()),
            };
            return new JObject { ["plan"] = plan, ["notes"] = notes };
        }

        static void Collect(AnimatorStateMachine m, string prefix, List<KeyValuePair<string, ChildAnimatorState>> outStates, JArray machines)
        {
            foreach (ChildAnimatorState cs in m.states) outStates.Add(new KeyValuePair<string, ChildAnimatorState>(prefix, cs));
            foreach (ChildAnimatorStateMachine csm in m.stateMachines)
            {
                string p = prefix.Length == 0 ? csm.stateMachine.name : prefix + "/" + csm.stateMachine.name;
                machines.Add(p);
                Collect(csm.stateMachine, p, outStates, machines);
            }
        }

        static JArray Conditions(AnimatorCondition[] conditions)
        {
            var a = new JArray();
            foreach (AnimatorCondition c in conditions)
            {
                string mode;
                switch (c.mode)
                {
                    case AnimatorConditionMode.If: mode = "if"; break;
                    case AnimatorConditionMode.IfNot: mode = "ifNot"; break;
                    case AnimatorConditionMode.Greater: mode = "greater"; break;
                    case AnimatorConditionMode.Less: mode = "less"; break;
                    case AnimatorConditionMode.Equals: mode = "equals"; break;
                    default: mode = "notEqual"; break;
                }
                a.Add(new JObject { ["parameter"] = c.parameter, ["mode"] = mode, ["threshold"] = c.threshold });
            }
            return a;
        }

        static JObject TransitionJson(string from, string to, AnimatorStateTransition t)
        {
            return new JObject
            {
                ["from"] = from,
                ["to"] = to,
                ["conditions"] = Conditions(t.conditions),
                ["hasExitTime"] = t.hasExitTime,
                ["exitTime"] = t.exitTime,
                ["duration"] = t.duration,
                ["fixedDuration"] = t.hasFixedDuration,
                ["canTransitionToSelf"] = from == "Any" && t.canTransitionToSelf,
            };
        }

        static JObject ClipJson(Motion m, SortedSet<string> clips)
        {
            string p = AssetDatabase.GetAssetPath(m);
            clips.Add(p);
            bool sub = !p.EndsWith(".anim", StringComparison.OrdinalIgnoreCase);
            return new JObject { ["path"] = p, ["clip"] = sub ? m.name : "" };
        }

        static JObject MotionJson(Motion m, SortedSet<string> clips, JArray notes, string state)
        {
            if (m == null) return new JObject { ["kind"] = "none" };
            if (m is BlendTree tree)
            {
                var children = new JArray();
                foreach (ChildMotion c in tree.children)
                {
                    if (c.motion is BlendTree)
                    {
                        notes.Add(state + ": nested blend trees are not exported (child skipped)");
                        continue;
                    }
                    if (c.motion == null) continue;
                    var j = ClipJson(c.motion, clips);
                    children.Add(new JObject
                    {
                        ["motion"] = new JObject { ["kind"] = "clip", ["path"] = j["path"], ["clip"] = j["clip"] },
                        ["threshold"] = c.threshold,
                        ["position"] = new JArray(c.position.x, c.position.y),
                        ["directParam"] = c.directBlendParameter ?? "",
                        ["timeScale"] = c.timeScale,
                    });
                }
                string bt;
                switch (tree.blendType)
                {
                    case BlendTreeType.SimpleDirectional2D: bt = "SimpleDirectional2D"; break;
                    case BlendTreeType.FreeformDirectional2D: bt = "FreeformDirectional2D"; break;
                    case BlendTreeType.FreeformCartesian2D: bt = "FreeformCartesian2D"; break;
                    case BlendTreeType.Direct: bt = "Direct"; break;
                    default: bt = "Simple1D"; break;
                }
                return new JObject { ["kind"] = "blend", ["blendType"] = bt, ["param"] = tree.blendParameter, ["paramY"] = tree.blendParameterY ?? "", ["children"] = children };
            }
            JObject r = ClipJson(m, clips);
            r["kind"] = "clip";
            return r;
        }
    }
}
