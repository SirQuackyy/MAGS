//! Agent performance review (Agent review tab): how each role (and its model route) is doing —
//! task success rate, retries, merge-gate failures by gate type, Tier-1 / Tier-2 rejection
//! reasons, tokens and time per task, A/B outcomes — plus the common failure patterns in the
//! review feedback ([`cluster`]), routing advice ([`routing_advice`]) and reviewable
//! improvement proposals for the role's AGENT.md / GLOBAL_RULES.md ([`proposals`]).
//!
//! Everything is computed from what the studio already records (tasks, review items, token
//! usage, threads, A/B groups) plus two telemetry kinds this module adds: [`MERGE_GATE_KIND`]
//! (one row per merge-queue run with its violations) and [`TIER1_KIND`] (blueprint rejections /
//! constraint edits with the user's words). Agents read the stats (`agent_stats`); proposals and
//! routing changes are applied only by the user.

pub mod cluster;
pub mod proposals;

use crate::db::{now_ms, Db};
use crate::models::ModelChoice;
use crate::roles::{Role, ALL_ROLES};
use anyhow::Result;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub use cluster::{cluster, FailureCluster};
pub use proposals::{Proposal, ProposalStatus};

pub const MERGE_GATE_KIND: &str = "merge_gate";
pub const TIER1_KIND: &str = "tier1_decision";
/// Fewer tasks than this and a role gets no routing advice (too little data).
pub const MIN_TASKS: usize = 5;
const WEEK_MS: i64 = 7 * 86_400_000;

// ------------------------------------------------------------------ rows

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TaskRow {
    pub idea: String,
    pub task: String,
    pub role: Role,
    /// kebab-case TaskStatus (`done`, `failed`, `cancelled`, `running`, …).
    pub status: String,
    pub attempts: i64,
    pub retries: i64,
    pub updated_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageRow {
    pub idea: Option<String>,
    pub task: Option<String>,
    pub role: Role,
    pub tokens: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ThreadRow {
    pub idea: Option<String>,
    pub task: Option<String>,
    pub role: Role,
    pub started_ms: i64,
    pub last_ms: i64,
}

/// A Tier-2 review decision.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ReviewRow {
    pub idea: String,
    pub role: Role,
    /// kebab-case ReviewStatus.
    pub status: String,
    pub feedback: Option<String>,
    pub at_ms: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum GateKind {
    Compile,
    Tests,
    CodeHealth,
    Architecture,
    Coverage,
    Golden,
    AssetStyle,
    License,
    WriteScope,
    SaveData,
    Conflict,
    Other,
}

impl GateKind {
    pub fn label(self) -> &'static str {
        match self {
            GateKind::Compile => "compile",
            GateKind::Tests => "tests",
            GateKind::CodeHealth => "code health",
            GateKind::Architecture => "architecture",
            GateKind::Coverage => "coverage",
            GateKind::Golden => "golden images",
            GateKind::AssetStyle => "asset style",
            GateKind::License => "license",
            GateKind::WriteScope => "write scope",
            GateKind::SaveData => "save data",
            GateKind::Conflict => "merge conflict",
            GateKind::Other => "other",
        }
    }
}

/// One gate failure (from a merge-gate telemetry row or a rejected asset's auto-report).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GateFailure {
    pub idea: Option<String>,
    pub kind: GateKind,
    /// The role it is attributed to (the violation names it, or the role that owns the file).
    pub role: Option<Role>,
    pub message: String,
    pub at_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Tier1Row {
    pub idea: String,
    /// `reject` | `constraints`.
    pub decision: String,
    pub text: String,
    pub at_ms: i64,
}

/// One kept A/B comparison: the winning and losing model choice labels.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct AbOutcome {
    pub winner: String,
    pub loser: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ReviewData {
    pub tasks: Vec<TaskRow>,
    pub usage: Vec<UsageRow>,
    pub threads: Vec<ThreadRow>,
    pub reviews: Vec<ReviewRow>,
    pub gates: Vec<GateFailure>,
    pub tier1: Vec<Tier1Row>,
    /// Blueprints rejected before the Tier-1 telemetry existed (count only).
    pub tier1_rejected_ideas: usize,
    pub ab: Vec<AbOutcome>,
}

/// Classify a merge-gate violation string (formats from forge.rs / health_gate.rs /
/// guardrail_gates.rs / save_schema.rs / golden gate) and the role it names, if any.
pub fn classify_violation(msg: &str) -> (GateKind, Option<Role>) {
    let m = msg.trim();
    let lower = m.to_ascii_lowercase();
    let kind = if lower.starts_with("code-health") {
        GateKind::CodeHealth
    } else if lower.starts_with("architecture") {
        GateKind::Architecture
    } else if lower.starts_with("coverage") {
        GateKind::Coverage
    } else if lower.starts_with("save-data") {
        GateKind::SaveData
    } else if lower.starts_with("golden") || lower.contains("golden image") || lower.contains("baseline") {
        GateKind::Golden
    } else if lower.starts_with("license") {
        GateKind::License
    } else if lower.contains("error cs") || lower.contains("compil") {
        GateKind::Compile
    } else if lower.contains("test") && (lower.contains("fail") || lower.contains("red")) {
        GateKind::Tests
    } else if lower.starts_with("conflict") {
        GateKind::Conflict
    } else {
        GateKind::Other
    };
    // "<role-dir>: <path>" = a role wrote outside its allowlist (forge.rs)
    if let Some((head, rest)) = m.split_once(": ") {
        if let Ok(r) = head.trim().parse::<Role>() {
            let k = if kind == GateKind::Other && !rest.contains(' ') { GateKind::WriteScope } else { kind };
            return (k, Some(r));
        }
    }
    (kind, None)
}

/// Tier-2 auto-report → the gate that failed (style check / budget / license…).
fn review_kind(feedback: &str) -> GateKind {
    let l = feedback.to_ascii_lowercase();
    if l.contains("license") {
        GateKind::License
    } else if l.contains("style") || l.contains("palette") || l.contains("budget") || l.contains("tris") || l.contains("lufs") {
        GateKind::AssetStyle
    } else {
        GateKind::Other
    }
}

// ------------------------------------------------------------------ loading

fn parse_role(s: &str) -> Option<Role> {
    s.parse().ok()
}

/// Load everything from the studio db (bounded: the newest 20k rows of each kind).
pub fn load(db: &Db) -> Result<ReviewData> {
    let mut d = ReviewData::default();
    d.tasks = db.with(|c| {
        let mut st = c.prepare("SELECT idea_id, task_id, role, status, attempts, retries, updated_ms FROM tasks ORDER BY updated_ms DESC LIMIT 20000")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, String>(3)?, r.get::<_, i64>(4)?, r.get::<_, i64>(5)?, r.get::<_, i64>(6)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
    })?
    .into_iter()
    .filter_map(|(idea, task, role, status, attempts, retries, updated_ms)| Some(TaskRow { idea, task, role: parse_role(&role)?, status, attempts, retries, updated_ms }))
    .collect();
    d.usage = db.with(|c| {
        let mut st = c.prepare("SELECT idea_id, task_id, role, total FROM token_usage ORDER BY updated_ms DESC LIMIT 20000")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
    })?
    .into_iter()
    .filter_map(|(idea, task, role, tokens)| Some(UsageRow { idea, task, role: parse_role(&role)?, tokens }))
    .collect();
    d.threads = db.with(|c| {
        let mut st = c.prepare("SELECT idea_id, task_id, role, started_ms, last_activity_ms FROM threads ORDER BY started_ms DESC LIMIT 20000")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, Option<String>>(1)?, r.get::<_, String>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?)))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
    })?
    .into_iter()
    .filter_map(|(idea, task, role, started_ms, last_ms)| Some(ThreadRow { idea, task, role: parse_role(&role)?, started_ms, last_ms }))
    .collect();
    d.reviews = db.with(|c| {
        let mut st = c.prepare("SELECT idea_id, role, status, feedback, auto_report, auto_pass, COALESCE(decided_ms, created_ms) FROM review_items ORDER BY id DESC LIMIT 20000")?;
        let rows = st.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?, r.get::<_, String>(2)?, r.get::<_, Option<String>>(3)?, r.get::<_, String>(4)?, r.get::<_, bool>(5)?, r.get::<_, i64>(6)?))
        })?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
    })?
    .into_iter()
    .filter_map(|(idea, role, status, feedback, auto_report, auto_pass, at_ms)| {
        let role = parse_role(&role)?;
        if !auto_pass {
            let msg = auto_report.chars().take(300).collect::<String>();
            d.gates.push(GateFailure { idea: Some(idea.clone()), kind: review_kind(&msg), role: Some(role), message: msg, at_ms });
        }
        Some(ReviewRow { idea, role, status, feedback, at_ms })
    })
    .collect();
    let tele = |kind: &str| -> Result<Vec<(Option<String>, i64, Value)>> {
        db.with(|c| {
            let mut st = c.prepare("SELECT idea_id, ts_ms, data FROM telemetry WHERE kind=?1 ORDER BY id DESC LIMIT 5000")?;
            let rows = st.query_map([kind], |r| Ok((r.get::<_, Option<String>>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<String>>(2)?)))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
        })
        .map(|v| v.into_iter().map(|(i, t, d)| (i, t, d.and_then(|d| serde_json::from_str(&d).ok()).unwrap_or(Value::Null))).collect())
    };
    for (idea, at_ms, data) in tele(MERGE_GATE_KIND)? {
        let roles: Vec<Role> = data["roles"].as_array().map(|a| a.iter().filter_map(|r| r.as_str().and_then(parse_role)).collect()).unwrap_or_default();
        for v in data["violations"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let (kind, role) = classify_violation(v);
            // unattributed violations count against the single role that changed code, if there is one
            let role = role.or_else(|| (roles.len() == 1).then(|| roles[0]));
            d.gates.push(GateFailure { idea: idea.clone(), kind, role, message: v.chars().take(300).collect(), at_ms });
        }
        for c in data["conflicts"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            d.gates.push(GateFailure { idea: idea.clone(), kind: GateKind::Conflict, role: c.split('/').next_back().and_then(parse_role), message: format!("conflict merging {c}"), at_ms });
        }
    }
    for (idea, at_ms, data) in tele(TIER1_KIND)? {
        let decision = data["decision"].as_str().unwrap_or_default().to_owned();
        let text = data["text"].as_str().unwrap_or_default().to_owned();
        d.tier1.push(Tier1Row { idea: idea.unwrap_or_default(), decision, text, at_ms });
    }
    let tele_rejected: std::collections::BTreeSet<&str> = d.tier1.iter().filter(|t| t.decision == "reject").map(|t| t.idea.as_str()).collect();
    d.tier1_rejected_ideas = db
        .with(|c| {
            let mut st = c.prepare("SELECT id FROM ideas WHERE gate='rejected'")?;
            let rows = st.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
        })?
        .iter()
        .filter(|i| !tele_rejected.contains(i.as_str()))
        .count();
    for (_, v) in db.meta_prefixed("ab:")? {
        let Ok(g) = serde_json::from_str::<crate::models::AbGroup>(&v) else { continue };
        let (w, l) = match g.kept.as_deref() {
            Some("a") => (&g.a, &g.b),
            Some("b") => (&g.b, &g.a),
            _ => continue,
        };
        d.ab.push(AbOutcome { winner: w.choice.label(), loser: l.choice.label() });
    }
    Ok(d)
}

/// Record one merge-queue run (engine hook, after every gate ran).
pub fn record_merge(db: &Db, idea: &str, roles: &[Role], violations: &[String], conflicts: &[String]) {
    if violations.is_empty() && conflicts.is_empty() {
        return;
    }
    let data = json!({"roles": roles, "violations": violations, "conflicts": conflicts});
    let _ = db.telemetry(Some(idea), None, None, MERGE_GATE_KIND, Some((violations.len() + conflicts.len()) as f64), Some(&data));
}

/// Record a Tier-1 rejection or constraint edit (engine hook in `decide_gate`).
pub fn record_tier1(db: &Db, idea: &str, decision: &str, text: &str) {
    let data = json!({"decision": decision, "text": text});
    let _ = db.telemetry(Some(idea), None, Some(Role::Orchestrator), TIER1_KIND, None, Some(&data));
}

// ------------------------------------------------------------------ aggregation

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoleStats {
    pub role: Option<Role>,
    /// Current model route label (e.g. "gpt-5.5 · high"), filled by the caller.
    pub route: String,
    pub tasks: usize,
    pub done: usize,
    pub failed: usize,
    pub cancelled: usize,
    /// done / (done + failed); `None` without finished tasks.
    pub success_rate: Option<f64>,
    pub retries: i64,
    pub avg_attempts: f64,
    pub tokens: i64,
    pub tokens_per_task: Option<f64>,
    pub minutes_per_task: Option<f64>,
    pub gate_failures: BTreeMap<GateKind, usize>,
    pub tier2_total: usize,
    pub tier2_rejected: usize,
    /// Orchestrator only: blueprints rejected / sent back with constraints.
    pub tier1_rejected: usize,
    pub tier1_revised: usize,
    /// Success rate per week, oldest first (last 8 weeks; `None` = no finished task that week).
    pub weekly_success: Vec<Option<f64>>,
}

impl RoleStats {
    pub fn gate_failures_total(&self) -> usize {
        self.gate_failures.values().sum()
    }

    pub fn tier2_reject_rate(&self) -> Option<f64> {
        (self.tier2_total > 0).then(|| self.tier2_rejected as f64 / self.tier2_total as f64)
    }

    pub fn role_name(&self) -> &'static str {
        self.role.map(|r| r.display_name()).unwrap_or("All roles")
    }
}

fn is_finished(status: &str) -> bool {
    matches!(status, "done" | "failed")
}

/// Per-role stats (only roles with any activity), computed from rows updated after `since_ms`.
pub fn aggregate(d: &ReviewData, now: i64, since_ms: i64) -> Vec<RoleStats> {
    let mut out = vec![];
    for role in ALL_ROLES {
        let tasks: Vec<&TaskRow> = d.tasks.iter().filter(|t| t.role == role && t.updated_ms >= since_ms).collect();
        let usage: Vec<&UsageRow> = d.usage.iter().filter(|u| u.role == role).filter(|u| u.task.is_none() || tasks.iter().any(|t| Some(&t.task) == u.task.as_ref() && Some(&t.idea) == u.idea.as_ref()) || since_ms == 0).collect();
        let threads: Vec<&ThreadRow> = d.threads.iter().filter(|t| t.role == role && t.started_ms >= since_ms).collect();
        let reviews: Vec<&ReviewRow> = d.reviews.iter().filter(|r| r.role == role && r.at_ms >= since_ms && r.status != "pending" && r.status != "superseded").collect();
        let gates: Vec<&GateFailure> = d.gates.iter().filter(|g| g.role == Some(role) && g.at_ms >= since_ms).collect();
        let tier1: Vec<&Tier1Row> = if role == Role::Orchestrator { d.tier1.iter().filter(|t| t.at_ms >= since_ms).collect() } else { vec![] };
        if tasks.is_empty() && usage.is_empty() && reviews.is_empty() && gates.is_empty() && tier1.is_empty() {
            continue;
        }
        let done = tasks.iter().filter(|t| t.status == "done").count();
        let failed = tasks.iter().filter(|t| t.status == "failed").count();
        let cancelled = tasks.iter().filter(|t| t.status == "cancelled").count();
        let tokens: i64 = usage.iter().map(|u| u.tokens).sum();
        let finished = done + failed;
        let task_count = tasks.len().max(usage.iter().filter_map(|u| u.task.as_ref()).collect::<std::collections::BTreeSet<_>>().len());
        let minutes: f64 = threads.iter().map(|t| (t.last_ms - t.started_ms).max(0) as f64 / 60_000.0).sum();
        let mut gate_failures = BTreeMap::new();
        for g in &gates {
            *gate_failures.entry(g.kind).or_insert(0) += 1;
        }
        let weekly_success = (0..8)
            .rev()
            .map(|w| {
                let (lo, hi) = (now - (w + 1) * WEEK_MS, now - w * WEEK_MS);
                let in_week: Vec<&&TaskRow> = tasks.iter().filter(|t| t.updated_ms >= lo && t.updated_ms < hi && is_finished(&t.status)).collect();
                let ok = in_week.iter().filter(|t| t.status == "done").count();
                (!in_week.is_empty()).then(|| ok as f64 / in_week.len() as f64)
            })
            .collect();
        out.push(RoleStats {
            role: Some(role),
            route: String::new(),
            tasks: tasks.len(),
            done,
            failed,
            cancelled,
            success_rate: (finished > 0).then(|| done as f64 / finished as f64),
            retries: tasks.iter().map(|t| t.retries).sum(),
            avg_attempts: if tasks.is_empty() { 0.0 } else { tasks.iter().map(|t| t.attempts as f64).sum::<f64>() / tasks.len() as f64 },
            tokens,
            tokens_per_task: (task_count > 0).then(|| tokens as f64 / task_count as f64),
            minutes_per_task: (!tasks.is_empty() && minutes > 0.0).then(|| minutes / tasks.len() as f64),
            gate_failures,
            tier2_total: reviews.len(),
            tier2_rejected: reviews.iter().filter(|r| matches!(r.status.as_str(), "rejected" | "sent-back")).count(),
            tier1_rejected: tier1.iter().filter(|t| t.decision == "reject").count() + if role == Role::Orchestrator && since_ms == 0 { d.tier1_rejected_ideas } else { 0 },
            tier1_revised: tier1.iter().filter(|t| t.decision == "constraints").count(),
            weekly_success,
        });
    }
    out
}

/// Feedback texts worth clustering: Tier-2 rejections, Tier-1 rejections / constraints and
/// gate messages, each with its role.
pub fn failure_texts(d: &ReviewData) -> Vec<(Option<Role>, String)> {
    let mut v = vec![];
    for r in &d.reviews {
        if matches!(r.status.as_str(), "rejected" | "sent-back") {
            if let Some(f) = r.feedback.as_ref().filter(|f| !f.trim().is_empty()) {
                v.push((Some(r.role), f.clone()));
            }
        }
    }
    for t in &d.tier1 {
        if !t.text.trim().is_empty() {
            v.push((Some(Role::Orchestrator), t.text.clone()));
        }
    }
    for g in &d.gates {
        v.push((g.role, g.message.clone()));
    }
    v
}

/// Model choice label → (wins, losses) from kept A/B comparisons.
pub fn ab_scores(d: &ReviewData) -> BTreeMap<String, (usize, usize)> {
    let mut m: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for o in &d.ab {
        m.entry(o.winner.clone()).or_default().0 += 1;
        m.entry(o.loser.clone()).or_default().1 += 1;
    }
    m
}

// ------------------------------------------------------------------ routing advice

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum AdviceKind {
    Cheaper,
    Stronger,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RoutingAdvice {
    pub role: Role,
    /// Route key in Settings → Models (role dir).
    pub route_key: String,
    pub kind: AdviceKind,
    pub current: ModelChoice,
    pub suggested: ModelChoice,
    pub reason: String,
}

const EFFORTS: &[&str] = &["minimal", "low", "medium", "high", "xhigh"];

fn effort_step(effort: Option<&str>, up: bool) -> Option<String> {
    let cur = effort.unwrap_or("medium");
    let i = EFFORTS.iter().position(|e| *e == cur)?;
    let j = if up { i + 1 } else { i.checked_sub(1)? };
    EFFORTS.get(j).map(|s| s.to_string())
}

/// Suggestions only — the user applies them in the Agent review tab (Settings → Models).
/// Cheaper: success ≥ 90 % over ≥ [`MIN_TASKS`] tasks and ≥ 1.5× the median tokens per task at
/// high effort → one effort step down. Stronger: success < 60 % → one effort step up, or back to
/// the cloud model when the route runs on a local model.
pub fn routing_advice(stats: &[RoleStats], routes: &BTreeMap<Role, ModelChoice>) -> Vec<RoutingAdvice> {
    let mut tpt: Vec<f64> = stats.iter().filter(|s| s.tasks >= MIN_TASKS).filter_map(|s| s.tokens_per_task).collect();
    tpt.sort_by(|a, b| a.total_cmp(b));
    let median = crate::perf::median(&tpt);
    let mut v = vec![];
    for s in stats {
        let (Some(role), Some(rate)) = (s.role, s.success_rate) else { continue };
        if s.done + s.failed < MIN_TASKS {
            continue;
        }
        let cur = routes.get(&role).cloned().unwrap_or_default();
        let key = role.dir().to_owned();
        if rate < 0.6 {
            if cur.is_local() {
                let mut sug = cur.clone();
                sug.provider = Some("cloud".into());
                sug.model = None;
                v.push(RoutingAdvice { role, route_key: key, kind: AdviceKind::Stronger, current: cur, suggested: sug, reason: format!("{:.0}% success on a local model — use the cloud model again", rate * 100.0) });
            } else if let Some(e) = effort_step(cur.effort.as_deref(), true) {
                let mut sug = cur.clone();
                sug.effort = Some(e.clone());
                v.push(RoutingAdvice { role, route_key: key, kind: AdviceKind::Stronger, current: cur, suggested: sug, reason: format!("only {:.0}% of finished tasks succeed — try reasoning effort {e}", rate * 100.0) });
            }
            continue;
        }
        let heavy = match (s.tokens_per_task, median) {
            (Some(t), Some(m)) if m > 0.0 => t >= 1.5 * m,
            _ => false,
        };
        let high = matches!(cur.effort.as_deref(), Some("high") | Some("xhigh"));
        if rate >= 0.9 && heavy && high {
            if let Some(e) = effort_step(cur.effort.as_deref(), false) {
                let mut sug = cur.clone();
                sug.effort = Some(e.clone());
                v.push(RoutingAdvice {
                    role,
                    route_key: key,
                    kind: AdviceKind::Cheaper,
                    current: cur,
                    suggested: sug,
                    reason: format!("{:.0}% success at {:.0}k tokens per task (median {:.0}k) — effort {e} should be enough", rate * 100.0, s.tokens_per_task.unwrap_or(0.0) / 1000.0, median.unwrap_or(0.0) / 1000.0),
                });
            }
        }
    }
    v
}

/// The compact JSON `agent_stats` returns.
pub fn stats_json(stats: &[RoleStats], clusters: &[FailureCluster], advice: &[RoutingAdvice], ab: &BTreeMap<String, (usize, usize)>) -> Value {
    json!({
        "roles": stats.iter().map(|s| json!({
            "role": s.role, "route": s.route, "tasks": s.tasks, "done": s.done, "failed": s.failed,
            "successRate": s.success_rate.map(|r| (r * 100.0).round()),
            "retries": s.retries, "tokensPerTask": s.tokens_per_task.map(|t| t.round()), "minutesPerTask": s.minutes_per_task.map(|m| (m * 10.0).round() / 10.0),
            "gateFailures": s.gate_failures.iter().map(|(k, n)| (k.label().to_owned(), json!(n))).collect::<serde_json::Map<String, Value>>(),
            "tier2": {"total": s.tier2_total, "rejected": s.tier2_rejected},
            "tier1": {"rejected": s.tier1_rejected, "revised": s.tier1_revised},
        })).collect::<Vec<_>>(),
        "failurePatterns": clusters.iter().take(10).map(|c| json!({"pattern": c.label, "count": c.count, "roles": c.roles, "example": c.examples.first()})).collect::<Vec<_>>(),
        "routingAdvice": advice.iter().map(|a| json!({"role": a.role, "kind": a.kind, "current": a.current.label(), "suggested": a.suggested.label(), "reason": a.reason})).collect::<Vec<_>>(),
        "abOutcomes": ab.iter().map(|(m, (w, l))| json!({"model": m, "wins": w, "losses": l})).collect::<Vec<_>>(),
    })
}

/// Before/after numbers kept with an accepted proposal.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MetricSnapshot {
    pub tasks: usize,
    pub success_rate: Option<f64>,
    pub gate_failures_per_task: Option<f64>,
    pub tier2_reject_rate: Option<f64>,
}

impl MetricSnapshot {
    pub fn of(s: &RoleStats) -> Self {
        Self { tasks: s.tasks, success_rate: s.success_rate, gate_failures_per_task: (s.tasks > 0).then(|| s.gate_failures_total() as f64 / s.tasks as f64), tier2_reject_rate: s.tier2_reject_rate() }
    }
}

pub fn now() -> i64 {
    now_ms()
}

#[cfg(test)]
mod tests;
