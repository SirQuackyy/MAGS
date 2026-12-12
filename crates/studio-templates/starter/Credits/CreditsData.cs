using System;
using UnityEngine;

namespace Game.Starter.Credits
{
    /// <summary>
    /// The credits list written by GameDev Agent Studio's Licenses tab to
    /// <c>Assets/_Project/Resources/Credits/credits.json</c> (regenerate it there after adding
    /// packages or assets). Field names match the JSON keys so <see cref="JsonUtility"/> can read it.
    /// </summary>
    [Serializable]
    public sealed class CreditsData
    {
        public string title = "Credits";
        public CreditsSection[] sections = Array.Empty<CreditsSection>();

        public const string ResourcePath = "Credits/credits";

        /// <summary>Load the generated credits from Resources (null when the file is missing or invalid).</summary>
        public static CreditsData Load(string resourcePath = ResourcePath)
        {
            TextAsset asset = Resources.Load<TextAsset>(resourcePath);
            if (asset == null) return null;
            return Parse(asset.text);
        }

        public static CreditsData Parse(string json)
        {
            if (string.IsNullOrWhiteSpace(json)) return null;
            try
            {
                CreditsData data = JsonUtility.FromJson<CreditsData>(json);
                if (data == null) return null;
                if (data.sections == null) data.sections = Array.Empty<CreditsSection>();
                return data;
            }
            catch (ArgumentException e)
            {
                Debug.LogWarning($"[Credits] credits.json is not valid JSON: {e.Message}");
                return null;
            }
        }
    }

    [Serializable]
    public sealed class CreditsSection
    {
        public string heading = string.Empty;
        public CreditsEntry[] entries = Array.Empty<CreditsEntry>();
    }

    [Serializable]
    public sealed class CreditsEntry
    {
        public string name = string.Empty;
        public string author = string.Empty;
        public string license = string.Empty;
        public string url = string.Empty;
        public string notes = string.Empty;
    }
}
