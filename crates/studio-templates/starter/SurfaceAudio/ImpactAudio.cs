using System.Collections.Generic;
using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.SurfaceAudio
{
    /// <summary>
    /// Collision sounds for physics objects: the relative velocity sets volume / pitch and picks
    /// light or heavy clips of the surface that was hit (this object's own SurfaceType is used
    /// when the other collider matches nothing). A cool-down per object and the global voice
    /// limit keep pile-ups quiet.
    /// </summary>
    [RequireComponent(typeof(Collider))]
    public sealed class ImpactAudio : MonoBehaviour
    {
        public SurfaceAudioMap map;
        [SerializeField, Tweakable(0f, 2f, 0.05f, "Impacts")] float volumeScale = 1f;

        readonly Dictionary<string, NoRepeatPicker> _pickers = new Dictionary<string, NoRepeatPicker>();
        float _nextAllowed;
        SurfaceType _own;

        void Awake()
        {
            _own = GetComponent<SurfaceType>();
        }

        void OnCollisionEnter(Collision c)
        {
            if (map == null || Time.time < _nextAllowed) return;
            float rel = c.relativeVelocity.magnitude;
            if (!SurfaceAudioCurves.ImpactResponse(rel, map.settings, out float volume, out float pitch, out bool heavy)) return;
            Vector3 point = c.contactCount > 0 ? c.GetContact(0).point : transform.position;
            SurfaceDefinition surface = SurfaceDetector.Detect(map, c.collider, point);
            if ((surface == null || surface == map.DefaultSurface) && _own != null) surface = map.Find(_own.surfaceId) ?? surface;
            if (surface == null) return;
            SurfaceEventClips set = surface.Find(heavy ? SurfaceEvents.ImpactHeavy : SurfaceEvents.ImpactLight);
            if ((set == null || set.audioClips == null || set.audioClips.Length == 0) && heavy) set = surface.Find(SurfaceEvents.ImpactLight);
            if (set == null || set.audioClips == null || set.audioClips.Length == 0) return;
            string key = surface.id + "/" + set.kind;
            if (!_pickers.TryGetValue(key, out NoRepeatPicker picker))
            {
                picker = new NoRepeatPicker((uint)(key.GetHashCode() ^ GetInstanceHash()));
                _pickers[key] = picker;
            }
            AudioClip clip = set.audioClips[picker.Pick(set.audioClips.Length)];
            float v = volume * SurfaceAudioCurves.RandomIn(set.volume, 1f) * volumeScale;
            float p = pitch * SurfaceAudioCurves.RandomIn(set.pitch, 1f);
            SurfaceAudioVoices.Play(clip, point, v, p, map.settings.maxVoices);
            _nextAllowed = Time.time + map.settings.impactCooldownMs / 1000f;
        }

        int GetInstanceHash()
        {
            // name + position keeps seeds different per object without obsolete instance-id APIs
            return (name.GetHashCode() * 397) ^ transform.position.GetHashCode();
        }
    }
}
