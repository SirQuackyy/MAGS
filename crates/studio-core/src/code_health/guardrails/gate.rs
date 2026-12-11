//! Architecture merge gate: check the scripts and assembly definitions a feature changed, at the
//! branch head and at the merge base, and report only the violations the branch *introduced*
//! (multiset on rule + file + line-independent key, so moved code is not "new").
//!
//! The rules come from the user's project root, never from the branch under review.
//! `block` violations fail the merge queue; `warn` ones are logged. `mode = "warn"` never blocks.

use super::check::{check_asmdef, check_source, Model, Violation};
use super::{Action, ArchitectureConfig};
use crate::code_health::lints::collect_cs;
use anyhow::Result;
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ArchGateResult {
    pub mode: String,
    pub checked_files: usize,
    pub introduced: Vec<Violation>,
    pub blocking: Vec<Violation>,
}

impl ArchGateResult {
    pub fn summary(&self) -> String {
        if self.introduced.is_empty() {
            return format!("architecture: no new violations in {} changed file(s)", self.checked_files);
        }
        let mut s = format!("architecture: {} new violation(s), {} blocking, in {} changed file(s)", self.introduced.len(), self.blocking.len(), self.checked_files);
        for v in self.introduced.iter().take(5) {
            s += &format!("\n  [{}] {}:{} {}", v.action.label(), v.file, v.line, v.message);
        }
        if self.introduced.len() > 5 {
            s += &format!("\n  … {} more", self.introduced.len() - 5);
        }
        s
    }
}

/// Violations in `head` that `base` does not have.
pub fn introduced(base: &[Violation], head: &[Violation]) -> Vec<Violation> {
    let mut budget: HashMap<(&str, &str, &str), usize> = HashMap::new();
    for v in base {
        *budget.entry((v.rule.as_str(), v.file.as_str(), v.key.as_str())).or_insert(0) += 1;
    }
    let mut out = vec![];
    for v in head {
        match budget.get_mut(&(v.rule.as_str(), v.file.as_str(), v.key.as_str())) {
            Some(n) if *n > 0 => *n -= 1,
            _ => out.push(v.clone()),
        }
    }
    out
}

/// Run the gate on `worktree` against `base` with the rules of `rules_root`.
/// `Ok(None)` when the project has no `.gamedev-agent/architecture.toml`.
pub fn check(rules_root: &Path, worktree: &Path, base: &str) -> Result<Option<ArchGateResult>> {
    let Some(cfg) = ArchitectureConfig::load(rules_root)? else { return Ok(None) };
    Ok(Some(check_with(&cfg, worktree, base)?))
}

pub fn check_with(cfg: &ArchitectureConfig, worktree: &Path, base: &str) -> Result<ArchGateResult> {
    let mut res = ArchGateResult { mode: cfg.mode.clone(), checked_files: 0, introduced: vec![], blocking: vec![] };
    if cfg.mode == "off" {
        return Ok(res);
    }
    let changed: Vec<String> = crate::worktree::changed_files(worktree, base)?.into_iter().filter(|f| f.starts_with("Assets/") && (f.ends_with(".cs") || f.ends_with(".asmdef"))).collect();
    if changed.is_empty() {
        return Ok(res);
    }
    let files: Vec<_> = collect_cs(worktree).into_iter().filter(|f| f.path.starts_with("Assets/")).collect();
    let model = Model::build(worktree, &files, cfg);
    for path in &changed {
        let Ok(head_src) = std::fs::read_to_string(worktree.join(path)) else { continue }; // deleted
        res.checked_files += 1;
        let base_src = crate::worktree::git(worktree, &["show", &format!("{base}:{path}")]).unwrap_or_default();
        let (head, base_v) = if path.ends_with(".asmdef") {
            (check_asmdef(path, &head_src, &model, cfg), if base_src.is_empty() { vec![] } else { check_asmdef(path, &base_src, &model, cfg) })
        } else {
            (check_source(path, &head_src, &model, cfg).violations, if base_src.is_empty() { vec![] } else { check_source(path, &base_src, &model, cfg).violations })
        };
        res.introduced.extend(introduced(&base_v, &head));
    }
    res.blocking = res.introduced.iter().filter(|v| v.action == Action::Block).cloned().collect();
    Ok(res)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_health::guardrails::check::tests::write;
    use crate::code_health::guardrails::preset;
    use crate::worktree::git;

    #[test]
    fn only_new_violations_and_rules_from_the_project_root() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        git(r, &["init", "-q", "-b", "main"]).unwrap();
        git(r, &["config", "core.autocrlf", "false"]).unwrap();
        git(r, &["config", "user.email", "t@example.com"]).unwrap();
        git(r, &["config", "user.name", "t"]).unwrap();
        write(r, "Assets/_Project/Scripts/UI/Hud.cs", "namespace Game.UI { public class Hud { } }");
        // an existing violation (Gameplay → UI) stays on the books but is not "new"
        write(r, "Assets/_Project/Scripts/Gameplay/Player.cs", "namespace Game.Gameplay {\n  public class Player { Hud hud; }\n}\n");
        git(r, &["add", "-A"]).unwrap();
        git(r, &["commit", "-qm", "base"]).unwrap();
        git(r, &["checkout", "-qb", "feature"]).unwrap();
        write(r, "Assets/_Project/Scripts/Gameplay/Player.cs", "namespace Game.Gameplay {\n\n  public class Player {\n    Hud hud;\n    void Go() { var h = FindObjectOfType<Hud>(); }\n  }\n}\n");
        write(r, "Assets/_Project/Scripts/Gameplay/Enemy.cs", "namespace Game.Gameplay { public class Enemy { public static Enemy Instance; } }");
        git(r, &["add", "-A"]).unwrap();
        git(r, &["commit", "-qm", "feature"]).unwrap();

        let rules = tempfile::tempdir().unwrap();
        assert!(check(rules.path(), r, "main").unwrap().is_none(), "no rules file → no gate");
        preset("clean-layers").unwrap().save(rules.path()).unwrap();
        let g = check(rules.path(), r, "main").unwrap().unwrap();
        assert_eq!(g.checked_files, 2);
        let rules_hit: Vec<&str> = g.introduced.iter().map(|v| v.rule.as_str()).collect();
        assert!(rules_hit.contains(&"forbidden-api") && rules_hit.contains(&"singleton"), "{rules_hit:?}");
        assert!(!g.introduced.iter().any(|v| v.rule == "layer-dependency"), "the Hud reference existed before (moved, not new): {:#?}", g.introduced);
        assert_eq!(g.blocking.iter().map(|v| v.rule.as_str()).collect::<Vec<_>>(), vec!["forbidden-api"], "singleton only warns");
        assert!(g.summary().contains("1 blocking"));
        // warn mode: nothing blocks
        let mut warn = preset("clean-layers").unwrap();
        warn.mode = "warn".into();
        let g = check_with(&warn, r, "main").unwrap();
        assert!(g.blocking.is_empty() && !g.introduced.is_empty());
    }
}
