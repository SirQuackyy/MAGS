using System;
using UnityEngine;

namespace Game.Starter.AI
{
    public enum BTStatus
    {
        Success,
        Failure,
        Running,
    }

    /// <summary>What nodes see while ticking: the enemy, its blackboard, time and a trace for the debugger.</summary>
    public sealed class BTContext
    {
        public EnemyBrain Brain;
        public Blackboard Board;
        /// <summary>Time.time at the start of this tick.</summary>
        public float Time;
        /// <summary>Seconds since the previous tick.</summary>
        public float DeltaTime;
        public int TickCount;

        // trace of the current tick (fixed size: no allocation while ticking)
        internal int[] TraceNode = new int[0];
        internal BTStatus[] TraceStatus = new BTStatus[0];
        internal int TraceCount;
        internal int[] AbortNode = new int[0];
        internal int AbortCount;

        internal void ResetTrace(int nodeCount)
        {
            int cap = nodeCount * 3 + 8;
            if (TraceNode.Length < cap)
            {
                TraceNode = new int[cap];
                TraceStatus = new BTStatus[cap];
                AbortNode = new int[cap];
            }
            TraceCount = 0;
            AbortCount = 0;
        }

        internal void Trace(BTNode n, BTStatus s)
        {
            if (TraceCount >= TraceNode.Length) return;
            TraceNode[TraceCount] = n.Index;
            TraceStatus[TraceCount] = s;
            TraceCount++;
        }

        internal void TraceAbort(BTNode n)
        {
            if (AbortCount < AbortNode.Length) AbortNode[AbortCount++] = n.Index;
        }
    }

    /// <summary>
    /// Base node. Tick semantics (the studio's simulator follows the same rules — docs/enemy-ai.md):
    /// every tick starts at the root; a node that returned Running is resumed or, when a
    /// higher-priority branch takes over, aborted (Abort stops its running descendants).
    /// </summary>
    public abstract class BTNode
    {
        public string Id;
        public int Index;
        public bool IsRunning { get; private set; }
        public BTStatus LastStatus { get; private set; }

        public BTStatus Tick(BTContext ctx)
        {
            BTStatus s = OnTick(ctx);
            IsRunning = s == BTStatus.Running;
            LastStatus = s;
            ctx.Trace(this, s);
            return s;
        }

        public void Abort(BTContext ctx)
        {
            if (!IsRunning) return;
            OnAbort(ctx);
            IsRunning = false;
            ctx.TraceAbort(this);
        }

        /// <summary>The running child (for the debugger's running path), if any.</summary>
        public virtual BTNode RunningChild => null;

        protected abstract BTStatus OnTick(BTContext ctx);
        protected virtual void OnAbort(BTContext ctx) { }
    }

    /// <summary>Reactive by default: higher-priority children are re-checked every tick.</summary>
    public sealed class SelectorNode : BTNode
    {
        readonly BTNode[] _c;
        readonly bool _reactive;
        int _current = -1;

        public SelectorNode(BTNode[] children, bool reactive) { _c = children; _reactive = reactive; }

        public override BTNode RunningChild => _current >= 0 && _c[_current].IsRunning ? _c[_current] : null;

        protected override BTStatus OnTick(BTContext ctx)
        {
            int prev = _current;
            int start = _reactive ? 0 : Mathf.Max(0, prev);
            for (int i = start; i < _c.Length; i++)
            {
                BTStatus r = _c[i].Tick(ctx);
                if (r == BTStatus.Failure) continue;
                if (prev >= 0 && prev != i) _c[prev].Abort(ctx);
                _current = r == BTStatus.Running ? i : -1;
                return r;
            }
            _current = -1;
            return BTStatus.Failure;
        }

        protected override void OnAbort(BTContext ctx)
        {
            for (int i = 0; i < _c.Length; i++) _c[i].Abort(ctx);
            _current = -1;
        }
    }

    /// <summary>Resumes at its running child after re-checking the conditions before it (guards).</summary>
    public sealed class SequenceNode : BTNode
    {
        readonly BTNode[] _c;
        readonly bool _reactive;
        int _current = -1;

        public SequenceNode(BTNode[] children, bool reactive) { _c = children; _reactive = reactive; }

        public override BTNode RunningChild => _current >= 0 && _c[_current].IsRunning ? _c[_current] : null;

        protected override BTStatus OnTick(BTContext ctx)
        {
            int prev = _current;
            if (!_reactive && prev > 0)
            {
                for (int i = 0; i < prev; i++)
                {
                    if (_c[i] is ConditionNode && _c[i].Tick(ctx) == BTStatus.Failure)
                    {
                        _c[prev].Abort(ctx);
                        _current = -1;
                        return BTStatus.Failure;
                    }
                }
            }
            int start = _reactive ? 0 : Mathf.Max(0, prev);
            for (int i = start; i < _c.Length; i++)
            {
                BTStatus r = _c[i].Tick(ctx);
                if (r == BTStatus.Success) continue;
                if (r == BTStatus.Failure)
                {
                    if (prev > i) _c[prev].Abort(ctx);
                    _current = -1;
                    return BTStatus.Failure;
                }
                if (prev >= 0 && prev != i) _c[prev].Abort(ctx);
                _current = i;
                return BTStatus.Running;
            }
            _current = -1;
            return BTStatus.Success;
        }

        protected override void OnAbort(BTContext ctx)
        {
            for (int i = 0; i < _c.Length; i++) _c[i].Abort(ctx);
            _current = -1;
        }
    }

    /// <summary>Ticks every unfinished child. all: first failure fails, all successes succeed; one: first success wins.</summary>
    public sealed class ParallelNode : BTNode
    {
        readonly BTNode[] _c;
        readonly bool _requireOne;
        readonly bool[] _done;
        readonly BTStatus[] _results;

        public ParallelNode(BTNode[] children, bool requireOne)
        {
            _c = children;
            _requireOne = requireOne;
            _done = new bool[children.Length];
            _results = new BTStatus[children.Length];
        }

        public override BTNode RunningChild
        {
            get
            {
                for (int i = 0; i < _c.Length; i++) if (_c[i].IsRunning) return _c[i];
                return null;
            }
        }

        protected override BTStatus OnTick(BTContext ctx)
        {
            for (int i = 0; i < _c.Length; i++)
            {
                if (_done[i]) continue;
                BTStatus r = _c[i].Tick(ctx);
                if (r != BTStatus.Running)
                {
                    _done[i] = true;
                    _results[i] = r;
                }
            }
            bool anySuccess = false, anyFailure = false, allSuccess = true, allFailure = true;
            for (int i = 0; i < _c.Length; i++)
            {
                bool s = _done[i] && _results[i] == BTStatus.Success;
                bool f = _done[i] && _results[i] == BTStatus.Failure;
                anySuccess |= s;
                anyFailure |= f;
                allSuccess &= s;
                allFailure &= f;
            }
            BTStatus outcome;
            if (_requireOne)
            {
                if (anySuccess) outcome = BTStatus.Success;
                else if (allFailure) outcome = BTStatus.Failure;
                else return BTStatus.Running;
            }
            else
            {
                if (anyFailure) outcome = BTStatus.Failure;
                else if (allSuccess) outcome = BTStatus.Success;
                else return BTStatus.Running;
            }
            Finish(ctx);
            return outcome;
        }

        void Finish(BTContext ctx)
        {
            for (int i = 0; i < _c.Length; i++)
            {
                _c[i].Abort(ctx);
                _done[i] = false;
            }
        }

        protected override void OnAbort(BTContext ctx) => Finish(ctx);
    }

    /// <summary>Utility selector: the child with the best score runs (hysteresis avoids flip-flopping).</summary>
    public sealed class UtilityNode : BTNode
    {
        struct Consideration
        {
            public int Key;
            public int Curve; // 0 linear, 1 inverse, 2 step, 3 bool
            public float Min, Max, Threshold, Weight;
        }

        readonly BTNode[] _c;
        readonly Consideration[][] _considerations;
        readonly float[] _scores;
        readonly float _hysteresis;
        int _current = -1;

        public UtilityNode(BTNode[] children, BTNodeData[] childData, Blackboard board, float hysteresis)
        {
            _c = children;
            _hysteresis = Mathf.Max(0f, hysteresis);
            _scores = new float[children.Length];
            _considerations = new Consideration[children.Length][];
            for (int i = 0; i < children.Length; i++)
            {
                BTConsiderationData[] src = childData[i].considerations ?? Array.Empty<BTConsiderationData>();
                var list = new Consideration[src.Length];
                for (int k = 0; k < src.Length; k++)
                {
                    list[k] = new Consideration
                    {
                        Key = board.IndexOf(src[k].key),
                        Curve = src[k].curve == "inverse" ? 1 : src[k].curve == "step" ? 2 : src[k].curve == "bool" ? 3 : 0,
                        Min = src[k].min,
                        Max = src[k].max,
                        Threshold = src[k].threshold,
                        Weight = src[k].weight,
                    };
                }
                _considerations[i] = list;
            }
        }

        public override BTNode RunningChild => _current >= 0 && _c[_current].IsRunning ? _c[_current] : null;

        static float Lerp01(float a, float b, float v) => Mathf.Abs(b - a) < 1e-6f ? (v >= b ? 1f : 0f) : Mathf.Clamp01((v - a) / (b - a));

        float Score(int child, Blackboard board)
        {
            float s = 1f;
            Consideration[] list = _considerations[child];
            for (int k = 0; k < list.Length; k++)
            {
                float v = board.AsNumber(list[k].Key);
                float c;
                switch (list[k].Curve)
                {
                    case 1: c = 1f - Lerp01(list[k].Min, list[k].Max, v); break;
                    case 2: c = v >= list[k].Threshold ? 1f : 0f; break;
                    case 3: c = v > 0.5f ? 1f : 0f; break;
                    default: c = Lerp01(list[k].Min, list[k].Max, v); break;
                }
                s *= c * Mathf.Max(0f, list[k].Weight);
            }
            return s;
        }

        protected override BTStatus OnTick(BTContext ctx)
        {
            int best = -1;
            float bestScore = 0f;
            for (int i = 0; i < _c.Length; i++)
            {
                _scores[i] = Score(i, ctx.Board);
                if (_scores[i] > bestScore)
                {
                    bestScore = _scores[i];
                    best = i;
                }
            }
            int current = _current >= 0 && _c[_current].IsRunning ? _current : -1;
            int pick = best;
            if (current >= 0 && best >= 0 && best != current && _scores[current] > 0f && bestScore <= _scores[current] * (1f + _hysteresis))
                pick = current;
            if (pick < 0)
            {
                if (current >= 0) _c[current].Abort(ctx);
                _current = -1;
                return BTStatus.Failure;
            }
            if (current >= 0 && current != pick) _c[current].Abort(ctx);
            BTStatus r = _c[pick].Tick(ctx);
            _current = r == BTStatus.Running ? pick : -1;
            return r;
        }

        protected override void OnAbort(BTContext ctx)
        {
            for (int i = 0; i < _c.Length; i++) _c[i].Abort(ctx);
            _current = -1;
        }
    }

    public abstract class DecoratorNode : BTNode
    {
        protected readonly BTNode Child;
        protected DecoratorNode(BTNode child) { Child = child; }
        public override BTNode RunningChild => Child != null && Child.IsRunning ? Child : null;
        protected override void OnAbort(BTContext ctx) { if (Child != null) Child.Abort(ctx); }
    }

    public sealed class InverterNode : DecoratorNode
    {
        public InverterNode(BTNode child) : base(child) { }

        protected override BTStatus OnTick(BTContext ctx)
        {
            BTStatus r = Child.Tick(ctx);
            if (r == BTStatus.Success) return BTStatus.Failure;
            if (r == BTStatus.Failure) return BTStatus.Success;
            return BTStatus.Running;
        }
    }

    public sealed class SucceederNode : DecoratorNode
    {
        public SucceederNode(BTNode child) : base(child) { }
        protected override BTStatus OnTick(BTContext ctx) => Child.Tick(ctx) == BTStatus.Running ? BTStatus.Running : BTStatus.Success;
    }

    /// <summary>Restarts its child when it finishes; Success after <c>count</c> completions or when <c>until</c> matches.</summary>
    public sealed class RepeaterNode : DecoratorNode
    {
        readonly int _count;
        readonly int _until; // 0 none, 1 success, 2 failure
        int _done;

        public RepeaterNode(BTNode child, int count, string until) : base(child)
        {
            _count = Mathf.Max(0, count);
            _until = until == "success" ? 1 : until == "failure" ? 2 : 0;
        }

        protected override BTStatus OnTick(BTContext ctx)
        {
            BTStatus r = Child.Tick(ctx);
            if (r == BTStatus.Running) return BTStatus.Running;
            if ((_until == 1 && r == BTStatus.Success) || (_until == 2 && r == BTStatus.Failure))
            {
                _done = 0;
                return BTStatus.Success;
            }
            _done++;
            if (_until == 0 && _count > 0 && _done >= _count)
            {
                _done = 0;
                return BTStatus.Success;
            }
            return BTStatus.Running;
        }

        protected override void OnAbort(BTContext ctx)
        {
            base.OnAbort(ctx);
            _done = 0;
        }
    }

    /// <summary>Fails while cooling down; the cooldown starts when the child finishes.</summary>
    public sealed class CooldownNode : DecoratorNode
    {
        readonly float _seconds;
        float _readyAt = float.NegativeInfinity;

        public CooldownNode(BTNode child, float seconds) : base(child) { _seconds = Mathf.Max(0f, seconds); }

        protected override BTStatus OnTick(BTContext ctx)
        {
            if (ctx.Time + 1e-6f < _readyAt) return BTStatus.Failure;
            BTStatus r = Child.Tick(ctx);
            if (r != BTStatus.Running) _readyAt = ctx.Time + _seconds;
            return r;
        }
    }

    public sealed class ConditionNode : BTNode
    {
        readonly IBTCondition _condition;
        public ConditionNode(IBTCondition condition) { _condition = condition; }
        protected override BTStatus OnTick(BTContext ctx) => _condition.Check(ctx) ? BTStatus.Success : BTStatus.Failure;
    }

    public sealed class ActionNode : BTNode
    {
        readonly IBTAction _action;
        public ActionNode(IBTAction action) { _action = action; }

        protected override BTStatus OnTick(BTContext ctx)
        {
            if (!IsRunning) _action.Begin(ctx);
            BTStatus r = _action.Update(ctx);
            if (r != BTStatus.Running) _action.Stop(ctx);
            return r;
        }

        protected override void OnAbort(BTContext ctx) => _action.Stop(ctx);
    }

    /// <summary>Builds runtime nodes from a <see cref="BehaviourTreeAsset"/> (allocation happens here, never while ticking).</summary>
    public static class BTBuilder
    {
        public static BTNode[] Build(BehaviourTreeAsset asset, Blackboard board, out BTNode root)
        {
            BTNodeData[] data = asset.nodes ?? Array.Empty<BTNodeData>();
            var built = new BTNode[data.Length];
            var state = new byte[data.Length]; // 0 new, 1 building, 2 done
            for (int i = 0; i < data.Length; i++) Make(i, data, board, built, state, asset);
            root = data.Length > 0 && asset.rootIndex >= 0 && asset.rootIndex < built.Length ? built[asset.rootIndex] : null;
            return built;
        }

        static BTNode Make(int i, BTNodeData[] data, Blackboard board, BTNode[] built, byte[] state, BehaviourTreeAsset asset)
        {
            if (state[i] == 2) return built[i];
            if (state[i] == 1)
            {
                Debug.LogError($"[AI] {asset.name}: node '{data[i].id}' is part of a cycle — rebuild the tree in GameDev Agent Studio", asset);
                return new ActionNode(new FailAction());
            }
            state[i] = 1;
            BTNodeData d = data[i];
            int[] ci = d.children ?? Array.Empty<int>();
            var kids = new BTNode[ci.Length];
            var kidData = new BTNodeData[ci.Length];
            for (int k = 0; k < ci.Length; k++)
            {
                int c = Mathf.Clamp(ci[k], 0, data.Length - 1);
                kids[k] = Make(c, data, board, built, state, asset);
                kidData[k] = data[c];
            }
            BTNode first = kids.Length > 0 ? kids[0] : new ActionNode(new FailAction());
            BTNode n;
            switch (d.type)
            {
                case "selector": n = new SelectorNode(kids, d.reactive); break;
                case "sequence": n = new SequenceNode(kids, d.reactive); break;
                case "parallel": n = new ParallelNode(kids, d.policy == "one"); break;
                case "utility": n = new UtilityNode(kids, kidData, board, d.hysteresis); break;
                case "inverter": n = new InverterNode(first); break;
                case "succeeder": n = new SucceederNode(first); break;
                case "repeater": n = new RepeaterNode(first, d.count, d.until); break;
                case "cooldown": n = new CooldownNode(first, d.seconds); break;
                case "condition": n = new ConditionNode(BTRegistry.CreateCondition(d, board, asset)); break;
                case "action": n = new ActionNode(BTRegistry.CreateAction(d, board, asset)); break;
                default:
                    Debug.LogError($"[AI] {asset.name}: unknown node type '{d.type}' ({d.id})", asset);
                    n = new ActionNode(new FailAction());
                    break;
            }
            n.Id = d.id;
            n.Index = i;
            built[i] = n;
            state[i] = 2;
            return n;
        }
    }
}
