using System;
using System.Collections.Generic;
using System.Globalization;
using System.Text;
using Studio.Tweaks;
using UnityEngine;
using UnityEngine.Audio;

namespace Game.Starter.Music
{
    /// <summary>
    /// Plays a <see cref="MusicSet"/> adaptively: states pick a cue, <see cref="SetIntensity"/> fades
    /// layers in and out, transitions land on the next beat / bar / phrase with a crossfade (or a
    /// stinger / one-shot segment), and <see cref="OnBeat"/> / <see cref="OnBar"/> let gameplay sync
    /// to the music. Stems start sample-accurately with <see cref="AudioSource.PlayScheduled"/> on the
    /// <see cref="AudioSettings.dspTime"/> clock.
    /// <para>Put one in your first scene (it survives scene loads) and call
    /// <c>MusicDirector.Instance.SetState("combat")</c>. Stems should be exactly
    /// <c>bars</c> bars long — the studio's Music tab checks and fixes that.</para>
    /// </summary>
    [DisallowMultipleComponent]
    [DefaultExecutionOrder(-500)]
    public sealed class MusicDirector : MonoBehaviour
    {
        public static MusicDirector Instance { get; private set; }

        [Tooltip("Built by the studio: Music tab → Build into Unity.")]
        public MusicSet music;
        [Tooltip("Optional mixer group (e.g. Music) every stem plays through.")]
        public AudioMixerGroup output;
        public bool playOnStart = true;
        public bool dontDestroyOnLoad = true;

        [Tweakable(0f, 1f, 0.01f, "Music", Label = "Master volume")]
        public float masterVolume = 1f;

        [Tweakable(-1f, 10f, 0.1f, "Music", Label = "Intensity smoothing (s, -1 = project)")]
        public float smoothingOverride = -1f;

        /// <summary>Every beat of the playing cue (beat in bar, 0-based).</summary>
        public event Action<int> OnBeat;
        /// <summary>Every downbeat (bar index since the cue started, 0-based).</summary>
        public event Action<int> OnBar;
        /// <summary>When the music actually switches (from, to).</summary>
        public event Action<string, string> OnStateChanged;

        const double Lead = 0.1;

        sealed class Deck
        {
            public MusicCue cue;
            public GameObject go;
            public AudioSource[] sources;
            public double start;
            public double fadeInStart;
            public double fadeInEnd;
            public double fadeOutStart = double.MaxValue;
            public double fadeOutEnd = double.MaxValue;
            public bool oneShot;
        }

        readonly List<Deck> _decks = new List<Deck>();
        readonly Dictionary<string, float> _params = new Dictionary<string, float>();
        readonly Dictionary<string, float> _paramTargets = new Dictionary<string, float>();
        Deck _current;
        Deck _pending;
        Deck _segment;
        string _state = "";
        string _pendingState = "";
        float _intensity;
        float _targetIntensity;
        float _callSmoothing = -1f;
        long _lastBeat = -1;

        public string CurrentState => _state;
        public string PendingState => _pendingState;
        public float Intensity => _intensity;
        public MusicCue CurrentCue => _current != null ? _current.cue : null;

        void Awake()
        {
            if (Instance != null && Instance != this)
            {
                Debug.LogWarning("[Music] a second MusicDirector was removed — keep one per game.", this);
                Destroy(gameObject);
                return;
            }
            Instance = this;
            if (dontDestroyOnLoad && transform.parent == null) DontDestroyOnLoad(gameObject);
            if (music != null)
            {
                foreach (MusicParameter p in music.parameters)
                {
                    _params[p.id] = p.defaultValue;
                    _paramTargets[p.id] = p.defaultValue;
                }
            }
        }

        void Start()
        {
            if (playOnStart && music != null && !string.IsNullOrEmpty(music.defaultState)) SetState(music.defaultState);
        }

        void OnDestroy()
        {
            if (Instance == this) Instance = null;
        }

        // ------------------------------------------------------------------ API

        /// <summary>Switch to a state; the transition rules decide when and how. Returns false for unknown states.</summary>
        public bool SetState(string id)
        {
            if (music == null)
            {
                Debug.LogWarning("[Music] no MusicSet assigned to the MusicDirector.", this);
                return false;
            }
            MusicState st = music.FindState(id);
            if (st == null)
            {
                Debug.LogWarning("[Music] unknown state '" + id + "' — states: " + music.StateList(), this);
                return false;
            }
            CancelPending();
            if (id == _state && _current != null) return true;
            MusicCue cue = music.FindCue(st.cue);
            if (cue == null)
            {
                Debug.LogWarning("[Music] state '" + id + "' plays cue '" + st.cue + "', which is not in the MusicSet — rebuild it in the studio.", this);
                return false;
            }
            if (st.hasIntensity) _targetIntensity = st.intensity;
            _targetIntensity = Mathf.Clamp(_targetIntensity, st.min, st.max);
            string from = _state;

            // same cue: no musical change, only the intensity window
            if (_current != null && _current.cue == cue)
            {
                _state = id;
                OnStateChanged?.Invoke(from, id);
                return true;
            }

            double now = AudioSettings.dspTime;
            MusicTransition rule = music.RuleFor(from, id);
            MusicSync sync = rule != null ? rule.sync : MusicSync.NextBar;
            int phrase = rule != null ? rule.phraseBars : 4;
            float fade = rule != null ? Mathf.Max(0f, rule.crossfade) : 1f;
            double switchAt = _current == null
                ? now + Lead
                : MusicTiming.NextBoundary(now, Anchor(_current), MusicTiming.GridLength(sync, _current.cue.bpm, _current.cue.beatsPerBar, phrase), Lead);

            MusicCue segment = rule != null && !string.IsNullOrEmpty(rule.viaSegment) ? music.FindCue(rule.viaSegment) : null;
            double newAt = switchAt;
            if (segment != null)
            {
                _segment = StartDeck(segment, switchAt, true);
                _segment.fadeInStart = _segment.fadeInEnd = switchAt;
                newAt = switchAt + segment.Length;
            }
            if (rule != null && !string.IsNullOrEmpty(rule.viaStinger)) PlayStingerAt(rule.viaStinger, switchAt);

            Deck next = StartDeck(cue, newAt, !cue.looped);
            next.fadeInStart = newAt;
            next.fadeInEnd = _current == null || segment != null ? newAt : newAt + fade;
            if (_current != null)
            {
                _current.fadeOutStart = switchAt;
                _current.fadeOutEnd = switchAt + fade;
                foreach (AudioSource s in _current.sources)
                {
                    if (s != null && s.clip != null) s.SetScheduledEndTime(switchAt + fade + 0.05);
                }
            }
            _pending = next;
            _pendingState = id;
            return true;
        }

        /// <summary>0..1, smoothed by the project's smoothing time; clamped to the state's range.</summary>
        public void SetIntensity(float value)
        {
            _callSmoothing = -1f;
            _targetIntensity = ClampToState(value);
        }

        /// <summary>0..1 with a custom smoothing time (0 = jump).</summary>
        public void SetIntensity(float value, float smoothingSeconds)
        {
            _callSmoothing = Mathf.Max(0f, smoothingSeconds);
            _targetIntensity = ClampToState(value);
        }

        public void SetParameter(string id, float value)
        {
            if (!_paramTargets.ContainsKey(id))
            {
                Debug.LogWarning("[Music] unknown parameter '" + id + "' — add it in the studio's Music tab.", this);
                return;
            }
            _paramTargets[id] = Mathf.Clamp01(value);
        }

        public float GetParameter(string id) => id == MusicTiming.Intensity ? _intensity : _params.TryGetValue(id, out float v) ? v : 0f;

        /// <summary>Play a stinger on its beat/bar grid.</summary>
        public void TriggerStinger(string id)
        {
            MusicStinger st = music != null ? music.FindStinger(id) : null;
            if (st == null)
            {
                Debug.LogWarning("[Music] unknown stinger '" + id + "'.", this);
                return;
            }
            double now = AudioSettings.dspTime;
            double at = _current == null
                ? now + Lead
                : MusicTiming.NextBoundary(now, Anchor(_current), MusicTiming.GridLength(st.sync, _current.cue.bpm, _current.cue.beatsPerBar, 1), Lead);
            PlayStingerAt(id, at);
        }

        /// <summary>Fade everything out (e.g. on the title screen).</summary>
        public void Stop(float fadeSeconds = 1f)
        {
            double now = AudioSettings.dspTime;
            foreach (Deck d in _decks)
            {
                d.fadeOutStart = Math.Min(d.fadeOutStart, now);
                d.fadeOutEnd = Math.Min(d.fadeOutEnd, now + Mathf.Max(0.01f, fadeSeconds));
            }
            _pending = null;
            _pendingState = "";
            _current = null;
            _state = "";
        }

        // ------------------------------------------------------------------ playback

        float ClampToState(float v)
        {
            MusicState st = music != null ? music.FindState(_pendingState.Length > 0 ? _pendingState : _state) : null;
            v = Mathf.Clamp01(v);
            return st != null ? Mathf.Clamp(v, st.min, st.max) : v;
        }

        static double Anchor(Deck d) => d.start + d.cue.offsetSeconds;

        /// <summary>A newer SetState replaces a transition that has not started yet.</summary>
        void CancelPending()
        {
            if (_pending == null) return;
            double now = AudioSettings.dspTime;
            KillDeck(_pending);
            if (_segment != null) KillDeck(_segment);
            _pending = null;
            _segment = null;
            _pendingState = "";
            if (_current == null) return;
            if (now < _current.fadeOutStart)
            {
                // the old music has not started fading: keep it playing
                _current.fadeOutStart = _current.fadeOutEnd = double.MaxValue;
                foreach (AudioSource s in _current.sources)
                {
                    if (s != null && s.clip != null) s.SetScheduledEndTime(now + 86400.0);
                }
            }
            else
            {
                // already fading out: let it finish; the next state starts right away
                _current = null;
            }
        }

        Deck StartDeck(MusicCue cue, double at, bool oneShot)
        {
            var go = new GameObject("Music · " + cue.cueId);
            go.transform.SetParent(transform, false);
            var d = new Deck { cue = cue, go = go, start = at, oneShot = oneShot, sources = new AudioSource[cue.layers.Count] };
            for (int i = 0; i < cue.layers.Count; i++)
            {
                MusicLayer l = cue.layers[i];
                AudioSource s = go.AddComponent<AudioSource>();
                s.playOnAwake = false;
                s.loop = cue.looped && !oneShot;
                s.spatialBlend = 0f;
                s.priority = 0;
                s.outputAudioMixerGroup = output;
                s.volume = 0f;
                s.clip = l.clip;
                if (l.clip != null) s.PlayScheduled(at);
                d.sources[i] = s;
            }
            _decks.Add(d);
            return d;
        }

        void KillDeck(Deck d)
        {
            if (d.go != null) Destroy(d.go);
            _decks.Remove(d);
            if (_current == d) _current = null;
        }

        void PlayStingerAt(string id, double at)
        {
            MusicStinger st = music.FindStinger(id);
            if (st == null || st.clip == null)
            {
                if (st != null) Debug.LogWarning("[Music] stinger '" + id + "' has no audio yet.", this);
                return;
            }
            var go = new GameObject("Stinger · " + id);
            go.transform.SetParent(transform, false);
            AudioSource s = go.AddComponent<AudioSource>();
            s.playOnAwake = false;
            s.spatialBlend = 0f;
            s.priority = 0;
            s.outputAudioMixerGroup = output;
            s.clip = st.clip;
            s.volume = MusicTiming.DbToGain(st.volumeDb) * masterVolume;
            s.PlayScheduled(at);
            Destroy(go, (float)(at - AudioSettings.dspTime) + st.clip.length + 0.5f);
        }

        static float Crossfade(double now, double a, double b, bool rising)
        {
            if (b <= a) return now >= a ? (rising ? 1f : 0f) : (rising ? 0f : 1f);
            float t = (float)((now - a) / (b - a));
            t = Mathf.Clamp01(t);
            // equal-power crossfade keeps the loudness steady while two cues overlap
            return rising ? MusicTiming.Shape(t, MusicCurve.EqualPower) : MusicTiming.Shape(1f - t, MusicCurve.EqualPower);
        }

        void Update()
        {
            double now = AudioSettings.dspTime;
            float dt = Time.unscaledDeltaTime;
            float tau = _callSmoothing >= 0f ? _callSmoothing : smoothingOverride >= 0f ? smoothingOverride : music != null ? music.intensitySmoothing : 1.5f;
            _intensity = MusicTiming.Smooth(_intensity, _targetIntensity, dt, tau);
            if (music != null)
            {
                foreach (MusicParameter p in music.parameters)
                {
                    if (_paramTargets.TryGetValue(p.id, out float target))
                    {
                        float cur = _params.TryGetValue(p.id, out float c) ? c : p.defaultValue;
                        _params[p.id] = MusicTiming.Smooth(cur, target, dt, p.smoothing);
                    }
                }
            }

            if (_pending != null && now >= _pending.start)
            {
                string from = _state;
                _segment = null;
                _current = _pending;
                _state = _pendingState;
                _pending = null;
                _pendingState = "";
                _lastBeat = -1;
                OnStateChanged?.Invoke(from, _state);
            }

            for (int i = _decks.Count - 1; i >= 0; i--)
            {
                Deck d = _decks[i];
                bool finished = now >= d.fadeOutEnd + 0.1 || (d.oneShot && now > d.start + d.cue.Length + 0.25);
                if (finished)
                {
                    KillDeck(d);
                    continue;
                }
                float env = Crossfade(now, d.fadeInStart, d.fadeInEnd, true) * (now >= d.fadeOutStart ? Crossfade(now, d.fadeOutStart, d.fadeOutEnd, false) : 1f);
                for (int k = 0; k < d.sources.Length; k++)
                {
                    MusicLayer l = d.cue.layers[k];
                    float x = l.parameter == MusicTiming.Intensity || string.IsNullOrEmpty(l.parameter) ? _intensity : GetParameter(l.parameter);
                    if (d.sources[k] != null) d.sources[k].volume = env * MusicTiming.Envelope(l, x) * MusicTiming.DbToGain(l.volumeDb) * masterVolume;
                }
            }

            if (_current != null)
            {
                double e = now - Anchor(_current);
                if (e >= 0.0)
                {
                    long beat = (long)Math.Floor(e / _current.cue.BeatLength);
                    if (beat != _lastBeat)
                    {
                        _lastBeat = beat;
                        int bpb = Mathf.Max(1, _current.cue.beatsPerBar);
                        int inBar = (int)(beat % bpb);
                        OnBeat?.Invoke(inBar);
                        if (inBar == 0) OnBar?.Invoke((int)(beat / bpb));
                    }
                }
            }
        }

        // ------------------------------------------------------------------ studio

        static string Q(string s) => "\"" + (s ?? "").Replace("\\", "\\\\").Replace("\"", "\\\"") + "\"";

        static string N(double v) => v.ToString("0.###", CultureInfo.InvariantCulture);

        /// <summary>Live status for the studio's Music tab (bridge <c>music_live</c>).</summary>
        public string StatusJson()
        {
            double now = AudioSettings.dspTime;
            var sb = new StringBuilder("{");
            sb.Append("\"set\":").Append(Q(music != null ? music.setName : ""));
            sb.Append(",\"state\":").Append(Q(_state));
            sb.Append(",\"cue\":").Append(Q(_current != null ? _current.cue.cueId : ""));
            sb.Append(",\"pendingState\":").Append(Q(_pendingState));
            sb.Append(",\"switchIn\":").Append(N(_pending != null ? Math.Max(0.0, _pending.start - now) : 0.0));
            sb.Append(",\"intensity\":").Append(N(_intensity));
            sb.Append(",\"targetIntensity\":").Append(N(_targetIntensity));
            int bar = 0, beat = 0;
            if (_current != null && _lastBeat >= 0)
            {
                int bpb = Mathf.Max(1, _current.cue.beatsPerBar);
                bar = (int)(_lastBeat / bpb);
                beat = (int)(_lastBeat % bpb);
                if (_current.cue.looped && _current.cue.bars > 0) bar %= _current.cue.bars;
            }
            sb.Append(",\"bar\":").Append(bar).Append(",\"beat\":").Append(beat);
            sb.Append(",\"bpm\":").Append(N(_current != null ? _current.cue.bpm : 0f));
            sb.Append(",\"layers\":[");
            if (_current != null)
            {
                for (int k = 0; k < _current.sources.Length; k++)
                {
                    if (k > 0) sb.Append(',');
                    float v = _current.sources[k] != null ? _current.sources[k].volume : 0f;
                    sb.Append("{\"id\":").Append(Q(_current.cue.layers[k].id)).Append(",\"volume\":").Append(N(v)).Append('}');
                }
            }
            sb.Append("]}");
            return sb.ToString();
        }
    }
}
