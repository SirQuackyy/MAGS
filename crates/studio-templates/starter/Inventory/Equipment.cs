using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.Items
{
    [Serializable]
    public struct EquipSlot
    {
        public string slot;
        public ItemDefinition item;
    }

    /// <summary>
    /// Equipped items by slot (<c>head</c>, <c>main_hand</c>, …; from each item's equipSlot).
    /// <see cref="Equip"/> moves an item out of an inventory slot (swapping the previous one
    /// back), <see cref="TotalStat"/> sums the equipped stats. Saved as <c>@slot=itemId</c>
    /// entries next to the inventory in SaveData.inventory.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class Equipment : MonoBehaviour
    {
        [SerializeField] List<EquipSlot> equipped = new List<EquipSlot>();

        public event Action Changed;

        public IReadOnlyList<EquipSlot> Equipped => equipped;

        public ItemDefinition Get(string slot)
        {
            foreach (EquipSlot e in equipped)
                if (e.slot == slot) return e.item;
            return null;
        }

        /// <summary>Equip the item in <paramref name="inventorySlot"/>; the previously equipped item goes back to the inventory.</summary>
        public bool Equip(Inventory inventory, int inventorySlot)
        {
            if (inventory == null || inventorySlot < 0 || inventorySlot >= inventory.SlotCount) return false;
            InventorySlot s = inventory.Slots[inventorySlot];
            if (s.IsEmpty || !s.item.IsEquipment) return false;
            ItemDefinition item = s.item;
            ItemDefinition previous = Get(item.equipSlot);
            inventory.TakeFromSlot(inventorySlot, 1);
            if (previous != null && !inventory.TryAdd(previous, 1, out _))
            {
                inventory.TryAdd(item, 1, out _); // no room for the old one: undo
                return false;
            }
            Set(item.equipSlot, item);
            return true;
        }

        public bool Unequip(string slot, Inventory inventory)
        {
            ItemDefinition item = Get(slot);
            if (item == null) return false;
            if (inventory != null && !inventory.TryAdd(item, 1, out _)) return false;
            Set(slot, null);
            return true;
        }

        public float TotalStat(string stat)
        {
            float v = 0f;
            foreach (EquipSlot e in equipped)
                if (e.item != null) v += e.item.Stat(stat);
            return v;
        }

        void Set(string slot, ItemDefinition item)
        {
            int i = equipped.FindIndex(e => e.slot == slot);
            if (i >= 0) equipped[i] = new EquipSlot { slot = slot, item = item };
            else equipped.Add(new EquipSlot { slot = slot, item = item });
            Changed?.Invoke();
        }

        public void WriteTo(SaveData data)
        {
            if (data == null) return;
            data.inventory.RemoveAll(x => x != null && x.id != null && x.id.StartsWith("@", StringComparison.Ordinal));
            foreach (EquipSlot e in equipped)
                if (e.item != null) data.inventory.Add(new SaveItemStack { id = "@" + e.slot + "=" + e.item.id, count = 1 });
        }

        public void ReadFrom(SaveData data, ItemDatabase database = null)
        {
            if (data == null) return;
            database = database != null ? database : ItemDatabase.Load();
            equipped.Clear();
            foreach (SaveItemStack s in data.inventory)
            {
                if (s == null || string.IsNullOrEmpty(s.id) || !s.id.StartsWith("@", StringComparison.Ordinal)) continue;
                int eq = s.id.IndexOf('=');
                if (eq < 2) continue;
                ItemDefinition item = database != null ? database.Find(s.id.Substring(eq + 1)) : null;
                if (item != null) equipped.Add(new EquipSlot { slot = s.id.Substring(1, eq - 1), item = item });
            }
            Changed?.Invoke();
        }
    }
}
