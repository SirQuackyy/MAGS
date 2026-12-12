//! Code health: Unity performance lints on C# (tree-sitter), an architecture map (asmdef graph,
//! namespace dependency cycles, oversized "god" classes) and an unused-script / unused-asset
//! finder built from the Unity GUID reference graph.
//!
//! * [`analyze`] — full report for a project root or agent worktree (MCP `code_health`, the
//!   Code health tab).
//! * [`gate`] — merge-gate check: only findings the feature diff *introduces* count; warn-only
//!   unless `.gamedev-agent/project.toml` has `[code_health] gate = "block-high"`.
//! * [`refs::move_to_unused`] — "Move to _Unused/" (file + `.meta`, GUIDs preserved).
//!
//! Everything here is static analysis on files: no Unity Editor, no network.

pub mod arch;
pub mod gate;
pub mod guardrails;
pub mod lints;
pub mod refs;

use anyhow::Result;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::Path;

/// Finding severity (ordered: `Low < Medium < High`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Low,
    Medium,
    High,
}

impl Severity {
    pub fn label(self) -> &'static str {
        match self {
            Severity::Low => "low",
            Severity::Medium => "medium",
            Severity::High => "high",
        }
    }
}

/// Rule catalogue: id, category, default severity, one-line description.
pub const RULES: &[(&str, &str, Severity, &str)] = &[
    ("hot-lookup", "performance", Severity::High, "GameObject.Find* / FindObjectOfType / FindObjectsByType / FindWithTag in Update, FixedUpdate or LateUpdate"),
    ("hot-get-component", "performance", Severity::Medium, "GetComponent* in a per-frame method — cache the reference in Awake/Start"),
    ("hot-camera-main", "performance", Severity::Low, "Camera.main in a per-frame method (cached since 2020.2, still a lookup) — cache it"),
    ("hot-alloc", "allocation", Severity::Medium, "new collection / array / class instance every frame (GC pressure)"),
    ("hot-string", "allocation", Severity::Medium, "string concatenation, interpolation or string.Format every frame (allocates; Format also boxes value types)"),
    ("hot-linq", "allocation", Severity::Medium, "LINQ in a per-frame method (iterator + delegate allocations)"),
    ("hot-closure", "allocation", Severity::Medium, "lambda capturing locals or `this` in a per-frame method (delegate + closure allocation each frame)"),
    ("hot-foreach", "allocation", Severity::Low, "foreach over a non-List/array collection every frame (interface enumerators box; concrete ones only on old Mono)"),
    ("hot-debug-log", "performance", Severity::Medium, "Debug.Log in a per-frame method without #if / [Conditional] (string alloc + stack trace in players)"),
    ("send-message", "performance", Severity::Medium, "SendMessage / BroadcastMessage (reflection, no compile-time checks) — call a method or use an event"),
    ("empty-callback", "performance", Severity::Low, "empty Unity callback — Unity still calls it every frame / on every load"),
    ("tag-compare", "allocation", Severity::Low, "`tag ==` allocates a string — use CompareTag"),
    ("public-field", "style", Severity::Low, "public field on a Unity object — prefer [SerializeField] private (+ a property if other code needs it)"),
    ("asmdef-cycle", "architecture", Severity::High, "assembly definition reference cycle (Unity refuses to compile)"),
    ("namespace-cycle", "architecture", Severity::Medium, "namespaces depend on each other in a cycle (tangled layering)"),
    ("god-class", "architecture", Severity::Medium, "very large class (lines / methods over the threshold) — split responsibilities"),
    ("unused-script", "unused", Severity::Low, "MonoBehaviour/ScriptableObject referenced by no scene, prefab, asset or other script"),
    ("unused-asset", "unused", Severity::Low, "asset not reachable from build scenes, Resources, StreamingAssets, Addressables or project settings"),
];

pub fn rule_category(rule: &str) -> &'static str {
    RULES.iter().find(|r| r.0 == rule).map(|r| r.1).unwrap_or("other")
}

pub fn rule_severity(rule: &str) -> Severity {
    RULES.iter().find(|r| r.0 == rule).map(|r| r.2).unwrap_or(Severity::Low)
}

/// One finding. `key` identifies it without the line number (so the merge gate can tell findings
/// a diff *introduced* from ones that only moved).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub rule: String,
    pub severity: Severity,
    pub file: String,
    pub line: usize,
    pub message: String,
    pub hint: String,
    /// `Class.Method` (or the asset/asmdef the finding is about).
    pub symbol: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub key: String,
}

impl Finding {
    pub fn new(rule: &str, file: &str, line: usize, symbol: &str, message: String, hint: &str) -> Self {
        let key = format!("{symbol}|{message}");
        Self { rule: rule.into(), severity: rule_severity(rule), file: file.into(), line, message, hint: hint.into(), symbol: symbol.into(), key }
    }

    pub fn category(&self) -> &'static str {
        rule_category(&self.rule)
    }
}

/// `[code_health]` in `.gamedev-agent/project.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct HealthConfig {
    /// `warn` (default: log + show, never block), `block-high` (new High findings block the
    /// merge queue) or `off`.
    pub gate: String,
    /// Rule ids to skip entirely.
    pub disabled_rules: Vec<String>,
    /// God-class thresholds.
    pub god_class_lines: usize,
    pub god_class_methods: usize,
    /// Extra path prefixes never reported as unused (e.g. `Assets/Art/Source/`).
    pub keep_paths: Vec<String>,
}

impl Default for HealthConfig {
    fn default() -> Self {
        Self { gate: "warn".into(), disabled_rules: vec![], god_class_lines: 600, god_class_methods: 40, keep_paths: vec![] }
    }
}

impl HealthConfig {
    pub fn load(root: &Path) -> Self {
        crate::capabilities::ProjectCapabilities::feature(root, "code_health")
    }

    pub fn enabled(&self, rule: &str) -> bool {
        !self.disabled_rules.iter().any(|r| r == rule)
    }
}

/// What to analyse.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Only report findings in files under these prefixes (project-relative, `/`-separated).
    pub paths: Vec<String>,
    /// Only these rule ids (empty = all enabled ones).
    pub rules: Vec<String>,
    pub lints: bool,
    pub architecture: bool,
    pub unused: bool,
}

impl Options {
    pub fn all() -> Self {
        Self { lints: true, architecture: true, unused: true, ..Default::default() }
    }

    fn wants(&self, rule: &str, cfg: &HealthConfig) -> bool {
        cfg.enabled(rule) && (self.rules.is_empty() || self.rules.iter().any(|r| r == rule))
    }

    fn in_scope(&self, file: &str) -> bool {
        self.paths.is_empty() || self.paths.iter().any(|p| file.starts_with(p.trim_start_matches("./")))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthStats {
    pub cs_files: usize,
    pub classes: usize,
    pub assets_scanned: usize,
    pub ms: u128,
}

/// Full report.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthReport {
    pub findings: Vec<Finding>,
    pub assemblies: Vec<arch::AsmdefNode>,
    pub asmdef_cycles: Vec<Vec<String>>,
    pub namespace_cycles: Vec<Vec<String>>,
    pub namespace_edges: Vec<(String, String, usize)>,
    pub unused_scripts: Vec<String>,
    pub unused_assets: Vec<refs::UnusedAsset>,
    /// Caveats for the unused lists (e.g. "no scenes in Build Settings — all scenes were roots").
    pub notes: Vec<String>,
    pub stats: HealthStats,
}

impl HealthReport {
    pub fn counts(&self) -> BTreeMap<Severity, usize> {
        let mut m = BTreeMap::new();
        for f in &self.findings {
            *m.entry(f.severity).or_insert(0) += 1;
        }
        m
    }

    /// Findings at `min` severity or above.
    pub fn at_least(&self, min: Severity) -> impl Iterator<Item = &Finding> {
        self.findings.iter().filter(move |f| f.severity >= min)
    }

    /// Compact JSON for MCP answers (findings capped; graph summarised).
    pub fn to_json(&self, max_findings: usize) -> serde_json::Value {
        let counts: BTreeMap<&str, usize> = self.counts().into_iter().map(|(k, v)| (k.label(), v)).collect();
        let mut by_rule: BTreeMap<&str, usize> = BTreeMap::new();
        for f in &self.findings {
            *by_rule.entry(f.rule.as_str()).or_insert(0) += 1;
        }
        serde_json::json!({
            "counts": counts,
            "byRule": by_rule,
            "findings": self.findings.iter().take(max_findings).collect::<Vec<_>>(),
            "truncated": self.findings.len() > max_findings,
            "assemblies": self.assemblies,
            "asmdefCycles": self.asmdef_cycles,
            "namespaceCycles": self.namespace_cycles,
            "unusedScripts": self.unused_scripts,
            "unusedAssets": self.unused_assets.iter().take(max_findings).collect::<Vec<_>>(),
            "notes": self.notes,
            "stats": self.stats,
        })
    }
}

/// Analyse `root` (a Unity project or an agent worktree of one).
pub fn analyze(root: &Path, opts: &Options) -> Result<HealthReport> {
    let t0 = std::time::Instant::now();
    let cfg = HealthConfig::load(root);
    let files = lints::collect_cs(root);
    let project = lints::ProjectModel::build(&files);
    let mut report = HealthReport::default();
    report.stats.cs_files = files.len();
    report.stats.classes = project.class_count();

    if opts.lints {
        for f in &files {
            if !opts.in_scope(&f.path) {
                continue;
            }
            for finding in lints::lint_source(&f.src, &f.path, &project) {
                if opts.wants(&finding.rule, &cfg) {
                    report.findings.push(finding);
                }
            }
        }
    }
    if opts.architecture {
        let a = arch::analyze(root, &files, &cfg);
        report.assemblies = a.assemblies;
        report.asmdef_cycles = a.asmdef_cycles;
        report.namespace_cycles = a.namespace_cycles;
        report.namespace_edges = a.namespace_edges;
        report.findings.extend(a.findings.into_iter().filter(|f| opts.wants(&f.rule, &cfg) && opts.in_scope(&f.file)));
    }
    if opts.unused {
        let u = refs::find_unused(root, &files, &project, &cfg)?;
        report.stats.assets_scanned = u.assets_scanned;
        report.notes.extend(u.notes);
        if opts.wants("unused-script", &cfg) {
            for s in &u.unused_scripts {
                if opts.in_scope(s) {
                    report.findings.push(Finding::new("unused-script", s, 1, s, format!("`{s}` is not referenced by any scene, prefab, asset or other script"), "Delete it or move it to _Unused/ (keeps the .meta and GUID) if nothing loads it by name."));
                }
            }
            report.unused_scripts = u.unused_scripts.into_iter().filter(|s| opts.in_scope(s)).collect();
        }
        if opts.wants("unused-asset", &cfg) {
            report.unused_assets = u.unused_assets.into_iter().filter(|a| opts.in_scope(&a.path)).collect();
        }
    }
    report.findings.sort_by(|a, b| b.severity.cmp(&a.severity).then_with(|| a.file.cmp(&b.file)).then(a.line.cmp(&b.line)));
    report.stats.ms = t0.elapsed().as_millis();
    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rule_catalogue_is_consistent() {
        let mut seen = std::collections::HashSet::new();
        for (id, cat, _, desc) in RULES {
            assert!(seen.insert(*id), "{id}");
            assert!(!cat.is_empty() && !desc.is_empty());
        }
        assert_eq!(rule_severity("hot-lookup"), Severity::High);
        assert_eq!(rule_category("unused-asset"), "unused");
        assert!(Severity::High > Severity::Medium && Severity::Medium > Severity::Low);
    }

    #[test]
    fn config_reads_project_toml() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(HealthConfig::load(d.path()).gate, "warn");
        std::fs::create_dir_all(d.path().join(".gamedev-agent")).unwrap();
        std::fs::write(d.path().join(".gamedev-agent/project.toml"), "[code_health]\ngate = \"block-high\"\ndisabled_rules = [\"public-field\"]\n").unwrap();
        let c = HealthConfig::load(d.path());
        assert_eq!(c.gate, "block-high");
        assert!(!c.enabled("public-field") && c.enabled("hot-alloc"));
        assert_eq!(c.god_class_lines, 600, "unset fields keep defaults");
    }
}
