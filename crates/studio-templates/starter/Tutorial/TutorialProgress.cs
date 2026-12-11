using System;
using System.Collections.Generic;
using UnityEngine;

namespace Game.Starter
{
    /// <summary>Where tutorial completion is stored.</summary>
    public interface ITutorialProgressStore
    {
        bool IsCompleted(string sequenceId);
        void SetCompleted(string sequenceId, bool completed);
    }

    /// <summary>Completion in the save system (slot <c>tutorial-progress</c>).</summary>
    public sealed class SaveSystemTutorialStore : ITutorialProgressStore
    {
        public const string Slot = "tutorial-progress";

        [Serializable]
        sealed class Data
        {
            public List<string> completed = new List<string>();
        }

        Data _data;

        Data Load()
        {
            if (_data != null) return _data;
            if (!SaveSystem.TryLoad(Slot, out Data d) || d == null || d.completed == null) d = new Data();
            _data = d;
            return _data;
        }

        public bool IsCompleted(string sequenceId)
        {
            return Load().completed.Contains(sequenceId);
        }

        public void SetCompleted(string sequenceId, bool completed)
        {
            Data d = Load();
            bool has = d.completed.Contains(sequenceId);
            if (completed == has) return;
            if (completed) d.completed.Add(sequenceId);
            else d.completed.Remove(sequenceId);
            SaveSystem.Save(Slot, d);
        }
    }

    /// <summary>Completion in PlayerPrefs (<c>tutorial.done.&lt;id&gt;</c>).</summary>
    public sealed class PlayerPrefsTutorialStore : ITutorialProgressStore
    {
        static string Key(string id) => "tutorial.done." + id;

        public bool IsCompleted(string sequenceId)
        {
            return PlayerPrefs.GetInt(Key(sequenceId), 0) == 1;
        }

        public void SetCompleted(string sequenceId, bool completed)
        {
            if (completed) PlayerPrefs.SetInt(Key(sequenceId), 1);
            else PlayerPrefs.DeleteKey(Key(sequenceId));
            PlayerPrefs.Save();
        }
    }

    /// <summary>
    /// Tutorial completion. Uses the save system and falls back to PlayerPrefs if it fails;
    /// assign <see cref="Store"/> to plug in your own (cloud saves, profiles).
    /// </summary>
    public static class TutorialProgress
    {
        static ITutorialProgressStore s_store;
        static readonly ITutorialProgressStore s_fallback = new PlayerPrefsTutorialStore();

        public static ITutorialProgressStore Store
        {
            get { return s_store ?? (s_store = new SaveSystemTutorialStore()); }
            set { s_store = value; }
        }

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            s_store = null;
        }

        public static bool IsCompleted(string sequenceId)
        {
            try
            {
                return Store.IsCompleted(sequenceId);
            }
            catch (Exception e)
            {
                Debug.LogWarning("[Tutorial] progress store failed, using PlayerPrefs: " + e.Message);
                return s_fallback.IsCompleted(sequenceId);
            }
        }

        public static void SetCompleted(string sequenceId, bool completed)
        {
            try
            {
                Store.SetCompleted(sequenceId, completed);
            }
            catch (Exception e)
            {
                Debug.LogWarning("[Tutorial] progress store failed, using PlayerPrefs: " + e.Message);
                s_fallback.SetCompleted(sequenceId, completed);
            }
        }
    }
}
