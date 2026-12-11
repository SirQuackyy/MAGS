using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.Abilities
{
    /// <summary>Fraction of a damage type removed (0.25 = 25 % less, −0.5 = 50 % more, 1 = immune).</summary>
    [Serializable]
    public sealed class Resistance
    {
        public string damageType = "";
        [Range(-10f, 1f)] public float value;
    }

    /// <summary>
    /// Health, flat armor and resistances of an enemy archetype (the studio's balance tables use
    /// the same numbers for time-to-kill). Put it on a <see cref="DamageReceiver"/>.
    /// </summary>
    [CreateAssetMenu(menuName = "Game/Abilities/Resistance Profile", fileName = "Profile")]
    public sealed class ResistanceProfile : ScriptableObject
    {
        public string id = "";
        public string displayName = "";
        [Min(0.01f)] public float maxHealth = 100f;
        [Tooltip("Flat damage removed from every hit (after resistances).")]
        [Min(0f)] public float armor;
        public List<Resistance> resistances = new List<Resistance>();

        public float ResistanceTo(string damageType)
        {
            for (int i = 0; i < resistances.Count; i++)
            {
                if (resistances[i].damageType == damageType) return resistances[i].value;
            }
            return 0f;
        }
    }
}
