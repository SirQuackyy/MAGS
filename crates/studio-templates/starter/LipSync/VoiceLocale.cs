using UnityEngine;
#if STARTER_LIPSYNC_LOCALIZATION
using UnityEngine.Localization.Settings;
#endif

namespace Game.Starter.LipSync
{
    /// <summary>
    /// The locale voice lines play in: <see cref="Override"/> when set, else Unity
    /// Localization's selected locale (when the package is installed), else the source
    /// language (empty string).
    /// </summary>
    public static class VoiceLocale
    {
        /// <summary>Set to force a voice language (e.g. a separate "voice language" option).</summary>
        public static string Override;

        /// <summary>Asset Table the studio registers dubbed clips in (bridge voice_library_build).</summary>
        public const string AssetTable = "VoiceLines";

        public static string Current
        {
            get
            {
                if (!string.IsNullOrEmpty(Override)) return Override;
#if STARTER_LIPSYNC_LOCALIZATION
                if (LocalizationSettings.HasSettings && LocalizationSettings.SelectedLocale != null)
                {
                    return LocalizationSettings.SelectedLocale.Identifier.Code;
                }
#endif
                return "";
            }
        }

        /// <summary>
        /// The clip from the <c>VoiceLines</c> Asset Table for the selected locale (blocks until
        /// loaded), or null when Localization / the table / the entry is missing — then use
        /// <see cref="VoiceLibrary"/>.
        /// </summary>
        public static AudioClip FromAssetTable(string lineId)
        {
#if STARTER_LIPSYNC_LOCALIZATION
            if (string.IsNullOrEmpty(lineId) || !LocalizationSettings.HasSettings) return null;
            try
            {
                return LocalizationSettings.AssetDatabase.GetLocalizedAsset<AudioClip>(AssetTable, lineId);
            }
            catch (System.Exception e)
            {
                Debug.LogWarning("VoiceLocale: no " + AssetTable + " entry for " + lineId + " (" + e.Message + ")");
                return null;
            }
#else
            return null;
#endif
        }
    }
}
