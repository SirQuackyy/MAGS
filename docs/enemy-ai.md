# Enemy AI — behaviour trees

The **ai-behaviour** starter kit (`Assets/_Project/Scripts/Starter/AI/`, assembly
`Game.Starter.AI`, needs the core kit) runs behaviour trees on enemies. Trees are designed in
the studio's **Enemy AI** tab (or by the Unity Systems agent) as `Design/ai/<enemy>.toml`, built
into a `BehaviourTreeAsset`, and watched live while the game plays.

## Workflow

1. Setup → Starter kits → install **Enemy AI (behaviour trees)** (or `unity_starter_kit_install kit=ai-behaviour`).
2. Enemy AI tab → name an enemy → pick a template (melee grunt, ranged, coward/utility).
3. Edit: click a node → set arguments (`range=2.5`), add children, reorder, remove; declare
   blackboard keys (`alerted=bool`). **Save** writes flat TOML (hand comments are not kept —
   use *Open in editor* for free-form edits; the tab re-validates on reload).
4. **Build in Unity** → `Assets/_Project/AI/<Name>.asset` (refused while the tree has errors).
5. On the enemy: add **Game/AI/Enemy Brain**, assign the asset, patrol waypoints, optionally a
   NavMeshAgent (used when the scene has a baked NavMesh; otherwise simple steering). Tick
   *Movement 2D* for side-view/top-down 2D enemies (XY plane, sprite flips).
6. Press Play → **Find enemies** → click one to watch: nodes turn yellow (running), green
   (success) or red (failure); the running path and the live blackboard update ~4×/s.

## File format

```toml
name = "Grunt"
tick_rate = 10          # ticks per second (1..60)
root = "root"           # default: the first node
custom = ["Shoot"]      # project leaves registered in C# (optional)

[blackboard]            # your own keys: float, bool, vector3, object
alerted = "bool"

[perception]
sight_range = 14.0      # metres
sight_angle = 110.0     # full cone, degrees
hearing_radius = 5.0
lose_target_after = 4.0 # seconds without perceiving before `target` is cleared
eye_height = 1.6

[[node]]
id = "root"
type = "selector"
children = ["fight", "patrol"]

[[node]]
id = "fight"
type = "sequence"
children = ["sees", "chase"]

[[node]]
id = "sees"
type = "condition"
name = "CanSeeTarget"

[[node]]
id = "chase"
type = "action"
name = "Chase"
args = { stop_distance = 1.6 }

[[node]]
id = "patrol"
type = "action"
name = "Patrol"
```

JSON works too, flat (`"nodes": [...]`) or nested (`"root": {"type": "selector", "children": [...]}` —
ids are generated from names).

### Reserved blackboard keys (written by `EnemyBrain`)

| key | type | meaning |
|---|---|---|
| `self` | object | the enemy |
| `target` | object | the Player-tagged (or assigned) target while perceived |
| `can_see` / `can_hear` | bool | sight cone + line of sight / hearing radius or a reported noise |
| `last_seen`, `has_last_seen` | vector3, bool | last perceived position (Search clears the flag) |
| `health` | float | own `Health.Normalized` (1 without Health) |
| `home` | vector3 | spawn position |

Game code can report noises: `EnemyNoise.Report(position, radius)`.

### Built-in leaves

Actions: `Patrol {speed, wait, loop}` (never finishes — use it last), `MoveTo {key, speed, stop_distance}`,
`Chase {target, speed, stop_distance}`, `Attack {target, range, damage, cooldown}` (IDamageable),
`Flee {from, distance, speed}`, `Search {at, duration, speed}`, `Wait {seconds}`, `LookAt {key, turn_speed}`,
`SetBool {key, value}`, `ClearKey {key}`, `Log {message}`.
Conditions: `CanSeeTarget`, `CanHearTarget`, `InRange {target, range}`, `HealthBelow {value}`,
`HasKey {key}`, `IsTrue {key}`, `CompareFloat {key, op, value}`, `Chance {p}`.

Custom leaves: implement `IBTAction` / `IBTCondition`, register them
(`BTRegistry.RegisterAction("Shoot", (data, board) => new ShootAction(data))` in a
`[RuntimeInitializeOnLoadMethod]`), and list the name under `custom = [...]`.

## Tick semantics

Every tick starts at the root (the studio's simulator `ai_tree::sim` follows the same rules,
and `ai_tree_check {simulate}` dry-runs a tree with scripted results):

* **selector** — reactive by default: children are tried in order every tick; the first that
  returns success/running wins and a different running child is aborted (`reactive = false`
  resumes at the running child). All fail → failure.
* **sequence** — resumes at its running child, but first re-checks the *conditions* before it
  (guards — a lost target stops a running Chase). `reactive = true` re-runs every earlier child.
* **parallel** — `policy = "all"`: first failure fails, all successes succeed; `"one"`: first
  success wins. Finished children are not re-ticked until the parallel completes.
* **utility** — each child's score is the product of its `considerations`
  (`{ key, curve = linear|inverse|step|bool, min, max, threshold, weight }`); the best runs; a
  running child is only replaced by one scoring more than `current × (1 + hysteresis)`.
* **inverter**, **succeeder**, **repeater** (`count`, `until = "success"|"failure"`, forever
  otherwise), **cooldown** (`seconds`, fails while cooling down).
* Aborting a node stops its running descendants (actions stop moving).

## Checks (`ai_tree_check`, the tab's findings)

Errors block Build: unknown node types/leaves, missing arguments, undeclared or mistyped keys,
reserved keys redeclared with another type, missing children, decorators without exactly one
child, cycles. Warnings: children that can never run (after a child that can't fail in a
selector, or can't succeed in a sequence — e.g. anything after Patrol), repeaters without an
exit under a parallel, parallels that can never finish, orphans, nodes with several parents.

## Agents

* `ai_tree_check {path | tree, simulate?, catalog?}` — Unity Systems, QA.
* `ai_tree_build {path, asset?}` — Unity Systems.
* `ai_debug {action: list | watch | stop, agent, since}` — Unity Systems, QA (with
  `unity_play_step` to drive the player while watching an enemy react).
