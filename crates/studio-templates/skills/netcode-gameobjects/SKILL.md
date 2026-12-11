---
name: netcode-gameobjects
description: MUST use when the [capabilities.netcode] capability is on and a task touches multiplayer — host/client/server, co-op, PvP, lobbies, spawning networked objects, syncing state, RPCs, latency testing — with Unity Netcode for GameObjects (com.unity.netcode.gameobjects; 2022.3 uses 1.15.x, Unity 6.0–6.6 uses 2.x, 6000.7 bundles 3.x) and Unity Transport. Covers authority, NetworkVariable vs RPC, spawning and prefab registration, loopback-only local testing, the multiplayer starter kit, Multiplayer Play Mode, network-condition presets and the netcode_check tool.
---

# Netcode for GameObjects (NGO)

Runtime asmdef references: **`Unity.Netcode.Runtime`** (+ `Unity.Netcode.Components` on NGO 1.x,
where NetworkTransform/NetworkAnimator live in their own assembly) and `Unity.Networking.Transport`.
Namespaces: `Unity.Netcode`, `Unity.Netcode.Components`, `Unity.Netcode.Transports.UTP`.

Start from the **multiplayer starter kit** (`unity_starter_kit_install {kit:"multiplayer"}`, then
`unity_multiplayer_scene`) instead of writing a NetworkManager setup yourself. It gives you
`NetworkBootstrap` (connection settings + command-line start), `NetworkPlayer` (sample
NetworkVariables + RPCs), `StarterNetworkTransform` (owner/server authority switch),
`ConnectionUI` (Host/Client/Server panel) and `NetworkConditions` (latency presets).

## Safety: loopback by default

- Local tests listen on **127.0.0.1** only (`UnityTransport.SetConnectionData(address, port,
  "127.0.0.1")`, done by `NetworkBootstrap`). Never commit a NetworkManager/UnityTransport with
  `ServerListenAddress: 0.0.0.0`, and never pass `"0.0.0.0"` as the listen address in code —
  `netcode_check` flags both. Listening on all interfaces lets every device that can reach the
  machine connect; that is the developer's explicit decision (`NetworkBootstrap › Allow remote
  connections`), not an agent's.
- Do not create Unity Gaming Services projects, Relay/Lobby allocations or keys.
- NGO has no authentication. If the design needs dedicated servers or public play, say so in your
  report (connection approval, Relay, anti-cheat are a separate feature).

## Authority model (decide per object, write it in the blueprint)

| | Server-authoritative (default) | Owner-authoritative |
|---|---|---|
| Who changes state | server/host only | the owning client |
| Responsiveness | input → RPC → server → sync (one round trip) | instant locally |
| Cheating | server validates everything | server trusts the client |
| Use for | health, score, inventory, doors, enemies | co-op player movement, cosmetic aim |

`StarterNetworkTransform.ownerAuthoritative` switches movement authority (overrides
`OnIsServerAuthoritative()`, same on NGO 1.x–3.x). Gameplay state stays server-written.

## NetworkVariable vs RPC

- **NetworkVariable<T>** = replicated *state* (late joiners get it). Declare and initialise in a
  `NetworkBehaviour`: `NetworkVariable<int> _hp = new NetworkVariable<int>(100);` (optional
  `NetworkVariableReadPermission` / `NetworkVariableWritePermission.Owner`). Only the server writes
  unless the write permission is Owner (then only the owner). React with
  `_hp.OnValueChanged += (old, now) => …` in `OnNetworkSpawn`, unsubscribe in `OnNetworkDespawn`.
  Value types / `FixedString*Bytes` / `INetworkSerializable` only — no class references, no `string`
  churn every frame.
- **RPC** = one-off *event or request*. Universal RPCs (NGO ≥ 1.8):
  `[Rpc(SendTo.Server)] public void FireRpc(Vector3 dir, RpcParams p = default)` — the method name
  **must end in `Rpc`**; legacy `[ServerRpc]`/`[ClientRpc]` need the `ServerRpc`/`ClientRpc`
  suffix. Validate on the server: `p.Receive.SenderClientId == OwnerClientId`, clamp inputs, apply
  cooldowns. Targets: `Server`, `Owner`, `NotOwner`, `Everyone`, `ClientsAndHost`, `NotServer`, `Me`.
  Do not use `RequireOwnership` (error-obsolete in NGO 3).
- Pattern: client **asks** with an RPC → server **validates and writes** a NetworkVariable →
  everyone **reacts** in `OnValueChanged`. Never mutate networked state from a plain
  MonoBehaviour or from a client without the right permission.
- Prediction caveat: NGO has no built-in client-side prediction/rollback. Owner-authoritative
  movement hides latency; server-authoritative movement feels delayed at 100 ms+. For fast
  competitive games, call out prediction/reconciliation as extra scope.

## Spawning

- Networked prefabs need a **NetworkObject at the root** and must be registered: the player prefab
  in `NetworkManager › Player Prefab` (registered automatically), everything else in a
  `NetworkPrefabsList` (the kit creates `Assets/_Project/Prefabs/Network/NetworkPrefabs.asset`; NGO
  can also maintain `DefaultNetworkPrefabs.asset`). Edit them via `unity_prefab_wire` or editor
  scripts — never YAML.
- Server only: `Instantiate(prefab).GetComponent<NetworkObject>().Spawn()` /
  `SpawnWithOwnership(clientId)`; despawn with `NetworkObject.Despawn()` (not `Destroy`).
- In-scene placed NetworkObjects are fine without registration.

## Testing

- **Multiplayer Play Mode** (Unity 6: `com.unity.multiplayer.playmode`, built into 6000.7):
  Window › Multiplayer › Multiplayer Play Mode → up to 4 virtual players in one Editor.
  Not available on 2022.3.
- **Standalone builds**: build once, then the studio's *Launch instances* action starts
  host + N clients (`-mpHost` / `-mpClient <i>`, tiled windows, all on 127.0.0.1, logs in
  `Logs/Multiplayer/`) — works on every Editor version; import those logs on the Crashes tab.
- **Network conditions**: `NetworkConditions` presets (None / Good 20 ms / Mobile 3G 200 ms ±40,
  3 % loss / Bad Wi-Fi 120 ms ±80, 8 % loss) through the Network Simulator of
  `com.unity.multiplayer.tools` (`[capabilities.netcode] network_simulator = true`). Unity
  Transport's `DebugSimulator`/`SetDebugSimulatorParameters` are obsolete no-ops — do not use
  them. The simulator only affects the Editor and development builds.
- Play Mode tests: start a host in `[UnitySetUp]`, assert NetworkVariable values after a few
  frames, `NetworkManager.Singleton.Shutdown()` in `[UnityTearDown]`.

## Before you finish

1. `netcode_check` → fix every error (missing NetworkObject, unregistered prefab, RPC suffix,
   NetworkVariable outside a NetworkBehaviour or uninitialised, writes without the right authority,
   all-interface listen address).
2. `unity_compile` (0 errors), then a host + client smoke test (Multiplayer Play Mode or two builds).
3. Report the authority model you used per object.
