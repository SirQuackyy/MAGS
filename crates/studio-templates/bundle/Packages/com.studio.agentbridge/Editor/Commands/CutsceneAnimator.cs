#if STUDIO_HAS_TIMELINE
using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Security.Cryptography;
using System.Text;
using Newtonsoft.Json.Linq;
using UnityEditor;
using UnityEditor.Animations;
using UnityEditor.SceneManagement;
using UnityEngine;
using UnityEngine.SceneManagement;

namespace Studio.AgentBridge
{
    // Read the controller asset, never the running Animator state. Transitions
    // are references to a condition, not a prediction about which state plays.
    internal sealed class CutsceneAnimator
    {
        const int TriggerLimit = 64, PerTrigger = 8, LabelBytes = 192;
        readonly JArray triggers = new JArray();
        readonly Dictionary<string, JArray> labels = new Dictionary<string, JArray>(StringComparer.Ordinal);
        readonly Dictionary<string, JArray> rules = new Dictionary<string, JArray>(StringComparer.Ordinal);
        readonly Dictionary<string, JArray> blends = new Dictionary<string, JArray>(StringComparer.Ordinal);
        readonly Dictionary<string, AnimatorControllerParameterType> known =
            new Dictionary<string, AnimatorControllerParameterType>(StringComparer.Ordinal);
        readonly Dictionary<AnimatorState, string> states = new Dictionary<AnimatorState, string>();
        readonly Dictionary<AnimatorStateMachine, string> machines = new Dictionary<AnimatorStateMachine, string>();
        readonly List<(string from, string exit, AnimatorTransitionBase[] edges, bool anyState)> groups =
            new List<(string, string, AnimatorTransitionBase[], bool)>();
        int statesLeft = 1024, edgesLeft = 2048, conditionsLeft = 4096, labelsLeft = 128;
        bool truncated;

        static bool Text(string s, int max) => !string.IsNullOrWhiteSpace(s) && s.Length <= max &&
            Encoding.UTF8.GetByteCount(s) <= max && !s.Any(char.IsControl) && s == s.Trim();
        static bool Segment(string s) => !string.IsNullOrWhiteSpace(s) && s == s.Trim() &&
            s != "." && s != ".." && !s.Contains("\\") && !s.Contains(":") && !s.StartsWith("~", StringComparison.Ordinal);
        static bool Label(string s, int max) => Text(s, max) && Segment(s) && !s.Contains("/");
        static bool PathText(string path, int max) => Text(path, max) && path.Split('/').All(Segment);
        static bool CueName(string s) => !string.IsNullOrEmpty(s) && s.Length <= 64 &&
            s.All(c => c >= 'A' && c <= 'Z' || c >= 'a' && c <= 'z' || c >= '0' && c <= '9' ||
                c == '.' || c == '-' || c == '_');

        // Paths, display names and the bounded cue list can all stay the same
        // when an actor or override is replaced. These proof values are local
        // to this Editor epoch. Never put them into the saved shot script.
        static string Identity(UnityEngine.Object value)
        {
#if UNITY_6000_5_OR_NEWER
            return value.GetEntityId().ToString();
#else
            return value.GetInstanceID().ToString(CultureInfo.InvariantCulture);
#endif
        }

        static string Proof(string kind, string identity)
        {
            using var sha = SHA256.Create();
            byte[] bytes = Encoding.UTF8.GetBytes("Animator.v1\0" + Bridge.Epoch + "\0" + kind + "\0" + identity);
            return BitConverter.ToString(sha.ComputeHash(bytes)).Replace("-", "").ToLowerInvariant();
        }

        static string ActorKey(Animator actor)
        {
            var scene = actor.gameObject.scene;
#if UNITY_6000_5_OR_NEWER
            string handle = scene.handle.GetRawData().ToString(CultureInfo.InvariantCulture);
#else
            string handle = ((int)scene.handle).ToString(CultureInfo.InvariantCulture);
#endif
            return Proof("actor", handle + "\0" + Identity(actor.gameObject) + "\0" + Identity(actor));
        }

        // Runtime controller first, then each override's source, with the
        // exact inspected base controller last. ResolveAnimator permits at
        // most eight override layers. A direct controller has just one key.
        static JArray ControllerChain(Animator actor, AnimatorController inspected)
        {
            var chain = new JArray();
            var current = actor.runtimeAnimatorController;
            while (current && chain.Count < 9)
            {
                if (current == inspected)
                {
                    chain.Add(Proof("base", Identity(current)));
                    return chain;
                }
                if (!(current is AnimatorOverrideController over)) break;
                chain.Add(Proof("override", Identity(over)));
                current = over.runtimeAnimatorController;
            }
            throw new CliException("The Animator controller changed. Check it again.");
        }

        [CliCommand("cutscene_animator", Description = "Read Trigger parameters and transition hints from one active-scene Animator.")]
        public static object Read(JObject args)
        {
            if (Application.isBatchMode || EditorApplication.isPlayingOrWillChangePlaymode ||
                EditorApplication.isUpdating || EditorApplication.isCompiling ||
                !StageUtility.GetCurrentStageHandle().Equals(StageUtility.GetMainStageHandle()))
                throw new CliException("Open the main scene in the attached Editor and wait for Edit Mode.");
            if (args == null || args.Count > 3 || args["target"]?.Type != JTokenType.String ||
                args.Properties().Any(p => (p.Name != "target" && p.Name != "scenePath" && p.Name != "editorEpoch") ||
                    p.Value.Type != JTokenType.String))
                throw new CliException("Provide an exact Animator hierarchy path and optional active scene.");
            if (args["editorEpoch"] != null && (string)args["editorEpoch"] != Bridge.Epoch)
                throw new CliException("Editor session changed. Refresh before continuing.");
            string target = (string)args["target"], expected = (string)args["scenePath"];
            if (!PathText(target, 256)) throw new CliException("Use a hierarchy path such as Characters/Hero.");
            var scene = SceneManager.GetActiveScene();
            if (!scene.IsValid() || !scene.isLoaded || EditorSceneManager.IsPreviewScene(scene))
                throw new CliException("Open the scene containing this Animator first.");
            string path = scene.path ?? "";
            if ((path.Length != 0 && (!PathText(path, 512) || path.Contains("#") || !path.StartsWith("Assets/", StringComparison.Ordinal) ||
                    !path.EndsWith(".unity", StringComparison.Ordinal))) || (!string.IsNullOrEmpty(expected) && expected != path))
                throw new CliException("The active scene does not match the script. Open its scene in Unity first.");

            var issue = CutsceneBuilder.ResolveAnimator(SceneContainer.ForScene(scene), target, out var actor, out var controller, 8192);
            if (issue != null) throw new CliException("Animator lookup: " + issue + ".");
            var lookup = new CutsceneAnimator();
            string name = controller.name;
            if (!Label(name, 128)) { name = "Animator Controller"; lookup.truncated = true; }
            lookup.Parameters(controller.parameters);
            if (lookup.labels.Count != 0) lookup.Transitions(controller);
            return new JObject {
                ["target"] = target, ["scenePath"] = path, ["epoch"] = Bridge.Epoch,
                ["actorKey"] = ActorKey(actor), ["controllerChain"] = ControllerChain(actor, controller),
                ["controller"] = name, ["triggers"] = lookup.triggers, ["truncated"] = lookup.truncated
            };
        }

        void Parameters(AnimatorControllerParameter[] parameters)
        {
            // Checking only a prefix could miss a colliding parameter elsewhere
            // in this controller. An unverified name must never be offered.
            if (parameters.Length > 1024) { truncated = true; return; }
            var seen = new HashSet<int>();
            var duplicates = new HashSet<int>();
            foreach (var p in parameters) if (!seen.Add(p.nameHash)) duplicates.Add(p.nameHash);
            foreach (var p in parameters)
                if (Label(p.name, 64) && !duplicates.Contains(p.nameHash)) known[p.name] = p.type;
            foreach (var p in parameters)
            {
                if (p.type != AnimatorControllerParameterType.Trigger) continue;
                if (labels.Count >= TriggerLimit) { truncated = true; break; }
                if (!CueName(p.name) || duplicates.Contains(p.nameHash)) { truncated = true; continue; }
                var list = new JArray();
                labels.Add(p.name, list);
                rules.Add(p.name, new JArray());
                blends.Add(p.name, new JArray());
                triggers.Add(new JObject { ["name"] = p.name, ["transitions"] = list,
                    ["transitionRules"] = rules[p.name], ["transitionBlends"] = blends[p.name] });
            }
        }

        static string Number(float n) => n.ToString("R", CultureInfo.InvariantCulture);

        string Condition(AnimatorCondition c)
        {
            if (string.IsNullOrEmpty(c.parameter) || !known.TryGetValue(c.parameter, out var type)) return null;
            if (type == AnimatorControllerParameterType.Trigger)
                return c.mode == AnimatorConditionMode.If ? "Trigger " + c.parameter : null;
            if (type == AnimatorControllerParameterType.Bool)
                return c.mode == AnimatorConditionMode.If ? c.parameter + " = true" :
                    c.mode == AnimatorConditionMode.IfNot ? c.parameter + " = false" : null;
            if (float.IsNaN(c.threshold) || float.IsInfinity(c.threshold)) return null;
            string op;
            switch (c.mode)
            {
                case AnimatorConditionMode.Greater: op = " > "; break;
                case AnimatorConditionMode.Less: op = " < "; break;
                case AnimatorConditionMode.Equals: op = " = "; break;
                case AnimatorConditionMode.NotEqual: op = " ≠ "; break;
                default: return null;
            }
            return c.parameter + op + Number(c.threshold);
        }

        string Rule(AnimatorTransitionBase transition, AnimatorCondition[] conditions, string trigger)
        {
            // A Trigger can reference several otherwise identical paths with
            // different conditions. Keep those separate and never imply that
            // sending a Trigger guarantees entry into a destination state.
            var parts = new List<string>();
            if (transition is AnimatorStateTransition state)
            {
                if (float.IsNaN(state.duration) || float.IsInfinity(state.duration) || state.duration < 0 ||
                    (state.hasExitTime && (float.IsNaN(state.exitTime) || float.IsInfinity(state.exitTime))))
                {
                    truncated = true;
                    parts.Add("Timing unavailable");
                }
                else
                {
                    parts.Add(state.hasExitTime ? "Exit at " + Number(state.exitTime) + " cycles" : "No exit wait");
                    parts.Add("Blend " + Number(state.duration) + (state.hasFixedDuration ? " s" : " × source length"));
                }
            }
            else parts.Add("State machine route");
            // The Animator resolves Entry, Exit and their other conditions at
            // runtime. A controller snapshot cannot promise the next state.
            if (transition.isExit) parts.Add("Check outgoing routes in Unity");
            else if (transition.destinationStateMachine) parts.Add("Entry decides the next state");
            var additional = new List<string>();
            bool omitted = false;
            foreach (var c in conditions)
            {
                if (c.parameter == trigger && c.mode == AnimatorConditionMode.If) continue;
                var term = Condition(c);
                if (term == null || additional.Count >= 4) { omitted = true; break; }
                additional.Add(term);
            }
            var timing = string.Join("  ·  ", parts);
            var summary = timing + (additional.Count == 0 ? "" : "  ·  Also requires " + string.Join(" and ", additional));
            if (!omitted && Text(summary, 320)) return summary;
            truncated = true;
            return timing + "  ·  Other conditions omitted. Check Unity.";
        }

        // Preserve the original outgoing order, including disabled or skipped
        // edges. A slot describes one source, not the runtime interrupt queue.
        JObject Blend(AnimatorTransitionBase edge, int slot, bool anyState)
        {
            if (!(edge is AnimatorStateTransition state))
                return new JObject { ["kind"] = "machine", ["slot"] = slot };
            string source;
            switch (state.interruptionSource)
            {
                case TransitionInterruptionSource.None: source = "none"; break;
                case TransitionInterruptionSource.Source: source = "source"; break;
                case TransitionInterruptionSource.Destination: source = "destination"; break;
                case TransitionInterruptionSource.SourceThenDestination: source = "sourceThenDestination"; break;
                case TransitionInterruptionSource.DestinationThenSource: source = "destinationThenSource"; break;
                default: source = null; break;
            }
            if (source == null || float.IsNaN(state.offset) || float.IsInfinity(state.offset))
            {
                truncated = true;
                return new JObject { ["kind"] = "unknown" };
            }
            var result = new JObject {
                ["kind"] = "state", ["slot"] = slot, ["source"] = source,
                ["ordered"] = state.orderedInterruption, ["offset"] = Number(state.offset)
            };
            if (anyState) result["selfTransition"] = state.canTransitionToSelf;
            return result;
        }

        void Transitions(AnimatorController controller)
        {
            var layers = controller.layers;
            if (layers.Length > 16) truncated = true;
            foreach (var layer in layers.Take(16))
            {
                if (layer.syncedLayerIndex >= 0 || (layers.Length > 1 && !Label(layer.name, LabelBytes)))
                { truncated = true; continue; }
                Visit(layer.stateMachine, layers.Length > 1 ? layer.name : "", 0);
            }
            foreach (var group in groups)
            {
                bool solo = group.edges.Any(t => t && t.solo);
                for (int i = 0; i < group.edges.Length; i++)
                {
                    var t = group.edges[i];
                    if (!t) { truncated = true; continue; }
                    if (t.mute || (solo && !t.solo)) continue;
                    var conditions = t.conditions;
                    if (conditions.Length > conditionsLeft) { truncated = true; return; }
                    conditionsLeft -= conditions.Length;
                    var reported = new HashSet<string>(StringComparer.Ordinal);
                    foreach (var condition in conditions)
                    {
                        if (!CueName(condition.parameter) || !labels.TryGetValue(condition.parameter, out var list)) continue;
                        string to = Destination(t, group.exit);
                        if (condition.mode != AnimatorConditionMode.If || to == null)
                        { truncated = true; continue; }
                        string text = group.from + " → " + to;
                        if (!reported.Add(condition.parameter)) continue;
                        if (!Text(text, LabelBytes) || list.Count >= PerTrigger || labelsLeft == 0)
                        { truncated = true; continue; }
                        list.Add(text);
                        rules[condition.parameter].Add(Rule(t, conditions, condition.parameter));
                        blends[condition.parameter].Add(Blend(t, i + 1, group.anyState));
                        labelsLeft--;
                    }
                }
            }
        }

        string Destination(AnimatorTransitionBase edge, string exit)
        {
            var state = edge.destinationState;
            var machine = edge.destinationStateMachine;
            // Reject ambiguous/dangling targets and endpoints outside the
            // bounded traversal, including skipped cycles and synced layers.
            if (edge.isExit) return !state && !machine ? exit : null;
            if (state) return !machine && states.TryGetValue(state, out var target) ? target : null;
            if (!machine || !machines.TryGetValue(machine, out var path) || path.Length == 0) return null;
            return path + " [state machine]";
        }

        void Group(string from, string exit, AnimatorTransitionBase[] edges, bool anyState = false)
        {
            if (edges.Length == 0) return;
            if (edges.Length > edgesLeft) { truncated = true; edgesLeft = 0; return; }
            edgesLeft -= edges.Length;
            groups.Add((from, exit, edges, anyState));
        }

        void Visit(AnimatorStateMachine machine, string path, int depth,
            AnimatorStateMachine parent = null, string parentExit = null)
        {
            string prefix = path.Length == 0 ? "" : path + " › ";
            if (!machine || depth > 8 || machines.Count >= 128 || machines.ContainsKey(machine) ||
                Encoding.UTF8.GetByteCount(prefix) > LabelBytes)
            { truncated = true; return; }
            machines.Add(machine, path);
            string exit = prefix + "[Exit]";
            // The parent owns outgoing edges of a nested machine. An Exit
            // destination on one of these edges leaves the parent, too.
            if (parent) Group(exit, parentExit, parent.GetStateMachineTransitions(machine));
            Group(prefix + "Any State", exit, machine.anyStateTransitions, true);
            Group(prefix + "Entry", exit, machine.entryTransitions);
            var children = machine.states;
            if (children.Length > statesLeft) truncated = true;
            foreach (var child in children.Take(statesLeft))
            {
                statesLeft--;
                var state = child.state;
                if (!state || !Label(state.name, LabelBytes) || states.ContainsKey(state))
                { truncated = true; continue; }
                string name = prefix + state.name;
                states.Add(state, name);
                Group(name, exit, state.transitions);
            }
            var nested = machine.stateMachines;
            if (nested.Length > 128) truncated = true;
            foreach (var child in nested.Take(128))
            {
                var next = child.stateMachine;
                if (!next || !Label(next.name, LabelBytes) || machines.Count >= 128)
                { truncated = true; continue; }
                Visit(next, prefix + next.name, depth + 1, machine, exit);
            }
        }
    }
}
#endif
