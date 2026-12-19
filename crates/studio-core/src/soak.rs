//! Soak testing: hours-long sessions that look for memory leaks, creeping object counts, frame
//! time drift, error bursts and crashes.
//!
//! Modes ([`SoakMode`]):
//! * **random** — the bridge (`soak_session`, 0.8.0) enters Play Mode and drives seeded random
//!   keyboard/mouse/gamepad input itself (no LLM, no tokens);
//! * **idle** — Play Mode without input (what does the game leak while it just runs?);
//! * **replay** — a recorded playtest (`Tests/Replays/<name>`) replayed back to back;
//! * **ai** — AI playtester sessions back to back (tokens!), each with a relaxed soak persona;
//! * **build** — the last player build started with `-soak <folder>` (the `soak` starter kit's
//!   SoakProbe samples and quits after the duration).
//!
//! In the Editor modes the bridge samples every `sample_every_sec` into
//! `Library/AgentBridge/soak/<name>/samples.jsonl` (memory, GC count, object counts, frame
//! times, errors). [`analyze`] fits a line through the *post-GC floors* of the memory series (so a
//! healthy GC sawtooth is not a leak) and through object counts, compares early vs late frame
//! times, finds error bursts and turns crashes / unexpected Play Mode exits into findings. High
//! findings become backlog bugs with the sample timeline; crashes also import the Editor / player
//! log into the Crashes tab. Runs live under `.gamedev-studio/soak/<id>/`.

use crate::engine::Studio;
use crate::events::Level;
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

pub const RUNS_DIR: &str = ".gamedev-studio/soak";
pub const MAX_MINUTES: u32 = 12 * 60;
/// Bridge version with `soak_session`.
pub const MIN_BRIDGE: (u64, u64, u64) = (0, 8, 0);
const KEEP_RUNS: usize = 40;
const MAX_RUN_BYTES: u64 = 2 * 1024 * 1024;
const MAX_SAMPLE_BYTES: u64 = 64 * 1024 * 1024;
/// The Editor's heartbeat may be missing this long before the session counts as crashed.
const EDITOR_GONE_SECS: i64 = 90;
#[cfg(not(test))]
const POLL_MS: u64 = 5000;
#[cfg(test)]
const POLL_MS: u64 = 50;

// ------------------------------------------------------------------ options

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum SoakMode {
    #[default]
    Random,
    Idle,
    Replay,
    Ai,
    Build,
}

impl SoakMode {
    pub const ALL: [SoakMode; 5] = [SoakMode::Random, SoakMode::Idle, SoakMode::Replay, SoakMode::Ai, SoakMode::Build];

    pub fn label(self) -> &'static str {
        match self {
            Self::Random => "random input",
            Self::Idle => "idle",
            Self::Replay => "replay loop",
            Self::Ai => "AI playtester",
            Self::Build => "player build",
        }
    }

    pub fn hint(self) -> &'static str {
        match self {
            Self::Random => "Play Mode + seeded random presses (no tokens)",
            Self::Idle => "Play Mode, no input — leaks while the game just runs",
            Self::Replay => "a recorded playtest replayed back to back",
            Self::Ai => "AI playtester sessions back to back (uses tokens)",
            Self::Build => "the last player build with the soak starter kit's probe",
        }
    }

    fn slug(self) -> &'static str {
        match self {
            Self::Random => "random",
            Self::Idle => "idle",
            Self::Replay => "replay",
            Self::Ai => "ai",
            Self::Build => "build",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SoakOptions {
    pub mode: SoakMode,
    /// Scene to play (Editor modes; empty = the scene open in the Editor).
    pub scene: Option<String>,
    pub duration_min: u32,
    pub sample_every_sec: u32,
    pub seed: i64,
    /// Replay mode: recording name under `Tests/Replays/`.
    pub replay: Option<String>,
    /// Build mode: the player executable (or `.app`).
    pub build: Option<PathBuf>,
    /// Ai mode: frames per AI step (larger = fewer tokens per hour).
    pub ai_step_frames: u32,
}

impl Default for SoakOptions {
    fn default() -> Self {
        Self { mode: SoakMode::Random, scene: None, duration_min: 30, sample_every_sec: 10, seed: 1, replay: None, build: None, ai_step_frames: 300 }
    }
}

impl SoakOptions {
    pub fn validated(mut self) -> Result<Self> {
        if !(1..=MAX_MINUTES).contains(&self.duration_min) {
            bail!("duration must be 1 min … {} h", MAX_MINUTES / 60);
        }
        self.sample_every_sec = self.sample_every_sec.clamp(1, 300);
        self.ai_step_frames = self.ai_step_frames.clamp(30, 600);
        if let Some(s) = self.scene.as_deref().filter(|s| !s.is_empty()) {
            if !(s.starts_with("Assets/") && s.ends_with(".unity")) || s.contains("..") {
                bail!("scene must be an Assets/….unity path");
            }
        }
        self.scene = self.scene.filter(|s| !s.is_empty());
        match self.mode {
            SoakMode::Replay => {
                let r = self.replay.as_deref().filter(|r| !r.is_empty()).context("pick a recording to replay (Playtests tab → Record playtest)")?;
                if !r.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_') {
                    bail!("recording names use letters, digits, - and _");
                }
            }
            SoakMode::Build => {
                let b = self.build.as_ref().context("no player build yet — build the game first (the soak starter kit must be installed)")?;
                if !b.exists() {
                    bail!("build not found: {}", b.display());
                }
            }
            _ => {}
        }
        Ok(self)
    }

    /// `soak_session start` arguments for the Editor modes.
    pub fn session_args(&self, name: &str) -> Value {
        let input = match self.mode {
            SoakMode::Random => "random",
            SoakMode::Idle => "idle",
            _ => "external",
        };
        let mut a = json!({
            "action": "start",
            "name": name,
            "durationMin": self.duration_min,
            "sampleEverySec": self.sample_every_sec,
            "input": input,
            "seed": self.seed,
            "enterPlayMode": matches!(self.mode, SoakMode::Random | SoakMode::Idle),
        });
        if let Some(s) = &self.scene {
            a["scene"] = json!(s);
        }
        a
    }

    /// Command line for build mode.
    pub fn build_args(&self, out_dir: &Path) -> Vec<String> {
        vec![
            "-soak".into(),
            out_dir.to_string_lossy().into_owned(),
            "-soakMinutes".into(),
            self.duration_min.to_string(),
            "-soakSampleSec".into(),
            self.sample_every_sec.to_string(),
            "-soakSeed".into(),
            self.seed.to_string(),
            "-soakInput".into(),
            "random".into(),
            "-logFile".into(),
            out_dir.join("Player.log").to_string_lossy().into_owned(),
        ]
    }
}

/// The executable inside a macOS `.app` bundle (the path itself otherwise).
pub fn player_executable(build: &Path) -> PathBuf {
    if build.extension().is_some_and(|e| e == "app") {
        let dir = build.join("Contents/MacOS");
        if let Some(first) = std::fs::read_dir(&dir).ok().and_then(|rd| rd.flatten().map(|e| e.path()).find(|p| p.is_file())) {
            return first;
        }
    }
    build.to_path_buf()
}

// ------------------------------------------------------------------ samples

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SoakSample {
    pub t: f64,
    pub utc_ms: i64,
    pub playing: bool,
    pub frame: u64,
    #[serde(rename = "allocatedMB")]
    pub allocated_mb: f64,
    #[serde(rename = "reservedMB")]
    pub reserved_mb: f64,
    #[serde(rename = "monoUsedMB")]
    pub mono_used_mb: f64,
    #[serde(rename = "monoHeapMB")]
    pub mono_heap_mb: f64,
    #[serde(rename = "gfxMB")]
    pub gfx_mb: f64,
    pub gc_count: u64,
    pub textures: u64,
    pub meshes: u64,
    pub materials: u64,
    pub audio_clips: u64,
    pub game_objects: u64,
    pub frames: u64,
    pub frame_ms_p50: f64,
    pub frame_ms_p95: f64,
    pub frame_ms_max: f64,
    pub errors: u64,
    pub warnings: u64,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SoakEvent {
    pub event: String,
    pub detail: String,
    pub utc_ms: i64,
    pub t: f64,
}

/// Parse `samples.jsonl` (sample lines and `{"event": …}` lines; bad lines are skipped).
pub fn parse_samples(text: &str) -> (Vec<SoakSample>, Vec<SoakEvent>) {
    let (mut s, mut e) = (vec![], vec![]);
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        if v.get("event").is_some() {
            if let Ok(ev) = serde_json::from_value(v) {
                e.push(ev);
            }
        } else if let Ok(sample) = serde_json::from_value(v) {
            s.push(sample);
        }
    }
    (s, e)
}

pub fn read_samples(path: &Path) -> (Vec<SoakSample>, Vec<SoakEvent>) {
    std::fs::read_to_string(path).map(|t| parse_samples(&t)).unwrap_or_default()
}

// ------------------------------------------------------------------ analysis

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Regression {
    /// Units per second.
    pub slope: f64,
    pub intercept: f64,
    pub r2: f64,
    pub n: usize,
}

/// Least-squares line through `(x, y)` points (`None` below 3 points or with no x spread).
pub fn linreg(points: &[(f64, f64)]) -> Option<Regression> {
    let n = points.len();
    if n < 3 {
        return None;
    }
    let nf = n as f64;
    let (mx, my) = (points.iter().map(|p| p.0).sum::<f64>() / nf, points.iter().map(|p| p.1).sum::<f64>() / nf);
    let (mut sxx, mut sxy, mut syy) = (0.0, 0.0, 0.0);
    for (x, y) in points {
        sxx += (x - mx) * (x - mx);
        sxy += (x - mx) * (y - my);
        syy += (y - my) * (y - my);
    }
    if sxx <= f64::EPSILON {
        return None;
    }
    let slope = sxy / sxx;
    let r2 = if syy <= f64::EPSILON { 1.0 } else { (sxy * sxy) / (sxx * syy) };
    Some(Regression { slope, intercept: my - slope * mx, r2, n })
}

/// The minimum of each of `buckets` equal time slices — the memory floor after garbage
/// collections, which a healthy sawtooth keeps flat.
pub fn troughs(points: &[(f64, f64)], buckets: usize) -> Vec<(f64, f64)> {
    if points.is_empty() || buckets == 0 {
        return vec![];
    }
    let (t0, t1) = (points[0].0, points[points.len() - 1].0);
    let span = (t1 - t0).max(f64::EPSILON);
    let mut mins: Vec<Option<(f64, f64)>> = vec![None; buckets];
    for &(t, v) in points {
        let i = (((t - t0) / span) * buckets as f64).floor().clamp(0.0, (buckets - 1) as f64) as usize;
        if mins[i].is_none_or(|(_, m)| v < m) {
            mins[i] = Some((t, v));
        }
    }
    mins.into_iter().flatten().collect()
}

fn median(mut v: Vec<f64>) -> Option<f64> {
    if v.is_empty() {
        return None;
    }
    v.sort_by(f64::total_cmp);
    Some(v[v.len() / 2])
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    High,
    Medium,
    Low,
    Info,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum FindingKind {
    MemoryLeak,
    ObjectLeak,
    FrameTimeDrift,
    ErrorBurst,
    Errors,
    Crash,
    PlayModeExited,
    NotEnoughData,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Finding {
    pub kind: FindingKind,
    pub severity: Severity,
    /// 0..1.
    pub confidence: f32,
    pub metric: String,
    pub message: String,
    pub t_start: f64,
    pub t_end: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AnalysisConfig {
    /// Leak verdicts need at least this much data.
    pub min_leak_minutes: f64,
    /// Memory growth that counts as a leak: max(absolute, relative × start) per hour.
    pub mem_mb_per_hour: f64,
    pub mem_rel_per_hour: f64,
    pub min_growth_mb: f64,
    pub r2_min: f64,
    pub objects_per_hour: f64,
    pub objects_rel_per_hour: f64,
    pub drift_ratio: f64,
    pub drift_min_ms: f64,
    pub burst_window: usize,
    pub burst_errors: u64,
}

impl Default for AnalysisConfig {
    fn default() -> Self {
        Self {
            min_leak_minutes: 10.0,
            mem_mb_per_hour: 10.0,
            mem_rel_per_hour: 0.03,
            min_growth_mb: 5.0,
            r2_min: 0.6,
            objects_per_hour: 5.0,
            objects_rel_per_hour: 0.05,
            drift_ratio: 1.25,
            drift_min_ms: 2.0,
            burst_window: 6,
            burst_errors: 10,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct SoakStats {
    pub duration_s: f64,
    pub samples: usize,
    pub mono_start_mb: f64,
    pub mono_end_mb: f64,
    pub mono_peak_mb: f64,
    pub allocated_start_mb: f64,
    pub allocated_end_mb: f64,
    pub allocated_peak_mb: f64,
    pub frame_p95_start_ms: f64,
    pub frame_p95_end_ms: f64,
    pub errors: u64,
    pub gc_collections: u64,
    pub game_objects_start: u64,
    pub game_objects_end: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Analysis {
    pub stats: SoakStats,
    pub findings: Vec<Finding>,
}

impl Analysis {
    pub fn worst(&self) -> Option<Severity> {
        self.findings.iter().map(|f| f.severity).min()
    }
}

fn leak_check(points: &[(f64, f64)], use_troughs: bool, abs_per_h: f64, rel_per_h: f64, min_growth: f64, r2_min: f64) -> Option<(Regression, f64, f64, f64, f32)> {
    let series = if use_troughs { troughs(points, (points.len() / 4).clamp(4, 48)) } else { points.to_vec() };
    let reg = linreg(&series)?;
    let (t0, t1) = (series.first()?.0, series.last()?.0);
    let hours = ((t1 - t0) / 3600.0).max(f64::EPSILON);
    let first = series.first()?.1;
    let per_h = reg.slope * 3600.0;
    let threshold = abs_per_h.max(rel_per_h * first.abs());
    let growth = series.last()?.1 - first;
    if per_h > threshold && reg.r2 >= r2_min && growth > min_growth {
        // full weight from 30 min of data on (verdicts need ≥ `min_leak_minutes` anyway)
        let confidence = (reg.r2 * (hours / 0.5).clamp(0.4, 1.0)).clamp(0.0, 1.0) as f32;
        return Some((reg, per_h, threshold, growth, confidence));
    }
    None
}

/// Findings for one session (see the module docs for the rules).
pub fn analyze(samples: &[SoakSample], events: &[SoakEvent], cfg: &AnalysisConfig) -> Analysis {
    let mut findings = vec![];
    let mut stats = SoakStats { samples: samples.len(), ..Default::default() };
    for e in events {
        match e.event.as_str() {
            "crash" => findings.push(Finding {
                kind: FindingKind::Crash,
                severity: Severity::High,
                confidence: 1.0,
                metric: "process".into(),
                message: format!("the game stopped responding or crashed after {} — {}", fmt_dur(e.t), e.detail),
                t_start: e.t,
                t_end: e.t,
            }),
            "playModeExited" => findings.push(Finding {
                kind: FindingKind::PlayModeExited,
                severity: Severity::High,
                confidence: 0.8,
                metric: "play mode".into(),
                message: format!("Play Mode stopped after {} before the session ended (an exception that halts play, Application.Quit, or someone pressed Stop)", fmt_dur(e.t)),
                t_start: e.t,
                t_end: e.t,
            }),
            _ => {}
        }
    }
    if samples.len() < 3 {
        findings.push(Finding { kind: FindingKind::NotEnoughData, severity: Severity::Info, confidence: 1.0, metric: "samples".into(), message: format!("only {} sample(s) — run longer for trends", samples.len()), t_start: 0.0, t_end: 0.0 });
        return Analysis { stats, findings };
    }
    let (first, last) = (&samples[0], &samples[samples.len() - 1]);
    stats.duration_s = last.t - first.t;
    stats.mono_start_mb = first.mono_used_mb;
    stats.mono_end_mb = last.mono_used_mb;
    stats.mono_peak_mb = samples.iter().map(|s| s.mono_used_mb).fold(0.0, f64::max);
    stats.allocated_start_mb = first.allocated_mb;
    stats.allocated_end_mb = last.allocated_mb;
    stats.allocated_peak_mb = samples.iter().map(|s| s.allocated_mb).fold(0.0, f64::max);
    stats.errors = samples.iter().map(|s| s.errors).sum();
    stats.gc_collections = last.gc_count.saturating_sub(first.gc_count);
    stats.game_objects_start = first.game_objects;
    stats.game_objects_end = last.game_objects;

    let enough = stats.duration_s / 60.0 >= cfg.min_leak_minutes;
    if !enough {
        findings.push(Finding {
            kind: FindingKind::NotEnoughData,
            severity: Severity::Info,
            confidence: 1.0,
            metric: "duration".into(),
            message: format!("{} of data — leak verdicts need ≥ {:.0} min", fmt_dur(stats.duration_s), cfg.min_leak_minutes),
            t_start: first.t,
            t_end: last.t,
        });
    } else {
        let mem: [Metric; 3] = [
            ("managed heap (monoUsedMB)", |s| s.mono_used_mb),
            ("allocated memory (allocatedMB)", |s| s.allocated_mb),
            ("graphics memory (gfxMB)", |s| s.gfx_mb),
        ];
        for (name, f) in mem {
            let pts: Vec<(f64, f64)> = samples.iter().map(|s| (s.t, f(s))).collect();
            if let Some((_, per_h, threshold, growth, conf)) = leak_check(&pts, true, cfg.mem_mb_per_hour, cfg.mem_rel_per_hour, cfg.min_growth_mb, cfg.r2_min) {
                let severity = if per_h > 3.0 * threshold && conf >= 0.6 { Severity::High } else if conf >= 0.5 { Severity::Medium } else { Severity::Low };
                findings.push(Finding {
                    kind: FindingKind::MemoryLeak,
                    severity,
                    confidence: conf,
                    metric: name.into(),
                    message: format!("{name} keeps growing ~{per_h:.1} MB/h (floor after GC +{growth:.1} MB over {}) — likely a leak", fmt_dur(stats.duration_s)),
                    t_start: first.t,
                    t_end: last.t,
                });
            }
        }
        let counts: [Metric; 5] = [
            ("scene objects", |s| s.game_objects as f64),
            ("textures", |s| s.textures as f64),
            ("meshes", |s| s.meshes as f64),
            ("materials", |s| s.materials as f64),
            ("audio clips", |s| s.audio_clips as f64),
        ];
        for (name, f) in counts {
            let pts: Vec<(f64, f64)> = samples.iter().map(|s| (s.t, f(s))).collect();
            if let Some((_, per_h, threshold, growth, conf)) = leak_check(&pts, false, cfg.objects_per_hour, cfg.objects_rel_per_hour, 3.0, cfg.r2_min) {
                let severity = if per_h > 3.0 * threshold && conf >= 0.6 { Severity::High } else { Severity::Medium };
                findings.push(Finding {
                    kind: FindingKind::ObjectLeak,
                    severity,
                    confidence: conf,
                    metric: name.into(),
                    message: format!("{name} climb ~{per_h:.0}/h (+{growth:.0} over {}) — objects created and never destroyed?", fmt_dur(stats.duration_s)),
                    t_start: first.t,
                    t_end: last.t,
                });
            }
        }
    }

    // frame time drift (p95, playing samples with frames)
    let play: Vec<&SoakSample> = samples.iter().filter(|s| s.playing && s.frames > 0).collect();
    if play.len() >= 6 {
        let k = (play.len() * 15 / 100).max(3);
        let early = median(play[..k].iter().map(|s| s.frame_ms_p95).collect()).unwrap_or(0.0);
        let late = median(play[play.len() - k..].iter().map(|s| s.frame_ms_p95).collect()).unwrap_or(0.0);
        stats.frame_p95_start_ms = early;
        stats.frame_p95_end_ms = late;
        if early > 0.0 && late > early * cfg.drift_ratio && late - early > cfg.drift_min_ms {
            let ratio = late / early;
            let reg = linreg(&play.iter().map(|s| (s.t, s.frame_ms_p95)).collect::<Vec<_>>());
            let confidence = reg.map(|r| r.r2).unwrap_or(0.3).clamp(0.3, 1.0) as f32;
            findings.push(Finding {
                kind: FindingKind::FrameTimeDrift,
                severity: if ratio > 2.0 { Severity::High } else if ratio > 1.5 { Severity::Medium } else { Severity::Low },
                confidence,
                metric: "frame time p95".into(),
                message: format!("frame time p95 drifts from {early:.1} ms to {late:.1} ms (×{ratio:.2}) — something gets slower the longer the game runs"),
                t_start: play[0].t,
                t_end: play[play.len() - 1].t,
            });
        }
    }

    // error bursts
    let w = cfg.burst_window.max(1);
    let mut bursts: Vec<(usize, usize, u64)> = vec![];
    for i in 0..samples.len() {
        let j = (i + w).min(samples.len());
        let sum: u64 = samples[i..j].iter().map(|s| s.errors).sum();
        if sum >= cfg.burst_errors {
            match bursts.last_mut() {
                Some(b) if i <= b.1 => {
                    b.1 = j;
                    b.2 = b.2.max(sum);
                }
                _ => bursts.push((i, j, sum)),
            }
        }
    }
    for (i, j, n) in &bursts {
        let lastmsg = samples[*i..*j].iter().rev().find_map(|s| s.last_error.clone()).unwrap_or_default();
        findings.push(Finding {
            kind: FindingKind::ErrorBurst,
            severity: Severity::Medium,
            confidence: 0.9,
            metric: "errors".into(),
            message: format!("error burst: {n} errors between {} and {} — last: {lastmsg}", fmt_dur(samples[*i].t), fmt_dur(samples[j - 1].t)),
            t_start: samples[*i].t,
            t_end: samples[j - 1].t,
        });
    }
    if bursts.is_empty() && stats.errors > 0 {
        let lastmsg = samples.iter().rev().find_map(|s| s.last_error.clone()).unwrap_or_default();
        findings.push(Finding { kind: FindingKind::Errors, severity: Severity::Low, confidence: 1.0, metric: "errors".into(), message: format!("{} error(s) logged — last: {lastmsg}", stats.errors), t_start: first.t, t_end: last.t });
    }
    findings.sort_by(|a, b| a.severity.cmp(&b.severity).then(b.confidence.total_cmp(&a.confidence)));
    Analysis { stats, findings }
}

/// A named metric of a sample.
type Metric = (&'static str, fn(&SoakSample) -> f64);

pub fn fmt_dur(secs: f64) -> String {
    let s = secs.max(0.0).round() as u64;
    if s >= 3600 {
        format!("{}h{:02}m", s / 3600, (s % 3600) / 60)
    } else if s >= 60 {
        format!("{}m{:02}s", s / 60, s % 60)
    } else {
        format!("{s}s")
    }
}

/// The samples around `t` as a compact timeline (for bug reports).
pub fn timeline(samples: &[SoakSample], t: f64, n: usize) -> String {
    let i = samples.iter().position(|s| s.t >= t).unwrap_or(samples.len());
    let lo = i.saturating_sub(n);
    let hi = (i + 2).min(samples.len());
    samples[lo..hi]
        .iter()
        .map(|s| format!("t={} mono={:.1}MB alloc={:.1}MB objects={} textures={} p95={:.1}ms errors={}", fmt_dur(s.t), s.mono_used_mb, s.allocated_mb, s.game_objects, s.textures, s.frame_ms_p95, s.errors))
        .collect::<Vec<_>>()
        .join("\n")
}

// ------------------------------------------------------------------ runs

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum RunStatus {
    Running,
    Finished,
    Stopped,
    Crashed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SoakRun {
    pub id: String,
    pub options: SoakOptions,
    pub started_ms: i64,
    #[serde(default)]
    pub finished_ms: Option<i64>,
    pub status: RunStatus,
    #[serde(default)]
    pub detail: Option<String>,
    /// Live: the bridge / player file; afterwards the copy in the run folder.
    pub samples_path: String,
    #[serde(default)]
    pub analysis: Option<Analysis>,
    #[serde(default)]
    pub backlog_ids: Vec<i64>,
    /// Laps of the replay / AI modes.
    #[serde(default)]
    pub laps: u32,
}

impl SoakRun {
    pub fn deadline_ms(&self) -> i64 {
        self.started_ms
            .saturating_add(i64::from(self.options.duration_min) * 60_000)
    }

    pub fn report_path(&self, root: &Path) -> PathBuf {
        run_dir(root, &self.id).join("report.md")
    }
}

pub fn run_dir(root: &Path, id: &str) -> PathBuf {
    root.join(RUNS_DIR).join(id)
}

pub fn save_run(root: &Path, run: &SoakRun) -> Result<()> {
    let d = run_dir(root, &run.id);
    std::fs::create_dir_all(&d)?;
    let tmp = d.join("run.json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(run)?)?;
    std::fs::rename(tmp, d.join("run.json"))?;
    Ok(())
}

fn valid_run_id(id: &str) -> bool {
    !id.is_empty()
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

fn checked_run_file(root: &Path, path: &Path) -> Result<PathBuf> {
    let relative = path.strip_prefix(root)?;
    let expected = root.canonicalize()?.join(relative);
    let resolved = path.canonicalize()?;
    anyhow::ensure!(
        resolved == expected && resolved.is_file(),
        "Soak evidence must be a regular file in its recording directory"
    );
    Ok(resolved)
}

fn read_run_file(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let file = std::fs::File::open(path)?;
    let metadata = file.metadata()?;
    anyhow::ensure!(metadata.is_file() && metadata.len() <= limit, "Soak evidence exceeds its size limit");
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    anyhow::ensure!(bytes.len() as u64 <= limit, "Soak evidence exceeds its size limit");
    Ok(bytes)
}

pub fn load_run(root: &Path, id: &str) -> Option<SoakRun> {
    if !valid_run_id(id) {
        return None;
    }
    let path = checked_run_file(root, &run_dir(root, id).join("run.json")).ok()?;
    let run: SoakRun = serde_json::from_slice(&read_run_file(&path, MAX_RUN_BYTES).ok()?).ok()?;
    (run.id == id).then_some(run)
}

pub fn saved_report(root: &Path, run: &SoakRun) -> Option<PathBuf> {
    valid_run_id(&run.id)
        .then(|| checked_run_file(root, &run.report_path(root)).ok())
        .flatten()
}

fn sample_file(root: &Path, run: &SoakRun) -> Result<PathBuf> {
    anyhow::ensure!(valid_run_id(&run.id), "Invalid Soak run identity");
    let path = if run.status == RunStatus::Running && run.options.mode != SoakMode::Build {
        root.join("Library/AgentBridge/soak").join(&run.id).join("samples.jsonl")
    } else {
        run_dir(root, &run.id).join("samples.jsonl")
    };
    checked_run_file(root, &path)
}

fn read_run_samples(path: &Path) -> Result<(Vec<SoakSample>, Vec<SoakEvent>)> {
    let bytes = read_run_file(path, MAX_SAMPLE_BYTES)?;
    Ok(parse_samples(std::str::from_utf8(&bytes)?))
}

pub fn samples_for_run(root: &Path, run: &SoakRun) -> Result<(Vec<SoakSample>, Vec<SoakEvent>)> {
    read_run_samples(&sample_file(root, run)?)
}

pub fn list_runs(root: &Path) -> Vec<SoakRun> {
    let mut v: Vec<SoakRun> = std::fs::read_dir(root.join(RUNS_DIR)).into_iter().flatten().flatten().filter_map(|e| load_run(root, &e.file_name().to_string_lossy())).collect();
    v.sort_by_key(|r| std::cmp::Reverse(r.started_ms));
    v
}

fn prune_runs(root: &Path) {
    for r in list_runs(root).into_iter().skip(KEEP_RUNS) {
        if r.status != RunStatus::Running {
            let _ = std::fs::remove_dir_all(run_dir(root, &r.id));
        }
    }
}

pub fn report_markdown(run: &SoakRun, a: &Analysis) -> String {
    let s = &a.stats;
    let mut md = format!(
        "# Soak test {}\n\n- Mode: {} · planned {} · sampled every {} s\n- Status: {:?}{}\n- Duration: {} · {} samples · {} GC collection(s) · {} error(s)\n\n| metric | start | end | peak |\n|---|---|---|---|\n| managed heap (MB) | {:.1} | {:.1} | {:.1} |\n| allocated (MB) | {:.1} | {:.1} | {:.1} |\n| scene objects | {} | {} | |\n| frame time p95 (ms) | {:.1} | {:.1} | |\n\n## Findings\n\n",
        run.id,
        run.options.mode.label(),
        fmt_dur(run.options.duration_min as f64 * 60.0),
        run.options.sample_every_sec,
        run.status,
        run.detail.as_deref().map(|d| format!(" — {d}")).unwrap_or_default(),
        fmt_dur(s.duration_s),
        s.samples,
        s.gc_collections,
        s.errors,
        s.mono_start_mb,
        s.mono_end_mb,
        s.mono_peak_mb,
        s.allocated_start_mb,
        s.allocated_end_mb,
        s.allocated_peak_mb,
        s.game_objects_start,
        s.game_objects_end,
        s.frame_p95_start_ms,
        s.frame_p95_end_ms,
    );
    if a.findings.is_empty() {
        md += "No leaks, drift, error bursts or crashes found.\n";
    }
    for f in &a.findings {
        md += &format!("- **{:?}** {:?} ({:.0}% confidence, {}): {}\n", f.severity, f.kind, f.confidence * 100.0, f.metric, f.message);
    }
    md
}

/// Bug prompt for a finding (with the sample timeline around it).
pub fn bug_prompt(run: &SoakRun, f: &Finding, samples: &[SoakSample]) -> String {
    format!(
        "Soak test {} ({}, {}) found: {}\n\nMetric: {} · confidence {:.0}% · between {} and {}.\n\nSample timeline:\n```\n{}\n```\nReproduce with the Soak tab (same mode and seed {}), find the cause and fix it; the soak report and samples are attached.",
        run.id,
        run.options.mode.label(),
        fmt_dur(run.options.duration_min as f64 * 60.0),
        f.message,
        f.metric,
        f.confidence * 100.0,
        fmt_dur(f.t_start),
        fmt_dur(f.t_end),
        timeline(samples, f.t_end, 8),
        run.options.seed
    )
}

/// The Editor log of this machine (for crash import after the Editor died).
pub fn editor_log_path() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Unity/Editor/Editor.log"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Logs/Unity/Editor.log"))
    } else {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/unity3d/Editor.log"))
    }
}

// ------------------------------------------------------------------ orchestration

// One reservation owns the published identity and stop request. Keeping
// them under one lock prevents a late Stop from reaching the next run.
static SESSION: parking_lot::Mutex<Option<Session>> = parking_lot::Mutex::new(None);

struct Session {
    root: PathBuf,
    id: Option<String>,
    stop_requested: bool,
}

impl Session {
    fn stop(&mut self, root: &Path, id: &str) -> bool {
        if self.root != root || self.id.as_deref() != Some(id) {
            return false;
        }
        self.stop_requested = true;
        true
    }
}

/// A soak session is running or starting.
pub fn running() -> bool {
    SESSION.lock().is_some()
}

/// Ask the running session to stop, saving evidence collected so far.
pub fn request_stop() -> bool {
    let mut active = SESSION.lock();
    let Some(session) = active.as_mut() else { return false };
    session.stop_requested = true;
    true
}

/// Stop only the published run the user saw in the specified project.
pub fn request_stop_run(root: &Path, id: &str) -> bool {
    SESSION.lock().as_mut().is_some_and(|session| session.stop(root, id))
}

pub fn current_run_id() -> Option<String> {
    SESSION.lock().as_ref()?.id.clone()
}

pub fn running_in(root: &Path) -> bool {
    SESSION.lock().as_ref().is_some_and(|session| session.root == root)
}

pub fn current_run_id_in(root: &Path) -> Option<String> {
    SESSION.lock().as_ref().filter(|session| session.root == root)?.id.clone()
}

struct RunGuard;
impl RunGuard {
    fn reserve(root: &Path) -> Result<Self> {
        let mut active = SESSION.lock();
        anyhow::ensure!(active.is_none(), "a soak test is already running");
        *active = Some(Session { root: root.to_path_buf(), id: None, stop_requested: false });
        Ok(Self)
    }

    fn publish(&self, id: &str) {
        if let Some(session) = SESSION.lock().as_mut() {
            session.id = Some(id.to_owned());
        }
    }
}

impl Drop for RunGuard {
    fn drop(&mut self) {
        *SESSION.lock() = None;
    }
}

#[cfg(test)]
#[test]
fn scoped_stop_refuses_starting_unrelated_and_superseded_runs() {
    let root = Path::new("Pier");
    let mut run = Session { root: root.into(), id: None, stop_requested: false };
    assert!(!run.stop(root, "run-a"));
    run.id = Some("run-b".into());
    assert!(!run.stop(Path::new("Island"), "run-b"));
    assert!(!run.stop(root, "run-a"));
    assert!(!run.stop_requested);
    assert!(run.stop(root, "run-b"));
    assert!(run.stop_requested);
}

const SOAK_PERSONA: &str = "## Soak test mode\nThis session is one lap of a multi-hour soak test that looks for memory leaks and slow-downs. Play like a normal player for the whole session at a relaxed pace: prefer long steps (many frames per play_step), keep moving through the level, repeat core loops (fight, collect, die and respawn, open menus). You do not need to hunt for bugs; just report anything that breaks.";

impl Studio {
    fn soak_bridge(&self) -> UnityBridge {
        let cfg = self.config();
        let mut b = UnityBridge::new(&self.paths.root, cfg.unity.editor_path.clone());
        b.eval_cli = cfg.unity.eval_cli.clone();
        b
    }

    pub fn soak_runs(&self) -> Vec<SoakRun> {
        list_runs(&self.paths.root)
    }

    pub fn soak_run(&self, id: &str) -> Option<SoakRun> {
        load_run(&self.paths.root, id)
    }

    pub fn soak_samples(&self, run: &SoakRun) -> Result<(Vec<SoakSample>, Vec<SoakEvent>)> {
        samples_for_run(&self.paths.root, run)
    }

    /// Start a soak session in the background; returns the run id.
    pub async fn soak_start(self: Arc<Self>, opts: SoakOptions) -> Result<String> {
        let opts = opts.validated()?;
        if crate::ai_playtest::running() || crate::playtest::replay_running() {
            bail!("an AI playtest or replay is running — wait for it to finish");
        }
        let root = self.paths.root.clone();
        let guard = RunGuard::reserve(&root)?;
        let now = crate::db::now_ms();
        let id = format!("{now}-{}", opts.mode.slug());
        let mut run = SoakRun { id: id.clone(), options: opts.clone(), started_ms: now, finished_ms: None, status: RunStatus::Running, detail: None, samples_path: String::new(), analysis: None, backlog_ids: vec![], laps: 0 };
        let bridge = self.soak_bridge();
        let mut child = None;
        if opts.mode == SoakMode::Build {
            let dir = run_dir(&root, &id);
            std::fs::create_dir_all(&dir)?;
            let exe = player_executable(opts.build.as_deref().context("build")?);
            let c = studio_proc::tokio_command(&exe)
                .args(opts.build_args(&dir))
                .current_dir(exe.parent().unwrap_or(Path::new(".")))
                .kill_on_drop(true)
                .spawn()
                .with_context(|| format!("starting {}", exe.display()))?;
            child = Some(c);
            run.samples_path = dir.join("samples.jsonl").to_string_lossy().into_owned();
        } else {
            let hb = bridge.heartbeat().filter(|_| bridge.is_online()).context("open the project in Unity first — the soak test runs in your open Editor")?;
            let v = hb.bridge_version.as_deref().and_then(crate::ai_playtest::parse_version).unwrap_or((0, 0, 0));
            if v < MIN_BRIDGE {
                bail!("soak tests need com.studio.agentbridge 0.8.0+ (Setup tab → Update Unity bridge)");
            }
            if hb.is_playing {
                bail!("exit Play Mode first");
            }
            let opts_call = CallOptions { timeout: Duration::from_secs(120), role: "studio".into(), allow_batch: false };
            let r = bridge.call("soak_session", opts.session_args(&id), &opts_call).await?.into_result()?;
            run.samples_path = r["samplesPath"].as_str().context("soak_session returned no samplesPath")?.to_owned();
        }
        save_run(&root, &run)?;
        guard.publish(&id);
        self.log(Level::Info, "soak", format!("soak test {id}: {} for {} — Stop on the Soak tab ends it early", opts.mode.label(), fmt_dur(opts.duration_min as f64 * 60.0)));
        let me = self.clone();
        tokio::spawn(async move {
            let _guard = guard;
            me.soak_drive(run, bridge, child).await;
        });
        Ok(id)
    }

    async fn soak_drive(self: Arc<Self>, mut run: SoakRun, bridge: UnityBridge, mut child: Option<tokio::process::Child>) {
        let root = self.paths.root.clone();
        let deadline = run.deadline_ms();
        let call = CallOptions { timeout: Duration::from_secs(60), role: "studio".into(), allow_batch: false };
        let mut lap: Option<tokio::task::JoinHandle<Result<()>>> = None;
        let mut editor_gone_since: Option<i64> = None;
        let mut crash: Option<String> = None;
        let mut status = RunStatus::Finished;
        loop {
            tokio::time::sleep(Duration::from_millis(POLL_MS)).await;
            let now = crate::db::now_ms();
            if SESSION.lock().as_ref().is_some_and(|session| session.stop_requested) {
                status = RunStatus::Stopped;
                break;
            }
            match run.options.mode {
                SoakMode::Build => {
                    let c = child.as_mut().expect("build mode has a child");
                    match c.try_wait() {
                        Ok(Some(code)) => {
                            let (_, ev) = read_samples(Path::new(&run.samples_path));
                            if !ev.iter().any(|e| e.event == "end") {
                                crash = Some(format!("the player exited with {code} before the soak ended"));
                            }
                            break;
                        }
                        Ok(None) if now > deadline + 5 * 60_000 => {
                            let _ = c.start_kill();
                            crash = Some("the player did not quit after the soak duration (hang?) — killed".into());
                            break;
                        }
                        _ => {}
                    }
                }
                _ => {
                    if bridge.is_online() || bridge.is_busy() {
                        editor_gone_since = None;
                    } else {
                        let since = *editor_gone_since.get_or_insert(now);
                        if now - since > EDITOR_GONE_SECS * 1000 {
                            crash = Some("the Unity Editor stopped responding (no heartbeat for 90 s) — crashed or closed".into());
                            break;
                        }
                        continue;
                    }
                    if matches!(run.options.mode, SoakMode::Random | SoakMode::Idle) {
                        if let Ok(st) = bridge.call("soak_session", json!({"action": "status"}), &call).await.and_then(|r| r.into_result()) {
                            if st["active"] == json!(false) {
                                if st["endReason"].as_str() == Some("stopped") {
                                    status = RunStatus::Stopped;
                                }
                                break;
                            }
                        }
                    } else if now >= deadline {
                        if lap.as_ref().is_none_or(|l| l.is_finished()) {
                            break;
                        }
                    } else if lap.as_ref().is_none_or(|l| l.is_finished()) {
                        if let Some(l) = lap.take() {
                            if let Ok(Err(e)) = l.await {
                                self.log(Level::Warn, "soak", format!("{}: lap {} failed: {e:#}", run.id, run.laps));
                            }
                        }
                        run.laps += 1;
                        let _ = save_run(&root, &run);
                        lap = Some(self.clone().soak_lap(&run.options, call.clone()));
                    }
                }
            }
            if now > deadline + 30 * 60_000 {
                status = RunStatus::Failed;
                run.detail = Some("the session did not end 30 min after its deadline".into());
                break;
            }
        }
        // wind down
        if matches!(run.options.mode, SoakMode::Ai) && lap.as_ref().is_some_and(|l| !l.is_finished()) {
            crate::ai_playtest::cancel();
        }
        if let Some(l) = lap.take() {
            let _ = tokio::time::timeout(Duration::from_secs(300), l).await;
        }
        if let Some(c) = child.as_mut() {
            if status == RunStatus::Stopped {
                let _ = c.start_kill();
            }
        }
        if run.options.mode != SoakMode::Build && crash.is_none() {
            let _ = bridge.call("soak_session", json!({"action": "stop"}), &call).await;
        }
        let dir = run_dir(&root, &run.id);
        let _ = std::fs::create_dir_all(&dir);
        let dst = dir.join("samples.jsonl");
        if Path::new(&run.samples_path) != dst {
            let _ = std::fs::copy(&run.samples_path, &dst);
            run.samples_path = dst.to_string_lossy().into_owned();
        }
        if let Some(why) = &crash {
            status = RunStatus::Crashed;
            run.detail = Some(why.clone());
            let (s, _) = read_samples(&dst);
            let t = s.last().map(|x| x.t).unwrap_or(0.0);
            let line = json!({"event": "crash", "detail": why, "utcMs": crate::db::now_ms(), "t": t}).to_string();
            let _ = std::fs::OpenOptions::new().append(true).create(true).open(&dst).and_then(|mut f| std::io::Write::write_all(&mut f, format!("{line}\n").as_bytes()));
            let logs: Vec<PathBuf> = match run.options.mode {
                SoakMode::Build => vec![dir.join("Player.log")],
                _ => editor_log_path().into_iter().collect(),
            };
            match crate::crashes::import_paths(&self.db, &root, &logs.into_iter().filter(|p| p.exists()).collect::<Vec<_>>()) {
                Ok(sum) => self.log(Level::Info, "soak", format!("{}: imported the crash log into the Crashes tab ({} report(s))", run.id, sum.reports)),
                Err(e) => self.log(Level::Warn, "soak", format!("{}: crash log import failed: {e:#}", run.id)),
            }
        }
        run.status = status;
        run.finished_ms = Some(crate::db::now_ms());
        let (samples, events) = read_samples(&dst);
        let a = analyze(&samples, &events, &AnalysisConfig::default());
        let _ = std::fs::write(run.report_path(&root), report_markdown(&run, &a));
        for f in a.findings.iter().filter(|f| f.severity == Severity::High) {
            let refs = vec![run.report_path(&root), dst.clone()];
            match self.db.backlog_add(&bug_prompt(&run, f, &samples), &["bug".into(), "soak".into()], &refs, 1) {
                Ok(id) => run.backlog_ids.push(id),
                Err(e) => self.log(Level::Warn, "soak", format!("backlog: {e:#}")),
            }
        }
        let worst = a.worst();
        let summary = format!("{} finding(s){}", a.findings.iter().filter(|f| f.severity != Severity::Info).count(), if run.backlog_ids.is_empty() { String::new() } else { format!(", {} bug(s) filed", run.backlog_ids.len()) });
        run.analysis = Some(a);
        let _ = save_run(&root, &run);
        prune_runs(&root);
        self.log(if worst == Some(Severity::High) { Level::Warn } else { Level::Info }, "soak", format!("soak test {} {:?}: {summary}", run.id, run.status));
        self.toast("Soak test finished", &format!("{} — {summary}", run.options.mode.label()));
    }

    /// One replay or AI lap (the bridge keeps sampling meanwhile).
    fn soak_lap(self: Arc<Self>, opts: &SoakOptions, call: CallOptions) -> tokio::task::JoinHandle<Result<()>> {
        let opts = opts.clone();
        tokio::spawn(async move {
            match opts.mode {
                SoakMode::Replay => {
                    let name = opts.replay.clone().unwrap_or_default();
                    let mut args = json!({"replayPath": format!("Tests/Replays/{name}/replay.json")});
                    if let Some(s) = &opts.scene {
                        args["scenePath"] = json!(s);
                    }
                    let long = CallOptions { timeout: Duration::from_secs(45 * 60), ..call };
                    self.soak_bridge().call("input_replay", args, &long).await?.into_result()?;
                    Ok(())
                }
                SoakMode::Ai => {
                    let persona = format!("{SOAK_PERSONA}\nUse frames ≈ {} per step.", opts.ai_step_frames);
                    self.ai_playtest_opts("Soak test lap: keep playing normally".into(), crate::ai_playtest::AiPlaytestOpts { persona: Some(persona), name_prefix: Some("soak".into()) }).await.map(|_| ())
                }
                _ => Ok(()),
            }
        })
    }

    /// File a backlog bug for one finding of a finished run.
    pub fn soak_file_bug(&self, run_id: &str, finding: usize) -> Result<i64> {
        let root = &self.paths.root;
        let mut run = load_run(root, run_id).context("soak run not found")?;
        let a = run.analysis.clone().context("the run has no analysis yet")?;
        let f = a.findings.get(finding).context("no such finding")?;
        let path = sample_file(root, &run)?;
        let (samples, _) = read_run_samples(&path)?;
        let mut refs = vec![path];
        if let Some(report) = saved_report(root, &run) {
            refs.push(report);
        }
        let id = self.db.backlog_add(&bug_prompt(&run, f, &samples), &["bug".into(), "soak".into()], &refs, 2)?;
        run.backlog_ids.push(id);
        save_run(root, &run)?;
        Ok(id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn saved_run(id: &str) -> SoakRun {
        SoakRun {
            id: id.to_owned(),
            options: SoakOptions::default(),
            started_ms: 1,
            finished_ms: Some(2),
            status: RunStatus::Finished,
            detail: None,
            samples_path: "retired-checkout/samples.jsonl".into(),
            analysis: None,
            backlog_ids: Vec::new(),
            laps: 0,
        }
    }

    #[test]
    fn archived_recording_survives_a_checkout_move_and_ignores_old_paths() -> Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        let other = tempfile::tempdir()?;
        let foreign = other.path().join("samples.jsonl");
        std::fs::write(&foreign, r#"{"t":100,"frames":20}"#)?;
        let mut run = saved_run("12-random");
        run.samples_path = foreign.to_string_lossy().into_owned();
        save_run(root, &run)?;
        let verified = load_run(root, &run.id).context("missing fixture metadata")?;
        assert!(samples_for_run(root, &verified).is_err());
        let archive = run_dir(root, &run.id);
        std::fs::write(archive.join("samples.jsonl"), r#"{"t":5,"frames":10}"#)?;
        let (samples, _) = samples_for_run(root, &verified)?;
        assert_eq!((samples[0].t, samples[0].frames), (5.0, 10));
        std::fs::write(archive.join("report.md"), "Selected run report")?;
        assert_eq!(std::fs::read_to_string(saved_report(root, &verified).unwrap())?, "Selected run report");
        run.id = "13-idle".into();
        std::fs::write(archive.join("run.json"), serde_json::to_vec(&run)?)?;
        assert!(load_run(root, "12-random").is_none());
        assert!(load_run(root, "").is_none());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn recording_evidence_rejects_redirects_and_oversized_files() -> Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        let run = saved_run("12-random");
        save_run(root, &run)?;
        let archive = run_dir(root, &run.id);
        let other = tempfile::tempdir()?;
        let foreign = other.path().join("foreign.jsonl");
        std::fs::write(&foreign, r#"{"t":5,"frames":10}"#)?;
        let samples = archive.join("samples.jsonl");
        std::os::unix::fs::symlink(&foreign, &samples)?;
        std::os::unix::fs::symlink(&foreign, archive.join("report.md"))?;
        assert!(samples_for_run(root, &run).is_err());
        assert!(saved_report(root, &run).is_none());
        std::fs::remove_file(&samples)?;
        std::fs::File::create(&samples)?.set_len(MAX_SAMPLE_BYTES + 1)?;
        assert!(samples_for_run(root, &run).is_err());
        Ok(())
    }

    #[test]
    fn active_run_reads_only_the_matching_bridge_recording() -> Result<()> {
        let project = tempfile::tempdir()?;
        let root = project.path();
        let mut run = saved_run("21-random");
        run.status = RunStatus::Running;
        let path = root.join("Library/AgentBridge/soak").join(&run.id);
        std::fs::create_dir_all(&path)?;
        std::fs::write(path.join("samples.jsonl"), r#"{"t":10,"frames":2}"#)?;
        let (samples, _) = samples_for_run(root, &run)?;
        assert_eq!(samples[0].t, 10.0);
        run.status = RunStatus::Finished;
        assert!(samples_for_run(root, &run).is_err());
        Ok(())
    }


    fn series(minutes: usize, every_s: f64, f: impl Fn(f64) -> (f64, u64)) -> Vec<SoakSample> {
        let n = (minutes as f64 * 60.0 / every_s) as usize;
        (0..=n)
            .map(|i| {
                let t = i as f64 * every_s;
                let (mono, objects) = f(t);
                SoakSample { t, playing: true, frames: 300, mono_used_mb: mono, allocated_mb: 400.0 + mono, game_objects: objects, textures: 120, frame_ms_p50: 12.0, frame_ms_p95: 15.0, ..Default::default() }
            })
            .collect()
    }

    #[test]
    fn regression_basics() {
        let r = linreg(&[(0.0, 1.0), (1.0, 3.0), (2.0, 5.0), (3.0, 7.0)]).unwrap();
        assert!((r.slope - 2.0).abs() < 1e-9 && (r.intercept - 1.0).abs() < 1e-9 && (r.r2 - 1.0).abs() < 1e-9);
        assert!(linreg(&[(0.0, 1.0), (1.0, 2.0)]).is_none());
        assert!(linreg(&[(1.0, 1.0), (1.0, 2.0), (1.0, 3.0)]).is_none());
        let tr = troughs(&[(0.0, 5.0), (1.0, 3.0), (2.0, 9.0), (3.0, 1.0), (4.0, 8.0), (5.0, 2.0)], 3);
        assert_eq!(tr, vec![(1.0, 3.0), (3.0, 1.0), (5.0, 2.0)]);
        assert_eq!(fmt_dur(3725.0), "1h02m");
        assert_eq!(fmt_dur(65.0), "1m05s");
    }

    #[test]
    fn flat_memory_is_healthy() {
        let s = series(60, 10.0, |t| (80.0 + (t * 0.7).sin() * 0.5, 500));
        let a = analyze(&s, &[], &AnalysisConfig::default());
        assert!(a.findings.iter().all(|f| f.severity == Severity::Info || f.kind == FindingKind::Errors), "{:?}", a.findings);
        assert!(a.worst().is_none());
        assert_eq!(a.stats.samples, s.len());
    }

    #[test]
    fn steady_leak_is_found_with_high_confidence() {
        // +60 MB/h managed, +40 objects/h
        let s = series(90, 10.0, |t| (80.0 + t / 60.0, 500 + (t / 90.0) as u64));
        let a = analyze(&s, &[], &AnalysisConfig::default());
        let mem = a.findings.iter().find(|f| f.kind == FindingKind::MemoryLeak && f.metric.contains("managed")).expect("managed leak");
        assert_eq!(mem.severity, Severity::High);
        assert!(mem.confidence > 0.9, "{}", mem.confidence);
        assert!(mem.message.contains("MB/h"));
        assert!(a.findings.iter().any(|f| f.kind == FindingKind::ObjectLeak && f.metric == "scene objects"));
        assert_eq!(a.worst(), Some(Severity::High));
    }

    #[test]
    fn gc_sawtooth_is_not_a_leak() {
        // allocations climb 4 MB per 5 min, then the GC drops back to the same floor
        let s = series(120, 10.0, |t| (80.0 + (t % 300.0) / 300.0 * 20.0, 500));
        let a = analyze(&s, &[], &AnalysisConfig::default());
        assert!(!a.findings.iter().any(|f| f.kind == FindingKind::MemoryLeak), "{:?}", a.findings);
        // …but a sawtooth whose floor rises is
        let s2 = series(120, 10.0, |t| (80.0 + t / 120.0 + (t % 300.0) / 300.0 * 20.0, 500));
        assert!(analyze(&s2, &[], &AnalysisConfig::default()).findings.iter().any(|f| f.kind == FindingKind::MemoryLeak));
    }

    #[test]
    fn short_runs_get_no_leak_verdict() {
        let s = series(5, 10.0, |t| (80.0 + t, 500));
        let a = analyze(&s, &[], &AnalysisConfig::default());
        assert!(a.findings.iter().any(|f| f.kind == FindingKind::NotEnoughData));
        assert!(!a.findings.iter().any(|f| f.kind == FindingKind::MemoryLeak));
        assert!(analyze(&s[..2], &[], &AnalysisConfig::default()).findings[0].message.contains("only 2"));
    }

    #[test]
    fn frame_time_drift_errors_and_crashes() {
        let mut s = series(60, 10.0, |_| (80.0, 500));
        let n = s.len();
        for (i, x) in s.iter_mut().enumerate() {
            x.frame_ms_p95 = 14.0 + 20.0 * i as f64 / n as f64; // 14 → 34 ms
        }
        for x in s.iter_mut().skip(100).take(4) {
            x.errors = 5;
            x.last_error = Some("NullReferenceException: Enemy.Update".into());
        }
        let ev = vec![SoakEvent { event: "crash".into(), detail: "no heartbeat".into(), utc_ms: 0, t: 3600.0 }, SoakEvent { event: "playModeExited".into(), detail: String::new(), utc_ms: 0, t: 1800.0 }];
        let a = analyze(&s, &ev, &AnalysisConfig::default());
        let d = a.findings.iter().find(|f| f.kind == FindingKind::FrameTimeDrift).expect("drift");
        assert_eq!(d.severity, Severity::High, "{}", d.message);
        assert!(a.stats.frame_p95_end_ms > 2.0 * a.stats.frame_p95_start_ms);
        let b = a.findings.iter().find(|f| f.kind == FindingKind::ErrorBurst).expect("burst");
        assert!(b.message.contains("NullReferenceException") && b.message.contains("20 errors"), "{}", b.message);
        assert!(a.findings.iter().any(|f| f.kind == FindingKind::Crash && f.severity == Severity::High));
        assert!(a.findings.iter().any(|f| f.kind == FindingKind::PlayModeExited));
        assert_eq!(a.findings[0].severity, Severity::High, "sorted by severity");
        // a few scattered errors are a low finding, not a burst
        let mut q = series(30, 10.0, |_| (80.0, 500));
        q[10].errors = 1;
        q[100].errors = 1;
        let a = analyze(&q, &[], &AnalysisConfig::default());
        assert!(a.findings.iter().any(|f| f.kind == FindingKind::Errors && f.severity == Severity::Low));
    }

    #[test]
    fn samples_parse_from_bridge_lines() {
        let text = r#"{"event":"start","detail":"random","utcMs":1,"t":0}
{"t":0,"utcMs":1,"playing":true,"paused":false,"frame":10,"allocatedMB":512.5,"reservedMB":600,"monoUsedMB":80.25,"monoHeapMB":96,"gfxMB":64,"gcCount":3,"textures":120,"meshes":40,"materials":30,"audioClips":12,"gameObjects":510,"frames":299,"frameMsP50":12.1,"frameMsP95":16.4,"frameMsMax":40.2,"errors":0,"warnings":1,"lastError":null}
not json
{"t":10,"utcMs":10001,"playing":true,"monoUsedMB":81,"errors":2,"lastError":"boom"}
{"event":"end","detail":"duration","utcMs":20000,"t":20}
"#;
        let (s, e) = parse_samples(text);
        assert_eq!(s.len(), 2);
        assert_eq!(e.len(), 2);
        assert!((s[0].allocated_mb - 512.5).abs() < 1e-9 && s[0].game_objects == 510 && s[0].audio_clips == 12 && (s[0].frame_ms_p95 - 16.4).abs() < 1e-9);
        assert_eq!(s[1].last_error.as_deref(), Some("boom"));
        assert_eq!(e[1].detail, "duration");
        let tl = timeline(&s, 10.0, 8);
        assert!(tl.contains("mono=81.0MB") && tl.lines().count() == 2);
    }

    #[test]
    fn options_validate_and_build_args() {
        assert!(SoakOptions { duration_min: 0, ..Default::default() }.validated().is_err());
        assert!(SoakOptions { duration_min: MAX_MINUTES + 1, ..Default::default() }.validated().is_err());
        assert!(SoakOptions { mode: SoakMode::Replay, ..Default::default() }.validated().is_err());
        assert!(SoakOptions { mode: SoakMode::Replay, replay: Some("../x".into()), ..Default::default() }.validated().is_err());
        assert!(SoakOptions { mode: SoakMode::Build, ..Default::default() }.validated().is_err());
        assert!(SoakOptions { scene: Some("C:/x.unity".into()), ..Default::default() }.validated().is_err());
        let o = SoakOptions { sample_every_sec: 0, scene: Some(String::new()), ..Default::default() }.validated().unwrap();
        assert_eq!((o.sample_every_sec, o.scene.clone()), (1, None));
        let a = o.session_args("r1");
        assert_eq!((a["input"].as_str(), a["enterPlayMode"].as_bool()), (Some("random"), Some(true)));
        let ext = SoakOptions { mode: SoakMode::Ai, ..Default::default() }.session_args("r2");
        assert_eq!((ext["input"].as_str(), ext["enterPlayMode"].as_bool()), (Some("external"), Some(false)));
        let b = SoakOptions { duration_min: 120, seed: 7, ..Default::default() }.build_args(Path::new("/tmp/soak"));
        assert_eq!(&b[..10], ["-soak", "/tmp/soak", "-soakMinutes", "120", "-soakSampleSec", "10", "-soakSeed", "7", "-soakInput", "random"]);
        assert_eq!(b[10], "-logFile");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn build_mode_end_to_end_with_a_fake_player() {
        use std::os::unix::fs::PermissionsExt;
        let repo = crate::worktree::tests::init_repo();
        std::fs::write(repo.path().join(".git/info/exclude"), "/.gamedev-studio/\n").unwrap();
        let (tx, _rx) = crate::events::channel();
        let s = Studio::open(repo.path(), crate::config::StudioConfig::default(), tx).await.unwrap();
        let bin = tempfile::tempdir().unwrap();
        // a "player" that writes a leaking series; the crashing one exits before the end event
        let player = |name: &str, crash: bool| {
            let p = bin.path().join(name);
            let body = format!(
                "#!/bin/sh\ndir=\"$2\"\nmkdir -p \"$dir\"\nf=\"$dir/samples.jsonl\"\nprintf '{{\"event\":\"start\",\"detail\":\"random\",\"utcMs\":1,\"t\":0}}\\n' > \"$f\"\ni=0\nwhile [ $i -lt 80 ]; do printf '{{\"t\":%d,\"playing\":true,\"monoUsedMB\":%d,\"frames\":10,\"frameMsP95\":16,\"gameObjects\":500}}\\n' $((i*15)) $((80+i)) >> \"$f\"; i=$((i+1)); done\n{}printf '{{\"event\":\"end\",\"detail\":\"duration\",\"utcMs\":2,\"t\":1200}}\\n' >> \"$f\"\n",
                if crash { "exit 3\n" } else { "" }
            );
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let ok = player("game-ok", false);
        let bad = player("game-crash", true);
        tokio::time::sleep(Duration::from_millis(100)).await;
        async fn start(s: &Arc<Studio>, exe: &Path) -> String {
            for _ in 0..50 {
                let o = SoakOptions { mode: SoakMode::Build, build: Some(exe.to_path_buf()), duration_min: 20, ..Default::default() };
                match s.clone().soak_start(o).await {
                    Ok(id) => return id,
                    Err(e) if format!("{e:#}").contains("busy") => tokio::time::sleep(Duration::from_millis(20)).await,
                    Err(e) => panic!("{e:#}"),
                }
            }
            panic!("could not start the fake player");
        }
        async fn wait_done() {
            for _ in 0..400 {
                if !running() {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
            panic!("soak run did not finish");
        }

        let id = start(&s, &ok).await;
        assert!(running());
        assert!(s.clone().soak_start(SoakOptions::default()).await.is_err(), "one session at a time");
        wait_done().await;
        let run = s.soak_run(&id).unwrap();
        assert_eq!(run.status, RunStatus::Finished, "{:?}", run.detail);
        let a = run.analysis.as_ref().unwrap();
        assert!(a.findings.iter().any(|f| f.kind == FindingKind::MemoryLeak && f.severity == Severity::High), "{:?}", a.findings);
        assert_eq!(run.backlog_ids.len(), a.findings.iter().filter(|f| f.severity == Severity::High).count());
        assert!(run.report_path(repo.path()).is_file());
        // macOS temp dirs are reached via the /var → /private/var symlink: compare canonical forms
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        assert!(run.samples_path.ends_with("samples.jsonl"));
        assert!(canon(Path::new(&run.samples_path)).starts_with(canon(&run_dir(repo.path(), &id))), "{} vs {}", run.samples_path, run_dir(repo.path(), &id).display());
        let item = s.db.backlog_item(run.backlog_ids[0]).unwrap().unwrap();
        assert!(item.prompt.contains("Sample timeline") && item.labels.contains(&"soak".to_string()));

        let id2 = start(&s, &bad).await;
        wait_done().await;
        let run2 = s.soak_run(&id2).unwrap();
        assert_eq!(run2.status, RunStatus::Crashed);
        assert!(run2.detail.as_deref().unwrap_or("").contains("exited"), "{:?}", run2.detail);
        assert!(run2.analysis.as_ref().unwrap().findings.iter().any(|f| f.kind == FindingKind::Crash));
        let (_, ev) = read_samples(Path::new(&run2.samples_path));
        assert!(ev.iter().any(|e| e.event == "crash"));
        assert!(s.soak_file_bug(&id2, 0).is_ok());
        assert_eq!(s.soak_runs().len(), 2);
        s.shutdown().await;
    }

    #[test]
    fn runs_round_trip_and_bug_prompt() {
        let t = tempfile::tempdir().unwrap();
        let run = SoakRun { id: "100-random".into(), options: SoakOptions::default(), started_ms: 100, finished_ms: Some(200), status: RunStatus::Finished, detail: None, samples_path: "x".into(), analysis: None, backlog_ids: vec![], laps: 0 };
        save_run(t.path(), &run).unwrap();
        assert_eq!(load_run(t.path(), "100-random").unwrap(), run);
        assert!(load_run(t.path(), "../x").is_none());
        assert_eq!(list_runs(t.path()).len(), 1);
        let s = series(60, 10.0, |t| (80.0 + t / 60.0, 500));
        let a = analyze(&s, &[], &AnalysisConfig::default());
        let md = report_markdown(&run, &a);
        assert!(md.contains("| managed heap (MB) |") && md.contains("MemoryLeak"));
        let p = bug_prompt(&run, &a.findings[0], &s);
        assert!(p.contains("Sample timeline") && p.contains("seed 1"));
        assert!(editor_log_path().is_some() || std::env::var_os("HOME").is_none());
    }
}
