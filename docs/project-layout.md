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
├── .gamedev-studio/               # studio.db (SQLite WAL), logs, previews  (ignored)
├── Docs/GDD.md                    # game design document (starter if missing)
├── Docs/Pitches/                  # ideation pitches (markdown)
├── Docs/QA/                       # QA verification reports
├── Tests/Replays/                 # deterministic input replay .json files
├── Tests/Saves/                   # shipped save formats: schema_v<N>.json + sample save_v<N>.json (migration fixtures)
├── Design/balance/                # balance models (<name>.toml) + tables/<Type>.csv ScriptableObject sheets
├── Packages/com.studio.agentbridge/   # Unity Editor bridge package (embedded package)
├── Assets/_Project/
│   ├── Scripts/<Module>/          # C# runtime code, one .asmdef per module
│   ├── Scripts/Audio/             # SoundBank ScriptableObject types
│   ├── Tests/PlayMode/            # UTF Play Mode tests (.asmdef)
│   ├── Tests/EditMode/
│   ├── Art/Models/  Art/Animations/  Art/Sprites/  Audio/  UI/  Data/  Localization/ (extracted string tables, CSV)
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
`.gamedev-agent/GLOBAL_RULES.md`, `.gamedev-agent/*/AGENT.md`.

| role dir | writes | primary MCP tools |
|---|---|---|
| `orchestrator` | `Docs/**` | game_context_snapshot, gdd_and_symbol_indexer, asset_library_search |
| `ideation-generalist` | `Docs/GDD.md`, `Docs/Pitches/**`, `Design/balance/**` | game_context_snapshot, gdd_and_symbol_indexer, asset_library_search, balance_simulate, data_table (types/export) |
| `unity-systems` | `Assets/_Project/Scripts/**`, `Assets/_Project/Tests/**`, `Assets/_Project/Localization/**`, `Packages/manifest.json`, `Design/balance/**`, `Tests/Saves/**` | unity_scene_graph, unity_prefab_wire, unity_live_eval, unity_run_tests, gdd_and_symbol_indexer, localization_string_extractor, asset_library_search, balance_simulate, data_table, save_schema_snapshot, save_migration_scaffold |
| `3d-modeling` | `_Staging/*/models/**` | asset_library_search/fetch, blender_batch, mesh_budget_and_rig_auditor, style_bible_checker, blender_queue_lock, submit_for_review |
| `animation-rigging` | `_Staging/*/animations/**` | asset_library_search/fetch, blender_batch, mesh_budget_and_rig_auditor, animation_contact_sheet_renderer, blender_queue_lock, submit_for_review |
| `2d-ui-design` | `_Staging/*/sprites/**`, `_Staging/*/ui/**`, `Assets/_Project/Localization/**` | sprite_tool, asset_library_search/fetch, ui_resolution_matrix_renderer, style_bible_checker, localization_string_extractor, submit_for_review |
| `audio-sound` | `_Staging/*/audio/**`, `Assets/_Project/Scripts/Audio/**` | sfx_generate, asset_library_search/fetch, audio_batch_master, submit_for_review |
| `qa-telemetry` | `Assets/_Project/Tests/**`, `Assets/_Project/Localization/**`, `Tests/Replays/**`, `Tests/Saves/**`, `Docs/QA/**` | unity_input_replay, unity_profiler_gate, unity_run_tests, unity_scene_graph, unity_live_eval, ui_resolution_matrix_renderer, localization_string_extractor, save_schema_snapshot, save_migration_scaffold |

Tools available to every role: `memory_append`, `report_progress`,
`gdd_and_symbol_indexer`, `game_context_snapshot`.

Scene/prefab/ScriptableObject-asset mutations happen **only** through
`unity_prefab_wire` / `unity_live_eval` (which run inside the Editor).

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

Network policy for the library: HTTPS client only (no listener), host allowlist
(`polyhaven.com/.org`, `ambientcg.com`, `struffelproductions.com` CDN) re-checked
on every redirect, `asset_library.max_download_mb` cap (default 512), file names
sanitised, zip entries flattened (zip-slip safe), downloads never executed.
Textures and HDRIs staged under `models/` are submitted with `kind:"model"`; the
gate checks file headers and resolution instead of running a mesh audit.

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
* `_Staging/<idea>/vfx/` — Effekseer work (2D/UI/VFX role); kind `vfx` assets import to `Assets/_Project/Art/VFX/`.
