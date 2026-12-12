using System.Collections.Generic;
using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.Feel
{
    /// <summary>
    /// Flashes renderers towards a colour and fades back (damage flash). Mesh/skinned renderers use
    /// a MaterialPropertyBlock on the colour property (<c>_BaseColor</c> for URP Lit, else
    /// <c>_Color</c>, or the one you set), so materials are never instanced or modified; sprites
    /// tint <see cref="SpriteRenderer.color"/>. Renderers that had no property block get it removed
    /// again afterwards (SRP Batcher stays happy).
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class ImpactFlash : MonoBehaviour
    {
        [Tweakable(Group = "Flash", Label = "Flash colour")]
        public Color flashColor = Color.white;

        [Tweakable(0.01f, 1f, 0.01f, "Flash", Label = "Duration (s)")]
        public float duration = 0.12f;

        [Tweakable(Group = "Flash", Label = "Unscaled time")]
        public bool useUnscaledTime = true;

        [Tooltip("Colour property to flash (empty: _BaseColor, then _Color).")]
        [SerializeField] string colorProperty = "";

        [Tooltip("Renderers to flash (empty: every renderer below this object except particles).")]
        [SerializeField] Renderer[] renderers = new Renderer[0];

        sealed class Slot
        {
            public Renderer Renderer;
            public SpriteRenderer Sprite;
            public int Property;
            public Color Original;
            public bool HadBlock;
        }

        readonly List<Slot> _slots = new List<Slot>();
        MaterialPropertyBlock _block;
        float _t = -1f;
        float _length;

        public void Flash() => Flash(duration);

        public void Flash(float seconds)
        {
            if (seconds <= 0f) return;
            if (_t < 0f) Capture(); // keep the originals of a flash that is still running
            _length = FeelAccessibility.ReduceFlashing ? Mathf.Max(seconds, 0.4f) : seconds;
            _t = 0f;
            Apply(FeelAccessibility.ReduceFlashing ? 0.35f : 1f); // reduce flashing: a soft, slower tint
        }

        void Capture()
        {
            _slots.Clear();
            if (_block == null) _block = new MaterialPropertyBlock();
            Renderer[] list = renderers != null && renderers.Length > 0 ? renderers : GetComponentsInChildren<Renderer>(true);
            foreach (Renderer r in list)
            {
                if (r == null || r is ParticleSystemRenderer) continue;
                if (r is SpriteRenderer sr)
                {
                    _slots.Add(new Slot { Renderer = r, Sprite = sr, Original = sr.color });
                    continue;
                }
                Material m = r.sharedMaterial;
                if (m == null) continue;
                string prop = !string.IsNullOrEmpty(colorProperty) ? colorProperty : m.HasProperty("_BaseColor") ? "_BaseColor" : m.HasProperty("_Color") ? "_Color" : null;
                if (prop == null || !m.HasProperty(prop)) continue;
                _slots.Add(new Slot { Renderer = r, Property = Shader.PropertyToID(prop), Original = m.GetColor(prop), HadBlock = r.HasPropertyBlock() });
            }
        }

        /// <summary>k = 1: full flash colour, k = 0: original colours.</summary>
        void Apply(float k)
        {
            foreach (Slot s in _slots)
            {
                if (s.Renderer == null) continue;
                Color c = Color.Lerp(s.Original, flashColor, k);
                if (s.Sprite != null)
                {
                    s.Sprite.color = c;
                    continue;
                }
                s.Renderer.GetPropertyBlock(_block);
                _block.SetColor(s.Property, c);
                s.Renderer.SetPropertyBlock(_block);
            }
        }

        void Restore()
        {
            foreach (Slot s in _slots)
            {
                if (s.Renderer == null) continue;
                if (s.Sprite != null) s.Sprite.color = s.Original;
                else if (!s.HadBlock) s.Renderer.SetPropertyBlock(null);
                else
                {
                    s.Renderer.GetPropertyBlock(_block);
                    _block.SetColor(s.Property, s.Original);
                    s.Renderer.SetPropertyBlock(_block);
                }
            }
            _slots.Clear();
        }

        void Update()
        {
            if (_t < 0f) return;
            _t += useUnscaledTime ? Time.unscaledDeltaTime : Time.deltaTime;
            if (_t >= _length)
            {
                Restore();
                _t = -1f;
                return;
            }
            Apply((1f - _t / _length) * (FeelAccessibility.ReduceFlashing ? 0.35f : 1f));
        }

        void OnDisable()
        {
            if (_t >= 0f) Restore();
            _t = -1f;
        }
    }
}
