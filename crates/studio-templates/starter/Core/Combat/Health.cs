using System;
using System.Globalization;
using UnityEngine;
using UnityEngine.Events;

namespace Game.Starter
{
    /// <summary>Anything that can take damage (players, enemies, crates).</summary>
    public interface IDamageable
    {
        bool IsAlive { get; }
        void TakeDamage(float amount, GameObject source = null);
    }

    [Serializable]
    public sealed class FloatUnityEvent : UnityEvent<float>
    {
    }

    /// <summary>
    /// Health with brief invulnerability after a hit, UnityEvents for designers, C# events for
    /// code and an optional <see cref="FloatEventChannel"/> broadcasting normalized health (UI bars).
    /// </summary>
    public sealed class Health : MonoBehaviour, IDamageable
    {
        [SerializeField, Min(1f)] float maxHealth = 100f;
        [SerializeField, Min(0f)] float invulnerableSeconds = 0.2f;
        [SerializeField] bool destroyOnDeath;
        [Tooltip("Optional: raised with Normalized (0..1) whenever health changes.")]
        [SerializeField] FloatEventChannel healthChangedChannel = null;
        [SerializeField] FloatUnityEvent onDamaged = new FloatUnityEvent();
        [SerializeField] FloatUnityEvent onHealed = new FloatUnityEvent();
        [SerializeField] UnityEvent onDied = new UnityEvent();

        float _invulnerableUntil;

        /// <summary>(amount, source) after damage was applied.</summary>
        public event Action<float, GameObject> Damaged;
        public event Action Died;

        public float Current { get; private set; }
        public float Max => maxHealth;
        public float Normalized => maxHealth > 0f ? Current / maxHealth : 0f;
        public bool IsAlive => Current > 0f;

        void Awake()
        {
            Current = maxHealth;
        }

        public void TakeDamage(float amount, GameObject source = null)
        {
            if (!IsAlive || amount <= 0f || Time.time < _invulnerableUntil) return;
            Current = Mathf.Max(0f, Current - amount);
            _invulnerableUntil = Time.time + invulnerableSeconds;
            onDamaged.Invoke(amount);
            Damaged?.Invoke(amount, source);
            StudioTelemetry.Event(CompareTag("Player") ? "player_damage" : "damage", transform.position, amount.ToString("0.##", CultureInfo.InvariantCulture));
            Broadcast();
            if (!IsAlive) Die();
        }

        public void Heal(float amount)
        {
            if (!IsAlive || amount <= 0f) return;
            float before = Current;
            Current = Mathf.Min(maxHealth, Current + amount);
            if (Current > before)
            {
                onHealed.Invoke(Current - before);
                Broadcast();
            }
        }

        public void Kill()
        {
            if (!IsAlive) return;
            Current = 0f;
            Broadcast();
            Die();
        }

        public void ResetHealth()
        {
            Current = maxHealth;
            _invulnerableUntil = 0f;
            Broadcast();
        }

        void Broadcast()
        {
            if (healthChangedChannel != null) healthChangedChannel.Raise(Normalized);
        }

        void Die()
        {
            // heatmaps (GameDev Agent Studio): no-op outside the Editor / development builds
            StudioTelemetry.Event(CompareTag("Player") ? "player_death" : "death", transform.position);
            onDied.Invoke();
            Died?.Invoke();
            if (destroyOnDeath) Destroy(gameObject);
        }
    }

    /// <summary>Damages <see cref="IDamageable"/>s it touches (3D and 2D, triggers and collisions).</summary>
    public sealed class DamageOnContact : MonoBehaviour
    {
        [SerializeField, Min(0f)] float damage = 10f;
        [SerializeField, Min(0f)] float repeatSeconds = 0.5f;
        [SerializeField] bool destroySelfOnHit;

        float _next;

        void OnTriggerEnter(Collider other) { Hit(other.gameObject); }
        void OnTriggerStay(Collider other) { Hit(other.gameObject); }
        void OnCollisionEnter(Collision collision) { Hit(collision.gameObject); }
        void OnTriggerEnter2D(Collider2D other) { Hit(other.gameObject); }
        void OnTriggerStay2D(Collider2D other) { Hit(other.gameObject); }
        void OnCollisionEnter2D(Collision2D collision) { Hit(collision.gameObject); }

        void Hit(GameObject target)
        {
            if (Time.time < _next) return;
            IDamageable d = target.GetComponentInParent<IDamageable>();
            if (d == null || !d.IsAlive) return;
            _next = Time.time + repeatSeconds;
            d.TakeDamage(damage, gameObject);
            if (destroySelfOnHit) Destroy(gameObject);
        }
    }
}
