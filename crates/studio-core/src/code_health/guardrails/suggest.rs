//! "Suggest rules from current code": infer layers (assembly definitions, else the folders under
//! the scripts root), measure which layers already use which, keep the dominant direction of
//! every two-way dependency, break remaining cycles at their weakest edge, and propose naming
//! rules the code already mostly follows. The suggestion starts in `mode = "warn"` so adopting it
//! never blocks a merge until you switch to Enforce.

use super::check::{analyze, CheckOptions};
use super::{ArchitectureConfig, Layer, Limits, Naming};
use crate::code_health::arch::{cycles, read_asmdefs};
use crate::code_health::lints::collect_cs;
use anyhow::Result;
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Suggestion {
    pub config: ArchitectureConfig,
    /// Plain-language notes: what was inferred, which existing dependencies would become violations.
    pub notes: Vec<String>,
    /// Observed layer → layer references (distinct script/type pairs).
    pub observed: Vec<(String, String, usize)>,
}

fn sanitize(name: &str) -> String {
    let s: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || *c == '_').collect();
    if s.is_empty() {
        "Layer".into()
    } else {
        s
    }
}

/// The folder most scripts live under.
fn scripts_root(root: &Path) -> &'static str {
    ["Assets/_Project/Scripts", "Assets/Scripts", "Assets"].into_iter().find(|r| root.join(r).is_dir()).unwrap_or("Assets")
}

fn common_prefix(names: &[String]) -> String {
    let Some(first) = names.first() else { return String::new() };
    let Some((p, _)) = first.split_once('.') else { return String::new() };
    let p = format!("{p}.");
    if names.len() >= 2 && names.iter().all(|n| n.starts_with(&p)) {
        p
    } else {
        String::new()
    }
}

pub fn suggest(root: &Path) -> Result<Suggestion> {
    let files: Vec<_> = collect_cs(root).into_iter().filter(|f| f.path.starts_with("Assets/")).collect();
    let mut notes = vec![];
    let mut layers: Vec<Layer> = vec![];
    let (asmdefs, _) = read_asmdefs(root);
    let mut runtime_asm: Vec<_> = asmdefs
        .iter()
        .filter(|(d, j, _)| {
            d.starts_with("Assets/")
                && !j.define_constraints.iter().any(|c| c == "UNITY_INCLUDE_TESTS")
                && !j.optional_unity_references.iter().any(|c| c == "TestAssemblies")
                && !(j.include_platforms.len() == 1 && j.include_platforms[0] == "Editor")
        })
        .collect();
    runtime_asm.sort_by(|a, b| a.0.cmp(&b.0));
    let sroot = scripts_root(root);
    if !runtime_asm.is_empty() {
        let names: Vec<String> = runtime_asm.iter().map(|(_, j, _)| j.name.clone()).collect();
        let prefix = common_prefix(&names);
        for (dir, j, _) in &runtime_asm {
            let short = j.name.strip_prefix(prefix.as_str()).unwrap_or(&j.name);
            layers.push(Layer { name: sanitize(short), description: format!("Assembly {}", j.name), paths: vec![format!("{dir}/")], asmdefs: vec![j.name.clone()], ..Default::default() });
        }
        notes.push(format!("{} layer(s) from your assembly definitions.", layers.len()));
    } else {
        let mut dirs: BTreeSet<String> = BTreeSet::new();
        let mut loose = 0;
        for f in &files {
            let Some(rest) = f.path.strip_prefix(&format!("{sroot}/")) else { continue };
            match rest.split_once('/') {
                Some((d, _)) if d != "Editor" && d != "Tests" && d != "Plugins" => {
                    dirs.insert(d.to_owned());
                }
                Some(_) => {}
                None => loose += 1,
            }
        }
        for d in &dirs {
            layers.push(Layer { name: sanitize(d), description: String::new(), paths: vec![format!("{sroot}/{d}/")], ..Default::default() });
        }
        notes.push(format!("{} layer(s) from the folders under {sroot}/ (no assembly definitions found).", layers.len()));
        if loose > 0 {
            notes.push(format!("{loose} script(s) sit directly in {sroot}/ and belong to no layer — move them into a module folder."));
        }
    }
    // de-duplicate names
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for l in &mut layers {
        let n = seen.entry(l.name.clone()).or_insert(0);
        *n += 1;
        if *n > 1 {
            l.name = format!("{}{}", l.name, n);
        }
    }
    if files.iter().any(|f| f.path.split('/').any(|s| s == "Editor")) {
        layers.push(Layer { name: "Editor".into(), description: "Editor tools (never in player builds).".into(), paths: vec!["Assets/**/Editor/".into()], may_use: vec!["*".into()], runtime: false, ..Default::default() });
    }
    let test_dirs: Vec<String> = asmdefs
        .iter()
        .filter(|(d, j, _)| d.starts_with("Assets/") && (j.define_constraints.iter().any(|c| c == "UNITY_INCLUDE_TESTS") || j.optional_unity_references.iter().any(|c| c == "TestAssemblies")))
        .map(|(d, _, _)| format!("{d}/"))
        .collect();
    if !test_dirs.is_empty() || root.join("Assets/_Project/Tests").is_dir() {
        let paths = if test_dirs.is_empty() { vec!["Assets/_Project/Tests/".to_string()] } else { test_dirs };
        layers.push(Layer { name: "Tests".into(), description: "EditMode and PlayMode tests.".into(), paths, may_use: vec!["*".into()], runtime: false, ..Default::default() });
    }

    // ---- observe current dependencies (everything forbidden, so every edge is reported)
    let mut probe = ArchitectureConfig { preset: "suggested".into(), mode: "enforce".into(), layers: layers.clone(), naming: Naming::default(), limits: Limits { max_file_lines: 0, max_class_lines: 0 }, ..Default::default() };
    for l in &mut probe.layers {
        l.allow_singletons = true;
    }
    let report = analyze(root, &probe, &CheckOptions::default())?;
    let mut count: BTreeMap<(String, String), usize> = BTreeMap::new();
    for e in &report.edges {
        if probe.layer(&e.from).is_some_and(|l| l.may_use.iter().any(|m| m == "*")) {
            continue;
        }
        *count.entry((e.from.clone(), e.to.clone())).or_insert(0) += e.refs;
    }
    let observed: Vec<(String, String, usize)> = count.iter().map(|((a, b), n)| (a.clone(), b.clone(), *n)).collect();
    let mut allowed: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    let mut weight: BTreeMap<(String, String), usize> = BTreeMap::new();
    for ((a, b), n) in &count {
        let back = count.get(&(b.clone(), a.clone())).copied().unwrap_or(0);
        let keep = *n > back || (*n == back && a > b);
        if keep {
            allowed.entry(a.clone()).or_default().insert(b.clone());
            weight.insert((a.clone(), b.clone()), *n);
            if back > 0 {
                notes.push(format!("{a} ↔ {b} use each other ({n} vs {back} references): suggested {a} → {b}; the {back} reference(s) from {b} to {a} become violations to fix."));
            }
        }
    }
    // longer cycles: drop the weakest edge until none remain
    loop {
        let cyc = cycles(&allowed);
        let Some(c) = cyc.first() else { break };
        let set: BTreeSet<&String> = c.iter().collect();
        let weakest = weight.iter().filter(|((a, b), _)| set.contains(a) && set.contains(b) && allowed.get(a).is_some_and(|s| s.contains(b))).min_by_key(|(_, n)| **n).map(|(k, n)| (k.clone(), *n));
        let Some(((a, b), n)) = weakest else { break };
        allowed.get_mut(&a).map(|s| s.remove(&b));
        notes.push(format!("{} form a cycle; dropped the weakest dependency {a} → {b} ({n} reference(s)) — those become violations.", c.join(" → ")));
    }
    let mut cfg = probe;
    for l in &mut cfg.layers {
        if l.may_use.iter().any(|m| m == "*") {
            continue;
        }
        l.may_use = allowed.get(&l.name).map(|s| s.iter().cloned().collect()).unwrap_or_default();
    }

    // ---- naming the code already follows
    let mut tops: BTreeMap<String, usize> = BTreeMap::new();
    let mut with_ns = 0usize;
    for f in files.iter().filter(|f| f.path.starts_with(&format!("{sroot}/"))) {
        if let Some(ns) = f.src.lines().find_map(|l| l.trim_start().strip_prefix("namespace ").map(|r| r.trim().trim_end_matches(['{', ';']).trim().to_owned())) {
            with_ns += 1;
            *tops.entry(ns.split('.').next().unwrap_or("").to_owned()).or_insert(0) += 1;
        }
    }
    let in_root = files.iter().filter(|f| f.path.starts_with(&format!("{sroot}/"))).count();
    match tops.iter().max_by_key(|(_, n)| **n) {
        Some((top, n)) if in_root > 0 && *n * 10 >= in_root * 6 => {
            cfg.naming.namespace_root = sroot.into();
            cfg.naming.namespace_prefix = top.clone();
            notes.push(format!("Namespaces: {n} of {in_root} scripts start with `{top}` — suggested `{top}.<folders>`."));
        }
        _ if in_root > 0 => notes.push(format!("Namespaces vary ({with_ns} of {in_root} scripts have one) — no namespace rule suggested.")),
        _ => {}
    }
    let asm_names: Vec<String> = runtime_asm.iter().map(|(_, j, _)| j.name.clone()).collect();
    cfg.naming.asmdef_prefix = common_prefix(&asm_names);
    cfg.limits = Limits::default();
    cfg.mode = "warn".into();
    let over = files.iter().filter(|f| f.src.lines().count() > cfg.limits.max_file_lines).count();
    if over > 0 {
        notes.push(format!("{over} script(s) are longer than {} lines today.", cfg.limits.max_file_lines));
    }
    notes.push("Starts in warn-only mode: review the violations in the Architecture tab, then switch to Enforce.".into());
    Ok(Suggestion { config: cfg, notes, observed })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_health::guardrails::check::tests::write;

    #[test]
    fn infers_layers_and_dominant_directions() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        write(r, "Assets/_Project/Scripts/Core/Bus.cs", "namespace Game.Core { public class Bus { } public class Timer { Hud back; } }");
        write(r, "Assets/_Project/Scripts/Gameplay/Player.cs", "namespace Game.Gameplay { public class Player { Bus a; Timer b; } }");
        write(r, "Assets/_Project/Scripts/Gameplay/Enemy.cs", "namespace Game.Gameplay { public class Enemy { Bus a; } }");
        write(r, "Assets/_Project/Scripts/UI/Hud.cs", "namespace Game.UI { public class Hud { Player p; Bus b; } }");
        write(r, "Assets/_Project/Scripts/UI/Editor/HudEditor.cs", "namespace Game.UI.Editor { public class HudEditor { Hud h; } }");
        write(r, "Assets/_Project/Scripts/Loose.cs", "namespace Other { public class Loose { } }");
        let s = suggest(r).unwrap();
        let c = &s.config;
        let names: Vec<&str> = c.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, vec!["Core", "Gameplay", "UI", "Editor"], "{names:?}");
        let uses = |n: &str| c.layer(n).unwrap().may_use.clone();
        assert_eq!(uses("Gameplay"), vec!["Core"]);
        assert_eq!(uses("UI"), vec!["Core", "Gameplay"]);
        // Core → UI (1 ref) vs UI → Core (1 ref): the tie keeps UI → Core, so no cycle remains
        let cyc = cycles(&c.layers.iter().map(|l| (l.name.clone(), l.may_use.iter().filter(|m| *m != "*").cloned().collect())).collect());
        assert!(cyc.is_empty(), "suggested rules have no cycles: {cyc:?}");
        assert_eq!(c.mode, "warn");
        assert_eq!(c.naming.namespace_prefix, "Game", "5 of 6 scripts use Game.*");
        assert!(s.notes.iter().any(|n| n.contains("directly in Assets/_Project/Scripts/")), "{:?}", s.notes);
        assert!(c.problems().is_empty(), "{:?}", c.problems());
        assert!(s.observed.iter().any(|(a, b, n)| a == "UI" && b == "Gameplay" && *n == 1));
        assert!(ArchitectureConfig::parse(&c.to_toml().unwrap()).is_ok());
    }

    #[test]
    fn prefers_assembly_definitions() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        write(r, "Assets/Code/Core/Game.Core.asmdef", r#"{"name":"Game.Core"}"#);
        write(r, "Assets/Code/World/Game.World.asmdef", r#"{"name":"Game.World","references":["Game.Core"]}"#);
        write(r, "Assets/Tests/Game.Tests.asmdef", r#"{"name":"Game.Tests","defineConstraints":["UNITY_INCLUDE_TESTS"]}"#);
        write(r, "Assets/Code/Core/A.cs", "public class A { }");
        write(r, "Assets/Code/World/B.cs", "public class B { A a; }");
        let s = suggest(r).unwrap();
        let names: Vec<&str> = s.config.layers.iter().map(|l| l.name.as_str()).collect();
        assert_eq!(names, vec!["Core", "World", "Tests"], "{names:?}");
        assert_eq!(s.config.layer("World").unwrap().may_use, vec!["Core"]);
        assert_eq!(s.config.naming.asmdef_prefix, "Game.");
        assert_eq!(s.config.layer("Core").unwrap().asmdefs, vec!["Game.Core"]);
    }
}
