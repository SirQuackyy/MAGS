using System;
using System.Collections.Generic;
using UnityEngine;
using UnityEngine.Events;

namespace Game.Starter.Abilities
{
    /// <summary>
    /// Casts abilities and fires weapons: ready → wind-up → active (effects land) → recovery →
    /// cooldown, resource costs from <see cref="ResourcePool"/>, weapon magazines and reloads,
    /// combo chains (press the same ability again inside its combo window) and targeting
    /// (self, direction raycast, explicit target, area, projectile).
    /// <para>
    /// Hooks for other systems: <see cref="onActivate"/> / <see cref="onHit"/> UnityEvents (the
    /// studio's feel_apply wires camera shake and hit-stop to them), <see cref="Hook"/> for VFX/SFX
    /// names, and an Animator trigger named by <c>hooks.animation</c>.
    /// </para>
    /// </summary>
    public sealed class AbilityRunner : MonoBehaviour
    {
        public enum Phase
        {
            Ready,
            Windup,
            Active,
            Recovery,
        }

        [SerializeField] AbilityDatabase database;
        [Tooltip("Abilities this character knows (empty = every ability in the database).")]
        [SerializeField] List<AbilityDefinition> abilities = new List<AbilityDefinition>();
        [Tooltip("Where casts originate and aim from (default: this transform).")]
        [SerializeField] Transform aimSource;
        [SerializeField] LayerMask hitMask = ~0;
        [Tooltip("Projectile used when an ability has no spawn effect prefab (a small sphere is created otherwise).")]
        [SerializeField] AbilityProjectile projectilePrefab;
        [SerializeField] bool use2DPhysics;
        public UnityEvent onActivate = new UnityEvent();
        public UnityEvent onHit = new UnityEvent();

        /// <summary>Raised when a cast starts its active phase (or a weapon fires).</summary>
        public event Action<AbilityDefinition> Activated;
        /// <summary>(ability, target, damage dealt) per hit.</summary>
        public event Action<AbilityDefinition, GameObject, float> Hit;
        /// <summary>(ability, reason) when TryActivate is refused: cooldown, cost, busy, locked, reloading.</summary>
        public event Action<AbilityDefinition, string> Failed;
        /// <summary>(kind: vfx | sfx, name) — play the named effect/sound.</summary>
        public event Action<string, string> Hook;

        readonly Dictionary<AbilityDefinition, float> _readyAt = new Dictionary<AbilityDefinition, float>();
        readonly Dictionary<AbilityDefinition, int> _magazine = new Dictionary<AbilityDefinition, int>();
        readonly Dictionary<AbilityDefinition, float> _reloadDone = new Dictionary<AbilityDefinition, float>();
        readonly Dictionary<AbilityEffect, StatusEffectDefinition> _modifierStatus = new Dictionary<AbilityEffect, StatusEffectDefinition>();
        readonly Collider[] _overlap = new Collider[64];
        readonly HashSet<string> _animatorTriggers = new HashSet<string>();

        ResourcePool _resources;
        StatBlock _stats;
        DamageReceiver _self;
        Animator _animator;
        AbilityDefinition _current;
        Phase _phase = Phase.Ready;
        float _phaseEnds;
        Vector3 _aimDirection;
        Transform _target;
        string _comboFrom = "";
        float _comboUntil;

        public Phase CurrentPhase => _phase;
        public AbilityDefinition Current => _current;

        public AbilityDatabase Database
        {
            get => database;
            set => database = value;
        }

        void Awake()
        {
            _resources = GetComponent<ResourcePool>();
            _stats = GetComponent<StatBlock>();
            _self = GetComponent<DamageReceiver>();
            _animator = GetComponentInChildren<Animator>();
            if (aimSource == null) aimSource = transform;
            if (_animator != null && _animator.runtimeAnimatorController != null)
            {
                foreach (AnimatorControllerParameter p in _animator.parameters)
                {
                    if (p.type == AnimatorControllerParameterType.Trigger) _animatorTriggers.Add(p.name);
                }
            }
        }

        public AbilityDefinition Find(string id)
        {
            for (int i = 0; i < abilities.Count; i++)
            {
                if (abilities[i] != null && abilities[i].id == id) return abilities[i];
            }
            return abilities.Count == 0 && database != null ? database.Ability(id) : null;
        }

        /// <summary>Seconds until <paramref name="a"/> can be used again (0 = ready).</summary>
        public float CooldownRemaining(AbilityDefinition a) => a != null && _readyAt.TryGetValue(a, out float t) ? Mathf.Max(0f, t - Time.time) : 0f;

        public int MagazineLeft(AbilityDefinition a) => a == null || a.magazine <= 0 ? -1 : _magazine.TryGetValue(a, out int m) ? m : a.magazine;

        public bool IsReloading(AbilityDefinition a) => a != null && _reloadDone.TryGetValue(a, out float t) && Time.time < t;

        /// <summary>Use an ability by id, aiming along <see cref="aimSource"/>'s forward.</summary>
        public bool TryActivate(string id, Transform target = null) => TryActivate(id, aimSource.forward, target);

        public bool TryActivate(string id, Vector3 aimDirection, Transform target = null)
        {
            // pressing an ability again inside its combo window plays the follow-up instead
            if (_comboFrom == id && Time.time <= _comboUntil)
            {
                AbilityDefinition from = Find(id);
                AbilityDefinition next = from != null ? Find(from.comboNext) : null;
                if (next != null) return Begin(next, aimDirection, target, true);
            }
            AbilityDefinition a = Find(id);
            if (a == null)
            {
                Debug.LogWarning("[Abilities] unknown ability '" + id + "' on " + name, this);
                return false;
            }
            return Begin(a, aimDirection, target, false);
        }

        bool Fail(AbilityDefinition a, string reason)
        {
            Failed?.Invoke(a, reason);
            return false;
        }

        bool Begin(AbilityDefinition a, Vector3 aimDirection, Transform target, bool fromCombo)
        {
            if (a.comboOnly && !fromCombo) return Fail(a, "combo only");
            bool instantShot = a.kind == AbilityKind.Weapon && a.windup <= 0f;
            if (_phase != Phase.Ready && !instantShot) return Fail(a, "busy");
            if (_stats != null && _stats.Level < a.unlockLevel) return Fail(a, "locked");
            if (CooldownRemaining(a) > 0f) return Fail(a, "cooldown");
            if (a.kind == AbilityKind.Weapon && a.magazine > 0)
            {
                if (IsReloading(a)) return Fail(a, "reloading");
                if (MagazineLeft(a) <= 0)
                {
                    Reload(a);
                    return Fail(a, "reloading");
                }
            }
            if (_resources != null && !_resources.TrySpend(a.costResource, a.costAmount)) return Fail(a, "cost");

            _aimDirection = aimDirection.sqrMagnitude > 0.0001f ? aimDirection.normalized : transform.forward;
            _target = target;
            float interval = a.kind == AbilityKind.Weapon ? a.ShotInterval : 0f;
            _readyAt[a] = Time.time + Mathf.Max(a.cooldown, interval);
            if (a.kind == AbilityKind.Weapon && a.magazine > 0)
            {
                _magazine[a] = MagazineLeft(a) - 1;
                if (_magazine[a] <= 0) Reload(a);
            }
            if (!string.IsNullOrEmpty(a.hooks.animation) && _animatorTriggers.Contains(a.hooks.animation)) _animator.SetTrigger(a.hooks.animation);
            if (!string.IsNullOrEmpty(a.hooks.sfx)) Hook?.Invoke("sfx", a.hooks.sfx);

            if (a.kind == AbilityKind.Weapon && a.windup <= 0f)
            {
                Fire(a);
                return true;
            }
            _current = a;
            EnterPhase(Phase.Windup, a.windup);
            return true;
        }

        public void Reload(AbilityDefinition a)
        {
            if (a == null || a.magazine <= 0 || IsReloading(a)) return;
            _reloadDone[a] = Time.time + a.reload;
            _magazine[a] = a.magazine;
        }

        /// <summary>Stop the current cast (interrupt/stagger); its cooldown still runs.</summary>
        public void Interrupt()
        {
            _current = null;
            _phase = Phase.Ready;
        }

        void EnterPhase(Phase p, float duration)
        {
            _phase = p;
            _phaseEnds = Time.time + duration;
        }

        void Update()
        {
            if (_current == null) return;
            while (_current != null && Time.time >= _phaseEnds)
            {
                AbilityDefinition a = _current;
                switch (_phase)
                {
                    case Phase.Windup:
                        Fire(a);
                        EnterPhase(Phase.Active, a.active);
                        break;
                    case Phase.Active:
                        EnterPhase(Phase.Recovery, a.recovery);
                        break;
                    default:
                        _current = null;
                        _phase = Phase.Ready;
                        if (!string.IsNullOrEmpty(a.comboNext) && a.comboWindow > 0f)
                        {
                            _comboFrom = a.id;
                            _comboUntil = Time.time + a.comboWindow;
                        }
                        break;
                }
            }
        }

        void Fire(AbilityDefinition a)
        {
            if (!string.IsNullOrEmpty(a.hooks.vfx)) Hook?.Invoke("vfx", a.hooks.vfx);
            onActivate.Invoke();
            Activated?.Invoke(a);
            Vector3 origin = aimSource.position;
            switch (a.targeting)
            {
                case AbilityTargeting.Self:
                    ApplyEffects(a, gameObject, origin);
                    break;
                case AbilityTargeting.Target:
                    if (_target != null && (a.range <= 0f || Vector3.Distance(origin, _target.position) <= a.range + 0.5f)) ApplyEffects(a, _target.gameObject, origin);
                    break;
                case AbilityTargeting.Direction:
                    GameObject hit = RaycastTarget(origin, _aimDirection, a.range > 0f ? a.range : 2f);
                    if (hit != null) ApplyEffects(a, hit, origin);
                    break;
                case AbilityTargeting.Area:
                    Vector3 centre = _target != null ? _target.position : origin;
                    AreaTargets(a, centre, Mathf.Max(0.1f, a.radius));
                    break;
                case AbilityTargeting.Projectile:
                    LaunchProjectile(a, origin);
                    break;
            }
            SpawnEffects(a, origin);
        }

        GameObject RaycastTarget(Vector3 origin, Vector3 dir, float range)
        {
            if (use2DPhysics)
            {
                RaycastHit2D h2 = Physics2D.Raycast(origin, dir, range, hitMask);
                return h2.collider != null && h2.collider.gameObject != gameObject ? h2.collider.gameObject : null;
            }
            if (Physics.Raycast(origin, dir, out RaycastHit h, range, hitMask, QueryTriggerInteraction.Collide))
            {
                return h.collider.gameObject != gameObject ? h.collider.gameObject : null;
            }
            return null;
        }

        void AreaTargets(AbilityDefinition a, Vector3 centre, float radius)
        {
            if (use2DPhysics)
            {
                foreach (Collider2D c in Physics2D.OverlapCircleAll(centre, radius, hitMask))
                {
                    if (c.gameObject != gameObject) ApplyEffects(a, c.gameObject, centre);
                }
                return;
            }
            int n = Physics.OverlapSphereNonAlloc(centre, radius, _overlap, hitMask, QueryTriggerInteraction.Collide);
            for (int i = 0; i < n; i++)
            {
                if (_overlap[i].gameObject != gameObject) ApplyEffects(a, _overlap[i].gameObject, centre);
            }
        }

        void LaunchProjectile(AbilityDefinition a, Vector3 origin)
        {
            AbilityProjectile p;
            if (projectilePrefab != null)
            {
                p = Instantiate(projectilePrefab, origin, Quaternion.LookRotation(_aimDirection));
            }
            else
            {
                var go = GameObject.CreatePrimitive(PrimitiveType.Sphere);
                go.name = "Projectile_" + a.id;
                go.transform.SetPositionAndRotation(origin, Quaternion.LookRotation(_aimDirection));
                go.transform.localScale = Vector3.one * 0.3f;
                Collider c = go.GetComponent<Collider>();
                if (c != null) c.isTrigger = true;
                p = go.AddComponent<AbilityProjectile>();
            }
            p.Launch(this, a, _aimDirection, a.projectileSpeed > 0f ? a.projectileSpeed : 20f, a.range > 0f ? a.range : 30f);
        }

        void SpawnEffects(AbilityDefinition a, Vector3 origin)
        {
            if (a.targeting == AbilityTargeting.Projectile) return; // the projectile spawns them on impact
            for (int i = 0; i < a.effects.Count; i++)
            {
                AbilityEffect e = a.effects[i];
                if (e.kind == EffectKind.Spawn && e.spawnPrefab != null) Instantiate(e.spawnPrefab, origin + _aimDirection, Quaternion.LookRotation(_aimDirection));
            }
        }

        /// <summary>Apply every effect of <paramref name="a"/> to <paramref name="target"/> (also used by projectiles).</summary>
        public void ApplyEffects(AbilityDefinition a, GameObject target, Vector3 origin)
        {
            DamageReceiver receiver = target != null ? target.GetComponentInParent<DamageReceiver>() : null;
            for (int i = 0; i < a.effects.Count; i++)
            {
                AbilityEffect e = a.effects[i];
                bool onSelf = e.target == EffectTarget.Self;
                DamageReceiver r = onSelf ? _self : receiver;
                GameObject go = onSelf ? gameObject : (receiver != null ? receiver.gameObject : target);
                switch (e.kind)
                {
                    case EffectKind.Damage:
                        if (r == null || !r.IsAlive) break;
                        float total = 0f;
                        string type = string.IsNullOrEmpty(e.damageType) && database != null ? database.DefaultDamageType : e.damageType;
                        for (int h = 0; h < Mathf.Max(1, a.hits); h++)
                        {
                            total += r.Receive(new DamageInfo(DamageCalculator.Scaled(e, _stats), type, gameObject, go.transform.position));
                        }
                        if (total > 0f)
                        {
                            onHit.Invoke();
                            Hit?.Invoke(a, go, total);
                        }
                        break;
                    case EffectKind.Heal:
                        if (r != null) r.Heal(DamageCalculator.Scaled(e, _stats));
                        break;
                    case EffectKind.Status:
                        StatusEffectController sc = go != null ? go.GetComponentInParent<StatusEffectController>() : null;
                        if (sc != null && database != null) sc.Apply(database.Status(e.status), Mathf.Max(1, e.stacks), gameObject);
                        break;
                    case EffectKind.Knockback:
                        if (r != null) r.Knockback(origin, e.force);
                        break;
                    case EffectKind.Modifier:
                        StatusEffectController mc = go != null ? go.GetComponentInParent<StatusEffectController>() : null;
                        if (mc != null) mc.Apply(ModifierStatus(a, e), 1, gameObject);
                        break;
                }
            }
        }

        // A one-modifier status per Modifier effect (created once, kept for the runner's lifetime).
        StatusEffectDefinition ModifierStatus(AbilityDefinition a, AbilityEffect e)
        {
            if (_modifierStatus.TryGetValue(e, out StatusEffectDefinition s) && s != null) return s;
            s = ScriptableObject.CreateInstance<StatusEffectDefinition>();
            s.name = a.id + "_" + e.stat;
            s.id = a.id + "." + e.stat;
            s.displayName = e.stat;
            s.duration = e.duration > 0f ? e.duration : 3600f;
            s.tick = 0f;
            s.modifiers.Add(new StatModifier { stat = e.stat, mode = e.mode, value = e.value });
            _modifierStatus[e] = s;
            return s;
        }

        void OnDestroy()
        {
            foreach (StatusEffectDefinition s in _modifierStatus.Values)
            {
                if (s != null) Destroy(s);
            }
            _modifierStatus.Clear();
        }
    }
}
