using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.Music
{
    /// <summary>
    /// Everything the <see cref="MusicDirector"/> plays: cues, states, transition rules, stingers
    /// and parameters. Built by the studio from <c>Design/music/&lt;project&gt;.toml</c>.
    /// </summary>
    [CreateAssetMenu(menuName = "Game/Music/Set", fileName = "MusicSet")]
    public sealed class MusicSet : ScriptableObject
    {
        public string setName = "";
        public string defaultState = "";
        [Tooltip("Seconds SetIntensity takes to settle.")]
        public float intensitySmoothing = 1.5f;
        public List<MusicCue> cues = new List<MusicCue>();
        public List<MusicState> states = new List<MusicState>();
        public List<MusicTransition> transitions = new List<MusicTransition>();
        public List<MusicStinger> stingers = new List<MusicStinger>();
        public List<MusicParameter> parameters = new List<MusicParameter>();

        [Tooltip("Off = the studio's Build into Unity leaves this asset alone.")]
        public bool managedByStudio = true;
        [HideInInspector] public string buildFingerprint = "";

        public MusicCue FindCue(string id)
        {
            foreach (MusicCue c in cues)
            {
                if (c != null && c.cueId == id) return c;
            }
            return null;
        }

        public MusicState FindState(string id)
        {
            foreach (MusicState s in states)
            {
                if (s.id == id) return s;
            }
            return null;
        }

        public MusicStinger FindStinger(string id)
        {
            foreach (MusicStinger s in stingers)
            {
                if (s.id == id) return s;
            }
            return null;
        }

        public MusicParameter FindParameter(string id)
        {
            foreach (MusicParameter p in parameters)
            {
                if (p.id == id) return p;
            }
            return null;
        }

        /// <summary>Rule for from → to: exact pair, then * → to, then from → *, then * → *.</summary>
        public MusicTransition RuleFor(string from, string to)
        {
            return Pick(from, to) ?? Pick(MusicTiming.Any, to) ?? Pick(from, MusicTiming.Any) ?? Pick(MusicTiming.Any, MusicTiming.Any);
        }

        MusicTransition Pick(string from, string to)
        {
            foreach (MusicTransition t in transitions)
            {
                if (t.from == from && t.to == to) return t;
            }
            return null;
        }

        public string StateList()
        {
            var ids = new List<string>();
            foreach (MusicState s in states) ids.Add(s.id);
            return string.Join(", ", ids);
        }

        /// <summary>Studio build: overwrite the definition from JSON; cues and stinger clips by index.</summary>
        public void ApplyDefinition(string json, MusicCue[] cueAssets, AudioClip[] stingerClips)
        {
            JsonUtility.FromJsonOverwrite(json, this);
            cues = new List<MusicCue>(cueAssets ?? new MusicCue[0]);
            if (stingers == null) stingers = new List<MusicStinger>();
            foreach (MusicStinger s in stingers)
            {
                s.clip = stingerClips != null && s.clipIndex >= 0 && s.clipIndex < stingerClips.Length ? stingerClips[s.clipIndex] : null;
            }
        }
    }
}
