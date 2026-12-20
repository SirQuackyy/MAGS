//! Gameplay camera designer (com.studio.agentbridge 0.9.0).
//!
//! A camera *set* lives in `Design/cameras/<name>.toml`: one or more **rigs** (one per gameplay
//! state — explore, combat, aim, boss, a cutscene hand-off …) plus the **blends** between them.
//! Every decision (kind defaults, offsets from pitch/yaw, which Cinemachine components each kind
//! needs, blend tables) is made here in a [`RigPlan`]; the bridge (`camera_rig_build`) only
//! executes it — with Cinemachine 3 (`Unity.Cinemachine`), Cinemachine 2.x (`Cinemachine`, Unity
//! 2022.3 projects that have not upgraded) or, without Cinemachine, the `cameras` starter kit's
//! `StudioCameraRig` components. Gameplay switches states with
//! `StudioCameraDirector.SetState("combat")` in every mode.
//!
//! ```toml
//! name = "player"
//! default_state = "explore"
//! default_blend = 0.5
//! shake = "feel"            # none | feel (adds the feel kit's CameraShake to the main camera)
//!
//! [[rig]]
//! id = "explore"
//! kind = "third-person"     # third-person first-person top-down isometric side-scroller lock-on aim cinematic
//! follow = "Player"
//! distance = 4.5
//! shoulder_offset = [0.6, 0.2, 0.0]
//! noise = "handheld"
//!
//! [[transition]]
//! from = "*"
//! to = "aim"
//! blend = 0.15
//! style = "ease-in-out"
//! ```

use crate::events::Level;
use crate::unity::{CallOptions, UnityBridge};
use crate::engine::Studio;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::BTreeSet;
use std::path::Path;
use std::time::Duration;

/// Folder of camera sets (project-relative).
pub const RIGS_DIR: &str = "Design/cameras";
/// Starter kit with `StudioCameraRig` / `StudioCameraDirector` (needed in every mode).
pub const KIT_ID: &str = "cameras";
/// Plan format the bridge understands.
pub const PLAN_VERSION: u32 = 1;

/// Unity's "true isometric" pitch: atan(1/√2) = asin(tan 30°).
pub const ISO_PITCH: f32 = 35.264;

// ------------------------------------------------------------------ spec

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Hash, PartialOrd, Ord)]
#[serde(rename_all = "kebab-case")]
pub enum RigKind {
    ThirdPerson,
    FirstPerson,
    TopDown,
    Isometric,
    SideScroller,
    LockOn,
    Aim,
    Cinematic,
}

impl RigKind {
    pub const ALL: [RigKind; 8] = [
        RigKind::ThirdPerson,
        RigKind::FirstPerson,
        RigKind::TopDown,
        RigKind::Isometric,
        RigKind::SideScroller,
        RigKind::LockOn,
        RigKind::Aim,
        RigKind::Cinematic,
    ];

    pub fn name(self) -> &'static str {
        match self {
            RigKind::ThirdPerson => "third-person",
            RigKind::FirstPerson => "first-person",
            RigKind::TopDown => "top-down",
            RigKind::Isometric => "isometric",
            RigKind::SideScroller => "side-scroller",
            RigKind::LockOn => "lock-on",
            RigKind::Aim => "aim",
            RigKind::Cinematic => "cinematic",
        }
    }

    /// One line for pickers and tooltips.
    pub fn blurb(self) -> &'static str {
        match self {
            RigKind::ThirdPerson => "over-the-shoulder follow camera with collision avoidance (orbit = true: free orbit around the player)",
            RigKind::FirstPerson => "camera locked to the head, mouse/stick look",
            RigKind::TopDown => "fixed-angle camera high above the player (twin-stick, ARPG)",
            RigKind::Isometric => "orthographic 45°/35° camera (management, cozy, tactics)",
            RigKind::SideScroller => "2D follow with dead zone, look-ahead and level bounds",
            RigKind::LockOn => "frames the player and one or more targets together (boss fights, lock-on)",
            RigKind::Aim => "tight shoulder camera with a narrow field of view for aiming",
            RigKind::Cinematic => "hands the screen to a cutscene (Design/cutscenes) and returns afterwards",
        }
    }

    pub fn parse(s: &str) -> Option<RigKind> {
        let n = s.trim().to_ascii_lowercase().replace(['_', ' '], "-");
        RigKind::ALL.into_iter().find(|k| k.name() == n).or(match n.as_str() {
            "third" | "tps" | "shoulder" | "follow" => Some(RigKind::ThirdPerson),
            "first" | "fps" => Some(RigKind::FirstPerson),
            "topdown" | "twin-stick" => Some(RigKind::TopDown),
            "iso" => Some(RigKind::Isometric),
            "2d" | "platformer" | "sidescroller" | "side" => Some(RigKind::SideScroller),
            "lockon" | "target-group" | "group" => Some(RigKind::LockOn),
            "cutscene" => Some(RigKind::Cinematic),
            _ => None,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum BlendStyle {
    Cut,
    #[default]
    EaseInOut,
    EaseIn,
    EaseOut,
    Linear,
}

impl BlendStyle {
    pub fn name(self) -> &'static str {
        match self {
            BlendStyle::Cut => "cut",
            BlendStyle::EaseInOut => "ease-in-out",
            BlendStyle::EaseIn => "ease-in",
            BlendStyle::EaseOut => "ease-out",
            BlendStyle::Linear => "linear",
        }
    }

    /// Normalized blend weight 0..1 at normalized time `t` (what the fallback director and the
    /// diagrams use; Cinemachine's own curves are close to these).
    pub fn weight(self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        match self {
            BlendStyle::Cut => 1.0,
            BlendStyle::Linear => t,
            BlendStyle::EaseIn => t * t,
            BlendStyle::EaseOut => 1.0 - (1.0 - t) * (1.0 - t),
            BlendStyle::EaseInOut => t * t * (3.0 - 2.0 * t),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum NoiseProfile {
    #[default]
    None,
    /// Subtle handheld sway (Cinemachine `Handheld_normal_mild`).
    Handheld,
    /// Strong handheld shake (Cinemachine `Handheld_normal_strong`).
    Strong,
}

impl NoiseProfile {
    pub fn name(self) -> &'static str {
        match self {
            NoiseProfile::None => "none",
            NoiseProfile::Handheld => "handheld",
            NoiseProfile::Strong => "strong",
        }
    }

    /// Cinemachine preset asset (same path in Cinemachine 2.x and 3.x).
    pub fn preset_asset(self) -> Option<&'static str> {
        match self {
            NoiseProfile::None => None,
            NoiseProfile::Handheld => Some("Packages/com.unity.cinemachine/Presets/Noise/Handheld_normal_mild.asset"),
            NoiseProfile::Strong => Some("Packages/com.unity.cinemachine/Presets/Noise/Handheld_normal_strong.asset"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ShakeMode {
    #[default]
    None,
    /// The `feel` starter kit's trauma-based `CameraShake` on the main camera (it runs after the
    /// Cinemachine brain, so hits shake on top of every rig).
    Feel,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bounds2 {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

impl Bounds2 {
    pub fn size(&self) -> [f32; 2] {
        [self.max[0] - self.min[0], self.max[1] - self.min[1]]
    }
}

/// One camera rig (= one gameplay camera state). Kind-specific fields are optional; missing
/// values come from [`RigKind`] defaults (see [`resolve`]).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
#[serde(deny_unknown_fields)]
pub struct RigSpec {
    pub id: String,
    pub kind: Option<RigKind>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Hierarchy path of the tracked object (player, head for first-person).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub follow: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look_at: Option<String>,
    /// lock-on: the other objects to frame together with `follow`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub targets: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fov: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub orthographic: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ortho_size: Option<f32>,
    /// Camera distance from the target (third-person, aim, isometric, side-scroller z, lock-on).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub distance: Option<f32>,
    /// top-down / lock-on: camera height above the target.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub height: Option<f32>,
    /// Degrees down from the horizon (top-down, isometric).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pitch: Option<f32>,
    /// Degrees around the up axis (top-down, isometric).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub yaw: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shoulder_offset: Option<[f32; 3]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vertical_arm: Option<f32>,
    /// -1 left shoulder … 1 right shoulder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_side: Option<f32>,
    /// third-person: free orbit (mouse/stick) instead of a fixed shoulder camera (Cinemachine 3).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub orbit: bool,
    /// Position damping per axis (seconds-ish; 0 = locked).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub damping: Option<[f32; 3]>,
    /// Aim (rotation) damping, horizontal / vertical.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aim_damping: Option<[f32; 2]>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collision: Option<bool>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub collision_radius: Option<f32>,
    /// side-scroller: screen fraction (width, height) where the target moves freely.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dead_zone: Option<[f32; 2]>,
    /// side-scroller: screen fraction where the camera catches up gently (≥ dead zone).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub soft_zone: Option<[f32; 2]>,
    /// Where the target sits on screen (0..1, 0.5 = centre).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_position: Option<[f32; 2]>,
    /// Seconds of motion to look ahead (0..1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look_ahead: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub look_ahead_smoothing: Option<f32>,
    /// side-scroller: world rectangle the camera view stays inside (x, y).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bounds: Option<Bounds2>,
    /// lock-on: fraction of the screen the group fills (0.8 = 80 %).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub framing_size: Option<f32>,
    #[serde(default, skip_serializing_if = "is_default_noise")]
    pub noise: NoiseProfile,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noise_amplitude: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub noise_frequency: Option<f32>,
    /// cinematic: cutscene name (Design/cutscenes/<name>.toml, built as `Cutscene_<name>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cutscene: Option<String>,
    /// cinematic: state to return to when the cutscene ends (default: the set's default state).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub return_to: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub priority: Option<i32>,
}

fn is_default_noise(n: &NoiseProfile) -> bool {
    *n == NoiseProfile::None
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Transition {
    /// Rig id or `*` (any).
    pub from: String,
    pub to: String,
    pub blend: f32,
    #[serde(default)]
    pub style: BlendStyle,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CameraSet {
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_state: Option<String>,
    #[serde(default = "default_blend")]
    pub default_blend: f32,
    #[serde(default)]
    pub default_style: BlendStyle,
    #[serde(default)]
    pub shake: ShakeMode,
    /// Screen aspect used for diagrams and the bounds check (16:9 default).
    #[serde(default = "default_aspect")]
    pub aspect: f32,
    #[serde(default, rename = "rig")]
    pub rigs: Vec<RigSpec>,
    #[serde(default, rename = "transition", skip_serializing_if = "Vec::is_empty")]
    pub transitions: Vec<Transition>,
}

fn default_blend() -> f32 {
    0.5
}

fn default_aspect() -> f32 {
    16.0 / 9.0
}

impl Default for CameraSet {
    fn default() -> Self {
        CameraSet {
            name: String::new(),
            title: String::new(),
            default_state: None,
            default_blend: default_blend(),
            default_style: BlendStyle::EaseInOut,
            shake: ShakeMode::None,
            aspect: default_aspect(),
            rigs: vec![],
            transitions: vec![],
        }
    }
}

impl CameraSet {
    pub fn rig(&self, id: &str) -> Option<&RigSpec> {
        self.rigs.iter().find(|r| r.id == id)
    }

    /// The state the director starts in (explicit, else the first rig).
    pub fn start_state(&self) -> Option<String> {
        self.default_state.clone().or_else(|| self.rigs.first().map(|r| r.id.clone()))
    }
}

pub fn parse(text: &str) -> Result<CameraSet> {
    toml::from_str(text).map_err(|e| anyhow::anyhow!("{e}"))
}

pub fn to_toml(s: &CameraSet) -> Result<String> {
    Ok(toml::to_string_pretty(s)?)
}

pub fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

// ------------------------------------------------------------------ resolved settings

/// Every value a rig needs, with kind defaults applied (sent to the bridge; also shown in the UI).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RigSettings {
    pub fov: f32,
    pub orthographic: bool,
    pub ortho_size: f32,
    pub distance: f32,
    pub height: f32,
    pub pitch: f32,
    pub yaw: f32,
    pub shoulder_offset: [f32; 3],
    pub vertical_arm: f32,
    pub camera_side: f32,
    pub orbit: bool,
    pub damping: [f32; 3],
    pub aim_damping: [f32; 2],
    pub collision: bool,
    pub collision_radius: f32,
    pub dead_zone: [f32; 2],
    pub soft_zone: [f32; 2],
    pub screen_position: [f32; 2],
    pub look_ahead: f32,
    pub look_ahead_smoothing: f32,
    pub bounds: Option<Bounds2>,
    pub framing_size: f32,
    pub noise: NoiseProfile,
    pub noise_amplitude: f32,
    pub noise_frequency: f32,
}

/// Kind defaults (what a rig gets when the TOML leaves a value out).
pub fn defaults(kind: RigKind) -> RigSettings {
    let mut s = RigSettings {
        fov: 60.0,
        orthographic: false,
        ortho_size: 6.0,
        distance: 4.5,
        height: 1.6,
        pitch: 0.0,
        yaw: 0.0,
        shoulder_offset: [0.6, 0.2, 0.0],
        vertical_arm: 0.4,
        camera_side: 1.0,
        orbit: false,
        damping: [0.1, 0.25, 0.3],
        aim_damping: [0.3, 0.3],
        collision: true,
        collision_radius: 0.2,
        dead_zone: [0.0, 0.0],
        soft_zone: [0.8, 0.8],
        screen_position: [0.5, 0.5],
        look_ahead: 0.0,
        look_ahead_smoothing: 0.0,
        bounds: None,
        framing_size: 0.8,
        noise: NoiseProfile::None,
        noise_amplitude: 1.0,
        noise_frequency: 1.0,
    };
    match kind {
        RigKind::ThirdPerson => {}
        RigKind::Aim => {
            s.fov = 40.0;
            s.distance = 1.8;
            s.shoulder_offset = [0.75, 0.1, 0.0];
            s.vertical_arm = 0.3;
            s.damping = [0.05, 0.1, 0.1];
        }
        RigKind::FirstPerson => {
            s.fov = 75.0;
            s.distance = 0.0;
            s.damping = [0.0, 0.0, 0.0];
            s.collision = false;
            s.shoulder_offset = [0.0, 0.0, 0.0];
        }
        RigKind::TopDown => {
            s.fov = 50.0;
            s.height = 16.0;
            s.pitch = 65.0;
            s.damping = [0.3, 0.3, 0.3];
            s.collision = false;
        }
        RigKind::Isometric => {
            s.fov = 30.0;
            s.orthographic = true;
            s.ortho_size = 7.0;
            s.distance = 20.0;
            s.pitch = ISO_PITCH;
            s.yaw = 45.0;
            s.damping = [0.4, 0.4, 0.4];
            s.collision = false;
        }
        RigKind::SideScroller => {
            s.fov = 50.0;
            s.orthographic = true;
            s.ortho_size = 6.0;
            s.distance = 10.0;
            s.dead_zone = [0.1, 0.2];
            s.soft_zone = [0.6, 0.7];
            s.screen_position = [0.5, 0.55];
            s.look_ahead = 0.3;
            s.look_ahead_smoothing = 4.0;
            s.damping = [0.5, 0.7, 0.0];
            s.collision = false;
        }
        RigKind::LockOn => {
            s.fov = 55.0;
            s.distance = 6.0;
            s.height = 2.0;
            s.damping = [0.2, 0.3, 0.3];
            s.aim_damping = [0.4, 0.4];
            s.framing_size = 0.7;
            s.collision = false;
        }
        RigKind::Cinematic => {
            s.collision = false;
            s.damping = [0.0, 0.0, 0.0];
        }
    }
    s
}

/// Kind defaults overlaid with the rig's own values.
pub fn resolve(r: &RigSpec) -> RigSettings {
    let mut s = defaults(r.kind.unwrap_or(RigKind::ThirdPerson));
    macro_rules! take {
        ($($f:ident),*) => { $( if let Some(v) = r.$f { s.$f = v; } )* };
    }
    take!(fov, orthographic, ortho_size, distance, height, pitch, yaw, shoulder_offset, vertical_arm, camera_side, damping, aim_damping, collision, collision_radius, dead_zone, soft_zone, screen_position, look_ahead, look_ahead_smoothing, framing_size, noise_amplitude, noise_frequency);
    if r.bounds.is_some() {
        s.bounds = r.bounds;
    }
    s.orbit = r.orbit;
    s.noise = r.noise;
    s
}

// ------------------------------------------------------------------ geometry (diagrams + checks)

/// Unit forward vector of a camera pitched `pitch` degrees down and turned `yaw` degrees (Unity
/// axes: x right, y up, z forward).
pub fn forward(pitch_deg: f32, yaw_deg: f32) -> [f32; 3] {
    let (p, y) = (pitch_deg.to_radians(), yaw_deg.to_radians());
    [p.cos() * y.sin(), -p.sin(), p.cos() * y.cos()]
}

/// Follow offset (camera position − target position) for the fixed-angle kinds:
/// top-down places the camera `height` above the target; isometric `distance` back along the view.
pub fn fixed_angle_offset(kind: RigKind, s: &RigSettings) -> Option<[f32; 3]> {
    match kind {
        RigKind::TopDown => {
            let p = s.pitch.clamp(1.0, 90.0).to_radians();
            // distance along the view ray that reaches `height`
            let along = s.height / p.sin();
            let f = forward(s.pitch, s.yaw);
            Some([round3(-f[0] * along), round3(s.height), round3(-f[2] * along)])
        }
        RigKind::Isometric => {
            let f = forward(s.pitch, s.yaw);
            Some([round3(-f[0] * s.distance), round3(-f[1] * s.distance), round3(-f[2] * s.distance)])
        }
        RigKind::SideScroller => Some([0.0, 0.0, -s.distance]),
        RigKind::LockOn => Some([0.0, s.height, -s.distance]),
        _ => None,
    }
}

/// Visible world size (width, height) at `distance` for a perspective `fov` (vertical, degrees)
/// or an orthographic `ortho_size` (half height).
pub fn view_size(s: &RigSettings, aspect: f32) -> [f32; 2] {
    let h = if s.orthographic { 2.0 * s.ortho_size } else { 2.0 * s.distance.max(0.01) * (s.fov.to_radians() / 2.0).tan() };
    [h * aspect, h]
}

/// World size of the dead zone and soft zone (side-scroller diagrams): screen fractions × view.
pub fn zone_world_sizes(s: &RigSettings, aspect: f32) -> ([f32; 2], [f32; 2]) {
    let v = view_size(s, aspect);
    ([s.dead_zone[0] * v[0], s.dead_zone[1] * v[1]], [s.soft_zone[0] * v[0], s.soft_zone[1] * v[1]])
}

/// Where the camera centre can go inside `bounds` (the confiner keeps the whole view inside):
/// the bounds shrunk by half the view size; `None` when the view does not fit (axis too small).
pub fn camera_travel(bounds: &Bounds2, view: [f32; 2]) -> Option<Bounds2> {
    let half = [view[0] / 2.0, view[1] / 2.0];
    let min = [bounds.min[0] + half[0], bounds.min[1] + half[1]];
    let max = [bounds.max[0] - half[0], bounds.max[1] - half[1]];
    if min[0] > max[0] || min[1] > max[1] {
        None
    } else {
        Some(Bounds2 { min, max })
    }
}

fn round3(v: f32) -> f32 {
    (v * 1000.0).round() / 1000.0
}

// ------------------------------------------------------------------ validation

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Issue {
    /// error | warning
    pub level: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rig: Option<String>,
    pub message: String,
}

impl Issue {
    pub(crate) fn err(rig: Option<&str>, m: impl Into<String>) -> Issue {
        Issue { level: "error".into(), rig: rig.map(String::from), message: m.into() }
    }
    pub(crate) fn warn(rig: Option<&str>, m: impl Into<String>) -> Issue {
        Issue { level: "warning".into(), rig: rig.map(String::from), message: m.into() }
    }
    pub fn is_error(&self) -> bool {
        self.level == "error"
    }
}

impl std::fmt::Display for Issue {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match &self.rig {
            Some(r) => write!(f, "{}: {}", r, self.message),
            None => f.write_str(&self.message),
        }
    }
}

pub fn has_errors(v: &[Issue]) -> bool {
    v.iter().any(Issue::is_error)
}

fn in_range(issues: &mut Vec<Issue>, rig: &str, what: &str, v: f32, lo: f32, hi: f32) {
    if !v.is_finite() || v < lo || v > hi {
        issues.push(Issue::err(Some(rig), format!("{what} must be between {lo} and {hi} (got {v})")));
    }
}

/// Plain-language problems; errors block saving/building, warnings are shown.
pub fn validate(set: &CameraSet) -> Vec<Issue> {
    let mut v = vec![];
    if !valid_name(&set.name) {
        v.push(Issue::err(None, "name must be 1–64 characters of A–Z a–z 0–9 - _ (it names the file and the CameraRig_<name> object)"));
    }
    if set.rigs.is_empty() {
        v.push(Issue::err(None, "add at least one [[rig]] (one per camera state: explore, combat, aim …)"));
    }
    if !(0.0..=30.0).contains(&set.default_blend) {
        v.push(Issue::err(None, format!("default_blend must be 0–30 seconds (got {})", set.default_blend)));
    }
    if !(0.3..=5.0).contains(&set.aspect) {
        v.push(Issue::err(None, format!("aspect must be 0.3–5 (got {})", set.aspect)));
    }
    let mut ids = BTreeSet::new();
    for r in &set.rigs {
        if !valid_name(&r.id) {
            v.push(Issue::err(None, format!("rig id `{}` must be 1–64 characters of A–Z a–z 0–9 - _", r.id)));
        } else if !ids.insert(r.id.clone()) {
            v.push(Issue::err(Some(&r.id), "duplicate rig id — every rig needs its own id (it is the state name)"));
        }
    }
    if let Some(d) = &set.default_state {
        if !ids.contains(d) {
            v.push(Issue::err(None, format!("default_state `{d}` is not a rig id ({})", ids.iter().cloned().collect::<Vec<_>>().join(", "))));
        }
    }
    for r in &set.rigs {
        let id = r.id.as_str();
        let Some(kind) = r.kind else {
            v.push(Issue::err(Some(id), format!("set kind = one of {}", RigKind::ALL.iter().map(|k| k.name()).collect::<Vec<_>>().join(", "))));
            continue;
        };
        let s = resolve(r);
        if kind != RigKind::Cinematic && r.follow.as_deref().map(str::trim).unwrap_or("").is_empty() {
            v.push(Issue::err(Some(id), "follow is required — the hierarchy path of the player (or the head for first-person), e.g. \"Player\""));
        }
        match kind {
            RigKind::LockOn => {
                let others: Vec<&String> = r.targets.iter().filter(|t| Some(t.as_str()) != r.follow.as_deref() && !t.trim().is_empty()).collect();
                if others.is_empty() {
                    v.push(Issue::err(Some(id), "lock-on needs at least one target besides the follow target (targets = [\"Enemies/Boss\"])"));
                }
                in_range(&mut v, id, "framing_size", s.framing_size, 0.05, 2.0);
            }
            RigKind::Cinematic => {
                match r.cutscene.as_deref().map(str::trim) {
                    Some(c) if !c.is_empty() => {
                        if !valid_name(c) {
                            v.push(Issue::err(Some(id), format!("cutscene `{c}` must be a cutscene name (Design/cutscenes/<name>.toml)")));
                        }
                    }
                    _ => v.push(Issue::err(Some(id), "cinematic rigs need cutscene = \"<name>\" (a Design/cutscenes script built with cutscene_build)")),
                }
                if let Some(rt) = &r.return_to {
                    if !ids.contains(rt) {
                        v.push(Issue::err(Some(id), format!("return_to `{rt}` is not a rig id")));
                    } else if rt == id {
                        v.push(Issue::err(Some(id), "return_to cannot be the cinematic rig itself"));
                    }
                }
            }
            _ => {
                if !r.targets.is_empty() {
                    v.push(Issue::warn(Some(id), "targets are only used by lock-on rigs"));
                }
            }
        }
        if r.cutscene.is_some() && kind != RigKind::Cinematic {
            v.push(Issue::warn(Some(id), "cutscene is only used by cinematic rigs"));
        }
        if r.orbit && kind != RigKind::ThirdPerson {
            v.push(Issue::warn(Some(id), "orbit only applies to third-person rigs"));
        }
        in_range(&mut v, id, "fov", s.fov, 5.0, 170.0);
        in_range(&mut v, id, "ortho_size", s.ortho_size, 0.1, 500.0);
        if kind != RigKind::FirstPerson && kind != RigKind::Cinematic {
            in_range(&mut v, id, "distance", s.distance, 0.05, 500.0);
        }
        in_range(&mut v, id, "height", s.height, -100.0, 500.0);
        match kind {
            RigKind::TopDown => in_range(&mut v, id, "pitch", s.pitch, 10.0, 90.0),
            RigKind::Isometric => in_range(&mut v, id, "pitch", s.pitch, 5.0, 89.0),
            _ => in_range(&mut v, id, "pitch", s.pitch, -89.0, 90.0),
        }
        in_range(&mut v, id, "yaw", s.yaw, -360.0, 360.0);
        in_range(&mut v, id, "camera_side", s.camera_side, -1.0, 1.0);
        in_range(&mut v, id, "vertical_arm", s.vertical_arm, -10.0, 10.0);
        for (i, d) in s.damping.iter().enumerate() {
            in_range(&mut v, id, &format!("damping[{i}]"), *d, 0.0, 20.0);
        }
        for (i, d) in s.aim_damping.iter().enumerate() {
            in_range(&mut v, id, &format!("aim_damping[{i}]"), *d, 0.0, 20.0);
        }
        in_range(&mut v, id, "collision_radius", s.collision_radius, 0.0, 5.0);
        for i in 0..2 {
            in_range(&mut v, id, &format!("dead_zone[{i}]"), s.dead_zone[i], 0.0, 1.0);
            in_range(&mut v, id, &format!("soft_zone[{i}]"), s.soft_zone[i], 0.0, 1.0);
            in_range(&mut v, id, &format!("screen_position[{i}]"), s.screen_position[i], 0.0, 1.0);
        }
        if s.soft_zone[0] < s.dead_zone[0] || s.soft_zone[1] < s.dead_zone[1] {
            v.push(Issue::err(Some(id), "soft_zone must be at least as large as dead_zone on both axes"));
        }
        in_range(&mut v, id, "look_ahead", s.look_ahead, 0.0, 1.0);
        in_range(&mut v, id, "look_ahead_smoothing", s.look_ahead_smoothing, 0.0, 30.0);
        in_range(&mut v, id, "noise_amplitude", s.noise_amplitude, 0.0, 10.0);
        in_range(&mut v, id, "noise_frequency", s.noise_frequency, 0.0, 10.0);
        if let Some(b) = &s.bounds {
            if kind != RigKind::SideScroller {
                v.push(Issue::warn(Some(id), "bounds are only used by side-scroller rigs"));
            }
            if b.min[0] >= b.max[0] || b.min[1] >= b.max[1] {
                v.push(Issue::err(Some(id), "bounds.min must be smaller than bounds.max on both axes"));
            } else if kind == RigKind::SideScroller {
                let view = view_size(&s, set.aspect);
                if camera_travel(b, view).is_none() {
                    v.push(Issue::warn(
                        Some(id),
                        format!(
                            "the view ({:.1} × {:.1} units) is larger than the bounds ({:.1} × {:.1}) — the camera cannot move on that axis; lower ortho_size/distance or widen the bounds",
                            view[0],
                            view[1],
                            b.size()[0],
                            b.size()[1]
                        ),
                    ));
                }
            }
        }
        if kind == RigKind::SideScroller && !s.orthographic && s.fov > 0.0 && r.ortho_size.is_some() {
            v.push(Issue::warn(Some(id), "ortho_size is ignored while orthographic = false"));
        }
    }
    let mut pairs = BTreeSet::new();
    for t in &set.transitions {
        if t.from != "*" && !ids.contains(&t.from) {
            v.push(Issue::err(None, format!("transition from `{}`: no rig with that id (use * for any)", t.from)));
        }
        if t.to != "*" && !ids.contains(&t.to) {
            v.push(Issue::err(None, format!("transition to `{}`: no rig with that id (use * for any)", t.to)));
        }
        if t.from == "*" && t.to == "*" {
            v.push(Issue::err(None, "a transition from * to * is the default blend — set default_blend instead"));
        }
        if t.from == t.to {
            v.push(Issue::warn(None, format!("transition {} → {} has no effect", t.from, t.to)));
        }
        if !(0.0..=30.0).contains(&t.blend) {
            v.push(Issue::err(None, format!("transition {} → {}: blend must be 0–30 seconds", t.from, t.to)));
        }
        if !pairs.insert((t.from.clone(), t.to.clone())) {
            v.push(Issue::warn(None, format!("transition {} → {} is listed twice (the first one wins)", t.from, t.to)));
        }
    }
    v
}

// ------------------------------------------------------------------ plan

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BlendPlan {
    pub from: String,
    pub to: String,
    pub style: BlendStyle,
    pub time: f32,
}

/// Components a rig gets per camera backend (what the bridge adds; listed for review/tests).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RigComponents {
    pub cinemachine3: Vec<String>,
    pub cinemachine2: Vec<String>,
    pub fallback: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RigBuild {
    pub id: String,
    pub kind: RigKind,
    /// Child object under the set root.
    pub object_name: String,
    pub follow: Option<String>,
    pub look_at: Option<String>,
    pub targets: Vec<String>,
    pub priority: i32,
    pub settings: RigSettings,
    /// Camera position − follow target (fixed-angle kinds, side-scroller, lock-on).
    pub follow_offset: Option<[f32; 3]>,
    /// Fixed camera rotation (pitch, yaw, roll) for top-down / isometric.
    pub rotation_euler: Option<[f32; 3]>,
    pub components: RigComponents,
    pub cutscene: Option<String>,
    pub cutscene_root: Option<String>,
    pub return_to: Option<String>,
    pub description: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RigPlan {
    pub version: u32,
    pub name: String,
    pub title: String,
    /// Root object holding the rigs + `StudioCameraDirector`.
    pub root_name: String,
    pub default_state: String,
    pub default_blend: BlendPlan,
    pub blends: Vec<BlendPlan>,
    /// Cinemachine custom-blends asset (blends between named rig objects).
    pub blends_asset: String,
    pub shake: ShakeMode,
    pub aspect: f32,
    pub rigs: Vec<RigBuild>,
    pub warnings: Vec<String>,
}

fn names(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| s.to_string()).collect()
}

/// Which components each backend adds for a rig.
pub fn components_for(kind: RigKind, s: &RigSettings) -> RigComponents {
    let (mut cm3, mut cm2): (Vec<String>, Vec<String>) = match kind {
        RigKind::ThirdPerson if s.orbit => (
            names(&["CinemachineCamera", "CinemachineOrbitalFollow", "CinemachineRotationComposer", "CinemachineInputAxisController"]),
            names(&["CinemachineVirtualCamera", "Cinemachine3rdPersonFollow"]),
        ),
        RigKind::ThirdPerson | RigKind::Aim => (names(&["CinemachineCamera", "CinemachineThirdPersonFollow"]), names(&["CinemachineVirtualCamera", "Cinemachine3rdPersonFollow"])),
        RigKind::FirstPerson => (
            names(&["CinemachineCamera", "CinemachineHardLockToTarget", "CinemachinePanTilt", "CinemachineInputAxisController"]),
            names(&["CinemachineVirtualCamera", "CinemachineHardLockToTarget", "CinemachinePOV"]),
        ),
        RigKind::TopDown | RigKind::Isometric => (names(&["CinemachineCamera", "CinemachineFollow"]), names(&["CinemachineVirtualCamera", "CinemachineTransposer"])),
        RigKind::SideScroller => (names(&["CinemachineCamera", "CinemachinePositionComposer"]), names(&["CinemachineVirtualCamera", "CinemachineFramingTransposer"])),
        RigKind::LockOn => (
            names(&["CinemachineCamera", "CinemachineFollow", "CinemachineRotationComposer", "CinemachineTargetGroup", "CinemachineGroupFraming"]),
            names(&["CinemachineVirtualCamera", "CinemachineTransposer", "CinemachineGroupComposer", "CinemachineTargetGroup"]),
        ),
        RigKind::Cinematic => (vec![], vec![]),
    };
    if kind == RigKind::SideScroller && s.bounds.is_some() {
        cm3.push("CinemachineConfiner2D".into());
        cm2.push("CinemachineConfiner2D".into());
    }
    if s.noise != NoiseProfile::None && kind != RigKind::Cinematic {
        cm3.push("CinemachineBasicMultiChannelPerlin".into());
        cm2.push("CinemachineBasicMultiChannelPerlin".into());
    }
    let fallback = if kind == RigKind::Cinematic { names(&["StudioCameraRig (cutscene hand-off)"]) } else { names(&["StudioCameraRig"]) };
    RigComponents { cinemachine3: cm3, cinemachine2: cm2, fallback }
}

pub fn root_name(set: &str) -> String {
    format!("CameraRig_{set}")
}

pub fn rig_object_name(id: &str) -> String {
    format!("Rig_{id}")
}

pub fn blends_asset(set: &str) -> String {
    format!("Assets/_Project/Cameras/{set}_Blends.asset")
}

/// Turn a validated set into what the bridge executes. Errors when validation has errors.
pub fn plan(set: &CameraSet) -> Result<RigPlan> {
    let issues = validate(set);
    if has_errors(&issues) {
        bail!("fix the camera set first:\n- {}", issues.iter().filter(|i| i.is_error()).map(|i| i.to_string()).collect::<Vec<_>>().join("\n- "));
    }
    let start = set.start_state().context("no rigs")?;
    let mut rigs = vec![];
    for (i, r) in set.rigs.iter().enumerate() {
        let kind = r.kind.unwrap_or(RigKind::ThirdPerson);
        let s = resolve(r);
        let mut notes = vec![];
        if kind == RigKind::ThirdPerson && s.orbit {
            notes.push("Cinemachine 2.x builds a shoulder camera instead of a free orbit (upgrade to Cinemachine 3 for orbit)".to_owned());
        }
        if kind == RigKind::FirstPerson {
            notes.push("put the follow target on the head/eye height; the player script should rotate the body from the camera yaw".to_owned());
        }
        let rotation_euler = match kind {
            RigKind::TopDown | RigKind::Isometric => Some([round3(s.pitch), round3(s.yaw), 0.0]),
            _ => None,
        };
        let follow_offset = fixed_angle_offset(kind, &s);
        let cutscene = r.cutscene.clone().filter(|_| kind == RigKind::Cinematic);
        rigs.push(RigBuild {
            id: r.id.clone(),
            kind,
            object_name: rig_object_name(&r.id),
            follow: r.follow.clone().filter(|f| !f.trim().is_empty()),
            look_at: r.look_at.clone().filter(|f| !f.trim().is_empty()),
            targets: r.targets.iter().filter(|t| !t.trim().is_empty()).cloned().collect(),
            // later rigs win ties; the director activates only one at a time anyway
            priority: r.priority.unwrap_or(10 + i as i32),
            components: components_for(kind, &s),
            settings: s,
            follow_offset,
            rotation_euler,
            cutscene_root: cutscene.as_ref().map(|c| format!("Cutscene_{c}")),
            cutscene,
            return_to: if kind == RigKind::Cinematic { Some(r.return_to.clone().unwrap_or_else(|| start.clone())) } else { None },
            description: r.description.clone(),
            notes,
        });
    }
    // Expand `*` → every other rig; explicit pairs win over wildcards, the first entry wins.
    let ids: Vec<String> = set.rigs.iter().map(|r| r.id.clone()).collect();
    let mut blends: Vec<BlendPlan> = vec![];
    let mut seen = BTreeSet::new();
    for pass_wild in [false, true] {
        for t in &set.transitions {
            if (t.from == "*" || t.to == "*") != pass_wild {
                continue;
            }
            let froms: Vec<String> = if t.from == "*" { ids.clone() } else { vec![t.from.clone()] };
            let tos: Vec<String> = if t.to == "*" { ids.clone() } else { vec![t.to.clone()] };
            for f in &froms {
                for to in &tos {
                    if f != to && seen.insert((f.clone(), to.clone())) {
                        blends.push(BlendPlan { from: rig_object_name(f), to: rig_object_name(to), style: t.style, time: if t.style == BlendStyle::Cut { 0.0 } else { t.blend } });
                    }
                }
            }
        }
    }
    let warnings = issues.iter().filter(|i| !i.is_error()).map(|i| i.to_string()).collect();
    Ok(RigPlan {
        version: PLAN_VERSION,
        name: set.name.clone(),
        title: set.title.clone(),
        root_name: root_name(&set.name),
        default_state: start,
        default_blend: BlendPlan { from: "**ANY CAMERA**".into(), to: "**ANY CAMERA**".into(), style: set.default_style, time: if set.default_style == BlendStyle::Cut { 0.0 } else { set.default_blend } },
        blends,
        blends_asset: blends_asset(&set.name),
        shake: set.shake,
        aspect: set.aspect,
        rigs,
        warnings,
    })
}

/// Blend time + style the director uses when going `from` → `to` (rig ids).
pub fn blend_between(plan: &RigPlan, from: &str, to: &str) -> (BlendStyle, f32) {
    let (f, t) = (rig_object_name(from), rig_object_name(to));
    plan.blends.iter().find(|b| b.from == f && b.to == t).map(|b| (b.style, b.time)).unwrap_or((plan.default_blend.style, plan.default_blend.time))
}

// ------------------------------------------------------------------ presets

pub struct Preset {
    pub id: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub toml: &'static str,
}

pub const PRESETS: &[Preset] = &[
    Preset {
        id: "action-3rd-person",
        title: "Action 3rd person",
        summary: "Shoulder camera with collision; tighter combat camera; fast aim zoom; mild handheld sway",
        toml: r#"name = "player"
title = "Action 3rd person"
default_state = "explore"
default_blend = 0.6
shake = "feel"

[[rig]]
id = "explore"
kind = "third-person"
description = "Relaxed shoulder camera while exploring"
follow = "Player"
distance = 4.5
shoulder_offset = [0.6, 0.2, 0.0]
damping = [0.1, 0.25, 0.3]
noise = "handheld"
noise_amplitude = 0.4

[[rig]]
id = "combat"
kind = "third-person"
description = "Closer, steadier camera in fights"
follow = "Player"
distance = 3.5
fov = 55.0
damping = [0.05, 0.15, 0.2]

[[rig]]
id = "aim"
kind = "aim"
description = "Over-the-shoulder aim"
follow = "Player"

[[transition]]
from = "*"
to = "aim"
blend = 0.15
style = "ease-out"

[[transition]]
from = "aim"
to = "*"
blend = 0.25
"#,
    },
    Preset {
        id: "cozy-isometric",
        title: "Cozy isometric",
        summary: "Orthographic 45° camera with soft follow; closer zoom indoors",
        toml: r#"name = "world"
title = "Cozy isometric"
default_state = "outdoor"
default_blend = 1.0

[[rig]]
id = "outdoor"
kind = "isometric"
follow = "Player"
ortho_size = 8.0
damping = [0.6, 0.6, 0.6]

[[rig]]
id = "interior"
kind = "isometric"
description = "Zoomed in while inside buildings"
follow = "Player"
ortho_size = 5.0
damping = [0.4, 0.4, 0.4]
"#,
    },
    Preset {
        id: "tight-platformer",
        title: "Tight platformer",
        summary: "2D side-scroller with a small dead zone, look-ahead and level bounds",
        toml: r#"name = "level"
title = "Tight platformer"
default_state = "run"
default_blend = 0.4

[[rig]]
id = "run"
kind = "side-scroller"
follow = "Player"
ortho_size = 6.0
dead_zone = [0.08, 0.18]
soft_zone = [0.5, 0.6]
screen_position = [0.45, 0.55]
look_ahead = 0.25
look_ahead_smoothing = 3.0
damping = [0.35, 0.6, 0.0]
bounds = { min = [-20.0, -6.0], max = [180.0, 40.0] }

[[rig]]
id = "arena"
kind = "side-scroller"
description = "Wider view for boss rooms"
follow = "Player"
ortho_size = 8.5
dead_zone = [0.2, 0.25]
soft_zone = [0.7, 0.7]
damping = [0.6, 0.8, 0.0]
"#,
    },
    Preset {
        id: "twin-stick",
        title: "Twin-stick",
        summary: "High top-down camera with look-ahead; boss lock-on that frames both",
        toml: r#"name = "arena"
title = "Twin-stick"
default_state = "explore"
default_blend = 0.5

[[rig]]
id = "explore"
kind = "top-down"
follow = "Player"
height = 16.0
pitch = 65.0
fov = 50.0
damping = [0.2, 0.0, 0.2]

[[rig]]
id = "boss"
kind = "lock-on"
description = "Frames the player and the boss together"
follow = "Player"
targets = ["Enemies/Boss"]
distance = 12.0
height = 14.0
framing_size = 0.65

[[transition]]
from = "explore"
to = "boss"
blend = 1.2
"#,
    },
];

pub fn preset(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

/// A preset as a set named `name`.
pub fn preset_set(id: &str, name: &str) -> Result<CameraSet> {
    let p = preset(id).with_context(|| format!("unknown preset `{id}` ({})", PRESETS.iter().map(|p| p.id).collect::<Vec<_>>().join(", ")))?;
    let mut s = parse(p.toml)?;
    if !name.is_empty() {
        s.name = name.to_owned();
    }
    Ok(s)
}

// ------------------------------------------------------------------ files

pub fn set_rel(name: &str) -> String {
    format!("{RIGS_DIR}/{name}.toml")
}

#[derive(Debug, Clone, Serialize)]
pub struct SetEntry {
    pub name: String,
    pub path: String,
    pub set: Option<CameraSet>,
    pub issues: Vec<Issue>,
}

pub fn list(root: &Path) -> Vec<SetEntry> {
    let Ok(rd) = std::fs::read_dir(root.join(RIGS_DIR)) else { return vec![] };
    let mut out = vec![];
    for e in rd.flatten() {
        let fname = e.file_name().to_string_lossy().into_owned();
        let Some(stem) = fname.strip_suffix(".toml") else { continue };
        if stem.starts_with('.') || !e.path().is_file() {
            continue;
        }
        let rel = format!("{RIGS_DIR}/{fname}");
        let entry = match std::fs::read_to_string(e.path()).map_err(anyhow::Error::from).and_then(|t| parse(&t)) {
            Ok(set) => SetEntry { name: if set.name.is_empty() { stem.to_owned() } else { set.name.clone() }, path: rel, issues: validate(&set), set: Some(set) },
            Err(err) => SetEntry { name: stem.to_owned(), path: rel, set: None, issues: vec![Issue::err(None, format!("{err:#}"))] },
        };
        out.push(entry);
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

pub fn find(root: &Path, name: &str) -> Result<SetEntry> {
    list(root)
        .into_iter()
        .find(|e| e.name == name || Path::new(&e.path).file_stem().is_some_and(|s| s == name))
        .with_context(|| format!("no camera set `{name}` under {RIGS_DIR}/ — create one from a preset (camera_rig action=presets)"))
}

/// Validate and write `Design/cameras/<name>.toml`.
pub fn save(root: &Path, set: &CameraSet) -> Result<String> {
    let issues = validate(set);
    if has_errors(&issues) {
        bail!("not saved — {}", issues.iter().filter(|i| i.is_error()).map(|i| i.to_string()).collect::<Vec<_>>().join("; "));
    }
    let rel = set_rel(&set.name);
    let abs = root.join(&rel);
    std::fs::create_dir_all(abs.parent().context("camera dir")?)?;
    let header = "# Camera rigs (MAGS — Cameras tab / camera_rig). Build with \"Build in Unity\" or camera_rig_build.\n";
    crate::unity::atomic_write(&abs, format!("{header}{}", to_toml(set)?).as_bytes())?;
    Ok(rel)
}

/// Replace the selected TOML only if it still matches the editor's baseline.
pub fn replace_selected(root: &Path, relative: &str, expected: &str, text: &str) -> Result<()> {
    use std::io::Write;

    let path = Path::new(relative);
    if path.parent() != Some(Path::new(RIGS_DIR))
        || path.extension().is_none_or(|ext| ext != "toml")
    {
        bail!("Select a TOML file in {RIGS_DIR}.");
    }
    let path = root.join(path);
    let actual = path.canonicalize()?;
    if !actual.starts_with(root.canonicalize()?)
        || !std::fs::symlink_metadata(&path)?.file_type().is_file()
    {
        bail!("Select a regular camera file inside the project.");
    }
    let set = parse(text)?;
    let issues = validate(&set);
    if has_errors(&issues) {
        bail!("{}", issues.iter().filter(|issue| issue.is_error()).map(ToString::to_string).collect::<Vec<_>>().join("; "));
    }
    let mut pending = tempfile::NamedTempFile::new_in(path.parent().context("Camera folder missing")?)?;
    pending.as_file().set_permissions(std::fs::metadata(&actual)?.permissions())?;
    pending.write_all(text.as_bytes())?;
    if std::fs::read_to_string(&actual)? != expected {
        bail!("The camera file changed on disk. Copy your edits before reloading.");
    }
    pending.persist(&actual)?;
    Ok(())
}

/// Project paths a build writes (for the merge gate / post-turn sweep).
pub fn written_paths(p: &RigPlan, scene: Option<&str>) -> Vec<String> {
    let mut v = vec![p.blends_asset.clone()];
    if let Some(s) = scene {
        v.push(s.to_owned());
    }
    v
}

// ------------------------------------------------------------------ live tuning

/// Fields `camera_rig_live set` can change in Play Mode (and what they map to).
pub const LIVE_FIELDS: &[(&str, &str)] = &[
    ("fov", "lens field of view (degrees)"),
    ("orthoSize", "orthographic size"),
    ("distance", "camera distance"),
    ("damping", "position damping [x, y, z]"),
    ("aimDamping", "rotation damping [h, v]"),
    ("shoulderOffset", "shoulder offset [x, y, z]"),
    ("cameraSide", "-1 left … 1 right shoulder"),
    ("deadZone", "dead zone [w, h] (screen fraction)"),
    ("softZone", "soft zone [w, h]"),
    ("lookAhead", "look-ahead seconds"),
    ("framingSize", "group framing size"),
    ("noiseAmplitude", "noise amplitude gain"),
];

/// Check a live `set` request before it goes to the Editor.
pub fn validate_live(field: &str, value: &Value) -> Result<()> {
    let num = |v: &Value| v.as_f64().map(|x| x as f32).with_context(|| format!("{field} needs a number"));
    let arr = |v: &Value, n: usize| -> Result<Vec<f32>> {
        let a = v.as_array().filter(|a| a.len() == n).with_context(|| format!("{field} needs an array of {n} numbers"))?;
        a.iter().map(|x| x.as_f64().map(|f| f as f32).context("numbers only")).collect()
    };
    match field {
        "fov" => check(num(value)?, 5.0, 170.0, field),
        "orthoSize" => check(num(value)?, 0.1, 500.0, field),
        "distance" => check(num(value)?, 0.0, 500.0, field),
        "cameraSide" => check(num(value)?, -1.0, 1.0, field),
        "lookAhead" => check(num(value)?, 0.0, 1.0, field),
        "framingSize" => check(num(value)?, 0.05, 2.0, field),
        "noiseAmplitude" => check(num(value)?, 0.0, 10.0, field),
        "damping" | "shoulderOffset" => {
            let a = arr(value, 3)?;
            if field == "damping" {
                for x in a {
                    check(x, 0.0, 20.0, field)?;
                }
            }
            Ok(())
        }
        "aimDamping" | "deadZone" | "softZone" => {
            let hi = if field == "aimDamping" { 20.0 } else { 1.0 };
            for x in arr(value, 2)? {
                check(x, 0.0, hi, field)?;
            }
            Ok(())
        }
        other => bail!("`{other}` cannot be tuned live ({})", LIVE_FIELDS.iter().map(|(f, _)| *f).collect::<Vec<_>>().join(", ")),
    }
}

fn check(v: f32, lo: f32, hi: f32, field: &str) -> Result<()> {
    if !v.is_finite() || v < lo || v > hi {
        bail!("{field} must be between {lo} and {hi} (got {v})");
    }
    Ok(())
}

/// Spec field name (TOML) for a live field name.
pub fn live_to_spec_field(field: &str) -> Option<&'static str> {
    Some(match field {
        "fov" => "fov",
        "orthoSize" => "ortho_size",
        "distance" => "distance",
        "damping" => "damping",
        "aimDamping" => "aim_damping",
        "shoulderOffset" => "shoulder_offset",
        "cameraSide" => "camera_side",
        "deadZone" => "dead_zone",
        "softZone" => "soft_zone",
        "lookAhead" => "look_ahead",
        "framingSize" => "framing_size",
        "noiseAmplitude" => "noise_amplitude",
        _ => return None,
    })
}

/// Write a live-tuned value back into the set (the "Keep" button after tuning in Play Mode).
pub fn apply_live_value(set: &mut CameraSet, rig: &str, field: &str, value: &Value) -> Result<()> {
    validate_live(field, value)?;
    let r = set.rigs.iter_mut().find(|r| r.id == rig).with_context(|| format!("no rig `{rig}`"))?;
    let f = |v: &Value| v.as_f64().unwrap_or(0.0) as f32;
    let a2 = |v: &Value| [f(&v[0]), f(&v[1])];
    let a3 = |v: &Value| [f(&v[0]), f(&v[1]), f(&v[2])];
    match field {
        "fov" => r.fov = Some(f(value)),
        "orthoSize" => r.ortho_size = Some(f(value)),
        "distance" => r.distance = Some(f(value)),
        "damping" => r.damping = Some(a3(value)),
        "aimDamping" => r.aim_damping = Some(a2(value)),
        "shoulderOffset" => r.shoulder_offset = Some(a3(value)),
        "cameraSide" => r.camera_side = Some(f(value)),
        "deadZone" => r.dead_zone = Some(a2(value)),
        "softZone" => r.soft_zone = Some(a2(value)),
        "lookAhead" => r.look_ahead = Some(f(value)),
        "framingSize" => r.framing_size = Some(f(value)),
        "noiseAmplitude" => r.noise_amplitude = Some(f(value)),
        _ => unreachable!("checked by validate_live"),
    }
    Ok(())
}

// ------------------------------------------------------------------ studio actions

fn bridge_for(s: &Studio) -> UnityBridge {
    let cfg = s.config();
    let mut b = UnityBridge::new(&s.paths.root, cfg.unity.editor_path.clone());
    b.eval_cli = cfg.unity.eval_cli.clone();
    b
}

/// Install the `cameras` runtime kit into `root` (returns the number of files written; when > 0
/// Unity must compile before `camera_rig_build` can add the kit's components).
pub fn ensure_kit(root: &Path) -> Result<usize> {
    let r = crate::unity_requests::install_starter_kit(root, KIT_ID)?;
    Ok(r.written.len())
}

impl Studio {
    pub fn camera_sets(&self) -> Vec<SetEntry> {
        list(&self.paths.root)
    }

    /// Build a camera set in the open Editor (installs the `cameras` kit and compiles first when
    /// needed). `scene_path`: open this scene first (default: the active scene).
    pub async fn camera_rig_build(&self, name: &str, scene_path: Option<&str>) -> Result<Value> {
        let e = find(&self.paths.root, name)?;
        let set = e.set.with_context(|| e.issues.iter().map(|i| i.to_string()).collect::<Vec<_>>().join("; "))?;
        self.build_camera_set(&set, scene_path).await
    }

    /// Use the exact set selected by the desktop editor.
    pub async fn build_camera_set(&self, set: &CameraSet, scene_path: Option<&str>) -> Result<Value> {
        let plan = plan(set)?;
        let bridge = bridge_for(self);
        if !bridge.is_online() {
            bail!("open the project in Unity first — camera rigs are built in the Editor");
        }
        let root = self.paths.root.clone();
        let written = tokio::task::spawn_blocking(move || ensure_kit(&root)).await??;
        if written > 0 {
            let o = CallOptions { timeout: Duration::from_secs(300), role: "studio".into(), allow_batch: false };
            let c = bridge.call("compile", json!({}), &o).await?.into_result()?;
            if c["errors"].as_array().is_some_and(|e| !e.is_empty()) {
                bail!("Unity reports compile errors after installing the cameras kit — fix them (Unity console) and build again");
            }
        }
        let mut args = json!({ "plan": plan, "save": true });
        if let Some(sp) = scene_path {
            args["scenePath"] = json!(sp);
        }
        let opts = CallOptions { timeout: Duration::from_secs(180), role: "studio".into(), allow_batch: false };
        let r = bridge.call("camera_rig_build", args, &opts).await?.into_result()?;
        self.log(
            Level::Info,
            "cameras",
            format!(
                "built {} — {} rig(s), backend: {}{}",
                plan.root_name,
                plan.rigs.len(),
                r["backend"].as_str().unwrap_or("?"),
                r["warnings"].as_array().filter(|w| !w.is_empty()).map(|w| format!(" — {} warning(s)", w.len())).unwrap_or_default()
            ),
        );
        Ok(r)
    }

    /// Play Mode tuning: `status`, `set {rig, field, value}` or `state {state}`.
    pub async fn camera_rig_live(&self, name: &str, action: &str, rig: Option<&str>, field: Option<&str>, value: Option<Value>) -> Result<Value> {
        let bridge = bridge_for(self);
        if !bridge.is_online() {
            bail!("open the project in Unity and enter Play Mode to tune cameras live");
        }
        let args = live_args(name, action, rig, field, value)?;
        let opts = CallOptions { timeout: Duration::from_secs(20), role: "studio".into(), allow_batch: false };
        bridge.call("camera_rig_live", args, &opts).await?.into_result()
    }

    /// Render one frame per rig (or just `rig`) from the main camera (Edit Mode).
    pub async fn camera_rig_preview(&self, name: &str, rig: Option<&str>, width: u32, height: u32) -> Result<Value> {
        let bridge = bridge_for(self);
        if !bridge.is_online() {
            bail!("open the project in Unity first — previews render in the Editor");
        }
        let opts = CallOptions { timeout: Duration::from_secs(120), role: "studio".into(), allow_batch: false };
        bridge.call("camera_rig_preview", preview_args(name, rig, width, height), &opts).await?.into_result()
    }
}

/// Bridge arguments for `camera_rig_live` (validated).
pub fn live_args(name: &str, action: &str, rig: Option<&str>, field: Option<&str>, value: Option<Value>) -> Result<Value> {
    match action {
        "status" => Ok(json!({ "action": "status", "root": root_name(name) })),
        "set" => {
            let rig = rig.context("rig is required")?;
            let field = field.context("field is required")?;
            let value = value.context("value is required")?;
            validate_live(field, &value)?;
            Ok(json!({ "action": "set", "root": root_name(name), "rig": rig_object_name(rig), "field": field, "value": value }))
        }
        "state" => {
            let st = rig.context("pass the state (rig id) to switch to")?;
            Ok(json!({ "action": "state", "root": root_name(name), "state": st }))
        }
        other => bail!("unknown action `{other}` (status|set|state)"),
    }
}

pub fn preview_args(name: &str, rig: Option<&str>, width: u32, height: u32) -> Value {
    json!({
        "root": root_name(name),
        "rig": rig.map(rig_object_name),
        "width": width.clamp(64, 1920),
        "height": height.clamp(36, 1080),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tp(id: &str) -> RigSpec {
        RigSpec { id: id.into(), kind: Some(RigKind::ThirdPerson), follow: Some("Player".into()), ..Default::default() }
    }

    fn set(rigs: Vec<RigSpec>) -> CameraSet {
        CameraSet { name: "player".into(), rigs, ..Default::default() }
    }

    #[test]
    fn every_preset_parses_validates_and_plans() {
        for p in PRESETS {
            let s = parse(p.toml).unwrap_or_else(|e| panic!("{}: {e}", p.id));
            let issues = validate(&s);
            assert!(!has_errors(&issues), "{}: {issues:?}", p.id);
            let plan = plan(&s).unwrap();
            assert_eq!(plan.rigs.len(), s.rigs.len());
            assert!(plan.rigs.iter().all(|r| !r.components.fallback.is_empty()));
            // round-trip through TOML keeps the set
            let again = parse(&to_toml(&s).unwrap()).unwrap();
            assert_eq!(again, s, "{}", p.id);
        }
        assert_eq!(PRESETS.len(), 4);
        assert!(preset_set("twin-stick", "boss-arena").unwrap().name == "boss-arena");
        assert!(preset_set("nope", "x").is_err());
    }

    #[test]
    fn unknown_keys_and_kinds_are_rejected() {
        assert!(parse("name = \"a\"\n[[rig]]\nid = \"x\"\nkind = \"third-person\"\nfolow = \"Player\"\n").is_err(), "typo in a key");
        assert!(parse("name = \"a\"\n[[rig]]\nid = \"x\"\nkind = \"helicopter\"\n").is_err());
        assert_eq!(RigKind::parse("Side Scroller"), Some(RigKind::SideScroller));
        assert_eq!(RigKind::parse("fps"), Some(RigKind::FirstPerson));
        assert_eq!(RigKind::parse("lock_on"), Some(RigKind::LockOn));
        assert_eq!(RigKind::parse("x"), None);
    }

    #[test]
    fn validation_reports_plain_language_problems() {
        let mut s = set(vec![tp("explore"), tp("explore")]);
        s.rigs[1].follow = None;
        s.default_state = Some("combat".into());
        let msgs: Vec<String> = validate(&s).iter().map(|i| i.to_string()).collect();
        assert!(msgs.iter().any(|m| m.contains("duplicate rig id")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("follow is required")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("default_state `combat`")), "{msgs:?}");

        let mut lock = tp("boss");
        lock.kind = Some(RigKind::LockOn);
        lock.targets = vec!["Player".into()];
        let mut cine = tp("intro");
        cine.kind = Some(RigKind::Cinematic);
        cine.follow = None;
        let mut side = tp("run");
        side.kind = Some(RigKind::SideScroller);
        side.dead_zone = Some([0.5, 0.5]);
        side.soft_zone = Some([0.3, 0.9]);
        side.fov = Some(200.0);
        let s = CameraSet { transitions: vec![Transition { from: "nowhere".into(), to: "boss".into(), blend: 1.0, style: BlendStyle::Linear }], ..set(vec![lock, cine, side]) };
        let msgs: Vec<String> = validate(&s).iter().map(|i| i.to_string()).collect();
        assert!(msgs.iter().any(|m| m.contains("boss: lock-on needs at least one target besides")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("intro: cinematic rigs need cutscene")), "{msgs:?}");
        assert!(!msgs.iter().any(|m| m.starts_with("intro: follow is required")), "cinematic rigs need no follow");
        assert!(msgs.iter().any(|m| m.contains("soft_zone must be at least")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("fov must be between 5 and 170")), "{msgs:?}");
        assert!(msgs.iter().any(|m| m.contains("transition from `nowhere`")), "{msgs:?}");
        assert!(plan(&s).is_err(), "errors block the plan");

        let mut no_kind = tp("x");
        no_kind.kind = None;
        assert!(validate(&set(vec![no_kind])).iter().any(|i| i.message.starts_with("set kind")));
        assert!(validate(&CameraSet { name: "bad name".into(), ..set(vec![tp("a")]) }).iter().any(|i| i.message.starts_with("name must be")));
        assert!(validate(&set(vec![])).iter().any(|i| i.message.contains("at least one [[rig]]")));
    }

    #[test]
    fn kind_defaults_and_overrides_resolve() {
        let mut r = tp("a");
        r.kind = Some(RigKind::Isometric);
        let s = resolve(&r);
        assert!(s.orthographic && (s.pitch - ISO_PITCH).abs() < 1e-4 && s.yaw == 45.0);
        r.ortho_size = Some(3.0);
        r.orthographic = Some(false);
        let s = resolve(&r);
        assert_eq!(s.ortho_size, 3.0);
        assert!(!s.orthographic);
        let mut a = tp("aim");
        a.kind = Some(RigKind::Aim);
        assert_eq!(resolve(&a).fov, 40.0);
        assert!(resolve(&a).distance < resolve(&tp("x")).distance, "aim is closer than the explore camera");
    }

    #[test]
    fn plan_maps_kinds_to_components_per_backend() {
        let kinds = [
            (RigKind::ThirdPerson, "CinemachineThirdPersonFollow", "Cinemachine3rdPersonFollow"),
            (RigKind::Aim, "CinemachineThirdPersonFollow", "Cinemachine3rdPersonFollow"),
            (RigKind::FirstPerson, "CinemachinePanTilt", "CinemachinePOV"),
            (RigKind::TopDown, "CinemachineFollow", "CinemachineTransposer"),
            (RigKind::Isometric, "CinemachineFollow", "CinemachineTransposer"),
            (RigKind::SideScroller, "CinemachinePositionComposer", "CinemachineFramingTransposer"),
            (RigKind::LockOn, "CinemachineTargetGroup", "CinemachineGroupComposer"),
        ];
        for (k, cm3, cm2) in kinds {
            let c = components_for(k, &defaults(k));
            assert_eq!(c.cinemachine3[0], "CinemachineCamera", "{k:?}");
            assert_eq!(c.cinemachine2[0], "CinemachineVirtualCamera", "{k:?}");
            assert!(c.cinemachine3.iter().any(|x| x == cm3), "{k:?}: {:?}", c.cinemachine3);
            assert!(c.cinemachine2.iter().any(|x| x == cm2), "{k:?}: {:?}", c.cinemachine2);
            assert_eq!(c.fallback, vec!["StudioCameraRig".to_owned()]);
        }
        let c = components_for(RigKind::Cinematic, &defaults(RigKind::Cinematic));
        assert!(c.cinemachine3.is_empty() && c.cinemachine2.is_empty());
        let mut s = defaults(RigKind::ThirdPerson);
        s.orbit = true;
        s.noise = NoiseProfile::Handheld;
        let c = components_for(RigKind::ThirdPerson, &s);
        assert!(c.cinemachine3.contains(&"CinemachineOrbitalFollow".to_owned()));
        assert!(c.cinemachine3.contains(&"CinemachineBasicMultiChannelPerlin".to_owned()));
        let mut s = defaults(RigKind::SideScroller);
        s.bounds = Some(Bounds2 { min: [0.0, 0.0], max: [100.0, 30.0] });
        assert!(components_for(RigKind::SideScroller, &s).cinemachine3.contains(&"CinemachineConfiner2D".to_owned()));
        assert_eq!(NoiseProfile::Handheld.preset_asset().unwrap(), "Packages/com.unity.cinemachine/Presets/Noise/Handheld_normal_mild.asset");
    }

    #[test]
    fn plan_names_objects_expands_wildcard_blends_and_hands_off_cutscenes() {
        let mut cine = tp("intro");
        cine.kind = Some(RigKind::Cinematic);
        cine.follow = None;
        cine.cutscene = Some("opening".into());
        let s = CameraSet {
            default_state: Some("explore".into()),
            transitions: vec![
                Transition { from: "*".into(), to: "aim".into(), blend: 0.15, style: BlendStyle::EaseOut },
                Transition { from: "combat".into(), to: "aim".into(), blend: 0.05, style: BlendStyle::Cut },
            ],
            ..set(vec![tp("explore"), tp("combat"), tp("aim"), cine])
        };
        let p = plan(&s).unwrap();
        assert_eq!(p.root_name, "CameraRig_player");
        assert_eq!(p.rigs[0].object_name, "Rig_explore");
        assert_eq!(p.default_state, "explore");
        assert_eq!(p.blends_asset, "Assets/_Project/Cameras/player_Blends.asset");
        // explicit combat→aim (a cut) wins over the wildcard; every other rig gets the wildcard
        assert_eq!(blend_between(&p, "combat", "aim"), (BlendStyle::Cut, 0.0));
        assert_eq!(blend_between(&p, "explore", "aim"), (BlendStyle::EaseOut, 0.15));
        assert_eq!(blend_between(&p, "intro", "aim"), (BlendStyle::EaseOut, 0.15));
        assert_eq!(blend_between(&p, "aim", "explore"), (BlendStyle::EaseInOut, 0.5), "default blend");
        assert!(!p.blends.iter().any(|b| b.from == "Rig_aim" && b.to == "Rig_aim"));
        let c = p.rigs.iter().find(|r| r.id == "intro").unwrap();
        assert_eq!(c.cutscene_root.as_deref(), Some("Cutscene_opening"));
        assert_eq!(c.return_to.as_deref(), Some("explore"));
        assert!(p.rigs[0].priority < p.rigs[1].priority);
        // the JSON the bridge reads
        let j = serde_json::to_value(&p).unwrap();
        assert_eq!(j["rigs"][0]["settings"]["shoulderOffset"][0], 0.6f32 as f64);
        assert_eq!(j["rigs"][0]["kind"], "third-person");
        let explore_aim = j["blends"].as_array().unwrap().iter().find(|b| b["from"] == "Rig_explore" && b["to"] == "Rig_aim").unwrap();
        assert_eq!(explore_aim["style"], "ease-out");
        assert_eq!(j["blends"][0]["style"], "cut", "explicit pairs come first");
    }

    #[test]
    fn fixed_angle_offsets_and_rotations() {
        let mut s = defaults(RigKind::TopDown);
        s.pitch = 90.0;
        s.height = 10.0;
        let o = fixed_angle_offset(RigKind::TopDown, &s).unwrap();
        assert!((o[1] - 10.0).abs() < 1e-3 && o[0].abs() < 1e-3 && o[2].abs() < 1e-3, "straight down: {o:?}");
        s.pitch = 45.0;
        let o = fixed_angle_offset(RigKind::TopDown, &s).unwrap();
        assert!((o[1] - 10.0).abs() < 1e-3 && (o[2] + 10.0).abs() < 1e-2, "45° looks forward along +z from behind: {o:?}");
        // isometric: camera sits back along the view ray at `distance`
        let iso = defaults(RigKind::Isometric);
        let o = fixed_angle_offset(RigKind::Isometric, &iso).unwrap();
        let len = (o[0] * o[0] + o[1] * o[1] + o[2] * o[2]).sqrt();
        assert!((len - iso.distance).abs() < 1e-2, "{len}");
        assert!(o[0] < 0.0 && o[1] > 0.0 && o[2] < 0.0, "behind-left-above for yaw 45: {o:?}");
        let f = forward(ISO_PITCH, 45.0);
        assert!(((f[0] * f[0] + f[1] * f[1] + f[2] * f[2]).sqrt() - 1.0).abs() < 1e-5);
        let p = plan(&CameraSet { rigs: vec![RigSpec { kind: Some(RigKind::Isometric), ..tp("iso") }], ..set(vec![]) }).unwrap();
        assert_eq!(p.rigs[0].rotation_euler, Some([35.264, 45.0, 0.0]));
    }

    #[test]
    fn dead_zone_and_bounds_math() {
        let mut s = defaults(RigKind::SideScroller);
        s.ortho_size = 5.0;
        let v = view_size(&s, 2.0);
        assert_eq!(v, [20.0, 10.0]);
        let (dz, sz) = zone_world_sizes(&s, 2.0);
        assert!((dz[0] - 2.0).abs() < 1e-4 && (dz[1] - 2.0).abs() < 1e-4, "{dz:?}");
        assert!((sz[0] - 12.0).abs() < 1e-4, "{sz:?}");
        s.orthographic = false;
        s.distance = 10.0;
        s.fov = 90.0;
        let v = view_size(&s, 1.0);
        assert!((v[1] - 20.0).abs() < 1e-3, "2·d·tan(45°) = 20: {v:?}");
        let b = Bounds2 { min: [0.0, 0.0], max: [100.0, 30.0] };
        let t = camera_travel(&b, [20.0, 10.0]).unwrap();
        assert_eq!(t.min, [10.0, 5.0]);
        assert_eq!(t.max, [90.0, 25.0]);
        assert!(camera_travel(&b, [120.0, 10.0]).is_none());
        // a view taller than the level triggers a warning, not an error
        let mut r = tp("run");
        r.kind = Some(RigKind::SideScroller);
        r.ortho_size = Some(20.0);
        r.bounds = Some(Bounds2 { min: [0.0, 0.0], max: [200.0, 20.0] });
        let issues = validate(&set(vec![r]));
        assert!(!has_errors(&issues));
        assert!(issues.iter().any(|i| i.message.contains("larger than the bounds")), "{issues:?}");
    }

    #[test]
    fn blend_curves() {
        for st in [BlendStyle::EaseInOut, BlendStyle::EaseIn, BlendStyle::EaseOut, BlendStyle::Linear] {
            assert_eq!(st.weight(0.0), 0.0, "{st:?}");
            assert_eq!(st.weight(1.0), 1.0, "{st:?}");
            assert!(st.weight(0.25) <= st.weight(0.75));
        }
        assert_eq!(BlendStyle::Cut.weight(0.0), 1.0);
        assert!(BlendStyle::EaseIn.weight(0.5) < 0.5 && BlendStyle::EaseOut.weight(0.5) > 0.5);
        assert!((BlendStyle::EaseInOut.weight(0.5) - 0.5).abs() < 1e-6);
    }

    #[test]
    fn live_values_are_checked_and_written_back() {
        assert!(validate_live("fov", &json!(55)).is_ok());
        assert!(validate_live("fov", &json!(500)).is_err());
        assert!(validate_live("damping", &json!([0.1, 0.2])).is_err(), "needs 3 numbers");
        assert!(validate_live("deadZone", &json!([0.2, 1.5])).is_err());
        assert!(validate_live("position", &json!(1)).is_err());
        let mut s = set(vec![tp("explore")]);
        apply_live_value(&mut s, "explore", "damping", &json!([0.5, 0.5, 0.5])).unwrap();
        apply_live_value(&mut s, "explore", "fov", &json!(48.5)).unwrap();
        assert_eq!(s.rigs[0].damping, Some([0.5, 0.5, 0.5]));
        assert_eq!(s.rigs[0].fov, Some(48.5));
        assert!(apply_live_value(&mut s, "nope", "fov", &json!(50)).is_err());
        for (f, _) in LIVE_FIELDS {
            assert!(live_to_spec_field(f).is_some(), "{f}");
        }
        let a = live_args("player", "set", Some("explore"), Some("fov"), Some(json!(50))).unwrap();
        assert_eq!(a["rig"], "Rig_explore");
        assert_eq!(a["root"], "CameraRig_player");
        assert!(live_args("player", "set", Some("explore"), Some("fov"), Some(json!(900))).is_err());
        assert!(live_args("player", "fly", None, None, None).is_err());
        assert_eq!(preview_args("player", None, 5000, 10)["width"], 1920);
    }

    #[test]
    fn csharp_kit_matches_the_plan() {
        let enums = include_str!("../../studio-templates/starter/Cameras/CameraRigEnums.cs");
        let order = |name: &str| -> Vec<String> {
            let body = &enums[enums.find(&format!("enum {name}")).unwrap_or_else(|| panic!("{name}"))..];
            let body = &body[body.find('{').unwrap() + 1..body.find('}').unwrap()];
            body.split(',').map(|x| x.trim().to_owned()).filter(|x| !x.is_empty()).collect()
        };
        let pascal = |s: &str| s.split('-').map(|w| w[..1].to_uppercase() + &w[1..]).collect::<String>();
        let kinds: Vec<String> = RigKind::ALL.iter().map(|k| pascal(k.name())).collect();
        assert_eq!(order("CameraRigKind"), kinds);
        assert_eq!(order("CameraNoise"), ["None", "Handheld", "Strong"]);
        let styles: Vec<String> = [BlendStyle::Cut, BlendStyle::EaseInOut, BlendStyle::EaseIn, BlendStyle::EaseOut, BlendStyle::Linear].iter().map(|s| pascal(s.name())).collect();
        assert_eq!(order("CameraBlendStyle"), styles);
        // every resolved setting the bridge copies into StudioCameraRig exists as a field there
        let rig_cs = include_str!("../../studio-templates/starter/Cameras/StudioCameraRig.cs");
        let j = serde_json::to_value(defaults(RigKind::SideScroller)).unwrap();
        for key in j.as_object().unwrap().keys().filter(|k| *k != "bounds") {
            assert!(rig_cs.contains(&format!(" {key};")) || rig_cs.contains(&format!(" {key} =")), "StudioCameraRig.cs lacks `{key}`");
        }
        for key in ["followOffset", "fixedRotation", "rotationEuler", "cutsceneRoot", "returnTo", "useBounds", "bounds", "cinemachineDriven", "follow", "lookAt", "targets"] {
            assert!(rig_cs.contains(&format!(" {key};")) || rig_cs.contains(&format!(" {key} =")), "StudioCameraRig.cs lacks `{key}`");
        }
        let dir_cs = include_str!("../../studio-templates/starter/Cameras/StudioCameraDirector.cs");
        for key in ["startState", "cinemachineDriven", "targetCamera", "defaultBlend", "defaultStyle", "blends", "from", "to", "style", "time"] {
            assert!(dir_cs.contains(&format!(" {key};")) || dir_cs.contains(&format!(" {key} =")), "StudioCameraDirector.cs lacks `{key}`");
        }
    }

    #[test]
    fn save_list_find_round_trip() {
        let t = tempfile::tempdir().unwrap();
        let s = preset_set("cozy-isometric", "town").unwrap();
        let rel = save(t.path(), &s).unwrap();
        assert_eq!(rel, "Design/cameras/town.toml");
        let l = list(t.path());
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].set.as_ref().unwrap(), &s);
        assert!(find(t.path(), "town").is_ok());
        assert!(find(t.path(), "nope").is_err());
        std::fs::write(t.path().join("Design/cameras/broken.toml"), "name = ").unwrap();
        let l = list(t.path());
        assert!(l.iter().any(|e| e.name == "broken" && e.set.is_none() && has_errors(&e.issues)));
        assert!(save(t.path(), &CameraSet { name: "x y".into(), ..s }).is_err());
    }
    #[test]
    fn camera_replace_preserves_identity_and_rejects_stale_or_invalid_writes() {
        let root = tempfile::tempdir().unwrap();
        let set = preset_set("cozy-isometric", "town").unwrap();
        let original = save(root.path(), &set).unwrap();
        let selected = set_rel("review");
        std::fs::copy(root.path().join(&original), root.path().join(&selected)).unwrap();
        let baseline = std::fs::read_to_string(root.path().join(&selected)).unwrap();
        let edited = format!("# Designer note\n{baseline}");
        replace_selected(root.path(), &selected, &baseline, &edited).unwrap();
        assert!(replace_selected(root.path(), &selected, &baseline, &baseline).is_err());
        assert!(replace_selected(root.path(), &selected, &edited, "name =").is_err());
        assert_eq!(std::fs::read_to_string(root.path().join(&selected)).unwrap(), edited);
        assert_eq!(std::fs::read_to_string(root.path().join(&original)).unwrap(), baseline);
    }

}
