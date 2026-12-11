using UnityEngine;

namespace Game.Starter.Abilities
{
    /// <summary>One hit of damage after scaling, before the receiver's resistances and armor.</summary>
    public struct DamageInfo
    {
        public float amount;
        public string damageType;
        public GameObject source;
        public Vector3 point;

        public DamageInfo(float amount, string damageType, GameObject source, Vector3 point)
        {
            this.amount = amount;
            this.damageType = damageType;
            this.source = source;
            this.point = point;
        }
    }

    /// <summary>
    /// The damage formula the studio's balance tables use (studio-core/src/abilities.rs):
    /// <c>(amount + perPoint × stat) × (1 − resistance) − armor</c>, never below 0.
    /// </summary>
    public static class DamageCalculator
    {
        /// <summary>Effect amount with stat scaling from <paramref name="stats"/> (may be null).</summary>
        public static float Scaled(AbilityEffect effect, StatBlock stats)
        {
            float amount = effect.amount;
            if (!string.IsNullOrEmpty(effect.scalingStat) && stats != null)
            {
                amount += effect.scalingPerPoint * stats.Get(effect.scalingStat);
            }
            return amount;
        }

        /// <summary>Damage left after <paramref name="profile"/>'s resistance and flat armor.</summary>
        public static float Mitigated(float amount, string damageType, ResistanceProfile profile)
        {
            if (profile == null) return Mathf.Max(0f, amount);
            float resisted = amount * (1f - profile.ResistanceTo(damageType));
            return Mathf.Max(0f, resisted - profile.armor);
        }
    }
}
