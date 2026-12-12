using UnityEngine;

namespace Game.Starter.Environment
{
    /// <summary>
    /// Put on the camera: while it is below a <see cref="WaterVolume"/>'s surface, fog switches to the
    /// profile's underwater colour/density and a low-pass filter muffles the audio listener.
    /// Runs after TimeOfDay, which re-applies the normal fog every frame.
    /// </summary>
    [AddComponentMenu("Game/Environment/Underwater Effect")]
    [DefaultExecutionOrder(100)]
    public sealed class UnderwaterEffect : MonoBehaviour
    {
        public EnvironmentProfile profile;
        public Color fogColor = new Color(0.11f, 0.43f, 0.49f, 1f);
        public float fogDensity = 0.06f;
        public float lowpassHz = 800f;

        public bool Underwater { get; private set; }

        AudioLowPassFilter _lowpass;
        bool _savedFog;
        Color _savedColor;
        float _savedDensity;
        FogMode _savedMode;

        void LateUpdate()
        {
            Vector3 p = transform.position;
            bool under = WaterVolume.SampleHeight(p, out float surface) && p.y < surface;
            if (under)
            {
                if (!Underwater)
                {
                    _savedFog = RenderSettings.fog;
                    _savedColor = RenderSettings.fogColor;
                    _savedDensity = RenderSettings.fogDensity;
                    _savedMode = RenderSettings.fogMode;
                }
                Color c = profile != null ? profile.underwaterFogColor : fogColor;
                float d = profile != null ? profile.underwaterFogDensity : fogDensity;
                RenderSettings.fog = true;
                RenderSettings.fogMode = FogMode.ExponentialSquared;
                RenderSettings.fogColor = c;
                RenderSettings.fogDensity = d;
                SetLowpass(true);
            }
            else if (Underwater)
            {
                // TimeOfDay re-applies its own fog next frame; restore for scenes without it
                if (TimeOfDay.Main == null)
                {
                    RenderSettings.fog = _savedFog;
                    RenderSettings.fogColor = _savedColor;
                    RenderSettings.fogDensity = _savedDensity;
                    RenderSettings.fogMode = _savedMode;
                }
                SetLowpass(false);
            }
            Underwater = under;
        }

        void SetLowpass(bool on)
        {
            if (_lowpass == null)
            {
                AudioListener listener = GetComponent<AudioListener>();
                if (listener == null && Camera.main != null) listener = Camera.main.GetComponent<AudioListener>();
                if (listener == null) return;
                _lowpass = listener.GetComponent<AudioLowPassFilter>();
                if (_lowpass == null) _lowpass = listener.gameObject.AddComponent<AudioLowPassFilter>();
            }
            _lowpass.enabled = on;
            _lowpass.cutoffFrequency = profile != null ? profile.underwaterLowpassHz : lowpassHz;
        }
    }
}
