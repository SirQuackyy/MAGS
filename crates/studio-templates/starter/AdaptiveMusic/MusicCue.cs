using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.Music
{
    /// <summary>
    /// A loop of <see cref="bars"/> bars made of layered stems. Built from
    /// <c>Design/music/&lt;project&gt;.toml</c> by the studio (Music tab → Build into Unity); edit the
    /// TOML or the Music tab rather than this asset, or untick <see cref="managedByStudio"/> to keep
    /// hand edits (the next build then skips it).
    /// </summary>
    [CreateAssetMenu(menuName = "Game/Music/Cue", fileName = "MusicCue")]
    public sealed class MusicCue : ScriptableObject
    {
        public string cueId = "cue";
        public string title = "";
        public float bpm = 120f;
        public int beatsPerBar = 4;
        public int bars = 8;
        public string musicalKey = "";
        [Tooltip("Seconds before the first downbeat in the stem files.")]
        public float offsetSeconds;
        [Tooltip("Off = plays once (transition segments, jingles).")]
        public bool looped = true;
        public List<MusicLayer> layers = new List<MusicLayer>();

        [Tooltip("Off = the studio's Build into Unity leaves this asset alone.")]
        public bool managedByStudio = true;
        [HideInInspector] public string buildFingerprint = "";

        public double BeatLength => MusicTiming.BeatLength(bpm);
        public double BarLength => MusicTiming.BarLength(bpm, beatsPerBar);
        public double Length => BarLength * Mathf.Max(1, bars);

        /// <summary>Studio build: overwrite the definition from JSON, clips by index.</summary>
        public void ApplyDefinition(string json, AudioClip[] clips)
        {
            JsonUtility.FromJsonOverwrite(json, this);
            if (layers == null) layers = new List<MusicLayer>();
            foreach (MusicLayer l in layers)
            {
                l.clip = clips != null && l.clipIndex >= 0 && l.clipIndex < clips.Length ? clips[l.clipIndex] : null;
            }
        }
    }
}
