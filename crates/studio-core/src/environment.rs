//! Weather, day/night & water — the `environment` starter kit's design side.
//!
//! A project describes its world in `Design/environment/<name>.toml`: a 24-hour day (sun model
//! by latitude/season, colour/intensity keyframes — optionally taken from the lighting presets
//! of `lighting.rs`, named day phases), weather states (rain/snow particles from the VFX presets,
//! fog, wind, light dimming, wetness, ambient loops) with blended transitions, a schedule and
//! random weather, an optional water plane (the `water` shader template + buoyancy) and how
//! time/weather drive the adaptive music.
//!
//! Everything the runtime does is mirrored here so previews and tests match the game
//! (`Game.Starter.Environment.EnvironmentMath` implements the same formulas):
//! * sun position — hour angle `H = (h − 12)·15°`, `sin(el) = sinφ·sinδ + cosφ·cosδ·cosH`,
//!   azimuth from north `A = atan2(sinH, cosH·sinφ − tanδ·cosφ) + 180°`; the directional light
//!   points away from the sun: Euler `(el, A + 180° + northOffset, 0)`
//! * day keyframes — linear interpolation between the neighbouring keys, wrapping at 24 h
//! * weather blends — `smoothstep(elapsed / seconds)`; transition time: exact `from→to`, then
//!   `from→*`, `*→to`, `*→*`, else the default
//! * water height — `level + sin((x + z)·scale + t·speed)·height` (the shader's vertex waves)
//! * buoyancy per float point — `clamp01((water − y) / depthBeforeSubmerged) · displacement ·
//!   mass · g / points` (fully submerged with displacement 1 exactly cancels gravity)

use crate::levelgen::rng::Rng;
use crate::lighting;
use crate::shader::{self, Pipeline, ShaderKind, ShaderSpec};
use crate::vfx;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

pub const DESIGN_DIR: &str = "Design/environment";
/// Default folder of the EnvironmentProfile assets `environment_build` writes.
pub const ASSET_DIR: &str = "Assets/_Project/Settings/Environment";
pub const WATER_SHADER_NAME: &str = "Environment/Water";
pub const WATER_SHADER_PATH: &str = "Assets/_Project/Shaders/Environment/EnvironmentWater.shader";
pub const WATER_MATERIAL_PATH: &str = "Assets/_Project/Settings/Environment/EnvironmentWater.mat";
/// VFX presets a weather state can name in `particles` (built with `vfx_build`).
pub const PARTICLE_PRESETS: &[&str] = &["rain", "snow"];
pub const GRAVITY: f32 = 9.81;

// ------------------------------------------------------------------ model

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct EnvSpec {
    pub name: String,
    pub description: String,
    pub day: DaySpec,
    pub weather: WeatherSpec,
    pub water: WaterSpec,
    pub music: MusicLink,
    pub deterministic: Deterministic,
}

impl Default for EnvSpec {
    fn default() -> Self {
        presets().remove(0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DaySpec {
    /// Hour the game starts at (0..24).
    pub start_hour: f32,
    /// Real minutes for a full 24-hour day (0.5..240).
    pub day_length_minutes: f32,
    /// Degrees, −90 (south pole) .. 90 (north pole).
    pub latitude: f32,
    /// Sun declination in degrees (season): 0 equinox, 23.44 northern summer, −23.44 winter.
    pub declination: f32,
    /// Degrees added to the light's yaw (rotates the compass to the level's north).
    pub north_offset: f32,
    pub moon: bool,
    pub moon_intensity: f32,
    pub moon_color: String,
    #[serde(rename = "key")]
    pub keys: Vec<DayKey>,
    #[serde(rename = "phase")]
    pub phases: Vec<DayPhase>,
}

impl Default for DaySpec {
    fn default() -> Self {
        Self {
            start_hour: 9.0,
            day_length_minutes: 24.0,
            latitude: 40.0,
            declination: 0.0,
            north_offset: 0.0,
            moon: true,
            moon_intensity: 0.15,
            moon_color: "#9DB4FF".into(),
            keys: vec![],
            phases: vec![],
        }
    }
}

/// Lighting at one hour. With `lighting_preset` set, the sun colour/intensity, ambient and fog
/// come from that lighting preset (built-in or `Design/lighting/<name>.toml`) and the key's own
/// values for those fields are ignored.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DayKey {
    pub hour: f32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lighting_preset: Option<String>,
    pub sun_color: String,
    pub sun_intensity: f32,
    pub ambient_sky: String,
    pub ambient_equator: String,
    pub ambient_ground: String,
    pub fog_color: String,
    pub fog_density: f32,
    /// Skybox `_Exposure` (procedural / 6-sided skyboxes).
    pub sky_exposure: f32,
    /// Skybox `_Tint` / `_SkyTint`.
    pub sky_tint: String,
}

impl Default for DayKey {
    fn default() -> Self {
        Self {
            hour: 12.0,
            lighting_preset: None,
            sun_color: "#FFF4E0".into(),
            sun_intensity: 1.1,
            ambient_sky: "#A9C4E8".into(),
            ambient_equator: "#8B9AA8".into(),
            ambient_ground: "#4A4A42".into(),
            fog_color: "#BFD0E0".into(),
            fog_density: 0.002,
            sky_exposure: 1.3,
            sky_tint: "#808080".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DayPhase {
    pub name: String,
    pub start_hour: f32,
}

impl Default for DayPhase {
    fn default() -> Self {
        Self { name: "day".into(), start_hour: 8.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WeatherSpec {
    pub initial: String,
    pub default_blend_seconds: f32,
    #[serde(rename = "state")]
    pub states: Vec<WeatherState>,
    #[serde(rename = "transition")]
    pub transitions: Vec<WeatherTransition>,
    #[serde(rename = "schedule")]
    pub schedule: Vec<ScheduledWeather>,
    pub random: RandomWeather,
}

impl Default for WeatherSpec {
    fn default() -> Self {
        Self { initial: "clear".into(), default_blend_seconds: 20.0, states: default_states(), transitions: vec![], schedule: vec![], random: RandomWeather::default() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WeatherState {
    pub id: String,
    pub label: String,
    /// `rain` / `snow` (VFX presets, built by environment_build), an `Assets/….prefab`, or empty.
    pub particles: String,
    /// Multiplies the particle emission rate (0..4).
    pub particle_rate: f32,
    /// Added to the time-of-day fog density.
    pub fog_density_add: f32,
    /// Wind strength in m/s (drives a WindZone when the scene has one).
    pub wind: f32,
    /// 0..1 — share of sunlight removed (0.4 = 60 % of the key's intensity).
    pub light_dim: f32,
    /// 0..1 — global shader property `_StudioWetness`.
    pub wetness: f32,
    /// `Assets/….wav|ogg|mp3` ambient loop, or empty.
    pub ambient_loop: String,
    pub ambient_volume: f32,
}

impl Default for WeatherState {
    fn default() -> Self {
        Self { id: "clear".into(), label: "Clear".into(), particles: String::new(), particle_rate: 1.0, fog_density_add: 0.0, wind: 1.0, light_dim: 0.0, wetness: 0.0, ambient_loop: String::new(), ambient_volume: 0.6 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WeatherTransition {
    /// State id or `*`.
    pub from: String,
    pub to: String,
    pub seconds: f32,
}

impl Default for WeatherTransition {
    fn default() -> Self {
        Self { from: "*".into(), to: "*".into(), seconds: 20.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScheduledWeather {
    pub hour: f32,
    pub state: String,
}

impl Default for ScheduledWeather {
    fn default() -> Self {
        Self { hour: 12.0, state: "clear".into() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct RandomWeather {
    pub enabled: bool,
    /// Real minutes between random changes (uniform in min..max).
    pub min_minutes: f32,
    pub max_minutes: f32,
    /// State id → relative weight.
    pub weights: BTreeMap<String, f32>,
}

impl Default for RandomWeather {
    fn default() -> Self {
        Self { enabled: false, min_minutes: 3.0, max_minutes: 8.0, weights: BTreeMap::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct WaterSpec {
    pub enabled: bool,
    /// World height of the water surface (metres).
    pub level: f32,
    /// Plane size in metres `[x, z]`.
    pub size: [f32; 2],
    pub shallow_color: String,
    pub deep_color: String,
    pub depth_fade: f32,
    pub wave_height: f32,
    pub wave_scale: f32,
    pub wave_speed: f32,
    /// Buoyancy: share of gravity cancelled when fully submerged (1 = neutral, 2–4 floats well).
    pub displacement: f32,
    /// Metres a float point must sink to reach full buoyancy.
    pub depth_before_submerged: f32,
    pub drag: f32,
    pub angular_drag: f32,
    pub underwater_fog_color: String,
    pub underwater_fog_density: f32,
    /// Low-pass cutoff for the listener while the camera is under water (Hz).
    pub underwater_lowpass_hz: f32,
    pub pipeline: Pipeline,
}

impl Default for WaterSpec {
    fn default() -> Self {
        Self {
            enabled: false,
            level: 0.0,
            size: [200.0, 200.0],
            shallow_color: "#3FCCD9".into(),
            deep_color: "#053359".into(),
            depth_fade: 2.0,
            wave_height: 0.08,
            wave_scale: 1.0,
            wave_speed: 1.0,
            displacement: 3.0,
            depth_before_submerged: 1.0,
            drag: 1.0,
            angular_drag: 0.5,
            underwater_fog_color: "#1D6E7E".into(),
            underwater_fog_density: 0.06,
            underwater_lowpass_hz: 800.0,
            pipeline: Pipeline::Urp,
        }
    }
}

/// How time and weather drive the adaptive-music kit's `MusicDirector` (component
/// `EnvironmentMusicLink`): phase → music state, weather → music state and intensity.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct MusicLink {
    pub phase: BTreeMap<String, String>,
    pub weather: BTreeMap<String, String>,
    pub weather_intensity: BTreeMap<String, f32>,
}

/// Golden-image tests and other batch runs freeze the clock and the weather.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Deterministic {
    pub freeze_in_batch_mode: bool,
    pub hour: f32,
    pub weather: String,
}

impl Default for Deterministic {
    fn default() -> Self {
        Self { freeze_in_batch_mode: true, hour: 12.0, weather: "clear".into() }
    }
}

fn default_states() -> Vec<WeatherState> {
    vec![
        WeatherState::default(),
        WeatherState { id: "cloudy".into(), label: "Cloudy".into(), fog_density_add: 0.002, wind: 3.0, light_dim: 0.35, ..WeatherState::default() },
        WeatherState { id: "rain".into(), label: "Rain".into(), particles: "rain".into(), fog_density_add: 0.006, wind: 5.0, light_dim: 0.55, wetness: 1.0, ..WeatherState::default() },
        WeatherState { id: "storm".into(), label: "Storm".into(), particles: "rain".into(), particle_rate: 2.5, fog_density_add: 0.012, wind: 14.0, light_dim: 0.75, wetness: 1.0, ambient_volume: 0.9, ..WeatherState::default() },
        WeatherState { id: "snow".into(), label: "Snow".into(), particles: "snow".into(), fog_density_add: 0.008, wind: 2.0, light_dim: 0.4, wetness: 0.3, ..WeatherState::default() },
        WeatherState { id: "fog".into(), label: "Fog".into(), fog_density_add: 0.035, wind: 0.5, light_dim: 0.45, wetness: 0.2, ..WeatherState::default() },
    ]
}

fn key(hour: f32, preset: Option<&str>, f: impl FnOnce(&mut DayKey)) -> DayKey {
    let mut k = DayKey { hour, lighting_preset: preset.map(str::to_owned), ..DayKey::default() };
    f(&mut k);
    k
}

fn phases(list: &[(&str, f32)]) -> Vec<DayPhase> {
    list.iter().map(|(n, h)| DayPhase { name: (*n).into(), start_hour: *h }).collect()
}

/// Built-in starting points.
pub fn presets() -> Vec<EnvSpec> {
    let temperate_keys = vec![
        key(0.0, Some("Night"), |_| {}),
        key(5.5, None, |k| {
            k.sun_color = "#FF9A5C".into();
            k.sun_intensity = 0.25;
            k.ambient_sky = "#5C6C9A".into();
            k.ambient_equator = "#7A6A72".into();
            k.ambient_ground = "#2A2622".into();
            k.fog_color = "#B48C8C".into();
            k.fog_density = 0.004;
            k.sky_exposure = 0.8;
        }),
        key(7.5, Some("Golden Hour"), |_| {}),
        key(12.0, Some("Sunny Day"), |_| {}),
        key(17.5, Some("Golden Hour"), |_| {}),
        key(19.5, None, |k| {
            k.sun_color = "#FF7A4A".into();
            k.sun_intensity = 0.15;
            k.ambient_sky = "#3C3C6A".into();
            k.ambient_equator = "#4A3A4A".into();
            k.ambient_ground = "#1A1616".into();
            k.fog_color = "#6A4C5A".into();
            k.fog_density = 0.005;
            k.sky_exposure = 0.6;
        }),
        key(21.5, Some("Night"), |_| {}),
    ];
    let temperate = EnvSpec {
        name: "Temperate".into(),
        description: "Mid-latitude day/night with golden mornings and evenings, light showers in the afternoon.".into(),
        day: DaySpec { keys: temperate_keys, phases: phases(&[("night", 21.5), ("dawn", 5.0), ("day", 8.0), ("dusk", 18.0)]), ..DaySpec::default() },
        weather: WeatherSpec {
            schedule: vec![ScheduledWeather { hour: 14.0, state: "rain".into() }, ScheduledWeather { hour: 16.0, state: "clear".into() }],
            transitions: vec![WeatherTransition { from: "*".into(), to: "storm".into(), seconds: 40.0 }, WeatherTransition { from: "clear".into(), to: "rain".into(), seconds: 30.0 }],
            ..WeatherSpec::default()
        },
        music: MusicLink {
            phase: [("night", "night"), ("day", "explore")].into_iter().map(|(a, b)| (a.into(), b.into())).collect(),
            weather: [("storm", "tension")].into_iter().map(|(a, b)| (a.into(), b.into())).collect(),
            weather_intensity: [("storm", 0.85), ("rain", 0.5)].into_iter().map(|(a, b)| (a.into(), b)).collect(),
        },
        ..base_spec()
    };
    let tropical = EnvSpec {
        name: "Tropical Coast".into(),
        description: "Near-equator sun high overhead, short dusk, warm sea with gentle waves and random storms.".into(),
        day: DaySpec {
            latitude: 8.0,
            declination: 10.0,
            keys: vec![
                key(0.0, Some("Night"), |_| {}),
                key(6.0, Some("Golden Hour"), |_| {}),
                key(9.0, Some("Sunny Day"), |k| k.sun_intensity = 1.3),
                key(17.5, Some("Golden Hour"), |_| {}),
                key(19.0, Some("Night"), |_| {}),
            ],
            phases: phases(&[("night", 19.0), ("day", 6.0)]),
            ..DaySpec::default()
        },
        weather: WeatherSpec {
            random: RandomWeather { enabled: true, min_minutes: 4.0, max_minutes: 10.0, weights: [("clear", 5.0), ("cloudy", 2.0), ("rain", 1.0), ("storm", 0.5)].into_iter().map(|(a, b)| (a.into(), b)).collect() },
            ..WeatherSpec::default()
        },
        water: WaterSpec { enabled: true, shallow_color: "#4BE3D6".into(), deep_color: "#06405E".into(), wave_height: 0.15, wave_scale: 0.6, wave_speed: 0.8, ..WaterSpec::default() },
        ..base_spec()
    };
    let arctic = EnvSpec {
        name: "Arctic".into(),
        description: "High latitude winter: a low pale sun, long nights, snow and fog banks.".into(),
        day: DaySpec {
            latitude: 68.0,
            declination: -15.0,
            moon_intensity: 0.25,
            keys: vec![
                key(0.0, Some("Night"), |k| k.fog_density = 0.008),
                key(9.5, None, |k| {
                    k.sun_color = "#FFC9A0".into();
                    k.sun_intensity = 0.5;
                    k.ambient_sky = "#9FB4D6".into();
                    k.ambient_equator = "#B8C4D2".into();
                    k.ambient_ground = "#C8D0DA".into();
                    k.fog_color = "#C8D4E2".into();
                    k.fog_density = 0.01;
                    k.sky_exposure = 1.0;
                }),
                key(12.5, Some("Overcast"), |k| k.sun_intensity = 0.7),
                key(15.0, None, |k| {
                    k.sun_color = "#FFB080".into();
                    k.sun_intensity = 0.35;
                    k.ambient_sky = "#7C8CB8".into();
                    k.ambient_equator = "#8C94B0".into();
                    k.ambient_ground = "#9CA4B4".into();
                    k.fog_color = "#A8B0C8".into();
                    k.fog_density = 0.012;
                    k.sky_exposure = 0.8;
                }),
                key(17.0, Some("Night"), |_| {}),
            ],
            phases: phases(&[("night", 17.0), ("day", 9.0)]),
            ..DaySpec::default()
        },
        weather: WeatherSpec {
            initial: "snow".into(),
            random: RandomWeather { enabled: true, min_minutes: 5.0, max_minutes: 12.0, weights: [("snow", 3.0), ("cloudy", 2.0), ("fog", 1.0), ("clear", 1.0)].into_iter().map(|(a, b)| (a.into(), b)).collect() },
            ..WeatherSpec::default()
        },
        ..base_spec()
    };
    vec![temperate, tropical, arctic]
}

fn base_spec() -> EnvSpec {
    EnvSpec {
        name: "Environment".into(),
        description: String::new(),
        day: DaySpec { keys: vec![key(12.0, None, |_| {})], ..DaySpec::default() },
        weather: WeatherSpec::default(),
        water: WaterSpec::default(),
        music: MusicLink::default(),
        deterministic: Deterministic::default(),
    }
}

pub fn preset(name: &str) -> Option<EnvSpec> {
    presets().into_iter().find(|p| p.name.eq_ignore_ascii_case(name.trim()))
}

// ------------------------------------------------------------------ colours

pub type Rgb = [f32; 3];

fn hex(s: &str) -> Result<Rgb> {
    lighting::parse_hex(s)
}

fn to_hex(c: Rgb) -> String {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    format!("#{:02X}{:02X}{:02X}", b(c[0]), b(c[1]), b(c[2]))
}

fn unity_color(c: Rgb) -> Value {
    json!({ "r": round4(c[0]), "g": round4(c[1]), "b": round4(c[2]), "a": 1.0 })
}

fn round4(v: f32) -> f64 {
    ((v as f64) * 10000.0).round() / 10000.0
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn lerp3(a: Rgb, b: Rgb, t: f32) -> Rgb {
    [lerp(a[0], b[0], t), lerp(a[1], b[1], t), lerp(a[2], b[2], t)]
}

// ------------------------------------------------------------------ sun

/// Sun elevation and azimuth (degrees; azimuth clockwise from north) for an hour of the day.
pub fn sun_angles(hour: f32, latitude: f32, declination: f32) -> (f32, f32) {
    let (phi, dec) = ((latitude as f64).to_radians(), (declination as f64).to_radians());
    let h = ((wrap_hour(hour) as f64 - 12.0) * 15.0).to_radians();
    let sin_el = (phi.sin() * dec.sin() + phi.cos() * dec.cos() * h.cos()).clamp(-1.0, 1.0);
    let el = sin_el.asin().to_degrees();
    let az = (h.sin().atan2(h.cos() * phi.sin() - dec.tan() * phi.cos()).to_degrees() + 180.0).rem_euclid(360.0);
    (el as f32, az as f32)
}

/// Directional-light Euler angles `(x, y)` for the sun (the light points away from it).
pub fn light_euler(hour: f32, day: &DaySpec) -> (f32, f32) {
    let (el, az) = sun_angles(hour, day.latitude, day.declination);
    (el, (az + 180.0 + day.north_offset).rem_euclid(360.0))
}

pub fn wrap_hour(h: f32) -> f32 {
    let w = h.rem_euclid(24.0);
    if w >= 24.0 { 0.0 } else { w }
}

// ------------------------------------------------------------------ day keys

/// A key with every colour parsed (lighting presets already applied).
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DaySample {
    pub hour: f32,
    pub sun_color: Rgb,
    pub sun_intensity: f32,
    pub ambient_sky: Rgb,
    pub ambient_equator: Rgb,
    pub ambient_ground: Rgb,
    pub fog_color: Rgb,
    pub fog_density: f32,
    pub sky_exposure: f32,
    pub sky_tint: Rgb,
}

impl DaySample {
    fn lerp(&self, o: &DaySample, t: f32, hour: f32) -> DaySample {
        DaySample {
            hour,
            sun_color: lerp3(self.sun_color, o.sun_color, t),
            sun_intensity: lerp(self.sun_intensity, o.sun_intensity, t),
            ambient_sky: lerp3(self.ambient_sky, o.ambient_sky, t),
            ambient_equator: lerp3(self.ambient_equator, o.ambient_equator, t),
            ambient_ground: lerp3(self.ambient_ground, o.ambient_ground, t),
            fog_color: lerp3(self.fog_color, o.fog_color, t),
            fog_density: lerp(self.fog_density, o.fog_density, t),
            sky_exposure: lerp(self.sky_exposure, o.sky_exposure, t),
            sky_tint: lerp3(self.sky_tint, o.sky_tint, t),
        }
    }
}

/// Resolve one key: lighting preset values (when named) or the key's own colours.
pub fn resolve_key(k: &DayKey, lighting: &[lighting::LightingPreset]) -> Result<DaySample> {
    let mut s = DaySample {
        hour: wrap_hour(k.hour),
        sun_color: hex(&k.sun_color)?,
        sun_intensity: k.sun_intensity,
        ambient_sky: hex(&k.ambient_sky)?,
        ambient_equator: hex(&k.ambient_equator)?,
        ambient_ground: hex(&k.ambient_ground)?,
        fog_color: hex(&k.fog_color)?,
        fog_density: k.fog_density,
        sky_exposure: k.sky_exposure,
        sky_tint: hex(&k.sky_tint)?,
    };
    if let Some(name) = k.lighting_preset.as_deref().filter(|n| !n.trim().is_empty()) {
        let p = lighting.iter().find(|p| p.name.eq_ignore_ascii_case(name.trim())).with_context(|| format!("unknown lighting preset `{name}` (Lighting tab: {})", lighting.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")))?;
        s.sun_color = hex(&p.sun.color)?;
        s.sun_intensity = p.sun.intensity;
        let flat = |c: &str| hex(c);
        match p.ambient.mode {
            lighting::AmbientMode::Color => {
                let c = flat(&p.ambient.color)?;
                s.ambient_sky = c;
                s.ambient_equator = c;
                s.ambient_ground = c;
            }
            _ => {
                s.ambient_sky = flat(&p.ambient.sky)?;
                s.ambient_equator = flat(&p.ambient.equator)?;
                s.ambient_ground = flat(&p.ambient.ground)?;
            }
        }
        if p.fog.enabled {
            s.fog_color = flat(&p.fog.color)?;
            s.fog_density = p.fog.density;
        } else {
            s.fog_density = 0.0;
        }
    }
    Ok(s)
}

/// Keys resolved and sorted by hour.
pub fn resolve_keys(day: &DaySpec, lighting: &[lighting::LightingPreset]) -> Result<Vec<DaySample>> {
    let mut out = day.keys.iter().map(|k| resolve_key(k, lighting)).collect::<Result<Vec<_>>>()?;
    out.sort_by(|a, b| a.hour.total_cmp(&b.hour));
    Ok(out)
}

/// The day at `hour`: linear between the surrounding keys, wrapping around midnight.
pub fn evaluate_day(keys: &[DaySample], hour: f32) -> Option<DaySample> {
    let h = wrap_hour(hour);
    match keys.len() {
        0 => None,
        1 => Some(DaySample { hour: h, ..keys[0] }),
        n => {
            let next = keys.iter().position(|k| k.hour > h);
            let (a, b) = match next {
                Some(0) | None => (&keys[n - 1], &keys[0]),
                Some(i) => (&keys[i - 1], &keys[i]),
            };
            let span = (b.hour - a.hour).rem_euclid(24.0);
            let into = (h - a.hour).rem_euclid(24.0);
            let t = if span <= 1e-6 { 0.0 } else { (into / span).clamp(0.0, 1.0) };
            Some(a.lerp(b, t, h))
        }
    }
}

/// The phase active at `hour` (the latest phase start at or before it, wrapping).
pub fn phase_at(day: &DaySpec, hour: f32) -> Option<&str> {
    let h = wrap_hour(hour);
    let mut sorted: Vec<&DayPhase> = day.phases.iter().collect();
    sorted.sort_by(|a, b| a.start_hour.total_cmp(&b.start_hour));
    sorted.iter().rev().find(|p| p.start_hour <= h).or(sorted.last()).map(|p| p.name.as_str())
}

// ------------------------------------------------------------------ weather

/// Seconds to blend `from` → `to`: exact pair, then `from→*`, `*→to`, `*→*`, else the default.
pub fn transition_seconds(w: &WeatherSpec, from: &str, to: &str) -> f32 {
    let find = |f: &str, t: &str| w.transitions.iter().find(|x| x.from == f && x.to == t).map(|x| x.seconds);
    find(from, to).or_else(|| find(from, "*")).or_else(|| find("*", to)).or_else(|| find("*", "*")).unwrap_or(w.default_blend_seconds).max(0.0)
}

/// 0..1 progress of a blend (smoothstep), 1 when `seconds` is 0.
pub fn blend_factor(elapsed: f32, seconds: f32) -> f32 {
    if seconds <= 0.0 {
        return 1.0;
    }
    let t = (elapsed / seconds).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Weather values in the middle of a blend.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WeatherMix {
    pub fog_density_add: f32,
    pub wind: f32,
    pub light_dim: f32,
    pub wetness: f32,
    /// Particle emission weight of the outgoing / incoming state.
    pub from_weight: f32,
    pub to_weight: f32,
}

pub fn mix(from: &WeatherState, to: &WeatherState, f: f32) -> WeatherMix {
    let f = f.clamp(0.0, 1.0);
    WeatherMix {
        fog_density_add: lerp(from.fog_density_add, to.fog_density_add, f),
        wind: lerp(from.wind, to.wind, f),
        light_dim: lerp(from.light_dim, to.light_dim, f),
        wetness: lerp(from.wetness, to.wetness, f),
        from_weight: 1.0 - f,
        to_weight: f,
    }
}

/// One change in a weather timeline preview.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct WeatherEvent {
    /// Game hours since the start (`start_hour` = 0).
    pub at_hours: f32,
    /// Clock hour of the change (0..24).
    pub hour: f32,
    pub day: u32,
    pub from: String,
    pub to: String,
    pub blend_seconds: f32,
    /// `schedule` or `random`.
    pub reason: &'static str,
}

/// Game hours that pass in `minutes` of real time.
pub fn game_hours(day: &DaySpec, minutes: f32) -> f32 {
    minutes / day.day_length_minutes.max(0.01) * 24.0
}

/// Weather changes over `hours` game hours from `day.start_hour`: the schedule (every day) and,
/// when enabled, random changes drawn with `seed`. The game draws its own random times; the
/// preview shows the shape (how often, which states) with a fixed seed.
pub fn weather_timeline(spec: &EnvSpec, hours: f32, seed: u64) -> Vec<WeatherEvent> {
    let w = &spec.weather;
    let hours = hours.clamp(0.0, 24.0 * 14.0);
    let start = wrap_hour(spec.day.start_hour);
    let mut candidates: Vec<(f32, String, &'static str)> = vec![];
    // schedule: at every clock hour within the window
    let days = (hours / 24.0).ceil() as u32 + 1;
    for d in 0..=days {
        for s in &w.schedule {
            let at = d as f32 * 24.0 + wrap_hour(s.hour) - start;
            if at > 0.0 && at <= hours {
                candidates.push((at, s.state.clone(), "schedule"));
            }
        }
    }
    if w.random.enabled {
        let pool: Vec<(&String, f32)> = w.random.weights.iter().filter(|(id, wt)| **wt > 0.0 && w.states.iter().any(|s| &s.id == *id)).map(|(id, wt)| (id, *wt)).collect();
        if !pool.is_empty() {
            let mut rng = Rng::new(seed);
            let (lo, hi) = (w.random.min_minutes.max(0.1), w.random.max_minutes.max(w.random.min_minutes.max(0.1)));
            let mut t = 0.0f32;
            for _ in 0..2000 {
                t += game_hours(&spec.day, lo + (hi - lo) * rng.f32());
                if t > hours {
                    break;
                }
                let total: f32 = pool.iter().map(|p| p.1).sum();
                let mut r = rng.f32() * total;
                let mut pick = pool[pool.len() - 1].0.clone();
                for (id, wt) in &pool {
                    if r < *wt {
                        pick = (*id).clone();
                        break;
                    }
                    r -= wt;
                }
                candidates.push((t, pick, "random"));
            }
        }
    }
    candidates.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut current = w.initial.clone();
    let mut out = vec![];
    for (at, to, reason) in candidates {
        if to == current {
            continue;
        }
        let clock = start + at;
        out.push(WeatherEvent { at_hours: at, hour: wrap_hour(clock), day: (clock / 24.0).floor() as u32, from: current.clone(), blend_seconds: transition_seconds(w, &current, &to), to: to.clone(), reason });
        current = to;
    }
    out
}

/// Weather at game hour `at_hours` of a timeline (the state after the last change at or before it).
pub fn weather_at(spec: &EnvSpec, timeline: &[WeatherEvent], at_hours: f32) -> String {
    timeline.iter().rev().find(|e| e.at_hours <= at_hours).map(|e| e.to.clone()).unwrap_or_else(|| spec.weather.initial.clone())
}

// ------------------------------------------------------------------ water

/// Surface height at `(x, z)` and time `t` (same vertex waves as the water shader).
pub fn water_height(w: &WaterSpec, x: f32, z: f32, t: f32) -> f32 {
    w.level + ((x + z) * w.wave_scale + t * w.wave_speed).sin() * w.wave_height
}

/// Upward force of one float point (newtons) — see the module docs.
pub fn buoyancy_point_force(water_y: f32, point_y: f32, depth_before_submerged: f32, displacement: f32, mass: f32, points: usize, gravity: f32) -> f32 {
    if point_y >= water_y || points == 0 {
        return 0.0;
    }
    let sub = ((water_y - point_y) / depth_before_submerged.max(1e-3)).clamp(0.0, 1.0);
    sub * displacement * mass * gravity / points as f32
}

/// How deep (metres below the surface) a body with every point at the same depth settles:
/// `sub = 1 / displacement` of `depth_before_submerged` (fully under when displacement ≤ 1).
pub fn equilibrium_depth(w: &WaterSpec) -> Option<f32> {
    if w.displacement <= 1.0 {
        return None;
    }
    Some(w.depth_before_submerged / w.displacement)
}

// ------------------------------------------------------------------ validation

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Report {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

impl Report {
    pub fn ok(&self) -> bool {
        self.errors.is_empty()
    }
}

/// Check a spec; `lighting` resolves `lighting_preset` names (pass the project's presets).
pub fn validate(spec: &EnvSpec, lighting: &[lighting::LightingPreset]) -> Report {
    let mut r = Report::default();
    let (e, w) = (&mut r.errors, &mut r.warnings);
    let d = &spec.day;
    if spec.name.trim().is_empty() {
        e.push("name is empty".into());
    }
    if !(0.0..24.0).contains(&d.start_hour) {
        e.push(format!("day.start_hour {} must be 0..24", d.start_hour));
    }
    if !(0.5..=240.0).contains(&d.day_length_minutes) {
        e.push(format!("day.day_length_minutes {} must be 0.5..240", d.day_length_minutes));
    }
    if !(-90.0..=90.0).contains(&d.latitude) {
        e.push(format!("day.latitude {} must be −90..90", d.latitude));
    }
    if !(-23.5..=23.5).contains(&d.declination) {
        e.push(format!("day.declination {} must be −23.44..23.44 (season)", d.declination));
    }
    if hex(&d.moon_color).is_err() {
        e.push(format!("day.moon_color `{}` is not #RRGGBB", d.moon_color));
    }
    if d.keys.is_empty() {
        e.push("day needs at least one [[day.key]]".into());
    }
    let mut hours = BTreeSet::new();
    for (i, k) in d.keys.iter().enumerate() {
        if !(0.0..24.0).contains(&k.hour) {
            e.push(format!("day.key[{i}].hour {} must be 0..24", k.hour));
        }
        if !hours.insert((k.hour * 100.0).round() as i64) {
            e.push(format!("day.key[{i}]: two keys at {} h", k.hour));
        }
        if let Err(err) = resolve_key(k, lighting) {
            e.push(format!("day.key[{i}] ({} h): {err:#}", k.hour));
        }
        if k.sun_intensity < 0.0 || k.sun_intensity > 8.0 {
            e.push(format!("day.key[{i}].sun_intensity {} must be 0..8", k.sun_intensity));
        }
        if !(0.0..=1.0).contains(&k.fog_density) {
            e.push(format!("day.key[{i}].fog_density {} must be 0..1", k.fog_density));
        }
    }
    let mut seen_phase = BTreeSet::new();
    for p in &d.phases {
        if p.name.trim().is_empty() || !seen_phase.insert(p.name.clone()) {
            e.push(format!("day.phase `{}`: names must be unique and non-empty", p.name));
        }
        if !(0.0..24.0).contains(&p.start_hour) {
            e.push(format!("day.phase `{}`.start_hour {} must be 0..24", p.name, p.start_hour));
        }
    }
    // keys around noon should have light; at midnight they should not (a common copy-paste mistake)
    if let Ok(keys) = resolve_keys(d, lighting) {
        if let Some(noon) = evaluate_day(&keys, 12.0) {
            let (el, _) = sun_angles(12.0, d.latitude, d.declination);
            if el > 5.0 && noon.sun_intensity < 0.05 {
                w.push("the sun is up at noon but the noon key has (almost) no sun intensity".into());
            }
            if el <= 0.0 {
                w.push(format!("at latitude {} with declination {} the sun never rises (polar night) — the moon carries the light", d.latitude, d.declination));
            }
        }
    }

    let ws = &spec.weather;
    let mut ids = BTreeSet::new();
    for s in &ws.states {
        if s.id.trim().is_empty() || !s.id.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-') {
            e.push(format!("weather.state `{}`: id must be letters, digits, '_' or '-'", s.id));
        }
        if !ids.insert(s.id.clone()) {
            e.push(format!("weather.state `{}` is defined twice", s.id));
        }
        let p = s.particles.trim();
        if !p.is_empty() && !PARTICLE_PRESETS.contains(&p) && !(p.starts_with("Assets/") && p.to_ascii_lowercase().ends_with(".prefab")) {
            e.push(format!("weather.state `{}`.particles `{p}` must be rain, snow or an Assets/….prefab", s.id));
        }
        let a = s.ambient_loop.trim();
        if !a.is_empty() && !(a.starts_with("Assets/") && [".wav", ".ogg", ".mp3", ".aif", ".aiff"].iter().any(|x| a.to_ascii_lowercase().ends_with(x))) {
            e.push(format!("weather.state `{}`.ambient_loop `{a}` must be an Assets/… audio clip", s.id));
        }
        for (k, v, lo, hi) in [("light_dim", s.light_dim, 0.0, 1.0), ("wetness", s.wetness, 0.0, 1.0), ("particle_rate", s.particle_rate, 0.0, 4.0), ("fog_density_add", s.fog_density_add, 0.0, 0.5), ("wind", s.wind, 0.0, 60.0), ("ambient_volume", s.ambient_volume, 0.0, 1.0)] {
            if !(lo..=hi).contains(&v) {
                e.push(format!("weather.state `{}`.{k} {v} must be {lo}..{hi}", s.id));
            }
        }
    }
    if ws.states.is_empty() {
        e.push("weather needs at least one [[weather.state]]".into());
    }
    let known = |id: &str| ids.contains(id);
    if !known(&ws.initial) {
        e.push(format!("weather.initial `{}` is not a state", ws.initial));
    }
    for t in &ws.transitions {
        for (side, v) in [("from", &t.from), ("to", &t.to)] {
            if v != "*" && !known(v) {
                e.push(format!("weather.transition {}→{}: {side} `{v}` is not a state (or *)", t.from, t.to));
            }
        }
        if t.seconds < 0.0 || t.seconds > 600.0 {
            e.push(format!("weather.transition {}→{}: seconds {} must be 0..600", t.from, t.to, t.seconds));
        }
    }
    for s in &ws.schedule {
        if !known(&s.state) {
            e.push(format!("weather.schedule at {} h: `{}` is not a state", s.hour, s.state));
        }
        if !(0.0..24.0).contains(&s.hour) {
            e.push(format!("weather.schedule hour {} must be 0..24", s.hour));
        }
    }
    if ws.random.enabled {
        if ws.random.min_minutes <= 0.0 || ws.random.max_minutes < ws.random.min_minutes {
            e.push("weather.random: need 0 < min_minutes ≤ max_minutes".into());
        }
        if ws.random.weights.values().all(|v| *v <= 0.0) {
            e.push("weather.random is enabled but no state has a weight > 0".into());
        }
        for id in ws.random.weights.keys() {
            if !known(id) {
                e.push(format!("weather.random.weights: `{id}` is not a state"));
            }
        }
        if !ws.schedule.is_empty() {
            w.push("random weather and a schedule both change the weather — scheduled changes win at their hour".into());
        }
    }

    let wa = &spec.water;
    if wa.enabled {
        if wa.size[0] <= 0.0 || wa.size[1] <= 0.0 {
            e.push("water.size must be positive".into());
        }
        for (k, c) in [("shallow_color", &wa.shallow_color), ("deep_color", &wa.deep_color), ("underwater_fog_color", &wa.underwater_fog_color)] {
            if hex(c).is_err() {
                e.push(format!("water.{k} `{c}` is not #RRGGBB"));
            }
        }
        if !(0.0..=1.0).contains(&wa.wave_height) || !(0.05..=10.0).contains(&wa.wave_scale) || !(0.0..=5.0).contains(&wa.wave_speed) {
            e.push("water waves: wave_height 0..1, wave_scale 0.05..10, wave_speed 0..5 (the shader's ranges)".into());
        }
        if wa.displacement <= 0.0 || wa.depth_before_submerged <= 0.0 {
            e.push("water.displacement and depth_before_submerged must be > 0".into());
        } else if wa.displacement <= 1.0 {
            w.push(format!("water.displacement {} ≤ 1: buoyant bodies sink", wa.displacement));
        }
    }

    for (phase, state) in &spec.music.phase {
        if !d.phases.iter().any(|p| &p.name == phase) {
            e.push(format!("music.phase: `{phase}` is not a day phase"));
        }
        if state.trim().is_empty() {
            e.push(format!("music.phase.{phase}: empty music state"));
        }
    }
    for id in spec.music.weather.keys().chain(spec.music.weather_intensity.keys()) {
        if !known(id) {
            e.push(format!("music.weather: `{id}` is not a weather state"));
        }
    }
    for (id, v) in &spec.music.weather_intensity {
        if !(0.0..=1.0).contains(v) {
            e.push(format!("music.weather_intensity.{id} {v} must be 0..1"));
        }
    }
    let det = &spec.deterministic;
    if !(0.0..24.0).contains(&det.hour) {
        e.push(format!("deterministic.hour {} must be 0..24", det.hour));
    }
    if !known(&det.weather) {
        e.push(format!("deterministic.weather `{}` is not a state", det.weather));
    }
    r
}

// ------------------------------------------------------------------ events (audio / music)

/// What the runtime raises (and what the music link listens to) — for the audio role and docs.
pub fn music_events(spec: &EnvSpec) -> Value {
    let phases: Vec<Value> = spec.day.phases.iter().map(|p| json!({ "phase": p.name, "startHour": p.start_hour, "musicState": spec.music.phase.get(&p.name) })).collect();
    let weather: Vec<Value> = spec
        .weather
        .states
        .iter()
        .map(|s| json!({ "weather": s.id, "musicState": spec.music.weather.get(&s.id), "intensity": spec.music.weather_intensity.get(&s.id), "ambientLoop": if s.ambient_loop.is_empty() { Value::Null } else { json!(s.ambient_loop) } }))
        .collect();
    json!({
        "events": [
            { "name": "TimeOfDay.HourChanged(int hour)", "when": "every new game hour" },
            { "name": "TimeOfDay.PhaseChanged(string phase)", "when": "a day phase starts" },
            { "name": "WeatherSystem.WeatherChanged(string from, string to)", "when": "a blend to another weather state starts" },
        ],
        "phases": phases,
        "weather": weather,
        "musicLink": "Add EnvironmentMusicLink (Game/Environment/Music Link) next to TimeOfDay: it calls MusicDirector.SetState / SetIntensity from the [music] table (the adaptive-music kit is found by name — no assembly reference).",
    })
}

// ------------------------------------------------------------------ files

pub fn file_stem(name: &str) -> String {
    let s: String = name.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let s = s.trim_matches('_').to_owned();
    if s.is_empty() { "environment".into() } else { s }
}

pub fn design_path(name: &str) -> String {
    format!("{DESIGN_DIR}/{}.toml", file_stem(name))
}

pub fn asset_path(name: &str) -> String {
    format!("{ASSET_DIR}/Environment_{}.asset", file_stem(name))
}

pub fn parse(text: &str) -> Result<EnvSpec> {
    toml::from_str(text).context("parsing the environment spec (Design/environment/<name>.toml)")
}

pub fn to_toml(spec: &EnvSpec) -> Result<String> {
    Ok(format!("# Weather, day/night & water (GameDev Agent Studio → Environment tab; docs/environment-and-vehicles.md)\n{}", toml::to_string_pretty(spec).context("serializing the environment spec")?))
}

pub fn save(root: &Path, spec: &EnvSpec) -> Result<String> {
    let rel = design_path(&spec.name);
    let abs = root.join(&rel);
    std::fs::create_dir_all(abs.parent().expect("has parent"))?;
    std::fs::write(&abs, to_toml(spec)?)?;
    Ok(rel)
}

pub fn load(root: &Path, name: &str) -> Result<EnvSpec> {
    let rel = design_path(name);
    let text = std::fs::read_to_string(root.join(&rel)).with_context(|| format!("{rel} not found"))?;
    parse(&text).with_context(|| format!("in {rel}"))
}

/// Saved specs (file stems) under `Design/environment/`.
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

/// The project's lighting presets (built-in + `Design/lighting/*.toml`).
pub fn lighting_presets(root: &Path) -> Vec<lighting::LightingPreset> {
    lighting::load_presets(root).0.into_iter().map(|(p, _)| p).collect()
}

// ------------------------------------------------------------------ build

/// Options of `environment_build`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct BuildOptions {
    /// Add/refresh `Environment_<name>` (TimeOfDay, WeatherSystem, water) in the open scene.
    pub setup_scene: bool,
    /// Rebuild weather particle prefabs and overwrite an edited water shader.
    pub force: bool,
    /// Override the asset path (default `Assets/_Project/Settings/Environment/Environment_<name>.asset`).
    pub asset_path: Option<String>,
    /// Save the open scene after the setup.
    pub save_scene: bool,
}

impl Default for BuildOptions {
    fn default() -> Self {
        Self { setup_scene: true, force: false, asset_path: None, save_scene: false }
    }
}

/// Everything `environment_build` needs: VFX plans to build first and the bridge request.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildPlan {
    pub vfx: Vec<vfx::VfxPlan>,
    pub request: Value,
    pub asset_path: String,
}

/// VFX spec name for a particle preset (`Weather_Rain`).
pub fn particle_vfx_name(preset: &str) -> String {
    let mut c = preset.chars();
    format!("Weather_{}", c.next().map(|f| f.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default())
}

/// The EnvironmentProfile in JsonUtility form (field names = the C# fields).
pub fn profile_json(spec: &EnvSpec, keys: &[DaySample]) -> Result<Value> {
    let d = &spec.day;
    let w = &spec.weather;
    let wa = &spec.water;
    let keys: Vec<Value> = keys
        .iter()
        .map(|k| {
            json!({
                "hour": round4(k.hour), "sunColor": unity_color(k.sun_color), "sunIntensity": round4(k.sun_intensity),
                "ambientSky": unity_color(k.ambient_sky), "ambientEquator": unity_color(k.ambient_equator), "ambientGround": unity_color(k.ambient_ground),
                "fogColor": unity_color(k.fog_color), "fogDensity": round4(k.fog_density), "skyExposure": round4(k.sky_exposure), "skyTint": unity_color(k.sky_tint),
            })
        })
        .collect();
    Ok(json!({
        "startHour": d.start_hour, "dayLengthMinutes": d.day_length_minutes, "latitude": d.latitude, "declination": d.declination,
        "northOffset": d.north_offset, "moon": d.moon, "moonIntensity": d.moon_intensity, "moonColor": unity_color(hex(&d.moon_color)?),
        "keys": keys,
        "phases": d.phases.iter().map(|p| json!({ "name": p.name, "startHour": p.start_hour })).collect::<Vec<_>>(),
        "initialWeather": w.initial, "defaultBlendSeconds": w.default_blend_seconds,
        "weather": w.states.iter().map(|s| json!({
            "id": s.id, "label": s.label, "particleRate": s.particle_rate, "fogDensityAdd": s.fog_density_add,
            "wind": s.wind, "lightDim": s.light_dim, "wetness": s.wetness, "ambientVolume": s.ambient_volume,
        })).collect::<Vec<_>>(),
        "transitions": w.transitions.iter().map(|t| json!({ "from": t.from, "to": t.to, "seconds": t.seconds })).collect::<Vec<_>>(),
        "schedule": w.schedule.iter().map(|s| json!({ "hour": s.hour, "state": s.state })).collect::<Vec<_>>(),
        "randomWeather": w.random.enabled, "randomMinMinutes": w.random.min_minutes, "randomMaxMinutes": w.random.max_minutes,
        "randomChances": w.random.weights.iter().map(|(s, wt)| json!({ "state": s, "weight": wt })).collect::<Vec<_>>(),
        "water": wa.enabled, "waterLevel": wa.level, "waterSize": { "x": wa.size[0], "y": wa.size[1] },
        "waveHeight": wa.wave_height, "waveScale": wa.wave_scale, "waveSpeed": wa.wave_speed,
        "buoyancyDisplacement": wa.displacement, "depthBeforeSubmerged": wa.depth_before_submerged, "waterDrag": wa.drag, "waterAngularDrag": wa.angular_drag,
        "underwaterFogColor": unity_color(hex(&wa.underwater_fog_color)?), "underwaterFogDensity": wa.underwater_fog_density, "underwaterLowpassHz": wa.underwater_lowpass_hz,
        "musicPhase": spec.music.phase.iter().map(|(k, v)| json!({ "key": k, "state": v, "intensity": -1.0 })).collect::<Vec<_>>(),
        "musicWeather": w.states.iter().filter(|s| spec.music.weather.contains_key(&s.id) || spec.music.weather_intensity.contains_key(&s.id)).map(|s| json!({
            "key": s.id, "state": spec.music.weather.get(&s.id).cloned().unwrap_or_default(), "intensity": spec.music.weather_intensity.get(&s.id).copied().unwrap_or(-1.0),
        })).collect::<Vec<_>>(),
        "freezeInBatchMode": spec.deterministic.freeze_in_batch_mode, "frozenHour": spec.deterministic.hour, "frozenWeather": spec.deterministic.weather,
    }))
}

/// Plan a build: resolve lighting presets, list the weather particle prefabs to build, render the
/// water shader, and assemble the bridge's `environment_build` request.
pub fn build_plan(spec: &EnvSpec, lighting: &[lighting::LightingPreset], opts: &BuildOptions) -> Result<BuildPlan> {
    let report = validate(spec, lighting);
    if !report.ok() {
        bail!("the environment spec has errors:\n  {}", report.errors.join("\n  "));
    }
    let keys = resolve_keys(&spec.day, lighting)?;
    let mut vfx_plans: Vec<vfx::VfxPlan> = vec![];
    let mut refs = vec![];
    for (i, s) in spec.weather.states.iter().enumerate() {
        let p = s.particles.trim();
        let prefab = if PARTICLE_PRESETS.contains(&p) {
            let name = particle_vfx_name(p);
            if !vfx_plans.iter().any(|v| v.name == name) {
                vfx_plans.push(vfx::plan(&vfx::spec_from_preset(&name, p))?);
            }
            vfx_plans.iter().find(|v| v.name == name).map(|v| v.prefab_path.clone())
        } else if p.is_empty() {
            None
        } else {
            Some(p.to_owned())
        };
        refs.push(json!({ "index": i, "id": s.id, "particles": prefab, "ambientLoop": if s.ambient_loop.trim().is_empty() { Value::Null } else { json!(s.ambient_loop.trim()) } }));
    }
    let asset = opts.asset_path.clone().unwrap_or_else(|| asset_path(&spec.name));
    if !asset.starts_with("Assets/") || !asset.ends_with(".asset") || asset.contains("..") {
        bail!("asset path must be Assets/….asset");
    }
    let water = if spec.water.enabled {
        let wa = &spec.water;
        let src = shader::render(&ShaderSpec { name: WATER_SHADER_NAME.into(), kind: ShaderKind::Water, pipeline: wa.pipeline, properties: vec![], hlsl: None })?;
        let shallow = hex(&wa.shallow_color)?;
        let deep = hex(&wa.deep_color)?;
        json!({
            "shaderPath": WATER_SHADER_PATH, "shaderName": shader::shader_path_name(WATER_SHADER_NAME), "shaderSource": src,
            "materialPath": WATER_MATERIAL_PATH,
            "colors": { "_ShallowColor": [shallow[0], shallow[1], shallow[2], 0.55], "_DeepColor": [deep[0], deep[1], deep[2], 0.92] },
            "floats": { "_DepthFade": wa.depth_fade, "_WaveHeight": wa.wave_height, "_WaveScale": wa.wave_scale, "_WaveSpeed": wa.wave_speed },
            "level": wa.level, "size": wa.size,
        })
    } else {
        Value::Null
    };
    let request = json!({
        "name": spec.name,
        "path": asset,
        "profile": profile_json(spec, &keys)?,
        "weatherRefs": refs,
        "water": water,
        "setupScene": opts.setup_scene,
        "saveScene": opts.save_scene,
        "force": opts.force,
    });
    Ok(BuildPlan { vfx: vfx_plans, request, asset_path: asset })
}

/// Paths a build writes (for the post-turn sweep / review records).
pub fn written_paths(plan: &BuildPlan) -> Vec<String> {
    let mut v = vec![plan.asset_path.clone()];
    for p in &plan.vfx {
        v.extend(vfx::written_paths(p));
    }
    if !plan.request["water"].is_null() {
        v.push(WATER_SHADER_PATH.into());
        v.push(WATER_MATERIAL_PATH.into());
    }
    v.sort();
    v.dedup();
    v
}

/// Hour-by-hour preview (sun angles + key values) for the UI and `environment_spec {action:"preview"}`.
pub fn day_preview(spec: &EnvSpec, lighting: &[lighting::LightingPreset], step_hours: f32) -> Result<Vec<Value>> {
    let keys = resolve_keys(&spec.day, lighting)?;
    let step = step_hours.clamp(0.25, 6.0);
    let mut out = vec![];
    let mut h = 0.0f32;
    while h < 24.0 - 1e-4 {
        let s = evaluate_day(&keys, h).context("no day keys")?;
        let (el, az) = sun_angles(h, spec.day.latitude, spec.day.declination);
        out.push(json!({
            "hour": h, "phase": phase_at(&spec.day, h), "sunElevation": (el * 10.0).round() / 10.0, "sunAzimuth": (az * 10.0).round() / 10.0,
            "sunColor": to_hex(s.sun_color), "sunIntensity": round4(s.sun_intensity), "ambientSky": to_hex(s.ambient_sky), "fogColor": to_hex(s.fog_color), "fogDensity": round4(s.fog_density),
        }));
        h += step;
    }
    Ok(out)
}

pub fn colour_hex(c: Rgb) -> String {
    to_hex(c)
}

impl crate::engine::Studio {
    fn environment_bridge(&self) -> Result<crate::unity::UnityBridge> {
        let cfg = self.config();
        let mut b = crate::unity::UnityBridge::new(&self.paths.root, cfg.unity.editor_path.clone());
        b.eval_cli = cfg.unity.eval_cli.clone();
        if !b.is_online() {
            bail!("open the project in Unity first (the environment is built by the Editor bridge)");
        }
        Ok(b)
    }

    /// Build weather particles (VFX presets), the water shader/material and the EnvironmentProfile
    /// in the open Editor, and (optionally) set up `Environment_<name>` in the open scene.
    pub async fn environment_build(&self, spec: &EnvSpec, opts: &BuildOptions) -> Result<Value> {
        let lighting = lighting_presets(&self.paths.root);
        let plan = build_plan(spec, &lighting, opts)?;
        let b = self.environment_bridge()?;
        let call = |secs| crate::unity::CallOptions { timeout: std::time::Duration::from_secs(secs), role: "studio".into(), allow_batch: false };
        let mut built_vfx = vec![];
        for p in &plan.vfx {
            if !opts.force && self.paths.root.join(&p.prefab_path).is_file() {
                continue;
            }
            let tex = vfx::procedural_textures(p);
            let root = self.paths.root.clone();
            tokio::task::spawn_blocking(move || studio_media::vfx_textures::ensure(&root, &tex)).await??;
            b.call("vfx_build", json!({ "plan": p }), &call(120)).await?.into_result()?;
            built_vfx.push(p.prefab_path.clone());
        }
        let mut r = b.call("environment_build", plan.request.clone(), &call(120)).await?.into_result()?;
        r["builtParticles"] = json!(built_vfx);
        Ok(r)
    }

    /// `environment_live` pass-through (status / set_time / set_weather / freeze / unfreeze).
    pub async fn environment_live(&self, args: Value) -> Result<Value> {
        let b = self.environment_bridge()?;
        let opts = crate::unity::CallOptions { timeout: std::time::Duration::from_secs(20), role: "studio".into(), allow_batch: false };
        b.call("environment_live", args, &opts).await?.into_result()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32, eps: f32) -> bool {
        (a - b).abs() <= eps
    }

    fn lp() -> Vec<lighting::LightingPreset> {
        lighting::builtin_presets()
    }

    #[test]
    fn sun_angles_match_known_positions() {
        // equator at equinox: overhead at noon, on the horizon at 6 h / 18 h, rising in the east
        let (el, _) = sun_angles(12.0, 0.0, 0.0);
        assert!(close(el, 90.0, 0.01), "{el}");
        let (el, az) = sun_angles(6.0, 0.0, 0.0);
        assert!(close(el, 0.0, 0.01) && close(az, 90.0, 0.01), "{el} {az}");
        let (el, az) = sun_angles(18.0, 0.0, 0.0);
        assert!(close(el, 0.0, 0.01) && close(az, 270.0, 0.01), "{el} {az}");
        // 45°N at equinox noon: 45° high, due south; midnight: 45° below
        let (el, az) = sun_angles(12.0, 45.0, 0.0);
        assert!(close(el, 45.0, 0.01) && close(az, 180.0, 0.01), "{el} {az}");
        let (el, _) = sun_angles(0.0, 45.0, 0.0);
        assert!(close(el, -45.0, 0.01), "{el}");
        // northern summer solstice at 45°N: 68.44° at noon
        let (el, _) = sun_angles(12.0, 45.0, 23.44);
        assert!(close(el, 68.44, 0.02), "{el}");
        // southern hemisphere: noon sun is due north
        let (_, az) = sun_angles(12.0, -30.0, 0.0);
        assert!(close(az, 0.0, 0.01) || close(az, 360.0, 0.01), "{az}");
        // the light points away from the sun
        let day = DaySpec { latitude: 45.0, ..DaySpec::default() };
        let (x, y) = light_euler(12.0, &day);
        assert!(close(x, 45.0, 0.01) && close(y, 0.0, 0.01) || close(y, 360.0, 0.01), "{x} {y}");
        assert_eq!(wrap_hour(25.5), 1.5);
        assert_eq!(wrap_hour(-1.0), 23.0);
    }

    #[test]
    fn day_keys_interpolate_and_wrap() {
        let a = DayKey { hour: 6.0, sun_color: "#000000".into(), sun_intensity: 0.0, fog_density: 0.0, ..DayKey::default() };
        let b = DayKey { hour: 18.0, sun_color: "#FFFFFF".into(), sun_intensity: 1.0, fog_density: 0.1, ..DayKey::default() };
        let day = DaySpec { keys: vec![b.clone(), a.clone()], ..DaySpec::default() };
        let keys = resolve_keys(&day, &[]).unwrap();
        assert_eq!(keys[0].hour, 6.0, "sorted by hour");
        let noon = evaluate_day(&keys, 12.0).unwrap();
        assert!(close(noon.sun_intensity, 0.5, 1e-5));
        assert!(close(noon.sun_color[0], 0.5, 1e-5));
        // 18 h → 6 h wraps over midnight: at 0 h we're halfway back
        let midnight = evaluate_day(&keys, 0.0).unwrap();
        assert!(close(midnight.sun_intensity, 0.5, 1e-5), "{}", midnight.sun_intensity);
        assert!(close(evaluate_day(&keys, 21.0).unwrap().fog_density, 0.075, 1e-5));
        assert!(close(evaluate_day(&keys, 6.0).unwrap().sun_intensity, 0.0, 1e-6));
        let one = resolve_keys(&DaySpec { keys: vec![a], ..DaySpec::default() }, &[]).unwrap();
        assert_eq!(evaluate_day(&one, 3.0).unwrap().sun_intensity, 0.0);
        assert!(evaluate_day(&[], 3.0).is_none());
    }

    #[test]
    fn lighting_presets_fill_keys() {
        let k = DayKey { hour: 0.0, lighting_preset: Some("night".into()), sun_intensity: 9.0, ..DayKey::default() };
        let s = resolve_key(&k, &lp()).unwrap();
        let night = lp().into_iter().find(|p| p.name == "Night").unwrap();
        assert_eq!(s.sun_intensity, night.sun.intensity);
        assert_eq!(colour_hex(s.ambient_sky), night.ambient.sky.to_ascii_uppercase());
        assert!(resolve_key(&DayKey { lighting_preset: Some("Nope".into()), ..DayKey::default() }, &lp()).is_err());
    }

    #[test]
    fn transition_lookup_and_blend() {
        let w = WeatherSpec {
            default_blend_seconds: 7.0,
            transitions: vec![
                WeatherTransition { from: "clear".into(), to: "rain".into(), seconds: 30.0 },
                WeatherTransition { from: "*".into(), to: "storm".into(), seconds: 40.0 },
                WeatherTransition { from: "storm".into(), to: "*".into(), seconds: 60.0 },
            ],
            ..WeatherSpec::default()
        };
        assert_eq!(transition_seconds(&w, "clear", "rain"), 30.0);
        assert_eq!(transition_seconds(&w, "rain", "storm"), 40.0);
        assert_eq!(transition_seconds(&w, "storm", "clear"), 60.0, "from→* beats *→to");
        assert_eq!(transition_seconds(&w, "rain", "clear"), 7.0);
        assert_eq!(blend_factor(0.0, 10.0), 0.0);
        assert_eq!(blend_factor(5.0, 10.0), 0.5);
        assert_eq!(blend_factor(20.0, 10.0), 1.0);
        assert_eq!(blend_factor(1.0, 0.0), 1.0);
        assert!(blend_factor(2.5, 10.0) < 0.25, "smoothstep eases in");
        let states = default_states();
        let m = mix(&states[0], &states[3], 0.5);
        assert!(close(m.wind, (1.0 + 14.0) / 2.0, 1e-5) && close(m.from_weight, 0.5, 1e-6));
    }

    #[test]
    fn weather_timeline_follows_schedule_and_is_deterministic() {
        let spec = preset("Temperate").unwrap();
        assert_eq!(spec.day.start_hour, 9.0);
        let t = weather_timeline(&spec, 24.0, 1);
        // 14 h rain, 16 h clear (initial clear)
        assert_eq!(t.len(), 2, "{t:?}");
        assert_eq!((t[0].from.as_str(), t[0].to.as_str(), t[0].hour), ("clear", "rain", 14.0));
        assert_eq!(t[0].blend_seconds, 30.0);
        assert!(close(t[0].at_hours, 5.0, 1e-5));
        assert_eq!((t[1].to.as_str(), t[1].reason), ("clear", "schedule"));
        assert_eq!(weather_at(&spec, &t, 6.0), "rain");
        assert_eq!(weather_at(&spec, &t, 1.0), "clear");
        // two days: the schedule repeats
        assert_eq!(weather_timeline(&spec, 48.0, 1).len(), 4);
        let tropic = preset("Tropical Coast").unwrap();
        let a = weather_timeline(&tropic, 72.0, 42);
        assert_eq!(a, weather_timeline(&tropic, 72.0, 42), "same seed → same preview");
        assert!(!a.is_empty() && a.iter().all(|e| e.reason == "random" && e.from != e.to));
        assert!(a.windows(2).all(|w| w[0].at_hours <= w[1].at_hours && w[0].to == w[1].from));
        // 4–10 real minutes on a 24-minute day = 4–10 game hours between changes (fewer when the pick repeats)
        assert!(a.len() <= 72 / 4 + 1, "{}", a.len());
        assert!(close(game_hours(&tropic.day, 12.0), 12.0, 1e-5));
    }

    #[test]
    fn buoyancy_math() {
        let w = WaterSpec { enabled: true, displacement: 2.0, depth_before_submerged: 1.0, wave_height: 0.5, wave_scale: 1.0, wave_speed: 0.0, ..WaterSpec::default() };
        assert_eq!(buoyancy_point_force(0.0, 0.5, 1.0, 2.0, 100.0, 4, GRAVITY), 0.0, "above water");
        let full = buoyancy_point_force(0.0, -2.0, 1.0, 2.0, 100.0, 4, GRAVITY);
        assert!(close(full, 2.0 * 100.0 * GRAVITY / 4.0, 1e-3));
        let half = buoyancy_point_force(0.0, -0.5, 1.0, 2.0, 100.0, 4, GRAVITY);
        assert!(close(half, full / 2.0, 1e-3));
        // displacement 1, fully under: the 4 points together cancel gravity exactly
        let total: f32 = (0..4).map(|_| buoyancy_point_force(0.0, -3.0, 1.0, 1.0, 50.0, 4, GRAVITY)).sum();
        assert!(close(total, 50.0 * GRAVITY, 1e-3));
        assert_eq!(equilibrium_depth(&w), Some(0.5));
        assert_eq!(equilibrium_depth(&WaterSpec { displacement: 0.8, ..w.clone() }), None);
        // waves: same formula as the shader
        assert!(close(water_height(&w, 0.0, 0.0, 0.0), 0.0, 1e-6));
        assert!(close(water_height(&w, std::f32::consts::FRAC_PI_2, 0.0, 0.0), 0.5, 1e-5));
        assert_eq!(buoyancy_point_force(0.0, -1.0, 1.0, 2.0, 10.0, 0, GRAVITY), 0.0);
    }

    #[test]
    fn presets_validate_and_round_trip() {
        for p in presets() {
            let r = validate(&p, &lp());
            assert!(r.ok(), "{}: {:?}", p.name, r.errors);
            let back = parse(&to_toml(&p).unwrap()).unwrap();
            assert_eq!(back, p, "{} round-trips through TOML", p.name);
            assert_eq!(day_preview(&p, &lp(), 1.0).unwrap().len(), 24);
        }
        assert!(parse("name = \"x\"\n[day]\nlatitud = 3").is_err(), "typos are rejected");
    }

    #[test]
    fn validation_catches_mistakes() {
        let mut s = preset("Temperate").unwrap();
        s.weather.initial = "sunny".into();
        s.weather.schedule.push(ScheduledWeather { hour: 30.0, state: "hail".into() });
        s.weather.states[2].particles = "confetti".into();
        s.day.keys.push(s.day.keys[0].clone());
        s.music.phase.insert("brunch".into(), "x".into());
        s.water.enabled = true;
        s.water.size = [0.0, 10.0];
        let r = validate(&s, &lp());
        let all = r.errors.join("\n");
        for needle in ["initial `sunny`", "`hail` is not a state", "hour 30", "confetti", "two keys", "`brunch` is not a day phase", "water.size"] {
            assert!(all.contains(needle), "missing {needle:?} in\n{all}");
        }
        assert!(build_plan(&s, &lp(), &BuildOptions::default()).is_err());
    }

    #[test]
    fn build_plan_requests_particles_water_and_profile() {
        let mut s = preset("Tropical Coast").unwrap();
        s.weather.states[1].ambient_loop = "Assets/Audio/Wind.ogg".into();
        let plan = build_plan(&s, &lp(), &BuildOptions::default()).unwrap();
        // rain is shared by rain + storm; no snow state particles in the default list? snow has them
        let names: Vec<&str> = plan.vfx.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["Weather_Rain", "Weather_Snow"]);
        assert_eq!(plan.asset_path, "Assets/_Project/Settings/Environment/Environment_Tropical_Coast.asset");
        let r = &plan.request;
        assert_eq!(r["profile"]["keys"].as_array().unwrap().len(), 5);
        assert_eq!(r["profile"]["randomWeather"], true);
        assert_eq!(r["weatherRefs"][2]["particles"], "Assets/_Project/VFX/Weather_Rain.prefab");
        assert_eq!(r["weatherRefs"][3]["particles"], "Assets/_Project/VFX/Weather_Rain.prefab");
        assert_eq!(r["weatherRefs"][1]["ambientLoop"], "Assets/Audio/Wind.ogg");
        assert!(r["weatherRefs"][0]["particles"].is_null());
        let src = r["water"]["shaderSource"].as_str().unwrap();
        assert!(src.contains("Shader \"Studio/Environment/Water\"") && src.contains("_WaveHeight"));
        assert!(shader::lint(src).ok, "{:?}", shader::lint(src));
        let w = written_paths(&plan);
        assert!(w.contains(&WATER_SHADER_PATH.to_string()) && w.contains(&plan.asset_path));
        let none = build_plan(&preset("Arctic").unwrap(), &lp(), &BuildOptions { asset_path: Some("Assets/X/E.asset".into()), ..BuildOptions::default() }).unwrap();
        assert!(none.request["water"].is_null());
        assert_eq!(none.asset_path, "Assets/X/E.asset");
        assert!(build_plan(&preset("Arctic").unwrap(), &lp(), &BuildOptions { asset_path: Some("../x.asset".into()), ..BuildOptions::default() }).is_err());
    }

    #[test]
    fn save_load_list_and_events() {
        let t = tempfile::tempdir().unwrap();
        let mut s = preset("Arctic").unwrap();
        s.name = "North Pass".into();
        assert_eq!(save(t.path(), &s).unwrap(), "Design/environment/North_Pass.toml");
        assert_eq!(list(t.path()), ["North_Pass"]);
        assert_eq!(load(t.path(), "North Pass").unwrap(), s);
        let ev = music_events(&preset("Temperate").unwrap());
        assert_eq!(ev["phases"].as_array().unwrap().len(), 4);
        assert!(ev["weather"].as_array().unwrap().iter().any(|w| w["weather"] == "storm" && w["musicState"] == "tension"));
        assert_eq!(phase_at(&preset("Temperate").unwrap().day, 3.0), Some("night"));
        assert_eq!(phase_at(&preset("Temperate").unwrap().day, 12.0), Some("day"));
        assert_eq!(particle_vfx_name("snow"), "Weather_Snow");
    }
}

#[cfg(test)]
mod csharp_sync {
    /// Every key of the bridge request's profile is a public field of EnvironmentProfile.cs.
    #[test]
    fn profile_fields_exist_on_environment_profile() {
        let cs = include_str!("../../studio-templates/starter/Environment/EnvironmentProfile.cs");
        let keys = super::resolve_keys(&super::preset("Temperate").unwrap().day, &crate::lighting::builtin_presets()).unwrap();
        let v = super::profile_json(&super::preset("Temperate").unwrap(), &keys).unwrap();
        for k in v.as_object().unwrap().keys() {
            assert!(cs.contains(&format!(" {k} ")) || cs.contains(&format!(" {k};")) || cs.contains(&format!(" {k} =")), "EnvironmentProfile has no field {k}");
        }
        for k in ["hour", "sunColor", "sunIntensity", "ambientSky", "ambientEquator", "ambientGround", "fogColor", "fogDensity", "skyExposure", "skyTint", "particleRate", "fogDensityAdd", "lightDim", "wetness", "ambientVolume", "startHour"] {
            assert!(cs.contains(&format!(" {k}")), "EnvironmentProfile.cs has no {k}");
        }
    }

    /// The C# EnvironmentMath implements the same formulas (spot-check the key expressions).
    #[test]
    fn math_mirror_has_the_same_formulas() {
        let cs = include_str!("../../studio-templates/starter/Environment/EnvironmentMath.cs");
        for needle in ["(WrapHour(hour) - 12f) * 15f", "Mathf.Atan2(Mathf.Sin(h), Mathf.Cos(h) * Mathf.Sin(phi) - Mathf.Tan(dec) * Mathf.Cos(phi))", "t * t * (3f - 2f * t)", "(x + z) * scale + time * speed", "submerged * displacement * mass * gravity / points"] {
            assert!(cs.contains(needle), "EnvironmentMath.cs lacks `{needle}`");
        }
    }
}
