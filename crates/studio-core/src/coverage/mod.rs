//! Test coverage map: which C# types and public methods have tests, per folder and assembly, the
//! riskiest untested code, and "generate missing tests" as a QA task.
//!
//! Two clearly different numbers:
//! * **Static reference coverage** — a type counts as tested when a test class references it, a
//!   public method when a test class that references its type also names it. Always available
//!   (tree-sitter, no Unity), but "referenced" ≠ "executed".
//! * **Measured line coverage** — from Unity's Code Coverage package (OpenCover XML), when it
//!   is installed and a measured run exists ([`opencover`]).
//!
//! Risk = complexity × (1 + ln(1 + commits in the last N days)) × how untested it is.

pub mod discover;
pub mod gate;
pub mod opencover;
pub mod impact;
pub mod tasks;

use crate::code_health::lints::collect_cs;
use anyhow::Result;
use discover::{discover, Discovery, TestCase, TestKind, TypeInfo};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::Path;

/// `[coverage]` in `.gamedev-agent/project.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CoverageConfig {
    /// Merge gate for "new public types need at least one referencing test":
    /// `warn` (default), `block` or `off`.
    pub gate: String,
    /// Churn window for the risk ranking.
    pub churn_days: u32,
    /// Count Editor-folder / editor-only assembly code as production code.
    pub include_editor: bool,
}

impl Default for CoverageConfig {
    fn default() -> Self {
        Self { gate: "warn".into(), churn_days: 90, include_editor: false }
    }
}

impl CoverageConfig {
    pub fn load(root: &Path) -> Self {
        crate::capabilities::ProjectCapabilities::feature(root, "coverage")
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        crate::capabilities::ProjectCapabilities::set_feature(root, "coverage", self)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MethodCov {
    pub name: String,
    pub line: usize,
    pub complexity: usize,
    /// Named by a test class that references the type (static).
    pub tested: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TypeCov {
    pub name: String,
    pub namespace: String,
    pub kind: String,
    pub file: String,
    pub line: usize,
    pub assembly: String,
    pub public: bool,
    /// MonoBehaviour / ScriptableObject (→ PlayMode tests are the natural fit).
    pub unity_object: bool,
    /// Public methods.
    pub methods: Vec<MethodCov>,
    /// Test ids (`Class.Method`) whose class references this type.
    pub tests: Vec<String>,
    pub complexity: usize,
    /// Commits touching the file in the churn window.
    pub churn: usize,
    pub risk: f64,
    /// Measured line coverage of the file, when available.
    pub measured_pct: Option<f64>,
}

impl TypeCov {
    pub fn tested(&self) -> bool {
        !self.tests.is_empty()
    }

    pub fn untested_methods(&self) -> impl Iterator<Item = &MethodCov> {
        self.methods.iter().filter(|m| !m.tested)
    }

    /// "complexity 34 · 7 commits in 90 days · no tests"
    pub fn risk_reason(&self, days: u32) -> String {
        let tests = if self.tests.is_empty() {
            "no tests".to_owned()
        } else {
            let u = self.untested_methods().count();
            format!("{} test(s), {u} of {} public method(s) untested", self.tests.len(), self.methods.len())
        };
        format!("complexity {} · {} commit(s) in {days} days · {tests}", self.complexity, self.churn)
    }
}

/// A folder (or assembly) with rolled-up counts — the heatmap tree.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Node {
    pub path: String,
    pub depth: usize,
    pub types: usize,
    pub tested_types: usize,
    pub methods: usize,
    pub tested_methods: usize,
    pub lines_covered: usize,
    pub lines_total: usize,
}

impl Node {
    pub fn type_pct(&self) -> f64 {
        pct(self.tested_types, self.types)
    }

    pub fn method_pct(&self) -> f64 {
        pct(self.tested_methods, self.methods)
    }

    pub fn measured_pct(&self) -> Option<f64> {
        (self.lines_total > 0).then(|| pct(self.lines_covered, self.lines_total))
    }
}

pub fn pct(a: usize, b: usize) -> f64 {
    if b == 0 {
        0.0
    } else {
        a as f64 * 100.0 / b as f64
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub types: usize,
    pub tested_types: usize,
    pub public_methods: usize,
    pub tested_methods: usize,
    pub tests: usize,
    pub edit_mode: usize,
    pub play_mode: usize,
    pub test_assemblies: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageReport {
    pub summary: Summary,
    /// Public types (internal ones are not API), riskiest first.
    pub types: Vec<TypeCov>,
    pub tests: Vec<TestCase>,
    /// Folder tree (pre-order: a folder, then its children), `Assets/…`.
    pub folders: Vec<Node>,
    /// One node per assembly.
    pub assemblies: Vec<Node>,
    pub measured: Option<opencover::Measured>,
    pub package_installed: bool,
    pub churn_days: u32,
    pub notes: Vec<String>,
    pub ms: u128,
}

impl CoverageReport {
    pub fn type_named(&self, name: &str) -> Option<&TypeCov> {
        self.types.iter().find(|t| t.name == name)
    }

    /// Untested public API: types without tests, then untested methods of tested types.
    pub fn gaps(&self, top: usize) -> Vec<serde_json::Value> {
        let mut out = vec![];
        for t in self.types.iter().filter(|t| !t.tested() && !t.methods.is_empty()) {
            out.push(serde_json::json!({"type": t.name, "file": t.file, "line": t.line, "untested": t.methods.iter().map(|m| &m.name).collect::<Vec<_>>(), "risk": round1(t.risk), "why": t.risk_reason(self.churn_days)}));
        }
        for t in self.types.iter().filter(|t| t.tested()) {
            let u: Vec<&String> = t.untested_methods().map(|m| &m.name).collect();
            if !u.is_empty() {
                out.push(serde_json::json!({"type": t.name, "file": t.file, "line": t.line, "untested": u, "risk": round1(t.risk), "why": t.risk_reason(self.churn_days)}));
            }
        }
        out.truncate(top);
        out
    }

    /// Compact JSON for MCP answers.
    pub fn to_json(&self, max_types: usize, max_depth: usize) -> serde_json::Value {
        let s = &self.summary;
        serde_json::json!({
            "staticReferenceCoverage": {
                "types": format!("{}/{} ({:.0}%)", s.tested_types, s.types, pct(s.tested_types, s.types)),
                "publicMethods": format!("{}/{} ({:.0}%)", s.tested_methods, s.public_methods, pct(s.tested_methods, s.public_methods)),
                "meaning": "a test class references the type / names the method — not proof it executes",
            },
            "measuredLineCoverage": self.measured.as_ref().map(|m| serde_json::json!({"pct": round1(m.pct()), "lines": format!("{}/{}", m.lines_covered, m.lines_total), "sources": m.sources})),
            "codeCoveragePackage": self.package_installed,
            "tests": {"total": s.tests, "editMode": s.edit_mode, "playMode": s.play_mode, "assemblies": s.test_assemblies},
            "folders": self.folders.iter().filter(|n| n.depth <= max_depth).map(|n| serde_json::json!({"path": n.path, "types": format!("{}/{}", n.tested_types, n.types), "methods": format!("{}/{}", n.tested_methods, n.methods), "measuredPct": n.measured_pct().map(round1)})).collect::<Vec<_>>(),
            "assemblies": self.assemblies.iter().map(|n| serde_json::json!({"assembly": n.path, "types": format!("{}/{}", n.tested_types, n.types), "methods": format!("{}/{}", n.tested_methods, n.methods)})).collect::<Vec<_>>(),
            "types": self.types.iter().take(max_types).map(|t| serde_json::json!({"type": t.name, "file": t.file, "tests": t.tests.len(), "untestedMethods": t.untested_methods().count(), "methods": t.methods.len(), "risk": round1(t.risk), "measuredPct": t.measured_pct.map(round1)})).collect::<Vec<_>>(),
            "truncated": self.types.len() > max_types,
            "notes": self.notes,
        })
    }
}

fn round1(x: f64) -> f64 {
    (x * 10.0).round() / 10.0
}

/// Commits per file in the last `days` days (`git log --since … --name-only`).
pub fn churn(root: &Path, days: u32) -> HashMap<String, usize> {
    let mut out = HashMap::new();
    let Ok(log) = crate::worktree::git(root, &["log", &format!("--since={days}.days"), "--name-only", "--format=", "--", "Assets"]) else { return out };
    for l in log.lines().map(str::trim).filter(|l| !l.is_empty()) {
        *out.entry(l.replace('\\', "/")).or_insert(0) += 1;
    }
    out
}

/// Risk score (see module docs).
pub fn risk_score(complexity: usize, churn: usize, tests: usize, methods: usize, untested_methods: usize) -> f64 {
    let untested = if tests == 0 { 1.0 } else if methods == 0 { 0.25 } else { 0.25 + 0.75 * untested_methods as f64 / methods as f64 };
    complexity as f64 * (1.0 + (1.0 + churn as f64).ln()) * untested
}

const UNITY_BASES: &[&str] = &["MonoBehaviour", "ScriptableObject", "NetworkBehaviour", "StateMachineBehaviour", "UIBehaviour"];

/// Build the report from a discovery (pure; `churn` and `measured` passed in).
pub fn build(disc: Discovery, churn: &HashMap<String, usize>, measured: Option<opencover::Measured>, days: u32) -> CoverageReport {
    let mut r = CoverageReport { measured, churn_days: days, ..Default::default() };
    // test class → referenced names
    let mut refs_by_type: HashMap<&str, Vec<&discover::TestClass>> = HashMap::new();
    let type_names: HashSet<&str> = disc.types.iter().map(|(t, _)| t.name.as_str()).collect();
    for tc in &disc.test_classes {
        for n in &tc.type_refs {
            if type_names.contains(n.as_str()) {
                refs_by_type.entry(n.as_str()).or_default().push(tc);
            }
        }
    }
    let classes: HashMap<&str, &TypeInfo> = disc.types.iter().map(|(t, _)| (t.name.as_str(), t)).collect();
    let is_unity = |t: &TypeInfo| {
        let mut cur = t;
        for _ in 0..8 {
            let Some(b) = cur.bases.first() else { return false };
            if UNITY_BASES.contains(&b.as_str()) {
                return true;
            }
            match classes.get(b.as_str()) {
                Some(next) => cur = next,
                None => return b.ends_with("Behaviour") || b.ends_with("Behavior"),
            }
        }
        false
    };
    for (t, asm) in &disc.types {
        if !t.public || matches!(t.kind.as_str(), "enum") {
            continue;
        }
        let testers = refs_by_type.get(t.name.as_str()).cloned().unwrap_or_default();
        let mut tests: Vec<String> = testers.iter().flat_map(|c| c.tests.iter().map(|x| x.id.clone())).collect();
        tests.sort();
        tests.dedup();
        let methods: Vec<MethodCov> = t.methods.iter().filter(|m| m.public).map(|m| MethodCov { name: m.name.clone(), line: m.line, complexity: m.complexity, tested: testers.iter().any(|c| c.names.contains(&m.name)) }).collect();
        let ch = churn.get(&t.file).copied().unwrap_or(0);
        let untested = methods.iter().filter(|m| !m.tested).count();
        let measured_pct = r.measured.as_ref().and_then(|m| m.files.get(&t.file)).map(|f| f.pct());
        r.types.push(TypeCov {
            name: t.name.clone(),
            namespace: t.namespace.clone(),
            kind: t.kind.clone(),
            file: t.file.clone(),
            line: t.line,
            assembly: asm.clone(),
            public: t.public,
            unity_object: is_unity(t),
            risk: risk_score(t.complexity, ch, tests.len(), methods.len(), untested),
            methods,
            tests,
            complexity: t.complexity,
            churn: ch,
            measured_pct,
        });
    }
    r.types.sort_by(|a, b| b.risk.partial_cmp(&a.risk).unwrap_or(std::cmp::Ordering::Equal).then_with(|| a.name.cmp(&b.name)));
    r.tests = disc.test_classes.iter().flat_map(|c| c.tests.iter().cloned()).collect();
    r.summary = Summary {
        types: r.types.len(),
        tested_types: r.types.iter().filter(|t| t.tested()).count(),
        public_methods: r.types.iter().map(|t| t.methods.len()).sum(),
        tested_methods: r.types.iter().map(|t| t.methods.iter().filter(|m| m.tested).count()).sum(),
        tests: r.tests.len(),
        edit_mode: r.tests.iter().filter(|t| t.kind == TestKind::EditMode).count(),
        play_mode: r.tests.iter().filter(|t| t.kind == TestKind::PlayMode).count(),
        test_assemblies: disc.test_assemblies.clone(),
    };
    // ---- folder tree
    let mut folders: BTreeMap<String, Node> = BTreeMap::new();
    let mut counted_files: HashSet<&str> = HashSet::new();
    for t in &r.types {
        let segs: Vec<&str> = t.file.split('/').collect();
        let file_lines = r.measured.as_ref().and_then(|m| m.files.get(&t.file)).cloned();
        let first_for_file = counted_files.insert(t.file.as_str());
        for n in 1..segs.len() {
            let path = segs[..n].join("/");
            let e = folders.entry(path.clone()).or_insert_with(|| Node { path, depth: n - 1, ..Default::default() });
            e.types += 1;
            e.tested_types += t.tested() as usize;
            e.methods += t.methods.len();
            e.tested_methods += t.methods.iter().filter(|m| m.tested).count();
            if let (Some(fl), true) = (&file_lines, first_for_file) {
                e.lines_covered += fl.covered;
                e.lines_total += fl.total;
            }
        }
    }
    r.folders = folders.into_values().collect(); // BTreeMap order = pre-order for '/' paths
    let mut asms: BTreeMap<String, Node> = BTreeMap::new();
    for t in &r.types {
        let e = asms.entry(t.assembly.clone()).or_insert_with(|| Node { path: t.assembly.clone(), ..Default::default() });
        e.types += 1;
        e.tested_types += t.tested() as usize;
        e.methods += t.methods.len();
        e.tested_methods += t.methods.iter().filter(|m| m.tested).count();
    }
    r.assemblies = asms.into_values().collect();
    if disc.skipped_editor_files > 0 {
        r.notes.push(format!("{} editor-only script(s) are not counted (set [coverage] include_editor = true to count them).", disc.skipped_editor_files));
    }
    if disc.test_classes.is_empty() {
        r.notes.push("No tests found yet. Create EditMode tests under Assets/_Project/Tests/EditMode/ (an .asmdef with UNITY_INCLUDE_TESTS) — or select types and click Generate tests.".into());
    }
    r
}

/// Full coverage map for `root` (a project or worktree).
pub fn analyze(root: &Path) -> Result<CoverageReport> {
    let t0 = std::time::Instant::now();
    let cfg = CoverageConfig::load(root);
    let files = collect_cs(root);
    let disc = discover(root, &files, cfg.include_editor);
    let ch = churn(root, cfg.churn_days);
    let measured = match opencover::load(root) {
        Ok(m) => m,
        Err(e) => {
            tracing::warn!("coverage results unreadable: {e:#}");
            None
        }
    };
    let mut r = build(disc, &ch, measured, cfg.churn_days);
    r.package_installed = opencover::package_installed(root);
    if !r.package_installed {
        r.notes.push(format!("Measured line coverage needs Unity's Code Coverage package ({}) — add it in the Package Manager.", opencover::PACKAGE));
    }
    r.ms = t0.elapsed().as_millis();
    Ok(r)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::code_health::guardrails::check::tests::write;

    pub(crate) fn fixture(r: &Path) {
        write(r, "Assets/_Project/Tests/EditMode/Game.Tests.EditMode.asmdef", r#"{"name":"Game.Tests.EditMode","includePlatforms":["Editor"],"defineConstraints":["UNITY_INCLUDE_TESTS"]}"#);
        write(r, "Assets/_Project/Tests/EditMode/WalletTests.cs", "using NUnit.Framework;\npublic class WalletTests {\n  [Test] public void Adds() { var w = new Wallet(); w.Add(1); }\n}\n");
        write(r, "Assets/_Project/Scripts/Core/Core.asmdef", r#"{"name":"Game.Core"}"#);
        write(r, "Assets/_Project/Scripts/Core/Wallet.cs", "public class Wallet {\n  public void Add(int n) { if (n > 0) { } }\n  public bool Spend(int n) { return n > 0 && n < 9; }\n}\n");
        write(r, "Assets/_Project/Scripts/Core/Timer.cs", "public class Timer { public void Tick() { } }");
        write(r, "Assets/_Project/Scripts/Gameplay/Boss.cs", "using UnityEngine;\npublic class Boss : MonoBehaviour {\n  public void Rage() { for (int i = 0; i < 3; i++) { if (i > 1 || i < 0) { } } }\n  void Update() { }\n}\n");
    }

    #[test]
    fn builds_the_map_and_ranks_risk() {
        let d = tempfile::tempdir().unwrap();
        fixture(d.path());
        let r = analyze(d.path()).unwrap();
        let s = &r.summary;
        assert_eq!((s.types, s.tested_types, s.public_methods, s.tested_methods, s.tests, s.edit_mode), (3, 1, 4, 1, 1, 1), "{s:?}");
        let w = r.type_named("Wallet").unwrap();
        assert_eq!(w.tests, vec!["WalletTests.Adds"]);
        assert!(w.methods.iter().find(|m| m.name == "Add").unwrap().tested && !w.methods.iter().find(|m| m.name == "Spend").unwrap().tested);
        assert_eq!(w.assembly, "Game.Core");
        let boss = r.type_named("Boss").unwrap();
        assert!(boss.unity_object && !boss.tested());
        assert_eq!(r.types[0].name, "Boss", "most complex and untested ranks first");
        assert!(boss.risk_reason(90).contains("no tests"));
        let core = r.folders.iter().find(|n| n.path == "Assets/_Project/Scripts/Core").unwrap();
        assert_eq!((core.types, core.tested_types, core.methods, core.tested_methods), (2, 1, 3, 1));
        let top = r.folders.iter().find(|n| n.path == "Assets").unwrap();
        assert_eq!((top.depth, top.types), (0, 3));
        assert!(r.folders.windows(2).all(|w| w[0].path < w[1].path), "pre-order");
        assert_eq!(r.assemblies.iter().map(|a| a.path.as_str()).collect::<Vec<_>>(), vec!["Assembly-CSharp", "Game.Core"]);
        let gaps = r.gaps(10);
        assert_eq!(gaps[0]["type"], "Boss");
        assert!(gaps.iter().any(|g| g["type"] == "Wallet" && g["untested"][0] == "Spend"));
        assert!(!r.package_installed && r.notes.iter().any(|n| n.contains("Code Coverage package")));
        let j = r.to_json(2, 3);
        assert_eq!(j["types"].as_array().unwrap().len(), 2);
        assert_eq!(j["staticReferenceCoverage"]["types"], "1/3 (33%)");
        assert!(j["measuredLineCoverage"].is_null());
    }

    #[test]
    fn risk_formula() {
        assert_eq!(risk_score(10, 0, 0, 2, 2), 10.0);
        assert!(risk_score(10, 9, 0, 2, 2) > risk_score(10, 0, 0, 2, 2), "churn raises risk");
        assert!(risk_score(10, 0, 3, 2, 0) < risk_score(10, 0, 0, 2, 2), "tests lower risk");
        assert!((risk_score(10, 0, 1, 4, 2) - 10.0 * (0.25 + 0.375)).abs() < 1e-9);
    }

    #[test]
    fn churn_counts_commits_per_file() {
        let d = tempfile::tempdir().unwrap();
        let r = d.path();
        let git = |a: &[&str]| crate::worktree::git(r, a).unwrap();
        git(&["init", "-q", "-b", "main"]);
        git(&["config", "user.email", "t@example.com"]);
        git(&["config", "user.name", "t"]);
        write(r, "Assets/A.cs", "class A {}");
        git(&["add", "-A"]);
        git(&["commit", "-qm", "1"]);
        write(r, "Assets/A.cs", "class A { int x; }");
        write(r, "Assets/B.cs", "class B {}");
        git(&["add", "-A"]);
        git(&["commit", "-qm", "2"]);
        let c = churn(r, 90);
        assert_eq!(c.get("Assets/A.cs"), Some(&2));
        assert_eq!(c.get("Assets/B.cs"), Some(&1));
    }

    #[test]
    fn measured_coverage_flows_into_types_and_folders() {
        let d = tempfile::tempdir().unwrap();
        fixture(d.path());
        let xml = r#"<CoverageSession><Modules><Module><Files><File uid="1" fullPath="C:/P/Assets/_Project/Scripts/Core/Wallet.cs"/></Files><Classes><Class><FullName>Wallet</FullName><Methods><Method visited="true"><FileRef uid="1"/><SequencePoints><SequencePoint vc="1" sl="2"/><SequencePoint vc="0" sl="3"/></SequencePoints></Method></Methods></Class></Classes></Module></Modules></CoverageSession>"#;
        let dir = opencover::new_run_dir(d.path(), 5);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("TestCoverageResults_0000.xml"), xml).unwrap();
        let r = analyze(d.path()).unwrap();
        assert_eq!(r.type_named("Wallet").unwrap().measured_pct, Some(50.0));
        let core = r.folders.iter().find(|n| n.path == "Assets/_Project/Scripts/Core").unwrap();
        assert_eq!(core.measured_pct(), Some(50.0));
        assert!((r.measured.as_ref().unwrap().pct() - 50.0).abs() < 1e-9);
    }
}
