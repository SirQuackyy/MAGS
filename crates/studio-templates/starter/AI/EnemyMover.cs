using UnityEngine;
using UnityEngine.AI;

namespace Game.Starter.AI
{
    /// <summary>
    /// Movement used by the built-in actions: a NavMeshAgent when the enemy has one and stands on a
    /// baked NavMesh (AI Navigation package), otherwise simple steering on the XZ plane (or XY with
    /// 2D movement — sprites flip to face their direction).
    /// </summary>
    public sealed class EnemyMover
    {
        readonly Transform _t;
        readonly NavMeshAgent _agent;
        readonly SpriteRenderer _sprite;
        readonly bool _2d;
        readonly float _defaultSpeed;
        readonly float _turnSpeed;
        Vector3 _dest;
        float _speed;
        float _stop;
        bool _moving;

        /// <summary>2D facing: +1 right, -1 left.</summary>
        public float Facing { get; private set; } = 1f;

        public EnemyMover(Transform t, NavMeshAgent agent, bool movement2D, float defaultSpeed, float turnSpeed)
        {
            _t = t;
            _agent = agent;
            _2d = movement2D;
            _defaultSpeed = Mathf.Max(0f, defaultSpeed);
            _turnSpeed = Mathf.Max(1f, turnSpeed);
            _sprite = movement2D ? t.GetComponentInChildren<SpriteRenderer>() : null;
        }

        public Vector3 Position => _t.position;
        public bool IsMoving => _moving;
        bool UseAgent => !_2d && _agent != null && _agent.isActiveAndEnabled && _agent.isOnNavMesh;

        /// <summary>Removes the vertical axis (Y in 3D, Z in 2D).</summary>
        public Vector3 Planar(Vector3 v)
        {
            if (_2d) v.z = 0f;
            else v.y = 0f;
            return v;
        }

        public float DistanceTo(Vector3 p) => Planar(p - _t.position).magnitude;

        public bool Arrived
        {
            get
            {
                if (!_moving) return true;
                if (UseAgent) return !_agent.pathPending && _agent.remainingDistance <= Mathf.Max(_stop, _agent.stoppingDistance) + 0.05f;
                return DistanceTo(_dest) <= _stop + 0.05f;
            }
        }

        /// <summary>Head for <paramref name="to"/> (speed &lt; 0 = the brain's move speed). False when unreachable.</summary>
        public bool MoveTo(Vector3 to, float speed, float stopDistance)
        {
            _speed = speed < 0f ? _defaultSpeed : speed;
            _stop = Mathf.Max(0.05f, stopDistance);
            if (UseAgent)
            {
                _agent.speed = _speed;
                _agent.stoppingDistance = _stop;
                _agent.isStopped = false;
                if (!_moving || (to - _dest).sqrMagnitude > 0.04f)
                {
                    if (!_agent.SetDestination(to)) return false;
                }
            }
            _dest = to;
            _moving = true;
            return true;
        }

        public void Halt()
        {
            _moving = false;
            if (UseAgent)
            {
                _agent.isStopped = true;
                _agent.ResetPath();
            }
        }

        /// <summary>Turn toward a point; true when facing it (within 5°).</summary>
        public bool Face(Vector3 at, float dt, float degreesPerSecond)
        {
            Vector3 dir = Planar(at - _t.position);
            if (dir.sqrMagnitude < 1e-6f) return true;
            if (_2d)
            {
                SetFacing(dir.x);
                return true;
            }
            Quaternion want = Quaternion.LookRotation(dir.normalized, Vector3.up);
            _t.rotation = Quaternion.RotateTowards(_t.rotation, want, degreesPerSecond * dt);
            return Quaternion.Angle(_t.rotation, want) < 5f;
        }

        /// <summary>Look around in place (Search).</summary>
        public void Spin(float dt, float degreesPerSecond)
        {
            if (_2d)
            {
                if (Mathf.Repeat(Time.time, 2f) < dt) SetFacing(-Facing);
                return;
            }
            _t.Rotate(0f, degreesPerSecond * dt, 0f, Space.World);
        }

        /// <summary>Per-frame steering when no NavMeshAgent drives the enemy.</summary>
        public void Step(float dt)
        {
            if (!_moving || UseAgent) return;
            Vector3 to = Planar(_dest - _t.position);
            float dist = to.magnitude;
            if (dist <= _stop)
            {
                _moving = false;
                return;
            }
            Vector3 step = to / dist * Mathf.Min(dist - _stop * 0.5f, _speed * dt);
            _t.position += step;
            Face(_dest, dt, _turnSpeed);
        }

        void SetFacing(float x)
        {
            if (Mathf.Abs(x) < 1e-4f) return;
            Facing = x > 0f ? 1f : -1f;
            if (_sprite != null) _sprite.flipX = Facing < 0f;
        }
    }
}
