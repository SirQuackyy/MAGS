//! Coverage merge gate: public classes / structs a feature *adds* need at least one test class
//! that references them (static reference coverage). `[coverage] gate` in the user's project.toml:
//! `warn` (default), `block` or `off`.

use super::discover::{discover, types_of};
use super::CoverageConfig;
use crate::code_health::lints::{collect_cs, CsFile};
use anyhow::Result;
use serde::Serialize;
use std::collections::BTreeSet;
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageGateResult {
    pub mode: String,
    /// New public types (`Name (file)`).
    pub new_public_types: Vec<String>,
    /// The subset no test references.
    pub untested: Vec<String>,
    pub blocking: bool,
}

impl CoverageGateResult {
    pub fn summary(&self) -> String {
        if self.untested.is_empty() {
            return format!("coverage: {} new public type(s), all referenced by tests", self.new_public_types.len());
        }
        format!("coverage: {} of {} new public type(s) have no test: {}", self.untested.len(), self.new_public_types.len(), self.untested.join(", "))
    }
}

fn testable(kind: &str) -> bool {
    matches!(kind, "class" | "struct" | "record")
}

/// Run the gate on `worktree` vs `base`, with the setting from `rules_root`.
pub fn check(rules_root: &Path, worktree: &Path, base: &str) -> Result<CoverageGateResult> {
    let cfg = CoverageConfig::load(rules_root);
    let mut res = CoverageGateResult { mode: cfg.gate.clone(), new_public_types: vec![], untested: vec![], blocking: false };
    if cfg.gate == "off" {
        return Ok(res);
    }
    let changed: Vec<String> = crate::worktree::changed_files(worktree, base)?.into_iter().filter(|f| f.starts_with("Assets/") && f.ends_with(".cs")).collect();
    if changed.is_empty() {
        return Ok(res);
    }
    let files = collect_cs(worktree);
    let disc = discover(worktree, &files, cfg.include_editor);
    let prod: BTreeSet<&str> = disc.types.iter().map(|(t, _)| t.file.as_str()).collect();
    let referenced: BTreeSet<&str> = disc.test_classes.iter().flat_map(|c| c.type_refs.iter().map(String::as_str)).collect();
    for path in changed.iter().filter(|p| prod.contains(p.as_str())) {
        let head: Vec<_> = disc.types.iter().filter(|(t, _)| &t.file == path && t.public && testable(&t.kind)).map(|(t, _)| t.name.clone()).collect();
        let base_src = crate::worktree::git(worktree, &["show", &format!("{base}:{path}")]).unwrap_or_default();
        let before: BTreeSet<String> = types_of(&CsFile { path: path.clone(), src: base_src }).into_iter().filter(|t| t.public).map(|t| t.name).collect();
        for name in head.into_iter().filter(|n| !before.contains(n)) {
            let label = format!("{name} ({path})");
            if !referenced.contains(name.as_str()) {
                res.untested.push(label.clone());
            }
            res.new_public_types.push(label);
        }
    }
    res.blocking = cfg.gate == "block" && !res.untested.is_empty();
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_health::guardrails::check::tests::write;
    use crate::worktree::git;

    #[test]
    fn new_public_types_need_a_test() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        git(r, &["init", "-q", "-b", "main"]).unwrap();
        git(r, &["config", "core.autocrlf", "false"]).unwrap();
        git(r, &["config", "user.email", "t@example.com"]).unwrap();
        git(r, &["config", "user.name", "t"]).unwrap();
        write(r, "Assets/_Project/Scripts/Core/Old.cs", "public class Old { }");
        git(r, &["add", "-A"]).unwrap();
        git(r, &["commit", "-qm", "base"]).unwrap();
        git(r, &["checkout", "-qb", "feature"]).unwrap();
        write(r, "Assets/_Project/Scripts/Core/Old.cs", "public class Old { public void More() { } }\npublic class Fresh { }\npublic interface IThing { }\ninternal class Hidden { }\n");
        write(r, "Assets/_Project/Scripts/Core/Tested.cs", "public struct Tested { }");
        write(r, "Assets/_Project/Tests/EditMode/T.asmdef", r#"{"name":"T","defineConstraints":["UNITY_INCLUDE_TESTS"]}"#);
        write(r, "Assets/_Project/Tests/EditMode/TestedTests.cs", "public class TestedTests { [NUnit.Framework.Test] public void A() { var t = new Tested(); } }");
        git(r, &["add", "-A"]).unwrap();
        git(r, &["commit", "-qm", "feature"]).unwrap();
        let rules = tempfile::tempdir().unwrap();
        let g = check(rules.path(), r, "main").unwrap();
        assert_eq!(g.mode, "warn");
        assert_eq!(g.new_public_types.len(), 2, "{:?}", g.new_public_types);
        assert_eq!(g.untested, vec!["Fresh (Assets/_Project/Scripts/Core/Old.cs)"]);
        assert!(!g.blocking, "warn by default");
        assert!(g.summary().contains("1 of 2"));
        std::fs::create_dir_all(rules.path().join(".gamedev-agent")).unwrap();
        std::fs::write(rules.path().join(".gamedev-agent/project.toml"), "[coverage]\ngate = \"block\"\n").unwrap();
        assert!(check(rules.path(), r, "main").unwrap().blocking);
        std::fs::write(rules.path().join(".gamedev-agent/project.toml"), "[coverage]\ngate = \"off\"\n").unwrap();
        assert!(check(rules.path(), r, "main").unwrap().new_public_types.is_empty());
    }
}
