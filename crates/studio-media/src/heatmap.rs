//! Playtest heatmap rendering: gaussian splats of weighted pixel points, normalisation, a
//! colour ramp and an alpha overlay on a top-down level capture (or a plain grid).
//!
//! Points come in pixel space (studio-core's `heatmap::to_pixels` maps world positions with the
//! capture's transform). Splatting deposits each point bilinearly into a float grid and blurs it
//! with a separable, normalised gaussian, so the grid's mass equals the total weight (minus what
//! falls off the image edges).

use anyhow::{Context, Result};
use image::{imageops, Rgba, RgbaImage};
use serde::Serialize;
use std::path::Path;

pub const MAX_DIM: u32 = 4096;

#[derive(Debug, Clone, PartialEq)]
pub struct HeatGrid {
    pub width: u32,
    pub height: u32,
    pub data: Vec<f32>,
}

impl HeatGrid {
    pub fn new(width: u32, height: u32) -> Self {
        let (w, h) = (width.clamp(1, MAX_DIM), height.clamp(1, MAX_DIM));
        Self { width: w, height: h, data: vec![0.0; (w * h) as usize] }
    }

    pub fn get(&self, x: u32, y: u32) -> f32 {
        self.data[(y * self.width + x) as usize]
    }

    /// Deposit `w` at pixel coordinates (x right, y down, pixel centres at +0.5), bilinearly.
    pub fn add_point(&mut self, x: f64, y: f64, w: f32) {
        if !x.is_finite() || !y.is_finite() || !w.is_finite() || w <= 0.0 {
            return;
        }
        let (fx, fy) = (x - 0.5, y - 0.5);
        let (x0, y0) = (fx.floor(), fy.floor());
        let (tx, ty) = ((fx - x0) as f32, (fy - y0) as f32);
        for (dx, dy, k) in [(0, 0, (1.0 - tx) * (1.0 - ty)), (1, 0, tx * (1.0 - ty)), (0, 1, (1.0 - tx) * ty), (1, 1, tx * ty)] {
            let (px, py) = (x0 as i64 + dx, y0 as i64 + dy);
            if px >= 0 && py >= 0 && (px as u32) < self.width && (py as u32) < self.height && k > 0.0 {
                let i = (py as u32 * self.width + px as u32) as usize;
                self.data[i] += w * k;
            }
        }
    }

    /// Separable gaussian blur (σ in pixels, kernel radius 3σ, zero outside the image).
    pub fn blur(&mut self, sigma: f32) {
        // also rejects NaN
        if sigma.is_nan() || sigma <= 0.05 {
            return;
        }
        let r = (sigma * 3.0).ceil().max(1.0) as i64;
        let mut k: Vec<f32> = (-r..=r).map(|i| (-(i * i) as f32 / (2.0 * sigma * sigma)).exp()).collect();
        let s: f32 = k.iter().sum();
        k.iter_mut().for_each(|v| *v /= s);
        let (w, h) = (self.width as i64, self.height as i64);
        let mut tmp = vec![0.0f32; self.data.len()];
        // horizontal: scatter each source pixel into its neighbours (zero padding)
        for y in 0..h {
            let row = (y * w) as usize;
            for x in 0..w {
                let v = self.data[row + x as usize];
                if v == 0.0 {
                    continue;
                }
                for (j, kv) in k.iter().enumerate() {
                    let xx = x + j as i64 - r;
                    if xx >= 0 && xx < w {
                        tmp[row + xx as usize] += v * kv;
                    }
                }
            }
        }
        let mut out = vec![0.0f32; self.data.len()];
        for y in 0..h {
            for x in 0..w {
                let v = tmp[(y * w + x) as usize];
                if v == 0.0 {
                    continue;
                }
                for (j, kv) in k.iter().enumerate() {
                    let yy = y + j as i64 - r;
                    if yy >= 0 && yy < h {
                        out[(yy * w + x) as usize] += v * kv;
                    }
                }
            }
        }
        self.data = out;
    }

    pub fn max(&self) -> f32 {
        self.data.iter().copied().fold(0.0, f32::max)
    }

    pub fn sum(&self) -> f64 {
        self.data.iter().map(|v| *v as f64).sum()
    }

    /// Value used as "1.0" by [`Normalize`].
    pub fn reference(&self, n: Normalize) -> f32 {
        match n {
            Normalize::Max => self.max(),
            Normalize::Percentile(p) => {
                let mut v: Vec<f32> = self.data.iter().copied().filter(|v| *v > 0.0).collect();
                if v.is_empty() {
                    return 0.0;
                }
                v.sort_by(f32::total_cmp);
                let i = ((p.clamp(0.0, 100.0) / 100.0) * (v.len() - 1) as f32).round() as usize;
                v[i.min(v.len() - 1)]
            }
        }
    }

    /// 0..1 values (clamped) relative to [`Self::reference`].
    pub fn normalized(&self, n: Normalize) -> Vec<f32> {
        let r = self.reference(n);
        if r <= 0.0 {
            return vec![0.0; self.data.len()];
        }
        self.data.iter().map(|v| (v / r).min(1.0)).collect()
    }

    /// Up to `n` local maxima at least `min_dist` pixels apart, strongest first (values 0..1 of
    /// the grid max).
    pub fn peaks(&self, n: usize, min_dist: f32) -> Vec<Peak> {
        let max = self.max();
        if max <= 0.0 || n == 0 {
            return vec![];
        }
        let (w, h) = (self.width as i64, self.height as i64);
        let mut cands: Vec<(u32, u32, f32)> = vec![];
        for y in 0..h {
            for x in 0..w {
                let v = self.data[(y * w + x) as usize];
                if v < max * 0.05 {
                    continue;
                }
                let mut is_max = true;
                'n: for dy in -1..=1 {
                    for dx in -1..=1 {
                        if dx == 0 && dy == 0 {
                            continue;
                        }
                        let (xx, yy) = (x + dx, y + dy);
                        if xx >= 0 && yy >= 0 && xx < w && yy < h && self.data[(yy * w + xx) as usize] > v {
                            is_max = false;
                            break 'n;
                        }
                    }
                }
                if is_max {
                    cands.push((x as u32, y as u32, v));
                }
            }
        }
        cands.sort_by(|a, b| b.2.total_cmp(&a.2));
        let mut out: Vec<Peak> = vec![];
        for (x, y, v) in cands {
            if out.iter().all(|p| ((p.x as f32 - x as f32).powi(2) + (p.y as f32 - y as f32).powi(2)).sqrt() >= min_dist) {
                out.push(Peak { x, y, value: v / max });
                if out.len() == n {
                    break;
                }
            }
        }
        out
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct Peak {
    pub x: u32,
    pub y: u32,
    /// Relative to the hottest pixel (1.0).
    pub value: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Normalize {
    Max,
    /// Clip at this percentile of the non-zero pixels so one hot spot doesn't wash out the rest.
    Percentile(f32),
}

/// Splat points (`x`, `y`, weight) into a `width`×`height` grid.
pub fn splat(points: &[(f64, f64, f32)], width: u32, height: u32, sigma: f32) -> HeatGrid {
    let mut g = HeatGrid::new(width, height);
    for &(x, y, w) in points {
        g.add_point(x, y, w);
    }
    g.blur(sigma);
    g
}

/// Heat colour ramp: transparent → blue → cyan → green → yellow → red; alpha grows with `v`.
pub fn ramp(v: f32) -> [u8; 4] {
    let v = v.clamp(0.0, 1.0);
    if v <= 0.0 {
        return [0, 0, 0, 0];
    }
    const STOPS: [(f32, [f32; 3]); 5] = [(0.0, [0.0, 0.2, 1.0]), (0.25, [0.0, 0.9, 1.0]), (0.5, [0.1, 1.0, 0.2]), (0.75, [1.0, 0.95, 0.0]), (1.0, [1.0, 0.1, 0.0])];
    let mut c = STOPS[4].1;
    for w in STOPS.windows(2) {
        let ((a, ca), (b, cb)) = (w[0], w[1]);
        if v <= b {
            let t = (v - a) / (b - a);
            c = [ca[0] + (cb[0] - ca[0]) * t, ca[1] + (cb[1] - ca[1]) * t, ca[2] + (cb[2] - ca[2]) * t];
            break;
        }
    }
    let alpha = (v.sqrt() * 255.0).round();
    [(c[0] * 255.0).round() as u8, (c[1] * 255.0).round() as u8, (c[2] * 255.0).round() as u8, alpha as u8]
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RenderOptions {
    pub sigma_px: f32,
    /// Overlay opacity 0..1.
    pub opacity: f32,
    pub normalize: Normalize,
    /// Show low values more (v^gamma, < 1 brightens).
    pub gamma: f32,
}

impl Default for RenderOptions {
    fn default() -> Self {
        Self { sigma_px: 12.0, opacity: 0.75, normalize: Normalize::Percentile(99.0), gamma: 0.7 }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HeatRenderReport {
    pub width: u32,
    pub height: u32,
    pub points: usize,
    pub markers: usize,
    pub total_weight: f64,
    pub peaks: Vec<Peak>,
    pub on_map: bool,
}

fn background(width: u32, height: u32) -> RgbaImage {
    let mut img = RgbaImage::from_pixel(width, height, Rgba([24, 26, 31, 255]));
    let step = (width.max(height) / 16).max(8);
    for y in 0..height {
        for x in 0..width {
            if x % step == 0 || y % step == 0 {
                img.put_pixel(x, y, Rgba([44, 47, 54, 255]));
            }
        }
    }
    img
}

/// Blend `src` (straight alpha) over `dst`.
fn over(dst: &mut Rgba<u8>, src: [u8; 4], opacity: f32) {
    let a = src[3] as f32 / 255.0 * opacity.clamp(0.0, 1.0);
    for i in 0..3 {
        dst.0[i] = (src[i] as f32 * a + dst.0[i] as f32 * (1.0 - a)).round() as u8;
    }
    dst.0[3] = dst.0[3].max((a * 255.0) as u8);
}

/// Draw an × marker (white with a dark outline).
pub fn draw_marker(img: &mut RgbaImage, x: f64, y: f64, size: i64) {
    let (cx, cy) = (x.round() as i64, y.round() as i64);
    let (w, h) = (img.width() as i64, img.height() as i64);
    for pass in 0..2 {
        let (col, thick) = if pass == 0 { (Rgba([0, 0, 0, 255]), 1) } else { (Rgba([255, 255, 255, 255]), 0) };
        for d in -size..=size {
            for t in -thick..=thick {
                for (px, py) in [(cx + d + t, cy + d), (cx + d + t, cy - d)] {
                    if px >= 0 && py >= 0 && px < w && py < h {
                        img.put_pixel(px as u32, py as u32, col);
                    }
                }
            }
        }
    }
}

/// Render the heatmap over `map` (resized to `width`×`height` when it differs) or a grid
/// background, add `markers` (e.g. deaths), and write a PNG to `out`.
pub fn render(map: Option<&Path>, width: u32, height: u32, points: &[(f64, f64, f32)], markers: &[(f64, f64)], opts: RenderOptions, out: &Path) -> Result<HeatRenderReport> {
    let (w, h) = (width.clamp(16, MAX_DIM), height.clamp(16, MAX_DIM));
    let mut on_map = false;
    let mut img = match map {
        Some(p) => {
            let m = image::open(p).with_context(|| format!("reading level map {}", p.display()))?.to_rgba8();
            on_map = true;
            if m.dimensions() == (w, h) {
                m
            } else {
                imageops::resize(&m, w, h, imageops::FilterType::Triangle)
            }
        }
        None => background(w, h),
    };
    let grid = splat(points, w, h, opts.sigma_px);
    let norm = grid.normalized(opts.normalize);
    let gamma = if opts.gamma > 0.0 { opts.gamma } else { 1.0 };
    for (i, v) in norm.iter().enumerate() {
        if *v <= 0.002 {
            continue;
        }
        let (x, y) = (i as u32 % w, i as u32 / w);
        over(img.get_pixel_mut(x, y), ramp(v.powf(gamma)), opts.opacity);
    }
    for &(x, y) in markers {
        draw_marker(&mut img, x, y, 4);
    }
    if let Some(dir) = out.parent() {
        std::fs::create_dir_all(dir)?;
    }
    img.save_with_format(out, image::ImageFormat::Png).with_context(|| format!("writing {}", out.display()))?;
    Ok(HeatRenderReport {
        width: w,
        height: h,
        points: points.len(),
        markers: markers.len(),
        total_weight: points.iter().map(|p| p.2 as f64).sum(),
        peaks: grid.peaks(5, (opts.sigma_px * 3.0).max(8.0)),
        on_map,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bilinear_deposit_and_blur_preserve_mass() {
        let mut g = HeatGrid::new(64, 64);
        g.add_point(32.0, 32.0, 2.0); // between four pixel centres
        assert!((g.sum() - 2.0).abs() < 1e-6);
        assert!((g.get(31, 31) - 0.5).abs() < 1e-6 && (g.get(32, 32) - 0.5).abs() < 1e-6);
        g.add_point(10.5, 20.5, 1.0); // exactly on a pixel centre
        assert!((g.get(10, 20) - 1.0).abs() < 1e-6);
        g.blur(3.0);
        assert!((g.sum() - 3.0).abs() < 1e-4, "interior splats keep their mass: {}", g.sum());
        // off-image and invalid points are ignored; edge points lose what falls outside
        let mut e = HeatGrid::new(8, 8);
        e.add_point(-5.0, 2.0, 1.0);
        e.add_point(f64::NAN, 2.0, 1.0);
        e.add_point(3.0, 3.0, -1.0);
        assert_eq!(e.sum(), 0.0);
        e.add_point(0.5, 0.5, 1.0);
        e.blur(2.0);
        assert!(e.sum() < 1.0 && e.sum() > 0.2);
    }

    #[test]
    fn splat_peak_sits_on_the_point() {
        let g = splat(&[(20.5, 10.5, 1.0), (50.5, 40.5, 3.0)], 80, 60, 4.0);
        let p = g.peaks(5, 10.0);
        assert_eq!(p.len(), 2);
        assert_eq!((p[0].x, p[0].y, p[0].value), (50, 40, 1.0));
        assert_eq!((p[1].x, p[1].y), (20, 10));
        assert!((p[1].value - 1.0 / 3.0).abs() < 1e-3, "{}", p[1].value);
        // normalisation: max → exactly 1, percentile clips the hot spot
        let n = g.normalized(Normalize::Max);
        assert!((n.iter().copied().fold(0.0, f32::max) - 1.0).abs() < 1e-6);
        assert!(n.iter().all(|v| (0.0..=1.0).contains(v)));
        let r50 = g.reference(Normalize::Percentile(50.0));
        assert!(r50 > 0.0 && r50 < g.max());
        let clipped = g.normalized(Normalize::Percentile(50.0));
        assert!(clipped.iter().filter(|v| **v >= 1.0).count() > 1);
        assert!(HeatGrid::new(4, 4).normalized(Normalize::Max).iter().all(|v| *v == 0.0));
        assert!(HeatGrid::new(4, 4).peaks(3, 1.0).is_empty());
    }

    #[test]
    fn ramp_goes_cold_to_hot() {
        assert_eq!(ramp(0.0), [0, 0, 0, 0]);
        let lo = ramp(0.05);
        let hi = ramp(1.0);
        assert!(lo[2] > lo[0], "low values are blue: {lo:?}");
        assert_eq!(hi, [255, 26, 0, 255]);
        assert!(ramp(0.5)[1] > 200, "mid is green");
        assert!(ramp(0.3)[3] < ramp(0.9)[3], "alpha grows");
    }

    #[test]
    fn renders_over_a_map_and_alone() {
        let d = tempfile::tempdir().unwrap();
        let map = d.path().join("map.png");
        RgbaImage::from_pixel(100, 50, Rgba([200, 200, 200, 255])).save(&map).unwrap();
        let out = d.path().join("out/heat.png");
        let pts = [(50.0, 25.0, 5.0), (52.0, 25.0, 5.0), (10.0, 10.0, 1.0)];
        let r = render(Some(&map), 200, 100, &pts, &[(80.0, 80.0)], RenderOptions { sigma_px: 3.0, ..Default::default() }, &out).unwrap();
        assert!(r.on_map && r.points == 3 && r.markers == 1);
        assert_eq!(r.total_weight, 11.0);
        let img = image::open(&out).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (200, 100), "map resized to the transform's size");
        let hot = img.get_pixel(51, 25);
        assert!(hot[0] > 200 && hot[1] < 150, "hot spot is red-ish over the grey map: {hot:?}");
        assert_eq!(*img.get_pixel(150, 60), Rgba([200, 200, 200, 255]), "untouched map pixels stay");
        assert_eq!(*img.get_pixel(80, 80), Rgba([255, 255, 255, 255]), "marker centre");
        assert!(r.peaks[0].x.abs_diff(51) <= 1);
        // no map: grid background
        let r2 = render(None, 64, 64, &[], &[], RenderOptions::default(), &d.path().join("empty.png")).unwrap();
        assert!(!r2.on_map && r2.peaks.is_empty());
        assert!(render(Some(&d.path().join("missing.png")), 64, 64, &[], &[], RenderOptions::default(), &out).is_err());
    }
}
