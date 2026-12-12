using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.LipSync
{
    /// <summary>
    /// Plays a voice clip and drives the face's blendshapes from its viseme track, in sync with
    /// the AudioSource: the clip's own sample position (<c>timeSamples</c>) is the clock, and
    /// <see cref="PlayScheduled"/> starts both on an exact <c>AudioSettings.dspTime</c>.
    /// Co-articulation: each viseme fades in over <see cref="blendTime"/> starting
    /// <see cref="lead"/> seconds early (the same rule as the studio's preview).
    /// </summary>
    [DisallowMultipleComponent]
    public class LipSyncPlayer : MonoBehaviour
    {
        public AudioSource audioSource;
        public SkinnedMeshRenderer face;
        public VisemeMap map;
        [Tooltip("Optional: lines looked up by id for the active locale (VoiceLocale.Current).")]
        public VoiceLibrary library;
        [Range(0f, 2f)] public float intensity = 1f;
        [Range(0.01f, 0.2f)] public float blendTime = 0.06f;
        [Range(0f, 0.1f)] public float lead = 0.02f;
        [Tooltip("Blendshape weight scale: Unity uses 0..100.")]
        public float maxWeight = 100f;

        VisemeTrack _track;
        List<KeyValuePair<int, float>>[] _resolved;
        readonly float[] _weights = new float[Visemes.Count];
        readonly HashSet<int> _touched = new HashSet<int>();
        readonly Dictionary<int, float> _frame = new Dictionary<int, float>();
        double _scheduledDsp = -1;
        bool _active;

        public bool IsSpeaking => _active;
        public VisemeTrack CurrentTrack => _track;

        void Awake()
        {
            if (audioSource == null) audioSource = GetComponent<AudioSource>();
            Resolve();
        }

        /// <summary>Re-read the map (call after changing <see cref="map"/> or <see cref="face"/>).</summary>
        public void Resolve()
        {
            _resolved = map != null && face != null ? map.Resolve(face.sharedMesh) : null;
        }

        public void Play(AudioClip clip, TextAsset visemes)
        {
            Begin(clip, VisemeTrack.FromAsset(visemes));
            if (audioSource != null && clip != null) audioSource.Play();
        }

        /// <summary>Start exactly at <paramref name="dspTime"/> (sample-accurate, e.g. on a music beat).</summary>
        public void PlayScheduled(AudioClip clip, TextAsset visemes, double dspTime)
        {
            Begin(clip, VisemeTrack.FromAsset(visemes));
            _scheduledDsp = dspTime;
            if (audioSource != null && clip != null) audioSource.PlayScheduled(dspTime);
        }

        /// <summary>Play a line by id from <see cref="library"/> in the active locale (falls back to the source line).</summary>
        public bool PlayLine(string lineId)
        {
            if (library == null || !library.TryGet(lineId, VoiceLocale.Current, out VoiceLibrary.Entry e)) return false;
            Play(e.clip, e.visemes);
            return true;
        }

        public void Stop()
        {
            if (audioSource != null) audioSource.Stop();
            _active = false;
            ResetFace();
        }

        void Begin(AudioClip clip, VisemeTrack track)
        {
            if (audioSource != null) audioSource.clip = clip;
            if (_resolved == null) Resolve();
            _track = track;
            _scheduledDsp = -1;
            _active = clip != null;
        }

        float CurrentTime()
        {
            if (audioSource == null || audioSource.clip == null) return 0f;
            if (_scheduledDsp > 0 && AudioSettings.dspTime < _scheduledDsp) return (float)(AudioSettings.dspTime - _scheduledDsp);
            return audioSource.timeSamples / (float)audioSource.clip.frequency;
        }

        void LateUpdate()
        {
            if (!_active) return;
            bool waiting = _scheduledDsp > 0 && AudioSettings.dspTime < _scheduledDsp;
            if (!waiting && audioSource != null && !audioSource.isPlaying)
            {
                _active = false;
                ResetFace();
                return;
            }
            if (_track == null || face == null || _resolved == null) return;
            _track.Sample(CurrentTime(), blendTime, lead, _weights);
            _frame.Clear();
            for (int v = 1; v < Visemes.Count; v++)
            {
                float w = _weights[v];
                if (w <= 0f) continue;
                foreach (KeyValuePair<int, float> shape in _resolved[v])
                {
                    _frame.TryGetValue(shape.Key, out float acc);
                    _frame[shape.Key] = acc + w * shape.Value;
                }
            }
            foreach (int index in _touched)
            {
                if (!_frame.ContainsKey(index)) face.SetBlendShapeWeight(index, 0f);
            }
            foreach (KeyValuePair<int, float> kv in _frame)
            {
                face.SetBlendShapeWeight(kv.Key, Mathf.Clamp01(kv.Value * intensity) * maxWeight);
                _touched.Add(kv.Key);
            }
        }

        void ResetFace()
        {
            if (face == null) return;
            foreach (int index in _touched) face.SetBlendShapeWeight(index, 0f);
            _touched.Clear();
        }

        void OnDisable()
        {
            ResetFace();
        }
    }
}
