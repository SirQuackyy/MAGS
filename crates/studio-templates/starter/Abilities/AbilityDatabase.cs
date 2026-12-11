using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.Abilities
{
    [Serializable]
    public sealed class ResourceSpec
    {
        public string id = "";
        public float max = 100f;
        [Tooltip("Per second (0 = refilled only by gameplay, e.g. ammo pickups).")]
        public float regen;
    }

    [Serializable]
    public sealed class StatSpec
    {
        public string id = "";
        public float baseValue;
        public float perLevel;

        public float At(int level) => baseValue + perLevel * Mathf.Max(0, level - 1);
    }

    /// <summary>
    /// Everything of one ability set: abilities, status effects, resistance profiles, damage types,
    /// resources and stat scaling. Assign it to <see cref="AbilityRunner"/>, <see cref="StatusEffectController"/>
    /// and <see cref="ResourcePool"/>; look things up by id.
    /// </summary>
    [CreateAssetMenu(menuName = "Game/Abilities/Ability Database", fileName = "AbilityDatabase")]
    public sealed class AbilityDatabase : ScriptableObject
    {
        public string setName = "";
        public List<AbilityDefinition> abilities = new List<AbilityDefinition>();
        public List<StatusEffectDefinition> statuses = new List<StatusEffectDefinition>();
        public List<ResistanceProfile> profiles = new List<ResistanceProfile>();
        public List<string> damageTypes = new List<string>();
        public List<ResourceSpec> resources = new List<ResourceSpec>();
        public List<StatSpec> stats = new List<StatSpec>();

        public AbilityDefinition Ability(string id)
        {
            for (int i = 0; i < abilities.Count; i++)
            {
                if (abilities[i] != null && abilities[i].id == id) return abilities[i];
            }
            return null;
        }

        public StatusEffectDefinition Status(string id)
        {
            for (int i = 0; i < statuses.Count; i++)
            {
                if (statuses[i] != null && statuses[i].id == id) return statuses[i];
            }
            return null;
        }

        public ResistanceProfile Profile(string id)
        {
            for (int i = 0; i < profiles.Count; i++)
            {
                if (profiles[i] != null && profiles[i].id == id) return profiles[i];
            }
            return null;
        }

        public ResourceSpec Resource(string id)
        {
            for (int i = 0; i < resources.Count; i++)
            {
                if (resources[i].id == id) return resources[i];
            }
            return null;
        }

        public StatSpec Stat(string id)
        {
            for (int i = 0; i < stats.Count; i++)
            {
                if (stats[i].id == id) return stats[i];
            }
            return null;
        }

        /// <summary>The first damage type (used when an effect names none).</summary>
        public string DefaultDamageType => damageTypes.Count > 0 ? damageTypes[0] : "";
    }
}
