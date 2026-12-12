using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.Abilities
{
    /// <summary>
    /// Mana, stamina, ammo … of one character, filled and regenerated from the
    /// <see cref="AbilityDatabase"/> resource specs. <see cref="AbilityRunner"/> spends from it.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class ResourcePool : MonoBehaviour
    {
        [SerializeField] AbilityDatabase database;

        readonly Dictionary<string, float> _current = new Dictionary<string, float>();

        /// <summary>(resource id, new value, max) whenever a value changes.</summary>
        public event Action<string, float, float> Changed;

        void Awake()
        {
            RefillAll();
        }

        public AbilityDatabase Database
        {
            get => database;
            set
            {
                database = value;
                RefillAll();
            }
        }

        public void RefillAll()
        {
            _current.Clear();
            if (database == null) return;
            foreach (ResourceSpec r in database.resources) _current[r.id] = r.max;
        }

        public float Max(string id)
        {
            ResourceSpec r = database != null ? database.Resource(id) : null;
            return r != null ? r.max : 0f;
        }

        public float Get(string id) => _current.TryGetValue(id, out float v) ? v : 0f;

        public bool Has(string id, float amount) => string.IsNullOrEmpty(id) || amount <= 0f || Get(id) >= amount;

        /// <summary>Spend <paramref name="amount"/> when available; false (nothing spent) otherwise.</summary>
        public bool TrySpend(string id, float amount)
        {
            if (string.IsNullOrEmpty(id) || amount <= 0f) return true;
            float have = Get(id);
            if (have < amount) return false;
            Set(id, have - amount);
            return true;
        }

        public void Add(string id, float amount)
        {
            Set(id, Get(id) + amount);
        }

        public void Set(string id, float value)
        {
            float max = Max(id);
            float v = max > 0f ? Mathf.Clamp(value, 0f, max) : Mathf.Max(0f, value);
            if (_current.TryGetValue(id, out float old) && Mathf.Approximately(old, v)) return;
            _current[id] = v;
            Changed?.Invoke(id, v, max);
        }

        void Update()
        {
            if (database == null) return;
            float dt = Time.deltaTime;
            for (int i = 0; i < database.resources.Count; i++)
            {
                ResourceSpec r = database.resources[i];
                if (r.regen <= 0f) continue;
                float v = Get(r.id);
                if (v < r.max) Set(r.id, v + r.regen * dt);
            }
        }
    }
}
