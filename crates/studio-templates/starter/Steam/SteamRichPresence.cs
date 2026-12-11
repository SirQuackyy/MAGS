using System.Text;
using UnityEngine;

namespace Game.Starter.Steam
{
    /// <summary>
    /// What friends see next to your name: <c>SteamRichPresence.SetStatus("In the forest, level 3")</c>.
    /// For localized strings, define tokens in Steamworks (Rich Presence localization) and set
    /// <c>steam_display</c> to "#Token" plus the token's substitution keys.
    /// </summary>
    public static class SteamRichPresence
    {
        /// <summary>Steamworks limits (k_cchMaxRichPresenceKeyLength / ValueLength / Keys).</summary>
        public const int MaxKeyLength = 64;
        public const int MaxValueLength = 256;
        public const int MaxKeys = 30;

        public static bool Set(string key, string value)
        {
            value ??= "";
            if (string.IsNullOrEmpty(key) || Encoding.UTF8.GetByteCount(key) >= MaxKeyLength)
            {
                Debug.LogWarning($"[Steam] rich presence key \"{key}\" must be 1..{MaxKeyLength - 1} bytes");
                return false;
            }
            if (Encoding.UTF8.GetByteCount(value) >= MaxValueLength)
            {
                Debug.LogWarning($"[Steam] rich presence value for {key} is longer than {MaxValueLength - 1} bytes");
                return false;
            }
            return SteamManager.Backend.SetRichPresence(key, value);
        }

        /// <summary>The plain-text status shown in the friends list ("status" key).</summary>
        public static bool SetStatus(string text) => Set("status", text);

        /// <summary>Localized display: <c>steam_display</c> = a token defined in Steamworks.</summary>
        public static bool SetDisplayToken(string token) => Set("steam_display", token.StartsWith("#") ? token : "#" + token);

        public static void Clear() => SteamManager.Backend.ClearRichPresence();
    }
}
