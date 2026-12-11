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
