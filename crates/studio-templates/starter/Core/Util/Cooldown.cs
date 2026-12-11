using System;
using UnityEngine;

namespace Game.Starter
{
    /// <summary>
    /// Ability / weapon cooldown. Serializable so the duration shows in the Inspector:
    /// <code>[SerializeField] Cooldown dash = new Cooldown(0.8f);
    /// if (StarterInput.FirePressed &amp;&amp; dash.TryUse()) { ... }</code>
    /// Uses scaled time by default (pauses with Time.timeScale = 0).
    /// </summary>
    [Serializable]
    public struct Cooldown
    {
        [Min(0f)] public float duration;
        public bool unscaledTime;

        float _readyAt;

        public Cooldown(float duration, bool unscaledTime = false)
        {
            this.duration = duration;
            this.unscaledTime = unscaledTime;
            _readyAt = 0f;
        }

        float Now => unscaledTime ? Time.unscaledTime : Time.time;

        public bool Ready => Now >= _readyAt;
        public float Remaining => Mathf.Max(0f, _readyAt - Now);

        /// <summary>0 when just used, 1 when ready (for UI fills).</summary>
        public float Progress => duration <= 0f ? 1f : 1f - Mathf.Clamp01(Remaining / duration);

        /// <summary>Starts the cooldown if it is ready; returns whether it was.</summary>
        public bool TryUse()
        {
            if (!Ready) return false;
            Trigger();
            return true;
        }

        public void Trigger()
        {
            _readyAt = Now + duration;
        }

        public void Reset()
        {
            _readyAt = 0f;
        }
    }
}
