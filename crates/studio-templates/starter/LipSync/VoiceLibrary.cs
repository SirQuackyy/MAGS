using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.LipSync
{
    /// <summary>
    /// Every voice line clip by (line id, locale) with its viseme track. Filled by the studio
    /// (bridge <c>voice_library_build</c>: source lines from <c>Assets/_Project/Audio/Voice/</c>,
    /// dubs from <c>Voice/&lt;locale&gt;/</c>). An empty locale is the source language.
    /// </summary>
    [CreateAssetMenu(menuName = "Game/Lip Sync/Voice Library", fileName = "VoiceLibrary")]
    public class VoiceLibrary : ScriptableObject
    {
        [Serializable]
        public class Entry
        {
            public string lineId;
            public string locale;
            public AudioClip clip;
            public TextAsset visemes;
        }

        public List<Entry> entries = new List<Entry>();

        Dictionary<string, Entry> _index;

        void OnEnable()
        {
            _index = null;
        }

        static string Key(string lineId, string locale)
        {
            return (locale ?? "").ToLowerInvariant() + "\n" + lineId;
        }

        void Build()
        {
            _index = new Dictionary<string, Entry>();
            foreach (Entry e in entries)
            {
                if (e == null || string.IsNullOrEmpty(e.lineId) || e.clip == null) continue;
                _index[Key(e.lineId, e.locale)] = e;
            }
        }

        /// <summary>
        /// Exact locale (<c>pt-BR</c>), then its language (<c>pt</c>), then the source line.
        /// </summary>
        public bool TryGet(string lineId, string locale, out Entry entry)
        {
            if (_index == null) Build();
            entry = null;
            if (string.IsNullOrEmpty(lineId)) return false;
            string loc = locale ?? "";
            if (loc.Length > 0)
            {
                if (_index.TryGetValue(Key(lineId, loc), out entry)) return true;
                int dash = loc.IndexOf('-');
                if (dash > 0 && _index.TryGetValue(Key(lineId, loc.Substring(0, dash)), out entry)) return true;
            }
            return _index.TryGetValue(Key(lineId, ""), out entry);
        }

        /// <summary>Clip for the active locale (<see cref="VoiceLocale.Current"/>), or null.</summary>
        public AudioClip Clip(string lineId)
        {
            return TryGet(lineId, VoiceLocale.Current, out Entry e) ? e.clip : null;
        }
    }
}
