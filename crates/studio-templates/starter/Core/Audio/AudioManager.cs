using System.Collections;
using UnityEngine;

namespace Game.Starter
{
    /// <summary>
    /// Pooled one-shot SFX (2D or positional), crossfading music and persistent volume settings
    /// (master / music / sfx in PlayerPrefs). Survives scene loads. Put one in your first scene,
    /// or call <see cref="EnsureExists"/>.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class AudioManager : MonoBehaviour
    {
        public enum Channel
        {
            Master,
            Music,
            Sfx,
        }

        const string PrefPrefix = "starter.audio.";

        [SerializeField, Range(4, 64)] int sfxVoices = 16;
        [SerializeField, Min(0f)] float defaultMusicFade = 1.0f;
        [SerializeField, Range(0f, 0.5f)] float defaultPitchJitter = 0.05f;

        public static AudioManager Instance { get; private set; }

        AudioSource[] _voices;
        int _nextVoice;
        AudioSource _musicA, _musicB;
        float _levelA, _levelB;
        bool _aIsCurrent = true;
        Coroutine _fade;
        float _master = 1f, _music = 0.8f, _sfx = 1f;

        public static AudioManager EnsureExists()
        {
            if (Instance != null) return Instance;
            var go = new GameObject("AudioManager");
            return go.AddComponent<AudioManager>();
        }

        void Awake()
        {
            if (Instance != null && Instance != this)
            {
                Destroy(gameObject);
                return;
            }
            Instance = this;
            if (transform.parent == null) DontDestroyOnLoad(gameObject);
            _voices = new AudioSource[sfxVoices];
            for (int i = 0; i < _voices.Length; i++) _voices[i] = NewSource("Sfx" + i, false);
            _musicA = NewSource("MusicA", true);
            _musicB = NewSource("MusicB", true);
            _master = PlayerPrefs.GetFloat(PrefPrefix + "master", 1f);
            _music = PlayerPrefs.GetFloat(PrefPrefix + "music", 0.8f);
            _sfx = PlayerPrefs.GetFloat(PrefPrefix + "sfx", 1f);
            ApplyVolumes();
        }

        void OnDestroy()
        {
            if (Instance == this) Instance = null;
        }

        AudioSource NewSource(string name, bool loop)
        {
            var child = new GameObject(name);
            child.transform.SetParent(transform, false);
            var s = child.AddComponent<AudioSource>();
            s.playOnAwake = false;
            s.loop = loop;
            return s;
        }

        // ------------------------------------------------------------------ SFX

        /// <summary>Non-positional one-shot (UI, player feedback).</summary>
        public void PlaySfx(AudioClip clip, float volume = 1f, float pitchJitter = -1f)
        {
            if (clip == null) return;
            AudioSource v = NextVoice();
            v.spatialBlend = 0f;
            v.transform.localPosition = Vector3.zero;
            Play(v, clip, volume, pitchJitter);
        }

        /// <summary>3D one-shot at a world position.</summary>
        public void PlaySfxAt(AudioClip clip, Vector3 position, float volume = 1f, float pitchJitter = -1f)
        {
            if (clip == null) return;
            AudioSource v = NextVoice();
            v.spatialBlend = 1f;
            v.transform.position = position;
            Play(v, clip, volume, pitchJitter);
        }

        void Play(AudioSource v, AudioClip clip, float volume, float pitchJitter)
        {
            float j = pitchJitter < 0f ? defaultPitchJitter : pitchJitter;
            v.clip = clip;
            v.volume = Mathf.Clamp01(volume) * _sfx;
            v.pitch = 1f + Random.Range(-j, j);
            v.Play();
        }

        AudioSource NextVoice()
        {
            // Prefer an idle voice; otherwise steal round-robin.
            for (int i = 0; i < _voices.Length; i++)
            {
                AudioSource v = _voices[(_nextVoice + i) % _voices.Length];
                if (!v.isPlaying)
                {
                    _nextVoice = (_nextVoice + i + 1) % _voices.Length;
                    return v;
                }
            }
            AudioSource stolen = _voices[_nextVoice];
            _nextVoice = (_nextVoice + 1) % _voices.Length;
            return stolen;
        }

        // ------------------------------------------------------------------ music

        public AudioClip CurrentMusic => (_aIsCurrent ? _musicA : _musicB).clip;

        /// <summary>Crossfades to <paramref name="clip"/> (no-op if it is already playing).</summary>
        public void PlayMusic(AudioClip clip, float fadeSeconds = -1f, bool loop = true)
        {
            AudioSource current = _aIsCurrent ? _musicA : _musicB;
            if (clip != null && current.clip == clip && current.isPlaying) return;
            AudioSource next = _aIsCurrent ? _musicB : _musicA;
            next.clip = clip;
            next.loop = loop;
            if (clip != null) next.Play();
            _aIsCurrent = !_aIsCurrent;
            StartFade(fadeSeconds < 0f ? defaultMusicFade : fadeSeconds);
        }

        public void StopMusic(float fadeSeconds = -1f)
        {
            PlayMusic(null, fadeSeconds);
        }

        void StartFade(float seconds)
        {
            if (_fade != null) StopCoroutine(_fade);
            _fade = StartCoroutine(Fade(seconds));
        }

        IEnumerator Fade(float seconds)
        {
            float targetA = _aIsCurrent && _musicA.clip != null ? 1f : 0f;
            float targetB = !_aIsCurrent && _musicB.clip != null ? 1f : 0f;
            float startA = _levelA, startB = _levelB;
            float t = 0f;
            while (t < seconds)
            {
                t += Time.unscaledDeltaTime;
                float k = Mathf.SmoothStep(0f, 1f, t / seconds);
                _levelA = Mathf.Lerp(startA, targetA, k);
                _levelB = Mathf.Lerp(startB, targetB, k);
                ApplyVolumes();
                yield return null;
            }
            _levelA = targetA;
            _levelB = targetB;
            ApplyVolumes();
            if (targetA == 0f) _musicA.Stop();
            if (targetB == 0f) _musicB.Stop();
            _fade = null;
        }

        // ------------------------------------------------------------------ volumes

        public float GetVolume(Channel channel)
        {
            switch (channel)
            {
                case Channel.Music: return _music;
                case Channel.Sfx: return _sfx;
                default: return _master;
            }
        }

        /// <summary>Sets and persists a channel volume (0..1).</summary>
        public void SetVolume(Channel channel, float value)
        {
            value = Mathf.Clamp01(value);
            switch (channel)
            {
                case Channel.Music:
                    _music = value;
                    PlayerPrefs.SetFloat(PrefPrefix + "music", value);
                    break;
                case Channel.Sfx:
                    _sfx = value;
                    PlayerPrefs.SetFloat(PrefPrefix + "sfx", value);
                    break;
                default:
                    _master = value;
                    PlayerPrefs.SetFloat(PrefPrefix + "master", value);
                    break;
            }
            ApplyVolumes();
        }

        /// <summary>Writes volume prefs to disk (PlayerPrefs also saves on quit).</summary>
        public void SaveSettings()
        {
            PlayerPrefs.Save();
        }

        void ApplyVolumes()
        {
            AudioListener.volume = _master;
            if (_musicA != null) _musicA.volume = _levelA * _music;
            if (_musicB != null) _musicB.volume = _levelB * _music;
        }
    }
}
