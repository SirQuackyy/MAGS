using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.Items
{
    [Serializable]
    public struct InventorySlot
    {
        public ItemDefinition item;
        public int count;

        public bool IsEmpty => item == null || count <= 0;
    }

    /// <summary>
    /// Slot inventory: stacking up to each item's maxStack, an optional weight limit, moves,
    /// swaps and splits, and <see cref="Changed"/> after every change. Saves into the core
    /// <see cref="SaveData"/>.inventory (item ids + counts, in slot order).
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class Inventory : MonoBehaviour
    {
        [Min(1)] [SerializeField] int slotCount = 24;
        [Tooltip("0 = no weight limit.")]
        [Min(0f)] [SerializeField] float maxWeight;
        [SerializeField] List<InventorySlot> slots = new List<InventorySlot>();

        /// <summary>Any change (add, remove, move, load).</summary>
        public event Action Changed;

        public int SlotCount => slotCount;
        public float MaxWeight => maxWeight;
        public IReadOnlyList<InventorySlot> Slots
        {
            get
            {
                EnsureSlots();
                return slots;
            }
        }

        void Awake() => EnsureSlots();

        void OnValidate() => EnsureSlots();

        void EnsureSlots()
        {
            if (slots == null) slots = new List<InventorySlot>();
            while (slots.Count < slotCount) slots.Add(default);
            if (slots.Count > slotCount) slots.RemoveRange(slotCount, slots.Count - slotCount);
        }

        public float Weight
        {
            get
            {
                float w = 0f;
                foreach (InventorySlot s in slots)
                    if (!s.IsEmpty) w += s.item.weight * s.count;
                return w;
            }
        }

        public int Count(ItemDefinition item)
        {
            int n = 0;
            foreach (InventorySlot s in slots)
                if (s.item == item) n += Mathf.Max(0, s.count);
            return n;
        }

        public bool Has(ItemDefinition item, int count = 1) => Count(item) >= count;

        /// <summary>
        /// Add up to <paramref name="count"/>: fills existing stacks, then empty slots, within the
        /// weight limit. <paramref name="left"/> is what did not fit.
        /// </summary>
        public bool TryAdd(ItemDefinition item, int count, out int left)
        {
            EnsureSlots();
            left = Mathf.Max(0, count);
            if (item == null || left == 0) return left == 0;
            int max = Mathf.Max(1, item.maxStack);
            if (maxWeight > 0f && item.weight > 0f)
            {
                int byWeight = Mathf.FloorToInt((maxWeight - Weight) / item.weight + 1e-4f);
                left = Mathf.Min(left, Mathf.Max(0, byWeight));
            }
            int wanted = Mathf.Max(0, count);
            int toPlace = left;
            for (int i = 0; i < slots.Count && toPlace > 0; i++)
            {
                InventorySlot s = slots[i];
                if (s.item != item || s.count >= max) continue;
                int add = Mathf.Min(max - s.count, toPlace);
                s.count += add;
                slots[i] = s;
                toPlace -= add;
            }
            for (int i = 0; i < slots.Count && toPlace > 0; i++)
            {
                if (!slots[i].IsEmpty) continue;
                int add = Mathf.Min(max, toPlace);
                slots[i] = new InventorySlot { item = item, count = add };
                toPlace -= add;
            }
            int placed = left - toPlace;
            left = wanted - placed;
            if (placed > 0) Changed?.Invoke();
            return left == 0;
        }

        /// <summary>Remove exactly <paramref name="count"/> (all or nothing), from the last stacks first.</summary>
        public bool Remove(ItemDefinition item, int count = 1)
        {
            if (item == null || count <= 0) return count <= 0;
            if (Count(item) < count) return false;
            for (int i = slots.Count - 1; i >= 0 && count > 0; i--)
            {
                InventorySlot s = slots[i];
                if (s.item != item) continue;
                int take = Mathf.Min(s.count, count);
                s.count -= take;
                count -= take;
                slots[i] = s.count > 0 ? s : default;
            }
            Changed?.Invoke();
            return true;
        }

        /// <summary>Remove from one slot (e.g. dropping or using it).</summary>
        public ItemAmount TakeFromSlot(int index, int count)
        {
            if (index < 0 || index >= slots.Count || slots[index].IsEmpty) return default;
            InventorySlot s = slots[index];
            int take = Mathf.Clamp(count, 0, s.count);
            var taken = new ItemAmount(s.item, take);
            s.count -= take;
            slots[index] = s.count > 0 ? s : default;
            if (take > 0) Changed?.Invoke();
            return taken;
        }

        /// <summary>Drag & drop: merge into a stack of the same item, else swap.</summary>
        public void MoveOrSwap(int from, int to)
        {
            if (from == to || from < 0 || to < 0 || from >= slots.Count || to >= slots.Count) return;
            InventorySlot a = slots[from], b = slots[to];
            if (!a.IsEmpty && !b.IsEmpty && a.item == b.item && a.item.maxStack > 1)
            {
                int room = a.item.maxStack - b.count;
                int move = Mathf.Clamp(a.count, 0, Mathf.Max(0, room));
                b.count += move;
                a.count -= move;
                slots[to] = b;
                slots[from] = a.count > 0 ? a : default;
            }
            else
            {
                slots[from] = b;
                slots[to] = a;
            }
            Changed?.Invoke();
        }

        /// <summary>Move half (or <paramref name="count"/>) of a stack into the first empty slot.</summary>
        public bool Split(int index, int count = -1)
        {
            if (index < 0 || index >= slots.Count) return false;
            InventorySlot s = slots[index];
            if (s.IsEmpty || s.count < 2) return false;
            int n = count > 0 ? Mathf.Min(count, s.count - 1) : s.count / 2;
            int empty = slots.FindIndex(x => x.IsEmpty);
            if (empty < 0) return false;
            s.count -= n;
            slots[index] = s;
            slots[empty] = new InventorySlot { item = s.item, count = n };
            Changed?.Invoke();
            return true;
        }

        public void Clear()
        {
            for (int i = 0; i < slots.Count; i++) slots[i] = default;
            Changed?.Invoke();
        }

        /// <summary>Copy of the slots (for an all-or-nothing operation, see <see cref="Restore"/>).</summary>
        public List<InventorySlot> Snapshot() => new List<InventorySlot>(slots);

        public void Restore(List<InventorySlot> snapshot)
        {
            slots = new List<InventorySlot>(snapshot);
            EnsureSlots();
            Changed?.Invoke();
        }

        // ------------------------------------------------------------------ save

        /// <summary>Write the slots into <c>data.inventory</c> (entries starting with '@' belong to <see cref="Equipment"/>).</summary>
        public void WriteTo(SaveData data)
        {
            if (data == null) return;
            data.inventory.RemoveAll(x => x == null || x.id == null || !x.id.StartsWith("@", StringComparison.Ordinal));
            foreach (InventorySlot s in slots)
                if (!s.IsEmpty) data.inventory.Add(new SaveItemStack { id = s.item.id, count = s.count });
        }

        /// <summary>Rebuild from <c>data.inventory</c>; unknown ids are logged and skipped.</summary>
        public void ReadFrom(SaveData data, ItemDatabase database = null)
        {
            if (data == null) return;
            database = database != null ? database : ItemDatabase.Load();
            for (int i = 0; i < slots.Count; i++) slots[i] = default;
            if (database == null)
            {
                Debug.LogWarning("[Inventory] no ItemDatabase (build your items in the studio's Items tab first)");
                Changed?.Invoke();
                return;
            }
            foreach (SaveItemStack s in data.inventory)
            {
                if (s == null || string.IsNullOrEmpty(s.id) || s.id.StartsWith("@", StringComparison.Ordinal)) continue;
                ItemDefinition item = database.Find(s.id);
                if (item == null)
                {
                    Debug.LogWarning($"[Inventory] save has unknown item `{s.id}` — skipped");
                    continue;
                }
                float savedMax = maxWeight;
                maxWeight = 0f; // never drop saved items because of a lowered weight limit
                TryAdd(item, s.count, out _);
                maxWeight = savedMax;
            }
            Changed?.Invoke();
        }
    }
}
