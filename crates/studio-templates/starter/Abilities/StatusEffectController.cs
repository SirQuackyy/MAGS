using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.Abilities
{
    /// <summary>
    /// Active status effects on a character: stacking (up to maxStacks; re-applying refreshes the
    /// duration), damage-over-time ticks through the <see cref="DamageReceiver"/>, and stat
    /// modifiers read by <see cref="StatBlock"/>.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class StatusEffectController : MonoBehaviour
    {
        sealed class Active
        {
            public StatusEffectDefinition def;
            public int stacks;
            public float remaining;
            public float nextTick;
            public GameObject source;
        }

        readonly List<Active> _active = new List<Active>();
        DamageReceiver _receiver;

        /// <summary>(status id, stacks) when a status is applied, refreshed or stacks.</summary>
        public event Action<string, int> Applied;
        /// <summary>status id when a status ends.</summary>
        public event Action<string> Expired;

        void Awake()
        {
            _receiver = GetComponent<DamageReceiver>();
        }

        public int Stacks(string id)
        {
            for (int i = 0; i < _active.Count; i++)
            {
                if (_active[i].def.id == id) return _active[i].stacks;
            }
            return 0;
        }

        public bool Has(string id) => Stacks(id) > 0;

        public void Apply(StatusEffectDefinition def, int stacks, GameObject source)
        {
            if (def == null || stacks <= 0) return;
            Active a = null;
            for (int i = 0; i < _active.Count; i++)
            {
                if (_active[i].def == def)
                {
                    a = _active[i];
                    break;
                }
            }
            if (a == null)
            {
                a = new Active { def = def, nextTick = def.tick };
                _active.Add(a);
            }
            a.stacks = Mathf.Min(Mathf.Max(1, def.maxStacks), a.stacks + stacks);
            a.remaining = def.duration;
            a.source = source;
            Applied?.Invoke(def.id, a.stacks);
        }

        public void Remove(string id)
        {
            for (int i = _active.Count - 1; i >= 0; i--)
            {
                if (_active[i].def.id != id) continue;
                _active.RemoveAt(i);
                Expired?.Invoke(id);
            }
        }

        public void Clear()
        {
            for (int i = _active.Count - 1; i >= 0; i--)
            {
                string id = _active[i].def.id;
                _active.RemoveAt(i);
                Expired?.Invoke(id);
            }
        }

        /// <summary>Stat value after every active modifier for <paramref name="stat"/> (adds, then multipliers).</summary>
        public float Modify(string stat, float value)
        {
            float add = 0f;
            float mul = 1f;
            for (int i = 0; i < _active.Count; i++)
            {
                List<StatModifier> mods = _active[i].def.modifiers;
                for (int m = 0; m < mods.Count; m++)
                {
                    if (mods[m].stat != stat) continue;
                    if (mods[m].mode == ModifierMode.Add) add += mods[m].value * _active[i].stacks;
                    else mul *= Mathf.Pow(mods[m].value, _active[i].stacks);
                }
            }
            return (value + add) * mul;
        }

        void Update()
        {
            float dt = Time.deltaTime;
            for (int i = _active.Count - 1; i >= 0; i--)
            {
                Active a = _active[i];
                StatusEffectDefinition d = a.def;
                if (d.tickDamage > 0f && d.tick > 0f)
                {
                    a.nextTick -= dt;
                    while (a.nextTick <= 0f && a.remaining > 0f)
                    {
                        a.nextTick += d.tick;
                        if (_receiver != null)
                        {
                            _receiver.Receive(new DamageInfo(d.tickDamage * a.stacks, d.damageType, a.source, transform.position));
                        }
                    }
                }
                a.remaining -= dt;
                if (a.remaining <= 0f)
                {
                    _active.RemoveAt(i);
                    Expired?.Invoke(d.id);
                }
            }
        }
    }
}
