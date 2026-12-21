# Narrative, dialogue & progression

Two studio panels and four MCP tools help with story-heavy games:

| | what | where |
|---|---|---|
| **Narrative** tab | ink dialogue lints, knot graph, line ids, character bibles, subtitles, voice lines, "Write dialogue…" | `Assets/_Project/Narrative/**/*.ink`, `Design/characters/*.md` |
| **Progression** tab | quest / area / item / ability graph, soft-lock and reachability analysis, critical path, ability-gate order | `Design/progression.toml` |

**Ink playthrough**, **Sync subtitles** and the optional ScriptableObject quest import
use the Unity Editor. The branch map, transcript and dialogue lints work offline.

## ink

Turn on the **ink (narrative & dialogue)** capability (Capabilities tab) to install
[inkle's ink-unity-integration](https://github.com/inkle/ink-unity-integration) — MIT,
pinned to the `upm` branch at its 2.0.0 tag (commit `73cc147…`, Unity 2022.3+) — and give
the writer, Unity Systems and Audio agents the `ink-narrative` skill. ink 2.0 imports each
`.ink` file as an `InkFile` asset; game code runs it with
`new Ink.Runtime.Story(inkFile.storyJson)`.

Conventions the tools rely on:

* `main.ink` declares the `VAR`s and `INCLUDE`s one file per chapter/scene.
* Every spoken line has `#speaker:Name` (or starts with `Name: ` where Name has a bible).
* Every line has a stable `#id:<scope>_<hash>` — **Add missing line ids** (or the
  `dialogue_lines {addIds:true}` tool) adds them: at the end of the line, or on a line of
  its own right above a line that ends in a divert (ink tags run to the end of the line, so
  a trailing tag would swallow the divert; tags above a line belong to it). Existing ids are
  never changed; choices and gathers that divert are listed for a manual id.
* The id is the shared key: the voice clip is `<id>.wav`, the subtitle is the `Dialogue`
  string-table entry `<id>`.

### Play through an imported story

Open Narrative beside Scene, select the main Ink file and choose **Play Ink story**.
Read the current passage and tags, then choose a branch or use **Continue** when available.
**Restart story** clears the preview’s variables and begins a fresh run.

Playthrough uses the compiled Ink asset in the attached Unity Editor. It requires the
project’s Ink Unity Integration package and runs in memory with no game callback bindings.
A changed import invalidates the current run. Restart after importing changes or losing
the connection. The static branch map remains available when Unity is disconnected.

### Lints (`dialogue_check`)

| kind | severity | meaning |
|---|---|---|
| `unknown-target` | error | `-> x` where no knot, stitch or label `x` exists (variables / divert parameters are fine) |
| `duplicate-id` | error | two lines share an `#id:` |
| `missing-include` | error | `INCLUDE` names a file that doesn't exist |
| `unreachable` | warning | a knot/stitch nothing diverts to (tunnels, threads and `VAR x = -> knot` count) |
| `loose-end` | warning | a knot/stitch whose flow runs out without `-> END` / `-> DONE` / a divert |
| `choice-nowhere` | warning | a choice whose content doesn't divert and no gather follows it |
| `no-start` | warning | the main file has no top-level content (add `-> first_knot`) |
| `unused-variable`, `unused-function`, `unknown-speaker` | info | |

The checker is a structural parser for the ink subset above, not the ink compiler — the
Unity importer still reports compile errors. Loose ends follow the weave: choices at depth
*d* flow into the next gather of depth ≤ *d*; tunnels (`-> t ->`) and threads (`<- t`) don't
end a flow, `->->` does.

### Characters

`Design/characters/<slug>.md`:

```markdown
---
name: Ann
voiceId: JBFqnCBsd6RMkjVDRZzb     # ElevenLabs voice (voice_list); empty until chosen
voiceModel:                       # optional, default eleven_multilingual_v2
aliases: [Annie, The Captain]
---
# Ann
## Voice
## Vocabulary
## Goals
```

**Write dialogue…** starts the 2D / UI Design agent in *narrative mode* on the brief (Quick
Edit path: you review the diff before it reaches your project). Its prompt carries every
bible and the rules: speaker tags, every flow ends, `dialogue_check` clean, ids via the tool.

### Voices

**Generate voices…** plans first and asks: *N lines, ≈ C characters of ElevenLabs credit*
(text-to-speech is billed per character), unchanged lines, speakers without a `voiceId`,
lines without ids, dynamic lines (`{…}`, skipped). On confirm the studio calls ElevenLabs
with your `ELEVENLABS_API_KEY` (Settings → API keys) and writes
`Assets/_Project/Audio/Voice/<id>.wav` + `<id>.provenance.json` (text hash, voice, model)
into your project. The Audio & Sound agent's `voice_lines_generate` does the same into its
staging folder and submits the clips for Tier-2 review. A clip is regenerated only when the
text, voice or model changed (hash in the sidecar); at most 300 lines per run.

**Find voice takes** scans the selected story for saved project recordings. **Preview voice
take** puts the speaker, line ID and line text above that exact recording's waveform beside
Scene. The provenance label reports whether the saved take matched the line when scanned.
Click the waveform to move the listening cue or use Play, Stop and Loop test. The clip clock
shows recording time. Runtime subtitle cues use the project's own timing.

### Subtitles

**Sync subtitles** (or `dialogue_lines {syncSubtitles:true}`) writes every line with an id
into the `Dialogue` String Table Collection (created if missing; needs
`com.unity.localization`) in the source locale, as `Speaker: text`. The Localization tab
then translates it like any other table, and the accessibility subtitle check finds one
entry per voice clip.

## Progression graph

`Design/progression.toml` (**Create template** writes a starter):

```toml
start = "village"                 # default: the first area
goal = "quest:defeat_warden"      # default: the last `main = true` quest

[[areas]]
id = "village"

[[connections]]                   # or [[gates]] with an id
from = "village"
to = "forest"
requires = ["item:lantern"]       # item:/ability:/flag:/quest:, or a bare unique id
consumes = []                     # items used up when passing
one_way = false                   # drops, collapsing bridges

[[items]]                         # also [[abilities]], [[flags]]
id = "lantern"
found_in = "forest"               # else only from quest rewards
consumable = false
missable = false
collectible = false               # cosmetic: never an "unused reward"

[[quests]]
id = "intro"
area = "village"
requires = []
consumes = []
rewards = ["flag:met_elder"]
unlocks = ["quest:next"]          # sugar: next requires this quest
main = true
missable = false
```

`progression_check` / the panel run a monotonic "what can a player get, in which wave"
search from the start area and report:

| kind | meaning |
|---|---|
| `unknown-ref`, `duplicate-id` | broken references (error) |
| `unreachable` | an area / quest / item / ability no player can reach, with what blocks it (error for main quests and the goal) |
| `cycle` | circular requirements (`area:b → item:key → area:b`) |
| `softlock` | a consumable used up by more gates/quests than there are copies (or consumed and still required elsewhere); a missable thing the critical path needs; a one-way connection into a region whose exits need something obtainable only outside it (checked with the minimum inventory a player can arrive with) |
| `unused-reward` | obtainable but nothing requires it (info) |

Plus the **critical path** (the earliest way to the goal, step by step, deterministic) and
the **ability-gate order** (each ability with the wave it becomes available and the gates it
opens — the metroidvania order).

`progression_check {importQuestsType:"QuestData"}` merges quests from ScriptableObject
assets through the bridge's `data_table` export when the Balance sheets feature is
installed (columns `id`, `requires`, `rewards`, `unlocks`, `consumes`, `area`, `main`; lists
separated by `;`). Quests declared in the TOML win.
