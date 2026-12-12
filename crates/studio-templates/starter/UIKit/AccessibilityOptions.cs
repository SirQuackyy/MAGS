using System;
using System.Reflection;
using UnityEngine;

namespace Game.Starter.UI
{
    public enum ColorblindMode
    {
        None,
        Protanopia,
        Deuteranopia,
        Tritanopia,
    }

    /// <summary>
    /// Player accessibility choices shared by every kit (set by the settings menu, read by
    /// anything): UI/text scale, screen-shake strength, reduce flashing, colour-blind mode and
    /// hold-to-toggle. <see cref="Changed"/> fires after <see cref="Set"/>.
    /// Hooks: the starter screens rescale through <see cref="ScreenHost"/>; the feel kit's
    /// <c>FeelAccessibility</c> (camera shake / impact flashes) is updated when that kit is installed;
    /// subscribe a colour-blind filter (post-process or palette swap) to <see cref="Changed"/>.
    /// </summary>
    public static class AccessibilityOptions
    {
        public static float TextScale { get; private set; } = 1f;
        public static float ScreenShakeScale { get; private set; } = 1f;
        public static bool ReduceFlashing { get; private set; }
        public static ColorblindMode Colorblind { get; private set; } = ColorblindMode.None;
        public static bool HoldToToggle { get; private set; }

        public static event Action Changed;

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            TextScale = 1f;
            ScreenShakeScale = 1f;
            ReduceFlashing = false;
            Colorblind = ColorblindMode.None;
            HoldToToggle = false;
            Changed = null;
        }

        public static void Set(float textScale, float screenShakeScale, bool reduceFlashing, ColorblindMode colorblind, bool holdToToggle)
        {
            TextScale = Mathf.Clamp(textScale, 0.75f, 2f);
            ScreenShakeScale = Mathf.Clamp01(screenShakeScale);
            ReduceFlashing = reduceFlashing;
            Colorblind = colorblind;
            HoldToToggle = holdToToggle;
            PushToFeelKit();
            Changed?.Invoke();
        }

        /// <summary>
        /// The feel kit is optional (no assembly reference): set its static FeelAccessibility by
        /// name when it is compiled into the game.
        /// </summary>
        static void PushToFeelKit()
        {
            Type t = Type.GetType("Game.Starter.Feel.FeelAccessibility, Game.Starter.Feel");
            if (t == null) return;
            const BindingFlags flags = BindingFlags.Public | BindingFlags.Static;
            FieldInfo shake = t.GetField("ScreenShakeScale", flags);
            if (shake != null && shake.FieldType == typeof(float)) shake.SetValue(null, ScreenShakeScale);
            FieldInfo flash = t.GetField("ReduceFlashing", flags);
            if (flash != null && flash.FieldType == typeof(bool)) flash.SetValue(null, ReduceFlashing);
        }
    }
}
