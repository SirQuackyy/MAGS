//! Token budget enforcement — the engine side of [`crate::budget`].
//!
//! A background loop re-evaluates spend vs caps on every token-usage update (and every 5 s for
//! day rollover / config changes):
//!
//! * at `warn_pct` → one toast + log line per scope instance;
//! * at 100 % → the scope pauses: running **task** turns of the affected ideas get
//!   `turn/interrupt` (via per-idea cancel channels), those tasks and the idea's pending tasks
//!   are marked `paused` (not retried, no retry consumed), the scheduler starts nothing new for
//!   them, the autopilot launches nothing new, and day / rate-limit scopes also pause the global
//!   gate so no agent turn starts anywhere. Merges and gates spend no tokens and are never
//!   interrupted; ideation / drafting turns finish their current turn.
//! * "Raise cap" (Settings), "Resume once" (headroom) and "Resume" (ignore this scope instance)
//!   end the pause; a new local day / autopilot run / rate-limit window starts a fresh scope.

use super::*;
use crate::budget::{self, Allowance, BudgetConfig, BudgetOverride, Check, Estimate, PausedScope, SpendSnapshot, PAUSED_TASK_PREFIX};
use serde::Serialize;

/// Everything the UI shows about budgets.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetView {
    /// Caps in force (machine config + project overrides).
    pub effective: BudgetConfig,
    pub machine: BudgetConfig,
    pub project_override: Option<BudgetOverride>,
    pub override_error: Option<String>,
    pub checks: Vec<Check>,
    pub paused: Vec<PausedScope>,
    /// When the daily cap resets (next local midnight).
    pub day_resets_ms: i64,
    pub autopilot_block: Option<String>,
}

/// Estimate shown next to "Approve" / "Start autopilot".
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchEstimate {
    /// `None` = no history yet.
    pub estimate: Option<Estimate>,
    /// (cap label, tokens remaining) for every cap that applies to this launch.
    pub remaining: Vec<(String, i64)>,
    /// Set when the estimate exceeds the smallest remaining cap.
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BudgetResume {
    /// Continue with `resume_once_pct` % of the cap as headroom, then pause again.
    Once,
    /// Do not enforce this scope instance again (this feature / today / this run / this window).
    Always,
}

fn paused_task_key(idea: &str, task: &str) -> String {
    format!("{PAUSED_TASK_PREFIX}{idea}/{task}")
}

impl Studio {
    /// Turn control for task turns of `idea`: interruptible per idea by the budget (and by
    /// [`Studio::interrupt_all`]).
    pub(super) fn ctl_for(&self, sink: Sink, idea: &str) -> TurnControl {
        let mut c = self.ctl(sink);
        c.cancel = self.budget.cancel_rx(idea);
        c
    }

    /// (effective, machine, project override, override parse error).
    fn budget_config(&self) -> (BudgetConfig, BudgetConfig, Option<BudgetOverride>, Option<String>) {
        let machine = self.config().budget;
        let (ov, err) = self.budget.project_override(&self.paths.root, Duration::from_secs(5));
        (budget::effective(&machine, ov.as_ref()), machine, ov, err)
    }

    /// Ideas still spending tokens: drafting / awaiting approval, or approved with unfinished
    /// tasks (or in the merge queue). (id, title).
    fn budget_live_ideas(&self) -> Result<Vec<(String, String)>> {
        let executing = self.executing.lock().clone();
        let mut out = vec![];
        for i in self.db.ideas()? {
            let live = match i.gate {
                GateState::Drafting | GateState::Critiquing | GateState::Revising | GateState::AwaitingApproval => true,
                GateState::Approved => executing.contains(&i.id) || self.db.tasks(&i.id)?.iter().any(|(t, _, _)| !t.status.is_terminal()),
                GateState::Rejected => false,
            };
            if live {
                let title = i.blueprint.as_ref().map(|b| b.title.clone()).unwrap_or(i.title.clone());
                out.push((i.id, title));
            }
        }
        Ok(out)
    }

    /// Ideas the current autopilot session launched (and its start).
    fn budget_run_ideas(&self) -> Result<Option<(i64, BTreeSet<String>)>> {
        let Some(started) = self.autopilot.lock().session_started_ms else { return Ok(None) };
        let ideas = self
            .db
            .backlog_items()?
            .into_iter()
            .filter(|b| b.status == BacklogStatus::Running || b.started_ms.is_some_and(|s| s >= started))
            .filter_map(|b| b.idea_id)
            .collect();
        Ok(Some((started, ideas)))
    }

    fn budget_snapshot(&self, cfg: &BudgetConfig) -> Result<SpendSnapshot> {
        let now = crate::db::now_ms();
        let cc = cfg.count_cached_input;
        let day_start_ms = budget::day_start_ms(now, &jiff::tz::TimeZone::system());
        let mut snap = SpendSnapshot { day_start_ms, ..Default::default() };
        if cfg.feature_cap.is_some() {
            let spent = budget::feature_spend(&self.db, cc)?;
            snap.features = self
                .budget_live_ideas()?
                .into_iter()
                .map(|(idea, title)| budget::FeatureSpend { spent: spent.get(&idea).copied().unwrap_or(0), idea, title })
                .collect();
        }
        if cfg.daily_cap.is_some() {
            snap.day = budget::spend_since(&self.db, day_start_ms, None, cc)?;
        }
        if let Some((started_ms, ideas)) = self.budget_run_ideas()? {
            let spent = if cfg.autopilot_run_cap.is_some() { budget::spend_since(&self.db, started_ms, Some(&ideas), cc)? } else { 0 };
            snap.run = Some(budget::RunSpend { started_ms, spent, ideas });
        }
        if cfg.rate_limit_stop_pct.is_some() {
            let latest = self.gate.latest().or_else(|| crate::usage::load_rate_limits(&self.db).map(|r| r.snapshot));
            snap.windows = latest.as_ref().map(budget::window_uses).unwrap_or_default();
        }
        Ok(snap)
    }

    /// Background loop started with the other pollers.
    pub(super) async fn budget_enforcer(self: Arc<Self>) {
        let mut first = true;
        loop {
            if !first {
                tokio::select! {
                    _ = self.budget.usage_changed.notified() => {}
                    _ = tokio::time::sleep(Duration::from_secs(5)) => {}
                }
            }
            if let Err(e) = self.budget_tick(first) {
                self.log(Level::Debug, "budget", format!("{e:#}"));
            }
            first = false;
            // coalesce bursts of usage notifications (one per model response)
            tokio::time::sleep(Duration::from_millis(750)).await;
        }
    }

    /// One evaluation. `force` also runs when no cap is configured (startup: restore tasks a
    /// previous session paused).
    pub(super) fn budget_tick(self: &Arc<Self>, force: bool) -> Result<()> {
        let (cfg, ..) = self.budget_config();
        if !force && !cfg.any_enabled() && self.budget.paused().is_empty() && self.budget.checks().is_empty() {
            return Ok(());
        }
        let now = crate::db::now_ms();
        let snap = self.budget_snapshot(&cfg)?;
        let checks = budget::evaluate(&cfg, &snap, &self.budget.allowances());
        let running: Vec<(String, String)> = self.running.lock().iter().cloned().collect();
        let plan = budget::plan(&checks, &snap, &running);
        let interrupt_ideas: BTreeSet<String> = plan.interrupt.iter().map(|(i, _)| i.clone()).collect();
        let global = plan.global.clone();
        let tr = self.budget.apply(checks, plan, now);

        for c in &tr.warned {
            let pct = (c.fraction() * 100.0).round() as i64;
            self.log(Level::Warn, "budget", format!("{} at {pct}% — {}", c.label, c.amount()));
            self.toast(&format!("Token budget at {pct}%"), &format!("{}: {}", c.label, c.amount()));
        }
        for c in &tr.paused {
            let why = budget::reason(c);
            self.log(Level::Warn, "budget", format!("{why} — pausing (Raise cap / Resume once / Resume in the banner)"));
            self.toast("Agents paused — token budget", &why);
        }
        for p in &tr.resumed {
            self.log(Level::Info, "budget", format!("{}: no longer over its cap — resuming", p.check.label));
        }

        // Global gate (day / rate-limit scopes). Re-asserted every tick: a timed rate-limit pause
        // that auto-opens must not let agents slip past the budget.
        match &global {
            Some(reason) => {
                if self.gate.status() == crate::resilience::GateStatus::Open {
                    self.gate.pause_manual(reason);
                    self.emit(StudioEvent::RateLimit { paused_until_ms: None, reason: reason.clone() });
                }
            }
            None => {
                if let crate::resilience::GateStatus::Paused { reason, .. } = self.gate.status() {
                    if reason.starts_with(budget::GATE_REASON_PREFIX) {
                        self.gate.resume_now();
                        self.emit(StudioEvent::RateLimit { paused_until_ms: Some(0), reason: "resumed".into() });
                    }
                }
            }
        }

        // Interrupt running task turns of blocked ideas (repeated each tick until they stop; a
        // turn that starts later ignores earlier interrupts).
        for idea in &interrupt_ideas {
            self.budget.interrupt_idea(idea);
        }
        // Pending tasks of newly blocked ideas → paused.
        let blocked: Vec<String> = if tr.global_started { self.budget_live_ideas()?.into_iter().map(|(i, _)| i).collect() } else { tr.newly_blocked.iter().cloned().collect() };
        for idea in blocked {
            for (t, _, _) in self.db.tasks(&idea)? {
                if matches!(t.status, TaskStatus::Pending | TaskStatus::Ready) {
                    self.budget_pause_task(&idea, &t.id);
                }
            }
        }
        self.budget_restore_tasks()?;
        Ok(())
    }

    /// Mark a task paused by the budget (remembered across restarts).
    pub(super) fn budget_pause_task(&self, idea: &str, task: &str) {
        let _ = self.db.set_task_status(idea, task, TaskStatus::Paused);
        let _ = self.db.meta_set(&paused_task_key(idea, task), &crate::db::now_ms().to_string());
        self.emit(StudioEvent::Task { idea: idea.into(), task: task.into(), status: TaskStatus::Paused });
        self.emit(StudioEvent::Lane {
            role: self.db.tasks(idea).ok().and_then(|ts| ts.into_iter().find(|(n, _, _)| n.id == task).map(|(n, _, _)| n.role)).unwrap_or(Role::Orchestrator),
            idea: Some(idea.into()),
            task: Some(task.into()),
            state: LaneState::Paused,
            detail: "paused (budget)".into(),
            tokens: None,
            context_pct: None,
        });
    }

    /// Requeue tasks the budget paused once their idea is no longer blocked.
    fn budget_restore_tasks(self: &Arc<Self>) -> Result<()> {
        let mut ideas = BTreeSet::new();
        for (k, _) in self.db.meta_prefixed(PAUSED_TASK_PREFIX)? {
            let Some((idea, task)) = k.trim_start_matches(PAUSED_TASK_PREFIX).split_once('/') else {
                self.db.meta_delete(&k)?;
                continue;
            };
            if self.budget.blocks_idea(idea) {
                continue;
            }
            if self.db.tasks(idea)?.iter().any(|(t, _, _)| t.id == task && t.status == TaskStatus::Paused) {
                self.db.set_task_status(idea, task, TaskStatus::Pending)?;
                self.emit(StudioEvent::Task { idea: idea.into(), task: task.into(), status: TaskStatus::Pending });
                ideas.insert(idea.to_owned());
            }
            self.db.meta_delete(&k)?;
        }
        if !ideas.is_empty() {
            self.log(Level::Info, "budget", format!("resumed paused tasks of {}", ideas.iter().cloned().collect::<Vec<_>>().join(", ")));
            for idea in ideas {
                if self.db.idea(&idea)?.is_some_and(|i| i.gate == GateState::Approved) && !self.executing.lock().contains(&idea) {
                    tokio::spawn(self.clone().execute(idea));
                }
            }
            self.wake.notify_waiters();
        }
        Ok(())
    }

    /// "Resume once" / "Resume" for one paused scope (`Scope::key`).
    pub fn budget_resume(self: &Arc<Self>, scope_key: &str, how: BudgetResume) -> Result<()> {
        let (cfg, ..) = self.budget_config();
        let check = self.budget.paused().into_iter().map(|p| p.check).chain(self.budget.checks()).find(|c| c.scope.key() == scope_key).context("that budget scope is no longer active")?;
        let a = match (how, &check.scope) {
            // a rate-limit window can't get "more percent": resume once = ignore this window
            (BudgetResume::Once, budget::Scope::RateWindow { .. }) | (BudgetResume::Always, _) => Allowance::Ignore,
            (BudgetResume::Once, _) => Allowance::Extra(budget::resume_once_extra(&check, cfg.resume_once_pct)),
        };
        self.budget.grant(scope_key, a);
        self.log(Level::Info, "budget", format!("{}: {}", check.label, match a {
            Allowance::Ignore => "resumed — not enforced again for this scope".to_owned(),
            Allowance::Extra(e) => format!("resumed once with {} tokens of headroom", crate::usage::fmt_tokens(e)),
        }));
        self.budget_tick(true)
    }

    /// The top-bar "Resume" also resumes budget pauses (once, so the guardrail stays armed).
    pub(super) fn budget_resume_all_once(self: &Arc<Self>) {
        for p in self.budget.paused() {
            let _ = self.budget_resume(&p.check.scope.key(), BudgetResume::Once);
        }
    }

    /// Re-read config / project overrides now (after Settings → Save).
    pub fn budget_refresh(self: &Arc<Self>) {
        self.budget.forget_project_override();
        if let Err(e) = self.budget_tick(true) {
            self.log(Level::Warn, "budget", format!("{e:#}"));
        }
    }

    pub fn budget_view(&self) -> BudgetView {
        let (effective, machine, project_override, override_error) = self.budget_config();
        BudgetView {
            effective,
            machine,
            project_override,
            override_error,
            checks: self.budget.checks(),
            paused: self.budget.paused(),
            day_resets_ms: budget::next_day_start_ms(crate::db::now_ms(), &jiff::tz::TimeZone::system()),
            autopilot_block: self.budget.autopilot_block(),
        }
    }

    /// Past completed features (all tasks done).
    fn budget_history(&self, count_cached: bool) -> Result<budget::History> {
        let mut completed: HashMap<String, HashSet<String>> = HashMap::new();
        for i in self.db.ideas()?.into_iter().filter(|i| i.gate == GateState::Approved) {
            let tasks = self.db.tasks(&i.id)?;
            if !tasks.is_empty() && tasks.iter().all(|(t, _, _)| t.status == TaskStatus::Done) {
                completed.insert(i.id.clone(), tasks.into_iter().map(|(t, _, _)| t.id).collect());
            }
        }
        Ok(budget::history(&crate::usage::threads(&self.db, None)?, &completed, count_cached))
    }

    fn finish_estimate(estimate: Option<Estimate>, remaining: Vec<(String, i64)>) -> LaunchEstimate {
        let warning = match (&estimate, remaining.iter().min_by_key(|(_, r)| *r)) {
            (Some(e), Some((label, r))) if e.tokens > *r => Some(format!(
                "the estimate (~{}) is more than the {label} left ({}) — agents will pause when it runs out",
                crate::usage::fmt_tokens(e.tokens),
                crate::usage::fmt_tokens((*r).max(0))
            )),
            _ => None,
        };
        LaunchEstimate { estimate, remaining, warning }
    }

    fn day_remaining(&self, cfg: &BudgetConfig) -> Result<Option<(String, i64)>> {
        let Some(cap) = cfg.daily_cap else { return Ok(None) };
        let start = budget::day_start_ms(crate::db::now_ms(), &jiff::tz::TimeZone::system());
        let spent = budget::spend_since(&self.db, start, None, cfg.count_cached_input)?;
        let extra = match self.budget.allowance(&budget::Scope::Day { start_ms: start }.key()) {
            Some(Allowance::Extra(e)) => e,
            _ => 0,
        };
        Ok(Some(("daily budget".into(), cap + extra - spent)))
    }

    /// Estimate for building an approved blueprint (shown at the Tier-1 gate).
    pub fn budget_feature_estimate(&self, idea: &str) -> Result<LaunchEstimate> {
        let (cfg, ..) = self.budget_config();
        let roles: Vec<String> = self.db.idea(idea)?.and_then(|i| i.blueprint).map(|bp| bp.tasks.iter().map(|t| t.role.dir().to_owned()).collect()).unwrap_or_default();
        let estimate = budget::estimate_feature(&self.budget_history(cfg.count_cached_input)?, &roles);
        let mut remaining = vec![];
        if let Some(cap) = cfg.feature_cap {
            let spent = budget::feature_spend(&self.db, cfg.count_cached_input)?.get(idea).copied().unwrap_or(0);
            remaining.push(("feature cap".to_owned(), cap - spent));
        }
        remaining.extend(self.day_remaining(&cfg)?);
        Ok(Self::finish_estimate(estimate, remaining))
    }

    /// Estimate for working through the queued backlog (shown next to "Start autopilot").
    pub fn budget_autopilot_estimate(&self) -> Result<LaunchEstimate> {
        let (cfg, ..) = self.budget_config();
        let queued = self.db.backlog_items()?.iter().filter(|b| b.status == BacklogStatus::Queued).count();
        let estimate = budget::estimate_run(&self.budget_history(cfg.count_cached_input)?, queued);
        let mut remaining = vec![];
        if let Some(cap) = cfg.autopilot_run_cap {
            let spent = match self.budget_run_ideas()? {
                Some((started, ideas)) => budget::spend_since(&self.db, started, Some(&ideas), cfg.count_cached_input)?,
                None => 0,
            };
            remaining.push(("autopilot run cap".to_owned(), cap - spent));
        }
        remaining.extend(self.day_remaining(&cfg)?);
        Ok(Self::finish_estimate(estimate, remaining))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::codex::protocol::{ThreadTokenUsage, TokenUsageBreakdown};

    fn usage(input: i64, output: i64) -> ThreadTokenUsage {
        let b = TokenUsageBreakdown { total_tokens: input + output, input_tokens: input, cached_input_tokens: 0, output_tokens: output, reasoning_output_tokens: 0 };
        ThreadTokenUsage { total: b.clone(), last: b, model_context_window: None }
    }

    async fn studio(budget: BudgetConfig) -> (tempfile::TempDir, crate::events::EventRx, Arc<Studio>) {
        let repo = crate::worktree::tests::init_repo();
        let (tx, rx) = crate::events::channel();
        let cfg = StudioConfig { budget, ..Default::default() };
        let s = Studio::open(repo.path(), cfg, tx).await.unwrap();
        (repo, rx, s)
    }

    fn approved_idea(s: &Studio, title: &str, task: &str, status: TaskStatus) -> String {
        let id = s.db.create_idea(title, "p", "Full-Feature", None).unwrap();
        s.db.set_gate(&id, GateState::Approved).unwrap();
        let node = crate::dag::TaskNode { id: task.into(), role: Role::UnitySystems, title: "Systems".into(), detail: String::new(), deps: vec![], consumes_assets: vec![], status, attempts: 0 };
        s.db.upsert_tasks(&id, &[node]).unwrap();
        id
    }

    #[tokio::test]
    async fn daily_cap_pauses_the_gate_and_resume_once_reopens_it() {
        let (_t, _rx, s) = studio(BudgetConfig { daily_cap: Some(1000), ..Default::default() }).await;
        budget::record_spend(&s.db, "th", None, None, Role::IdeationGeneralist, &usage(900, 200)).unwrap();
        s.budget_tick(true).unwrap();
        let v = s.budget_view();
        assert_eq!(v.paused.len(), 1, "{v:?}");
        match s.gate.status() {
            crate::resilience::GateStatus::Paused { reason, .. } => assert!(reason.starts_with(budget::GATE_REASON_PREFIX), "{reason}"),
            other => panic!("gate not paused: {other:?}"),
        }
        assert!(s.budget.blocks_idea("any") && s.budget.autopilot_block().is_some());
        // a rate-limit timed pause that auto-opened is re-asserted
        s.gate.resume_now();
        s.budget_tick(false).unwrap();
        assert!(matches!(s.gate.status(), crate::resilience::GateStatus::Paused { .. }));

        let key = v.paused[0].check.scope.key();
        s.budget_resume(&key, BudgetResume::Once).unwrap();
        assert_eq!(s.gate.status(), crate::resilience::GateStatus::Open);
        assert!(s.budget_view().paused.is_empty());
        // headroom = 100 over + 20 % of 1000 → cap in force 1300
        let c = s.budget_view().checks.into_iter().find(|c| c.scope.key() == key).unwrap();
        assert_eq!(c.effective_cap, 1300);
        // spending past the headroom pauses again
        budget::record_spend(&s.db, "th", None, None, Role::IdeationGeneralist, &usage(1200, 200)).unwrap();
        s.budget_tick(false).unwrap();
        assert_eq!(s.budget_view().paused.len(), 1);
        // a user pause is never lifted by the budget
        s.budget_resume(&key, BudgetResume::Always).unwrap();
        s.pause_all();
        s.budget_tick(true).unwrap();
        assert!(matches!(s.gate.status(), crate::resilience::GateStatus::Paused { reason, .. } if reason == "Paused by user"));
        s.shutdown().await;
    }

    #[tokio::test]
    async fn feature_cap_pauses_only_that_features_tasks_and_restores_them() {
        let (_t, _rx, s) = studio(BudgetConfig { feature_cap: Some(500), ..Default::default() }).await;
        // two approved ideas with pending tasks (inserted directly; no scheduler running)
        let a = approved_idea(&s, "Feature A", "sys", TaskStatus::Pending);
        let b = approved_idea(&s, "Feature B", "sys", TaskStatus::Pending);
        s.running.lock().insert((a.clone(), "other".into()));
        let mut rx_a = s.budget.cancel_rx(&a);
        let rx_b = s.budget.cancel_rx(&b);
        budget::record_spend(&s.db, "t-a", Some(&a), Some("sys"), Role::UnitySystems, &usage(450, 100)).unwrap();
        budget::record_spend(&s.db, "t-b", Some(&b), Some("sys"), Role::UnitySystems, &usage(100, 10)).unwrap();
        s.budget_tick(true).unwrap();

        assert!(s.budget.blocks_idea(&a) && !s.budget.blocks_idea(&b));
        assert_eq!(s.gate.status(), crate::resilience::GateStatus::Open, "feature caps never pause the global gate");
        assert!(rx_a.has_changed().unwrap() && *rx_a.borrow_and_update(), "running turn of idea-a interrupted");
        assert!(!rx_b.has_changed().unwrap());
        let status = |idea: &str| s.db.tasks(idea).unwrap()[0].0.status;
        assert_eq!(status(&a), TaskStatus::Paused);
        assert_eq!(status(&b), TaskStatus::Pending);
        assert_eq!(s.db.meta_prefixed(PAUSED_TASK_PREFIX).unwrap().len(), 1);
        let est = s.budget_feature_estimate(&a).unwrap();
        assert!(est.estimate.is_none(), "no completed features yet");
        assert_eq!(est.remaining, vec![("feature cap".to_string(), 500 - 550)]);

        s.executing.lock().insert(a.clone()); // keep the restore from spawning a real scheduler
        s.budget_resume(&format!("feature:{a}"), BudgetResume::Always).unwrap();
        assert!(!s.budget.blocks_idea(&a));
        assert_eq!(status(&a), TaskStatus::Pending, "restored");
        assert!(s.db.meta_prefixed(PAUSED_TASK_PREFIX).unwrap().is_empty());
        s.running.lock().clear();
        s.shutdown().await;
    }

    #[tokio::test]
    async fn no_caps_is_a_no_op_but_restores_leftover_pauses() {
        let (_t, _rx, s) = studio(BudgetConfig::default()).await;
        let x = approved_idea(&s, "X", "t", TaskStatus::Paused);
        s.db.meta_set(&paused_task_key(&x, "t"), "1").unwrap();
        s.budget_tick(false).unwrap(); // fast path: nothing configured, nothing paused in memory
        assert_eq!(s.db.tasks(&x).unwrap()[0].0.status, TaskStatus::Paused);
        s.executing.lock().insert(x.clone()); // keep the restore from spawning a real scheduler
        s.budget_tick(true).unwrap(); // startup pass restores what a previous session paused
        assert_eq!(s.db.tasks(&x).unwrap()[0].0.status, TaskStatus::Pending);
        assert!(s.budget_view().checks.is_empty());
        let est = s.budget_autopilot_estimate().unwrap();
        assert!(est.estimate.is_none() && est.remaining.is_empty() && est.warning.is_none());
        s.shutdown().await;
    }
}
