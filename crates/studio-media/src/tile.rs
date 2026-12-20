//! Tiling checks for textures: does the image wrap without a visible seam, and
//! two ways to make it wrap (`mirror`, `blend`).
//!
//! * **Edge seam**: mean RGB step across the wrap (last column → first column,
//!   last row → first row) relative to the typical step between neighbouring
//!   interior columns/rows. ~1 means the wrap looks like any other pixel step.
//! * **Band drift**: mean-luminance jump between the two border bands (1/8 of
//!   the size) that meet at the wrap, relative to the jump between adjacent
//!   interior bands — lighting gradients make repetition obvious even when the
//!   edge pixels match.

use anyhow::{bail, Context, Result};
use image::{imageops, RgbaImage};
use serde::Serialize;
use std::path::Path;

/// Wrap step ≤ this × interior step counts as seamless.
pub const MAX_SEAM_RATIO: f32 = 2.0;
/// The luminance jump between the border bands that meet at the wrap may be this many times the
/// jump between adjacent interior bands (a lighting gradient makes repetition obvious even when
/// the edge pixels match)...
pub const MAX_DRIFT_RATIO: f32 = 3.0;
/// ...or this small in absolute terms (0-255).
pub const MIN_VISIBLE_DRIFT: f32 = 6.0;

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AxisSeam {
    /// Mean RGB step across the wrap.
    pub edge_step: f32,
    /// Mean RGB step between neighbouring interior pixels.
    pub interior_step: f32,
    pub ratio: f32,
    /// Mean-luminance jump between the border bands meeting at the wrap (0-255).
    pub band_drift: f32,
    /// `band_drift` / typical jump between adjacent interior bands.
    pub drift_ratio: f32,
    pub seamless: bool,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SeamReport {
    pub width: u32,
    pub height: u32,
    /// Left ↔ right wrap.
    pub horizontal: AxisSeam,
    /// Top ↔ bottom wrap.
    pub vertical: AxisSeam,
    pub tileable: bool,
    pub notes: Vec<String>,
}

fn px(img: &RgbaImage, x: u32, y: u32) -> [f32; 3] {
    let p = img.get_pixel(x, y).0;
    [p[0] as f32, p[1] as f32, p[2] as f32]
}

fn step(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).abs() + (a[1] - b[1]).abs() + (a[2] - b[2]).abs()) / 3.0
}

fn luma(p: [f32; 3]) -> f32 {
    0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2]
}

/// `transpose = false`: columns (left/right wrap); `true`: rows (top/bottom wrap).
fn axis(img: &RgbaImage, transpose: bool) -> AxisSeam {
    let (w, h) = img.dimensions();
    let (len, across) = if transpose { (h, w) } else { (w, h) };
    let at = |i: u32, j: u32| if transpose { px(img, j, i) } else { px(img, i, j) };
    let mut edge = 0.0f64;
    for j in 0..across {
        edge += step(at(len - 1, j), at(0, j)) as f64;
    }
    let edge = (edge / across as f64) as f32;
    // interior steps on up to 64 evenly spaced lines (all pairs on small images)
    let lines = (len - 1).min(64);
    let mut interior = 0.0f64;
    let mut n = 0u64;
    for k in 0..lines {
        let i = (k as u64 * (len as u64 - 2) / lines.max(1) as u64) as u32;
        for j in 0..across {
            interior += step(at(i, j), at(i + 1, j)) as f64;
            n += 1;
        }
    }
    let interior = (interior / n.max(1) as f64) as f32;
    let band = (len / 8).max(1);
    let mean = |start: u32, end: u32| {
        let mut s = 0.0f64;
        let mut c = 0u64;
        for i in start..end {
            for j in (0..across).step_by(((across / 128).max(1)) as usize) {
                s += luma(at(i, j)) as f64;
                c += 1;
            }
        }
        (s / c.max(1) as f64) as f32
    };
    let band_drift = (mean(len - band, len) - mean(0, band)).abs();
    // the same jump between adjacent bands at 7 interior positions
    let mut inner = 0.0f32;
    for k in 1..8u32 {
        let c = (k * len / 8).clamp(band, len - band);
        inner += (mean(c - band, c) - mean(c, c + band)).abs();
    }
    let inner = inner / 7.0;
    let drift_ratio = band_drift / inner.max(2.0);
    let ratio = edge / interior.max(1.0);
    AxisSeam {
        edge_step: round2(edge),
        interior_step: round2(interior),
        ratio: round2(ratio),
        band_drift: round2(band_drift),
        drift_ratio: round2(drift_ratio),
        seamless: ratio <= MAX_SEAM_RATIO && (band_drift <= MIN_VISIBLE_DRIFT || drift_ratio <= MAX_DRIFT_RATIO),
    }
}

fn round2(v: f32) -> f32 {
    (v * 100.0).round() / 100.0
}

pub fn check_image(img: &RgbaImage) -> Result<SeamReport> {
    let (w, h) = img.dimensions();
    if w < 8 || h < 8 {
        bail!("image is too small for a seam check ({w}x{h})");
    }
    let horizontal = axis(img, false);
    let vertical = axis(img, true);
    let mut notes = vec![];
    for (name, a) in [("left/right", &horizontal), ("top/bottom", &vertical)] {
        if a.ratio > MAX_SEAM_RATIO {
            notes.push(format!("{name} wrap shows a hard seam ({:.1}× the interior pixel step)", a.ratio));
        }
        if a.band_drift > MIN_VISIBLE_DRIFT && a.drift_ratio > MAX_DRIFT_RATIO {
            notes.push(format!("{name} borders differ in brightness by {:.0}/255 — a lighting gradient will make the repetition visible", a.band_drift));
        }
    }
    let tileable = horizontal.seamless && vertical.seamless;
    Ok(SeamReport { width: w, height: h, horizontal, vertical, tileable, notes })
}

pub fn check(path: &Path) -> Result<SeamReport> {
    let img = image::open(path).with_context(|| format!("open {}", path.display()))?.to_rgba8();
    check_image(&img)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TileMethod {
    /// 2×2 mirrored copy scaled back to the original size: always seamless, visibly symmetric.
    Mirror,
    /// Cross-fade a border band into the opposite edge (both axes), then rescale: keeps the look, softens the band.
    Blend,
}

impl TileMethod {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "mirror" => Some(TileMethod::Mirror),
            "blend" | "crossfade" => Some(TileMethod::Blend),
            _ => None,
        }
    }
}

fn mirror(img: &RgbaImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    let mut big = RgbaImage::new(w * 2, h * 2);
    let fh = imageops::flip_horizontal(img);
    let fv = imageops::flip_vertical(img);
    let fhv = imageops::flip_vertical(&fh);
    imageops::replace(&mut big, img, 0, 0);
    imageops::replace(&mut big, &fh, w as i64, 0);
    imageops::replace(&mut big, &fv, 0, h as i64);
    imageops::replace(&mut big, &fhv, w as i64, h as i64);
    imageops::resize(&big, w, h, imageops::FilterType::Lanczos3)
}

/// Cross-fade `band` columns: out(x) = lerp(in(W-band+x), in(x)) for x < band; width shrinks by `band`.
fn crossfade_columns(img: &RgbaImage, band: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let nw = w - band;
    let mut out = RgbaImage::new(nw, h);
    for y in 0..h {
        for x in 0..nw {
            let p = if x < band {
                let t = (x as f32 + 0.5) / band as f32;
                let t = t * t * (3.0 - 2.0 * t); // smoothstep
                let a = img.get_pixel(w - band + x, y).0;
                let b = img.get_pixel(x, y).0;
                let mut c = [0u8; 4];
                for k in 0..4 {
                    c[k] = (a[k] as f32 * (1.0 - t) + b[k] as f32 * t).round().clamp(0.0, 255.0) as u8;
                }
                image::Rgba(c)
            } else {
                *img.get_pixel(x, y)
            };
            out.put_pixel(x, y, p);
        }
    }
    out
}

fn transpose(img: &RgbaImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    let mut out = RgbaImage::new(h, w);
    for y in 0..h {
        for x in 0..w {
            out.put_pixel(y, x, *img.get_pixel(x, y));
        }
    }
    out
}

fn blend(img: &RgbaImage, band_pct: f32) -> RgbaImage {
    let (w, h) = img.dimensions();
    let bw = ((w as f32 * band_pct).round() as u32).clamp(1, w / 2);
    let bh = ((h as f32 * band_pct).round() as u32).clamp(1, h / 2);
    let a = crossfade_columns(img, bw);
    let b = transpose(&crossfade_columns(&transpose(&a), bh));
    // back to the original (usually power-of-two) size; the wrap stays continuous
    imageops::resize(&b, w, h, imageops::FilterType::CatmullRom)
}

/// Make `img` tile. `band_pct` (blend only): border band as a fraction of the size, 0.03..0.25.
pub fn make_tileable(img: &RgbaImage, method: TileMethod, band_pct: f32) -> RgbaImage {
    match method {
        TileMethod::Mirror => mirror(img),
        TileMethod::Blend => blend(img, band_pct.clamp(0.03, 0.25)),
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TileFix {
    pub method: TileMethod,
    pub output: std::path::PathBuf,
    pub before: SeamReport,
    pub after: SeamReport,
}

/// Write a tileable copy of `input` to `output` (PNG) and report the seam check before and after.
pub fn fix_file(input: &Path, output: &Path, method: TileMethod, band_pct: f32) -> Result<TileFix> {
    fix_file_with_preview(input, output, method, band_pct, |_, _| {})
}

/// Inspect the exact processing pixels after saving succeeds. The callback
/// cannot affect the repair result or require another decode of either path.
pub fn fix_file_with_preview(
    input: &Path,
    output: &Path,
    method: TileMethod,
    band_pct: f32,
    preview: impl FnOnce(&RgbaImage, &RgbaImage),
) -> Result<TileFix> {
    let img = image::open(input).with_context(|| format!("open {}", input.display()))?.to_rgba8();
    let before = check_image(&img)?;
    let out = make_tileable(&img, method, band_pct);
    let after = check_image(&out)?;
    if let Some(d) = output.parent() {
        std::fs::create_dir_all(d)?;
    }
    out.save_with_format(output, image::ImageFormat::Png).with_context(|| format!("write {}", output.display()))?;
    preview(&img, &out);
    Ok(TileFix { method, output: output.to_path_buf(), before, after })
}

/// Two repeats per axis make the join visible in both the input and repair.
/// Fit each tile before duplicating so resampling cannot smear a wrap boundary.
pub fn repeat_comparison(source: &RgbaImage, repaired: &RgbaImage) -> Result<Vec<u8>> {
    use image::{DynamicImage, ImageFormat, Rgba};
    anyhow::ensure!(source.dimensions() == repaired.dimensions(), "Texture sizes do not match");
    let (width, height) = source.dimensions();
    anyhow::ensure!(width > 0 && height > 0, "Empty texture");
    let longest = u64::from(width.max(height));
    let extent = |value| ((u64::from(value) * 384) / longest).max(1) as u32;
    let (tile_width, tile_height) = (extent(width), extent(height));
    let gap = 8;
    let mut canvas = RgbaImage::from_pixel(tile_width * 4 + gap, tile_height * 2, Rgba([24, 24, 28, 255]));
    for (offset, image) in [(0, source), (tile_width * 2 + gap, repaired)] {
        let tile = imageops::resize(image, tile_width, tile_height, imageops::FilterType::Nearest);
        for row in 0..2 {
            for col in 0..2 {
                imageops::replace(&mut canvas, &tile, (offset + tile_width * col).into(), (tile_height * row).into());
            }
        }
    }
    let mut bytes = std::io::Cursor::new(Vec::new());
    DynamicImage::ImageRgba8(canvas).write_to(&mut bytes, ImageFormat::Png)?;
    Ok(bytes.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Smooth periodic pattern: wraps perfectly.
    fn periodic(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let fx = (x as f32 / w as f32 * std::f32::consts::TAU * 3.0).sin();
            let fy = (y as f32 / h as f32 * std::f32::consts::TAU * 2.0).cos();
            let v = (128.0 + 60.0 * fx + 50.0 * fy) as u8;
            image::Rgba([v, v / 2 + 40, 255 - v, 255])
        })
    }

    /// Left-to-right gradient + noise-ish detail: a hard seam and band drift.
    fn gradient(w: u32, h: u32) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| {
            let base = 40.0 + 170.0 * x as f32 / w as f32;
            let d = (((x * 7919 + y * 104729) % 23) as f32) - 11.0;
            let v = (base + d).clamp(0.0, 255.0) as u8;
            image::Rgba([v, v, v, 255])
        })
    }

    #[test]
    fn comparison_keeps_wrap_boundaries_and_orders_original_before_repair() -> Result<()> {
        let source = RgbaImage::from_fn(4, 4, |x, y| image::Rgba([x as u8 * 50, y as u8 * 50, 0, 255]));
        let repaired = RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 200, 255]));
        let png = repeat_comparison(&source, &repaired)?;
        let comparison = image::load_from_memory(&png)?.to_rgba8();
        assert_eq!(comparison.dimensions(), (1544, 768));
        assert_eq!((comparison[(383, 383)].0, comparison[(384, 384)].0), ([150, 150, 0, 255], [0, 0, 0, 255]));
        assert_eq!(comparison[(768, 384)].0, [24, 24, 28, 255]);
        assert_eq!(comparison[(776, 384)].0, [0, 0, 200, 255]);
        assert!(repeat_comparison(&source, &RgbaImage::new(1, 1)).is_err());
        Ok(())
    }

    #[test]
    fn detects_seams() {
        let ok = check_image(&periodic(128, 96)).unwrap();
        assert!(ok.tileable, "{ok:?}");
        let bad = check_image(&gradient(128, 96)).unwrap();
        assert!(!bad.horizontal.seamless && bad.vertical.seamless, "{bad:?}");
        assert!(bad.notes.iter().any(|n| n.contains("left/right")));
        assert!(check_image(&RgbaImage::new(4, 4)).is_err());
    }

    #[test]
    fn fixes_make_it_tile() {
        let src = gradient(128, 128);
        for m in [TileMethod::Mirror, TileMethod::Blend] {
            let out = make_tileable(&src, m, 0.15);
            assert_eq!(out.dimensions(), (128, 128));
            let r = check_image(&out).unwrap();
            assert!(r.horizontal.ratio <= MAX_SEAM_RATIO, "{m:?}: {r:?}");
        }
        let m = check_image(&make_tileable(&src, TileMethod::Mirror, 0.0)).unwrap();
        assert!(m.tileable, "{m:?}");
        let d = tempfile::tempdir().unwrap();
        let input = d.path().join("in.png");
        src.save(&input).unwrap();
        let f = fix_file(&input, &d.path().join("out/in_tileable.png"), TileMethod::Mirror, 0.1).unwrap();
        assert!(!f.before.tileable && f.after.tileable && f.output.is_file());
        assert_eq!(TileMethod::parse("Blend"), Some(TileMethod::Blend));
    }
}
