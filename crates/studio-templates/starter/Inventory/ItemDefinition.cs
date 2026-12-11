using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.Items
{
    [Serializable]
    public struct StatValue
    {
        public string stat;
        public float value;
    }

    /// <summary>What using / equipping an item does: a stat change (optionally timed) or an ability by id.</summary>
    [Serializable]
    public struct ItemEffect
    {
        public string stat;
        public float amount;
        /// <summary>Seconds; 0 = instant (consumables) / while equipped.</summary>
        public float duration;
        public string ability;
    }

    [Serializable]
    public struct ItemAmount
    {
        public ItemDefinition item;
        public int count;

        public ItemAmount(ItemDefinition item, int count)
        {
            this.item = item;
            this.count = count;
        }
    }

    /// <summary>
    /// One item type. Built from <c>Design/items/*.toml</c> by the studio (Items tab → Build in
    /// Unity, or the agents' items_build) — edit the TOML, not the asset, so the studio's checks
    /// (crafting loops, unobtainable items, arbitrage) stay true. Field names are the build's
    /// contract with the bridge.
    /// </summary>
    [CreateAssetMenu(menuName = "Game/Items/Item", fileName = "Item")]
    public sealed class ItemDefinition : ScriptableObject
    {
        public string id = "";
        public string displayName = "";
        [TextArea] public string description = "";
        public string category = "misc";
        public string rarity = "common";
        [Min(1)] public int maxStack = 1;
        [Min(0f)] public float weight;
        [Min(0f)] public float value;
        /// <summary>Equipment slot (empty = not equippable).</summary>
        public string equipSlot = "";
        public bool consumable;
        public Sprite icon;
        public List<StatValue> stats = new List<StatValue>();
        public List<ItemEffect> effects = new List<ItemEffect>();
        public List<string> tags = new List<string>();

        public bool IsStackable => maxStack > 1;
        public bool IsEquipment => !string.IsNullOrEmpty(equipSlot);

        public string Title => string.IsNullOrEmpty(displayName) ? id : displayName;

        public float Stat(string name)
        {
            float v = 0f;
            foreach (StatValue s in stats)
                if (s.stat == name) v += s.value;
            return v;
        }

        public bool HasTag(string tag) => tags != null && tags.Contains(tag);
    }
}
