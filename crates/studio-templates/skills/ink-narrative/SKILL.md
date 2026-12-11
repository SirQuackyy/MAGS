---
name: ink-narrative
description: MUST use for any dialogue, branching conversation, story text, quest text, voice lines or subtitles in this Unity project when the [capabilities.ink] capability is on (com.inkle.ink-unity-integration 2.0.0) — writing .ink scripts under Assets/_Project/Narrative, #speaker/#id line tags, character bibles in Design/characters, running dialogue_check / dialogue_lines / voice_lines_generate, and reading stories at runtime with Ink.Runtime.Story. Not for UI labels that are not part of a conversation (those stay in the localization tables).
---

# ink narrative (com.inkle.ink-unity-integration 2.0.0)

Scripts: `Assets/_Project/Narrative/**/*.ink` — `main.ink` declares the `VAR`s and
`INCLUDE`s one file per chapter/scene. Character bibles: `Design/characters/<name>.md`
(front matter `name`, `voiceId`, optional `voiceModel`, `aliases`; sections **Voice**,
**Vocabulary**, **Goals**). Read the bibles of everyone in a scene before writing it.

## Writing (2D / UI Design agent, narrative mode)

1. **Tag every spoken line** with its speaker: `Thanks for coming. #speaker:Ann`.
   Narration has no speaker. Don't invent ids — run `dialogue_lines {addIds: true}` when you
   are done; it adds a stable `#id:<knot>_<hash>` to every line (at the end of the line, or
   on its own line above a line that ends in a divert) and never touches existing ids.
   Never change or reuse an existing `#id:` — voice clips and subtitles are keyed by it.
2. **Every flow ends:** each knot/stitch finishes with a divert (`-> knot`, `-> END`,
   `-> DONE`); each choice either diverts or flows into a gather (`- `) below it.
3. **Weave syntax:** `*` once-only choice, `+` sticky choice, `* *` nested, `- ` gather,
   `(label)` on a choice/gather to divert to it, `[text]` = shown on the button only,
   `{flag: …}` conditionals, `{a|b|c}` sequences, `~ x = x + 1` logic, `-> t ->` tunnels,
   `<- thread`. Keep game logic out of ink beyond flags and counters.
4. **Run `dialogue_check`** and fix every error and warning (`unknown-target`,
   `unreachable`, `loose-end`, `choice-nowhere`, `duplicate-id`) before you finish.
   `unused-variable` is info: fine if game code reads it via `variablesState`.
5. Lines with `{…}` inside are *dynamic* — they are not voiced automatically. Prefer static
   lines for anything that should be voiced.

## Voices and subtitles

* **Audio & Sound** voices lines with `voice_lines_generate` (ElevenLabs, per-character
  `voiceId` from the bible; costs credits — run with `dryRun: true` first and report the
  character count). Clips are `<lineId>.wav` with a `<lineId>.provenance.json` sidecar
  holding a text hash, so unchanged lines are skipped. Submit them with `submit_for_review`.
* Subtitles: `dialogue_lines {syncSubtitles: true}` writes every line into the `Dialogue`
  string table (key = line id) — the accessibility subtitle check expects one entry per
  voiced line.

## Runtime (Unity Systems)

ink 2.0 imports each `.ink` as an `Ink.UnityIntegration.InkFile` asset (no `.json` is
generated). Reference the `Ink` and `Ink-Libraries` assemblies from your asmdef.

```csharp
using Ink.Runtime;
using Ink.UnityIntegration;

[SerializeField] InkFile storyFile;
Story story;

void Start() {
    story = new Story(storyFile.storyJson);
    story.BindExternalFunction("playSound", (string id) => sounds.Play(id));
}

void Advance() {
    while (story.canContinue) {
        string line = story.Continue();
        List<string> tags = story.currentTags;   // "speaker:Ann", "id:intro_3fa2c1"
        // show line; look up the voice clip <id>.wav and the Dialogue table entry <id>
    }
    foreach (Choice c in story.currentChoices) { /* c.text, c.index */ }
}

void Choose(int i) { story.ChooseChoiceIndex(i); Advance(); }
```

Save/load with `story.state.ToJson()` / `story.state.LoadJson(json)`; read and watch
variables with `story.variablesState["gold"]` / `story.ObserveVariable("gold", …)`.
