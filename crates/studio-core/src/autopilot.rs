//! Autopilot policies (pure, unit-tested) and the session report renderer.
//! The runner itself lives in [`crate::engine`]; every decision it takes goes
//! through one of these functions so the rules are easy to audit.

use crate::blueprint::{FeatureBlueprint, GateState};
use crate::config::AutopilotConfig;
use crate::dag::{TaskNode, TaskStatus};
use crate::db::{BacklogItem, BacklogStatus, ReviewItem, ReviewStatus};
use crate::roles::Role;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// Old reviews have no start classification and need a fresh assessment.
pub fn blocks_start(c:&crate::blueprint::CritiqueFinding)->bool {
    c.severity=="blocker" || match c.start_gate.as_str(){
        "advisory"=>false,
        ""=>c.severity!="minor",
        _=>true,
    }
}

/// Reasons a blueprint may NOT be auto-approved (empty = OK to approve).
pub fn auto_approve_blockers(bp: &FeatureBlueprint, p: &AutopilotConfig) -> Vec<String> {
    let mut why = vec![];
    if !p.enabled || !p.auto_approve_blueprints {
        why.push("auto-approve is off".to_owned());
    }
    for c in bp.critique.iter().filter(|c| blocks_start(c)) {
        why.push(format!("{} critique finding: {}", c.severity, c.title));
    }
    // Scope estimates inform planning. Approval depends on policy and review.
    why
}

pub fn should_auto_approve(bp: &FeatureBlueprint, p: &AutopilotConfig) -> bool {
    auto_approve_blockers(bp, p).is_empty()
}

/// Any warning-level finding anywhere in an automated gate report: `issues`
/// arrays with warning/error severity, a failed (advisory) style check,
/// hard-coded UI strings, audio problems.
pub fn report_has_warnings(v: &Value) -> bool {
    match v {
        Value::Object(m) => {
            if let Some(Value::Array(issues)) = m.get("issues") {
                if issues.iter().any(|i| matches!(i.get("severity").and_then(Value::as_str), Some("warning" | "error"))) {
                    return true;
                }
            }
            if m.get("style").and_then(|s| s.get("pass")).and_then(Value::as_bool) == Some(false) {
                return true;
            }
            if m.get("hardcodedStrings").and_then(Value::as_u64).unwrap_or(0) > 0 {
                return true;
            }
            if m.get("audioProblems").and_then(Value::as_array).is_some_and(|a| !a.is_empty()) {
                return true;
            }
            if m.get("pass").and_then(Value::as_bool) == Some(false) {
                return true;
            }
            m.values().any(report_has_warnings)
        }
        Value::Array(a) => a.iter().any(report_has_warnings),
        _ => false,
    }
}

/// Automatically import only a passing, warning-free submission awaiting its first decision.
pub fn should_auto_accept(item: &ReviewItem, p: &AutopilotConfig) -> bool {
    p.enabled
        && p.auto_accept_passing_assets
        && item.status == ReviewStatus::Pending
        && item.feedback.is_none()
        && item.auto_pass
        && !report_has_warnings(&item.auto_report)
}

/// Merge into the developer's branch only when every task is done, at least one
/// QA task verified it, and the working tree is clean.
pub fn should_auto_merge(tasks: &[TaskNode], p: &AutopilotConfig, tree_clean: bool) -> bool {
    p.enabled
        && p.auto_merge_to_main
        && tree_clean
        && !tasks.is_empty()
        && tasks.iter().all(|t| t.status == TaskStatus::Done)
        && tasks.iter().any(|t| t.role == Role::QaTelemetry)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    InProgress,
    /// Waiting on the human (Tier-1 approval, Tier-2 review, apply).
    NeedsHuman(String),
    Done(String),
    Failed(String),
}

/// Where a backlog item's idea stands.
pub fn idea_outcome(gate: GateState, tasks: &[TaskNode], merge_done: bool, executing: bool) -> Outcome {
    match gate {
        GateState::Rejected => Outcome::Failed("rejected at the Tier-1 gate".into()),
        GateState::AwaitingApproval => Outcome::NeedsHuman("blueprint awaiting approval".into()),
        GateState::Drafting | GateState::Critiquing | GateState::Revising => Outcome::InProgress,
        GateState::Approved => {
            if tasks.is_empty() {
                return Outcome::InProgress;
            }
            let failed: Vec<&str> = tasks.iter().filter(|t| t.status == TaskStatus::Failed)
                .map(|t| t.id.as_str()).collect();
            let cancelled = tasks.iter().filter(|t| t.status == TaskStatus::Cancelled).count();
            if !tasks.iter().any(|t| t.status == TaskStatus::Running) && !executing {
                // A selective retry can leave another failed root and its
                // cancelled descendants in place. Keep a runnable sibling
                // enrolled through the gap between commit and worker pickup.
                if (!failed.is_empty() || cancelled > 0) && tasks.iter().any(|n|
                    matches!(n.status, TaskStatus::Pending | TaskStatus::Ready)
                        && n.deps.iter().all(|dep| tasks.iter().any(|d| d.id == *dep && d.status == TaskStatus::Done))
                ) {
                    return Outcome::InProgress;
                }
                if !failed.is_empty() {
                    let suffix = if cancelled > 0 {
                        format!(" · cancelled: {cancelled}")
                    } else {
                        String::new()
                    };
                    return Outcome::Failed(format!("task(s) failed: {}{suffix}", failed.join(", ")));
                }
                if cancelled > 0 {
                    return Outcome::Failed(format!("Tasks cancelled: {cancelled}"));
                }
            }
            if tasks.iter().all(|t| t.status == TaskStatus::Done) {
                if merge_done {
                    return Outcome::Done("merged into the integration branch".into());
                }
                if !executing {
                    return Outcome::Failed("merge queue needs attention (conflict or gate violation)".into());
                }
                return Outcome::InProgress;
            }
            if tasks.iter().any(|t| t.status == TaskStatus::AwaitingReview) && !tasks.iter().any(|t| t.status == TaskStatus::Running) {
                return Outcome::NeedsHuman("assets awaiting Tier-2 review".into());
            }
            Outcome::InProgress
        }
    }
}

/// Structured output schema for "Plan backlog from GDD".
pub fn backlog_schema() -> Value {
    let scope = json!({"type":"object","additionalProperties":false,
        "properties":{"scripts":{"type":"integer"},"models":{"type":"integer"},"animations":{"type":"integer"},"uiScreens":{"type":"integer"},"sfx":{"type":"integer"}},
        "required":["scripts","models","animations","uiScreens","sfx"]});
    let item = json!({"type":"object","additionalProperties":false,
        "properties":{
            "key":{"type":"string"},"dependsOn":{"type":"array","items":{"type":"string"}},
            "title":{"type":"string"},
            "prompt":{"type":"string"},
            "priority":{"type":"integer","minimum":1,"maximum":5},
            "kind":{"type":"string","enum":["quick-edit","code-only","asset-only","full-feature"]},
            "scopeEstimate":scope},
        "required":["key","dependsOn","title","prompt","priority","kind","scopeEstimate"]});
    json!({"type":"object","additionalProperties":false,
        "properties":{"items":{"type":"array","items":item}},
        "required":["items"]})
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BacklogProposal {
    #[serde(default)]
    pub key: String,
    #[serde(default)]
    pub depends_on: Vec<String>,
    pub title: String,
    pub prompt: String,
    pub priority: i64,
    pub kind: String,
    #[serde(default)]
    pub scope_estimate: Value,
}

impl BacklogProposal {
    /// Prompt to enqueue (quick edits get the `quick:` prefix so they skip the blueprint).
    pub fn queued_prompt(&self) -> String {
        if self.kind == "quick-edit" && crate::router::strip_quick_prefix(&self.prompt).is_none() {
            format!("quick: {}", self.prompt)
        } else {
            format!("{}\n\n{}", self.title, self.prompt)
        }
    }
    pub fn labels(&self) -> Vec<String> {
        match self.kind.as_str() {
            "code-only" => vec!["code-only".into()],
            "asset-only" => vec!["asset".into()],
            "full-feature" => vec!["feature".into()],
            _ => vec![],
        }
    }
}

pub fn parse_proposals(v: &Value) -> Vec<BacklogProposal> {
    let mut out: Vec<BacklogProposal> = v["items"]
        .as_array()
        .map(|a| a.iter().filter_map(|i| serde_json::from_value(i.clone()).ok()).collect())
        .unwrap_or_default();
    out.retain(|p| !p.prompt.trim().is_empty());
    for p in &mut out {
        p.priority = p.priority.clamp(1, 5);
    }
    out.sort_by_key(|p| p.priority);
    out
}

pub fn gdd_prompt(gdd: &str) -> String {
    format!(
        "Plan a development BACKLOG from the Game Design Document below. Call game_context_snapshot and \
         gdd_and_symbol_indexer first and SKIP anything the project already has. Produce as many small, independently reviewable items as needed, each a \
         self-contained, implementable request a studio agent can execute (one feature, asset set or tweak each), \
         Give each item a unique short kebab-case key. dependsOn lists only direct prerequisite keys. \
         Plan specialist deliverables alongside engineering from the start. Identify 2D concept and UI design, 3D production, \
         animation and rigging, VFX, audio, systems wiring and QA where the design needs them. Name the owner in each prompt. \
         Separate concepts from icons and key art, rigs and clips per character, audio design and cue groups from runtime wiring. \
         Let specialist preproduction proceed before unrelated runtime, screens and bosses. Keep approved geometry, rig, timing, license, \
         budget, provider and human signoff gates. Split oversized packages along real review boundaries. \
         Put shared contracts and foundations in small early workflows. Keep consumers independent wherever \
         their inputs allow it. No cycles, duplicate keys, implied queue-order dependencies or transitive \
         edges. Use key/task-id when a particular committed producer task and its ancestors are sufficient, \
         and specify that exact task ID in the producer request. Use a whole key for final QA, accepted \
         content or integration. Put dependencies in dependsOn, keep prompts self-contained. Never remove a required gate. priority: 1 = must-have for \
         a playable vertical slice … 5 = nice to have. kind: quick-edit for one-line tweaks, code-only, asset-only \
         or full-feature. `prompt` must be specific (names, numbers, budgets), not a heading. Respond ONLY with \
         JSON matching the output schema.\n\n--- Docs/GDD.md ---\n{gdd}"
    )
}

/// Everything the session report shows.
#[derive(Debug, Clone, Default)]
pub struct ReportData {
    pub project: String,
    pub started_ms: i64,
    pub finished_ms: i64,
    pub items: Vec<BacklogItem>,
    /// (idea, title) of features finished in the window that are not merged into your branch yet.
    pub unmerged: Vec<(String, String)>,
    /// (idea, title, commit) merged into your branch.
    pub merges: Vec<(String, String, String)>,
    pub pending_reviews: Vec<ReviewItem>,
    /// Blueprints waiting for Tier-1 approval: (idea, title).
    pub awaiting_approval: Vec<(String, String)>,
    pub rate_limit_pauses: u32,
    pub paused_ms: i64,
}

fn fmt_dur(ms: i64) -> String {
    let s = (ms / 1000).max(0);
    if s >= 3600 {
        format!("{}h {:02}m", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{}m {:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

fn fmt_ts(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d %H:%M").to_string())
        .unwrap_or_default()
}

/// `Docs/Reports/<YYYY-MM-DD-HHMM>.md` file name for a timestamp.
pub fn report_file_name(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d-%H%M.md").to_string())
        .unwrap_or_else(|_| format!("{ms}.md"))
}

fn first_line(s: &str) -> String {
    let l = s.lines().next().unwrap_or(s).trim();
    let l = crate::router::strip_quick_prefix(l).unwrap_or_else(|| l.to_owned());
    if l.chars().count() > 90 { format!("{}…", l.chars().take(90).collect::<String>()) } else { l }
}

pub fn render_report(d: &ReportData) -> String {
    let done: Vec<&BacklogItem> = d.items.iter().filter(|i| i.status == BacklogStatus::Done).collect();
    let failed: Vec<&BacklogItem> = d.items.iter().filter(|i| i.status == BacklogStatus::Failed).collect();
    let queued = d.items.iter().filter(|i| i.status == BacklogStatus::Queued).count();
    let running = d.items.iter().filter(|i| i.status == BacklogStatus::Running).count();
    let mut s = format!(
        "# Studio session report — {}\n\n{} → {} ({})\n\n**{} done · {} failed · {} running · {} still queued** · {} merged into your branch · {} review item(s) waiting\n",
        d.project,
        fmt_ts(d.started_ms),
        fmt_ts(d.finished_ms),
        fmt_dur(d.finished_ms - d.started_ms),
        done.len(),
        failed.len(),
        running,
        queued,
        d.merges.len(),
        d.pending_reviews.len(),
    );
    s += "\n## Features\n\n| # | Request | Result | Time | Idea |\n|---|---|---|---|---|\n";
    for (n, i) in d.items.iter().filter(|i| i.status != BacklogStatus::Queued).enumerate() {
        let t = match (i.started_ms, i.finished_ms) {
            (Some(a), Some(b)) => fmt_dur(b - a),
            (Some(a), None) => format!("{} (running)", fmt_dur(d.finished_ms - a)),
            _ => "—".into(),
        };
        let res = match i.status {
            BacklogStatus::Done => "✅ done".to_owned(),
            BacklogStatus::Failed => format!("❌ {}", i.note.clone().unwrap_or_else(|| "failed".into())),
            BacklogStatus::Skipped => format!("⏭ {}", i.note.clone().unwrap_or_else(|| "skipped".into())),
            BacklogStatus::Running => format!("⏳ {}", i.note.clone().unwrap_or_else(|| "in progress".into())),
            BacklogStatus::Queued => "queued".into(),
        };
        s += &format!("| {} | {} | {} | {} | {} |\n", n + 1, first_line(&i.prompt).replace('|', "/"), res.replace('|', "/"), t, i.idea_id.clone().unwrap_or_else(|| "—".into()));
    }
    if !d.merges.is_empty() {
        s += "\n## Merged into your project\n\n";
        for (idea, title, c) in &d.merges {
            s += &format!("- **{title}** (`{idea}`) — merge commit `{}` (Undo merge reverts it)\n", &c[..c.len().min(10)]);
        }
    }
    if !d.unmerged.is_empty() {
        s += "\n## Ready but not merged into your project\n\n";
        for (idea, title) in &d.unmerged {
            s += &format!("- **{title}** (`{idea}`) — open it in the Blueprint tab → *Merge into my project* (or *Apply* for quick edits)\n");
        }
    }
    if !d.awaiting_approval.is_empty() {
        s += "\n## Blueprints waiting for your approval\n\n";
        for (idea, title) in &d.awaiting_approval {
            s += &format!("- **{title}** (`{idea}`)\n");
        }
    }
    if !d.pending_reviews.is_empty() {
        s += "\n## Assets waiting for review\n\n";
        for r in &d.pending_reviews {
            s += &format!("- `{}` ({:?}, {}) — {}\n", r.path.rsplit('/').next().unwrap_or(&r.path), r.kind, r.idea_id, if r.auto_pass { "passed automated checks" } else { "check report" });
        }
    }
    s += &format!(
        "\n## Rate limits\n\n{} pause(s), {} paused in total{}\n",
        d.rate_limit_pauses,
        fmt_dur(d.paused_ms),
        if d.rate_limit_pauses > 0 { " — agents resumed automatically." } else { "." }
    );
    s += "\n## Next steps\n\n";
    let mut next = vec![];
    if !d.pending_reviews.is_empty() {
        next.push(format!("Review {} asset(s) in the Review tab (or *Accept all passing*).", d.pending_reviews.len()));
    }
    if !d.awaiting_approval.is_empty() {
        next.push(format!("Approve or edit {} blueprint(s) in the Blueprint tab.", d.awaiting_approval.len()));
    }
    if !d.unmerged.is_empty() {
        next.push(format!("Merge {} finished feature(s) into your project, then press Play to try them.", d.unmerged.len()));
    }
    if !failed.is_empty() {
        next.push(format!("Look at the {} failed item(s): open the agent lane transcript, add a constraint and re-queue.", failed.len()));
    }
    if queued > 0 {
        next.push(format!("{queued} item(s) are still queued — turn Autopilot back on to continue."));
    } else if running == 0 {
        next.push("The backlog is empty — *Plan backlog from GDD* proposes the next batch.".into());
    }
    if !d.merges.is_empty() {
        next.push("Build a Windows dev player (▶ Build) and playtest the merged features.".into());
    }
    for (i, n) in next.iter().enumerate() {
        s += &format!("{}. {n}\n", i + 1);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::blueprint::CritiqueFinding;

    fn on() -> AutopilotConfig {
        AutopilotConfig { enabled: true, auto_approve_blueprints: true, auto_accept_passing_assets: true, auto_merge_to_main: true, ..Default::default() }
    }

    fn node(id: &str, role: Role, status: TaskStatus) -> TaskNode {
        TaskNode { id: id.into(), role, title: id.into(), detail: String::new(), deps: vec![], consumes_assets: vec![], status, attempts: 0 }
    }

    #[test]
    fn approve_policy() {
        let mut bp = crate::blueprint::tests::sample();
        assert!(should_auto_approve(&bp, &on()));
        assert!(!should_auto_approve(&bp, &AutopilotConfig::default()), "off by default");
        bp.critique.push(CritiqueFinding { owner:String::new(),start_gate:String::new(),role: Role::QaTelemetry, severity: "minor".into(), title: "nit".into(), detail: String::new(), suggestion: String::new() });
        assert!(should_auto_approve(&bp, &on()), "minor findings are fine");
        bp.critique.push(CritiqueFinding { owner:String::new(),start_gate:String::new(),role: Role::UnitySystems, severity: "major".into(), title: "save break".into(), detail: String::new(), suggestion: String::new() });
        let why = auto_approve_blockers(&bp, &on());
        assert!(why.iter().any(|w| w.contains("save break")), "{why:?}");
    }

    #[test]
    fn counts_never_block_ready_blueprints_even_with_legacy_settings() {
        let mut bp = crate::blueprint::tests::sample();
        let policy: AutopilotConfig = toml::from_str(
            "enabled=true\nauto_approve_blueprints=true\nmax_scripts=0\nmax_assets=1",
        ).unwrap();
        let saved = toml::to_string(&policy).unwrap();
        assert!(!saved.contains("max_scripts") && !saved.contains("max_assets"));
        bp.scope.scripts = 43;
        assert!(should_auto_approve(&bp, &policy));
        let asset = bp.assets[0].clone();
        for n in 0..600 {
            let mut declared = asset.clone();
            declared.id = format!("prop-{n}");
            bp.assets.push(declared);
        }
        assert!(should_auto_approve(&bp, &policy));
        bp.scope.scripts = u32::MAX;
        bp.scope.models = u32::MAX;
        bp.scope.animations = u32::MAX;
        bp.scope.ui_screens = u32::MAX;
        bp.scope.sfx = u32::MAX;
        assert!(should_auto_approve(&bp, &policy));
        assert!(!should_auto_approve(&bp, &AutopilotConfig { auto_approve_blueprints: false, ..policy.clone() }));
        bp.critique.push(CritiqueFinding {
            owner: String::new(), start_gate: "dependency".into(), role: Role::QaTelemetry,
            severity: "major".into(), title: "Missing upstream contract".into(),
            detail: String::new(), suggestion: String::new(),
        });
        assert_eq!(auto_approve_blockers(&bp, &policy), ["major critique finding: Missing upstream contract"]);
    }

    #[test]
    fn accept_policy_requires_zero_warnings() {
        let mut item = ReviewItem {
            id: 1,
            idea_id: "i".into(),
            asset_id: Some("a".into()),
            kind: crate::blueprint::AssetKind::Model,
            role: Role::Modeling3d,
            worktree: ".".into(),
            path: "_Staging/i/models/a.glb".into(),
            status: ReviewStatus::Pending,
            auto_report: json!({"audit": {"pass": true, "issues": [{"severity":"info","code":"x","message":""}]}, "style": {"pass": true}}),
            auto_pass: true,
            notes: String::new(),
            feedback: None,
            previews: vec![],
            sha256: String::new(),
            destination: None,
            revision: 1,
            created_ms: 0,
        };
        assert!(should_auto_accept(&item, &on()));
        assert!(!should_auto_accept(&item, &AutopilotConfig { auto_accept_passing_assets: false, ..on() }));
        item.auto_report["audit"]["issues"][0]["severity"] = json!("warning");
        assert!(!should_auto_accept(&item, &on()));
        item.auto_report = json!({"style": {"pass": false}});
        assert!(!should_auto_accept(&item, &on()), "advisory style miss counts as a warning");
        item.auto_report = json!({"uiMatrix": {"pass": true}, "hardcodedStrings": 2});
        assert!(!should_auto_accept(&item, &on()));
        item.auto_report = json!({"sprite": {"issues": []}});
        item.status = ReviewStatus::Accepted;
        assert!(!should_auto_accept(&item, &on()));
    }

    #[test]
    fn merge_policy_needs_qa_and_clean_tree() {
        let done = vec![node("core", Role::UnitySystems, TaskStatus::Done), node("qa", Role::QaTelemetry, TaskStatus::Done)];
        assert!(should_auto_merge(&done, &on(), true));
        assert!(!should_auto_merge(&done, &on(), false), "dirty tree");
        assert!(!should_auto_merge(&done, &AutopilotConfig { auto_merge_to_main: false, ..on() }, true));
        assert!(!should_auto_merge(&done[..1], &on(), true), "no QA task");
        let partial = vec![node("core", Role::UnitySystems, TaskStatus::Done), node("qa", Role::QaTelemetry, TaskStatus::Failed)];
        assert!(!should_auto_merge(&partial, &on(), true));
    }

    #[test]
    fn outcomes() {
        use GateState::*;
        assert_eq!(idea_outcome(Drafting, &[], false, false), Outcome::InProgress);
        assert!(matches!(idea_outcome(AwaitingApproval, &[], false, false), Outcome::NeedsHuman(_)));
        assert!(matches!(idea_outcome(Rejected, &[], false, false), Outcome::Failed(_)));
        let done = vec![node("a", Role::UnitySystems, TaskStatus::Done)];
        assert!(matches!(idea_outcome(Approved, &done, true, false), Outcome::Done(_)));
        assert_eq!(idea_outcome(Approved, &done, false, true), Outcome::InProgress, "merge queue still running");
        assert!(matches!(idea_outcome(Approved, &done, false, false), Outcome::Failed(_)));
        let failed = vec![node("a", Role::UnitySystems, TaskStatus::Failed), node("b", Role::QaTelemetry, TaskStatus::Cancelled)];
        assert!(matches!(idea_outcome(Approved, &failed, false, false), Outcome::Failed(m) if m == "task(s) failed: a · cancelled: 1"));
        let review = vec![node("m", Role::Modeling3d, TaskStatus::AwaitingReview), node("w", Role::UnitySystems, TaskStatus::Pending)];
        assert!(matches!(idea_outcome(Approved, &review, false, true), Outcome::NeedsHuman(_)));
    }

    #[test]
    fn proposals_and_report() {
        let v = json!({"items": [
            {"title":"Polish","prompt":"Add screen shake","priority":4,"kind":"full-feature","scopeEstimate":{"scripts":1,"models":0,"animations":0,"uiScreens":0,"sfx":0}},
            {"title":"Jump","prompt":"increase jump to 7","priority":1,"kind":"quick-edit","scopeEstimate":{}},
            {"title":"Empty","prompt":"  ","priority":1,"kind":"code-only","scopeEstimate":{}}
        ]});
        let p = parse_proposals(&v);
        assert_eq!(p.len(), 2);
        assert_eq!(p[0].title, "Jump");
        assert_eq!(p[0].queued_prompt(), "quick: increase jump to 7");
        assert_eq!(p[1].labels(), vec!["feature"]);
        assert!(p[1].queued_prompt().starts_with("Polish\n\n"));
        let s = backlog_schema();
        assert_eq!(s["properties"]["items"]["items"]["required"].as_array().unwrap().len(), 7);

        let item = |id, status, note: Option<&str>| BacklogItem {
            id,
            position: id,
            prompt: format!("quick: tweak {id}"),
            labels: vec![],
            refs: vec![],
            priority: 3,
            status,
            idea_id: Some(format!("idea-{id}")),
            note: note.map(str::to_owned),
            created_ms: 0,
            started_ms: Some(1_000),
            finished_ms: Some(61_000),
        };
        let d = ReportData {
            project: "MyGame".into(),
            started_ms: 0,
            finished_ms: 3_600_000,
            items: vec![item(1, BacklogStatus::Done, None), item(2, BacklogStatus::Failed, Some("task(s) failed: core")), item(3, BacklogStatus::Queued, None)],
            unmerged: vec![("idea-1".into(), "Dash".into())],
            merges: vec![("idea-0".into(), "Jump".into(), "0123456789abcdef".into())],
            rate_limit_pauses: 1,
            paused_ms: 90_000,
            ..Default::default()
        };
        let md = render_report(&d);
        assert!(md.contains("**1 done · 1 failed · 0 running · 1 still queued**"), "{md}");
        assert!(md.contains("| 1 | tweak 1 | ✅ done | 1m 00s | idea-1 |"), "{md}");
        assert!(md.contains("task(s) failed: core"));
        assert!(md.contains("`0123456789`"));
        assert!(md.contains("1 pause(s), 1m 30s paused"));
        assert!(md.contains("still queued — turn Autopilot back on"));
        assert!(report_file_name(0).ends_with(".md"));
    }
}
