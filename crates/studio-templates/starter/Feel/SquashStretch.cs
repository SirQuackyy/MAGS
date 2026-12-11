using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.Feel
{
    /// <summary>
    /// Squash &amp; stretch as a damped spring: <c>Play(0.25f)</c> stretches 25 % along the axis
    /// (negative squashes) and wobbles back to the rest scale. With volume preservation the other
    /// axes shrink/grow by 1/√(scale). Put it on the visual child, not on an object whose scale
    /// physics depends on.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class SquashStretch : MonoBehaviour
    {
        public enum Axis
        {
            Y,
            X,
            Z,
        }

        [Tweakable(-0.9f, 2f, 0.01f, "Squash", Label = "Default amount")]
        public float defaultAmount = 0.25f;

        [Tweakable(0.5f, 40f, 0.5f, "Squash")]
        public float frequency = 16f;

        [Tweakable(0f, 40f, 0.5f, "Squash")]
        public float damping = 9f;

        [Tweakable(0.05f, 2f, 0.05f, "Squash", Label = "Duration (s)")]
        public float duration = 0.45f;

        [Tweakable(Group = "Squash", Label = "Preserve volume")]
        public bool preserveVolume = true;

        [Tweakable(Group = "Squash", Label = "Unscaled time")]
        public bool useUnscaledTime = true;

        [SerializeField] Axis axis = Axis.Y;

        [Tooltip("Transform to scale (default: this one).")]
        [SerializeField] Transform target;

        Vector3 _rest;
        bool _hasRest;
        float _amount;
        float _t = -1f;

        Transform Target => target != null ? target : transform;

        public bool IsPlaying => _t >= 0f;

        public void Play() => Play(defaultAmount);

        public void Play(float amount)
        {
            if (!_hasRest)
            {
                _rest = Target.localScale;
                _hasRest = true;
            }
            _amount = Mathf.Clamp(amount, -0.95f, 3f);
            _t = 0f;
        }

        void LateUpdate()
        {
            if (_t < 0f) return;
            _t += useUnscaledTime ? Time.unscaledDeltaTime : Time.deltaTime;
            if (_t >= duration)
            {
                Target.localScale = _rest;
                _t = -1f;
                return;
            }
            float s = _amount * Mathf.Exp(-damping * _t) * Mathf.Cos(frequency * _t);
            float along = Mathf.Max(0.05f, 1f + s);
            float across = preserveVolume ? 1f / Mathf.Sqrt(along) : 1f;
            Vector3 k;
            switch (axis)
            {
                case Axis.X:
                    k = new Vector3(along, across, across);
                    break;
                case Axis.Z:
                    k = new Vector3(across, across, along);
                    break;
                default:
                    k = new Vector3(across, along, across);
                    break;
            }
            Target.localScale = Vector3.Scale(_rest, k);
        }

        void OnDisable()
        {
            if (_t >= 0f && _hasRest) Target.localScale = _rest;
            _t = -1f;
        }
    }
}
