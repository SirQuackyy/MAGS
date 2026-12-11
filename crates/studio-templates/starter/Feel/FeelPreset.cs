using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.Feel
{
    /// <summary>Gameplay moments the feel kit reacts to.</summary>
    public enum FeelEvent
    {
        Hit,
        Jump,
        Land,
        Pickup,
        Death,
    }

    /// <summary>What one <see cref="FeelEvent"/> does (scaled by the intensities).</summary>
    public struct FeelSettings
    {
        public float Intensity;
        public float Shake;
        public float HitStop;
        public float Squash;
        public float Flash;
        public int Burst;
        public BurstPreset BurstPreset;
    }

    /// <summary>
    /// The feel of one object (or a whole game) in one asset: per event camera-shake trauma,
    /// hit-stop seconds, squash amount (negative = squash, positive = stretch), flash seconds and
    /// particle count, plus a master intensity and one intensity per event. Every value is
    /// [Tweakable], so the studio's Tweak panel tunes it live while you play.
    /// </summary>
    [CreateAssetMenu(menuName = "Game/Feel Preset", fileName = "FeelPreset")]
    public sealed class FeelPreset : ScriptableObject
    {
        [Tweakable(0f, 3f, 0.05f, "Intensity", Label = "Master")] public float intensity = 1f;
        [Tweakable(0f, 3f, 0.05f, "Intensity", Label = "Hit")] public float hitIntensity = 1f;
        [Tweakable(0f, 3f, 0.05f, "Intensity", Label = "Jump")] public float jumpIntensity = 1f;
        [Tweakable(0f, 3f, 0.05f, "Intensity", Label = "Land")] public float landIntensity = 1f;
        [Tweakable(0f, 3f, 0.05f, "Intensity", Label = "Pickup")] public float pickupIntensity = 1f;
        [Tweakable(0f, 3f, 0.05f, "Intensity", Label = "Death")] public float deathIntensity = 1f;

        [Tweakable(0f, 1f, 0.01f, "Hit", Label = "Shake")] public float hitShake = 0.35f;
        [Tweakable(0f, 0.3f, 0.005f, "Hit", Label = "Hit-stop (s)")] public float hitStop = 0.06f;
        [Tweakable(-0.9f, 1f, 0.01f, "Hit", Label = "Squash")] public float hitSquash = -0.2f;
        [Tweakable(0f, 0.5f, 0.01f, "Hit", Label = "Flash (s)")] public float hitFlash = 0.1f;
        [Tweakable(0, 100, 1, "Hit", Label = "Particles")] public int hitBurst = 12;
        public BurstPreset hitBurstPreset = BurstPreset.Hit;

        [Tweakable(0f, 1f, 0.01f, "Jump", Label = "Shake")] public float jumpShake = 0f;
        [Tweakable(-0.9f, 1f, 0.01f, "Jump", Label = "Stretch")] public float jumpSquash = 0.25f;
        [Tweakable(0, 100, 1, "Jump", Label = "Particles")] public int jumpBurst = 6;
        public BurstPreset jumpBurstPreset = BurstPreset.Dust;

        [Tweakable(0f, 1f, 0.01f, "Land", Label = "Shake")] public float landShake = 0.12f;
        [Tweakable(-0.9f, 1f, 0.01f, "Land", Label = "Squash")] public float landSquash = -0.3f;
        [Tweakable(0, 100, 1, "Land", Label = "Particles")] public int landBurst = 10;
        public BurstPreset landBurstPreset = BurstPreset.Dust;

        [Tweakable(0f, 1f, 0.01f, "Pickup", Label = "Shake")] public float pickupShake = 0.05f;
        [Tweakable(-0.9f, 1f, 0.01f, "Pickup", Label = "Stretch")] public float pickupSquash = 0.2f;
        [Tweakable(0f, 0.5f, 0.01f, "Pickup", Label = "Flash (s)")] public float pickupFlash = 0.08f;
        [Tweakable(0, 100, 1, "Pickup", Label = "Particles")] public int pickupBurst = 14;
        public BurstPreset pickupBurstPreset = BurstPreset.Confetti;

        [Tweakable(0f, 1f, 0.01f, "Death", Label = "Shake")] public float deathShake = 0.7f;
        [Tweakable(0f, 0.3f, 0.005f, "Death", Label = "Hit-stop (s)")] public float deathStop = 0.15f;
        [Tweakable(-0.9f, 1f, 0.01f, "Death", Label = "Squash")] public float deathSquash = -0.5f;
        [Tweakable(0f, 0.5f, 0.01f, "Death", Label = "Flash (s)")] public float deathFlash = 0.25f;
        [Tweakable(0, 100, 1, "Death", Label = "Particles")] public int deathBurst = 30;
        public BurstPreset deathBurstPreset = BurstPreset.Smoke;

        public FeelSettings Get(FeelEvent e)
        {
            switch (e)
            {
                case FeelEvent.Hit:
                    return new FeelSettings { Intensity = hitIntensity, Shake = hitShake, HitStop = hitStop, Squash = hitSquash, Flash = hitFlash, Burst = hitBurst, BurstPreset = hitBurstPreset };
                case FeelEvent.Jump:
                    return new FeelSettings { Intensity = jumpIntensity, Shake = jumpShake, Squash = jumpSquash, Burst = jumpBurst, BurstPreset = jumpBurstPreset };
                case FeelEvent.Land:
                    return new FeelSettings { Intensity = landIntensity, Shake = landShake, Squash = landSquash, Burst = landBurst, BurstPreset = landBurstPreset };
                case FeelEvent.Pickup:
                    return new FeelSettings { Intensity = pickupIntensity, Shake = pickupShake, Squash = pickupSquash, Flash = pickupFlash, Burst = pickupBurst, BurstPreset = pickupBurstPreset };
                default:
                    return new FeelSettings { Intensity = deathIntensity, Shake = deathShake, HitStop = deathStop, Squash = deathSquash, Flash = deathFlash, Burst = deathBurst, BurstPreset = deathBurstPreset };
            }
        }
    }
}
