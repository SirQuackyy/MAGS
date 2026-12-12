using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.Items
{
    /// <summary>
    /// Every item, recipe and loot table by id (built by the studio into
    /// <c>Assets/_Project/Data/Items/Resources/ItemDatabase.asset</c>, so
    /// <see cref="Load"/> finds it). Saves store item ids; this turns them back into items.
    /// </summary>
    [CreateAssetMenu(menuName = "Game/Items/Item database", fileName = "ItemDatabase")]
    public sealed class ItemDatabase : ScriptableObject
    {
        public List<ItemDefinition> items = new List<ItemDefinition>();
        public List<RecipeDefinition> recipes = new List<RecipeDefinition>();
        public List<LootTable> lootTables = new List<LootTable>();

        Dictionary<string, ItemDefinition> _byId;

        static ItemDatabase s_loaded;

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics() => s_loaded = null;

        /// <summary>The database in a Resources folder (null when none was built yet).</summary>
        public static ItemDatabase Load()
        {
            if (s_loaded == null) s_loaded = Resources.Load<ItemDatabase>("ItemDatabase");
            return s_loaded;
        }

        public ItemDefinition Find(string id)
        {
            if (string.IsNullOrEmpty(id)) return null;
            if (_byId == null || _byId.Count != items.Count)
            {
                _byId = new Dictionary<string, ItemDefinition>();
                foreach (ItemDefinition i in items)
                    if (i != null && !string.IsNullOrEmpty(i.id)) _byId[i.id] = i;
            }
            return _byId.TryGetValue(id, out ItemDefinition item) ? item : null;
        }

        public RecipeDefinition FindRecipe(string id) => recipes.Find(r => r != null && r.id == id);

        public LootTable FindTable(string id) => lootTables.Find(t => t != null && t.id == id);

        void OnValidate() => _byId = null;
    }
}
