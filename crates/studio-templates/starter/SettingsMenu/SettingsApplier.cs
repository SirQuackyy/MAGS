using Game.Starter.UI;
using UnityEngine;
using UnityEngine.Audio;
#if STARTER_URP
using UnityEngine.Rendering;
using UnityEngine.Rendering.Universal;
#endif
#if STARTER_SETTINGS_LOCALIZATION
using UnityEngine.Localization;
using UnityEngine.Localization.Settings;
#endif

namespace Game.Starter.Settings
{
    /// <summary>
    /// Pushes <see cref="GameSettings"/> into Unity: screen mode/resolution, vsync, quality,
    /// frame cap, URP render scale, volumes (core AudioManager + optional AudioMixer exposed
    /// parameters), language (Unity Localization) and the shared accessibility options.
    /// </summary>
    public static class SettingsApplier
    {
        /// <summary>Optional mixer whose exposed parameters get the volumes in dB.</summary>
        public static AudioMixer Mixer;
        public static string MasterParam = "MasterVolume";
        public static string MusicParam = "MusicVolume";
        public static string SfxParam = "SfxVolume";
        public static string VoiceParam = "VoiceVolume";

#if STARTER_URP && UNITY_EDITOR
        static float s_editorRenderScale = -1f;
        static UniversalRenderPipelineAsset s_editorAsset;
#endif

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            Mixer = null;
#if STARTER_URP && UNITY_EDITOR
            s_editorRenderScale = -1f;
            s_editorAsset = null;
#endif
        }

        public static void Apply(GameSettings s)
        {
            ApplyGraphics(s);
            ApplyAudio(s);
            ApplyLanguage(s.language);
            AccessibilityOptions.Set(s.textScale, s.screenShake, s.reduceFlashing, s.colorblindMode, s.holdToToggle);
        }

        static void ApplyGraphics(GameSettings s)
        {
            if (s.resolutionWidth > 0 && s.resolutionHeight > 0)
            {
                if (Screen.width != s.resolutionWidth || Screen.height != s.resolutionHeight || Screen.fullScreenMode != s.windowMode)
                    Screen.SetResolution(s.resolutionWidth, s.resolutionHeight, s.windowMode);
            }
            else if (Screen.fullScreenMode != s.windowMode)
            {
                Screen.fullScreenMode = s.windowMode;
            }
            QualitySettings.vSyncCount = s.vsync ? 1 : 0;
            if (s.qualityLevel >= 0 && s.qualityLevel < QualitySettings.names.Length && QualitySettings.GetQualityLevel() != s.qualityLevel)
                QualitySettings.SetQualityLevel(s.qualityLevel, true);
            Application.targetFrameRate = s.fpsCap > 0 ? s.fpsCap : -1;
#if STARTER_URP
            if (GraphicsSettings.currentRenderPipeline is UniversalRenderPipelineAsset urp)
            {
#if UNITY_EDITOR
                // the pipeline asset is a project asset in the Editor: remember and restore it
                if (s_editorAsset != urp)
                {
                    s_editorAsset = urp;
                    s_editorRenderScale = urp.renderScale;
                    Application.quitting -= RestoreEditorRenderScale;
                    Application.quitting += RestoreEditorRenderScale;
                }
#endif
                urp.renderScale = s.renderScale;
            }
#endif
        }

#if STARTER_URP && UNITY_EDITOR
        static void RestoreEditorRenderScale()
        {
            if (s_editorAsset != null && s_editorRenderScale > 0f) s_editorAsset.renderScale = s_editorRenderScale;
        }
#endif

        static void ApplyAudio(GameSettings s)
        {
            AudioManager audio = AudioManager.Instance != null ? AudioManager.Instance : AudioManager.EnsureExists();
            if (audio != null)
            {
                audio.SetVolume(AudioManager.Channel.Master, s.masterVolume);
                audio.SetVolume(AudioManager.Channel.Music, s.musicVolume);
                audio.SetVolume(AudioManager.Channel.Sfx, s.sfxVolume);
            }
            if (Mixer != null)
            {
                SetDb(MasterParam, s.masterVolume);
                SetDb(MusicParam, s.musicVolume);
                SetDb(SfxParam, s.sfxVolume);
                SetDb(VoiceParam, s.voiceVolume);
            }
        }

        static void SetDb(string param, float linear)
        {
            if (string.IsNullOrEmpty(param)) return;
            float db = linear <= 0.0001f ? -80f : Mathf.Log10(linear) * 20f;
            Mixer.SetFloat(param, db);
        }

        /// <summary>Locale codes the game offers (empty without Unity Localization).</summary>
        public static string[] AvailableLanguages()
        {
#if STARTER_SETTINGS_LOCALIZATION
            if (LocalizationSettings.HasSettings && LocalizationSettings.InitializationOperation.IsDone)
            {
                var codes = new System.Collections.Generic.List<string>();
                foreach (Locale l in LocalizationSettings.AvailableLocales.Locales) codes.Add(l.Identifier.Code);
                return codes.ToArray();
            }
#endif
            return new string[0];
        }

        /// <summary>Display name of a locale code ("Français (fr)").</summary>
        public static string LanguageName(string code)
        {
#if STARTER_SETTINGS_LOCALIZATION
            if (LocalizationSettings.HasSettings && LocalizationSettings.InitializationOperation.IsDone)
            {
                foreach (Locale l in LocalizationSettings.AvailableLocales.Locales)
                    if (l.Identifier.Code == code) return l.LocaleName;
            }
#endif
            return code;
        }

        static void ApplyLanguage(string code)
        {
#if STARTER_SETTINGS_LOCALIZATION
            if (string.IsNullOrEmpty(code) || !LocalizationSettings.HasSettings) return;
            if (!LocalizationSettings.InitializationOperation.IsDone)
            {
                LocalizationSettings.InitializationOperation.Completed += _ => ApplyLanguage(code);
                return;
            }
            foreach (Locale l in LocalizationSettings.AvailableLocales.Locales)
            {
                if (l.Identifier.Code == code)
                {
                    if (LocalizationSettings.SelectedLocale != l) LocalizationSettings.SelectedLocale = l;
                    return;
                }
            }
#endif
        }
    }
}
