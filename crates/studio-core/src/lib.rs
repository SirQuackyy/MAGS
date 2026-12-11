//! GameDev Agent Studio harness core.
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
//! * [`plugins`] — plugin SDK: custom roles, command-backed MCP tools, merge gates, skills.
//! * [`voice`] — Voice Quick Edit settings and the pinned speech-to-text downloads.

pub mod autopilot;
pub mod blueprint;
pub mod capabilities;
pub mod bootstrap;
pub mod checkpoint;
pub mod codex;
pub mod config;
pub mod context;
pub mod dag;
pub mod db;
pub mod engine;
pub mod events;
pub mod forge;
pub mod gitops;
pub mod guard;
pub mod health;
pub mod index;
pub mod instructions;
pub mod notify;
pub mod plugins;
pub mod resilience;
pub mod review;
pub mod review_diff;
pub mod roles;
pub mod router;
pub mod unity;
pub mod unity_meta;
pub mod unity_requests;
pub mod voice;
pub mod watchdog;
pub mod worktree;

pub use roles::Role;
