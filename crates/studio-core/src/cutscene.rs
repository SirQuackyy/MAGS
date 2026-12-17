//! Cutscene agent: a shot-list script → a deterministic build plan the Unity bridge executes.
//!
//! Scripts live in `Design/cutscenes/<name>.toml` (or a `.md` file with one fenced
//! ```` ```toml ```` block). Each `[[shot]]` names a camera preset (`wide`, `medium`, `close`,
//! `over-shoulder`, `dolly-in`, `orbit`, `tracking`), a subject (hierarchy path) and optional
//! look-at target, dialogue line ids (+ voice clips), animation clips, Animator triggers and
//! Timeline signals; the script adds fades and a letterbox.
//!
//! [`plan`] turns a validated script into a [`CutscenePlan`]: cut/blend times, per-shot camera
//! key frames in the subject's local frame, the fade curve, audio/animation clip placements and
//! signal markers. The bridge command `cutscene_build` (com.studio.agentbridge 0.7.0) creates
//! the TimelineAsset, PlayableDirector, Cinemachine cameras (plain cameras without Cinemachine 3)
//! and letterbox from that plan — all the decisions live here so they are unit-tested.
//! `cutscene_preview` scrubs the director in Edit Mode and renders frames for a contact sheet.

use crate::engine::Studio;
use crate::events::Level;
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

mod digest;
pub use digest::plan_digest;
mod dispatch;
pub use dispatch::{CameraCurveRead, CameraValues, CueReview, CueSource, CueValues, ReviewedCutscene};
mod inspection;
pub use inspection::{AnimatorBlend, AnimatorInspection, AnimatorInterrupt, AnimatorTriggerOption};
mod keyframes;
pub use keyframes::{editable_camera_keys, patch_camera_keys, patch_camera_motion, patch_shot_triggers, MAX_CAMERA_KEYS};

pub const SCRIPTS_DIR: &str = "Design/cutscenes";
pub const ASSETS_ROOT: &str = "Assets/_Project/Cutscenes";
pub const PLAN_VERSION: u32 = 1;

pub const MAX_SHOTS: usize = 100;
pub const MAX_TOTAL_S: f64 = 600.0;
pub const MAX_SHOT_S: f64 = 120.0;
pub const MIN_SHOT_S: f64 = 0.1;
pub const MAX_SIGNALS: usize = 200;
pub const MAX_LINES_PER_SHOT: usize = 50;
pub const MAX_LETTERBOX: f64 = 0.25;

// ------------------------------------------------------------------ script

/// Position curves only. Auto leaves the original bridge tangent selection intact.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum CameraInterpolation {
    #[default]
    Auto,
    Linear,
    Hold,
}

impl CameraInterpolation {
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Linear => "linear",
            Self::Hold => "hold",
        }
    }

    fn is_auto(&self) -> bool {
        *self == Self::Auto
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum CameraPreset {
    Wide,
    #[default]
    Medium,
    Close,
    OverShoulder,
    DollyIn,
    Orbit,
    Tracking,
}

impl CameraPreset {
    pub const ALL: [CameraPreset; 7] = [
        CameraPreset::Wide,
        CameraPreset::Medium,
        CameraPreset::Close,
        CameraPreset::OverShoulder,
        CameraPreset::DollyIn,
        CameraPreset::Orbit,
        CameraPreset::Tracking,
    ];

    pub fn name(self) -> &'static str {
        match self {
            CameraPreset::Wide => "wide",
            CameraPreset::Medium => "medium",
            CameraPreset::Close => "close",
            CameraPreset::OverShoulder => "over-shoulder",
            CameraPreset::DollyIn => "dolly-in",
            CameraPreset::Orbit => "orbit",
            CameraPreset::Tracking => "tracking",
        }
    }

    /// Words for storyboard prompts.
    pub fn shot_words(self) -> &'static str {
        match self {
            CameraPreset::Wide => "wide establishing shot",
            CameraPreset::Medium => "medium shot, waist up",
            CameraPreset::Close => "close-up on the face",
            CameraPreset::OverShoulder => "over-the-shoulder shot",
            CameraPreset::DollyIn => "slow dolly-in towards the subject",
            CameraPreset::Orbit => "camera orbiting around the subject",
            CameraPreset::Tracking => "tracking shot following the subject from behind",
        }
    }

    /// Default vertical field of view (degrees).
    pub fn default_fov(self) -> f64 {
        match self {
            CameraPreset::Wide => 50.0,
            CameraPreset::Medium => 40.0,
            CameraPreset::Close => 30.0,
            CameraPreset::OverShoulder => 40.0,
            CameraPreset::DollyIn => 35.0,
            CameraPreset::Orbit => 40.0,
            CameraPreset::Tracking => 45.0,
        }
    }

    /// Camera offset in the subject's local frame (+x right, +y up, +z the subject's forward).
    /// "Front" presets sit in front of the subject looking back at it.
    pub fn default_offset(self) -> [f64; 3] {
        match self {
            CameraPreset::Wide => [0.0, 2.5, 10.0],
            CameraPreset::Medium => [0.0, 1.6, 3.5],
            CameraPreset::Close => [0.0, 1.6, 1.4],
            CameraPreset::OverShoulder => [0.55, 1.75, -1.0],
            CameraPreset::DollyIn => [0.0, 1.6, 6.0],
            CameraPreset::Orbit => [0.0, 2.0, 5.0],
            CameraPreset::Tracking => [-1.2, 1.8, -4.0],
        }
    }

    /// Height above the look-at target's pivot the camera aims at.
    pub fn look_height(self) -> f64 {
        match self {
            CameraPreset::Wide => 1.0,
            CameraPreset::Medium => 1.4,
            CameraPreset::Close => 1.55,
            CameraPreset::OverShoulder => 1.5,
            CameraPreset::DollyIn => 1.5,
            CameraPreset::Orbit => 1.2,
            CameraPreset::Tracking => 1.2,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DialogueLine {
    /// Line id (ink/Yarn line tag or localization key).
    pub line: String,
    /// Optional voice clip `Assets/….wav|ogg|mp3|aif|aiff|flac`.
    pub audio: Option<String>,
    /// Seconds after the shot starts.
    pub at: f64,
    pub speaker: Option<String>,
    /// Subtitle text (for storyboards and notes; the game reads its own tables).
    pub text: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShotAnimation {
    /// Hierarchy path of the object with the Animator.
    pub target: String,
    /// `Assets/….anim` or `Assets/….fbx#ClipName`.
    pub clip: String,
    pub at: f64,
    /// Seconds to play (default: the clip's length, capped at the cutscene end).
    pub duration: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShotSignal {
    pub name: String,
    pub at: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ShotTrigger {
    pub target: String,
    pub trigger: String,
    pub at: f64,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Shot {
    pub id: String,
    pub duration: f64,
    pub camera: CameraPreset,
    /// Hierarchy path the camera frames (offsets are in its local frame).
    pub subject: Option<String>,
    /// What the camera aims at (default: the subject; over-shoulder: the subject's forward).
    pub look_at: Option<String>,
    /// World position for shots without a subject (needs `look_at`).
    pub position: Option<[f64; 3]>,
    /// Override the preset's start offset (subject-local).
    pub offset: Option<[f64; 3]>,
    pub fov: Option<f64>,
    /// Blend into this shot from the previous one, seconds (default: the script's `default_blend`).
    pub blend: Option<f64>,
    /// Dip from black at the start / to black at the end of this shot, seconds.
    pub fade_in: f64,
    pub fade_out: f64,
    /// Orbit sweep in degrees (default 90).
    pub orbit_degrees: Option<f64>,
    /// What happens — used for storyboard prompts and notes.
    pub description: String,
    /// Storyboard image (project-relative); default `Design/cutscenes/<name>/storyboard/<id>.png`.
    pub storyboard: Option<String>,
    pub dialogue: Vec<DialogueLine>,
    pub animations: Vec<ShotAnimation>,
    pub signals: Vec<ShotSignal>,
    pub triggers: Vec<ShotTrigger>,
    /// Optional subject-local or world-space camera keys, timed from the shot's cut.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub camera_keys: Vec<CameraKey>,
    /// Linear and Hold require authored camera keys.
    #[serde(skip_serializing_if = "CameraInterpolation::is_auto")]
    pub camera_interpolation: CameraInterpolation,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CutsceneScript {
    /// `[A-Za-z0-9_-]`, defaults to the file name.
    pub name: String,
    pub title: String,
    /// Scene to build in (`Assets/….unity`); default: the open scene.
    pub scene: Option<String>,
    /// Letterbox bar height as a fraction of the screen (0 = none, ≤ 0.25).
    pub letterbox: f64,
    pub fade_in: f64,
    pub fade_out: f64,
    /// Blend seconds between shots when a shot sets none (0 = hard cut).
    pub default_blend: f64,
    pub notes: String,
    #[serde(rename = "shot")]
    pub shots: Vec<Shot>,
}

/// Parse TOML, or Markdown with a fenced ```` ```toml ```` block.
pub fn parse(text: &str) -> Result<CutsceneScript> {
    let src = if text.trim_start().starts_with('#') || text.contains("```toml") { extract_toml_block(text).unwrap_or(text) } else { text };
    toml::from_str(src).map_err(|e| anyhow::anyhow!("cutscene script: {}", e.message()))
}

fn extract_toml_block(md: &str) -> Option<&str> {
    let start = md.find("```toml")?;
    let body = &md[start + "```toml".len()..];
    let body = body.strip_prefix("\r\n").or_else(|| body.strip_prefix('\n')).unwrap_or(body);
    let end = body.find("```")?;
    Some(&body[..end])
}

pub fn to_toml(s: &CutsceneScript) -> Result<String> {
    keyframes::to_source(s)
}

pub fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn valid_token(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

fn check_object_path(what: &str, p: &str, errors: &mut Vec<String>) {
    let t = p.trim();
    if t.is_empty() {
        errors.push(format!("{what}: empty hierarchy path"));
    } else if t.len() > 256 || t.split('/').any(|seg| seg == ".." || seg.is_empty()) || t.starts_with('/') || t.contains('\\') {
        errors.push(format!("{what}: `{p}` is not a hierarchy path like Characters/Hero"));
    }
}

fn check_asset(what: &str, p: &str, exts: &[&str], errors: &mut Vec<String>) {
    let file = p.split('#').next().unwrap_or(p);
    let lower = file.to_ascii_lowercase();
    if !file.starts_with("Assets/") || file.contains('\\') || file.split('/').any(|s| s == ".." || s.is_empty()) {
        errors.push(format!("{what}: `{p}` must be an asset path under Assets/"));
    } else if !exts.iter().any(|e| lower.ends_with(e)) {
        errors.push(format!("{what}: `{p}` must end with {}", exts.join("|")));
    }
}

const AUDIO_EXTS: &[&str] = &[".wav", ".ogg", ".mp3", ".aif", ".aiff", ".flac"];
const CLIP_EXTS: &[&str] = &[".anim", ".fbx", ".glb", ".gltf"];

/// Effective blend into shot `i` (0 for the first shot).
pub fn blend_into(s: &CutsceneScript, i: usize) -> f64 {
    if i == 0 {
        return 0.0;
    }
    s.shots[i].blend.unwrap_or(s.default_blend).max(0.0)
}

/// Every problem with a script (empty = buildable). `fallback_name` is used when `name` is empty.
pub fn validate(s: &CutsceneScript, fallback_name: &str) -> Vec<String> {
    let mut e = vec![];
    let name = if s.name.is_empty() { fallback_name } else { s.name.as_str() };
    if !valid_name(name) {
        e.push(format!("name `{name}` must be 1–64 characters of A–Z a–z 0–9 - _"));
    }
    if s.shots.is_empty() {
        e.push("a cutscene needs at least one [[shot]]".into());
    }
    if s.shots.len() > MAX_SHOTS {
        e.push(format!("{} shots — at most {MAX_SHOTS}", s.shots.len()));
    }
    if !(0.0..=MAX_LETTERBOX).contains(&s.letterbox) {
        e.push(format!("letterbox must be 0..{MAX_LETTERBOX} (fraction of the screen height per bar)"));
    }
    if let Some(sc) = &s.scene {
        if !sc.starts_with("Assets/") || !sc.ends_with(".unity") || sc.contains("..") {
            e.push(format!("scene `{sc}` must be an Assets/….unity path"));
        }
    }
    for (k, v) in [("fade_in", s.fade_in), ("fade_out", s.fade_out), ("default_blend", s.default_blend)] {
        if !v.is_finite() || v < 0.0 {
            e.push(format!("{k} must be ≥ 0"));
        }
    }
    let total: f64 = s.shots.iter().map(|x| x.duration).sum();
    if total > MAX_TOTAL_S {
        e.push(format!("total length {total:.1} s — at most {MAX_TOTAL_S} s"));
    }
    if s.fade_in + s.fade_out > total + 1e-9 && total > 0.0 {
        e.push("fade_in + fade_out are longer than the cutscene".into());
    }
    let mut ids = BTreeSet::new();
    let mut trigger_ticks = BTreeSet::new();
    let mut signals = 0usize;
    let mut elapsed = 0.0;
    for (i, shot) in s.shots.iter().enumerate() {
        let start = elapsed;
        elapsed += shot.duration;
        let w = if shot.id.is_empty() { format!("shot #{}", i + 1) } else { format!("shot `{}`", shot.id) };
        if !valid_name(&shot.id) {
            e.push(format!("{w}: id must be 1–64 characters of A–Z a–z 0–9 - _"));
        } else if !ids.insert(shot.id.clone()) {
            e.push(format!("{w}: duplicate id"));
        }
        if !shot.duration.is_finite() || shot.duration < MIN_SHOT_S || shot.duration > MAX_SHOT_S {
            e.push(format!("{w}: duration must be {MIN_SHOT_S}..{MAX_SHOT_S} s"));
        }
        match (&shot.subject, &shot.position) {
            (Some(p), _) => check_object_path(&format!("{w} subject"), p, &mut e),
            (None, Some(pos)) => {
                if pos.iter().any(|v| !v.is_finite()) {
                    e.push(format!("{w}: position must be finite"));
                }
                if shot.look_at.is_none() {
                    e.push(format!("{w}: a shot without a subject needs look_at (what the camera at `position` aims at)"));
                }
                if shot.camera == CameraPreset::Tracking {
                    e.push(format!("{w}: tracking needs a subject to follow"));
                }
            }
            (None, None) => e.push(format!("{w}: set subject (a hierarchy path) or position + look_at")),
        }
        if let Some(p) = &shot.look_at {
            check_object_path(&format!("{w} look_at"), p, &mut e);
        }
        if let Some(f) = shot.fov {
            if !(5.0..=120.0).contains(&f) {
                e.push(format!("{w}: fov must be 5..120 degrees"));
            }
        }
        if let Some(o) = shot.offset {
            if o.iter().any(|v| !v.is_finite()) || o.iter().map(|v| v * v).sum::<f64>().sqrt() > 1000.0 {
                e.push(format!("{w}: offset must be finite and within 1000 units"));
            }
        }
        if let Some(d) = shot.orbit_degrees {
            if !(1.0..=720.0).contains(&d) {
                e.push(format!("{w}: orbit_degrees must be 1..720"));
            }
        }
        if let Err(reason) = keyframes::validate_keys(shot) {
            e.push(format!("{w}: {reason}"));
        } else if !shot.camera_keys.is_empty() {
            let clip_start = (start - blend_into(s, i)).max(0.);
            if let Err(reason) = keyframes::planned(shot, start, clip_start, elapsed) {
                e.push(format!("{w}: {reason}"));
            }
        }
        let b = shot.blend.unwrap_or(s.default_blend);
        if shot.blend.is_some_and(|v| !v.is_finite() || v < 0.0) {
            e.push(format!("{w}: blend must be ≥ 0"));
        } else if i > 0 && b > 0.0 {
            let prev = s.shots[i - 1].duration;
            if b >= prev || b >= shot.duration {
                e.push(format!("{w}: blend {b:.2} s must be shorter than this shot ({:.2} s) and the previous one ({prev:.2} s)", shot.duration));
            }
        }
        for (k, v) in [("fade_in", shot.fade_in), ("fade_out", shot.fade_out)] {
            if !v.is_finite() || v < 0.0 {
                e.push(format!("{w}: {k} must be ≥ 0"));
            }
        }
        if shot.fade_in + shot.fade_out > shot.duration + 1e-9 {
            e.push(format!("{w}: fade_in + fade_out are longer than the shot"));
        }
        if let Some(sb) = &shot.storyboard {
            if sb.contains("..") || sb.starts_with('/') || sb.contains(':') {
                e.push(format!("{w}: storyboard must be a project-relative path"));
            }
        }
        if shot.dialogue.len() > MAX_LINES_PER_SHOT {
            e.push(format!("{w}: at most {MAX_LINES_PER_SHOT} dialogue lines per shot"));
        }
        let within = |what: &str, at: f64, e: &mut Vec<String>| {
            if !at.is_finite() || at < 0.0 || at > shot.duration + 1e-9 {
                e.push(format!("{w} {what}: at {at} is outside the shot (0..{:.2} s)", shot.duration));
            }
        };
        for d in &shot.dialogue {
            if !valid_token(&d.line) {
                e.push(format!("{w}: dialogue line id `{}` must be 1–64 characters of A–Z a–z 0–9 - _ .", d.line));
            }
            if let Some(a) = &d.audio {
                check_asset(&format!("{w} line {}", d.line), a, AUDIO_EXTS, &mut e);
            }
            within(&format!("line {}", d.line), d.at, &mut e);
            signals += 1;
        }
        for a in &shot.animations {
            check_object_path(&format!("{w} animation target"), &a.target, &mut e);
            check_asset(&format!("{w} animation"), &a.clip, CLIP_EXTS, &mut e);
            if a.clip.split('#').next().is_some_and(|f| !f.to_ascii_lowercase().ends_with(".anim")) && !a.clip.contains('#') {
                e.push(format!("{w}: animation `{}` from a model file needs #ClipName", a.clip));
            }
            within("animation", a.at, &mut e);
            if a.duration.is_some_and(|d| !d.is_finite() || d <= 0.0) {
                e.push(format!("{w}: animation duration must be > 0"));
            }
        }
        for sg in &shot.signals {
            if !valid_token(&sg.name) {
                e.push(format!("{w}: signal `{}` must be 1–64 characters of A–Z a–z 0–9 - _ .", sg.name));
            }
            within(&format!("signal {}", sg.name), sg.at, &mut e);
            signals += 1;
        }
        for t in &shot.triggers {
            check_object_path(&format!("{w} trigger target"), &t.target, &mut e);
            if !valid_token(&t.trigger) {
                e.push(format!("{w}: trigger `{}` must be an Animator parameter name", t.trigger));
            }
            within(&format!("trigger {}", t.trigger), t.at, &mut e);
            if t.at.is_finite() && start.is_finite() && shot.duration.is_finite() {
                let tick = cue_tick(start, shot.duration, t.at);
                if !trigger_ticks.insert((t.target.as_str(), t.trigger.as_str(), tick)) {
                    e.push(format!("{w}: Trigger {} on {} already fires at {:.3} s. Choose a different Timeline millisecond.", t.trigger, t.target, tick as f64 / 1000.));
                }
            }
            signals += 1;
        }
    }
    if signals > MAX_SIGNALS {
        e.push(format!("{signals} dialogue lines/signals/triggers — at most {MAX_SIGNALS}"));
    }
    e
}

// ------------------------------------------------------------------ plan

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CameraKey {
    /// Seconds from the cut in a script or from the start of the clip (including blend-in) in a plan.
    pub t: f64,
    /// Camera position: subject-local offset (`space = subject`) or world position.
    pub offset: [f64; 3],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CameraPlan {
    pub preset: CameraPreset,
    pub fov: f64,
    /// `subject` (offsets in the subject's frame) or `world`.
    pub space: String,
    pub subject: Option<String>,
    /// Aim target (None with `space = subject`: aim at the subject; over-shoulder without
    /// look_at: a point 5 m in front of the subject).
    pub look_at: Option<String>,
    /// Aim point = look-at pivot + this height (subject-forward point for over-shoulder).
    pub look_height: f64,
    /// Aim at the subject's forward point instead of a target (over-shoulder without look_at).
    pub look_forward: bool,
    /// Follow the subject at run time (tracking with Cinemachine).
    pub follow: bool,
    pub keys: Vec<CameraKey>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ShotPlan {
    pub id: String,
    pub index: usize,
    /// Cut time (the shot owns the screen from here) and end.
    pub start: f64,
    pub end: f64,
    /// Clip start on the timeline = start − blend_in (overlap with the previous shot).
    pub clip_start: f64,
    pub blend_in: f64,
    pub camera: CameraPlan,
    #[serde(default, skip_serializing_if = "CameraInterpolation::is_auto")]
    pub camera_interpolation: CameraInterpolation,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioPlan {
    pub time: f64,
    pub path: String,
    pub line: String,
    pub shot: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AnimPlan {
    pub time: f64,
    pub target: String,
    pub clip: String,
    /// Max seconds (None = clip length), always capped at the cutscene end by the bridge.
    pub duration: Option<f64>,
    pub shot: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SignalPlan {
    pub time: f64,
    /// SignalAsset name (`Line.<id>`, `<Target>.<Trigger>` or the script's name).
    pub name: String,
    /// `line` | `trigger` | `signal`.
    pub kind: String,
    pub target: Option<String>,
    pub trigger: Option<String>,
    pub shot: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CutscenePlan {
    pub version: u32,
    pub name: String,
    pub title: String,
    pub scene: Option<String>,
    pub duration: f64,
    pub letterbox: f64,
    pub asset_dir: String,
    pub timeline_path: String,
    pub signals_dir: String,
    /// Scene root object (`Cutscene_<name>`), rebuilt on every build.
    pub root_name: String,
    pub shots: Vec<ShotPlan>,
    /// `[t, alpha]` keys of the black fade overlay (empty = no fade track).
    pub fade_keys: Vec<[f64; 2]>,
    pub audio: Vec<AudioPlan>,
    pub animations: Vec<AnimPlan>,
    pub signals: Vec<SignalPlan>,
    pub warnings: Vec<String>,
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

// Add an authored offset to the unrounded cut before projecting once onto
// the Timeline clock. The within-shot tolerance must never push a final cue
// past the published end of a fractional-millisecond shot.
fn cue_tick(cut: f64, duration: f64, offset: f64) -> i64 {
    ((cut + offset.min(duration)) * 1000.).round() as i64
}

/// Absolute seconds on the same millisecond clock as the generated Timeline.
pub fn cue_time(s: &CutsceneScript, index: usize, offset: f64) -> Result<f64> {
    let shot = s.shots.get(index).context("Cue shot no longer exists.")?;
    let cut = s.shots[..index].iter().fold(0., |t, shot| t + shot.duration);
    if !cut.is_finite() || !shot.duration.is_finite() || !offset.is_finite() || !(0.0..=shot.duration + 1e-9).contains(&offset) {
        bail!("Cue must fall inside its shot.");
    }
    Ok(cue_tick(cut, shot.duration, offset) as f64 / 1000.)
}

fn camera_keys(preset: CameraPreset, offset: Option<[f64; 3]>, orbit_degrees: Option<f64>, clip_len: f64) -> Vec<CameraKey> {
    let start = offset.unwrap_or(preset.default_offset());
    let k = |t: f64, o: [f64; 3]| CameraKey { t: round3(t), offset: [round3(o[0]), round3(o[1]), round3(o[2])] };
    match preset {
        CameraPreset::DollyIn => {
            // move to 40 % of the start distance (horizontal), keep the height
            let end = [start[0] * 0.4, start[1], start[2] * 0.4];
            vec![k(0.0, start), k(clip_len, end)]
        }
        CameraPreset::Orbit => {
            let radius = (start[0] * start[0] + start[2] * start[2]).sqrt().max(0.5);
            let a0 = start[0].atan2(start[2]); // angle from the subject's forward, towards +x
            let sweep = orbit_degrees.unwrap_or(90.0).to_radians();
            // one key per ≤ 30° so linear interpolation stays close to the circle
            let steps = ((sweep.abs() / 30f64.to_radians()).ceil() as usize).max(2);
            (0..=steps)
                .map(|i| {
                    let f = i as f64 / steps as f64;
                    let a = a0 + sweep * f;
                    k(clip_len * f, [radius * a.sin(), start[1], radius * a.cos()])
                })
                .collect()
        }
        _ => vec![k(0.0, start), k(clip_len, start)],
    }
}

/// Fade overlay keys from the script's and the shots' fades. Errors when fades overlap.
///
/// A shot's `fade_out` ends black at its cut; when the next shot has no `fade_in` the screen
/// cuts back to clear. A `fade_in` after a cut that did not fade out cuts to black first.
pub fn fade_keys(s: &CutsceneScript, shots: &[ShotPlan], total: f64) -> Result<Vec<[f64; 2]>> {
    const STEP: f64 = 0.001;
    let mut segs: Vec<(f64, f64, f64, f64)> = vec![];
    if s.fade_in > 0.0 {
        segs.push((0.0, s.fade_in, 1.0, 0.0));
    }
    let last = shots.len().saturating_sub(1);
    for (i, (shot, p)) in s.shots.iter().zip(shots).enumerate() {
        // the script-level fades win on the first/last shot
        if shot.fade_in > 0.0 && !(i == 0 && s.fade_in > 0.0) {
            segs.push((p.start, p.start + shot.fade_in, 1.0, 0.0));
        }
        if shot.fade_out > 0.0 && !(i == last && s.fade_out > 0.0) {
            segs.push((p.end - shot.fade_out, p.end, 0.0, 1.0));
            if i < last && s.shots[i + 1].fade_in <= 0.0 {
                segs.push((p.end, p.end + STEP, 1.0, 0.0));
            }
        }
    }
    if s.fade_out > 0.0 {
        segs.push((total - s.fade_out, total, 0.0, 1.0));
    }
    if segs.is_empty() {
        return Ok(vec![]);
    }
    segs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
    let mut keys: Vec<[f64; 2]> = vec![];
    let (mut cur, mut last_t, mut last_end) = (0.0, f64::NEG_INFINITY, f64::NEG_INFINITY);
    for (t0, t1, a0, a1) in segs {
        if t0 < last_end - 1e-9 {
            bail!("fades overlap around {t0:.2} s — shorten the fades or the shot");
        }
        if keys.is_empty() {
            cur = if t0 > 1e-9 { 0.0 } else { a0 };
            keys.push([0.0, cur]);
            last_t = 0.0;
        }
        if (cur - a0).abs() > 1e-9 {
            // a jump (cut to black / back to clear) right at t0
            if t0 > last_t + 1e-9 {
                keys.push([round3(t0), cur]);
            }
            keys.push([round3(t0 + STEP), a0]);
        } else if t0 > last_t + 1e-9 {
            keys.push([round3(t0), a0]);
        }
        keys.push([round3(t1), a1]);
        last_t = t1;
        last_end = t1;
        cur = a1;
    }
    Ok(keys)
}

fn leaf(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// Build plan for a validated script. Fails with every validation error.
pub fn plan(s: &CutsceneScript, fallback_name: &str) -> Result<CutscenePlan> {
    let errors = validate(s, fallback_name);
    if !errors.is_empty() {
        bail!("cutscene script has {} problem(s):\n- {}", errors.len(), errors.join("\n- "));
    }
    let name = if s.name.is_empty() { fallback_name.to_owned() } else { s.name.clone() };
    let mut warnings = vec![];
    let mut shots = vec![];
    let mut t = 0.0;
    for (i, shot) in s.shots.iter().enumerate() {
        let blend = blend_into(s, i);
        if i == 0 && shot.blend.is_some_and(|b| b > 0.0) {
            warnings.push(format!("shot `{}`: blend on the first shot is ignored", shot.id));
        }
        if blend > 0.0 && (shot.fade_in > 0.0 || s.shots[i - 1].fade_out > 0.0) {
            warnings.push(format!("shot `{}`: both a blend and a fade on the same cut", shot.id));
        }
        let start = t;
        let end = t + shot.duration;
        let clip_start = (start - blend).max(0.0);
        let space = if shot.subject.is_some() { "subject" } else { "world" };
        let keys = keyframes::planned(shot, start, clip_start, end)?;
        let look_forward = shot.camera == CameraPreset::OverShoulder && shot.look_at.is_none();
        shots.push(ShotPlan {
            id: shot.id.clone(),
            index: i,
            start: round3(start),
            end: round3(end),
            clip_start: round3(clip_start),
            blend_in: round3(blend),
            camera: CameraPlan {
                preset: shot.camera,
                fov: shot.fov.unwrap_or(shot.camera.default_fov()),
                space: space.into(),
                subject: shot.subject.clone(),
                look_at: shot.look_at.clone(),
                look_height: shot.camera.look_height(),
                look_forward,
                follow: shot.camera == CameraPreset::Tracking,
                keys,
            },
            camera_interpolation: shot.camera_interpolation,
            description: shot.description.clone(),
        });
        t = end;
    }
    let total = round3(t);
    let fade = fade_keys(s, &shots, total)?;

    let mut audio = vec![];
    let mut animations = vec![];
    let mut signals = vec![];
    let mut cut = 0.0;
    for (shot, p) in s.shots.iter().zip(&shots) {
        let at_time = |offset| cue_tick(cut, shot.duration, offset) as f64 / 1000.;
        for d in &shot.dialogue {
            let at = at_time(d.at);
            if let Some(a) = &d.audio {
                audio.push(AudioPlan { time: at, path: a.clone(), line: d.line.clone(), shot: p.id.clone() });
            }
            signals.push(SignalPlan { time: at, name: format!("Line.{}", d.line), kind: "line".into(), target: None, trigger: None, shot: p.id.clone() });
        }
        for a in &shot.animations {
            animations.push(AnimPlan { time: at_time(a.at), target: a.target.clone(), clip: a.clip.clone(), duration: a.duration, shot: p.id.clone() });
        }
        for sg in &shot.signals {
            signals.push(SignalPlan { time: at_time(sg.at), name: sg.name.clone(), kind: "signal".into(), target: None, trigger: None, shot: p.id.clone() });
        }
        for tr in &shot.triggers {
            let n: String = format!("{}.{}", leaf(&tr.target), tr.trigger).chars().map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') { c } else { '_' }).collect();
            signals.push(SignalPlan { time: at_time(tr.at), name: n, kind: "trigger".into(), target: Some(tr.target.clone()), trigger: Some(tr.trigger.clone()), shot: p.id.clone() });
        }
        cut += shot.duration;
    }
    audio.sort_by(|a, b| a.time.total_cmp(&b.time));
    animations.sort_by(|a, b| a.time.total_cmp(&b.time));
    signals.sort_by(|a, b| a.time.total_cmp(&b.time).then(a.name.cmp(&b.name)));
    let asset_dir = format!("{ASSETS_ROOT}/{name}");
    Ok(CutscenePlan {
        version: PLAN_VERSION,
        title: if s.title.is_empty() { name.clone() } else { s.title.clone() },
        scene: s.scene.clone(),
        duration: total,
        letterbox: s.letterbox,
        timeline_path: format!("{asset_dir}/{name}.playable"),
        signals_dir: format!("{asset_dir}/Signals"),
        root_name: format!("Cutscene_{name}"),
        asset_dir,
        name,
        shots,
        fade_keys: fade,
        audio,
        animations,
        signals,
        warnings,
    })
}

/// Contact-sheet sample times: the middle of every shot (`count == 0`), else `count` evenly
/// spaced frames. Returned with the shot id each falls in.
pub fn preview_times(p: &CutscenePlan, count: usize) -> Vec<(f64, String)> {
    let shot_at = |t: f64| p.shots.iter().rev().find(|s| s.start <= t + 1e-9).map(|s| s.id.clone()).unwrap_or_default();
    if count == 0 {
        return p.shots.iter().map(|s| (round3((s.start + s.end) / 2.0), s.id.clone())).collect();
    }
    let n = count.min(64);
    (0..n)
        .map(|i| {
            let t = round3((i as f64 + 0.5) * p.duration / n as f64);
            (t, shot_at(t))
        })
        .collect()
}

/// Storyboard prompt for one shot (style hints are appended by the image tool).
pub fn storyboard_prompt(s: &CutsceneScript, shot: &Shot) -> String {
    let mut out = format!("Storyboard frame for a game cutscene: {}", shot.camera.shot_words());
    if let Some(subj) = &shot.subject {
        out.push_str(&format!(" of {}", leaf(subj).replace(['_', '-'], " ")));
    }
    if let Some(l) = &shot.look_at {
        out.push_str(&format!(", looking towards {}", leaf(l).replace(['_', '-'], " ")));
    }
    out.push('.');
    if !shot.description.trim().is_empty() {
        out.push(' ');
        out.push_str(shot.description.trim());
        if !out.ends_with('.') {
            out.push('.');
        }
    }
    if let Some(d) = shot.dialogue.iter().find_map(|d| d.text.as_deref().map(|t| (d.speaker.as_deref(), t))) {
        out.push_str(&format!(" {} says: \"{}\".", d.0.unwrap_or("A character"), d.1.chars().take(160).collect::<String>()));
    }
    if !s.title.is_empty() {
        out.push_str(&format!(" Scene: {}.", s.title));
    }
    out.push_str(" Cinematic film still, 16:9 composition, no text or captions.");
    out
}

// ------------------------------------------------------------------ files

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ScriptEntry {
    pub name: String,
    /// Project-relative script path.
    pub path: String,
    pub script: Option<CutsceneScript>,
    /// Parse error or validation problems.
    pub problems: Vec<String>,
    pub duration_s: f64,
}

pub fn script_rel(name: &str) -> String {
    format!("{SCRIPTS_DIR}/{name}.toml")
}

/// Default storyboard image for a shot.
pub fn storyboard_rel(name: &str, shot: &str) -> String {
    format!("{SCRIPTS_DIR}/{name}/storyboard/{shot}.png")
}

/// Every script under `Design/cutscenes/`, sorted by name.
pub fn list(root: &Path) -> Vec<ScriptEntry> {
    let dir = root.join(SCRIPTS_DIR);
    let Ok(rd) = std::fs::read_dir(&dir) else { return vec![] };
    let mut out = vec![];
    for e in rd.flatten() {
        let p = e.path();
        let fname = e.file_name().to_string_lossy().into_owned();
        let Some(stem) = fname.strip_suffix(".toml").or_else(|| fname.strip_suffix(".md")) else { continue };
        if !p.is_file() || stem.starts_with('.') {
            continue;
        }
        out.push(load_entry(root, &format!("{SCRIPTS_DIR}/{fname}"), stem));
    }
    out.sort_by(|a, b| a.name.cmp(&b.name).then(a.path.cmp(&b.path)));
    out
}

fn load_entry(root: &Path, rel: &str, stem: &str) -> ScriptEntry {
    match std::fs::read_to_string(root.join(rel)).map_err(anyhow::Error::from).and_then(|t| parse(&t)) {
        Ok(s) => {
            let problems = validate(&s, stem);
            ScriptEntry {
                name: if s.name.is_empty() { stem.to_owned() } else { s.name.clone() },
                path: rel.to_owned(),
                duration_s: s.shots.iter().map(|x| x.duration).sum(),
                script: Some(s),
                problems,
            }
        }
        Err(e) => ScriptEntry { name: stem.to_owned(), path: rel.to_owned(), script: None, problems: vec![format!("{e:#}")], duration_s: 0.0 },
    }
}

/// Find a script by name (file stem or its `name`).
pub fn find(root: &Path, name: &str) -> Result<ScriptEntry> {
    let mut matches = list(root).into_iter().filter(|e|
        e.name == name || Path::new(&e.path).file_stem().is_some_and(|s| s == name));
    let entry = matches.next().with_context(|| format!("no cutscene `{name}` under {SCRIPTS_DIR}/"))?;
    if matches.next().is_some() {
        bail!("Ambiguous cutscene `{name}`. Use a unique script name and file stem.");
    }
    Ok(entry)
}

/// Validate and write `Design/cutscenes/<name>.toml` (returns the project-relative path).
pub fn save(root: &Path, s: &CutsceneScript) -> Result<String> {
    if !valid_name(&s.name) {
        bail!("set name (A–Z a–z 0–9 - _) before saving");
    }
    let errors = validate(s, &s.name);
    if !errors.is_empty() {
        bail!("not saved — {} problem(s):\n- {}", errors.len(), errors.join("\n- "));
    }
    let rel = script_rel(&s.name);
    let abs = root.join(&rel);
    std::fs::create_dir_all(abs.parent().context("script dir")?)?;
    let header = "# Cutscene script (MAGS, docs/cutscenes.md). Build it in the studio's Cutscenes tab or with cutscene_build.\n";
    std::fs::write(&abs, format!("{header}{}", to_toml(s)?))?;
    Ok(rel)
}

/// Project paths a build writes (for the merge gate / post-turn sweep).
pub fn written_paths(p: &CutscenePlan, scene: Option<&str>) -> Vec<String> {
    let mut v = vec![p.timeline_path.clone(), format!("{}/x.signal", p.signals_dir)];
    if let Some(s) = scene.or(p.scene.as_deref()) {
        v.push(s.to_owned());
    }
    v
}

// ------------------------------------------------------------------ studio actions

fn bridge_for(s: &Studio) -> UnityBridge {
    let cfg = s.config();
    let mut b = UnityBridge::new(&s.paths.root, cfg.unity.editor_path.clone());
    b.eval_cli = cfg.unity.eval_cli.clone();
    b
}

impl Studio {
    pub fn cutscenes(&self) -> Vec<ScriptEntry> {
        list(&self.paths.root)
    }

    /// Build a cutscene from its script in your project's open Editor.
    pub async fn cutscene_build(&self, name: &str) -> Result<Value> {
        let reviewed = ReviewedCutscene::named(&self.paths.root, name)?;
        self.cutscene_build_reviewed(&reviewed, || Ok(())).await
    }

    /// Build only the plan from the artist's exact source revision. The owner
    /// check also runs on the publishing side of any asynchronous bridge wait.
    pub async fn cutscene_build_reviewed(
        &self, reviewed: &ReviewedCutscene, owner: impl FnOnce() -> Result<()> + Send,
    ) -> Result<Value> {
        let plan = reviewed.plan();
        let bridge = bridge_for(self);
        if !bridge.is_online() {
            bail!("open the project in Unity first — the cutscene is built in the Editor");
        }
        if plan.shots.iter().any(|shot| shot.camera_interpolation != CameraInterpolation::Auto) {
            bridge.require_camera_interpolation()?;
        }
        let opts = CallOptions { timeout: Duration::from_secs(180), role: "studio".into(), allow_batch: false };
        let r = bridge.call_live_checked("cutscene_build", reviewed.build_args()?, &opts,
            || reviewed.check_dispatch(&self.paths.root, owner)).await?.into_result()?;
        self.log(
            Level::Info,
            "cutscene",
            format!(
                "built {} — {:.1} s, {} shot(s), cameras: {}{}",
                plan.timeline_path,
                plan.duration,
                plan.shots.len(),
                r["cameraMode"].as_str().unwrap_or("?"),
                r["warnings"].as_array().filter(|w| !w.is_empty()).map(|w| format!(" — {} warning(s)", w.len())).unwrap_or_default()
            ),
        );
        Ok(r)
    }

    /// Render contact-sheet frames of a built cutscene (Edit Mode scrub). Returns the bridge
    /// result (`frames: [{t, shot, path}]`) plus the plan's sample times.
    pub async fn cutscene_preview(&self, name: &str, count: usize, width: u32, height: u32) -> Result<Value> {
        let reviewed = ReviewedCutscene::named(&self.paths.root, name)?;
        self.cutscene_preview_reviewed(&reviewed, count, width, height, || Ok(())).await
    }

    /// Sample only the matching saved plan, using the same dispatch gate as Build.
    pub async fn cutscene_preview_reviewed(
        &self, reviewed: &ReviewedCutscene, count: usize, width: u32, height: u32,
        owner: impl FnOnce() -> Result<()> + Send,
    ) -> Result<Value> {
        let bridge = bridge_for(self);
        if !bridge.is_online() {
            bail!("open the project in Unity first — previews render in the Editor");
        }
        let opts = CallOptions { timeout: Duration::from_secs(180), role: "studio".into(), allow_batch: false };
        let args = reviewed.preview_args(count, width, height)?;
        bridge.call_live_checked("cutscene_preview", args, &opts,
            || reviewed.check_dispatch(&self.paths.root, owner)).await?.into_result()
    }
}

/// Where the studio keeps a cutscene's contact sheet (local, git-ignored).
pub fn contact_sheet_path(root: &Path, name: &str) -> PathBuf {
    root.join(".gamedev-studio").join("cutscenes").join(name).join("contact-sheet.png")
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCRIPT: &str = r#"
name = "intro"
title = "The Gate Opens"
letterbox = 0.12
fade_in = 1.0
fade_out = 1.5
default_blend = 0.5

[[shot]]
id = "establish"
duration = 4.0
camera = "wide"
subject = "Environment/Gate"
description = "Ruined gate at dawn"

[[shot]]
id = "hero"
duration = 3.0
camera = "close"
subject = "Characters/Hero"
blend = 1.0
dialogue = [{ line = "hero_intro_01", audio = "Assets/_Project/Audio/Voice/hero_intro_01.wav", at = 0.3, speaker = "Hero", text = "It's open." }]
animations = [{ target = "Characters/Hero", clip = "Assets/_Project/Art/Animations/Hero_Look.anim", at = 0.0 }]
triggers = [{ target = "Environment/Gate", trigger = "Open", at = 2.5 }]
signals = [{ name = "GateOpen", at = 2.5 }]

[[shot]]
id = "circle"
duration = 6.0
camera = "orbit"
subject = "Characters/Hero"
orbit_degrees = 180
fade_out = 0.0
"#;

    fn script() -> CutsceneScript {
        parse(SCRIPT).unwrap()
    }

    #[test]
    fn all_cue_lanes_share_the_unrounded_cut_and_reach_the_published_end() {
        for (a, b, expected_end) in [(4.0006, 3.0006, 7.001), (4.0004, 3.0004, 7.001)] {
            let mut s = script();
            s.shots[0].duration = a;
            s.shots[1].duration = b;
            for offset in [0., 1.0006, b, b + 0.5e-9] {
                let shot = &mut s.shots[1];
                shot.dialogue[0].at = offset;
                shot.animations[0].at = offset;
                shot.triggers[0].at = offset;
                shot.signals[0].at = offset;
                let p = plan(&s, "intro").unwrap();
                let expected = if offset >= b { expected_end } else { round3(a + offset) };
                assert_eq!(p.shots[1].end, expected_end);
                assert_eq!(cue_time(&s, 1, offset).unwrap(), expected);
                assert_eq!(p.audio[0].time, expected);
                assert_eq!(p.animations[0].time, expected);
                assert_eq!(p.signals.len(), 3);
                assert!(p.signals.iter().all(|cue| cue.time == expected));
            }
            assert!(cue_time(&s, 1, b + 0.1).is_err());
            assert!(cue_time(&s, 1, f64::NAN).is_err());
            assert!(cue_time(&s, 99, 0.).is_err());
        }
    }

    #[test]
    fn same_trigger_cannot_fire_on_one_timeline_tick_across_two_shots() {
        let mut s = script();
        let mut previous = s.shots[1].triggers[0].clone();
        s.shots[1].triggers[0].at = 0.;
        previous.at = 3.9996;
        s.shots[0].triggers.push(previous);
        assert!(plan(&s, "intro").unwrap_err().to_string().contains("already fires at 4.000 s"));
        s.shots[0].triggers[0].at = 3.999;
        assert!(plan(&s, "intro").is_ok());
        s.shots[0].triggers[0].at = 4.;
        s.shots[0].triggers[0].trigger = "Close".into();
        assert!(plan(&s, "intro").is_ok());
        s.shots[0].triggers[0].trigger = "Open".into();
        s.shots[0].triggers[0].target = "Environment/Door".into();
        assert!(plan(&s, "intro").is_ok());
    }

    #[test]
    fn parses_toml_and_markdown() {
        let s = script();
        assert_eq!(s.name, "intro");
        assert_eq!(s.shots.len(), 3);
        assert_eq!(s.shots[1].camera, CameraPreset::Close);
        assert_eq!(s.shots[2].camera, CameraPreset::Orbit);
        assert_eq!(s.shots[1].dialogue[0].audio.as_deref(), Some("Assets/_Project/Audio/Voice/hero_intro_01.wav"));
        let md = format!("# Intro cutscene\n\nNotes for the director.\n\n```toml\n{SCRIPT}\n```\n\nMore notes.\n");
        assert_eq!(parse(&md).unwrap(), s);
        // unknown keys are typos, not silently ignored
        assert!(parse("[[shot]]\nid = \"a\"\nduraton = 2\n").is_err());
        assert!(parse("[[shot]]\nid = \"a\"\ncamera = \"helicopter\"\n").is_err());
        assert!(validate(&s, "x").is_empty(), "{:?}", validate(&s, "x"));
    }

    #[test]
    fn validation_reports_every_problem() {
        let mut s = script();
        s.name = "bad name".into();
        s.letterbox = 0.5;
        s.shots[0].id = "hero".into(); // duplicate of shot 2
        s.shots[1].blend = Some(4.0); // longer than this shot (3 s)
        s.shots[1].dialogue[0].at = 9.0;
        s.shots[1].dialogue[0].audio = Some("Assets/voice.txt".into());
        s.shots[1].animations[0].clip = "Assets/Models/Hero.fbx".into();
        s.shots[2].subject = None;
        s.shots[2].fov = Some(200.0);
        let e = validate(&s, "x");
        let has = |needle: &str| e.iter().any(|m| m.contains(needle));
        assert!(has("name `bad name`"));
        assert!(has("letterbox"));
        assert!(has("duplicate id"));
        assert!(has("blend 4.00 s must be shorter"));
        assert!(has("outside the shot"));
        assert!(has("must end with .wav"));
        assert!(has("needs #ClipName"));
        assert!(has("set subject"));
        assert!(has("fov must be"));
        assert!(plan(&s, "x").is_err());
        // a world-space shot needs something to look at
        let mut w = script();
        w.shots[0].subject = None;
        w.shots[0].position = Some([0.0, 10.0, -20.0]);
        assert!(validate(&w, "x").iter().any(|m| m.contains("needs look_at")));
        w.shots[0].look_at = Some("Environment/Gate".into());
        assert!(validate(&w, "x").is_empty());
        // traversal / absolute paths are rejected
        let mut t = script();
        t.shots[0].subject = Some("../Secret".into());
        t.shots[1].dialogue[0].audio = Some("Assets/../ProjectSettings/x.wav".into());
        let e = validate(&t, "x");
        assert!(e.iter().any(|m| m.contains("not a hierarchy path")) && e.iter().any(|m| m.contains("under Assets/")));
    }

    #[test]
    fn plan_places_cuts_blends_and_tracks() {
        let p = plan(&script(), "intro").unwrap();
        assert_eq!(p.duration, 13.0);
        assert_eq!(p.timeline_path, "Assets/_Project/Cutscenes/intro/intro.playable");
        assert_eq!(p.root_name, "Cutscene_intro");
        let [a, b, c] = [&p.shots[0], &p.shots[1], &p.shots[2]];
        assert_eq!((a.start, a.end, a.clip_start, a.blend_in), (0.0, 4.0, 0.0, 0.0));
        // explicit 1 s blend overlaps the previous shot's tail
        assert_eq!((b.start, b.end, b.clip_start, b.blend_in), (4.0, 7.0, 3.0, 1.0));
        // default_blend 0.5 applies when the shot sets none
        assert_eq!((c.start, c.end, c.clip_start, c.blend_in), (7.0, 13.0, 6.5, 0.5));
        // static preset: two equal keys spanning the clip (blend included)
        assert_eq!(b.camera.keys.len(), 2);
        assert_eq!(b.camera.keys[1].t, 4.0);
        assert_eq!(b.camera.keys[0].offset, CameraPreset::Close.default_offset());
        assert_eq!(b.camera.fov, 30.0);
        assert_eq!(b.camera.space, "subject");
        // dialogue → audio clip + Line signal at shot start + at
        assert_eq!(p.audio, vec![AudioPlan { time: 4.3, path: "Assets/_Project/Audio/Voice/hero_intro_01.wav".into(), line: "hero_intro_01".into(), shot: "hero".into() }]);
        let names: Vec<_> = p.signals.iter().map(|s| (s.time, s.name.as_str(), s.kind.as_str())).collect();
        assert_eq!(names, vec![(4.3, "Line.hero_intro_01", "line"), (6.5, "Gate.Open", "trigger"), (6.5, "GateOpen", "signal")]);
        assert_eq!(p.signals[1].target.as_deref(), Some("Environment/Gate"));
        assert_eq!(p.animations[0].time, 4.0);
        // fades: in over the first second, out over the last 1.5 s
        assert_eq!(p.fade_keys, vec![[0.0, 1.0], [1.0, 0.0], [11.5, 0.0], [13.0, 1.0]]);
        // the plan serialises to the camelCase JSON the bridge reads
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["shots"][1]["clipStart"], 3.0);
        assert_eq!(v["shots"][2]["camera"]["preset"], "orbit");
        assert_eq!(v["fadeKeys"][1][0], 1.0);
    }

    #[test]
    fn moving_presets_have_key_frames() {
        // orbit 180° from the front: radius 5, keys ≤ 30° apart, ends behind the subject
        let p = plan(&script(), "intro").unwrap();
        let orbit = &p.shots[2].camera;
        assert_eq!(orbit.keys.len(), 7);
        assert_eq!(orbit.keys[0].offset, [0.0, 2.0, 5.0]);
        let last = orbit.keys.last().unwrap();
        assert_eq!(last.t, 6.5);
        assert!((last.offset[2] + 5.0).abs() < 1e-3 && last.offset[0].abs() < 1e-3, "{:?}", last.offset);
        for k in &orbit.keys {
            let r = (k.offset[0].powi(2) + k.offset[2].powi(2)).sqrt();
            assert!((r - 5.0).abs() < 1e-2, "stays on the circle: {r}");
        }
        // dolly-in ends at 40 % of the distance
        let keys = camera_keys(CameraPreset::DollyIn, None, None, 3.0);
        assert_eq!(keys[1].offset, [0.0, 1.6, 2.4]);
        // over-shoulder without look_at aims ahead of the subject; tracking follows
        let mut s = script();
        s.shots[0].camera = CameraPreset::OverShoulder;
        s.shots[1].camera = CameraPreset::Tracking;
        let p = plan(&s, "intro").unwrap();
        assert!(p.shots[0].camera.look_forward && !p.shots[0].camera.follow);
        assert!(p.shots[1].camera.follow);
        // world-space shot keeps its position
        let mut w = script();
        w.shots[0].subject = None;
        w.shots[0].position = Some([1.0, 2.0, 3.0]);
        w.shots[0].look_at = Some("Environment/Gate".into());
        let p = plan(&w, "intro").unwrap();
        assert_eq!(p.shots[0].camera.space, "world");
        assert_eq!(p.shots[0].camera.keys[0].offset, [1.0, 2.0, 3.0]);
    }

    #[test]
    fn fades_merge_and_reject_overlaps() {
        let mut s = script();
        // dip to black between shot 1 and 2 (no blend on that cut)
        s.shots[1].blend = Some(0.0);
        s.shots[0].fade_out = 0.5;
        s.shots[1].fade_in = 0.5;
        let p = plan(&s, "intro").unwrap();
        assert_eq!(p.fade_keys, vec![[0.0, 1.0], [1.0, 0.0], [3.5, 0.0], [4.0, 1.0], [4.5, 0.0], [11.5, 0.0], [13.0, 1.0]]);
        // a shot fade that overlaps the script fade-in fails
        let mut o = script();
        o.shots[0].fade_out = 3.5;
        assert!(plan(&o, "intro").unwrap_err().to_string().contains("fades overlap"));
        // no fades → no fade track
        let mut n = script();
        n.fade_in = 0.0;
        n.fade_out = 0.0;
        assert!(plan(&n, "intro").unwrap().fade_keys.is_empty());
        // a single late fade starts from a clear screen and cuts back to clear
        let mut l = n.clone();
        l.shots[0].fade_out = 1.0;
        assert_eq!(plan(&l, "intro").unwrap().fade_keys, vec![[0.0, 0.0], [3.0, 0.0], [4.0, 1.0], [4.001, 0.0]]);
        // a fade-in after a hard cut cuts to black first
        let mut f = n.clone();
        f.shots[1].blend = Some(0.0);
        f.shots[1].fade_in = 0.5;
        assert_eq!(plan(&f, "intro").unwrap().fade_keys, vec![[0.0, 0.0], [4.0, 0.0], [4.001, 1.0], [4.5, 0.0]]);
    }

    #[test]
    fn preview_times_cover_shots() {
        let p = plan(&script(), "intro").unwrap();
        assert_eq!(preview_times(&p, 0), vec![(2.0, "establish".to_string()), (5.5, "hero".to_string()), (10.0, "circle".to_string())]);
        let t = preview_times(&p, 4);
        assert_eq!(t.iter().map(|x| x.0).collect::<Vec<_>>(), vec![1.625, 4.875, 8.125, 11.375]);
        assert_eq!(t.iter().map(|x| x.1.as_str()).collect::<Vec<_>>(), vec!["establish", "hero", "circle", "circle"]);
    }

    #[test]
    fn storyboard_prompt_and_files() {
        let s = script();
        let pr = storyboard_prompt(&s, &s.shots[1]);
        assert!(pr.contains("close-up") && pr.contains("Hero") && pr.contains("It's open.") && pr.contains("The Gate Opens"), "{pr}");
        let d = tempfile::tempdir().unwrap();
        assert!(list(d.path()).is_empty());
        let rel = save(d.path(), &s).unwrap();
        assert_eq!(rel, "Design/cutscenes/intro.toml");
        std::fs::write(d.path().join("Design/cutscenes/broken.toml"), "[[shot]]\nid = 3\n").unwrap();
        let l = list(d.path());
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].name, "broken");
        assert!(l[0].script.is_none() && !l[0].problems.is_empty());
        assert_eq!(l[1].script.as_ref().unwrap(), &s, "save → load round-trips");
        assert_eq!(l[1].duration_s, 13.0);
        assert!(find(d.path(), "intro").is_ok() && find(d.path(), "nope").is_err());
        let mut bad = s.clone();
        bad.shots.clear();
        assert!(save(d.path(), &bad).is_err());
        assert_eq!(storyboard_rel("intro", "hero"), "Design/cutscenes/intro/storyboard/hero.png");
        let p = plan(&s, "intro").unwrap();
        assert_eq!(written_paths(&p, Some("Assets/_Project/Scenes/Main.unity")), vec!["Assets/_Project/Cutscenes/intro/intro.playable", "Assets/_Project/Cutscenes/intro/Signals/x.signal", "Assets/_Project/Scenes/Main.unity"]);
    }
}
