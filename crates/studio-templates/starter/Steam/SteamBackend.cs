namespace Game.Starter.Steam
{
    /// <summary>
    /// What the Steam helpers talk to: Steamworks (<c>SteamworksBackend</c>, when the
    /// Steamworks.NET package is installed and Steam is running) or the local test backend
    /// (<see cref="FakeSteamBackend"/>), so the game always runs — in the Editor, on CI and on
    /// platforms without Steam.
    /// </summary>
    public interface ISteamBackend
    {
        /// <summary>"Steamworks" or "Test (no Steam)".</summary>
        string Name { get; }
        /// <summary>True for the real Steamworks backend.</summary>
        bool IsSteam { get; }
        uint AppId { get; }
        string UserName { get; }

        /// <summary>Called every frame by <see cref="SteamManager"/> (runs Steam callbacks).</summary>
        void Tick();
        void Shutdown();

        bool SetAchievement(string apiName);
        bool GetAchievement(string apiName, out bool achieved);
        /// <summary>Development only — re-lock an achievement.</summary>
        bool ClearAchievement(string apiName);
        bool IndicateAchievementProgress(string apiName, uint current, uint max);

        bool GetStat(string apiName, out int value);
        bool GetStat(string apiName, out float value);
        bool SetStat(string apiName, int value);
        bool SetStat(string apiName, float value);
        /// <summary>Upload changed stats/achievements (Steam shows unlock pop-ups on store).</summary>
        bool StoreStats();

        bool SetRichPresence(string key, string value);
        void ClearRichPresence();

        /// <summary>Remote storage, or null when cloud saves are unavailable.</summary>
        ISteamCloud Cloud { get; }
    }

    /// <summary>Steam Cloud (Remote Storage) file access.</summary>
    public interface ISteamCloud
    {
        /// <summary>Cloud is on for both the user's account and this app.</summary>
        bool Enabled { get; }
        int FileCount { get; }
        string GetFileName(int index, out int sizeBytes);
        bool Exists(string name);
        /// <summary>Unix time (seconds) of the cloud copy.</summary>
        long GetTimestamp(string name);
        byte[] Read(string name);
        bool Write(string name, byte[] data);
        bool Delete(string name);
    }
}
