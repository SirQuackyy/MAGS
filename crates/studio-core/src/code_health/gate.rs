//! Merge-gate check: lint the C# files a feature branch changed, at the branch head and at the
//! merge base, and report only the findings the branch *introduced* (matched by rule + file +
//! line-independent key, counted as a multiset so moved code is not "new").
//!
//! `[code_health] gate` in `.gamedev-agent/project.toml`: `warn` (default — shown and logged,
//! never blocks), `block-high` (new High-severity findings block the merge queue) or `off`.

use super::lints::{collect_cs, lint_source, ProjectModel};
use super::{Finding, HealthConfig, Severity};
use anyhow::Result;
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum GateMode {
    Off,
    Warn,
    BlockHigh,
}

impl GateMode {
    pub fn parse(s: &str) -> Self {
        match s.trim().to_ascii_lowercase().as_str() {
            "off" | "none" | "disabled" => GateMode::Off,
            "block-high" | "block_high" | "block" => GateMode::BlockHigh,
            _ => GateMode::Warn,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GateResult {
    pub mode: GateMode,
    pub checked_files: usize,
    /// Findings the branch added (any severity).
    pub introduced: Vec<Finding>,
    /// The subset that blocks the merge (`block-high` mode only).
    pub blocking: Vec<Finding>,
}

impl GateResult {
    pub fn summary(&self) -> String {
        if self.introduced.is_empty() {
            return format!("code health: no new findings in {} changed script(s)", self.checked_files);
        }
        let high = self.introduced.iter().filter(|f| f.severity == Severity::High).count();
        let mut s = format!("code health: {} new finding(s) ({high} high) in {} changed script(s)", self.introduced.len(), self.checked_files);
        for f in self.introduced.iter().take(5) {
            s += &format!("\n  [{}] {}:{} {}", f.severity.label(), f.file, f.line, f.message);
        }
        if self.introduced.len() > 5 {
            s += &format!("\n  … {} more", self.introduced.len() - 5);
        }
        s
    }
}

/// Findings in `head` that `base` does not have (multiset on rule + file + key).
pub fn introduced(base: &[Finding], head: &[Finding]) -> Vec<Finding> {
    let mut budget: HashMap<(&str, &str, &str), usize> = HashMap::new();
    for f in base {
        *budget.entry((f.rule.as_str(), f.file.as_str(), f.key.as_str())).or_insert(0) += 1;
    }
    let mut out = vec![];
    for f in head {
        let k = (f.rule.as_str(), f.file.as_str(), f.key.as_str());
        match budget.get_mut(&k) {
            Some(n) if *n > 0 => *n -= 1,
            _ => out.push(f.clone()),
        }
    }
    out
}

/// Run the gate on `worktree` (an integration or role worktree) against `base` (a ref).
pub fn check(worktree: &Path, base: &str) -> Result<GateResult> {
    let cfg = HealthConfig::load(worktree);
    let mode = GateMode::parse(&cfg.gate);
    if mode == GateMode::Off {
        return Ok(GateResult { mode, checked_files: 0, introduced: vec![], blocking: vec![] });
    }
    let changed: Vec<String> = crate::worktree::changed_files(worktree, base)?.into_iter().filter(|f| f.ends_with(".cs")).collect();
    if changed.is_empty() {
        return Ok(GateResult { mode, checked_files: 0, introduced: vec![], blocking: vec![] });
    }
    let files = collect_cs(worktree);
    let project = ProjectModel::build(&files);
    let mut new = vec![];
    let mut checked = 0;
    for path in &changed {
        let Some(head) = files.iter().find(|f| &f.path == path) else { continue }; // deleted
        checked += 1;
        let head_f: Vec<Finding> = lint_source(&head.src, path, &project).into_iter().filter(|f| cfg.enabled(&f.rule)).collect();
        let base_src = crate::worktree::git(worktree, &["show", &format!("{base}:{path}")]).unwrap_or_default();
        let base_f = if base_src.is_empty() { vec![] } else { lint_source(&base_src, path, &project) };
        new.extend(introduced(&base_f, &head_f));
    }
    let blocking = if mode == GateMode::BlockHigh { new.iter().filter(|f| f.severity == Severity::High).cloned().collect() } else { vec![] };
    Ok(GateResult { mode, checked_files: checked, introduced: new, blocking })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::git;

    fn f(rule: &str, file: &str, line: usize, key: &str) -> Finding {
        Finding { rule: rule.into(), severity: crate::code_health::rule_severity(rule), file: file.into(), line, message: key.into(), hint: String::new(), symbol: String::new(), key: key.into() }
    }

    #[test]
    fn only_new_findings_count() {
        let base = vec![f("hot-alloc", "A.cs", 10, "k1"), f("hot-alloc", "A.cs", 20, "k1")];
        // the same two moved down + one more of the same kind + a new rule
        let head = vec![f("hot-alloc", "A.cs", 30, "k1"), f("hot-alloc", "A.cs", 40, "k1"), f("hot-alloc", "A.cs", 50, "k1"), f("hot-lookup", "A.cs", 60, "k2")];
        let n = introduced(&base, &head);
        assert_eq!(n.iter().map(|x| (x.rule.as_str(), x.line)).collect::<Vec<_>>(), vec![("hot-alloc", 50), ("hot-lookup", 60)]);
        assert!(introduced(&head, &base).is_empty());
        assert_eq!(GateMode::parse("block-high"), GateMode::BlockHigh);
        assert_eq!(GateMode::parse("whatever"), GateMode::Warn);
        assert_eq!(GateMode::parse("off"), GateMode::Off);
    }

    #[test]
    fn gate_on_a_real_branch() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        git(r, &["init", "-q", "-b", "main"]).unwrap();
        git(r, &["config", "core.autocrlf", "false"]).unwrap();
        git(r, &["config", "user.email", "t@example.com"]).unwrap();
        git(r, &["config", "user.name", "t"]).unwrap();
        std::fs::create_dir_all(r.join("Assets/Scripts")).unwrap();
        std::fs::create_dir_all(r.join(".gamedev-agent")).unwrap();
        std::fs::write(r.join(".gamedev-agent/project.toml"), "[code_health]\ngate = \"block-high\"\n").unwrap();
        let old = "using UnityEngine;\npublic class P : MonoBehaviour {\n  void Update() { var c = GetComponent<Rigidbody>(); }\n}\n";
        std::fs::write(r.join("Assets/Scripts/P.cs"), old).unwrap();
        git(r, &["add", "-A"]).unwrap();
        git(r, &["commit", "-qm", "base"]).unwrap();
        git(r, &["checkout", "-qb", "feature"]).unwrap();
        // existing GetComponent moves down a line (not new); a Find is added (new, High)
        let new = "using UnityEngine;\npublic class P : MonoBehaviour {\n\n  void Update() {\n    var c = GetComponent<Rigidbody>();\n    var e = GameObject.Find(\"Enemy\");\n  }\n}\n";
        std::fs::write(r.join("Assets/Scripts/P.cs"), new).unwrap();
        git(r, &["commit", "-qam", "feature"]).unwrap();
        let g = check(r, "main").unwrap();
        assert_eq!(g.checked_files, 1);
        assert_eq!(g.introduced.len(), 1, "{:#?}", g.introduced);
        assert_eq!(g.introduced[0].rule, "hot-lookup");
        assert_eq!(g.blocking.len(), 1);
        assert!(g.summary().contains("1 new finding"));
        // warn mode never blocks
        std::fs::write(r.join(".gamedev-agent/project.toml"), "[code_health]\ngate = \"warn\"\n").unwrap();
        let g = check(r, "main").unwrap();
        assert_eq!(g.introduced.len(), 1);
        assert!(g.blocking.is_empty());
    }
}
