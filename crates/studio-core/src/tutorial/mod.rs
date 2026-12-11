//! Tutorial / onboarding generator (Tutorial tab, MCP tool `tutorial_mechanics`).
//!
//! 1. **Mechanics** ([`mechanics`]): Input System actions (assets + code) and the gameplay code
//!    that reads them, ordered for teaching with the GDD.
//! 2. **Generate** ([`plan`]): a read-only Ideation & Generalist structured turn writes an
//!    onboarding plan — one mechanic per step, prompts with `{Action}` placeholders the game
//!    resolves to the player's real binding, triggers (action ×N / marker / signal / timer) —
//!    saved to `Design/tutorial/plan.json` and editable in the Tutorial tab.
//! 3. **Build**: installs the `tutorial` starter kit (TutorialRunner UI Toolkit overlay,
//!    TutorialStep/TutorialSequence ScriptableObjects, first-time-user-experience bootstrap,
//!    markers, completion via the save system) and regenerates the step assets; prompts are
//!    imported into the `Tutorial` string table when localization is configured.
//! 4. **Test with AI** ([`funnel`]): an AI playtest with a "brand-new player" persona (forced
//!    tutorial start), then a per-step funnel from the recording's TutorialRunner events plus
//!    the agent's findings; steps over the thresholds become backlog items. Human playtest
//!    recordings with tutorial events feed the same funnel.

pub mod funnel;
pub mod mechanics;
pub mod plan;

use crate::ai_playtest::{AiPlaytestOpts, AiPlaytestOutcome, AiReport};
use crate::capabilities::ProjectCapabilities;
use crate::engine::Studio;
use crate::events::Level;
use crate::unity::{CallOptions, UnityBridge};
use crate::Role;
use anyhow::{bail, Context, Result};
use funnel::{FunnelThresholds, Note, SessionFunnel, StepAggregate};
use mechanics::MechanicsReport;
use plan::{BuildReport, Issue, TutorialPlan};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

/// `[tutorial]` in `.gamedev-agent/project.toml`.
pub const SETTINGS_TABLE: &str = "tutorial";
/// Editor-only flag the runtime bootstrap checks on entering Play Mode: start the tutorial even
/// if it was completed (the AI test and "Force start on next Play").
pub const FORCE_FILE: &str = "Library/AgentBridge/tutorial-force-start";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TutorialSettings {
    /// A step is slow above `expected × slow_factor` seconds …
    pub slow_factor: f64,
    /// … and at least this many seconds.
    pub min_flag_seconds: f64,
    pub max_retries: u32,
    /// Extra persona text for the AI tester (e.g. "has never played a platformer").
    pub persona: String,
}

impl Default for TutorialSettings {
    fn default() -> Self {
        let t = FunnelThresholds::default();
        Self { slow_factor: t.slow_factor, min_flag_seconds: t.min_flag_seconds, max_retries: t.max_retries, persona: String::new() }
    }
}

impl TutorialSettings {
    pub fn load(root: &Path) -> Self {
        ProjectCapabilities::feature::<Self>(root, SETTINGS_TABLE)
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        ProjectCapabilities::set_feature(root, SETTINGS_TABLE, self)
    }

    pub fn thresholds(&self) -> FunnelThresholds {
        FunnelThresholds { slow_factor: self.slow_factor, min_flag_seconds: self.min_flag_seconds, max_retries: self.max_retries }
    }
}

/// The AI tester's persona section (appended to the AI playtester prompt).
pub fn tester_persona(plan: &TutorialPlan, extra: &str) -> String {
    let extra = if extra.trim().is_empty() { String::new() } else { format!("\n- About you: {}", extra.trim()) };
    format!(
        "## Persona: brand-new player (tutorial test)\n\
- You have never played this game and know nothing about its controls or goals. Learn ONLY from what the game shows on screen: tutorial prompts, HUD, signs.{extra}\n\
- The game starts with a {n}-step tutorial (a prompt box near the bottom of the screen). For each prompt: read it on the screenshot, do exactly what it says with the control it names \
(map on-screen key names to unity_play_step controls — Space → keyboard `space`, W/A/S/D → keyboard `w`/`a`/`s`/`d`, LMB → mouse `leftButton`, A / ✕ → gamepad `buttonSouth`), \
and continue when it changes. Do not skip the tutorial and do not use controls the game has not shown you yet.\n\
- If a prompt is unclear, hidden, names a control that does nothing, or you cannot find where to go, report it under `confusing` (with `atSec`) — that is the most valuable output of this run. \
If the screenshot shows no prompt box at all, read state `StudioTutorial:TutorialRunner.CurrentPrompt` once and report that the prompt was not visible.\n\
- Finish when the prompt box disappears after the last step (the tutorial is complete) or when you have been stuck on one step for many steps; then stop the session and answer.",
        n = plan.steps.len()
    )
}

/// AI report findings with times → funnel notes.
pub fn notes_from_report(r: &AiReport) -> Vec<Note> {
    let mut out = vec![];
    for f in &r.confusing {
        out.push(Note { at_sec: f.at_sec, kind: "confusing".into(), text: f.description.clone() });
    }
    for f in &r.soft_locks {
        out.push(Note { at_sec: f.at_sec, kind: "soft-lock".into(), text: f.description.clone() });
    }
    for f in &r.difficulty_spikes {
        out.push(Note { at_sec: f.at_sec, kind: "difficulty".into(), text: f.description.clone() });
    }
    for b in &r.bugs {
        out.push(Note { at_sec: b.at_sec, kind: "bug".into(), text: b.title.clone() });
    }
    out.retain(|n| n.at_sec >= 0.0 && !n.text.trim().is_empty());
    out
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GenerateOutcome {
    pub plan: TutorialPlan,
    pub issues: Vec<Issue>,
    pub mechanics: usize,
}

/// Result of [`Studio::tutorial_test_ai`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TutorialTestOutcome {
    /// `Tests/Playtests/<date>-ai/tutorial.md`.
    pub report_path: String,
    pub funnel: SessionFunnel,
    /// Backlog items filed for slow / stuck steps.
    pub items: Vec<i64>,
    pub ai: AiPlaytestOutcome,
}

/// Funnels of every recording with tutorial events, plus the per-step aggregate.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FunnelOverview {
    pub sessions: Vec<SessionFunnel>,
    pub aggregate: Vec<StepAggregate>,
}

static BUSY: AtomicBool = AtomicBool::new(false);

/// A tutorial job (generate / build / AI test) is running.
pub fn busy() -> bool {
    BUSY.load(Ordering::SeqCst)
}

struct BusyGuard;
impl BusyGuard {
    fn take() -> Result<Self> {
        if BUSY.swap(true, Ordering::SeqCst) {
            bail!("a tutorial job is already running");
        }
        Ok(Self)
    }
}
impl Drop for BusyGuard {
    fn drop(&mut self) {
        BUSY.store(false, Ordering::SeqCst);
    }
}

fn meta_actions(m: &MechanicsReport) -> Vec<String> {
    m.mechanics.iter().filter(|x| x.importance == "meta").map(|x| x.action.clone()).collect()
}

/// Write or remove [`FORCE_FILE`] (only when the bridge folder exists — i.e. Unity has opened the project).
pub fn set_force_start(root: &Path, on: bool) -> Result<()> {
    let p = root.join(FORCE_FILE);
    if on {
        let dir = p.parent().context("force-start path")?;
        if !dir.is_dir() {
            bail!("open the project in Unity once first (no Library/AgentBridge/ yet)");
        }
        std::fs::write(&p, format!("{{\"createdUtcMs\": {}}}\n", crate::db::now_ms()))?;
    } else if p.exists() {
        std::fs::remove_file(&p)?;
    }
    Ok(())
}

impl Studio {
    fn tutorial_bridge(&self, timeout_s: u64, batch: bool) -> (UnityBridge, CallOptions) {
        let cfg = self.config();
        let b = UnityBridge::new(&self.paths.root, cfg.unity.editor_path.clone());
        (b, CallOptions { timeout: Duration::from_secs(timeout_s), role: "studio".into(), allow_batch: batch && cfg.unity.allow_batch })
    }

    /// Mechanics found in the project (Input System actions + the code that reads them).
    pub fn tutorial_mechanics(&self) -> Result<MechanicsReport> {
        mechanics::discover(&self.paths.root)
    }

    pub fn tutorial_plan(&self) -> Option<TutorialPlan> {
        TutorialPlan::load(&self.paths.root)
    }

    /// Validate (normalizing ids, action names, clamps) and save an edited plan.
    pub fn tutorial_save_plan(&self, plan: &TutorialPlan) -> Result<(TutorialPlan, Vec<Issue>)> {
        let m = self.tutorial_mechanics()?;
        let (p, issues) = plan::validate(plan, &m.action_names(), &meta_actions(&m));
        p.save(&self.paths.root)?;
        Ok((p, issues))
    }

    /// Ask the Ideation & Generalist agent (read-only) for an onboarding plan and save it.
    pub async fn tutorial_generate(self: Arc<Self>, instructions: String) -> Result<GenerateOutcome> {
        let _g = BusyGuard::take()?;
        let root = self.paths.root.clone();
        let m = mechanics::discover(&root)?;
        if m.teachable().next().is_none() {
            bail!("no teachable mechanics found — add Input System actions (an .inputactions asset or the Core starter kit) first");
        }
        let current = TutorialPlan::load(&root);
        let prompt = plan::generator_prompt(&m, crate::ai_playtest::gdd_excerpt(&root).as_deref(), current.as_ref(), &instructions);
        self.log(Level::Info, "tutorial", format!("drafting an onboarding plan for {} mechanic(s)…", m.teachable().count()));
        let out = self.structured_turns(Role::IdeationGeneralist, "tutorial-plan", &[prompt], plan::plan_schema()).await?;
        let answer = out.into_iter().next().context("the agent returned no plan")?;
        let draft = plan::plan_from_answer(&answer, current.as_ref())?;
        let (p, issues) = plan::validate(&draft, &m.action_names(), &meta_actions(&m));
        p.save(&root)?;
        self.log(
            if plan::has_errors(&issues) { Level::Warn } else { Level::Info },
            "tutorial",
            format!("{} step(s) saved to {}{}", p.steps.len(), plan::PLAN_FILE, if issues.is_empty() { String::new() } else { format!(" — {} issue(s) to review", issues.len()) }),
        );
        Ok(GenerateOutcome { plan: p, issues, mechanics: m.mechanics.len() })
    }

    /// Install the runtime kit and regenerate the tutorial assets from the saved plan; then
    /// import the prompts into the `Tutorial` string table (localization configured) and let the
    /// open Editor import + compile.
    pub async fn tutorial_build(&self) -> Result<BuildReport> {
        let _g = BusyGuard::take()?;
        let root = self.paths.root.clone();
        let current = TutorialPlan::load(&root).context("generate or write a plan first (Tutorial tab)")?;
        let m = mechanics::discover(&root)?;
        let (p, mut report) = {
            let root = root.clone();
            let names = m.action_names();
            let meta = meta_actions(&m);
            tokio::task::spawn_blocking(move || plan::build(&root, &current, &names, &meta)).await??
        };
        let l10n = crate::l10n::L10nSettings::load(&root);
        if !l10n.locales.is_empty() {
            let (b, o) = self.tutorial_bridge(600, true);
            let args = json!({ "action": "import", "data": plan::localization_payload(&p, &l10n.source), "createLocales": true, "createCollections": true });
            report.localization = Some(match b.call("localization_tables", args, &o).await.and_then(|r| r.into_result()) {
                Ok(r) => format!("{} prompt(s) in the `{}` string table ({} added, {} updated) — run Localization › Translate missing for {}", p.steps.len(), plan::LOC_COLLECTION, r["added"], r["updated"], l10n.locales.join(", ")),
                Err(e) => format!("prompts not imported into the string tables: {e:#}"),
            });
        }
        let (b, o) = self.tutorial_bridge(300, false);
        if b.is_online() {
            match b.call("compile", json!({}), &o).await.and_then(|r| r.into_result()) {
                Ok(c) => {
                    let errors = c["errors"].as_array().map(Vec::len).unwrap_or(0);
                    if errors > 0 {
                        self.log(Level::Warn, "tutorial", format!("Unity reports {errors} compile error(s) after the build — see the Unity console"));
                    }
                }
                Err(e) => self.log(Level::Warn, "tutorial", format!("could not ask Unity to compile: {e:#}")),
            }
        }
        self.log(
            Level::Info,
            "tutorial",
            format!(
                "built {} step(s): {} file(s) written, {} unchanged, {} removed{}{}",
                p.steps.len(),
                report.written.len() + report.kit_written.len(),
                report.unchanged.len(),
                report.removed.len(),
                if report.kit_skipped_modified.is_empty() { String::new() } else { format!(" · {} edited kit file(s) left alone", report.kit_skipped_modified.len()) },
                report.localization.as_deref().map(|l| format!(" · {l}")).unwrap_or_default()
            ),
        );
        Ok(report)
    }

    /// Arm / disarm "start the tutorial on the next Play even if completed" (Editor only).
    pub fn tutorial_force_start(&self, on: bool) -> Result<()> {
        set_force_start(&self.paths.root, on)
    }

    pub fn tutorial_force_armed(&self) -> bool {
        self.paths.root.join(FORCE_FILE).is_file()
    }

    /// Funnels of every recording under Tests/Replays/ that contains tutorial events.
    pub fn tutorial_funnels(&self) -> FunnelOverview {
        let root = &self.paths.root;
        let Some(plan) = TutorialPlan::load(root) else { return FunnelOverview::default() };
        let th = TutorialSettings::load(root).thresholds();
        let mut sessions = vec![];
        for p in crate::playtest::list(root) {
            if p.rel_dir == crate::playtest::REPLAYS_DIR {
                continue;
            }
            if let Some(f) = funnel::recording_funnel(root, &p.rel_dir, &p.name, p.duration_s, &plan, &[], &th) {
                sessions.push(f);
            }
        }
        let aggregate = funnel::aggregate(&plan, &sessions);
        FunnelOverview { sessions, aggregate }
    }

    /// "Test with AI": an AI playtest as a brand-new player (tutorial force-started), then the
    /// per-step funnel → `tutorial.md` next to the AI report, slow/stuck steps → backlog.
    pub async fn tutorial_test_ai(self: Arc<Self>) -> Result<TutorialTestOutcome> {
        let root = self.paths.root.clone();
        let plan = TutorialPlan::load(&root).context("generate and Build a tutorial first (Tutorial tab)")?;
        if !root.join(plan::sequence_rel()).is_file() {
            bail!("Build the tutorial first (Tutorial tab › Build) — the game loads {}", plan::sequence_rel());
        }
        let settings = TutorialSettings::load(&root);
        let th = settings.thresholds();
        let _g = BusyGuard::take()?;
        set_force_start(&root, true)?;
        let goal = format!("Play the game's first-time tutorial \"{}\" from the start as a brand-new player and see whether every step can be understood and completed.", plan.title);
        let opts = AiPlaytestOpts { persona: Some(tester_persona(&plan, &settings.persona)), name_prefix: Some("tutorial".into()) };
        let run = self.clone().ai_playtest_opts(goal, opts).await;
        let _ = set_force_start(&root, false);
        let ai = run?;

        let notes = notes_from_report(&ai.report);
        let duration = (ai.meta.finished_ms - ai.meta.started_ms).max(0) as f64 / 1000.0;
        let rel_dir = ai.meta.replay_dir.clone().unwrap_or_default();
        let f = (!rel_dir.is_empty())
            .then(|| funnel::recording_funnel(&root, &rel_dir, &ai.meta.name, duration, &plan, &notes, &th))
            .flatten()
            .unwrap_or_else(|| funnel::session_funnel(&plan, &[], &ai.meta.name, &rel_dir, duration, &notes, &th));

        let report_dir = root.join(&ai.report_path).parent().map(Path::to_path_buf).unwrap_or_else(|| root.join(crate::ai_playtest::REPORTS_DIR));
        std::fs::create_dir_all(&report_dir)?;
        std::fs::write(report_dir.join("tutorial.md"), funnel::report_markdown(&plan, &f, &th))?;
        std::fs::write(report_dir.join("tutorial.json"), serde_json::to_string_pretty(&json!({ "plan": plan, "funnel": f }))?)?;
        let rel = report_dir.strip_prefix(&root).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();

        let recording = crate::playtest::list(&root).into_iter().find(|p| p.rel_dir == rel_dir);
        let shot_near = |t: f64| recording.as_ref().and_then(|p| p.nearest_shot(t).map(|s| root.join(p.shot_rel(s)))).filter(|p| p.is_file());
        let open = self.backlog().unwrap_or_default();
        let mut items = vec![];
        for d in funnel::backlog_drafts(&f, &plan, &open, &shot_near) {
            match self.enqueue(&d.prompt, &d.labels, &d.refs, d.priority) {
                Ok(id) => items.push(id),
                Err(e) => self.log(Level::Warn, "tutorial", format!("could not queue a tutorial issue: {e:#}")),
            }
        }
        let done = f.steps.iter().filter(|s| s.completed).count();
        let headline = if f.started {
            format!(
                "{done}/{} step(s) completed, {} flagged — {rel}/tutorial.md{}",
                f.steps.len(),
                f.flagged().count(),
                if items.is_empty() { String::new() } else { format!(" · {} backlog item(s)", items.len()) }
            )
        } else {
            format!("the tutorial did not start in the session (no TutorialRunner events — Build it, check the bridge is ≥ 0.7.0) — {rel}/tutorial.md")
        };
        self.log(if f.started { Level::Info } else { Level::Warn }, "tutorial", headline.clone());
        self.toast("Tutorial test finished", &headline);
        Ok(TutorialTestOutcome { report_path: format!("{rel}/tutorial.md"), funnel: f, items, ai })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ai_playtest::{AiBug, Finding};

    #[test]
    fn persona_and_notes() {
        let p = TutorialPlan { steps: vec![Default::default(); 4], ..Default::default() };
        let s = tester_persona(&p, "never played a platformer");
        assert!(s.contains("4-step tutorial"));
        assert!(s.contains("About you: never played a platformer"));
        assert!(s.contains("StudioTutorial:TutorialRunner.CurrentPrompt"));
        assert!(!tester_persona(&p, " ").contains("About you"));
        let r = AiReport {
            confusing: vec![Finding { description: "no prompt for double jump".into(), at_sec: 12.0 }, Finding { description: "x".into(), at_sec: -1.0 }],
            soft_locks: vec![Finding { description: "stuck at the ledge".into(), at_sec: 30.0 }],
            bugs: vec![AiBug { title: "falls through floor".into(), at_sec: 5.0, ..Default::default() }],
            ..Default::default()
        };
        let n = notes_from_report(&r);
        assert_eq!(n.iter().map(|x| (x.kind.as_str(), x.at_sec)).collect::<Vec<_>>(), vec![("confusing", 12.0), ("soft-lock", 30.0), ("bug", 5.0)]);
    }

    #[test]
    fn settings_round_trip_and_force_flag() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        std::fs::create_dir_all(root.join(".gamedev-agent")).unwrap();
        assert_eq!(TutorialSettings::load(root), TutorialSettings::default());
        let s = TutorialSettings { slow_factor: 3.0, persona: "kid".into(), ..Default::default() };
        s.save(root).unwrap();
        assert_eq!(TutorialSettings::load(root), s);
        assert_eq!(s.thresholds().limit(10), 30.0);
        assert!(set_force_start(root, true).is_err(), "needs Library/AgentBridge");
        std::fs::create_dir_all(root.join("Library/AgentBridge")).unwrap();
        set_force_start(root, true).unwrap();
        assert!(root.join(FORCE_FILE).is_file());
        set_force_start(root, false).unwrap();
        set_force_start(root, false).unwrap();
        assert!(!root.join(FORCE_FILE).exists());
    }
}
