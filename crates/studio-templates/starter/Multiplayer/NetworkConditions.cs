using UnityEngine;
#if GAME_STARTER_MP_TOOLS
using Unity.Multiplayer.Tools.NetworkSimulator.Runtime;
#endif

namespace Game.Starter.Multiplayer
{
    /// <summary>Latency / jitter / loss presets for testing (Editor and development builds).</summary>
    public enum NetworkConditionPreset
    {
        None,
        Good,
        Mobile3G,
        BadWifi,
    }

    /// <summary>
    /// Applies a network-condition preset through the Network Simulator of the Multiplayer Tools
    /// package (<c>com.unity.multiplayer.tools</c>). Unity Transport's own
    /// <c>DebugSimulator</c>/<c>SetDebugSimulatorParameters</c> are obsolete and have no effect
    /// in current NGO versions, so the Network Simulator is the supported way. Without the package
    /// this component only reports that it is unavailable.
    /// </summary>
    [DisallowMultipleComponent]
    public sealed class NetworkConditions : MonoBehaviour
    {
        public static readonly string[] Labels = { "None", "Good", "Mobile 3G", "Bad Wi-Fi" };

        [SerializeField] NetworkConditionPreset preset = NetworkConditionPreset.None;

        public NetworkConditionPreset Preset => preset;

        /// <summary>(delay ms, jitter ms, loss %) per preset.</summary>
        public static Vector3Int Values(NetworkConditionPreset p)
        {
            switch (p)
            {
                case NetworkConditionPreset.Good: return new Vector3Int(20, 5, 0);
                case NetworkConditionPreset.Mobile3G: return new Vector3Int(200, 40, 3);
                case NetworkConditionPreset.BadWifi: return new Vector3Int(120, 80, 8);
                default: return Vector3Int.zero;
            }
        }

        public bool Available
        {
            get
            {
#if GAME_STARTER_MP_TOOLS
                return true;
#else
                return false;
#endif
            }
        }

        void Start()
        {
            if (preset != NetworkConditionPreset.None) Apply(preset);
        }

        public void Apply(NetworkConditionPreset p)
        {
            preset = p;
#if GAME_STARTER_MP_TOOLS
            NetworkSimulator sim = GetComponent<NetworkSimulator>();
            if (sim == null) sim = gameObject.AddComponent<NetworkSimulator>();
            Vector3Int v = Values(p);
            sim.ConnectionPreset = NetworkSimulatorPreset.Create(Labels[(int)p], "GameDev Agent Studio test preset", v.x, v.y, 0, v.z);
#else
            if (p != NetworkConditionPreset.None)
            {
                Debug.LogWarning("[Multiplayer] network-condition presets need com.unity.multiplayer.tools (Network Simulator); add it via the Package Manager.", this);
            }
#endif
        }

        [ContextMenu("Apply: Good")] void ApplyGood() => Apply(NetworkConditionPreset.Good);
        [ContextMenu("Apply: Mobile 3G")] void ApplyMobile3G() => Apply(NetworkConditionPreset.Mobile3G);
        [ContextMenu("Apply: Bad Wi-Fi")] void ApplyBadWifi() => Apply(NetworkConditionPreset.BadWifi);
        [ContextMenu("Apply: None")] void ApplyNone() => Apply(NetworkConditionPreset.None);
    }
}
