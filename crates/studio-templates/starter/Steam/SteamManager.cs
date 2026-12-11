#if !(UNITY_STANDALONE_WIN || UNITY_STANDALONE_LINUX || UNITY_STANDALONE_OSX || STEAMWORKS_WIN || STEAMWORKS_LIN_OSX)
#define DISABLESTEAMWORKS
#endif

using System;
using UnityEngine;

namespace Game.Starter.Steam
{
    public enum SteamMode
    {
        /// <summary>Steamworks when it initialises, otherwise the test backend.</summary>
        Auto,
        /// <summary>Steamworks only (logs an error and falls back to the test backend if it can't start).</summary>
        Steam,
        /// <summary>Always the local test backend (no Steam needed).</summary>
        Fake,
    }

    /// <summary>
    /// Starts Steam once and keeps it running across scenes. Put it in your first scene (or let
    /// <see cref="EnsureBackend"/> create it on first use). Development: the studio writes
    /// <c>steam_appid.txt</c> to the project root so the Editor can start Steam with your App ID;
    /// shipped games are started by Steam and must not include that file.
    /// </summary>
    [DisallowMultipleComponent]
    [DefaultExecutionOrder(-10000)]
    public sealed class SteamManager : MonoBehaviour
    {
        [Tooltip("Your Steam App ID. 480 is Valve's Spacewar test app — fine for development only.")]
        public uint appId = SteamIdsFallback.AppId;

        public SteamMode mode = SteamMode.Auto;

        [Tooltip("Release builds: if the game was started outside Steam, relaunch it through Steam and quit. Ignored in the Editor, in development builds and for App ID 480.")]
        public bool restartThroughSteam;

        [Tooltip("Seconds between batched StoreStats calls for stat changes (unlocks are stored right away).")]
        [Min(1f)]
        public float storeInterval = 5f;

        static ISteamBackend backend;
        static bool storeDue;
        static bool storeNow;
        float nextStore;

        public static SteamManager Instance { get; private set; }

        /// <summary>Why Steamworks did not start (null when it did, or when it was not asked to).</summary>
        public static string InitError { get; private set; }

        /// <summary>Raised once the backend is ready.</summary>
        public static event Action<ISteamBackend> Ready;

        public static ISteamBackend Backend => EnsureBackend();

        [RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]
        static void ResetStatics()
        {
            backend = null;
            Instance = null;
            InitError = null;
            storeDue = storeNow = false;
            Ready = null;
        }

        /// <summary>The backend, creating a SteamManager object on first use in Play Mode.</summary>
        public static ISteamBackend EnsureBackend()
        {
            if (backend != null) return backend;
            if (!Application.isPlaying)
            {
                // Edit mode (tests, tools): never start Steam from here.
                backend = new FakeSteamBackend(SteamIdsFallback.AppId);
                return backend;
            }
            if (Instance == null)
            {
                var go = new GameObject("SteamManager");
                go.AddComponent<SteamManager>();
            }
            else
            {
                Instance.Init();
            }
            return backend;
        }

        /// <summary>Ask for a StoreStats soon (<paramref name="immediate"/>: next frame).</summary>
        public static void StoreSoon(bool immediate)
        {
            storeDue = true;
            storeNow |= immediate;
        }

        void Awake()
        {
            if (Instance != null && Instance != this)
            {
                Destroy(gameObject);
                return;
            }
            Instance = this;
            DontDestroyOnLoad(gameObject);
            Init();
        }

        void Init()
        {
            if (backend != null) return;
            if (mode != SteamMode.Fake)
            {
#if STARTER_STEAMWORKS && !DISABLESTEAMWORKS
                bool restart = restartThroughSteam && !Application.isEditor && !Debug.isDebugBuild && appId != 480;
                backend = SteamworksBackend.TryInit(appId, restart, out string error, out bool relaunched);
                if (relaunched)
                {
                    Application.Quit();
                    return;
                }
                InitError = error;
#else
                InitError = "Steamworks.NET is not installed for this platform (Ship → Steamworks → enable the Steam capability)";
#endif
                if (backend == null)
                {
                    if (mode == SteamMode.Steam) Debug.LogError($"[Steam] Steamworks did not start: {InitError}. Using the test backend.");
                    else Debug.Log($"[Steam] Steamworks not available ({InitError}) — using the test backend.");
                }
            }
            if (backend == null) backend = new FakeSteamBackend(appId);
            Debug.Log($"[Steam] backend: {backend.Name}, app {backend.AppId}");
            Ready?.Invoke(backend);
        }

        void Update()
        {
            if (backend == null) return;
            backend.Tick();
            if (storeDue && (storeNow || Time.unscaledTime >= nextStore))
            {
                backend.StoreStats();
                storeDue = storeNow = false;
                nextStore = Time.unscaledTime + storeInterval;
            }
        }

        void OnApplicationQuit()
        {
            if (Instance != this || backend == null) return;
            backend.StoreStats();
            backend.Shutdown();
            backend = null;
        }

        void OnDestroy()
        {
            if (Instance == this) Instance = null;
        }
    }

    /// <summary>App ID used before <c>SteamIds.g.cs</c> is generated (Ship → Steamworks).</summary>
    public static class SteamIdsFallback
    {
        public const uint AppId = 480;
    }
}
