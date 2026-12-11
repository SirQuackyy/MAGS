using System;

namespace Studio.Tweaks
{
    /// <summary>
    /// Marks a serialized field (public, or private with <c>[SerializeField]</c>) of a
    /// MonoBehaviour or ScriptableObject as live-tweakable from GameDev Agent Studio's Tweak
    /// panel and the agents' <c>tweak_list</c> / <c>tweak_set</c> tools.
    /// <para>
    /// Supported field types: float, int, bool, enum, Color, Vector2/3/4 (and string).
    /// <c>min</c>/<c>max</c> clamp numbers and vector components (ignored when <c>max &lt;= min</c>),
    /// <c>step</c> snaps them, <c>group</c> groups the sliders in the panel.
    /// </para>
    /// Changes made while playing are captured when Play Mode ends; the studio then asks which
    /// ones to keep — nothing is written back to scenes, prefabs or assets silently.
    /// This attribute is runtime-safe (no UnityEditor reference) and costs nothing in builds.
    /// </summary>
    /// <example><code>
    /// [Tweakable(0f, 20f, 0.1f, "Jump")] public float jumpHeight = 3.2f;
    /// [SerializeField, Tweakable(Group = "Feel")] Color flashColor = Color.white;
    /// </code></example>
    [AttributeUsage(AttributeTargets.Field, AllowMultiple = false, Inherited = true)]
    public sealed class TweakableAttribute : Attribute
    {
        public TweakableAttribute()
        {
        }

        public TweakableAttribute(float min, float max)
        {
            Min = min;
            Max = max;
        }

        public TweakableAttribute(float min, float max, float step) : this(min, max)
        {
            Step = step;
        }

        public TweakableAttribute(float min, float max, float step, string group) : this(min, max, step)
        {
            Group = group;
        }

        /// <summary>Lower bound for numbers / vector components (used when <see cref="Max"/> &gt; <see cref="Min"/>).</summary>
        public float Min { get; set; }

        /// <summary>Upper bound for numbers / vector components.</summary>
        public float Max { get; set; }

        /// <summary>Snap increment (0 = continuous; ints always step by whole numbers).</summary>
        public float Step { get; set; }

        /// <summary>Slider group shown in the Tweak panel (default: none).</summary>
        public string Group { get; set; }

        /// <summary>Display label (default: the nicified field name).</summary>
        public string Label { get; set; }

        /// <summary>True when <see cref="Min"/>/<see cref="Max"/> describe a usable range.</summary>
        public bool HasRange => Max > Min;
    }
}
