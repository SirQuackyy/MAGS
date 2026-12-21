//! MAGS harness core.
//!
//! * [`codex`] — Codex app-server bridge (subscription auth via `codex login`).
//! * [`router`] — dynamic task classification and minimal agent activation.
//! * [`blueprint`] / [`dag`] — Tier-1 gate and the dependency DAG.
//! * [`review`] — Tier-2 per-asset review queue.
//! * [`worktree`] / [`checkpoint`] — lazy git worktrees, NTFS junctions, time-travel.
//! * [`guard`] / [`watchdog`] / [`resilience`] — harness guardrails.
//! * [`unity`] — `com.studio.agentbridge` mailbox client.
//! * [`engine`] — the orchestration runtime the UI drives.
//! * [`autopilot`] / [`gitops`] — backlog policies, session reports, save points and local merges.
//! * [`review_diff`] — visual diff review: hunks, word diffs, Unity YAML summaries, file revert.
//! * [`build_targets`] / [`webgl_preview`] / [`publish`] / [`github_sync`] — multi-target builds, the loopback WebGL preview, itch.io/Steam publishing and GitHub issue sync (settings in [`project_settings`]).
//! * [`models`] — model + reasoning effort per role, project overrides, A/B runs.
//! * [`timeline`] — per-thread agent run timeline, per-turn snapshots, "fork from here".
//! * [`plugins`] — plugin SDK: custom roles, command-backed MCP tools, merge gates, skills.
//! * [`voice`] — Voice Quick Edit settings and the pinned speech-to-text downloads.
//! * [`netcode`] / [`netcode_check`] — multiplayer packages per Editor, local multi-instance
//!   launch plan, static Netcode for GameObjects checks.
//! * [`crashes`] — player log / crash report ingestion, dedupe, build linking, backlog bugs.
//! * [`levelgen`] / [`shader`] — deterministic level layouts; shader templates, lint and budgets.
//! * [`environment`] / [`vehicles`] — weather, day/night & water kit; vehicle profiles, estimates and test tracks.
//! * [`lighting`] / [`terrain`] — lighting & post-processing mood presets, probe/bake plans, light audits; terrain heightmaps, erosion, biome painting and scatter.
//! * [`golden`] / [`soak`] — golden-image screenshot regression (merge gate) and hours-long soak tests.
//! * [`music`] — adaptive music: cues/stem layers/states/transitions/stingers (`Design/music/*.toml`), beat timing, intensity mixing, Unity build + live control.
//! * [`ui_flow`] / [`level_sketch`] — UI screen-flow designer (wireframe → UI Toolkit screens) and sketch-to-level.
//! * [`upgrade`] / [`deps_update`] — Unity upgrade assistant and the dependency update bot.
//! * [`tweak`] — live tweak panel (`[Tweakable]` fields, keep/discard after Play Mode, presets) and game feel (feel_apply, polish pass).
//! * [`narrative`] / [`progression`] — ink dialogue lints, line ids, voice/subtitle planning; the quest & progression graph analyzer.
//! * [`devices`] / [`steam`] — Android/iOS device testing (adb over USB, devicectl) and Steamworks achievements/cloud/workshop.
//! * [`animator`] / [`vfx`] — Animator Controller specs (layers, blend trees, sub-machines, rigging) and Shuriken VFX presets/specs with budgets.
//! * [`code_health`] / [`size_audit`] — Unity C# lints, architecture map, unused assets; import-settings audit, build size reports, auto-LOD.
//! * [`items`] / [`system_kits`] — inventory, crafting & loot designer (validation, loot simulation, build plan); the common systems kits catalog (settings, photo mode, save slots, pause, main menu).
//! * [`camera_rig`] / [`abilities`] — gameplay camera rigs (Cinemachine 3/2 or the cameras kit) and the ability & weapon designer (DPS/TTK, ScriptableObjects).

pub mod abilities;
pub mod agent_review;
pub mod ai_playtest;
pub mod animator;
mod agent_capacity;
pub mod ai_tree;
pub mod autopilot;
pub mod balance;
pub mod data_table;
pub mod save_schema;
pub mod soak;
/// Studio jobs agents queue through the backlog (`studio_job` MCP tool).
pub mod agent_jobs;
/// Generated "Studio capabilities" catalog for planner agents.
pub mod capability_catalog;
pub mod module_path;
pub mod blueprint;
pub mod build_targets;
pub mod budget;
pub mod camera_rig;
pub mod capabilities;
pub mod bootstrap;
pub mod checkpoint;
pub mod code_health;
pub mod codex;
pub mod config;
pub mod crashes;
pub mod context;
pub mod coverage;
pub mod cutscene;
pub mod dag;
pub mod db;
pub mod deps_update;
pub mod devices;
pub mod difficulty;
pub mod doctor;
pub mod effects;
pub mod engine;
pub mod environment;
pub mod events;
pub mod extimport;
pub mod feel_tuner;
pub mod forge;
pub mod game_ci;
pub mod gdd;
pub mod gitops;
pub mod licenses;
pub mod github_sync;
pub mod golden;
pub mod guard;
pub mod health;
pub mod heatmap;
pub mod img3d;
pub mod index;
pub mod items;
pub mod instructions;
pub mod knowledge;
pub mod jam;
pub mod l10n;
pub mod l10n_qa;
pub mod local_models;
pub mod editor_chat;
pub mod dubbing;
pub mod lipsync;
pub mod materials;
pub mod models;
pub mod netcode;
pub mod netcode_check;
pub mod levelgen;
pub mod level_sketch;
pub mod narrative;
pub mod music;
pub mod notify;
pub mod perf;
pub mod perf_fix;
pub mod project_settings;
pub mod publish;
pub mod release;
pub mod remote;
pub mod playtest;
pub mod plugins;
pub mod progression;
pub mod resilience;
pub mod phone_assets;
pub mod project_library;
pub mod review;
pub mod review_diff;
pub mod roles;
pub mod scene_dressing;
pub mod physics_fx;
pub mod steam;
pub mod surface_audio;
pub mod anim2d;
pub mod system_kits;
pub mod size_audit;
pub mod team_review;
pub mod terrain;
pub mod lighting;
pub mod shader;
pub mod router;
pub mod timeline;
pub mod tool_preview;
pub mod tweak;
pub mod tutorial;
pub mod ui_flow;
pub mod unity;
pub mod editor_session;
pub mod unity_meta;
pub mod unity_requests;
pub mod upgrade;
pub mod usage;
pub mod workspace;
pub mod vehicles;
pub mod vfx;
pub mod voice;
pub mod watchdog;
pub mod webgl_preview;
pub mod worktree;
pub mod workflow_registration;
pub mod yaml_merge;
pub mod devlog;

pub use roles::Role;

pub mod coordination;

mod journal_merge;
