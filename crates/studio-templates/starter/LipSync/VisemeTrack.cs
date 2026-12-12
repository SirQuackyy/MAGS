using System;
using UnityEngine;

namespace Game.Starter.LipSync
{
    /// <summary>One key of a viseme track: at time <c>t</c> (seconds) the mouth moves to
    /// viseme <c>v</c> with strength <c>w</c>.</summary>
    [Serializable]
    public class VisemeKeyData
    {
        public float t;
        public string v;
        public float w = 1f;
    }

    [Serializable]
    public class WordTimingData
    {
        public string text;
        public float start;
        public float end;
    }

    /// <summary>
    /// <c>&lt;lineId&gt;.visemes.json</c> as written by the studio (JsonUtility-compatible fields).
    /// <see cref="Sample"/> computes the per-viseme weights at a time with the same blend /
    /// lead (co-articulation) rule the studio previews with.
    /// </summary>
    [Serializable]
    public class VisemeTrack
    {
        public int version;
        public string lineId;
        public string locale;
        public float durationS;
        public string source;
        public string clipHash;
        public VisemeKeyData[] keys = new VisemeKeyData[0];
        public WordTimingData[] words = new WordTimingData[0];

        [NonSerialized] int[] _visemes;

        public static VisemeTrack FromJson(string json)
        {
            if (string.IsNullOrEmpty(json)) return null;
            VisemeTrack t = JsonUtility.FromJson<VisemeTrack>(json);
            if (t == null) return null;
            if (t.keys == null) t.keys = new VisemeKeyData[0];
            if (t.words == null) t.words = new WordTimingData[0];
            t.Prepare();
            return t;
        }

        public static VisemeTrack FromAsset(TextAsset asset)
        {
            return asset == null ? null : FromJson(asset.text);
        }

        void Prepare()
        {
            _visemes = new int[keys.Length];
            for (int i = 0; i < keys.Length; i++)
            {
                _visemes[i] = keys[i] == null ? 0 : Visemes.Index(keys[i].v);
            }
        }

        /// <summary>
        /// Fill <paramref name="weights"/> (length ≥ <see cref="Visemes.Count"/>) for time
        /// <paramref name="time"/>: the active key fades in over <paramref name="blend"/>
        /// seconds starting <paramref name="lead"/> early, the previous key fades out.
        /// </summary>
        public void Sample(float time, float blend, float lead, float[] weights)
        {
            Visemes.Clear(weights);
            if (_visemes == null || _visemes.Length != keys.Length) Prepare();
            if (keys.Length == 0)
            {
                weights[0] = 1f;
                return;
            }
            int k = -1;
            for (int i = keys.Length - 1; i >= 0; i--)
            {
                if (keys[i] != null && keys[i].t - lead <= time)
                {
                    k = i;
                    break;
                }
            }
            if (k < 0)
            {
                weights[_visemes[0]] = keys[0] != null ? keys[0].w : 1f;
                return;
            }
            float alpha = (k == 0 || blend <= 0f) ? 1f : Visemes.Clamp01((time - (keys[k].t - lead)) / blend);
            weights[_visemes[k]] += keys[k].w * alpha;
            if (k > 0 && alpha < 1f && keys[k - 1] != null)
            {
                weights[_visemes[k - 1]] += keys[k - 1].w * (1f - alpha);
            }
        }
    }
}
