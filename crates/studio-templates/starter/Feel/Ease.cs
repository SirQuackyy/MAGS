using UnityEngine;

namespace Game.Starter.Feel
{
    /// <summary>Easing curves (Robert Penner's equations). All map t ∈ [0, 1] to 0 at t = 0 and 1 at t = 1.</summary>
    public enum EaseType
    {
        Linear,
        InQuad,
        OutQuad,
        InOutQuad,
        InCubic,
        OutCubic,
        InOutCubic,
        InSine,
        OutSine,
        InOutSine,
        InExpo,
        OutExpo,
        InBack,
        OutBack,
        InOutBack,
        OutElastic,
        InBounce,
        OutBounce,
    }

    public static class Ease
    {
        const float C1 = 1.70158f;
        const float C2 = C1 * 1.525f;
        const float C3 = C1 + 1f;
        const float C4 = 2f * Mathf.PI / 3f;

        /// <summary>Eased value for t (clamped to [0, 1]). Back/Elastic overshoot outside [0, 1] in between.</summary>
        public static float Evaluate(EaseType type, float t)
        {
            t = Mathf.Clamp01(t);
            switch (type)
            {
                case EaseType.InQuad: return t * t;
                case EaseType.OutQuad: return 1f - (1f - t) * (1f - t);
                case EaseType.InOutQuad: return t < 0.5f ? 2f * t * t : 1f - Mathf.Pow(-2f * t + 2f, 2f) / 2f;
                case EaseType.InCubic: return t * t * t;
                case EaseType.OutCubic: return 1f - Mathf.Pow(1f - t, 3f);
                case EaseType.InOutCubic: return t < 0.5f ? 4f * t * t * t : 1f - Mathf.Pow(-2f * t + 2f, 3f) / 2f;
                case EaseType.InSine: return 1f - Mathf.Cos(t * Mathf.PI / 2f);
                case EaseType.OutSine: return Mathf.Sin(t * Mathf.PI / 2f);
                case EaseType.InOutSine: return -(Mathf.Cos(Mathf.PI * t) - 1f) / 2f;
                case EaseType.InExpo: return t <= 0f ? 0f : Mathf.Pow(2f, 10f * t - 10f);
                case EaseType.OutExpo: return t >= 1f ? 1f : 1f - Mathf.Pow(2f, -10f * t);
                case EaseType.InBack: return C3 * t * t * t - C1 * t * t;
                case EaseType.OutBack: return 1f + C3 * Mathf.Pow(t - 1f, 3f) + C1 * Mathf.Pow(t - 1f, 2f);
                case EaseType.InOutBack:
                    return t < 0.5f
                        ? Mathf.Pow(2f * t, 2f) * ((C2 + 1f) * 2f * t - C2) / 2f
                        : (Mathf.Pow(2f * t - 2f, 2f) * ((C2 + 1f) * (t * 2f - 2f) + C2) + 2f) / 2f;
                case EaseType.OutElastic:
                    if (t <= 0f) return 0f;
                    if (t >= 1f) return 1f;
                    return Mathf.Pow(2f, -10f * t) * Mathf.Sin((t * 10f - 0.75f) * C4) + 1f;
                case EaseType.InBounce: return 1f - OutBounce(1f - t);
                case EaseType.OutBounce: return OutBounce(t);
                default: return t;
            }
        }

        static float OutBounce(float t)
        {
            const float n1 = 7.5625f;
            const float d1 = 2.75f;
            if (t < 1f / d1) return n1 * t * t;
            if (t < 2f / d1)
            {
                t -= 1.5f / d1;
                return n1 * t * t + 0.75f;
            }
            if (t < 2.5f / d1)
            {
                t -= 2.25f / d1;
                return n1 * t * t + 0.9375f;
            }
            t -= 2.625f / d1;
            return n1 * t * t + 0.984375f;
        }
    }
}
