//! Lighting & post-processing assistant: mood presets (`Design/lighting/<name>.toml`), the
//! bridge plans that apply them (sun, ambient, fog, reflections, a URP Volume profile), light
//! probe / reflection probe placement, bake settings per quality, and a realtime-light audit.
//!
//! Everything here is pure data → JSON so it is unit-tested; the Unity bridge
//! (`lighting_apply`, `lighting_probes`, `lighting_bake`, `lighting_snapshot`) only executes it.

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub const PRESET_DIR: &str = "Design/lighting";
/// Global Volume + profile asset the studio owns in each scene.
pub const VOLUME_NAME: &str = "Studio Lighting Volume";
pub const PROFILE_DIR: &str = "Assets/_Project/Lighting";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Shadows {
    None,
    Hard,
    #[default]
    Soft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AmbientMode {
    /// From the skybox (Unity default).
    Skybox,
    /// Sky / equator / ground gradient ("Trilight").
    #[default]
    Gradient,
    /// One flat colour.
    Color,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum FogMode {
    Linear,
    Exp,
    #[default]
    Exp2,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Tonemap {
    None,
    Neutral,
    #[default]
    Aces,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum DofMode {
    #[default]
    Gaussian,
    Bokeh,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct SunSpec {
    pub enabled: bool,
    /// Elevation above the horizon (degrees; negative = below).
    pub pitch: f32,
    /// Compass direction the light comes from (degrees).
    pub yaw: f32,
    pub color: String,
    pub intensity: f32,
    pub shadows: Shadows,
    /// Shadow darkness 0..1.
    pub shadow_strength: f32,
}

impl Default for SunSpec {
    fn default() -> Self {
        Self { enabled: true, pitch: 50.0, yaw: -30.0, color: "#FFF4E0".into(), intensity: 1.2, shadows: Shadows::Soft, shadow_strength: 0.9 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AmbientSpec {
    pub mode: AmbientMode,
    pub sky: String,
    pub equator: String,
    pub ground: String,
    /// Flat colour (mode = color).
    pub color: String,
    /// Skybox ambient multiplier (mode = skybox).
    pub intensity: f32,
}

impl Default for AmbientSpec {
    fn default() -> Self {
        Self { mode: AmbientMode::Gradient, sky: "#A8C4E8".into(), equator: "#8C9AA8".into(), ground: "#4A4438".into(), color: "#808080".into(), intensity: 1.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct FogSpec {
    pub enabled: bool,
    pub mode: FogMode,
    pub color: String,
    /// Exp / Exp2 density.
    pub density: f32,
    /// Linear start / end (metres).
    pub start: f32,
    pub end: f32,
}

impl Default for FogSpec {
    fn default() -> Self {
        Self { enabled: false, mode: FogMode::Exp2, color: "#B8C6D4".into(), density: 0.008, start: 20.0, end: 300.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReflectionSpec {
    pub intensity: f32,
    pub bounces: u32,
}

impl Default for ReflectionSpec {
    fn default() -> Self {
        Self { intensity: 1.0, bounces: 1 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DofSpec {
    pub mode: DofMode,
    /// Gaussian: blur starts / reaches full strength (metres).
    pub start: f32,
    pub end: f32,
    /// Bokeh: focus distance (metres) and aperture (f-stop).
    pub focus_distance: f32,
    pub aperture: f32,
}

impl Default for DofSpec {
    fn default() -> Self {
        Self { mode: DofMode::Gaussian, start: 15.0, end: 60.0, focus_distance: 10.0, aperture: 5.6 }
    }
}

/// URP post-processing (Volume overrides). Ignored on the built-in pipeline.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PostSpec {
    pub enabled: bool,
    /// Color Adjustments: post exposure (EV), contrast / saturation (−100..100), hue shift
    /// (−180..180), colour filter.
    pub exposure: f32,
    pub contrast: f32,
    pub saturation: f32,
    pub hue_shift: f32,
    pub color_filter: String,
    pub tonemapping: Tonemap,
    pub bloom_intensity: f32,
    pub bloom_threshold: f32,
    pub bloom_scatter: f32,
    pub bloom_tint: String,
    pub vignette_intensity: f32,
    pub vignette_smoothness: f32,
    pub vignette_color: String,
    /// White balance temperature / tint (−100..100).
    pub temperature: f32,
    pub tint: f32,
    /// Lift / gamma / gain `[r, g, b, w]` (w = offset, −1..1).
    pub lift: Option<[f32; 4]>,
    pub gamma: Option<[f32; 4]>,
    pub gain: Option<[f32; 4]>,
    pub dof: Option<DofSpec>,
}

impl Default for PostSpec {
    fn default() -> Self {
        Self {
            enabled: true,
            exposure: 0.0,
            contrast: 0.0,
            saturation: 0.0,
            hue_shift: 0.0,
            color_filter: "#FFFFFF".into(),
            tonemapping: Tonemap::Aces,
            bloom_intensity: 0.3,
            bloom_threshold: 1.0,
            bloom_scatter: 0.7,
            bloom_tint: "#FFFFFF".into(),
            vignette_intensity: 0.15,
            vignette_smoothness: 0.4,
            vignette_color: "#000000".into(),
            temperature: 0.0,
            tint: 0.0,
            lift: None,
            gamma: None,
            gain: None,
            dof: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LightingPreset {
    pub name: String,
    pub description: String,
    pub sun: SunSpec,
    pub ambient: AmbientSpec,
    pub fog: FogSpec,
    pub reflection: ReflectionSpec,
    pub post: PostSpec,
}

impl Default for LightingPreset {
    fn default() -> Self {
        builtin_presets().remove(0)
    }
}

pub fn parse_hex(s: &str) -> Result<[f32; 3]> {
    crate::terrain::parse_hex(s)
}

fn rgba(s: &str) -> Value {
    let c = parse_hex(s).unwrap_or([1.0, 1.0, 1.0]);
    json!([c[0], c[1], c[2], 1.0])
}

fn r(name: &str, v: f32, lo: f32, hi: f32) -> Result<()> {
    if !v.is_finite() || v < lo || v > hi {
        bail!("{name} must be between {lo} and {hi} (got {v})");
    }
    Ok(())
}

fn color(name: &str, c: &str) -> Result<()> {
    parse_hex(c).with_context(|| name.to_string()).map(|_| ())
}

impl LightingPreset {
    pub fn stem(&self) -> String {
        crate::shader::file_stem(&self.name)
    }

    pub fn validate(&self) -> Result<()> {
        if self.stem().is_empty() {
            bail!("name is required (letters/digits)");
        }
        let s = &self.sun;
        r("sun.pitch", s.pitch, -90.0, 90.0)?;
        r("sun.yaw", s.yaw, -360.0, 360.0)?;
        r("sun.intensity", s.intensity, 0.0, 20.0)?;
        r("sun.shadow_strength", s.shadow_strength, 0.0, 1.0)?;
        color("sun.color", &s.color)?;
        let a = &self.ambient;
        for (n, c) in [("ambient.sky", &a.sky), ("ambient.equator", &a.equator), ("ambient.ground", &a.ground), ("ambient.color", &a.color)] {
            color(n, c)?;
        }
        r("ambient.intensity", a.intensity, 0.0, 8.0)?;
        let f = &self.fog;
        color("fog.color", &f.color)?;
        r("fog.density", f.density, 0.0, 1.0)?;
        r("fog.start", f.start, 0.0, 100_000.0)?;
        r("fog.end", f.end, 0.0, 100_000.0)?;
        if f.mode == FogMode::Linear && f.end <= f.start {
            bail!("fog.end must be greater than fog.start");
        }
        r("reflection.intensity", self.reflection.intensity, 0.0, 5.0)?;
        if self.reflection.bounces == 0 || self.reflection.bounces > 5 {
            bail!("reflection.bounces must be 1..5");
        }
        let p = &self.post;
        r("post.exposure", p.exposure, -10.0, 10.0)?;
        r("post.contrast", p.contrast, -100.0, 100.0)?;
        r("post.saturation", p.saturation, -100.0, 100.0)?;
        r("post.hue_shift", p.hue_shift, -180.0, 180.0)?;
        color("post.color_filter", &p.color_filter)?;
        r("post.bloom_intensity", p.bloom_intensity, 0.0, 20.0)?;
        r("post.bloom_threshold", p.bloom_threshold, 0.0, 10.0)?;
        r("post.bloom_scatter", p.bloom_scatter, 0.0, 1.0)?;
        color("post.bloom_tint", &p.bloom_tint)?;
        r("post.vignette_intensity", p.vignette_intensity, 0.0, 1.0)?;
        r("post.vignette_smoothness", p.vignette_smoothness, 0.01, 1.0)?;
        color("post.vignette_color", &p.vignette_color)?;
        r("post.temperature", p.temperature, -100.0, 100.0)?;
        r("post.tint", p.tint, -100.0, 100.0)?;
        for (n, v) in [("post.lift", p.lift), ("post.gamma", p.gamma), ("post.gain", p.gain)] {
            if let Some(v) = v {
                for c in v {
                    r(n, c, -2.0, 2.0)?;
                }
            }
        }
        if let Some(d) = &p.dof {
            r("post.dof.start", d.start, 0.0, 10_000.0)?;
            r("post.dof.end", d.end, 0.0, 10_000.0)?;
            r("post.dof.focus_distance", d.focus_distance, 0.1, 10_000.0)?;
            r("post.dof.aperture", d.aperture, 1.0, 32.0)?;
        }
        Ok(())
    }

    pub fn to_toml(&self) -> Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }

    /// Project-relative path of this preset's TOML.
    pub fn path(&self) -> String {
        format!("{PRESET_DIR}/{}.toml", self.stem())
    }

    /// Arguments for the bridge's `lighting_apply`.
    pub fn plan(&self, scene: Option<&str>) -> Value {
        let s = &self.sun;
        let sun = parse_hex(&s.color).unwrap_or([1.0, 1.0, 1.0]);
        let a = &self.ambient;
        let f = &self.fog;
        let p = &self.post;
        let mut components = vec![
            json!({"type": "ColorAdjustments", "params": {
                "postExposure": p.exposure, "contrast": p.contrast, "saturation": p.saturation,
                "hueShift": p.hue_shift, "colorFilter": rgba(&p.color_filter)}}),
            json!({"type": "Tonemapping", "params": {"mode": match p.tonemapping { Tonemap::None => "None", Tonemap::Neutral => "Neutral", Tonemap::Aces => "ACES" }}}),
            json!({"type": "Bloom", "params": {"intensity": p.bloom_intensity, "threshold": p.bloom_threshold, "scatter": p.bloom_scatter, "tint": rgba(&p.bloom_tint)}}),
            json!({"type": "Vignette", "params": {"intensity": p.vignette_intensity, "smoothness": p.vignette_smoothness, "color": rgba(&p.vignette_color)}}),
            json!({"type": "WhiteBalance", "params": {"temperature": p.temperature, "tint": p.tint}}),
        ];
        let lgg: Vec<(&str, [f32; 4])> = [("lift", p.lift), ("gamma", p.gamma), ("gain", p.gain)].into_iter().filter_map(|(k, v)| v.map(|v| (k, v))).collect();
        if !lgg.is_empty() {
            let mut params = serde_json::Map::new();
            for (k, v) in lgg {
                params.insert(k.into(), json!(v));
            }
            components.push(json!({"type": "LiftGammaGain", "params": params}));
        }
        match &p.dof {
            Some(d) if d.mode == DofMode::Gaussian => components.push(json!({"type": "DepthOfField", "params": {"mode": "Gaussian", "gaussianStart": d.start, "gaussianEnd": d.end}})),
            Some(d) => components.push(json!({"type": "DepthOfField", "params": {"mode": "Bokeh", "focusDistance": d.focus_distance, "aperture": d.aperture}})),
            None => components.push(json!({"type": "DepthOfField", "params": {"mode": "Off"}})),
        }
        let mut v = json!({
            "name": self.name,
            "sun": {
                "enabled": s.enabled,
                "rotation": [s.pitch, s.yaw, 0.0],
                "color": [sun[0], sun[1], sun[2], 1.0],
                "intensity": s.intensity,
                "shadows": match s.shadows { Shadows::None => "none", Shadows::Hard => "hard", Shadows::Soft => "soft" },
                "shadowStrength": s.shadow_strength,
            },
            "ambient": {
                "mode": match a.mode { AmbientMode::Skybox => "skybox", AmbientMode::Gradient => "trilight", AmbientMode::Color => "flat" },
                "sky": rgba(&a.sky), "equator": rgba(&a.equator), "ground": rgba(&a.ground), "color": rgba(&a.color),
                "intensity": a.intensity,
            },
            "fog": {
                "enabled": f.enabled,
                "mode": match f.mode { FogMode::Linear => "linear", FogMode::Exp => "exponential", FogMode::Exp2 => "exponentialSquared" },
                "color": rgba(&f.color), "density": f.density, "start": f.start, "end": f.end,
            },
            "reflection": {"intensity": self.reflection.intensity, "bounces": self.reflection.bounces},
            "volume": {
                "enabled": p.enabled,
                "name": VOLUME_NAME,
                "profilePath": format!("{PROFILE_DIR}/{}_Volume.asset", self.stem()),
                "components": components,
            },
        });
        if let Some(sc) = scene {
            v["scenePath"] = json!(sc);
        }
        v
    }
}

/// Sliders shown in the Lighting tab (and accepted as `overrides` by `lighting_apply`).
pub const SLIDERS: &[(&str, &str, f32, f32, f32)] = &[
    ("sun.pitch", "Sun elevation °", -10.0, 90.0, 1.0),
    ("sun.yaw", "Sun direction °", -180.0, 180.0, 5.0),
    ("sun.intensity", "Sun intensity", 0.0, 4.0, 0.05),
    ("ambient.intensity", "Ambient intensity", 0.0, 3.0, 0.05),
    ("fog.density", "Fog density", 0.0, 0.08, 0.001),
    ("post.exposure", "Exposure (EV)", -3.0, 3.0, 0.05),
    ("post.contrast", "Contrast", -50.0, 50.0, 1.0),
    ("post.saturation", "Saturation", -100.0, 60.0, 1.0),
    ("post.temperature", "Temperature", -60.0, 60.0, 1.0),
    ("post.bloom_intensity", "Bloom", 0.0, 4.0, 0.05),
    ("post.vignette_intensity", "Vignette", 0.0, 0.6, 0.01),
];

impl LightingPreset {
    pub fn get(&self, key: &str) -> Option<f32> {
        Some(match key {
            "sun.pitch" => self.sun.pitch,
            "sun.yaw" => self.sun.yaw,
            "sun.intensity" => self.sun.intensity,
            "ambient.intensity" => self.ambient.intensity,
            "fog.density" => self.fog.density,
            "post.exposure" => self.post.exposure,
            "post.contrast" => self.post.contrast,
            "post.saturation" => self.post.saturation,
            "post.temperature" => self.post.temperature,
            "post.bloom_intensity" => self.post.bloom_intensity,
            "post.vignette_intensity" => self.post.vignette_intensity,
            _ => return None,
        })
    }

    /// Set a slider value (clamped to its range; fog turns on when its density is raised).
    pub fn set(&mut self, key: &str, v: f32) -> Result<()> {
        let (_, _, lo, hi, _) = SLIDERS.iter().find(|s| s.0 == key).with_context(|| format!("unknown setting `{key}` (one of {:?})", SLIDERS.iter().map(|s| s.0).collect::<Vec<_>>()))?;
        if !v.is_finite() {
            bail!("{key}: not a number");
        }
        let v = v.clamp(*lo, *hi);
        match key {
            "sun.pitch" => self.sun.pitch = v,
            "sun.yaw" => self.sun.yaw = v,
            "sun.intensity" => self.sun.intensity = v,
            "ambient.intensity" => self.ambient.intensity = v,
            "fog.density" => {
                self.fog.density = v;
                self.fog.enabled = v > 0.0;
            }
            "post.exposure" => self.post.exposure = v,
            "post.contrast" => self.post.contrast = v,
            "post.saturation" => self.post.saturation = v,
            "post.temperature" => self.post.temperature = v,
            "post.bloom_intensity" => self.post.bloom_intensity = v,
            "post.vignette_intensity" => self.post.vignette_intensity = v,
            _ => unreachable!(),
        }
        Ok(())
    }
}

fn preset(name: &str, description: &str, f: impl FnOnce(&mut LightingPreset)) -> LightingPreset {
    let mut p = LightingPreset { name: name.into(), description: description.into(), sun: SunSpec::default(), ambient: AmbientSpec::default(), fog: FogSpec::default(), reflection: ReflectionSpec::default(), post: PostSpec::default() };
    f(&mut p);
    p
}

/// The eight built-in moods.
pub fn builtin_presets() -> Vec<LightingPreset> {
    vec![
        preset("Sunny Day", "Clear midday sun, crisp shadows, neutral colours.", |_| {}),
        preset("Golden Hour", "Low warm sun, long shadows, soft bloom and a warm grade.", |p| {
            p.sun = SunSpec { pitch: 12.0, yaw: 250.0, color: "#FFB46B".into(), intensity: 1.4, ..SunSpec::default() };
            p.ambient = AmbientSpec { sky: "#F2B68A".into(), equator: "#B8876A".into(), ground: "#4D3B2E".into(), ..AmbientSpec::default() };
            p.fog = FogSpec { enabled: true, color: "#E8B48C".into(), density: 0.004, ..FogSpec::default() };
            p.post = PostSpec { exposure: 0.2, contrast: 8.0, saturation: 10.0, temperature: 22.0, bloom_intensity: 0.8, bloom_threshold: 0.9, vignette_intensity: 0.22, ..PostSpec::default() };
        }),
        preset("Overcast", "Diffuse grey daylight, soft shadows, muted colours.", |p| {
            p.sun = SunSpec { pitch: 60.0, yaw: 10.0, color: "#E6EBF0".into(), intensity: 0.55, shadows: Shadows::Soft, shadow_strength: 0.45, ..SunSpec::default() };
            p.ambient = AmbientSpec { sky: "#BCC4CC".into(), equator: "#A4ABB2".into(), ground: "#5A5C5E".into(), intensity: 1.1, ..AmbientSpec::default() };
            p.fog = FogSpec { enabled: true, color: "#AEB6BE".into(), density: 0.012, ..FogSpec::default() };
            p.post = PostSpec { contrast: -8.0, saturation: -25.0, temperature: -6.0, bloom_intensity: 0.1, ..PostSpec::default() };
        }),
        preset("Night", "Cold moonlight, deep blue ambience, dark exposure.", |p| {
            p.sun = SunSpec { pitch: 35.0, yaw: 140.0, color: "#9DB4FF".into(), intensity: 0.25, shadow_strength: 0.7, ..SunSpec::default() };
            p.ambient = AmbientSpec { sky: "#1B2440".into(), equator: "#141B2E".into(), ground: "#080A10".into(), ..AmbientSpec::default() };
            p.fog = FogSpec { enabled: true, color: "#0E1424".into(), density: 0.01, ..FogSpec::default() };
            p.post = PostSpec { exposure: -0.4, contrast: 10.0, saturation: -30.0, temperature: -35.0, bloom_intensity: 0.6, bloom_threshold: 0.8, vignette_intensity: 0.35, ..PostSpec::default() };
        }),
        preset("Horror", "Desaturated sickly green, dense fog, heavy vignette.", |p| {
            p.sun = SunSpec { pitch: 25.0, yaw: 300.0, color: "#C8D2B4".into(), intensity: 0.35, shadows: Shadows::Hard, shadow_strength: 1.0, ..SunSpec::default() };
            p.ambient = AmbientSpec { sky: "#3A4234".into(), equator: "#2A3026".into(), ground: "#141610".into(), ..AmbientSpec::default() };
            p.fog = FogSpec { enabled: true, color: "#2F3A2C".into(), density: 0.035, ..FogSpec::default() };
            p.post = PostSpec { exposure: -0.3, contrast: 25.0, saturation: -55.0, hue_shift: 8.0, color_filter: "#D8E8C8".into(), bloom_intensity: 0.2, vignette_intensity: 0.5, vignette_smoothness: 0.55, ..PostSpec::default() };
        }),
        preset("Neon City", "Night streets: magenta/cyan ambience, strong bloom, high contrast.", |p| {
            p.sun = SunSpec { pitch: 40.0, yaw: 200.0, color: "#6E7BFF".into(), intensity: 0.2, ..SunSpec::default() };
            p.ambient = AmbientSpec { sky: "#3A1E5C".into(), equator: "#1C2D52".into(), ground: "#0C0A16".into(), intensity: 1.0, ..AmbientSpec::default() };
            p.fog = FogSpec { enabled: true, color: "#2A1840".into(), density: 0.015, ..FogSpec::default() };
            p.post = PostSpec { exposure: 0.1, contrast: 22.0, saturation: 25.0, bloom_intensity: 2.2, bloom_threshold: 0.7, bloom_scatter: 0.8, bloom_tint: "#FFB0F0".into(), vignette_intensity: 0.28, temperature: -20.0, tint: 15.0, ..PostSpec::default() };
        }),
        preset("Cozy Interior", "Warm lamp-lit room: low sun through windows, soft warm ambience.", |p| {
            p.sun = SunSpec { pitch: 20.0, yaw: 120.0, color: "#FFD9A8".into(), intensity: 0.8, ..SunSpec::default() };
            p.ambient = AmbientSpec { mode: AmbientMode::Color, color: "#5A4636".into(), ..AmbientSpec::default() };
            p.post = PostSpec { exposure: 0.15, contrast: 6.0, saturation: 5.0, temperature: 28.0, bloom_intensity: 0.7, bloom_threshold: 0.85, vignette_intensity: 0.3, ..PostSpec::default() };
            p.reflection.intensity = 0.7;
        }),
        preset("Underwater", "Blue-green murk, thick fog, soft caustic-bright highlights.", |p| {
            p.sun = SunSpec { pitch: 75.0, yaw: 0.0, color: "#8EF0E0".into(), intensity: 0.7, shadows: Shadows::Soft, shadow_strength: 0.5, ..SunSpec::default() };
            p.ambient = AmbientSpec { sky: "#2E8C9E".into(), equator: "#1E6274".into(), ground: "#0C2A36".into(), ..AmbientSpec::default() };
            p.fog = FogSpec { enabled: true, color: "#1D6E7E".into(), density: 0.045, ..FogSpec::default() };
            p.post = PostSpec { contrast: -5.0, saturation: -10.0, color_filter: "#9FE8F0".into(), temperature: -30.0, bloom_intensity: 0.9, bloom_threshold: 0.8, vignette_intensity: 0.32, dof: Some(DofSpec { start: 6.0, end: 30.0, ..DofSpec::default() }), ..PostSpec::default() };
        }),
    ]
}

/// Built-in presets plus the project's `Design/lighting/*.toml` (project presets with the same
/// name replace the built-in). Invalid files are returned as errors next to the good ones.
pub fn load_presets(root: &Path) -> (Vec<(LightingPreset, Option<PathBuf>)>, Vec<String>) {
    let mut out: Vec<(LightingPreset, Option<PathBuf>)> = builtin_presets().into_iter().map(|p| (p, None)).collect();
    let mut errors = vec![];
    let mut files: Vec<PathBuf> = std::fs::read_dir(root.join(PRESET_DIR)).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "toml")).collect();
    files.sort();
    for f in files {
        let parsed = std::fs::read_to_string(&f).map_err(anyhow::Error::from).and_then(|t| toml::from_str::<LightingPreset>(&t).map_err(anyhow::Error::from)).and_then(|p| p.validate().map(|_| p));
        match parsed {
            Ok(p) => {
                if let Some(i) = out.iter().position(|(q, _)| q.stem() == p.stem()) {
                    out[i] = (p, Some(f));
                } else {
                    out.push((p, Some(f)));
                }
            }
            Err(e) => errors.push(format!("{}: {e:#}", f.display())),
        }
    }
    (out, errors)
}

/// Find a preset by name (case/space-insensitive) among built-ins and project presets.
pub fn find_preset(root: &Path, name: &str) -> Result<LightingPreset> {
    let want = crate::shader::file_stem(name).to_ascii_lowercase();
    let (all, _) = load_presets(root);
    all.into_iter().map(|(p, _)| p).find(|p| p.stem().to_ascii_lowercase() == want).with_context(|| format!("no lighting preset `{name}` (built-in: {})", builtin_presets().iter().map(|p| p.name.clone()).collect::<Vec<_>>().join(", ")))
}

// ------------------------------------------------------------------ probes

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Bounds3 {
    pub min: [f32; 3],
    pub max: [f32; 3],
}

impl Bounds3 {
    pub fn size(&self) -> [f32; 3] {
        [self.max[0] - self.min[0], self.max[1] - self.min[1], self.max[2] - self.min[2]]
    }
    pub fn center(&self) -> [f32; 3] {
        [(self.max[0] + self.min[0]) * 0.5, (self.max[1] + self.min[1]) * 0.5, (self.max[2] + self.min[2]) * 0.5]
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProbePlan {
    /// World `[x, z]` columns; the bridge ray-casts each down to every walkable floor.
    pub columns: Vec<[f32; 2]>,
    /// Heights above each floor hit (metres).
    pub heights: Vec<f32>,
    pub spacing: f32,
    pub max_probes: usize,
    pub reflection: Vec<ProbeBox>,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ProbeBox {
    pub center: [f32; 3],
    pub size: [f32; 3],
}

pub const MAX_PROBES: usize = 10_000;
pub const MAX_REFLECTION_PROBES: usize = 64;

/// A light-probe grid over `bounds` (`spacing` metres, widened so `columns × heights` stays ≤
/// `max_probes`) plus reflection-probe boxes: one per room if `rooms` are given, else tiles of
/// `reflection_cell` metres.
pub fn probe_plan(bounds: &Bounds3, spacing: f32, heights: &[f32], max_probes: usize, rooms: &[Bounds3], reflection_cell: f32) -> Result<ProbePlan> {
    let size = bounds.size();
    if !(size[0] > 0.0 && size[2] > 0.0) || size.iter().any(|v| !v.is_finite()) {
        bail!("scene bounds are empty — add geometry (with colliders) first");
    }
    if !(0.5..=100.0).contains(&spacing) {
        bail!("spacing must be 0.5..100 m");
    }
    let mut heights: Vec<f32> = heights.iter().copied().filter(|h| h.is_finite() && (0.0..=50.0).contains(h)).collect();
    if heights.is_empty() {
        heights = vec![1.0, 3.0];
    }
    heights.truncate(8);
    let max_probes = max_probes.clamp(1, MAX_PROBES);
    let max_columns = (max_probes / heights.len()).max(1);
    let mut s = spacing;
    let count = |s: f32| (((size[0] / s).floor() as usize).max(1)) * (((size[2] / s).floor() as usize).max(1));
    while count(s) > max_columns {
        s *= ((count(s) as f32 / max_columns as f32).sqrt()).max(1.05);
    }
    let (nx, nz) = (((size[0] / s).floor() as usize).max(1), ((size[2] / s).floor() as usize).max(1));
    // centre the grid in the bounds
    let (ox, oz) = (bounds.min[0] + (size[0] - (nx - 1) as f32 * s) * 0.5, bounds.min[2] + (size[2] - (nz - 1) as f32 * s) * 0.5);
    let mut columns = Vec::with_capacity(nx * nz);
    for z in 0..nz {
        for x in 0..nx {
            columns.push([ox + x as f32 * s, oz + z as f32 * s]);
        }
    }
    let mut reflection = vec![];
    if !rooms.is_empty() {
        for r in rooms.iter().take(MAX_REFLECTION_PROBES) {
            let sz = r.size();
            if sz.iter().all(|v| *v > 0.1) {
                reflection.push(ProbeBox { center: r.center(), size: sz });
            }
        }
    } else {
        let cell = reflection_cell.clamp(5.0, 500.0).max((size[0] * size[2] / MAX_REFLECTION_PROBES as f32).sqrt());
        let (rx, rz) = (((size[0] / cell).ceil() as usize).max(1), ((size[2] / cell).ceil() as usize).max(1));
        let (cw, cd) = (size[0] / rx as f32, size[2] / rz as f32);
        for z in 0..rz {
            for x in 0..rx {
                reflection.push(ProbeBox {
                    center: [bounds.min[0] + (x as f32 + 0.5) * cw, bounds.center()[1], bounds.min[2] + (z as f32 + 0.5) * cd],
                    size: [cw, size[1].max(1.0), cd],
                });
            }
        }
    }
    Ok(ProbePlan { columns, heights, spacing: s, max_probes, reflection })
}

/// Bridge flow shared by the `lighting_probes` MCP tool and the Lighting tab: ask the Editor
/// for the scene/room bounds, plan the grid here, then let it ray-cast and place.
/// `base` carries `scenePath` / `save`.
pub async fn place_probes(bridge: &crate::unity::UnityBridge, opts: &crate::unity::CallOptions, base: Value, spacing: f32, heights: &[f32], max_probes: usize, reflection_cell: f32) -> Result<Value> {
    let mut q = base.clone();
    q["action"] = json!("bounds");
    let info = bridge.call("lighting_probes", q, opts).await?.into_result()?;
    let bounds: Bounds3 = serde_json::from_value(info["bounds"].clone()).context("the Editor returned no scene bounds")?;
    let rooms: Vec<Bounds3> = serde_json::from_value(info["rooms"].clone()).unwrap_or_default();
    let plan = probe_plan(&bounds, spacing, heights, max_probes, &rooms, reflection_cell)?;
    let mut args = base;
    args["action"] = json!("place");
    args["plan"] = serde_json::to_value(&plan)?;
    let mut r = bridge.call("lighting_probes", args, opts).await?.into_result()?;
    r["spacing"] = json!(plan.spacing);
    r["columns"] = json!(plan.columns.len());
    r["rooms"] = json!(rooms.len());
    Ok(r)
}

// ------------------------------------------------------------------ bake

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BakeMode {
    /// No lightmaps: realtime lights, environment lighting + reflection probes only.
    Realtime,
    /// Baked indirect + shadowmask, realtime direct light.
    #[default]
    Mixed,
    /// Everything baked (static lights).
    Baked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BakeQuality {
    #[default]
    Draft,
    Medium,
    High,
}

/// LightingSettings for a bake (avoids APIs Unity 6.7 made obsolete: no `bounces`, no
/// `Lightmapper` enum — the Editor's default lightmapper is kept).
pub fn bake_settings(mode: BakeMode, quality: BakeQuality) -> Value {
    let (res, max, direct, indirect) = match quality {
        BakeQuality::Draft => (10.0, 512, 16, 64),
        BakeQuality::Medium => (20.0, 1024, 32, 256),
        BakeQuality::High => (40.0, 2048, 64, 512),
    };
    json!({
        "mode": match mode { BakeMode::Realtime => "realtime", BakeMode::Mixed => "mixed", BakeMode::Baked => "baked" },
        "bakedGI": mode != BakeMode::Realtime,
        "mixedBakeMode": "Shadowmask",
        "lightBakeType": match mode { BakeMode::Realtime => "Realtime", BakeMode::Mixed => "Mixed", BakeMode::Baked => "Baked" },
        "lightmapResolution": res,
        "lightmapMaxSize": max,
        "directSampleCount": direct,
        "indirectSampleCount": indirect,
    })
}

// ------------------------------------------------------------------ light audit

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LightInfo {
    pub name: String,
    /// Directional | Point | Spot | Rectangle/Area | Disc
    pub kind: String,
    /// Realtime | Mixed | Baked
    pub mode: String,
    /// None | Hard | Soft
    pub shadows: String,
    pub position: [f32; 3],
    pub range: f32,
    pub intensity: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct LightBudget {
    /// Realtime/mixed shadow-casting lights in the scene.
    pub max_shadow_casters: usize,
    /// Realtime additional lights overlapping one spot (URP forward: 8 per object, 4 on mobile).
    pub max_overlap: usize,
}

impl Default for LightBudget {
    fn default() -> Self {
        Self { max_shadow_casters: 4, max_overlap: 8 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LightAudit {
    pub total: usize,
    pub realtime: usize,
    pub mixed: usize,
    pub baked: usize,
    pub shadow_casters: usize,
    pub directional: usize,
    /// Lights whose range overlaps more than `max_overlap` other realtime lights.
    pub hotspots: Vec<(String, usize)>,
    pub issues: Vec<String>,
    pub ok: bool,
}

pub fn audit_lights(lights: &[LightInfo], budget: &LightBudget) -> LightAudit {
    let live = |l: &LightInfo| l.mode != "Baked";
    let realtime = lights.iter().filter(|l| l.mode == "Realtime").count();
    let mixed = lights.iter().filter(|l| l.mode == "Mixed").count();
    let baked = lights.iter().filter(|l| l.mode == "Baked").count();
    let shadow_casters = lights.iter().filter(|l| live(l) && l.shadows != "None").count();
    let directional = lights.iter().filter(|l| l.kind == "Directional").count();
    let local: Vec<&LightInfo> = lights.iter().filter(|l| live(l) && l.kind != "Directional").collect();
    let mut hotspots = vec![];
    for a in &local {
        let n = local
            .iter()
            .filter(|b| {
                let d = ((a.position[0] - b.position[0]).powi(2) + (a.position[1] - b.position[1]).powi(2) + (a.position[2] - b.position[2]).powi(2)).sqrt();
                d < a.range + b.range
            })
            .count();
        if n > budget.max_overlap {
            hotspots.push((a.name.clone(), n));
        }
    }
    hotspots.sort_by(|x, y| y.1.cmp(&x.1).then(x.0.cmp(&y.0)));
    hotspots.truncate(20);
    let mut issues = vec![];
    if shadow_casters > budget.max_shadow_casters {
        issues.push(format!("{shadow_casters} realtime/mixed lights cast shadows (budget {}): turn shadows off on small lights or bake them", budget.max_shadow_casters));
    }
    if directional > 1 {
        issues.push(format!("{directional} directional lights: keep one sun (others double the main-light cost)"));
    }
    if let Some((name, n)) = hotspots.first() {
        issues.push(format!("{} spots have more than {} overlapping realtime lights (worst: {name}, {n}) — URP drops lights beyond its per-object limit; bake or shrink ranges", hotspots.len(), budget.max_overlap));
    }
    if directional == 0 && !lights.is_empty() {
        issues.push("no directional light: ambient + local lights only (fine for interiors)".into());
    }
    let ok = shadow_casters <= budget.max_shadow_casters && hotspots.is_empty() && directional <= 1;
    LightAudit { total: lights.len(), realtime, mixed, baked, shadow_casters, directional, hotspots, issues, ok }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_presets_are_valid_and_round_trip() {
        let all = builtin_presets();
        assert_eq!(all.len(), 8);
        let names: std::collections::HashSet<String> = all.iter().map(|p| p.stem()).collect();
        assert_eq!(names.len(), 8, "unique names");
        for p in &all {
            p.validate().unwrap_or_else(|e| panic!("{}: {e:#}", p.name));
            let back: LightingPreset = toml::from_str(&p.to_toml().unwrap()).unwrap();
            assert_eq!(&back, p);
        }
        assert!(toml::from_str::<LightingPreset>("name = \"x\"\n[sun]\nbogus = 1\n").is_err(), "typos are rejected");
    }

    #[test]
    fn plan_maps_spec_to_bridge_args() {
        let p = builtin_presets().into_iter().find(|p| p.name == "Golden Hour").unwrap();
        let a = p.plan(Some("Assets/_Project/Scenes/Main.unity"));
        assert_eq!(a["sun"]["rotation"], json!([12.0, 250.0, 0.0]));
        assert_eq!(a["ambient"]["mode"], "trilight");
        assert_eq!(a["fog"]["mode"], "exponentialSquared");
        assert_eq!(a["volume"]["profilePath"], "Assets/_Project/Lighting/GoldenHour_Volume.asset");
        assert_eq!(a["scenePath"], "Assets/_Project/Scenes/Main.unity");
        let comps = a["volume"]["components"].as_array().unwrap();
        let ty = |t: &str| comps.iter().find(|c| c["type"] == t).cloned().unwrap();
        assert_eq!(ty("Tonemapping")["params"]["mode"], "ACES");
        assert!((ty("WhiteBalance")["params"]["temperature"].as_f64().unwrap() - 22.0).abs() < 1e-6);
        assert_eq!(ty("DepthOfField")["params"]["mode"], "Off");
        let c = ty("Bloom")["params"]["tint"].as_array().unwrap().len();
        assert_eq!(c, 4, "colours are RGBA");
        let uw = builtin_presets().into_iter().find(|p| p.name == "Underwater").unwrap().plan(None);
        let dof = uw["volume"]["components"].as_array().unwrap().iter().find(|c| c["type"] == "DepthOfField").cloned().unwrap();
        assert_eq!(dof["params"]["mode"], "Gaussian");
        assert!(uw.get("scenePath").is_none());
    }

    #[test]
    fn sliders_clamp_and_validate() {
        let mut p = LightingPreset::default();
        for (k, _, lo, hi, _) in SLIDERS {
            p.set(k, hi + 100.0).unwrap();
            assert_eq!(p.get(k), Some(*hi), "{k}");
            p.set(k, lo - 100.0).unwrap();
            assert_eq!(p.get(k), Some(*lo), "{k}");
        }
        p.validate().unwrap();
        assert!(p.set("sun.color", 1.0).is_err());
        p.set("fog.density", 0.02).unwrap();
        assert!(p.fog.enabled);
        let bad = LightingPreset { fog: FogSpec { enabled: true, mode: FogMode::Linear, start: 50.0, end: 10.0, ..FogSpec::default() }, ..Default::default() };
        assert!(bad.validate().is_err());
        let bad = LightingPreset { sun: SunSpec { color: "orange".into(), ..SunSpec::default() }, ..Default::default() };
        assert!(bad.validate().is_err());
    }

    #[test]
    fn project_presets_override_builtins() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(PRESET_DIR);
        std::fs::create_dir_all(&dir).unwrap();
        let mut night = builtin_presets().into_iter().find(|p| p.name == "Night").unwrap();
        night.sun.intensity = 0.05;
        std::fs::write(dir.join("Night.toml"), night.to_toml().unwrap()).unwrap();
        let custom = LightingPreset { name: "Boss Arena".into(), ..Default::default() };
        std::fs::write(dir.join("BossArena.toml"), custom.to_toml().unwrap()).unwrap();
        std::fs::write(dir.join("Broken.toml"), "name = 3").unwrap();
        let (all, errors) = load_presets(tmp.path());
        assert_eq!(all.len(), 9);
        assert_eq!(errors.len(), 1);
        assert_eq!(find_preset(tmp.path(), "night").unwrap().sun.intensity, 0.05);
        assert_eq!(find_preset(tmp.path(), "boss arena").unwrap().name, "Boss Arena");
        assert!(find_preset(tmp.path(), "nope").is_err());
        assert_eq!(custom.path(), "Design/lighting/BossArena.toml");
    }

    #[test]
    fn probe_grid_math() {
        let b = Bounds3 { min: [0.0, 0.0, 0.0], max: [40.0, 10.0, 20.0] };
        let p = probe_plan(&b, 5.0, &[1.0, 3.0], 1000, &[], 30.0).unwrap();
        assert_eq!(p.spacing, 5.0);
        assert_eq!(p.columns.len(), 8 * 4);
        // centred: first column 2.5 m in from the edges
        assert_eq!(p.columns[0], [2.5, 2.5]);
        assert!(p.columns.iter().all(|c| c[0] > 0.0 && c[0] < 40.0 && c[1] > 0.0 && c[1] < 20.0));
        // capped: widen spacing until columns × heights ≤ max
        let big = Bounds3 { min: [-500.0, 0.0, -500.0], max: [500.0, 50.0, 500.0] };
        let q = probe_plan(&big, 2.0, &[1.0, 3.0, 6.0], 3000, &[], 30.0).unwrap();
        assert!(q.columns.len() * 3 <= 3000, "{}", q.columns.len());
        assert!(q.spacing > 2.0);
        assert!(q.reflection.len() <= MAX_REFLECTION_PROBES);
        let cover: f32 = q.reflection.iter().map(|r| r.size[0] * r.size[2]).sum();
        assert!((cover - 1_000_000.0).abs() < 1.0, "reflection tiles cover the bounds ({cover})");
        // rooms → one reflection probe each
        let rooms = [Bounds3 { min: [0.0, 0.0, 0.0], max: [8.0, 3.0, 6.0] }, Bounds3 { min: [10.0, 0.0, 0.0], max: [20.0, 4.0, 8.0] }];
        let r = probe_plan(&b, 5.0, &[], 1000, &rooms, 30.0).unwrap();
        assert_eq!(r.reflection.len(), 2);
        assert_eq!(r.reflection[1].center, [15.0, 2.0, 4.0]);
        assert_eq!(r.heights, vec![1.0, 3.0], "default heights");
        assert!(probe_plan(&Bounds3 { min: [0.0; 3], max: [0.0; 3] }, 5.0, &[], 100, &[], 30.0).is_err());
        assert!(probe_plan(&b, 0.1, &[], 100, &[], 30.0).is_err());
    }

    #[test]
    fn bake_settings_per_quality() {
        let d = bake_settings(BakeMode::Realtime, BakeQuality::Draft);
        assert_eq!(d["bakedGI"], false);
        assert_eq!(d["lightBakeType"], "Realtime");
        let h = bake_settings(BakeMode::Baked, BakeQuality::High);
        assert_eq!(h["bakedGI"], true);
        assert!(h["lightmapResolution"].as_f64().unwrap() > d["lightmapResolution"].as_f64().unwrap());
        assert!(h["indirectSampleCount"].as_u64().unwrap() > d["indirectSampleCount"].as_u64().unwrap());
    }

    #[test]
    fn light_audit_flags_budget_problems() {
        let l = |name: &str, kind: &str, mode: &str, shadows: &str, x: f32| LightInfo { name: name.into(), kind: kind.into(), mode: mode.into(), shadows: shadows.into(), position: [x, 1.0, 0.0], range: 10.0, intensity: 1.0 };
        let mut lights = vec![l("Sun", "Directional", "Mixed", "Soft", 0.0)];
        let ok = audit_lights(&lights, &LightBudget::default());
        assert!(ok.ok && ok.issues.is_empty(), "{:?}", ok.issues);
        for i in 0..10 {
            lights.push(l(&format!("Torch{i}"), "Point", "Realtime", if i < 5 { "Hard" } else { "None" }, i as f32));
        }
        lights.push(l("Baked", "Point", "Baked", "Soft", 1.0));
        let a = audit_lights(&lights, &LightBudget::default());
        assert_eq!((a.total, a.realtime, a.mixed, a.baked), (12, 10, 1, 1));
        assert_eq!(a.shadow_casters, 6, "baked lights don't count");
        assert!(!a.ok);
        assert!(!a.hotspots.is_empty(), "10 overlapping torches exceed 8");
        assert!(a.issues.iter().any(|i| i.contains("cast shadows")));
        lights.push(l("Sun2", "Directional", "Realtime", "None", 0.0));
        assert!(audit_lights(&lights, &LightBudget::default()).issues.iter().any(|i| i.contains("directional")));
    }
}
