using System;

namespace Game.Starter.Items
{
    /// <summary>
    /// Crafting: checks station, unlock flag and inputs, then swaps inputs for outputs
    /// all-or-nothing (the inventory is restored when the outputs do not fit).
    /// </summary>
    public static class CraftingService
    {
        /// <summary>Your unlock check for recipes with an unlockFlag (null = everything unlocked).</summary>
        public static Func<string, bool> IsUnlocked;

        public static event Action<RecipeDefinition> Crafted;

        [UnityEngine.RuntimeInitializeOnLoadMethod(UnityEngine.RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            IsUnlocked = null;
            Crafted = null;
        }

        /// <summary>Why <paramref name="recipe"/> can't be crafted right now (null = it can).</summary>
        public static string Blocker(RecipeDefinition recipe, Inventory inventory, string station = null)
        {
            if (recipe == null || inventory == null) return "nothing to craft";
            if (!string.IsNullOrEmpty(recipe.station) && recipe.station != station) return "needs a " + recipe.station;
            if (!string.IsNullOrEmpty(recipe.unlockFlag) && IsUnlocked != null && !IsUnlocked(recipe.unlockFlag)) return "not unlocked yet";
            foreach (ItemAmount i in recipe.inputs)
            {
                if (i.item == null) return "recipe has a missing input";
                if (!inventory.Has(i.item, Math.Max(1, i.count))) return $"needs {Math.Max(1, i.count)} × {i.item.Title} (have {inventory.Count(i.item)})";
            }
            return null;
        }

        public static bool CanCraft(RecipeDefinition recipe, Inventory inventory, string station = null) => Blocker(recipe, inventory, station) == null;

        public static bool Craft(RecipeDefinition recipe, Inventory inventory, string station = null)
        {
            if (!CanCraft(recipe, inventory, station)) return false;
            var before = inventory.Snapshot();
            foreach (ItemAmount i in recipe.inputs) inventory.Remove(i.item, Math.Max(1, i.count));
            foreach (ItemAmount o in recipe.outputs)
            {
                if (o.item == null) continue;
                if (!inventory.TryAdd(o.item, Math.Max(1, o.count), out _))
                {
                    inventory.Restore(before);
                    return false;
                }
            }
            Crafted?.Invoke(recipe);
            return true;
        }
    }
}
