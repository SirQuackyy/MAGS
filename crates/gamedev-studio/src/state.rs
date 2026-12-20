//! UI-side model fed by `StudioEvent`s. Ring buffers keep memory bounded
//! (the virtualized lists render only visible rows).

use std::collections::{BTreeMap, VecDeque};
use studio_core::blueprint::{FeatureBlueprint, GateState};
use studio_core::dag::{TaskNode, TaskStatus};
use studio_core::events::{LaneState, Level, StudioEvent};
use studio_core::autopilot::BacklogProposal;
use studio_core::gitops::DiffSummary;
use studio_core::health::HealthSnapshot;
use studio_core::Role;

pub const MAX_ROWS: usize = 50_000;

#[derive(Clone)]
pub struct StreamRow {
    pub ts: i64,
    pub kind: RowKind,
    pub source: String,
    pub text: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum RowKind {
    Rpc,
    Log(Level),
}

#[derive(Clone)]
pub struct Lane {
    pub role: Role,
    pub idea: Option<String>,
    pub task: Option<String>,
    pub state: LaneState,
    pub detail: String,
    pub tokens: Option<i64>,
    pub context_pct: Option<f32>,
    pub transcript: String,
}

#[derive(Default)]
pub struct IdeaView {
    pub cancelled: bool,
    pub planning_failed: bool,
    pub title: String,
    pub gate: Option<GateState>,
    pub blueprint: Option<FeatureBlueprint>,
    pub nodes: Vec<TaskNode>,
    pub merge: Option<(String, bool)>,
    pub pr: Option<String>,
    /// Quick Edit (no Tier-1 gate; Apply / Discard).
    pub quick: bool,
    /// Integration branch vs. your HEAD, once the merge queue passed.
    pub diff: Option<DiffSummary>,
    /// Last merge-into-my-project result: (ok, message).
    pub main_merge: Option<(bool, String)>,
    /// Merge commit in your branch (Undo merge reverts it).
    pub merged_commit: Option<String>,
    pub merge_revert: Option<String>,
    pub discarded: bool,
}

impl IdeaView {
    pub fn record_merge_revert(&mut self, commit: Option<String>) {
        self.merged_commit = None;
        self.merge_revert = commit;
        self.merge = None;
        self.diff = None;
    }
}

#[derive(Default)]
pub struct Model {
    pub rows: VecDeque<StreamRow>,
    pub lanes: BTreeMap<Role, Lane>,
    pub ideas: BTreeMap<String, IdeaView>,
    pub selected_idea: Option<String>,
    pub health: HealthSnapshot,
    pub paused_until_ms: Option<i64>,
    pub pause_reason: String,
    pub ideation: Vec<(String, Vec<i64>)>,
    pub review_dirty: bool,
    pub toasts: VecDeque<(String, String)>,
    pub build: Option<(bool, String)>,
    pub build_output: Option<String>,
    pub open_urls: Vec<String>,
    pub setup_dirty: bool,
    pub backlog_dirty: bool,
    pub proposals: Vec<(BacklogProposal, bool)>,
    /// (running, detail) from the autopilot runner.
    pub autopilot: (bool, String),
    /// Latest session report: (path, markdown).
    pub report: Option<(String, String)>,
}

fn short(s: &str, n: usize) -> String {
    if s.chars().count() <= n {
        s.to_owned()
    } else {
        format!("{}…", s.chars().take(n).collect::<String>())
    }
}

impl Model {
    fn push(&mut self, row: StreamRow) {
        if self.rows.len() >= MAX_ROWS {
            self.rows.pop_front();
        }
        self.rows.push_back(row);
    }

    fn lane(&mut self, role: Role) -> &mut Lane {
        self.lanes.entry(role).or_insert_with(|| Lane {
            role,
            idea: None,
            task: None,
            state: LaneState::Idle,
            detail: String::new(),
            tokens: None,
            context_pct: None,
            transcript: String::new(),
        })
    }

    pub fn apply(&mut self, ev: StudioEvent) {
        match ev {
            StudioEvent::Log { ts, level, source, message } => {
                if level == Level::Debug && source == "codex" {
                    return; // app-server stderr noise stays out of the main stream
                }
                if level == Level::Error && matches!(source.as_str(), "submit" | "quick-edit" | "gate" | "retry" | "backlog" | "issues" | "unity" | "git" | "project" | "new-project" | "init") {
                    self.apply(StudioEvent::Toast { title: format!("{source} failed · See Activity"), body: short(&message, 220) });
                }
                self.push(StreamRow { ts, kind: RowKind::Log(level), source, text: message })
            }
            StudioEvent::Rpc { ts, thread_id, method, raw } => {
                if method == "item/agentMessage/delta" || method.ends_with("outputDelta") || method.ends_with("textDelta") {
                    return; // deltas are shown in agent lanes, not as rows
                }
                self.push(StreamRow {
                    ts,
                    kind: RowKind::Rpc,
                    source: thread_id.map(|t| short(&t, 8)).unwrap_or_else(|| "—".into()),
                    text: format!("{method}  {}", short(&raw, 400)),
                })
            }
            StudioEvent::Classified { prompt, classification, .. } => self.push(StreamRow {
                ts: studio_core::db::now_ms(),
                kind: RowKind::Log(Level::Info),
                source: "router".into(),
                text: format!(
                    "{} → {} · “{}”",
                    classification.kind.label(),
                    classification.roles.iter().map(|r| r.badge()).collect::<Vec<_>>().join(" "),
                    short(&prompt, 80)
                ),
            }),
            StudioEvent::IdeaCreated { idea, title } => {
                self.ideas.entry(idea.clone()).or_default().title = title;
                self.selected_idea.get_or_insert(idea);
            }
            StudioEvent::Gate { idea, state } => self.ideas.entry(idea).or_default().gate = Some(state),
            StudioEvent::BlueprintReady { idea, blueprint } => {
                let v = self.ideas.entry(idea.clone()).or_default();
                v.title = blueprint.title.clone();
                v.blueprint = Some(*blueprint);
                self.selected_idea.get_or_insert(idea);
            }
            StudioEvent::Dag { idea, nodes } => self.ideas.entry(idea).or_default().nodes = nodes,
            StudioEvent::Task { idea, task, status } => {
                if let Some(n) = self.ideas.entry(idea).or_default().nodes.iter_mut().find(|n| n.id == task) {
                    n.status = status;
                }
            }
            StudioEvent::Lane { role, idea, task, state, detail, tokens, context_pct } => {
                let l = self.lane(role);
                if idea.is_some() {
                    l.idea = idea;
                }
                if task.is_some() {
                    l.task = task;
                }
                l.state = state;
                if !detail.is_empty() {
                    l.detail = detail;
                }
                if tokens.is_some() {
                    l.tokens = tokens;
                }
                if context_pct.is_some() {
                    l.context_pct = context_pct;
                }
            }
            StudioEvent::AgentText { role, delta, .. } => {
                let l = self.lane(role);
                l.transcript.push_str(&delta);
                if l.transcript.len() > 64_000 {
                    let cut = l.transcript.len() - 48_000;
                    let cut = (cut..l.transcript.len()).find(|i| l.transcript.is_char_boundary(*i)).unwrap_or(cut);
                    l.transcript.drain(..cut);
                }
                if l.state == LaneState::Idle || l.state == LaneState::Starting {
                    l.state = LaneState::Thinking;
                }
            }
            StudioEvent::IdeationReply { text, pitch_ids, .. } => {
                self.ideation.push((text, pitch_ids));
            }
            StudioEvent::ReviewQueueChanged => self.review_dirty = true,
            StudioEvent::RateLimit { paused_until_ms, reason } => {
                self.paused_until_ms = paused_until_ms.filter(|t| *t > 0);
                self.pause_reason = reason;
                if paused_until_ms.is_none() {
                    self.paused_until_ms = Some(i64::MAX);
                }
            }
            StudioEvent::Stall { role, reason, .. } => self.push(StreamRow {
                ts: studio_core::db::now_ms(),
                kind: RowKind::Log(Level::Warn),
                source: role.badge().into(),
                text: format!("⚠ stall: {}", reason.summary()),
            }),
            StudioEvent::Violation { role, path, reason, .. } => self.push(StreamRow {
                ts: studio_core::db::now_ms(),
                kind: RowKind::Log(Level::Warn),
                source: role.badge().into(),
                text: format!("⛔ guard reverted {path}: {reason}"),
            }),
            StudioEvent::Checkpoint { idea, task, step, label, .. } => self.push(StreamRow {
                ts: studio_core::db::now_ms(),
                kind: RowKind::Log(Level::Info),
                source: "ckpt".into(),
                text: format!("{idea}/{task} #{step} — {label}"),
            }),
            StudioEvent::MergeQueue { idea, message, ok } => {
                let v = self.ideas.entry(idea).or_default();
                if v.merge_revert.is_none() {
                    v.merge = Some((message, ok));
                }
            }
            StudioEvent::PullRequest { idea, url } => self.ideas.entry(idea).or_default().pr = Some(url),
            StudioEvent::Build { ok, message, output } => {
                // A build can overwrite the same folder in place. Do not run
                // a previous result while building or after an interrupted build.
                self.build_output = if ok { output } else { None };
                self.build = Some((ok, message.clone()));
                self.push(StreamRow { ts: studio_core::db::now_ms(), kind: RowKind::Log(if ok { Level::Info } else { Level::Error }), source: "build".into(), text: message });
            }
            StudioEvent::Health(h) => self.health = h,
            StudioEvent::OpenUrl { url } => self.open_urls.push(url),
            StudioEvent::SetupChanged => self.setup_dirty = true,
            StudioEvent::DiffReady { idea, quick, diff } => {
                let v = self.ideas.entry(idea).or_default();
                v.quick |= quick;
                if v.merge_revert.is_none() {
                    v.diff = Some(diff);
                }
            }
            StudioEvent::MainMerge { idea, ok, message, commit, undone } => {
                let v = self.ideas.entry(idea).or_default();
                if ok && undone {
                    v.record_merge_revert(commit);
                } else if ok {
                    v.merged_commit = commit.or(v.merged_commit.take());
                }
                v.main_merge = Some((ok, message.clone()));
                self.push(StreamRow { ts: studio_core::db::now_ms(), kind: RowKind::Log(if ok { Level::Info } else { Level::Warn }), source: "merge".into(), text: message });
            }
            StudioEvent::BacklogChanged => self.backlog_dirty = true,
            StudioEvent::BacklogProposals { items } => self.proposals = items.into_iter().map(|p| (p, true)).collect(),
            StudioEvent::Autopilot { running, detail } => self.autopilot = (running, detail),
            StudioEvent::Report { path, markdown } => self.report = Some((path, markdown)),
            StudioEvent::Discarded { idea } => {
                let v = self.ideas.entry(idea).or_default();
                v.discarded = true;
                v.gate = Some(GateState::Rejected);
            }
            StudioEvent::Toast { title, body } => {
                self.toasts.push_back((title, body));
                while self.toasts.len() > 5 {
                    self.toasts.pop_front();
                }
            }
        }
    }

    pub fn status_counts(&self, idea: &str) -> (usize, usize, usize) {
        let Some(v) = self.ideas.get(idea) else { return (0, 0, 0) };
        let done = v.nodes.iter().filter(|n| n.status == TaskStatus::Done).count();
        let running = v.nodes.iter().filter(|n| n.status == TaskStatus::Running).count();
        (done, running, v.nodes.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn run_last_build_invalidates_on_start_and_failure() {
        let mut model = Model::default();
        let event = |ok, out: Option<&str>| StudioEvent::Build {
            ok, message: String::new(), output: out.map(str::to_owned),
        };
        model.apply(event(true, Some("Builds/WebGL")));
        assert_eq!(model.build_output.as_deref(), Some("Builds/WebGL"));
        model.apply(event(true, None));
        assert!(model.build_output.is_none());
        model.apply(event(true, Some("Builds/WebGL")));
        model.apply(event(false, Some("Builds/WebGL")));
        assert!(model.build_output.is_none());
    }

    #[test]
    fn background_plans_keep_the_open_workflow_selected() {
        let mut m = Model { selected_idea: Some("mine".into()), ..Default::default() };
        m.apply(StudioEvent::IdeaCreated { idea: "other".into(), title: "Background plan".into() });
        m.apply(StudioEvent::BlueprintReady { idea: "other".into(), blueprint: Box::new(studio_core::blueprint::quick_edit_blueprint("test")) });
        assert_eq!(m.selected_idea.as_deref(), Some("mine"));
        assert!(m.ideas["other"].blueprint.is_some());
    }

    #[test]
    fn ring_buffer_and_lanes() {
        let mut m = Model::default();
        for i in 0..(MAX_ROWS + 10) {
            m.apply(StudioEvent::log(Level::Info, "t", format!("{i}")));
        }
        assert_eq!(m.rows.len(), MAX_ROWS);
        assert_eq!(m.rows.front().unwrap().text, "10");
        m.apply(StudioEvent::AgentText { role: Role::UnitySystems, idea: None, thread_id: String::new(), delta: "hi".into() });
        assert_eq!(m.lanes[&Role::UnitySystems].state, LaneState::Thinking);
    }
}
