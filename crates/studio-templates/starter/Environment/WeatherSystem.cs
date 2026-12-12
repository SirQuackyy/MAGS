using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.Environment
{
    /// <summary>
    /// Weather states with smooth blends: particles around the camera (rain/snow prefabs from the
    /// profile), extra fog, wind (a WindZone when assigned), sun dimming (read by
    /// <see cref="TimeOfDay"/>), the global shader float <c>_StudioWetness</c> and ambient loops.
    /// Changes come from the profile's schedule (clock hours), random weather, or
    /// <see cref="SetWeather"/>; each change raises <see cref="WeatherChanged"/>.
    /// </summary>
    [AddComponentMenu("Game/Environment/Weather System")]
    [DefaultExecutionOrder(-60)]
    public sealed class WeatherSystem : MonoBehaviour
    {
        public EnvironmentProfile profile;
        public TimeOfDay timeOfDay;
        [Tooltip("Weather particles follow this transform (the main camera when empty).")]
        public Transform followTarget;
        [Tooltip("Height of the particle emitter above the follow target.")]
        public float particleHeight = 12f;
        public WindZone windZone;
        [Tooltip("WindZone.windMain = wind (m/s) × this.")]
        public float windZoneScale = 0.2f;

        public event Action<string, string> WeatherChanged;

        static readonly List<WeatherSystem> s_all = new List<WeatherSystem>();
        public static WeatherSystem Main => s_all.Count > 0 ? s_all[0] : null;

        public string Current => _to;
        public string Previous => _from;
        public float Blend { get; private set; } = 1f;
        public bool Frozen { get; private set; }
        public float LightDim { get; private set; }
        public float FogAdd { get; private set; }
        public float Wind { get; private set; }
        public float Wetness { get; private set; }

        static readonly int WetnessId = Shader.PropertyToID("_StudioWetness");

        sealed class Instance
        {
            public GameObject root;
            public ParticleSystem[] systems;
            public float[] baseRates;
            public AudioSource audio;
        }

        readonly Dictionary<string, Instance> _instances = new Dictionary<string, Instance>();
        string _from;
        string _to;
        float _blendElapsed;
        float _blendSeconds;
        float _lastHour = -1f;
        float _nextRandom;
        Transform _anchor;

        void OnEnable()
        {
            if (!s_all.Contains(this)) s_all.Add(this);
        }

        void OnDisable()
        {
            s_all.Remove(this);
        }

        void Start()
        {
            if (timeOfDay == null) timeOfDay = GetComponent<TimeOfDay>();
            if (profile == null && timeOfDay != null) profile = timeOfDay.profile;
            if (profile == null) return;
            var anchor = new GameObject("WeatherParticles");
            anchor.transform.SetParent(transform, false);
            _anchor = anchor.transform;
            if (profile.weather != null)
            {
                foreach (WeatherState s in profile.weather)
                {
                    if (s != null) _instances[s.id] = Spawn(s);
                }
            }
            string start = profile.initialWeather;
            if (Application.isBatchMode && profile.freezeInBatchMode) start = profile.frozenWeather;
            _from = start;
            _to = start;
            Blend = 1f;
            if (Application.isBatchMode && profile.freezeInBatchMode) Frozen = true;
            ScheduleRandom();
            _lastHour = timeOfDay != null ? timeOfDay.hour : -1f;
            ApplyMix();
        }

        Instance Spawn(WeatherState s)
        {
            var inst = new Instance();
            if (s.particles != null)
            {
                inst.root = Instantiate(s.particles, _anchor);
                inst.root.name = "Weather_" + s.id;
                inst.systems = inst.root.GetComponentsInChildren<ParticleSystem>(true);
                inst.baseRates = new float[inst.systems.Length];
                for (int i = 0; i < inst.systems.Length; i++)
                {
                    inst.baseRates[i] = inst.systems[i].emission.rateOverTimeMultiplier;
                    inst.systems[i].Stop(true, ParticleSystemStopBehavior.StopEmittingAndClear);
                }
            }
            if (s.ambientLoop != null)
            {
                inst.audio = gameObject.AddComponent<AudioSource>();
                inst.audio.clip = s.ambientLoop;
                inst.audio.loop = true;
                inst.audio.playOnAwake = false;
                inst.audio.spatialBlend = 0f;
                inst.audio.volume = 0f;
            }
            return inst;
        }

        /// <summary>Blend to a weather state; <paramref name="seconds"/> &lt; 0 uses the profile's transition time.</summary>
        public bool SetWeather(string id, float seconds = -1f)
        {
            if (profile == null || profile.FindWeather(id) == null) return false;
            if (id == _to && Blend >= 1f) return true;
            string from = _to;
            _from = Blend >= 0.5f ? _to : _from;
            _to = id;
            _blendSeconds = seconds >= 0f ? seconds : profile.TransitionSeconds(_from, _to);
            _blendElapsed = 0f;
            Blend = _blendSeconds <= 0f ? 1f : 0f;
            WeatherChanged?.Invoke(from, id);
            ApplyMix();
            return true;
        }

        /// <summary>Switch at once and stop schedule / random changes (golden images).</summary>
        public void Freeze(string id)
        {
            Frozen = true;
            SetWeather(id, 0f);
        }

        public void Unfreeze()
        {
            Frozen = false;
            ScheduleRandom();
        }

        void ScheduleRandom()
        {
            if (profile == null || !profile.randomWeather) return;
            float lo = Mathf.Max(0.1f, profile.randomMinMinutes);
            float hi = Mathf.Max(lo, profile.randomMaxMinutes);
            _nextRandom = Time.time + UnityEngine.Random.Range(lo, hi) * 60f;
        }

        string PickRandom()
        {
            if (profile.randomChances == null || profile.randomChances.Length == 0) return null;
            float total = 0f;
            foreach (WeatherChance c in profile.randomChances)
            {
                if (c != null && c.weight > 0f && profile.FindWeather(c.state) != null) total += c.weight;
            }
            if (total <= 0f) return null;
            float r = UnityEngine.Random.value * total;
            foreach (WeatherChance c in profile.randomChances)
            {
                if (c == null || c.weight <= 0f || profile.FindWeather(c.state) == null) continue;
                if (r < c.weight) return c.state;
                r -= c.weight;
            }
            return null;
        }

        void Update()
        {
            if (profile == null) return;
            if (!Frozen)
            {
                if (timeOfDay != null && profile.schedule != null)
                {
                    float now = timeOfDay.hour;
                    if (_lastHour >= 0f)
                    {
                        foreach (ScheduledWeather s in profile.schedule)
                        {
                            if (s != null && EnvironmentMath.Crossed(_lastHour, now, s.hour)) SetWeather(s.state);
                        }
                    }
                    _lastHour = now;
                }
                if (profile.randomWeather && Time.time >= _nextRandom)
                {
                    string next = PickRandom();
                    if (next != null && next != _to) SetWeather(next);
                    ScheduleRandom();
                }
            }
            if (Blend < 1f)
            {
                _blendElapsed += Time.deltaTime;
                Blend = EnvironmentMath.BlendFactor(_blendElapsed, _blendSeconds);
            }
            ApplyMix();
        }

        void LateUpdate()
        {
            if (_anchor == null) return;
            Transform follow = followTarget;
            if (follow == null && Camera.main != null) follow = Camera.main.transform;
            if (follow != null) _anchor.position = follow.position + Vector3.up * particleHeight;
        }

        void ApplyMix()
        {
            WeatherState a = profile.FindWeather(_from);
            WeatherState b = profile.FindWeather(_to);
            if (b == null) return;
            if (a == null) a = b;
            float f = Blend;
            LightDim = Mathf.Lerp(a.lightDim, b.lightDim, f);
            FogAdd = Mathf.Lerp(a.fogDensityAdd, b.fogDensityAdd, f);
            Wind = Mathf.Lerp(a.wind, b.wind, f);
            Wetness = Mathf.Lerp(a.wetness, b.wetness, f);
            Shader.SetGlobalFloat(WetnessId, Wetness);
            if (windZone != null) windZone.windMain = Wind * windZoneScale;
            foreach (KeyValuePair<string, Instance> kv in _instances)
            {
                WeatherState s = profile.FindWeather(kv.Key);
                if (s == null) continue;
                float w = kv.Key == _to ? f : (kv.Key == _from ? 1f - f : 0f);
                if (_from == _to && kv.Key == _to) w = 1f;
                Drive(kv.Value, s, w);
            }
        }

        static void Drive(Instance inst, WeatherState s, float weight)
        {
            if (inst.systems != null)
            {
                for (int i = 0; i < inst.systems.Length; i++)
                {
                    ParticleSystem ps = inst.systems[i];
                    ParticleSystem.EmissionModule em = ps.emission;
                    em.rateOverTimeMultiplier = inst.baseRates[i] * s.particleRate * weight;
                    if (weight > 0.001f && !ps.isPlaying) ps.Play(false);
                    else if (weight <= 0.001f && ps.isPlaying) ps.Stop(false, ParticleSystemStopBehavior.StopEmitting);
                }
            }
            if (inst.audio != null)
            {
                inst.audio.volume = s.ambientVolume * weight;
                if (weight > 0.001f && !inst.audio.isPlaying) inst.audio.Play();
                else if (weight <= 0.001f && inst.audio.isPlaying) inst.audio.Stop();
            }
        }
    }
}
