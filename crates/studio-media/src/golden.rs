//! Golden-image comparison for screenshot regression tests (`Tests/Golden/`).
//!
//! A capture passes against its baseline when, outside the ignore masks,
//! * at most `max_changed_pct` % of the pixels differ perceptually (CIE76 ΔE in Lab above
//!   `delta_e`, or an alpha change above `alpha_tolerance`), and
//! * the mean structural similarity (SSIM on luma, 8×8 windows) is at least `min_ssim`.
//!
//! With `aa_tolerance` a differing pixel is forgiven when each image has a matching colour within
//! one pixel of the other's position — the 1-px edge jitter anti-aliasing and sub-pixel camera
//! differences produce. The heat-map shows real changes (red → yellow by ΔE), forgiven edge
//! pixels (teal) and masked regions (blue) over the dimmed capture.

use anyhow::{Context, Result};
use image::{imageops, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// A rectangle as fractions of the image (top-left origin): `[x, y, w, h]`, each 0..1.
pub type MaskRect = [f32; 4];

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CompareOptions {
    /// Per-pixel perceptual threshold (CIE76 ΔE; ~2.3 is a just-noticeable difference).
    pub delta_e: f32,
    /// Alpha delta (0..255) counted as a change.
    pub alpha_tolerance: u8,
    /// Fail when more than this percentage of the compared pixels differ.
    pub max_changed_pct: f32,
    /// Fail below this mean SSIM (1.0 = identical structure).
    pub min_ssim: f32,
    /// Forgive 1-px edge jitter (anti-aliasing).
    pub aa_tolerance: bool,
    /// Regions excluded from both metrics.
    pub masks: Vec<MaskRect>,
}

impl Default for CompareOptions {
    fn default() -> Self {
        Self { delta_e: 3.0, alpha_tolerance: 16, max_changed_pct: 0.2, min_ssim: 0.985, aa_tolerance: true, masks: vec![] }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GoldenDiff {
    pub baseline_size: (u32, u32),
    pub capture_size: (u32, u32),
    pub size_mismatch: bool,
    /// Pixels outside the masks.
    pub compared_pixels: u64,
    pub masked_pixels: u64,
    /// Perceptually different pixels (after the anti-aliasing allowance).
    pub changed_pixels: u64,
    /// Differing pixels forgiven as 1-px edge jitter.
    pub aa_pixels: u64,
    pub changed_pct: f32,
    pub mean_delta_e: f32,
    pub max_delta_e: f32,
    pub ssim: f32,
    /// `(x, y, w, h)` of the real changes in capture pixels.
    pub bbox: Option<(u32, u32, u32, u32)>,
    pub pass: bool,
    /// Why it failed (empty when it passed).
    pub reasons: Vec<String>,
}

impl GoldenDiff {
    pub fn describe(&self) -> String {
        if self.size_mismatch {
            return format!("size changed {}×{} → {}×{}", self.baseline_size.0, self.baseline_size.1, self.capture_size.0, self.capture_size.1);
        }
        let mut s = format!("{:.2}% changed · SSIM {:.4} · mean ΔE {:.2}", self.changed_pct, self.ssim, self.mean_delta_e);
        if self.aa_pixels > 0 {
            s += &format!(" · {} edge px forgiven", self.aa_pixels);
        }
        if let Some((x, y, w, h)) = self.bbox {
            s += &format!(" · change in {w}×{h} at ({x}, {y})");
        }
        s
    }
}

pub struct GoldenComparison {
    pub diff: GoldenDiff,
    pub heatmap: RgbaImage,
}

// ---------------------------------------------------------------- colour

fn srgb_lut() -> &'static [f32; 256] {
    static LUT: std::sync::OnceLock<[f32; 256]> = std::sync::OnceLock::new();
    LUT.get_or_init(|| {
        let mut t = [0f32; 256];
        for (i, v) in t.iter_mut().enumerate() {
            let c = i as f32 / 255.0;
            *v = if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        }
        t
    })
}

/// sRGB (8-bit) → CIE L*a*b* (D65).
pub fn srgb_to_lab(p: [u8; 3]) -> [f32; 3] {
    let lut = srgb_lut();
    let (r, g, b) = (lut[p[0] as usize], lut[p[1] as usize], lut[p[2] as usize]);
    let x = (0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b) / 0.950_47;
    let y = 0.212_672_9 * r + 0.715_152_2 * g + 0.072_175 * b;
    let z = (0.019_333_9 * r + 0.119_192 * g + 0.950_304_1 * b) / 1.088_83;
    let f = |t: f32| if t > 216.0 / 24389.0 { t.cbrt() } else { (24389.0 / 27.0 * t + 16.0) / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// CIE76 colour difference.
pub fn delta_e76(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn lab_image(img: &RgbaImage) -> Vec<[f32; 3]> {
    img.pixels().map(|p| srgb_to_lab([p.0[0], p.0[1], p.0[2]])).collect()
}

fn luma(p: &Rgba<u8>) -> f32 {
    0.299 * p.0[0] as f32 + 0.587 * p.0[1] as f32 + 0.114 * p.0[2] as f32
}

// ---------------------------------------------------------------- masks

/// Pixel mask (`true` = ignored) for fractional rects.
pub fn mask_pixels(w: u32, h: u32, rects: &[MaskRect]) -> Vec<bool> {
    let mut m = vec![false; (w as usize) * (h as usize)];
    for r in rects {
        let clamp = |v: f32| v.clamp(0.0, 1.0);
        let (x0, y0) = ((clamp(r[0]) * w as f32).floor() as u32, (clamp(r[1]) * h as f32).floor() as u32);
        let (x1, y1) = ((clamp(r[0] + r[2]) * w as f32).ceil() as u32, (clamp(r[1] + r[3]) * h as f32).ceil() as u32);
        for y in y0..y1.min(h) {
            for x in x0..x1.min(w) {
                m[(y * w + x) as usize] = true;
            }
        }
    }
    m
}

// ---------------------------------------------------------------- SSIM

/// Mean SSIM on luma over 8×8 windows (stride 4); windows that are mostly masked are skipped.
pub fn ssim(a: &RgbaImage, b: &RgbaImage, mask: &[bool]) -> f32 {
    let (w, h) = a.dimensions();
    if (w, h) != b.dimensions() || w == 0 || h == 0 {
        return 0.0;
    }
    let la: Vec<f32> = a.pixels().map(luma).collect();
    let lb: Vec<f32> = b.pixels().map(luma).collect();
    let (c1, c2) = ((0.01f32 * 255.0).powi(2), (0.03f32 * 255.0).powi(2));
    let win = 8u32.min(w).min(h);
    let stride = (win / 2).max(1);
    let (mut sum, mut n) = (0f64, 0u64);
    let mut y = 0;
    while y + win <= h {
        let mut x = 0;
        while x + win <= w {
            let (mut ma, mut mb, mut cnt, mut masked) = (0f32, 0f32, 0f32, 0u32);
            for yy in y..y + win {
                for xx in x..x + win {
                    let i = (yy * w + xx) as usize;
                    if mask[i] {
                        masked += 1;
                        continue;
                    }
                    ma += la[i];
                    mb += lb[i];
                    cnt += 1.0;
                }
            }
            if masked * 2 <= win * win && cnt > 0.0 {
                ma /= cnt;
                mb /= cnt;
                let (mut va, mut vb, mut cov) = (0f32, 0f32, 0f32);
                for yy in y..y + win {
                    for xx in x..x + win {
                        let i = (yy * w + xx) as usize;
                        if mask[i] {
                            continue;
                        }
                        let (da, db) = (la[i] - ma, lb[i] - mb);
                        va += da * da;
                        vb += db * db;
                        cov += da * db;
                    }
                }
                let d = (cnt - 1.0).max(1.0);
                let (va, vb, cov) = (va / d, vb / d, cov / d);
                let s = ((2.0 * ma * mb + c1) * (2.0 * cov + c2)) / ((ma * ma + mb * mb + c1) * (va + vb + c2));
                sum += s as f64;
                n += 1;
            }
            x += stride;
        }
        y += stride;
    }
    if n == 0 {
        1.0
    } else {
        (sum / n as f64) as f32
    }
}

// ---------------------------------------------------------------- compare

/// Compare a capture against its baseline.
pub fn compare(baseline: &RgbaImage, capture: &RgbaImage, opts: &CompareOptions) -> GoldenComparison {
    let (w, h) = capture.dimensions();
    let size_mismatch = baseline.dimensions() != (w, h);
    let resized;
    let base = if size_mismatch {
        resized = imageops::resize(baseline, w.max(1), h.max(1), imageops::FilterType::Triangle);
        &resized
    } else {
        baseline
    };
    let mask = mask_pixels(w, h, &opts.masks);
    let la = lab_image(base);
    let lb = lab_image(capture);
    let idx = |x: u32, y: u32| (y * w + x) as usize;
    let differs = |i: usize, j: usize| -> bool {
        delta_e76(la[i], lb[j]) > opts.delta_e || base.as_raw()[i * 4 + 3].abs_diff(capture.as_raw()[j * 4 + 3]) > opts.alpha_tolerance
    };
    // does `img_lab[at]`'s neighbourhood (3×3) contain a match for colour `c`?
    let near = |labs: &[[f32; 3]], alphas: &[u8], x: u32, y: u32, c: [f32; 3], alpha: u8| -> bool {
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                let (nx, ny) = (x as i32 + dx, y as i32 + dy);
                if nx < 0 || ny < 0 || nx >= w as i32 || ny >= h as i32 {
                    continue;
                }
                let k = idx(nx as u32, ny as u32);
                if delta_e76(labs[k], c) <= opts.delta_e && alphas[k * 4 + 3].abs_diff(alpha) <= opts.alpha_tolerance {
                    return true;
                }
            }
        }
        false
    };
    let (ra, rb) = (base.as_raw(), capture.as_raw());
    let mut heat = RgbaImage::new(w, h);
    let (mut compared, mut masked, mut changed, mut aa) = (0u64, 0u64, 0u64, 0u64);
    let (mut sum_de, mut max_de) = (0f64, 0f32);
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for y in 0..h {
        for x in 0..w {
            let i = idx(x, y);
            let pn = capture.get_pixel(x, y);
            let g = (24.0 + luma(pn) * (pn.0[3] as f32 / 255.0) * 0.3) as u8;
            if mask[i] {
                masked += 1;
                heat.put_pixel(x, y, Rgba([g / 2, g / 2, (g as u16 + 70).min(255) as u8, 255]));
                continue;
            }
            compared += 1;
            let de = delta_e76(la[i], lb[i]);
            sum_de += de as f64;
            max_de = max_de.max(de);
            let px = if differs(i, i) {
                let forgiven = opts.aa_tolerance && near(&lb, rb, x, y, la[i], ra[i * 4 + 3]) && near(&la, ra, x, y, lb[i], rb[i * 4 + 3]);
                if forgiven {
                    aa += 1;
                    Rgba([g / 2, (g as u16 + 90).min(255) as u8, (g as u16 + 80).min(255) as u8, 255])
                } else {
                    changed += 1;
                    (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
                    let t = (de / 50.0).clamp(0.0, 1.0);
                    Rgba([255, (64.0 + 191.0 * t) as u8, (32.0 * (1.0 - t)) as u8, 255])
                }
            } else {
                Rgba([g, g, g, 255])
            };
            heat.put_pixel(x, y, px);
        }
    }
    let changed_pct = if compared == 0 { 0.0 } else { changed as f32 * 100.0 / compared as f32 };
    let s = if size_mismatch { 0.0 } else { ssim(base, capture, &mask) };
    let mut reasons = vec![];
    if size_mismatch {
        reasons.push(format!("capture is {}×{}, baseline {}×{}", w, h, baseline.width(), baseline.height()));
    }
    if changed_pct > opts.max_changed_pct {
        reasons.push(format!("{changed_pct:.2}% of pixels changed (limit {:.2}%)", opts.max_changed_pct));
    }
    if !size_mismatch && s < opts.min_ssim {
        reasons.push(format!("SSIM {s:.4} below {:.4}", opts.min_ssim));
    }
    let diff = GoldenDiff {
        baseline_size: baseline.dimensions(),
        capture_size: (w, h),
        size_mismatch,
        compared_pixels: compared,
        masked_pixels: masked,
        changed_pixels: changed,
        aa_pixels: aa,
        changed_pct,
        mean_delta_e: if compared == 0 { 0.0 } else { (sum_de / compared as f64) as f32 },
        max_delta_e: max_de,
        ssim: s,
        bbox: (changed > 0).then(|| (x0, y0, x1 - x0 + 1, y1 - y0 + 1)),
        pass: reasons.is_empty(),
        reasons,
    };
    GoldenComparison { diff, heatmap: heat }
}

/// Compare two PNG files; writes the heat-map to `heatmap_out` when given.
pub fn compare_files(baseline: &Path, capture: &Path, opts: &CompareOptions, heatmap_out: Option<&Path>) -> Result<GoldenDiff> {
    let a = image::open(baseline).with_context(|| format!("reading baseline {}", baseline.display()))?.to_rgba8();
    compare_with_bytes(&a, capture, opts, heatmap_out)
}

/// [`compare_files`] with the baseline already decoded (e.g. read from git).
pub fn compare_with_bytes(baseline: &RgbaImage, capture: &Path, opts: &CompareOptions, heatmap_out: Option<&Path>) -> Result<GoldenDiff> {
    let b = image::open(capture).with_context(|| format!("reading capture {}", capture.display()))?.to_rgba8();
    let c = compare(baseline, &b, opts);
    if let Some(out) = heatmap_out {
        if let Some(dir) = out.parent() {
            std::fs::create_dir_all(dir)?;
        }
        c.heatmap.save(out).with_context(|| format!("writing {}", out.display()))?;
    }
    Ok(c.diff)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A grey image with a dark vertical bar at `bar_x..bar_x+4` and a soft (anti-aliased) left edge.
    fn scene(w: u32, h: u32, bar_x: u32) -> RgbaImage {
        let mut img = RgbaImage::from_pixel(w, h, Rgba([180, 180, 180, 255]));
        for y in 0..h {
            img.put_pixel(bar_x.saturating_sub(1), y, Rgba([120, 120, 120, 255]));
            for x in bar_x..(bar_x + 4).min(w) {
                img.put_pixel(x, y, Rgba([40, 40, 60, 255]));
            }
        }
        img
    }

    #[test]
    fn lab_and_delta_e() {
        assert!(srgb_to_lab([255, 255, 255])[0] > 99.9);
        assert!(srgb_to_lab([0, 0, 0])[0].abs() < 1e-3);
        let red = srgb_to_lab([255, 0, 0]);
        assert!((red[0] - 53.24).abs() < 0.1 && (red[1] - 80.09).abs() < 0.2, "{red:?}");
        assert!(delta_e76(srgb_to_lab([100, 100, 100]), srgb_to_lab([101, 100, 100])) < 1.0);
        assert!(delta_e76(srgb_to_lab([100, 100, 100]), srgb_to_lab([160, 100, 100])) > 20.0);
    }

    #[test]
    fn identical_images_pass_with_perfect_ssim() {
        let a = scene(64, 32, 20);
        let c = compare(&a, &a, &CompareOptions::default());
        assert!(c.diff.pass);
        assert_eq!((c.diff.changed_pixels, c.diff.aa_pixels), (0, 0));
        assert!((c.diff.ssim - 1.0).abs() < 1e-4);
        assert_eq!(c.diff.compared_pixels, 64 * 32);
    }

    #[test]
    fn one_pixel_edge_shift_is_forgiven_only_with_aa_tolerance() {
        let a = scene(64, 32, 20);
        let b = scene(64, 32, 21);
        let strict = compare(&a, &b, &CompareOptions { aa_tolerance: false, ..Default::default() });
        assert!(strict.diff.changed_pixels > 0);
        let lenient = compare(&a, &b, &CompareOptions { min_ssim: 0.5, ..Default::default() });
        assert_eq!(lenient.diff.changed_pixels, 0, "{:?}", lenient.diff);
        assert!(lenient.diff.aa_pixels > 0);
        assert!(lenient.diff.pass);
        // a 3-px shift is a real change
        let moved = compare(&a, &scene(64, 32, 24), &CompareOptions::default());
        assert!(moved.diff.changed_pixels > 0 && !moved.diff.pass);
    }

    #[test]
    fn colour_change_fails_with_reasons_and_bbox() {
        let a = scene(64, 32, 20);
        let mut b = a.clone();
        for y in 4..12 {
            for x in 40..56 {
                b.put_pixel(x, y, Rgba([200, 60, 60, 255]));
            }
        }
        let c = compare(&a, &b, &CompareOptions::default());
        assert!(!c.diff.pass);
        assert_eq!(c.diff.changed_pixels, 16 * 8);
        assert_eq!(c.diff.bbox, Some((40, 4, 16, 8)));
        assert!(c.diff.reasons.iter().any(|r| r.contains("pixels changed")), "{:?}", c.diff.reasons);
        assert!(c.diff.ssim < 1.0);
        assert_eq!(c.heatmap.get_pixel(41, 5).0[0], 255);
        assert!(c.diff.describe().contains("changed"));
    }

    #[test]
    fn masked_region_is_ignored() {
        let a = scene(64, 32, 20);
        let mut b = a.clone();
        for y in 0..8 {
            for x in 48..64 {
                b.put_pixel(x, y, Rgba([255, 255, 0, 255])); // e.g. an FPS counter
            }
        }
        let opts = CompareOptions { masks: vec![[0.75, 0.0, 0.25, 0.25]], ..Default::default() };
        let c = compare(&a, &b, &opts);
        assert!(c.diff.pass, "{:?}", c.diff);
        assert_eq!(c.diff.masked_pixels, 16 * 8);
        assert_eq!(c.diff.compared_pixels, 64 * 32 - 16 * 8);
        assert!(c.heatmap.get_pixel(60, 2).0[2] > c.heatmap.get_pixel(60, 2).0[0], "masked pixels are tinted blue");
        assert!(!compare(&a, &b, &CompareOptions::default()).diff.pass);
    }

    #[test]
    fn size_mismatch_and_files() {
        let a = scene(64, 32, 20);
        let b = scene(32, 16, 10);
        let c = compare(&a, &b, &CompareOptions::default());
        assert!(c.diff.size_mismatch && !c.diff.pass);
        assert!(c.diff.describe().starts_with("size changed"));
        let d = tempfile::tempdir().unwrap();
        let (pa, pb, ph) = (d.path().join("a.png"), d.path().join("b.png"), d.path().join("out/heat.png"));
        a.save(&pa).unwrap();
        a.save(&pb).unwrap();
        let r = compare_files(&pa, &pb, &CompareOptions::default(), Some(&ph)).unwrap();
        assert!(r.pass && ph.is_file());
        assert!(compare_files(&d.path().join("missing.png"), &pb, &CompareOptions::default(), None).is_err());
    }

    #[test]
    fn subtle_noise_passes_but_structure_change_lowers_ssim() {
        let a = scene(64, 64, 30);
        let mut noisy = a.clone();
        for (i, p) in noisy.pixels_mut().enumerate() {
            if i % 7 == 0 {
                p.0[0] = p.0[0].saturating_add(1);
            }
        }
        assert!(compare(&a, &noisy, &CompareOptions::default()).diff.pass);
        let flat = RgbaImage::from_pixel(64, 64, Rgba([180, 180, 180, 255]));
        let c = compare(&a, &flat, &CompareOptions { max_changed_pct: 100.0, ..Default::default() });
        assert!(c.diff.ssim < 0.985 && !c.diff.pass);
        assert!(c.diff.reasons.iter().any(|r| r.contains("SSIM")));
    }
}
