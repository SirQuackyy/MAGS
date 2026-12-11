//! Controller feel tuner: platformer/character movement described in designer terms (jump
//! height, time to apex, time to fall, acceleration times, coyote time…) turned into physics
//! values, an arc preview and the `CharacterFeel` ScriptableObject of the core starter kit.
//!
//! Formulas (the C# `CharacterFeel` computes exactly the same; units metres / seconds):
//! * rising gravity `g_up = 2·h / t_apex²`, jump velocity `v0 = 2·h / t_apex`
//! * falling gravity `g_down = 2·h / t_fall²` (fall time from the apex back to take-off height)
//! * ground acceleration `max_speed / accel_time`, deceleration `max_speed / decel_time`,
//!   air acceleration `ground acceleration × air_control`
//! * releasing jump while rising multiplies the upward velocity by `jump_cut` → the shortest hop
//!   reaches `h · jump_cut²`
//! * falling is clamped at `terminal_velocity`; dash speed `dash_distance / dash_duration`
//! * Unity 2D: `gravityScale = g / |Physics2D.gravity.y|` (9.81 by default).

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::path::Path;

pub const DESIGN_DIR: &str = "Design/feel";
/// Default folder of the CharacterFeel assets `feel_profile_apply` writes.
pub const ASSET_DIR: &str = "Assets/_Project/Settings/Feel";
pub const UNITY_GRAVITY: f64 = 9.81;

/// Designer-facing inputs. Field names match `CharacterFeel.cs` (camelCase on the C# side).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct FeelDesign {
    pub name: String,
    /// Metres from take-off to the apex of a full jump.
    pub jump_height: f64,
    /// Seconds from take-off to the apex.
    pub time_to_apex: f64,
    /// Seconds from the apex back down to take-off height.
    pub time_to_fall: f64,
    /// 0..1 — share of ground acceleration available in the air.
    pub air_control: f64,
    /// Seconds from standing to max speed.
    pub accel_time: f64,
    /// Seconds from max speed to standing.
    pub decel_time: f64,
    /// m/s.
    pub max_speed: f64,
    pub coyote_ms: f64,
    pub jump_buffer_ms: f64,
    /// 0..1 — share of upward velocity kept when jump is released early (1 = no variable jump).
    pub jump_cut: f64,
    /// Max fall speed in m/s.
    pub terminal_velocity: f64,
    /// Metres; 0 disables dashing.
    pub dash_distance: f64,
    pub dash_duration: f64,
}

impl Default for FeelDesign {
    fn default() -> Self {
        presets().remove(0)
    }
}

/// One designer field: key (snake_case), label, unit, range and step for the UI.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct FieldSpec {
    pub key: &'static str,
    /// camelCase name of the CharacterFeel field.
    pub unity: &'static str,
    pub label: &'static str,
    pub unit: &'static str,
    pub min: f64,
    pub max: f64,
    pub step: f64,
    pub group: &'static str,
}

pub const FIELDS: &[FieldSpec] = &[
    FieldSpec { key: "jump_height", unity: "jumpHeight", label: "Jump height", unit: "m", min: 0.2, max: 10.0, step: 0.05, group: "Jump" },
    FieldSpec { key: "time_to_apex", unity: "timeToApex", label: "Time to apex", unit: "s", min: 0.08, max: 1.5, step: 0.01, group: "Jump" },
    FieldSpec { key: "time_to_fall", unity: "timeToFall", label: "Time to fall", unit: "s", min: 0.06, max: 1.5, step: 0.01, group: "Jump" },
    FieldSpec { key: "jump_cut", unity: "jumpCut", label: "Jump cut (velocity kept on release)", unit: "×", min: 0.0, max: 1.0, step: 0.05, group: "Jump" },
    FieldSpec { key: "terminal_velocity", unity: "terminalVelocity", label: "Terminal velocity", unit: "m/s", min: 2.0, max: 80.0, step: 0.5, group: "Jump" },
    FieldSpec { key: "coyote_ms", unity: "coyoteMs", label: "Coyote time", unit: "ms", min: 0.0, max: 300.0, step: 5.0, group: "Forgiveness" },
    FieldSpec { key: "jump_buffer_ms", unity: "jumpBufferMs", label: "Jump buffer", unit: "ms", min: 0.0, max: 300.0, step: 5.0, group: "Forgiveness" },
    FieldSpec { key: "max_speed", unity: "maxSpeed", label: "Max run speed", unit: "m/s", min: 0.5, max: 40.0, step: 0.25, group: "Run" },
    FieldSpec { key: "accel_time", unity: "accelTime", label: "Time to max speed", unit: "s", min: 0.0, max: 2.0, step: 0.01, group: "Run" },
    FieldSpec { key: "decel_time", unity: "decelTime", label: "Time to stop", unit: "s", min: 0.0, max: 2.0, step: 0.01, group: "Run" },
    FieldSpec { key: "air_control", unity: "airControl", label: "Air control", unit: "×", min: 0.0, max: 1.0, step: 0.05, group: "Run" },
    FieldSpec { key: "dash_distance", unity: "dashDistance", label: "Dash distance", unit: "m", min: 0.0, max: 20.0, step: 0.1, group: "Dash" },
    FieldSpec { key: "dash_duration", unity: "dashDuration", label: "Dash duration", unit: "s", min: 0.03, max: 1.0, step: 0.01, group: "Dash" },
];

impl FeelDesign {
    pub fn get(&self, key: &str) -> Option<f64> {
        Some(match key {
            "jump_height" => self.jump_height,
            "time_to_apex" => self.time_to_apex,
            "time_to_fall" => self.time_to_fall,
            "air_control" => self.air_control,
            "accel_time" => self.accel_time,
            "decel_time" => self.decel_time,
            "max_speed" => self.max_speed,
            "coyote_ms" => self.coyote_ms,
            "jump_buffer_ms" => self.jump_buffer_ms,
            "jump_cut" => self.jump_cut,
            "terminal_velocity" => self.terminal_velocity,
            "dash_distance" => self.dash_distance,
            "dash_duration" => self.dash_duration,
            _ => return None,
        })
    }

    /// Set a field, clamped to its range and snapped to its step. Unknown keys are an error.
    pub fn set(&mut self, key: &str, v: f64) -> Result<f64> {
        let spec = FIELDS.iter().find(|f| f.key == key).with_context(|| format!("unknown feel field `{key}`"))?;
        if !v.is_finite() {
            bail!("{key} must be a number");
        }
        let snapped = ((v / spec.step).round() * spec.step).clamp(spec.min, spec.max);
        let snapped = (snapped * 1e6).round() / 1e6;
        let slot = match key {
            "jump_height" => &mut self.jump_height,
            "time_to_apex" => &mut self.time_to_apex,
            "time_to_fall" => &mut self.time_to_fall,
            "air_control" => &mut self.air_control,
            "accel_time" => &mut self.accel_time,
            "decel_time" => &mut self.decel_time,
            "max_speed" => &mut self.max_speed,
            "coyote_ms" => &mut self.coyote_ms,
            "jump_buffer_ms" => &mut self.jump_buffer_ms,
            "jump_cut" => &mut self.jump_cut,
            "terminal_velocity" => &mut self.terminal_velocity,
            "dash_distance" => &mut self.dash_distance,
            _ => &mut self.dash_duration,
        };
        *slot = snapped;
        Ok(snapped)
    }

    /// Clamp every field into its range (used after loading hand-edited files).
    pub fn clamped(mut self) -> Self {
        for f in FIELDS {
            let v = self.get(f.key).unwrap_or(f.min);
            let v = if v.is_finite() { v.clamp(f.min, f.max) } else { f.min };
            let _ = self.set(f.key, v);
        }
        self
    }

    /// Values for `feel_profile_apply` / `CharacterFeel` (camelCase field → number).
    pub fn unity_values(&self) -> Map<String, Value> {
        FIELDS.iter().map(|f| (f.unity.to_owned(), json!(self.get(f.key).unwrap_or(0.0)))).collect()
    }
}

/// Physics values derived from a design.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Derived {
    pub gravity_up: f64,
    pub gravity_down: f64,
    pub jump_velocity: f64,
    /// `g_down / g_up` (the "fall multiplier" many controllers use).
    pub fall_multiplier: f64,
    pub gravity_scale_2d_up: f64,
    pub gravity_scale_2d_down: f64,
    pub ground_acceleration: f64,
    pub ground_deceleration: f64,
    pub air_acceleration: f64,
    /// Lowest jump (released immediately).
    pub min_jump_height: f64,
    /// Seconds in the air for a full jump (terminal velocity respected).
    pub air_time: f64,
    /// Horizontal metres covered by a full jump at max speed.
    pub jump_distance: f64,
    pub coyote_seconds: f64,
    pub jump_buffer_seconds: f64,
    pub dash_speed: f64,
    /// Fall time actually used after the apex (≥ time_to_fall when terminal velocity clamps).
    pub fall_time_effective: f64,
    pub terminal_clamps: bool,
}

const MIN_T: f64 = 1e-3;

pub fn derive(d: &FeelDesign) -> Derived {
    let h = d.jump_height.max(0.01);
    let ta = d.time_to_apex.max(MIN_T);
    let tf = d.time_to_fall.max(MIN_T);
    let g_up = 2.0 * h / (ta * ta);
    let g_down = 2.0 * h / (tf * tf);
    let v0 = 2.0 * h / ta;
    let accel = d.max_speed / d.accel_time.max(MIN_T);
    let decel = d.max_speed / d.decel_time.max(MIN_T);
    let (fall_eff, clamps) = fall_time(h, g_down, d.terminal_velocity);
    Derived {
        gravity_up: g_up,
        gravity_down: g_down,
        jump_velocity: v0,
        fall_multiplier: g_down / g_up,
        gravity_scale_2d_up: g_up / UNITY_GRAVITY,
        gravity_scale_2d_down: g_down / UNITY_GRAVITY,
        ground_acceleration: accel,
        ground_deceleration: decel,
        air_acceleration: accel * d.air_control.clamp(0.0, 1.0),
        min_jump_height: h * d.jump_cut.clamp(0.0, 1.0).powi(2),
        air_time: ta + fall_eff,
        jump_distance: d.max_speed * (ta + fall_eff),
        coyote_seconds: d.coyote_ms.max(0.0) / 1000.0,
        jump_buffer_seconds: d.jump_buffer_ms.max(0.0) / 1000.0,
        dash_speed: if d.dash_distance > 0.0 { d.dash_distance / d.dash_duration.max(MIN_T) } else { 0.0 },
        fall_time_effective: fall_eff,
        terminal_clamps: clamps,
    }
}

/// Time to fall `h` metres from rest under `g`, with speed capped at `vt`.
fn fall_time(h: f64, g: f64, vt: f64) -> (f64, bool) {
    let free = (2.0 * h / g).sqrt();
    if vt <= 0.0 || g * free <= vt {
        return (free, false);
    }
    let t1 = vt / g;
    let d1 = vt * vt / (2.0 * g);
    (t1 + (h - d1) / vt, true)
}

/// One sample of the arc preview.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ArcPoint {
    pub t: f64,
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Arc {
    pub points: Vec<ArcPoint>,
    pub apex: ArcPoint,
    pub landing: ArcPoint,
    /// Every 0.1 s (for timing ticks on the preview).
    pub ticks: Vec<ArcPoint>,
    /// The shortest hop (jump released at once), same horizontal speed.
    pub short_hop: Vec<ArcPoint>,
}

/// Full-speed jump trajectory from (0, 0), sampled every `dt` seconds.
pub fn sample_arc(d: &FeelDesign, dt: f64) -> Arc {
    let dv = derive(d);
    let dt = dt.clamp(0.002, 0.1);
    let vx = d.max_speed.max(0.0);
    let (points, apex, landing) = integrate(dv.jump_velocity, dv.gravity_up, dv.gravity_down, d.terminal_velocity, vx, dt);
    let (short, _, _) = integrate(dv.jump_velocity * d.jump_cut.clamp(0.0, 1.0), dv.gravity_up, dv.gravity_down, d.terminal_velocity, vx, dt);
    let ticks = (0..)
        .map(|i| i as f64 * 0.1)
        .take_while(|t| *t <= landing.t + 1e-9)
        .map(|t| position_at(dv.jump_velocity, dv.gravity_up, dv.gravity_down, d.terminal_velocity, vx, t))
        .collect();
    Arc { points, apex, landing, ticks, short_hop: short }
}

/// Analytic position at time `t` (rise under g_up until vy = 0, then fall under g_down capped).
fn position_at(v0: f64, g_up: f64, g_down: f64, vt: f64, vx: f64, t: f64) -> ArcPoint {
    let ta = v0 / g_up;
    let y = if t <= ta {
        v0 * t - 0.5 * g_up * t * t
    } else {
        let h = v0 * v0 / (2.0 * g_up);
        let tf = t - ta;
        let t1 = if vt > 0.0 { vt / g_down } else { f64::INFINITY };
        let fallen = if tf <= t1 { 0.5 * g_down * tf * tf } else { 0.5 * g_down * t1 * t1 + vt * (tf - t1) };
        h - fallen
    };
    ArcPoint { t, x: vx * t, y: y.max(0.0) }
}

fn integrate(v0: f64, g_up: f64, g_down: f64, vt: f64, vx: f64, dt: f64) -> (Vec<ArcPoint>, ArcPoint, ArcPoint) {
    let ta = if g_up > 0.0 { v0 / g_up } else { 0.0 };
    let h = if g_up > 0.0 { v0 * v0 / (2.0 * g_up) } else { 0.0 };
    let (tf, _) = if h > 0.0 { fall_time(h, g_down, vt) } else { (0.0, false) };
    let total = ta + tf;
    let mut pts = vec![];
    let mut t = 0.0;
    while t < total && pts.len() < 5000 {
        pts.push(position_at(v0, g_up, g_down, vt, vx, t));
        t += dt;
    }
    let landing = ArcPoint { t: total, x: vx * total, y: 0.0 };
    pts.push(landing);
    (pts, ArcPoint { t: ta, x: vx * ta, y: h }, landing)
}

/// Design problems worth a warning (not hard errors).
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FeelIssue {
    pub field: &'static str,
    pub message: String,
}

pub fn review(d: &FeelDesign) -> Vec<FeelIssue> {
    let dv = derive(d);
    let mut out = vec![];
    if d.time_to_fall > d.time_to_apex * 1.15 {
        out.push(FeelIssue { field: "time_to_fall", message: "falling slower than rising feels floaty — most action platformers fall faster than they rise".into() });
    }
    if d.time_to_apex < 0.18 {
        out.push(FeelIssue { field: "time_to_apex", message: "under 0.18 s to the apex is very twitchy — hard to steer in the air".into() });
    }
    if d.coyote_ms > 180.0 {
        out.push(FeelIssue { field: "coyote_ms", message: "more than ~180 ms of coyote time lets players jump visibly after leaving a ledge".into() });
    }
    if d.jump_buffer_ms < 50.0 {
        out.push(FeelIssue { field: "jump_buffer_ms", message: "a jump buffer under 50 ms drops presses made just before landing".into() });
    }
    if dv.terminal_clamps && dv.fall_time_effective > d.time_to_fall * 1.3 {
        out.push(FeelIssue { field: "terminal_velocity", message: format!("terminal velocity clamps the fall: it takes {:.2} s instead of {:.2} s", dv.fall_time_effective, d.time_to_fall) });
    }
    if d.air_control < 0.2 && d.max_speed > 0.0 {
        out.push(FeelIssue { field: "air_control", message: "little air control: players can barely correct mid-jump (fine for weighty games)".into() });
    }
    if d.dash_distance > 0.0 && dv.dash_speed > d.terminal_velocity.max(d.max_speed) * 3.0 {
        out.push(FeelIssue { field: "dash_duration", message: format!("dash speed {:.1} m/s may tunnel through thin colliders — use continuous collision or a longer dash", dv.dash_speed) });
    }
    out
}

/// Built-in starting points (generic names on purpose).
pub fn presets() -> Vec<FeelDesign> {
    vec![
        FeelDesign {
            name: "Snappy".into(),
            jump_height: 3.0,
            time_to_apex: 0.34,
            time_to_fall: 0.26,
            air_control: 0.85,
            accel_time: 0.08,
            decel_time: 0.05,
            max_speed: 8.0,
            coyote_ms: 100.0,
            jump_buffer_ms: 120.0,
            jump_cut: 0.5,
            terminal_velocity: 24.0,
            dash_distance: 0.0,
            dash_duration: 0.15,
        },
        FeelDesign {
            name: "Floaty".into(),
            jump_height: 3.6,
            time_to_apex: 0.6,
            time_to_fall: 0.55,
            air_control: 0.65,
            accel_time: 0.25,
            decel_time: 0.3,
            max_speed: 6.0,
            coyote_ms: 130.0,
            jump_buffer_ms: 130.0,
            jump_cut: 0.7,
            terminal_velocity: 10.0,
            dash_distance: 0.0,
            dash_duration: 0.2,
        },
        FeelDesign {
            name: "Heavy".into(),
            jump_height: 1.8,
            time_to_apex: 0.4,
            time_to_fall: 0.28,
            air_control: 0.3,
            accel_time: 0.35,
            decel_time: 0.2,
            max_speed: 5.0,
            coyote_ms: 80.0,
            jump_buffer_ms: 100.0,
            jump_cut: 0.8,
            terminal_velocity: 30.0,
            dash_distance: 0.0,
            dash_duration: 0.2,
        },
        FeelDesign {
            name: "Precise".into(),
            jump_height: 2.6,
            time_to_apex: 0.3,
            time_to_fall: 0.22,
            air_control: 1.0,
            accel_time: 0.03,
            decel_time: 0.03,
            max_speed: 9.0,
            coyote_ms: 90.0,
            jump_buffer_ms: 130.0,
            jump_cut: 0.4,
            terminal_velocity: 22.0,
            dash_distance: 3.5,
            dash_duration: 0.12,
        },
    ]
}

pub fn preset(name: &str) -> Option<FeelDesign> {
    presets().into_iter().find(|p| p.name.eq_ignore_ascii_case(name))
}

// ------------------------------------------------------------------ files

fn file_stem(name: &str) -> String {
    let s: String = name.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let s = s.trim_matches('_').to_owned();
    if s.is_empty() { "feel".into() } else { s }
}

pub fn design_path(name: &str) -> String {
    format!("{DESIGN_DIR}/{}.toml", file_stem(name))
}

pub fn asset_path(name: &str) -> String {
    format!("{ASSET_DIR}/CharacterFeel_{}.asset", file_stem(name))
}

pub fn save(root: &Path, d: &FeelDesign) -> Result<String> {
    let rel = design_path(&d.name);
    let abs = root.join(&rel);
    std::fs::create_dir_all(abs.parent().expect("has parent"))?;
    let body = format!(
        "# Character feel (GameDev Agent Studio → Feel tuner). Derived physics: see docs/feel-tuner.md.\n{}",
        toml::to_string_pretty(d).context("serializing the feel design")?
    );
    std::fs::write(&abs, body)?;
    Ok(rel)
}

pub fn load(root: &Path, name: &str) -> Result<FeelDesign> {
    let rel = design_path(name);
    let text = std::fs::read_to_string(root.join(&rel)).with_context(|| format!("{rel} not found"))?;
    let d: FeelDesign = toml::from_str(&text).with_context(|| format!("parsing {rel}"))?;
    Ok(d.clamped())
}

/// Saved designs (file stems) under `Design/feel/`.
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

/// Request for the bridge's `feel_profile_apply`.
pub fn apply_request(d: &FeelDesign, path: Option<&str>) -> Value {
    json!({ "path": path.map(str::to_owned).unwrap_or_else(|| asset_path(&d.name)), "values": d.unity_values() })
}

impl crate::engine::Studio {
    /// Create or update the CharacterFeel asset for a design in the open Editor.
    pub async fn feel_profile_apply(&self, d: &FeelDesign, path: Option<&str>) -> Result<Value> {
        let cfg = self.config();
        let mut b = crate::unity::UnityBridge::new(&self.paths.root, cfg.unity.editor_path.clone());
        b.eval_cli = cfg.unity.eval_cli.clone();
        if !b.is_online() {
            bail!("open the project in Unity to apply the feel profile");
        }
        let req = apply_request(d, path);
        let opts = crate::unity::CallOptions { timeout: std::time::Duration::from_secs(30), role: "studio".into(), allow_batch: false };
        b.call("feel_profile_apply", req, &opts).await?.into_result()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-6 * a.abs().max(1.0)
    }

    #[test]
    fn apex_height_and_time_round_trip() {
        for d in presets() {
            let dv = derive(&d);
            // v0 under g_up reaches h at t_apex
            let ta = dv.jump_velocity / dv.gravity_up;
            let h = dv.jump_velocity * dv.jump_velocity / (2.0 * dv.gravity_up);
            assert!(close(ta, d.time_to_apex), "{}: {ta}", d.name);
            assert!(close(h, d.jump_height), "{}: {h}", d.name);
            // falling h under g_down takes t_fall (when not clamped)
            if !dv.terminal_clamps {
                assert!(close((2.0 * d.jump_height / dv.gravity_down).sqrt(), d.time_to_fall), "{}", d.name);
                assert!(close(dv.air_time, d.time_to_apex + d.time_to_fall));
            }
            assert!(close(dv.fall_multiplier, (d.time_to_apex / d.time_to_fall).powi(2)));
            assert!(close(dv.gravity_scale_2d_up * UNITY_GRAVITY, dv.gravity_up));
            assert!(close(dv.min_jump_height, d.jump_height * d.jump_cut * d.jump_cut));
        }
    }

    #[test]
    fn concrete_numbers() {
        let d = FeelDesign { jump_height: 2.0, time_to_apex: 0.4, time_to_fall: 0.3, max_speed: 6.0, accel_time: 0.2, decel_time: 0.1, air_control: 0.5, terminal_velocity: 100.0, ..FeelDesign::default() };
        let dv = derive(&d);
        assert!(close(dv.gravity_up, 25.0));
        assert!(close(dv.jump_velocity, 10.0));
        assert!(close(dv.gravity_down, 2.0 * 2.0 / 0.09));
        assert!(close(dv.ground_acceleration, 30.0));
        assert!(close(dv.ground_deceleration, 60.0));
        assert!(close(dv.air_acceleration, 15.0));
        assert!(close(dv.jump_distance, 6.0 * 0.7));
    }

    #[test]
    fn terminal_velocity_lengthens_the_fall() {
        let mut d = FeelDesign { jump_height: 4.0, time_to_apex: 0.5, time_to_fall: 0.4, terminal_velocity: 80.0, ..FeelDesign::default() };
        assert!(!derive(&d).terminal_clamps); // free fall reaches 2h/tf = 20 m/s
        d.terminal_velocity = 10.0;
        let dv = derive(&d);
        assert!(dv.terminal_clamps);
        // t1 = vt/g = 10/50 = 0.2 s covering 1 m, then 3 m at 10 m/s = 0.3 s
        assert!(close(dv.fall_time_effective, 0.5), "{}", dv.fall_time_effective);
        let arc = sample_arc(&d, 0.01);
        assert!(close(arc.landing.t, 1.0));
        assert!(arc.points.windows(2).all(|w| w[1].t > w[0].t));
    }

    #[test]
    fn arc_sampling_hits_apex_and_lands() {
        let d = preset("snappy").unwrap();
        let arc = sample_arc(&d, 0.01);
        assert!(close(arc.apex.y, d.jump_height));
        assert!(close(arc.apex.t, d.time_to_apex));
        assert_eq!(arc.landing.y, 0.0);
        assert!(close(arc.landing.x, d.max_speed * arc.landing.t));
        let top = arc.points.iter().map(|p| p.y).fold(0.0, f64::max);
        assert!(top <= d.jump_height + 1e-9 && top > d.jump_height * 0.99);
        assert!(arc.points.iter().all(|p| p.y >= 0.0));
        assert_eq!(arc.ticks.first().unwrap().t, 0.0);
        let hop_top = arc.short_hop.iter().map(|p| p.y).fold(0.0, f64::max);
        assert!((hop_top - d.jump_height * d.jump_cut.powi(2)).abs() < 0.05, "{hop_top}");
    }

    #[test]
    fn presets_are_valid_and_distinct() {
        let p = presets();
        assert_eq!(p.iter().map(|x| x.name.as_str()).collect::<Vec<_>>(), ["Snappy", "Floaty", "Heavy", "Precise"]);
        for d in &p {
            assert_eq!(&d.clone().clamped(), d, "{} is inside every field range", d.name);
            let dv = derive(d);
            assert!(dv.gravity_up > 0.0 && dv.gravity_down > 0.0 && dv.jump_velocity > 0.0);
        }
        assert!(review(&p[1]).iter().any(|i| i.field == "terminal_velocity" || i.field == "time_to_fall") || derive(&p[1]).gravity_up < derive(&p[0]).gravity_up);
        assert!(review(&p[0]).is_empty(), "{:?}", review(&p[0]));
    }

    #[test]
    fn set_clamps_and_snaps() {
        let mut d = FeelDesign::default();
        assert_eq!(d.set("jump_height", 99.0).unwrap(), 10.0);
        assert_eq!(d.set("coyote_ms", 101.0).unwrap(), 100.0);
        assert!(d.set("nope", 1.0).is_err());
        assert!(d.set("air_control", f64::NAN).is_err());
        let v = d.unity_values();
        assert_eq!(v["jumpHeight"], json!(10.0));
        assert_eq!(v.len(), FIELDS.len());
    }

    #[test]
    fn save_load_list_and_apply_request() {
        let t = tempfile::tempdir().unwrap();
        let mut d = preset("Precise").unwrap();
        d.name = "Hero run".into();
        let rel = save(t.path(), &d).unwrap();
        assert_eq!(rel, "Design/feel/Hero_run.toml");
        assert_eq!(list(t.path()), ["Hero_run"]);
        assert_eq!(load(t.path(), "Hero run").unwrap(), d);
        let req = apply_request(&d, None);
        assert_eq!(req["path"], "Assets/_Project/Settings/Feel/CharacterFeel_Hero_run.asset");
        assert_eq!(req["values"]["dashDistance"], json!(3.5));
    }
}

#[cfg(test)]
mod csharp_sync {
    #[test]
    fn fields_exist_on_character_feel_with_the_same_ranges() {
        let cs = include_str!("../../studio-templates/starter/Core/Movement/CharacterFeel.cs");
        for f in super::FIELDS {
            assert!(cs.contains(&format!("public float {} =", f.unity)), "CharacterFeel has no field {}", f.unity);
            assert!(cs.contains(&format!("[Tweakable({}f, {}f, {}f,", f.min, f.max, f.step)), "{}: Tweakable range differs from FIELDS ({}..{} step {})", f.unity, f.min, f.max, f.step);
        }
    }
}
