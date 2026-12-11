using System;
using Unity.Netcode;
using Unity.Netcode.Transports.UTP;
using UnityEngine;

namespace Game.Starter.Multiplayer
{
    /// <summary>
    /// Lives on the NetworkManager object. Applies the connection settings to Unity Transport
    /// right before starting and can start the session from the command line
    /// (<see cref="MultiplayerArgs"/>).
    ///
    /// Safe default: the host/server listens on 127.0.0.1 only, so nothing outside this machine
    /// can connect — enough for every local test (Multiplayer Play Mode, several builds side by
    /// side). Turning on <see cref="AllowRemoteConnections"/> makes it listen on all network
    /// interfaces (0.0.0.0): every device that can reach this machine on your network — and the
    /// internet, if your router forwards the port — can then connect. Do that only for a real
    /// LAN/online test, and remember NGO has no login of its own (add approval checks before
    /// shipping).
    /// </summary>
    [DisallowMultipleComponent]
    [RequireComponent(typeof(NetworkManager))]
    public sealed class NetworkBootstrap : MonoBehaviour
    {
        public const string Loopback = "127.0.0.1";
        public const string AllInterfaces = "0.0.0.0";

        [Tooltip("Address clients connect to.")]
        [SerializeField] string address = Loopback;
        [SerializeField] ushort port = 7777;
        [Tooltip("OFF (default): listen on 127.0.0.1 — only this machine can connect. ON: listen on 0.0.0.0 — any device that can reach this machine (LAN, or the internet with port forwarding) can connect.")]
        [SerializeField] bool allowRemoteConnections;
        [Tooltip("Start as host/client/server from -mpHost / -mpClient <i> / -mpServer.")]
        [SerializeField] bool startFromCommandLine = true;

        NetworkManager _manager;
        UnityTransport _transport;

        public string Address
        {
            get => address;
            set => address = string.IsNullOrWhiteSpace(value) ? Loopback : value.Trim();
        }

        public ushort Port
        {
            get => port;
            set => port = value == 0 ? (ushort)7777 : value;
        }

        public bool AllowRemoteConnections
        {
            get => allowRemoteConnections;
            set => allowRemoteConnections = value;
        }

        /// <summary>The address the host/server binds to.</summary>
        public string ListenAddress => allowRemoteConnections ? AllInterfaces : Loopback;

        public string Status { get; private set; } = "offline";
        public MultiplayerArgs Args { get; private set; }
        public NetworkManager Manager => _manager;

        void Awake()
        {
            _manager = GetComponent<NetworkManager>();
            _transport = GetComponent<UnityTransport>();
            Args = MultiplayerArgs.Parse(Environment.GetCommandLineArgs());
            if (!string.IsNullOrEmpty(Args.Address)) Address = Args.Address;
            if (Args.Port.HasValue) Port = Args.Port.Value;
            Args.ApplyWindow();
        }

        void Start()
        {
            if (!startFromCommandLine) return;
            switch (Args.Role)
            {
                case MultiplayerRole.Host: StartHost(); break;
                case MultiplayerRole.Client: StartClient(); break;
                case MultiplayerRole.Server: StartServer(); break;
            }
        }

        bool Prepare()
        {
            if (_manager == null) _manager = GetComponent<NetworkManager>();
            if (_transport == null) _transport = GetComponent<UnityTransport>();
            if (_transport == null)
            {
                Status = "no UnityTransport on the NetworkManager object";
                Debug.LogError("[Multiplayer] " + Status, this);
                return false;
            }
            if (_manager.IsListening)
            {
                Status = "already running — Stop first";
                return false;
            }
            _transport.SetConnectionData(address, port, ListenAddress);
            if (allowRemoteConnections)
            {
                Debug.LogWarning($"[Multiplayer] Listening on all interfaces ({AllInterfaces}:{port}): other devices that can reach this machine can connect.", this);
            }
            return true;
        }

        public bool StartHost()
        {
            if (!Prepare()) return false;
            bool ok = _manager.StartHost();
            Status = ok ? $"host on {ListenAddress}:{port}" : $"host failed to start (is port {port} in use?)";
            return ok;
        }

        public bool StartClient()
        {
            if (!Prepare()) return false;
            bool ok = _manager.StartClient();
            Status = ok ? $"client → {address}:{port}" : "client failed to start";
            return ok;
        }

        public bool StartServer()
        {
            if (!Prepare()) return false;
            bool ok = _manager.StartServer();
            Status = ok ? $"server on {ListenAddress}:{port}" : $"server failed to start (is port {port} in use?)";
            return ok;
        }

        public void Stop()
        {
            if (_manager != null && _manager.IsListening) _manager.Shutdown();
            Status = "offline";
        }
    }
}
