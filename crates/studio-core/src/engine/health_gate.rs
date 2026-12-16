//! Code-health merge gate (see [`crate::code_health::gate`]): after the role branches are merged
//! into the integration branch, lint the C# files the feature changed and report the findings it
//! *introduced*. Warn-only by default; with `[code_health] gate = "block-high"` new High-severity
//! findings become merge-gate violations (the feature is not marked ready / auto-merged).

use super::*;

impl Studio {
    pub(super) fn code_health_gate(&self, idea: &str, base: &str, report: &mut forge::MergeReport) -> Option<usize> {
        let Ok(integ) = self.worktrees.ensure_integration(idea) else { return None };
        match crate::code_health::gate::check(&integ.path, base) {
            Ok(g) => {
                let _ = self.db.meta_set(&format!("code-health:{idea}"), &serde_json::to_string(&g).unwrap_or_default());
                if g.introduced.is_empty() {
                    return Some(0);
                }
                self.log(if g.blocking.is_empty() { Level::Warn } else { Level::Error }, "code-health", format!("{idea}: {}", g.summary()));
                for f in &g.blocking {
                    report.gate_violations.push(format!("code-health [{}] {}:{} {}", f.rule, f.file, f.line, f.message));
                }
                Some(g.introduced.len())
            }
            Err(e) => {
                self.log(Level::Warn, "code-health", format!("{idea}: code-health gate skipped: {e:#}"));
                None
            }
        }
    }
}
