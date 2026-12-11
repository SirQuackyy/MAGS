//! Terrain & environment builder: deterministic heightmaps (fBm / ridged / billow noise with
//! domain warp, island falloff, terraces, thermal + hydraulic erosion, flattened roads), biome
//! painting (height / slope / moisture → texture-layer weights) and Poisson-disk scattering of
//! trees, props and grass/detail meshes.
//!
//! A terrain is described by a [`TerrainSpec`] (`Design/terrain/<name>.toml`); [`generate`]
//! turns it into a [`TerrainOutput`] (heights 0..1, splat weights, scatter lists, stats,
//! performance notes). [`export_files`] writes the Unity-facing data the bridge's
//! `terrain_build` reads: a 16-bit little-endian RAW heightmap, layer-major u8 splat weights,
//! u8 detail density maps and the scatter JSON. Same spec + seed ⇒ the same terrain, byte for
//! byte.

pub mod erosion;
pub mod noise;
pub mod preview;
pub mod roads;
pub mod scatter;

use crate::levelgen::rng::Rng;
use anyhow::{bail, Context, Result};
use noise::{fractal, NoiseKind, Perlin};
use roads::{RoadLine, RoadSpec};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

/// Heightmap resolutions Unity accepts (2ⁿ + 1).
pub const RESOLUTIONS: [usize; 4] = [129, 257, 513, 1025];
pub const MAX_LAYERS: usize = 8;
pub const MAX_SCATTER_RULES: usize = 16;
pub const MAX_TREES: usize = 50_000;
pub const WARN_TREES: usize = 20_000;
/// Props are real GameObjects — keep scenes editable.
pub const MAX_PROPS: usize = 2_000;
pub const WARN_PROPS: usize = 500;
pub const WARN_DETAIL_INSTANCES: u64 = 400_000;
pub const MAX_DETAIL_PER_CELL: f32 = 8.0;
/// Where terrain specs and their exports live (project-relative).
pub const SPEC_DIR: &str = "Design/terrain";

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct NoiseSpec {
    pub kind: NoiseKind,
    pub octaves: u32,
    /// Base features across the terrain width.
    pub frequency: f32,
    pub lacunarity: f32,
    pub gain: f32,
    /// Domain-warp strength (0 = none, 1 = strong swirls).
    pub warp: f32,
    /// Height redistribution exponent (> 1 flattens valleys, sharpens peaks).
    pub exponent: f32,
    /// Lowest terrain level (0..1 of the max height).
    pub base: f32,
    /// Relief on top of `base` (0..1).
    pub amplitude: f32,
}

impl Default for NoiseSpec {
    fn default() -> Self {
        Self { kind: NoiseKind::Fbm, octaves: 6, frequency: 3.0, lacunarity: 2.0, gain: 0.5, warp: 0.25, exponent: 1.4, base: 0.05, amplitude: 0.6 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct IslandSpec {
    /// Radius of the full-height area (0..1 of the half-size).
    pub radius: f32,
    /// Width of the falloff to sea level (0..1 of the half-size).
    pub falloff: f32,
}

impl Default for IslandSpec {
    fn default() -> Self {
        Self { radius: 0.55, falloff: 0.35 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlateauSpec {
    pub levels: u32,
    /// 0 = no terracing, 1 = hard steps.
    pub strength: f32,
}

impl Default for PlateauSpec {
    fn default() -> Self {
        Self { levels: 6, strength: 0.5 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ErosionSpec {
    pub thermal_iterations: u32,
    /// Stable slope angle for thermal erosion (degrees).
    pub talus_deg: f32,
    pub hydraulic_droplets: u32,
    pub droplet_lifetime: u32,
}

impl Default for ErosionSpec {
    fn default() -> Self {
        Self { thermal_iterations: 20, talus_deg: 38.0, hydraulic_droplets: 30_000, droplet_lifetime: 30 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct LayerSpec {
    pub name: String,
    /// `Assets/…` diffuse texture (empty: the studio's CC0 search or a flat colour in Unity).
    pub texture: Option<String>,
    pub normal: Option<String>,
    /// Texture tile size in metres.
    pub tile: f32,
    /// Preview colour `#RRGGBB` (and the fallback colour in Unity).
    pub color: String,
}

impl Default for LayerSpec {
    fn default() -> Self {
        Self { name: "Grass".into(), texture: None, normal: None, tile: 8.0, color: "#5E8C3A".into() }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct BiomeRule {
    /// Layer name this rule paints.
    pub layer: String,
    /// Normalised height range 0..1.
    pub height: [f32; 2],
    /// Slope range in degrees.
    pub slope: [f32; 2],
    /// Moisture range 0..1.
    pub moisture: [f32; 2],
    pub weight: f32,
    /// Edge softness 0..1 (0 = hard borders).
    pub blend: f32,
}

impl Default for BiomeRule {
    fn default() -> Self {
        Self { layer: "Grass".into(), height: [0.0, 1.0], slope: [0.0, 90.0], moisture: [0.0, 1.0], weight: 1.0, blend: 0.5 }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ScatterKind {
    /// Terrain tree instances (prefab with LODs; billboards far away).
    #[default]
    Tree,
    /// Individual GameObjects (rocks, ruins, crates) — capped at [`MAX_PROPS`].
    Prop,
    /// Grass / small detail meshes painted as a density map.
    Detail,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScatterRule {
    pub name: String,
    pub kind: ScatterKind,
    /// `Assets/….prefab` (trees, props, mesh details).
    pub prefab: Option<String>,
    /// `Assets/…` grass texture (detail billboards).
    pub texture: Option<String>,
    /// Minimum distance between instances (metres; detail: ignored).
    pub min_distance: f32,
    /// 0..1: fraction of candidate spots that get an instance (detail: density per cell).
    pub density: f32,
    /// Allowed normalised height range.
    pub height: [f32; 2],
    pub slope_max: f32,
    /// Only on these layers (empty = anywhere).
    pub layers: Vec<String>,
    /// Minimum weight of those layers at the spot.
    pub min_layer_weight: f32,
    /// Keep this far from road edges (metres).
    pub road_clearance: f32,
    pub above_water: bool,
    pub scale: [f32; 2],
    pub max_count: usize,
    pub align_to_normal: bool,
}

impl Default for ScatterRule {
    fn default() -> Self {
        Self {
            name: "Trees".into(),
            kind: ScatterKind::Tree,
            prefab: None,
            texture: None,
            min_distance: 6.0,
            density: 0.6,
            height: [0.0, 1.0],
            slope_max: 30.0,
            layers: vec![],
            min_layer_weight: 0.4,
            road_clearance: 2.0,
            above_water: true,
            scale: [0.8, 1.2],
            max_count: 10_000,
            align_to_normal: false,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Exclusion {
    /// Normalised `[x, z]`.
    pub center: [f32; 2],
    /// Metres.
    pub radius: f32,
}

impl Default for Exclusion {
    fn default() -> Self {
        Self { center: [0.5, 0.5], radius: 10.0 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TerrainSpec {
    pub name: String,
    pub description: String,
    pub seed: u64,
    /// Heightmap resolution: 129, 257, 513 or 1025.
    pub resolution: usize,
    /// `[width (x), max height (y), length (z)]` in metres.
    pub size: [f32; 3],
    pub noise: NoiseSpec,
    pub island: Option<IslandSpec>,
    pub plateaus: Option<PlateauSpec>,
    pub erosion: ErosionSpec,
    /// Sea / lake level (0..1 normalised height). Below it: wetter, no trees by default.
    pub water_level: f32,
    pub roads: Vec<RoadSpec>,
    pub layers: Vec<LayerSpec>,
    pub biomes: Vec<BiomeRule>,
    pub scatter: Vec<ScatterRule>,
    pub exclusions: Vec<Exclusion>,
}

impl Default for TerrainSpec {
    fn default() -> Self {
        preset("rolling-hills").expect("built-in preset")
    }
}

fn layer(name: &str, color: &str, tile: f32) -> LayerSpec {
    LayerSpec { name: name.into(), texture: None, normal: None, tile, color: color.into() }
}

fn biome(layer: &str, height: [f32; 2], slope: [f32; 2], moisture: [f32; 2], weight: f32) -> BiomeRule {
    BiomeRule { layer: layer.into(), height, slope, moisture, weight, blend: 0.5 }
}

/// Built-in starting points (`rolling-hills`, `mountains`, `island`, `canyon`).
pub const PRESETS: [(&str, &str); 4] = [
    ("rolling-hills", "Rolling hills"),
    ("mountains", "Mountains"),
    ("island", "Island"),
    ("canyon", "Canyon"),
];

pub fn preset(id: &str) -> Option<TerrainSpec> {
    let base_layers = vec![layer("Grass", "#5E8C3A", 8.0), layer("Dirt", "#8A6A45", 6.0), layer("Rock", "#7D7A75", 10.0), layer("Sand", "#D8C690", 6.0)];
    let base_biomes = vec![
        biome("Grass", [0.0, 0.75], [0.0, 28.0], [0.25, 1.0], 1.0),
        biome("Dirt", [0.0, 0.8], [0.0, 32.0], [0.0, 0.3], 0.8),
        biome("Rock", [0.0, 1.0], [30.0, 90.0], [0.0, 1.0], 1.2),
        biome("Rock", [0.78, 1.0], [0.0, 90.0], [0.0, 1.0], 0.9),
        biome("Sand", [0.0, 0.08], [0.0, 25.0], [0.0, 1.0], 1.5),
    ];
    let trees = ScatterRule { name: "Trees".into(), layers: vec!["Grass".into()], ..Default::default() };
    let rocks = ScatterRule { name: "Rocks".into(), kind: ScatterKind::Prop, min_distance: 14.0, density: 0.25, slope_max: 40.0, max_count: 400, scale: [0.6, 1.6], align_to_normal: true, ..Default::default() };
    let grass = ScatterRule { name: "Grass".into(), kind: ScatterKind::Detail, density: 0.5, slope_max: 25.0, layers: vec!["Grass".into()], ..Default::default() };
    let mut s = TerrainSpec {
        name: "Meadow".into(),
        description: "Rolling green hills with dirt patches, rocky slopes and a path.".into(),
        seed: 1,
        resolution: 513,
        size: [500.0, 60.0, 500.0],
        noise: NoiseSpec::default(),
        island: None,
        plateaus: None,
        erosion: ErosionSpec::default(),
        water_level: 0.06,
        roads: vec![RoadSpec { points: vec![[0.05, 0.3], [0.35, 0.45], [0.6, 0.4], [0.95, 0.65]], width: 5.0, falloff: 7.0, layer: Some("Dirt".into()) }],
        layers: base_layers,
        biomes: base_biomes,
        scatter: vec![trees, rocks, grass],
        exclusions: vec![],
    };
    match id {
        "rolling-hills" => {}
        "mountains" => {
            s.name = "Mountains".into();
            s.description = "Ridged peaks with eroded gullies, scree slopes and pine valleys.".into();
            s.size = [1000.0, 300.0, 1000.0];
            s.noise = NoiseSpec { kind: NoiseKind::Ridged, octaves: 7, frequency: 2.5, warp: 0.35, exponent: 1.8, base: 0.02, amplitude: 0.95, ..Default::default() };
            s.erosion = ErosionSpec { thermal_iterations: 30, talus_deg: 34.0, hydraulic_droplets: 80_000, droplet_lifetime: 40 };
            s.roads.clear();
            s.water_level = 0.0;
            s.scatter[0].height = [0.0, 0.55];
            s.scatter[0].min_distance = 7.0;
        }
        "island" => {
            s.name = "Island".into();
            s.description = "A hilly island with beaches, falling to the sea at the edges.".into();
            s.island = Some(IslandSpec::default());
            s.noise.base = 0.0;
            s.noise.amplitude = 0.75;
            s.water_level = 0.12;
            s.roads.clear();
            s.biomes.push(biome("Sand", [0.0, 0.16], [0.0, 20.0], [0.0, 1.0], 2.0));
        }
        "canyon" => {
            s.name = "Canyon".into();
            s.description = "Terraced mesas cut by dry canyons; dusty, sparse vegetation.".into();
            s.size = [800.0, 150.0, 800.0];
            s.noise = NoiseSpec { kind: NoiseKind::Billow, octaves: 5, frequency: 2.0, warp: 0.5, exponent: 1.1, base: 0.0, amplitude: 0.9, ..Default::default() };
            s.plateaus = Some(PlateauSpec { levels: 5, strength: 0.75 });
            s.erosion = ErosionSpec { thermal_iterations: 15, talus_deg: 45.0, hydraulic_droplets: 40_000, droplet_lifetime: 30 };
            s.water_level = 0.0;
            s.layers[0] = layer("Grass", "#8E8C4A", 8.0);
            s.layers[1] = layer("Dirt", "#B9774A", 6.0);
            s.layers[2] = layer("Rock", "#A2593A", 12.0);
            s.biomes = vec![biome("Dirt", [0.0, 1.0], [0.0, 25.0], [0.0, 1.0], 1.0), biome("Grass", [0.0, 0.4], [0.0, 15.0], [0.55, 1.0], 0.7), biome("Rock", [0.0, 1.0], [25.0, 90.0], [0.0, 1.0], 1.4), biome("Sand", [0.0, 0.1], [0.0, 20.0], [0.0, 1.0], 1.0)];
            s.scatter[0].density = 0.15;
            s.scatter[0].min_distance = 14.0;
            s.roads[0].layer = Some("Sand".into());
        }
        _ => return None,
    }
    Some(s)
}

// ------------------------------------------------------------------ validation

fn range(name: &str, v: f32, lo: f32, hi: f32) -> Result<()> {
    if !v.is_finite() || v < lo || v > hi {
        bail!("{name} must be between {lo} and {hi} (got {v})");
    }
    Ok(())
}

fn span(name: &str, r: [f32; 2], lo: f32, hi: f32) -> Result<()> {
    range(&format!("{name}[0]"), r[0], lo, hi)?;
    range(&format!("{name}[1]"), r[1], lo, hi)?;
    if r[0] > r[1] {
        bail!("{name}: min ({}) is above max ({})", r[0], r[1]);
    }
    Ok(())
}

fn asset_path(name: &str, p: &Option<String>, exts: &[&str]) -> Result<()> {
    if let Some(p) = p.as_deref().filter(|p| !p.is_empty()) {
        let lower = p.to_ascii_lowercase();
        if !p.starts_with("Assets/") || p.contains("..") || p.contains('\\') || !exts.iter().any(|e| lower.ends_with(e)) {
            bail!("{name} must be an Assets/… path ending in {exts:?} (got `{p}`)");
        }
    }
    Ok(())
}

const TEXTURE_EXTS: [&str; 6] = [".png", ".jpg", ".jpeg", ".tga", ".exr", ".psd"];

impl TerrainSpec {
    pub fn validate(&self) -> Result<()> {
        if crate::shader::file_stem(&self.name).is_empty() {
            bail!("name is required (letters/digits)");
        }
        if !RESOLUTIONS.contains(&self.resolution) {
            bail!("resolution must be one of {RESOLUTIONS:?} (got {})", self.resolution);
        }
        range("size[0] (width)", self.size[0], 16.0, 8192.0)?;
        range("size[1] (max height)", self.size[1], 1.0, 4000.0)?;
        range("size[2] (length)", self.size[2], 16.0, 8192.0)?;
        let n = &self.noise;
        if !(1..=10).contains(&n.octaves) {
            bail!("noise.octaves must be 1..10");
        }
        range("noise.frequency", n.frequency, 0.1, 64.0)?;
        range("noise.lacunarity", n.lacunarity, 1.0, 4.0)?;
        range("noise.gain", n.gain, 0.0, 1.0)?;
        range("noise.warp", n.warp, 0.0, 2.0)?;
        range("noise.exponent", n.exponent, 0.2, 5.0)?;
        range("noise.base", n.base, 0.0, 1.0)?;
        range("noise.amplitude", n.amplitude, 0.0, 1.0)?;
        if let Some(i) = &self.island {
            range("island.radius", i.radius, 0.05, 1.0)?;
            range("island.falloff", i.falloff, 0.01, 1.0)?;
        }
        if let Some(p) = &self.plateaus {
            if !(2..=32).contains(&p.levels) {
                bail!("plateaus.levels must be 2..32");
            }
            range("plateaus.strength", p.strength, 0.0, 1.0)?;
        }
        let e = &self.erosion;
        if e.thermal_iterations > erosion::MAX_THERMAL_ITERATIONS {
            bail!("erosion.thermal_iterations must be ≤ {}", erosion::MAX_THERMAL_ITERATIONS);
        }
        range("erosion.talus_deg", e.talus_deg, 5.0, 85.0)?;
        if e.hydraulic_droplets > erosion::MAX_DROPLETS {
            bail!("erosion.hydraulic_droplets must be ≤ {}", erosion::MAX_DROPLETS);
        }
        if e.droplet_lifetime == 0 || e.droplet_lifetime > erosion::MAX_LIFETIME {
            bail!("erosion.droplet_lifetime must be 1..{}", erosion::MAX_LIFETIME);
        }
        range("water_level", self.water_level, 0.0, 1.0)?;
        if self.layers.is_empty() || self.layers.len() > MAX_LAYERS {
            bail!("1..{MAX_LAYERS} layers are required");
        }
        let mut names = std::collections::HashSet::new();
        for l in &self.layers {
            if l.name.trim().is_empty() || !names.insert(l.name.as_str()) {
                bail!("layer names must be unique and non-empty (`{}`)", l.name);
            }
            range(&format!("layer {} tile", l.name), l.tile, 0.1, 1000.0)?;
            parse_hex(&l.color).with_context(|| format!("layer {} color", l.name))?;
            asset_path(&format!("layer {} texture", l.name), &l.texture, &TEXTURE_EXTS)?;
            asset_path(&format!("layer {} normal", l.name), &l.normal, &TEXTURE_EXTS)?;
        }
        if self.biomes.is_empty() {
            bail!("at least one biome rule is required");
        }
        for b in &self.biomes {
            if !names.contains(b.layer.as_str()) {
                bail!("biome rule paints unknown layer `{}`", b.layer);
            }
            span("biome height", b.height, 0.0, 1.0)?;
            span("biome slope", b.slope, 0.0, 90.0)?;
            span("biome moisture", b.moisture, 0.0, 1.0)?;
            range("biome weight", b.weight, 0.0, 10.0)?;
            range("biome blend", b.blend, 0.0, 1.0)?;
        }
        if self.roads.len() > 8 {
            bail!("at most 8 roads");
        }
        for r in &self.roads {
            if r.points.len() < 2 || r.points.len() > 64 {
                bail!("a road needs 2..64 points");
            }
            for p in &r.points {
                span("road point", [p[0].min(p[1]), p[0].max(p[1])], 0.0, 1.0)?;
            }
            range("road width", r.width, 0.5, 100.0)?;
            range("road falloff", r.falloff, 0.0, 200.0)?;
            if let Some(l) = r.layer.as_deref() {
                if !names.contains(l) {
                    bail!("road paints unknown layer `{l}`");
                }
            }
        }
        if self.scatter.len() > MAX_SCATTER_RULES {
            bail!("at most {MAX_SCATTER_RULES} scatter rules");
        }
        for s in &self.scatter {
            if s.name.trim().is_empty() {
                bail!("scatter rules need a name");
            }
            if s.kind != ScatterKind::Detail {
                range(&format!("scatter {} min_distance", s.name), s.min_distance, 0.2, 500.0)?;
            }
            range(&format!("scatter {} density", s.name), s.density, 0.0, 1.0)?;
            span(&format!("scatter {} height", s.name), s.height, 0.0, 1.0)?;
            range(&format!("scatter {} slope_max", s.name), s.slope_max, 0.0, 90.0)?;
            span(&format!("scatter {} scale", s.name), s.scale, 0.01, 100.0)?;
            range(&format!("scatter {} min_layer_weight", s.name), s.min_layer_weight, 0.0, 1.0)?;
            range(&format!("scatter {} road_clearance", s.name), s.road_clearance, 0.0, 500.0)?;
            for l in &s.layers {
                if !names.contains(l.as_str()) {
                    bail!("scatter {} uses unknown layer `{l}`", s.name);
                }
            }
            asset_path(&format!("scatter {} prefab", s.name), &s.prefab, &[".prefab", ".fbx", ".obj", ".glb", ".gltf"])?;
            asset_path(&format!("scatter {} texture", s.name), &s.texture, &TEXTURE_EXTS)?;
        }
        for x in &self.exclusions {
            span("exclusion center", [x.center[0].min(x.center[1]), x.center[0].max(x.center[1])], 0.0, 1.0)?;
            range("exclusion radius", x.radius, 0.0, 10_000.0)?;
        }
        Ok(())
    }

    /// File stem for assets and exports.
    pub fn stem(&self) -> String {
        crate::shader::file_stem(&self.name)
    }

    /// Splat (alphamap) resolution: the heightmap resolution − 1 (a power of two).
    pub fn alpha_res(&self) -> usize {
        (self.resolution - 1).clamp(16, 1024)
    }

    /// Detail density map resolution.
    pub fn detail_res(&self) -> usize {
        (self.resolution - 1).clamp(32, 512)
    }

    pub fn load(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
        let spec: Self = toml::from_str(&text).with_context(|| format!("{} is not a valid terrain spec", path.display()))?;
        spec.validate()?;
        Ok(spec)
    }

    pub fn to_toml(&self) -> Result<String> {
        Ok(toml::to_string_pretty(self)?)
    }
}

pub fn parse_hex(s: &str) -> Result<[f32; 3]> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("`{s}` is not a #RRGGBB colour");
    }
    let v = u32::from_str_radix(h, 16)?;
    Ok([((v >> 16) & 255) as f32 / 255.0, ((v >> 8) & 255) as f32 / 255.0, (v & 255) as f32 / 255.0])
}

// ------------------------------------------------------------------ generation

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScatterOut {
    pub name: String,
    pub kind: ScatterKind,
    pub prefab: Option<String>,
    pub texture: Option<String>,
    /// Trees / props: `[x, z (0..1), scale, yaw degrees]`.
    pub points: Vec<[f32; 4]>,
    /// Details: instances per cell (`detail_res²`, row-major z rows).
    #[serde(skip)]
    pub detail: Vec<u8>,
    pub count: u64,
    pub capped: bool,
    pub align_to_normal: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TerrainStats {
    pub min_m: f32,
    pub max_m: f32,
    pub mean_m: f32,
    pub steepest_deg: f32,
    pub mean_slope_deg: f32,
    pub under_water_pct: f32,
    /// Share of the splat map per layer (percent).
    pub layer_coverage: Vec<(String, f32)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum NoteLevel {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct PerfNote {
    pub level: NoteLevel,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct TerrainOutput {
    pub resolution: usize,
    pub size: [f32; 3],
    pub water_level: f32,
    /// `resolution²` heights 0..1, row-major, row 0 = z 0 (south edge).
    pub heights: Vec<f32>,
    pub moisture: Vec<f32>,
    /// Slope in degrees per heightmap sample.
    pub slope: Vec<f32>,
    pub alpha_res: usize,
    /// Per layer `alpha_res²` weights; every texel sums to 1.
    pub splat: Vec<Vec<f32>>,
    pub layer_names: Vec<String>,
    pub layer_colors: Vec<[f32; 3]>,
    pub detail_res: usize,
    pub scatter: Vec<ScatterOut>,
    pub roads: Vec<RoadLine>,
    pub stats: TerrainStats,
    pub notes: Vec<PerfNote>,
}

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    if e1 <= e0 {
        return if x >= e1 { 1.0 } else { 0.0 };
    }
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// Soft membership of `v` in `[lo, hi]` with `soft` ramps outside the range.
fn membership(v: f32, lo: f32, hi: f32, soft: f32) -> f32 {
    if soft <= 0.0 {
        return if v >= lo && v <= hi { 1.0 } else { 0.0 };
    }
    smoothstep(lo - soft, lo, v) * (1.0 - smoothstep(hi, hi + soft, v))
}

/// Bilinear sample of a `res × res` grid at normalised (u, v).
pub fn sample(grid: &[f32], res: usize, u: f32, v: f32) -> f32 {
    let x = u.clamp(0.0, 1.0) * (res - 1) as f32;
    let z = v.clamp(0.0, 1.0) * (res - 1) as f32;
    let (ix, iz) = ((x.floor() as usize).min(res - 2), (z.floor() as usize).min(res - 2));
    let (fx, fz) = (x - ix as f32, z - iz as f32);
    let i = iz * res + ix;
    let a = grid[i] * (1.0 - fx) + grid[i + 1] * fx;
    let b = grid[i + res] * (1.0 - fx) + grid[i + res + 1] * fx;
    a * (1.0 - fz) + b * fz
}

fn heightfield(spec: &TerrainSpec) -> Vec<f32> {
    let res = spec.resolution;
    let n = &spec.noise;
    let p = Perlin::new(spec.seed);
    let warp_p = Perlin::new(spec.seed.wrapping_add(0xA5A5));
    let mut h = vec![0.0f32; res * res];
    for z in 0..res {
        for x in 0..res {
            let (u, v) = (x as f32 / (res - 1) as f32, z as f32 / (res - 1) as f32);
            let (mut px, mut pz) = (u * n.frequency, v * n.frequency);
            if n.warp > 0.0 {
                let wx = fractal(&warp_p, NoiseKind::Fbm, px * 0.5 + 5.2, pz * 0.5 + 1.3, 3, 2.0, 0.5) - 0.5;
                let wz = fractal(&warp_p, NoiseKind::Fbm, px * 0.5 + 9.7, pz * 0.5 + 2.8, 3, 2.0, 0.5) - 0.5;
                px += wx * n.warp * 4.0;
                pz += wz * n.warp * 4.0;
            }
            let f = fractal(&p, n.kind, px, pz, n.octaves, n.lacunarity, n.gain);
            let mut val = n.base + n.amplitude * f.powf(n.exponent);
            if let Some(isl) = &spec.island {
                let d = (((u - 0.5) * 2.0).powi(2) + ((v - 0.5) * 2.0).powi(2)).sqrt();
                val *= 1.0 - smoothstep(isl.radius, isl.radius + isl.falloff, d);
            }
            if let Some(pl) = &spec.plateaus {
                let lv = pl.levels as f32;
                let stepped = (val * lv).floor() / lv + smoothstep(0.85, 1.0, (val * lv).fract()) / lv;
                val += (stepped - val) * pl.strength;
            }
            h[z * res + x] = val.clamp(0.0, 1.0);
        }
    }
    h
}

fn moisture_map(spec: &TerrainSpec, heights: &[f32]) -> Vec<f32> {
    let res = spec.resolution;
    let p = Perlin::new(spec.seed.wrapping_add(0x51F1));
    let water = spec.water_level;
    (0..res * res)
        .map(|i| {
            let (u, v) = ((i % res) as f32 / (res - 1) as f32, (i / res) as f32 / (res - 1) as f32);
            let n = fractal(&p, NoiseKind::Fbm, u * 3.0 + 11.0, v * 3.0 + 7.0, 4, 2.0, 0.5);
            let low = 1.0 - smoothstep(water, water + 0.3, heights[i]);
            (0.6 * n + 0.4 * low).clamp(0.0, 1.0)
        })
        .collect()
}

fn slope_map(h: &[f32], res: usize, size: [f32; 3]) -> Vec<f32> {
    let cx = size[0] / (res - 1) as f32;
    let cz = size[2] / (res - 1) as f32;
    let mut s = vec![0.0f32; res * res];
    for z in 0..res {
        for x in 0..res {
            let (x0, x1) = (x.saturating_sub(1), (x + 1).min(res - 1));
            let (z0, z1) = (z.saturating_sub(1), (z + 1).min(res - 1));
            let dx = (h[z * res + x1] - h[z * res + x0]) * size[1] / ((x1 - x0).max(1) as f32 * cx);
            let dz = (h[z1 * res + x] - h[z0 * res + x]) * size[1] / ((z1 - z0).max(1) as f32 * cz);
            s[z * res + x] = (dx * dx + dz * dz).sqrt().atan().to_degrees();
        }
    }
    s
}

/// Biome weights for one spot, normalised so they sum to 1 (fallback: first layer).
pub fn biome_weights(spec: &TerrainSpec, height: f32, slope: f32, moisture: f32, out: &mut [f32]) {
    out.iter_mut().for_each(|w| *w = 0.0);
    for b in &spec.biomes {
        let Some(li) = spec.layers.iter().position(|l| l.name == b.layer) else { continue };
        let m = membership(height, b.height[0], b.height[1], 0.08 * b.blend) * membership(slope, b.slope[0], b.slope[1], 8.0 * b.blend) * membership(moisture, b.moisture[0], b.moisture[1], 0.15 * b.blend);
        out[li] += m * b.weight;
    }
    normalize(out);
}

fn normalize(w: &mut [f32]) {
    let sum: f32 = w.iter().sum();
    if sum <= 1e-6 || !sum.is_finite() {
        w.iter_mut().for_each(|v| *v = 0.0);
        if let Some(first) = w.first_mut() {
            *first = 1.0;
        }
    } else {
        w.iter_mut().for_each(|v| *v /= sum);
    }
}

/// Generate a terrain from a validated spec (CPU-bound: run it off the UI thread).
pub fn generate(spec: &TerrainSpec) -> Result<TerrainOutput> {
    spec.validate()?;
    let res = spec.resolution;
    let size = spec.size;
    let mut heights = heightfield(spec);
    let cell = size[0].min(size[2]) / (res - 1) as f32;
    if spec.erosion.thermal_iterations > 0 {
        let talus = erosion::talus_from_degrees(spec.erosion.talus_deg, cell, size[1]);
        erosion::thermal(&mut heights, res, spec.erosion.thermal_iterations, talus, 0.5);
    }
    if spec.erosion.hydraulic_droplets > 0 {
        // droplet count is specified for a 513² map; scale with the area so presets look the same
        let scale = (res * res) as f64 / (513.0 * 513.0);
        let droplets = ((spec.erosion.hydraulic_droplets as f64 * scale).round() as u32).min(erosion::MAX_DROPLETS);
        let p = erosion::HydraulicParams { droplets, lifetime: spec.erosion.droplet_lifetime, ..Default::default() };
        erosion::hydraulic(&mut heights, res, &p, spec.seed);
    }
    let roads = roads::apply(&mut heights, res, size[0], size[2], &spec.roads);
    heights.iter_mut().for_each(|h| *h = h.clamp(0.0, 1.0));
    let moisture = moisture_map(spec, &heights);
    let slope = slope_map(&heights, res, size);

    // ---- splat
    let ar = spec.alpha_res();
    let nl = spec.layers.len();
    let mut splat = vec![vec![0.0f32; ar * ar]; nl];
    let mut w = vec![0.0f32; nl];
    for z in 0..ar {
        for x in 0..ar {
            let (u, v) = ((x as f32 + 0.5) / ar as f32, (z as f32 + 0.5) / ar as f32);
            let (hh, ss, mm) = (sample(&heights, res, u, v), sample(&slope, res, u, v), sample(&moisture, res, u, v));
            biome_weights(spec, hh, ss, mm, &mut w);
            // road paint
            let p = [u * size[0], v * size[2]];
            for r in &roads {
                if let Some(li) = r.layer.as_deref().and_then(|l| spec.layers.iter().position(|x| x.name == l)) {
                    let d = r.distance(p);
                    let half = r.width * 0.5;
                    let k = 1.0 - smoothstep(half * 0.8, half + 1.5, d);
                    if k > 0.0 {
                        w.iter_mut().for_each(|v| *v *= 1.0 - k);
                        w[li] += k;
                    }
                }
            }
            normalize(&mut w);
            for l in 0..nl {
                splat[l][z * ar + x] = w[l];
            }
        }
    }

    // ---- scatter
    let mut scatter = vec![];
    let mut notes = vec![];
    for (ri, rule) in spec.scatter.iter().enumerate() {
        let seed = spec.seed.wrapping_mul(0x100_0000_01B3).wrapping_add(ri as u64 * 7919 + 1);
        let layer_idx: Vec<usize> = rule.layers.iter().filter_map(|l| spec.layers.iter().position(|x| x.name == *l)).collect();
        let ok_at = |u: f32, v: f32| -> bool {
            let hh = sample(&heights, res, u, v);
            if hh < rule.height[0] || hh > rule.height[1] {
                return false;
            }
            if rule.above_water && hh < spec.water_level {
                return false;
            }
            if sample(&slope, res, u, v) > rule.slope_max {
                return false;
            }
            if !layer_idx.is_empty() {
                let (ax, az) = (((u * ar as f32) as usize).min(ar - 1), ((v * ar as f32) as usize).min(ar - 1));
                let lw: f32 = layer_idx.iter().map(|&l| splat[l][az * ar + ax]).sum();
                if lw < rule.min_layer_weight {
                    return false;
                }
            }
            let p = [u * size[0], v * size[2]];
            if roads.iter().any(|r| r.distance(p) < r.width * 0.5 + rule.road_clearance) {
                return false;
            }
            !spec.exclusions.iter().any(|x| ((p[0] - x.center[0] * size[0]).powi(2) + (p[1] - x.center[1] * size[2]).powi(2)).sqrt() < x.radius)
        };
        let mut out = ScatterOut {
            name: rule.name.clone(),
            kind: rule.kind,
            prefab: rule.prefab.clone(),
            texture: rule.texture.clone(),
            points: vec![],
            detail: vec![],
            count: 0,
            capped: false,
            align_to_normal: rule.align_to_normal,
        };
        let mut rng = Rng::new(seed);
        match rule.kind {
            ScatterKind::Detail => {
                let dr = spec.detail_res();
                let mut map = vec![0u8; dr * dr];
                let mut total = 0u64;
                for z in 0..dr {
                    for x in 0..dr {
                        let (u, v) = ((x as f32 + 0.5) / dr as f32, (z as f32 + 0.5) / dr as f32);
                        if !ok_at(u, v) {
                            continue;
                        }
                        let c = (rule.density * MAX_DETAIL_PER_CELL * (0.6 + 0.8 * rng.f32())).round().clamp(0.0, 16.0) as u8;
                        map[z * dr + x] = c;
                        total += c as u64;
                    }
                }
                out.detail = map;
                out.count = total;
            }
            ScatterKind::Tree | ScatterKind::Prop => {
                let cap = rule.max_count.min(if rule.kind == ScatterKind::Tree { MAX_TREES } else { MAX_PROPS });
                // never ask for more candidates than the area can hold at min_distance
                let r = rule.min_distance.max(size[0].max(size[2]) / 2000.0);
                let candidates = scatter::poisson_disk(size[0], size[2], r, seed, 400_000);
                for c in candidates {
                    let (u, v) = (c[0] / size[0], c[1] / size[2]);
                    if !ok_at(u, v) || !rng.chance(rule.density) {
                        continue;
                    }
                    if out.points.len() >= cap {
                        out.capped = true;
                        break;
                    }
                    let s = rule.scale[0] + (rule.scale[1] - rule.scale[0]) * rng.f32();
                    let yaw = rng.f32() * 360.0;
                    out.points.push([u, v, s, yaw]);
                }
                out.count = out.points.len() as u64;
                if out.capped {
                    notes.push(PerfNote { level: NoteLevel::Warn, message: format!("{}: capped at {cap} instances", rule.name) });
                }
            }
        }
        scatter.push(out);
    }

    // ---- stats
    let (mut mn, mut mx, mut sum) = (f32::MAX, f32::MIN, 0.0f64);
    for h in &heights {
        mn = mn.min(*h);
        mx = mx.max(*h);
        sum += *h as f64;
    }
    let mean = (sum / heights.len() as f64) as f32;
    let steepest = slope.iter().cloned().fold(0.0, f32::max);
    let mean_slope = (slope.iter().map(|s| *s as f64).sum::<f64>() / slope.len() as f64) as f32;
    let under = heights.iter().filter(|h| **h < spec.water_level).count() as f32 / heights.len() as f32 * 100.0;
    let layer_coverage = spec.layers.iter().enumerate().map(|(i, l)| (l.name.clone(), splat[i].iter().sum::<f32>() / (ar * ar) as f32 * 100.0)).collect();
    let stats = TerrainStats { min_m: mn * size[1], max_m: mx * size[1], mean_m: mean * size[1], steepest_deg: steepest, mean_slope_deg: mean_slope, under_water_pct: under, layer_coverage };
    let mut out = TerrainOutput {
        resolution: res,
        size,
        water_level: spec.water_level,
        heights,
        moisture,
        slope,
        alpha_res: ar,
        splat,
        layer_names: spec.layers.iter().map(|l| l.name.clone()).collect(),
        layer_colors: spec.layers.iter().map(|l| parse_hex(&l.color).unwrap_or([0.5, 0.5, 0.5])).collect(),
        detail_res: spec.detail_res(),
        scatter,
        roads,
        stats,
        notes,
    };
    let perf = perf_check(spec, &out);
    out.notes.extend(perf);
    Ok(out)
}

/// Instance-count / draw-distance sanity checks (shown before building in Unity).
pub fn perf_check(spec: &TerrainSpec, out: &TerrainOutput) -> Vec<PerfNote> {
    let mut v = vec![];
    let trees: u64 = out.scatter.iter().filter(|s| s.kind == ScatterKind::Tree).map(|s| s.count).sum();
    let props: u64 = out.scatter.iter().filter(|s| s.kind == ScatterKind::Prop).map(|s| s.count).sum();
    let details: u64 = out.scatter.iter().filter(|s| s.kind == ScatterKind::Detail).map(|s| s.count).sum();
    if trees as usize > WARN_TREES {
        v.push(PerfNote { level: NoteLevel::Warn, message: format!("{trees} trees: give every tree prefab a LODGroup and keep the billboard distance ≤ 150 m (or raise min_distance)") });
    }
    if props as usize > MAX_PROPS {
        v.push(PerfNote { level: NoteLevel::Error, message: format!("{props} props exceed the {MAX_PROPS} GameObject cap — lower density or use kind = \"tree\" for repeated meshes") });
    } else if props as usize > WARN_PROPS {
        v.push(PerfNote { level: NoteLevel::Warn, message: format!("{props} prop GameObjects: enable GPU instancing on their materials and mark them static") });
    }
    if details > WARN_DETAIL_INSTANCES {
        v.push(PerfNote { level: NoteLevel::Warn, message: format!("~{details} detail instances: keep the detail distance ≤ 80 m and density ≤ 0.6") });
    }
    let cell = spec.size[0].max(spec.size[2]) / (spec.resolution - 1) as f32;
    if cell < 0.4 {
        v.push(PerfNote { level: NoteLevel::Info, message: format!("{:.2} m per heightmap sample is finer than needed — a lower resolution saves memory", cell) });
    }
    if cell > 4.0 {
        v.push(PerfNote { level: NoteLevel::Info, message: format!("{:.1} m per heightmap sample: small features and roads will look blocky — raise the resolution", cell) });
    }
    for s in &spec.scatter {
        if s.prefab.is_none() && s.texture.is_none() {
            v.push(PerfNote { level: NoteLevel::Info, message: format!("{}: no prefab/texture yet — the preview shows positions; set one before building", s.name) });
        }
    }
    v.push(PerfNote { level: NoteLevel::Info, message: format!("instances: {trees} trees, {props} props, ~{details} details") });
    v
}

// ------------------------------------------------------------------ export

/// 16-bit little-endian RAW (Unity "Windows" byte order), row 0 = z 0.
pub fn export_r16(heights: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(heights.len() * 2);
    for h in heights {
        out.extend_from_slice(&((h.clamp(0.0, 1.0) * 65535.0).round() as u16).to_le_bytes());
    }
    out
}

pub fn import_r16(bytes: &[u8], res: usize) -> Result<Vec<f32>> {
    if bytes.len() != res * res * 2 {
        bail!("RAW heightmap is {} bytes, expected {} for {res}²", bytes.len(), res * res * 2);
    }
    Ok(bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c) as f32 / 65535.0).collect())
}

/// Layer-major u8 weights (`alpha_res²` bytes per layer).
pub fn export_splat(splat: &[Vec<f32>]) -> Vec<u8> {
    splat.iter().flat_map(|l| l.iter().map(|w| (w.clamp(0.0, 1.0) * 255.0).round() as u8)).collect()
}

/// Project-relative files for one terrain: `(path, bytes)`.
pub fn export_files(spec: &TerrainSpec, out: &TerrainOutput) -> Result<Vec<(String, Vec<u8>)>> {
    let stem = spec.stem();
    let dir = format!("{SPEC_DIR}/{stem}");
    let mut files = vec![
        (format!("{SPEC_DIR}/{stem}.toml"), spec.to_toml()?.into_bytes()),
        (format!("{dir}/heights.r16"), export_r16(&out.heights)),
        (format!("{dir}/splat.bin"), export_splat(&out.splat)),
    ];
    for (i, s) in out.scatter.iter().enumerate() {
        if s.kind == ScatterKind::Detail {
            files.push((format!("{dir}/detail_{i}.bin"), s.detail.clone()));
        }
    }
    files.push((format!("{dir}/scatter.json"), serde_json::to_vec_pretty(&out.scatter)?));
    Ok(files)
}

/// Arguments for the bridge's `terrain_build` (after [`export_files`] were written).
pub fn build_args(spec: &TerrainSpec, out: &TerrainOutput, scene_path: Option<&str>) -> Value {
    let stem = spec.stem();
    let dir = format!("{SPEC_DIR}/{stem}");
    let layers: Vec<Value> = spec
        .layers
        .iter()
        .zip(&out.layer_colors)
        .map(|(l, c)| json!({ "name": l.name, "diffuse": l.texture, "normal": l.normal, "tileSize": l.tile, "color": [c[0], c[1], c[2], 1.0] }))
        .collect();
    let mut trees = vec![];
    let mut props = vec![];
    let mut details = vec![];
    for (i, s) in out.scatter.iter().enumerate() {
        match s.kind {
            ScatterKind::Tree => trees.push(json!({ "name": s.name, "prefab": s.prefab, "instances": s.points })),
            ScatterKind::Prop => props.push(json!({ "name": s.name, "prefab": s.prefab, "instances": s.points, "alignToNormal": s.align_to_normal })),
            ScatterKind::Detail => details.push(json!({ "name": s.name, "prefab": s.prefab, "texture": s.texture, "path": format!("{dir}/detail_{i}.bin") })),
        }
    }
    let mut a = json!({
        "name": stem,
        "heightsPath": format!("{dir}/heights.r16"),
        "resolution": out.resolution,
        "size": out.size,
        "alphamap": { "path": format!("{dir}/splat.bin"), "resolution": out.alpha_res, "layers": spec.layers.len() },
        "layers": layers,
        "trees": trees,
        "props": props,
        "details": details,
        "detailResolution": out.detail_res,
        "assetDir": format!("Assets/_Project/Terrain/{stem}"),
    });
    if let Some(s) = scene_path {
        a["scenePath"] = json!(s);
    }
    a
}

/// Terrain specs saved in the project (`Design/terrain/*.toml`), name → path.
pub fn list_specs(root: &Path) -> Vec<(String, std::path::PathBuf)> {
    let mut v: Vec<_> = std::fs::read_dir(root.join(SPEC_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "toml"))
        .map(|p| (p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), p))
        .collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn small(id: &str) -> TerrainSpec {
        let mut s = preset(id).unwrap();
        s.resolution = 129;
        s.erosion.hydraulic_droplets = 4000;
        s
    }

    #[test]
    fn presets_validate_and_generate_deterministically() {
        for (id, _) in PRESETS {
            let s = small(id);
            s.validate().unwrap_or_else(|e| panic!("{id}: {e:#}"));
            let a = generate(&s).unwrap();
            let b = generate(&s).unwrap();
            assert_eq!(a.heights, b.heights, "{id}: same seed, same heights");
            assert_eq!(a.scatter, b.scatter, "{id}: same scatter");
            assert!(a.heights.iter().all(|h| (0.0..=1.0).contains(h)));
            let mut other = s.clone();
            other.seed += 1;
            assert_ne!(generate(&other).unwrap().heights, a.heights, "{id}: seed changes the terrain");
            // toml round trip
            let back: TerrainSpec = toml::from_str(&s.to_toml().unwrap()).unwrap();
            assert_eq!(back, s);
        }
        assert!(preset("moon").is_none());
    }

    #[test]
    fn splat_weights_are_normalised() {
        let s = small("rolling-hills");
        let out = generate(&s).unwrap();
        let ar = out.alpha_res;
        assert_eq!(ar, 128);
        for t in 0..ar * ar {
            let sum: f32 = out.splat.iter().map(|l| l[t]).sum();
            assert!((sum - 1.0).abs() < 1e-4, "texel {t} sums to {sum}");
            assert!(out.splat.iter().all(|l| l[t] >= 0.0));
        }
        let cov: f32 = out.stats.layer_coverage.iter().map(|(_, p)| p).sum();
        assert!((cov - 100.0).abs() < 0.1);
        // the road paints dirt along its centre line
        let dirt = s.layers.iter().position(|l| l.name == "Dirt").unwrap();
        let mid = out.roads[0].points[out.roads[0].points.len() / 2];
        let (x, z) = ((mid[0] / s.size[0] * ar as f32) as usize, (mid[1] / s.size[2] * ar as f32) as usize);
        assert!(out.splat[dirt][z * ar + x] > 0.7, "road texel is dirt");
        // weights with no matching rule fall back to the first layer
        let mut w = vec![0.0; 4];
        let mut only_rock = s.clone();
        only_rock.biomes = vec![BiomeRule { layer: "Rock".into(), slope: [60.0, 90.0], blend: 0.0, ..Default::default() }];
        biome_weights(&only_rock, 0.5, 5.0, 0.5, &mut w);
        assert_eq!(w, vec![1.0, 0.0, 0.0, 0.0]);
    }

    #[test]
    fn scatter_respects_rules() {
        let s = small("rolling-hills");
        let out = generate(&s).unwrap();
        let trees = &out.scatter[0];
        assert!(trees.count > 10, "{}", trees.count);
        let r = s.scatter[0].min_distance;
        for (i, a) in trees.points.iter().enumerate() {
            let pa = [a[0] * s.size[0], a[1] * s.size[2]];
            assert!(sample(&out.heights, out.resolution, a[0], a[1]) >= s.water_level);
            assert!(sample(&out.slope, out.resolution, a[0], a[1]) <= s.scatter[0].slope_max + 1e-3);
            assert!(out.roads.iter().all(|road| road.distance(pa) >= road.width * 0.5 + s.scatter[0].road_clearance - 1e-3));
            assert!((s.scatter[0].scale[0]..=s.scatter[0].scale[1]).contains(&a[2]));
            for b in &trees.points[i + 1..] {
                let pb = [b[0] * s.size[0], b[1] * s.size[2]];
                assert!(((pa[0] - pb[0]).powi(2) + (pa[1] - pb[1]).powi(2)).sqrt() >= r - 1e-3);
            }
        }
        let grass = out.scatter.iter().find(|x| x.kind == ScatterKind::Detail).unwrap();
        assert_eq!(grass.detail.len(), out.detail_res * out.detail_res);
        assert!(grass.count > 0);
        // an exclusion zone empties its circle
        let mut ex = s.clone();
        ex.exclusions = vec![Exclusion { center: [0.5, 0.5], radius: 150.0 }];
        let o2 = generate(&ex).unwrap();
        assert!(o2.scatter[0].points.iter().all(|p| ((p[0] - 0.5) * s.size[0]).hypot((p[1] - 0.5) * s.size[2]) >= 150.0));
    }

    #[test]
    fn raw_export_round_trips() {
        let s = small("island");
        let out = generate(&s).unwrap();
        let raw = export_r16(&out.heights);
        assert_eq!(raw.len(), 129 * 129 * 2);
        let back = import_r16(&raw, 129).unwrap();
        assert!(back.iter().zip(&out.heights).all(|(a, b)| (a - b).abs() <= 1.0 / 65535.0));
        assert!(import_r16(&raw[2..], 129).is_err());
        // little endian: 1.0 → FF FF, 0.0 → 00 00
        assert_eq!(export_r16(&[1.0, 0.0, 0.5]), vec![0xFF, 0xFF, 0, 0, 0x00, 0x80]);
        let files = export_files(&s, &out).unwrap();
        let names: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
        assert!(names.contains(&"Design/terrain/Island.toml") && names.contains(&"Design/terrain/Island/heights.r16") && names.contains(&"Design/terrain/Island/splat.bin"));
        let splat = &files.iter().find(|(p, _)| p.ends_with("splat.bin")).unwrap().1;
        assert_eq!(splat.len(), 128 * 128 * s.layers.len());
        let a = build_args(&s, &out, Some("Assets/_Project/Scenes/Island.unity"));
        assert_eq!(a["heightsPath"], "Design/terrain/Island/heights.r16");
        assert_eq!(a["alphamap"]["layers"], 4);
        assert_eq!(a["scenePath"], "Assets/_Project/Scenes/Island.unity");
        assert!(a["trees"][0]["instances"].as_array().unwrap().len() as u64 == out.scatter[0].count);
    }

    #[test]
    fn validation_catches_mistakes() {
        let ok = small("rolling-hills");
        let bad = |f: &dyn Fn(&mut TerrainSpec)| {
            let mut s = ok.clone();
            f(&mut s);
            s.validate().is_err()
        };
        assert!(bad(&|s| s.resolution = 500));
        assert!(bad(&|s| s.size[1] = 0.0));
        assert!(bad(&|s| s.noise.octaves = 0));
        assert!(bad(&|s| s.biomes[0].layer = "Lava".into()));
        assert!(bad(&|s| s.layers.push(s.layers[0].clone())));
        assert!(bad(&|s| s.scatter[0].prefab = Some("C:/trees/oak.prefab".into())));
        assert!(bad(&|s| s.scatter[0].layers = vec!["Snow".into()]));
        assert!(bad(&|s| s.roads[0].points = vec![[0.5, 0.5]]));
        assert!(bad(&|s| s.layers[0].color = "green".into()));
        assert!(bad(&|s| s.biomes[0].height = [0.8, 0.2]));
        assert!(toml::from_str::<TerrainSpec>("name = \"x\"\nbogus = 1\n").is_err(), "unknown keys are rejected");
    }

    #[test]
    fn perf_notes() {
        let mut s = small("rolling-hills");
        s.scatter[1].max_count = 5000;
        s.scatter[1].min_distance = 0.5;
        s.scatter[1].density = 1.0;
        s.scatter[1].slope_max = 90.0;
        let out = generate(&s).unwrap();
        assert!(out.scatter[1].count as usize <= MAX_PROPS && out.scatter[1].capped);
        assert!(out.notes.iter().any(|n| n.message.contains("capped")));
        assert!(out.notes.iter().any(|n| n.message.starts_with("instances:")));
    }
}
