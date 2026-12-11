using System;
#if STARTER_UIKIT_LOCALIZATION
using UnityEngine.Localization;
using UnityEngine.Localization.Settings;
using UnityEngine.Localization.Tables;
#endif

namespace Game.Starter.UI
{
    /// <summary>
    /// Localization-ready text for the starter screens: every label is a key in the <c>UI</c>
    /// string table (e.g. <c>settings.audio.music</c>) with an English fallback. When Unity
    /// Localization is set up and the key exists, the translated text is used; otherwise the
    /// fallback. The studio's localization autopilot can translate the keys listed in each
    /// kit's README.
    /// </summary>
    public static class UiText
    {
        public const string Table = "UI";

        /// <summary>Raised when the player picks another language (rebuild your labels).</summary>
        public static event Action LanguageChanged;

        static bool s_hooked;

        public static string Get(string key, string fallback)
        {
#if STARTER_UIKIT_LOCALIZATION
            if (!string.IsNullOrEmpty(key))
            {
                try
                {
                    if (LocalizationSettings.HasSettings)
                    {
                        Hook();
                        StringTable table = LocalizationSettings.StringDatabase.GetTable(Table);
                        StringTableEntry entry = table != null ? table.GetEntry(key) : null;
                        if (entry != null)
                        {
                            string v = entry.GetLocalizedString();
                            if (!string.IsNullOrEmpty(v)) return v;
                        }
                    }
                }
                catch (Exception)
                {
                    // no UI table yet, or a platform without synchronous table loads (WebGL): fallback text
                }
            }
#endif
            return fallback ?? key ?? "";
        }

        /// <summary><see cref="Get"/> with <c>string.Format</c> arguments.</summary>
        public static string Format(string key, string fallback, params object[] args)
        {
            string f = Get(key, fallback);
            try
            {
                return string.Format(f, args);
            }
            catch (FormatException)
            {
                return string.Format(fallback ?? "", args);
            }
        }

        static void Hook()
        {
#if STARTER_UIKIT_LOCALIZATION
            if (s_hooked) return;
            s_hooked = true;
            LocalizationSettings.SelectedLocaleChanged += OnLocaleChanged;
#endif
        }

#if STARTER_UIKIT_LOCALIZATION
        static void OnLocaleChanged(Locale locale)
        {
            LanguageChanged?.Invoke();
        }
#endif
    }
}
