using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.Feel
{
    /// <summary>
    /// Minimal tweening (no DOTween dependency — if your project already has DOTween, keep using
    /// it; this exists so the feel kit works everywhere). Tweens bound to a Unity object stop by
    /// themselves when that object is destroyed.
    /// <code>
    /// Tween.Scale(transform, Vector3.one * 1.2f, 0.15f, EaseType.OutBack).OnComplete(() => ...);
    /// Tween.Float(0f, 1f, 0.3f, v => group.alpha = v);
    /// </code>
    /// </summary>
    public sealed class Tween
    {
        readonly float _duration;
        readonly EaseType _ease;
        readonly Action<float> _apply;
        readonly UnityEngine.Object _target;
        readonly bool _hasTarget;
        Action _onStart;
        Action _onComplete;
        float _delay;
        float _elapsed;
        bool _started;
        bool _unscaled;

        Tween(float duration, EaseType ease, Action<float> apply, UnityEngine.Object target, Action onStart)
        {
            _duration = Mathf.Max(0f, duration);
            _ease = ease;
            _apply = apply;
            _target = target;
            _hasTarget = target != null;
            _onStart = onStart;
            IsActive = true;
            TweenRunner.Add(this);
        }

        public bool IsActive { get; private set; }

        /// <summary>Tween any float.</summary>
        public static Tween Float(float from, float to, float duration, Action<float> setter, EaseType ease = EaseType.OutQuad, UnityEngine.Object target = null)
        {
            if (setter == null) throw new ArgumentNullException(nameof(setter));
            return new Tween(duration, ease, k => setter(Mathf.LerpUnclamped(from, to, k)), target, null);
        }

        /// <summary>Tween a colour.</summary>
        public static Tween ColorTo(Color from, Color to, float duration, Action<Color> setter, EaseType ease = EaseType.OutQuad, UnityEngine.Object target = null)
        {
            if (setter == null) throw new ArgumentNullException(nameof(setter));
            return new Tween(duration, ease, k => setter(UnityEngine.Color.LerpUnclamped(from, to, k)), target, null);
        }

        /// <summary>Move a transform (local position by default) from where it is when the tween starts.</summary>
        public static Tween Move(Transform t, Vector3 to, float duration, EaseType ease = EaseType.OutCubic, bool local = true)
        {
            Vector3 from = Vector3.zero;
            return new Tween(duration, ease, k =>
            {
                Vector3 p = Vector3.LerpUnclamped(from, to, k);
                if (local) t.localPosition = p;
                else t.position = p;
            }, t, () => from = local ? t.localPosition : t.position);
        }

        /// <summary>Scale a transform from its scale when the tween starts.</summary>
        public static Tween Scale(Transform t, Vector3 to, float duration, EaseType ease = EaseType.OutBack)
        {
            Vector3 from = Vector3.one;
            return new Tween(duration, ease, k => t.localScale = Vector3.LerpUnclamped(from, to, k), t, () => from = t.localScale);
        }

        /// <summary>Rotate a transform (local rotation) from its rotation when the tween starts.</summary>
        public static Tween Rotate(Transform t, Quaternion to, float duration, EaseType ease = EaseType.OutCubic)
        {
            Quaternion from = Quaternion.identity;
            return new Tween(duration, ease, k => t.localRotation = Quaternion.SlerpUnclamped(from, to, k), t, () => from = t.localRotation);
        }

        public Tween SetDelay(float seconds)
        {
            _delay = Mathf.Max(0f, seconds);
            return this;
        }

        /// <summary>Run on unscaled time (keeps animating during hit-stop / pause).</summary>
        public Tween SetUnscaled(bool unscaled = true)
        {
            _unscaled = unscaled;
            return this;
        }

        public Tween OnComplete(Action action)
        {
            _onComplete += action;
            return this;
        }

        public Tween OnStart(Action action)
        {
            _onStart += action;
            return this;
        }

        /// <summary>Stop now; with <paramref name="complete"/> the end value is applied and OnComplete runs.</summary>
        public void Cancel(bool complete = false)
        {
            if (!IsActive) return;
            IsActive = false;
            if (complete)
            {
                if (!_started) _onStart?.Invoke();
                _apply(Ease.Evaluate(_ease, 1f));
                _onComplete?.Invoke();
            }
        }

        /// <summary>Stop every tween bound to <paramref name="target"/>.</summary>
        public static void Kill(UnityEngine.Object target, bool complete = false) => TweenRunner.Kill(target, complete);

        internal bool Bound(UnityEngine.Object target) => _hasTarget && ReferenceEquals(_target, target);

        /// <summary>Advances the tween; false once it is finished (or its target was destroyed).</summary>
        internal bool Step(float scaledDt, float unscaledDt)
        {
            if (!IsActive) return false;
            if (_hasTarget && _target == null)
            {
                IsActive = false;
                return false;
            }
            float dt = _unscaled ? unscaledDt : scaledDt;
            if (_delay > 0f)
            {
                _delay -= dt;
                if (_delay > 0f) return true;
                dt = -_delay;
                _delay = 0f;
            }
            if (!_started)
            {
                _started = true;
                _onStart?.Invoke();
            }
            _elapsed += dt;
            float t = _duration <= 0f ? 1f : Mathf.Clamp01(_elapsed / _duration);
            _apply(Ease.Evaluate(_ease, t));
            if (t < 1f) return true;
            IsActive = false;
            _onComplete?.Invoke();
            return false;
        }
    }

    /// <summary>Hidden driver for <see cref="Tween"/> (created on first use, survives scene loads).</summary>
    [AddComponentMenu("")]
    internal sealed class TweenRunner : MonoBehaviour
    {
        static TweenRunner s_instance;
        readonly List<Tween> _active = new List<Tween>();
        readonly List<Tween> _added = new List<Tween>();

        internal static void Add(Tween t)
        {
            if (s_instance == null)
            {
                var go = new GameObject("[Tweens]") { hideFlags = Application.isPlaying ? HideFlags.HideInHierarchy : HideFlags.HideAndDontSave };
                if (Application.isPlaying) DontDestroyOnLoad(go);
                s_instance = go.AddComponent<TweenRunner>();
            }
            s_instance._added.Add(t);
        }

        internal static void Kill(UnityEngine.Object target, bool complete)
        {
            if (s_instance == null) return;
            foreach (Tween t in s_instance._active)
            {
                if (t.Bound(target)) t.Cancel(complete);
            }
            foreach (Tween t in s_instance._added)
            {
                if (t.Bound(target)) t.Cancel(complete);
            }
        }

        void Update()
        {
            if (_added.Count > 0)
            {
                _active.AddRange(_added);
                _added.Clear();
            }
            float dt = Time.deltaTime;
            float udt = Time.unscaledDeltaTime;
            for (int i = _active.Count - 1; i >= 0; i--)
            {
                bool alive;
                try
                {
                    alive = _active[i].Step(dt, udt);
                }
                catch (Exception e)
                {
                    Debug.LogException(e);
                    alive = false;
                }
                if (!alive) _active.RemoveAt(i);
            }
        }
    }
}
