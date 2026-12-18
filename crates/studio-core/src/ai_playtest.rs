//! AI playtester.
//!
//! **Playtest with AI** (Playtests tab, feature card, command palette) starts a read-only
//! QA & Telemetry session in your project root that plays the open Editor through two bridge
//! commands (com.studio.agentbridge 0.6.0, MCP tools `unity_play_session` / `unity_play_step`):
//!
//! * `play_session start` enters Play Mode and records the whole run with the `input_record`
//!   recorder, so every AI session is a replayable `Tests/Replays/<name>/` recording;
//! * `play_step` holds Input System controls for N frames and returns a screenshot (as MCP image
//!   content the model can see), requested state, new console errors, FPS and the player
//!   position — this module's [`StuckDetector`] turns the positions into soft-lock signals.
//!
//! The agent finishes with a structured [`AiReport`] (bugs with repro steps, soft-locks,
//! confusing moments, fun notes, difficulty spikes). The studio saves it as
//! `Tests/Playtests/<YYYY-MM-DD-HHMM>-ai/report.md` (+ `report.json`) and files every bug and
//! soft-lock as a backlog item with the session's replay and the nearest screenshot.
//!
//! Safety: a step cap and a wall-clock cap per session ([`SessionPolicy`], enforced by the MCP
//! tools, by the bridge watchdog and by a hard cancel of the agent turn), only observe/play
//! tools while the session runs, and Play Mode is always exited when the run ends or is
//! cancelled. Settings live in `.gamedev-agent/project.toml` under `[ai_playtest]`.

use crate::capabilities::ProjectCapabilities;
use crate::db::{BacklogItem, BacklogStatus};
use crate::engine::Studio;
use crate::events::Level;
use crate::playtest::Playtest;
use crate::unity::{CallOptions, UnityBridge};
use crate::Role;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::sync::watch;

pub const REPORTS_DIR: &str = "Tests/Playtests";
/// Written by the studio while an AI playtest runs; the MCP tools clamp to it.
pub const POLICY_FILE: &str = ".gamedev-studio/playtests/ai-session.json";
pub const MIN_BRIDGE: (u64, u64, u64) = (0, 6, 0);
pub const HARD_MAX_STEPS: u32 = 1000;
pub const HARD_MAX_MINUTES: u32 = 60;
pub const MAX_FRAMES: u32 = 600;
pub const MAX_ACTIONS: usize = 32;
pub const MAX_STATE_QUERIES: usize = 32;
/// Extra time the agent gets after the session's deadline to write its report.
pub const REPORT_GRACE_SECS: u64 = 180;
const SETTINGS_TABLE: &str = "ai_playtest";

/// Tools the agent may call while an AI playtest session runs in the project root: play and
/// observe only (no live eval, tests, recordings, compiles or file writes in your project).
pub const SESSION_TOOLS: &[&str] = &[
    "unity_play_session",
    "unity_play_step",
    "unity_screenshot",
    "unity_console",
    "unity_scene_graph",
    "game_context_snapshot",
    "gdd_and_symbol_indexer",
    "report_progress",
];

// ------------------------------------------------------------------ settings

/// `[ai_playtest]` in `.gamedev-agent/project.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct AiPlaytestSettings {
    /// `play_step` calls per session.
    pub max_steps: u32,
    /// Wall-clock minutes per session (the agent gets [`REPORT_GRACE_SECS`] more to report).
    pub max_minutes: u32,
    /// Default frames per step.
    pub step_frames: u32,
    /// Seconds of game time without the player moving (despite movement input) → soft-lock.
    pub stuck_after_sec: f64,
    /// Distance (world units) that counts as "moved".
    pub move_epsilon: f64,
    /// Scene to start in (empty: the scene open in the Editor).
    pub scene: String,
    /// Screenshot interval of the session recording (seconds of game time; 0 = none).
    pub screenshot_every_sec: f64,
}

impl Default for AiPlaytestSettings {
    fn default() -> Self {
        Self { max_steps: 120, max_minutes: 15, step_frames: 30, stuck_after_sec: 6.0, move_epsilon: 0.25, scene: String::new(), screenshot_every_sec: 5.0 }
    }
}

impl AiPlaytestSettings {
    pub fn load(root: &Path) -> Self {
        ProjectCapabilities::feature::<Self>(root, SETTINGS_TABLE).clamped()
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        ProjectCapabilities::set_feature(root, SETTINGS_TABLE, &self.clone().clamped())
    }

    pub fn clamped(mut self) -> Self {
        self.max_steps = self.max_steps.clamp(1, HARD_MAX_STEPS);
        self.max_minutes = self.max_minutes.clamp(1, HARD_MAX_MINUTES);
        self.step_frames = self.step_frames.clamp(1, MAX_FRAMES);
        if !self.stuck_after_sec.is_finite() || self.stuck_after_sec <= 0.0 {
            self.stuck_after_sec = 6.0;
        }
        if !self.move_epsilon.is_finite() || self.move_epsilon <= 0.0 {
            self.move_epsilon = 0.25;
        }
        if !self.screenshot_every_sec.is_finite() || self.screenshot_every_sec < 0.0 {
            self.screenshot_every_sec = 5.0;
        }
        self
    }
}

/// The running session's limits, written by the studio before the agent starts.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPolicy {
    pub name: String,
    #[serde(default)]
    pub scene: Option<String>,
    #[serde(default)]
    pub goal: String,
    pub max_steps: u32,
    pub deadline_ms: i64,
    pub step_frames: u32,
    pub stuck_after_sec: f64,
    pub move_epsilon: f64,
    pub screenshot_every_sec: f64,
    pub created_ms: i64,
}

impl SessionPolicy {
    pub fn new(name: &str, goal: &str, s: &AiPlaytestSettings, now_ms: i64) -> Self {
        let s = s.clone().clamped();
        Self {
            name: name.to_owned(),
            scene: Some(s.scene.trim().to_owned()).filter(|x| !x.is_empty()),
            goal: goal.trim().to_owned(),
            max_steps: s.max_steps,
            deadline_ms: now_ms + i64::from(s.max_minutes) * 60_000,
            step_frames: s.step_frames,
            stuck_after_sec: s.stuck_after_sec,
            move_epsilon: s.move_epsilon,
            screenshot_every_sec: s.screenshot_every_sec,
            created_ms: now_ms,
        }
    }

    pub fn path(root: &Path) -> PathBuf {
        root.join(POLICY_FILE)
    }

    /// The active policy (`None` when missing, unreadable or long past its deadline — a
    /// crashed studio must not leave the play-only tool restriction behind forever).
    pub fn load(root: &Path, now_ms: i64) -> Option<Self> {
        let p: Self = serde_json::from_str(&std::fs::read_to_string(Self::path(root)).ok()?).ok()?;
        (now_ms <= p.deadline_ms + (REPORT_GRACE_SECS as i64 + 600) * 1000).then_some(p)
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        let path = Self::path(root);
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        crate::unity::atomic_write(&path, serde_json::to_string_pretty(self)?.as_bytes())
    }

    pub fn clear(root: &Path) {
        let _ = std::fs::remove_file(Self::path(root));
    }

    /// Whole minutes left (at least 1) for `play_session start`.
    pub fn minutes_left(&self, now_ms: i64) -> u32 {
        let ms = (self.deadline_ms - now_ms).max(0);
        ((ms + 59_999) / 60_000).clamp(1, i64::from(HARD_MAX_MINUTES)) as u32
    }
}

/// Is `tool` allowed while an AI playtest session runs?
pub fn allowed_during_session(tool: &str) -> bool {
    SESSION_TOOLS.contains(&tool)
}

// ------------------------------------------------------------------ play_step requests

fn device(name: &str) -> Option<&'static str> {
    match name.to_ascii_lowercase().as_str() {
        "keyboard" => Some("keyboard"),
        "mouse" => Some("mouse"),
        "gamepad" => Some("gamepad"),
        _ => None,
    }
}

fn valid_control(c: &str) -> bool {
    !c.is_empty() && c.len() <= 64 && c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '/' || ch == '_')
}

fn valid_value(v: &Value) -> bool {
    match v {
        Value::Bool(_) => true,
        Value::Number(n) => n.as_f64().is_some_and(f64::is_finite),
        Value::Array(a) => a.len() == 2 && a.iter().all(|x| x.as_f64().is_some_and(f64::is_finite)),
        _ => false,
    }
}

/// Validate MCP `unity_play_step` arguments and build the bridge `play_step` args.
pub fn build_step_args(a: &Value, policy: Option<&SessionPolicy>) -> Result<Value> {
    let default_frames = policy.map(|p| p.step_frames).unwrap_or(30);
    let frames = match a.get("frames") {
        None | Some(Value::Null) => default_frames,
        Some(v) => {
            let f = v.as_u64().context("frames must be a positive integer")?;
            if f == 0 || f > u64::from(MAX_FRAMES) {
                bail!("frames must be 1..{MAX_FRAMES} (≈ 10 s at 60 fps); use several steps for longer actions");
            }
            f as u32
        }
    };
    let mut actions = vec![];
    if let Some(list) = a.get("actions").filter(|v| !v.is_null()) {
        let list = list.as_array().context("actions must be an array")?;
        if list.len() > MAX_ACTIONS {
            bail!("at most {MAX_ACTIONS} actions per step");
        }
        for (i, act) in list.iter().enumerate() {
            let dev = act.get("device").and_then(Value::as_str).and_then(device).with_context(|| format!("actions[{i}].device must be keyboard, mouse or gamepad"))?;
            let control = act.get("control").and_then(Value::as_str).unwrap_or_default().trim();
            if !valid_control(control) {
                bail!("actions[{i}].control must be a control name such as `w`, `space`, `leftButton`, `leftStick` or `dpad/up`");
            }
            let value = act.get("value").cloned().unwrap_or(json!(1));
            if !valid_value(&value) {
                bail!("actions[{i}].value must be a number, a boolean or [x, y]");
            }
            let mut o = json!({ "device": dev, "control": control, "value": value });
            if let Some(h) = act.get("holdFrames").filter(|v| !v.is_null()) {
                let h = h.as_u64().with_context(|| format!("actions[{i}].holdFrames must be a positive integer"))?;
                o["holdFrames"] = json!(h.clamp(1, u64::from(frames)));
            }
            actions.push(o);
        }
    }
    let mut out = json!({ "frames": frames, "actions": actions, "screenshot": a.get("screenshot").and_then(Value::as_bool).unwrap_or(true) });
    if let Some(st) = a.get("state").filter(|v| !v.is_null()) {
        let st = st.as_array().context("state must be an array of strings")?;
        if st.len() > MAX_STATE_QUERIES {
            bail!("at most {MAX_STATE_QUERIES} state queries per step");
        }
        let mut q = vec![];
        for s in st {
            let s = s.as_str().context("state entries must be strings (\"Path/To/Object\" or \"Path:Component.member\")")?.trim();
            if s.is_empty() || s.len() > 200 {
                bail!("state queries must be 1–200 characters");
            }
            q.push(s.to_owned());
        }
        out["state"] = json!(q);
    }
    if let Some(p) = a.get("playerPath").and_then(Value::as_str).map(str::trim).filter(|s| !s.is_empty()) {
        out["playerPath"] = json!(p);
    }
    Ok(out)
}

/// Does this action try to move the player (WASD/arrows/space, gamepad stick, d-pad, south button)?
pub fn is_movement(device: &str, control: &str, value: &Value) -> bool {
    let nonzero = match value {
        Value::Array(a) => a.iter().any(|x| x.as_f64().unwrap_or(0.0).abs() > 0.1),
        Value::Bool(b) => *b,
        v => v.as_f64().unwrap_or(0.0).abs() > 0.1,
    };
    if !nonzero {
        return false;
    }
    match device {
        "keyboard" => matches!(control.to_ascii_lowercase().as_str(), "w" | "a" | "s" | "d" | "uparrow" | "downarrow" | "leftarrow" | "rightarrow" | "space"),
        "gamepad" => control == "leftStick" || control.starts_with("dpad") || control == "buttonSouth",
        _ => false,
    }
}

/// Any movement action in bridge `play_step` args (as built by [`build_step_args`]).
pub fn has_movement_input(args: &Value) -> bool {
    args["actions"].as_array().is_some_and(|a| {
        a.iter().any(|x| is_movement(x["device"].as_str().unwrap_or_default(), x["control"].as_str().unwrap_or_default(), &x["value"]))
    })
}

// ------------------------------------------------------------------ stuck detector

/// One `play_step` result as the detector sees it.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Observation {
    pub game_time: f64,
    pub position: Option<[f64; 3]>,
    pub movement_input: bool,
    pub frames: u64,
    pub time_scale: f64,
}

impl Observation {
    /// From a bridge `play_step` result.
    pub fn from_step(r: &Value, movement_input: bool) -> Self {
        let pos = r["player"]["position"].as_array().filter(|a| a.len() == 3).map(|a| [a[0].as_f64().unwrap_or(0.0), a[1].as_f64().unwrap_or(0.0), a[2].as_f64().unwrap_or(0.0)]);
        Self {
            game_time: r["gameTimeS"].as_f64().unwrap_or(0.0),
            position: pos,
            movement_input,
            frames: r["framesAdvanced"].as_u64().unwrap_or(0),
            time_scale: r["timeScale"].as_f64().unwrap_or(1.0),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct Signals {
    /// Movement input for a while but the player has not moved: likely a soft-lock.
    pub stuck: bool,
    pub seconds_since_moved: Option<f64>,
    pub movement_steps_since_moved: u32,
    /// Game time did not advance during the step (timeScale 0 — pause menu, hit-stop, freeze).
    pub time_frozen: bool,
    pub no_player: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hint: Option<String>,
}

/// Soft-lock heuristics over consecutive `play_step` results. The player counts as moved when
/// it is more than `move_epsilon` from where it last moved; it is **stuck** after at least two
/// steps with movement input and `stuck_after_sec` of game time without moving.
#[derive(Debug, Clone)]
pub struct StuckDetector {
    stuck_after_sec: f64,
    move_epsilon: f64,
    anchor: Option<([f64; 3], f64)>,
    movement_steps: u32,
    last_time: Option<f64>,
}

impl StuckDetector {
    pub fn new(stuck_after_sec: f64, move_epsilon: f64) -> Self {
        Self { stuck_after_sec: stuck_after_sec.max(0.1), move_epsilon: move_epsilon.max(1e-4), anchor: None, movement_steps: 0, last_time: None }
    }

    pub fn observe(&mut self, o: Observation) -> Signals {
        // a new Play Mode session restarts game time
        if self.last_time.is_some_and(|t| o.game_time + 1e-6 < t) {
            self.anchor = None;
            self.movement_steps = 0;
        }
        let time_frozen = o.frames > 0 && (o.time_scale == 0.0 || self.last_time.is_some_and(|t| (o.game_time - t).abs() < 1e-6));
        self.last_time = Some(o.game_time);
        let mut s = Signals { time_frozen, ..Default::default() };
        if time_frozen {
            s.hint = Some("game time is not advancing (timeScale 0) — a pause/menu screen, or a freeze".into());
        }
        let Some(pos) = o.position else {
            s.no_player = true;
            s.hint.get_or_insert_with(|| "no Player-tagged object found — pass playerPath to track the player".into());
            return s;
        };
        match self.anchor {
            None => self.anchor = Some((pos, o.game_time)),
            Some((a, _)) if dist(a, pos) > self.move_epsilon => {
                self.anchor = Some((pos, o.game_time));
                self.movement_steps = 0;
            }
            Some(_) => {
                if o.movement_input && !time_frozen {
                    self.movement_steps += 1;
                }
            }
        }
        let since = o.game_time - self.anchor.map(|(_, t)| t).unwrap_or(o.game_time);
        s.seconds_since_moved = Some((since * 100.0).round() / 100.0);
        s.movement_steps_since_moved = self.movement_steps;
        s.stuck = self.movement_steps >= 2 && since >= self.stuck_after_sec;
        if s.stuck {
            s.hint = Some(format!(
                "the player has not moved for {since:.1} s of game time despite {} steps of movement input — possible soft-lock: try other inputs (jump, back out, menu), then report it with the time",
                self.movement_steps
            ));
        }
        s
    }
}

fn dist(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

// ------------------------------------------------------------------ prompt + report

/// Developer-instruction framing for the playtester session.
pub const PLAYTESTER_INSTRUCTIONS: &str = "You are the studio's AI PLAYTESTER for this run. You play the game in the user's open Unity Editor \
through unity_play_session and unity_play_step only, observe with unity_screenshot / unity_console / unity_scene_graph, and never change \
the project (no file edits, live eval, tests or recordings — those tools are disabled while the session runs).";

/// The playtester's task prompt.
pub fn playtester_prompt(policy: &SessionPolicy, gdd_excerpt: Option<&str>) -> String {
    let goal = if policy.goal.is_empty() { "Play the current build like a new player: learn the controls, pursue the core loop and look for anything broken." } else { policy.goal.as_str() };
    let scene = policy.scene.as_deref().map(|s| format!(" in `{s}`")).unwrap_or_default();
    let gdd = gdd_excerpt.filter(|g| !g.trim().is_empty()).map(|g| format!("\n\n## Game (excerpt of Docs/GDD.md)\n{}\n", g.trim())).unwrap_or_default();
    format!(
        "# AI playtest `{name}`\n\n## Goal\n{goal}\n{gdd}\n## How to play\n\
1. Call `unity_play_session` with action `start`{scene_arg} (it enters Play Mode and records everything into Tests/Replays/{name}/ so a human can replay your run).\n\
2. Loop with `unity_play_step`: choose inputs (`actions`: device keyboard|mouse|gamepad, control e.g. `w`/`space`/`leftButton`/`leftStick`/`dpad/up`, value 1 or [x,y], holdFrames), \
`frames` (default {frames} ≈ {secs:.1} s), and `state` queries for anything you need to read (\"Path/To/Object\" or \"Path:Component.member\"). \
Every step returns a screenshot you can see, new console errors, FPS, the player position and `signals` (stuck/time-frozen). Look at each screenshot before choosing the next input.\n\
3. Explore deliberately: learn the controls, pursue the goal, then try edge cases — walls and ledges, spamming jump/attack, opening the pause menu mid-action, \
going backwards, standing still, dying on purpose, pressing unexpected keys.\n\
4. Budget: at most {steps} steps and {mins} minutes of wall-clock time{scene}. When a step reports the cap, or you have enough findings, call \
`unity_play_session` with action `stop`, then answer.\n\n\
## What to report (JSON matching the output schema)\n\
- `bugs`: anything broken — exceptions in `errors`, falling through the world, wrong UI, controls that do nothing. Each with `title`, `severity` \
(critical = crash/exception/progress blocker, major = clearly broken, minor = polish), numbered `reproSteps` in terms of your inputs, `expected`, `actual`, \
and `atSec` = the step's `recordingTimeS` when you saw it (-1 if unknown).\n\
- `softLocks`: places where progress becomes impossible (stuck signals, menus you cannot leave).\n\
- `confusing`: moments a new player would not understand (no feedback, unclear goal, hidden controls).\n\
- `fun`: honest notes on what felt good or dull.\n\
- `difficultySpikes`: sudden jumps in difficulty.\n\
- `summary`: 2–5 sentences; `stepsUsed`: how many unity_play_step calls you made.\n\
Report only what you observed; do not speculate about code.",
        name = policy.name,
        scene_arg = policy.scene.as_deref().map(|s| format!(" and scene `{s}`")).unwrap_or_default(),
        frames = policy.step_frames,
        secs = f64::from(policy.step_frames) / 60.0,
        steps = policy.max_steps,
        mins = (policy.deadline_ms - policy.created_ms).max(60_000) / 60_000,
    )
}

/// Output schema of the playtester's final answer (strict: every property required).
pub fn report_schema() -> Value {
    let finding = json!({
        "type": "object", "additionalProperties": false, "required": ["description", "atSec"],
        "properties": { "description": {"type": "string"}, "atSec": {"type": "number"} }
    });
    let bug = json!({
        "type": "object", "additionalProperties": false,
        "required": ["title", "severity", "reproSteps", "expected", "actual", "atSec"],
        "properties": {
            "title": {"type": "string"},
            "severity": {"type": "string", "enum": ["critical", "major", "minor"]},
            "reproSteps": {"type": "array", "items": {"type": "string"}},
            "expected": {"type": "string"}, "actual": {"type": "string"},
            "atSec": {"type": "number"}
        }
    });
    json!({
        "type": "object", "additionalProperties": false,
        "required": ["summary", "stepsUsed", "bugs", "softLocks", "confusing", "fun", "difficultySpikes"],
        "properties": {
            "summary": {"type": "string"},
            "stepsUsed": {"type": "integer"},
            "bugs": {"type": "array", "items": bug},
            "softLocks": {"type": "array", "items": finding.clone()},
            "confusing": {"type": "array", "items": finding.clone()},
            "fun": {"type": "array", "items": {"type": "string"}},
            "difficultySpikes": {"type": "array", "items": finding}
        }
    })
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Finding {
    pub description: String,
    pub at_sec: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct AiBug {
    pub title: String,
    pub severity: String,
    pub repro_steps: Vec<String>,
    pub expected: String,
    pub actual: String,
    pub at_sec: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct AiReport {
    pub summary: String,
    pub steps_used: u32,
    pub bugs: Vec<AiBug>,
    pub soft_locks: Vec<Finding>,
    pub confusing: Vec<Finding>,
    pub fun: Vec<String>,
    pub difficulty_spikes: Vec<Finding>,
}

impl AiReport {
    pub fn parse(v: &Value) -> Option<Self> {
        let r: Self = serde_json::from_value(v.clone()).ok()?;
        (!r.summary.trim().is_empty() || !r.bugs.is_empty() || !r.soft_locks.is_empty()).then_some(r)
    }
}

/// What the studio knows about the run besides the agent's report.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct RunMeta {
    pub name: String,
    pub goal: String,
    pub scene: Option<String>,
    pub started_ms: i64,
    pub finished_ms: i64,
    pub max_steps: u32,
    /// The bridge's step count (authoritative), if the session answered `stop`.
    pub steps: Option<u64>,
    /// `Tests/Replays/<name>` if the recording was saved.
    pub replay_dir: Option<String>,
    /// Why the run ended early (cancelled, time cap, agent error), if it did.
    pub note: Option<String>,
}

fn at(t: f64) -> String {
    if t >= 0.0 {
        format!(" (t≈{t:.1} s)")
    } else {
        String::new()
    }
}

/// `report.md`.
pub fn report_markdown(r: &AiReport, m: &RunMeta) -> String {
    let mut s = format!("# AI playtest `{}`\n\n", m.name);
    s += &format!("- **Goal:** {}\n", if m.goal.is_empty() { "explore the current build" } else { &m.goal });
    if let Some(sc) = &m.scene {
        s += &format!("- **Scene:** `{sc}`\n");
    }
    s += &format!(
        "- **When:** {} · {:.1} min · {} of {} steps\n",
        crate::autopilot::report_file_name(m.started_ms).trim_end_matches(".md"),
        (m.finished_ms - m.started_ms).max(0) as f64 / 60_000.0,
        m.steps.unwrap_or(u64::from(r.steps_used)),
        m.max_steps
    );
    match &m.replay_dir {
        Some(d) => s += &format!("- **Replay:** `{d}/replay.json` (screenshots in `{d}/shots/`) — Playtests tab › Replay, or `unity_input_replay`\n"),
        None => s += "- **Replay:** not saved\n",
    }
    if let Some(n) = &m.note {
        s += &format!("- **Note:** {n}\n");
    }
    s += &format!("\n## Summary\n\n{}\n", if r.summary.trim().is_empty() { "(no summary)" } else { r.summary.trim() });
    s += &format!("\n## Bugs ({})\n\n", r.bugs.len());
    if r.bugs.is_empty() {
        s += "None found.\n";
    }
    for (i, b) in r.bugs.iter().enumerate() {
        s += &format!("### {}. [{}] {}{}\n\n", i + 1, b.severity, b.title.trim(), at(b.at_sec));
        for (n, step) in b.repro_steps.iter().enumerate() {
            s += &format!("{}. {}\n", n + 1, step.trim());
        }
        s += &format!("\n- Expected: {}\n- Actual: {}\n\n", b.expected.trim(), b.actual.trim());
    }
    let list = |title: &str, items: &[Finding]| {
        let mut out = format!("\n## {title} ({})\n\n", items.len());
        if items.is_empty() {
            out += "None.\n";
        }
        for f in items {
            out += &format!("- {}{}\n", f.description.trim(), at(f.at_sec));
        }
        out
    };
    s += &list("Soft-locks", &r.soft_locks);
    s += &list("Confusing moments", &r.confusing);
    s += &list("Difficulty spikes", &r.difficulty_spikes);
    s += &format!("\n## Fun notes ({})\n\n", r.fun.len());
    if r.fun.is_empty() {
        s += "None.\n";
    }
    for f in &r.fun {
        s += &format!("- {}\n", f.trim());
    }
    s
}

/// `Tests/Playtests/<YYYY-MM-DD-HHMM>-ai` (local time) — a suffix keeps runs in the same minute apart.
pub fn report_dir(root: &Path, finished_ms: i64) -> PathBuf {
    let stamp = crate::autopilot::report_file_name(finished_ms).trim_end_matches(".md").to_owned();
    let base = root.join(REPORTS_DIR);
    let mut dir = base.join(format!("{stamp}-ai"));
    let mut n = 2;
    while dir.exists() {
        dir = base.join(format!("{stamp}-ai-{n}"));
        n += 1;
    }
    dir
}

/// Marker in AI-playtest bug prompts (one per finding) so re-filing never duplicates an open item.
pub fn bug_marker(name: &str, index: usize) -> String {
    format!("[ai-playtest:{name}#{index}]")
}

/// A backlog item to file.
#[derive(Debug, Clone, PartialEq)]
pub struct BugDraft {
    pub prompt: String,
    pub labels: Vec<String>,
    pub refs: Vec<PathBuf>,
    pub priority: i64,
}

fn severity_priority(sev: &str) -> i64 {
    match sev {
        "critical" => 1,
        "major" => 2,
        _ => 3,
    }
}

/// Bugs and soft-locks → backlog items, with the session replay and the screenshot nearest each
/// finding (`playtest`: the indexed recording, if it was saved). Skips findings already open.
pub fn bug_drafts(r: &AiReport, m: &RunMeta, root: &Path, playtest: Option<&Playtest>, open: &[BacklogItem]) -> Vec<BugDraft> {
    let replay = m.replay_dir.as_ref().map(|d| format!("{d}/replay.json"));
    let shot_near = |t: f64| -> Vec<PathBuf> {
        let Some(p) = playtest else { return vec![] };
        let shot = if t >= 0.0 { p.nearest_shot(t) } else { p.shots().last() };
        shot.map(|s| root.join(p.shot_rel(s))).filter(|x| x.is_file()).into_iter().collect()
    };
    let already = |marker: &str| open.iter().any(|i| matches!(i.status, BacklogStatus::Queued | BacklogStatus::Running) && i.prompt.contains(marker));
    let repro_tail = |t: f64| match &replay {
        Some(rp) => format!(
            "\n\nThe AI playtester's whole run is recorded: replay `{rp}` with unity_input_replay{} and watch around t≈{:.1} s (the attached screenshot is the recording's nearest frame). \
             Fix the cause in code; add or extend a Play Mode test so it stays fixed.",
            m.scene.as_deref().map(|s| format!(" (scenePath `{s}`)")).unwrap_or_default(),
            t.max(0.0)
        ),
        None => "\n\nThe session recording was not saved; reproduce from the steps above. Fix the cause in code and cover it with a test.".into(),
    };
    let mut out = vec![];
    for (i, b) in r.bugs.iter().enumerate() {
        let marker = bug_marker(&m.name, i + 1);
        if b.title.trim().is_empty() || already(&marker) {
            continue;
        }
        let mut prompt = format!("AI playtest bug: {} {marker}\n\nSeverity: {}{}\n\nSteps to reproduce:\n", b.title.trim(), b.severity, at(b.at_sec));
        for (n, s) in b.repro_steps.iter().enumerate() {
            prompt += &format!("{}. {}\n", n + 1, s.trim());
        }
        prompt += &format!("\nExpected: {}\nActual: {}", b.expected.trim(), b.actual.trim());
        prompt += &repro_tail(b.at_sec);
        out.push(BugDraft {
            prompt,
            labels: vec!["bug".into(), "playtest".into(), "ai-playtest".into()],
            refs: shot_near(b.at_sec),
            priority: severity_priority(&b.severity),
        });
    }
    for (i, f) in r.soft_locks.iter().enumerate() {
        let marker = bug_marker(&m.name, r.bugs.len() + i + 1);
        if f.description.trim().is_empty() || already(&marker) {
            continue;
        }
        let prompt = format!("AI playtest soft-lock: {} {marker}\n\nThe player could not make progress{}.{}", f.description.trim(), at(f.at_sec), repro_tail(f.at_sec));
        out.push(BugDraft { prompt, labels: vec!["bug".into(), "playtest".into(), "ai-playtest".into(), "soft-lock".into()], refs: shot_near(f.at_sec), priority: 2 });
    }
    out
}

/// `(major, minor, patch)` of a version string such as `0.6.0` or `0.6.0-preview`.
pub fn parse_version(v: &str) -> Option<(u64, u64, u64)> {
    let core = v.trim().split(['-', '+']).next()?;
    let mut it = core.split('.').map(|p| p.parse::<u64>().ok());
    Some((it.next()??, it.next().flatten().unwrap_or(0), it.next().flatten().unwrap_or(0)))
}

/// Short GDD excerpt for the prompt (first ~1500 chars).
pub fn gdd_excerpt(root: &Path) -> Option<String> {
    let s = std::fs::read_to_string(root.join("Docs/GDD.md")).ok()?;
    let mut out: String = s.chars().take(1500).collect();
    if s.chars().count() > 1500 {
        out.push_str("\n…");
    }
    Some(out)
}

// ------------------------------------------------------------------ studio

static RUNNING: AtomicBool = AtomicBool::new(false);
static CANCEL: Mutex<Option<watch::Sender<bool>>> = Mutex::new(None);
/// Project whose AI playtest is running (one per machine; a workspace may show another project).
static OWNER: Mutex<Option<std::path::PathBuf>> = Mutex::new(None);

/// The AI playtest runs for this project (not for another project open in the workspace).
pub fn running_in(root: &Path) -> bool {
    running() && OWNER.lock().unwrap_or_else(|e| e.into_inner()).as_deref() == Some(root)
}

/// An AI playtest is running.
pub fn running() -> bool {
    RUNNING.load(Ordering::SeqCst)
}

/// Ask the running AI playtest to stop (the agent turn is interrupted; Play Mode is exited and
/// the recording saved).
pub fn cancel() -> bool {
    CANCEL.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|tx| tx.send(true).is_ok()).unwrap_or(false)
}

struct RunGuard;
impl Drop for RunGuard {
    fn drop(&mut self) {
        *CANCEL.lock().unwrap_or_else(|e| e.into_inner()) = None;
        *OWNER.lock().unwrap_or_else(|e| e.into_inner()) = None;
        RUNNING.store(false, Ordering::SeqCst);
    }
}

/// Variations of an AI playtest run (e.g. the tutorial tester's new-player persona).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AiPlaytestOpts {
    /// Extra prompt section appended to the playtester prompt.
    pub persona: Option<String>,
    /// Session / recording name prefix (default `ai`; letters, digits and `-` only).
    pub name_prefix: Option<String>,
}

/// Result of [`Studio::ai_playtest`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct AiPlaytestOutcome {
    pub report_path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub report_sha256: Option<String>,
    pub report: AiReport,
    pub meta: RunMeta,
    /// Backlog item ids filed for bugs / soft-locks.
    pub bugs: Vec<i64>,
}

impl Studio {
    fn ai_bridge(&self) -> UnityBridge {
        let cfg = self.config();
        let mut b = UnityBridge::new(&self.paths.root, cfg.unity.editor_path.clone());
        b.eval_cli = cfg.unity.eval_cli.clone();
        b
    }

    /// Run an AI playtest in your project's open Editor. `goal`: what to test (e.g. a feature's
    /// blueprint summary); empty = explore the current build.
    pub async fn ai_playtest(self: Arc<Self>, goal: String) -> Result<AiPlaytestOutcome> {
        self.ai_playtest_opts(goal, AiPlaytestOpts::default()).await
    }

    /// [`Self::ai_playtest`] with a persona section and/or another session name prefix.
    pub async fn ai_playtest_opts(self: Arc<Self>, goal: String, opts: AiPlaytestOpts) -> Result<AiPlaytestOutcome> {
        if RUNNING.swap(true, Ordering::SeqCst) {
            bail!("an AI playtest is already running");
        }
        let _guard = RunGuard;
        *OWNER.lock().unwrap_or_else(|e| e.into_inner()) = Some(self.paths.root.clone());
        if crate::playtest::replay_running() {
            bail!("playtests are being replayed — wait for them to finish");
        }
        let root = self.paths.root.clone();
        let bridge = self.ai_bridge();
        let hb = bridge.heartbeat().filter(|_| bridge.is_online()).context("open the project in Unity first — the AI playtester plays your open Editor")?;
        let v = hb.bridge_version.as_deref().and_then(parse_version).unwrap_or((0, 0, 0));
        if v < MIN_BRIDGE {
            bail!(
                "the Unity bridge in this project is {} — the AI playtester needs com.studio.agentbridge {}.{}.{}+ (Setup tab → Update Unity bridge)",
                hb.bridge_version.as_deref().unwrap_or("too old"),
                MIN_BRIDGE.0,
                MIN_BRIDGE.1,
                MIN_BRIDGE.2
            );
        }
        if hb.is_playing {
            bail!("exit Play Mode first — the AI session starts from Edit Mode so it is recorded from the first frame");
        }
        let settings = AiPlaytestSettings::load(&root);
        let started = crate::db::now_ms();
        let prefix = opts.name_prefix.as_deref().filter(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).unwrap_or("ai");
        let name = format!("{prefix}-{}", crate::autopilot::report_file_name(started).trim_end_matches(".md").replace('-', ""));
        let policy = SessionPolicy::new(&name, &goal, &settings, started);
        policy.save(&root)?;

        let (tx, rx) = watch::channel(false);
        *CANCEL.lock().unwrap_or_else(|e| e.into_inner()) = Some(tx.clone());
        let hard = Duration::from_millis((policy.deadline_ms - started).max(60_000) as u64) + Duration::from_secs(REPORT_GRACE_SECS);
        let timer = tokio::spawn(async move {
            tokio::time::sleep(hard).await;
            let _ = tx.send(true);
        });
        self.log(
            Level::Info,
            "ai-playtest",
            format!("{name}: the QA agent is playing your open Editor (≤ {} steps, ≤ {} min) — Stop on the Playtests tab ends it", policy.max_steps, settings.max_minutes),
        );
        let mut prompt = playtester_prompt(&policy, gdd_excerpt(&root).as_deref());
        if let Some(p) = opts.persona.as_deref().filter(|p| !p.trim().is_empty()) {
            prompt.push_str("\n\n");
            prompt.push_str(p.trim());
        }
        let turn = self.structured_turn_cancellable(Role::QaTelemetry, "ai-playtest", &prompt, report_schema(), Some(PLAYTESTER_INSTRUCTIONS), rx).await;
        timer.abort();
        let cancelled = CANCEL.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|tx| *tx.borrow());

        // Always leave Play Mode and save the recording, whatever the agent did.
        let opts = CallOptions { timeout: Duration::from_secs(60), role: "studio".into(), allow_batch: false };
        let stop = bridge.call("play_session", json!({ "action": "stop", "reason": "ai playtest finished" }), &opts).await.and_then(|r| r.into_result());
        SessionPolicy::clear(&root);
        let stop = match stop {
            Ok(v) => v,
            Err(e) => {
                self.log(Level::Warn, "ai-playtest", format!("could not stop the session cleanly: {e:#} — exit Play Mode in Unity if it is still running"));
                Value::Null
            }
        };
        // The agent's own `stop` may have saved the recording already: fall back to the session's last summary.
        let rec = if stop["recording"].is_object() { stop["recording"].clone() } else { stop["status"]["last"]["recording"].clone() };
        let replay_dir = rec["dir"].as_str().map(str::to_owned).or_else(|| {
            let d = format!("{}/{}", crate::playtest::REPLAYS_DIR, name);
            root.join(&d).join("replay.json").is_file().then_some(d)
        });
        let steps = stop["session"]["steps"].as_u64().or_else(|| stop["status"]["last"]["steps"].as_u64());

        let mut note = None;
        let report = match &turn {
            Ok(v) => AiReport::parse(v).unwrap_or_else(|| {
                note = Some("the agent's answer did not match the report schema".into());
                AiReport { summary: v.to_string(), ..Default::default() }
            }),
            Err(e) => {
                note = Some(if cancelled { "stopped before the agent wrote its report".into() } else { format!("the agent did not finish: {e:#}") });
                AiReport::default()
            }
        };
        if cancelled && note.is_none() {
            note = Some("stopped (Stop button or time cap)".into());
        }
        let finished = crate::db::now_ms();
        let meta = RunMeta { name: name.clone(), goal: goal.trim().to_owned(), scene: policy.scene.clone(), started_ms: started, finished_ms: finished, max_steps: policy.max_steps, steps, replay_dir, note };

        let dir = report_dir(&root, finished);
        std::fs::create_dir_all(&dir)?;
        let markdown = report_markdown(&report, &meta);
        std::fs::write(dir.join("report.md"), &markdown)?;
        let report_sha256 = Some(format!("{:x}", Sha256::digest(markdown)));
        std::fs::write(dir.join("report.json"), serde_json::to_string_pretty(&json!({ "meta": meta, "report": report }))?)?;
        let rel = dir.strip_prefix(&root).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| dir.display().to_string());

        let playtest = meta.replay_dir.as_ref().and_then(|d| crate::playtest::list(&root).into_iter().find(|p| &p.rel_dir == d));
        let open = self.backlog().unwrap_or_default();
        let mut ids = vec![];
        for d in bug_drafts(&report, &meta, &root, playtest.as_ref(), &open) {
            match self.enqueue(&d.prompt, &d.labels, &d.refs, d.priority) {
                Ok(id) => ids.push(id),
                Err(e) => self.log(Level::Warn, "ai-playtest", format!("could not queue a bug: {e:#}")),
            }
        }
        let headline = format!(
            "{} bug(s), {} soft-lock(s), {} confusing moment(s) — {}/report.md{}",
            report.bugs.len(),
            report.soft_locks.len(),
            report.confusing.len(),
            rel,
            if ids.is_empty() { String::new() } else { format!(" · {} backlog item(s) queued", ids.len()) }
        );
        self.log(if turn.is_ok() { Level::Info } else { Level::Warn }, "ai-playtest", format!("{name}: {headline}"));
        self.toast("AI playtest finished", &headline);
        Ok(AiPlaytestOutcome { report_path: format!("{rel}/report.md"), report_sha256, report, meta, bugs: ids })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn policy() -> SessionPolicy {
        SessionPolicy::new("ai-test", "reach the exit", &AiPlaytestSettings::default(), 1_000_000)
    }

    #[test]
    fn step_args_are_validated_and_normalized() {
        let p = policy();
        let a = json!({
            "actions": [
                {"device": "Keyboard", "control": "w", "holdFrames": 500},
                {"device": "gamepad", "control": "leftStick", "value": [0.5, -1]},
                {"device": "mouse", "control": "leftButton", "value": true}
            ],
            "state": ["Player", "Canvas/HUD/Score:Text.text"],
            "playerPath": "Hero"
        });
        let r = build_step_args(&a, Some(&p)).unwrap();
        assert_eq!(r["frames"], 30, "policy default");
        assert_eq!(r["screenshot"], true);
        assert_eq!(r["actions"][0], json!({"device": "keyboard", "control": "w", "value": 1, "holdFrames": 30}), "hold clamped to frames, value defaults to 1");
        assert_eq!(r["actions"][1]["value"], json!([0.5, -1]));
        assert_eq!(r["actions"][2]["value"], json!(true));
        assert_eq!(r["state"], json!(["Player", "Canvas/HUD/Score:Text.text"]));
        assert_eq!(r["playerPath"], "Hero");
        assert!(has_movement_input(&r));
        assert_eq!(build_step_args(&json!({"frames": 90}), None).unwrap()["frames"], 90);
        assert_eq!(build_step_args(&json!({}), None).unwrap()["actions"], json!([]));

        for bad in [
            json!({"frames": 0}),
            json!({"frames": 601}),
            json!({"frames": "ten"}),
            json!({"actions": [{"device": "joystick", "control": "x"}]}),
            json!({"actions": [{"device": "keyboard", "control": ""}]}),
            json!({"actions": [{"device": "keyboard", "control": "w; rm"}]}),
            json!({"actions": [{"device": "keyboard", "control": "w", "value": "down"}]}),
            json!({"actions": [{"device": "gamepad", "control": "leftStick", "value": [1, 2, 3]}]}),
            json!({"actions": "w"}),
            json!({"state": [1]}),
            json!({"state": [""]}),
        ] {
            assert!(build_step_args(&bad, None).is_err(), "{bad}");
        }
        let many: Vec<Value> = (0..33).map(|_| json!({"device": "keyboard", "control": "a"})).collect();
        assert!(build_step_args(&json!({ "actions": many }), None).is_err());
    }

    #[test]
    fn movement_detection() {
        assert!(is_movement("keyboard", "W", &json!(1)));
        assert!(is_movement("keyboard", "space", &json!(true)));
        assert!(!is_movement("keyboard", "w", &json!(0)), "releasing is not moving");
        assert!(!is_movement("keyboard", "escape", &json!(1)));
        assert!(is_movement("gamepad", "leftStick", &json!([0.0, 0.8])));
        assert!(!is_movement("gamepad", "leftStick", &json!([0.0, 0.05])), "dead zone");
        assert!(is_movement("gamepad", "dpad/left", &json!(1)));
        assert!(!is_movement("mouse", "leftButton", &json!(1)));
        assert!(!has_movement_input(&json!({"actions": [{"device": "mouse", "control": "delta", "value": [5, 0]}]})));
    }

    fn obs(t: f64, x: f64, moving: bool) -> Observation {
        Observation { game_time: t, position: Some([x, 0.0, 0.0]), movement_input: moving, frames: 30, time_scale: 1.0 }
    }

    #[test]
    fn stuck_detector_flags_soft_locks() {
        let mut d = StuckDetector::new(6.0, 0.25);
        assert!(!d.observe(obs(0.5, 0.0, true)).stuck, "first sample only anchors");
        let s = d.observe(obs(1.0, 2.0, true));
        assert_eq!(s.seconds_since_moved, Some(0.0));
        assert_eq!(s.movement_steps_since_moved, 0);
        // pushing into a wall: tiny jitter is not movement
        let mut last = Signals::default();
        for i in 1..=12 {
            last = d.observe(obs(1.0 + i as f64 * 0.5, 2.0 + if i % 2 == 0 { 0.1 } else { 0.0 }, true));
        }
        assert!(last.stuck, "{last:?}");
        assert_eq!(last.seconds_since_moved, Some(6.0));
        assert!(last.hint.as_deref().unwrap().contains("soft-lock"));
        // moving again clears it
        let s = d.observe(obs(8.0, 5.0, true));
        assert!(!s.stuck);
        assert_eq!(s.movement_steps_since_moved, 0);
    }

    #[test]
    fn standing_still_without_input_is_not_stuck() {
        let mut d = StuckDetector::new(6.0, 0.25);
        let mut s = Signals::default();
        for i in 0..40 {
            s = d.observe(obs(i as f64 * 0.5, 1.0, false));
        }
        assert!(!s.stuck);
        assert_eq!(s.movement_steps_since_moved, 0);
        assert!(s.seconds_since_moved.unwrap() > 6.0, "time is still reported");
        // two movement steps are not enough before the time threshold either
        let mut d = StuckDetector::new(6.0, 0.25);
        d.observe(obs(0.0, 0.0, true));
        d.observe(obs(0.5, 0.0, true));
        assert!(!d.observe(obs(1.0, 0.0, true)).stuck);
    }

    #[test]
    fn frozen_time_no_player_and_restart() {
        let mut d = StuckDetector::new(1.0, 0.25);
        d.observe(obs(2.0, 0.0, true));
        let mut paused = obs(2.0, 0.0, true);
        paused.time_scale = 0.0;
        let s = d.observe(paused);
        assert!(s.time_frozen && !s.stuck, "a pause menu is not a soft-lock");
        assert!(s.hint.unwrap().contains("timeScale 0"));
        let s = d.observe(Observation { position: None, ..obs(3.0, 0.0, true) });
        assert!(s.no_player && !s.stuck && s.seconds_since_moved.is_none());
        // game time going backwards = a new Play Mode session: start over
        for t in [3.5, 4.0, 4.5, 5.0] {
            d.observe(obs(t, 0.0, true));
        }
        let s = d.observe(obs(0.2, 0.0, true));
        assert!(!s.stuck && s.movement_steps_since_moved == 0, "{s:?}");
        let from = Observation::from_step(&json!({"gameTimeS": 4.5, "framesAdvanced": 30, "timeScale": 1, "player": {"position": [1, 2, 3]}}), true);
        assert_eq!(from.position, Some([1.0, 2.0, 3.0]));
        assert_eq!(Observation::from_step(&json!({"player": null}), false).position, None);
    }

    fn report() -> AiReport {
        AiReport::parse(&json!({
            "summary": "Jumping works, the door is broken.",
            "stepsUsed": 42,
            "bugs": [
                {"title": "Door never opens", "severity": "major", "reproSteps": ["Walk to the door (hold w 90 frames)", "Press e"], "expected": "door opens", "actual": "nothing happens", "atSec": 6.2},
                {"title": "NullReferenceException on pause", "severity": "critical", "reproSteps": ["Press escape while jumping"], "expected": "pause menu", "actual": "exception in console", "atSec": -1},
                {"title": "  ", "severity": "minor", "reproSteps": [], "expected": "", "actual": "", "atSec": 0}
            ],
            "softLocks": [{"description": "Stuck behind the crate in room 2", "atSec": 11.0}],
            "confusing": [{"description": "No hint that e interacts", "atSec": 5.0}],
            "fun": ["Jump feels snappy"],
            "difficultySpikes": []
        }))
        .unwrap()
    }

    fn write(p: &Path, s: &str) {
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, s).unwrap();
    }

    #[test]
    fn report_becomes_backlog_items_with_replay_and_screenshots() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join("Tests/Replays/ai-test");
        write(&dir.join("replay.json"), r#"{"version":1,"duration":12,"events":[]}"#);
        write(
            &dir.join("log.json"),
            r#"{"version":1,"name":"ai-test","durationS":12,"errors":[],"shots":[{"t":1,"file":"shots/000_1.0s.png"},{"t":6,"file":"shots/001_6.0s.png"},{"t":11,"file":"shots/002_11.0s.png"}]}"#,
        );
        for f in ["000_1.0s.png", "001_6.0s.png", "002_11.0s.png"] {
            write(&dir.join("shots").join(f), "png");
        }
        let pt = crate::playtest::list(root).into_iter().find(|p| p.name == "ai-test").expect("indexed");
        let meta = RunMeta { name: "ai-test".into(), replay_dir: Some("Tests/Replays/ai-test".into()), scene: Some("Assets/_Project/Scenes/Main.unity".into()), ..Default::default() };
        let r = report();
        let drafts = bug_drafts(&r, &meta, root, Some(&pt), &[]);
        assert_eq!(drafts.len(), 3, "2 bugs (blank title skipped) + 1 soft-lock");
        assert!(drafts[0].prompt.starts_with("AI playtest bug: Door never opens [ai-playtest:ai-test#1]"));
        assert!(drafts[0].prompt.contains("1. Walk to the door") && drafts[0].prompt.contains("Tests/Replays/ai-test/replay.json") && drafts[0].prompt.contains("scenePath `Assets/_Project/Scenes/Main.unity`"));
        assert_eq!(drafts[0].priority, 2);
        assert_eq!(drafts[0].refs, vec![dir.join("shots/001_6.0s.png")], "nearest shot to t=6.2");
        assert_eq!(drafts[1].priority, 1, "critical");
        assert_eq!(drafts[1].refs, vec![dir.join("shots/002_11.0s.png")], "unknown time → last shot");
        assert!(drafts[2].prompt.contains("soft-lock: Stuck behind the crate") && drafts[2].labels.contains(&"soft-lock".to_owned()));
        assert!(drafts[2].prompt.contains("[ai-playtest:ai-test#4]"), "markers count bugs first (incl. skipped)");
        assert_eq!(drafts[2].refs, vec![dir.join("shots/002_11.0s.png")]);

        // an open item with the same marker is not filed again; done items don't block
        let open = BacklogItem {
            id: 1,
            position: 0,
            prompt: drafts[0].prompt.clone(),
            labels: vec![],
            refs: vec![],
            priority: 2,
            status: BacklogStatus::Queued,
            idea_id: None,
            note: None,
            created_ms: 0,
            started_ms: None,
            finished_ms: None,
        };
        let again = bug_drafts(&r, &meta, root, Some(&pt), std::slice::from_ref(&open));
        assert_eq!(again.len(), 2);
        let done = BacklogItem { status: BacklogStatus::Done, ..open };
        assert_eq!(bug_drafts(&r, &meta, root, Some(&pt), &[done]).len(), 3);

        // without a recording: no refs, a note instead of the replay
        let no_rec = RunMeta { replay_dir: None, ..meta };
        let d = bug_drafts(&r, &no_rec, root, None, &[]);
        assert!(d.iter().all(|x| x.refs.is_empty()) && d[0].prompt.contains("was not saved"));
    }

    #[test]
    fn markdown_report_and_dir() {
        let meta = RunMeta {
            name: "ai-test".into(),
            goal: "reach the exit".into(),
            started_ms: 0,
            finished_ms: 120_000,
            max_steps: 120,
            steps: Some(40),
            replay_dir: Some("Tests/Replays/ai-test".into()),
            ..Default::default()
        };
        let md = report_markdown(&report(), &meta);
        for want in ["# AI playtest `ai-test`", "**Goal:** reach the exit", "40 of 120 steps", "Tests/Replays/ai-test/replay.json", "## Bugs (3)", "### 1. [major] Door never opens (t≈6.2 s)", "1. Walk to the door", "## Soft-locks (1)", "Stuck behind the crate in room 2 (t≈11.0 s)", "## Difficulty spikes (0)", "- Jump feels snappy"] {
            assert!(md.contains(want), "missing {want:?} in\n{md}");
        }
        let md = report_markdown(&AiReport::default(), &RunMeta { note: Some("stopped".into()), ..Default::default() });
        assert!(md.contains("Replay:** not saved") && md.contains("**Note:** stopped") && md.contains("None found."));

        let tmp = tempfile::tempdir().unwrap();
        let a = report_dir(tmp.path(), 0);
        assert!(a.starts_with(tmp.path().join("Tests/Playtests")));
        assert!(a.file_name().unwrap().to_string_lossy().ends_with("-ai"));
        std::fs::create_dir_all(&a).unwrap();
        let b = report_dir(tmp.path(), 0);
        assert!(b.file_name().unwrap().to_string_lossy().ends_with("-ai-2"), "{b:?}");
    }

    #[test]
    fn schema_is_strict_and_parses_back() {
        let s = report_schema();
        fn check(v: &Value) {
            if v["type"] == "object" {
                let props: Vec<&String> = v["properties"].as_object().unwrap().keys().collect();
                let req: Vec<&str> = v["required"].as_array().unwrap().iter().map(|x| x.as_str().unwrap()).collect();
                assert_eq!(v["additionalProperties"], false);
                for p in &props {
                    assert!(req.contains(&p.as_str()), "{p} must be required (strict structured output)");
                    check(&v["properties"][p.as_str()]);
                }
            }
            if v["type"] == "array" {
                check(&v["items"]);
            }
        }
        check(&s);
        assert!(AiReport::parse(&json!({"summary": ""})).is_none(), "empty answers are not reports");
        assert_eq!(report().steps_used, 42);
    }

    #[test]
    fn policy_roundtrip_expiry_and_tool_guard() {
        let tmp = tempfile::tempdir().unwrap();
        let p = policy();
        assert_eq!(p.max_steps, 120);
        assert_eq!(p.deadline_ms, 1_000_000 + 15 * 60_000);
        assert_eq!(p.minutes_left(1_000_000), 15);
        assert_eq!(p.minutes_left(p.deadline_ms + 1), 1, "never 0");
        assert!(SessionPolicy::load(tmp.path(), 0).is_none());
        p.save(tmp.path()).unwrap();
        assert_eq!(SessionPolicy::load(tmp.path(), 1_000_000), Some(p.clone()));
        assert!(SessionPolicy::load(tmp.path(), p.deadline_ms + 60 * 60_000).is_none(), "stale policies are ignored");
        SessionPolicy::clear(tmp.path());
        assert!(SessionPolicy::load(tmp.path(), 1_000_000).is_none());

        let wild = AiPlaytestSettings { max_steps: 99_999, max_minutes: 0, step_frames: 0, stuck_after_sec: f64::NAN, move_epsilon: -1.0, ..Default::default() }.clamped();
        assert_eq!((wild.max_steps, wild.max_minutes, wild.step_frames), (HARD_MAX_STEPS, 1, 1));
        assert_eq!((wild.stuck_after_sec, wild.move_epsilon), (6.0, 0.25));

        assert!(allowed_during_session("unity_play_step") && allowed_during_session("unity_screenshot"));
        assert!(!allowed_during_session("unity_live_eval") && !allowed_during_session("unity_input_record") && !allowed_during_session("memory_append"));
        for t in SESSION_TOOLS {
            assert!(Role::QaTelemetry.may_call(t), "{t} must be a QA tool");
        }

        assert_eq!(parse_version("0.6.0"), Some((0, 6, 0)));
        assert_eq!(parse_version("1.2"), Some((1, 2, 0)));
        assert_eq!(parse_version("0.6.1-preview.2"), Some((0, 6, 1)));
        assert!(parse_version("0.5.0").unwrap() < MIN_BRIDGE);
        assert_eq!(parse_version("x"), None);

        let prompt = playtester_prompt(&p, Some("A platformer about a duck."));
        for want in ["unity_play_session", "unity_play_step", "Tests/Replays/ai-test/", "at most 120 steps and 15 minutes", "reach the exit", "A platformer about a duck.", "recordingTimeS"] {
            assert!(prompt.contains(want), "missing {want:?}");
        }
    }
}
