using System.Globalization;
using Unity.Netcode;
using UnityEngine;

namespace Game.Starter.Multiplayer
{
    /// <summary>
    /// Minimal Host / Client / Server panel (IMGUI, top-left) for testing: address, port, the
    /// "allow remote connections" switch with a warning, network-condition presets, and session
    /// status. Shown in the Editor and development builds; replace it with your real menu later.
    /// </summary>
    [RequireComponent(typeof(NetworkBootstrap))]
    public sealed class ConnectionUI : MonoBehaviour
    {
        [SerializeField] bool showInReleaseBuilds;
        [SerializeField] Vector2 position = new Vector2(10f, 10f);

        NetworkBootstrap _bootstrap;
        NetworkConditions _conditions;
        string _address;
        string _port;

        void Awake()
        {
            _bootstrap = GetComponent<NetworkBootstrap>();
            _conditions = GetComponent<NetworkConditions>();
        }

        void OnGUI()
        {
            if (!Debug.isDebugBuild && !showInReleaseBuilds) return;
            if (_bootstrap == null) return;
            if (_address == null) _address = _bootstrap.Address;
            if (_port == null) _port = _bootstrap.Port.ToString(CultureInfo.InvariantCulture);

            NetworkManager nm = _bootstrap.Manager;
            GUILayout.BeginArea(new Rect(position.x, position.y, 280f, 360f), GUI.skin.box);
            if (nm == null)
            {
                GUILayout.Label("No NetworkManager");
            }
            else if (!nm.IsListening)
            {
                Offline();
            }
            else
            {
                Online(nm);
            }
            GUILayout.EndArea();
        }

        void Offline()
        {
            GUILayout.Label("Multiplayer (Netcode for GameObjects)");
            GUILayout.Label("Address");
            _address = GUILayout.TextField(_address);
            GUILayout.Label("Port");
            _port = GUILayout.TextField(_port);
            bool remote = GUILayout.Toggle(_bootstrap.AllowRemoteConnections, " Allow remote connections");
            _bootstrap.AllowRemoteConnections = remote;
            GUILayout.Label(remote
                ? "Listens on 0.0.0.0: other devices on your network can join."
                : "Listens on 127.0.0.1: only this machine can join.");
            _bootstrap.Address = _address;
            if (ushort.TryParse(_port, NumberStyles.Integer, CultureInfo.InvariantCulture, out ushort p) && p > 0) _bootstrap.Port = p;

            GUILayout.BeginHorizontal();
            if (GUILayout.Button("Host")) _bootstrap.StartHost();
            if (GUILayout.Button("Client")) _bootstrap.StartClient();
            if (GUILayout.Button("Server")) _bootstrap.StartServer();
            GUILayout.EndHorizontal();
            Conditions();
            GUILayout.Label(_bootstrap.Status);
        }

        void Online(NetworkManager nm)
        {
            string mode = nm.IsHost ? "Host" : nm.IsServer ? "Server" : "Client";
            GUILayout.Label($"{mode} · {_bootstrap.Status}");
            if (nm.IsServer)
            {
                GUILayout.Label($"Connected clients: {nm.ConnectedClientsIds.Count}");
            }
            else
            {
                GUILayout.Label(nm.IsConnectedClient ? $"Connected as client {nm.LocalClientId}" : "Connecting…");
            }
            Conditions();
            if (GUILayout.Button("Stop")) _bootstrap.Stop();
        }

        void Conditions()
        {
            if (_conditions == null) return;
            GUILayout.Label(_conditions.Available ? "Network conditions" : "Network conditions (needs com.unity.multiplayer.tools)");
            string[] names = NetworkConditions.Labels;
            int current = (int)_conditions.Preset;
            int picked = GUILayout.SelectionGrid(current, names, 2);
            if (picked != current) _conditions.Apply((NetworkConditionPreset)picked);
        }
    }
}
