# Gameplay cameras & abilities

Two designers that turn small TOML files into working Unity setups. Both are a studio
tab **and** agent tools, so you can do it yourself or ask an agent ("give the boss fight a
lock-on camera", "add a frost spell that kills grunts in about four seconds").

## Cameras (`Design/cameras/<set>.toml`)

A camera **set** is one or more **rigs** — one per gameplay state — plus the blends between
them. Start from a preset in the Cameras tab (Action 3rd person, Cozy isometric, Tight
platformer, Twin-stick) or with `camera_rig action=from_preset`.

```toml
name = "player"
default_state = "explore"
default_blend = 0.6          # seconds, style default_style (ease-in-out)
shake = "feel"               # add the feel kit's CameraShake to the main camera

[[rig]]
id = "explore"
kind = "third-person"        # third-person first-person top-down isometric side-scroller lock-on aim cinematic
follow = "Player"            # hierarchy path
distance = 4.5
shoulder_offset = [0.6, 0.2, 0.0]
damping = [0.1, 0.25, 0.3]
noise = "handheld"           # none | handheld | strong

[[rig]]
id = "aim"
kind = "aim"
follow = "Player"

[[transition]]
from = "*"                   # any rig
to = "aim"
blend = 0.15
style = "ease-out"           # cut ease-in-out ease-in ease-out linear
```

Per kind (anything left out gets a sensible default; `camera_rig action=get` shows the
resolved values):

| kind | key settings |
|---|---|
| third-person / aim | `distance`, `shoulder_offset`, `vertical_arm`, `camera_side` (−1 left … 1 right), `collision`, `collision_radius`, `orbit = true` (free orbit, Cinemachine 3) |
| first-person | `follow` = the head; mouse/stick look |
| top-down | `height`, `pitch` (degrees down), `yaw` |
| isometric | `pitch` (35.264 = true isometric), `yaw` (45), `distance`, `orthographic`, `ortho_size` |
| side-scroller | `ortho_size` or `fov`+`distance`, `dead_zone` / `soft_zone` (screen fractions), `screen_position` (0..1, y from the bottom), `look_ahead` (s), `look_ahead_smoothing`, `bounds = { min = [x, y], max = [x, y] }` |
| lock-on | `follow` (player) + `targets` (e.g. `["Enemies/Boss"]`), `distance`, `height`, `framing_size` |
| cinematic | `cutscene = "<name>"` (a Design/cutscenes script built with cutscene_build), `return_to` |

**Build in Unity** creates `CameraRig_<set>` in the open scene: a `Rig_<id>` object per rig
with the `cameras` starter kit's `StudioCameraRig`, and

* with **Cinemachine 3** (Unity 6 / 2022.3) a configured `CinemachineCamera` per rig
  (ThirdPersonFollow, OrbitalFollow, PanTilt, Follow, PositionComposer + Confiner2D,
  TargetGroup + GroupFraming, Perlin noise) and custom blends on the `CinemachineBrain`;
* with **Cinemachine 2.x** the same with `CinemachineVirtualCamera`;
* without Cinemachine the kit moves the main camera itself (same blends and damping).

Gameplay code switches states with:

```csharp
using Game.Starter.Cameras;
StudioCameraDirector.Main.SetState("combat");
```

**Preview frames** renders the main camera's view from every rig. In **Play Mode**, "Live
status" shows the live state; − / + change FOV and distance immediately and **Keep** writes
the value back into the TOML (agents: `camera_rig_live` and `camera_rig action=keep_live`).

## Abilities & weapons (`Design/abilities/<set>.toml`)

```toml
name = "player"
damage_types = ["physical", "fire", "ice"]
[[resource]]                      # mana, stamina, ammo …
id = "mana"
max = 100.0
regen = 5.0
[stats]
power = { base = 10.0, per_level = 2.0 }
[[status]]
id = "burn"
duration = 3.0
tick = 1.0
tick_damage = 5.0
damage_type = "fire"
max_stacks = 3
[[archetype]]                     # enemies for time-to-kill
id = "brute"
hp = 400.0
armor = 4.0
resist = { physical = 0.3, fire = -0.25 }
[[ability]]
id = "fireball"
cost = { resource = "mana", amount = 20.0 }
cooldown = 4.0
windup = 0.3
active = 0.1
recovery = 0.3
targeting = "projectile"          # self direction target area projectile
projectile_speed = 22.0
hooks = { vfx = "Fireball", sfx = "fireball_cast", animation = "Cast", feel = "hit" }
[[ability.effect]]
kind = "damage"                   # damage heal status knockback spawn modifier
amount = 40.0
damage_type = "fire"
scaling = { stat = "power", per_point = 1.5 }
[[ability.effect]]
kind = "status"
status = "burn"
```

Weapons use `kind = "weapon"` with `fire_rate`, `magazine` and `reload`. Combos:
`combo_next` + `combo_window` (press the same ability again inside the window), and
`combo_only = true` on the follow-up.

### How the numbers are computed

* A cast takes `windup + active + recovery`; the cooldown starts with the cast, so one use
  per `max(cooldown, cast)`. A resource with `regen` caps that at `cost / regen`.
* Weapons fire every `1 / fire_rate`; a magazine adds `reload` per magazine.
* Damage per hit: `(amount + per_point × stat at the level) × (1 − resistance) − armor`,
  never below 0. A status applied every use reaches
  `min(max_stacks, stacks × duration / cycle)` steady stacks.
* **Time to kill** = archetype hp ÷ sustained DPS. **Findings** flag abilities above 3× the
  median DPS, free fast abilities with no downside (spam), `combo_only` abilities nothing
  chains into, and endless combo loops.

**Build in Unity** writes `Assets/_Project/Abilities/<set>/` — an `AbilityDefinition` per
ability, `StatusEffectDefinition`s, a `ResistanceProfile` per archetype and
`<set>_Database` — for the `abilities` starter kit (installed automatically). It works with
Unity closed; when the Editor is open it also imports the assets, links spawn prefabs and
checks every asset. Runtime:

```csharp
using Game.Starter.Abilities;
// player: AbilityRunner + ResourcePool + StatBlock (database = player_Database)
// enemies: DamageReceiver (profile = brute) + StatusEffectController + Health
runner.TryActivate("fireball");
```

`AbilityRunner.onActivate` / `onHit` are UnityEvents that `feel_apply` wires to camera
shake and hit-stop; its `Hook` event names the VFX/SFX to play.
