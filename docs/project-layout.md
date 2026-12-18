# Managed Unity project layout & role ownership

This is the contract shared by the Rust harness (`studio-core::roles`,
`studio-core::guard`), the MCP server, the template bundle (`AGENT.md` files)
and the Unity bridge. Change it here first.

## Folder layout injected by "Initialize Game Project"

```
<repo>/
├── .gitattributes                 # UnityYAMLMerge + text/binary rules
├── .gitignore                     # Unity + studio ignores (Library/, worktrees/, _Staging/, .gamedev-studio/)
├── .codex/config.toml             # registers gamedev-studio-mcp (+ commented Sculta/Tripo entries)
├── .gamedev-agent/                # agent rules + memories (committed)
├── .gamedev-studio/               # studio.db (SQLite WAL), knowledge.db (search index), logs, previews  (ignored)
├── Docs/GDD.md                    # living design doc; stable section ids `## Combat {#combat}`
├── Docs/decisions/NNNN-<slug>.md  # decision records (ADR), captured automatically + "Remember this"
├── Docs/CONVENTIONS.md            # project conventions (agent-distilled, accepted by you as a diff)
├── Docs/Pitches/                  # ideation pitches (markdown)
├── Docs/QA/                       # QA verification reports
├── Tests/Replays/                 # deterministic input replay .json files
├── Tests/Saves/                   # shipped save formats: schema_v<N>.json + sample save_v<N>.json (migration fixtures)
├── Design/balance/                # balance models (<name>.toml) + tables/<Type>.csv ScriptableObject sheets
├── Design/characters/<name>.md    # character bibles (voice, vocabulary, goals, ElevenLabs voiceId)
├── Design/difficulty/<name>.toml  # dynamic difficulty profiles (difficulty_profile → DifficultyProfile asset)
├── Design/progression.toml        # quest & progression graph (progression_check)
├── Design/lighting/<name>.toml    # lighting moods (sun, ambient, fog, reflections, URP post) — lighting_presets / Lighting tab
├── Design/dressing/<theme>.toml   # scene-dressing themes: prop sets (wall/corner/center/surface/ceiling/floor), density, clearance, budget
├── Design/terrain/<name>.toml     # terrain specs; Design/terrain/<name>/ holds the exports (heights.r16, splat.bin, detail_<i>.bin, scatter.json)
├── Design/music/<name>.toml       # adaptive music project: cues, stem layers, states, transitions, stingers (Music tab)
├── Design/ui/flow.toml            # UI screen flow + wireframes (UI flow tab, ui_flow)
├── Design/levels/<name>.sketch.json  # hand-drawn level sketches (Sketch level tab, level_sketch)
├── Design/items/*.toml            # items, recipes, loot tables, vendors (items_design / Items tab → items_build)
├── Design/cameras/<set>.toml      # gameplay camera rigs + blends (camera_rig; built as CameraRig_<set>)
├── Design/abilities/<set>.toml    # abilities & weapons, statuses, archetypes (ability_design / ability_balance)
├── Design/environment/<name>.toml # day/night keys, weather states + transitions, water (environment_spec / Environment tab)
├── Design/vehicles/<name>.toml    # vehicle profiles: torque curve, gears, grip, boat/hover values (vehicle_profile / Vehicles tab)

├── Design/audio/surfaces.toml     # surface audio map: surfaces × footstep/land/impact takes, detection keys (surface_audio_map → SurfaceAudioMap)
├── Design/anim2d/<Name>.toml      # 2D frame-animation sets (sprite_frames_generate); frames in Design/anim2d/<Name>/<action>/, raw results in _raw/
├── Packages/com.studio.agentbridge/   # Unity Editor bridge package (embedded package)
├── Assets/_Project/
│   ├── Scripts/<Module>/          # C# runtime code, one .asmdef per module
│   ├── Scripts/Audio/             # SoundBank ScriptableObject types
│   ├── Tests/PlayMode/            # UTF Play Mode tests (.asmdef)
│   ├── Tests/EditMode/
│   ├── Art/Models/  Art/Animations/  Art/Sprites/  Audio/  UI/  Data/  Localization/ (extracted string tables, CSV)
│   ├── Data/Items/                # items_build output: Items/ Recipes/ Loot/ + Resources/ItemDatabase.asset (inventory kit)
│   ├── Art/Icons/Items/<id>.png   # item icons (found by id)
│   ├── Scripts/Starter/<Kit>/     # starter kits incl. the system kits (UIKit, SettingsMenu, SaveSlots, GamePause, MainMenu, PhotoMode, Inventory)
│   ├── Narrative/                 # ink scripts (main.ink + one .ink per scene; #speaker / #id line tags)
│   ├── Audio/Voice/<lineId>.wav   # voice clips made by the studio's "Generate voices" (agents' clips: Audio/<idea-id>/voice/)
│   └── Prefabs/  Scenes/
├── _Staging/<idea-id>/            # generated assets awaiting Tier-2 review (ignored, never imported by Unity)
│   ├── models/  animations/  sprites/  ui/  audio/
└── worktrees/<role>-<idea-id>/    # lazy git worktrees (ignored)
```

`<idea-id>` format: `idea-<4-digit seq>-<kebab-slug>`, e.g. `idea-0007-grapple-hook`.
Branch per worktree: `studio/<idea-id>/<role>`; integration branch (git forbids a ref that is also a ref directory, hence the suffix):
`studio/<idea-id>/integration`.

## Roles and write allowlists (globs relative to the worktree root)

Every role may also write its own `.gamedev-agent/<role>/MEMORY.md`.
Globally **denied for every role** (raw YAML law): `**/*.unity`, `**/*.prefab`,
`**/*.mat`, `**/*.anim`, `**/*.controller`, `**/*.overrideController`,
`**/*.asset`, `**/*.meta`, `ProjectSettings/**`, `Library/**`, `.git/**`,
`.gamedev-agent/GLOBAL_RULES.md`, `.gamedev-agent/*/AGENT.md`, `.gamedev-agent/architecture.toml`.

| role dir | writes | primary MCP tools |
|---|---|---|
| `orchestrator` | `Docs/**` | game_context_snapshot, gdd_and_symbol_indexer, asset_library_search, perf_audit (read-only), voice_dub_status, ui_flow (read), items_design (read), system_kits_list, studio_status, usage_report, backlog, studio_job, jam_status, doctor_quick, scene_merge_status, playtest_list, gdd_sections, knowledge_remember, perf_history, publish_plan (dry run), game_ci_preview, workspace_projects, shared_library_search, shared_kits_list |
| `ideation-generalist` | `Docs/GDD.md`, `Docs/Pitches/**`, `Design/balance/**`, `Design/cutscenes/**`, `Design/difficulty/**`, `Design/levels/**` | game_context_snapshot, gdd_and_symbol_indexer, asset_library_search, image_generate (concept only), balance_simulate, data_table (types/export), level_generate, `dialogue_check`, `progression_check`, tutorial_mechanics, cutscene_script, playtest_heatmap, terrain_generate (preview only), difficulty_profile, difficulty_simulate, difficulty_fit, material_library (read-only), ui_flow (read), level_sketch, items_design (read), loot_simulate, system_kits_list, camera_rig (read/validate), ability_design (read/validate), ability_balance, studio_status, backlog, studio_job, jam_status, playtest_list, gdd_sections, knowledge_remember, dressing_plan (plan only), extmodels_search, environment_spec (read/validate), vehicle_profile (read/estimate) |
| `unity-systems` | `Assets/_Project/Scripts/**`, `Assets/_Project/Tests/**`, `Assets/_Project/Localization/**`, `Packages/manifest.json`, `Design/balance/**`, `Tests/Saves/**`, `Assets/_Project/Levels/**`, `Design/progression.toml`, `Design/animation/**`, `Design/lighting/**`, `Design/terrain/**`, `Design/ai/**`, `Design/feel/**`, `Assets/_Project/AI/**`, `Assets/_Project/Settings/Feel/**`, `Design/ui/**`, `Assets/_Project/UI/Flow/**`, `Design/levels/**`, `Design/items/**`, `Assets/_Project/Data/Items/**`, `Design/cameras/**`, `Design/abilities/**`, `Assets/_Project/Abilities/**` (tool-written), `Assets/_Project/Cameras/**`, `Design/dressing/**`, `Design/environment/**`, `Design/vehicles/**` | unity_scene_graph, unity_prefab_wire, unity_live_eval, unity_run_tests, gdd_and_symbol_indexer, localization_string_extractor, asset_library_search, input_rebind_ui_create, balance_simulate, data_table, save_schema_snapshot, save_migration_scaffold, netcode_check, unity_multiplayer_scene, crash_list, level_generate, unity_level_build, tweak_list, tweak_set, feel_apply, `progression_check`, animator_spec, animator_build, animator_inspect, rig_setup, lighting_presets/apply/probes/bake/snapshot, terrain_generate, terrain_build, prop_scatter, music_hooks, music_project, ai_tree_check, ai_tree_build, ai_debug, feel_profile, perf_audit, perf_fix, perf_verify, difficulty_profile, difficulty_simulate, difficulty_fit, ui_flow, ui_screen_generate, level_sketch, items_design, loot_simulate, items_build, items_icons, system_kits_list, unity_system_kit_hookup, camera_rig, camera_rig_build, camera_rig_live, camera_rig_preview, ability_design, ability_balance, ability_build, studio_status, backlog, studio_job, doctor_quick, scene_merge_status, playtest_list, gdd_sections, perf_history, game_ci_preview, dressing_probe, dressing_plan, dressing_apply, ragdoll_build, cloth_setup, destructible_build, environment_spec, environment_build, environment_live, vehicle_profile, vehicle_apply, vehicle_test_track |
| `3d-modeling` | `_Staging/*/models/**`, `Assets/_Project/Shaders/**`, `Design/vfx/**`, `Design/lighting/**`, `Design/terrain/**`, `Design/dressing/**`, `Design/environment/**` | asset_library_search/fetch, blender_batch, image_generate (concept, texture), texture_tileable, mesh_budget_and_rig_auditor, style_bible_checker, blender_queue_lock, submit_for_review, shader_create/check/preview, vfx_presets, vfx_build, vfx_preview, lighting_presets/apply/probes/bake/snapshot, terrain_generate, terrain_build, prop_scatter, perf_audit, perf_fix, perf_verify, model_from_image, model_postprocess, material_generate, material_from_textures, material_library, level_sketch (read), perf_history, dressing_probe, dressing_plan, dressing_apply, ragdoll_build, cloth_setup, fracture_mesh, destructible_build, texture_upscale, extmodels_search, extmodels_import, environment_spec, environment_build, environment_live |
| `animation-rigging` | `_Staging/*/animations/**`, `Design/cutscenes/**`, `Design/animation/**`, `Assets/_Project/Audio/**/*.visemes.json`, `Design/lipsync/**`, `Design/cameras/**`, `Assets/_Project/Cameras/**` | asset_library_search/fetch, blender_batch, auto_rig, retarget, mesh_budget_and_rig_auditor, animation_contact_sheet_renderer, blender_queue_lock, submit_for_review, cutscene_script, cutscene_build, cutscene_preview, animator_spec, animator_build, animator_inspect, rig_setup, lipsync_generate, lipsync_map, lipsync_bake, model_postprocess, camera_rig, camera_rig_build, camera_rig_live, camera_rig_preview, ragdoll_build, cloth_setup |
| `2d-ui-design` | `_Staging/*/sprites/**`, `_Staging/*/ui/**`, `Assets/_Project/Localization/**`, `Assets/_Project/Shaders/UI/**`, `Assets/_Project/Localization/**`; narrative mode: `Assets/_Project/Narrative/**`, `Design/characters/**`, `Design/vfx/**`, `Design/characters/**`; UI flow: `Design/ui/**`, `Assets/_Project/UI/Flow/**` | sprite_tool, image_generate, texture_tileable, asset_library_search/fetch, ui_resolution_matrix_renderer, accessibility_audit, style_bible_checker, localization_string_extractor, submit_for_review, shader_create/check/preview, `dialogue_check`, `dialogue_lines`, tutorial_mechanics, vfx_presets, vfx_build, vfx_preview, material_generate, material_from_textures, material_library, ui_flow, ui_screen_generate (UXML/USS), items_design (read), items_icons, system_kits_list, studio_job, gdd_sections, texture_upscale |
| `audio-sound` | `_Staging/*/audio/**`, `Assets/_Project/Scripts/Audio/**`, `Design/music/**`, `Assets/_Project/Audio/**/*.visemes.json`, `Design/lipsync/**` | sfx_generate, audio_generate, voice_list, asset_library_search/fetch, audio_batch_master, submit_for_review, `voice_lines_generate`, music_project, music_analyze, music_fix, music_build, voice_dub, voice_dub_status, lipsync_generate, lipsync_map, lipsync_bake, environment_spec (read: weather / phase events for ambience) |
| `qa-telemetry` | `Assets/_Project/Tests/**`, `Assets/_Project/Localization/**`, `Tests/Replays/**`, `Docs/QA/**`, `Docs/ACCESSIBILITY.md`, `Tests/Saves/**`, `Tests/Golden/**` | unity_input_replay, unity_profiler_gate, unity_run_tests, unity_scene_graph, unity_live_eval, ui_resolution_matrix_renderer, accessibility_audit, localization_string_extractor, save_schema_snapshot, save_migration_scaffold, netcode_check, crash_list, `dialogue_check`, `progression_check`, playtest_heatmap, golden_capture, golden_compare, golden_accept, soak_report, ai_tree_check, ai_debug, perf_audit, difficulty_profile (read), difficulty_simulate, difficulty_fit, voice_dub_status, items_design (validate), loot_simulate, camera_rig_live, ability_balance, studio_status, usage_report, backlog, studio_job, doctor_quick, playtest_list, gdd_sections, perf_history, publish_plan (dry run), game_ci_preview, l10n_visual_qa |

Tools available to every role: `memory_append`, `report_progress`,
`gdd_and_symbol_indexer`, `game_context_snapshot`, `knowledge_search`.

Scene/prefab/ScriptableObject-asset mutations happen **only** through
`unity_prefab_wire` / `unity_live_eval` / `tweak_set` / `feel_apply` / `ai_tree_build` / `feel_profile` (which run inside the Editor).

## Lip-sync & localized voice (bridge 0.9.0)

| tool | roles | what it does |
|---|---|---|
| `lipsync_generate` | audio-sound, animation-rigging | viseme tracks `<lineId>.visemes.json` (rest/AA/E/I/O/U/MBP/FV/L/WQ keys + word timings) next to every voice clip whose track is missing or stale (clip hash); free audio estimate, or `alignment:"forced"` → ElevenLabs `/v1/forced-alignment` (audio-sound; billed per second) |
| `lipsync_map` | audio-sound, animation-rigging | `Design/lipsync/<character>.json`: viseme → blendshapes + blink shapes, auto-detected from the face mesh (`lipsync_blendshapes` bridge call) for Oculus `viseme_*`, ARKit 52, VRM / VRoid `A I U E O`, custom names |
| `lipsync_bake` | audio-sound, animation-rigging | bridge `lipsync_bake`: tracks → AnimationClips with `blendShape.*` curves in `Assets/_Project/Animations/LipSync/` (Timeline cutscenes) |
| `voice_dub` | audio-sound | per target locale: `tts` (Dialogue-table translation in the character's voice, `/with-timestamps` → exact lip-sync) or `dub` (ElevenLabs Dubbing of the source clip); mastered to the source loudness, length check (`[dubbing] max_growth_pct`, default 25 %), provenance (`kind:"dub"`) + viseme sidecars in `_Staging/<idea>/audio/voice/<locale>/`; plan/estimate first, `maxChars` / `maxMinutes` caps |
| `voice_dub_status` | audio-sound, qa-telemetry, orchestrator | read-only lines × locales matrix (missing / needs translation / no source clip / needs review / ready / too long / stale / failed) |

The studio's own runs (Narrative tab → LIP-SYNC, Localization tab → VOICE DUBBING) stage dubs in
`.gamedev-studio/dubbing/staged/<locale>/` with a review queue (`.gamedev-studio/dubbing/pending.json`,
A/B playback against the source, Accept / Reject per line or locale); accepted dubs live in
`Assets/_Project/Audio/Voice/<locale>/<lineId>.wav`. "Update voice library" fills the `lipsync` starter kit's
`VoiceLibrary` asset and the `VoiceLines` Asset Table (com.unity.localization) so runtime playback picks the
active locale's clip (`VoiceLocale.Current`). See [lipsync-and-dubbing.md](lipsync-and-dubbing.md).

## Tier-2 review flow

1. Asset role writes into `_Staging/<idea-id>/<kind>/…`.
2. Role calls `submit_for_review {path, assetId, kind, notes}` (`assetId` = blueprint manifest id, required); the MCP server runs the
   automated gate (mesh audit / contact sheet / style check / UI matrix /
   loudness) and only then inserts a `review_items` row with status `pending`.
3. Human: **Accept & Import** → studio moves the file to its `Assets/_Project/…`
   destination in the role's worktree, commits, and asks the bridge to import;
   **Reject**; or **Send Back** → note + asset metadata injected as a new turn
   into the owning agent's thread.
4. Unity wiring tasks that depend on an asset stay blocked in the DAG until the
   item is accepted.

## Asset accelerators (no paid API keys needed)

| tool | roles | what it does |
|---|---|---|
| `asset_library_search` | orchestrator, ideation, unity-systems, 3D, animation, 2D/UI, audio | CC0 search on Poly Haven (models, textures, HDRIs) and ambientCG (PBR materials, HDRIs) + the user's packs on disk (`[asset_library] folders`, default: Unity Asset Store cache, `~/GameAssets`, `~/Downloads`; loose files and `.zip`s) |
| `asset_library_fetch` | 3D (model/texture/hdri/package), animation (model/package), 2D/UI (texture), audio (audio) | stages into `_Staging/<idea>/<kind>/<id>/` (local: flat; `.unitypackage`: `packages/`), writes `<name>.license.json`, appends `Docs/CREDITS.md` in the main project |
| `sfx_generate` | audio | sfxr-style synth (16 presets), N seeded variations → `audio/raw/` → mastered into `audio/` with a gate preview per take |
| `sprite_tool` | 2D/UI | `pack_atlas`, `slice_grid`, `pixelate`, `quantize_palette`, `outline`, `trim`, `pad`, `palette_swap` |
| `blender_batch` | 3D, animation | headless `blender -b --factory-startup --disable-autoexec` recipes: `unity_fbx_export`, `glb_to_fbx`, `decimate_lods`, `auto_uv`, `apply_transforms`, `render_thumbnail`; serialized with `blender_queue_lock`'s machine lock |

## Code health & build size

| tool | roles | what it does |
|---|---|---|
| `code_health` | unity-systems, qa-telemetry | tree-sitter C# lints (per-frame lookups / GetComponent / Camera.main, per-frame allocations: new collections & arrays, string concat / interpolation / Format, LINQ, capturing lambdas, foreach over interfaces; SendMessage, empty callbacks, `tag ==`, public fields), asmdef graph + cycles, namespace cycles, god classes, and (`sections: ["unused"]`) unused scripts / assets from the GUID reference graph |
| `build_size_report` | unity-systems, qa-telemetry, 3D, animation, 2D/UI, audio | latest player build by category / asset (bridge `build-reports/` JSON, else Editor.log "Build Report"), delta vs the previous build of the target, Addressables groups/bundles, optional per-platform import audit (bridge `import_audit`) with estimated savings |
| `import_fix` | unity-systems, 3D, animation, 2D/UI, audio | applies recommended import settings via the bridge `import_fix` (platform overrides, mipmaps, sRGB, Read/Write, load type, codec, force mono, mesh compression); previous values go to `.gamedev-studio/import-fixes.jsonl` for undo |

The merge queue runs the C# lints on every feature diff (`studio-core::code_health::gate`)
and logs the findings the branch introduced. `[code_health]` in
`.gamedev-agent/project.toml`: `gate = "warn"` (default) | `"block-high"` | `"off"`,
`disabled_rules = [...]`, `god_class_lines = 600`, `god_class_methods = 40`,
`keep_paths = ["Assets/Art/Source/"]` (never reported as unused).

## Architecture guardrails & test coverage

| tool | roles | what it does |
|---|---|---|
| `architecture_check` | unity-systems, qa-telemetry, orchestrator | checks the worktree against `.gamedev-agent/architecture.toml` (read from the user's project root): layer dependencies (may use / events only), asmdef references, forbidden and release-only APIs per layer, singletons, UnityEditor in runtime code, namespace ↔ folder, asmdef name prefix, file/class size; each violation is `block` or `warn` with a fix hint |
| `architecture_rules` | unity-systems, qa-telemetry, orchestrator | `get` (layers + rule actions + the instruction summary), `suggest` (rules inferred from the code — a proposal, never saved), `presets` |
| `coverage_map` | unity-systems, qa-telemetry, orchestrator | static reference coverage per type / folder / assembly (a test class references the type, names the method), tests found (EditMode/PlayMode), plus measured line coverage when the Code Coverage package has a run |
| `coverage_gaps` | unity-systems, qa-telemetry, orchestrator | untested public API ranked by risk (complexity × git churn × how untested) |
| `tests_generate` | unity-systems, qa-telemetry, orchestrator | queues a `tests-generate:` backlog item; the studio runs it as a QA quick task with the project's test conventions |

`.gamedev-agent/architecture.toml` (Architecture tab; presets *Clean layers*, *Event-driven*,
*Small team*, or "Suggest from current code"): `mode = "enforce" | "warn" | "off"`, `[[layer]]`
tables (`paths` folder prefixes or globs, `asmdefs`, `namespaces`, `may_use`, `events_only`,
`forbidden_apis`, `release_forbidden_apis`, `allow_singletons`, `runtime`), `[events]
type_patterns`, `[naming]`, `[limits]`, `[rules] <rule> = "off" | "warn" | "block"`. It is in
every role's deny list (agents cannot relax their rules) and its summary is appended to the
Unity Systems, QA and orchestrator instructions. The merge queue compares the committed
integration snapshot with its Git merge base, building a separate dependency map for each
with the same project policy. It rechecks unchanged callers when their dependency targets
move, including references resolved by `.asmdef.meta` GUIDs. Existing violations do not block;
new `block` violations do. If an enabled gate cannot read or check its inputs, the merge
queue reports an error rather than passing. This is static analysis, not Unity compilation:
for example, the C# scanner does not resolve ambiguous names like the C# compiler does.

`[coverage]` in `.gamedev-agent/project.toml`: `gate = "warn"` (default) | `"block"` | `"off"`
— new public classes/structs need at least one referencing test; `churn_days = 90`;
`include_editor = false`. Measured runs (Coverage tab) use Unity batch mode with
`-enableCodeCoverage -debugCodeOptimization` and write OpenCover XML to
`.gamedev-studio/coverage/run-<ms>/` (the Editor must be closed for the project).
## Perf fixer & dynamic difficulty (bridge 0.9.0)

| tool | roles | what it does |
|---|---|---|
| `perf_audit` | unity-systems, 3D, QA, orchestrator | bridge `perf_scene_audit` (+ optional `perf_capture_detail` Play Mode capture) + C# scans → findings ranked by estimated ms: static batching, GPU instancing, duplicate materials, SRP Batcher-breaking project shaders (shader lint), missing LODs, tiny shadow casters, realtime shadow lights, colliders, Instantiate/Destroy churn (pooling), per-frame lookups (code health), GC pressure, physics cost, Update() counts. Each finding: fix plan (editor / code / tool / manual), estimated gain, `safe`, stable id. Cached in `.gamedev-studio/perf-audit.json` |
| `perf_fix` | unity-systems, 3D | applies editor fixes by finding id (or explicit ops) through the bridge `perf_fix` (Undo group, scenes/materials saved, previous values journaled in `.gamedev-studio/perf-fixes.jsonl`; `revert:"last"` undoes); code/tool findings return the plan |
| `perf_verify` | unity-systems, 3D | baseline capture, then per fix kind apply → capture → keep only when the kind's metric (batches / frame time / physics time) improved beyond noise and frame p95 didn't regress, else revert |
| `difficulty_profile` | unity-systems, ideation (write), QA (read) | `Design/difficulty/<name>.toml` profiles (target deaths/10 min ± band, director gain / hysteresis / step / window, assist cap, signal weights, level-driven parameter curves); `apply` (unity-systems) writes `Assets/_Project/Settings/Difficulty/<name>.asset` via bridge `difficulty_profile_apply` |
| `difficulty_simulate` | unity-systems, ideation, QA | Monte Carlo of the director rule (mirrored from the `difficulty` kit) over recorded playtests (`player_death` / `player_damage` / `difficulty` telemetry events): level over time, time in band, oscillations |
| `difficulty_fit` | unity-systems, ideation, QA | grid search of gain × hysteresis × initial level for time in band; `save:true` writes the fitted profile |

The studio UI has the same actions: Performance → Perf fixer (Audit, Apply / Apply all safe
with confirmation, Verify with before/after bars, Fix code with agent, Undo last) and the
Difficulty tab (presets, director steppers, curve editor, Simulate, Fit, Apply to Unity).

## Multiplayer & crash tools

| tool | roles | what it does |
|---|---|---|
| `netcode_check` | unity-systems, qa-telemetry | static Netcode for GameObjects checks over `Assets/` (tree-sitter C# + Unity YAML): NetworkVariables outside a NetworkBehaviour / uninitialised, networked state written from MonoBehaviours or without `IsServer`/`IsOwner`, RPC name suffixes, RPCs outside NetworkBehaviours, prefabs with NetworkBehaviours but no NetworkObject, networked prefabs missing from every NetworkPrefabsList, `ServerListenAddress: 0.0.0.0` / literal all-interface listen addresses |
| `unity_multiplayer_scene` | unity-systems | bridge `multiplayer_scene`: NetworkManager prefab (Unity Transport on 127.0.0.1:7777), NetworkPlayer prefab, NetworkPrefabsList, Host/Client/Server panel and a scene (needs the `multiplayer` starter kit + NGO) |
| `crash_list` | unity-systems, qa-telemetry | crash groups imported on the Crashes tab (player logs, Windows crash folders, macOS `.ips`/`.crash`, zips): signature, counts, platforms, first/last seen, matched build commit (`studio-build.json`), suggested owner, backlog item, stack |

The multiplayer test launcher (Crashes tab / palette) starts the last build as
`-mpHost` + `-mpClient <i>` instances on 127.0.0.1 with `-logFile
Logs/Multiplayer/instance-<i>.log`; the studio itself opens no sockets.

## UI flow designer & sketch-to-level

| tool | roles | what it does |
|---|---|---|
| `ui_flow` | 2D/UI, Unity Systems (edit); Ideation, Orchestrator (read) | `Design/ui/flow.toml`: screens (full / modal / hud / overlay, transition, back), wireframes on a 32×18 grid, edges (`action:` / `event:` / `timer:` / `button:`); checks unreachable screens, dead ends, missing back/close, broken targets, overlaps, d-pad reachability |
| `ui_screen_generate` | 2D/UI (UXML/USS), Unity Systems (everything) | wireframe → `Assets/_Project/UI/Flow/Screens/<Name>.uxml/.uss` (style tokens from the project's USS / style bible), controllers `Assets/_Project/Scripts/UI/Flow/<Name>Screen.cs` (written once), `flow.json` + `UIFlowConfig.asset` for the `ui-flow` kit's router; resolution matrix on every screen; `image` shows a sketch to read; `wireScene` → bridge `ui_flow_build` |
| `level_sketch` | Unity Systems, Ideation (edit); 3D Modeling (read) | `Design/levels/<Name>.sketch.json`: paint ops, image import (k-means colours → tiles), export to the levelgen layout for `unity_level_build` with reachability + pacing |

See [ui-flow.md](ui-flow.md). Both are also tabs in the studio (UI flow, Sketch level).

## Level generator & shader assistant

| tool | roles | what it does |
|---|---|---|
| `level_generate` | ideation, unity-systems | deterministic layouts from a seed: `bsp` rooms + corridors, `cave` cellular automata, `wfc` Wave Function Collapse (overlapping 3×3 model learned from a small dungeon example, wall border constraint, bounded restarts on contradiction), `graybox` 3D rooms on floor levels joined by ramps. Pacing: difficulty along the critical path (intro → rise → peak → cooldown, or `linear`/`flat`/custom points) drives enemies, pickups (side rooms / dead ends) and hazards. Validation: one spawn + goal, BFS reachability (levels and ramps respected) for the goal and every enemy/pickup, path length in `[minPath, maxPath]`; failing seeds are retried with derived seeds (bounded). Code: `studio-core/src/levelgen/` |
| `unity_level_build` | unity-systems | bridge `level_build`: blockout primitives / ProBuilder cubes (reflection) / 2D Tilemap; `tileMap` → TileBase or prefabs; temporary in-memory NavMesh check of every marker; NavMeshSurface bake when AI Navigation is installed. The Levels tab in the studio does the same on an explicit click (`Assets/_Project/Levels/<Name>.level.json` + `Assets/_Project/Scenes/Levels/<Name>.unity`) |
| `shader_create` | 3D, 2D/UI | HLSL templates (`studio-templates/shaders/{urp,builtin}/<kind>.shader` + partials): unlit, lit, toon, dissolve, outline, water, custom; extra properties (SRP-Batcher CBUFFER) and an HLSL hook; linted before writing; compiled (`shader_check`) and a material created when the Editor is connected. Shader Graph JSON is never generated |
| `shader_check` | 3D, 2D/UI | structural lint (blocks, pragma functions, URP vs built-in, SRP Batcher coverage, duplicate properties) + static mobile/desktop budget (texture samples, dynamic branches, transcendental ops, variant estimate, alpha test, depth/opaque reads, float vs half) + Editor compiler messages |
| `shader_preview` | 3D, 2D/UI | bridge `shader_preview`: sphere/cube/quad/project mesh rendered in a temporary preview scene, returned as an image |

## Scene dressing & physics FX (bridge 0.10.0)

| tool | roles | what it does |
|---|---|---|
| `dressing_probe` | unity-systems, 3d-modeling | measures an area in the open scene (`target` room object / volume or `bounds`): floor/ceiling, walls, door openings, host surfaces, obstacles, a NavMesh walk grid; lists candidate prefabs (bounds, triangles, renderers); saved to `.gamedev-studio/dressing/last-probe.json` |
| `dressing_plan` | unity-systems, 3d-modeling, ideation (plan only) | theme (`tavern`, `sci-fi-lab`, `forest-clearing`, `dungeon` or `Design/dressing/<theme>.toml`) + area (probe, a DressRoom, or a levelgen layout room) → deterministic placements per seed: door-to-door corridors and door discs stay walkable, footprints never overlap, triangle/draw-call budget respected; saved as `.gamedev-studio/dressing/plan-<id>.json` |
| `dressing_apply` | unity-systems, 3d-modeling | instantiates a plan under `Dressing_<id>/<set>` (one Undo step, replaces the same id), `remove`s or `list`s groups; preview screenshot |
| `ragdoll_build` | unity-systems, 3d-modeling, animation-rigging | Humanoid ragdoll (scene object or prefab): Rigidbody + Box/Capsule/Sphere + CharacterJoint per body, Ragdoll-wizard joint limits, mass by anthropometric shares (`physics_fx::ragdoll_plan`) |
| `cloth_setup` | unity-systems, 3d-modeling, animation-rigging | Unity Cloth presets (cape, flag, skirt, hair): stiffness/damping, per-vertex max distance pinned at the anchor and growing to the free edge, colliders on Humanoid bones |
| `fracture_mesh` | 3d-modeling | Blender `fracture` recipe (Cell Fracture add-on when available, else Voronoi bisect cells): `_Staging/<idea>/models/<Name>_Fractured.fbx` + `.chunks.json` (chunk volumes) → asset review |
| `destructible_build` | unity-systems, 3d-modeling | intact + fractured prefabs in `Assets/_Project/Prefabs/Destructibles/` wired to the physics-fx kit's `Destructible`; chunk masses = volume × material density |

The **Dressing** tab runs the same probe → plan (top-down map with the kept-clear paths) → apply /
remove flow; the **Physics FX** tab builds ragdolls and cloth on the open scene, asks the 3D agent
to fracture a model, and builds the destructible prefab pair. Runtime: starter kit `physics-fx`
(`RagdollController`, `Destructible`, `FracturedPiece`).

## Lighting & terrain (bridge 0.8.0)

| tool | roles | what it does |
|---|---|---|
| `lighting_presets` | 3D, unity-systems | list / get / save mood presets: 8 built-ins (Sunny Day, Golden Hour, Overcast, Night, Horror, Neon City, Cozy Interior, Underwater) + `Design/lighting/*.toml` (project presets with the same name win) |
| `lighting_apply` | 3D, unity-systems | preset (+ slider `overrides`) → bridge `lighting_apply`: sun, ambient, fog, reflections, URP global Volume profile (`Assets/_Project/Lighting/<Preset>_Volume.asset`); before/after renders, exposure verdict per image (studio-media `exposure`), changed-pixel % and a light audit |
| `lighting_probes` | 3D, unity-systems | probe plan in studio-core (`probe_plan`: grid spacing widened to stay under `maxProbes`, reflection boxes per room or tile) → the Editor ray-casts each column onto every floor |
| `lighting_bake` | 3D, unity-systems | realtime / mixed / baked × draft / medium / high LightingSettings (`bake_settings`) → `Lightmapping.BakeAsync` (the Lighting tab shows live progress) |
| `lighting_snapshot` | 3D, unity-systems | main camera + orbit renders, exposure per image, realtime-light audit (shadow casters, overlap hotspots vs URP's per-object limit, extra suns) |
| `terrain_generate` | 3D, unity-systems, ideation (preview) | studio-core `terrain`: fBm/ridged/billow noise + domain warp, island falloff, terraces, thermal + hydraulic erosion, spline roads, biome splat (height/slope/moisture), Poisson-disk trees/props + detail density; preview image + stats + performance notes; `save` writes the spec |
| `terrain_build` | 3D, unity-systems | writes the spec + exports under `Design/terrain/`, bridge `terrain_build` → TerrainData/TerrainLayers in `Assets/_Project/Terrain/<name>/`, trees, props (≤ 2000), details |
| `prop_scatter` | 3D, unity-systems | Poisson-disk points in a target's collider bounds → ray-cast + instantiate a prefab (`<target>/Scatter_<prefab>`) |

The Lighting and Terrain tabs use the same code. The Terrain tab's "Find CC0
texture" searches Poly Haven / ambientCG / local packs and downloads into
`Assets/_Project/Terrain/Textures/<id>/` on the user's click (credited in
`Docs/CREDITS.md`); agents go through `asset_library_fetch` + the Tier-2 gate.

Network policy for the library: HTTPS client only (no listener), host allowlist
(`polyhaven.com/.org`, `ambientcg.com`, `struffelproductions.com` CDN) re-checked
on every redirect, `asset_library.max_download_mb` cap (default 512), file names
sanitised, zip entries flattened (zip-slip safe), downloads never executed.
Textures and HDRIs staged under `models/` are submitted with `kind:"model"`; the
gate checks file headers and resolution instead of running a mesh audit.

## Animator generator & VFX generator (bridge 0.8.0)

| tool | roles | what it does |
|---|---|---|
| `animator_spec` | animation, unity-systems | `Design/animation/<name>.toml` specs: list / get (plan summary + state graph per layer) / validate / save / template — parameters, layers with avatar masks by body part, states (clips, `Model.fbx#Clip` sub-clips, 1D/2D/direct blend trees), sub-state machines, transitions with readable conditions |
| `animator_build` | animation, unity-systems | bridge `animator_build`: creates or updates the controller in place (same GUID), generated `.mask` assets, states laid out from the transition graph; reports missing clips |
| `animator_inspect` | animation, unity-systems | bridge `animator_inspect`: an existing controller → spec (round-trips with `animator_build`) |
| `rig_setup` | animation, unity-systems | bridge `rig_setup`: Animation Rigging Rig + RigBuilder layer, TwoBoneIK (feet/hands with targets + hints), MultiAim look-at, DampedTransform chains from the spec's `[rig]` |
| `vfx_presets` | 2D/UI, 3D | presets (explosion, muzzle_flash, hit_spark, smoke, fire, magic_burst, trail, dust_puff, heal_aura, rain, snow) and `Design/vfx/<name>.toml` specs (preset + overrides) with a mobile/desktop budget (peak particles, overdraw, texture size, sub-emitters) |
| `vfx_build` | 2D/UI, 3D | bridge `vfx_build`: Shuriken prefab at `Assets/_Project/VFX/<name>.prefab`, shared particle materials (`VFX/Materials/`), procedural textures (`VFX/Textures/vfx_*.png`) |
| `vfx_preview` | 2D/UI, 3D | bridge `vfx_preview` returns verified timed frames, a contact sheet, an optional looping GIF and the texture-based budget. Each call publishes its own set under `.gamedev-studio/previews/<idea>/vfx/<effect>/`. |

The Animator tab draws each layer's state graph with an inspector and findings;
the VFX tab has a preset gallery with offline sketch thumbnails, sliders,
tint/texture/blend choices and a live budget meter.

## Cameras & abilities (bridge 0.9.0)

| tool | roles | what it does |
|---|---|---|
| `camera_rig` | unity-systems, animation-rigging (read-write); ideation (read/validate) | camera sets in `Design/cameras/<set>.toml`: list, get (plan with components per Cinemachine 3 / 2.x / fallback, diagram numbers: view size, dead/soft zone in world units, camera travel inside bounds), presets (`action-3rd-person`, `cozy-isometric`, `tight-platformer`, `twin-stick`), validate/save, from_preset, keep_live (write a value tuned in Play Mode back) |
| `camera_rig_build` | unity-systems, animation-rigging | bridge `camera_rig_build`: `CameraRig_<set>` with `Rig_<id>` per state (`StudioCameraRig`, Cinemachine camera when installed), `StudioCameraDirector`, brain custom blends (`Assets/_Project/Cameras/<set>_Blends.asset`), feel `CameraShake`; installs the `cameras` kit when missing |
| `camera_rig_live` | unity-systems, animation-rigging, qa | Play Mode status / set (fov, orthoSize, distance, damping, aimDamping, shoulderOffset, cameraSide, deadZone, softZone, lookAhead, framingSize, noiseAmplitude) / state switch |
| `camera_rig_preview` | unity-systems, animation-rigging | main-camera render from each rig (Edit Mode) → contact sheet |
| `ability_design` | unity-systems (read-write); ideation (read/validate) | ability sets in `Design/abilities/<set>.toml`: list, get (plain-language line per ability), template, validate/save |
| `ability_balance` | unity-systems, ideation, qa | sustained DPS (direct + DoT), TTK matrix vs archetypes at a level, DPS by level, findings (outliers > 3× median, free spam loops, unreachable combos, combo loops) |
| `ability_build` | unity-systems | writes `Assets/_Project/Abilities/<set>/` (AbilityDefinition / StatusEffectDefinition / ResistanceProfile / `<set>_Database`) as Unity YAML for the `abilities` kit (paths recorded for the merge gate), then bridge `ability_build` imports them and links spawn prefabs |

The same actions are the Cameras and Abilities tabs in the studio (see docs/cameras-and-abilities.md).

## Surface audio & 2D animation (bridge 0.10.0)

Write globs added: `Design/audio/**` (unity-systems, audio-sound) and `Design/anim2d/**`
(2d-ui-design, animation-rigging).

| tool | roles | what it does |
|---|---|---|
| `surface_audio_map` | audio-sound, unity-systems (read-write; `plan`/`generate` takes: audio-sound only); orchestrator, qa (get / coverage / plan) | `Design/audio/surfaces.toml` (8 default surfaces: grass, gravel, wood, metal, stone, water, snow, carpet): get, coverage (surfaces × footstep / land / impact_light / impact_heavy — imported, staged, target takes, missing\|thin\|ok, stem `SFX_<Surface>_<Event>`), default, save, plan, generate (`procedural` free sfxr takes tuned per surface, or `elevenlabs` paid takes capped by `maxClips`) into `_Staging/<idea>/audio/` |
| `surface_audio_build` | audio-sound, unity-systems | bridge `surface_audio_build`: the `surface-audio` kit's SurfaceAudioMap asset (detection SurfaceType → PhysicsMaterial → dominant terrain layer → tag → default; clips, volume/pitch, footstep/impact/occlusion settings) |
| `reverb_zones_build` | audio-sound, unity-systems | AudioReverbZones per room (explicit rooms or a level layout; preset from size/shape/material); `plan: true` previews |
| `sprite_frames_generate` | 2d-ui-design, animation-rigging (read-write); orchestrator (list / get / plan) | `Design/anim2d/<Name>.toml` sets: list, get, new, save, plan (paid image count), run (OpenAI image edits with the base sprite as reference, capped by `maxImages`; split → scale → align on a shared pivot → palette lock), reprocess (free, from `_raw/`); returns an onion-skin preview |
| `spritesheet_pack` | 2d-ui-design, animation-rigging | grid sheet (padding / extrude / power-of-two) + `<Name>_sheet.json` (rects, Unity rects, per-frame pivots, animations with holds expanded) into staging |
| `spritesheet_import` | 2d-ui-design, animation-rigging | bridge `spritesheet_import`: slice an accepted sheet with per-frame pivots, one AnimationClip per action, optional Animator states |
| `rig2d_setup` | 2d-ui-design, animation-rigging | `template` (humanoid cut-out [rig]), `cutout` (bridge `rig2d_setup` prefab: bone transforms + offset SpriteRenderers), `skeletal` (PSD Importer + Skinning Editor checklist — mesh-deform weights have no public API) |

The same actions are the Surface audio and 2D animation tabs in the studio. Runtime kit:
`surface-audio` (`Game.Starter.SurfaceAudio`: Footsteps, ImpactAudio, AudioOcclusion,
SurfaceType, SurfaceAudioMap).

## Generation tools (paid APIs / Blender)

| tool | roles | what it does |
|---|---|---|
| `image_generate` | 2D/UI, 3D (concept, texture), ideation (concept) | OpenAI Images API (`POST api.openai.com/v1/images/generations`, default model `gpt-image-2.6-flare`, `OPENAI_API_KEY`). Prompt = purpose brief + request + style-bible keywords/palette. PNGs → `sprites/`, `sprites/concept|textures/`, `ui/`, `ui/icons/`, `models/concept|textures/` or `Docs/Pitches/Concepts/<idea>/`, each with `<name>.provenance.json`; style check + sprite inspect per image; tileable textures get an edge-seam check and optional `fixSeams` (blend/mirror) |
| `texture_tileable` | 2D/UI, 3D | edge-seam check (wrap step vs interior step, border brightness drift) and blend/mirror fix for any texture in the worktree |
| `audio_generate` | audio | ElevenLabs sound effects (`/v1/sound-generation`), music (`/v1/music`) and TTS (`/v1/text-to-speech/{voice}`), `ELEVENLABS_API_KEY`; MP3 → `audio/raw/` → mastered into `audio/` (master kind recorded for the gate), loop-seam check + crossfade for music/ambience/loops, provenance sidecar |
| `voice_list` | audio | ElevenLabs `GET /v2/voices` (id, name, labels, preview URL) |
| `auto_rig` | animation | headless Blender + Rigify: metarig fitted to the mesh bounds → generated rig → automatic weights → clean deform-only armature with Unity Humanoid names (or Rigify `DEF-*` + `<stem>.humanoid.json`), weight coverage + missing humanoid bones reported, `Rigify_<stem>.blend` kept |
| `retarget` | animation | headless Blender: Mixamo-named (or `boneMap`) source clips → target rig via Copy Rotation/Location constraints after rest-pose alignment, NLA bake, one `SK_<Name>@<Clip>.fbx` per clip in `animations/clips/`, each audited |

## Image → 3D and materials (bridge 0.9.0)

| tool | roles | what it does |
|---|---|---|
| `model_from_image` | 3D | Tripo 3D API v3 (`openapi.tripo3d.ai`, `TRIPO_API_KEY`; paid, cost reported, optional monthly cap `[generation] tripo_monthly_usd_cap` in `project.toml`): upload image → `image-to-model` task (H series `v3.1-20260211`, PBR) → poll → signed download (no auth header, `tripo3d.ai` hosts only) into `models/raw/` → Blender `model_postprocess` → `models/SM_<Name>.fbx` + provenance → budget audit + style check → turntable; optional `submit`. Stages are a job in db meta `img3d:<idea>:<job>` (Asset Forge shows them) |
| `model_postprocess` | 3D, animation | headless Blender: bake transforms, scale to `targetHeight` m, bottom-centre pivot, decimate to the triangle budget, add missing UVs, report UV overlap / stretch / outside-0..1 %, textures over budget, `SM_<Name>` / `M_<Name>_NN` names, optional `_LOD1/_LOD2`, export with texture sidecars, audit + turntable |
| `material_generate` | 3D, 2D/UI | OpenAI Images seamless albedo (preset + style bible) → seam check / blend fix → locally derived height, normal (OpenGL +Y), roughness, AO, metallic, packed `T_<Name>_MetallicSmoothness` (R metal, A smoothness) → `…/materials/<Name>/T_<Name>*.png` + `T_<Name>.material.json` + lit-sphere preview |
| `material_from_textures` | 3D, 2D/UI | the same set from existing images (albedo + any supplied normal/roughness/metallic/ao/height; the rest derived) |
| `material_library` | 3D, 2D/UI (ideation: list/search/duplicates only) | project materials (bridge `material_list`, thumbnails), generated sets and CC0 matches; tags, search, duplicate detection (same shader + texture set); with the Editor: `create` a Unity material from an imported set (`material_pbr_create`: importer types, tiling, packed smoothness) and `apply` it to renderers (`material_apply`, Undo) |

Humans: **Asset Forge → Image → 3D model** (pick or drop an image, options, live stage list, turntable, Open review) and the **Materials** tab (generate or derive a set into `Assets/_Project/Materials/Generated/<Name>/`, live map + sphere previews, Create in Unity, Apply to selection, library grid with search/tags/duplicates).

## Upscaling and external models

| tool | roles | what it does |
|---|---|---|
| `texture_upscale` | 3D, 2D/UI | Real-ESRGAN (capability `ai-upscaler`: pinned portable build, models `realesrgan-x4plus` / `-anime` / `realesr-animevideov3`, Vulkan GPU) or built-in pixel-art (nearest / Scale2x / Scale3x) and Lanczos scalers; ×1 clean-up, ×2–×4, exact `target`; tileable wrap-pad + seam check; alpha split/merge; palette preservation; `<stem>@<k>x.png` + provenance (+ the source's licence sidecar, `derivedFrom`); before/after preview image |
| `extmodels_search` | 3D, ideation | Sketchfab Data API v3 search (public; `license`, `max_face_count`, `animated` filters) and Poly Pizza v1.1 (`POLYPIZZA_API_KEY`); every hit with licence, project verdict (`[licenses] commercial`), TASL attribution, triangles, thumbnail |
| `extmodels_import` | 3D | model details + licence from the source → policy (NC in a commercial game / ND with clean-up / editorial / unknown blocked; exceptions only from the developer in Asset Forge, db `extmodels:override:<source>:<id>`) → download (Sketchfab `SKETCHFAB_API_TOKEN`, signed S3 archive without the token; ≤ 20/hour/source) or a Fab file + declaration → zip-slip-safe unpack into `models/raw/<Name>/` (glTF URIs fixed for renamed files) → `<stem>.license.json` → `model_postprocess` → audit + turntable → optional submit. Jobs in db meta `extimport:<idea>:<job>` |

Humans: **Materials → Upscale & clean up** (pick or drop images, choose realistic / painted / pixel art / smooth and the size, before/after previews) and **Asset Forge → External models** (search with licence filters and triangle limits, thumbnails, licence verdict + attribution per model, Import / Import anyway… with an explicit exception, Fab file import with declaration, live import jobs). See [upscale-and-external-models.md](upscale-and-external-models.md).

## Cutscenes and heatmaps (bridge 0.7.0)

| tool | roles | what it does |
|---|---|---|
| `cutscene_script` | ideation, animation | list / get / validate / save shot lists in `Design/cutscenes/<name>.toml` (presets wide, medium, close, over-shoulder, dolly-in, orbit, tracking; dialogue line ids + voice clips, animations, triggers, signals, fades, letterbox) — see [cutscenes.md](cutscenes.md) |
| `cutscene_build` | animation | studio plan → bridge `cutscene_build`: `Assets/_Project/Cutscenes/<name>/<name>.playable` on `Cutscene_<name>` (PlayableDirector) with Cinemachine 3 cameras (plain cameras without it), animation / audio / signal tracks and a letterbox + fade overlay; recorded as bridge-written paths for the merge gate |
| `cutscene_preview` | animation | Edit Mode scrub → frames → contact sheet in `.gamedev-studio/previews/<idea>/cutscenes/` |
| `playtest_heatmap` | QA, ideation | `Tests/Replays/*/log.json` positions / telemetry → gaussian heatmap over a `level_topdown_capture` map (stored in `.gamedev-studio/heatmaps/maps/`), hot spots in world coordinates |

Keys are stored in Credential Manager / Keychain (Settings → API keys), injected
into `codex app-server`'s environment and forwarded to the studio MCP server via
`env_vars` only for the roles above. The generation client is HTTPS-only with
an exact-host allowlist (`api.openai.com`, `api.elevenlabs.io`), never follows
redirects, caps responses (images 192 MB, audio 64 MB), never logs keys and
scrubs them from error text; downloaded media is decoded as data, never run.
## Adaptive music (bridge 0.8.0)

| tool | roles | what it does |
|---|---|---|
| `music_project` | audio-sound (write), unity-systems (read) | list / get (TOML, issues, a generation prompt + exact length per stem) / validate / save / template / relink `Design/music/<name>.toml` |
| `music_analyze` | audio-sound | per stem: detected tempo + confidence, first-beat offset, duration vs the cue's bars at its BPM, loudness, loop seam; alignment notes with fixes |
| `music_fix` | audio-sound | `fit_length` (trim/pad to exactly the cue length) or `declick` (fades at the loop point) on a stem |
| `music_build` | audio-sound | bridge `music_build`: MusicCue + MusicSet assets for the `adaptive-music` starter kit under `Assets/_Project/Audio/Music/<name>/`; hand-edited assets need `force` |
| `music_hooks` | unity-systems | SetState / SetIntensity / SetParameter / TriggerStinger / OnBeat / OnBar with the project's real names + a C# snippet |

See [adaptive-music.md](adaptive-music.md).

## Balance & save data

| tool | roles | what it does |
|---|---|---|
| `balance_simulate` | ideation, unity-systems | seeded Monte Carlo over `Design/balance/<name>.toml` (XP/level curves, currency sources/sinks, weighted drop tables with pity) for N players × M sessions; percentiles per session, time-to-level, drop shares, pity stats, warnings; `overrides` compare tunings without editing the file. Formulas are a bounded arithmetic language (no code execution) |
| `data_table` | unity-systems (types/export/import), ideation (types/export) | ScriptableObjects of one type ⇄ CSV via the bridge (`guid,path,<propertyPath>…`); imports are Undo-recorded and type-checked per cell; changed `.asset` paths are recorded as bridge-written for the sweep/merge gate |
| `save_schema_snapshot` | unity-systems, QA | records the `SaveData` shape (`Tests/Saves/schema_v<N>.json`) + a deterministic sample save (`save_v<N>.json`) and installs `Assets/_Project/Tests/EditMode/Saves/` (migration + fuzz tests, `Game.Tests.Saves.asmdef`) |
| `save_migration_scaffold` | unity-systems (QA: snapshot/tests only) | after a `SaveData` change: bumps `CurrentVersion`, writes `Migrations/SaveMigration_V<N>_To_V<N+1>.cs` (renames/type changes marked `TODO(save-migration)`), registers it in `SaveMigrations.cs`, snapshots the new version |

The Balance tab runs the same simulator with charts and opens data tables in a
sortable grid (column min/max/avg) that saves back through the bridge.

**Merge gate (save data):** once `Tests/Saves/` holds a snapshot (a save format
shipped), a feature that changes the save type (or a type it contains) is blocked
unless the latest snapshot matches the code (static read, same fingerprint), every
snapshot step `vN → vN+1` has an `ISaveMigration`, and every snapshot has its
`save_v<N>.json` fixture.

## Golden images & soak tests (bridge 0.8.0)

| path / tool | what it is |
|---|---|
| `Tests/Golden/golden.toml` | scenes, views (scene camera or pose), resolutions, tolerances (ΔE, % changed, SSIM, AA allowance, ignore masks) and the merge-gate mode |
| `Tests/Golden/<scene key>/<view>@<W>x<H>.png` | committed baselines (the developer approves every new one) |
| `Tests/Golden/PROPOSED.md` | baselines QA proposed with a reason (`golden_accept`) |
| `.gamedev-studio/golden/<run>/` | runs: `run.json`, `capture/`, `baseline/`, `diff/` heat-maps (merge gate + "Run golden tests") |
| `.gamedev-studio/soak/<run>/` | soak runs: `run.json`, `samples.jsonl`, `report.md` |
| `golden_capture` / `golden_compare` / `golden_accept` | qa-telemetry: capture + compare in the worktree, compare two images, propose baselines |
| `soak_report` | qa-telemetry: soak findings (leaks on post-GC memory floors, object counts, frame-time drift, error bursts, crashes) |

See [golden-and-soak.md](golden-and-soak.md).

## Items, crafting & system kits

| tool | roles | what it does |
|---|---|---|
| `items_design` | unity-systems (all actions), ideation / 2D-UI / QA / orchestrator (get, validate) | `Design/items/*.toml` (items, recipes, loot tables, vendors — docs/items.md): `get`, `validate` (unobtainable recipe inputs, item-duplicating crafting loops, buy-craft-sell arbitrage, never-obtainable items, nested loot cycles, pity rarities nothing drops, stack/weight mistakes), `template`, `set` (whole file, parsed before writing), `upsert` (one entry) |
| `loot_simulate` | unity-systems, ideation, QA | seeded loot simulation with the inventory kit's `LootRoller` rules: per drop the average per kill, chance per kill, kills to first (p10…p90), share of players who never got one; rarity shares, empty kills, pity triggers, value per kill |
| `items_build` | unity-systems | builds the TOML into `ItemDefinition` / `RecipeDefinition` / `LootTable` / `ItemDatabase` assets via the bridge (`items_build`); refuses on validation errors; created/updated paths recorded for the sweep/merge gate |
| `items_icons` | unity-systems, 2D-UI | items without an icon + a ready `image_generate` prompt (one `<item id>.png` each) |
| `system_kits_list` | unity-systems, ideation, 2D-UI, orchestrator | the common systems kits (ui-kit, settings-menu, save-slots-ui, pause-menu, main-menu, photo-mode, inventory): what each provides, dependencies, components the hookup adds, string-key prefix, gameplay API, installed? |
| `unity_system_kit_hookup` | unity-systems | bridge `system_kit_hookup`: adds an installed kit's components to the open scene (`Systems` object or the Player) plus the screens it opens |

The Items tab runs the same check, graph, simulator (with live weight edits) and
build; Setup → Starter kits has **Add to scene** next to each system kit.

## Release manager & agent review (bridge 0.10.0)

| tool | roles | what it does |
|---|---|---|
| `release_status` | every role (shared) | the go/no-go checklist of the user's project from recorded results: tests, C# compile, golden images, soak (window `[release] soak_days`), perf p95 budget, build size delta, licenses, accessibility, crash groups, save-data compatibility, localization completeness, store settings, code health, architecture, coverage — pass / warn / fail / not configured with age and verdict; `refresh: true` re-runs the offline checks |
| `release_prepare` | orchestrator | the release plan only: version (default suggested), tag `v<version>`, branch `release/<version>`, commit, targets, draft notes since the last tag, blocking + warning items, plan errors (tag exists, dirty tree) |
| `agent_stats` | orchestrator, ideation | per role: task success rate, retries, attempts, gate failures by gate (compile, tests, code health, architecture, coverage, golden, asset style, license, write scope, save data, conflicts), Tier-1 / Tier-2 rejections, tokens and minutes per task, model route; failure patterns (TF-IDF keyword clusters of feedback); routing advice; A/B outcomes |

Human-only (Release / Agent review tabs): setting the version (bridge
`release_version`, or ProjectSettings.asset while Unity is closed), creating the
release branch + annotated tag (local, never pushed; the notes go to
`Docs/CHANGELOG.md` first), release builds, hotfix branches (cherry-picks in a
throw-away worktree under `.gamedev-studio/hotfix/`), accepting AGENT.md /
GLOBAL_RULES.md proposals (written + committed alone) and applying routing
advice (Settings → Models). Checklist answers are cached in `meta`
(`release-check:<id>`); `unity_run_tests` / `unity_compile` on the project record
telemetry (`unity_tests`, `unity_compile`), the merge queue records `merge_gate`
and Tier-1 decisions `tier1_decision`. See [release-and-agent-review.md](release-and-agent-review.md).

## Staging kind → destination on accept

| kind | staging dir | destination |
|---|---|---|
| `model` | `models/` | `Assets/_Project/Art/Models/<idea-id>/` |
| `animation` | `animations/` | `Assets/_Project/Art/Animations/<idea-id>/` |
| `sprite` | `sprites/` | `Assets/_Project/Art/Sprites/<idea-id>/` |
| `ui` | `ui/` | `Assets/_Project/UI/<idea-id>/` |
| `audio` | `audio/` | `Assets/_Project/Audio/<idea-id>/` |


## Capabilities & skills

* `.gamedev-agent/project.toml` — `[capabilities.<id>]` tables (`enabled`, `auto_install`, options such as
  `backend`, `compression_mode`, `default_fps`, `exe_path`, `replace_physx_for_gameplay`). Unknown ids are ignored.
* Skills are stored **once per machine** in `%LOCALAPPDATA%\gamedev-studio\skills\<name>-<hash>\<name>\` and
  given to Codex per project (`skills/extraRoots/set` + explicit `skill` turn inputs); enabling a capability in
  another project reuses them. `.agents/skills/<name>/` in a project is only for your own skills or an edited
  copy that overrides the shared one; the studio never touches folders without its `.studio-managed.json`
  marker, and removes its own unmodified per-project copies made by older versions.
* `GLOBAL_RULES.md` — the block between `<!-- studio:capabilities:start … -->` and `<!-- studio:capabilities:end -->`
  is regenerated from `project.toml`; agents always get the live block (even in worktrees on an older commit).
* `[models]` (optional, same file) — per-project model + reasoning effort per agent route, committed with the project
  and winning over this machine's Settings → Models: `default = { model = "…", effort = "…" }`, then route keys
  `orchestrator`, `ideation-generalist`, `unity-systems`, `3d-modeling`, `animation-rigging`, `2d-ui-design`,
  `audio-sound`, `qa-telemetry`, `quick-edit` (falls back to `unity-systems`) and `ideation-chat` (falls back to
  `ideation-generalist`); a value is a model name or `{ model, effort }`. Other tables in the file are preserved.
* `_Staging/<idea>/vfx/` — Effekseer work (2D/UI/VFX role); kind `vfx` assets import to `Assets/_Project/Art/VFX/`.

## Agent run timeline (`.gamedev-studio/studio.db`)

* `thread_events` — append-only rows per Codex thread: prompts, agent messages, reasoning summaries, commands
  (with output), file changes (with patches), MCP tool calls (arguments + result), approval requests, errors, and
  turn start/finish markers carrying the turn's token usage and aggregated diff. Bodies over 12 KiB keep their head
  and tail; after 4 MiB per thread only titles are stored, after 5,000 rows only turn markers and errors.
* `turn_commits` + `refs/studio-turns/<turn-id>` — a snapshot commit of the agent's worktree after every turn
  (tracked + untracked, HEAD and index untouched) for "Open turn diff" and "Fork from here".
* "Fork from here" creates a Quick-Edit-style idea whose integration branch starts at that snapshot, and forks the
  Codex conversation through that turn (`thread/fork`, falling back to a fresh thread seeded with a transcript
  summary). Forks and A/B runs are never auto-merged.

## Living design doc & knowledge base

* **Design doc tab** — `Docs/GDD.md` sections get stable ids (`## Combat {#combat}` or `<!-- id: combat -->`;
  without one the id is the heading's slug — "Pin section ids" writes them). Blueprints list the sections they
  implement in `gddSections` (the orchestrator sees the section catalogue in its instructions); backlog items can
  be linked by hand. Merging a feature marks its sections *possibly stale*. "Check consistency" runs one read-only
  Ideation turn that compares each section with the code, tunables (`Design/balance/*.toml`, `Docs/Balance/*.csv`)
  and merged features; each mismatch is a finding: **Update doc** (applies its find/replace patch inside that
  section), **Create backlog task** (queues the code fix, linked to the section) or **Dismiss**. Tables `gdd_links`,
  `gdd_stale`, `gdd_findings` in `studio.db`.
* **Decision log** — `Docs/decisions/NNNN-<slug>.md` (context, decision, alternatives, consequences, links,
  `Source:` key). Written on blueprint approval (chosen approach + the orchestrator's rejected `alternatives`),
  Tier-1 rejection (the feedback), merge into your branch (status → *Implemented (merged <sha>)*) and
  "Remember this" (Knowledge tab, or type `remember: …` in the prompt box). Quick edits are not recorded.
* **Conventions** — every N merges (`[knowledge] distill_every_merges`, default 5) or on demand, the Unity Systems
  agent proposes a new `Docs/CONVENTIONS.md`; you accept or reject it as a line diff.
* **Search** — local BM25 (no external service) over decisions, conventions, GDD sections, agent memories, the last
  300 commits, Tier-2 feedback and C# comments, kept in `.gamedev-studio/knowledge.db` and refreshed per changed
  source. Every agent session gets the top `inject_k` (4) relevant decisions/conventions appended to its
  instructions (≤ `inject_max_chars`, 2400) with ids to cite; `knowledge_search {query, k, kinds, full}` searches
  more. "Ask" answers a "why is X like this?" question in a read-only turn, citing the retrieved ids.
* Studio-written docs are committed on their own right away (`commit_docs = true`, only those paths), so
  "Merge into my project" never sees a dirty tree.

## Tweak presets (`Design/tweaks/`)

The Tweak tab saves named snapshots of `[Tweakable]` values as
`Design/tweaks/<name>.json` (`{version, name, savedMs, values:[{target, field,
label, value}]}`) — committed with the project so the team can share and A/B
them. Applying a preset re-clamps every value against today's ranges and
reports values whose object/field no longer exists.

## Enemy AI & feel profiles (bridge 0.8.0)

| path / tool | what |
|---|---|
| `Design/ai/<enemy>.toml` (or `.json`) | behaviour-tree source (Enemy AI tab, `ai_tree_check`) — docs/enemy-ai.md |
| `Assets/_Project/AI/<Name>.asset` | `BehaviourTreeAsset` written by `ai_tree_build` (assign to an EnemyBrain) |
| `Design/feel/<name>.toml` | Feel tuner designs (`feel_profile save`) — docs/feel-tuner.md |
| `Assets/_Project/Settings/Feel/CharacterFeel_<name>.asset` | `CharacterFeel` written by `feel_profile apply` / the Feel tuner's "Apply to Unity" |
| `ai_debug` | live debugger: running enemies and snapshots (running path, node results, blackboard) |

## Studio actions & jobs (agent parity)

| tool | roles | what it does |
|---|---|---|
| `studio_status` | orchestrator, ideation, unity-systems, qa | features in flight, backlog, pending reviews, token use + rate limits, perf alerts, scene merges, jam |
| `usage_report` | orchestrator, qa | token usage per feature / role / top tasks (24 h, 7 d, all) |
| `perf_history` | orchestrator, unity-systems, 3d-modeling, qa | profiler runs per scene, builds per target, regression alerts |
| `backlog` | orchestrator, ideation, unity-systems, qa | list / add feature, quick or bug items (max 15 queued per role; normal gates apply) |
| `studio_job` | per job (see `crates/studio-core/src/agent_jobs.rs`) | queue replays, AI playtests, golden runs, soak (≤ 60 min), translations, builds, devlog drafts, GDD checks, conventions |
| `knowledge_remember` | orchestrator, ideation | queue a decision record (Docs/decisions) |
| `playtest_list` | orchestrator, ideation, unity-systems, qa | recorded playtests under Tests/Replays |
| `gdd_sections` | orchestrator, ideation, unity-systems, 2d-ui, qa | GDD section ids, links, stale marks; one section's text |
| `scene_merge_status` | orchestrator, unity-systems | scene/prefab merges waiting for the user |
| `jam_status` | orchestrator, ideation | active jam, time left, milestones |
| `doctor_quick` | orchestrator, unity-systems, qa | project / bridge / git / disk checks with fixes |
| `publish_plan` | orchestrator, qa | dry run of a release (nothing uploaded) + draft notes |
| `game_ci_preview` | orchestrator, unity-systems, qa | the GameCI workflows the Game CI tab would write (nothing written) |

The full action ↔ tool inventory, including what stays human-only, is
[agent-tool-parity.md](agent-tool-parity.md). The orchestrator and ideation
agents get a generated *Studio capabilities* catalog (`capability_catalog.rs`)
appended to their instructions.

## Localization visual QA & multi-project workspace (bridge 0.10.0)

| path / tool | what |
|---|---|
| `[l10n_qa]` in `.gamedev-agent/project.toml` | screens (`Assets/….uxml` / `.unity`), `uxml_dirs`, `include_flow`, `resolutions`, `locales`, `tolerance_px`, `fonts` (offline glyph check) |
| `.gamedev-studio/l10n-qa/<run>/run.json` (+ `shots/`) | one localization QA run: screens × locales × resolutions, captures, issues |
| `Docs/QA/l10n-visual-qa.md` / `.json` | latest run report (grid + issues) |
| `l10n_visual_qa` | QA & Telemetry, 2D/UI: `run` (Unity Play Mode capture; offline estimate when the Editor is closed), `offline`, `report` |
| `<data dir>/shared-library/<kind>/<id>/` | shared asset library: the files, `asset.json` (provenance, SHA-256 per file), `LICENSE.txt` |
| `<data dir>/shared-kits/<id>/` | shared kits: `kit.json` + `files/` (scripts, asmdefs, UXML/USS — no `.meta`) |
| `Assets/_Project/Scripts/Shared/<kit>/` | where a shared kit is installed |
| `workspace_projects` | orchestrator: the developer's other projects (read-only status) |
| `shared_library_search` / `shared_library_import` | asset roles (+ orchestrator / Unity Systems search): reuse an asset from another project → staging → Tier-2 review |
| `shared_kits_list` / `shared_kit_install` | Unity Systems (orchestrator: list): reuse a code kit from another project |
| `[workspace]` in the machine config | `background` (keep-running / pause / close), `max_background`, `daily_cap` (all open projects together), `shared_library` folder |

Human-only, because they write outside the project and affect every project on this machine:
promoting an asset to the shared library, exporting a kit, moving a plugin to the machine store,
and switching / closing / removing projects. See [l10n-qa-and-workspace.md](l10n-qa-and-workspace.md).

## Environment & vehicles (bridge 0.10.0)

| path / tool | roles | what |
|---|---|---|
| `Design/environment/<name>.toml` | unity-systems, 3d-modeling | day/night keys (or Lighting presets as keys), phases, weather states, transitions, schedule / random weather, water, music links, deterministic freeze |
| `Assets/_Project/Settings/Environment/Environment_<name>.asset` | (tool-written) | `EnvironmentProfile` (environment kit) written by `environment_build`; rain/snow particle prefabs come from `vfx_build` (`Weather_Rain`, `Weather_Snow`), the water shader is `Assets/_Project/Shaders/Environment/EnvironmentWater.shader` + `EnvironmentWater.mat` |
| `environment_spec` | unity-systems, 3d-modeling (read-write); audio-sound (read); ideation (read/validate) | presets / list / get / validate / save / preview (sun angle + colours per hour) / timeline (weather changes over N game hours) / events (the hour, phase and weather events the kit raises, with music mappings) |
| `environment_build` | unity-systems, 3d-modeling | writes the water shader (paths recorded for the merge gate), builds the rain/snow VFX, then bridge `environment_build`: profile asset, `Environment` object with TimeOfDay + WeatherSystem (+ sun/moon, water plane, UnderwaterEffect, music link) |
| `environment_live` | unity-systems, 3d-modeling | bridge `environment_live`: status, set_time, set_weather (Play Mode), freeze / unfreeze (golden images) |
| `Design/vehicles/<name>.toml` | unity-systems | vehicle profiles (car / boat / hover) |
| `Assets/_Project/Settings/Vehicles/Vehicle_<name>.asset` | (tool-written) | `VehicleProfile` (vehicles kit) written by `vehicle_apply` / the Vehicles tab's "Apply to Unity" (bridge `vehicle_profile_apply`) |
| `vehicle_profile` | unity-systems (read-write); ideation (read/estimate) | presets / fields / get / estimate (top speed and what limits it, 0–100 km/h, peak power, per-gear speeds, weight split, review warnings) / save; `overrides` to try values |
| `vehicle_apply` | unity-systems | bridge `vehicle_profile_apply` (Edit Mode), optional `assignTo` scene object |
| `vehicle_test_track` | unity-systems | oval / figure-8 / hill-climb sketch (ASCII preview); `build=true` → `level_build` blockout |

The same actions are the Environment and Vehicles tabs in the studio (docs/environment-and-vehicles.md).
