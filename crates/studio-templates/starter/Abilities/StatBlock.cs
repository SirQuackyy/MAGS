using UnityEngine;

namespace Game.Starter.Abilities
{
    /// <summary>
    /// Stat values (power, move_speed …) of a character at its level: database base + per-level
    /// growth, then the modifiers of active status effects (<see cref="StatusEffectController"/>).
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class StatBlock : MonoBehaviour
    {
        [SerializeField] AbilityDatabase database;
        [SerializeField, Min(1)] int level = 1;

        StatusEffectController _statuses;

        public int Level
        {
            get => level;
            set => level = Mathf.Max(1, value);
        }

        public AbilityDatabase Database
        {
            get => database;
            set => database = value;
        }

        void Awake()
        {
            _statuses = GetComponent<StatusEffectController>();
        }

        /// <summary>Base value of a stat at the current level (0 when unknown) …</summary>
        public float Base(string stat)
        {
            StatSpec s = database != null ? database.Stat(stat) : null;
            return s != null ? s.At(level) : 0f;
        }

        /// <summary>… with active status modifiers applied (adds first, then multipliers).</summary>
        public float Get(string stat)
        {
            float v = Base(stat);
            return _statuses != null ? _statuses.Modify(stat, v) : v;
        }
    }
}
