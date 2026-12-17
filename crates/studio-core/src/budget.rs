//! Token budget guardrails.
//!
//! Caps (machine-level `[budget]` in config.toml, optionally overridden per project in
//! `.gamedev-agent/project.toml` `[budget]`):
//!
//! * **per feature** — every thread of one idea (drafting, critique, role tasks, review turns);
//! * **per day** — all agents of this project, local calendar day (resets at local midnight);
//! * **per autopilot run** — the backlog items the current autopilot session launched;
//! * **rate-limit threshold** — pause when a Codex rate-limit window is ≥ X % used.
//!
//! Spend = input + output tokens; cached input is excluded unless `count_cached_input`
//! (cached prompt tokens are much cheaper and dominate long agent threads).
//!
//! Codex reports *cumulative* per-thread totals, so [`record_spend`] turns each update into a
//! delta row in `token_ledger` (the per-day and per-run scopes sum deltas by time) before the
//! usage dashboard's per-thread upsert. Everything here is pure or db-only; the engine
//! (`engine/budget_enforce.rs`) owns the side effects: warnings at `warn_pct`, and at 100 %
//! `turn/interrupt` of the affected scope's running task turns, tasks marked paused, autopilot
//! stopped from launching, and the global gate paused for day / rate-limit scopes.

use crate::codex::protocol::{RateLimitSnapshot, ThreadTokenUsage};
use crate::db::{now_ms, Db};
use crate::roles::Role;
use crate::usage::{self, ThreadUsage, Tokens};
use anyhow::{bail, Context, Result};
use parking_lot::Mutex;
use rusqlite::{params, OptionalExtension};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;
use std::time::{Duration, Instant};
use tokio::sync::{watch, Notify};

/// Prefix of the global gate reason while a day / rate-limit budget pause is active.
pub const GATE_REASON_PREFIX: &str = "Token budget";
/// `meta` key prefix for tasks the budget paused (`budget-paused:<idea>/<task>` → scope key).
pub const PAUSED_TASK_PREFIX: &str = "budget-paused:";

// ------------------------------------------------------------------ config

/// `[budget]` in the machine config. All caps are off by default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BudgetConfig {
    /// Max tokens one feature (idea) may spend across all its threads.
    pub feature_cap: Option<i64>,
    /// Max tokens all agents of the project may spend per local calendar day.
    pub daily_cap: Option<i64>,
    /// Max tokens one autopilot session (start → report) may spend.
    pub autopilot_run_cap: Option<i64>,
    /// Pause when any Codex rate-limit window is at least this % used (1–100).
    pub rate_limit_stop_pct: Option<i32>,
    /// Count cached input tokens towards the caps (default: excluded).
    pub count_cached_input: bool,
    /// Warn (toast + log, once per scope) at this % of a cap.
    pub warn_pct: u8,
    /// "Resume once" headroom, % of the cap.
    pub resume_once_pct: u8,
}

impl Default for BudgetConfig {
    fn default() -> Self {
        Self { feature_cap: None, daily_cap: None, autopilot_run_cap: None, rate_limit_stop_pct: None, count_cached_input: false, warn_pct: 80, resume_once_pct: 20 }
    }
}

impl BudgetConfig {
    pub fn any_enabled(&self) -> bool {
        self.feature_cap.is_some() || self.daily_cap.is_some() || self.autopilot_run_cap.is_some() || self.rate_limit_stop_pct.is_some()
    }

    pub fn validate(&self) -> Result<()> {
        for (name, cap) in [("feature cap", self.feature_cap), ("daily cap", self.daily_cap), ("autopilot run cap", self.autopilot_run_cap)] {
            if cap.is_some_and(|c| c <= 0) {
                bail!("budget: the {name} must be a positive number of tokens (leave it empty for no cap)");
            }
        }
        if self.rate_limit_stop_pct.is_some_and(|p| !(1..=100).contains(&p)) {
            bail!("budget: the rate-limit threshold must be between 1 and 100 %");
        }
        if !(1..=99).contains(&self.warn_pct) {
            bail!("budget: the warning threshold must be between 1 and 99 %");
        }
        if !(1..=100).contains(&self.resume_once_pct) {
            bail!("budget: the resume-once headroom must be between 1 and 100 %");
        }
        Ok(())
    }

    /// Tokens that count towards the caps.
    pub fn spend(&self, t: &Tokens) -> i64 {
        spend_of(t, self.count_cached_input)
    }
}

pub fn spend_of(t: &Tokens, count_cached: bool) -> i64 {
    let input = if count_cached { t.input } else { t.uncached_input() };
    input.max(0) + t.output.max(0)
}

/// `[budget]` in `.gamedev-agent/project.toml`: any field set here wins over the machine value.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BudgetOverride {
    pub feature_cap: Option<i64>,
    pub daily_cap: Option<i64>,
    pub autopilot_run_cap: Option<i64>,
    pub rate_limit_stop_pct: Option<i32>,
    pub count_cached_input: Option<bool>,
    pub warn_pct: Option<u8>,
    pub resume_once_pct: Option<u8>,
}

impl BudgetOverride {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// Which cap fields come from the project file (the UI can't raise those in config.toml).
    pub fn sets(&self, field: CapField) -> bool {
        match field {
            CapField::Feature => self.feature_cap.is_some(),
            CapField::Daily => self.daily_cap.is_some(),
            CapField::AutopilotRun => self.autopilot_run_cap.is_some(),
            CapField::RateLimit => self.rate_limit_stop_pct.is_some(),
        }
    }
}

/// `[budget]` from the project's `.gamedev-agent/project.toml` (missing file/table → `None`).
pub fn load_override(root: &Path) -> Result<Option<BudgetOverride>> {
    let p = crate::capabilities::ProjectCapabilities::path(root);
    let text = match std::fs::read_to_string(&p) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e).with_context(|| format!("reading {}", p.display())),
    };
    parse_override(&text).with_context(|| format!("[budget] in {}", p.display()))
}

pub fn parse_override(project_toml: &str) -> Result<Option<BudgetOverride>> {
    let table: toml::Table = toml::from_str(project_toml)?;
    let Some(b) = table.get("budget") else { return Ok(None) };
    let ov: BudgetOverride = b.clone().try_into()?;
    Ok((!ov.is_empty()).then_some(ov))
}

/// Machine config with the project's overrides applied.
pub fn effective(machine: &BudgetConfig, ov: Option<&BudgetOverride>) -> BudgetConfig {
    let mut c = machine.clone();
    if let Some(o) = ov {
        c.feature_cap = o.feature_cap.or(c.feature_cap);
        c.daily_cap = o.daily_cap.or(c.daily_cap);
        c.autopilot_run_cap = o.autopilot_run_cap.or(c.autopilot_run_cap);
        c.rate_limit_stop_pct = o.rate_limit_stop_pct.or(c.rate_limit_stop_pct);
        c.count_cached_input = o.count_cached_input.unwrap_or(c.count_cached_input);
        c.warn_pct = o.warn_pct.unwrap_or(c.warn_pct);
        c.resume_once_pct = o.resume_once_pct.unwrap_or(c.resume_once_pct);
        // non-positive values in a hand-edited file mean "no cap"
        c.feature_cap = c.feature_cap.filter(|v| *v > 0);
        c.daily_cap = c.daily_cap.filter(|v| *v > 0);
        c.autopilot_run_cap = c.autopilot_run_cap.filter(|v| *v > 0);
        c.rate_limit_stop_pct = c.rate_limit_stop_pct.filter(|v| (1..=100).contains(v));
        c.warn_pct = c.warn_pct.clamp(1, 99);
        c.resume_once_pct = c.resume_once_pct.clamp(1, 100);
    }
    c
}

/// "500k", "1.5M", "2m", "250000", "1_000_000" → tokens. Empty → `Ok(None)` (no cap).
pub fn parse_tokens(s: &str) -> Result<Option<i64>, String> {
    let t: String = s.trim().chars().filter(|c| *c != '_' && *c != ',' && !c.is_whitespace()).collect();
    if t.is_empty() {
        return Ok(None);
    }
    let (num, mult) = match t.chars().last().map(|c| c.to_ascii_lowercase()) {
        Some('k') => (&t[..t.len() - 1], 1e3),
        Some('m') => (&t[..t.len() - 1], 1e6),
        Some('b') | Some('g') => (&t[..t.len() - 1], 1e9),
        _ => (t.as_str(), 1.0),
    };
    let v: f64 = num.parse().map_err(|_| format!("`{s}` is not a token count (examples: 500k, 1.5M, 250000)"))?;
    let n = (v * mult).round();
    if !n.is_finite() || n <= 0.0 || n > 1e15 {
        return Err(format!("`{s}`: use a positive number of tokens"));
    }
    Ok(Some(n as i64))
}

// ------------------------------------------------------------------ ledger

/// Record one `thread/tokenUsage/updated`: append the delta since the thread's last update to
/// `token_ledger`, then upsert the dashboard's per-thread totals. Returns the delta.
pub fn record_spend(db: &Db, thread_id: &str, idea: Option<&str>, task: Option<&str>, role: Role, u: &ThreadTokenUsage) -> Result<Tokens> {
    if thread_id.is_empty() {
        return Ok(Tokens::default());
    }
    if crate::local_models::is_local_thread(db, thread_id) {
        // local model server: shown separately on the Usage tab, never part of the cloud caps
        crate::local_models::record_usage(db, thread_id, idea, task, role, u)?;
        return Ok(Tokens::default());
    }
    let old: Option<(i64, i64, i64)> = db.with(|c| {
        c.query_row("SELECT input,cached_input,output FROM token_usage WHERE thread_id=?1", [thread_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()
    })?;
    let (oi, oc, oo) = old.unwrap_or_default();
    let t = &u.total;
    let delta = Tokens {
        input: (t.input_tokens - oi).max(0),
        cached_input: (t.cached_input_tokens - oc).max(0),
        output: (t.output_tokens - oo).max(0),
        reasoning: 0,
        total: 0,
    };
    let delta = Tokens { total: delta.input + delta.output, ..delta };
    if delta.input > 0 || delta.output > 0 || delta.cached_input > 0 {
        db.with(|c| {
            c.execute(
                "INSERT INTO token_ledger(ts_ms,thread_id,idea_id,task_id,role,input,cached_input,output) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                params![now_ms(), thread_id, idea, task, role.dir(), delta.input, delta.cached_input, delta.output],
            )
            .map(|_| ())
        })?;
    }
    usage::record(db, thread_id, idea, task, role, u)?;
    Ok(delta)
}

/// Spend recorded at or after `since_ms`, optionally only for the given ideas.
pub fn spend_since(db: &Db, since_ms: i64, ideas: Option<&BTreeSet<String>>, count_cached: bool) -> Result<i64> {
    let rows: Vec<(Option<String>, Tokens)> = db.with(|c| {
        let mut st = c.prepare("SELECT idea_id,SUM(input),SUM(cached_input),SUM(output) FROM token_ledger WHERE ts_ms>=?1 GROUP BY idea_id")?;
        let rows = st.query_map([since_ms], |r| {
            Ok((r.get::<_, Option<String>>(0)?, Tokens { input: r.get(1)?, cached_input: r.get(2)?, output: r.get(3)?, reasoning: 0, total: 0 }))
        })?;
        rows.collect()
    })?;
    Ok(rows
        .iter()
        .filter(|(idea, _)| ideas.is_none_or(|set| idea.as_ref().is_some_and(|i| set.contains(i))))
        .map(|(_, t)| spend_of(t, count_cached))
        .sum())
}

/// Lifetime spend per idea (from the per-thread totals, so it includes threads recorded before
/// the ledger existed).
pub fn feature_spend(db: &Db, count_cached: bool) -> Result<HashMap<String, i64>> {
    let rows: Vec<(String, Tokens)> = db.with(|c| {
        let mut st = c.prepare("SELECT idea_id,SUM(input),SUM(cached_input),SUM(output) FROM token_usage WHERE idea_id IS NOT NULL GROUP BY idea_id")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, String>(0)?, Tokens { input: r.get(1)?, cached_input: r.get(2)?, output: r.get(3)?, reasoning: 0, total: 0 })))?;
        rows.collect()
    })?;
    Ok(rows.into_iter().map(|(i, t)| (i, spend_of(&t, count_cached))).collect())
}

// ------------------------------------------------------------------ day boundary

/// Local midnight (in `tz`) at or before `now_ms`.
pub fn day_start_ms(now_ms: i64, tz: &jiff::tz::TimeZone) -> i64 {
    jiff::Timestamp::from_millisecond(now_ms)
        .ok()
        .and_then(|t| t.to_zoned_datetime(tz.clone()).start_of_day().ok())
        .map(|z| z.timestamp().as_millisecond())
        .unwrap_or(now_ms - now_ms.rem_euclid(86_400_000))
}

/// The next local midnight after `now_ms` (when the daily cap resets).
pub fn next_day_start_ms(now_ms: i64, tz: &jiff::tz::TimeZone) -> i64 {
    jiff::Timestamp::from_millisecond(now_ms)
        .ok()
        .and_then(|t| t.to_zoned_datetime(tz.clone()).tomorrow().ok())
        .and_then(|z| z.start_of_day().ok())
        .map(|z| z.timestamp().as_millisecond())
        .unwrap_or(day_start_ms(now_ms, tz) + 86_400_000)
}

// ------------------------------------------------------------------ evaluation

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CapField {
    Feature,
    Daily,
    AutopilotRun,
    RateLimit,
}

/// One budget scope instance. Day / run / window scopes carry their start (or reset) so a new
/// day, a new autopilot session or a new rate-limit window is a fresh scope (warnings and
/// "Resume" allowances do not carry over).
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Scope {
    Feature { idea: String },
    Day { start_ms: i64 },
    AutopilotRun { started_ms: i64 },
    RateWindow { window: String, resets_at: Option<i64> },
}

impl Scope {
    pub fn key(&self) -> String {
        match self {
            Scope::Feature { idea } => format!("feature:{idea}"),
            Scope::Day { start_ms } => format!("day:{start_ms}"),
            Scope::AutopilotRun { started_ms } => format!("run:{started_ms}"),
            Scope::RateWindow { window, resets_at } => format!("rate:{window}:{}", resets_at.unwrap_or(0)),
        }
    }

    /// Day and rate-limit scopes stop every agent; feature / run scopes only their ideas.
    pub fn is_global(&self) -> bool {
        matches!(self, Scope::Day { .. } | Scope::RateWindow { .. })
    }

    pub fn field(&self) -> CapField {
        match self {
            Scope::Feature { .. } => CapField::Feature,
            Scope::Day { .. } => CapField::Daily,
            Scope::AutopilotRun { .. } => CapField::AutopilotRun,
            Scope::RateWindow { .. } => CapField::RateLimit,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FeatureSpend {
    pub idea: String,
    pub title: String,
    pub spent: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSpend {
    pub started_ms: i64,
    pub spent: i64,
    /// Ideas launched by this autopilot session.
    pub ideas: BTreeSet<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowUse {
    pub label: String,
    pub used_pct: i32,
    /// Unix seconds.
    pub resets_at: Option<i64>,
}

pub fn window_uses(snap: &RateLimitSnapshot) -> Vec<WindowUse> {
    [&snap.primary, &snap.secondary]
        .into_iter()
        .flatten()
        .map(|w| WindowUse { label: usage::window_label(w.window_duration_mins), used_pct: w.used_percent.clamp(0, 100), resets_at: w.resets_at })
        .collect()
}

/// What has been spent in every scope that can currently be capped.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpendSnapshot {
    /// Features still in flight (drafting, awaiting approval or with unfinished tasks).
    pub features: Vec<FeatureSpend>,
    pub day_start_ms: i64,
    pub day: i64,
    pub run: Option<RunSpend>,
    pub windows: Vec<WindowUse>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckLevel {
    Ok,
    Warn,
    Exceeded,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Unit {
    Tokens,
    Percent,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub scope: Scope,
    pub label: String,
    pub spent: i64,
    /// The configured cap (before any "Resume once" headroom).
    pub cap: i64,
    /// Cap in force (cap + granted headroom).
    pub effective_cap: i64,
    pub level: CheckLevel,
    pub unit: Unit,
    /// The user chose "Resume" for this scope instance: shown, never enforced.
    pub ignored: bool,
}

impl Check {
    pub fn fraction(&self) -> f64 {
        if self.effective_cap <= 0 { 0.0 } else { self.spent as f64 / self.effective_cap as f64 }
    }

    /// "1.2M of 1M tokens" / "92 % used (stop at 90 %)".
    pub fn amount(&self) -> String {
        match self.unit {
            Unit::Tokens => format!("{} of {} tokens", usage::fmt_tokens(self.spent), usage::fmt_tokens(self.effective_cap)),
            Unit::Percent => format!("{} % used (stop at {} %)", self.spent, self.effective_cap),
        }
    }
}

/// User decisions for a paused scope instance.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum Allowance {
    /// "Resume once": this much headroom above the cap.
    Extra(i64),
    /// "Resume": do not enforce this scope instance again.
    Ignore,
}

fn level(spent: i64, cap: i64, warn_pct: u8) -> CheckLevel {
    if spent >= cap {
        CheckLevel::Exceeded
    } else if (spent as i128) * 100 >= (cap as i128) * warn_pct as i128 {
        CheckLevel::Warn
    } else {
        CheckLevel::Ok
    }
}

/// Spend vs caps for every configured scope.
pub fn evaluate(cfg: &BudgetConfig, snap: &SpendSnapshot, allowances: &HashMap<String, Allowance>) -> Vec<Check> {
    let mut out = vec![];
    let mut push = |scope: Scope, label: String, spent: i64, cap: i64, unit: Unit| {
        let allowance = allowances.get(&scope.key()).copied();
        let extra = match allowance {
            Some(Allowance::Extra(e)) => e.max(0),
            _ => 0,
        };
        let ignored = allowance == Some(Allowance::Ignore);
        let effective_cap = cap.saturating_add(extra);
        let lvl = if ignored { CheckLevel::Ok } else { level(spent, effective_cap, cfg.warn_pct) };
        out.push(Check { scope, label, spent, cap, effective_cap, level: lvl, unit, ignored });
    };
    if let Some(cap) = cfg.feature_cap {
        for f in &snap.features {
            push(Scope::Feature { idea: f.idea.clone() }, format!("feature “{}”", f.title), f.spent, cap, Unit::Tokens);
        }
    }
    if let Some(cap) = cfg.daily_cap {
        push(Scope::Day { start_ms: snap.day_start_ms }, "today's budget".into(), snap.day, cap, Unit::Tokens);
    }
    if let (Some(cap), Some(run)) = (cfg.autopilot_run_cap, &snap.run) {
        push(Scope::AutopilotRun { started_ms: run.started_ms }, "this autopilot run".into(), run.spent, cap, Unit::Tokens);
    }
    if let Some(pct) = cfg.rate_limit_stop_pct {
        for w in &snap.windows {
            push(Scope::RateWindow { window: w.label.clone(), resets_at: w.resets_at }, format!("Codex {} rate limit", w.label), w.used_pct as i64, pct as i64, Unit::Percent);
        }
    }
    out
}

/// What the engine must do for the current evaluation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PausePlan {
    /// A day / rate-limit scope is exceeded: every agent stops (gate paused).
    pub global: Option<String>,
    /// Ideas whose task turns must stop (exceeded feature caps, the autopilot run's ideas).
    pub ideas: BTreeSet<String>,
    /// The autopilot must not launch new backlog items.
    pub stop_autopilot: Option<String>,
    /// Running (idea, task) turns to `turn/interrupt`.
    pub interrupt: Vec<(String, String)>,
}

impl PausePlan {
    pub fn blocks(&self, idea: &str) -> bool {
        self.global.is_some() || self.ideas.contains(idea)
    }
}

pub fn reason(c: &Check) -> String {
    format!("{GATE_REASON_PREFIX}: {} reached ({})", c.label, c.amount())
}

/// Decide which scopes pause and which running task turns get interrupted.
/// `running` = (idea, task) of task turns in flight. Only agent turns are ever interrupted —
/// merges and gates spend no tokens and are left alone.
pub fn plan(checks: &[Check], snap: &SpendSnapshot, running: &[(String, String)]) -> PausePlan {
    let mut p = PausePlan::default();
    for c in checks.iter().filter(|c| c.level == CheckLevel::Exceeded) {
        match &c.scope {
            Scope::Day { .. } | Scope::RateWindow { .. } => {
                p.global.get_or_insert_with(|| reason(c));
            }
            Scope::Feature { idea } => {
                p.ideas.insert(idea.clone());
            }
            Scope::AutopilotRun { .. } => {
                if let Some(run) = &snap.run {
                    p.ideas.extend(run.ideas.iter().cloned());
                }
                p.stop_autopilot.get_or_insert_with(|| reason(c));
            }
        }
    }
    if let Some(g) = &p.global {
        p.stop_autopilot.get_or_insert_with(|| g.clone());
    }
    p.interrupt = running.iter().filter(|(idea, _)| p.blocks(idea)).cloned().collect();
    p
}

/// Headroom for "Resume once": continue from the current spend for `pct` % of the cap more.
pub fn resume_once_extra(c: &Check, pct: u8) -> i64 {
    (c.spent - c.cap).max(0) + (c.cap as i128 * pct as i128 / 100).max(1) as i64
}

// ------------------------------------------------------------------ estimates

/// Spend of past completed features.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct History {
    /// Role dir → spend of each finished task of that role.
    pub per_role: BTreeMap<String, Vec<i64>>,
    /// Whole-feature spend (incl. drafting/critique) of each completed feature.
    pub feature_totals: Vec<i64>,
}

/// Build the history from the per-thread rows. `completed` = idea → its task ids, for ideas
/// whose tasks all finished (Done).
pub fn history(rows: &[ThreadUsage], completed: &HashMap<String, HashSet<String>>, count_cached: bool) -> History {
    let mut tasks: BTreeMap<(String, String), (String, i64)> = BTreeMap::new();
    let mut features: BTreeMap<String, i64> = BTreeMap::new();
    for r in rows {
        let Some(idea) = &r.idea_id else { continue };
        let Some(task_ids) = completed.get(idea) else { continue };
        let s = spend_of(&r.tokens, count_cached);
        *features.entry(idea.clone()).or_default() += s;
        if let Some(t) = r.task_id.as_ref().filter(|t| task_ids.contains(*t)) {
            let e = tasks.entry((idea.clone(), t.clone())).or_insert_with(|| (r.role.clone(), 0));
            e.1 += s;
        }
    }
    let mut per_role: BTreeMap<String, Vec<i64>> = BTreeMap::new();
    for ((_, _), (role, s)) in tasks {
        per_role.entry(role).or_default().push(s);
    }
    History { per_role, feature_totals: features.into_values().collect() }
}

pub fn median(v: &[i64]) -> Option<i64> {
    if v.is_empty() {
        return None;
    }
    let mut s = v.to_vec();
    s.sort_unstable();
    let n = s.len();
    Some(if n % 2 == 1 { s[n / 2] } else { (s[n / 2 - 1] + s[n / 2]) / 2 })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Estimate {
    pub tokens: i64,
    pub samples: usize,
    pub basis: String,
}

/// Σ over the blueprint's tasks of the median spend of past tasks of the same role (falling
/// back to the median over all roles). `None` = no history yet.
pub fn estimate_feature(h: &History, task_roles: &[String]) -> Option<Estimate> {
    let all: Vec<i64> = h.per_role.values().flatten().copied().collect();
    let overall = median(&all)?;
    if task_roles.is_empty() {
        return None;
    }
    let mut tokens = 0i64;
    let mut fallback = 0usize;
    for r in task_roles {
        match h.per_role.get(r).and_then(|v| median(v)) {
            Some(m) => tokens += m,
            None => {
                tokens += overall;
                fallback += 1;
            }
        }
    }
    let mut basis = format!("median of {} past task(s) per role × {} task(s)", all.len(), task_roles.len());
    if fallback > 0 {
        basis.push_str(&format!(" ({fallback} role(s) without history use the overall median)"));
    }
    Some(Estimate { tokens, samples: all.len(), basis })
}

/// Median completed-feature spend × queued backlog items. `None` = no history (or nothing queued).
pub fn estimate_run(h: &History, queued: usize) -> Option<Estimate> {
    let m = median(&h.feature_totals)?;
    if queued == 0 {
        return None;
    }
    Some(Estimate {
        tokens: m.saturating_mul(queued as i64),
        samples: h.feature_totals.len(),
        basis: format!("median of {} completed feature(s) × {queued} queued item(s)", h.feature_totals.len()),
    })
}

// ------------------------------------------------------------------ runtime state

/// A scope paused by the budget (shown in the banner).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PausedScope {
    pub check: Check,
    pub since_ms: i64,
}

/// What changed in one [`BudgetRuntime::apply`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Transitions {
    /// Crossed the warning threshold (first time for this scope instance).
    pub warned: Vec<Check>,
    /// Newly exceeded → paused.
    pub paused: Vec<Check>,
    /// No longer exceeded (cap raised, resumed, new day / window / run).
    pub resumed: Vec<PausedScope>,
    /// Ideas newly blocked by this plan (their pending tasks get marked paused).
    pub newly_blocked: BTreeSet<String>,
    pub global_started: bool,
    pub global_ended: bool,
}

#[derive(Default)]
struct RuntimeState {
    warned: HashSet<String>,
    paused: BTreeMap<String, PausedScope>,
    allowances: HashMap<String, Allowance>,
    plan: PausePlan,
    checks: Vec<Check>,
    cancels: HashMap<String, watch::Sender<bool>>,
    project: Option<(Instant, Option<BudgetOverride>, Option<String>)>,
}

/// In-memory budget state of one open project (pauses, warnings, allowances, per-idea cancel).
#[derive(Default)]
pub struct BudgetRuntime {
    /// Poked on every token-usage update (the enforcer re-evaluates).
    pub usage_changed: Notify,
    state: Mutex<RuntimeState>,
}

impl BudgetRuntime {
    /// Cancel receiver for task turns of `idea`: fires on [`Self::interrupt_idea`] and
    /// [`Self::interrupt_all_ideas`]. Every send bumps the version (`true` is never reset), so
    /// receivers that only act on `changed()` never miss an interrupt.
    pub fn cancel_rx(&self, idea: &str) -> watch::Receiver<bool> {
        let mut st = self.state.lock();
        st.cancels.entry(idea.to_owned()).or_insert_with(|| watch::channel(false).0).subscribe()
    }

    pub fn interrupt_idea(&self, idea: &str) {
        if let Some(tx) = self.state.lock().cancels.get(idea) {
            tx.send_replace(true);
        }
    }

    pub fn interrupt_all_ideas(&self) {
        for tx in self.state.lock().cancels.values() {
            tx.send_replace(true);
        }
    }

    /// New task turns of `idea` must not start (and an interrupted one is paused, not retried).
    pub fn blocks_idea(&self, idea: &str) -> bool {
        self.state.lock().plan.blocks(idea)
    }

    /// Why the autopilot must not launch new items, if it must not.
    /// Serialize the last, nonblocking SQLite admission with a plan change.
    /// Never hold this guard around an await or while waiting for another worker.
    pub(crate) fn admit(&self, idea: &str, claim: impl FnOnce() -> anyhow::Result<bool>) -> anyhow::Result<bool> {
        let state = self.state.lock();
        if state.plan.blocks(idea) { return Ok(false); }
        let result = claim();
        drop(state);
        result
    }

    pub fn autopilot_block(&self) -> Option<String> {
        self.state.lock().plan.stop_autopilot.clone()
    }

    pub fn global_reason(&self) -> Option<String> {
        self.state.lock().plan.global.clone()
    }

    pub fn paused(&self) -> Vec<PausedScope> {
        self.state.lock().paused.values().cloned().collect()
    }

    pub fn checks(&self) -> Vec<Check> {
        self.state.lock().checks.clone()
    }

    pub fn allowance(&self, key: &str) -> Option<Allowance> {
        self.state.lock().allowances.get(key).copied()
    }

    pub fn allowances(&self) -> HashMap<String, Allowance> {
        self.state.lock().allowances.clone()
    }

    pub fn grant(&self, key: &str, a: Allowance) {
        self.state.lock().allowances.insert(key.to_owned(), a);
    }

    /// The project's `[budget]` override, re-read at most every `ttl`.
    pub fn project_override(&self, root: &Path, ttl: Duration) -> (Option<BudgetOverride>, Option<String>) {
        let mut st = self.state.lock();
        if let Some((at, ov, err)) = &st.project {
            if at.elapsed() < ttl {
                return (ov.clone(), err.clone());
            }
        }
        let (ov, err) = match load_override(root) {
            Ok(o) => (o, None),
            Err(e) => (None, Some(format!("{e:#}"))),
        };
        st.project = Some((Instant::now(), ov.clone(), err.clone()));
        (ov, err)
    }

    pub fn forget_project_override(&self) {
        self.state.lock().project = None;
    }

    /// Store the evaluation + plan and report what changed.
    pub fn apply(&self, checks: Vec<Check>, plan: PausePlan, now: i64) -> Transitions {
        let mut st = self.state.lock();
        let mut tr = Transitions::default();
        for c in &checks {
            if c.ignored {
                continue;
            }
            let key = c.scope.key();
            if c.level >= CheckLevel::Warn && st.warned.insert(key.clone()) && c.level == CheckLevel::Warn {
                tr.warned.push(c.clone());
            }
        }
        let exceeded: BTreeMap<String, &Check> = checks.iter().filter(|c| c.level == CheckLevel::Exceeded).map(|c| (c.scope.key(), c)).collect();
        let gone: Vec<String> = st.paused.keys().filter(|k| !exceeded.contains_key(*k)).cloned().collect();
        for k in gone {
            if let Some(p) = st.paused.remove(&k) {
                tr.resumed.push(p);
            }
        }
        for (k, c) in &exceeded {
            match st.paused.get_mut(k) {
                Some(p) => p.check = (*c).clone(),
                None => {
                    tr.paused.push((*c).clone());
                    st.paused.insert(k.clone(), PausedScope { check: (*c).clone(), since_ms: now });
                }
            }
        }
        let was_global = st.plan.global.is_some();
        tr.global_started = !was_global && plan.global.is_some();
        tr.global_ended = was_global && plan.global.is_none();
        if plan.global.is_none() {
            tr.newly_blocked = plan.ideas.iter().filter(|i| !st.plan.blocks(i)).cloned().collect();
        }
        // Forget warnings / allowances of scope instances that no longer exist (yesterday, an
        // older run or window, finished features) so the maps stay small.
        let live: HashSet<String> = checks.iter().map(|c| c.scope.key()).collect();
        st.warned.retain(|k| live.contains(k));
        st.allowances.retain(|k, _| live.contains(k));
        st.plan = plan;
        st.checks = checks;
        tr
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::protocol::{RateLimitWindow, TokenUsageBreakdown};

    fn tok(input: i64, cached: i64, output: i64) -> Tokens {
        Tokens { input, cached_input: cached, output, reasoning: 0, total: input + output }
    }

    fn cfg() -> BudgetConfig {
        BudgetConfig { feature_cap: Some(1000), daily_cap: Some(5000), autopilot_run_cap: Some(3000), rate_limit_stop_pct: Some(90), ..Default::default() }
    }

    fn snap() -> SpendSnapshot {
        SpendSnapshot {
            features: vec![
                FeatureSpend { idea: "a".into(), title: "Grapple".into(), spent: 500 },
                FeatureSpend { idea: "b".into(), title: "Boss".into(), spent: 850 },
            ],
            day_start_ms: 1_000,
            day: 2_000,
            run: Some(RunSpend { started_ms: 2_000, spent: 100, ideas: ["b".to_string(), "c".to_string()].into() }),
            windows: vec![WindowUse { label: "5 h window".into(), used_pct: 40, resets_at: Some(9_999) }],
        }
    }

    fn by_key(checks: &[Check], key: &str) -> Check {
        checks.iter().find(|c| c.scope.key() == key).cloned().unwrap_or_else(|| panic!("no {key} in {checks:?}"))
    }

    #[test]
    fn spend_excludes_cached_input_by_default() {
        let t = tok(1000, 800, 50);
        assert_eq!(spend_of(&t, false), 250);
        assert_eq!(spend_of(&t, true), 1050);
        let c = BudgetConfig::default();
        assert_eq!(c.spend(&t), 250);
        assert!(!c.any_enabled());
        assert!(cfg().any_enabled());
    }

    #[test]
    fn evaluates_every_scope_with_thresholds() {
        let checks = evaluate(&cfg(), &snap(), &HashMap::new());
        assert_eq!(checks.len(), 5);
        assert_eq!(by_key(&checks, "feature:a").level, CheckLevel::Ok); // 50 %
        assert_eq!(by_key(&checks, "feature:b").level, CheckLevel::Warn); // 85 % ≥ 80 %
        assert_eq!(by_key(&checks, "day:1000").level, CheckLevel::Ok);
        assert_eq!(by_key(&checks, "run:2000").level, CheckLevel::Ok);
        let w = by_key(&checks, "rate:5 h window:9999");
        assert_eq!((w.level, w.unit, w.spent, w.cap), (CheckLevel::Ok, Unit::Percent, 40, 90));

        // exactly at the cap counts as exceeded; warn threshold is configurable
        let mut s = snap();
        s.features[0].spent = 1000;
        s.windows[0].used_pct = 72;
        let checks = evaluate(&BudgetConfig { warn_pct: 90, ..cfg() }, &s, &HashMap::new());
        assert_eq!(by_key(&checks, "feature:a").level, CheckLevel::Exceeded);
        assert_eq!(by_key(&checks, "feature:b").level, CheckLevel::Ok); // 85 % < 90 %
        assert_eq!(by_key(&checks, "rate:5 h window:9999").level, CheckLevel::Ok); // 72 < 81
        assert_eq!(by_key(&checks, "feature:a").amount(), "1.0k of 1.0k tokens");

        // unset caps produce no checks; no autopilot session → no run check
        let only_day = BudgetConfig { daily_cap: Some(10), ..Default::default() };
        let checks = evaluate(&only_day, &SpendSnapshot { run: None, ..snap() }, &HashMap::new());
        assert_eq!(checks.len(), 1);
        assert_eq!(checks[0].level, CheckLevel::Exceeded);
        let checks = evaluate(&BudgetConfig { autopilot_run_cap: Some(10), ..Default::default() }, &SpendSnapshot { run: None, ..snap() }, &HashMap::new());
        assert!(checks.is_empty());
    }

    #[test]
    fn cached_token_setting_changes_the_verdict() {
        // same raw usage: 900 cached input of 1000 + 100 output
        let t = tok(1000, 900, 100);
        let mut s = SpendSnapshot::default();
        for cc in [false, true] {
            s.day = spend_of(&t, cc);
            let c = BudgetConfig { daily_cap: Some(1000), count_cached_input: cc, ..Default::default() };
            let lvl = evaluate(&c, &s, &HashMap::new())[0].level;
            assert_eq!(lvl, if cc { CheckLevel::Exceeded } else { CheckLevel::Ok }, "count_cached_input={cc}");
        }
    }

    #[test]
    fn allowances_extend_or_ignore_one_scope_instance() {
        let mut s = snap();
        s.features[0].spent = 1100;
        let first = evaluate(&cfg(), &s, &HashMap::new());
        let a = by_key(&first, "feature:a");
        assert_eq!(a.level, CheckLevel::Exceeded);
        // Resume once: +20 % of the cap from the current spend
        let extra = resume_once_extra(&a, 20);
        assert_eq!(extra, 100 + 200);
        let mut allow = HashMap::from([("feature:a".to_string(), Allowance::Extra(extra))]);
        let c = by_key(&evaluate(&cfg(), &s, &allow), "feature:a");
        assert_eq!((c.level, c.effective_cap, c.cap), (CheckLevel::Warn, 1300, 1000)); // 1100/1300 = 85 %
        s.features[0].spent = 1300;
        assert_eq!(by_key(&evaluate(&cfg(), &s, &allow), "feature:a").level, CheckLevel::Exceeded);
        // Resume: shown but not enforced
        allow.insert("feature:a".into(), Allowance::Ignore);
        let c = by_key(&evaluate(&cfg(), &s, &allow), "feature:a");
        assert!(c.ignored);
        assert_eq!(c.level, CheckLevel::Ok);
    }

    #[test]
    fn pause_plan_interrupts_only_the_affected_scope() {
        let running = vec![("a".to_string(), "sys".to_string()), ("b".to_string(), "ui".to_string()), ("c".to_string(), "qa".to_string()), ("d".to_string(), "fx".to_string())];
        // nothing exceeded → nothing
        let p = plan(&evaluate(&cfg(), &snap(), &HashMap::new()), &snap(), &running);
        assert_eq!(p, PausePlan::default());

        // feature cap of "b" → only b's turns; autopilot keeps launching
        let mut s = snap();
        s.features[1].spent = 1000;
        let p = plan(&evaluate(&cfg(), &s, &HashMap::new()), &s, &running);
        assert_eq!(p.ideas, ["b".to_string()].into());
        assert_eq!(p.interrupt, vec![("b".to_string(), "ui".to_string())]);
        assert!(p.global.is_none() && p.stop_autopilot.is_none());
        assert!(p.blocks("b") && !p.blocks("a"));

        // autopilot run cap → the run's ideas (b, c) + autopilot stops
        let mut s = snap();
        s.run.as_mut().unwrap().spent = 3000;
        let p = plan(&evaluate(&cfg(), &s, &HashMap::new()), &s, &running);
        assert_eq!(p.interrupt, vec![("b".to_string(), "ui".to_string()), ("c".to_string(), "qa".to_string())]);
        assert!(p.stop_autopilot.as_deref().unwrap().contains("this autopilot run"));
        assert!(p.global.is_none());

        // daily cap → everything, global gate pause
        let mut s = snap();
        s.day = 5000;
        let p = plan(&evaluate(&cfg(), &s, &HashMap::new()), &s, &running);
        assert_eq!(p.interrupt.len(), 4);
        assert!(p.global.as_deref().unwrap().starts_with(GATE_REASON_PREFIX));
        assert!(p.stop_autopilot.is_some());
        assert!(p.blocks("zzz"));

        // rate-limit threshold → global too
        let mut s = snap();
        s.windows[0].used_pct = 95;
        let p = plan(&evaluate(&cfg(), &s, &HashMap::new()), &s, &running);
        assert!(p.global.as_deref().unwrap().contains("rate limit"));
        assert_eq!(p.interrupt.len(), 4);
    }

    #[test]
    fn runtime_warns_once_pauses_and_resumes() {
        let rt = BudgetRuntime::default();
        let mut s = snap(); // b at 85 % → warn
        let checks = evaluate(&cfg(), &s, &rt.allowances());
        let tr = rt.apply(checks.clone(), plan(&checks, &s, &[]), 10);
        assert_eq!(tr.warned.len(), 1);
        assert_eq!(tr.warned[0].scope.key(), "feature:b");
        assert!(tr.paused.is_empty());
        // same state again → no repeated warning
        let tr = rt.apply(checks.clone(), plan(&checks, &s, &[]), 11);
        assert!(tr.warned.is_empty());

        // b exceeds → paused + newly blocked; no warning toast for the jump
        s.features[1].spent = 1200;
        let checks = evaluate(&cfg(), &s, &rt.allowances());
        let tr = rt.apply(checks.clone(), plan(&checks, &s, &[]), 12);
        assert_eq!(tr.paused.len(), 1);
        assert_eq!(tr.newly_blocked, ["b".to_string()].into());
        assert!(rt.blocks_idea("b") && !rt.blocks_idea("a"));
        assert_eq!(rt.paused().len(), 1);
        assert_eq!(rt.paused()[0].since_ms, 12);

        // Resume once → no longer exceeded → resumed
        let p = rt.paused()[0].check.clone();
        rt.grant(&p.scope.key(), Allowance::Extra(resume_once_extra(&p, 20)));
        let checks = evaluate(&cfg(), &s, &rt.allowances());
        let tr = rt.apply(checks.clone(), plan(&checks, &s, &[]), 13);
        assert_eq!(tr.resumed.len(), 1);
        assert!(!rt.blocks_idea("b"));
        assert!(rt.paused().is_empty());

        // a finished feature's allowance is forgotten
        s.features.retain(|f| f.idea != "b");
        let checks = evaluate(&cfg(), &s, &rt.allowances());
        rt.apply(checks.clone(), plan(&checks, &s, &[]), 14);
        assert!(rt.allowance("feature:b").is_none());
    }

    #[test]
    fn global_pause_transitions() {
        let rt = BudgetRuntime::default();
        let mut s = snap();
        s.day = 6000;
        let checks = evaluate(&cfg(), &s, &rt.allowances());
        let tr = rt.apply(checks.clone(), plan(&checks, &s, &[]), 1);
        assert!(tr.global_started && !tr.global_ended);
        assert!(rt.global_reason().is_some());
        assert!(rt.autopilot_block().is_some());
        assert!(rt.blocks_idea("anything"));
        rt.grant(&Scope::Day { start_ms: s.day_start_ms }.key(), Allowance::Ignore);
        let checks = evaluate(&cfg(), &s, &rt.allowances());
        let tr = rt.apply(checks.clone(), plan(&checks, &s, &[]), 2);
        assert!(tr.global_ended && !tr.global_started);
        assert_eq!(tr.resumed.len(), 1);
        assert!(rt.autopilot_block().is_none());
    }

    #[test]
    fn day_rollover_at_local_midnight() {
        // UTC-5 (fixed, no DST): local midnight of 2026-03-10 = 05:00 UTC.
        let tz = jiff::tz::TimeZone::fixed(jiff::tz::offset(-5));
        let midnight: i64 = "2026-03-10T05:00:00Z".parse::<jiff::Timestamp>().unwrap().as_millisecond();
        let before = midnight - 1_000; // 23:59:59 local on the 9th
        let after = midnight + 1_000;
        assert_eq!(day_start_ms(before, &tz), midnight - 86_400_000);
        assert_eq!(day_start_ms(after, &tz), midnight);
        assert_eq!(day_start_ms(midnight, &tz), midnight);
        assert_eq!(next_day_start_ms(before, &tz), midnight);
        assert_eq!(next_day_start_ms(after, &tz), midnight + 86_400_000);
        // UTC midnight is *not* the boundary in this zone
        let utc_midnight: i64 = "2026-03-10T00:00:00Z".parse::<jiff::Timestamp>().unwrap().as_millisecond();
        assert_eq!(day_start_ms(utc_midnight, &tz), midnight - 86_400_000);

        // A paused day scope resumes when the day rolls over (new scope key, nothing spent yet),
        // and "Resume" granted yesterday does not carry over.
        let rt = BudgetRuntime::default();
        let c = BudgetConfig { daily_cap: Some(100), ..Default::default() };
        let yesterday = SpendSnapshot { day_start_ms: day_start_ms(before, &tz), day: 150, ..Default::default() };
        let checks = evaluate(&c, &yesterday, &rt.allowances());
        assert!(rt.apply(checks.clone(), plan(&checks, &yesterday, &[]), before).global_started);
        let today = SpendSnapshot { day_start_ms: day_start_ms(after, &tz), day: 0, ..Default::default() };
        let checks = evaluate(&c, &today, &rt.allowances());
        let tr = rt.apply(checks.clone(), plan(&checks, &today, &[]), after);
        assert!(tr.global_ended);
        assert_eq!(tr.resumed[0].check.scope, Scope::Day { start_ms: midnight - 86_400_000 });
        rt.grant(&Scope::Day { start_ms: today.day_start_ms }.key(), Allowance::Ignore);
        let tomorrow = SpendSnapshot { day_start_ms: midnight + 86_400_000, day: 500, ..Default::default() };
        let checks = evaluate(&c, &tomorrow, &rt.allowances());
        assert_eq!(checks[0].level, CheckLevel::Exceeded);
    }

    #[test]
    fn estimates_from_history() {
        let row = |idea: &str, task: Option<&str>, role: &str, uncached: i64| ThreadUsage {
            thread_id: format!("{idea}-{}-{role}-{uncached}", task.unwrap_or("-")),
            idea_id: Some(idea.into()),
            task_id: task.map(Into::into),
            role: role.into(),
            updated_ms: 0,
            tokens: tok(uncached + 1000, 1000, 0),
            idea_title: None,
            task_title: None,
        };
        let rows = vec![
            row("f1", None, "orchestrator", 50), // drafting: feature total only
            row("f1", Some("sys"), "unity-systems", 100),
            row("f1", Some("sys"), "unity-systems", 20), // handoff thread of the same task
            row("f1", Some("ui"), "2d-ui-design", 40),
            row("f2", Some("sys"), "unity-systems", 300),
            row("f2", Some("qa"), "qa-telemetry", 60),
            row("f3", Some("sys"), "unity-systems", 9999), // not completed → ignored
        ];
        let completed: HashMap<String, HashSet<String>> = HashMap::from([
            ("f1".to_string(), ["sys".to_string(), "ui".to_string()].into()),
            ("f2".to_string(), ["sys".to_string(), "qa".to_string()].into()),
        ]);
        let h = history(&rows, &completed, false);
        assert_eq!(h.per_role["unity-systems"], vec![120, 300]);
        assert_eq!(h.per_role["2d-ui-design"], vec![40]);
        let mut totals = h.feature_totals.clone();
        totals.sort();
        assert_eq!(totals, vec![210, 360]);
        assert_eq!(median(&[5, 1, 3]), Some(3));
        assert_eq!(median(&[4, 1, 3, 2]), Some(2));
        assert_eq!(median(&[]), None);

        // unity-systems median 210, ui 40, unknown role → overall median of [120,300,40,60] = 90
        let e = estimate_feature(&h, &["unity-systems".into(), "2d-ui-design".into(), "audio-sound".into()]).unwrap();
        assert_eq!(e.tokens, 210 + 40 + 90);
        assert_eq!(e.samples, 4);
        assert!(e.basis.contains("1 role(s) without history"));
        let r = estimate_run(&h, 3).unwrap();
        assert_eq!(r.tokens, 285 * 3);
        assert!(estimate_run(&h, 0).is_none());

        // no history yet
        let empty = history(&rows, &HashMap::new(), false);
        assert!(estimate_feature(&empty, &["unity-systems".into()]).is_none());
        assert!(estimate_run(&empty, 2).is_none());
    }

    #[test]
    fn ledger_records_deltas_and_sums_by_time_and_idea() {
        let db = Db::open_in_memory().unwrap();
        let u = |input: i64, cached: i64, output: i64| {
            let b = TokenUsageBreakdown { total_tokens: input + output, input_tokens: input, cached_input_tokens: cached, output_tokens: output, reasoning_output_tokens: 0 };
            ThreadTokenUsage { total: b.clone(), last: b, model_context_window: None }
        };
        let d = record_spend(&db, "t1", Some("a"), Some("sys"), Role::UnitySystems, &u(100, 60, 10)).unwrap();
        assert_eq!((d.input, d.cached_input, d.output), (100, 60, 10));
        let d = record_spend(&db, "t1", Some("a"), Some("sys"), Role::UnitySystems, &u(250, 160, 30)).unwrap();
        assert_eq!((d.input, d.cached_input, d.output), (150, 100, 20));
        // stale/out-of-order update: no negative delta, nothing appended
        let d = record_spend(&db, "t1", Some("a"), Some("sys"), Role::UnitySystems, &u(200, 100, 20)).unwrap();
        assert_eq!(d, Tokens::default());
        record_spend(&db, "t2", Some("b"), None, Role::Orchestrator, &u(40, 0, 5)).unwrap();
        record_spend(&db, "t3", None, None, Role::IdeationGeneralist, &u(7, 0, 3)).unwrap();
        // the dashboard row is still upserted
        assert_eq!(usage::threads(&db, None).unwrap().len(), 3);

        // excluded cached: a = (250-160)+30 = 120, b = 45, ideation = 10
        assert_eq!(spend_since(&db, 0, None, false).unwrap(), 175);
        assert_eq!(spend_since(&db, 0, None, true).unwrap(), 250 + 30 + 45 + 10);
        let only_a: BTreeSet<String> = ["a".to_string()].into();
        assert_eq!(spend_since(&db, 0, Some(&only_a), false).unwrap(), 120);
        assert_eq!(spend_since(&db, i64::MAX, None, false).unwrap(), 0);
        let f = feature_spend(&db, false).unwrap();
        assert_eq!(f["a"], 120);
        assert_eq!(f["b"], 45);
        assert!(!f.contains_key(""));
    }

    #[test]
    fn config_override_and_parsing() {
        let toml_text = "[capabilities.recast]\nenabled = true\n\n[budget]\ndaily_cap = 2000000\ncount_cached_input = true\nwarn_pct = 70\n";
        let ov = parse_override(toml_text).unwrap().unwrap();
        assert_eq!(ov.daily_cap, Some(2_000_000));
        assert!(ov.sets(CapField::Daily) && !ov.sets(CapField::Feature));
        let machine = BudgetConfig { feature_cap: Some(500_000), daily_cap: Some(1_000_000), ..Default::default() };
        let e = effective(&machine, Some(&ov));
        assert_eq!((e.feature_cap, e.daily_cap, e.count_cached_input, e.warn_pct), (Some(500_000), Some(2_000_000), true, 70));
        assert_eq!(effective(&machine, None), machine);
        assert!(parse_override("[capabilities]\n").unwrap().is_none());
        assert!(parse_override("[budget]\n").unwrap().is_none());
        assert!(parse_override("[budget]\ndaily_cap = \"lots\"\n").is_err());
        // a hand-edited 0 means "no cap"
        let z = effective(&machine, Some(&BudgetOverride { daily_cap: Some(0), ..Default::default() }));
        assert_eq!(z.daily_cap, None);

        assert_eq!(parse_tokens("500k"), Ok(Some(500_000)));
        assert_eq!(parse_tokens(" 1.5M "), Ok(Some(1_500_000)));
        assert_eq!(parse_tokens("2m"), Ok(Some(2_000_000)));
        assert_eq!(parse_tokens("1_000_000"), Ok(Some(1_000_000)));
        assert_eq!(parse_tokens("1,000"), Ok(Some(1000)));
        assert_eq!(parse_tokens(""), Ok(None));
        assert!(parse_tokens("abc").is_err());
        assert!(parse_tokens("-5k").is_err());
        assert!(parse_tokens("0").is_err());

        assert!(BudgetConfig::default().validate().is_ok());
        assert!(BudgetConfig { daily_cap: Some(0), ..Default::default() }.validate().is_err());
        assert!(BudgetConfig { rate_limit_stop_pct: Some(101), ..Default::default() }.validate().is_err());
        assert!(BudgetConfig { warn_pct: 100, ..Default::default() }.validate().is_err());
        // round-trips through the machine config file format
        let c = BudgetConfig { daily_cap: Some(3), rate_limit_stop_pct: Some(95), ..Default::default() };
        let back: BudgetConfig = toml::from_str(&toml::to_string(&c).unwrap()).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn rate_windows_from_snapshot() {
        let snap = RateLimitSnapshot {
            limit_id: None,
            limit_name: None,
            primary: Some(RateLimitWindow { used_percent: 120, window_duration_mins: Some(300), resets_at: Some(50) }),
            secondary: None,
        };
        assert_eq!(window_uses(&snap), vec![WindowUse { label: "5 h window".into(), used_pct: 100, resets_at: Some(50) }]);
    }

    #[test]
    fn cancel_receivers_see_every_interrupt() {
        let rt = BudgetRuntime::default();
        let mut a = rt.cancel_rx("a");
        let b = rt.cancel_rx("b");
        rt.interrupt_idea("a");
        assert!(a.has_changed().unwrap() && *a.borrow_and_update());
        assert!(!b.has_changed().unwrap());
        // second interrupt still bumps the version although the value stays `true`
        rt.interrupt_idea("a");
        assert!(a.has_changed().unwrap());
        rt.interrupt_all_ideas();
        assert!(b.has_changed().unwrap() && *b.borrow());
        rt.interrupt_idea("unknown"); // no receiver yet: no-op
    }
}
