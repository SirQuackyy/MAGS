# Feel tuner — character movement in designer terms

The **Feel tuner** tab describes how the player character moves in the numbers designers
think in, shows the jump arc, and writes a `CharacterFeel` asset (core starter kit,
`Game.Starter.CharacterFeel`) that `PlatformerController2D` and `ThirdPersonController` read
when it is assigned to their **Feel** field.

## Inputs

| field | meaning |
|---|---|
| Jump height | metres from take-off to the apex of a full jump |
| Time to apex | seconds from take-off to the apex |
| Time to fall | seconds from the apex back to take-off height |
| Jump cut | share of upward velocity kept when jump is released early (1 = fixed-height jumps) |
| Terminal velocity | maximum fall speed (m/s) |
| Coyote time | jump still allowed this long (ms) after walking off a ledge |
| Jump buffer | a jump pressed this long (ms) before landing still happens |
| Max run speed | m/s |
| Time to max speed / time to stop | seconds of acceleration / deceleration |
| Air control | share of ground acceleration available in the air |
| Dash distance / duration | metres and seconds (0 distance = no dash; Sprint press dashes in the 2D controller) |

## Formulas

The studio (`studio_core::feel_tuner`) and `CharacterFeel.cs` compute the same values:

* rising gravity `g_up = 2·h / t_apex²`, jump velocity `v0 = 2·h / t_apex`
* falling gravity `g_down = 2·h / t_fall²` (the "fall multiplier" is `g_down / g_up`)
* ground acceleration `max_speed / accel_time`, deceleration `max_speed / decel_time`,
  air acceleration `ground acceleration × air_control`
* releasing jump while rising multiplies the upward speed by `jump_cut`, so the shortest hop
  reaches `h · jump_cut²`
* falls are clamped at `terminal_velocity` (the preview and air time account for it)
* dash speed `dash_distance / dash_duration`
* Unity 2D: `Rigidbody2D.gravityScale = g / |Physics2D.gravity.y|`

## Presets

Snappy, Floaty, Heavy and Precise are starting points; "Compare arc with" overlays one on the
preview. Saved designs go to `Design/feel/<name>.toml`.

## Live tuning

All `CharacterFeel` fields are `[Tweakable]`: open the **Tweak** tab while playing to adjust
them with sliders; when Play Mode ends the studio asks which changes to keep.

## Agents

`feel_profile {action: presets | derive | save | apply, design | preset | name}` (Unity Systems)
returns the derived physics and design warnings, saves designs and applies them in the Editor
through the bridge's `feel_profile_apply`.
