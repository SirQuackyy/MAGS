//! Localization visual QA on the developer's project (Localization tab → Localization QA):
//! run a capture, read results, and turn issues into work — shorter translations for the
//! review queue, or quick tasks that widen elements / add fallback fonts.

use super::Studio;
use crate::blueprint;
use crate::events::Level;
use crate::l10n::{self, L10nSettings, Pending};
use crate::l10n_qa::{self, Issue, QaAction, QaRun, RunRequest};
use crate::roles::Role;
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{bail, Context, Result};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

static RUNNING: AtomicBool = AtomicBool::new(false);

/// A localization QA run is in progress (one at a time per app).
pub fn l10n_qa_running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

struct Guard;
impl Drop for Guard {
    fn drop(&mut self) {
        RUNNING.store(false, Ordering::SeqCst);
    }
}

impl Studio {
    fn l10n_qa_bridge(&self) -> (UnityBridge, CallOptions) {
        let cfg = self.config();
        let b = UnityBridge::new(&self.paths.root, cfg.unity.editor_path.clone());
        (b, CallOptions { timeout: Duration::from_secs(900), role: "studio".into(), allow_batch: cfg.unity.allow_batch })
    }

    /// Capture every UI screen × locale (Unity when the Editor is open, else the offline
    /// estimate), analyze, and write the run + `Docs/QA/l10n-visual-qa.md`.
    pub async fn l10n_qa_run(self: Arc<Self>, req: RunRequest) -> Result<QaRun> {
        if RUNNING.swap(true, Ordering::SeqCst) {
            bail!("a localization QA run is already in progress");
        }
        let _g = Guard;
        let (b, o) = self.l10n_qa_bridge();
        self.log(Level::Info, "l10n-qa", if b.is_online() && !req.offline { "capturing every screen × locale in Unity (Play Mode) …" } else { "offline localization QA (studio layout estimate) …" });
        let run = l10n_qa::run(&self.paths.root, &b, &o, &req).await?;
        let s = l10n_qa::summarize(&run);
        self.log(
            if s.errors > 0 { Level::Warn } else { Level::Info },
            "l10n-qa",
            format!("{} screen(s) × {} locale(s): {} error(s), {} warning(s) — {}", run.screens.len(), run.locales.len(), s.errors, s.warnings, l10n_qa::REPORT_MD),
        );
        self.toast("Localization QA finished", &format!("{} error(s), {} warning(s) — Localization tab", s.errors, s.warnings));
        Ok(run)
    }

    pub fn l10n_qa_latest(&self) -> Option<QaRun> {
        l10n_qa::latest_run(&self.paths.root)
    }

    pub fn l10n_qa_load(&self, id: &str) -> Result<QaRun> {
        l10n_qa::load_run(&self.paths.root, id)
    }

    /// Act on issues of a run. `Shorten` asks the 2D/UI agent (read-only structured turn) for
    /// shorter translations and queues them in the translation review; `Widen` / `FontFallback`
    /// start a Unity Systems quick task (review + Apply as usual). Returns a status line.
    pub async fn l10n_qa_act(self: Arc<Self>, run_id: &str, issue_ids: &[String], action: QaAction) -> Result<String> {
        let run = self.l10n_qa_load(run_id)?;
        let picked: Vec<&Issue> = run.issues.iter().filter(|i| issue_ids.is_empty() || issue_ids.contains(&i.id)).filter(|i| i.kind.actions().contains(&action)).collect();
        if picked.is_empty() {
            bail!("none of the selected issues can be fixed with “{}”", action.label());
        }
        match action {
            QaAction::Shorten => {
                let root = self.paths.root.clone();
                let tables = self.l10n_export().await.context("shortening needs the string tables (open the project in Unity or allow batch mode)")?;
                let targets = l10n_qa::shorten_targets(&picked, &tables);
                if targets.is_empty() {
                    bail!("the selected texts are not in the string tables (hard-coded or pseudo-locale) — widen the element instead");
                }
                let st = L10nSettings::load(&root);
                let glossary = std::fs::read_to_string(root.join(&st.glossary)).unwrap_or_default();
                let mut props = vec![];
                for chunk in targets.chunks(40) {
                    let prompt = l10n_qa::shorten_prompt(chunk, &glossary);
                    let outs = self.structured_turns(Role::UiDesign2d, "l10n-qa", &[prompt], l10n_qa::shorten_schema()).await?;
                    if let Some(out) = outs.first() {
                        props.extend(l10n_qa::shortened_proposals(out, chunk));
                    }
                }
                let n = props.len();
                let mut pending = Pending::load(&root);
                pending.merge(props);
                pending.save(&root)?;
                let msg = format!("{n} shorter translation(s) queued for review (Localization tab → Review)");
                self.log(Level::Info, "l10n-qa", &msg);
                Ok(msg)
            }
            QaAction::Widen | QaAction::FontFallback => {
                let prompt = if action == QaAction::Widen { l10n_qa::widen_prompt(&picked) } else { l10n_qa::font_fallback_prompt(&picked) };
                let mut bp = blueprint::quick_edit_blueprint(&prompt);
                bp.title = format!("Localization QA: {}", action.label().to_lowercase());
                let idea = self.start_quick_task(bp, &prompt, Some(format!("l10n-qa:{run_id}")))?;
                let msg = format!("{} — quick task {idea} started (review + Apply when it is ready)", action.label());
                self.log(Level::Info, "l10n-qa", &msg);
                Ok(msg)
            }
        }
    }

    /// The developer's own translation review entries this run created (for the UI chip).
    pub fn l10n_qa_pending_shortened(&self) -> usize {
        Pending::load(&self.paths.root).proposals.iter().filter(|p| p.origin == "visual-qa").count()
    }
}

/// Plain helper for UI code: pseudo-locale code.
pub const PSEUDO: &str = l10n::PSEUDO_LOCALE;
