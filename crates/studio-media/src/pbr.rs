//! PBR texture-set derivation from a single albedo (base colour) image:
//! height (luminance), normal (Sobel, OpenGL / Unity +Y convention), roughness (contrast-mapped
//! luminance per material preset), ambient occlusion (cavity = blurred height − height), an
//! optional metallic mask (colour threshold) and channel packing for URP Lit / built-in Standard
//! (`_MetallicGlossMap`: R = metallic, A = smoothness = 1 − roughness).
//!
//! Every filter samples with wrap-around when `tileable` is set, so seamless albedos give
//! seamless maps. Pure CPU, deterministic, no network.

use anyhow::{bail, Result};
use image::{GrayImage, Luma, Rgb, RgbImage, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// A single-channel float field in 0..1, row-major.
#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub w: u32,
    pub h: u32,
    pub data: Vec<f32>,
}

impl Field {
    pub fn new(w: u32, h: u32, v: f32) -> Self {
        Self { w, h, data: vec![v; (w * h) as usize] }
    }

    pub fn from_fn(w: u32, h: u32, f: impl Fn(u32, u32) -> f32) -> Self {
        let mut data = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                data.push(f(x, y));
            }
        }
        Self { w, h, data }
    }

    #[inline]
    pub fn at(&self, x: u32, y: u32) -> f32 {
        self.data[(y * self.w + x) as usize]
    }

    /// Sample with wrap (tileable) or clamp-to-edge.
    #[inline]
    pub fn sample(&self, x: i64, y: i64, wrap: bool) -> f32 {
        let (w, h) = (self.w as i64, self.h as i64);
        let (sx, sy) = if wrap { (x.rem_euclid(w), y.rem_euclid(h)) } else { (x.clamp(0, w - 1), y.clamp(0, h - 1)) };
        self.data[(sy * w + sx) as usize]
    }

    pub fn mean(&self) -> f32 {
        if self.data.is_empty() {
            return 0.0;
        }
        self.data.iter().sum::<f32>() / self.data.len() as f32
    }

    pub fn min_max(&self) -> (f32, f32) {
        self.data.iter().fold((f32::MAX, f32::MIN), |(lo, hi), v| (lo.min(*v), hi.max(*v)))
    }

    /// Stretch to the full 0..1 range (no-op for a flat field).
    pub fn normalized(&self) -> Self {
        let (lo, hi) = self.min_max();
        if hi - lo < 1e-6 {
            return self.clone();
        }
        Self { w: self.w, h: self.h, data: self.data.iter().map(|v| (v - lo) / (hi - lo)).collect() }
    }

    pub fn to_gray(&self) -> GrayImage {
        GrayImage::from_fn(self.w, self.h, |x, y| Luma([(self.at(x, y).clamp(0.0, 1.0) * 255.0).round() as u8]))
    }

    /// Separable box blur, `passes` times (3 passes ≈ Gaussian).
    pub fn blur(&self, radius: u32, passes: u32, wrap: bool) -> Self {
        if radius == 0 {
            return self.clone();
        }
        let r = radius as i64;
        let n = (2 * r + 1) as f32;
        let mut cur = self.clone();
        for _ in 0..passes.max(1) {
            let h = Field::from_fn(cur.w, cur.h, |x, y| (-r..=r).map(|d| cur.sample(x as i64 + d, y as i64, wrap)).sum::<f32>() / n);
            cur = Field::from_fn(h.w, h.h, |x, y| (-r..=r).map(|d| h.sample(x as i64, y as i64 + d, wrap)).sum::<f32>() / n);
        }
        cur
    }
}

/// sRGB 0..255 → linear 0..1.
#[inline]
pub fn srgb_to_linear(c: u8) -> f32 {
    let v = c as f32 / 255.0;
    if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    }
}

/// Perceptual luminance (Rec. 709 on linearised sRGB, then back to a perceptual 0..1 curve).
pub fn luminance(img: &RgbaImage) -> Field {
    Field::from_fn(img.width(), img.height(), |x, y| {
        let p = img.get_pixel(x, y).0;
        let l = 0.2126 * srgb_to_linear(p[0]) + 0.7152 * srgb_to_linear(p[1]) + 0.0722 * srgb_to_linear(p[2]);
        l.powf(1.0 / 2.2)
    })
}

/// Material families with sensible derivation defaults.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MaterialType {
    Stone,
    Wood,
    Metal,
    Fabric,
    Ground,
    Plastic,
}

pub const MATERIAL_TYPES: &[MaterialType] = &[MaterialType::Stone, MaterialType::Wood, MaterialType::Metal, MaterialType::Fabric, MaterialType::Ground, MaterialType::Plastic];

impl MaterialType {
    pub fn parse(s: &str) -> Option<Self> {
        MATERIAL_TYPES.iter().copied().find(|t| t.name() == s.to_ascii_lowercase())
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Stone => "stone",
            Self::Wood => "wood",
            Self::Metal => "metal",
            Self::Fabric => "fabric",
            Self::Ground => "ground",
            Self::Plastic => "plastic",
        }
    }

    /// Prompt words for a seamless albedo of this family.
    pub fn prompt_hint(self) -> &'static str {
        match self {
            Self::Stone => "stone surface, even diffuse lighting, no shadows, albedo only",
            Self::Wood => "wood surface with grain, even diffuse lighting, albedo only",
            Self::Metal => "metal surface, flat lighting, no reflections, albedo only",
            Self::Fabric => "woven fabric surface, flat lighting, albedo only",
            Self::Ground => "ground / soil surface seen from above, flat lighting, albedo only",
            Self::Plastic => "plastic surface, flat lighting, albedo only",
        }
    }
}

/// Derivation parameters (all sliders in the Materials panel).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PbrParams {
    pub material: MaterialType,
    /// Normal strength (slope multiplier), 0..20.
    pub normal_strength: f32,
    /// Darker = deeper (most surfaces); invert for e.g. raised dark grout.
    pub invert_height: bool,
    /// Pre-blur of the height in px (removes albedo noise from the relief).
    pub height_blur: u32,
    /// Roughness at mid luminance, 0..1.
    pub roughness: f32,
    /// How much luminance varies roughness (± range), 0..1.
    pub roughness_range: f32,
    /// Constant metallic 0..1 (metal = 1, others 0) unless a mask colour is set.
    pub metallic: f32,
    /// `#RRGGBB`: pixels near this colour become metallic.
    pub metallic_mask_color: Option<String>,
    /// Colour distance (0..1) for the mask.
    pub metallic_mask_tolerance: f32,
    /// AO strength 0..4 and cavity radius in px.
    pub ao_strength: f32,
    pub ao_radius: u32,
    pub tileable: bool,
}

impl Default for PbrParams {
    fn default() -> Self {
        Self::for_material(MaterialType::Stone)
    }
}

impl PbrParams {
    pub fn for_material(m: MaterialType) -> Self {
        let (ns, rough, range, metal, ao, blur) = match m {
            MaterialType::Stone => (4.0, 0.75, 0.2, 0.0, 1.2, 1),
            MaterialType::Wood => (2.5, 0.65, 0.2, 0.0, 0.8, 1),
            MaterialType::Metal => (1.5, 0.35, 0.25, 1.0, 0.6, 1),
            MaterialType::Fabric => (2.0, 0.85, 0.1, 0.0, 0.6, 0),
            MaterialType::Ground => (5.0, 0.9, 0.1, 0.0, 1.5, 2),
            MaterialType::Plastic => (1.0, 0.45, 0.15, 0.0, 0.4, 1),
        };
        Self {
            material: m,
            normal_strength: ns,
            invert_height: false,
            height_blur: blur,
            roughness: rough,
            roughness_range: range,
            metallic: metal,
            metallic_mask_color: None,
            metallic_mask_tolerance: 0.15,
            ao_strength: ao,
            ao_radius: 4,
            tileable: true,
        }
    }

    pub fn validate(&self) -> Result<()> {
        let in01 = |v: f32| (0.0..=1.0).contains(&v);
        if !(0.0..=20.0).contains(&self.normal_strength) {
            bail!("normalStrength must be 0..20");
        }
        if !in01(self.roughness) || !in01(self.roughness_range) || !in01(self.metallic) || !in01(self.metallic_mask_tolerance) {
            bail!("roughness, roughnessRange, metallic and metallicMaskTolerance must be 0..1");
        }
        if !(0.0..=4.0).contains(&self.ao_strength) || self.ao_radius > 64 || self.height_blur > 32 {
            bail!("aoStrength must be 0..4, aoRadius ≤ 64, heightBlur ≤ 32");
        }
        if let Some(c) = &self.metallic_mask_color {
            parse_hex(c)?;
        }
        Ok(())
    }
}

pub fn parse_hex(s: &str) -> Result<[u8; 3]> {
    let h = s.trim().trim_start_matches('#');
    if h.len() != 6 || !h.chars().all(|c| c.is_ascii_hexdigit()) {
        bail!("colour must be #RRGGBB (got `{s}`)");
    }
    let b = |i: usize| u8::from_str_radix(&h[i..i + 2], 16).unwrap_or(0);
    Ok([b(0), b(2), b(4)])
}

/// Height field from the albedo (dark = low unless inverted), optionally pre-blurred, normalised.
pub fn height_from_albedo(img: &RgbaImage, p: &PbrParams) -> Field {
    let mut h = luminance(img);
    if p.invert_height {
        h.data.iter_mut().for_each(|v| *v = 1.0 - *v);
    }
    h.blur(p.height_blur, 2, p.tileable).normalized()
}

/// Tangent-space normal map (OpenGL / Unity convention: +X right, +Y up = green, +Z out).
/// `strength` scales the Sobel slope; image rows run downward, so "up" is −row.
pub fn normal_from_height(h: &Field, strength: f32, wrap: bool) -> RgbImage {
    RgbImage::from_fn(h.w, h.h, |x, y| {
        let (x, y) = (x as i64, y as i64);
        let s = |dx: i64, dy: i64| h.sample(x + dx, y + dy, wrap);
        let gx = (s(1, -1) + 2.0 * s(1, 0) + s(1, 1)) - (s(-1, -1) + 2.0 * s(-1, 0) + s(-1, 1));
        let gy_down = (s(-1, 1) + 2.0 * s(0, 1) + s(1, 1)) - (s(-1, -1) + 2.0 * s(0, -1) + s(1, -1));
        // slope toward +X and toward "up" (−row); the normal leans away from rising height
        let nx = -gx * strength / 8.0;
        let ny = gy_down * strength / 8.0;
        let len = (nx * nx + ny * ny + 1.0).sqrt();
        let enc = |v: f32| ((v / len) * 0.5 + 0.5).clamp(0.0, 1.0) * 255.0;
        Rgb([enc(nx).round() as u8, enc(ny).round() as u8, enc(1.0).round() as u8])
    })
}

/// Roughness: rougher where the albedo is darker (crevices, grain), around `roughness ± range`.
pub fn roughness_from_luminance(lum: &Field, p: &PbrParams) -> Field {
    let mean = lum.mean();
    Field::from_fn(lum.w, lum.h, |x, y| (p.roughness - (lum.at(x, y) - mean) * 2.0 * p.roughness_range).clamp(0.02, 1.0))
}

/// Cavity AO: 1 where the surface is at or above its neighbourhood, darker in pits.
pub fn ao_from_height(h: &Field, radius: u32, strength: f32, wrap: bool) -> Field {
    let blurred = h.blur(radius.max(1), 2, wrap);
    Field::from_fn(h.w, h.h, |x, y| (1.0 - (blurred.at(x, y) - h.at(x, y)).max(0.0) * strength * 4.0).clamp(0.0, 1.0))
}

/// Metallic: a constant, or 1 where the albedo is within `tolerance` (RGB distance / √3) of `color`.
pub fn metallic_map(img: &RgbaImage, p: &PbrParams) -> Result<Field> {
    let Some(c) = &p.metallic_mask_color else { return Ok(Field::new(img.width(), img.height(), p.metallic)) };
    let t = parse_hex(c)?;
    let tol = p.metallic_mask_tolerance.max(1e-3);
    Ok(Field::from_fn(img.width(), img.height(), |x, y| {
        let px = img.get_pixel(x, y).0;
        let d = ((0..3).map(|i| ((px[i] as f32 - t[i] as f32) / 255.0).powi(2)).sum::<f32>() / 3.0).sqrt();
        // soft edge over the last 25 % of the tolerance
        ((tol - d) / (tol * 0.25)).clamp(0.0, 1.0)
    }))
}

/// URP Lit / built-in Standard `_MetallicGlossMap`: RGB = metallic, A = smoothness (1 − roughness).
pub fn pack_metallic_smoothness(metal: &Field, rough: &Field) -> Result<RgbaImage> {
    if (metal.w, metal.h) != (rough.w, rough.h) {
        bail!("metallic and roughness maps differ in size");
    }
    Ok(RgbaImage::from_fn(metal.w, metal.h, |x, y| {
        let m = (metal.at(x, y).clamp(0.0, 1.0) * 255.0).round() as u8;
        let s = ((1.0 - rough.at(x, y)).clamp(0.0, 1.0) * 255.0).round() as u8;
        Rgba([m, m, m, s])
    }))
}

/// A derived set, in memory.
pub struct PbrMaps {
    pub height: Field,
    pub normal: RgbImage,
    pub roughness: Field,
    pub ao: Field,
    pub metallic: Field,
    pub metallic_smoothness: RgbaImage,
}

/// Biggest edge the derivation works on (larger albedos are downscaled first).
pub const MAX_EDGE: u32 = 4096;

pub fn derive(albedo: &RgbaImage, p: &PbrParams) -> Result<PbrMaps> {
    p.validate()?;
    if albedo.width() < 4 || albedo.height() < 4 {
        bail!("albedo is too small ({}×{})", albedo.width(), albedo.height());
    }
    if albedo.width() > MAX_EDGE || albedo.height() > MAX_EDGE {
        bail!("albedo is {}×{}; downscale to ≤ {MAX_EDGE} px first", albedo.width(), albedo.height());
    }
    let lum = luminance(albedo);
    let height = height_from_albedo(albedo, p);
    let normal = normal_from_height(&height, p.normal_strength, p.tileable);
    let roughness = roughness_from_luminance(&lum, p);
    let ao = ao_from_height(&height, p.ao_radius, p.ao_strength, p.tileable);
    let metallic = metallic_map(albedo, p)?;
    let metallic_smoothness = pack_metallic_smoothness(&metallic, &roughness)?;
    Ok(PbrMaps { height, normal, roughness, ao, metallic, metallic_smoothness })
}

/// File names for a material called `name`. The base colour is `T_<Name>.png` and every other
/// map `T_<Name>_<Map>.png`, so the Tier-2 review treats the set as one asset (files sharing the
/// stem travel with the submitted base colour) and Unity sorts them together.
pub fn map_file_names(name: &str) -> [(&'static str, String); 6] {
    [
        ("baseMap", format!("T_{name}.png")),
        ("normalMap", format!("T_{name}_Normal.png")),
        ("metallicMap", format!("T_{name}_MetallicSmoothness.png")),
        ("occlusionMap", format!("T_{name}_AO.png")),
        ("heightMap", format!("T_{name}_Height.png")),
        ("roughness", format!("T_{name}_Roughness.png")),
    ]
}

/// Write the set (albedo copied as BaseColor) into `dir`; returns `(slot, path)` pairs.
/// `roughness` is a preview/extra map (Unity Lit reads smoothness from the packed map).
pub fn write_maps(dir: &Path, name: &str, albedo: &RgbaImage, maps: &PbrMaps) -> Result<Vec<(String, PathBuf)>> {
    std::fs::create_dir_all(dir)?;
    let names = map_file_names(name);
    let mut out = vec![];
    for (slot, file) in names.iter() {
        let path = dir.join(file);
        match *slot {
            "baseMap" => albedo.save(&path)?,
            "normalMap" => maps.normal.save(&path)?,
            "metallicMap" => maps.metallic_smoothness.save(&path)?,
            "occlusionMap" => maps.ao.to_gray().save(&path)?,
            "heightMap" => maps.height.to_gray().save(&path)?,
            _ => maps.roughness.to_gray().save(&path)?,
        }
        out.push((slot.to_string(), path));
    }
    Ok(out)
}

/// Load an albedo (any format `image` reads) as RGBA, downscaled to ≤ `MAX_EDGE`.
pub fn load_albedo(path: &Path) -> Result<RgbaImage> {
    let img = image::open(path)?;
    let img = if img.width() > MAX_EDGE || img.height() > MAX_EDGE { img.resize(MAX_EDGE, MAX_EDGE, image::imageops::FilterType::Lanczos3) } else { img };
    Ok(img.to_rgba8())
}

/// Small preview (≤ `edge` px) of any map for the UI.
pub fn thumbnail_rgba(img: &RgbaImage, edge: u32) -> RgbaImage {
    if img.width() <= edge && img.height() <= edge {
        return img.clone();
    }
    image::imageops::thumbnail(img, edge, edge)
}

/// A written texture set.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BuiltSet {
    /// `(slot, file)`; slots: baseMap, normalMap, metallicMap, occlusionMap, heightMap, roughness.
    pub files: Vec<(String, PathBuf)>,
    /// `T_<Name>.preview.png` (lit sphere; stays out of the review move).
    pub preview: PathBuf,
    /// Which maps were derived (vs. supplied).
    pub derived: Vec<String>,
}

pub fn preview_file_name(name: &str) -> String {
    format!("T_{name}.preview.png")
}

fn load_field(path: &Path, w: u32, h: u32) -> Result<Field> {
    let img = image::open(path)?.to_luma8();
    let img = if (img.width(), img.height()) != (w, h) { image::imageops::resize(&img, w, h, image::imageops::FilterType::Triangle) } else { img };
    Ok(Field::from_fn(w, h, |x, y| img.get_pixel(x, y).0[0] as f32 / 255.0))
}

/// Derive every map from `albedo` (or use the supplied ones: slot → file; `roughness` and
/// `metallic` are grayscale and get packed), write the set + a lit-sphere preview into `dir`.
pub fn build_set(dir: &Path, name: &str, albedo: &RgbaImage, supplied: &[(String, PathBuf)], p: &PbrParams, tiling: [f32; 2]) -> Result<BuiltSet> {
    let mut maps = derive(albedo, p)?;
    let (w, h) = albedo.dimensions();
    let mut derived: Vec<String> = ["normalMap", "roughness", "metallic", "occlusionMap", "heightMap"].iter().map(|s| s.to_string()).collect();
    for (slot, path) in supplied {
        match slot.as_str() {
            "normalMap" => {
                let n = image::open(path)?.to_rgb8();
                maps.normal = if n.dimensions() != (w, h) { image::imageops::resize(&n, w, h, image::imageops::FilterType::Triangle) } else { n };
            }
            "roughness" => maps.roughness = load_field(path, w, h)?,
            "metallic" => maps.metallic = load_field(path, w, h)?,
            "occlusionMap" => maps.ao = load_field(path, w, h)?,
            "heightMap" => maps.height = load_field(path, w, h)?,
            other => bail!("unknown map slot `{other}` (normalMap, roughness, metallic, occlusionMap, heightMap)"),
        }
        derived.retain(|d| d != slot);
    }
    maps.metallic_smoothness = pack_metallic_smoothness(&maps.metallic, &maps.roughness)?;
    let files = write_maps(dir, name, albedo, &maps)?;
    let preview = dir.join(preview_file_name(name));
    sphere_preview(albedo, &maps, 384, tiling, [0.4, 0.5, 1.0]).save(&preview)?;
    Ok(BuiltSet { files, preview, derived })
}

fn norm3(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt().max(1e-6);
    [v[0] / l, v[1] / l, v[2] / l]
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn linear_to_srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0).round() as u8
}

/// CPU lit-sphere preview of a texture set (no Unity needed): spherical UVs × `tiling`,
/// tangent-space normal mapping, Lambert + normalised Blinn-Phong from roughness, metallic
/// tint, AO on ambient + diffuse. Background `#2B2D31`.
pub fn sphere_preview(albedo: &RgbaImage, maps: &PbrMaps, size: u32, tiling: [f32; 2], light: [f32; 3]) -> RgbaImage {
    let size = size.clamp(32, 1024);
    let l = norm3(light);
    let v = [0.0, 0.0, 1.0];
    let h = norm3([l[0] + v[0], l[1] + v[1], l[2] + v[2]]);
    let (aw, ah) = (albedo.width() as f32, albedo.height() as f32);
    RgbaImage::from_fn(size, size, |px, py| {
        let nx = (px as f32 + 0.5) / size as f32 * 2.0 - 1.0;
        let ny = 1.0 - (py as f32 + 0.5) / size as f32 * 2.0;
        let r2 = nx * nx + ny * ny;
        if r2 > 1.0 {
            return Rgba([0x2B, 0x2D, 0x31, 255]);
        }
        let n = [nx, ny, (1.0 - r2).sqrt()];
        let u = 0.5 + n[0].atan2(n[2]) / std::f32::consts::TAU;
        let vv = 0.5 - n[1].asin() / std::f32::consts::PI;
        let sx = (((u * tiling[0]).rem_euclid(1.0)) * aw) as u32 % albedo.width();
        let sy = (((vv * tiling[1]).rem_euclid(1.0)) * ah) as u32 % albedo.height();
        let t = norm3([n[2], 0.0, -n[0]]);
        let b = [n[1] * t[2] - n[2] * t[1], n[2] * t[0] - n[0] * t[2], n[0] * t[1] - n[1] * t[0]];
        let tn = maps.normal.get_pixel(sx.min(maps.normal.width() - 1), sy.min(maps.normal.height() - 1)).0;
        let ts = [tn[0] as f32 / 127.5 - 1.0, tn[1] as f32 / 127.5 - 1.0, tn[2] as f32 / 127.5 - 1.0];
        let nw = norm3([t[0] * ts[0] + b[0] * ts[1] + n[0] * ts[2], t[1] * ts[0] + b[1] * ts[1] + n[1] * ts[2], t[2] * ts[0] + b[2] * ts[1] + n[2] * ts[2]]);
        let a = albedo.get_pixel(sx, sy).0;
        let base = [srgb_to_linear(a[0]), srgb_to_linear(a[1]), srgb_to_linear(a[2])];
        let fx = |f: &Field| f.at(sx.min(f.w - 1), sy.min(f.h - 1));
        let (rough, metal, ao) = (fx(&maps.roughness).clamp(0.03, 1.0), fx(&maps.metallic), fx(&maps.ao));
        let diff = dot3(nw, l).max(0.0);
        let shin = (2.0 / (rough.powi(4) + 1e-4) - 2.0).clamp(1.0, 2048.0);
        let spec_d = (shin + 8.0) / (8.0 * std::f32::consts::PI) * dot3(nw, h).max(0.0).powf(shin) * diff;
        let mut out = [0u8; 4];
        for i in 0..3 {
            let f0 = 0.04 * (1.0 - metal) + base[i] * metal;
            let c = base[i] * (1.0 - metal) * diff * (0.35 + 0.65 * ao) + f0 * spec_d.min(12.0) * 0.25 + base[i] * 0.06 * ao;
            out[i] = linear_to_srgb(c);
        }
        out[3] = 255;
        Rgba(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ramp_x(w: u32, h: u32) -> Field {
        Field::from_fn(w, h, |x, _| x as f32 / (w - 1) as f32)
    }

    #[test]
    fn normal_convention_on_known_gradients() {
        // height rises to the right → the surface faces left: R < 128, G ≈ 128, B high
        let n = normal_from_height(&ramp_x(16, 16), 4.0, false);
        let p = n.get_pixel(8, 8).0;
        assert!(p[0] < 120 && (p[1] as i32 - 128).abs() <= 2 && p[2] > 200, "{p:?}");
        // height rises downward in the image (toward −Y "up"): normal leans up → G > 128 (OpenGL)
        let down = Field::from_fn(16, 16, |_, y| y as f32 / 15.0);
        let p = normal_from_height(&down, 4.0, false).get_pixel(8, 8).0;
        assert!(p[1] > 136 && (p[0] as i32 - 128).abs() <= 2, "{p:?}");
        // flat height → straight-up normal (128,128,255)
        let p = normal_from_height(&Field::new(8, 8, 0.5), 4.0, true).get_pixel(3, 3).0;
        assert_eq!(p, [128, 128, 255]);
        // stronger = more tilt
        let weak = normal_from_height(&ramp_x(16, 16), 1.0, false).get_pixel(8, 8).0[0];
        let strong = normal_from_height(&ramp_x(16, 16), 8.0, false).get_pixel(8, 8).0[0];
        assert!(strong < weak);
    }

    #[test]
    fn wrap_sampling_keeps_tileable_maps_seamless() {
        // a periodic height (sin over the full width) has no seam with wrap, a big one without
        let w = 32;
        let h = Field::from_fn(w, 8, |x, _| ((x as f32 / w as f32) * std::f32::consts::TAU).sin() * 0.5 + 0.5);
        let wrapped = normal_from_height(&h, 4.0, true);
        let clamped = normal_from_height(&h, 4.0, false);
        let edge_diff = |img: &RgbImage| (img.get_pixel(0, 4).0[0] as i32 - img.get_pixel(1, 4).0[0] as i32).abs();
        assert!(edge_diff(&wrapped) <= 8, "wrapped edge continues the slope");
        assert!(edge_diff(&clamped) > edge_diff(&wrapped));
        let b = h.blur(3, 2, true);
        assert!((b.at(0, 0) - b.at(w - 1, 0)).abs() < 0.2, "wrapped blur crosses the seam smoothly");
    }

    #[test]
    fn roughness_ao_and_metallic() {
        let p = PbrParams::for_material(MaterialType::Stone);
        // dark pixel rougher than bright
        let lum = Field::from_fn(2, 1, |x, _| if x == 0 { 0.2 } else { 0.8 });
        let r = roughness_from_luminance(&lum, &p);
        assert!(r.at(0, 0) > r.at(1, 0));
        assert!((r.mean() - p.roughness).abs() < 0.01, "centred on the preset roughness");
        // a pit gets occluded, flat areas stay white
        let pit = Field::from_fn(15, 15, |x, y| if x == 7 && y == 7 { 0.0 } else { 1.0 });
        let ao = ao_from_height(&pit, 2, 2.0, false);
        assert!(ao.at(7, 7) < 0.9 && ao.at(0, 0) > 0.99, "{} {}", ao.at(7, 7), ao.at(0, 0));
        // metallic mask: only pixels near the colour
        let mut img = RgbaImage::from_pixel(2, 1, Rgba([200, 170, 40, 255]));
        img.put_pixel(1, 0, Rgba([20, 20, 20, 255]));
        let mp = PbrParams { metallic_mask_color: Some("#C8AA28".into()), metallic_mask_tolerance: 0.1, ..p.clone() };
        let m = metallic_map(&img, &mp).unwrap();
        assert!(m.at(0, 0) > 0.99 && m.at(1, 0) < 0.01);
        let metal = PbrParams::for_material(MaterialType::Metal);
        assert_eq!(metallic_map(&img, &metal).unwrap().at(1, 0), 1.0, "metal preset is fully metallic");
    }

    #[test]
    fn packing_and_full_derivation() {
        let metal = Field::new(2, 2, 1.0);
        let rough = Field::new(2, 2, 0.25);
        let packed = pack_metallic_smoothness(&metal, &rough).unwrap();
        assert_eq!(packed.get_pixel(0, 0).0, [255, 255, 255, 191], "A = 1 − roughness");
        assert!(pack_metallic_smoothness(&Field::new(1, 1, 0.0), &rough).is_err());
        // noise-ish albedo → every map has the albedo's size, normal is mostly blue
        let albedo = RgbaImage::from_fn(32, 32, |x, y| {
            let v = (((x * 7 + y * 13) % 17) * 12) as u8 + 40;
            Rgba([v, v, v, 255])
        });
        let p = PbrParams::for_material(MaterialType::Stone);
        let m = derive(&albedo, &p).unwrap();
        assert_eq!((m.normal.width(), m.ao.w, m.roughness.h, m.metallic_smoothness.height()), (32, 32, 32, 32));
        let blue = m.normal.pixels().map(|p| p.0[2] as u32).sum::<u32>() / (32 * 32);
        assert!(blue > 140, "{blue}");
        let d = tempfile::tempdir().unwrap();
        let files = write_maps(d.path(), "Cobble", &albedo, &m).unwrap();
        assert_eq!(files.len(), 6);
        assert!(files.iter().all(|(_, p)| p.is_file()));
        assert!(files[1].1.ends_with("T_Cobble_Normal.png"));
        assert!(files[0].1.ends_with("T_Cobble.png"), "base colour is the stem the review gate keys on");
        // every map name starts with "<base stem>_" → they travel with the base colour as sidecars
        let stem = "T_Cobble";
        assert!(map_file_names("Cobble")[1..].iter().all(|(_, f)| f.starts_with(&format!("{stem}_"))));
        // lit sphere: background outside, lit centre brighter than the shadowed rim
        let s = sphere_preview(&albedo, &m, 64, [2.0, 1.0], [0.3, 0.4, 1.0]);
        assert_eq!(s.get_pixel(0, 0).0, [0x2B, 0x2D, 0x31, 255]);
        let lum = |p: [u8; 4]| p[0] as u32 + p[1] as u32 + p[2] as u32;
        assert!(lum(s.get_pixel(34, 30).0) > lum(s.get_pixel(5, 40).0), "lit side brighter");
        assert!(derive(&RgbaImage::new(2, 2), &p).is_err());
        // supplied maps replace derived ones (and are resized to the albedo)
        let rough_file = d.path().join("rough.png");
        GrayImage::from_pixel(8, 8, Luma([64])).save(&rough_file).unwrap();
        let out = d.path().join("set");
        let set = build_set(&out, "Cobble", &albedo, &[("roughness".into(), rough_file)], &p, [1.0, 1.0]).unwrap();
        assert!(!set.derived.contains(&"roughness".to_string()) && set.derived.contains(&"normalMap".to_string()));
        assert!(set.preview.ends_with("T_Cobble.preview.png") && set.preview.is_file());
        let packed = image::open(out.join("T_Cobble_MetallicSmoothness.png")).unwrap().to_rgba8();
        assert_eq!(packed.get_pixel(3, 3).0[3], 255 - 64, "smoothness = 1 − supplied roughness");
        assert!(build_set(&out, "X", &albedo, &[("albedo".into(), out.join("T_Cobble.png"))], &p, [1.0, 1.0]).is_err());
        assert!(PbrParams { roughness: 1.5, ..p.clone() }.validate().is_err());
        assert!(PbrParams { metallic_mask_color: Some("gold".into()), ..p }.validate().is_err());
    }

    #[test]
    fn presets_and_names() {
        for t in MATERIAL_TYPES {
            assert_eq!(MaterialType::parse(t.name()), Some(*t));
            PbrParams::for_material(*t).validate().unwrap();
            assert!(!t.prompt_hint().is_empty());
        }
        assert!(MaterialType::parse("lava").is_none());
        assert_eq!(parse_hex("#ff8000").unwrap(), [255, 128, 0]);
    }
}
