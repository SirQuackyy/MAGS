//! Vehicle kit & tuner: cars (WheelCollider), boats (buoyancy) and hover vehicles described by a
//! `VehicleProfile` (`Design/vehicles/<name>.toml` → the `vehicles` starter kit's ScriptableObject,
//! every value [Tweakable]), with derived numbers the Vehicles tab shows before you drive:
//!
//! * engine torque `T(rpm) = maxTorque · curve(rpm / maxRpm)` (piecewise-linear curve)
//! * wheel force in gear `i`: `T · gear_i · finalDrive · 0.9 / wheelRadius`, capped by traction
//!   `grip · (m·g + downforce·v²) · drivenShare` (RWD: rear weight, FWD: front weight, AWD: all)
//! * resistance `½·ρ·CdA·v² + Crr·m·g` (ρ = 1.225 kg/m³)
//! * top speed — the highest speed any gear can hold (redline or drag limited)
//! * 0–100 km/h — a 5 ms simulation with automatic upshifts at `shiftUpRpm` (no drive force for
//!   `shiftTime`), launch at idle-rpm torque and the traction cap
//! * boats: `thrust − waterDrag·v²`, hover: `hoverThrust − ½·ρ·CdA·v²`
//!
//! Test tracks (oval, figure-8, hill climb) are drawn as level sketches and built with the level
//! generator's `level_build` blockout.

use crate::level_sketch::{self, Sketch};
use crate::levelgen::Layout;
use anyhow::{bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::io::Read;
use std::path::Path;

pub const DESIGN_DIR: &str = "Design/vehicles";
pub const ASSET_DIR: &str = "Assets/_Project/Settings/Vehicles";
pub const AIR_DENSITY: f32 = 1.225;
pub const GRAVITY: f32 = 9.81;
pub const DRIVE_EFFICIENCY: f32 = 0.9;
const KMH: f32 = 3.6;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum VehicleKind {
    #[default]
    Car,
    Boat,
    Hover,
}

impl VehicleKind {
    pub const ALL: [VehicleKind; 3] = [VehicleKind::Car, VehicleKind::Boat, VehicleKind::Hover];
    pub fn as_str(self) -> &'static str {
        match self {
            VehicleKind::Car => "car",
            VehicleKind::Boat => "boat",
            VehicleKind::Hover => "hover",
        }
    }
    /// Index of the C# enum `VehicleKind` (JsonUtility writes enums as ints).
    pub fn unity(self) -> u32 {
        self as u32
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Drivetrain {
    Fwd,
    #[default]
    Rwd,
    Awd,
}

impl Drivetrain {
    pub fn as_str(self) -> &'static str {
        match self {
            Drivetrain::Fwd => "fwd",
            Drivetrain::Rwd => "rwd",
            Drivetrain::Awd => "awd",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Differential {
    #[default]
    Open,
    Locked,
}

/// Designer-facing vehicle settings. Numeric fields are listed in [`FIELDS`]; their camelCase
/// names match `VehicleProfile.cs`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct VehicleProfile {
    pub name: String,
    pub kind: VehicleKind,
    pub drivetrain: Drivetrain,
    pub differential: Differential,
    /// `[rpm fraction 0..1, torque fraction 0..1]` points, sorted by rpm.
    pub torque_curve: Vec<[f32; 2]>,
    /// Forward gear ratios, first gear first.
    pub gears: Vec<f32>,
    pub mass: f32,
    pub center_of_mass_height: f32,
    pub weight_front: f32,
    pub drag_area: f32,
    pub downforce: f32,
    pub rolling_resistance: f32,
    pub max_torque: f32,
    pub max_rpm: f32,
    pub idle_rpm: f32,
    pub final_drive: f32,
    pub reverse_ratio: f32,
    pub shift_up_rpm: f32,
    pub shift_down_rpm: f32,
    pub shift_time: f32,
    pub wheel_radius: f32,
    pub suspension_distance: f32,
    pub spring: f32,
    pub damper: f32,
    pub forward_grip: f32,
    pub sideways_grip: f32,
    pub max_steer_angle: f32,
    pub high_speed_steer_angle: f32,
    pub steer_reference_kmh: f32,
    pub brake_torque: f32,
    pub handbrake_torque: f32,
    pub anti_roll: f32,
    pub traction_control: f32,
    pub stability_control: f32,
    pub thrust: f32,
    pub reverse_thrust: f32,
    pub rudder_torque: f32,
    pub water_drag: f32,
    pub hover_height: f32,
    pub hover_spring: f32,
    pub hover_damper: f32,
    pub hover_thrust: f32,
    pub hover_turn: f32,
    pub hover_grip: f32,
}

impl Default for VehicleProfile {
    fn default() -> Self {
        presets().remove(0)
    }
}

/// One numeric field: key, C# name, label, unit, range, step, group and the kinds that use it.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct FieldSpec {
    pub key: &'static str,
    pub unity: &'static str,
    pub label: &'static str,
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
    pub step: f32,
    pub group: &'static str,
    /// `car`, `boat`, `hover` or `all`.
    pub kinds: &'static str,
}

macro_rules! f {
    ($k:literal, $u:literal, $l:literal, $unit:literal, $min:expr, $max:expr, $step:expr, $g:literal, $kinds:literal) => {
        FieldSpec { key: $k, unity: $u, label: $l, unit: $unit, min: $min, max: $max, step: $step, group: $g, kinds: $kinds }
    };
}

pub const FIELDS: &[FieldSpec] = &[
    f!("mass", "mass", "Mass", "kg", 50.0, 40000.0, 10.0, "Body", "all"),
    f!("center_of_mass_height", "centerOfMassHeight", "Centre of mass height (offset)", "m", -1.5, 1.5, 0.05, "Body", "all"),
    f!("weight_front", "weightFront", "Weight on front axle", "×", 0.2, 0.8, 0.01, "Body", "car"),
    f!("drag_area", "dragArea", "Air drag (Cd·A)", "m²", 0.1, 12.0, 0.01, "Body", "all"),
    f!("downforce", "downforce", "Downforce", "N/(m/s)²", 0.0, 20.0, 0.1, "Body", "car"),
    f!("rolling_resistance", "rollingResistance", "Rolling resistance", "×", 0.0, 0.1, 0.001, "Body", "car"),
    f!("max_torque", "maxTorque", "Peak torque", "N·m", 5.0, 4000.0, 5.0, "Engine", "car"),
    f!("max_rpm", "maxRpm", "Redline", "rpm", 1000.0, 20000.0, 100.0, "Engine", "car"),
    f!("idle_rpm", "idleRpm", "Idle", "rpm", 300.0, 5000.0, 50.0, "Engine", "car"),
    f!("final_drive", "finalDrive", "Final drive", "×", 1.0, 12.0, 0.05, "Gearbox", "car"),
    f!("reverse_ratio", "reverseRatio", "Reverse ratio", "×", 0.5, 8.0, 0.05, "Gearbox", "car"),
    f!("shift_up_rpm", "shiftUpRpm", "Shift up at", "rpm", 800.0, 20000.0, 100.0, "Gearbox", "car"),
    f!("shift_down_rpm", "shiftDownRpm", "Shift down at", "rpm", 300.0, 15000.0, 100.0, "Gearbox", "car"),
    f!("shift_time", "shiftTime", "Shift time", "s", 0.0, 1.5, 0.05, "Gearbox", "car"),
    f!("wheel_radius", "wheelRadius", "Wheel radius", "m", 0.1, 1.2, 0.01, "Wheels", "car"),
    f!("suspension_distance", "suspensionDistance", "Suspension travel", "m", 0.02, 1.0, 0.01, "Wheels", "car"),
    f!("spring", "spring", "Spring", "N/m", 1000.0, 400000.0, 500.0, "Wheels", "car"),
    f!("damper", "damper", "Damper", "N·s/m", 100.0, 50000.0, 100.0, "Wheels", "car"),
    f!("forward_grip", "forwardGrip", "Forward grip", "×", 0.2, 3.0, 0.05, "Wheels", "car"),
    f!("sideways_grip", "sidewaysGrip", "Sideways grip", "×", 0.2, 3.0, 0.05, "Wheels", "car"),
    f!("max_steer_angle", "maxSteerAngle", "Steering lock", "°", 5.0, 60.0, 1.0, "Handling", "car"),
    f!("high_speed_steer_angle", "highSpeedSteerAngle", "Steering at speed", "°", 1.0, 60.0, 1.0, "Handling", "car"),
    f!("steer_reference_kmh", "steerReferenceKmh", "…reached at", "km/h", 10.0, 400.0, 5.0, "Handling", "car"),
    f!("brake_torque", "brakeTorque", "Brake torque", "N·m", 100.0, 40000.0, 100.0, "Handling", "car"),
    f!("handbrake_torque", "handbrakeTorque", "Handbrake torque", "N·m", 0.0, 40000.0, 100.0, "Handling", "car"),
    f!("anti_roll", "antiRoll", "Anti-roll bars", "N", 0.0, 60000.0, 250.0, "Handling", "car"),
    f!("traction_control", "tractionControl", "Traction control", "×", 0.0, 1.0, 0.05, "Assists", "car"),
    f!("stability_control", "stabilityControl", "Stability control", "×", 0.0, 1.0, 0.05, "Assists", "car"),
    f!("thrust", "thrust", "Thrust", "N", 100.0, 200000.0, 100.0, "Boat", "boat"),
    f!("reverse_thrust", "reverseThrust", "Reverse thrust", "N", 0.0, 100000.0, 100.0, "Boat", "boat"),
    f!("rudder_torque", "rudderTorque", "Rudder torque", "N·m", 100.0, 200000.0, 100.0, "Boat", "boat"),
    f!("water_drag", "waterDrag", "Water drag", "N/(m/s)²", 1.0, 2000.0, 1.0, "Boat", "boat"),
    f!("hover_height", "hoverHeight", "Hover height", "m", 0.2, 6.0, 0.05, "Hover", "hover"),
    f!("hover_spring", "hoverSpring", "Hover spring", "m/s² per m", 5.0, 400.0, 1.0, "Hover", "hover"),
    f!("hover_damper", "hoverDamper", "Hover damper", "×", 0.0, 60.0, 0.5, "Hover", "hover"),
    f!("hover_thrust", "hoverThrust", "Hover thrust", "N", 100.0, 200000.0, 100.0, "Hover", "hover"),
    f!("hover_turn", "hoverTurn", "Turn torque", "N·m", 10.0, 100000.0, 10.0, "Hover", "hover"),
    f!("hover_grip", "hoverGrip", "Side grip", "×", 0.0, 10.0, 0.1, "Hover", "hover"),
];

pub fn fields_for(kind: VehicleKind) -> impl Iterator<Item = &'static FieldSpec> {
    FIELDS.iter().filter(move |f| f.kinds == "all" || f.kinds == kind.as_str())
}

impl VehicleProfile {
    fn slot(&mut self, key: &str) -> Option<&mut f32> {
        Some(match key {
            "mass" => &mut self.mass,
            "center_of_mass_height" => &mut self.center_of_mass_height,
            "weight_front" => &mut self.weight_front,
            "drag_area" => &mut self.drag_area,
            "downforce" => &mut self.downforce,
            "rolling_resistance" => &mut self.rolling_resistance,
            "max_torque" => &mut self.max_torque,
            "max_rpm" => &mut self.max_rpm,
            "idle_rpm" => &mut self.idle_rpm,
            "final_drive" => &mut self.final_drive,
            "reverse_ratio" => &mut self.reverse_ratio,
            "shift_up_rpm" => &mut self.shift_up_rpm,
            "shift_down_rpm" => &mut self.shift_down_rpm,
            "shift_time" => &mut self.shift_time,
            "wheel_radius" => &mut self.wheel_radius,
            "suspension_distance" => &mut self.suspension_distance,
            "spring" => &mut self.spring,
            "damper" => &mut self.damper,
            "forward_grip" => &mut self.forward_grip,
            "sideways_grip" => &mut self.sideways_grip,
            "max_steer_angle" => &mut self.max_steer_angle,
            "high_speed_steer_angle" => &mut self.high_speed_steer_angle,
            "steer_reference_kmh" => &mut self.steer_reference_kmh,
            "brake_torque" => &mut self.brake_torque,
            "handbrake_torque" => &mut self.handbrake_torque,
            "anti_roll" => &mut self.anti_roll,
            "traction_control" => &mut self.traction_control,
            "stability_control" => &mut self.stability_control,
            "thrust" => &mut self.thrust,
            "reverse_thrust" => &mut self.reverse_thrust,
            "rudder_torque" => &mut self.rudder_torque,
            "water_drag" => &mut self.water_drag,
            "hover_height" => &mut self.hover_height,
            "hover_spring" => &mut self.hover_spring,
            "hover_damper" => &mut self.hover_damper,
            "hover_thrust" => &mut self.hover_thrust,
            "hover_turn" => &mut self.hover_turn,
            "hover_grip" => &mut self.hover_grip,
            _ => return None,
        })
    }

    pub fn get(&self, key: &str) -> Option<f32> {
        self.clone().slot(key).map(|v| *v)
    }

    /// Set a numeric field, clamped to its range and snapped to its step.
    pub fn set(&mut self, key: &str, v: f32) -> Result<f32> {
        let spec = FIELDS.iter().find(|f| f.key == key).with_context(|| format!("unknown vehicle field `{key}`"))?;
        if !v.is_finite() {
            bail!("{key} must be a number");
        }
        let snapped = ((v / spec.step).round() * spec.step).clamp(spec.min, spec.max);
        let snapped = (snapped * 1e4).round() / 1e4;
        *self.slot(key).expect("FIELDS keys have slots") = snapped;
        Ok(snapped)
    }

    /// Clamp every field into its range, sort the torque curve and drop invalid gears.
    pub fn clamped(mut self) -> Self {
        for f in FIELDS {
            let v = self.get(f.key).unwrap_or(f.min);
            let v = if v.is_finite() { v.clamp(f.min, f.max) } else { f.min };
            let _ = self.set(f.key, v);
        }
        self.torque_curve.retain(|p| p[0].is_finite() && p[1].is_finite());
        for p in &mut self.torque_curve {
            p[0] = p[0].clamp(0.0, 1.0);
            p[1] = p[1].clamp(0.0, 1.0);
        }
        self.torque_curve.sort_by(|a, b| a[0].total_cmp(&b[0]));
        self.gears.retain(|g| g.is_finite() && *g > 0.0);
        self.gears.truncate(10);
        self
    }

    /// JsonUtility form of the C# `VehicleProfile` (camelCase fields, enums as ints).
    pub fn unity_values(&self) -> Map<String, Value> {
        let mut m: Map<String, Value> = FIELDS.iter().map(|f| (f.unity.to_owned(), json!(self.get(f.key).unwrap_or(0.0)))).collect();
        m.insert("kind".into(), json!(self.kind.unity()));
        m.insert("drivetrain".into(), json!(self.drivetrain as u32));
        m.insert("differential".into(), json!(self.differential as u32));
        m.insert("torqueCurve".into(), json!(self.torque_curve.iter().map(|p| json!({ "x": p[0], "y": p[1] })).collect::<Vec<_>>()));
        m.insert("gears".into(), json!(self.gears));
        m
    }

    /// Torque at `rpm` (N·m) from the curve (clamped to its ends; flat when the curve is empty).
    pub fn torque_at(&self, rpm: f32) -> f32 {
        let x = (rpm / self.max_rpm.max(1.0)).clamp(0.0, 1.0);
        self.max_torque * curve(&self.torque_curve, x)
    }

    fn driven_share(&self) -> f32 {
        match self.drivetrain {
            Drivetrain::Fwd => self.weight_front,
            Drivetrain::Rwd => 1.0 - self.weight_front,
            Drivetrain::Awd => 1.0,
        }
    }
}

/// Piecewise-linear lookup in `[x, y]` points sorted by x.
pub fn curve(points: &[[f32; 2]], x: f32) -> f32 {
    match points {
        [] => 1.0,
        [one] => one[1],
        _ => {
            if x <= points[0][0] {
                return points[0][1];
            }
            for w in points.windows(2) {
                let (a, b) = (w[0], w[1]);
                if x <= b[0] {
                    let span = b[0] - a[0];
                    return if span <= 1e-6 { b[1] } else { a[1] + (b[1] - a[1]) * (x - a[0]) / span };
                }
            }
            points[points.len() - 1][1]
        }
    }
}

// ------------------------------------------------------------------ estimates

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Estimate {
    pub top_speed_kmh: f32,
    /// 1-based gear that holds the top speed (cars).
    pub top_speed_gear: Option<usize>,
    /// `redline`, `drag`, `thrust`.
    pub limited_by: &'static str,
    pub zero_to_100_s: Option<f32>,
    /// Boats/hover: seconds to 90 % of the top speed.
    pub time_to_90pct_top_s: Option<f32>,
    pub peak_power_kw: f32,
    pub peak_power_rpm: f32,
    pub peak_torque_nm: f32,
    pub front_kg: f32,
    pub rear_kg: f32,
    /// km/h at the redline in each gear.
    pub speed_per_gear_kmh: Vec<f32>,
    /// Power-to-weight (kW per tonne).
    pub kw_per_tonne: f32,
    pub launch_traction_limited: bool,
}

fn resistance(p: &VehicleProfile, v: f32) -> f32 {
    0.5 * AIR_DENSITY * p.drag_area * v * v + p.rolling_resistance * p.mass * GRAVITY
}

fn traction(p: &VehicleProfile, v: f32) -> f32 {
    p.forward_grip * (p.mass * GRAVITY + p.downforce * v * v) * p.driven_share()
}

/// Engine rpm at road speed `v` (m/s) in a gear ratio.
pub fn rpm_at(p: &VehicleProfile, v: f32, ratio: f32) -> f32 {
    v / p.wheel_radius.max(0.05) * 60.0 / std::f32::consts::TAU * ratio * p.final_drive
}

fn wheel_force(p: &VehicleProfile, v: f32, ratio: f32) -> f32 {
    let rpm = rpm_at(p, v, ratio).max(p.idle_rpm);
    p.torque_at(rpm) * ratio * p.final_drive * DRIVE_EFFICIENCY / p.wheel_radius.max(0.05)
}

pub fn estimate(p: &VehicleProfile) -> Estimate {
    let (front, rear) = (p.mass * p.weight_front, p.mass * (1.0 - p.weight_front));
    let mut peak_kw = 0.0f32;
    let mut peak_rpm = 0.0f32;
    let mut peak_t = 0.0f32;
    let steps = 200;
    for i in 0..=steps {
        let rpm = p.max_rpm * i as f32 / steps as f32;
        let t = p.torque_at(rpm);
        peak_t = peak_t.max(t);
        let kw = t * rpm * std::f32::consts::TAU / 60.0 / 1000.0;
        if kw > peak_kw {
            peak_kw = kw;
            peak_rpm = rpm;
        }
    }
    let mut e = Estimate {
        top_speed_kmh: 0.0,
        top_speed_gear: None,
        limited_by: "drag",
        zero_to_100_s: None,
        time_to_90pct_top_s: None,
        peak_power_kw: 0.0,
        peak_power_rpm: 0.0,
        peak_torque_nm: 0.0,
        front_kg: front,
        rear_kg: rear,
        speed_per_gear_kmh: vec![],
        kw_per_tonne: 0.0,
        launch_traction_limited: false,
    };
    match p.kind {
        VehicleKind::Car => {
            e.peak_power_kw = round1(peak_kw);
            e.peak_power_rpm = peak_rpm.round();
            e.peak_torque_nm = round1(peak_t);
            e.kw_per_tonne = round1(peak_kw / (p.mass / 1000.0).max(0.01));
            let mut best = (0.0f32, None, "drag");
            for (i, &g) in p.gears.iter().enumerate() {
                let v_red = p.max_rpm / (60.0 / std::f32::consts::TAU * g * p.final_drive) * p.wheel_radius;
                e.speed_per_gear_kmh.push(round1(v_red * KMH));
                // the highest speed this gear can hold (force ≥ resistance), scanning up to the redline
                let mut held = 0.0f32;
                let mut v = 0.0f32;
                while v <= v_red {
                    let f = wheel_force(p, v, g).min(traction(p, v));
                    if f >= resistance(p, v) {
                        held = v;
                    }
                    v += 0.05;
                }
                let at_red = held >= v_red - 0.06;
                if held > best.0 {
                    best = (held, Some(i + 1), if at_red { "redline" } else { "drag" });
                }
            }
            e.top_speed_kmh = round1(best.0 * KMH);
            e.top_speed_gear = best.1;
            e.limited_by = best.2;
            e.launch_traction_limited = p.gears.first().is_some_and(|&g| wheel_force(p, 0.0, g) > traction(p, 0.0));
            e.zero_to_100_s = simulate_car(p, 100.0 / KMH);
        }
        VehicleKind::Boat => {
            let top = (p.thrust / p.water_drag.max(0.01)).sqrt();
            e.top_speed_kmh = round1(top * KMH);
            e.limited_by = "thrust";
            e.time_to_90pct_top_s = simulate_force(p, 0.9 * top);
            e.zero_to_100_s = if top * KMH > 100.0 { simulate_force(p, 100.0 / KMH) } else { None };
            e.kw_per_tonne = round1(p.thrust * top / 1000.0 / (p.mass / 1000.0).max(0.01));
        }
        VehicleKind::Hover => {
            let k = 0.5 * AIR_DENSITY * p.drag_area.max(0.01);
            let top = (p.hover_thrust / k).sqrt();
            e.top_speed_kmh = round1(top * KMH);
            e.limited_by = "thrust";
            e.time_to_90pct_top_s = simulate_force(p, 0.9 * top);
            e.zero_to_100_s = if top * KMH > 100.0 { simulate_force(p, 100.0 / KMH) } else { None };
            e.kw_per_tonne = round1(p.hover_thrust * top / 1000.0 / (p.mass / 1000.0).max(0.01));
        }
    }
    e
}

fn round1(v: f32) -> f32 {
    (v * 10.0).round() / 10.0
}

/// One point in the flat-ground full-throttle estimate.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DriveSample {
    pub time_s: f32,
    pub speed_kmh: f32,
    pub gear: Option<usize>,
    pub shifting: bool,
}

pub const DRIVE_PREVIEW_SECONDS: usize = 12;
pub const DRIVE_PREVIEW_SAMPLES_PER_SECOND: usize = 4;

/// Samples the same model as the performance estimates. No Unity state is used.
pub fn drive_preview(profile: &VehicleProfile) -> Vec<DriveSample> {
    let mut car = CarRun::default();
    let mut speed = 0.0;
    let mut samples = Vec::with_capacity(DRIVE_PREVIEW_SECONDS * DRIVE_PREVIEW_SAMPLES_PER_SECOND + 1);
    let steps_per_sample = (1.0 / (CAR_STEP * DRIVE_PREVIEW_SAMPLES_PER_SECOND as f32)).round() as usize;
    let steps = DRIVE_PREVIEW_SECONDS * DRIVE_PREVIEW_SAMPLES_PER_SECOND * steps_per_sample;
    for index in 0..=steps {
        if index % steps_per_sample == 0 {
            let gear = (profile.kind == VehicleKind::Car && !profile.gears.is_empty()).then_some(car.gear + 1);
            samples.push(DriveSample {
                time_s: index as f32 * CAR_STEP,
                speed_kmh: speed * KMH,
                gear,
                shifting: car.shifting > 0.0,
            });
        }
        match profile.kind {
            VehicleKind::Car => {
                if !profile.gears.is_empty() {
                    car.advance(profile);
                    speed = car.speed;
                }
            }
            _ => speed = force_step(profile.mass, speed, propulsion(profile, speed), CAR_STEP),
        }
    }
    samples
}

const CAR_STEP: f32 = 0.005;

#[derive(Default)]
struct CarRun {
    speed: f32,
    gear: usize,
    shifting: f32,
}

impl CarRun {
    fn advance(&mut self, profile: &VehicleProfile) {
        let ratio = profile.gears[self.gear];
        let rpm = rpm_at(profile, self.speed, ratio);
        let mut force = 0.0;
        if self.shifting > 0.0 {
            self.shifting -= CAR_STEP;
        } else if rpm < profile.max_rpm {
            force = wheel_force(profile, self.speed, ratio).min(traction(profile, self.speed));
        }
        if self.shifting <= 0.0 && rpm >= profile.shift_up_rpm && self.gear + 1 < profile.gears.len() {
            self.gear += 1;
            self.shifting = profile.shift_time;
        }
        self.speed = force_step(
            profile.mass,
            self.speed,
            force - resistance(profile, self.speed),
            CAR_STEP,
        );
    }
}

/// Seconds from standstill to `target` m/s with automatic upshifts (None: not within 60 s).
pub fn simulate_car(p: &VehicleProfile, target: f32) -> Option<f32> {
    if p.gears.is_empty() {
        return None;
    }
    let mut run = CarRun::default();
    let mut t = 0.0f32;
    while t < 60.0 {
        if run.speed >= target {
            return Some((t * 100.0).round() / 100.0);
        }
        run.advance(p);
        t += CAR_STEP;
    }
    None
}

fn propulsion(profile: &VehicleProfile, speed: f32) -> f32 {
    match profile.kind {
        VehicleKind::Boat => profile.thrust - profile.water_drag * speed * speed,
        VehicleKind::Hover => {
            let drag = 0.5 * AIR_DENSITY * profile.drag_area.max(0.01);
            profile.hover_thrust - drag * speed * speed
        }
        VehicleKind::Car => 0.0,
    }
}

fn force_step(mass: f32, speed: f32, force: f32, dt: f32) -> f32 {
    (speed + (force / mass.max(1.0)) * dt).max(0.0)
}

fn simulate_force(profile: &VehicleProfile, target: f32) -> Option<f32> {
    let dt = 0.01f32;
    let (mut v, mut t) = (0.0f32, 0.0f32);
    while t < 120.0 {
        if v >= target {
            return Some((t * 100.0).round() / 100.0);
        }
        v = force_step(profile.mass, v, propulsion(profile, v), dt);
        t += dt;
    }
    None
}

/// Tuning warnings (not errors).
pub fn review(p: &VehicleProfile) -> Vec<String> {
    let mut out = vec![];
    if p.kind == VehicleKind::Car {
        if p.gears.is_empty() {
            out.push("no forward gears — add at least one gear ratio".into());
        }
        if p.gears.windows(2).any(|w| w[1] >= w[0]) {
            out.push("gear ratios should get smaller from first to top gear".into());
        }
        if p.gears.len() > 1 && p.shift_up_rpm > p.max_rpm {
            out.push(format!("shifts up at {} rpm, above the {} rpm redline — it never upshifts", p.shift_up_rpm, p.max_rpm));
        }
        if p.shift_down_rpm >= p.shift_up_rpm * 0.9 {
            out.push("shift-down rpm is close to shift-up rpm: the gearbox will hunt between gears".into());
        }
        if p.idle_rpm >= p.max_rpm * 0.6 {
            out.push("idle rpm is more than 60 % of the redline".into());
        }
        if p.torque_curve.windows(2).any(|w| w[1][0] <= w[0][0]) {
            out.push("torque curve points must have increasing rpm".into());
        }
        if p.high_speed_steer_angle > p.max_steer_angle {
            out.push("steering at speed is larger than the steering lock".into());
        }
        if !(0.35..=0.65).contains(&p.weight_front) {
            out.push(format!("{:.0} % of the weight on the front axle is unusual (35–65 % is typical)", p.weight_front * 100.0));
        }
        let e = estimate(p);
        if e.zero_to_100_s.is_none() && e.top_speed_kmh >= 100.0 {
            out.push("reaches 100 km/h only after more than a minute".into());
        }
        if e.launch_traction_limited && p.traction_control < 0.1 && p.drivetrain != Drivetrain::Awd {
            out.push("first gear has more force than the tyres can take and traction control is off: expect wheelspin (fine for drift setups)".into());
        }
        if e.kw_per_tonne > 400.0 && p.stability_control < 0.1 {
            out.push(format!("{} kW/t with no stability control is hard to drive on a keyboard", e.kw_per_tonne));
        }
    }
    if p.kind == VehicleKind::Hover && p.hover_damper < 1.0 {
        out.push("hover damper under 1 makes the craft bounce".into());
    }
    out
}

// ------------------------------------------------------------------ presets

fn car(name: &str, f: impl FnOnce(&mut VehicleProfile)) -> VehicleProfile {
    let mut p = VehicleProfile {
        name: name.into(),
        kind: VehicleKind::Car,
        drivetrain: Drivetrain::Rwd,
        differential: Differential::Open,
        torque_curve: vec![[0.0, 0.55], [0.3, 0.85], [0.6, 1.0], [0.85, 0.92], [1.0, 0.75]],
        gears: vec![3.4, 2.2, 1.6, 1.25, 1.0, 0.83],
        mass: 1350.0,
        center_of_mass_height: -0.3,
        weight_front: 0.54,
        drag_area: 0.62,
        downforce: 0.8,
        rolling_resistance: 0.015,
        max_torque: 330.0,
        max_rpm: 6800.0,
        idle_rpm: 900.0,
        final_drive: 3.9,
        reverse_ratio: 3.2,
        shift_up_rpm: 6400.0,
        shift_down_rpm: 3000.0,
        shift_time: 0.25,
        wheel_radius: 0.33,
        suspension_distance: 0.2,
        spring: 35000.0,
        damper: 4500.0,
        forward_grip: 1.0,
        sideways_grip: 1.0,
        max_steer_angle: 30.0,
        high_speed_steer_angle: 10.0,
        steer_reference_kmh: 120.0,
        brake_torque: 3000.0,
        handbrake_torque: 4000.0,
        anti_roll: 5000.0,
        traction_control: 0.2,
        stability_control: 0.2,
        thrust: 8000.0,
        reverse_thrust: 3000.0,
        rudder_torque: 4000.0,
        water_drag: 40.0,
        hover_height: 1.2,
        hover_spring: 60.0,
        hover_damper: 8.0,
        hover_thrust: 6500.0,
        hover_turn: 1800.0,
        hover_grip: 2.5,
    };
    f(&mut p);
    p
}

/// Built-in starting points (generic names).
pub fn presets() -> Vec<VehicleProfile> {
    vec![
        car("Arcade", |p| {
            p.drivetrain = Drivetrain::Awd;
            p.mass = 1100.0;
            p.max_torque = 420.0;
            p.max_rpm = 7000.0;
            p.gears = vec![3.2, 2.1, 1.5, 1.15, 0.92];
            p.final_drive = 3.7;
            p.shift_up_rpm = 6600.0;
            p.forward_grip = 1.4;
            p.sideways_grip = 1.4;
            p.traction_control = 0.6;
            p.stability_control = 0.7;
            p.max_steer_angle = 34.0;
            p.high_speed_steer_angle = 14.0;
            p.downforce = 3.0;
            p.drag_area = 0.65;
            p.anti_roll = 9000.0;
            p.shift_time = 0.1;
        }),
        car("Sim-lite", |_| {}),
        car("Drift", |p| {
            p.mass = 1250.0;
            p.max_torque = 450.0;
            p.max_rpm = 7500.0;
            p.gears = vec![3.0, 2.0, 1.45, 1.15, 0.95];
            p.final_drive = 4.1;
            p.shift_up_rpm = 7100.0;
            p.differential = Differential::Locked;
            p.forward_grip = 1.1;
            p.sideways_grip = 0.75;
            p.traction_control = 0.0;
            p.stability_control = 0.0;
            p.max_steer_angle = 45.0;
            p.high_speed_steer_angle = 25.0;
            p.handbrake_torque = 6000.0;
            p.weight_front = 0.52;
            p.downforce = 0.4;
        }),
        car("Heavy truck", |p| {
            p.mass = 9000.0;
            p.max_torque = 1800.0;
            p.max_rpm = 2600.0;
            p.idle_rpm = 600.0;
            p.torque_curve = vec![[0.0, 0.7], [0.3, 0.95], [0.55, 1.0], [0.8, 0.9], [1.0, 0.7]];
            p.gears = vec![6.0, 4.2, 3.0, 2.1, 1.5, 1.1, 0.85];
            p.final_drive = 4.5;
            p.shift_up_rpm = 2300.0;
            p.shift_down_rpm = 1200.0;
            p.shift_time = 0.6;
            p.wheel_radius = 0.52;
            p.suspension_distance = 0.3;
            p.spring = 180000.0;
            p.damper = 16000.0;
            p.max_steer_angle = 28.0;
            p.high_speed_steer_angle = 12.0;
            p.steer_reference_kmh = 80.0;
            p.brake_torque = 12000.0;
            p.handbrake_torque = 10000.0;
            p.drag_area = 6.5;
            p.downforce = 0.0;
            p.traction_control = 0.4;
            p.stability_control = 0.5;
            p.weight_front = 0.45;
            p.anti_roll = 30000.0;
            p.center_of_mass_height = 0.2;
            p.rolling_resistance = 0.008;
        }),
        car("Kart", |p| {
            p.mass = 160.0;
            p.max_torque = 25.0;
            p.max_rpm = 11000.0;
            p.idle_rpm = 2500.0;
            p.torque_curve = vec![[0.0, 0.5], [0.4, 0.85], [0.75, 1.0], [1.0, 0.8]];
            p.gears = vec![1.0];
            p.final_drive = 5.5;
            p.shift_up_rpm = 10800.0;
            p.shift_down_rpm = 4000.0;
            p.differential = Differential::Locked;
            p.wheel_radius = 0.14;
            p.suspension_distance = 0.03;
            p.spring = 20000.0;
            p.damper = 1500.0;
            p.max_steer_angle = 25.0;
            p.high_speed_steer_angle = 14.0;
            p.steer_reference_kmh = 80.0;
            p.brake_torque = 400.0;
            p.handbrake_torque = 0.0;
            p.drag_area = 0.5;
            p.rolling_resistance = 0.02;
            p.forward_grip = 1.2;
            p.sideways_grip = 1.2;
            p.weight_front = 0.42;
            p.downforce = 0.0;
            p.anti_roll = 1000.0;
            p.center_of_mass_height = -0.1;
            p.traction_control = 0.0;
            p.stability_control = 0.0;
        }),
        car("Speedboat", |p| {
            p.kind = VehicleKind::Boat;
            p.mass = 800.0;
            p.thrust = 9000.0;
            p.reverse_thrust = 3000.0;
            p.rudder_torque = 3500.0;
            p.water_drag = 18.0;
            p.drag_area = 1.2;
            p.center_of_mass_height = -0.4;
        }),
        car("Hover racer", |p| {
            p.kind = VehicleKind::Hover;
            p.mass = 600.0;
            p.drag_area = 2.5;
            p.hover_height = 1.2;
            p.hover_spring = 60.0;
            p.hover_damper = 8.0;
            p.hover_thrust = 6500.0;
            p.hover_turn = 1800.0;
            p.hover_grip = 2.5;
            p.center_of_mass_height = -0.2;
        }),
    ]
}

pub fn preset(name: &str) -> Option<VehicleProfile> {
    presets().into_iter().find(|p| p.name.eq_ignore_ascii_case(name.trim()))
}

// ------------------------------------------------------------------ files

pub fn file_stem(name: &str) -> String {
    let s: String = name.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let s = s.trim_matches('_').to_owned();
    if s.is_empty() { "vehicle".into() } else { s }
}

pub fn design_path(name: &str) -> String {
    format!("{DESIGN_DIR}/{}.toml", file_stem(name))
}

pub fn asset_path(name: &str) -> String {
    format!("{ASSET_DIR}/Vehicle_{}.asset", file_stem(name))
}

pub fn save(root: &Path, p: &VehicleProfile) -> Result<String> {
    let rel = design_path(&p.name);
    let abs = root.join(&rel);
    std::fs::create_dir_all(abs.parent().expect("has parent"))?;
    let body = format!("# Vehicle profile (MAGS → Vehicles tab; docs/environment-and-vehicles.md)\n{}", toml::to_string_pretty(p).context("serializing the vehicle profile")?);
    std::fs::write(&abs, body)?;
    Ok(rel)
}

pub fn parse(text: &str) -> Result<VehicleProfile> {
    let p: VehicleProfile = toml::from_str(text).context("parsing the vehicle profile")?;
    Ok(p.clamped())
}

pub fn load(root: &Path, name: &str) -> Result<VehicleProfile> {
    let rel = design_path(name);
    let text = std::fs::read_to_string(root.join(&rel)).with_context(|| format!("{rel} not found"))?;
    parse(&text).with_context(|| format!("in {rel}"))
}

pub fn list(root: &Path) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(root.join(DESIGN_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            (p.extension()?.to_str()? == "toml").then(|| p.file_stem().map(|s| s.to_string_lossy().into_owned()))?
        })
        .collect();
    out.sort();
    out
}

/// Request for the bridge's `vehicle_profile_apply`.
pub fn apply_request(p: &VehicleProfile, path: Option<&str>, assign_to: Option<&str>) -> Value {
    json!({
        "path": path.map(str::to_owned).unwrap_or_else(|| asset_path(&p.name)),
        "profile": p.unity_values(),
        "assignTo": assign_to,
    })
}

/// Everything the tab / tool shows about a profile.
pub fn describe(p: &VehicleProfile) -> Value {
    json!({ "profile": p, "estimate": estimate(p), "warnings": review(p) })
}

// ------------------------------------------------------------------ test tracks

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TrackKind {
    Oval,
    #[serde(rename = "figure-8")]
    Figure8,
    HillClimb,
}

impl std::str::FromStr for TrackKind {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, String> {
        match s.trim().to_ascii_lowercase().replace(['_', ' '], "-").as_str() {
            "oval" => Ok(TrackKind::Oval),
            "figure-8" | "figure8" | "eight" => Ok(TrackKind::Figure8),
            "hill" | "hill-climb" | "hillclimb" => Ok(TrackKind::HillClimb),
            o => Err(format!("unknown track `{o}` (oval, figure-8, hill-climb)")),
        }
    }
}

impl TrackKind {
    pub const ALL: [TrackKind; 3] = [TrackKind::Oval, TrackKind::Figure8, TrackKind::HillClimb];
    pub fn as_str(self) -> &'static str {
        match self {
            TrackKind::Oval => "oval",
            TrackKind::Figure8 => "figure-8",
            TrackKind::HillClimb => "hill-climb",
        }
    }
    pub fn label(self) -> &'static str {
        match self {
            TrackKind::Oval => "Oval",
            TrackKind::Figure8 => "Figure-8",
            TrackKind::HillClimb => "Hill climb",
        }
    }
}

/// A generated test track: the sketch, its levelgen layout and the blockout settings to build it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TestTrack {
    pub kind: TrackKind,
    pub sketch: Sketch,
    pub layout: Layout,
    /// Blockout cell size (m) and level step height (m) for `level_build`.
    pub cell_size: f32,
    pub step_height: f32,
    pub wall_height: f32,
    pub lap_cells: usize,
}

impl TestTrack {
    fn destination_stem(&self, road_width: usize) -> String {
        let kind = self.kind.as_str().replace('-', "_");
        let road_width = road_width.clamp(2, 6);
        format!("Track_{kind}_{}x{}_road{road_width}", self.sketch.width, self.sketch.height)
    }

    pub fn scene_path(&self, road_width: usize) -> String {
        let stem = self.destination_stem(road_width);
        format!("Assets/_Project/Scenes/Levels/{stem}.unity")
    }
}

/// Draw a test track. `scale` 1..3 sizes the track (1 = compact), `width` is the road width in cells.
pub fn test_track(kind: TrackKind, scale: usize, width: usize) -> Result<TestTrack> {
    let scale = scale.clamp(1, 3);
    let tw = width.clamp(2, 6);
    let (rows, heights, lap) = match kind {
        TrackKind::Oval => {
            let (w, h) = (24 + 12 * scale, 14 + 6 * scale);
            let (r, lap) = ring(w, h, tw, &[(0, w)]);
            (r, vec![], lap)
        }
        TrackKind::Figure8 => {
            let (w, h) = (34 + 14 * scale, 14 + 6 * scale);
            let mid = w / 2;
            let (r, lap) = ring(w, h, tw, &[(0, mid + tw / 2 + 1), (mid - tw / 2 - 1, w)]);
            (r, vec![], lap)
        }
        TrackKind::HillClimb => {
            let seg = 4 + 2 * scale;
            let levels: Vec<u8> = vec![0, 1, 2, 3, 4, 3, 2, 1, 0];
            let w = seg * levels.len() + 2;
            let h = tw + 2;
            let mut cells = vec![vec![b'#'; w]; h];
            let mut lv = vec![vec![b'0'; w]; h];
            for (si, l) in levels.iter().enumerate() {
                for x in 1 + si * seg..1 + (si + 1) * seg {
                    for row in cells.iter_mut().take(h - 1).skip(1) {
                        row[x] = b'.';
                    }
                    for row in lv.iter_mut().take(h - 1).skip(1) {
                        row[x] = b'0' + l;
                    }
                }
                // ramp at the lower side of each step: rising → last column of this segment,
                // falling → first column of this (lower) segment
                if si + 1 < levels.len() && levels[si + 1] > *l {
                    let x = (si + 1) * seg;
                    for row in cells.iter_mut().take(h - 1).skip(1) {
                        row[x] = b'/';
                    }
                }
                if si > 0 && levels[si - 1] > *l {
                    let x = 1 + si * seg;
                    for row in cells.iter_mut().take(h - 1).skip(1) {
                        row[x] = b'/';
                    }
                }
            }
            cells[h / 2][1] = b'S';
            cells[h / 2][w - 2] = b'G';
            let rows = cells.into_iter().map(|r| String::from_utf8(r).expect("ascii")).collect();
            let heights = lv.into_iter().map(|r| String::from_utf8(r).expect("digits")).collect();
            (rows, heights, w - 2)
        }
    };
    let width = rows.first().map(|r: &String| r.len()).unwrap_or(0);
    let height = rows.len();
    let sketch = Sketch { version: 1, name: format!("Test track ({})", kind.label()), width, height, rows, heights, brief: format!("vehicle test track: {}", kind.as_str()) };
    sketch.validate_shape()?;
    let export = level_sketch::to_layout(&sketch, 0, usize::MAX)?;
    if !export.layout.validation.goal_reachable {
        bail!("generated {} track is not drivable end to end: {:?}", kind.as_str(), export.layout.validation.issues);
    }
    Ok(TestTrack { kind, sketch, layout: export.layout, cell_size: 4.0, step_height: 0.8, wall_height: 1.2, lap_cells: lap })
}

/// A rectangular ring road (width `tw`) per `(x0, x1)` span, joined where spans overlap, with
/// chamfered outer corners; the infield stays empty behind a low wall. Returns rows + lap length.
fn ring(w: usize, h: usize, tw: usize, spans: &[(usize, usize)]) -> (Vec<String>, usize) {
    let mut road = vec![vec![false; w]; h];
    for &(x0, x1) in spans {
        let (x0, x1) = (x0 + 1, x1.min(w) - 1);
        for (y, row) in road.iter_mut().enumerate().take(h - 1).skip(1) {
            for (x, cell) in row.iter_mut().enumerate().take(x1).skip(x0) {
                let edge = x < x0 + tw || x >= x1 - tw || y < 1 + tw || y >= h - 1 - tw;
                // chamfer the outer corners of this loop
                let (dx, dy) = ((x - x0).min(x1 - 1 - x), (y - 1).min(h - 2 - y));
                if edge && dx + dy >= 1 {
                    *cell = true;
                }
            }
        }
    }
    let mut cells = vec![vec![b' '; w]; h];
    for y in 0..h {
        for x in 0..w {
            if road[y][x] {
                cells[y][x] = b'.';
            } else {
                // a wall wherever a non-road cell touches the road (barriers both sides)
                let touches = [(-1i64, 0i64), (1, 0), (0, -1), (0, 1), (-1, -1), (1, 1), (-1, 1), (1, -1)].iter().any(|(dx, dy)| {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    nx >= 0 && ny >= 0 && (nx as usize) < w && (ny as usize) < h && road[ny as usize][nx as usize]
                });
                if touches {
                    cells[y][x] = b'#';
                }
            }
        }
    }
    // start on the bottom straight, goal half a lap away on the top straight
    let sy = h - 1 - tw.div_ceil(2);
    let gy = tw.div_ceil(2);
    let cx = w / 2;
    cells[sy][cx] = b'S';
    cells[gy][cx] = b'G';
    let lap = 2 * (w - 2 - tw) + 2 * (h - 2 - tw);
    (cells.into_iter().map(|r| String::from_utf8(r).expect("ascii")).collect(), lap)
}

impl crate::engine::Studio {
    /// Create or update the VehicleProfile asset (and optionally assign it to a controller).
    pub async fn vehicle_profile_apply(&self, p: &VehicleProfile, path: Option<&str>, assign_to: Option<&str>) -> Result<Value> {
        let session = crate::editor_session::EditorSession::attach(&self.paths.root).await?;
        session.reconcile_pending_writes()?;
        session.request("vehicle_profile_apply", apply_request(p, path, assign_to)).await
    }

    /// Save the reviewed track in a new test scene through the matching attached Editor.
    pub async fn vehicle_test_track_build(&self, track: &TestTrack, road_width: usize) -> Result<String> {
        let session = crate::editor_session::EditorSession::attach(&self.paths.root).await?;
        session.reconcile_pending_writes()?;
        const COMMAND: &str = "vehicle_track_build_new";
        ensure!(session.supports(COMMAND), "Update AgentBridge in this project to build a separate test scene. The map preview is still available.");
        let stem = track.destination_stem(road_width);
        let scene = track.scene_path(road_width);
        let map = format!("Assets/_Project/Levels/{stem}.level.json");
        let layout = serde_json::to_value(&track.layout)?;
        let result = session.request(COMMAND, json!({
            "stem": stem,
            "layout": layout,
            "cellSize": track.cell_size,
            "stepHeight": track.step_height,
            "wallHeight": track.wall_height,
        })).await?;
        ensure!(result["scene"] == scene && result["saved"] == true,
            "Unity did not confirm the reviewed test scene. Check {scene} before trying again.");
        ensure!(result["layout"] == map, "{scene} was saved, but the map was not confirmed: {}",
            result["layoutError"].as_str().unwrap_or("Unity returned no saved map"));
        let file = self.paths.root.canonicalize()?.join(&map);
        ensure!(file.canonicalize().is_ok_and(|resolved| resolved == file) && file.is_file(),
            "{scene} was saved, but the map is missing from the expected project path");
        const MAX_MAP_BYTES: u64 = 1024 * 1024;
        let mut bytes = Vec::new();
        std::fs::File::open(file)?.take(MAX_MAP_BYTES + 1).read_to_end(&mut bytes)
            .with_context(|| format!("{scene} was saved, but the map could not be read"))?;
        ensure!(bytes.len() as u64 <= MAX_MAP_BYTES && result["layoutSha256"] == crate::golden::sha256_hex(&bytes)
            && serde_json::from_slice::<Layout>(&bytes).ok().as_ref() == Some(&track.layout),
            "{scene} was saved, but the map differs from the reviewed track");
        Ok(scene)
    }
}

/// `level_build` arguments for a test track.
pub fn track_build_request(t: &TestTrack, scene_path: Option<&str>) -> Value {
    let mut v = json!({
        "layout": t.layout,
        "mode": "blockout",
        "cellSize": t.cell_size,
        "stepHeight": t.step_height,
        "wallHeight": t.wall_height,
        "name": format!("TestTrack_{}", t.kind.label().replace(['-', ' '], "")),
        "replace": true,
    });
    if let Some(s) = scene_path {
        v["scenePath"] = json!(s);
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_track_variant_has_a_distinct_scene_destination() -> Result<()> {
        let mut paths = std::collections::BTreeSet::new();
        for kind in TrackKind::ALL {
            for scale in 1..=3 {
                for width in 2..=6 {
                    let path = test_track(kind, scale, width)?.scene_path(width);
                    assert!(path.starts_with("Assets/_Project/Scenes/Levels/Track_"));
                    assert!(path.ends_with(".unity"));
                    assert!(paths.insert(path));
                }
            }
        }
        Ok(())
    }

    #[test]
    fn presets_are_valid_distinct_and_in_range() {
        let p = presets();
        assert_eq!(p.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Arcade", "Sim-lite", "Drift", "Heavy truck", "Kart", "Speedboat", "Hover racer"]);
        for v in &p {
            assert_eq!(&v.clone().clamped(), v, "{} is inside every field range", v.name);
            let e = estimate(v);
            assert!(e.top_speed_kmh > 20.0, "{} top speed {}", v.name, e.top_speed_kmh);
        }
        let speeds: Vec<f32> = p.iter().take(5).map(|v| estimate(v).top_speed_kmh).collect();
        assert!(speeds[3] < speeds[0] && speeds[3] < speeds[1], "the truck is the slowest road vehicle: {speeds:?}");
    }

    #[test]
    fn gearing_and_top_speed() {
        let mut p = preset("Sim-lite").unwrap();
        // redline speed in gear: v = maxRpm / (60/2π · g · fd) · r
        let v_red = 6800.0 / (60.0 / std::f32::consts::TAU * 3.4 * 3.9) * 0.33;
        let e = estimate(&p);
        assert!((e.speed_per_gear_kmh[0] - (v_red * 3.6 * 10.0).round() / 10.0).abs() < 0.11, "{:?}", e.speed_per_gear_kmh);
        assert!(e.speed_per_gear_kmh.windows(2).all(|w| w[1] > w[0]));
        assert!(e.top_speed_kmh > 180.0 && e.top_speed_kmh < 320.0, "{}", e.top_speed_kmh);
        assert!(rpm_at(&p, v_red, 3.4) - 6800.0 < 0.5);
        // a much draggier body is drag limited and slower
        p.drag_area = 6.0;
        let draggy = estimate(&p);
        assert_eq!(draggy.limited_by, "drag");
        assert!(draggy.top_speed_kmh < e.top_speed_kmh);
        // a short single gear is redline limited
        let kart = estimate(&preset("Kart").unwrap());
        assert_eq!((kart.limited_by, kart.top_speed_gear), ("redline", Some(1)));
        assert!((kart.top_speed_kmh - kart.speed_per_gear_kmh[0]).abs() < 0.5);
    }

    #[test]
    fn drive_preview_uses_the_estimated_acceleration_and_kind() {
        let car = preset("Sim-lite").expect("built-in car");
        let trace = drive_preview(&car);
        assert_eq!(trace.len(), 49);
        assert_eq!(trace[0].speed_kmh, 0.0);
        assert_eq!(trace[0].gear, Some(1));
        assert_eq!(trace.last().unwrap().time_s, 12.0);
        assert!(trace.iter().any(|sample| sample.gear > Some(1)));
        let crossing = trace.iter().find(|sample| sample.speed_kmh >= 100.0).unwrap();
        let estimate = simulate_car(&car, 100.0 / KMH).unwrap();
        assert!((crossing.time_s - estimate).abs() <= 0.26);

        for name in ["Speedboat", "Hover racer"] {
            let trace = drive_preview(&preset(name).unwrap());
            assert!(trace.last().unwrap().speed_kmh > 0.0);
            assert!(trace.iter().all(|sample| sample.gear.is_none() && !sample.shifting));
        }
        let empty = VehicleProfile { gears: vec![], ..car };
        assert!(drive_preview(&empty).iter().all(|sample| sample.speed_kmh == 0.0 && sample.gear.is_none()));
    }

    #[test]
    fn acceleration_simulation() {
        let arcade = estimate(&preset("Arcade").unwrap());
        let sim = estimate(&preset("Sim-lite").unwrap());
        let truck = estimate(&preset("Heavy truck").unwrap());
        let (a, s) = (arcade.zero_to_100_s.unwrap(), sim.zero_to_100_s.unwrap());
        assert!(a > 2.0 && a < s, "arcade {a} vs sim-lite {s}");
        assert!(s > 4.0 && s < 12.0, "{s}");
        assert!(truck.zero_to_100_s.is_none_or(|t| t > s * 2.0), "{:?}", truck.zero_to_100_s);
        // more power, same everything else: quicker
        let mut p = preset("Sim-lite").unwrap();
        p.max_torque *= 1.5;
        assert!(simulate_car(&p, 100.0 / 3.6).unwrap() < s);
        // no gears: no estimate
        p.gears.clear();
        assert!(simulate_car(&p, 10.0).is_none());
        // traction caps the launch: grip 0.3 RWD is slower than grip 1.0
        let mut slick = preset("Sim-lite").unwrap();
        slick.forward_grip = 0.3;
        assert!(estimate(&slick).launch_traction_limited);
        assert!(simulate_car(&slick, 100.0 / 3.6).unwrap() > s);
    }

    #[test]
    fn power_curve_and_weight() {
        let p = preset("Sim-lite").unwrap();
        assert!((p.torque_at(0.6 * 6800.0) - 330.0).abs() < 1e-3);
        assert!((p.torque_at(0.0) - 330.0 * 0.55).abs() < 1e-3);
        assert!((p.torque_at(99999.0) - 330.0 * 0.75).abs() < 1e-3);
        let e = estimate(&p);
        assert!(e.peak_power_kw > 150.0 && e.peak_power_kw < 260.0, "{}", e.peak_power_kw);
        assert!(e.peak_power_rpm > 3500.0);
        assert!((e.front_kg + e.rear_kg - p.mass).abs() < 1e-3 && (e.front_kg - p.mass * 0.54).abs() < 1e-3);
        assert_eq!(curve(&[], 0.3), 1.0);
        assert_eq!(curve(&[[0.5, 0.7]], 0.9), 0.7);
    }

    #[test]
    fn boat_and_hover_estimates() {
        let boat = preset("Speedboat").unwrap();
        let e = estimate(&boat);
        assert!((e.top_speed_kmh - (9000.0f32 / 18.0).sqrt() * 3.6).abs() < 0.11);
        assert!(e.time_to_90pct_top_s.unwrap() > 1.0);
        assert_eq!(e.limited_by, "thrust");
        let hover = estimate(&preset("Hover racer").unwrap());
        assert!(hover.top_speed_kmh > 100.0 && hover.zero_to_100_s.is_some());
    }

    #[test]
    fn review_flags_bad_setups() {
        let mut p = preset("Sim-lite").unwrap();
        assert!(review(&p).is_empty(), "{:?}", review(&p));
        p.gears = vec![1.0, 2.0];
        p.shift_up_rpm = 9000.0;
        p.high_speed_steer_angle = 40.0;
        let r = review(&p).join("\n");
        for needle in ["smaller", "never upshifts", "steering at speed"] {
            assert!(r.contains(needle), "{needle}: {r}");
        }
        assert!(review(&preset("Drift").unwrap()).iter().any(|w| w.contains("wheelspin")), "{:?}", review(&preset("Drift").unwrap()));
    }

    #[test]
    fn set_clamps_and_unity_values() {
        let mut p = VehicleProfile::default();
        assert_eq!(p.set("mass", 1.0).unwrap(), 50.0);
        assert_eq!(p.set("weight_front", 0.557).unwrap(), 0.56);
        assert!(p.set("warp", 1.0).is_err());
        assert!(p.set("mass", f32::INFINITY).is_err());
        let v = p.unity_values();
        assert_eq!(v["mass"], json!(50.0));
        assert_eq!(v["kind"], json!(0));
        assert_eq!(v["drivetrain"], json!(2), "Arcade is AWD");
        assert_eq!(v["torqueCurve"][2]["y"], json!(1.0));
        assert_eq!(v.len(), FIELDS.len() + 5);
        assert_eq!(fields_for(VehicleKind::Boat).filter(|f| f.kinds == "boat").count(), 4);
        let mut bad = p.clone();
        bad.torque_curve = vec![[0.9, 2.0], [0.1, 0.5]];
        bad.gears = vec![2.0, -1.0, f32::NAN];
        let c = bad.clamped();
        assert_eq!(c.torque_curve, vec![[0.1, 0.5], [0.9, 1.0]]);
        assert_eq!(c.gears, vec![2.0]);
    }

    #[test]
    fn save_load_list_apply() {
        let t = tempfile::tempdir().unwrap();
        let mut p = preset("Drift").unwrap();
        p.name = "Street drift".into();
        assert_eq!(save(t.path(), &p).unwrap(), "Design/vehicles/Street_drift.toml");
        assert_eq!(list(t.path()), ["Street_drift"]);
        assert_eq!(load(t.path(), "Street drift").unwrap(), p);
        let req = apply_request(&p, None, Some("Player/Car"));
        assert_eq!(req["path"], "Assets/_Project/Settings/Vehicles/Vehicle_Street_drift.asset");
        assert_eq!(req["profile"]["differential"], json!(1));
        assert_eq!(req["assignTo"], "Player/Car");
        assert!(parse("name = \"x\"\nmas = 3").is_err(), "typos are rejected");
    }

    #[test]
    fn test_tracks_are_drivable() {
        for kind in TrackKind::ALL {
            for scale in 1..=3 {
                let t = test_track(kind, scale, 4).unwrap();
                assert!(t.layout.validation.goal_reachable, "{kind:?} {scale}: {:?}", t.layout.validation.issues);
                assert!(t.layout.width <= level_sketch::MAX_W && t.layout.height <= level_sketch::MAX_H);
                assert!(t.lap_cells > 20);
                let req = track_build_request(&t, Some("Assets/Scenes/Track.unity"));
                assert_eq!(req["mode"], "blockout");
                assert_eq!(req["scenePath"], "Assets/Scenes/Track.unity");
            }
        }
        let hill = test_track(TrackKind::HillClimb, 1, 4).unwrap();
        assert!(!hill.layout.ramps.is_empty() && !hill.layout.heights.is_empty(), "the hill climb has ramps and levels");
        assert!(hill.layout.heights.iter().any(|r| r.contains('4')));
        let oval = test_track(TrackKind::Oval, 1, 3).unwrap();
        assert!(oval.layout.grid.iter().any(|r| r.contains('S')) && oval.layout.grid.iter().any(|r| r.contains('G')));
        assert_eq!("figure8".parse::<TrackKind>().unwrap(), TrackKind::Figure8);
        assert!("donut".parse::<TrackKind>().is_err());
    }
}

#[cfg(test)]
mod csharp_sync {
    #[test]
    fn fields_exist_on_vehicle_profile_with_the_same_ranges() {
        let cs = include_str!("../../studio-templates/starter/Vehicles/VehicleProfile.cs");
        for f in super::FIELDS {
            assert!(cs.contains(&format!("public float {} =", f.unity)), "VehicleProfile has no field {}", f.unity);
            assert!(cs.contains(&format!("[Tweakable({}f, {}f, {}f,", f.min, f.max, f.step)), "{}: Tweakable range differs from FIELDS ({}..{} step {})", f.unity, f.min, f.max, f.step);
        }
        for k in ["public VehicleKind kind", "public Drivetrain drivetrain", "public Differential differential", "public Vector2[] torqueCurve", "public float[] gears"] {
            assert!(cs.contains(k), "VehicleProfile lacks `{k}`");
        }
    }
}
