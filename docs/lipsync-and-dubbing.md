# Lip-sync and localized voice dubbing

Both build on the narrative tools: ink lines with `#speaker:` / `#id:` tags, character bibles in
`Design/characters/<name>.md` (ElevenLabs `voiceId`), and voice clips from "Generate voices" /
`voice_lines_generate` (`Assets/_Project/Audio/Voice/<lineId>.wav` + a provenance sidecar).

## Lip-sync

**Tracks.** Every voice clip gets `<lineId>.visemes.json` next to it:

```json
{"version":1, "lineId":"docks_3fa2", "locale":"", "durationS":2.41, "source":"alignment",
 "clipHash":"…", "keys":[{"t":0.0,"v":"rest","w":1.0}, {"t":0.18,"v":"aa","w":1.0}, …],
 "words":[{"text":"Hello","start":0.12,"end":0.41}, …]}
```

Visemes (Preston Blair style): `rest, aa, e, i, o, u, mbp, fv, l, wq`. Two ways to make them:

| source | cost | accuracy |
|---|---|---|
| audio estimate (default) | free, offline | energy + zero-crossing rate per 10 ms → silence, sibilants, fricatives, open / mid / rounded vowels, lip closures before onsets; good "mouth moves with the voice" |
| text alignment | ElevenLabs forced alignment, billed per second of audio (TTS dubs get it free from `/with-timestamps`) | letter timings → visemes with English-leaning grapheme rules (`th`, `ph`, `oo` …, accents folded); non-Latin scripts fall back to the audio estimate |

Short flicker (< 50 ms; MBP < 30 ms) is removed, identical neighbours merge. Playback blends each
viseme in over 60 ms starting 20 ms early (co-articulation) — the same rule in the studio preview,
the Unity kit and the bake.

**Faces.** `Design/lipsync/<character>.json` maps visemes to blendshapes:

```json
{"character":"Ann", "scheme":"arkit", "renderer":"Body/Head",
 "map":{"aa":[{"shape":"jawOpen","weight":0.7}, …], "mbp":[{"shape":"mouthClose","weight":0.8}, …]},
 "blink":["eyeBlinkLeft","eyeBlinkRight"], "unmapped":[]}
```

Auto-detect reads the face mesh's blendshapes through the bridge (`lipsync_blendshapes`) and
recognises Oculus / Meta / Ready Player Me `viseme_*`, ARKit 52, VRM 0/1 and VRoid
`Fcl_MTH_*`; anything else gets exact-name matches (`AA`, `Mouth_MBP`) or a single "mouth open"
shape scaled per viseme.

**Unity.** Install the `lipsync` starter kit: `LipSyncPlayer` (AudioSource + face
SkinnedMeshRenderer + `VisemeMap`; `Play(clip, visemes)`, `PlayScheduled(…, dspTime)`,
`PlayLine(lineId)`), `FaceIdle` (random blinks, optional brow drift), `VoiceLibrary` and
`VoiceLocale`. For Timeline cutscenes bake clips instead: `lipsync_bake` → AnimationClips with
`blendShape.*` curves in `Assets/_Project/Animations/LipSync/`.

**Studio:** Narrative tab → LIP-SYNC — build missing tracks, exact timing (with a cost
confirmation), per-character face mapping editor (auto-detect, weight ±), and a per-line preview
(waveform, coloured viseme timeline, a 2D mouth following playback on Windows / macOS).
**Agents:** `lipsync_generate`, `lipsync_map`, `lipsync_bake` (audio-sound, animation-rigging).

## Localized voice dubbing

Settings: `[dubbing]` in `.gamedev-agent/project.toml`

```toml
[dubbing]
method = "tts"            # or "dub"
model = "eleven_multilingual_v2"
max_growth_pct = 25       # flag dubs longer than the source by more than this
locales = []              # empty = [localization] locales
poll_s = 5
timeout_s = 600
```

| method | input | billed | lip-sync |
|---|---|---|---|
| `tts` | the line's translation in the `Dialogue` string table (`dialogue_lines syncSubtitles` + "Translate missing strings"; the `Speaker: ` prefix is stripped) spoken in the character's voice | per character | exact (TTS timestamps) |
| `dub` | the source clip → ElevenLabs Dubbing (keeps the performance) | per minute of source audio | audio estimate |

Each dub is mastered to the **source line's loudness**, length-checked against the source (more than
`max_growth_pct` longer → "too long": it may not fit lip-sync, subtitles or scene timing; less than
half → "check nothing was cut off"), and gets `<lineId>.provenance.json` (`kind: "dub"`, a hash of
method + input + voice + model + locale, so unchanged dubs are skipped) plus `<lineId>.visemes.json`.

**Status per line × locale:** missing, needs translation, no source clip, needs review, ready, too
long, stale (translation / source / voice changed since), failed.

**Studio:** Localization tab → VOICE DUBBING — method switch, status matrix (click a cell to play),
"Plan dubs…" with the cost estimate and an explicit confirmation, then a review queue with ▶ Source /
▶ Dub A/B playback and Accept / Reject per line or "Accept all / Reject all" per locale. Accepted dubs
move to `Assets/_Project/Audio/Voice/<locale>/`. "Update voice library in Unity" (bridge
`voice_library_build`) fills the kit's `VoiceLibrary` asset and, with com.unity.localization, the
`VoiceLines` Asset Table; `VoiceLocale.Current` follows the selected locale.

**Agents:** `voice_dub` (audio-sound; `plan` / `estimate` / `run` with `maxChars` / `maxMinutes` caps;
clips go through the Tier-2 review) and `voice_dub_status` (audio-sound, QA, orchestrator; read-only).

## Keys and limits

`ELEVENLABS_API_KEY` (Settings → API keys, stored in Credential Manager / Keychain) is used for
forced alignment, timestamped TTS and dubbing. Calls go only to `api.elevenlabs.io` over HTTPS with
no redirects; uploads are capped at 50 MB, downloads at 64 MB; keys are never logged and are
scrubbed from error text. A 401 / 402 / quota error stops a batch instead of failing every line.

Not verified against a live account here: real dubbing jobs (status values `dubbing` → `dubbed` from
the API reference), forced-alignment quality on game dialogue, and the Unity kit / bridge in an Editor.
