using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.Items
{
    [Serializable]
    public struct LootEntry
    {
        /// <summary>Drop this item…</summary>
        public ItemDefinition item;
        /// <summary>…or roll this nested table.</summary>
        public LootTable table;
        public float weight;
        public int min;
        public int max;
        /// <summary>Rarity used for pity (empty = the item's).</summary>
        public string rarity;

        public string Rarity => !string.IsNullOrEmpty(rarity) ? rarity : item != null ? item.rarity : "";
    }

    /// <summary>
    /// A loot table (built from Design/items/*.toml). Roll it with <see cref="LootRoller"/>;
    /// the studio's loot simulator uses the same rules, so its drop rates match the game.
    /// </summary>
    [CreateAssetMenu(menuName = "Game/Items/Loot table", fileName = "LootTable")]
    public sealed class LootTable : ScriptableObject
    {
        public string id = "";
        [Min(0)] public int rollsMin = 1;
        [Min(0)] public int rollsMax = 1;
        /// <summary>Weight of "nothing" in each roll.</summary>
        [Min(0f)] public float emptyWeight;
        public List<LootEntry> entries = new List<LootEntry>();
        /// <summary>Always dropped, once per roll of the table.</summary>
        public List<ItemAmount> guaranteed = new List<ItemAmount>();
        /// <summary>Bad-luck protection: after <see cref="pityAfter"/> - 1 rolls without this rarity, the next roll is that rarity.</summary>
        public string pityRarity = "";
        [Min(0)] public int pityAfter;
    }
}
