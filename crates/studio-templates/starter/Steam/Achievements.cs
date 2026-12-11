using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter.Steam
{
    /// <summary>
    /// Unlock achievements by API name: <c>Achievements.Unlock(SteamIds.Achievement.FIRST_WIN)</c>.
    /// Achievements with a progress stat (Design/steam/achievements.toml → <c>stat</c> +
    /// <c>threshold</c>) unlock themselves when <see cref="Stats"/> reaches the threshold — Steam's
    /// progress stat only draws the progress bar, the game has to unlock.
    /// </summary>
    public static class Achievements
    {
        public sealed class Definition
        {
            public readonly string Id;
            /// <summary>Progress stat (null when the achievement is unlocked directly).</summary>
            public readonly string StatId;
            public readonly float Threshold;
            public readonly bool Hidden;

            public Definition(string id, string statId, float threshold, bool hidden)
            {
                Id = id;
                StatId = statId;
                Threshold = threshold;
                Hidden = hidden;
            }
        }

        static readonly Dictionary<string, Definition> Defs = new Dictionary<string, Definition>(StringComparer.Ordinal);

        /// <summary>Raised after an achievement is unlocked (this session).</summary>
        public static event Action<string> Unlocked;

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetEvents() => Unlocked = null;

        /// <summary>Called by the generated <c>SteamIds.g.cs</c>; replaces definitions by id.</summary>
        public static void Register(IEnumerable<Definition> definitions)
        {
            foreach (var d in definitions)
            {
                if (d != null && !string.IsNullOrEmpty(d.Id)) Defs[d.Id] = d;
            }
        }

        public static IEnumerable<Definition> All => Defs.Values;

        public static bool IsUnlocked(string apiName) => SteamManager.Backend.GetAchievement(apiName, out bool done) && done;

        /// <summary>Unlock (idempotent). Stores right away so Steam shows its pop-up.</summary>
        public static bool Unlock(string apiName)
        {
            var b = SteamManager.Backend;
            if (b.GetAchievement(apiName, out bool done) && done) return true;
            if (!b.SetAchievement(apiName))
            {
                Debug.LogWarning($"[Steam] SetAchievement({apiName}) failed — is the API name defined on the Steamworks site (and published)?");
                return false;
            }
            SteamManager.StoreSoon(true);
            Unlocked?.Invoke(apiName);
            return true;
        }

        /// <summary>Show Steam's progress pop-up (e.g. 5/10) without unlocking.</summary>
        public static bool ShowProgress(string apiName, uint current, uint max) => SteamManager.Backend.IndicateAchievementProgress(apiName, current, max);

        /// <summary>Development only: re-lock.</summary>
        public static bool Reset(string apiName)
        {
            bool ok = SteamManager.Backend.ClearAchievement(apiName);
            SteamManager.StoreSoon(true);
            return ok;
        }

        internal static void OnStatChanged(string statId, float value)
        {
            foreach (var d in Defs.Values)
            {
                if (d.StatId == statId && d.Threshold > 0f && value >= d.Threshold) Unlock(d.Id);
            }
        }
    }

    /// <summary>
    /// Steam stats: <c>Stats.Add(SteamIds.Stat.wins, 1)</c>. Values are batched and stored every few
    /// seconds by <see cref="SteamManager"/>; increment-only and min/max limits from the
    /// definitions are applied before Steam rejects the value.
    /// </summary>
    public static class Stats
    {
        public enum Kind
        {
            Int,
            Float,
        }

        public sealed class Definition
        {
            public readonly string Id;
            public readonly Kind Type;
            public readonly float Default;
            public readonly float Min;
            public readonly float Max;
            public readonly bool IncrementOnly;

            public Definition(string id, Kind type, float defaultValue, float min, float max, bool incrementOnly)
            {
                Id = id;
                Type = type;
                Default = defaultValue;
                Min = min;
                Max = max;
                IncrementOnly = incrementOnly;
            }
        }

        static readonly Dictionary<string, Definition> Defs = new Dictionary<string, Definition>(StringComparer.Ordinal);

        public static void Register(IEnumerable<Definition> definitions)
        {
            foreach (var d in definitions)
            {
                if (d != null && !string.IsNullOrEmpty(d.Id)) Defs[d.Id] = d;
            }
        }

        static float Clamp(string id, float current, float next)
        {
            if (!Defs.TryGetValue(id, out var d)) return next;
            if (d.IncrementOnly && next < current) next = current;
            return Mathf.Clamp(next, d.Min, d.Max);
        }

        public static int GetInt(string apiName) => SteamManager.Backend.GetStat(apiName, out int v) ? v : 0;

        public static float GetFloat(string apiName) => SteamManager.Backend.GetStat(apiName, out float v) ? v : 0f;

        public static int Set(string apiName, int value)
        {
            int cur = GetInt(apiName);
            int next = (int)Clamp(apiName, cur, value);
            if (!SteamManager.Backend.SetStat(apiName, next))
            {
                Debug.LogWarning($"[Steam] SetStat({apiName}) failed — is it an INT stat on the Steamworks site?");
                return cur;
            }
            SteamManager.StoreSoon(false);
            Achievements.OnStatChanged(apiName, next);
            return next;
        }

        public static float Set(string apiName, float value)
        {
            float cur = GetFloat(apiName);
            float next = Clamp(apiName, cur, value);
            if (!SteamManager.Backend.SetStat(apiName, next))
            {
                Debug.LogWarning($"[Steam] SetStat({apiName}) failed — is it a FLOAT stat on the Steamworks site?");
                return cur;
            }
            SteamManager.StoreSoon(false);
            Achievements.OnStatChanged(apiName, next);
            return next;
        }

        public static int Add(string apiName, int delta = 1) => Set(apiName, GetInt(apiName) + delta);

        public static float Add(string apiName, float delta) => Set(apiName, GetFloat(apiName) + delta);
    }
}
