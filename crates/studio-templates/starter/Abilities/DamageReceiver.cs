using System;
using UnityEngine;
using UnityEngine.Events;

namespace Game.Starter.Abilities
{
    /// <summary>
    /// Receives ability damage: applies the <see cref="ResistanceProfile"/> (resistances + armor),
    /// then forwards it to the object's <see cref="IDamageable"/> (the core kit's Health) and
    /// knockback to its Rigidbody / Rigidbody2D. Heals go to <see cref="Health.Heal"/>.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class DamageReceiver : MonoBehaviour
    {
        [SerializeField] ResistanceProfile profile;
        [SerializeField] UnityEvent onHit = new UnityEvent();

        IDamageable _damageable;
        Health _health;
        Rigidbody _body;
        Rigidbody2D _body2D;

        /// <summary>(damage after mitigation, damage type, source).</summary>
        public event Action<float, string, GameObject> Damaged;

        public ResistanceProfile Profile
        {
            get => profile;
            set => profile = value;
        }

        public bool IsAlive => _damageable == null || _damageable.IsAlive;

        void Awake()
        {
            _damageable = GetComponent<IDamageable>();
            _health = GetComponent<Health>();
            _body = GetComponent<Rigidbody>();
            _body2D = GetComponent<Rigidbody2D>();
        }

        /// <summary>Apply one hit; returns the damage dealt after resistances and armor.</summary>
        public float Receive(DamageInfo hit)
        {
            float dealt = DamageCalculator.Mitigated(hit.amount, hit.damageType, profile);
            if (dealt <= 0f) return 0f;
            if (_damageable != null) _damageable.TakeDamage(dealt, hit.source);
            onHit.Invoke();
            Damaged?.Invoke(dealt, hit.damageType, hit.source);
            return dealt;
        }

        public void Heal(float amount)
        {
            if (_health != null && amount > 0f) _health.Heal(amount);
        }

        public void Knockback(Vector3 from, float force)
        {
            Vector3 dir = transform.position - from;
            dir.y = Mathf.Max(0f, dir.y);
            if (dir.sqrMagnitude < 0.0001f) dir = transform.forward;
            dir.Normalize();
            if (_body != null)
            {
                _body.AddForce(dir * force, ForceMode.Impulse);
            }
            else if (_body2D != null)
            {
                _body2D.AddForce(new Vector2(dir.x, dir.y) * force, ForceMode2D.Impulse);
            }
        }
    }
}
