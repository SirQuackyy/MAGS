using System;
using System.Collections.Generic;
using Studio.Tweaks;
using UnityEngine;
using UnityEngine.Rendering;

namespace Game.Starter.Environment
{
    /// <summary>
    /// Day/night cycle: moves the sun (and an optional moon) by latitude and season, blends the
    /// profile's colour keys, drives ambient light, fog and the skybox, and raises
    /// <see cref="HourChanged"/> / <see cref="PhaseChanged"/>. Weather (a <see cref="WeatherSystem"/>)
    /// dims the sun and thickens the fog. In batch mode (golden-image tests) it freezes at the
    /// profile's frozen hour when <c>freezeInBatchMode</c> is on.
    /// </summary>
    [AddComponentMenu("Game/Environment/Time Of Day")]
    [DefaultExecutionOrder(-50)]
    public sealed class TimeOfDay : MonoBehaviour
    {
        public EnvironmentProfile profile;
        [Tooltip("Directional light used as the sun (RenderSettings.sun when empty).")]
        public Light sun;
        [Tooltip("Optional directional light for the moon (rotated opposite the sun).")]
        public Light moon;
        [Tweakable(0f, 24f, 0.05f, "Time", Label = "Hour")] public float hour = 9f;
        [Tweakable(0f, 20f, 0.1f, "Time", Label = "Time scale")] public float timeScale = 1f;
        public bool paused;
        public bool applyAmbient = true;
        public bool applyFog = true;
        public bool applySkybox = true;

        public event Action<int> HourChanged;
        public event Action<string> PhaseChanged;

        static readonly List<TimeOfDay> s_all = new List<TimeOfDay>();
        public static TimeOfDay Main => s_all.Count > 0 ? s_all[0] : null;

        public string Phase { get; private set; }
        public bool Frozen { get; private set; }
        public DaySample Current { get; private set; }
        public float SunElevation { get; private set; }

        int _lastHour = -1;
        bool _started;
        Material _skyInstance;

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
            if (profile != null && !_started)
            {
                hour = EnvironmentMath.WrapHour(profile.startHour);
                if (Application.isBatchMode && profile.freezeInBatchMode) Freeze(profile.frozenHour);
            }
            _started = true;
            if (sun == null) sun = RenderSettings.sun;
            if (applySkybox && RenderSettings.skybox != null && Application.isPlaying)
            {
                // work on a copy so play sessions never change the skybox asset
                _skyInstance = new Material(RenderSettings.skybox);
                RenderSettings.skybox = _skyInstance;
            }
            Apply();
        }

        void OnDestroy()
        {
            if (_skyInstance != null) Destroy(_skyInstance);
        }

        void Update()
        {
            if (profile == null) return;
            if (!paused && !Frozen)
            {
                float secondsPerDay = Mathf.Max(0.01f, profile.dayLengthMinutes * 60f);
                hour = EnvironmentMath.WrapHour(hour + Time.deltaTime * 24f / secondsPerDay * timeScale);
            }
            Apply();
        }

        /// <summary>Jump to an hour (0..24) and apply it at once.</summary>
        public void SetTime(float newHour)
        {
            hour = EnvironmentMath.WrapHour(newHour);
            Apply();
        }

        /// <summary>Stop the clock at an hour (golden images, cutscenes).</summary>
        public void Freeze(float atHour)
        {
            Frozen = true;
            SetTime(atHour);
        }

        public void Unfreeze()
        {
            Frozen = false;
        }

        /// <summary>Apply the current hour to the sun, moon, ambient, fog and skybox.</summary>
        public void Apply()
        {
            if (profile == null || profile.keys == null || profile.keys.Length == 0) return;
            DaySample s = EnvironmentMath.EvaluateDay(profile.keys, hour);
            Current = s;
            WeatherSystem weather = WeatherSystem.Main;
            float dim = weather != null ? weather.LightDim : 0f;
            float fogAdd = weather != null ? weather.FogAdd : 0f;

            Vector3 euler = EnvironmentMath.SunLightEuler(hour, profile.latitude, profile.declination, profile.northOffset);
            SunElevation = euler.x;
            Light sunLight = sun != null ? sun : RenderSettings.sun;
            if (sunLight != null)
            {
                sunLight.transform.rotation = Quaternion.Euler(euler);
                sunLight.color = s.sunColor;
                sunLight.intensity = Mathf.Max(0f, s.sunIntensity * (1f - dim));
            }
            if (moon != null)
            {
                bool show = profile.moon;
                moon.transform.rotation = Quaternion.LookRotation(-(Quaternion.Euler(euler) * Vector3.forward));
                float belowHorizon = Mathf.Clamp01(-Mathf.Sin(euler.x * Mathf.Deg2Rad) * 4f);
                moon.color = profile.moonColor;
                moon.intensity = show ? profile.moonIntensity * belowHorizon * (1f - dim * 0.5f) : 0f;
                moon.enabled = moon.intensity > 0.001f;
            }
            if (applyAmbient)
            {
                RenderSettings.ambientMode = AmbientMode.Trilight;
                RenderSettings.ambientSkyColor = s.ambientSky;
                RenderSettings.ambientEquatorColor = s.ambientEquator;
                RenderSettings.ambientGroundColor = s.ambientGround;
            }
            if (applyFog)
            {
                float density = s.fogDensity + fogAdd;
                RenderSettings.fog = density > 0f;
                RenderSettings.fogMode = FogMode.ExponentialSquared;
                RenderSettings.fogColor = s.fogColor;
                RenderSettings.fogDensity = density;
            }
            // skybox only on the play-mode copy: Edit Mode previews never modify the skybox asset
            if (applySkybox && Application.isPlaying && _skyInstance != null && RenderSettings.skybox == _skyInstance)
            {
                Material sky = RenderSettings.skybox;
                if (sky.HasProperty("_Exposure")) sky.SetFloat("_Exposure", s.skyExposure * (1f - dim * 0.5f));
                if (sky.HasProperty("_SkyTint")) sky.SetColor("_SkyTint", s.skyTint);
                else if (sky.HasProperty("_Tint")) sky.SetColor("_Tint", s.skyTint);
            }
            Shader.SetGlobalFloat("_StudioTimeOfDay", hour / 24f);

            int whole = Mathf.FloorToInt(hour);
            if (whole != _lastHour)
            {
                _lastHour = whole;
                if (Application.isPlaying) HourChanged?.Invoke(whole);
            }
            string phase = EnvironmentMath.PhaseAt(profile.phases, hour);
            if (phase != Phase)
            {
                Phase = phase;
                if (Application.isPlaying && phase != null) PhaseChanged?.Invoke(phase);
            }
        }
    }
}
