using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.Items
{
    /// <summary>A crafting recipe (built from Design/items/*.toml by the studio).</summary>
    [CreateAssetMenu(menuName = "Game/Items/Recipe", fileName = "Recipe")]
    public sealed class RecipeDefinition : ScriptableObject
    {
        public string id = "";
        public string displayName = "";
        public List<ItemAmount> inputs = new List<ItemAmount>();
        public List<ItemAmount> outputs = new List<ItemAmount>();
        /// <summary>Crafting station id (empty = anywhere).</summary>
        public string station = "";
        [Min(0f)] public float craftSeconds;
        /// <summary>Flag the game must have unlocked (empty = always).</summary>
        public string unlockFlag = "";

        public string Title => string.IsNullOrEmpty(displayName) ? id : displayName;
    }
}
