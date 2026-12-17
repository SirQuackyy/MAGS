//! Architecture + coverage merge gates (see [`crate::code_health::guardrails::gate`] and
//! [`crate::coverage::gate`]), "Generate missing tests" (a QA quick task) and measured coverage
//! runs (Unity batch mode with the Code Coverage package).
//!
//! Both gates read their rules from the user's project root, so a branch cannot relax them.

use super::*;
use crate::coverage::opencover::{self, Measured, Platform};

impl Studio {
    pub(super) fn guardrail_gates(&self, idea: &str, base: &str, report: &mut forge::MergeReport, integ:&crate::worktree::WorktreeInfo) -> (Option<usize>, Option<usize>) {
        let mut findings = (None, None);
        let branch = integ.branch.clone();
        match crate::code_health::guardrails::gate::check_integration(&self.paths.root, base, &branch) {
            Ok(Some(g)) => {
                findings.0 = Some(g.introduced.len());
                if g.inconclusive_symbols>0 {
                    self.log(Level::Warn,"architecture",format!("{idea} · {} symbol checks inconclusive. The original findings remain in effect.",g.inconclusive_symbols));
                }
                let _ = self.db.meta_set(&format!("architecture-gate:{idea}"), &serde_json::to_string(&g).unwrap_or_default());
                if !g.introduced.is_empty() {
                    self.log(if g.blocking.is_empty() { Level::Warn } else { Level::Error }, "architecture", format!("{idea}: {}", g.summary()));
                }
                for v in &g.blocking {
                    report.gate_violations.push(format!("architecture [{}] {}:{} {}", v.rule, v.file, v.line, v.message));
                }
            }
            Ok(None) => {}
            Err(e) => {
                let message = format!("architecture could not verify the integration snapshot: {e:#}");
                self.log(Level::Error, "architecture", format!("{idea}: {message}"));
                report.gate_violations.push(message);
            }
        }
        match crate::coverage::gate::check(&self.paths.root, &integ.path, base) {
            Ok(g) => {
                findings.1 = Some(g.untested.len());
                let _ = self.db.meta_set(&format!("coverage-gate:{idea}"), &serde_json::to_string(&g).unwrap_or_default());
                if !g.untested.is_empty() {
                    self.log(if g.blocking { Level::Error } else { Level::Warn }, "coverage", format!("{idea}: {}", g.summary()));
                }
                if g.blocking {
                    report.gate_violations.push(format!("coverage: new public type(s) without a test: {}", g.untested.join(", ")));
                }
            }
            Err(e) => report.gate_violations.push(format!("coverage: could not verify candidate: {e:#}")),
        }
        findings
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
        let exe = bridge.launch_executable()?;
        let files = crate::code_health::lints::collect_cs(&root);
        let disc = crate::coverage::discover::discover(&root, &files, crate::coverage::CoverageConfig::load(&root).include_editor);
        let assemblies = opencover::production_assemblies(&disc.types);
        let run = opencover::new_run_dir(&root, crate::db::now_ms());
        std::fs::create_dir_all(&run)?;
        for p in platforms {
            let args = opencover::measure_args(&root, *p, &run, &run.join(format!("{}-results.xml", p.arg())), &run.join(format!("{}.log", p.arg())), &assemblies);
            self.log(Level::Info, "coverage", format!("measuring {} line coverage (Unity batch mode)…", p.arg()));
            let mut child=studio_proc::tokio_command(&exe).args(&args).kill_on_drop(true).spawn()?;
            let status=self.await_unity_stage(&mut child,&run.join(format!("{}.log",p.arg())), "coverage",p.arg()).await?;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_health::guardrails::ArchitectureConfig;

    #[tokio::test]
    async fn configured_architecture_failure_blocks_the_merge_report() {
        let repo = crate::worktree::tests::init_repo();
        let (events, _rx) = crate::events::channel();
        let studio = Studio::open(repo.path(), StudioConfig::default(), events).await.unwrap();
        let idea = "architecture-test";
        let branch = crate::worktree::integration_branch(idea);
        let mut report = forge::MergeReport {
            integration_branch: branch,
            merged: vec![],
            conflicts: vec![],
            gate_violations: vec![],
        };
        studio.worktrees.ensure_integration(idea).unwrap();

        let policy = ArchitectureConfig::path(repo.path());
        std::fs::create_dir_all(policy.parent().unwrap()).unwrap();
        std::fs::write(&policy, "[").unwrap();
        studio.guardrail_gates(idea, "main", &mut report, &studio.worktrees.ensure_integration(idea).unwrap());
        assert_eq!(report.gate_violations.len(), 1, "{report:#?}");
        assert!(report.gate_violations[0].contains("architecture could not verify"), "{report:#?}");

        std::fs::remove_file(policy).unwrap();
        report.gate_violations.clear();
        studio.guardrail_gates(idea, "main", &mut report, &studio.worktrees.ensure_integration(idea).unwrap());
        assert!(report.gate_violations.is_empty(), "{report:#?}");
        studio.shutdown().await;
    }
}
