//! Architecture + coverage merge gates (see [`crate::code_health::guardrails::gate`] and
//! [`crate::coverage::gate`]), "Generate missing tests" (a QA quick task) and measured coverage
//! runs (Unity batch mode with the Code Coverage package).
//!
//! Both gates read their rules from the user's project root, so a branch cannot relax them.

use super::*;
use crate::coverage::opencover::{self, Measured, Platform};

impl Studio {
    pub(super) fn guardrail_gates(&self, idea: &str, base: &str, report: &mut forge::MergeReport) {
        let Ok(integ) = self.worktrees.ensure_integration(idea) else { return };
        match crate::code_health::guardrails::gate::check(&self.paths.root, &integ.path, base) {
            Ok(Some(g)) => {
                let _ = self.db.meta_set(&format!("architecture-gate:{idea}"), &serde_json::to_string(&g).unwrap_or_default());
                if !g.introduced.is_empty() {
                    self.log(if g.blocking.is_empty() { Level::Warn } else { Level::Error }, "architecture", format!("{idea}: {}", g.summary()));
                }
                for v in &g.blocking {
                    report.gate_violations.push(format!("architecture [{}] {}:{} {}", v.rule, v.file, v.line, v.message));
                }
            }
            Ok(None) => {}
            Err(e) => self.log(Level::Warn, "architecture", format!("{idea}: architecture gate skipped: {e:#}")),
        }
        match crate::coverage::gate::check(&self.paths.root, &integ.path, base) {
            Ok(g) => {
                let _ = self.db.meta_set(&format!("coverage-gate:{idea}"), &serde_json::to_string(&g).unwrap_or_default());
                if !g.untested.is_empty() {
                    self.log(if g.blocking { Level::Error } else { Level::Warn }, "coverage", format!("{idea}: {}", g.summary()));
                }
                if g.blocking {
                    report.gate_violations.push(format!("coverage: new public type(s) without a test: {}", g.untested.join(", ")));
                }
            }
            Err(e) => self.log(Level::Warn, "coverage", format!("{idea}: coverage gate skipped: {e:#}")),
        }
    }

    /// "Generate missing tests": a QA quick task (its own worktree; the result is a diff you
    /// review and Apply like any Quick Edit). Must run inside the tokio runtime.
    pub fn start_tests_task(self: &Arc<Self>, types: Vec<String>, note: &str) -> Result<String> {
        let report = crate::coverage::analyze(&self.paths.root)?;
        let bp = crate::coverage::tasks::tests_blueprint(&report, &types, note)?;
        let prompt = crate::coverage::tasks::backlog_prompt(&types, note);
        let idea = self.start_quick_task(bp, &prompt, Some("coverage".into()))?;
        self.log(Level::Info, "coverage", format!("{idea}: QA is writing tests for {}", types.join(", ")));
        Ok(idea)
    }

    /// Measured line coverage: run the tests headless with Unity's Code Coverage package and
    /// return the merged OpenCover results. Unity cannot open a project twice, so the Editor must
    /// be closed for this project.
    pub async fn measure_coverage(&self, platforms: &[Platform]) -> Result<Measured> {
        let root = self.paths.root.clone();
        if !opencover::package_installed(&root) {
            bail!("add Unity's Code Coverage package ({}) first (Package Manager), then measure again", opencover::PACKAGE);
        }
        let bridge = UnityBridge::new(&root, self.cfg.read().unity.editor_path.clone());
        if bridge.is_online() {
            bail!("close the Unity Editor for this project first — Unity cannot open the same project twice (the run takes a few minutes and reopens nothing)");
        }
        let exe = bridge.unity_exe.clone().or_else(|| studio_proc::Tool::Unity.resolve(None)).context("Unity Editor not found; set its path in Settings")?;
        let files = crate::code_health::lints::collect_cs(&root);
        let disc = crate::coverage::discover::discover(&root, &files, crate::coverage::CoverageConfig::load(&root).include_editor);
        let assemblies = opencover::production_assemblies(&disc.types);
        let run = opencover::new_run_dir(&root, crate::db::now_ms());
        std::fs::create_dir_all(&run)?;
        for p in platforms {
            let args = opencover::measure_args(&root, *p, &run, &run.join(format!("{}-results.xml", p.arg())), &run.join(format!("{}.log", p.arg())), &assemblies);
            self.log(Level::Info, "coverage", format!("measuring {} line coverage (Unity batch mode)…", p.arg()));
            let status = tokio::time::timeout(Duration::from_secs(3600), studio_proc::tokio_command(&exe).args(&args).status())
                .await
                .map_err(|_| anyhow::anyhow!("the {} coverage run did not finish within an hour", p.arg()))??;
            // Unity exits 2 when tests fail — coverage is still written
            if !status.success() && status.code() != Some(2) {
                bail!("Unity exited with {status} during the {} run; see {}", p.arg(), run.join(format!("{}.log", p.arg())).display());
            }
        }
        let m = opencover::load(&root)?.context("the run finished but wrote no OpenCover results (is the Code Coverage package enabled?)")?;
        self.log(Level::Info, "coverage", format!("measured line coverage: {:.1}% ({} of {} lines)", m.pct(), m.lines_covered, m.lines_total));
        Ok(m)
    }
}
