using Unity.Netcode;
using UnityEngine;

namespace Game.Starter.Multiplayer
{
    /// <summary>
    /// Sample networked player (the NetworkManager's Player Prefab):
    /// <list type="bullet">
    /// <item>moves on the XZ plane with <see cref="StarterInput.Move"/> — locally when its
    /// <see cref="StarterNetworkTransform"/> is owner-authoritative, otherwise by sending input to
    /// the server through <see cref="SubmitInputRpc"/>;</item>
    /// <item>a server-owned <see cref="NetworkVariable{T}"/> colour index every peer reads
    /// (Interact cycles it through <see cref="RequestColorChangeRpc"/>);</item>
    /// <item>a server-owned score (Fire asks the server for a point; the server decides).</item>
    /// </list>
    /// Pattern: clients ask with RPCs, the server validates and writes NetworkVariables, everyone
    /// reacts to <c>OnValueChanged</c>.
    /// </summary>
    [DisallowMultipleComponent]
    [RequireComponent(typeof(NetworkObject))]
    public sealed class NetworkPlayer : NetworkBehaviour
    {
        static readonly Color[] Palette =
        {
            new Color(0.27f, 0.62f, 0.96f),
            new Color(0.96f, 0.42f, 0.36f),
            new Color(0.40f, 0.85f, 0.47f),
            new Color(0.98f, 0.80f, 0.30f),
            new Color(0.72f, 0.50f, 0.95f),
            new Color(0.30f, 0.86f, 0.86f),
        };

        static readonly int BaseColorId = Shader.PropertyToID("_BaseColor");
        static readonly int ColorId = Shader.PropertyToID("_Color");

        [SerializeField, Min(0f)] float speed = 5f;
        [Tooltip("Spawn points are spread on a circle of this radius around the origin.")]
        [SerializeField, Min(0f)] float spawnRadius = 3f;
        [Tooltip("Server-side cooldown between accepted score requests (seconds).")]
        [SerializeField, Min(0f)] float scoreCooldown = 0.5f;

        // Server writes, everyone reads (the defaults). Initialise NetworkVariables at declaration.
        NetworkVariable<int> _colorIndex = new NetworkVariable<int>(0);
        NetworkVariable<int> _score = new NetworkVariable<int>(0);

        StarterNetworkTransform _netTransform;
        Renderer _renderer;
        MaterialPropertyBlock _block;
        Vector2 _serverInput;
        Vector2 _lastSentInput;
        float _nextScoreTime;

        public int Score => _score.Value;
        public int ColorIndex => _colorIndex.Value;

        bool OwnerAuthoritative => _netTransform == null || _netTransform.OwnerAuthoritative;

        void Awake()
        {
            _netTransform = GetComponent<StarterNetworkTransform>();
            _renderer = GetComponentInChildren<Renderer>();
            _block = new MaterialPropertyBlock();
        }

        public override void OnNetworkSpawn()
        {
            _colorIndex.OnValueChanged += OnColorChanged;
            ApplyColor(_colorIndex.Value);

            // Whoever has authority over the transform places the player.
            if (OwnerAuthoritative ? IsOwner : IsServer)
            {
                transform.position = SpawnPoint(OwnerClientId);
            }
            if (IsServer)
            {
                _colorIndex.Value = (int)(OwnerClientId % (ulong)Palette.Length);
            }
        }

        public override void OnNetworkDespawn()
        {
            _colorIndex.OnValueChanged -= OnColorChanged;
        }

        void Update()
        {
            if (!IsSpawned) return;

            if (IsOwner)
            {
                Vector2 input = StarterInput.Move;
                if (OwnerAuthoritative)
                {
                    Move(input, Time.deltaTime);
                }
                else if ((input - _lastSentInput).sqrMagnitude > 0.0001f)
                {
                    _lastSentInput = input;
                    SubmitInputRpc(input);
                }
                if (StarterInput.InteractPressed) RequestColorChangeRpc();
                if (StarterInput.FirePressed) RequestScoreRpc();
            }

            if (IsServer && !OwnerAuthoritative)
            {
                Move(_serverInput, Time.deltaTime);
            }
        }

        void Move(Vector2 input, float dt)
        {
            if (input.sqrMagnitude < 0.0001f) return;
            transform.position += new Vector3(input.x, 0f, input.y) * (speed * dt);
        }

        Vector3 SpawnPoint(ulong clientId)
        {
            float angle = clientId * 2.399963f; // golden angle → no two players start on top of each other
            return new Vector3(Mathf.Cos(angle), 0f, Mathf.Sin(angle)) * spawnRadius + Vector3.up;
        }

        /// <summary>Owner → server: movement input (server-authoritative mode). The server clamps it.</summary>
        [Rpc(SendTo.Server)]
        public void SubmitInputRpc(Vector2 input, RpcParams rpcParams = default)
        {
            if (rpcParams.Receive.SenderClientId != OwnerClientId) return; // only the owner steers this player
            _serverInput = Vector2.ClampMagnitude(input, 1f);
        }

        /// <summary>Owner → server: cycle this player's colour.</summary>
        [Rpc(SendTo.Server)]
        public void RequestColorChangeRpc(RpcParams rpcParams = default)
        {
            if (rpcParams.Receive.SenderClientId != OwnerClientId) return;
            _colorIndex.Value = (_colorIndex.Value + 1) % Palette.Length;
        }

        /// <summary>Owner → server: ask for a point. The server rate-limits (a real game decides scoring itself).</summary>
        [Rpc(SendTo.Server)]
        public void RequestScoreRpc(RpcParams rpcParams = default)
        {
            if (rpcParams.Receive.SenderClientId != OwnerClientId || Time.time < _nextScoreTime) return;
            _nextScoreTime = Time.time + scoreCooldown;
            _score.Value++;
            CelebrateRpc(_score.Value);
        }

        /// <summary>Server → everyone: one-off event (cosmetic). State that must persist belongs in a NetworkVariable.</summary>
        [Rpc(SendTo.ClientsAndHost)]
        public void CelebrateRpc(int score)
        {
            if (IsOwner) Debug.Log($"[Multiplayer] score {score}", this);
        }

        void OnColorChanged(int previous, int current)
        {
            ApplyColor(current);
        }

        void ApplyColor(int index)
        {
            if (_renderer == null) return;
            Color c = Palette[Mathf.Abs(index) % Palette.Length];
            _renderer.GetPropertyBlock(_block);
            _block.SetColor(BaseColorId, c);
            _block.SetColor(ColorId, c);
            _renderer.SetPropertyBlock(_block);
        }
    }
}
