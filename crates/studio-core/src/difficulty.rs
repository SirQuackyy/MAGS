//! Dynamic difficulty: profiles (`Design/difficulty/<name>.toml`), a Rust mirror of the
//! `difficulty` starter kit's director rule, a Monte Carlo simulator over recorded playtests and a
//! fitter that tunes the director so players stay in the target "flow" band.
//!
//! **The rule** (identical in `DifficultyDirector.cs`): every `update_interval_s` the director
//! turns the signals of the last `window_s` seconds into a *pressure* in [-1, 1] — positive when
//! the player struggles (more deaths / damage than the target, slow checkpoints, low accuracy),
//! negative when it's too easy — as the weighted mean of each signal's normalised error. Inside
//! ±`hysteresis` nothing changes; outside, the level moves by `-gain × (pressure ∓ hysteresis)`,
//! clamped to ±`max_step`, then to [`min`, `max`] (and to ≤ `assist_level` in assist mode). With
//! `enabled = false` ("no DDA") the level stays at `initial`.
//!
//! **Simulation**: each recorded session (Tests/Replays, deaths/damage from the starter kit's
//! `StudioTelemetry` events) gives a base death rate at the difficulty it was played at (from
//! `difficulty` events, else the profile's `initial`). Raising the level by 1 multiplies that rate
//! by `elasticity` (a model assumption, editable). Each run replays the session's length with
//! Poisson deaths/damage at the current level and the director reacting. **Fitting** grid-searches
//! gain × hysteresis × initial for the best mean time-in-band (penalising oscillation).

use crate::balance::Rng;
use crate::engine::Studio;
use crate::heatmap::{self, HeatSession};
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub const DIR: &str = "Design/difficulty";
/// Where `difficulty_profile apply` writes the ScriptableObject.
pub const UNITY_DIR: &str = "Assets/_Project/Settings/Difficulty";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Target {
    /// Deaths per 10 minutes of play the game should land on.
    pub deaths_per_10min: f64,
    /// ± tolerance around the target (deaths per 10 min) — the "flow band".
    pub band: f64,
    /// Optional damage taken per minute target (in Health units); 0 = ignore damage.
    pub damage_per_min: f64,
}

impl Default for Target {
    fn default() -> Self {
        Self { deaths_per_10min: 4.0, band: 2.0, damage_per_min: 0.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Director {
    pub initial: f64,
    pub min: f64,
    pub max: f64,
    /// Level change per unit of pressure beyond the hysteresis band.
    pub gain: f64,
    /// Pressure dead zone (no change while |pressure| ≤ hysteresis).
    pub hysteresis: f64,
    /// Largest change per update.
    pub max_step: f64,
    pub update_interval_s: f64,
    /// Signals are averaged over this rolling window.
    pub window_s: f64,
}

impl Default for Director {
    fn default() -> Self {
        Self { initial: 0.5, min: 0.0, max: 1.0, gain: 0.2, hysteresis: 0.15, max_step: 0.1, update_interval_s: 30.0, window_s: 300.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Signals {
    pub deaths_weight: f64,
    pub damage_weight: f64,
    pub checkpoint_weight: f64,
    pub accuracy_weight: f64,
    /// Expected seconds per checkpoint (0 = signal off).
    pub checkpoint_par_s: f64,
    /// Expected hit ratio 0–1 (0 = signal off).
    pub accuracy_target: f64,
}

impl Default for Signals {
    fn default() -> Self {
        Self { deaths_weight: 1.0, damage_weight: 0.5, checkpoint_weight: 0.5, accuracy_weight: 0.3, checkpoint_par_s: 0.0, accuracy_target: 0.0 }
    }
}

/// A gameplay value driven by the level (piecewise-linear over `points` = `[level, value]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Parameter {
    pub name: String,
    pub label: String,
    pub points: Vec<[f64; 2]>,
}

impl Default for Parameter {
    fn default() -> Self {
        Self { name: String::new(), label: String::new(), points: vec![[0.0, 1.0], [1.0, 1.0]] }
    }
}

impl Parameter {
    /// Piecewise-linear value at `level` (clamped to the first/last point).
    pub fn eval(&self, level: f64) -> f64 {
        eval_points(&self.points, level)
    }
}

pub fn eval_points(points: &[[f64; 2]], level: f64) -> f64 {
    match points {
        [] => 1.0,
        [p] => p[1],
        _ => {
            if level <= points[0][0] {
                return points[0][1];
            }
            for w in points.windows(2) {
                let (a, b) = (w[0], w[1]);
                if level <= b[0] {
                    let span = b[0] - a[0];
                    return if span <= 0.0 { b[1] } else { a[1] + (b[1] - a[1]) * (level - a[0]) / span };
                }
            }
            points[points.len() - 1][1]
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct DifficultyProfile {
    pub name: String,
    /// false = "no DDA": the level stays at `director.initial`.
    pub enabled: bool,
    pub target: Target,
    pub director: Director,
    /// Assist mode caps the level here (accessibility option in the game's settings).
    pub assist_level: f64,
    pub signals: Signals,
    pub parameters: Vec<Parameter>,
    /// Simulation model: deaths at level 1 ÷ deaths at level 0 (how strongly difficulty bites).
    pub elasticity: f64,
}

impl Default for DifficultyProfile {
    fn default() -> Self {
        let p = |name: &str, label: &str, pts: &[[f64; 2]]| Parameter { name: name.into(), label: label.into(), points: pts.to_vec() };
        Self {
            name: "default".into(),
            enabled: true,
            target: Target::default(),
            director: Director::default(),
            assist_level: 0.2,
            signals: Signals::default(),
            parameters: vec![
                p("enemy_health", "Enemy health ×", &[[0.0, 0.7], [0.5, 1.0], [1.0, 1.4]]),
                p("enemy_damage", "Enemy damage ×", &[[0.0, 0.6], [0.5, 1.0], [1.0, 1.5]]),
                p("spawn_rate", "Spawn rate ×", &[[0.0, 0.75], [0.5, 1.0], [1.0, 1.3]]),
                p("aim_assist", "Aim assist", &[[0.0, 0.6], [0.5, 0.25], [1.0, 0.0]]),
                p("checkpoint_spacing", "Checkpoint spacing ×", &[[0.0, 0.6], [0.5, 1.0], [1.0, 1.4]]),
            ],
            elasticity: 4.0,
        }
    }
}

/// Target-experience presets for the UI (name, deaths/10 min, band).
pub const EXPERIENCES: &[(&str, f64, f64)] = &[("Relaxed", 1.0, 1.0), ("Challenging but fair", 4.0, 2.0), ("Hardcore", 10.0, 4.0)];

fn name_ok(n: &str) -> bool {
    !n.is_empty() && n.len() <= 64 && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

impl DifficultyProfile {
    /// Human-readable problems (empty = valid).
    pub fn problems(&self) -> Vec<String> {
        let mut p = vec![];
        if !name_ok(&self.name) {
            p.push("name: letters, digits, - and _ only (max 64)".into());
        }
        let d = &self.director;
        if !(0.0..=1.0).contains(&d.min) || !(0.0..=1.0).contains(&d.max) || d.min >= d.max {
            p.push("director: need 0 ≤ min < max ≤ 1".into());
        }
        if d.initial < d.min || d.initial > d.max {
            p.push("director.initial must be between min and max".into());
        }
        if !(0.0..=2.0).contains(&d.gain) {
            p.push("director.gain must be in [0, 2]".into());
        }
        if !(0.0..0.9).contains(&d.hysteresis) {
            p.push("director.hysteresis must be in [0, 0.9)".into());
        }
        if !(0.0..=1.0).contains(&d.max_step) || d.max_step == 0.0 {
            p.push("director.max_step must be in (0, 1]".into());
        }
        if !(1.0..=600.0).contains(&d.update_interval_s) {
            p.push("director.update_interval_s must be 1–600 s".into());
        }
        if !(10.0..=3600.0).contains(&d.window_s) || d.window_s < d.update_interval_s {
            p.push("director.window_s must be 10–3600 s and ≥ update_interval_s".into());
        }
        if self.target.deaths_per_10min < 0.0 || self.target.band < 0.0 || self.target.damage_per_min < 0.0 {
            p.push("target values can't be negative".into());
        }
        if !(0.0..=1.0).contains(&self.assist_level) {
            p.push("assist_level must be in [0, 1]".into());
        }
        if !(1.0..=50.0).contains(&self.elasticity) {
            p.push("elasticity must be in [1, 50]".into());
        }
        let s = &self.signals;
        if [s.deaths_weight, s.damage_weight, s.checkpoint_weight, s.accuracy_weight].iter().any(|w| *w < 0.0) {
            p.push("signal weights can't be negative".into());
        }
        let mut names = std::collections::BTreeSet::new();
        for par in &self.parameters {
            if !name_ok(&par.name) {
                p.push(format!("parameter `{}`: name must be letters, digits, - or _", par.name));
            }
            if !names.insert(par.name.as_str()) {
                p.push(format!("parameter `{}` is defined twice", par.name));
            }
            if par.points.is_empty() {
                p.push(format!("parameter `{}` needs at least one point", par.name));
            }
            if par.points.windows(2).any(|w| w[1][0] < w[0][0]) {
                p.push(format!("parameter `{}`: points must be sorted by level", par.name));
            }
            if par.points.iter().any(|q| !(0.0..=1.0).contains(&q[0]) || !q[1].is_finite()) {
                p.push(format!("parameter `{}`: levels must be in [0, 1] and values finite", par.name));
            }
        }
        p
    }

    pub fn validate(&self) -> Result<()> {
        let p = self.problems();
        if !p.is_empty() {
            bail!("difficulty profile `{}`: {}", self.name, p.join("; "));
        }
        Ok(())
    }

    pub fn param(&self, name: &str, level: f64) -> Option<f64> {
        self.parameters.iter().find(|p| p.name == name).map(|p| p.eval(level))
    }

    /// Payload of `difficulty_profile_apply` — keys are the serialized field names of
    /// `Game.Starter.Difficulty.DifficultyProfile` (checked by a test against the C#).
    pub fn unity_payload(&self) -> Value {
        json!({
            "enabled": self.enabled,
            "targetDeathsPer10Min": self.target.deaths_per_10min,
            "targetBand": self.target.band,
            "targetDamagePerMinute": self.target.damage_per_min,
            "initialLevel": self.director.initial,
            "minLevel": self.director.min,
            "maxLevel": self.director.max,
            "gain": self.director.gain,
            "hysteresis": self.director.hysteresis,
            "maxStep": self.director.max_step,
            "updateInterval": self.director.update_interval_s,
            "windowSeconds": self.director.window_s,
            "assistLevel": self.assist_level,
            "deathsWeight": self.signals.deaths_weight,
            "damageWeight": self.signals.damage_weight,
            "checkpointWeight": self.signals.checkpoint_weight,
            "accuracyWeight": self.signals.accuracy_weight,
            "checkpointPar": self.signals.checkpoint_par_s,
            "accuracyTarget": self.signals.accuracy_target,
            "parameters": self.parameters.iter().map(|p| json!({"name": p.name, "label": p.label, "points": p.points.iter().map(|q| json!({"x": q[0], "y": q[1]})).collect::<Vec<_>>()})).collect::<Vec<_>>(),
        })
    }
}

// ------------------------------------------------------------------ storage

pub fn profile_path(root: &Path, name: &str) -> PathBuf {
    root.join(DIR).join(format!("{name}.toml"))
}

pub fn list_profiles(root: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(root.join(DIR))
        .map(|d| d.flatten().filter_map(|e| e.file_name().to_str().and_then(|n| n.strip_suffix(".toml")).map(str::to_owned)).collect())
        .unwrap_or_default();
    v.sort();
    v
}

pub fn parse_profile(text: &str) -> Result<DifficultyProfile> {
    toml::from_str(text).context("difficulty profile TOML")
}

pub fn load_profile(root: &Path, name: &str) -> Result<DifficultyProfile> {
    if !name_ok(name) {
        bail!("bad profile name `{name}`");
    }
    let p = profile_path(root, name);
    let text = std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?;
    let mut prof = parse_profile(&text)?;
    prof.name = name.into();
    Ok(prof)
}

pub fn save_profile(root: &Path, p: &DifficultyProfile) -> Result<PathBuf> {
    p.validate()?;
    let path = profile_path(root, &p.name);
    std::fs::create_dir_all(path.parent().unwrap())?;
    let text = format!(
        "# Dynamic difficulty profile — edited in the studio's Difficulty tab or with difficulty_profile.\n# Applied to Unity as {UNITY_DIR}/{}.asset (DifficultyProfile, the `difficulty` starter kit).\n{}",
        p.name,
        toml::to_string_pretty(p)?
    );
    std::fs::write(&path, text)?;
    Ok(path)
}

// ------------------------------------------------------------------ the director rule

/// Signal readings over the current window (None = no data for that signal).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Readings {
    pub deaths_per_10min: Option<f64>,
    pub damage_per_min: Option<f64>,
    /// Average seconds per checkpoint reached in the window.
    pub checkpoint_s: Option<f64>,
    /// Hits ÷ shots in the window.
    pub accuracy: Option<f64>,
}

/// Weighted mean of normalised signal errors, clamped to [-1, 1]; positive = struggling.
pub fn pressure(p: &DifficultyProfile, r: &Readings) -> f64 {
    let s = &p.signals;
    let t = &p.target;
    let mut sum = 0.0;
    let mut w = 0.0;
    let mut add = |weight: f64, err: f64| {
        if weight > 0.0 && err.is_finite() {
            sum += weight * err.clamp(-1.0, 1.0);
            w += weight;
        }
    };
    if let Some(d) = r.deaths_per_10min {
        add(s.deaths_weight, (d - t.deaths_per_10min) / t.deaths_per_10min.max(0.5).max(t.band));
    }
    if let (Some(d), true) = (r.damage_per_min, t.damage_per_min > 0.0) {
        add(s.damage_weight, (d - t.damage_per_min) / t.damage_per_min);
    }
    if let (Some(c), true) = (r.checkpoint_s, s.checkpoint_par_s > 0.0) {
        add(s.checkpoint_weight, (c - s.checkpoint_par_s) / s.checkpoint_par_s);
    }
    if let (Some(a), true) = (r.accuracy, s.accuracy_target > 0.0) {
        add(s.accuracy_weight, (s.accuracy_target - a) / s.accuracy_target);
    }
    if w == 0.0 {
        0.0
    } else {
        (sum / w).clamp(-1.0, 1.0)
    }
}

/// One director update: new level from the current level and the window's readings.
pub fn step(p: &DifficultyProfile, level: f64, r: &Readings, assist: bool) -> f64 {
    let d = &p.director;
    let cap = |l: f64| {
        let l = l.clamp(d.min, d.max);
        if assist {
            l.min(p.assist_level.max(d.min))
        } else {
            l
        }
    };
    if !p.enabled {
        return cap(d.initial);
    }
    let pr = pressure(p, r);
    if pr.abs() <= d.hysteresis {
        return cap(level);
    }
    let beyond = pr - d.hysteresis * pr.signum();
    let delta = (-d.gain * beyond).clamp(-d.max_step, d.max_step);
    cap(level + delta)
}

// ------------------------------------------------------------------ sessions → simulation input

/// What the simulator needs from one recording.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStats {
    pub name: String,
    pub scene: String,
    pub duration_s: f64,
    pub deaths: usize,
    pub damage_events: usize,
    pub damage_total: f64,
    /// Level the session was played at (from `difficulty` events) — None = unknown.
    pub recorded_level: Option<f64>,
}

fn is_player_death(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    heatmap::is_death(&n) && !n.starts_with("enemy")
}

fn is_player_damage(name: &str) -> bool {
    let n = name.to_ascii_lowercase();
    n == "player_damage" || n == "damage_taken" || n == "player_hit"
}

pub fn session_stats(s: &HeatSession) -> SessionStats {
    // prefer explicit player events when the game reports both
    let has_player = s.events.iter().any(|e| e.name.to_ascii_lowercase().starts_with("player_"));
    let deaths = s.events.iter().filter(|e| if has_player { e.name.eq_ignore_ascii_case("player_death") } else { is_player_death(&e.name) }).count();
    let dmg: Vec<f64> = s.events.iter().filter(|e| is_player_damage(&e.name)).map(|e| e.data.trim().parse::<f64>().unwrap_or(1.0)).collect();
    let levels: Vec<f64> = s.events.iter().filter(|e| e.name == "difficulty").filter_map(|e| e.data.trim().parse::<f64>().ok()).collect();
    let duration = if s.duration_s > 0.0 { s.duration_s } else { s.events.iter().map(|e| e.t).fold(0.0, f64::max) };
    SessionStats {
        name: s.name.clone(),
        scene: s.scene.clone(),
        duration_s: duration,
        deaths,
        damage_events: dmg.len(),
        damage_total: dmg.iter().sum(),
        recorded_level: (!levels.is_empty()).then(|| levels.iter().sum::<f64>() / levels.len() as f64),
    }
}

/// Recorded sessions long enough to simulate (≥ 60 s).
pub fn load_sessions(root: &Path, scene: Option<&str>) -> Vec<SessionStats> {
    heatmap::sessions(root).iter().filter(|s| scene.is_none_or(|sc| s.scene == sc)).map(session_stats).filter(|s| s.duration_s >= 60.0).collect()
}

// ------------------------------------------------------------------ simulation

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimOptions {
    pub runs: usize,
    pub seed: u64,
    pub assist: bool,
}

impl Default for SimOptions {
    fn default() -> Self {
        Self { runs: 40, seed: 1, assist: false }
    }
}

/// One session's simulated outcome (averaged over runs).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSim {
    pub name: String,
    pub duration_s: f64,
    /// Base death rate at level 0 (deaths per 10 min), derived from the recording.
    pub base_deaths_per_10min: f64,
    /// Level over time: `[t, mean, p10, p90]` every update interval.
    pub level: Vec<[f64; 4]>,
    pub mean_level: f64,
    pub final_level: f64,
    pub deaths_per_10min: f64,
    /// Fraction of director windows whose death rate was inside the flow band.
    pub time_in_band: f64,
    /// Average direction changes of the level per run.
    pub oscillations: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimReport {
    pub profile: String,
    pub sessions: Vec<SessionSim>,
    pub mean_time_in_band: f64,
    pub mean_oscillations: f64,
    pub mean_deaths_per_10min: f64,
    pub notes: Vec<String>,
}

fn mult(p: &DifficultyProfile, level: f64) -> f64 {
    p.elasticity.max(1.0).powf(level)
}

/// Poisson sample (Knuth; λ is small per step).
fn poisson(rng: &mut Rng, lambda: f64) -> u32 {
    if lambda <= 0.0 {
        return 0;
    }
    let l = (-lambda).exp();
    let mut k = 0;
    let mut p = 1.0;
    loop {
        p *= rng.f64();
        if p <= l || k > 1000 {
            return k;
        }
        k += 1;
    }
}

fn percentile(sorted: &[f64], q: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let i = ((sorted.len() - 1) as f64 * q).round() as usize;
    sorted[i.min(sorted.len() - 1)]
}

/// Simulate `p` over one recorded session.
pub fn simulate_session(p: &DifficultyProfile, s: &SessionStats, opts: &SimOptions, salt: u64) -> SessionSim {
    let d = &p.director;
    let played_at = s.recorded_level.unwrap_or(d.initial);
    // +0.5 death prior so a lucky death-free recording isn't modelled as impossible to die in
    let rate_played = (s.deaths as f64 + 0.5) / s.duration_s; // deaths per second
    let base = rate_played / mult(p, played_at);
    let dmg_base = if s.damage_events > 0 { s.damage_total / s.duration_s / mult(p, played_at) } else { 0.0 };
    let steps = (s.duration_s / d.update_interval_s).ceil().max(1.0) as usize;
    let mut levels = vec![vec![0.0; opts.runs.max(1)]; steps + 1];
    let (mut in_band, mut windows, mut osc, mut deaths_total) = (0usize, 0usize, 0usize, 0u64);
    let lo = (p.target.deaths_per_10min - p.target.band).max(0.0);
    let hi = p.target.deaths_per_10min + p.target.band;
    for run in 0..opts.runs.max(1) {
        let mut rng = Rng::new(opts.seed ^ salt.wrapping_mul(0x9E37_79B9) ^ (run as u64).wrapping_mul(0x85EB_CA6B));
        let mut level = step(p, d.initial, &Readings::default(), opts.assist);
        // rolling window of (time, deaths, damage) per update
        let mut hist: std::collections::VecDeque<(f64, u32, f64)> = Default::default();
        let mut last_dir = 0i8;
        levels[0][run] = level;
        for (i, slot) in levels.iter_mut().enumerate().skip(1) {
            let t = (i as f64 * d.update_interval_s).min(s.duration_s);
            let dt = d.update_interval_s;
            let m = mult(p, level);
            let deaths = poisson(&mut rng, base * m * dt);
            let dmg = if dmg_base > 0.0 { dmg_base * m * dt * rng.range(0.7, 1.3) } else { 0.0 };
            deaths_total += deaths as u64;
            hist.push_back((t, deaths, dmg));
            while hist.front().is_some_and(|h| h.0 <= t - d.window_s) {
                hist.pop_front();
            }
            let span = (hist.len() as f64 * dt).max(dt);
            let wd: u32 = hist.iter().map(|h| h.1).sum();
            let wdm: f64 = hist.iter().map(|h| h.2).sum();
            let rd = wd as f64 / span * 600.0;
            windows += 1;
            if rd >= lo && rd <= hi {
                in_band += 1;
            }
            let r = Readings { deaths_per_10min: Some(rd), damage_per_min: (dmg_base > 0.0).then_some(wdm / span * 60.0), ..Default::default() };
            let next = step(p, level, &r, opts.assist);
            let dir = if next > level + 1e-9 { 1 } else if next < level - 1e-9 { -1 } else { 0 };
            if dir != 0 {
                if last_dir != 0 && dir != last_dir {
                    osc += 1;
                }
                last_dir = dir;
            }
            level = next;
            slot[run] = level;
        }
    }
    let runs = opts.runs.max(1) as f64;
    let series: Vec<[f64; 4]> = levels
        .iter()
        .enumerate()
        .map(|(i, v)| {
            let mut s2 = v.clone();
            s2.sort_by(|a, b| a.partial_cmp(b).unwrap());
            [(i as f64 * d.update_interval_s).min(s.duration_s), s2.iter().sum::<f64>() / s2.len() as f64, percentile(&s2, 0.1), percentile(&s2, 0.9)]
        })
        .collect();
    let mean_level = series.iter().map(|x| x[1]).sum::<f64>() / series.len() as f64;
    SessionSim {
        name: s.name.clone(),
        duration_s: s.duration_s,
        base_deaths_per_10min: base * 600.0,
        mean_level,
        final_level: series.last().map(|x| x[1]).unwrap_or(d.initial),
        level: series,
        deaths_per_10min: deaths_total as f64 / runs / (steps as f64 * d.update_interval_s) * 600.0,
        time_in_band: if windows == 0 { 0.0 } else { in_band as f64 / windows as f64 },
        oscillations: osc as f64 / runs,
    }
}

pub fn simulate(p: &DifficultyProfile, sessions: &[SessionStats], opts: &SimOptions) -> Result<SimReport> {
    p.validate()?;
    if sessions.is_empty() {
        bail!("no recorded playtests to simulate — record one (Playtests → Record, or an AI playtest) with the starter kit's StudioTelemetry deaths/damage events");
    }
    if opts.runs == 0 || opts.runs > 1000 {
        bail!("runs must be 1–1000");
    }
    let sims: Vec<SessionSim> = sessions.iter().enumerate().map(|(i, s)| simulate_session(p, s, opts, i as u64 + 1)).collect();
    let n = sims.len() as f64;
    let mut notes = vec![];
    let unknown = sessions.iter().filter(|s| s.recorded_level.is_none()).count();
    if unknown > 0 {
        notes.push(format!("{unknown} session(s) have no `difficulty` events — assumed they were played at the initial level {:.2}", p.director.initial));
    }
    if sessions.iter().all(|s| s.deaths == 0) {
        notes.push("no deaths in any recording — the death rate is a guess (0.5 prior); record harder sessions or add StudioTelemetry \"player_death\" events".into());
    }
    Ok(SimReport {
        profile: p.name.clone(),
        mean_time_in_band: sims.iter().map(|s| s.time_in_band).sum::<f64>() / n,
        mean_oscillations: sims.iter().map(|s| s.oscillations).sum::<f64>() / n,
        mean_deaths_per_10min: sims.iter().map(|s| s.deaths_per_10min).sum::<f64>() / n,
        sessions: sims,
        notes,
    })
}

// ------------------------------------------------------------------ fitting

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FitCandidate {
    pub gain: f64,
    pub hysteresis: f64,
    pub initial: f64,
    pub time_in_band: f64,
    pub oscillations: f64,
    pub deaths_per_10min: f64,
    pub score: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FitResult {
    pub before: SimReport,
    pub after: SimReport,
    pub fitted: DifficultyProfile,
    pub top: Vec<FitCandidate>,
}

pub const GAINS: &[f64] = &[0.05, 0.1, 0.2, 0.35, 0.5, 0.75];
pub const HYSTERESES: &[f64] = &[0.05, 0.1, 0.2, 0.3];
pub const INITIALS: &[f64] = &[0.3, 0.5, 0.7];

/// Score: time in band, minus oscillation and distance from the target death rate.
pub fn score(p: &DifficultyProfile, r: &SimReport) -> f64 {
    let t = p.target.deaths_per_10min.max(0.5);
    r.mean_time_in_band - 0.02 * r.mean_oscillations - 0.25 * ((r.mean_deaths_per_10min - p.target.deaths_per_10min).abs() / t).min(2.0)
}

/// Grid-search the director (gain × hysteresis × initial) on the recorded sessions.
pub fn fit(p: &DifficultyProfile, sessions: &[SessionStats], opts: &SimOptions) -> Result<FitResult> {
    let before = simulate(p, sessions, opts)?;
    let mut cands = vec![];
    let fast = SimOptions { runs: opts.runs.clamp(5, 25), ..*opts };
    for &g in GAINS {
        for &h in HYSTERESES {
            for &i in INITIALS {
                let mut q = p.clone();
                q.enabled = true;
                q.director.gain = g;
                q.director.hysteresis = h;
                q.director.initial = i.clamp(q.director.min, q.director.max);
                let r = simulate(&q, sessions, &fast)?;
                cands.push(FitCandidate { gain: g, hysteresis: h, initial: q.director.initial, time_in_band: r.mean_time_in_band, oscillations: r.mean_oscillations, deaths_per_10min: r.mean_deaths_per_10min, score: score(&q, &r) });
            }
        }
    }
    cands.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal).then(a.gain.partial_cmp(&b.gain).unwrap()).then(b.hysteresis.partial_cmp(&a.hysteresis).unwrap()));
    let best = cands[0].clone();
    let mut fitted = p.clone();
    fitted.enabled = true;
    fitted.director.gain = best.gain;
    fitted.director.hysteresis = best.hysteresis;
    fitted.director.initial = best.initial;
    let after = simulate(&fitted, sessions, opts)?;
    cands.truncate(5);
    Ok(FitResult { before, after, fitted, top: cands })
}

// ------------------------------------------------------------------ Unity

/// `difficulty_profile_apply` request.
pub fn apply_request(p: &DifficultyProfile) -> Value {
    json!({"path": format!("{UNITY_DIR}/{}.asset", p.name), "profile": p.unity_payload()})
}

pub async fn apply_to_unity(bridge: &UnityBridge, opts: &CallOptions, p: &DifficultyProfile) -> Result<Value> {
    p.validate()?;
    bridge.call("difficulty_profile_apply", apply_request(p), opts).await?.into_result()
}

impl Studio {
    /// Difficulty tab → Apply to Unity (writes the DifficultyProfile asset in the open Editor).
    pub async fn difficulty_apply(&self, p: &DifficultyProfile) -> Result<Value> {
        let cfg = self.config();
        let b = UnityBridge::new(&self.paths.root, cfg.unity.editor_path.clone());
        if !b.is_online() {
            bail!("open the project in Unity to write the DifficultyProfile asset (install the `difficulty` starter kit first)");
        }
        let r = apply_to_unity(&b, &CallOptions { timeout: Duration::from_secs(60), role: "studio".into(), allow_batch: false }, p).await?;
        self.log(crate::events::Level::Info, "difficulty", format!("applied difficulty profile `{}` to {}", p.name, r["path"].as_str().unwrap_or("Unity")));
        Ok(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prof() -> DifficultyProfile {
        DifficultyProfile::default()
    }

    #[test]
    fn defaults_validate_and_round_trip() {
        let p = prof();
        assert!(p.problems().is_empty(), "{:?}", p.problems());
        let t = tempfile::tempdir().unwrap();
        save_profile(t.path(), &p).unwrap();
        assert_eq!(list_profiles(t.path()), vec!["default"]);
        assert_eq!(load_profile(t.path(), "default").unwrap(), p);
        let mut bad = p.clone();
        bad.director.min = 0.8;
        bad.director.max = 0.2;
        bad.parameters[0].points = vec![[0.6, 1.0], [0.2, 2.0]];
        bad.name = "../x".into();
        let probs = bad.problems();
        assert!(probs.iter().any(|x| x.contains("min < max")) && probs.iter().any(|x| x.contains("sorted")) && probs.iter().any(|x| x.starts_with("name")), "{probs:?}");
        assert!(save_profile(t.path(), &bad).is_err());
    }

    #[test]
    fn curves_interpolate_and_clamp() {
        let pts = [[0.0, 0.7], [0.5, 1.0], [1.0, 1.4]];
        assert_eq!(eval_points(&pts, -1.0), 0.7);
        assert!((eval_points(&pts, 0.25) - 0.85).abs() < 1e-9);
        assert!((eval_points(&pts, 0.75) - 1.2).abs() < 1e-9);
        assert_eq!(eval_points(&pts, 2.0), 1.4);
        assert_eq!(eval_points(&[[0.3, 5.0]], 0.9), 5.0);
        assert_eq!(prof().param("aim_assist", 1.0), Some(0.0));
        assert_eq!(prof().param("nope", 0.5), None);
    }

    #[test]
    fn hysteresis_caps_assist_and_no_dda() {
        let p = prof(); // target 4 ±2, hysteresis 0.15, gain 0.2, max step 0.1
        let at = |d: f64| Readings { deaths_per_10min: Some(d), ..Default::default() };
        // on target → no change
        assert_eq!(step(&p, 0.5, &at(4.0), false), 0.5);
        // slightly off (pressure 0.125 ≤ 0.15) → dead zone
        assert_eq!(step(&p, 0.5, &at(4.5), false), 0.5);
        // struggling hard → easier, but at most max_step
        let s = step(&p, 0.5, &at(20.0), false);
        assert!((s - 0.4).abs() < 1e-9, "{s}");
        // cruising (no deaths) → harder
        let s = step(&p, 0.5, &at(0.0), false);
        assert!(s > 0.5 && s <= 0.6, "{s}");
        // clamped to max
        assert_eq!(step(&p, 1.0, &at(0.0), false), 1.0);
        // assist mode caps the level
        assert_eq!(step(&p, 0.9, &at(0.0), true), 0.2);
        // no DDA: always the initial level (still capped by assist)
        let mut fixed = p.clone();
        fixed.enabled = false;
        assert_eq!(step(&fixed, 0.9, &at(30.0), false), 0.5);
        assert_eq!(step(&fixed, 0.9, &at(30.0), true), 0.2);
        // pressure combines signals; missing signals don't count
        let mut q = p.clone();
        q.target.damage_per_min = 10.0;
        let both = Readings { deaths_per_10min: Some(4.0), damage_per_min: Some(30.0), ..Default::default() };
        assert!(pressure(&q, &both) > 0.0);
        assert_eq!(pressure(&p, &both), 0.0, "damage ignored when the target is 0");
        assert_eq!(pressure(&p, &Readings::default()), 0.0);
    }

    fn session(name: &str, minutes: f64, deaths: usize) -> SessionStats {
        SessionStats { name: name.into(), scene: "Assets/L1.unity".into(), duration_s: minutes * 60.0, deaths, damage_events: 0, damage_total: 0.0, recorded_level: Some(0.5) }
    }

    #[test]
    fn simulation_is_deterministic_and_reacts() {
        let p = prof();
        // ~8 deaths per 10 min at level 0.5: above the 4 ±2 target
        let s = vec![session("hard", 30.0, 24)];
        let a = simulate(&p, &s, &SimOptions::default()).unwrap();
        let b = simulate(&p, &s, &SimOptions::default()).unwrap();
        assert_eq!(a, b, "same seed → same result");
        let sim = &a.sessions[0];
        assert!(sim.final_level < 0.3, "director eases off: {}", sim.final_level);
        assert!(sim.level.iter().all(|x| x[2] <= x[1] + 1e-9 && x[1] <= x[3] + 1e-9));
        // no DDA keeps the level and lands outside the band
        let mut fixed = p.clone();
        fixed.enabled = false;
        let f = simulate(&fixed, &s, &SimOptions::default()).unwrap();
        assert!((f.sessions[0].final_level - 0.5).abs() < 1e-9);
        assert!(f.mean_time_in_band < a.mean_time_in_band, "DDA helps: {} vs {}", f.mean_time_in_band, a.mean_time_in_band);
        assert!(simulate(&p, &[], &SimOptions::default()).is_err());
    }

    #[test]
    fn fitting_beats_a_sluggish_director() {
        let mut p = prof();
        p.director.gain = 0.05;
        p.director.hysteresis = 0.3;
        // a mix of struggling and cruising players
        let s = vec![session("struggle", 30.0, 45), session("cruise", 30.0, 1), session("ok", 20.0, 9)];
        let r = fit(&p, &s, &SimOptions { runs: 20, seed: 7, assist: false }).unwrap();
        assert!(score(&r.fitted, &r.after) >= score(&p, &r.before), "{} → {}", score(&p, &r.before), score(&r.fitted, &r.after));
        assert!(r.after.mean_time_in_band > 0.0);
        assert!(r.fitted.problems().is_empty());
        assert_eq!(r.top.len(), 5);
        assert!(r.top.windows(2).all(|w| w[0].score >= w[1].score));
        // deterministic
        assert_eq!(fit(&p, &s, &SimOptions { runs: 20, seed: 7, assist: false }).unwrap().fitted, r.fitted);
    }

    #[test]
    fn sessions_from_recordings() {
        let log = r#"{"scene": "Assets/L1.unity", "durationS": 300, "telemetry": [
            {"t": 10, "name": "player_damage", "data": "12.5"}, {"t": 20, "name": "death"}, {"t": 30, "name": "player_death"},
            {"t": 31, "name": "difficulty", "data": "0.4"}, {"t": 40, "name": "difficulty", "data": "0.6"}, {"t": 50, "name": "player_damage", "data": "x"}]}"#;
        let hs = heatmap::parse_session("s1", "Tests/Replays/s1", log).unwrap();
        let st = session_stats(&hs);
        assert_eq!(st.deaths, 1, "explicit player events win over generic `death` (enemies)");
        assert_eq!(st.damage_events, 2);
        assert!((st.damage_total - 13.5).abs() < 1e-9, "unparsable amounts count as 1");
        assert!((st.recorded_level.unwrap() - 0.5).abs() < 1e-9);
    }

    #[test]
    fn unity_payload_matches_the_starter_kit_fields() {
        let cs = include_str!("../../studio-templates/starter/Difficulty/DifficultyProfile.cs");
        let payload = prof().unity_payload();
        for k in payload.as_object().unwrap().keys() {
            assert!(cs.contains(&format!(" {k} ")) || cs.contains(&format!(" {k};")) || cs.contains(&format!(" {k} =")), "DifficultyProfile.cs has no field `{k}`");
        }
        let req = apply_request(&prof());
        assert_eq!(req["path"], "Assets/_Project/Settings/Difficulty/default.asset");
        assert_eq!(req["profile"]["parameters"][0]["points"][1]["x"], 0.5);
    }
}
