# Changelog

All notable changes to this package are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [0.11.0-preview.2]

- Import PNG and JPEG model textures with a generated GUID-only sidecar as 2D textures. Preserve existing importer settings and asset GUIDs.

## [0.11.0-preview.1]

- Add an optional project-bound Editor session with object IDs, revision checks, grouped edits and Undo.
- Add an experimental local URP camera and Game stream on Unity 6 with asynchronous GPU readback. Input requires the new Input System.
- Preserve protocol 1 control commands. Discover the optional features by command and stream capability.
- Locate the compiler in the bundled Editor SDK on macOS.
## [0.10.5]

- Render named camera poses in one graphics batch. Validate every pose before rendering and restore the saved camera and scene roots after each image. Live Editors reject pose changes.

## [0.10.4]

- Capture a named saved scene with a graphics device. Validate the scene and camera before returning a PNG. Leave live Editor scene selection unchanged.

## [0.10.3]

- Wait for Unity Test Framework teardown before closing a batch Editor to prevent orphaned PlayMode test scenes.

## [0.10.2]

- Locate the C# compiler in Unity 6.5's bundled SDK for live evaluation on macOS.

## [0.10.1]

- Report failed test setup and separate the wait for a start callback from test execution and Editor shutdown.
- Use the supported object lookup API on Unity 6.5 and later.

## [0.10.0] - 2026-12-12

### Added
- `release_version` command (Release tab): `get` returns PlayerSettings `bundleVersion`,
  Android `bundleVersionCode` and iOS `buildNumber`; `set` changes any of them (missing =
  unchanged, validated) and saves the project settings. Edit Mode only for `set`.
- `dress_scene_probe` command (scene dressing): measures an area — floor and
  ceiling heights, walls and door openings (ray-casts along each side), host
  surfaces (tables, shelves…), obstacles, a NavMesh walk grid (ray-cast + capsule
  checks without a NavMesh) — and lists candidate prefabs with bounds, triangles
  and renderer counts.
- `dress_scene` command: instantiates a studio dressing plan under
  `Dressing_<id>/<set>` as one Undo group, removes a group or lists groups.
- `ragdoll_build` command: scripted Ragdoll wizard for Humanoid characters
  (Rigidbody + Box/Capsule/Sphere collider + CharacterJoint per body from the
  studio's bone table, scene objects or prefabs).
- `cloth_setup` command: Unity Cloth with preset stiffness and a pinned-to-free
  max-distance gradient, capsule/sphere colliders on Humanoid bones.
- `destructible_build` command: intact + fractured prefab pair for the physics-fx
  starter kit's `Destructible` (convex chunk colliders, masses from chunk volume).
- `l10n_capture` command (localization visual QA): renders every UI Toolkit screen
  (`.uxml`) per locale × resolution in Play Mode into a RenderTexture through a
  temporary UIDocument + PanelSettings (theme / scale mode copied from the project's
  first PanelSettings asset), with the studio's source-text → translation
  substitutions applied, and measures every text element: box, available content
  size, preferred text size (wrap-aware `MeasureTextSize`), ellipsis (`isElided`),
  font asset and the characters it cannot draw (`HasCharacter` with fallbacks).
  uGUI `Text` / TextMeshPro scenes (`.unity`) are loaded in Play Mode, their strings
  replaced and measured (TextMeshPro by reflection: preferred size, overflow mode,
  `isRightToLeftText`), and the Game view captured. With com.unity.localization the
  selected locale is switched too. PNGs go to `out`; nothing is saved to the project.
- `environment_build` command (weather, day/night & water — the `environment` starter
  kit): writes an `EnvironmentProfile` from the studio's plan (JsonUtility layout:
  sun model, colour keys, phases, weather states/transitions/schedule/random weather,
  water, music mappings, deterministic settings), assigns weather particle prefabs and
  ambient loops, writes the generated water shader (kept when edited, unless `force`)
  and its material, and sets up `Environment_<name>` in the open scene (TimeOfDay,
  WeatherSystem, a Moon light, EnvironmentMusicLink, a `Water` plane with WaterVolume,
  UnderwaterEffect on the main camera).
- `environment_live` command: status / set_time (also an Edit Mode preview) /
  set_weather (Play Mode) / freeze / unfreeze for the environment kit.
- `vehicle_profile_apply` command: creates/updates a `VehicleProfile` (the `vehicles`
  starter kit) from the studio's vehicle tuner and can assign it to a scene vehicle's
  Car/Boat/Hover controller.
- `surface_audio_build` command: creates/updates the `surface-audio` starter kit's
  `SurfaceAudioMap` asset (type looked up by name) from a studio build plan —
  surfaces with their PhysicsMaterial / terrain-layer / tag detection keys, per-event
  clip indices, volume/pitch ranges and the footstep/impact/occlusion settings.
  Assets not marked `managedByStudio` are left alone unless `force`. Returns the
  clip paths that could not be loaded.
- `reverb_zones_build` command: replaces a named root in the active scene with one
  `AudioReverbZone` per zone (position, preset, min/max distance). Accepts both
  `CarpetedHallway` and the older `CarpettedHallway` preset spelling.
- `spritesheet_import` command: slices a studio-packed sheet with per-frame rects
  and pivots (through `sprite_slice`), creates one AnimationClip per action
  (through `sprite_animation`, holds already expanded) and optionally adds each as
  a state of an Animator controller. Imports the sheet first when the Editor has
  not picked it up yet.
- `rig2d_setup` command: builds a cut-out 2D rig prefab — one bone transform per
  part, each with a child SpriteRenderer offset so the part's joint sits on the
  bone, sorting order per part. Mesh-deform skinning (SpriteSkin + bone weights) has
  no public authoring API in com.unity.2d.animation and stays a Skinning Editor step.

## [0.9.0] - 2026-12-11

### Added
- `perf_scene_audit` command (Perf fixer facts): every enabled renderer of the open
  scene(s) or `scenePath` — GlobalObjectId, hierarchy path, mesh + triangle count,
  materials, Batching Static flag, whether something probably moves it (Rigidbody,
  Animator, NavMeshAgent, PlayableDirector or a project script on it or a parent),
  shadow casting, bounds size, LODGroup — plus materials (shader, project shader
  path, GPU instancing, a property/keyword signature for duplicate detection, user
  count), lights (realtime/mixed/baked, shadows) and rigidbodies (colliders,
  non-convex mesh colliders), the render pipeline and SRP Batcher state.
- `perf_capture_detail` command: Play Mode capture like `profiler_capture` with
  render thread time, batches, SetPass / draw calls, triangles, GC alloc, physics,
  animation and script (Update/FixedUpdate/LateUpdate) time from the profiler
  counters/markers available in this Editor (`markers` lists them), plus the
  active MonoBehaviour types that implement Update() with instance counts.
- `perf_fix` command: Undo-able Editor fixes addressed by GlobalObjectId —
  `static_batching`, `enable_instancing` (material paths), `shadows_off`,
  `convex_colliders` — that save the touched scenes/materials and return every
  previous value; `{revert: [items]}` restores them (`dryRun` validates targets).
- `difficulty_profile_apply` command: creates/updates the `difficulty` starter
  kit's DifficultyProfile asset from a studio difficulty profile (fields set via
  SerializedObject; parameter curves as Vector2 points).

## [0.8.0] - 2026-12-11

### Added
- **Chat** tab in Window > Studio > Agent Studio: talk to the studio without leaving Unity.
  *Ask* gets a read-only answer, *Edit* runs a Quick Edit in its own worktree (Review in
  studio / Apply… with a confirmation / Discard), *Auto* picks by the wording. Optional
  context: the current selection (scene objects with their components and key serialized
  fields, selected assets — capped), recent Console errors, and copied text (e.g. a Console
  entry copied with Ctrl+C). Replies stream in live; the same conversations show in the
  studio app's Chat tab. Files only (`Library/AgentBridge/chat/inbox`, `stream`,
  `history.json`) — no sockets.
- `animator_build` command: builds or updates an AnimatorController from the
  studio's animator plan (`Design/animation/<name>.toml`): parameters with
  defaults, layers (weight, override/additive, IK pass), generated humanoid
  avatar masks (`mask.parts`) or existing `.mask` assets, sub-state machines,
  states (clip, 1D / 2D simple / 2D freeform / cartesian / direct blend trees,
  speed, speed parameter, tag) at the studio's layout positions, Entry / Any
  State / Exit transitions with conditions, exit time and duration. Rebuilding
  keeps the controller asset (GUID) and replaces its sub-assets; clips that
  cannot be loaded are reported in `missingClips` (states stay empty).
- `animator_inspect` command: exports an existing controller in the same plan
  shape (nested blend trees and transitions to sub-machines are reported in
  `notes` and skipped).
- `rig_setup` command: Animation Rigging from a rig plan — a `Rig` object under
  the character, a `RigBuilder` layer on its Animator, TwoBoneIK constraints
  with generated target + hint, MultiAim towards a shared `LookAtTarget`, and a
  DampedTransform per bone. Humanoid bones as `@LeftFoot` (HumanBodyBones) or
  hierarchy paths; scene objects or prefabs (saved). The package is used
  through reflection, so the bridge compiles without it.
- `vfx_build` command: a Shuriken ParticleSystem prefab from the studio's VFX
  plan (main, emission + bursts, shape, colour/size/rotation over lifetime,
  drag, orbital/radial velocity, noise, collision, renderer mode, trails,
  sub-emitters as child systems) with shared particle materials per texture and
  blend mode (URP Particles/Unlit, HDRP/Unlit, or the legacy particle shaders).
  Built in a preview scene — the open scenes are not touched.
- `vfx_preview` command: simulates a particle prefab in a preview scene
  (`ParticleSystem.Simulate`) and renders one PNG per requested time, plus the
  effect bounds and texture sizes (for the studio's budget).
- `lighting_apply`: applies a studio lighting plan — directional sun (rotation,
  colour, intensity, shadows; created if the scene has none; `RenderSettings.sun`),
  ambient (skybox / trilight gradient / flat), fog (linear / exp / exp²),
  reflection intensity and bounces, and with URP a global "Studio Lighting Volume"
  whose VolumeProfile asset gets ColorAdjustments, Tonemapping, Bloom, Vignette,
  WhiteBalance, LiftGammaGain and DepthOfField overrides (set by field name via
  reflection, so unknown fields of other URP versions are reported, not fatal);
  turns on post-processing on the main camera. Returns the previous
  RenderSettings; `{restore: previous}` puts them back. Sun/volume edits are on
  the Undo stack.
- `lighting_probes`: `bounds` (collider/renderer bounds + Room*/Area* bounds for
  the studio planner), `place` (ray-casts each planned column onto every floor,
  probes at the planned heights below the next ceiling, capped; box-projected
  baked reflection probes) and `clear`.
- `lighting_bake` (async): LightingSettings asset per scene when none is assigned
  (baked GI, shadowmask, lightmap resolution / max size, direct/indirect sample
  counts — no Unity 6.7-obsolete members), sets light bake types, warns when no
  renderer contributes GI, then `Lightmapping.BakeAsync`; `lighting_bake_status`
  reports progress.
- `lighting_snapshot`: main camera + up to 4 orbit renders (post-processing on)
  and every enabled light (type, bake mode, shadows, range, intensity).
- `terrain_build`: Terrain + TerrainData + TerrainLayers under
  `Assets/_Project/Terrain/<name>/` from the studio's exports (16-bit RAW heights,
  layer-major splat weights, detail density maps, normalised tree/prop
  instances); layers without a texture get a solid-colour texture; trees as
  terrain tree instances, props as prefab instances (≤ 2000), details as
  instance-count detail layers.
- `prop_scatter`: `bounds` of an object's colliders, then `place` ray-casts the
  studio's Poisson-disk points onto them (slope limit, align to normal, yaw,
  scale) into `<target>/Scatter_<prefab>`.
- `golden_capture` command (golden-image regression tests): renders named views
  of a scene — a copy of a scene camera (`camera`: hierarchy path) or a pose
  (`position`/`rotation`/`fov`/`orthographicSize`) — at every requested
  resolution into `out/<view>@<w>x<h>.png`. Deterministic: `Random.InitState`
  before every render, optional quality level, no MSAA / dynamic resolution,
  URP post anti-aliasing and dithering off (by reflection), listed volume
  overrides (default MotionBlur, FilmGrain) disabled for the capture, warm-up
  renders. `mode: "play"` enters Play Mode, waits `warmupFrames` at a fixed
  60 fps `Time.captureDeltaTime`, captures and exits. Temporary camera only;
  every changed setting is restored.
- `soak_session` command (`start` / `stop` / `status`) for soak tests: samples
  every `sampleEverySec` into `Library/AgentBridge/soak/<name>/samples.jsonl`
  (allocated/reserved/mono/graphics memory, GC count, texture/mesh/material/
  audio-clip and scene-object counts, frame-time p50/p95/max, errors since the
  last sample) until the deadline (≤ 12 h). `input: random` enters Play Mode and
  drives seeded random keyboard/mouse/gamepad presses (Input System), `idle`
  enters Play Mode without input, `external` only samples while the studio
  drives replays or AI playtests. An unexpected Play Mode exit ends the session
  with a `playModeExited` event. State survives domain reloads
  (`Library/AgentBridge/soak-session.json`).
- `soak_sample` command: one sample now.
- `music_build` command: creates/updates the adaptive-music assets — one
  `MusicCue` per cue (stem clips, BPM, metre, bars, layer intensity ranges and
  fade curves) and the `MusicSet` (states, transition rules, stingers,
  parameters) — from the studio's resolved `Design/music/<name>.toml`, through
  the `adaptive-music` starter kit's `ApplyDefinition` (types looked up by name,
  no compile dependency). Each built asset stores a fingerprint of its
  serialized values: assets edited in Unity since the last build are reported
  (`needsForce`) and only overwritten with `force`; assets with
  `managedByStudio` off are always skipped. Missing clips are listed.
- `music_live` command (allowed while playing): `status`, `set_state`,
  `set_intensity` (optional smoothing), `set_parameter` and `stinger` on
  `MusicDirector.Instance`; status reports state, pending state and seconds to
  the switch, intensity/target, bar/beat, BPM and per-layer volumes.
- `ai_tree_build {tree, path}`: creates or updates a `Game.Starter.AI.BehaviourTreeAsset`
  (ai-behaviour starter kit) from the tree the studio compiled out of
  `Design/ai/<enemy>.toml` (`JsonUtility.FromJsonOverwrite`; Undo-recorded on updates).
- `ai_debug {action: list|watch|stop, agent, since}` (allowed while playing): the live
  behaviour-tree debugger — running `EnemyBrain`s, and for a watched one the snapshots
  `Game.Starter.AI.BTDebug` recorded after `since` (running path, the result of every node
  ticked, the blackboard). Watches stop by themselves after 30 s without a poll.
- `feel_profile_apply {path, values}`: creates or updates a `Game.Starter.CharacterFeel`
  (core starter kit) from the studio's Feel tuner (float fields only; unknown names reported).
- `lipsync_blendshapes`: blendshape names of every SkinnedMeshRenderer under a scene
  object or prefab / model asset (input for the studio's viseme auto-mapping: Oculus
  `viseme_*`, ARKit, VRM / VRoid).
- `lipsync_bake`: bakes studio viseme tracks (`<lineId>.visemes.json`) to AnimationClips
  with `blendShape.*` curves for a face mesh (for Timeline cutscenes); existing clips are
  updated in place.
- `voice_library_build`: registers every voice line clip (source lines + localized dubs
  under `Voice/<locale>/`) with its viseme track in the `lipsync` starter kit's
  `VoiceLibrary` asset and, with com.unity.localization, in the `VoiceLines` Asset Table.
- `material_pbr_create`: a URP Lit / Standard material from a studio PBR texture
  set (`baseMap`, `normalMap`, `metallicMap` = metallic R + smoothness A,
  `occlusionMap`, optional `heightMap` with `useHeight`), with the texture
  importers configured first (normal-map type, linear data maps, repeat wrap),
  smoothness read from the metallic map's alpha, and `tiling`.
- `material_list`: every material under `Assets/` (or `folder`) with shader,
  texture slots (path + GUID) and, with `thumbnails`, cached preview PNGs in
  `Library/AgentBridge/thumbs/<guid>.png` (`thumbnailsPending` while Unity is
  still rendering previews).
- `material_apply`: assign a material to the renderers of hierarchy paths or
  the current Selection (all slots or `slot`), one Undo group.
- `ui_flow_build` command: imports the UI flow the studio generated
  (`Assets/_Project/UI/Flow/UIFlowConfig.asset`, the screens' UXML/USS,
  `flow.json`), reports screens whose UXML is missing, and with
  `addToScene: true` adds or updates a "UI Flow" GameObject (UIDocument +
  the `ui-flow` starter kit's UIFlowRouter pointing at the config; an existing
  PanelSettings, or a new 1920×1080 scale-with-screen-size one). The kit is
  reached by type name, so the bridge compiles without it. Returns
  `pending: true` while Unity is still compiling.
- `level_build`: `D` door cells (floor + a lintel above head height across the
  passage, or `tileMap.door` prefabs) and `~` water cells (a sunken trigger
  volume — not on the NavMesh; a solid `Water` tilemap in 2D) for hand-drawn
  level sketches.

### Changed
- `level_build`: `~` is water now (it was an alias for hazard); use `^` or `H`
  for hazards.
- `items_build` command: builds the studio's items plan (from `Design/items/*.toml`)
  into the inventory starter kit's `ItemDefinition`, `RecipeDefinition`, `LootTable`
  and `ItemDatabase` assets through SerializedObject — two passes so references
  resolve, existing assets updated in place (GUIDs kept), assets no longer in the plan
  reported as `orphans` (never deleted), icons loaded as Sprites (textures switched to
  Sprite import when `fixIconImport`), `dryRun` lists what would be created.
- `system_kit_hookup` command: adds a system kit's components (settings menu, save
  slots, pause menu, main menu, photo mode, inventory) to the open scene — on a
  `Systems` GameObject or the `Player`-tagged object — plus companion screens the kit
  opens when the scene has none. Undo-recorded; saves the scene when it has a path.
- `camera_rig_build` command: executes a studio camera-rig plan (Design/cameras/<set>.toml →
  `studio-core/src/camera_rig.rs`) in the open or given scene — `CameraRig_<set>` with one
  `Rig_<id>` per camera state (the cameras starter kit's `StudioCameraRig` holding the settings),
  `StudioCameraDirector` (state switching, blend table, cinematic hand-off to `Cutscene_<name>`)
  and, with Cinemachine 3 (`Unity.Cinemachine`, new define-free path) or Cinemachine 2.x
  (`Cinemachine`, new `STUDIO_HAS_CINEMACHINE2` define for `[2.6.0,3.0.0)`), a Cinemachine
  camera per rig: ThirdPersonFollow / OrbitalFollow, HardLockToTarget + PanTilt, Follow
  (world-space offset), PositionComposer (+ Confiner2D for level bounds), TargetGroup +
  GroupFraming (lock-on), BasicMultiChannelPerlin noise, CinemachineBrain custom blends asset.
  Optional feel-kit `CameraShake` on the main camera. Kit types are resolved by name.
- `camera_rig_live` (allowed while playing): `status` (live state + tunable values per rig),
  `set {rig, field, value}` (rig settings and its Cinemachine components), `state {state}`.
- `camera_rig_preview`: renders the main camera's view of each rig in Edit Mode (Cinemachine
  brain manual update, or the fallback rig's pose) and restores the scene.
- `ability_build` command: imports the studio-written ability ScriptableObjects
  (`AbilityDefinition`, `StatusEffectDefinition`, `ResistanceProfile`, `AbilityDatabase`),
  links spawn-effect prefabs from `spawnPrefabPath` and verifies every asset's type.

## [0.7.0] - 2026-12-11

### Added
- Runtime assembly `Studio.AgentBridge.Runtime` (auto-referenced, no UnityEditor
  dependency) with `Studio.Tweaks.TweakableAttribute`:
  `[Tweakable(min, max, step, "Group", Label = "…")]` on serialized fields of
  MonoBehaviours and ScriptableObjects (float, int, bool, enum, Color,
  Vector2/3/4, string).
- `tweak_list` (allowed while playing): every `[Tweakable]` field with its value,
  range, step, group and a stable target key — live objects in loaded scenes
  (plus DontDestroyOnLoad) in Play Mode; open scenes, ScriptableObject assets and
  optionally prefabs in Edit Mode.
- `tweak_set` (allowed while playing): `{target, field, value}` or
  `{changes:[…]}` (≤ 200). Values are coerced, clamped to the range and snapped
  to the step. Play Mode: applied live without Undo; the first change of each
  field records its original value. Edit Mode: SerializedObject + Undo, scene or
  asset marked dirty (`save: true` saves).
- Play-mode capture: when Play Mode ends, the current values of every field
  touched while playing become *pending* changes
  (`Library/AgentBridge/tweak-session.json`); runtime-spawned (`(Clone)`),
  DontDestroyOnLoad and unsaved-scene objects are flagged as not persistable.
- `tweak_pending` and `tweak_persist` (Edit Mode only): keep pending changes by
  id (written into the scene/prefab/ScriptableObject and saved — scenes that had
  other unsaved edits are only marked dirty) and discard the rest (asset/prefab
  values revert to their pre-play value). Nothing is persisted without the
  studio asking.
- `feel_apply`: adds the `feel` starter kit's components (FeelPlayer + a
  FeelPreset asset, SquashStretch, ImpactFlash, ParticleBurst with a
  pipeline-matching particle material, CameraShake on the scene camera) to a
  prefab or scene object and wires matching UnityEvents
  (onDamaged/onHit, onJump, onLand/onGrounded, onPickup/onCollect,
  onDied/onDeath) as persistent listeners; jump/land on `IsGrounded`
  controllers get FeelMotionEvents; C# events get a generated hook script under
  `Assets/_Project/Scripts/Feel/Generated/`. Returns every file it wrote.
- `input_record` keeps the tutorial starter kit's step events: Debug.Log lines
  starting with `[StudioTutorial] ` are stored (JSON payload + recording time `t`)
  in `log.json` → `tutorial` instead of being dropped, survive a recompile during
  play, and are counted in `status` / the stop summary (`tutorialEvents`). The
  studio's Tutorial tab turns them into a per-step funnel. AI playtest sessions
  (`play_session`) record them too.
- `import_audit` command: read-only per-platform report of texture (source size,
  effective max size, override / automatic format, compression, mipmaps, type,
  sRGB, NPOT scale, Read/Write, filter), audio (length, channels, frequency, load
  type, codec, quality, sample-rate setting, force mono) and model (triangles,
  vertices, UV channels, blend shapes, Read/Write, mesh compression, skinned,
  LODGroup) import settings for the studio's build-size audit.
- `import_fix` command: applies import-setting fixes (platform overrides for max
  size / format / compression and audio sample settings; mipmaps, sRGB,
  Read/Write, texture type, NPOT scale, force mono, mesh compression) in one
  `StartAssetEditing` batch and returns every item's previous values so the
  studio can undo the batch. Assets under `Assets/` only; enum values are
  allow-listed and parsed by name.
- `lod_group_create` command: builds a prefab with a `LODGroup` from separate LOD
  model assets (e.g. gltfpack-simplified `Rock_LOD1.glb` / `Rock_LOD2.glb`).
- `build_player` writes the packed size of every asset
  (`BuildReport.packedAssets`) to `Library/AgentBridge/build-reports/` (newest 40
  kept) and returns the report path as `sizeReport`.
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
- `ui_colors_dump` command: every visible uGUI `Text`, TextMeshPro and UI Toolkit
  `TextElement` of the open scene(s) with text/background colours (background =
  nearest non-text Graphic behind it, or the nearest USS background), CanvasGroup /
  opacity applied, font size, bold, and its screen rectangle (top-left origin) so the
  studio can sample a screenshot for measured WCAG contrast. uGUI and TextMeshPro are
  read by reflection (no package dependency).
- `capture_frames` command: fixed-rate PNG sequence of the Game view in Play Mode
  (`Time.captureDeltaTime` pins game time to 1/fps per frame; enters Play Mode when
  needed) for photosensitive-flash analysis and GIF sources.
- `trailer_capture` command: records gameplay to MP4 with Unity Recorder
  (`com.unity.recorder` ≥ 4.0, new `STUDIO_HAS_RECORDER` define) or, without it, to a
  PNG sequence the studio encodes with ffmpeg; optionally driven by an input replay
  (`Tests/Replays/<name>`), reusing the `input_replay` job unchanged.
- `data_table` command (balance sheets): `types` lists project ScriptableObject
  types with asset counts; `export` writes every asset of one type (or the only
  type in a folder) as CSV — `guid,path` key columns, then one column per
  serialized int/float/double/bool/string/char/enum/LayerMask/Vector2-4/
  Vector2Int/Vector3Int/Color property path (nested `[Serializable]` structs
  flattened as `a.b`; arrays and object references listed as skipped);
  `import` applies an edited CSV through SerializedObject in one Undo group,
  type- and range-checked per cell (`dryRun` validates without writing).
- `save_schema` command: the serialized field tree and version of the save
  type (default `SaveData`) by reflection, following JsonUtility's rules, in the
  studio's `Tests/Saves/schema_v<N>.json` layout.
- `multiplayer_scene` command: builds the Netcode for GameObjects starter
  content from the `multiplayer` starter kit (NetworkManager prefab with Unity
  Transport on 127.0.0.1:7777, NetworkPlayer prefab, NetworkPrefabsList,
  Host/Client/Server panel, scene in Build Settings). The kit is found by
  assembly name at run time, so the bridge has no compile-time dependency on
  NGO. `starter_scene {kit:"multiplayer"}` forwards to it.
- `level_build` command: builds a studio levelgen layout (ASCII grid, optional
  per-cell floor levels and ramps, markers) as 3D blockout primitives,
  ProBuilder cubes (reflection; falls back to primitives) or a 2D Tilemap
  (`Floor`/`Walls`/`Hazards`, default tiles under
  `Assets/_Project/Art/Tiles/Blockout/`). `tileMap` maps tile kinds to TileBase
  assets or prefabs. 3D builds are checked on a temporary in-memory NavMesh
  (`NavMesh.CalculatePath` from the spawn to every marker); with AI Navigation
  installed a `NavMeshSurface` is baked and its data saved next to the scene.
  Optional `scenePath` opens/creates the scene, frames the camera and adds it
  to Build Settings. Undoable.
- `shader_check` command: reimports a `.shader` and returns the Editor's
  compiler errors/warnings, passes and keywords.
- `shader_preview` command: renders a shader or material on a sphere, cube,
  quad or project mesh in a temporary preview scene (hidden camera and lights,
  open scenes untouched) to a PNG.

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
