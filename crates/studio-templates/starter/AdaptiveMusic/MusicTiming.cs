using System;
using UnityEngine;

namespace Game.Starter.Music
{
    /// <summary>
    /// Beat/bar math and the intensity → gain curve. The studio's Rust side (studio-core
    /// <c>music::timing</c> / <c>music::mix</c>) uses the same formulas, and its unit tests pin them.
    /// Times are seconds on the <see cref="AudioSettings.dspTime"/> clock; a cue's anchor is the
    /// dsp time of its first downbeat.
    /// </summary>
    public static class MusicTiming
    {
        public const string Intensity = "intensity";
        public const string Any = "*";

        public static double BeatLength(float bpm) => bpm <= 0f ? 0.5 : 60.0 / bpm;

        public static double BarLength(float bpm, int beatsPerBar) => BeatLength(bpm) * Math.Max(1, beatsPerBar);

        public static double GridLength(MusicSync sync, float bpm, int beatsPerBar, int phraseBars)
        {
            switch (sync)
            {
                case MusicSync.Immediate: return 0.0;
                case MusicSync.NextBeat: return BeatLength(bpm);
                case MusicSync.NextBar: return BarLength(bpm, beatsPerBar);
                default: return BarLength(bpm, beatsPerBar) * Math.Max(1, phraseBars);
            }
        }

        /// <summary>First grid line at or after <paramref name="now"/> + <paramref name="lead"/>.</summary>
        public static double NextBoundary(double now, double anchor, double grid, double lead)
        {
            double t = now + lead;
            if (grid <= 0.0) return t;
            if (t <= anchor) return anchor;
            double k = Math.Ceiling((t - anchor) / grid - 1e-9);
            return anchor + k * grid;
        }

        public static float Shape(float t, MusicCurve curve)
        {
            t = Mathf.Clamp01(t);
            switch (curve)
            {
                case MusicCurve.Linear: return t;
                case MusicCurve.EqualPower: return Mathf.Sin(t * Mathf.PI * 0.5f);
                default: return t * t * (3f - 2f * t);
            }
        }

        /// <summary>0..1 envelope of a layer at parameter value <paramref name="x"/>.</summary>
        public static float Envelope(MusicLayer l, float x)
        {
            x = Mathf.Clamp01(x);
            float fade = Mathf.Max(0f, l.fade);
            float rise = l.min <= 0f ? 1f : fade <= 0f ? (x >= l.min ? 1f : 0f) : Shape((x - (l.min - fade)) / fade, l.curve);
            float fall = l.max >= 1f ? 1f : fade <= 0f ? (x <= l.max ? 1f : 0f) : Shape((l.max + fade - x) / fade, l.curve);
            return Mathf.Clamp01(rise * fall);
        }

        public static float DbToGain(float db) => db <= -80f ? 0f : Mathf.Pow(10f, db / 20f);

        /// <summary>Exponential smoothing toward <paramref name="target"/> (time constant <paramref name="tau"/>, 0 = jump).</summary>
        public static float Smooth(float current, float target, float dt, float tau)
        {
            if (tau <= 0f) return target;
            if (dt <= 0f) return current;
            return current + (target - current) * (1f - Mathf.Exp(-dt / tau));
        }
    }
}
