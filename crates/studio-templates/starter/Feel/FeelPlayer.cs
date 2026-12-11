using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.Feel
{
    /// <summary>
    /// Plays the feel of a <see cref="FeelPreset"/> on this object: camera shake (every active
    /// <see cref="CameraShake"/> unless one is assigned), hit-stop, squash &amp; stretch, flash and a
    /// particle burst. Wire UnityEvents to <see cref="PlayHit"/>, <see cref="PlayJump"/>,
    /// <see cref="PlayLand"/>, <see cref="PlayPickup"/>, <see cref="PlayDeath"/> (the studio's
    /// <c>feel_apply</c> does this for you) or call <see cref="Play(FeelEvent, float)"/> from code.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class FeelPlayer : MonoBehaviour
    {
        [SerializeField] FeelPreset preset;

        [Tweakable(0f, 3f, 0.05f, "Feel", Label = "Intensity (this object)")]
        public float intensity = 1f;

        [Tooltip("Optional: shake only this camera (default: every active CameraShake).")]
        [SerializeField] CameraShake cameraShake;

        [SerializeField] SquashStretch squash;
        [SerializeField] ImpactFlash flash;
        [SerializeField] ParticleBurst burst;

        [Tooltip("Optional: scales the landing feel by the impact speed.")]
        [SerializeField] FeelMotionEvents motion;

        bool _warned;

        public FeelPreset Preset
        {
            get => preset;
            set => preset = value;
        }

        public void PlayHit() => Play(FeelEvent.Hit, 1f);

        public void PlayJump() => Play(FeelEvent.Jump, 1f);

        public void PlayLand()
        {
            float k = 1f;
            if (motion != null && motion.referenceLandingSpeed > 0f)
                k = Mathf.Clamp(motion.LastLandingSpeed / motion.referenceLandingSpeed, 0.3f, 2f);
            Play(FeelEvent.Land, k);
        }

        public void PlayPickup() => Play(FeelEvent.Pickup, 1f);

        public void PlayDeath() => Play(FeelEvent.Death, 1f);

        public void Play(FeelEvent e) => Play(e, 1f);

        public void Play(FeelEvent e, float scale)
        {
            if (preset == null)
            {
                if (!_warned) Debug.LogWarning($"[Feel] {name}: FeelPlayer has no FeelPreset assigned", this);
                _warned = true;
                return;
            }
            FeelSettings s = preset.Get(e);
            float k = Mathf.Max(0f, intensity * preset.intensity * s.Intensity * scale);
            if (k <= 0f) return;

            if (s.Shake > 0f)
            {
                if (cameraShake != null) cameraShake.AddTrauma(s.Shake * k);
                else CameraShake.Shake(s.Shake * k);
            }
            if (s.HitStop > 0f) HitStop.Freeze(s.HitStop * Mathf.Min(k, 1.5f));
            if (squash != null && Mathf.Abs(s.Squash) > 0.0001f) squash.Play(s.Squash * k);
            if (flash != null && s.Flash > 0f) flash.Flash(s.Flash * Mathf.Min(k, 2f));
            if (burst != null && s.Burst > 0) burst.Emit(transform.position, s.BurstPreset, Mathf.RoundToInt(s.Burst * k));
        }
    }
}
