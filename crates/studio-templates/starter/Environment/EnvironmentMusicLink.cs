using System;
using System.Reflection;
using UnityEngine;

namespace Game.Starter.Environment
{
    /// <summary>
    /// Lets time and weather drive the adaptive-music kit: on TimeOfDay.PhaseChanged and
    /// WeatherSystem.WeatherChanged it calls <c>MusicDirector.SetState</c> / <c>SetIntensity</c> from
    /// the profile's music mappings. The music kit is found by name, so this kit has no assembly
    /// dependency on it (nothing happens when it isn't installed).
    /// </summary>
    [AddComponentMenu("Game/Environment/Music Link")]
    public sealed class EnvironmentMusicLink : MonoBehaviour
    {
        public EnvironmentProfile profile;
        public TimeOfDay timeOfDay;
        public WeatherSystem weather;
        [Tooltip("Seconds to smooth intensity changes.")]
        public float intensitySmoothing = 4f;

        Type _directorType;
        PropertyInfo _instance;
        MethodInfo _setState;
        MethodInfo _setIntensity;

        void OnEnable()
        {
            if (timeOfDay == null) timeOfDay = GetComponent<TimeOfDay>();
            if (weather == null) weather = GetComponent<WeatherSystem>();
            if (profile == null && timeOfDay != null) profile = timeOfDay.profile;
            if (timeOfDay != null) timeOfDay.PhaseChanged += OnPhase;
            if (weather != null) weather.WeatherChanged += OnWeather;
        }

        void OnDisable()
        {
            if (timeOfDay != null) timeOfDay.PhaseChanged -= OnPhase;
            if (weather != null) weather.WeatherChanged -= OnWeather;
        }

        void OnPhase(string phase)
        {
            Apply(Find(profile != null ? profile.musicPhase : null, phase));
        }

        void OnWeather(string from, string to)
        {
            Apply(Find(profile != null ? profile.musicWeather : null, to));
        }

        static MusicMapping Find(MusicMapping[] list, string key)
        {
            if (list == null) return null;
            foreach (MusicMapping m in list)
            {
                if (m != null && m.key == key) return m;
            }
            return null;
        }

        void Apply(MusicMapping m)
        {
            if (m == null) return;
            object director = Director();
            if (director == null) return;
            if (!string.IsNullOrEmpty(m.state) && _setState != null) _setState.Invoke(director, new object[] { m.state });
            if (m.intensity >= 0f && _setIntensity != null) _setIntensity.Invoke(director, new object[] { m.intensity, intensitySmoothing });
        }

        object Director()
        {
            if (_directorType == null)
            {
                foreach (Assembly a in AppDomain.CurrentDomain.GetAssemblies())
                {
                    _directorType = a.GetType("Game.Starter.Music.MusicDirector", false);
                    if (_directorType != null) break;
                }
                if (_directorType == null) return null;
                _instance = _directorType.GetProperty("Instance", BindingFlags.Public | BindingFlags.Static);
                _setState = _directorType.GetMethod("SetState", new[] { typeof(string) });
                _setIntensity = _directorType.GetMethod("SetIntensity", new[] { typeof(float), typeof(float) });
            }
            return _instance != null ? _instance.GetValue(null) : null;
        }
    }
}
