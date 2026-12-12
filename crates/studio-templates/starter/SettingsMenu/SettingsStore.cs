using System;
using UnityEngine;

namespace Game.Starter.Settings
{
    /// <summary>
    /// Loads, saves and applies <see cref="GameSettings"/> through the core
    /// <see cref="SaveSystem"/> (slot <c>settings</c>, separate from game saves). Settings are
    /// applied once on boot, again after every change, and saved when the menu closes.
    /// </summary>
    public static class SettingsStore
    {
        public const string Slot = "settings";

        static GameSettings s_current;

        /// <summary>Raised after <see cref="Apply"/> (also on boot).</summary>
        public static event Action<GameSettings> Changed;

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            s_current = null;
            Changed = null;
        }

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.AfterSceneLoad)]
        static void Boot()
        {
            Apply(Current);
        }

        /// <summary>The live settings (loaded on first use; defaults when there is no file).</summary>
        public static GameSettings Current
        {
            get
            {
                if (s_current == null)
                {
                    GameSettings loaded = null;
                    try
                    {
                        if (SaveSystem.TryLoad(Slot, out GameSettings data, GameSettings.Version)) loaded = data;
                    }
                    catch (Exception e)
                    {
                        Debug.LogWarning($"[Settings] could not read saved settings ({e.Message}) — using defaults");
                    }
                    s_current = loaded ?? new GameSettings();
                    s_current.Sanitize();
                }
                return s_current;
            }
        }

        /// <summary>Replace the live settings, apply them and notify listeners (not saved yet).</summary>
        public static void Apply(GameSettings settings)
        {
            if (settings == null) return;
            settings.Sanitize();
            s_current = settings;
            SettingsApplier.Apply(settings);
            Changed?.Invoke(settings);
        }

        public static void Save()
        {
            try
            {
                SaveSystem.Save(Slot, Current, GameSettings.Version);
            }
            catch (Exception e)
            {
                Debug.LogWarning($"[Settings] could not save settings: {e.Message}");
            }
        }

        /// <summary>Back to defaults (applied and saved).</summary>
        public static void ResetToDefaults()
        {
            Apply(new GameSettings());
            Save();
        }
    }
}
