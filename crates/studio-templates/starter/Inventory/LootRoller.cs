using System;
using System.Collections.Generic;

namespace Game.Starter.Items
{
    /// <summary>
    /// Seeded loot rolls with exactly the rules (and random number generator: xoshiro256**
    /// seeded by splitmix64) of the studio's loot simulator, so the Items tab's drop rates are
    /// what players get, and the same seed gives the same drops:
    /// <list type="number">
    /// <item>every guaranteed stack drops once per roll of the table;</item>
    /// <item>the number of rolls is uniform in rollsMin..rollsMax;</item>
    /// <item>each roll picks one entry by weight (emptyWeight = nothing); with pity, after
    /// pityAfter - 1 rolls of this table without pityRarity the roll picks among that rarity
    /// only, and a hit resets the counter;</item>
    /// <item>an item entry drops min..max (uniform); a table entry rolls that table (depth ≤ 8).</item>
    /// </list>
    /// Keep one roller per player (pity counters live in it; save <see cref="PityState"/>).
    /// </summary>
    public sealed class LootRoller
    {
        public const int MaxDepth = 8;

        ulong _s0, _s1, _s2, _s3;
        readonly Dictionary<string, int> _pity = new Dictionary<string, int>();

        /// <summary>Rolls where pity forced the rarity.</summary>
        public int PityHits { get; private set; }

        /// <summary>Rolls since the last hit of each table's pity rarity (by table id).</summary>
        public IDictionary<string, int> PityState => _pity;

        public LootRoller(ulong seed)
        {
            ulong x = seed;
            _s0 = SplitMix(ref x);
            _s1 = SplitMix(ref x);
            _s2 = SplitMix(ref x);
            _s3 = SplitMix(ref x);
        }

        public LootRoller() : this((ulong)DateTime.UtcNow.Ticks)
        {
        }

        static ulong SplitMix(ref ulong x)
        {
            unchecked
            {
                x += 0x9E3779B97F4A7C15UL;
                ulong z = x;
                z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9UL;
                z = (z ^ (z >> 27)) * 0x94D049BB133111EBUL;
                return z ^ (z >> 31);
            }
        }

        static ulong Rotl(ulong v, int k) => (v << k) | (v >> (64 - k));

        public ulong NextUInt64()
        {
            unchecked
            {
                ulong r = Rotl(_s1 * 5UL, 7) * 9UL;
                ulong t = _s1 << 17;
                _s2 ^= _s0;
                _s3 ^= _s1;
                _s1 ^= _s2;
                _s0 ^= _s3;
                _s2 ^= t;
                _s3 = Rotl(_s3, 45);
                return r;
            }
        }

        /// <summary>Uniform in [0, 1).</summary>
        public double NextDouble() => (NextUInt64() >> 11) * (1.0 / (1UL << 53));

        /// <summary>Roll a table once; stacks merged per item in drop order.</summary>
        public List<ItemAmount> Roll(LootTable table)
        {
            var counts = new Dictionary<ItemDefinition, int>();
            var order = new List<ItemDefinition>();
            RollInto(table, counts, order, 0);
            var result = new List<ItemAmount>(order.Count);
            foreach (ItemDefinition i in order) result.Add(new ItemAmount(i, counts[i]));
            return result;
        }

        /// <summary>Roll and add straight into an inventory; returns what did not fit.</summary>
        public List<ItemAmount> RollInto(LootTable table, Inventory inventory)
        {
            var left = new List<ItemAmount>();
            foreach (ItemAmount drop in Roll(table))
            {
                inventory.TryAdd(drop.item, drop.count, out int rest);
                if (rest > 0) left.Add(new ItemAmount(drop.item, rest));
            }
            return left;
        }

        void RollInto(LootTable t, Dictionary<ItemDefinition, int> counts, List<ItemDefinition> order, int depth)
        {
            if (t == null || depth > MaxDepth) return;
            foreach (ItemAmount g in t.guaranteed) Add(g.item, Math.Max(1, g.count), counts, order);
            int lo = Math.Max(0, t.rollsMin);
            int hi = Math.Max(lo, t.rollsMax);
            int n = lo + (int)Math.Min(Math.Floor(NextDouble() * (hi - lo + 1)), hi - lo);
            bool hasPity = !string.IsNullOrEmpty(t.pityRarity);
            string key = string.IsNullOrEmpty(t.id) ? t.name : t.id;
            bool anyOfRarity = false;
            if (hasPity)
                foreach (LootEntry e in t.entries)
                    if (e.Rarity == t.pityRarity) anyOfRarity = true;
            for (int r = 0; r < n; r++)
            {
                _pity.TryGetValue(key, out int since);
                bool forced = hasPity && t.pityAfter > 0 && since + 1 >= t.pityAfter && anyOfRarity;
                double total = forced ? 0.0 : Math.Max(0f, t.emptyWeight);
                for (int i = 0; i < t.entries.Count; i++)
                {
                    LootEntry e = t.entries[i];
                    if (e.weight > 0f && (!forced || e.Rarity == t.pityRarity)) total += e.weight;
                }
                int pick = -1;
                if (total > 0.0)
                {
                    double x = NextDouble() * total;
                    for (int i = 0; i < t.entries.Count; i++)
                    {
                        LootEntry e = t.entries[i];
                        if (!(e.weight > 0f && (!forced || e.Rarity == t.pityRarity))) continue;
                        x -= e.weight;
                        if (x < 0.0)
                        {
                            pick = i;
                            break;
                        }
                    }
                }
                if (forced) PityHits++;
                if (hasPity) _pity[key] = pick >= 0 && t.entries[pick].Rarity == t.pityRarity ? 0 : since + 1;
                if (pick < 0) continue;
                LootEntry hit = t.entries[pick];
                if (hit.item != null)
                {
                    int mn = Math.Max(1, hit.min);
                    int mx = Math.Max(mn, hit.max);
                    int count = mn + (int)Math.Min(Math.Floor(NextDouble() * (mx - mn + 1)), mx - mn);
                    Add(hit.item, count, counts, order);
                }
                else if (hit.table != null)
                {
                    RollInto(hit.table, counts, order, depth + 1);
                }
            }
        }

        static void Add(ItemDefinition item, int count, Dictionary<ItemDefinition, int> counts, List<ItemDefinition> order)
        {
            if (item == null || count <= 0) return;
            if (counts.TryGetValue(item, out int c)) counts[item] = c + count;
            else
            {
                counts[item] = count;
                order.Add(item);
            }
        }
    }
}
