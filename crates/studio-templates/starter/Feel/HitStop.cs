using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.Feel
{
    /// <summary>
    /// Hit-stop / freeze frames: drops <see cref="Time.timeScale"/> for a few real-time
    /// milliseconds on impact, then restores it. Nested hits extend the current freeze (capped by
    /// <see cref="maxTotal"/>) instead of stacking, and the original time scale is restored exactly
    /// once. If something else changes timeScale during a freeze (a pause menu), HitStop lets go
    /// and leaves timeScale alone.
    /// <code>HitStop.Freeze(0.06f);</code>
    /// The component is created on first use (DontDestroyOnLoad); add one to a scene to tune it.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class HitStop : MonoBehaviour
    {
        static HitStop s_instance;

        [Tweakable(0f, 0.5f, 0.005f, "Hit stop", Label = "Default duration (s)")]
        public float defaultDuration = 0.06f;

        [Tweakable(0f, 1f, 0.01f, "Hit stop", Label = "Time scale while frozen")]
        public float freezeTimeScale = 0f;

        [Tweakable(0.01f, 1f, 0.01f, "Hit stop", Label = "Longest combined freeze (s)")]
        public float maxTotal = 0.25f;

        bool _active;
        float _restoreScale = 1f;
        float _appliedScale;
        float _startRealtime;
        float _endRealtime;

        /// <summary>True while a freeze is holding the time scale.</summary>
        public static bool IsFrozen => s_instance != null && s_instance._active;

        /// <summary>Freeze for <paramref name="seconds"/> of real time (negative = the default duration).</summary>
        public static void Freeze(float seconds = -1f)
        {
            if (!Application.isPlaying) return;
            Instance.Begin(seconds);
        }

        /// <summary>End any freeze now and restore the time scale.</summary>
        public static void Release()
        {
            if (s_instance != null) s_instance.Restore();
        }

        static HitStop Instance
        {
            get
            {
                if (s_instance == null)
                {
                    var go = new GameObject("[HitStop]");
                    DontDestroyOnLoad(go);
                    s_instance = go.AddComponent<HitStop>();
                }
                return s_instance;
            }
        }

        void Awake()
        {
            if (s_instance != null && s_instance != this)
            {
                Destroy(this);
                return;
            }
            s_instance = this;
        }

        void Begin(float seconds)
        {
            if (seconds < 0f) seconds = defaultDuration;
            if (seconds <= 0f) return;
            float now = Time.unscaledTime;
            if (!_active)
            {
                _restoreScale = Time.timeScale;
                _startRealtime = now;
                _endRealtime = now + seconds;
                _active = true;
            }
            else
            {
                _endRealtime = Mathf.Min(Mathf.Max(_endRealtime, now + seconds), Mathf.Max(_startRealtime + maxTotal, _endRealtime));
            }
            _appliedScale = Mathf.Min(Mathf.Clamp01(freezeTimeScale), _restoreScale); // never speeds the game up
            Time.timeScale = _appliedScale;
        }

        void Update()
        {
            if (!_active) return;
            if (!Mathf.Approximately(Time.timeScale, _appliedScale))
            {
                _active = false; // someone else owns timeScale now (pause menu, slow-mo): don't fight it
                return;
            }
            if (Time.unscaledTime >= _endRealtime) Restore();
        }

        void Restore()
        {
            if (!_active) return;
            _active = false;
            if (Mathf.Approximately(Time.timeScale, _appliedScale)) Time.timeScale = _restoreScale;
        }

        void OnDisable() => Restore();

        void OnDestroy()
        {
            if (s_instance == this) s_instance = null;
        }
    }
}
