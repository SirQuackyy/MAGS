using System;
using Studio.Tweaks;
using UnityEngine;

namespace Game.Starter.Environment
{
    /// <summary>Lighting at one hour of the day.</summary>
    [Serializable]
    public struct DayKey
    {
        public float hour;
        public Color sunColor;
        public float sunIntensity;
        public Color ambientSky;
        public Color ambientEquator;
        public Color ambientGround;
        public Color fogColor;
        public float fogDensity;
        public float skyExposure;
        public Color skyTint;

        public DaySample ToSample()
        {
            return new DaySample
            {
                sunColor = sunColor,
                sunIntensity = sunIntensity,
                ambientSky = ambientSky,
                ambientEquator = ambientEquator,
                ambientGround = ambientGround,
                fogColor = fogColor,
                fogDensity = fogDensity,
                skyExposure = skyExposure,
                skyTint = skyTint,
            };
        }
    }

    /// <summary>A named part of the day (dawn, day, dusk, night…) raised as TimeOfDay.PhaseChanged.</summary>
    [Serializable]
    public sealed class DayPhase
    {
        public string name = "day";
        public float startHour = 8f;
    }

    /// <summary>One weather state. Particles / ambient loop are assigned by the studio's environment_build.</summary>
    [Serializable]
    public sealed class WeatherState
    {
        public string id = "clear";
        public string label = "Clear";
        [Tooltip("Particle prefab instantiated around the camera (rain, snow…).")]
        public GameObject particles;
        [Tweakable(0f, 4f, 0.05f, "Weather", Label = "Particle rate ×")] public float particleRate = 1f;
        [Tweakable(0f, 0.5f, 0.001f, "Weather", Label = "Fog density +")] public float fogDensityAdd;
        [Tweakable(0f, 60f, 0.5f, "Weather", Label = "Wind (m/s)")] public float wind = 1f;
        [Tweakable(0f, 1f, 0.01f, "Weather", Label = "Light dimming")] public float lightDim;
        [Tweakable(0f, 1f, 0.01f, "Weather", Label = "Wetness")] public float wetness;
        public AudioClip ambientLoop;
        [Tweakable(0f, 1f, 0.01f, "Weather", Label = "Ambient volume")] public float ambientVolume = 0.6f;
    }

    [Serializable]
    public sealed class WeatherTransition
    {
        [Tooltip("State id or *")] public string from = "*";
        [Tooltip("State id or *")] public string to = "*";
        public float seconds = 20f;
    }

    [Serializable]
    public sealed class ScheduledWeather
    {
        public float hour = 12f;
        public string state = "clear";
    }

    [Serializable]
    public sealed class WeatherChance
    {
        public string state = "clear";
        public float weight = 1f;
    }

    /// <summary>Phase or weather → adaptive-music state (empty = keep) and intensity (&lt; 0 = keep).</summary>
    [Serializable]
    public sealed class MusicMapping
    {
        public string key;
        public string state;
        public float intensity = -1f;
    }

    /// <summary>
    /// Day/night, weather and water settings of the <c>environment</c> starter kit. Built by
    /// GameDev Agent Studio's Environment tab (<c>environment_build</c>) from
    /// <c>Design/environment/&lt;name&gt;.toml</c>; numbers are [Tweakable] for live tuning.
    /// Keys must stay sorted by hour (the studio writes them sorted).
    /// </summary>
    [CreateAssetMenu(menuName = "Game/Environment Profile", fileName = "EnvironmentProfile")]
    public sealed class EnvironmentProfile : ScriptableObject
    {
        [Header("Day")]
        [Tweakable(0f, 24f, 0.1f, "Day", Label = "Start hour")] public float startHour = 9f;
        [Tweakable(0.5f, 240f, 0.5f, "Day", Label = "Day length (real minutes)")] public float dayLengthMinutes = 24f;
        [Tweakable(-90f, 90f, 1f, "Sun", Label = "Latitude")] public float latitude = 40f;
        [Tweakable(-23.44f, 23.44f, 0.5f, "Sun", Label = "Declination (season)")] public float declination;
        [Tweakable(0f, 360f, 1f, "Sun", Label = "North offset")] public float northOffset;
        public bool moon = true;
        [Tweakable(0f, 2f, 0.01f, "Sun", Label = "Moon intensity")] public float moonIntensity = 0.15f;
        public Color moonColor = new Color(0.62f, 0.71f, 1f, 1f);
        public DayKey[] keys = new DayKey[0];
        public DayPhase[] phases = new DayPhase[0];

        [Header("Weather")]
        public string initialWeather = "clear";
        [Tweakable(0f, 600f, 1f, "Weather", Label = "Default blend (s)")] public float defaultBlendSeconds = 20f;
        public WeatherState[] weather = new WeatherState[0];
        public WeatherTransition[] transitions = new WeatherTransition[0];
        public ScheduledWeather[] schedule = new ScheduledWeather[0];
        public bool randomWeather;
        [Tweakable(0.1f, 120f, 0.1f, "Weather", Label = "Random min (min)")] public float randomMinMinutes = 3f;
        [Tweakable(0.1f, 120f, 0.1f, "Weather", Label = "Random max (min)")] public float randomMaxMinutes = 8f;
        public WeatherChance[] randomChances = new WeatherChance[0];

        [Header("Water")]
        public bool water;
        public float waterLevel;
        public Vector2 waterSize = new Vector2(200f, 200f);
        [Tweakable(0f, 1f, 0.01f, "Water", Label = "Wave height")] public float waveHeight = 0.08f;
        [Tweakable(0.05f, 10f, 0.05f, "Water", Label = "Wave scale")] public float waveScale = 1f;
        [Tweakable(0f, 5f, 0.05f, "Water", Label = "Wave speed")] public float waveSpeed = 1f;
        [Tweakable(0.1f, 10f, 0.1f, "Water", Label = "Buoyancy (displacement)")] public float buoyancyDisplacement = 3f;
        [Tweakable(0.05f, 5f, 0.05f, "Water", Label = "Depth before submerged")] public float depthBeforeSubmerged = 1f;
        [Tweakable(0f, 20f, 0.1f, "Water", Label = "Water drag")] public float waterDrag = 1f;
        [Tweakable(0f, 20f, 0.1f, "Water", Label = "Water angular drag")] public float waterAngularDrag = 0.5f;
        public Color underwaterFogColor = new Color(0.11f, 0.43f, 0.49f, 1f);
        [Tweakable(0f, 1f, 0.005f, "Water", Label = "Underwater fog")] public float underwaterFogDensity = 0.06f;
        [Tweakable(100f, 22000f, 50f, "Water", Label = "Underwater low-pass (Hz)")] public float underwaterLowpassHz = 800f;
        public Material waterMaterial;

        [Header("Music (adaptive-music kit)")]
        public MusicMapping[] musicPhase = new MusicMapping[0];
        public MusicMapping[] musicWeather = new MusicMapping[0];

        [Header("Deterministic runs (golden images, batch mode)")]
        public bool freezeInBatchMode = true;
        public float frozenHour = 12f;
        public string frozenWeather = "clear";

        public WeatherState FindWeather(string id)
        {
            if (weather == null || string.IsNullOrEmpty(id)) return null;
            foreach (WeatherState s in weather)
            {
                if (s != null && s.id == id) return s;
            }
            return null;
        }

        /// <summary>Seconds to blend <paramref name="from"/> → <paramref name="to"/>: exact pair, then from→*, *→to, *→*, else the default.</summary>
        public float TransitionSeconds(string from, string to)
        {
            float v;
            if (FindTransition(from, to, out v) || FindTransition(from, "*", out v) || FindTransition("*", to, out v) || FindTransition("*", "*", out v)) return Mathf.Max(0f, v);
            return Mathf.Max(0f, defaultBlendSeconds);
        }

        bool FindTransition(string from, string to, out float seconds)
        {
            seconds = 0f;
            if (transitions == null) return false;
            foreach (WeatherTransition t in transitions)
            {
                if (t != null && t.from == from && t.to == to)
                {
                    seconds = t.seconds;
                    return true;
                }
            }
            return false;
        }
    }
}
