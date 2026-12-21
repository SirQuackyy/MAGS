//! VFX generator: Shuriken particle effects from presets + specs in `Design/vfx/<name>.toml`.
//!
//! A spec names a preset (explosion, muzzle flash, hit spark, smoke, fire, magic burst, trail,
//! dust puff, heal aura, rain, snow) and overrides any module value in the same shape as the
//! plan (`[main] lifetime = [0.4, 0.9]`, `[emission] bursts = [...]`, `[[sub_emitter]]` …). The
//! resolved [`VfxPlan`] is what the bridge's `vfx_build` turns into a ParticleSystem prefab
//! (every module set explicitly; textures from studio-media's procedural set), and what the
//! [`budget`] (peak particles, overdraw, texture size, sub-emitters per platform) and the
//! offline [`sketch`] thumbnail are computed from.
//!
//! VFX Graph is not authored (Shuriken only); with the Effekseer capability on, `.efk` effects
//! are the alternative path (see the effekseer skill).

use crate::engine::Studio;
use crate::events::Level;
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;
use std::time::Duration;

pub const SPECS_DIR: &str = "Design/vfx";
pub const ASSETS_ROOT: &str = "Assets/_Project/VFX";
pub const TEXTURES_DIR: &str = "Assets/_Project/VFX/Textures";
pub const MATERIALS_DIR: &str = "Assets/_Project/VFX/Materials";
pub const PLAN_VERSION: u32 = 1;
pub const MAX_SUB_EMITTERS: usize = 4;
/// Unity gradients hold at most 8 colour and 8 alpha keys.
pub const MAX_GRADIENT_KEYS: usize = 8;

/// Procedural textures studio-media generates (`Assets/_Project/VFX/Textures/vfx_<name>.png`).
pub const PROCEDURAL_TEXTURES: &[(&str, &str)] = &[
    ("soft_circle", "round soft blob — sparks, fire, snow, glows"),
    ("spark", "thin bright streak — hit sparks, rain (stretched)"),
    ("smoke", "noisy puff — smoke, dust"),
    ("ring", "soft ring — shockwaves, auras"),
    ("flare", "four-point star — magic, muzzle flash, pickups"),
];

pub fn texture_rel(name: &str) -> String {
    format!("{TEXTURES_DIR}/vfx_{name}.png")
}

// ------------------------------------------------------------------ plan types

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum Space {
    #[default]
    Local,
    World,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Main {
    pub duration: f64,
    pub looping: bool,
    pub prewarm: bool,
    /// `[min, max]` seconds.
    pub lifetime: [f64; 2],
    pub speed: [f64; 2],
    pub size: [f64; 2],
    /// Start rotation, degrees.
    pub rotation: [f64; 2],
    /// Start colour: random between the two (`#rrggbb` / `#rrggbbaa`).
    pub color: [String; 2],
    pub gravity: f64,
    pub max_particles: u32,
    pub simulation_space: Space,
    pub play_on_awake: bool,
}

impl Default for Main {
    fn default() -> Self {
        Main {
            duration: 1.0,
            looping: false,
            prewarm: false,
            lifetime: [0.5, 1.0],
            speed: [1.0, 2.0],
            size: [0.2, 0.4],
            rotation: [0.0, 0.0],
            color: ["#ffffff".into(), "#ffffff".into()],
            gravity: 0.0,
            max_particles: 100,
            simulation_space: Space::Local,
            play_on_awake: true,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Burst {
    pub time: f64,
    pub count: [u32; 2],
    pub cycles: u32,
    pub interval: f64,
}

impl Default for Burst {
    fn default() -> Self {
        Burst { time: 0.0, count: [10, 10], cycles: 1, interval: 0.1 }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Emission {
    /// Particles per second.
    pub rate: f64,
    /// Particles per metre moved (trails).
    pub rate_over_distance: f64,
    pub bursts: Vec<Burst>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ShapeKind {
    #[default]
    Sphere,
    Hemisphere,
    Cone,
    Box,
    Circle,
    Edge,
    Point,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Shape {
    pub kind: ShapeKind,
    pub radius: f64,
    /// Cone angle, degrees.
    pub angle: f64,
    /// Arc, degrees.
    pub arc: f64,
    /// Box size (metres).
    pub box_size: [f64; 3],
    /// 0 = emit from the surface, 1 = the whole volume.
    pub radius_thickness: f64,
    /// Shape rotation, degrees (e.g. `[90, 0, 0]` to emit downwards from a box).
    pub rotation: [f64; 3],
}

impl Default for Shape {
    fn default() -> Self {
        Shape { kind: ShapeKind::Sphere, radius: 0.2, angle: 25.0, arc: 360.0, box_size: [1.0, 1.0, 1.0], radius_thickness: 1.0, rotation: [0.0, 0.0, 0.0] }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GradKey {
    pub t: f64,
    pub color: String,
    #[serde(default = "one")]
    pub alpha: f64,
}

fn one() -> f64 {
    1.0
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Velocity {
    /// Linear drag (limit velocity over lifetime).
    pub drag: f64,
    /// Orbit around the Y axis (rad/s) — auras, magic swirls.
    pub orbital_y: f64,
    /// Push away from the centre.
    pub radial: f64,
    pub linear: [f64; 3],
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Noise {
    /// 0 = off.
    pub strength: f64,
    pub frequency: f64,
    pub scroll_speed: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum RenderMode {
    #[default]
    Billboard,
    Stretched,
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum BlendMode {
    #[default]
    Additive,
    Alpha,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Renderer {
    pub mode: RenderMode,
    pub blend: BlendMode,
    /// Stretched: length relative to the size.
    pub length_scale: f64,
    /// Stretched: extra length per unit of speed.
    pub velocity_scale: f64,
    pub sorting_order: i32,
    /// A procedural texture name or an `Assets/…png` path.
    pub texture: String,
}

impl Default for Renderer {
    fn default() -> Self {
        Renderer { mode: RenderMode::Billboard, blend: BlendMode::Additive, length_scale: 2.0, velocity_scale: 0.0, sorting_order: 0, texture: "soft_circle".into() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Trail {
    pub enabled: bool,
    pub lifetime: f64,
    /// Trail width relative to the particle size.
    pub width: f64,
    /// Share of particles with a trail (0..1).
    pub ratio: f64,
}

impl Default for Trail {
    fn default() -> Self {
        Trail { enabled: false, lifetime: 0.3, width: 0.5, ratio: 1.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Collision {
    pub enabled: bool,
    pub bounce: f64,
    pub dampen: f64,
    /// Lifetime lost per collision (1 = die on impact).
    pub lifetime_loss: f64,
}

impl Default for Collision {
    fn default() -> Self {
        Collision { enabled: false, bounce: 0.3, dampen: 0.2, lifetime_loss: 0.0 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum SubTrigger {
    Birth,
    #[default]
    Death,
    Collision,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubEmitterPlan {
    pub on: SubTrigger,
    pub inherit_color: bool,
    pub plan: Box<VfxPlan>,
}

/// A fully resolved effect: every module value the bridge sets.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VfxPlan {
    pub version: u32,
    pub name: String,
    /// Preset the plan started from (`custom` = none).
    pub kind: String,
    pub prefab_path: String,
    pub main: Main,
    pub emission: Emission,
    pub shape: Shape,
    /// Colour over lifetime (empty = off).
    pub color_over_life: Vec<GradKey>,
    /// Size over lifetime `[[t, multiplier], …]` (empty = off).
    pub size_over_life: Vec<[f64; 2]>,
    /// Rotation over lifetime, degrees per second `[min, max]`.
    pub rotation_speed: [f64; 2],
    pub velocity: Velocity,
    pub noise: Noise,
    pub renderer: Renderer,
    pub trail: Trail,
    pub collision: Collision,
    pub sub_emitters: Vec<SubEmitterPlan>,
}

impl Default for VfxPlan {
    fn default() -> Self {
        VfxPlan {
            version: PLAN_VERSION,
            name: String::new(),
            kind: "custom".into(),
            prefab_path: String::new(),
            main: Main::default(),
            emission: Emission { rate: 10.0, ..Default::default() },
            shape: Shape::default(),
            color_over_life: vec![],
            size_over_life: vec![],
            rotation_speed: [0.0, 0.0],
            velocity: Velocity::default(),
            noise: Noise::default(),
            renderer: Renderer::default(),
            trail: Trail::default(),
            collision: Collision::default(),
            sub_emitters: vec![],
        }
    }
}

// ------------------------------------------------------------------ presets

pub const PRESETS: &[(&str, &str)] = &[
    ("explosion", "Burst of hot sparks and fire with a smoke sub-emitter"),
    ("muzzle_flash", "Very short bright cone flash at a gun barrel"),
    ("hit_spark", "Stretched sparks spraying from an impact, with gravity"),
    ("smoke", "Looping soft smoke column (alpha blended)"),
    ("fire", "Looping flame with rising embers"),
    ("magic_burst", "Swirling burst of glowing motes with trails"),
    ("trail", "Particles emitted per metre moved — attach to a moving object"),
    ("dust_puff", "Low ground puff for landings and footsteps"),
    ("heal_aura", "Rising, orbiting green motes around a character"),
    ("rain", "Looping rain over a 20 m area with ground collisions"),
    ("snow", "Looping, slowly drifting snow over a 20 m area"),
];

fn gk(t: f64, color: &str, alpha: f64) -> GradKey {
    GradKey { t, color: color.into(), alpha }
}

fn c2(a: &str, b: &str) -> [String; 2] {
    [a.into(), b.into()]
}

/// The plan of a preset (`None` for unknown names).
pub fn preset(kind: &str) -> Option<VfxPlan> {
    let base = VfxPlan { kind: kind.into(), ..Default::default() };
    let p = match kind {
        "explosion" => VfxPlan {
            main: Main { duration: 1.0, lifetime: [0.4, 0.9], speed: [3.0, 8.0], size: [0.4, 1.2], rotation: [0.0, 360.0], color: c2("#fff2b0", "#ff7a1a"), gravity: 0.2, max_particles: 200, ..Default::default() },
            emission: Emission { rate: 0.0, rate_over_distance: 0.0, bursts: vec![Burst { time: 0.0, count: [30, 45], ..Default::default() }] },
            shape: Shape { kind: ShapeKind::Sphere, radius: 0.3, ..Default::default() },
            color_over_life: vec![gk(0.0, "#ffffff", 1.0), gk(0.25, "#ffb347", 1.0), gk(0.6, "#c0392b", 0.7), gk(1.0, "#2b2b2b", 0.0)],
            size_over_life: vec![[0.0, 0.6], [0.2, 1.0], [1.0, 0.4]],
            velocity: Velocity { drag: 2.0, ..Default::default() },
            noise: Noise { strength: 0.4, frequency: 0.8, scroll_speed: 0.0 },
            renderer: Renderer { texture: "soft_circle".into(), ..Default::default() },
            sub_emitters: vec![SubEmitterPlan {
                on: SubTrigger::Death,
                inherit_color: false,
                plan: Box::new(as_event_burst(scaled(preset("smoke").expect("smoke"), 0.5, true), SubTrigger::Death)),
            }],
            ..base
        },
        "muzzle_flash" => VfxPlan {
            main: Main { duration: 0.1, lifetime: [0.05, 0.1], speed: [0.0, 1.0], size: [0.3, 0.6], rotation: [0.0, 360.0], color: c2("#fff6c8", "#ffb347"), max_particles: 20, ..Default::default() },
            emission: Emission { rate: 0.0, rate_over_distance: 0.0, bursts: vec![Burst { time: 0.0, count: [3, 5], ..Default::default() }] },
            shape: Shape { kind: ShapeKind::Cone, radius: 0.02, angle: 10.0, ..Default::default() },
            size_over_life: vec![[0.0, 1.0], [1.0, 0.3]],
            renderer: Renderer { texture: "flare".into(), ..Default::default() },
            ..base
        },
        "hit_spark" => VfxPlan {
            main: Main { duration: 0.3, lifetime: [0.15, 0.35], speed: [4.0, 10.0], size: [0.03, 0.07], color: c2("#ffffff", "#ffd36b"), gravity: 1.0, max_particles: 40, ..Default::default() },
            emission: Emission { rate: 0.0, rate_over_distance: 0.0, bursts: vec![Burst { time: 0.0, count: [12, 20], ..Default::default() }] },
            shape: Shape { kind: ShapeKind::Cone, radius: 0.05, angle: 35.0, ..Default::default() },
            color_over_life: vec![gk(0.0, "#ffffff", 1.0), gk(1.0, "#ff8c00", 0.0)],
            velocity: Velocity { drag: 1.0, ..Default::default() },
            renderer: Renderer { mode: RenderMode::Stretched, length_scale: 2.5, velocity_scale: 0.05, texture: "spark".into(), ..Default::default() },
            ..base
        },
        "smoke" => VfxPlan {
            main: Main { duration: 3.0, looping: true, lifetime: [2.0, 3.5], speed: [0.3, 0.8], size: [0.8, 1.6], rotation: [0.0, 360.0], color: c2("#8a8a8a", "#5f5f5f"), gravity: -0.05, max_particles: 60, simulation_space: Space::World, ..Default::default() },
            emission: Emission { rate: 6.0, ..Default::default() },
            shape: Shape { kind: ShapeKind::Cone, radius: 0.3, angle: 15.0, ..Default::default() },
            color_over_life: vec![gk(0.0, "#ffffff", 0.0), gk(0.2, "#ffffff", 0.6), gk(1.0, "#ffffff", 0.0)],
            size_over_life: vec![[0.0, 0.5], [1.0, 1.5]],
            rotation_speed: [-20.0, 20.0],
            noise: Noise { strength: 0.3, frequency: 0.3, scroll_speed: 0.1 },
            renderer: Renderer { blend: BlendMode::Alpha, texture: "smoke".into(), ..Default::default() },
            ..base
        },
        "fire" => VfxPlan {
            main: Main { duration: 2.0, looping: true, lifetime: [0.6, 1.1], speed: [0.8, 1.6], size: [0.4, 0.8], rotation: [0.0, 360.0], color: c2("#ffd27a", "#ff5a1f"), gravity: -0.3, max_particles: 100, simulation_space: Space::World, ..Default::default() },
            emission: Emission { rate: 25.0, ..Default::default() },
            shape: Shape { kind: ShapeKind::Cone, radius: 0.25, angle: 10.0, ..Default::default() },
            color_over_life: vec![gk(0.0, "#fff2b0", 0.0), gk(0.15, "#ffb347", 1.0), gk(0.6, "#e8491d", 0.8), gk(1.0, "#3a1a10", 0.0)],
            size_over_life: vec![[0.0, 1.0], [1.0, 0.3]],
            rotation_speed: [-45.0, 45.0],
            noise: Noise { strength: 0.5, frequency: 1.0, scroll_speed: 0.5 },
            renderer: Renderer { texture: "soft_circle".into(), ..Default::default() },
            ..base
        },
        "magic_burst" => VfxPlan {
            main: Main { duration: 1.0, lifetime: [0.6, 1.2], speed: [1.0, 3.0], size: [0.1, 0.25], color: c2("#9d7bff", "#5be0ff"), max_particles: 150, ..Default::default() },
            emission: Emission { rate: 0.0, rate_over_distance: 0.0, bursts: vec![Burst { time: 0.0, count: [40, 60], ..Default::default() }] },
            shape: Shape { kind: ShapeKind::Sphere, radius: 0.2, ..Default::default() },
            color_over_life: vec![gk(0.0, "#ffffff", 1.0), gk(0.5, "#ffffff", 0.8), gk(1.0, "#ffffff", 0.0)],
            size_over_life: vec![[0.0, 1.0], [1.0, 0.0]],
            velocity: Velocity { orbital_y: 2.0, drag: 1.0, ..Default::default() },
            noise: Noise { strength: 0.6, frequency: 1.2, scroll_speed: 0.0 },
            renderer: Renderer { texture: "flare".into(), ..Default::default() },
            trail: Trail { enabled: true, lifetime: 0.3, width: 0.5, ratio: 0.5 },
            ..base
        },
        "trail" => VfxPlan {
            main: Main { duration: 1.0, looping: true, lifetime: [0.3, 0.5], speed: [0.0, 0.2], size: [0.15, 0.25], color: c2("#ffffff", "#bfe3ff"), max_particles: 200, simulation_space: Space::World, ..Default::default() },
            emission: Emission { rate: 0.0, rate_over_distance: 20.0, bursts: vec![] },
            shape: Shape { kind: ShapeKind::Point, radius: 0.01, ..Default::default() },
            size_over_life: vec![[0.0, 1.0], [1.0, 0.0]],
            color_over_life: vec![gk(0.0, "#ffffff", 1.0), gk(1.0, "#ffffff", 0.0)],
            renderer: Renderer { texture: "soft_circle".into(), ..Default::default() },
            ..base
        },
        "dust_puff" => VfxPlan {
            main: Main { duration: 0.6, lifetime: [0.5, 0.9], speed: [0.5, 1.5], size: [0.3, 0.6], rotation: [0.0, 360.0], color: c2("#c9b79c", "#a89276"), gravity: 0.1, max_particles: 30, ..Default::default() },
            emission: Emission { rate: 0.0, rate_over_distance: 0.0, bursts: vec![Burst { time: 0.0, count: [8, 12], ..Default::default() }] },
            shape: Shape { kind: ShapeKind::Circle, radius: 0.3, rotation: [-90.0, 0.0, 0.0], ..Default::default() },
            color_over_life: vec![gk(0.0, "#ffffff", 0.6), gk(1.0, "#ffffff", 0.0)],
            size_over_life: vec![[0.0, 0.6], [1.0, 1.4]],
            velocity: Velocity { drag: 3.0, ..Default::default() },
            renderer: Renderer { blend: BlendMode::Alpha, texture: "smoke".into(), ..Default::default() },
            ..base
        },
        "heal_aura" => VfxPlan {
            main: Main { duration: 2.0, looping: true, lifetime: [1.0, 1.6], speed: [0.2, 0.5], size: [0.08, 0.18], color: c2("#7dffa1", "#d4ffb0"), gravity: -0.2, max_particles: 60, ..Default::default() },
            emission: Emission { rate: 20.0, ..Default::default() },
            shape: Shape { kind: ShapeKind::Circle, radius: 0.6, rotation: [-90.0, 0.0, 0.0], ..Default::default() },
            color_over_life: vec![gk(0.0, "#ffffff", 0.0), gk(0.3, "#ffffff", 1.0), gk(1.0, "#ffffff", 0.0)],
            velocity: Velocity { orbital_y: 1.5, ..Default::default() },
            renderer: Renderer { texture: "flare".into(), ..Default::default() },
            ..base
        },
        "rain" => VfxPlan {
            main: Main { duration: 5.0, looping: true, prewarm: true, lifetime: [0.8, 1.2], speed: [12.0, 16.0], size: [0.03, 0.05], color: c2("#bcd3ff", "#8fb3ff"), gravity: 1.0, max_particles: 1500, simulation_space: Space::World, ..Default::default() },
            emission: Emission { rate: 400.0, ..Default::default() },
            shape: Shape { kind: ShapeKind::Box, box_size: [20.0, 20.0, 0.1], rotation: [90.0, 0.0, 0.0], ..Default::default() },
            renderer: Renderer { mode: RenderMode::Stretched, blend: BlendMode::Alpha, length_scale: 6.0, texture: "spark".into(), ..Default::default() },
            collision: Collision { enabled: true, bounce: 0.0, dampen: 1.0, lifetime_loss: 1.0 },
            ..base
        },
        "snow" => VfxPlan {
            main: Main { duration: 5.0, looping: true, prewarm: true, lifetime: [6.0, 9.0], speed: [0.5, 1.0], size: [0.05, 0.12], color: c2("#ffffff", "#e6f0ff"), gravity: 0.05, max_particles: 1500, simulation_space: Space::World, ..Default::default() },
            emission: Emission { rate: 120.0, ..Default::default() },
            shape: Shape { kind: ShapeKind::Box, box_size: [20.0, 20.0, 0.1], rotation: [90.0, 0.0, 0.0], ..Default::default() },
            noise: Noise { strength: 0.3, frequency: 0.2, scroll_speed: 0.1 },
            renderer: Renderer { blend: BlendMode::Alpha, texture: "soft_circle".into(), ..Default::default() },
            ..base
        },
        _ => return None,
    };
    Some(p)
}

/// Death / collision sub-emitters only emit their bursts (Unity ignores a sub-system's rate for
/// those triggers): turn a rate-based preset into one burst of what it would have emitted.
pub fn as_event_burst(mut p: VfxPlan, on: SubTrigger) -> VfxPlan {
    if on == SubTrigger::Birth {
        return p;
    }
    if p.emission.bursts.is_empty() {
        let n = ((p.emission.rate + p.emission.rate_over_distance) * p.main.lifetime[1] * 0.5).ceil().max(1.0) as u32;
        p.emission.bursts = vec![Burst { time: 0.0, count: [n.max(1), n.max(1)], cycles: 1, interval: 0.1 }];
    }
    p.emission.rate = 0.0;
    p.emission.rate_over_distance = 0.0;
    p.main.looping = false;
    p.main.prewarm = false;
    p.main.duration = p.main.duration.min(p.main.lifetime[1].max(0.1));
    p
}

/// Scale counts (bursts, rates, max particles) of a plan, optionally dropping its own sub-emitters.
fn scaled(mut p: VfxPlan, k: f64, flat: bool) -> VfxPlan {
    let sc = |v: u32| ((v as f64 * k).round() as u32).max(1);
    p.emission.rate *= k;
    p.emission.rate_over_distance *= k;
    for b in &mut p.emission.bursts {
        b.count = [sc(b.count[0]), sc(b.count[1])];
    }
    p.main.max_particles = sc(p.main.max_particles);
    if flat {
        p.sub_emitters.clear();
    }
    p
}

// ------------------------------------------------------------------ spec

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubEmitterSpec {
    #[serde(default)]
    pub on: SubTrigger,
    pub preset: String,
    /// Multiplies the preset's counts (bursts, rates, max particles).
    #[serde(default = "one")]
    pub scale: f64,
    #[serde(default)]
    pub inherit_color: bool,
    /// Module overrides for the sub-effect (same keys as the top level).
    #[serde(default, skip_serializing_if = "toml::Table::is_empty")]
    pub overrides: toml::Table,
}

/// `Design/vfx/<name>.toml`: a preset + overrides.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct VfxSpec {
    pub name: String,
    pub preset: Option<String>,
    pub prefab: Option<String>,
    pub description: String,
    /// `None` keeps the preset's sub-emitters; `Some([])` removes them.
    pub sub_emitters: Option<Vec<SubEmitterSpec>>,
    /// Module overrides: `main`, `emission`, `shape`, `color_over_life`, `size_over_life`,
    /// `rotation_speed`, `velocity`, `noise`, `renderer`, `trail`, `collision`.
    pub overrides: toml::Table,
}

const MODULE_KEYS: &[&str] = &["main", "emission", "shape", "color_over_life", "size_over_life", "rotation_speed", "velocity", "noise", "renderer", "trail", "collision"];

pub fn parse(text: &str) -> Result<VfxSpec> {
    let mut t: toml::Table = text.parse().map_err(|e| anyhow::anyhow!("vfx spec: {e}"))?;
    let mut take_str = |k: &str| -> Result<Option<String>> {
        match t.remove(k) {
            None => Ok(None),
            Some(toml::Value::String(s)) => Ok(Some(s)),
            Some(v) => bail!("vfx spec: `{k}` must be a string, got {v}"),
        }
    };
    let name = take_str("name")?.unwrap_or_default();
    let preset = take_str("preset")?;
    let prefab = take_str("prefab")?;
    let description = take_str("description")?.unwrap_or_default();
    let sub_emitters = match t.remove("sub_emitter") {
        None => None,
        Some(v) => Some(v.try_into::<Vec<SubEmitterSpec>>().map_err(|e| anyhow::anyhow!("vfx spec: sub_emitter: {e}"))?),
    };
    for k in t.keys() {
        if !MODULE_KEYS.contains(&k.as_str()) {
            bail!("vfx spec: unknown key `{k}` (name, preset, prefab, description, sub_emitter, {})", MODULE_KEYS.join(", "));
        }
    }
    Ok(VfxSpec { name, preset, prefab, description, sub_emitters, overrides: t })
}

pub fn to_toml(s: &VfxSpec) -> Result<String> {
    let mut t = toml::Table::new();
    t.insert("name".into(), toml::Value::String(s.name.clone()));
    if let Some(p) = &s.preset {
        t.insert("preset".into(), toml::Value::String(p.clone()));
    }
    if let Some(p) = &s.prefab {
        t.insert("prefab".into(), toml::Value::String(p.clone()));
    }
    if !s.description.is_empty() {
        t.insert("description".into(), toml::Value::String(s.description.clone()));
    }
    for (k, v) in &s.overrides {
        t.insert(k.clone(), v.clone());
    }
    if let Some(subs) = &s.sub_emitters {
        t.insert("sub_emitter".into(), toml::Value::try_from(subs)?);
    }
    Ok(toml::to_string_pretty(&t)?)
}

pub fn valid_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Deep-merge `over` into `base` (tables merge, everything else replaces).
pub fn merge(base: &mut toml::Value, over: &toml::Value) {
    match (base, over) {
        (toml::Value::Table(b), toml::Value::Table(o)) => {
            for (k, v) in o {
                match b.get_mut(k) {
                    Some(bv) => merge(bv, v),
                    None => {
                        b.insert(k.clone(), v.clone());
                    }
                }
            }
        }
        (b, o) => *b = o.clone(),
    }
}

fn apply_overrides(base: VfxPlan, over: &toml::Table) -> Result<VfxPlan> {
    if over.is_empty() {
        return Ok(base);
    }
    let mut v = toml::Value::try_from(&base)?;
    merge(&mut v, &toml::Value::Table(over.clone()));
    v.try_into::<VfxPlan>().map_err(|e| anyhow::anyhow!("override: {e}"))
}

/// Resolve a spec into a plan (preset → overrides → sub-emitters). Does not validate ranges.
pub fn resolve(s: &VfxSpec) -> Result<VfxPlan> {
    let base = match s.preset.as_deref() {
        None | Some("custom") => VfxPlan::default(),
        Some(p) => preset(p).with_context(|| format!("unknown preset `{p}` (one of {})", PRESETS.iter().map(|x| x.0).collect::<Vec<_>>().join(", ")))?,
    };
    let mut p = apply_overrides(base, &s.overrides)?;
    p.version = PLAN_VERSION;
    p.name = s.name.clone();
    p.kind = s.preset.clone().unwrap_or_else(|| "custom".into());
    p.prefab_path = s.prefab.clone().unwrap_or_else(|| format!("{ASSETS_ROOT}/{}.prefab", s.name));
    if let Some(subs) = &s.sub_emitters {
        p.sub_emitters = subs
            .iter()
            .enumerate()
            .map(|(i, se)| -> Result<SubEmitterPlan> {
                let base = preset(&se.preset).with_context(|| format!("sub_emitter {i}: unknown preset `{}`", se.preset))?;
                let mut sp = as_event_burst(apply_overrides(scaled(base, se.scale, true), &se.overrides).with_context(|| format!("sub_emitter {i}"))?, se.on);
                sp.name = format!("{}_{}{}", s.name, se.preset, i);
                sp.kind = se.preset.clone();
                sp.prefab_path = String::new();
                sp.sub_emitters.clear();
                Ok(SubEmitterPlan { on: se.on, inherit_color: se.inherit_color, plan: Box::new(sp) })
            })
            .collect::<Result<Vec<_>>>()?;
    }
    for (i, se) in p.sub_emitters.iter_mut().enumerate() {
        if se.plan.name.is_empty() || !se.plan.name.starts_with(&s.name) {
            se.plan.name = format!("{}_{}{}", s.name, se.plan.kind, i);
        }
        se.plan.prefab_path = String::new();
    }
    Ok(p)
}

/// `#rgb`, `#rrggbb` or `#rrggbbaa` → RGBA 0..1.
pub fn parse_color(c: &str) -> Option<[f64; 4]> {
    let h = c.strip_prefix('#')?;
    let byte = |i: usize| u8::from_str_radix(h.get(i..i + 2)?, 16).ok().map(|v| v as f64 / 255.0);
    match h.len() {
        3 => {
            let d = |i: usize| u8::from_str_radix(&h[i..i + 1].repeat(2), 16).ok().map(|v| v as f64 / 255.0);
            Some([d(0)?, d(1)?, d(2)?, 1.0])
        }
        6 => Some([byte(0)?, byte(2)?, byte(4)?, 1.0]),
        8 => Some([byte(0)?, byte(2)?, byte(4)?, byte(6)?]),
        _ => None,
    }
}

fn is_texture_ref(t: &str) -> bool {
    if PROCEDURAL_TEXTURES.iter().any(|(n, _)| *n == t) {
        return true;
    }
    let l = t.to_ascii_lowercase();
    t.starts_with("Assets/") && !t.contains("..") && !t.contains('\\') && [".png", ".tga", ".psd", ".jpg", ".exr", ".tif"].iter().any(|e| l.ends_with(e))
}

/// Range checks on a resolved plan (errors). `depth` 0 = the top effect.
pub fn validate_plan(p: &VfxPlan) -> Vec<String> {
    let mut out = vec![];
    check(p, "", 0, &mut out);
    out
}

fn check(p: &VfxPlan, at: &str, depth: usize, out: &mut Vec<String>) {
    let mut err = |m: String| out.push(format!("{at}{m}"));
    let range = |what: &str, v: [f64; 2], lo: f64, hi: f64, err: &mut dyn FnMut(String)| {
        if !(lo..=hi).contains(&v[0]) || !(lo..=hi).contains(&v[1]) {
            err(format!("{what} {v:?} must be within {lo}..{hi}"));
        } else if v[0] > v[1] {
            err(format!("{what} [min, max] has min > max"));
        }
    };
    if depth == 0 {
        if !valid_name(&p.name) {
            err(format!("name `{}` must be 1–64 letters, digits, _ or -", p.name));
        }
        if !p.prefab_path.starts_with("Assets/") || !p.prefab_path.ends_with(".prefab") || p.prefab_path.contains("..") || p.prefab_path.contains('\\') {
            err(format!("prefab `{}` must be an Assets/….prefab path", p.prefab_path));
        }
    }
    let m = &p.main;
    if !(0.05..=60.0).contains(&m.duration) {
        err(format!("main.duration {} must be 0.05..60 s", m.duration));
    }
    range("main.lifetime", m.lifetime, 0.01, 60.0, &mut err);
    range("main.speed", m.speed, -100.0, 100.0, &mut err);
    range("main.size", m.size, 0.001, 50.0, &mut err);
    range("main.rotation", m.rotation, -720.0, 720.0, &mut err);
    if !(-10.0..=10.0).contains(&m.gravity) {
        err(format!("main.gravity {} must be -10..10", m.gravity));
    }
    if !(1..=100_000).contains(&m.max_particles) {
        err(format!("main.max_particles {} must be 1..100000", m.max_particles));
    }
    for c in &m.color {
        if parse_color(c).is_none() {
            err(format!("main.color `{c}` is not #rrggbb or #rrggbbaa"));
        }
    }
    if !(0.0..=10_000.0).contains(&p.emission.rate) || !(0.0..=1000.0).contains(&p.emission.rate_over_distance) {
        err("emission.rate must be 0..10000 and rate_over_distance 0..1000".into());
    }
    if p.emission.bursts.len() > 8 {
        err(format!("{} bursts (max 8)", p.emission.bursts.len()));
    }
    for (i, b) in p.emission.bursts.iter().enumerate() {
        if b.count[0] > b.count[1] || b.count[1] > 10_000 {
            err(format!("emission.bursts[{i}].count must be [min ≤ max ≤ 10000]"));
        }
        if b.time < 0.0 || b.time > m.duration {
            err(format!("emission.bursts[{i}].time {} must be within the duration (0..{})", b.time, m.duration));
        }
        if b.cycles == 0 || b.cycles > 100 || !(0.01..=60.0).contains(&b.interval) {
            err(format!("emission.bursts[{i}]: cycles 1..100, interval 0.01..60"));
        }
    }
    if p.emission.rate == 0.0 && p.emission.rate_over_distance == 0.0 && p.emission.bursts.is_empty() {
        err("nothing is emitted — set emission.rate, rate_over_distance or bursts".into());
    }
    let s = &p.shape;
    if !(0.0..=100.0).contains(&s.radius) || !(0.0..=90.0).contains(&s.angle) || !(0.0..=360.0).contains(&s.arc) || !(0.0..=1.0).contains(&s.radius_thickness) {
        err("shape: radius 0..100, angle 0..90, arc 0..360, radius_thickness 0..1".into());
    }
    if s.box_size.iter().any(|v| !(0.0..=1000.0).contains(v)) {
        err("shape.box_size values must be 0..1000".into());
    }
    if p.color_over_life.len() > MAX_GRADIENT_KEYS {
        err(format!("color_over_life has {} keys (Unity gradients hold at most {MAX_GRADIENT_KEYS})", p.color_over_life.len()));
    }
    let mut last = -1.0;
    for k in &p.color_over_life {
        if !(0.0..=1.0).contains(&k.t) || k.t < last {
            err("color_over_life keys need t in 0..1, in increasing order".into());
            break;
        }
        last = k.t;
        if parse_color(&k.color).is_none() || !(0.0..=1.0).contains(&k.alpha) {
            err(format!("color_over_life key at {}: colour #rrggbb and alpha 0..1", k.t));
        }
    }
    let mut last = -1.0;
    for k in &p.size_over_life {
        if !(0.0..=1.0).contains(&k[0]) || k[0] < last || !(0.0..=10.0).contains(&k[1]) {
            err("size_over_life keys are [t 0..1 increasing, multiplier 0..10]".into());
            break;
        }
        last = k[0];
    }
    range("rotation_speed", p.rotation_speed, -3600.0, 3600.0, &mut err);
    let r = &p.renderer;
    if !is_texture_ref(&r.texture) {
        err(format!("renderer.texture `{}` must be one of {} or an Assets/….png", r.texture, PROCEDURAL_TEXTURES.iter().map(|x| x.0).collect::<Vec<_>>().join(", ")));
    }
    if !(0.0..=50.0).contains(&r.length_scale) || !(0.0..=10.0).contains(&r.velocity_scale) {
        err("renderer: length_scale 0..50, velocity_scale 0..10".into());
    }
    if !(-32768..=32767).contains(&r.sorting_order) {
        err("renderer.sorting_order must fit a 16-bit integer".into());
    }
    if p.trail.enabled && (!(0.01..=10.0).contains(&p.trail.lifetime) || !(0.0..=5.0).contains(&p.trail.width) || !(0.0..=1.0).contains(&p.trail.ratio)) {
        err("trail: lifetime 0.01..10, width 0..5, ratio 0..1".into());
    }
    if p.collision.enabled && (!(0.0..=2.0).contains(&p.collision.bounce) || !(0.0..=1.0).contains(&p.collision.dampen) || !(0.0..=1.0).contains(&p.collision.lifetime_loss)) {
        err("collision: bounce 0..2, dampen 0..1, lifetime_loss 0..1".into());
    }
    if !(0.0..=10.0).contains(&p.noise.strength) || !(0.0..=10.0).contains(&p.noise.frequency) {
        err("noise: strength 0..10, frequency 0..10".into());
    }
    if p.sub_emitters.len() > MAX_SUB_EMITTERS {
        err(format!("{} sub-emitters (max {MAX_SUB_EMITTERS})", p.sub_emitters.len()));
    }
    if depth > 0 && !p.sub_emitters.is_empty() {
        err("sub-emitters cannot have their own sub-emitters".into());
    }
    if p.sub_emitters.iter().any(|s| s.on == SubTrigger::Collision) && !p.collision.enabled {
        err("a collision sub-emitter needs collision.enabled = true".into());
    }
    for (i, se) in p.sub_emitters.iter().enumerate() {
        check(&se.plan, &format!("sub_emitter[{i}] ({}): ", se.plan.kind), depth + 1, out);
    }
}

/// Parse + resolve + validate: the plan or every problem.
pub fn plan(s: &VfxSpec) -> Result<VfxPlan> {
    let p = resolve(s)?;
    let problems = validate_plan(&p);
    if !problems.is_empty() {
        bail!("vfx `{}` has {} problem(s):\n- {}", s.name, problems.len(), problems.join("\n- "));
    }
    Ok(p)
}

/// Procedural textures a plan (and its sub-emitters) needs.
pub fn procedural_textures(p: &VfxPlan) -> Vec<String> {
    let mut v = vec![];
    let mut add = |t: &str| {
        if PROCEDURAL_TEXTURES.iter().any(|(n, _)| *n == t) && !v.iter().any(|x: &String| x == t) {
            v.push(t.to_owned());
        }
    };
    add(&p.renderer.texture);
    for s in &p.sub_emitters {
        add(&s.plan.renderer.texture);
    }
    v
}

// ------------------------------------------------------------------ budget

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Mobile,
    Desktop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Status {
    Ok,
    Warn,
    Over,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BudgetLine {
    pub metric: &'static str,
    pub value: f64,
    pub limit: f64,
    pub status: Status,
    pub hint: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Budget {
    pub platform: Platform,
    pub status: Status,
    pub peak_particles: u32,
    /// Estimated screen fills drawn per frame at 8 m (1.0 = every pixel once).
    pub overdraw: f64,
    pub lines: Vec<BudgetLine>,
}

/// Limits per platform: (particles, overdraw screens, texture px, sub-emitters).
pub fn limits(p: Platform) -> (f64, f64, f64, f64) {
    match p {
        Platform::Mobile => (300.0, 1.5, 256.0, 1.0),
        Platform::Desktop => (2000.0, 4.0, 1024.0, 3.0),
    }
}

/// Peak simultaneous particles of one system (bursts all alive at once, continuous emission
/// over the longest lifetime), capped by `max_particles`.
pub fn peak_particles(p: &VfxPlan) -> u32 {
    let life = p.main.lifetime[1];
    let mut n = p.emission.rate * life;
    // rate over distance: assume a 5 m/s mover
    n += p.emission.rate_over_distance * 5.0 * life;
    for b in &p.emission.bursts {
        let alive_cycles = if b.cycles <= 1 { 1.0 } else { (life / b.interval).ceil().clamp(1.0, b.cycles as f64) };
        n += b.count[1] as f64 * alive_cycles;
    }
    (n.ceil() as u32).min(p.main.max_particles)
}

fn mean_size_multiplier(p: &VfxPlan) -> f64 {
    if p.size_over_life.len() < 2 {
        return p.size_over_life.first().map(|k| k[1]).unwrap_or(1.0);
    }
    // trapezoid over t ∈ [first, last], clamped ends
    let k = &p.size_over_life;
    let mut area = k[0][1] * k[0][0];
    for w in k.windows(2) {
        area += (w[1][0] - w[0][0]) * (w[0][1] + w[1][1]) / 2.0;
    }
    area += k[k.len() - 1][1] * (1.0 - k[k.len() - 1][0]);
    area
}

/// Screen fraction one average particle of `p` covers at 8 m with a 60° vertical FOV, 16:9.
pub fn particle_screen_fraction(p: &VfxPlan) -> f64 {
    let size = (p.main.size[0] + p.main.size[1]) / 2.0 * mean_size_multiplier(p);
    let h = 2.0 * 8.0 * (30f64).to_radians().tan();
    let w = h * 16.0 / 9.0;
    let len = match p.renderer.mode {
        RenderMode::Stretched => (p.renderer.length_scale + p.renderer.velocity_scale * (p.main.speed[0] + p.main.speed[1]) / 2.0).max(1.0),
        _ => 1.0,
    };
    // soft sprites cover ~70 % of their quad; clamp one particle at a full screen
    (size * size * len * 0.7 / (w * h)).min(1.0)
}

fn sub_peak(parent_peak: u32, se: &SubEmitterPlan) -> u32 {
    let per_event = peak_particles(&se.plan) as f64;
    let events = match se.on {
        SubTrigger::Birth | SubTrigger::Death => parent_peak as f64,
        SubTrigger::Collision => parent_peak as f64 * 0.5,
    };
    ((events * per_event).ceil() as u32).min(se.plan.main.max_particles)
}

fn status(v: f64, limit: f64) -> Status {
    if v > limit {
        Status::Over
    } else if v > limit * 0.75 {
        Status::Warn
    } else {
        Status::Ok
    }
}

/// Cost estimate of a plan for `platform`. `texture_px` overrides the texture size (bridge
/// report for asset textures; procedural textures are 128 px).
pub fn budget(p: &VfxPlan, platform: Platform, texture_px: Option<u32>) -> Budget {
    let (lp, lo, lt, ls) = limits(platform);
    let mut peak = peak_particles(p) as f64;
    let mut overdraw = peak * particle_screen_fraction(p);
    if p.trail.enabled {
        // a trail ribbon costs about as much as another particle stretched over its lifetime
        overdraw += peak * p.trail.ratio * particle_screen_fraction(p) * (1.0 + p.trail.lifetime * 2.0) * p.trail.width;
    }
    let parent = peak as u32;
    for se in &p.sub_emitters {
        let n = sub_peak(parent, se) as f64;
        peak += n;
        overdraw += n * particle_screen_fraction(&se.plan);
    }
    let tex = texture_px.map(|t| t as f64).unwrap_or(if is_procedural(&p.renderer.texture) { 128.0 } else { 512.0 });
    let subs = p.sub_emitters.len() as f64;
    let lines = vec![
        BudgetLine { metric: "particles", value: peak.round(), limit: lp, status: status(peak, lp), hint: "lower max_particles, burst counts or emission.rate".into() },
        BudgetLine {
            metric: "overdraw",
            value: (overdraw * 100.0).round() / 100.0,
            limit: lo,
            status: status(overdraw, lo),
            hint: "smaller or fewer particles; alpha-heavy smoke is the usual culprit".into(),
        },
        BudgetLine { metric: "texture", value: tex, limit: lt, status: status(tex, lt), hint: "use a smaller texture (procedural textures are 128 px)".into() },
        BudgetLine { metric: "sub-emitters", value: subs, limit: ls, status: if subs > ls { Status::Over } else { Status::Ok }, hint: "each sub-emitter is another particle system".into() },
    ];
    let st = lines.iter().map(|l| l.status).max().unwrap_or(Status::Ok);
    Budget { platform, status: st, peak_particles: peak.round() as u32, overdraw: (overdraw * 100.0).round() / 100.0, lines }
}

fn is_procedural(t: &str) -> bool {
    PROCEDURAL_TEXTURES.iter().any(|(n, _)| *n == t)
}

// ------------------------------------------------------------------ sketch (offline thumbnail)

/// One sprite of the offline thumbnail: position in metres (side view, x right, y up),
/// radius in metres, RGBA 0..1.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct SketchSprite {
    pub x: f64,
    pub y: f64,
    pub r: f64,
    pub rgba: [f64; 4],
    /// Stretch along the velocity (1 = round).
    pub stretch: f64,
    pub angle: f64,
}

struct Rng(u64);

impl Rng {
    fn f(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }
    fn range(&mut self, r: [f64; 2]) -> f64 {
        r[0] + (r[1] - r[0]) * self.f()
    }
}

fn lerp_color(p: &VfxPlan, start: [f64; 4], age: f64) -> [f64; 4] {
    if p.color_over_life.is_empty() {
        return start;
    }
    let keys = &p.color_over_life;
    let (mut a, mut b) = (&keys[0], &keys[keys.len() - 1]);
    for w in keys.windows(2) {
        if age >= w[0].t && age <= w[1].t {
            a = &w[0];
            b = &w[1];
            break;
        }
    }
    let f = if (b.t - a.t).abs() < 1e-9 { 0.0 } else { ((age - a.t) / (b.t - a.t)).clamp(0.0, 1.0) };
    let ca = parse_color(&a.color).unwrap_or([1.0; 4]);
    let cb = parse_color(&b.color).unwrap_or([1.0; 4]);
    let k = |i: usize| ca[i] + (cb[i] - ca[i]) * f;
    let alpha = a.alpha + (b.alpha - a.alpha) * f;
    [start[0] * k(0), start[1] * k(1), start[2] * k(2), start[3] * alpha]
}

fn size_mult(p: &VfxPlan, age: f64) -> f64 {
    let k = &p.size_over_life;
    if k.is_empty() {
        return 1.0;
    }
    if age <= k[0][0] {
        return k[0][1];
    }
    for w in k.windows(2) {
        if age <= w[1][0] {
            let f = if (w[1][0] - w[0][0]).abs() < 1e-9 { 0.0 } else { (age - w[0][0]) / (w[1][0] - w[0][0]) };
            return w[0][1] + (w[1][1] - w[0][1]) * f;
        }
    }
    k[k.len() - 1][1]
}

/// A deterministic side-view approximation of the effect at time `t` (seconds) — no Unity
/// needed. Good enough for a gallery thumbnail; `vfx_preview` renders the real thing.
pub fn sketch(p: &VfxPlan, t: f64, seed: u64) -> Vec<SketchSprite> {
    let mut out = vec![];
    sketch_into(p, t, seed, [0.0, 0.0], None, &mut out);
    out.truncate(2000);
    out
}

fn sketch_into(p: &VfxPlan, t: f64, seed: u64, origin: [f64; 2], inherit: Option<[f64; 4]>, out: &mut Vec<SketchSprite>) {
    let mut rng = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    // emission times
    let mut births: Vec<f64> = vec![];
    for b in &p.emission.bursts {
        for c in 0..b.cycles.max(1) {
            let bt = b.time + c as f64 * b.interval;
            let n = (b.count[0] + b.count[1]) / 2;
            births.extend(std::iter::repeat_n(bt, n as usize));
        }
    }
    let mut rate = p.emission.rate + p.emission.rate_over_distance * 5.0;
    if rate > 0.0 {
        rate = rate.min(400.0);
        let start = if p.main.prewarm || p.main.looping { (t - p.main.lifetime[1]).max(-p.main.lifetime[1]) } else { 0.0 };
        let end = if p.main.looping { t } else { t.min(p.main.duration) };
        let mut bt = start;
        while bt <= end && births.len() < 4000 {
            births.push(bt);
            bt += 1.0 / rate;
        }
    }
    let g = p.main.gravity * 9.81;
    let max = p.main.max_particles as usize;
    let mut alive = 0;
    for b in births {
        let life = rng.range(p.main.lifetime);
        let speed = rng.range(p.main.speed);
        let size = rng.range(p.main.size);
        let mix = rng.f();
        let age_s = t - b;
        // shape: emission direction and offset in the side view
        let (dir, off) = shape_sample(&p.shape, &mut rng);
        if age_s < 0.0 || age_s > life || alive >= max {
            continue;
        }
        alive += 1;
        let age = age_s / life;
        let drag = (-p.velocity.drag * age_s).exp();
        let travel = if p.velocity.drag > 0.0 { speed * (1.0 - drag) / p.velocity.drag } else { speed * age_s };
        let swirl = p.velocity.orbital_y * age_s;
        let noise = p.noise.strength * ((b * 13.1 + age_s * p.noise.frequency * 6.0).sin() * 0.3);
        let x = origin[0] + off[0] + dir[0] * travel * swirl.cos() + noise;
        let y = origin[1] + off[1] + dir[1] * travel - 0.5 * g * age_s * age_s;
        let c0 = parse_color(&p.main.color[0]).unwrap_or([1.0; 4]);
        let c1 = parse_color(&p.main.color[1]).unwrap_or([1.0; 4]);
        let start = inherit.unwrap_or([c0[0] + (c1[0] - c0[0]) * mix, c0[1] + (c1[1] - c0[1]) * mix, c0[2] + (c1[2] - c0[2]) * mix, c0[3] + (c1[3] - c0[3]) * mix]);
        let rgba = lerp_color(p, start, age);
        let (stretch, angle) = match p.renderer.mode {
            RenderMode::Stretched => (p.renderer.length_scale.max(1.0), (dir[1] * speed - g * age_s).atan2(dir[0] * speed)),
            _ => (1.0, 0.0),
        };
        out.push(SketchSprite { x, y, r: size * size_mult(p, age) / 2.0, rgba, stretch, angle });
        if out.len() >= 2000 {
            return;
        }
    }
    for (i, se) in p.sub_emitters.iter().enumerate() {
        if se.on != SubTrigger::Death {
            continue;
        }
        // children of the parent particles that died around t/2 (a few, for the thumbnail)
        let mut srng = Rng(seed ^ ((i as u64 + 7) * 0x51_7C_C1_B7));
        for _ in 0..6 {
            let o = [origin[0] + (srng.f() - 0.5) * p.main.speed[1] * p.main.lifetime[0], origin[1] + (srng.f() - 0.3) * p.main.speed[1] * p.main.lifetime[0]];
            sketch_into(&se.plan, (t - p.main.lifetime[0]).max(0.0), srng.0, o, se.inherit_color.then_some([1.0, 1.0, 1.0, 1.0]), out);
        }
    }
}

fn shape_sample(s: &Shape, rng: &mut Rng) -> ([f64; 2], [f64; 2]) {
    let a = rng.f() * 2.0 - 1.0;
    // shapes emit along +Z; the side view shows +Z as "up". Rotating ~+90° about X points
    // it down (rain/snow boxes); ~-90° lays circles flat on the ground (dust, auras).
    let down = s.rotation[0] > 45.0;
    let flat = s.rotation[0] < -45.0;
    let up = if down { -1.0 } else { 1.0 };
    match s.kind {
        ShapeKind::Sphere | ShapeKind::Point => {
            let th = rng.f() * std::f64::consts::TAU;
            let r = s.radius * rng.f() * s.radius_thickness.max(0.05);
            ([th.cos(), th.sin()], [th.cos() * r, th.sin() * r])
        }
        ShapeKind::Hemisphere => {
            let th = rng.f() * std::f64::consts::PI;
            ([th.cos(), th.sin() * up], [th.cos() * s.radius * rng.f(), 0.0])
        }
        ShapeKind::Cone => {
            let ang = a * s.angle.to_radians();
            ([ang.sin(), ang.cos() * up], [a * s.radius, 0.0])
        }
        ShapeKind::Box => ([0.0, up], [a * s.box_size[0] / 2.0, 0.0]),
        ShapeKind::Circle | ShapeKind::Edge => {
            if flat {
                ([a.signum(), 0.15], [a * s.radius, 0.0])
            } else {
                let th = rng.f() * std::f64::consts::TAU;
                ([th.cos(), th.sin()], [th.cos() * s.radius, th.sin() * s.radius])
            }
        }
    }
}

/// A representative moment for a thumbnail: the steady state of looping effects, early in the
/// first burst's life for one-shots.
pub fn thumbnail_time(p: &VfxPlan) -> f64 {
    if p.main.looping {
        return p.main.lifetime[1];
    }
    let first = p.emission.bursts.iter().map(|b| b.time).fold(f64::MAX, f64::min);
    let first = if first == f64::MAX { 0.0 } else { first };
    first + p.main.lifetime[0] * 0.4
}

/// Bounds of a sketch `[min_x, min_y, max_x, max_y]` (with sprite radii).
pub fn sketch_bounds(sprites: &[SketchSprite]) -> [f64; 4] {
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for s in sprites {
        let r = s.r * s.stretch;
        b[0] = b[0].min(s.x - r);
        b[1] = b[1].min(s.y - r);
        b[2] = b[2].max(s.x + r);
        b[3] = b[3].max(s.y + r);
    }
    if sprites.is_empty() {
        [-1.0, -1.0, 1.0, 1.0]
    } else {
        b
    }
}

/// Times (seconds) `vfx_preview` samples for a contact sheet / GIF.
pub fn preview_times(p: &VfxPlan, frames: usize) -> Vec<f64> {
    let frames = frames.clamp(2, 48);
    let span = if p.main.looping { p.main.lifetime[1].max(1.0) } else { (p.main.duration + p.main.lifetime[1]).min(3.0) }.max(0.3);
    let start = if p.main.looping { span } else { 0.05 };
    (0..frames).map(|i| ((start + span * (i as f64 + 1.0) / frames as f64) * 1000.0).round() / 1000.0).collect()
}

// ------------------------------------------------------------------ files

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpecEntry {
    pub name: String,
    pub path: String,
    pub preset: Option<String>,
    #[serde(skip)]
    pub spec: Option<VfxSpec>,
    pub problems: Vec<String>,
}

pub fn spec_rel(name: &str) -> String {
    format!("{SPECS_DIR}/{name}.toml")
}

pub fn list(root: &Path) -> Vec<SpecEntry> {
    let Ok(rd) = std::fs::read_dir(root.join(SPECS_DIR)) else { return vec![] };
    let mut v: Vec<SpecEntry> = rd
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "toml"))
        .filter_map(|e| e.path().file_stem().map(|s| s.to_string_lossy().into_owned()))
        .map(|stem| load_entry(root, &stem))
        .collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

fn load_entry(root: &Path, stem: &str) -> SpecEntry {
    let rel = spec_rel(stem);
    match std::fs::read_to_string(root.join(&rel)).map_err(anyhow::Error::from).and_then(|t| parse(&t)) {
        Ok(mut spec) => {
            if spec.name.is_empty() {
                spec.name = stem.to_owned();
            }
            let problems = match resolve(&spec) {
                Ok(p) => validate_plan(&p),
                Err(e) => vec![format!("{e:#}")],
            };
            SpecEntry { name: stem.into(), path: rel, preset: spec.preset.clone(), spec: Some(spec), problems }
        }
        Err(e) => SpecEntry { name: stem.into(), path: rel, preset: None, spec: None, problems: vec![format!("{e:#}")] },
    }
}

pub fn find(root: &Path, name: &str) -> Result<SpecEntry> {
    if !valid_name(name) {
        bail!("`{name}` is not a valid effect name");
    }
    if !root.join(spec_rel(name)).is_file() {
        bail!("no {} — list them with vfx_presets {{action: list}}", spec_rel(name));
    }
    Ok(load_entry(root, name))
}

/// Write a spec (must resolve and validate) to `Design/vfx/<name>.toml`.
pub fn save(root: &Path, s: &VfxSpec) -> Result<String> {
    plan(s)?;
    let rel = spec_rel(&s.name);
    let path = root.join(&rel);
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    std::fs::write(&path, to_toml(s)?)?;
    Ok(rel)
}

/// Publish a validated new effect without replacing a spec created during review.
pub fn create(root: &Path, spec: &VfxSpec) -> Result<String> {
    use std::io::Write;

    plan(spec)?;
    let relative = spec_rel(&spec.name);
    let mut directory = root.canonicalize()?;
    for segment in ["Design", "vfx"] {
        directory.push(segment);
        match std::fs::create_dir(&directory) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        anyhow::ensure!(
            std::fs::symlink_metadata(&directory)?.is_dir(),
            "VFX spec directory is not a regular project folder"
        );
    }
    let target = directory.join(format!("{}.toml", spec.name));
    let mut pending = tempfile::NamedTempFile::new_in(&directory)?;
    pending.write_all(to_toml(spec)?.as_bytes())?;
    pending.as_file().sync_all()?;
    pending
        .persist_noclobber(&target)
        .map_err(|error| error.error)
        .with_context(|| format!("Could not create {relative}. Check for a conflicting effect."))?;
    Ok(relative)
}

/// A new spec from a preset (no overrides).
pub fn spec_from_preset(name: &str, preset_name: &str) -> VfxSpec {
    VfxSpec { name: name.into(), preset: Some(preset_name.into()), description: PRESETS.iter().find(|p| p.0 == preset_name).map(|p| p.1.to_owned()).unwrap_or_default(), ..Default::default() }
}

/// Set an override value (`path` like `main.size`) on a spec.
pub fn set_override(s: &mut VfxSpec, path: &str, value: toml::Value) {
    let mut parts: Vec<&str> = path.split('.').collect();
    let leaf = parts.pop().unwrap_or(path);
    let mut t = &mut s.overrides;
    for p in parts {
        t = t.entry(p.to_owned()).or_insert_with(|| toml::Value::Table(toml::Table::new())).as_table_mut().expect("override tables");
    }
    t.insert(leaf.to_owned(), value);
}

/// Asset paths a build writes (prefab, materials, procedural textures).
pub fn written_paths(p: &VfxPlan) -> Vec<String> {
    let mut v = vec![p.prefab_path.clone()];
    let mut mats = vec![material_rel(&p.renderer)];
    for s in &p.sub_emitters {
        mats.push(material_rel(&s.plan.renderer));
    }
    mats.sort();
    mats.dedup();
    v.extend(mats);
    v.extend(procedural_textures(p).iter().map(|t| texture_rel(t)));
    v
}

/// The shared material a renderer uses (`Assets/_Project/VFX/Materials/VFX_<tex>_<blend>.mat`).
pub fn material_rel(r: &Renderer) -> String {
    let tex = if is_procedural(&r.texture) { r.texture.clone() } else { Path::new(&r.texture).file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "custom".into()) };
    let blend = match r.blend {
        BlendMode::Additive => "add",
        BlendMode::Alpha => "alpha",
    };
    format!("{MATERIALS_DIR}/VFX_{tex}_{blend}.mat")
}

// ------------------------------------------------------------------ studio

fn bridge_for(s: &Studio) -> UnityBridge {
    let cfg = s.config();
    let mut b = UnityBridge::new(&s.paths.root, cfg.unity.editor_path.clone());
    b.eval_cli = cfg.unity.eval_cli.clone();
    b
}

fn studio_opts(secs: u64) -> CallOptions {
    CallOptions { timeout: Duration::from_secs(secs), role: "studio".into(), allow_batch: false }
}

impl Studio {
    pub fn vfx_specs(&self) -> Vec<SpecEntry> {
        list(&self.paths.root)
    }

    /// Build the effect prefab in your project's open Editor. The procedural textures must
    /// already be written (studio-media `vfx_textures::ensure`).
    pub async fn vfx_build(&self, plan: &VfxPlan) -> Result<Value> {
        let bridge = bridge_for(self);
        if !bridge.is_online() {
            bail!("open the project in Unity first — effects are built in the Editor");
        }
        let r = bridge.call("vfx_build", json!({ "plan": plan }), &studio_opts(120)).await?.into_result()?;
        self.log(Level::Info, "vfx", format!("built {} ({} system(s), material {})", plan.prefab_path, 1 + plan.sub_emitters.len(), r["materials"]));
        Ok(r)
    }

    /// Render preview frames of a built effect (Edit Mode `ParticleSystem.Simulate`).
    pub async fn vfx_preview(&self, plan: &VfxPlan, frames: usize, size: u32) -> Result<Value> {
        let bridge = bridge_for(self);
        if !bridge.is_online() {
            bail!("open the project in Unity first — previews render in the Editor");
        }
        let args = json!({ "prefab": plan.prefab_path, "times": preview_times(plan, frames), "size": size.clamp(64, 1024) });
        bridge.call("vfx_preview", args, &studio_opts(180)).await?.into_result()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn create_publishes_exactly_one_spec_when_a_name_is_contested() {
        let project = tempfile::tempdir().unwrap();
        let left = spec_from_preset("Contested", "explosion");
        let right = spec_from_preset("Contested", "muzzle_flash");
        let gate = std::sync::Barrier::new(2);
        let root = project.path();
        let create = |spec: &VfxSpec| {
            gate.wait();
            super::create(root, spec)
        };
        let results = std::thread::scope(|scope| {
            let left = scope.spawn(|| create(&left));
            let right = scope.spawn(|| create(&right));
            [left.join().unwrap(), right.join().unwrap()]
        });
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        let winning_spec = if results[0].is_ok() { left } else { right };
        let path = root.join(spec_rel("Contested"));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), to_toml(&winning_spec).unwrap());
        assert_eq!(std::fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }

    #[test]
    fn every_preset_is_valid_and_within_desktop_budget() {
        for (k, _) in PRESETS {
            let s = spec_from_preset(&format!("Test_{k}"), k);
            let p = plan(&s).unwrap_or_else(|e| panic!("{k}: {e:#}"));
            assert_eq!(p.kind, *k);
            assert_eq!(p.prefab_path, format!("Assets/_Project/VFX/Test_{k}.prefab"));
            let b = budget(&p, Platform::Desktop, None);
            assert!(b.status != Status::Over, "{k}: {b:?}");
            assert!(b.peak_particles > 0, "{k}");
            assert!(!sketch(&p, thumbnail_time(&p), 1).is_empty(), "{k} draws something at its thumbnail time");
        }
        assert!(preset("nope").is_none());
        // rain is too heavy for mobile and says so
        let rain = plan(&spec_from_preset("Rain", "rain")).unwrap();
        let mb = budget(&rain, Platform::Mobile, None);
        assert_eq!(mb.status, Status::Over);
        assert_eq!(mb.lines[0].status, Status::Over);
    }

    #[test]
    fn spec_overrides_merge_into_the_preset() {
        let s = parse(
            "name = \"BigBoom\"\npreset = \"explosion\"\n[main]\nmax_particles = 400\nsize = [1.0, 2.0]\n[renderer]\nblend = \"alpha\"\n[[sub_emitter]]\non = \"birth\"\npreset = \"hit_spark\"\nscale = 0.5\n[sub_emitter.overrides.main]\ngravity = 2.0\n",
        )
        .unwrap();
        let p = plan(&s).unwrap();
        assert_eq!(p.main.max_particles, 400);
        assert_eq!(p.main.size, [1.0, 2.0]);
        assert_eq!(p.main.lifetime, [0.4, 0.9], "untouched values come from the preset");
        assert_eq!(p.renderer.blend, BlendMode::Alpha);
        assert_eq!(p.renderer.texture, "soft_circle");
        assert_eq!(p.sub_emitters.len(), 1, "the spec's sub_emitter list replaces the preset's");
        let se = &p.sub_emitters[0];
        assert_eq!(se.on, SubTrigger::Birth);
        assert_eq!(se.plan.main.gravity, 2.0);
        assert_eq!(se.plan.emission.bursts[0].count, [6, 10], "scaled 0.5 from [12, 20]");
        assert_eq!(se.plan.name, "BigBoom_hit_spark0");
        // round trip through TOML
        let again = parse(&to_toml(&s).unwrap()).unwrap();
        assert_eq!(plan(&again).unwrap(), p);
        // unknown keys are rejected (top level and inside modules)
        assert!(parse("name = \"a\"\nspeed = 3\n").is_err());
        let bad = parse("name = \"a\"\npreset = \"smoke\"\n[main]\nlifetme = [1, 2]\n").unwrap();
        assert!(resolve(&bad).is_err());
        // a preset's own sub-emitters stay when the spec has none
        let p2 = plan(&spec_from_preset("Boom", "explosion")).unwrap();
        assert_eq!(p2.sub_emitters.len(), 1);
        assert_eq!(p2.sub_emitters[0].plan.kind, "smoke");
        // set_override writes nested tables
        let mut s3 = spec_from_preset("Puff", "dust_puff");
        set_override(&mut s3, "main.size", toml::Value::Array(vec![toml::Value::Float(0.5), toml::Value::Float(0.9)]));
        set_override(&mut s3, "emission.rate", toml::Value::Float(3.0));
        let p3 = plan(&s3).unwrap();
        assert_eq!(p3.main.size, [0.5, 0.9]);
        assert_eq!(p3.emission.rate, 3.0);
    }

    #[test]
    fn validation_ranges() {
        let mut p = preset("smoke").unwrap();
        p.name = "S".into();
        p.prefab_path = "Assets/_Project/VFX/S.prefab".into();
        assert!(validate_plan(&p).is_empty(), "{:?}", validate_plan(&p));
        let mut bad = p.clone();
        bad.main.lifetime = [2.0, 1.0];
        bad.main.color[0] = "red".into();
        bad.color_over_life = (0..9).map(|i| gk(i as f64 / 8.0, "#ffffff", 1.0)).collect();
        bad.renderer.texture = "C:/x.png".into();
        bad.emission = Emission::default();
        bad.prefab_path = "VFX/S.prefab".into();
        let v = validate_plan(&bad);
        for needle in ["min > max", "is not #rrggbb", "at most 8", "renderer.texture", "nothing is emitted", "Assets/….prefab"] {
            assert!(v.iter().any(|m| m.contains(needle)), "{needle}: {v:#?}");
        }
        let mut nested = p.clone();
        let mut sub = preset("hit_spark").unwrap();
        sub.sub_emitters.push(SubEmitterPlan { on: SubTrigger::Death, inherit_color: false, plan: Box::new(preset("smoke").unwrap()) });
        nested.sub_emitters.push(SubEmitterPlan { on: SubTrigger::Collision, inherit_color: false, plan: Box::new(sub) });
        let v = validate_plan(&nested);
        assert!(v.iter().any(|m| m.contains("cannot have their own sub-emitters")), "{v:?}");
        assert!(v.iter().any(|m| m.contains("collision sub-emitter needs collision")), "{v:?}");
    }

    #[test]
    fn budget_math() {
        let mut p = VfxPlan { name: "B".into(), prefab_path: "Assets/_Project/VFX/B.prefab".into(), ..Default::default() };
        p.main.lifetime = [1.0, 2.0];
        p.main.max_particles = 10_000;
        p.emission = Emission { rate: 50.0, rate_over_distance: 0.0, bursts: vec![Burst { time: 0.0, count: [10, 20], cycles: 1, interval: 0.1 }] };
        assert_eq!(peak_particles(&p), 50 * 2 + 20);
        p.main.max_particles = 60;
        assert_eq!(peak_particles(&p), 60, "capped by max_particles");
        // repeated bursts alive at once: lifetime 2 s / interval 0.5 s → 4 cycles (of 10)
        p.main.max_particles = 10_000;
        p.emission = Emission { rate: 0.0, rate_over_distance: 0.0, bursts: vec![Burst { time: 0.0, count: [5, 5], cycles: 10, interval: 0.5 }] };
        assert_eq!(peak_particles(&p), 20);
        // screen fraction: a 1 m particle at 8 m, 60° FOV, 16:9
        p.main.size = [1.0, 1.0];
        let h = 16.0 * (30f64).to_radians().tan();
        let expected = 0.7 / (h * h * 16.0 / 9.0);
        assert!((particle_screen_fraction(&p) - expected).abs() < 1e-12);
        p.renderer.mode = RenderMode::Stretched;
        p.renderer.length_scale = 3.0;
        assert!((particle_screen_fraction(&p) - expected * 3.0).abs() < 1e-12);
        // size over life halves the average size → quarter area
        p.renderer.mode = RenderMode::Billboard;
        p.size_over_life = vec![[0.0, 0.5], [1.0, 0.5]];
        assert!((particle_screen_fraction(&p) - expected * 0.25).abs() < 1e-12);
        // sub-emitters add particles and count against the limit
        let mut q = plan(&spec_from_preset("Boom", "explosion")).unwrap();
        let without = budget(&{ let mut x = q.clone(); x.sub_emitters.clear(); x }, Platform::Desktop, None);
        let with = budget(&q, Platform::Desktop, None);
        assert!(with.peak_particles > without.peak_particles);
        assert_eq!(with.lines[3].value, 1.0);
        q.sub_emitters = (0..4).map(|_| q.sub_emitters[0].clone()).collect();
        assert_eq!(budget(&q, Platform::Mobile, None).lines[3].status, Status::Over);
        // texture sizes from the bridge
        let t = budget(&q, Platform::Mobile, Some(2048));
        assert_eq!(t.lines[2].status, Status::Over);
        assert_eq!(budget(&q, Platform::Desktop, Some(512)).lines[2].status, Status::Ok);
        assert_eq!(status(80.0, 100.0), Status::Warn);
        assert_eq!(status(70.0, 100.0), Status::Ok);
    }

    #[test]
    fn module_plan_json_shape_for_the_bridge() {
        let p = plan(&spec_from_preset("Spark", "hit_spark")).unwrap();
        let j = serde_json::to_value(&p).unwrap();
        assert_eq!(j["renderer"]["mode"], "stretched");
        assert_eq!(j["shape"]["kind"], "cone");
        assert_eq!(j["main"]["simulation_space"], "local");
        assert_eq!(j["emission"]["bursts"][0]["count"], json!([12, 20]));
        assert_eq!(j["color_over_life"][1]["alpha"], 0.0);
        assert_eq!(serde_json::from_value::<VfxPlan>(j).unwrap(), p);
        assert_eq!(procedural_textures(&p), vec!["spark"]);
        let boom = plan(&spec_from_preset("Boom", "explosion")).unwrap();
        assert_eq!(procedural_textures(&boom), vec!["soft_circle", "smoke"]);
        let w = written_paths(&boom);
        assert_eq!(w[0], "Assets/_Project/VFX/Boom.prefab");
        assert!(w.contains(&"Assets/_Project/VFX/Materials/VFX_soft_circle_add.mat".to_string()));
        assert!(w.contains(&"Assets/_Project/VFX/Materials/VFX_smoke_alpha.mat".to_string()));
        assert!(w.contains(&"Assets/_Project/VFX/Textures/vfx_smoke.png".to_string()));
        assert_eq!(parse_color("#fff"), Some([1.0, 1.0, 1.0, 1.0]));
        assert_eq!(parse_color("#ff000080").map(|c| (c[0], (c[3] * 255.0).round())), Some((1.0, 128.0)));
        assert_eq!(parse_color("ff0000"), None);
    }

    #[test]
    fn sketch_is_deterministic_and_preview_times_cover_the_effect() {
        let p = plan(&spec_from_preset("Boom", "explosion")).unwrap();
        let a = sketch(&p, 0.3, 42);
        assert_eq!(a, sketch(&p, 0.3, 42));
        assert!(!a.is_empty());
        let b = sketch_bounds(&a);
        assert!(b[0] < b[2] && b[1] < b[3]);
        // nothing alive long after a one-shot effect ends (except sub-emitter smoke, which is also over)
        assert!(sketch(&p, 30.0, 42).is_empty());
        // looping effects are steady
        let f = plan(&spec_from_preset("Fire", "fire")).unwrap();
        assert!(sketch(&f, 10.0, 1).len() > 5);
        let t = preview_times(&p, 8);
        assert_eq!(t.len(), 8);
        assert!(t.windows(2).all(|w| w[1] > w[0]));
        assert!(t[0] > 0.0 && *t.last().unwrap() <= 3.06);
        assert_eq!(preview_times(&p, 100).len(), 48);
    }

    #[test]
    fn files_list_save_find() {
        let t = tempfile::tempdir().unwrap();
        let s = spec_from_preset("Puff", "dust_puff");
        assert_eq!(save(t.path(), &s).unwrap(), "Design/vfx/Puff.toml");
        let l = list(t.path());
        assert_eq!(l.len(), 1);
        assert!(l[0].problems.is_empty(), "{:?}", l[0].problems);
        assert_eq!(find(t.path(), "Puff").unwrap().preset.as_deref(), Some("dust_puff"));
        std::fs::write(t.path().join("Design/vfx/Bad.toml"), "name = \"Bad\"\npreset = \"lava\"\n").unwrap();
        let bad = find(t.path(), "Bad").unwrap();
        assert!(bad.problems[0].contains("unknown preset `lava`"), "{:?}", bad.problems);
        assert!(save(t.path(), &spec_from_preset("x/y", "smoke")).is_err());
    }
}
