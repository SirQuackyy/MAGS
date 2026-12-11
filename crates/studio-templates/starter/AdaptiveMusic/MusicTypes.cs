using System;
using UnityEngine;

namespace Game.Starter.Music
{
    /// <summary>How a layer fades around its intensity range (same numbers as the studio's TOML).</summary>
    public enum MusicCurve
    {
        Linear = 0,
        Smooth = 1,
        EqualPower = 2,
    }

    /// <summary>When a transition or stinger lands on the music's grid.</summary>
    public enum MusicSync
    {
        Immediate = 0,
        NextBeat = 1,
        NextBar = 2,
        EndOfPhrase = 3,
    }

    /// <summary>One stem of a cue, audible while its parameter is inside [min, max].</summary>
    [Serializable]
    public sealed class MusicLayer
    {
        public string id = "layer";
        public string role = "";
        public AudioClip clip;
        [HideInInspector] public int clipIndex = -1;
        [Range(-60f, 12f)] public float volumeDb;
        [Range(0f, 1f)] public float min;
        [Range(0f, 1f)] public float max = 1f;
        [Range(0f, 1f)] public float fade = 0.1f;
        public MusicCurve curve = MusicCurve.Smooth;
        [Tooltip("Parameter that drives this layer: intensity or a custom one.")]
        public string parameter = MusicTiming.Intensity;
    }

    /// <summary>A game situation → cue + allowed intensity range.</summary>
    [Serializable]
    public sealed class MusicState
    {
        public string id = "explore";
        public string cue = "";
        public bool hasIntensity;
        [Range(0f, 1f)] public float intensity;
        [Range(0f, 1f)] public float min;
        [Range(0f, 1f)] public float max = 1f;
    }

    /// <summary>How to get from one state to another ("*" = any state).</summary>
    [Serializable]
    public sealed class MusicTransition
    {
        public string from = MusicTiming.Any;
        public string to = "";
        public MusicSync sync = MusicSync.NextBar;
        public int phraseBars = 4;
        public float crossfade = 1f;
        public string viaStinger = "";
        public string viaSegment = "";
    }

    [Serializable]
    public sealed class MusicStinger
    {
        public string id = "stinger";
        public AudioClip clip;
        [HideInInspector] public int clipIndex = -1;
        public MusicSync sync = MusicSync.NextBeat;
        [Range(-60f, 12f)] public float volumeDb;
    }

    [Serializable]
    public sealed class MusicParameter
    {
        public string id = "danger";
        [Range(0f, 1f)] public float defaultValue;
        public float smoothing = 1.5f;
    }
}
