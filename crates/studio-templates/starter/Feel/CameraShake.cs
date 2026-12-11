using System.Collections.Generic;
using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.Feel
{
    /// <summary>
    /// Trauma-based camera shake (Squirrel Eiserloh's "Juicing your cameras with math"): hits add
    /// trauma (0..1), the shake amount is trauma^power and decays over time; offsets come from
    /// smooth Perlin noise rather than random jitter.
    /// <para>
    /// Put it on the camera (it runs after every other LateUpdate and only removes its own offset
    /// when nothing else moved the camera since), or on a child "shake pivot" of your camera rig.
    /// <see cref="Shake"/> reaches every active CameraShake, so gameplay code never needs a reference.
    /// </para>
    /// </summary>
    [DefaultExecutionOrder(10000)]
    [DisallowMultipleComponent]
    public sealed class CameraShake : MonoBehaviour
    {
        static readonly List<CameraShake> s_active = new List<CameraShake>();

        [Tweakable(0f, 2f, 0.01f, "Shake", Label = "Max offset")]
        public Vector3 maxOffset = new Vector3(0.35f, 0.35f, 0f);

        [Tweakable(0f, 30f, 0.5f, "Shake", Label = "Max rotation (deg)")]
        public Vector3 maxRotation = new Vector3(0f, 0f, 4f);

        [Tweakable(0.5f, 60f, 0.5f, "Shake")]
        public float frequency = 18f;

        [Tweakable(0.05f, 10f, 0.05f, "Shake", Label = "Decay per second")]
        public float decayPerSecond = 1.6f;

        [Tweakable(1f, 4f, 0.25f, "Shake", Label = "Power (trauma^n)")]
        public float power = 2f;

        [Tweakable(Group = "Shake", Label = "Unscaled time (shake during hit-stop)")]
        public bool useUnscaledTime = true;

        [SerializeField, Range(0f, 1f)] float trauma;

        float _seed;
        bool _applied;
        Vector3 _lastOffset;
        Quaternion _lastRotation = Quaternion.identity;
        Vector3 _expectedPosition;
        Quaternion _expectedRotation;

        public float Trauma => trauma;

        /// <summary>Add trauma to every active CameraShake (0.2 small bump, 0.5 big hit, 1 explosion).</summary>
        public static void Shake(float amount)
        {
            for (int i = 0; i < s_active.Count; i++) s_active[i].AddTrauma(amount);
        }

        public void AddTrauma(float amount)
        {
            amount *= Mathf.Clamp01(FeelAccessibility.ScreenShakeScale); // player's screen-shake setting
            if (amount > 0f) trauma = Mathf.Clamp01(trauma + amount);
        }

        public void Stop()
        {
            trauma = 0f;
            RemoveOffset();
        }

        void OnEnable()
        {
            if (!s_active.Contains(this)) s_active.Add(this);
            _seed = Random.Range(0f, 1000f);
        }

        void OnDisable()
        {
            s_active.Remove(this);
            Stop();
        }

        void LateUpdate()
        {
            RemoveOffset();
            if (trauma <= 0f) return;

            float dt = useUnscaledTime ? Time.unscaledDeltaTime : Time.deltaTime;
            float time = (useUnscaledTime ? Time.unscaledTime : Time.time) * frequency;
            float amount = Mathf.Pow(trauma, power);

            var offset = new Vector3(
                maxOffset.x * Noise(0, time),
                maxOffset.y * Noise(1, time),
                maxOffset.z * Noise(2, time)) * amount;
            Quaternion rotation = Quaternion.Euler(
                maxRotation.x * Noise(3, time) * amount,
                maxRotation.y * Noise(4, time) * amount,
                maxRotation.z * Noise(5, time) * amount);

            transform.localPosition += offset;
            transform.localRotation *= rotation;
            _lastOffset = offset;
            _lastRotation = rotation;
            _expectedPosition = transform.localPosition;
            _expectedRotation = transform.localRotation;
            _applied = true;

            trauma = Mathf.Clamp01(trauma - decayPerSecond * dt);
        }

        /// <summary>Undo last frame's offset — unless something else (a follow camera) already set the transform.</summary>
        void RemoveOffset()
        {
            if (!_applied) return;
            _applied = false;
            if (transform.localPosition == _expectedPosition) transform.localPosition -= _lastOffset;
            if (transform.localRotation == _expectedRotation) transform.localRotation *= Quaternion.Inverse(_lastRotation);
        }

        float Noise(int channel, float t) => Mathf.PerlinNoise(_seed + channel * 31.7f, t) * 2f - 1f;
    }
}
