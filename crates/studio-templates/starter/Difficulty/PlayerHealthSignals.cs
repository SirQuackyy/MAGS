using UnityEngine;

namespace Game.Starter.Difficulty
{
    /// <summary>
    /// Put this next to the player's <see cref="Health"/>: damage taken and deaths feed the
    /// <see cref="DifficultyDirector"/> in every build (the telemetry hook only works in the Editor
    /// and development builds). Turn off the director's "Listen To Telemetry" when you use this, so
    /// events aren't counted twice.
    /// </summary>
    [RequireComponent(typeof(Health))]
    public sealed class PlayerHealthSignals : MonoBehaviour
    {
        Health _health;

        void Awake()
        {
            _health = GetComponent<Health>();
        }

        void OnEnable()
        {
            if (_health == null) return;
            _health.Damaged += OnDamaged;
            _health.Died += OnDied;
        }

        void OnDisable()
        {
            if (_health == null) return;
            _health.Damaged -= OnDamaged;
            _health.Died -= OnDied;
        }

        void OnDamaged(float amount, GameObject source)
        {
            DifficultyDirector.ReportDamage(amount);
        }

        void OnDied()
        {
            DifficultyDirector.ReportDeath();
        }
    }
}
