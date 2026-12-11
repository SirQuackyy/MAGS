# Adaptive music

Music that follows the game: layers fade in as the action heats up, and the
music switches between situations (explore, combat, boss…) on the beat.

```
Design/music/Main.toml            ← the music project (source of truth, committed)
Assets/_Project/Audio/Music/Main/ ← stems the studio generates/imports + the built assets
  explore_pads.wav …              ← one stem per layer, exactly N bars long
  Main.asset                      ← MusicSet (states, transitions, stingers, parameters)
  Main_explore.asset …            ← one MusicCue per cue (layers + clips)
```

## The pieces

| piece | what it is | example |
|---|---|---|
| **Cue** | a loop of `bars` bars at `bpm`, made of stem layers (or a one-shot: `looped = false`) | *Exploration*, 100 BPM, 16 bars |
| **Layer** | one stem, audible over an intensity range (`min`–`max`), fading over `fade` with a `curve` | drums from 0.30, lead from 0.60 |
| **State** | a game situation → which cue plays and the allowed intensity range | `combat` plays *Combat*, 0–1 |
| **Transition** | how `from → to` switches: `sync` (immediate / next beat / next bar / end of phrase), `crossfade_s`, optional `via_stinger`, optional `via_segment` (a one-shot cue in between); `*` = any state | `* → combat`: next bar, 0.5 s, stinger *alert* |
| **Stinger** | a one-shot accent on the beat/bar grid | *alert*, *level up* |
| **Parameter** | a custom 0–1 control layers can follow instead of intensity | `danger` brings in a drone |

State changes without a rule use **next bar + 1 s crossfade**. Transitions
land on the grid of the cue that is playing; with a segment, the old cue fades
out under the segment and the new cue starts at full volume when it ends.

## Using the Music tab

1. **Start a project** — pick a template (Action: explore → tension → combat
   with a victory jingle and an alert stinger; Calm: day/night with a danger
   parameter; or Empty). Everything saves to `Design/music/<name>.toml` as you
   go.
2. **Give each layer a sound** — *Generate with AI* (ElevenLabs music, needs
   `ELEVENLABS_API_KEY` in Toolchain → API keys; uses credits) writes a WAV
   fitted to the cue's exact length; the prompt already carries the tempo,
   metre, key, mood and length (add your own words under *AI notes*). Or
   *Import files…* / drop audio files on the window: each file becomes a layer
   (the role is guessed from the name).
3. **Analyze** — detects each stem's tempo, checks every stem is exactly the
   cue length (otherwise the layers drift apart when they loop), loudness and
   loop points. Every finding has a fix button (*Fit to 16 bars*, *Use 128
   BPM*, *Set 32 bars*, *Smooth the loop point*). *Master all* normalises the
   stems to −14 − 10·log10(layers) LUFS each, so the full mix sits near −14
   LUFS, without changing their length.
4. **Listen** — *Play* (Space) loops the cue's stems together, sample-aligned;
   click the **intensity** slider (or ↑/↓) and hear layers come in and out.
   M / S mute and solo the selected lane. Each lane shows its waveform on the
   bar grid and its intensity range underneath, with the current value marked.
   (Preview needs the Windows or macOS build.)
5. **States & transitions** — the graph shows states (the starting state
   first) and rules as arrows ("next bar · 0.5 s crossfade · stinger alert");
   click a state or a rule to edit it in the inspector.
6. **Build into Unity** — needs the open Editor and the **Adaptive music**
   starter kit (Setup → Starter kits). It creates/updates the MusicSet and one
   MusicCue per cue. If you changed those assets in Unity since the last
   build, the studio asks before overwriting them; untick *Managed By Studio*
   on an asset to keep it as it is.
7. **Hook it up** — add a `MusicDirector` to your first scene, assign the
   MusicSet, then *Copy gameplay hooks* and paste.
8. **Live** — in Play Mode the right column shows the state, the next switch,
   intensity, the beat pulse and each layer's volume; force a state, fire a
   stinger or send the slider's intensity to the game.

Validation runs on every change and explains each problem with a fix hint;
only errors (red) block the build.

## Gameplay code

```csharp
using Game.Starter.Music;

MusicDirector.Instance.SetState("combat");          // rules decide when + how
MusicDirector.Instance.SetIntensity(threat);         // 0..1, smoothed
MusicDirector.Instance.SetIntensity(1f, 0.2f);       // custom smoothing (0 = jump)
MusicDirector.Instance.SetParameter("danger", 0.8f);
MusicDirector.Instance.TriggerStinger("alert");      // on its beat/bar grid
MusicDirector.Instance.OnBar += bar => SpawnWave();  // sync gameplay to the music
MusicDirector.Instance.OnBeat += beat => PulseUI(beat == 0);
```

Or no code: a `MusicZone` (trigger collider, 3D or 2D) switches state while the
player is inside and switches back on exit.

`masterVolume` and the smoothing override on the MusicDirector are
`[Tweakable]` — tune them live in the Tweak tab. Route the stems through a
mixer group with *Output*.

## How playback works (runtime)

* Stems start with `AudioSource.PlayScheduled` on the `AudioSettings.dspTime`
  clock ~0.1 s ahead, so every layer of a cue starts on the same sample.
* Each frame, a layer's volume = crossfade envelope × layer curve at the
  current intensity/parameter × layer volume × master volume.
* Crossfades between cues use an equal-power curve. A newer `SetState` before
  a switch lands replaces the pending one.
* `MusicTiming.cs` holds the beat/bar/phrase math and the gain curves; the
  studio's `studio-core` `music::timing` / `music::mix` implement the same
  formulas and are unit-tested.

## Example

```toml
name = "Main"
default_state = "explore"
smoothing_s = 1.5

[[cue]]
id = "explore"
title = "Exploration"
bpm = 100.0
bars = 16
key = "D minor"
mood = "adventurous, light, curious"

[[cue.layer]]
id = "pads"
role = "pads"
file = "Assets/_Project/Audio/Music/Main/explore_pads.wav"
min = 0.0
max = 1.0

[[cue.layer]]
id = "percussion"
role = "percussion"
file = "Assets/_Project/Audio/Music/Main/explore_percussion.wav"
min = 0.5          # comes in at 0.5 …
max = 1.0
fade = 0.1         # … blending over 0.4–0.5
curve = "smooth"

[[state]]
id = "explore"
cue = "explore"
intensity = 0.2
max = 0.6

[[transition]]
from = "*"
to = "combat"
sync = "next_bar"
crossfade_s = 0.5
via_stinger = "alert"

[[stinger]]
id = "alert"
file = "Assets/_Project/Audio/Music/Main/stinger_alert.wav"
sync = "next_beat"
```

## Agents

The audio-sound agent edits projects (`music_project`), checks stems
(`music_analyze`, `music_fix`) and builds (`music_build`); Unity Systems reads
`music_hooks` to wire gameplay. Agent-generated stems go through the normal
review queue; after *Accept & Import* they move to
`Assets/_Project/Audio/<idea>/` and *Relink* (or `music_project
{action:"relink"}`) updates the paths.

## Not included

* **Stem separation** (splitting a finished track into drums/bass/…) — Demucs
  would need PyTorch (~2 GB) plus minutes of CPU per song; generate or export
  separate stems instead.
* Tempo detection is a suggestion — music without a clear pulse (pads,
  ambience) reports "no clear beat"; set the tempo by hand.
