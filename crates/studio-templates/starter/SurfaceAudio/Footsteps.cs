using System.Collections.Generic;
using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.SurfaceAudio
{
    /// <summary>
    /// Surface-aware footsteps and landings. Steps come from animation events (add an event that
    /// calls <c>Footstep</c>, string parameter "left"/"right" optional) or from distance travelled
    /// (every <see cref="SurfaceAudioSettings.strideM"/> metres while grounded). Volume scales with
    /// horizontal speed; landings after <see cref="minAirTime"/> seconds airborne play the
    /// surface's land clips.
    /// </summary>
    public sealed class Footsteps : MonoBehaviour
    {
        public enum StepSource { AnimationEvents, DistanceTravelled }

        public SurfaceAudioMap map;
        public StepSource source = StepSource.DistanceTravelled;
        [Tooltip("Optional foot transforms: steps play at the foot that touched down.")]
        public Transform leftFoot;
        public Transform rightFoot;
        [Tooltip("Ground probe length below the feet / this transform.")]
        public float probeLength = 0.6f;
        public LayerMask groundMask = ~0;
        [SerializeField, Tweakable(0f, 2f, 0.05f, "Footsteps")] float volumeScale = 1f;
        [SerializeField, Tweakable(0.05f, 1f, 0.05f, "Footsteps")] float minAirTime = 0.25f;

        readonly Dictionary<string, NoRepeatPicker> _pickers = new Dictionary<string, NoRepeatPicker>();
        Vector3 _lastPos;
        float _travel;
        float _speed;
        float _airTime;
        bool _grounded = true;
        bool _leftNext = true;

        void OnEnable()
        {
            _lastPos = transform.position;
        }

        void Update()
        {
            Vector3 p = transform.position;
            Vector3 d = p - _lastPos;
            d.y = 0f;
            float dt = Mathf.Max(Time.deltaTime, 1e-5f);
            _speed = Mathf.Lerp(_speed, d.magnitude / dt, 0.25f);
            _lastPos = p;

            bool grounded = Probe(transform.position, out _);
            if (!grounded)
            {
                _airTime += Time.deltaTime;
            }
            else
            {
                if (!_grounded && _airTime >= minAirTime) Land();
                _airTime = 0f;
            }
            _grounded = grounded;

            if (source == StepSource.DistanceTravelled && grounded && map != null)
            {
                _travel += d.magnitude;
                float stride = Mathf.Max(0.1f, map.settings.strideM);
                if (_travel >= stride)
                {
                    _travel -= stride;
                    Footstep(_leftNext ? "left" : "right");
                }
            }
        }

        bool Probe(Vector3 from, out RaycastHit hit)
        {
            return Physics.Raycast(from + Vector3.up * 0.1f, Vector3.down, out hit, probeLength + 0.1f, groundMask, QueryTriggerInteraction.Ignore);
        }

        /// <summary>Animation event / manual call. <paramref name="foot"/>: "left", "right" or empty (alternate).</summary>
        public void Footstep(string foot)
        {
            bool left = foot == "left" || (foot != "right" && _leftNext);
            _leftNext = !left;
            Transform f = left ? leftFoot : rightFoot;
            Vector3 origin = f != null ? f.position : transform.position;
            float vol = map != null ? SurfaceAudioCurves.FootstepVolume(Mathf.Max(_speed, 0.01f), map.settings) : 1f;
            Play(origin, SurfaceEvents.Footstep, vol);
        }

        /// <summary>Call from your controller when landing (also auto-detected from the ground probe).</summary>
        public void Land()
        {
            Play(transform.position, SurfaceEvents.Land, 1f);
        }

        void Play(Vector3 origin, string kind, float speedVolume)
        {
            if (map == null) return;
            SurfaceDefinition surface = Probe(origin, out RaycastHit hit) ? SurfaceDetector.Detect(map, hit.collider, hit.point) : map.DefaultSurface;
            if (surface == null) return;
            SurfaceEventClips set = surface.Find(kind);
            if (set == null || set.audioClips == null || set.audioClips.Length == 0) return;
            string key = surface.id + "/" + kind;
            if (!_pickers.TryGetValue(key, out NoRepeatPicker picker))
            {
                picker = new NoRepeatPicker((uint)key.GetHashCode());
                _pickers[key] = picker;
            }
            AudioClip clip = set.audioClips[picker.Pick(set.audioClips.Length)];
            float volume = SurfaceAudioCurves.RandomIn(set.volume, 1f) * speedVolume * volumeScale;
            float pitch = SurfaceAudioCurves.RandomIn(set.pitch, 1f);
            Vector3 at = hit.collider != null ? hit.point : origin;
            SurfaceAudioVoices.Play(clip, at, volume, pitch, map.settings.maxVoices);
        }
    }
}
