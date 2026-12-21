//! Playtest capture → regression tests.
//!
//! The Unity bridge's `input_record` command (Agent Studio window **Record playtest**, the app's
//! Playtests tab, or the QA agent's `unity_input_record` tool) writes
//! `Tests/Replays/<name>/{replay.json, log.json, shots/*.png}`. This module
//!
//! * indexes those recordings (plus hand-written `Tests/Replays/*.json` replays),
//! * turns one into a QA & Telemetry quick task that writes `expect.json` (and, where the
//!   recorded errors point at testable logic, a Play Mode test),
//! * replays all of them on demand or after a merge into your project, evaluates
//!   `expect.json` (default: no console errors during the replay) and files a backlog bug for
//!   every failure with the error, the replay name and the nearest screenshot.
//!
//! Settings live in `.gamedev-agent/project.toml` under `[playtest]`.

use crate::blueprint::{Architecture, BlueprintTask, FeatureBlueprint, ScopeEstimate, QUICK_EDIT_TASK};
use crate::capabilities::ProjectCapabilities;
use crate::db::BacklogStatus;
use crate::engine::Studio;
use crate::events::Level;
use crate::unity::{CallOptions, UnityBridge};
use crate::Role;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

pub const REPLAYS_DIR: &str = "Tests/Replays";
pub const EXPECT_FILE: &str = "expect.json";
/// Where the last "Replay all playtests" report is written.
pub const LAST_RUN: &str = ".gamedev-studio/playtests/last-run.json";
const SETTINGS_TABLE: &str = "playtest";

// ------------------------------------------------------------------ settings

/// `[playtest]` in `.gamedev-agent/project.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PlaytestSettings {
    /// Replay every playtest after a feature is merged into your project.
    pub replay_after_merge: bool,
    /// Screenshot interval for new recordings (seconds of game time; 0 = none).
    pub screenshot_every_sec: f64,
    /// Backlog priority (1 = highest) of bugs filed for failing replays.
    pub bug_priority: i64,
}

impl Default for PlaytestSettings {
    fn default() -> Self {
        Self { replay_after_merge: false, screenshot_every_sec: 5.0, bug_priority: 2 }
    }
}

impl PlaytestSettings {
    pub fn load(root: &Path) -> Self {
        ProjectCapabilities::feature(root, SETTINGS_TABLE)
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        ProjectCapabilities::set_feature(root, SETTINGS_TABLE, self)
    }
}

// ------------------------------------------------------------------ recordings

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LoggedError {
    /// Game seconds since the recording started.
    pub t: f64,
    pub level: String,
    pub message: String,
    pub stack: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shot {
    pub t: f64,
    /// Relative to the recording folder (`shots/003_15.0s.png`).
    pub file: String,
}

/// `log.json` written next to `replay.json` by `input_record`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct PlaytestLog {
    pub version: u32,
    pub name: String,
    pub scene: String,
    pub started_utc_ms: i64,
    pub ended_utc_ms: i64,
    pub duration_s: f64,
    pub unity_version: String,
    pub frames: u64,
    pub events: u64,
    pub truncated: bool,
    pub warnings: u64,
    pub errors: Vec<LoggedError>,
    pub shots: Vec<Shot>,
    pub replay: String,
    pub stop_reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Range {
    pub min: Option<f64>,
    pub max: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PositionCheck {
    pub value: [f64; 3],
    pub tolerance: f64,
}

/// `expect.json`: what a replay must still do (written by the QA agent's regression task).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Expectations {
    pub version: u32,
    pub scene_path: Option<String>,
    pub probe_object_path: Option<String>,
    pub time_scale: Option<f64>,
    /// Console errors/exceptions/asserts allowed during the replay (default 0).
    pub max_console_errors: u32,
    /// Message fragments that must never appear (the bug this replay guards against).
    pub forbidden_errors: Vec<String>,
    pub peak_speed: Option<Range>,
    pub avg_speed: Option<Range>,
    pub final_position: Option<PositionCheck>,
    pub notes: String,
}

/// One replayable recording under `Tests/Replays/`.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Playtest {
    pub name: String,
    /// Project-relative folder (`Tests/Replays/<name>`); for a bare `Tests/Replays/x.json` this is `Tests/Replays`.
    pub rel_dir: String,
    /// Project-relative replay file.
    pub replay: String,
    pub log: Option<PlaytestLog>,
    pub expect: Option<Expectations>,
    /// Replay `duration` (or last event + 0.5 s).
    pub duration_s: f64,
    pub events: usize,
    pub modified_ms: i64,
}

impl Playtest {
    pub fn errors(&self) -> &[LoggedError] {
        self.log.as_ref().map(|l| l.errors.as_slice()).unwrap_or(&[])
    }

    pub fn shots(&self) -> &[Shot] {
        self.log.as_ref().map(|l| l.shots.as_slice()).unwrap_or(&[])
    }

    /// Scene to replay in: `expect.json` → recording → none (the open scene).
    pub fn scene(&self) -> Option<String> {
        self.expect
            .as_ref()
            .and_then(|e| e.scene_path.clone())
            .or_else(|| self.log.as_ref().map(|l| l.scene.clone()))
            .filter(|s| s.ends_with(".unity"))
    }

    /// The screenshot taken closest before `t` (else the first one after it).
    pub fn nearest_shot(&self, t: f64) -> Option<&Shot> {
        let shots = self.shots();
        shots
            .iter()
            .filter(|s| s.t <= t + 1e-6)
            .max_by(|a, b| a.t.total_cmp(&b.t))
            .or_else(|| shots.iter().min_by(|a, b| a.t.total_cmp(&b.t)))
    }

    /// Project-relative path of a shot.
    pub fn shot_rel(&self, shot: &Shot) -> String {
        format!("{}/{}", self.rel_dir, shot.file)
    }

    pub fn shot_path(&self, root: &Path, shot: &Shot) -> Option<PathBuf> {
        let path = Path::new(&shot.file);
        let name = path.strip_prefix("shots").ok()?;
        if !matches!(name.components().next(), Some(Component::Normal(_)))
            || name.components().count() != 1
            || !path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        {
            return None;
        }
        recording_file(root, Path::new(&self.shot_rel(shot)))
    }

    /// List thumbnail: the shot nearest the first error, else the middle one (must exist).
    pub fn thumbnail(&self, root: &Path) -> Option<PathBuf> {
        let shots = self.shots();
        let pick = match self.errors().first() {
            Some(e) => self.nearest_shot(e.t),
            None => shots.get(shots.len() / 2),
        }?;
        self.shot_path(root, pick)
    }

    /// Captures followed by the available recording documents. Read the
    /// bytes needed to open one bounded Review set and pin each file digest.
    pub fn preview_files(&self, root: &Path) -> Vec<crate::tool_preview::Asset> {
        const FILE_LIMIT: u64 = 16 * 1024 * 1024;
        let mut remaining = 64 * 1024 * 1024;
        let captures = self.shots().iter().take(510).filter_map(|shot| self.shot_path(root, shot));
        let log = Path::new(&self.rel_dir).join("log.json");
        let docs = self.log.iter().map(|_| log.as_path())
            .chain(std::iter::once(Path::new(&self.replay)))
            .filter_map(|path| recording_file(root, path));
        let mut seen = std::collections::HashSet::new();
        let mut assets = Vec::new();
        for file in captures.chain(docs) {
            let Ok(relative) = file.strip_prefix(root) else { continue };
            if !seen.insert(relative.to_owned()) {
                continue;
            }
            let cap = FILE_LIMIT.min(remaining);
            let mut data = Vec::new();
            let Ok(file) = std::fs::File::open(&file) else { continue };
            if !file.metadata().is_ok_and(|meta| meta.len() <= cap)
                || file.take(cap + 1).read_to_end(&mut data).is_err()
                || data.len() as u64 > cap || data.is_empty()
            {
                continue;
            }
            remaining -= data.len() as u64;
            assets.push(crate::tool_preview::Asset {
                relative: relative.to_owned(),
                sha256: crate::golden::sha256_hex(&data),
            });
            if remaining == 0 { break; }
        }
        assets
    }
}

fn recording_file(root: &Path, relative: &Path) -> Option<PathBuf> {
    let tail = relative.strip_prefix(REPLAYS_DIR).ok()?;
    if tail.as_os_str().is_empty() || !tail.components().all(|part| matches!(part, Component::Normal(_))) {
        return None;
    }
    let file = root.join(relative);
    let resolved = file.canonicalize().ok()?;
    if resolved != root.canonicalize().ok()?.join(relative) || !resolved.is_file() {
        return None;
    }
    Some(file)
}

fn read_json<T: serde::de::DeserializeOwned>(p: &Path) -> Option<T> {
    serde_json::from_str(&std::fs::read_to_string(p).ok()?).ok()
}

fn mtime_ms(p: &Path) -> i64 {
    std::fs::metadata(p)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// `(duration, events)` of a replay file; `None` when it is not a replay.
fn replay_info(p: &Path) -> Option<(f64, usize)> {
    let v: Value = read_json(p)?;
    let events = v.get("events")?.as_array()?;
    let last = events.iter().filter_map(|e| e["t"].as_f64()).fold(0.0, f64::max);
    let duration = v["duration"].as_f64().unwrap_or(last + 0.5).max(last);
    Some((duration, events.len()))
}

/// Every recording under `Tests/Replays/`, newest first.
pub fn list(root: &Path) -> Vec<Playtest> {
    let dir = root.join(REPLAYS_DIR);
    let Ok(rd) = std::fs::read_dir(&dir) else { return vec![] };
    let mut out = vec![];
    for e in rd.flatten() {
        let path = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            let replay = path.join("replay.json");
            let Some((duration_s, events)) = replay_info(&replay) else { continue };
            let log: Option<PlaytestLog> = read_json(&path.join("log.json"));
            out.push(Playtest {
                name: name.clone(),
                rel_dir: format!("{REPLAYS_DIR}/{name}"),
                replay: format!("{REPLAYS_DIR}/{name}/replay.json"),
                duration_s: log.as_ref().map(|l| l.duration_s).filter(|d| *d > 0.0).unwrap_or(duration_s),
                events,
                log,
                expect: read_json(&path.join(EXPECT_FILE)),
                modified_ms: mtime_ms(&replay),
            });
        } else if name.ends_with(".json") && !name.ends_with(".expect.json") {
            let Some((duration_s, events)) = replay_info(&path) else { continue };
            let stem = name.trim_end_matches(".json").to_owned();
            out.push(Playtest {
                expect: read_json(&dir.join(format!("{stem}.expect.json"))),
                name: stem,
                rel_dir: REPLAYS_DIR.to_owned(),
                replay: format!("{REPLAYS_DIR}/{name}"),
                log: None,
                duration_s,
                events,
                modified_ms: mtime_ms(&path),
            });
        }
    }
    out.sort_by(|a, b| b.modified_ms.cmp(&a.modified_ms).then(a.name.cmp(&b.name)));
    out
}

/// Where a recording's `expect.json` lives.
pub fn expect_rel(p: &Playtest) -> String {
    if p.rel_dir == REPLAYS_DIR {
        format!("{REPLAYS_DIR}/{}.expect.json", p.name)
    } else {
        format!("{}/{EXPECT_FILE}", p.rel_dir)
    }
}

// ------------------------------------------------------------------ evaluation

/// A `console` entry from the bridge.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ConsoleEntry {
    pub utc_ms: i64,
    pub level: String,
    pub message: String,
    pub stack: String,
}

impl ConsoleEntry {
    pub fn is_error(&self) -> bool {
        matches!(self.level.as_str(), "error" | "exception" | "assert")
    }
}

fn first_line(s: &str) -> &str {
    s.lines().next().unwrap_or(s).trim()
}

fn check_range(what: &str, v: Option<f64>, r: &Option<Range>, out: &mut Vec<String>) {
    let Some(r) = r else { return };
    let Some(v) = v else {
        out.push(format!("{what}: no value (was the probe object found?)"));
        return;
    };
    if let Some(min) = r.min.filter(|m| v < *m) {
        out.push(format!("{what} {v:.3} is below the expected minimum {min:.3}"));
    }
    if let Some(max) = r.max.filter(|m| v > *m) {
        out.push(format!("{what} {v:.3} is above the expected maximum {max:.3}"));
    }
}

/// Failures of one replay run (`input_replay` result + console entries logged during it).
pub fn evaluate(exp: &Expectations, result: &Value, console: &[ConsoleEntry]) -> Vec<String> {
    let mut out = vec![];
    let errors: Vec<&ConsoleEntry> = console.iter().filter(|e| e.is_error()).collect();
    if errors.len() > exp.max_console_errors as usize {
        out.push(format!(
            "{} console error(s) during the replay (allowed {}); first: {}",
            errors.len(),
            exp.max_console_errors,
            first_line(&errors[0].message)
        ));
    }
    for pat in exp.forbidden_errors.iter().filter(|p| !p.trim().is_empty()) {
        if let Some(e) = console.iter().find(|e| e.message.contains(pat.as_str())) {
            out.push(format!("forbidden error is back (`{pat}`): {}", first_line(&e.message)));
        }
    }
    check_range("peak speed", result["peakSpeed"].as_f64(), &exp.peak_speed, &mut out);
    check_range("average speed", result["avgSpeed"].as_f64(), &exp.avg_speed, &mut out);
    if let Some(fp) = &exp.final_position {
        let last = result["samples"].as_array().and_then(|s| s.last()).and_then(|s| s["position"].as_array());
        match last.map(|p| p.iter().filter_map(Value::as_f64).collect::<Vec<_>>()) {
            Some(p) if p.len() == 3 => {
                let d = ((p[0] - fp.value[0]).powi(2) + (p[1] - fp.value[1]).powi(2) + (p[2] - fp.value[2]).powi(2)).sqrt();
                if d > fp.tolerance.max(0.0) {
                    out.push(format!(
                        "final probe position [{:.2}, {:.2}, {:.2}] is {d:.2} m from the expected [{:.2}, {:.2}, {:.2}] (tolerance {:.2})",
                        p[0], p[1], p[2], fp.value[0], fp.value[1], fp.value[2], fp.tolerance
                    ));
                }
            }
            _ => out.push("final position: no probe samples (probe object not found)".into()),
        }
    }
    out
}

/// Marker in bug prompts so one failing replay never files duplicate open bugs.
pub fn bug_marker(name: &str) -> String {
    format!("[playtest:{name}]")
}

fn errors_block(p: &Playtest, max: usize) -> String {
    let errs = p.errors();
    if errs.is_empty() {
        return "none — the recorded run was clean".into();
    }
    let mut s: Vec<String> = errs.iter().take(max).map(|e| format!("- t={:.1}s {}: {}", e.t, e.level, first_line(&e.message))).collect();
    if errs.len() > max {
        s.push(format!("- … {} more in log.json", errs.len() - max));
    }
    s.join("\n")
}

/// Backlog bug for a failing replay.
pub fn bug_prompt(p: &Playtest, failures: &[String], console: &[ConsoleEntry]) -> String {
    let mut s = format!("Playtest regression failed: `{}` {}\n\n", p.name, bug_marker(&p.name));
    s += &format!(
        "Replaying `{}` ({:.1} s, {} input events{}) no longer passes:\n",
        p.replay,
        p.duration_s,
        p.events,
        p.scene().map(|sc| format!(", scene `{sc}`")).unwrap_or_default()
    );
    for f in failures {
        s += &format!("- {f}\n");
    }
    if let Some(e) = console.iter().find(|e| e.is_error()) {
        let stack: Vec<&str> = e.stack.lines().take(12).collect();
        s += &format!("\nFirst console {} during the replay:\n```\n{}\n{}\n```\n", e.level, e.message.trim(), stack.join("\n"));
    }
    s += &format!("\nErrors logged while the playtest was recorded:\n{}\n", errors_block(p, 8));
    s += &format!(
        "\nReproduce with unity_input_replay (replayPath `{}`{}). Fix the cause in code so the replay passes again \
         (expectations: `{}` if present, otherwise no console errors). Do not edit the replay or loosen the expectations \
         to make it pass unless the recorded behaviour itself was wrong — say so explicitly if you do. \
         The attached screenshot is the recording's frame nearest the failure.",
        p.replay,
        p.scene().map(|sc| format!(", scenePath `{sc}`")).unwrap_or_default(),
        expect_rel(p)
    );
    s
}

/// Up to `max` existing screenshots for the regression task: nearest each recorded error,
/// else the middle one. Absolute paths (screenshots are not committed).
pub fn key_shots(root: &Path, p: &Playtest, max: usize) -> Vec<PathBuf> {
    let mut picks: Vec<&Shot> = p.errors().iter().filter_map(|e| p.nearest_shot(e.t)).collect();
    if picks.is_empty() {
        picks.extend(p.shots().get(p.shots().len() / 2));
    }
    let mut out: Vec<PathBuf> = vec![];
    for s in picks {
        if let Some(path) = p.shot_path(root, s) {
            if !out.contains(&path) && out.len() < max {
                out.push(path);
            }
        }
    }
    out
}

/// Prompt of the QA "make regression test" task (`shots`: absolute screenshot paths).
pub fn regression_prompt(p: &Playtest, shots: &[PathBuf]) -> String {
    let scene = p.scene().unwrap_or_else(|| "(the scene that was open — set scenePath)".into());
    let shots = if shots.is_empty() {
        String::new()
    } else {
        format!(
            "\nScreenshots from the recording (in the developer's project, not committed — open them with your image viewer):\n{}",
            shots.iter().map(|s| format!("- {}", s.display())).collect::<Vec<_>>().join("\n")
        )
    };
    format!(
        "Turn the recorded playtest `{name}` into a regression test.\n\n\
         Recording: `{replay}` (input replay v1, {events} events, {dur:.1} s, scene `{scene}`){log}.{shots}\n\
         Errors/exceptions logged during the recording:\n{errors}\n\n\
         Steps:\n\
         1. unity_compile (0 errors), then unity_input_replay with replayPath `{replay}` and scenePath `{scene}` \
            (add probeObjectPath if the player is not tagged Player). Read unity_console afterwards.\n\
         2. Write `{expect}` — the studio replays every playtest after merges and files a bug when one fails:\n\
            {{\"version\":1,\"scenePath\":\"…\",\"probeObjectPath\":null,\"timeScale\":1,\"maxConsoleErrors\":0,\
            \"forbiddenErrors\":[\"<distinctive part of each recorded error>\"],\"peakSpeed\":{{\"min\":…,\"max\":…}},\
            \"avgSpeed\":{{\"min\":…,\"max\":…}},\"finalPosition\":{{\"value\":[x,y,z],\"tolerance\":…}},\"notes\":\"what this guards\"}}\n\
            Lock in the observed metrics with ±10 % (position: generous enough for physics jitter); omit checks that do not apply.\n\
         3. If the recorded errors point at testable logic, also add a focused Play Mode (or EditMode) test under \
            Assets/_Project/Tests/ that reproduces it and run it with unity_run_tests. Do not fix game code in this task — \
            a failing test that documents a real bug is an acceptable outcome; say so.\n\
         4. Summary: files added, the metrics you locked in, and whether the replay/test currently passes.",
        name = p.name,
        replay = p.replay,
        events = p.events,
        dur = p.duration_s,
        log = if p.log.is_some() { format!("; log: {}/log.json", p.rel_dir) } else { String::new() },
        errors = errors_block(p, 12),
        expect = expect_rel(p),
    )
}

/// One-task QA & Telemetry blueprint for the Quick Edit fast path.
pub fn regression_blueprint(p: &Playtest, shots: &[PathBuf]) -> FeatureBlueprint {
    let detail = regression_prompt(p, shots);
    FeatureBlueprint {
        title: format!("Regression test: {}", p.name),
        summary: detail.clone(),
        activated_agents: vec![Role::QaTelemetry],
        architecture: Architecture { modules: vec![], event_channels: vec![], save_data_impact: "none".into(), integration_points: vec![] },
        assets: vec![],
        test_plan: vec![],
        tasks: vec![BlueprintTask { contract: Default::default(),
            id: QUICK_EDIT_TASK.into(),
            role: Role::QaTelemetry,
            title: format!("Regression test from playtest {}", p.name),
            detail,
            deps: vec![],
            produces_assets: vec![],
            consumes_assets: vec![],
            persona: None,
        }],
        risks: vec![],
        scope: ScopeEstimate { scripts: 1, models: 0, animations: 0, ui_screens: 0, sfx: 0 },
        critique: vec![],
        constraints: vec!["Regression test only: expect.json + tests, no game-code changes".into()],
        gdd_sections: vec![],
        alternatives: vec![],
    }
}

// ------------------------------------------------------------------ studio jobs

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayOutcome {
    pub name: String,
    pub passed: bool,
    pub failures: Vec<String>,
    /// Backlog bug filed for this failure (none when one is already open).
    pub bug: Option<i64>,
    pub peak_speed: Option<f64>,
    pub duration_s: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReplayReport {
    pub trigger: String,
    pub started_ms: i64,
    pub finished_ms: i64,
    pub outcomes: Vec<ReplayOutcome>,
}

impl ReplayReport {
    pub fn failed(&self) -> usize {
        self.outcomes.iter().filter(|o| !o.passed).count()
    }

    pub fn load(root: &Path) -> Option<Self> {
        read_json(&root.join(LAST_RUN))
    }
}

static REPLAYING: AtomicBool = AtomicBool::new(false);

/// True while "Replay all playtests" runs.
pub fn replay_running() -> bool {
    REPLAYING.load(Ordering::SeqCst)
}

struct RunningGuard;
impl Drop for RunningGuard {
    fn drop(&mut self) {
        REPLAYING.store(false, Ordering::SeqCst);
    }
}

/// An open (queued/running) backlog bug already tracks this playtest.
pub fn has_open_bug(items: &[crate::db::BacklogItem], name: &str) -> bool {
    let marker = bug_marker(name);
    items.iter().any(|i| matches!(i.status, BacklogStatus::Queued | BacklogStatus::Running) && i.prompt.contains(&marker))
}

/// Screenshot to attach to a bug: nearest the first recorded error, else the last shot.
pub fn bug_screenshot(root: &Path, p: &Playtest) -> Option<PathBuf> {
    let shot = match p.errors().first() {
        Some(e) => p.nearest_shot(e.t),
        None => p.shots().last(),
    }?;
    p.shot_path(root, shot)
}

impl Studio {
    fn main_bridge(&self) -> UnityBridge {
        let cfg = self.config();
        let mut b = UnityBridge::new(&self.paths.root, cfg.unity.editor_path.clone());
        b.eval_cli = cfg.unity.eval_cli.clone();
        b
    }

    /// `input_record` on your project's open Editor (`start` | `stop` | `status`).
    pub async fn playtest_record(&self, action: &str, name: Option<&str>) -> Result<Value> {
        let bridge = self.main_bridge();
        if !bridge.is_online() {
            bail!("open the project in Unity first — recording needs the Editor (Play Mode)");
        }
        let settings = PlaytestSettings::load(&self.paths.root);
        let mut args = json!({ "action": action, "screenshotEverySec": settings.screenshot_every_sec, "enterPlayMode": true });
        if let Some(n) = name.filter(|n| !n.trim().is_empty()) {
            args["name"] = json!(n.trim());
        }
        let opts = CallOptions { timeout: Duration::from_secs(30), role: "studio".into(), allow_batch: false };
        let r = bridge.call("input_record", args, &opts).await?.into_result()?;
        match action {
            "start" => self.log(Level::Info, "playtest", format!("recording {} — play, then Stop (or exit Play Mode) to save it", r["name"].as_str().unwrap_or("playtest"))),
            "stop" if r["cancelled"].as_bool() == Some(true) => self.log(Level::Info, "playtest", "recording cancelled (Play was never pressed)"),
            "stop" => self.log(
                Level::Info,
                "playtest",
                format!(
                    "saved {} — {:.1} s, {} input events, {} error(s), {} screenshot(s)",
                    r["dir"].as_str().unwrap_or("?"),
                    r["durationS"].as_f64().unwrap_or(0.0),
                    r["events"].as_u64().unwrap_or(0),
                    r["errors"].as_u64().unwrap_or(0),
                    r["shots"].as_u64().unwrap_or(0)
                ),
            ),
            _ => {}
        }
        Ok(r)
    }

    pub fn playtests(&self) -> Vec<Playtest> {
        list(&self.paths.root)
    }

    /// Commit the recording (agents work from HEAD) and start a QA quick task that turns it
    /// into `expect.json` + tests.
    pub fn make_regression_test(self: &Arc<Self>, name: &str) -> Result<String> {
        let p = self.playtests().into_iter().find(|p| p.name == name).with_context(|| format!("playtest `{name}` not found under {REPLAYS_DIR}/"))?;
        if !crate::bootstrap::bundle_committed(&self.paths.root) {
            bail!("commit the studio bundle first (Setup tab → Commit studio bundle) — the QA agent works from your last commit");
        }
        // replay + log + expectations only: screenshots stay local (they can be large)
        let mut paths = vec![p.replay.clone(), expect_rel(&p)];
        if p.log.is_some() {
            paths.push(format!("{}/log.json", p.rel_dir));
        }
        paths.retain(|r| self.paths.root.join(r).is_file());
        let refs: Vec<&str> = paths.iter().map(String::as_str).collect();
        if let Some(c) = crate::gitops::commit_paths(&self.paths.root, &refs, &format!("Add playtest recording {name}"))? {
            self.log(Level::Info, "playtest", format!("committed {} ({}) so the QA agent can replay it", paths.join(", "), &c[..8.min(c.len())]));
        }
        let prompt = format!("Regression test from playtest {name}");
        let shots = key_shots(&self.paths.root, &p, 3);
        self.start_quick_task(regression_blueprint(&p, &shots), &prompt, Some(format!("playtest:{name}")))
    }

    /// Replay every playtest (or just `only`) in your project's open Editor and evaluate it;
    /// failures become backlog bugs (with the nearest screenshot). Writes [`LAST_RUN`].
    pub async fn replay_playtests(self: Arc<Self>, trigger: &str, only: Option<String>) -> Result<ReplayReport> {
        if REPLAYING.swap(true, Ordering::SeqCst) {
            bail!("playtests are already being replayed");
        }
        let _guard = RunningGuard;
        let root = self.paths.root.clone();
        let mut tests = list(&root);
        if let Some(o) = &only {
            tests.retain(|p| &p.name == o);
        }
        if tests.is_empty() {
            bail!("no playtests under {REPLAYS_DIR}/ — record one first (Playtests tab or Unity → Agent Studio → Record playtest)");
        }
        let bridge = self.main_bridge();
        if !bridge.is_online() {
            bail!("open the project in Unity to replay playtests (replays run in Play Mode in your Editor)");
        }
        let settings = PlaytestSettings::load(&root);
        let mut report = ReplayReport { trigger: trigger.into(), started_ms: crate::db::now_ms(), ..Default::default() };
        self.log(Level::Info, "playtest", format!("replaying {} playtest(s) ({trigger})…", tests.len()));

        let short = CallOptions { timeout: Duration::from_secs(600), role: "studio".into(), allow_batch: false };
        let c = bridge.call("compile", json!({}), &short).await?.into_result()?;
        let errs = c["errors"].as_array().map(Vec::len).unwrap_or(0);
        if c["succeeded"].as_bool() == Some(false) || errs > 0 {
            bail!("the project has {errs} compile error(s) — fix them before replaying playtests");
        }

        for p in &tests {
            let exp = p.expect.clone().unwrap_or_default();
            let mut args = json!({ "replayPath": p.replay });
            if let Some(sc) = p.scene() {
                args["scenePath"] = json!(sc);
            }
            if let Some(probe) = exp.probe_object_path.as_deref().filter(|s| !s.is_empty()) {
                args["probeObjectPath"] = json!(probe);
            }
            let ts = exp.time_scale.unwrap_or(1.0).clamp(0.05, 20.0);
            args["timeScale"] = json!(ts);
            let secs = (p.duration_s / ts * 2.0 + 120.0).min(3600.0) as u64;
            let since = crate::db::now_ms();
            let opts = CallOptions { timeout: Duration::from_secs(secs), role: "studio".into(), allow_batch: false };
            let mut outcome = ReplayOutcome { name: p.name.clone(), ..Default::default() };
            let (result, mut failures) = match bridge.call("input_replay", args, &opts).await.and_then(|r| r.into_result()) {
                Ok(r) => (r, vec![]),
                Err(e) => (Value::Null, vec![format!("replay did not run: {e:#}")]),
            };
            let console: Vec<ConsoleEntry> = bridge
                .call("console", json!({ "sinceUtcMs": since, "minLevel": "error", "limit": 200 }), &short)
                .await
                .and_then(|r| r.into_result())
                .ok()
                .and_then(|v| serde_json::from_value(v["entries"].clone()).ok())
                .unwrap_or_default();
            if failures.is_empty() {
                failures = evaluate(&exp, &result, &console);
            }
            outcome.peak_speed = result["peakSpeed"].as_f64();
            outcome.duration_s = result["durationS"].as_f64();
            outcome.passed = failures.is_empty();
            if !outcome.passed {
                let open = self.backlog().map(|b| has_open_bug(&b, &p.name)).unwrap_or(false);
                if !open {
                    let refs: Vec<PathBuf> = bug_screenshot(&root, p).into_iter().collect();
                    let labels = vec!["bug".to_owned(), "playtest".to_owned()];
                    match self.enqueue(&bug_prompt(p, &failures, &console), &labels, &refs, settings.bug_priority.clamp(1, 5)) {
                        Ok(id) => outcome.bug = Some(id),
                        Err(e) => self.log(Level::Warn, "playtest", format!("could not queue the bug for {}: {e:#}", p.name)),
                    }
                }
                self.log(Level::Warn, "playtest", format!("✗ {}: {}", p.name, failures.join("; ")));
            } else {
                self.log(Level::Info, "playtest", format!("✓ {}", p.name));
            }
            outcome.failures = failures;
            report.outcomes.push(outcome);
        }
        report.finished_ms = crate::db::now_ms();
        let path = root.join(LAST_RUN);
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        crate::unity::atomic_write(&path, serde_json::to_string_pretty(&report)?.as_bytes())?;
        let failed = report.failed();
        let bugs = report.outcomes.iter().filter(|o| o.bug.is_some()).count();
        self.toast(
            if failed == 0 { "Playtests pass" } else { "Playtest regressions" },
            &if failed == 0 {
                format!("{} replay(s) passed", report.outcomes.len())
            } else {
                format!("{failed} of {} replay(s) failed — {bugs} bug(s) queued in the backlog", report.outcomes.len())
            },
        );
        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(p: &Path, s: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    fn sample_log() -> &'static str {
        r#"{"version":1,"name":"jump-bug","scene":"Assets/_Project/Scenes/Main.unity","startedUtcMs":1,"endedUtcMs":2,
            "durationS":12.5,"frames":700,"events":3,"errors":[{"t":7.2,"level":"exception","message":"NullReferenceException: boom\nmore","stack":"at A.B()"}],
            "shots":[{"t":1,"file":"shots/000_1.0s.png"},{"t":6,"file":"shots/001_6.0s.png"},{"t":11,"file":"shots/002_11.0s.png"}],"replay":"replay.json"}"#
    }

    #[test]
    fn indexes_recordings_and_bare_replays() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        let rec = root.join("Tests/Replays/jump-bug");
        write(&rec.join("replay.json"), r#"{"version":1,"duration":12.5,"events":[{"t":0,"device":"Keyboard","control":"w","value":1},{"t":2,"device":"Keyboard","control":"w","value":0},{"t":3,"device":"Keyboard","control":"space","value":1}]}"#);
        write(&rec.join("log.json"), sample_log());
        write(&rec.join("shots/001_6.0s.png"), "png");
        write(&root.join("Tests/Replays/movement_baseline.json"), r#"{"version":1,"events":[{"t":1.5,"device":"Keyboard","control":"d","value":1}]}"#);
        write(&root.join("Tests/Replays/movement_baseline.expect.json"), r#"{"version":1,"maxConsoleErrors":1}"#);
        write(&root.join("Tests/Replays/README.md"), "# readme");
        write(&root.join("Tests/Replays/notes.json"), r#"{"not":"a replay"}"#);
        write(&root.join("Tests/Replays/half/log.json"), sample_log()); // no replay.json → skipped

        let mut all = list(root);
        all.sort_by(|a, b| a.name.cmp(&b.name));
        assert_eq!(all.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["jump-bug", "movement_baseline"]);
        let j = &all[0];
        assert_eq!(j.replay, "Tests/Replays/jump-bug/replay.json");
        assert_eq!((j.events, j.duration_s), (3, 12.5));
        assert_eq!(j.errors().len(), 1);
        assert_eq!(j.scene().as_deref(), Some("Assets/_Project/Scenes/Main.unity"));
        assert_eq!(expect_rel(j), "Tests/Replays/jump-bug/expect.json");
        // thumbnail = shot nearest before the first error, only if it exists on disk
        assert_eq!(j.thumbnail(root), Some(root.join("Tests/Replays/jump-bug/shots/001_6.0s.png")));
        assert_eq!(bug_screenshot(root, j), j.thumbnail(root));
        assert_eq!(key_shots(root, j, 3), vec![root.join("Tests/Replays/jump-bug/shots/001_6.0s.png")], "only shots that exist");
        let files = j.preview_files(root);
        assert_eq!(files.iter().map(|asset| asset.relative.as_path()).collect::<Vec<_>>(), [
            Path::new("Tests/Replays/jump-bug/shots/001_6.0s.png"),
            Path::new("Tests/Replays/jump-bug/log.json"),
            Path::new("Tests/Replays/jump-bug/replay.json"),
        ]);
        assert_eq!(files[0].sha256, crate::golden::sha256_hex(b"png"));
        let wrong = Shot { t: 6.0, file: "shots/../../../other.png".into() };
        assert!(j.shot_path(root, &wrong).is_none());
        #[cfg(unix)]
        {
            let target = rec.join("shots/001_6.0s.png");
            let link = rec.join("shots/linked.png");
            std::os::unix::fs::symlink(target, link).unwrap();
            let wrong = Shot { t: 6.0, file: "shots/linked.png".into() };
            assert!(j.shot_path(root, &wrong).is_none());
        }
        let b = &all[1];
        assert_eq!((b.rel_dir.as_str(), b.events), ("Tests/Replays", 1));
        assert!((b.duration_s - 2.0).abs() < 1e-9, "last event + 0.5 s");
        assert_eq!(b.expect.as_ref().map(|e| e.max_console_errors), Some(1));
        assert_eq!(expect_rel(b), "Tests/Replays/movement_baseline.expect.json");
        assert!(b.thumbnail(root).is_none() && b.scene().is_none());
    }

    #[test]
    fn nearest_shot_prefers_the_one_before() {
        let p = Playtest {
            name: "x".into(),
            rel_dir: "Tests/Replays/x".into(),
            replay: "Tests/Replays/x/replay.json".into(),
            log: serde_json::from_str(sample_log()).ok(),
            expect: None,
            duration_s: 12.5,
            events: 3,
            modified_ms: 0,
        };
        assert_eq!(p.nearest_shot(7.2).unwrap().file, "shots/001_6.0s.png");
        assert_eq!(p.nearest_shot(11.0).unwrap().file, "shots/002_11.0s.png");
        assert_eq!(p.nearest_shot(0.2).unwrap().file, "shots/000_1.0s.png", "before the first shot → the first one");
        assert_eq!(p.shot_rel(p.nearest_shot(7.0).unwrap()), "Tests/Replays/x/shots/001_6.0s.png");
    }

    #[test]
    fn evaluation_defaults_to_a_clean_console() {
        let ok = json!({"peakSpeed": 6.0, "avgSpeed": 3.0, "samples": [{"t":0,"position":[0,0,0]},{"t":1,"position":[4,0,1]}]});
        let err = ConsoleEntry { level: "exception".into(), message: "NullReferenceException: boom\n  at X".into(), ..Default::default() };
        let warn = ConsoleEntry { level: "warning".into(), message: "meh".into(), ..Default::default() };
        let def = Expectations::default();
        assert!(evaluate(&def, &ok, &[warn.clone()]).is_empty());
        let f = evaluate(&def, &ok, &[err.clone(), warn]);
        assert_eq!(f.len(), 1);
        assert!(f[0].contains("1 console error(s)") && f[0].ends_with("NullReferenceException: boom"), "{f:?}");

        let exp = Expectations {
            max_console_errors: 5,
            forbidden_errors: vec!["NullReference".into()],
            peak_speed: Some(Range { min: Some(7.0), max: None }),
            avg_speed: Some(Range { min: Some(1.0), max: Some(4.0) }),
            final_position: Some(PositionCheck { value: [4.0, 0.0, 1.2], tolerance: 0.5 }),
            ..Default::default()
        };
        let f = evaluate(&exp, &ok, &[err]);
        assert_eq!(f.len(), 2, "{f:?}");
        assert!(f[0].starts_with("forbidden error is back"));
        assert!(f[1].contains("below the expected minimum 7.000"));
        let far = Expectations { final_position: Some(PositionCheck { value: [0.0, 0.0, 0.0], tolerance: 1.0 }), ..Default::default() };
        assert!(evaluate(&far, &ok, &[])[0].contains("from the expected"));
        assert!(evaluate(&far, &json!({}), &[])[0].contains("no probe samples"));
        assert!(evaluate(&exp, &json!({"avgSpeed": 3.0, "samples": [{"position":[4,0,1]}]}), &[])[0].contains("peak speed: no value"));
    }

    #[test]
    fn bug_items_carry_marker_error_and_are_deduplicated() {
        let p = Playtest {
            name: "jump-bug".into(),
            rel_dir: "Tests/Replays/jump-bug".into(),
            replay: "Tests/Replays/jump-bug/replay.json".into(),
            log: serde_json::from_str(sample_log()).ok(),
            expect: None,
            duration_s: 12.5,
            events: 3,
            modified_ms: 0,
        };
        let console = vec![ConsoleEntry { level: "exception".into(), message: "NullReferenceException: boom".into(), stack: "at A.B()\nat C.D()".into(), utc_ms: 5 }];
        let prompt = bug_prompt(&p, &["1 console error(s) during the replay".into()], &console);
        assert!(prompt.starts_with("Playtest regression failed: `jump-bug` [playtest:jump-bug]"));
        assert!(prompt.contains("Tests/Replays/jump-bug/replay.json") && prompt.contains("scenePath `Assets/_Project/Scenes/Main.unity`"));
        assert!(prompt.contains("NullReferenceException: boom\nat A.B()"));
        assert!(prompt.contains("t=7.2s exception: NullReferenceException: boom"));
        assert!(crate::router::classify("x", &["bug".into()]).kind != crate::router::TaskKind::QuickEdit);

        let item = |status: BacklogStatus, prompt: &str| crate::db::BacklogItem {
            id: 1,
            position: 1,
            prompt: prompt.into(),
            labels: vec![],
            refs: vec![],
            priority: 2,
            status,
            idea_id: None,
            note: None,
            created_ms: 0,
            started_ms: None,
            finished_ms: None,
        };
        assert!(has_open_bug(&[item(BacklogStatus::Queued, &prompt)], "jump-bug"));
        assert!(has_open_bug(&[item(BacklogStatus::Running, &prompt)], "jump-bug"));
        assert!(!has_open_bug(&[item(BacklogStatus::Done, &prompt)], "jump-bug"), "fixed bugs do not block a new report");
        assert!(!has_open_bug(&[item(BacklogStatus::Queued, &prompt)], "jump"), "markers are exact");
    }

    #[test]
    fn regression_task_is_a_qa_quick_task() {
        let p = Playtest {
            name: "jump-bug".into(),
            rel_dir: "Tests/Replays/jump-bug".into(),
            replay: "Tests/Replays/jump-bug/replay.json".into(),
            log: serde_json::from_str(sample_log()).ok(),
            expect: None,
            duration_s: 12.5,
            events: 3,
            modified_ms: 0,
        };
        let bp = regression_blueprint(&p, &[PathBuf::from("/proj/Tests/Replays/jump-bug/shots/001_6.0s.png")]);
        assert_eq!(bp.activated_agents, vec![Role::QaTelemetry]);
        assert_eq!(bp.tasks.len(), 1);
        assert_eq!(bp.tasks[0].id, QUICK_EDIT_TASK);
        assert_eq!(bp.tasks[0].role, Role::QaTelemetry);
        let nodes: Vec<_> = bp.to_dag().unwrap().nodes().cloned().collect();
        assert_eq!(nodes.len(), 1);
        let d = &bp.tasks[0].detail;
        assert!(d.contains("unity_input_replay with replayPath `Tests/Replays/jump-bug/replay.json`"));
        assert!(d.contains("Write `Tests/Replays/jump-bug/expect.json`"));
        assert!(d.contains("not committed") && d.contains("- /proj/Tests/Replays/jump-bug/shots/001_6.0s.png"));
        assert!(!regression_prompt(&p, &[]).contains("Screenshots from the recording"));
        // everything the task must write is inside the QA role's allowlist
        let guard = crate::guard::WriteGuard::new(Role::QaTelemetry, None);
        for f in ["Tests/Replays/jump-bug/expect.json", "Assets/_Project/Tests/PlayMode/JumpBugTests.cs"] {
            assert!(matches!(guard.check_rel(f), crate::guard::Verdict::Allowed), "{f}");
        }
        // the template must stay valid JSON once the placeholders are filled in
        let tpl = d.lines().map(str::trim).find(|l| l.starts_with("{\"version\"")).unwrap_or("").replace('…', "0").replace("[x,y,z]", "[0,0,0]").replace("<distinctive part of each recorded error>", "x");
        let parsed: Expectations = serde_json::from_str(tpl.trim()).unwrap();
        assert_eq!(parsed.max_console_errors, 0);
    }

    #[test]
    fn settings_live_next_to_capabilities_in_project_toml() {
        let d = tempfile::tempdir().unwrap();
        let root = d.path();
        assert_eq!(PlaytestSettings::load(root), PlaytestSettings::default());
        let mut caps = ProjectCapabilities::default();
        caps.set_enabled("graphy", true);
        caps.save(root).unwrap();
        let s = PlaytestSettings { replay_after_merge: true, screenshot_every_sec: 2.5, bug_priority: 1 };
        s.save(root).unwrap();
        assert_eq!(PlaytestSettings::load(root), s);
        // capability toggles survive a feature write, and feature tables survive a capability save
        let mut caps = ProjectCapabilities::load(root).unwrap();
        assert!(caps.is_enabled("graphy"));
        caps.set_enabled("unitask", true);
        caps.save(root).unwrap();
        assert_eq!(PlaytestSettings::load(root), s);
        let text = std::fs::read_to_string(root.join(crate::capabilities::PROJECT_TOML)).unwrap();
        assert!(text.contains("[playtest]") && text.contains("replay_after_merge = true"), "{text}");
        assert!(ProjectCapabilities::load(root).unwrap().is_enabled("unitask"));
    }
}
