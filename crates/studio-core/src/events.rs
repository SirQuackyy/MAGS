//! Events streamed from the engine to the UI.

use crate::autopilot::BacklogProposal;
use crate::blueprint::{FeatureBlueprint, GateState};
use crate::gitops::DiffSummary;
use crate::dag::{TaskNode, TaskStatus};
use crate::health::HealthSnapshot;
use crate::roles::Role;
use crate::router::Classification;
use crate::watchdog::StallReason;
use serde::Serialize;
use std::sync::Arc;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum LaneState {
    Idle,
    Starting,
    Thinking,
    RunningCommand,
    CallingTool,
    AwaitingReview,
    Paused,
    Stalled,
    Done,
    Failed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Level {
    Debug,
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum StudioEvent {
    Log { ts: i64, level: Level, source: String, message: String },
    /// Raw JSON-RPC traffic for the virtualized event stream.
    Rpc { ts: i64, thread_id: Option<String>, method: String, raw: Arc<str> },
    Classified { idea: Option<String>, prompt: String, classification: Classification },
    IdeaCreated { idea: String, title: String },
    Gate { idea: String, state: GateState },
    BlueprintReady { idea: String, blueprint: Box<FeatureBlueprint> },
    Dag { idea: String, nodes: Vec<TaskNode> },
    Task { idea: String, task: String, status: TaskStatus },
    Lane { role: Role, idea: Option<String>, task: Option<String>, state: LaneState, detail: String, tokens: Option<i64>, context_pct: Option<f32> },
    AgentText { role: Role, idea: Option<String>, thread_id: String, delta: String },
    IdeationReply { thread_id: String, text: String, pitch_ids: Vec<i64> },
    ReviewQueueChanged,
    RateLimit { paused_until_ms: Option<i64>, reason: String },
    Stall { role: Role, idea: Option<String>, task: Option<String>, reason: StallReason },
    Violation { role: Role, idea: Option<String>, path: String, reason: String },
    Checkpoint { idea: String, task: String, step: i64, id: i64, label: String },
    MergeQueue { idea: String, message: String, ok: bool },
    PullRequest { idea: String, url: String },
    Build { ok: bool, message: String, output: Option<String> },
    Health(HealthSnapshot),
    /// Ask the shell to raise a Windows toast (approvals / stalls only).
    Toast { title: String, body: String },
    /// Ask the shell to open a URL in the default browser (ChatGPT sign-in, docs).
    OpenUrl { url: String },
    /// Something setup-related changed (install finished, sign-in completed): rescan.
    SetupChanged,
    /// A feature (or Quick Edit) finished and its integration branch is ready to apply.
    DiffReady { idea: String, quick: bool, diff: DiffSummary },
    /// Merge into / undo-merge from the developer's own branch.
    MainMerge { idea: String, ok: bool, message: String, commit: Option<String>, undone: bool },
    /// Backlog rows changed (enqueue, reorder, status).
    BacklogChanged,
    /// "Plan backlog from GDD" results for the checklist.
    BacklogProposals { items: Vec<BacklogProposal> },
    /// Autopilot runner state for the top bar.
    Autopilot { running: bool, detail: String },
    /// A session report was written to `Docs/Reports/`.
    Report { path: String, markdown: String },
    /// A Quick Edit was discarded (worktrees and branches removed).
    Discarded { idea: String },
}

impl StudioEvent {
    pub fn log(level: Level, source: impl Into<String>, message: impl Into<String>) -> Self {
        StudioEvent::Log { ts: crate::db::now_ms(), level, source: source.into(), message: message.into() }
    }
}

pub type EventTx = async_channel::Sender<StudioEvent>;
pub type EventRx = async_channel::Receiver<StudioEvent>;

pub fn channel() -> (EventTx, EventRx) {
    async_channel::unbounded()
}
