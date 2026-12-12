//! The go/no-go checklist: one item per quality system the studio already runs, computed from
//! what those systems recorded ([`ReleaseInputs`]), so evaluating is cheap and pure
//! ([`evaluate`] — unit-tested with fake inputs). [`gather`] collects the inputs from the
//! project files and the studio db; the expensive offline checks (license, code health,
//! architecture, coverage, save data, accessibility) run on demand via [`run_offline`] and are
//! cached in `meta` (`release-check:<id>`) with their time, so the checklist shows how old
//! each answer is.

use super::ReleaseSettings;
use crate::db::{now_ms, Db};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

pub const CHECK_IDS: &[&str] = &[
    "tests",
    "compile",
    "golden",
    "soak",
    "perf",
    "build-size",
    "license",
    "accessibility",
    "crashes",
    "save-compat",
    "localization",
    "publish",
    "code-health",
    "architecture",
    "coverage",
];

/// Checks [`run_offline`] can compute without Unity.
pub const OFFLINE_CHECKS: &[&str] = &["license", "accessibility", "save-compat", "code-health", "architecture", "coverage"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CheckStatus {
    Pass,
    Warn,
    Fail,
    NotConfigured,
}

impl CheckStatus {
    pub fn label(self) -> &'static str {
        match self {
            CheckStatus::Pass => "pass",
            CheckStatus::Warn => "warn",
            CheckStatus::Fail => "fail",
            CheckStatus::NotConfigured => "not configured",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Verdict {
    Go,
    GoWithWarnings,
    NoGo,
}

impl Verdict {
    pub fn label(self) -> &'static str {
        match self {
            Verdict::Go => "GO",
            Verdict::GoWithWarnings => "GO (with warnings)",
            Verdict::NoGo => "NO-GO",
        }
    }
}

/// How an item can be refreshed from the Release tab.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RunNow {
    /// Not refreshable here (long-running: open its tab).
    No,
    /// Runs offline in a few seconds ([`run_offline`]).
    Offline,
    /// Needs the Unity Editor (tests, compile, localization tables).
    Unity,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckItem {
    pub id: String,
    pub title: String,
    pub status: CheckStatus,
    pub detail: String,
    /// When the underlying data was produced (ms since epoch), if known.
    pub at_ms: Option<i64>,
    /// Studio tab that owns the data (for "Open").
    pub tab: String,
    pub run_now: RunNow,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Checklist {
    pub items: Vec<CheckItem>,
    pub verdict: Verdict,
    pub generated_ms: i64,
}

impl Checklist {
    pub fn count(&self, s: CheckStatus) -> usize {
        self.items.iter().filter(|i| i.status == s).count()
    }

    pub fn summary(&self) -> String {
        format!(
            "{} — {} pass, {} warn, {} fail, {} not configured",
            self.verdict.label(),
            self.count(CheckStatus::Pass),
            self.count(CheckStatus::Warn),
            self.count(CheckStatus::Fail),
            self.count(CheckStatus::NotConfigured)
        )
    }

    pub fn to_json(&self, now: i64) -> Value {
        json!({
            "verdict": self.verdict,
            "summary": self.summary(),
            "items": self.items.iter().map(|i| json!({
                "id": i.id, "title": i.title, "status": i.status, "detail": i.detail,
                "age": i.at_ms.map(|t| age_label(now, t)), "tab": i.tab, "refresh": i.run_now,
            })).collect::<Vec<_>>(),
        })
    }
}

/// "3 h ago", "2 d ago".
pub fn age_label(now: i64, at: i64) -> String {
    let s = ((now - at).max(0) / 1000) as u64;
    match s {
        0..=89 => "just now".into(),
        90..=5399 => format!("{} min ago", s / 60),
        5400..=172_799 => format!("{} h ago", s / 3600),
        _ => format!("{} d ago", s / 86_400),
    }
}

// ------------------------------------------------------------------ inputs

/// A cached answer and when it was computed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Cached<T> {
    pub at_ms: i64,
    pub value: T,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Counts {
    pub errors: usize,
    pub warnings: usize,
    #[serde(default)]
    pub note: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TestsRun {
    pub at_ms: i64,
    pub passed: u64,
    pub failed: u64,
    pub skipped: u64,
    pub mode: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoldenSummary {
    pub at_ms: i64,
    pub blocking: usize,
    pub views: usize,
    pub summary: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SoakSummary {
    pub id: String,
    pub at_ms: i64,
    pub high: usize,
    pub medium: usize,
    pub crashed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfScene {
    pub scene: String,
    pub at_ms: i64,
    pub p95_ms: Option<f64>,
    pub pass: bool,
    pub alert: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildSummary {
    pub target: String,
    pub at_ms: i64,
    pub ok: bool,
    pub size_bytes: Option<i64>,
    /// Median size of the earlier builds of the same target.
    pub previous_median: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CrashSummary {
    pub open: usize,
    /// Open groups seen in a build of the version being released.
    pub in_this_version: usize,
    pub newest_ms: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LocaleState {
    pub locale: String,
    pub missing: usize,
    pub total: usize,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PublishState {
    pub itch: bool,
    pub steam: bool,
}

/// Everything [`evaluate`] needs. `None` = never produced / not set up.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReleaseInputs {
    pub now_ms: i64,
    /// The version being released (to match crash reports).
    pub version: Option<String>,
    pub tests: Option<TestsRun>,
    pub compile: Option<Cached<usize>>,
    /// `None` = no Tests/Golden/golden.toml.
    pub golden_configured: bool,
    pub golden: Option<GoldenSummary>,
    pub soak: Vec<SoakSummary>,
    pub perf: Vec<PerfScene>,
    pub builds: Vec<BuildSummary>,
    pub license: Option<Cached<Counts>>,
    pub accessibility: Option<Cached<Counts>>,
    pub crashes: Option<CrashSummary>,
    /// `None` = no save snapshots in Tests/Saves (feature unused).
    pub save_configured: bool,
    pub save: Option<Cached<Vec<String>>>,
    /// Target locales configured in [localization].
    pub locales: Vec<String>,
    pub localization: Option<Cached<Vec<LocaleState>>>,
    pub publish: PublishState,
    pub code_health: Option<Cached<Counts>>,
    pub architecture_configured: bool,
    pub architecture: Option<Cached<Counts>>,
    pub coverage: Option<Cached<Counts>>,
}

fn item(id: &str, title: &str, status: CheckStatus, detail: impl Into<String>, at_ms: Option<i64>, tab: &'static str, run_now: RunNow) -> CheckItem {
    CheckItem { id: id.into(), title: title.into(), status, detail: detail.into(), at_ms, tab: tab.into(), run_now }
}

fn stale(now: i64, at: i64, days: u32) -> bool {
    days > 0 && now - at > days as i64 * 86_400_000
}

fn counts_item(id: &str, title: &str, c: &Option<Cached<Counts>>, tab: &'static str, warn_is_fail: bool, never: &str) -> CheckItem {
    match c {
        None => item(id, title, CheckStatus::Warn, never, None, tab, RunNow::Offline),
        Some(Cached { at_ms, value }) => {
            let status = if value.errors > 0 {
                CheckStatus::Fail
            } else if value.warnings > 0 {
                if warn_is_fail {
                    CheckStatus::Fail
                } else {
                    CheckStatus::Warn
                }
            } else {
                CheckStatus::Pass
            };
            let mut d = format!("{} error(s), {} warning(s)", value.errors, value.warnings);
            if !value.note.is_empty() {
                d.push_str(&format!(" — {}", value.note));
            }
            item(id, title, status, d, Some(*at_ms), tab, RunNow::Offline)
        }
    }
}

/// The checklist for `i` (items the user switched off in [release] are dropped).
pub fn evaluate(i: &ReleaseInputs, s: &ReleaseSettings) -> Checklist {
    let now = i.now_ms;
    let mut items = vec![];

    // tests
    items.push(match &i.tests {
        None => item("tests", "Tests", CheckStatus::Warn, "no test run recorded yet — Run now (needs Unity) or let QA run them", None, "Agents", RunNow::Unity),
        Some(t) if t.failed > 0 => item("tests", "Tests", CheckStatus::Fail, format!("{} failed, {} passed ({})", t.failed, t.passed, t.mode), Some(t.at_ms), "Agents", RunNow::Unity),
        Some(t) if t.passed == 0 => item("tests", "Tests", CheckStatus::Warn, "the last run found no tests", Some(t.at_ms), "Agents", RunNow::Unity),
        Some(t) if stale(now, t.at_ms, s.tests_max_age_days) => {
            item("tests", "Tests", CheckStatus::Warn, format!("{} passed, but the run is older than {} days", t.passed, s.tests_max_age_days), Some(t.at_ms), "Agents", RunNow::Unity)
        }
        Some(t) => item("tests", "Tests", CheckStatus::Pass, format!("{} passed, {} skipped ({})", t.passed, t.skipped, t.mode), Some(t.at_ms), "Agents", RunNow::Unity),
    });

    items.push(match &i.compile {
        None => item("compile", "C# compiles", CheckStatus::Warn, "no compile recorded yet — Run now (needs Unity)", None, "Agents", RunNow::Unity),
        Some(c) if c.value > 0 => item("compile", "C# compiles", CheckStatus::Fail, format!("{} compiler error(s)", c.value), Some(c.at_ms), "Agents", RunNow::Unity),
        Some(c) => item("compile", "C# compiles", CheckStatus::Pass, "no compiler errors", Some(c.at_ms), "Agents", RunNow::Unity),
    });

    items.push(if !i.golden_configured {
        item("golden", "Golden images", CheckStatus::NotConfigured, "no Tests/Golden/golden.toml — set it up in the Golden tests tab", None, "Golden tests", RunNow::No)
    } else {
        match &i.golden {
            None => item("golden", "Golden images", CheckStatus::Warn, "configured but never run", None, "Golden tests", RunNow::No),
            Some(g) if g.blocking > 0 => item("golden", "Golden images", CheckStatus::Fail, format!("{} view(s) differ from the baselines — {}", g.blocking, g.summary), Some(g.at_ms), "Golden tests", RunNow::No),
            Some(g) => item("golden", "Golden images", CheckStatus::Pass, g.summary.clone(), Some(g.at_ms), "Golden tests", RunNow::No),
        }
    });

    // soak: findings of runs within the window
    let window: Vec<&SoakSummary> = i.soak.iter().filter(|r| !stale(now, r.at_ms, s.soak_days)).collect();
    items.push(if i.soak.is_empty() {
        item("soak", "Soak test", CheckStatus::Warn, "no soak run yet — run one for an hour or two from the Soak tab", None, "Soak", RunNow::No)
    } else if window.is_empty() {
        let last = i.soak.iter().map(|r| r.at_ms).max();
        item("soak", "Soak test", CheckStatus::Warn, format!("no soak run in the last {} days", s.soak_days), last, "Soak", RunNow::No)
    } else {
        let high: usize = window.iter().map(|r| r.high).sum();
        let crashed = window.iter().filter(|r| r.crashed).count();
        let medium: usize = window.iter().map(|r| r.medium).sum();
        let last = window.iter().map(|r| r.at_ms).max();
        if high > 0 || crashed > 0 {
            item("soak", "Soak test", CheckStatus::Fail, format!("{high} high finding(s), {crashed} crashed run(s) in the last {} days", s.soak_days), last, "Soak", RunNow::No)
        } else if medium > 0 {
            item("soak", "Soak test", CheckStatus::Warn, format!("{medium} medium finding(s) in {} run(s)", window.len()), last, "Soak", RunNow::No)
        } else {
            item("soak", "Soak test", CheckStatus::Pass, format!("{} clean run(s) in the last {} days", window.len(), s.soak_days), last, "Soak", RunNow::No)
        }
    });

    // perf: latest capture per scene against the budget / regression alerts
    items.push(if i.perf.is_empty() {
        item("perf", "Performance budget", CheckStatus::Warn, "no profiler capture yet — QA's profiler gate records one per feature", None, "Performance", RunNow::No)
    } else {
        let over: Vec<String> = i.perf.iter().filter(|p| !p.pass || p.p95_ms.is_some_and(|v| v > s.perf_p95_budget_ms)).map(|p| format!("{} p95 {}", p.scene, p.p95_ms.map(|v| format!("{v:.1} ms")).unwrap_or_else(|| "?".into()))).collect();
        let alerts = i.perf.iter().filter(|p| p.alert.is_some()).count();
        let last = i.perf.iter().map(|p| p.at_ms).max();
        if !over.is_empty() {
            item("perf", "Performance budget", CheckStatus::Fail, format!("over the {:.1} ms p95 budget: {}", s.perf_p95_budget_ms, over.join(", ")), last, "Performance", RunNow::No)
        } else if alerts > 0 {
            item("perf", "Performance budget", CheckStatus::Warn, format!("{alerts} scene(s) regressed against their history"), last, "Performance", RunNow::No)
        } else {
            item("perf", "Performance budget", CheckStatus::Pass, format!("{} scene(s) within {:.1} ms p95", i.perf.len(), s.perf_p95_budget_ms), last, "Performance", RunNow::No)
        }
    });

    items.push(if i.builds.is_empty() {
        item("build-size", "Build size", CheckStatus::Warn, "no build recorded yet", None, "Performance", RunNow::No)
    } else {
        let mut worst: Option<(String, f64)> = None;
        let mut failed = vec![];
        for b in &i.builds {
            if !b.ok {
                failed.push(b.target.clone());
            }
            if let (Some(sz), Some(med)) = (b.size_bytes, b.previous_median) {
                if med > 0.0 {
                    let pct = (sz as f64 - med) / med * 100.0;
                    if worst.as_ref().is_none_or(|(_, w)| pct > *w) {
                        worst = Some((b.target.clone(), pct));
                    }
                }
            }
        }
        let last = i.builds.iter().map(|b| b.at_ms).max();
        if !failed.is_empty() {
            item("build-size", "Build size", CheckStatus::Fail, format!("last build failed: {}", failed.join(", ")), last, "Performance", RunNow::No)
        } else if let Some((t, pct)) = worst.filter(|(_, p)| *p > s.build_size_warn_pct) {
            item("build-size", "Build size", CheckStatus::Warn, format!("{t} is {pct:.0}% bigger than its previous builds"), last, "Performance", RunNow::No)
        } else {
            let sizes: Vec<String> = i.builds.iter().filter_map(|b| b.size_bytes.map(|s| format!("{} {}", b.target, crate::perf::fmt_bytes(s as f64)))).collect();
            item("build-size", "Build size", CheckStatus::Pass, if sizes.is_empty() { "builds succeeded".into() } else { sizes.join(", ") }, last, "Performance", RunNow::No)
        }
    });

    items.push(counts_item("license", "Licenses", &i.license, "Licenses", false, "not audited yet — Run now"));
    items.push(counts_item("accessibility", "Accessibility", &i.accessibility, "Accessibility", false, "not audited yet — Run now (static checks; the Accessibility tab adds live UI colours)"));

    items.push(match &i.crashes {
        None => item("crashes", "Crash reports", CheckStatus::Pass, "no crash reports imported", None, "Crashes", RunNow::No),
        Some(c) if c.in_this_version > 0 => item("crashes", "Crash reports", CheckStatus::Fail, format!("{} open crash group(s) from this version", c.in_this_version), c.newest_ms, "Crashes", RunNow::No),
        Some(c) if c.open > 0 => item("crashes", "Crash reports", CheckStatus::Warn, format!("{} open crash group(s) — file or ignore them", c.open), c.newest_ms, "Crashes", RunNow::No),
        Some(c) => item("crashes", "Crash reports", CheckStatus::Pass, "no open crash groups", c.newest_ms, "Crashes", RunNow::No),
    });

    items.push(if !i.save_configured {
        item("save-compat", "Save compatibility", CheckStatus::NotConfigured, "no save schema snapshots (Tests/Saves) — snapshot your save format before the first release", None, "Balance", RunNow::Offline)
    } else {
        match &i.save {
            None => item("save-compat", "Save compatibility", CheckStatus::Warn, "not checked yet — Run now", None, "Balance", RunNow::Offline),
            Some(c) if !c.value.is_empty() => item("save-compat", "Save compatibility", CheckStatus::Fail, c.value.join("; "), Some(c.at_ms), "Balance", RunNow::Offline),
            Some(c) => item("save-compat", "Save compatibility", CheckStatus::Pass, "every shipped save version migrates to the current one", Some(c.at_ms), "Balance", RunNow::Offline),
        }
    });

    items.push(if i.locales.is_empty() {
        item("localization", "Localization", CheckStatus::NotConfigured, "no target locales in [localization]", None, "Localization", RunNow::Unity)
    } else {
        match &i.localization {
            None => item("localization", "Localization", CheckStatus::Warn, format!("{} locale(s) configured, completeness not checked — Run now (needs Unity)", i.locales.len()), None, "Localization", RunNow::Unity),
            Some(c) => {
                let gaps: Vec<String> = c.value.iter().filter(|l| l.missing > 0).map(|l| format!("{} {} missing", l.locale, l.missing)).collect();
                if gaps.is_empty() {
                    item("localization", "Localization", CheckStatus::Pass, format!("{} locale(s) complete", c.value.len()), Some(c.at_ms), "Localization", RunNow::Unity)
                } else {
                    item("localization", "Localization", CheckStatus::Warn, gaps.join(", "), Some(c.at_ms), "Localization", RunNow::Unity)
                }
            }
        }
    });

    items.push(if i.publish.itch || i.publish.steam {
        let mut where_ = vec![];
        if i.publish.itch {
            where_.push("itch.io");
        }
        if i.publish.steam {
            where_.push("Steam");
        }
        item("publish", "Store settings", CheckStatus::Pass, format!("{} set up", where_.join(" + ")), None, "Ship", RunNow::No)
    } else if s.require_publish_settings {
        item("publish", "Store settings", CheckStatus::Warn, "neither itch.io nor Steam is set up in the Ship tab", None, "Ship", RunNow::No)
    } else {
        item("publish", "Store settings", CheckStatus::NotConfigured, "publishing is not set up", None, "Ship", RunNow::No)
    });

    items.push(counts_item("code-health", "Code health", &i.code_health, "Code health", false, "not analysed yet — Run now"));
    items.push(if !i.architecture_configured {
        item("architecture", "Architecture rules", CheckStatus::NotConfigured, "no .gamedev-agent/architecture.toml", None, "Architecture", RunNow::Offline)
    } else {
        counts_item("architecture", "Architecture rules", &i.architecture, "Architecture", false, "not checked yet — Run now")
    });
    items.push(counts_item("coverage", "Test coverage", &i.coverage, "Coverage", false, "not measured yet — Run now"));

    items.retain(|it| !s.disabled.iter().any(|d| d == &it.id));
    let verdict = if items.iter().any(|i| i.status == CheckStatus::Fail) {
        Verdict::NoGo
    } else if items.iter().any(|i| i.status == CheckStatus::Warn) {
        Verdict::GoWithWarnings
    } else {
        Verdict::Go
    };
    Checklist { items, verdict, generated_ms: now }
}

// ------------------------------------------------------------------ gathering

const CACHE_PREFIX: &str = "release-check:";

pub fn cache_key(id: &str) -> String {
    format!("{CACHE_PREFIX}{id}")
}

pub fn load_cached<T: for<'de> Deserialize<'de>>(db: &Db, id: &str) -> Option<Cached<T>> {
    db.meta_get(&cache_key(id)).ok().flatten().and_then(|s| serde_json::from_str(&s).ok())
}

pub fn store_cached<T: Serialize>(db: &Db, id: &str, value: &T) -> anyhow::Result<()> {
    db.meta_set(&cache_key(id), &serde_json::to_string(&Cached { at_ms: now_ms(), value })?)
}

/// Latest telemetry row of `kind` (ts, value, data).
pub fn latest_telemetry(db: &Db, kind: &str) -> Option<(i64, Option<f64>, Value)> {
    db.with(|c| {
        c.query_row("SELECT ts_ms, value, data FROM telemetry WHERE kind=?1 ORDER BY id DESC LIMIT 1", [kind], |r| {
            let data: Option<String> = r.get(2)?;
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<f64>>(1)?, data.and_then(|d| serde_json::from_str(&d).ok()).unwrap_or(Value::Null)))
        })
    })
    .ok()
}

/// Telemetry kinds recorded by the MCP server's `unity_run_tests` / `unity_compile` (and the Release tab's Run now).
pub const TESTS_KIND: &str = "unity_tests";
pub const COMPILE_KIND: &str = "unity_compile";

pub fn tests_from_result(at_ms: i64, mode: &str, r: &Value) -> TestsRun {
    let n = |k: &str| r.get(k).and_then(Value::as_u64).unwrap_or(0);
    TestsRun { at_ms, passed: n("passed"), failed: n("failed"), skipped: n("skipped"), mode: mode.to_owned() }
}

pub fn compile_errors(r: &Value) -> usize {
    r.get("errors").and_then(Value::as_array).map(Vec::len).unwrap_or(0)
}

/// Record a test run (called by the MCP tool and the Release tab).
pub fn record_tests(db: &Db, idea: Option<&str>, role: Option<crate::roles::Role>, mode: &str, r: &Value) {
    let failed = r.get("failed").and_then(Value::as_u64).unwrap_or(0) as f64;
    let data = json!({"mode": mode, "passed": r.get("passed"), "failed": r.get("failed"), "skipped": r.get("skipped")});
    let _ = db.telemetry(idea, None, role, TESTS_KIND, Some(failed), Some(&data));
}

pub fn record_compile(db: &Db, idea: Option<&str>, role: Option<crate::roles::Role>, r: &Value) {
    let errors = compile_errors(r);
    let _ = db.telemetry(idea, None, role, COMPILE_KIND, Some(errors as f64), Some(&json!({"errors": errors})));
}

/// Collect the cheap inputs (files + db + cached answers). Never talks to Unity.
pub fn gather(root: &Path, db: &Db, version: Option<String>) -> ReleaseInputs {
    let now = now_ms();
    let mut i = ReleaseInputs { now_ms: now, version: version.clone(), ..Default::default() };

    // tests / compile: only runs on the project itself (feature runs live in their worktrees)
    if let Some((ts, _, data)) = latest_telemetry(db, TESTS_KIND) {
        i.tests = Some(tests_from_result(ts, data["mode"].as_str().unwrap_or("tests"), &data));
    }
    if let Some((ts, v, _)) = latest_telemetry(db, COMPILE_KIND) {
        i.compile = Some(Cached { at_ms: ts, value: v.unwrap_or(0.0) as usize });
    }

    i.golden_configured = root.join("Tests/Golden/golden.toml").is_file();
    if let Some(r) = crate::golden::list_runs(root).into_iter().find(|r| r.idea.is_none() && r.finished_ms.is_some()) {
        i.golden = Some(GoldenSummary { at_ms: r.finished_ms.unwrap_or(r.started_ms), blocking: r.blocking().len(), views: r.views.len(), summary: r.summary() });
    }

    for r in crate::soak::list_runs(root) {
        let Some(a) = &r.analysis else { continue };
        let high = a.findings.iter().filter(|f| f.severity == crate::soak::Severity::High).count();
        let medium = a.findings.iter().filter(|f| f.severity == crate::soak::Severity::Medium).count();
        let crashed = matches!(r.status, crate::soak::RunStatus::Crashed);
        i.soak.push(SoakSummary { id: r.id.clone(), at_ms: r.finished_ms.unwrap_or(r.started_ms), high, medium, crashed });
    }

    if let Ok(h) = crate::perf::perf_history(db, 1) {
        for (scene, runs) in h {
            if let Some(r) = runs.last() {
                i.perf.push(PerfScene { scene, at_ms: r.ts_ms, p95_ms: r.p95_ms, pass: r.pass, alert: r.alert.clone() });
            }
        }
    }
    if let Ok(h) = crate::perf::build_history(db, 6) {
        for (target, runs) in h {
            let Some((last, prev)) = runs.split_last() else { continue };
            let sizes: Vec<f64> = prev.iter().filter(|b| b.ok).filter_map(|b| b.size_bytes.map(|s| s as f64)).collect();
            i.builds.push(BuildSummary { target, at_ms: last.ts_ms, ok: last.ok, size_bytes: last.size_bytes, previous_median: crate::perf::median(&sizes) });
        }
    }

    i.license = load_cached(db, "license");
    i.accessibility = load_cached(db, "accessibility");

    if let Ok(groups) = crate::crashes::groups(db, Some("open")) {
        if !groups.is_empty() || crate::crashes::groups(db, None).map(|g| !g.is_empty()).unwrap_or(false) {
            let this = version.as_deref().map(|v| groups.iter().filter(|g| g.build_version.as_deref() == Some(v)).count()).unwrap_or(0);
            i.crashes = Some(CrashSummary { open: groups.len(), in_this_version: this, newest_ms: groups.iter().map(|g| g.last_ms).max() });
        }
    }

    i.save_configured = !crate::save_schema::list_snapshots(root).is_empty();
    i.save = load_cached(db, "save-compat");

    i.locales = crate::l10n::L10nSettings::load(root).locales;
    i.localization = load_cached(db, "localization");

    if let Ok(ship) = crate::project_settings::ShipSettings::load(root) {
        i.publish = PublishState { itch: ship.publish.itch.configured(), steam: ship.publish.steam.configured() };
    }

    i.code_health = load_cached(db, "code-health");
    i.architecture_configured = root.join(".gamedev-agent/architecture.toml").is_file();
    i.architecture = load_cached(db, "architecture");
    i.coverage = load_cached(db, "coverage");
    i
}

/// Run one offline check now and cache its answer (seconds on a big project — call it off the UI thread).
pub fn run_offline(root: &Path, db: &Db, id: &str) -> anyhow::Result<()> {
    match id {
        "license" => {
            let a = crate::licenses::audit(root, &crate::licenses::LicenseSettings::load(root));
            let (e, w, _) = a.counts();
            store_cached(db, id, &Counts { errors: e, warnings: w, note: format!("{} item(s)", a.items.len()) })
        }
        "accessibility" => {
            let r = studio_media::a11y_audit::audit(root, &studio_media::a11y_audit::AuditOptions::default(), &studio_media::a11y_audit::LiveInputs::default())?;
            store_cached(db, id, &Counts { errors: r.counts.errors, warnings: r.counts.warnings, note: "static checks".into() })
        }
        "save-compat" => {
            // full check: every C# file counts as touched, and the snapshot folder too
            let mut changed: Vec<String> = crate::save_schema::csharp_sources(root).into_iter().map(|(p, _)| p).collect();
            changed.push(format!("{}/schema", crate::save_schema::SAVES_DIR));
            let problems = crate::save_schema::merge_gate_check(root, &changed);
            store_cached(db, id, &problems)
        }
        "code-health" => {
            let opts = crate::code_health::Options { lints: true, architecture: true, unused: false, ..Default::default() };
            let r = crate::code_health::analyze(root, &opts)?;
            let high = r.findings.iter().filter(|f| f.severity == crate::code_health::Severity::High).count();
            let medium = r.findings.iter().filter(|f| f.severity == crate::code_health::Severity::Medium).count();
            let cycles = r.asmdef_cycles.len();
            store_cached(db, id, &Counts { errors: high + cycles, warnings: medium, note: format!("{} finding(s), {cycles} assembly cycle(s)", r.findings.len()) })
        }
        "architecture" => {
            let Some(cfg) = crate::code_health::guardrails::ArchitectureConfig::load(root)? else {
                return store_cached(db, id, &Counts { errors: 0, warnings: 0, note: "no rules".into() });
            };
            let r = crate::code_health::guardrails::check::analyze(root, &cfg, &Default::default())?;
            store_cached(
                db,
                id,
                &Counts { errors: r.count(crate::code_health::guardrails::Action::Block), warnings: r.count(crate::code_health::guardrails::Action::Warn), note: format!("{} file(s) checked", r.files) },
            )
        }
        "coverage" => {
            let r = crate::coverage::analyze(root)?;
            let untested = r.types.iter().filter(|t| !t.tested()).count();
            let note = format!("{:.0}% of {} public type(s) referenced by a test", crate::coverage::pct(r.summary.tested_types, r.summary.types), r.summary.types);
            // advisory: untested public API never blocks a release on its own
            store_cached(db, id, &Counts { errors: 0, warnings: usize::from(untested > 0), note: if untested > 0 { format!("{note}; {untested} untested") } else { note } })
        }
        other => anyhow::bail!("`{other}` is not an offline check (offline: {})", OFFLINE_CHECKS.join(", ")),
    }
}

/// Localization completeness from exported string tables (the Release tab exports them via the bridge).
pub fn localization_state(tables: &crate::l10n::Tables, source: &str, targets: &[String]) -> Vec<LocaleState> {
    let total: usize = tables.collections.iter().map(|c| c.entries.len()).sum();
    let missing = crate::l10n::missing(tables, source, targets);
    targets
        .iter()
        .map(|l| LocaleState { locale: l.clone(), missing: missing.iter().filter(|m| m.locales.contains(l)).count(), total })
        .collect()
}
