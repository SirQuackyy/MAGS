# Cutscenes and playtest heatmaps

## Cutscenes

A cutscene is a shot list in `Design/cutscenes/<name>.toml` (or a `.md` file
with one fenced `toml` block). Write it in the studio's **Cutscenes** tab
(+ New cutscene), or have the ideation agent write it with `cutscene_script`.
The animation agent, or **Build in Unity**, turns it into a Timeline in the
open scene.

```toml
name = "intro"               # A–Z a–z 0–9 - _ (defaults to the file name)
title = "The Gate Opens"
scene = "Assets/_Project/Scenes/Level1.unity"   # optional; default: the open scene
letterbox = 0.12             # bar height / screen height (0 = none, ≤ 0.25)
fade_in = 1.0                # from black at the start
fade_out = 1.5               # to black at the end
default_blend = 0.5          # blend seconds between shots (0 = hard cuts)

[[shot]]
id = "establish"
duration = 4.0
camera = "wide"              # wide | medium | close | over-shoulder | dolly-in | orbit | tracking
subject = "Environment/Gate" # hierarchy path; offsets are in its local (yaw) frame
description = "Ruined gate at dawn"   # storyboard prompt + notes

[[shot]]
id = "hero"
duration = 3.0
camera = "close"
subject = "Characters/Hero"
blend = 1.0                  # blend into this shot (overrides default_blend)
dialogue = [{ line = "hero_intro_01", audio = "Assets/_Project/Audio/Voice/hero_intro_01.wav", at = 0.3, speaker = "Hero", text = "It's open." }]
animations = [{ target = "Characters/Hero", clip = "Assets/_Project/Art/Animations/Hero_Look.anim", at = 0.0 }]
triggers = [{ target = "Environment/Gate", trigger = "Open", at = 2.5 }]  # Animator.SetTrigger
signals = [{ name = "GateOpen", at = 2.5 }]

[[shot]]
id = "circle"
duration = 6.0
camera = "orbit"
subject = "Characters/Hero"
orbit_degrees = 180
```

You can also set these per-shot keys: `look_at` (path; the default is the
subject), `position` (a world position for shots without a subject, which then
need `look_at`), `offset` (overrides the preset's camera offset), `fov`,
`fade_in` / `fade_out` (dip to black at this shot's cuts) and `storyboard`
(an image path). All times inside a shot are seconds from the shot's start.

| preset | camera (subject frame: +z = subject's forward) | look height |
|---|---|---|
| wide | (0, 2.5, 10), 50° | 1.0 |
| medium | (0, 1.6, 3.5), 40° | 1.4 |
| close | (0, 1.6, 1.4), 30° | 1.55 |
| over-shoulder | (0.55, 1.75, −1), 40°; aims 5 m ahead or at `look_at` | 1.5 |
| dolly-in | (0, 1.6, 6) → 40 % of the distance, 35° | 1.5 |
| orbit | radius 5, height 2, sweeps `orbit_degrees` (default 90), 40° | 1.2 |
| tracking | (−1.2, 1.8, −4) following the subject, 45° | 1.2 |

### Edit camera keys and optional Animator cues

In the flagged Studio editor, open **Tools → Animation → Cutscenes**. Select a shot in the saved storyboard and choose **Camera keys**. The ruler uses 30 frames per second for steps. Click the ruler to seek or select a key on a curve. **Insert here** copies the position on the guide. **Move here** retimes the selected key. Adjust X, Y and Z, move a frame at a time, or remove a key. Undo and Redo affect the open draft. **Reset to preset** restores procedural camera motion. **Cancel** leaves the saved script alone.

**Save keys** updates the selected script after checking its revision. **Build in Unity** generates the Timeline and its animation clips. A camera with a subject uses the subject's position and yaw at build time. A shot with a world position and a look-at target uses world coordinates. Tracking keeps control of movement while it follows a subject. Choose another preset before editing its path.

Choose **Exact values** to enter the elapsed time and XYZ for the selected key. The graph previews valid edits. Apply updates the local draft in one Undo step. Overlapping times stay in the form for correction. The camera draft and script have separate save actions.

Use **Position** to choose how Unity moves between the shot’s authored keys.

| Mode | Position between keys |
| --- | --- |
| Auto | The graph shows a straight guide. Unity eases two-key motion and uses clamped automatic tangents for longer paths, including generated boundary keys. |
| Linear | Each segment moves at a constant rate. |
| Hold | The previous position holds until the next key, then changes immediately. |

Choosing Linear or Hold on a preset captures its displayed keys. **Reset to preset** restores procedural motion and Auto. The other camera settings, including aim, stay independent. Building Linear or Hold requires a current, attached Timeline-enabled AgentBridge. Existing scripts omit the mode and use Auto.

The camera holds the first pose through any incoming blend and up to the first key, and holds the last pose through the end of the shot. A single key gives a fixed position. With no override, the existing procedural shot behavior is unchanged.

An example shot with a camera move and an optional trigger follows. Remove the triggers line to leave the Animator alone.

```toml
[[shot]]
id = "arrival"
subject = "Actors/Host"
duration = 3.0
camera = "medium"
camera_interpolation = "linear"
camera_keys = [
  { t = 0.0, offset = [0.0, 1.6, 5.0] },
  { t = 1.2, offset = [0.5, 1.8, 4.0] },
  { t = 3.0, offset = [0.0, 1.6, 3.5] },
]
triggers = [{ target = "Actors/Host", trigger = "Wave", at = 1.2 }]
```

Times start at the cut. Supply up to 256 strictly increasing keys per shot, at least one millisecond apart. The script retains subframe precision. The bridge plan rounds time to milliseconds. Arrays with internal comments or nested key tables can be edited in the script to preserve their formatting.

For an optional Animator transition, choose **+ Animator trigger** on the shot card. Enter the exact hierarchy path and time from the cut. With the corresponding scene open in Unity Edit Mode, choose **Check in Unity** to read the attached controller’s Trigger names. A transition such as *Idle → Lit* describes where the parameter appears. Other conditions or exit times may affect the outcome. Choose a Trigger to recheck the snapshot and fill the parameter field. You can also enter its case-sensitive name manually while offline. Review the cue and apply it to the open script. Use **Save script** before building. The attached Unity Editor checks the path and the actual controller. The controller determines whether the transition fires, which state follows and how long the blend takes. MAGS leaves the controller graph intact. The builder preserves developer reactions, warns about invalid or conflicting links and skips unsafe bindings. A matching generated root and director are required before replacing an existing Timeline. Shared playables on other loaded directors are protected.

In the Signals lane, a diamond marks an Animator Trigger. Select it to
see the target, parameter, exact Timeline time and time since the shot cut.
**Go to Shot** selects the owning camera cut. You can still use ordinary
signals or clips without linking a controller. Two cues for the same
target and Trigger cannot fire on the same Timeline millisecond.

### Protecting work in Unity

Save any outstanding scene edits in Unity before you build. The desktop
and animation tools check the same script again before sending a request.
Open the matching project in Unity Edit Mode with the current AgentBridge.
If the script, project or compiled plan has changed, review it again before
building or requesting a contact sheet.

If Unity reports an ownership conflict, leave the original in place. Give
the new script and file a unique name to produce a separate Timeline.
This also works for a legacy Timeline without a saved ownership record.
Rebuild checks cover the saved playable, generated tree, owning scene,
loaded directors and persistent reactions that would lose their targets.
An unchanged hierarchy does not prove that every property is unchanged.
Keep a separate named version when hand-tuning generated components.
After a missing build receipt, inspect the scene and generated asset
before deciding whether another build is needed.

**What gets built**

- The Timeline asset is `Assets/_Project/Cutscenes/<name>/<name>.playable`, on
  a PlayableDirector under `Cutscene_<name>`.
- **Cinemachine 3** (when installed): one CinemachineCamera per shot, with
  blends wherever shots overlap. Look-at and tracking follow characters live.
- **Without Cinemachine 3:** plain cameras with hard cuts.
- Animation tracks for character clips and audio tracks for voice lines.
- A Signals track: `Line.<id>` per dialogue line, `<Target>.<Trigger>`
  (already wired to `Animator.SetTrigger`), plus your own signals. Wire the
  rest in the SignalReceiver on `Cutscene_<name>`; rebuilding keeps those
  reactions.
- A letterbox + fade overlay (uGUI).

Camera positions come from where the subjects stand when you build, so
rebuild after moving characters. Play the cutscene from code with
`GetComponent<PlayableDirector>().Play()`.

The **contact sheet** (Cutscenes tab, or `cutscene_preview`) scrubs the
director in Edit Mode, renders the live camera at the middle of every shot, and
then restores the scene. Overlay UI such as the letterbox does not appear in
camera renders.

In the new editor, **Inspect Unity frame** on a shot opens the corresponding
camera render in Preview. Browse the other shots in cut order. The last item
is the complete sheet. **Inspect full contact sheet** opens just the overview.
The editor keeps temporary copies so that routine bridge cleanup cannot
silently replace an image. A new Build or Contact Sheet request retires
the previous sheet, even if the new operation fails. A failed save leaves
the scene available in Unity for recovery. A build with saving disabled
requires an already open scene.

For a recorded `cutscene_preview` run, choose **Inspect saved capture**
from the Workflow event. Review shows the retained contact sheet and the
individual camera frames beside Scene. Each frame filename includes its
shot and sample time. Press Escape to return to the original event.

**Storyboards:** *Generate storyboard* makes one concept frame per shot that
has none (≤ 12 per click). It uses the OpenAI Images API with your
`OPENAI_API_KEY` (each image is a paid call) and the style bible. Frames are
saved to `Design/cutscenes/<name>/storyboard/<shot>.png` with a
`.png.json` provenance file.

## Playtest heatmaps

**Recording.** Every playtest recording (Playtests tab, Unity's *Record
playtest*, AI playtests) stores in `Tests/Replays/<name>/log.json`:

- the `Player`-tagged object's position four times a second;
- events from `Game.Starter.StudioTelemetry.Event(name, position)`. The
  starter `Health` component reports `damage`, `player_damage`, `death` and
  `player_death`. Add your own calls for pickups, checkpoints and similar;
  they do nothing outside the Editor and development builds;
- the commit, branch and app version.

**Rendering.** In the **Heatmaps** tab:

1. Pick a level.
2. Run *Capture level map* once. It renders an orthographic top-down view (a
   front view for 2D) in the open Editor, stored locally in
   `.gamedev-studio/heatmaps/maps/`.
3. Pick a layer: time spent, deaths, or any event name.
4. Filter by date, build or recording.
5. Render.

*Export PNG* writes `Docs/Playtests/heatmap-<level>-<layer>-<date>.png`.
Death markers (×) are drawn on the time-spent layer. Hot spots are listed in
world coordinates (x, z for 3D; x, y for 2D).

**Agents.** The QA and ideation agents use `playtest_heatmap`, which returns
the same image, the hot spots and coverage for each recording.
