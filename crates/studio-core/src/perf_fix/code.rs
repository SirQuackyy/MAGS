//! C# side of the Perf fixer: Instantiate/Destroy churn sites (→ object pooling) found with
//! tree-sitter, per-frame lookups/allocations reused from code health, and the Unity Systems
//! quick-task blueprint that fixes them.

use super::{FixPlan, Location, PerfFinding};
use crate::blueprint::{Architecture, BlueprintTask, FeatureBlueprint, ScopeEstimate, QUICK_EDIT_TASK};
use crate::code_health::lints::{collect_cs, descendants, line, parser, text};
use crate::code_health::{self, Finding as HealthFinding, Options};
use crate::Role;
use std::collections::BTreeMap;
use std::path::Path;
use tree_sitter::Node;

pub const POOLING_INSTRUCTIONS: &str = "Replace Instantiate/Destroy churn with pooling: keep a pool per prefab (the core starter kit's `Game.Starter.PrefabPool<T>` when Assets/_Project/Scripts/Starter/Core exists, otherwise `UnityEngine.Pool.ObjectPool<T>`), Get() instead of Instantiate, Release() instead of Destroy, reset state in the get/release callbacks (position, velocity, health, particle systems, trails), prewarm the expected peak count in Awake/Start, and keep behaviour identical.";

pub const HOT_PATH_INSTRUCTIONS: &str = "Remove per-frame lookups and allocations without changing behaviour: cache GetComponent / Find* / Camera.main results in Awake/Start (null-check where objects can be destroyed), hoist `new List/array` buffers into fields and Clear() them, replace per-frame string building with cached strings or StringBuilder only when the text changes, replace LINQ and capturing lambdas in Update with plain loops.";

pub const UPDATE_MANAGER_INSTRUCTIONS: &str = "Reduce Update() call overhead for the listed type: drive all instances from one manager MonoBehaviour that loops over a registered list (register in OnEnable, unregister in OnDisable), or disable instances that are far away / off-screen (OnBecameInvisible) — keep the per-instance logic and its results the same.";

const PER_FRAME: &[&str] = &["Update", "FixedUpdate", "LateUpdate"];
const PHYSICS: &[&str] = &["OnTriggerEnter", "OnTriggerStay", "OnTriggerExit", "OnCollisionEnter", "OnCollisionStay", "OnCollisionExit", "OnTriggerEnter2D", "OnTriggerStay2D", "OnTriggerExit2D", "OnCollisionEnter2D", "OnCollisionStay2D", "OnCollisionExit2D"];
const SPAWNISH: &[&str] = &["Spawn", "Fire", "Shoot", "Emit", "Launch", "Throw", "Drop"];

/// Why a method counts as "hot" for allocations (None = not hot).
fn context(name: &str, is_coroutine_loop: bool) -> Option<&'static str> {
    if PER_FRAME.contains(&name) {
        Some("per-frame method")
    } else if PHYSICS.contains(&name) {
        Some("physics callback")
    } else if SPAWNISH.iter().any(|p| name.starts_with(p)) {
        Some("spawn method")
    } else if is_coroutine_loop {
        Some("coroutine loop")
    } else {
        None
    }
}

/// Last identifier of an invocation's callee (`Object.Instantiate<T>(…)` → `Instantiate`).
fn callee_name(inv: Node<'_>, src: &str) -> String {
    let Some(f) = inv.child_by_field_name("function") else { return String::new() };
    let t = text(f, src);
    let t = t.split('<').next().unwrap_or(t);
    t.rsplit('.').next().unwrap_or(t).trim().to_owned()
}

fn method_name(m: Node<'_>, src: &str) -> String {
    m.child_by_field_name("name").map(|n| text(n, src).to_owned()).unwrap_or_default()
}

fn class_name(m: Node<'_>, src: &str) -> String {
    let mut p = m.parent();
    while let Some(n) = p {
        if matches!(n.kind(), "class_declaration" | "struct_declaration") {
            return n.child_by_field_name("name").map(|x| text(x, src).to_owned()).unwrap_or_default();
        }
        p = n.parent();
    }
    String::new()
}

/// Instantiate/Destroy call sites in hot methods of one source file.
pub fn pool_sites_in(src: &str, file: &str) -> Vec<Location> {
    let mut p = parser();
    let Some(tree) = p.parse(src, None) else { return vec![] };
    let mut out = vec![];
    for m in descendants(tree.root_node()).into_iter().filter(|n| n.kind() == "method_declaration") {
        let name = method_name(m, src);
        let Some(body) = m.child_by_field_name("body") else { continue };
        let ret = m.child_by_field_name("returns").or_else(|| m.child_by_field_name("type")).map(|t| text(t, src).to_owned()).unwrap_or_default();
        let has_loop = descendants(body).iter().any(|n| matches!(n.kind(), "while_statement" | "for_statement" | "do_statement"));
        let Some(why) = context(&name, ret.ends_with("IEnumerator") && has_loop) else { continue };
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        let mut first = 0;
        for inv in descendants(body).into_iter().filter(|n| n.kind() == "invocation_expression") {
            let c = callee_name(inv, src);
            let key = match c.as_str() {
                "Instantiate" => "Instantiate",
                "Destroy" => "Destroy",
                _ => continue,
            };
            if first == 0 {
                first = line(inv);
            }
            *counts.entry(key).or_insert(0) += 1;
        }
        if counts.is_empty() {
            continue;
        }
        let calls: Vec<String> = counts.iter().map(|(k, n)| if *n > 1 { format!("{k} ×{n}") } else { (*k).to_owned() }).collect();
        let class = class_name(m, src);
        out.push(Location { file: file.into(), line: first, symbol: if class.is_empty() { name.clone() } else { format!("{class}.{name}") }, note: format!("{} in {why}", calls.join(", ")) });
    }
    out
}

/// Every pooling candidate in the project's C# (Assets/ + embedded packages), capped at 200.
pub fn pool_candidates(root: &Path) -> Vec<Location> {
    let mut out = vec![];
    for f in collect_cs(root) {
        // the studio's own kits pool already; generated code is not ours to change
        if f.path.contains("/Starter/Core/Pooling/") {
            continue;
        }
        out.extend(pool_sites_in(&f.src, &f.path));
        if out.len() >= 200 {
            out.truncate(200);
            break;
        }
    }
    out
}

/// Code-health rules the Perf fixer turns into a code finding.
pub const HOT_RULES: &[&str] = &["hot-lookup", "hot-get-component", "hot-camera-main", "hot-alloc", "hot-string", "hot-linq", "hot-closure"];

/// Per-frame lookup / allocation findings from code health (empty when the scan fails).
pub fn hot_path_findings(root: &Path) -> Vec<HealthFinding> {
    let opts = Options { lints: true, rules: HOT_RULES.iter().map(|s| s.to_string()).collect(), ..Default::default() };
    code_health::analyze(root, &opts).map(|r| r.findings).unwrap_or_default()
}

/// The prompt for a Unity Systems quick task that applies the chosen code findings.
pub fn code_fix_prompt(findings: &[&PerfFinding]) -> String {
    let mut s = String::from("PERF FIXES (from the studio's Perf fixer) — make these performance changes in C#, behaviour unchanged:\n\n");
    for f in findings {
        if let FixPlan::Code { locations, instructions } = &f.fix {
            s.push_str(&format!("## {}\n{}\n", f.title, instructions));
            for l in locations.iter().take(60) {
                if l.file.is_empty() {
                    s.push_str(&format!("- {} ({})\n", l.symbol, l.note));
                } else {
                    s.push_str(&format!("- {}:{} {} — {}\n", l.file, l.line, l.symbol, l.note));
                }
            }
            if locations.len() > 60 {
                s.push_str(&format!("- … and {} more (run code_health / perf_audit for the full list)\n", locations.len() - 60));
            }
            s.push('\n');
        }
    }
    s.push_str("Then: unity_compile must report 0 errors, run the EditMode tests (unity_run_tests), and finish with a list of what you changed per file. Do not touch scenes or assets; the developer verifies with a profiler capture.");
    s
}

pub fn code_fix_blueprint(findings: &[&PerfFinding]) -> FeatureBlueprint {
    let n: usize = findings.iter().map(|f| f.target_count.max(1)).sum();
    let title: String = format!("Perf fixes: {}", findings.iter().map(|f| f.rule.as_str()).collect::<Vec<_>>().join(", ")).chars().take(70).collect();
    let detail = code_fix_prompt(findings);
    FeatureBlueprint {
        title: title.clone(),
        summary: detail.clone(),
        activated_agents: vec![Role::UnitySystems],
        architecture: Architecture { modules: vec![], event_channels: vec![], save_data_impact: "none".into(), integration_points: vec![] },
        assets: vec![],
        test_plan: vec![],
        tasks: vec![BlueprintTask { contract: Default::default(), id: QUICK_EDIT_TASK.into(), role: Role::UnitySystems, title, detail, deps: vec![], produces_assets: vec![], consumes_assets: vec![], persona: None }],
        risks: vec![],
        scope: ScopeEstimate { scripts: n.min(50) as u32, models: 0, animations: 0, ui_screens: 0, sfx: 0 },
        critique: vec![],
        constraints: vec!["Perf fixes only: same behaviour, compile-clean, no scene/asset edits".into()],
        alternatives: vec![],
        gdd_sections: vec![],
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::perf_fix::{Gain, Impact, Metric};

    const SRC: &str = r#"
using UnityEngine;
using System.Collections;
public class Gun : MonoBehaviour {
    public GameObject bullet;
    void Update() {
        if (Input.GetButton("Fire1")) { var b = Instantiate(bullet, transform.position, transform.rotation); Destroy(b, 2f); Object.Destroy(b, 3f); }
    }
    void OnTriggerEnter(Collider c) { Destroy(c.gameObject); }
    public void SpawnWave(int n) { for (int i = 0; i < n; i++) Instantiate<GameObject>(bullet); }
    IEnumerator Rain() { while (true) { Instantiate(bullet); yield return null; } }
    IEnumerator Once() { Instantiate(bullet); yield break; }
    void Start() { Instantiate(bullet); }
}
"#;

    #[test]
    fn finds_churn_in_hot_methods_only() {
        let sites = pool_sites_in(SRC, "Assets/Gun.cs");
        let names: Vec<&str> = sites.iter().map(|l| l.symbol.as_str()).collect();
        assert_eq!(names, vec!["Gun.Update", "Gun.OnTriggerEnter", "Gun.SpawnWave", "Gun.Rain"], "{sites:?}");
        assert_eq!(sites[0].note, "Destroy ×2, Instantiate in per-frame method");
        assert_eq!(sites[0].line, 7);
        assert!(sites[1].note.contains("physics callback"));
        assert!(sites[2].note.contains("spawn method"));
        assert!(sites[3].note.contains("coroutine loop"));
    }

    #[test]
    fn project_scan_skips_the_pool_itself() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("Assets/Scripts")).unwrap();
        std::fs::create_dir_all(t.path().join("Assets/_Project/Scripts/Starter/Core/Pooling")).unwrap();
        std::fs::write(t.path().join("Assets/Scripts/Gun.cs"), SRC).unwrap();
        std::fs::write(t.path().join("Assets/_Project/Scripts/Starter/Core/Pooling/ObjectPool.cs"), "class P : UnityEngine.MonoBehaviour { void Update() { Destroy(gameObject); } }").unwrap();
        let all = pool_candidates(t.path());
        assert_eq!(all.len(), 4);
        assert!(all.iter().all(|l| l.file == "Assets/Scripts/Gun.cs"));
    }

    #[test]
    fn prompt_lists_locations_and_constraints() {
        let f = PerfFinding {
            id: "object-pooling:1".into(),
            rule: "object-pooling".into(),
            impact: Impact::High,
            title: "Pool objects".into(),
            detail: String::new(),
            targets: vec![],
            target_count: 2,
            fix: FixPlan::Code { locations: pool_sites_in(SRC, "Assets/Gun.cs"), instructions: POOLING_INSTRUCTIONS.into() },
            gain: Gain { metric: Metric::GcAlloc, amount: 2.0, ms: 0.1, text: String::new() },
            safe: false,
        };
        let bp = code_fix_blueprint(&[&f]);
        assert_eq!(bp.tasks[0].role, Role::UnitySystems);
        assert!(bp.summary.contains("Assets/Gun.cs:7 Gun.Update"));
        assert!(bp.summary.contains("PrefabPool") && bp.summary.contains("unity_compile"));
        assert!(bp.title.starts_with("Perf fixes: object-pooling"));
    }
}
