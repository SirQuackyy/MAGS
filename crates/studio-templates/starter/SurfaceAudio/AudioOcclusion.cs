using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.SurfaceAudio
{
    /// <summary>
    /// Simple occlusion: a few raycasts per second from the listener to this source; when geometry
    /// blocks the line the source is low-passed and quieter. Smoothed so it never clicks.
    /// </summary>
    [RequireComponent(typeof(AudioSource))]
    public sealed class AudioOcclusion : MonoBehaviour
    {
        [Tooltip("Optional: takes rate / cutoff / volume from the map's settings.")]
        public SurfaceAudioMap map;
        [SerializeField, Tweakable(0f, 30f, 1f, "Occlusion")] float rateHz = 8f;
        [SerializeField, Tweakable(200f, 8000f, 100f, "Occlusion")] float occludedCutoffHz = 1200f;
        [SerializeField, Tweakable(0f, 1f, 0.05f, "Occlusion")] float occludedVolume = 0.6f;
        [SerializeField, Tweakable(1f, 30f, 1f, "Occlusion")] float smoothing = 10f;
        public LayerMask occluders = ~0;

        AudioSource _source;
        AudioLowPassFilter _lowPass;
        Transform _listener;
        float _baseVolume;
        float _timer;
        float _nextListenerSearch;
        bool _occluded;

        void Awake()
        {
            _source = GetComponent<AudioSource>();
            _lowPass = GetComponent<AudioLowPassFilter>();
            if (_lowPass == null) _lowPass = gameObject.AddComponent<AudioLowPassFilter>();
            _lowPass.cutoffFrequency = 22000f;
            _baseVolume = _source.volume;
            if (map != null)
            {
                rateHz = map.settings.occlusionRateHz;
                occludedCutoffHz = map.settings.occlusionCutoffHz;
                occludedVolume = map.settings.occlusionVolume;
            }
        }

        void FindListener()
        {
            if (_listener != null || Time.unscaledTime < _nextListenerSearch) return;
            _nextListenerSearch = Time.unscaledTime + 2f;
#if UNITY_2023_1_OR_NEWER
            AudioListener l = Object.FindAnyObjectByType<AudioListener>();
#else
            AudioListener l = Object.FindObjectOfType<AudioListener>();
#endif
            if (l != null) _listener = l.transform;
        }

        void Update()
        {
            if (rateHz <= 0f)
            {
                _occluded = false;
            }
            else
            {
                _timer -= Time.unscaledDeltaTime;
                if (_timer <= 0f)
                {
                    _timer = 1f / rateHz;
                    FindListener();
                    _occluded = _listener != null && Blocked(_listener.position, transform.position);
                }
            }
            float k = 1f - Mathf.Exp(-smoothing * Time.unscaledDeltaTime);
            float cutoff = _occluded ? occludedCutoffHz : 22000f;
            float vol = _occluded ? _baseVolume * occludedVolume : _baseVolume;
            _lowPass.cutoffFrequency = Mathf.Lerp(_lowPass.cutoffFrequency, cutoff, k);
            _source.volume = Mathf.Lerp(_source.volume, vol, k);
        }

        bool Blocked(Vector3 from, Vector3 to)
        {
            if (!Physics.Linecast(from, to, out RaycastHit hit, occluders, QueryTriggerInteraction.Ignore)) return false;
            // the source's own collider (or a child) does not occlude it
            return !hit.collider.transform.IsChildOf(transform);
        }
    }
}
