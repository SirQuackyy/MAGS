using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.AI
{
    /// <summary>An action leaf: Begin when it starts, Update every tick while running, Stop when it ends or is aborted.</summary>
    public interface IBTAction
    {
        void Begin(BTContext ctx);
        BTStatus Update(BTContext ctx);
        void Stop(BTContext ctx);
    }

    public interface IBTCondition
    {
        bool Check(BTContext ctx);
    }

    /// <summary>
    /// Leaf factories by name. Built-ins: Patrol, MoveTo, Chase, Attack, Flee, Search, Wait, LookAt,
    /// SetBool, ClearKey, Log; conditions CanSeeTarget, CanHearTarget, InRange, HealthBelow, HasKey,
    /// IsTrue, CompareFloat, Chance. Register project leaves before the first enemy wakes up, e.g.
    /// <c>[RuntimeInitializeOnLoadMethod] static void Reg() =&gt; BTRegistry.RegisterAction("Shoot", (d, bb) =&gt; new ShootAction(d));</c>
    /// and list them under <c>custom = ["Shoot"]</c> in the tree file so the studio's check accepts them.
    /// </summary>
    public static class BTRegistry
    {
        static readonly Dictionary<string, Func<BTNodeData, Blackboard, IBTAction>> s_actions = new Dictionary<string, Func<BTNodeData, Blackboard, IBTAction>>
        {
            ["Patrol"] = (d, bb) => new PatrolAction(d),
            ["MoveTo"] = (d, bb) => new MoveToAction(d, bb),
            ["Chase"] = (d, bb) => new ChaseAction(d, bb),
            ["Attack"] = (d, bb) => new AttackAction(d, bb),
            ["Flee"] = (d, bb) => new FleeAction(d, bb),
            ["Search"] = (d, bb) => new SearchAction(d, bb),
            ["Wait"] = (d, bb) => new WaitAction(d),
            ["LookAt"] = (d, bb) => new LookAtAction(d, bb),
            ["SetBool"] = (d, bb) => new SetBoolAction(d, bb),
            ["ClearKey"] = (d, bb) => new ClearKeyAction(d, bb),
            ["Log"] = (d, bb) => new LogAction(d),
        };

        static readonly Dictionary<string, Func<BTNodeData, Blackboard, IBTCondition>> s_conditions = new Dictionary<string, Func<BTNodeData, Blackboard, IBTCondition>>
        {
            ["CanSeeTarget"] = (d, bb) => new BoolKeyCondition(bb.IndexOf("can_see")),
            ["CanHearTarget"] = (d, bb) => new BoolKeyCondition(bb.IndexOf("can_hear")),
            ["IsTrue"] = (d, bb) => new BoolKeyCondition(bb.IndexOf(d.Arg("key", ""))),
            ["InRange"] = (d, bb) => new InRangeCondition(d, bb),
            ["HealthBelow"] = (d, bb) => new HealthBelowCondition(d, bb),
            ["HasKey"] = (d, bb) => new HasKeyCondition(bb.IndexOf(d.Arg("key", ""))),
            ["CompareFloat"] = (d, bb) => new CompareFloatCondition(d, bb),
            ["Chance"] = (d, bb) => new ChanceCondition(d.ArgFloat("p", 0.5f)),
        };

        public static void RegisterAction(string name, Func<BTNodeData, Blackboard, IBTAction> factory) => s_actions[name] = factory;
        public static void RegisterCondition(string name, Func<BTNodeData, Blackboard, IBTCondition> factory) => s_conditions[name] = factory;

        public static IBTAction CreateAction(BTNodeData d, Blackboard bb, UnityEngine.Object context)
        {
            if (d.name != null && s_actions.TryGetValue(d.name, out var f)) return f(d, bb);
            Debug.LogError($"[AI] unknown action '{d.name}' ({d.id}) — register it with BTRegistry.RegisterAction", context);
            return new FailAction();
        }

        public static IBTCondition CreateCondition(BTNodeData d, Blackboard bb, UnityEngine.Object context)
        {
            if (d.name != null && s_conditions.TryGetValue(d.name, out var f)) return f(d, bb);
            Debug.LogError($"[AI] unknown condition '{d.name}' ({d.id}) — register it with BTRegistry.RegisterCondition", context);
            return new ChanceCondition(0f);
        }
    }

    /// <summary>Base for actions without per-run setup.</summary>
    public abstract class BTActionBase : IBTAction
    {
        public virtual void Begin(BTContext ctx) { }
        public abstract BTStatus Update(BTContext ctx);
        public virtual void Stop(BTContext ctx) { }
    }

    sealed class FailAction : BTActionBase
    {
        public override BTStatus Update(BTContext ctx) => BTStatus.Failure;
    }

    // ------------------------------------------------------------------ actions

    sealed class PatrolAction : BTActionBase
    {
        readonly float _speed, _wait;
        readonly bool _loop;
        int _index = -1, _dir = 1;
        float _waitUntil;

        public PatrolAction(BTNodeData d)
        {
            _speed = d.ArgFloat("speed", -1f);
            _wait = Mathf.Max(0f, d.ArgFloat("wait", 1f));
            _loop = d.ArgBool("loop", true);
        }

        public override void Begin(BTContext ctx)
        {
            Transform[] wp = ctx.Brain.Waypoints;
            if (wp.Length == 0) return;
            // resume at the nearest waypoint
            float best = float.MaxValue;
            Vector3 p = ctx.Brain.transform.position;
            for (int i = 0; i < wp.Length; i++)
            {
                if (wp[i] == null) continue;
                float d = (wp[i].position - p).sqrMagnitude;
                if (d < best) { best = d; _index = i; }
            }
            _waitUntil = 0f;
            ctx.Brain.Mover.MoveTo(wp[Mathf.Max(0, _index)].position, _speed, 0.3f);
        }

        public override BTStatus Update(BTContext ctx)
        {
            Transform[] wp = ctx.Brain.Waypoints;
            if (wp.Length == 0 || _index < 0 || wp[_index] == null) return BTStatus.Failure;
            EnemyMover m = ctx.Brain.Mover;
            if (_waitUntil > 0f)
            {
                if (ctx.Time < _waitUntil) return BTStatus.Running;
                _waitUntil = 0f;
                Advance(wp.Length);
                m.MoveTo(wp[_index].position, _speed, 0.3f);
                return BTStatus.Running;
            }
            if (m.Arrived)
            {
                m.Halt();
                if (_wait > 0f)
                {
                    _waitUntil = ctx.Time + _wait;
                }
                else
                {
                    Advance(wp.Length);
                    m.MoveTo(wp[_index].position, _speed, 0.3f);
                }
            }
            return BTStatus.Running;
        }

        void Advance(int n)
        {
            if (n <= 1) return;
            if (_loop) { _index = (_index + 1) % n; return; }
            if (_index + _dir >= n || _index + _dir < 0) _dir = -_dir;
            _index += _dir;
        }

        public override void Stop(BTContext ctx) => ctx.Brain.Mover.Halt();
    }

    sealed class MoveToAction : BTActionBase
    {
        readonly int _key;
        readonly float _speed, _stop;

        public MoveToAction(BTNodeData d, Blackboard bb)
        {
            _key = bb.IndexOf(d.Arg("key", ""));
            _speed = d.ArgFloat("speed", -1f);
            _stop = Mathf.Max(0.05f, d.ArgFloat("stop_distance", 1.5f));
        }

        public override BTStatus Update(BTContext ctx)
        {
            if (!ctx.Board.TryGetPosition(_key, out Vector3 to)) return BTStatus.Failure;
            EnemyMover m = ctx.Brain.Mover;
            if (m.DistanceTo(to) <= _stop) return BTStatus.Success;
            if (!m.MoveTo(to, _speed, _stop)) return BTStatus.Failure;
            return BTStatus.Running;
        }

        public override void Stop(BTContext ctx) => ctx.Brain.Mover.Halt();
    }

    sealed class ChaseAction : BTActionBase
    {
        readonly int _target;
        readonly float _speed, _stop;

        public ChaseAction(BTNodeData d, Blackboard bb)
        {
            _target = bb.IndexOf(d.Arg("target", "target"));
            _speed = d.ArgFloat("speed", -1f);
            _stop = Mathf.Max(0.05f, d.ArgFloat("stop_distance", 1.5f));
        }

        public override BTStatus Update(BTContext ctx)
        {
            if (!ctx.Board.TryGetPosition(_target, out Vector3 to)) return BTStatus.Failure;
            EnemyMover m = ctx.Brain.Mover;
            if (m.DistanceTo(to) <= _stop)
            {
                m.Halt();
                return BTStatus.Success;
            }
            return m.MoveTo(to, _speed, _stop) ? BTStatus.Running : BTStatus.Failure;
        }

        public override void Stop(BTContext ctx) => ctx.Brain.Mover.Halt();
    }

    sealed class AttackAction : BTActionBase
    {
        readonly int _target;
        readonly float _range, _damage, _cooldown;
        float _nextHit;
        Transform _cachedFor;
        IDamageable _cached;

        public AttackAction(BTNodeData d, Blackboard bb)
        {
            _target = bb.IndexOf(d.Arg("target", "target"));
            _range = Mathf.Max(0.1f, d.ArgFloat("range", 2f));
            _damage = Mathf.Max(0f, d.ArgFloat("damage", 10f));
            _cooldown = Mathf.Max(0f, d.ArgFloat("cooldown", 1f));
        }

        public override BTStatus Update(BTContext ctx)
        {
            Transform t = ctx.Board.GetTransform(_target);
            if (t == null) return BTStatus.Failure;
            EnemyMover m = ctx.Brain.Mover;
            if (m.DistanceTo(t.position) > _range) return BTStatus.Failure;
            m.Face(t.position, ctx.DeltaTime, 720f);
            if (ctx.Time < _nextHit) return BTStatus.Failure;
            if (_cachedFor != t)
            {
                _cachedFor = t;
                _cached = t.GetComponentInParent<IDamageable>();
            }
            if (_cached == null || !_cached.IsAlive) return BTStatus.Failure;
            _cached.TakeDamage(_damage, ctx.Brain.gameObject);
            _nextHit = ctx.Time + _cooldown;
            ctx.Brain.RaiseAttack(t);
            return BTStatus.Success;
        }
    }

    sealed class FleeAction : BTActionBase
    {
        readonly int _from;
        readonly float _distance, _speed;

        public FleeAction(BTNodeData d, Blackboard bb)
        {
            _from = bb.IndexOf(d.Arg("from", "target"));
            _distance = Mathf.Max(0.5f, d.ArgFloat("distance", 12f));
            _speed = d.ArgFloat("speed", -1f);
        }

        public override BTStatus Update(BTContext ctx)
        {
            if (!ctx.Board.TryGetPosition(_from, out Vector3 threat)) return BTStatus.Failure;
            EnemyMover m = ctx.Brain.Mover;
            if (m.DistanceTo(threat) >= _distance)
            {
                m.Halt();
                return BTStatus.Success;
            }
            Vector3 away = m.Position - threat;
            if (away.sqrMagnitude < 0.01f) away = -ctx.Brain.transform.forward;
            away = m.Planar(away).normalized;
            Vector3 goal = threat + away * (_distance + 1f);
            return m.MoveTo(goal, _speed, 0.5f) ? BTStatus.Running : BTStatus.Failure;
        }

        public override void Stop(BTContext ctx) => ctx.Brain.Mover.Halt();
    }

    sealed class SearchAction : BTActionBase
    {
        readonly int _at, _flag;
        readonly float _duration, _speed;
        float _lookUntil;
        bool _arrived;

        public SearchAction(BTNodeData d, Blackboard bb)
        {
            string key = d.Arg("at", "last_seen");
            _at = bb.IndexOf(key);
            _flag = bb.IndexOf("has_" + key);
            _duration = Mathf.Max(0f, d.ArgFloat("duration", 4f));
            _speed = d.ArgFloat("speed", -1f);
        }

        public override void Begin(BTContext ctx)
        {
            _arrived = false;
            _lookUntil = 0f;
        }

        public override BTStatus Update(BTContext ctx)
        {
            if (_flag >= 0 && !ctx.Board.GetBool(_flag) && !_arrived) return BTStatus.Failure;
            if (!ctx.Board.TryGetPosition(_at, out Vector3 at)) return BTStatus.Failure;
            EnemyMover m = ctx.Brain.Mover;
            if (!_arrived)
            {
                if (m.DistanceTo(at) <= 1f)
                {
                    _arrived = true;
                    _lookUntil = ctx.Time + _duration;
                    m.Halt();
                }
                else if (!m.MoveTo(at, _speed, 0.8f))
                {
                    return BTStatus.Failure;
                }
                return BTStatus.Running;
            }
            if (ctx.Time < _lookUntil)
            {
                m.Spin(ctx.DeltaTime, 120f);
                return BTStatus.Running;
            }
            ctx.Board.SetBool(_flag, false);
            return BTStatus.Success;
        }

        public override void Stop(BTContext ctx) => ctx.Brain.Mover.Halt();
    }

    sealed class WaitAction : BTActionBase
    {
        readonly float _seconds;
        float _until;

        public WaitAction(BTNodeData d) { _seconds = Mathf.Max(0f, d.ArgFloat("seconds", 1f)); }

        public override void Begin(BTContext ctx)
        {
            _until = ctx.Time + _seconds;
            ctx.Brain.Mover.Halt();
        }

        public override BTStatus Update(BTContext ctx) => ctx.Time >= _until ? BTStatus.Success : BTStatus.Running;
    }

    sealed class LookAtAction : BTActionBase
    {
        readonly int _key;
        readonly float _turn;

        public LookAtAction(BTNodeData d, Blackboard bb)
        {
            _key = bb.IndexOf(d.Arg("key", "target"));
            _turn = Mathf.Max(1f, d.ArgFloat("turn_speed", 360f));
        }

        public override BTStatus Update(BTContext ctx)
        {
            if (!ctx.Board.TryGetPosition(_key, out Vector3 at)) return BTStatus.Failure;
            return ctx.Brain.Mover.Face(at, Mathf.Max(ctx.DeltaTime, 0.02f), _turn) ? BTStatus.Success : BTStatus.Running;
        }
    }

    sealed class SetBoolAction : BTActionBase
    {
        readonly int _key;
        readonly bool _value;

        public SetBoolAction(BTNodeData d, Blackboard bb)
        {
            _key = bb.IndexOf(d.Arg("key", ""));
            _value = d.ArgBool("value", true);
        }

        public override BTStatus Update(BTContext ctx)
        {
            ctx.Board.SetBool(_key, _value);
            return BTStatus.Success;
        }
    }

    sealed class ClearKeyAction : BTActionBase
    {
        readonly int _key;
        public ClearKeyAction(BTNodeData d, Blackboard bb) { _key = bb.IndexOf(d.Arg("key", "")); }

        public override BTStatus Update(BTContext ctx)
        {
            ctx.Board.Clear(_key);
            return BTStatus.Success;
        }
    }

    sealed class LogAction : BTActionBase
    {
        readonly string _message;
        public LogAction(BTNodeData d) { _message = d.Arg("message", ""); }

        public override BTStatus Update(BTContext ctx)
        {
#if UNITY_EDITOR || DEVELOPMENT_BUILD
            Debug.Log($"[AI] {ctx.Brain.name}: {_message}", ctx.Brain);
#endif
            return BTStatus.Success;
        }
    }

    // ------------------------------------------------------------------ conditions

    sealed class BoolKeyCondition : IBTCondition
    {
        readonly int _key;
        public BoolKeyCondition(int key) { _key = key; }
        public bool Check(BTContext ctx) => ctx.Board.GetBool(_key);
    }

    sealed class HasKeyCondition : IBTCondition
    {
        readonly int _key;
        public HasKeyCondition(int key) { _key = key; }
        public bool Check(BTContext ctx) => ctx.Board.IsSet(_key);
    }

    sealed class InRangeCondition : IBTCondition
    {
        readonly int _target;
        readonly float _range;

        public InRangeCondition(BTNodeData d, Blackboard bb)
        {
            _target = bb.IndexOf(d.Arg("target", "target"));
            _range = Mathf.Max(0f, d.ArgFloat("range", 2f));
        }

        public bool Check(BTContext ctx) => ctx.Board.TryGetPosition(_target, out Vector3 p) && ctx.Brain.Mover.DistanceTo(p) <= _range;
    }

    sealed class HealthBelowCondition : IBTCondition
    {
        readonly int _health;
        readonly float _value;

        public HealthBelowCondition(BTNodeData d, Blackboard bb)
        {
            _health = bb.IndexOf("health");
            _value = Mathf.Clamp01(d.ArgFloat("value", 0.25f));
        }

        public bool Check(BTContext ctx) => ctx.Board.GetFloat(_health) < _value;
    }

    sealed class CompareFloatCondition : IBTCondition
    {
        readonly int _key, _op;
        readonly float _value;

        public CompareFloatCondition(BTNodeData d, Blackboard bb)
        {
            _key = bb.IndexOf(d.Arg("key", ""));
            _value = d.ArgFloat("value", 0f);
            switch (d.Arg("op", "<"))
            {
                case "<=": _op = 1; break;
                case ">": _op = 2; break;
                case ">=": _op = 3; break;
                case "==": _op = 4; break;
                case "!=": _op = 5; break;
                default: _op = 0; break;
            }
        }

        public bool Check(BTContext ctx)
        {
            float v = ctx.Board.GetFloat(_key);
            switch (_op)
            {
                case 1: return v <= _value;
                case 2: return v > _value;
                case 3: return v >= _value;
                case 4: return Mathf.Approximately(v, _value);
                case 5: return !Mathf.Approximately(v, _value);
                default: return v < _value;
            }
        }
    }

    sealed class ChanceCondition : IBTCondition
    {
        readonly float _p;
        public ChanceCondition(float p) { _p = Mathf.Clamp01(p); }
        public bool Check(BTContext ctx) => UnityEngine.Random.value < _p;
    }
}
