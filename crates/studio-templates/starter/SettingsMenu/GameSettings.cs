using System;
using Game.Starter.UI;
using UnityEngine;

namespace Game.Starter.Settings
{
    /// <summary>
    /// Everything the settings menu saves. Plain [Serializable] fields (JsonUtility); add your
    /// own and bump <see cref="Version"/> — <see cref="SettingsStore"/> keeps old files loading.
    /// Gameplay code reads <c>SettingsStore.Current</c> (camera sensitivity, invert Y, subtitles…).
    /// </summary>
    [Serializable]
    public class GameSettings
    {
        public const int Version = 1;

        [Header("Graphics")]
        public int resolutionWidth;
        public int resolutionHeight;
        public FullScreenMode windowMode = FullScreenMode.FullScreenWindow;
        public bool vsync = true;
        /// <summary>QualitySettings level; -1 = keep the project's default.</summary>
        public int qualityLevel = -1;
        /// <summary>Frame-rate cap; 0 = unlimited (vsync still applies).</summary>
        public int fpsCap;
        /// <summary>URP render scale (0.5–2).</summary>
        public float renderScale = 1f;

        [Header("Audio (0–1)")]
        public float masterVolume = 1f;
        public float musicVolume = 0.8f;
        public float sfxVolume = 1f;
        public float voiceVolume = 1f;

        [Header("Gameplay")]
        /// <summary>Locale code (e.g. "en", "fr"); empty = the system/startup language.</summary>
        public string language = "";
        public bool subtitles = true;
        public float cameraSensitivity = 1f;
        public bool invertY;

        [Header("Accessibility")]
        public float textScale = 1f;
        public float screenShake = 1f;
        public bool reduceFlashing;
        public ColorblindMode colorblindMode = ColorblindMode.None;
        public bool holdToToggle;

        public GameSettings Clone() => (GameSettings)MemberwiseClone();

        /// <summary>Clamp loaded / edited values into their ranges.</summary>
        public void Sanitize()
        {
            renderScale = Mathf.Clamp(renderScale, 0.5f, 2f);
            fpsCap = fpsCap <= 0 ? 0 : Mathf.Clamp(fpsCap, 20, 500);
            masterVolume = Mathf.Clamp01(masterVolume);
            musicVolume = Mathf.Clamp01(musicVolume);
            sfxVolume = Mathf.Clamp01(sfxVolume);
            voiceVolume = Mathf.Clamp01(voiceVolume);
            cameraSensitivity = Mathf.Clamp(cameraSensitivity, 0.1f, 5f);
            textScale = Mathf.Clamp(textScale, 0.75f, 2f);
            screenShake = Mathf.Clamp01(screenShake);
            if (language == null) language = "";
        }
    }
}
