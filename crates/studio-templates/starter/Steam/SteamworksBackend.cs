// Same platform switch as Steamworks.NET itself: Steam only exists on desktop standalone.
#if !(UNITY_STANDALONE_WIN || UNITY_STANDALONE_LINUX || UNITY_STANDALONE_OSX || STEAMWORKS_WIN || STEAMWORKS_LIN_OSX)
#define DISABLESTEAMWORKS
#endif

#if STARTER_STEAMWORKS && !DISABLESTEAMWORKS
using System;
using Steamworks;
using UnityEngine;

namespace Game.Starter.Steam
{
    /// <summary>
    /// The real backend (Steamworks.NET 2025.165.0 / Steamworks SDK 1.61+ API: stats are synced
    /// automatically at init, there is no RequestCurrentStats any more).
    /// </summary>
    public sealed class SteamworksBackend : ISteamBackend
    {
        readonly SteamworksCloud cloud = new SteamworksCloud();
        bool shutDown;

        SteamworksBackend() { }

        /// <summary>
        /// Initialise Steamworks. Returns null (and why) when Steam is not available — the caller
        /// falls back to the test backend. <paramref name="relaunched"/> is true when the game was
        /// started outside Steam and Steam is relaunching it (quit right away then).
        /// </summary>
        public static SteamworksBackend TryInit(uint appId, bool restartThroughSteam, out string error, out bool relaunched)
        {
            error = null;
            relaunched = false;
            if (!Packsize.Test())
            {
                error = "Steamworks.NET was built with the wrong Packsize for this platform";
                return null;
            }
            if (!DllCheck.Test())
            {
                error = "steam_api library has the wrong version";
                return null;
            }
            try
            {
                if (restartThroughSteam && SteamAPI.RestartAppIfNecessary(new AppId_t(appId)))
                {
                    relaunched = true;
                    error = "relaunching through Steam";
                    return null;
                }
                var result = SteamAPI.InitEx(out string message);
                if (result != ESteamAPIInitResult.k_ESteamAPIInitResult_OK)
                {
                    error = $"SteamAPI.InitEx: {result} {message}";
                    return null;
                }
            }
            catch (DllNotFoundException e)
            {
                error = "steam_api native library not found: " + e.Message;
                return null;
            }
            return new SteamworksBackend();
        }

        public string Name => "Steamworks";
        public bool IsSteam => true;
        public uint AppId => SteamUtils.GetAppID().m_AppId;
        public string UserName => SteamFriends.GetPersonaName();
        public ISteamCloud Cloud => cloud.Enabled ? cloud : null;

        public void Tick()
        {
            if (!shutDown) SteamAPI.RunCallbacks();
        }

        public void Shutdown()
        {
            if (shutDown) return;
            SteamUserStats.StoreStats();
            SteamAPI.Shutdown();
            shutDown = true;
        }

        public bool SetAchievement(string apiName) => SteamUserStats.SetAchievement(apiName);
        public bool GetAchievement(string apiName, out bool achieved) => SteamUserStats.GetAchievement(apiName, out achieved);
        public bool ClearAchievement(string apiName) => SteamUserStats.ClearAchievement(apiName);
        public bool IndicateAchievementProgress(string apiName, uint current, uint max) => SteamUserStats.IndicateAchievementProgress(apiName, current, max);
        public bool GetStat(string apiName, out int value) => SteamUserStats.GetStat(apiName, out value);
        public bool GetStat(string apiName, out float value) => SteamUserStats.GetStat(apiName, out value);
        public bool SetStat(string apiName, int value) => SteamUserStats.SetStat(apiName, value);
        public bool SetStat(string apiName, float value) => SteamUserStats.SetStat(apiName, value);
        public bool StoreStats() => SteamUserStats.StoreStats();
        public bool SetRichPresence(string key, string value) => SteamFriends.SetRichPresence(key, value);
        public void ClearRichPresence() => SteamFriends.ClearRichPresence();

        sealed class SteamworksCloud : ISteamCloud
        {
            public bool Enabled => SteamRemoteStorage.IsCloudEnabledForAccount() && SteamRemoteStorage.IsCloudEnabledForApp();
            public int FileCount => SteamRemoteStorage.GetFileCount();
            public string GetFileName(int index, out int sizeBytes) => SteamRemoteStorage.GetFileNameAndSize(index, out sizeBytes);
            public bool Exists(string name) => SteamRemoteStorage.FileExists(name);
            public long GetTimestamp(string name) => SteamRemoteStorage.GetFileTimestamp(name);

            public byte[] Read(string name)
            {
                int size = SteamRemoteStorage.GetFileSize(name);
                if (size <= 0) return size == 0 && Exists(name) ? Array.Empty<byte>() : null;
                var data = new byte[size];
                int read = SteamRemoteStorage.FileRead(name, data, size);
                if (read == size) return data;
                Debug.LogWarning($"[Steam] cloud read of {name} returned {read}/{size} bytes");
                return null;
            }

            public bool Write(string name, byte[] data) => data != null && SteamRemoteStorage.FileWrite(name, data, data.Length);
            public bool Delete(string name) => SteamRemoteStorage.FileDelete(name);
        }
    }
}
#endif
