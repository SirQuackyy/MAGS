# Changelog

All notable changes to this package are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.7.0] - 2026-12-11

### Added
- `cutscene_build` command: executes a studio cutscene plan (made from
  `Design/cutscenes/<name>.toml`) — a `TimelineAsset` in
  `Assets/_Project/Cutscenes/<name>/<name>.playable` on a `PlayableDirector`
  (root `Cutscene_<name>`), one camera per shot (Cinemachine 3 `CinemachineCamera`
  with `CinemachineHardLookAt` / `CinemachineFollow`, cut and blended by a
  `CinemachineTrack`; plain cameras with hard cuts when Cinemachine 3 is not
  installed) whose key-framed moves (dolly-in, orbit) are curves on a `Rig` child,
  Animation tracks for character clips, Audio tracks for voice lines, a Signal
  track (`Line.<id>`, `<Target>.<Trigger>` — triggers are wired to
  `Animator.SetTrigger` automatically) and a letterbox + fade overlay (uGUI).
  Rebuilds replace the previous build and keep the SignalReceiver reactions you
  wired. Needs `com.unity.timeline` 1.5+.
- `cutscene_preview` command: scrubs the director in Edit Mode
  (`PlayableDirector.time` + `Evaluate`, `CinemachineBrain.ManualUpdate`), renders
  frames for contact sheets and restores every touched object afterwards.
- `level_topdown_capture` command: orthographic top-down (3D, X right / Z up) or
  front (2D, X right / Y up) render of a scene's renderers with the exact
  world→pixel transform, for playtest heatmaps; a hidden temporary camera, the
  scene is not modified.
- `input_record` records heatmap data into `log.json`: `positions` (`[t, x, y, z]`
  of the `Player`-tagged object — or `track` — every `positionEverySec`, default
  0.25 s), `telemetry` (events from the starter kit's
  `StudioTelemetry.Event(name, position)`, subscribed by reflection) and `build`
  (`commit`, `branch` read from `.git`, `appVersion`).

## [0.6.0] - 2026-12-11

### Added
- `play_session` command (`start` / `stop` / `status`) for the AI playtester:
  `start` enters Play Mode (optionally in `scene`) and records the whole session
  with the `input_record` recorder, so every AI session is a replayable
  `Tests/Replays/<name>/` recording; `stop` saves it, exits Play Mode and
  restores the play-mode start scene. Sessions carry a step cap (`maxSteps`,
  ≤ 1000) and a wall-clock cap (`maxMinutes`, ≤ 60); past the deadline a
  watchdog saves the recording and exits Play Mode even if nobody calls `stop`.
  State lives in `Library/AgentBridge/ai-session.json`.
- `play_step` command: holds Input System controls (Keyboard / Mouse / Gamepad,
  per-action `holdFrames`) for `frames` player frames using the same state-event
  injection as `input_replay`, then returns a Game-view screenshot, requested
  state (`"Path"` → active/position, `"Path:Component.member"` → value), new
  console errors, the `Player`-tagged object's position, FPS and the session's
  remaining steps/time.

## [0.5.0] - 2026-12-11

### Added
- `build_player` targets `linux64` (.x86_64), `android` (.apk, or .aab with
  `android.appBundle`), `ios` (Xcode project folder; Mac Editor only) and
  `webgl` (folder with index.html), next to `windows64` and `macos`.
- Fails fast with a clear message when the target's Build Support module is
  not installed (`BuildPipeline.IsBuildTargetSupported`).
- WebGL builds use `Disabled` compression (development) or `Gzip` with
  decompression fallback (release) so any plain static server can host them;
  the project's own settings are restored after the build.
- Optional Android keystore signing (`android.keystore` + `android.keyAlias`);
  the passwords are read only from `STUDIO_ANDROID_KEYSTORE_PASS` /
  `STUDIO_ANDROID_KEYALIAS_PASS` in a batch-mode Editor's environment and the
  previous keystore settings are restored afterwards.
- Result carries `target` and `webglCompression`.
- `input_record` command (`start` / `stop` / `status`): records a human playtest
  into `Tests/Replays/<name>/` — `replay.json` in the input replay format v1
  (Keyboard, Mouse and Gamepad as the player loop sees them, sampled after every
  player input update and stamped with game time, so `input_replay` plays it
  back), `log.json` (console errors / exceptions / asserts with timestamps,
  warning count, screenshot list, duration, scene) and `shots/*.png` (Game view
  every `screenshotEverySec`, default 5 s). A recording armed in Edit Mode
  survives the domain reload of entering Play Mode and is saved when Play Mode
  ends; a recompile during play keeps the buffers.
- **Record playtest / Stop recording** button in the Agent Studio window.
- `localization_tables` command: `export` returns every String Table Collection
  with each locale's value per key (and smart-string flags); `import` writes
  translations back, creating missing locales and tables (smart flags are
  carried over to new entries).

### Fixed
- `Bridge.Version` fallback constant now matches the package version.

## [0.4.0] - 2026-12-11

### Added
- `sprite_animation` command: builds a frame-by-frame AnimationClip from a sliced
  sprite sheet (natural name order, optional `from`/`to` range and `namePrefix`)
  or an explicit sprite list, keying `m_Sprite` on a SpriteRenderer or a uGUI
  Image at `1/fps` with a closing key, sets loop time, and optionally creates or
  extends an AnimatorController state. Rebuilding an existing clip keeps its GUID.
- `import_settings` preset `sprite-pixel`: Point filter, uncompressed, no
  mipmaps, alpha is transparency, Clamp wrap, optional `pixelsPerUnit`; keeps an
  already sliced (Multiple) sheet sliced.

## [0.3.0] - 2026-12-11

### Added
- **Agent Studio window** (Window > Studio > Agent Studio): prompt box with
  Send / Quick edit, Fix console errors, Explain selection, Bug report, and a
  live studio status panel (agents, features, review queue, autopilot,
  rate-limit pause) read from `Library/AgentBridge/studio-status.json`.
- Unity → Studio requests in `Library/AgentBridge/requests/<id>.json`
  (prompt, quick-edit, fix-console, explain, bug-report, variant) carrying the
  selection, active scene / prefab stage, play state, console tail and an
  optional screenshot.
- Context menus `Assets/Studio/Ask Agent About This...`,
  `Assets/Studio/Make Variant...`, `GameObject/Studio/Ask Agent About This...`,
  `Window/Studio/Fix Console Errors`, `Window/Studio/Bug Report...` and the
  `Studio/Bug Report` shortcut (Ctrl+Alt+B).
- `import_unitypackage`: non-interactive .unitypackage import that reports the
  package's asset paths; completion tracked across script reloads.
- `blockout`: ASCII-grid greybox levels (3D primitives or 2D sprite tiles,
  colliders, spawn/pickup/enemy/goal/hazard markers, one-way platforms,
  merged runs, undoable).
- `starter_scene`: playable scene for an installed starter kit (third-person,
  first-person, top-down 2D/3D, 2D platformer).
- `sprite_slice`: grid or explicit-rect sprite slicing through
  `ISpriteEditorDataProvider` (stable sprite IDs) with a
  `TextureImporter.spritesheet` fallback.
- `import_settings` presets `texture-mask` (linear masks) and `texture-hdri`
  (equirect HDR/EXR to cubemap).

### Changed
- Emission materials resolve `BakedEmission`/`BakedEmissive` by name (renamed
  in Unity 6), so no obsolete-API warning on either version.
- Optional reference to `Unity.2D.Sprite.Editor` (define `STUDIO_HAS_2D_SPRITE`).

## [0.2.0] - 2026-12-11

### Added
- `bridgeVersion` and `projectName` in `heartbeat.json` and `ping` (plus
  `productName` in `ping`); `Bridge.Version` is kept in sync with package.json.
- `compile`: refresh + recompile, collects `CompilerMessage`s into the job file
  before the domain reload; forces one clean-cache build when nothing changed
  but the project is already broken.
- `console`: 2000-entry log ring buffer persisted to
  `Library/AgentBridge/console.jsonl` across domain reloads.
- `screenshot`: Game view (play mode), camera, or Scene view camera to
  `Library/AgentBridge/shots/<id>.png`.
- `play_mode`: enter / exit (async across the reload) / pause / resume / step / status.
- `create_asset`, `create_material`, `create_animator`: SerializedObject-based
  authoring of ScriptableObjects, pipeline-aware materials and AnimatorControllers.
- `import_settings`: texture / sprite / model / animation / audio importer presets
  with SerializedObject overrides and clip loop rules.
- `setup_project`: URP asset + renderer, Active Input Handling = Both, player
  names, `_Project` folder tree, Main scene first in Build Settings.
- `package_add`: Package Manager install that survives the resulting reload.

### Changed
- Job files left by a dead batch-mode Editor are failed instead of resumed in an
  interactive Editor.

## [0.1.0] - 2026-12-10

### Added
- File mailbox bridge (`Library/AgentBridge/{inbox,outbox,jobs}`) implementing
  protocol v1, with a 1 s heartbeat, atomic tmp+rename writes, per-tick budget,
  timeouts and log capture.
- Async jobs (`CliAsync` / `ICliJob`) persisted to `jobs/<id>.json` so they
  survive domain reloads (play-mode entry, recompiles).
- Batch-mode entry point `Studio.AgentBridge.BatchEntry.Run`.
- Commands: `ping`, `scene_graph`, `prefab_wire`, `eval`, `asset_refresh`,
  `run_tests`, `input_replay`, `profiler_capture`, `build_player`,
  `localization_sync`, `import_staged`.
- `Window > Studio > Agent Bridge` status window.
