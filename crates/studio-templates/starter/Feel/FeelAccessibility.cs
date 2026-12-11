using UnityEngine;

namespace Game.Starter.Feel
{
    /// <summary>
    /// Player accessibility overrides for the feel kit: <see cref="ScreenShakeScale"/> scales
    /// every <see cref="CameraShake"/> (0 = off) and <see cref="ReduceFlashing"/> turns
    /// <see cref="ImpactFlash"/> into a soft, slower tint. The settings-menu kit sets these
    /// (through the UI kit's AccessibilityOptions); set them yourself if you use another menu.
    /// </summary>
    public static class FeelAccessibility
    {
        public static float ScreenShakeScale = 1f;
        public static bool ReduceFlashing;

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            ScreenShakeScale = 1f;
            ReduceFlashing = false;
        }
    }
}
