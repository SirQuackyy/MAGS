# Unity Systems MEMORY

## Project namespaces & assemblies
- (example) Root namespace `Game`; modules `Game.Core`, `Game.Player`, `Game.Combat`, `Game.UI` — one `.asmdef` each.

## Existing core classes
- (example) `PlayerController` (Game.Player) — thin adapter over pure `PlayerMotor`.
- (example) `DamageSystem` (Game.Combat) — raises `DamageEventChannelSO` on hit.
- (example) `SaveManager` (Game.Core) — JSON save, versioned schema; additive fields only.

## Input System action maps
- (example) `Gameplay`: Move (Vector2), Look (Vector2), Jump, Dash, Attack, Interact; `UI`: Navigate, Submit, Cancel, Pause.

## Physics layer matrix
- (example) Layers: Default, Player, Enemy, Projectile, Environment, Trigger. Projectile ignores Projectile and Trigger.

## Unity API gotchas in this repo
- (example) Domain reload is disabled in Enter Play Mode Options — reset static state with `[RuntimeInitializeOnLoadMethod(RuntimeInitializeLoadType.SubsystemRegistration)]`.
