using System;
using UnityEngine;
using UnityEngine.AI;

namespace Game.Starter.AI
{
    /// <summary>
    /// Runs a <see cref="BehaviourTreeAsset"/> on an enemy: builds the nodes once, ticks them at the
    /// tree's rate (no allocation per tick), keeps the reserved blackboard keys up to date from its
    /// perception (sight cone + line of sight, hearing radius, reported noises) and its Health, and
    /// moves through <see cref="EnemyMover"/> (NavMeshAgent when present, simple steering otherwise).
    /// MAGS's Enemy AI tab can watch any running brain live (bridge ai_debug).
    /// </summary>
    [DisallowMultipleComponent]
    [AddComponentMenu("Game/AI/Enemy Brain")]
    public sealed class EnemyBrain : MonoBehaviour
    {
        [SerializeField] BehaviourTreeAsset tree = null;

        [Header("World")]
        [Tooltip("Patrol route (in order).")]
        [SerializeField] Transform[] waypoints = Array.Empty<Transform>();
        [Tooltip("Explicit target; otherwise the first object tagged Target Tag.")]
        [SerializeField] Transform target = null;
        [SerializeField] string targetTag = "Player";
        [Tooltip("Layers that block line of sight.")]
        [SerializeField] LayerMask sightBlockers = ~0;

        [Header("Movement")]
        [Tooltip("Move and look on the XY plane (2D games); sprites flip to face their direction.")]
        [SerializeField] bool movement2D = false;
        [SerializeField, Min(0f)] float moveSpeed = 3.5f;
        [SerializeField, Min(1f)] float turnSpeed = 540f;

        [Header("Perception")]
        [Tooltip("Use the values below instead of the tree's perception settings.")]
        [SerializeField] bool overridePerception = false;
        [SerializeField] BTPerceptionData perception = new BTPerceptionData();

        /// <summary>Raised after an Attack action deals damage (hook animations / sounds here).</summary>
        public event Action<Transform> Attacked;

        static int s_count;
        static readonly RaycastHit2D[] s_hits2D = new RaycastHit2D[8];

        BTNode[] _nodes = Array.Empty<BTNode>();
        BTNode _root;
        BTContext _ctx;
        Health _health;
        Transform _targetT;
        float _nextTick, _lastTick, _lastPerceived = -999f, _nextFind;
        int _kSelf, _kTarget, _kCanSee, _kCanHear, _kLastSeen, _kHasLastSeen, _kHealth, _kHome;

        public BehaviourTreeAsset Tree => tree;
        public Blackboard Board { get; private set; }
        public EnemyMover Mover { get; private set; }
        public Transform[] Waypoints => waypoints;
        public BTNode Root => _root;
        public BTNode[] Nodes => _nodes;
        /// <summary>Stable id while playing (name#n) used by the studio's debugger.</summary>
        public string DebugId { get; private set; }
        internal BTContext Context => _ctx;
        internal string BuiltSourcePath { get; private set; }
        internal string BuiltSourceHash { get; private set; }
        public BTPerceptionData Perception => overridePerception || tree == null ? perception : tree.perception;

        void Awake()
        {
            DebugId = name + "#" + (++s_count);
            Mover = new EnemyMover(transform, GetComponent<NavMeshAgent>(), movement2D, moveSpeed, turnSpeed);
            _health = GetComponent<Health>();
            Build();
        }

        void OnEnable() => BTDebug.Register(this);

        void OnDisable()
        {
            BTDebug.Unregister(this);
            if (_root != null && _ctx != null) _root.Abort(_ctx);
            if (Mover != null) Mover.Halt();
        }

        /// <summary>Swap the tree at runtime (aborts the running branch).</summary>
        public void SetTree(BehaviourTreeAsset newTree)
        {
            if (_root != null && _ctx != null) _root.Abort(_ctx);
            tree = newTree;
            Build();
        }

        void Build()
        {
            Board = new Blackboard();
            _kSelf = Board.Define("self", BBType.Object);
            _kTarget = Board.Define("target", BBType.Object);
            _kCanSee = Board.Define("can_see", BBType.Bool);
            _kCanHear = Board.Define("can_hear", BBType.Bool);
            _kLastSeen = Board.Define("last_seen", BBType.Vector3);
            _kHasLastSeen = Board.Define("has_last_seen", BBType.Bool);
            _kHealth = Board.Define("health", BBType.Float);
            _kHome = Board.Define("home", BBType.Vector3);
            Board.SetObject(_kSelf, gameObject);
            Board.SetVector(_kHome, transform.position);
            Board.SetFloat(_kHealth, 1f);
            _ctx = new BTContext { Brain = this, Board = Board };
            _root = null;
            _nodes = Array.Empty<BTNode>();
            BuiltSourcePath = tree != null ? tree.sourcePath : null;
            BuiltSourceHash = tree != null ? tree.sourceHash : null;
            if (tree == null) return;
            if (tree.keys != null)
            {
                foreach (BTKeyData k in tree.keys)
                {
                    if (k == null || string.IsNullOrEmpty(k.name)) continue;
                    if (!Blackboard.TryParseType(k.type, out BBType t)) Debug.LogWarning($"[AI] {tree.name}: key '{k.name}' has unknown type '{k.type}'", this);
                    Board.Define(k.name, t);
                }
            }
            _nodes = BTBuilder.Build(tree, Board, out _root);
            _ctx.ResetTrace(_nodes.Length);
        }

        void Update()
        {
            if (PauseMenu.IsPaused) return;
            if (Mover != null) Mover.Step(Time.deltaTime);
            if (_root == null) return;
            float now = Time.time;
            if (now < _nextTick) return;
            float rate = Mathf.Clamp(tree.tickRate, 1f, 60f);
            _nextTick = now + 1f / rate;
            Perceive(now);
            _ctx.DeltaTime = _lastTick > 0f ? now - _lastTick : 1f / rate;
            _lastTick = now;
            _ctx.Time = now;
            _ctx.TickCount++;
            _ctx.ResetTrace(_nodes.Length);
            _root.Tick(_ctx);
            BTDebug.Record(this);
        }

        void Perceive(float now)
        {
            BTPerceptionData p = Perception;
            if (target != null) _targetT = target;
            else if (_targetT == null && now >= _nextFind && !string.IsNullOrEmpty(targetTag))
            {
                _nextFind = now + 1f;
                GameObject go = null;
                try { go = GameObject.FindWithTag(targetTag); }
                catch (UnityException) { /* tag not defined in this project */ }
                if (go != null) _targetT = go.transform;
            }
            bool see = false, hear = false;
            if (_targetT != null && _targetT.gameObject.activeInHierarchy)
            {
                Vector3 eye = transform.position + (movement2D ? Vector3.zero : Vector3.up * p.eyeHeight);
                Vector3 aim = _targetT.position + (movement2D ? Vector3.zero : Vector3.up * p.eyeHeight * 0.8f);
                Vector3 flat = Mover.Planar(aim - eye);
                float dist = flat.magnitude;
                if (dist <= p.sightRange)
                {
                    Vector3 forward = movement2D ? new Vector3(Mover.Facing, 0f, 0f) : Mover.Planar(transform.forward);
                    if (Vector3.Angle(forward, flat) <= p.sightAngle * 0.5f && LineOfSight(eye, aim)) see = true;
                }
                if (dist <= p.hearingRadius) hear = true;
            }
            if (see || hear)
            {
                Board.SetObject(_kTarget, _targetT);
                Board.SetVector(_kLastSeen, _targetT.position);
                Board.SetBool(_kHasLastSeen, true);
                _lastPerceived = now;
            }
            else if (EnemyNoise.Heard(transform.position, p.hearingRadius, now, out Vector3 noise))
            {
                hear = true;
                Board.SetVector(_kLastSeen, noise);
                Board.SetBool(_kHasLastSeen, true);
            }
            if (!see && !hear && now - _lastPerceived > p.loseTargetAfter) Board.SetObject(_kTarget, null);
            Board.SetBool(_kCanSee, see);
            Board.SetBool(_kCanHear, hear);
            Board.SetFloat(_kHealth, _health != null ? _health.Normalized : 1f);
        }

        bool LineOfSight(Vector3 from, Vector3 to)
        {
            if (movement2D)
            {
                var filter = new ContactFilter2D();
                filter.useTriggers = false;
                filter.SetLayerMask(sightBlockers);
                int n = Physics2D.Linecast(from, to, filter, s_hits2D);
                float best = float.MaxValue;
                Transform first = null;
                for (int i = 0; i < n; i++)
                {
                    Transform t = s_hits2D[i].collider != null ? s_hits2D[i].collider.transform : null;
                    if (t == null || t == transform || t.IsChildOf(transform)) continue;
                    if (s_hits2D[i].distance < best)
                    {
                        best = s_hits2D[i].distance;
                        first = t;
                    }
                }
                return first == null || first == _targetT || first.IsChildOf(_targetT);
            }
            if (!Physics.Linecast(from, to, out RaycastHit hit, sightBlockers, QueryTriggerInteraction.Ignore)) return true;
            Transform h = hit.transform;
            return h == _targetT || h.IsChildOf(_targetT) || h == transform || h.IsChildOf(transform);
        }

        internal void RaiseAttack(Transform victim) => Attacked?.Invoke(victim);

        void OnDrawGizmosSelected()
        {
            BTPerceptionData p = Perception;
            Vector3 o = transform.position;
            Gizmos.color = new Color(1f, 0.8f, 0.2f, 0.5f);
            Gizmos.DrawWireSphere(o, p.hearingRadius);
            Gizmos.color = new Color(1f, 0.3f, 0.3f, 0.8f);
            Vector3 fwd = movement2D ? Vector3.right * (Mover != null ? Mover.Facing : 1f) : transform.forward;
            Vector3 axis = movement2D ? Vector3.forward : Vector3.up;
            Vector3 left = Quaternion.AngleAxis(-p.sightAngle * 0.5f, axis) * fwd;
            Vector3 right = Quaternion.AngleAxis(p.sightAngle * 0.5f, axis) * fwd;
            Gizmos.DrawLine(o, o + left * p.sightRange);
            Gizmos.DrawLine(o, o + right * p.sightRange);
            Gizmos.DrawLine(o + left * p.sightRange, o + fwd * p.sightRange);
            Gizmos.DrawLine(o + fwd * p.sightRange, o + right * p.sightRange);
        }
    }

    /// <summary>
    /// Noises enemies can hear (gunshots, breaking crates, footsteps): <c>EnemyNoise.Report(pos, radius)</c>.
    /// An enemy hears it when it is within radius + its hearing radius during the next 0.75 s.
    /// </summary>
    public static class EnemyNoise
    {
        struct Noise
        {
            public Vector3 Position;
            public float Radius;
            public float Time;
        }

        const float Lifetime = 0.75f;
        static readonly Noise[] s_ring = new Noise[16];
        static int s_next;

        public static void Report(Vector3 position, float radius)
        {
            s_ring[s_next] = new Noise { Position = position, Radius = Mathf.Max(0f, radius), Time = UnityEngine.Time.time };
            s_next = (s_next + 1) % s_ring.Length;
        }

        public static bool Heard(Vector3 listener, float hearingRadius, float now, out Vector3 position)
        {
            position = Vector3.zero;
            float best = float.MaxValue;
            for (int i = 0; i < s_ring.Length; i++)
            {
                Noise n = s_ring[i];
                if (n.Time <= 0f || now - n.Time > Lifetime) continue;
                float d = (n.Position - listener).magnitude;
                if (d <= n.Radius + hearingRadius && d < best)
                {
                    best = d;
                    position = n.Position;
                }
            }
            return best < float.MaxValue;
        }
    }
}
