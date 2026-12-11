//! Accessibility primitives: colour-vision-deficiency simulation, WCAG 2.x
//! contrast, USS/CSS colour parsing and photosensitive flash detection.
//!
//! * **CVD simulation** — Machado, Oliveira & Fernandes (2009), "A Physiologically-based
//!   Model for Simulation of Color Vision Deficiency", severity 1.0 matrices for
//!   protanopia / deuteranopia / tritanopia, applied to *linear* RGB (sRGB decoded first,
//!   re-encoded after). Achromatopsia is the Rec. 709 relative luminance.
//! * **Contrast** — WCAG 2.2 relative luminance and contrast ratio; AA ≥ 4.5 (normal) /
//!   3.0 (large), AAA ≥ 7.0 / 4.5. Large text = ≥ 18 pt (24 px) or ≥ 14 pt (≈ 18.66 px) bold.
//! * **Flashes** — WCAG 2.3.1 "general flash": a pair of opposing relative-luminance
//!   changes of ≥ 10 % where the darker state is < 0.80, more than 3 per second. The frame
//!   is split into a 3×3 grid (one cell ≈ a 10° visual field at typical viewing distance,
//!   the 341×256 px reference of a 1024×768 screen); a cell fails when ≥ 25 % of it flashes
//!   faster than the limit. Red-flash (saturated red) analysis is not implemented.

use image::{Rgba, RgbaImage};
use serde::Serialize;

// ---------------------------------------------------------------- sRGB transfer

/// sRGB 8-bit → linear 0..1.
pub fn srgb_to_linear(c: u8) -> f32 {
    LUT.with(|l| l[c as usize])
}

thread_local! {
    static LUT: [f32; 256] = {
        let mut t = [0f32; 256];
        for (i, v) in t.iter_mut().enumerate() {
            let c = i as f32 / 255.0;
            *v = if c <= 0.04045 { c / 12.92 } else { ((c + 0.055) / 1.055).powf(2.4) };
        }
        t
    };
}

/// Linear 0..1 → sRGB 8-bit (clamped).
pub fn linear_to_srgb(v: f32) -> u8 {
    let v = v.clamp(0.0, 1.0);
    let s = if v <= 0.003_130_8 { v * 12.92 } else { 1.055 * v.powf(1.0 / 2.4) - 0.055 };
    (s * 255.0 + 0.5).floor().clamp(0.0, 255.0) as u8
}

// ---------------------------------------------------------------- CVD simulation

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Cvd {
    Protanopia,
    Deuteranopia,
    Tritanopia,
    Achromatopsia,
}

impl Cvd {
    pub const ALL: [Cvd; 4] = [Cvd::Protanopia, Cvd::Deuteranopia, Cvd::Tritanopia, Cvd::Achromatopsia];

    pub fn label(self) -> &'static str {
        match self {
            Cvd::Protanopia => "Protanopia (no red cones)",
            Cvd::Deuteranopia => "Deuteranopia (no green cones)",
            Cvd::Tritanopia => "Tritanopia (no blue cones)",
            Cvd::Achromatopsia => "Achromatopsia (no colour)",
        }
    }

    pub fn slug(self) -> &'static str {
        match self {
            Cvd::Protanopia => "protanopia",
            Cvd::Deuteranopia => "deuteranopia",
            Cvd::Tritanopia => "tritanopia",
            Cvd::Achromatopsia => "achromatopsia",
        }
    }

    /// Linear-RGB matrix (row-major). Machado 2009, severity 1.0.
    pub fn matrix(self) -> [[f32; 3]; 3] {
        match self {
            Cvd::Protanopia => [[0.152_286, 1.052_583, -0.204_868], [0.114_503, 0.786_281, 0.099_216], [-0.003_882, -0.048_116, 1.051_998]],
            Cvd::Deuteranopia => [[0.367_322, 0.860_646, -0.227_968], [0.280_085, 0.672_501, 0.047_413], [-0.011_820, 0.042_940, 0.968_881]],
            Cvd::Tritanopia => [[1.255_528, -0.076_749, -0.178_779], [-0.078_411, 0.930_809, 0.147_602], [0.004_733, 0.691_367, 0.303_900]],
            Cvd::Achromatopsia => {
                let r = [0.2126, 0.7152, 0.0722];
                [r, r, r]
            }
        }
    }
}

/// Simulate one linear-RGB colour.
pub fn simulate_linear(rgb: [f32; 3], cvd: Cvd) -> [f32; 3] {
    let m = cvd.matrix();
    let mut out = [0f32; 3];
    for (o, row) in out.iter_mut().zip(m.iter()) {
        *o = (row[0] * rgb[0] + row[1] * rgb[1] + row[2] * rgb[2]).clamp(0.0, 1.0);
    }
    out
}

/// Simulate one sRGB colour.
pub fn simulate_srgb(c: [u8; 3], cvd: Cvd) -> [u8; 3] {
    let lin = [srgb_to_linear(c[0]), srgb_to_linear(c[1]), srgb_to_linear(c[2])];
    let s = simulate_linear(lin, cvd);
    [linear_to_srgb(s[0]), linear_to_srgb(s[1]), linear_to_srgb(s[2])]
}

/// Simulate a whole image (alpha kept). Colours are cached per pixel value.
pub fn simulate_image(img: &RgbaImage, cvd: Cvd) -> RgbaImage {
    let mut out = img.clone();
    let mut cache: std::collections::HashMap<[u8; 3], [u8; 3]> = std::collections::HashMap::new();
    for p in out.pixels_mut() {
        let key = [p[0], p[1], p[2]];
        let s = *cache.entry(key).or_insert_with(|| simulate_srgb(key, cvd));
        *p = Rgba([s[0], s[1], s[2], p[3]]);
    }
    out
}

/// Original + the four simulations as a 2-column grid:
/// `[original, protanopia] / [deuteranopia, tritanopia] / [achromatopsia, —]`.
/// Large inputs are downscaled so each tile is at most `max_tile_w` wide.
pub fn cvd_sheet(img: &RgbaImage, max_tile_w: u32) -> RgbaImage {
    let src = if img.width() > max_tile_w && max_tile_w > 0 {
        let h = (img.height() as u64 * max_tile_w as u64 / img.width() as u64).max(1) as u32;
        image::imageops::resize(img, max_tile_w, h, image::imageops::FilterType::Triangle)
    } else {
        img.clone()
    };
    let (w, h) = src.dimensions();
    let gap = 6;
    let mut sheet = RgbaImage::from_pixel(w * 2 + gap, h * 3 + gap * 2, Rgba([24, 26, 31, 255]));
    let tiles: Vec<RgbaImage> = std::iter::once(src.clone()).chain(Cvd::ALL.iter().map(|c| simulate_image(&src, *c))).collect();
    for (i, t) in tiles.iter().enumerate() {
        let (col, row) = ((i % 2) as u32, (i / 2) as u32);
        image::imageops::overlay(&mut sheet, t, (col * (w + gap)) as i64, (row * (h + gap)) as i64);
    }
    sheet
}

// ---------------------------------------------------------------- colours + contrast

/// Parse a USS/CSS colour: `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb(r,g,b)`,
/// `rgba(r,g,b,a)` (a 0..1), and CSS named colours (common subset) incl. `transparent`.
/// Returns sRGB 0..255 components plus alpha 0..1.
pub fn parse_color(s: &str) -> Option<[f32; 4]> {
    let s = s.trim().to_ascii_lowercase();
    if let Some(hex) = s.strip_prefix('#') {
        let d: Vec<u8> = hex.chars().map(|c| c.to_digit(16).map(|v| v as u8)).collect::<Option<_>>()?;
        let (r, g, b, a) = match d.len() {
            3 => (d[0] * 17, d[1] * 17, d[2] * 17, 255),
            4 => (d[0] * 17, d[1] * 17, d[2] * 17, d[3] * 17),
            6 => (d[0] * 16 + d[1], d[2] * 16 + d[3], d[4] * 16 + d[5], 255),
            8 => (d[0] * 16 + d[1], d[2] * 16 + d[3], d[4] * 16 + d[5], d[6] * 16 + d[7]),
            _ => return None,
        };
        return Some([r as f32, g as f32, b as f32, a as f32 / 255.0]);
    }
    if let Some(inner) = s.strip_prefix("rgba(").or_else(|| s.strip_prefix("rgb(")).and_then(|r| r.strip_suffix(')')) {
        let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
        if parts.len() < 3 {
            return None;
        }
        let comp = |p: &str| -> Option<f32> {
            match p.strip_suffix('%') {
                Some(pct) => pct.trim().parse::<f32>().ok().map(|v| v * 2.55),
                None => p.parse::<f32>().ok(),
            }
        };
        let a = match parts.get(3) {
            Some(p) => match p.strip_suffix('%') {
                Some(pct) => pct.trim().parse::<f32>().ok()? / 100.0,
                None => p.parse::<f32>().ok()?,
            },
            None => 1.0,
        };
        return Some([comp(parts[0])?.clamp(0.0, 255.0), comp(parts[1])?.clamp(0.0, 255.0), comp(parts[2])?.clamp(0.0, 255.0), a.clamp(0.0, 1.0)]);
    }
    let named: &[(&str, [u8; 3])] = &[
        ("black", [0, 0, 0]),
        ("white", [255, 255, 255]),
        ("red", [255, 0, 0]),
        ("green", [0, 128, 0]),
        ("lime", [0, 255, 0]),
        ("blue", [0, 0, 255]),
        ("yellow", [255, 255, 0]),
        ("cyan", [0, 255, 255]),
        ("aqua", [0, 255, 255]),
        ("magenta", [255, 0, 255]),
        ("fuchsia", [255, 0, 255]),
        ("gray", [128, 128, 128]),
        ("grey", [128, 128, 128]),
        ("silver", [192, 192, 192]),
        ("maroon", [128, 0, 0]),
        ("olive", [128, 128, 0]),
        ("navy", [0, 0, 128]),
        ("purple", [128, 0, 128]),
        ("teal", [0, 128, 128]),
        ("orange", [255, 165, 0]),
        ("darkgray", [169, 169, 169]),
        ("darkgrey", [169, 169, 169]),
        ("lightgray", [211, 211, 211]),
        ("lightgrey", [211, 211, 211]),
        ("dimgray", [105, 105, 105]),
        ("gold", [255, 215, 0]),
        ("pink", [255, 192, 203]),
        ("brown", [165, 42, 42]),
    ];
    if s == "transparent" {
        return Some([0.0, 0.0, 0.0, 0.0]);
    }
    named.iter().find(|(n, _)| *n == s).map(|(_, c)| [c[0] as f32, c[1] as f32, c[2] as f32, 1.0])
}

/// `#RRGGBB` / `#RRGGBBAA` (alpha only when < 1).
pub fn hex(c: [f32; 4]) -> String {
    let b = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    if c[3] < 0.999 {
        format!("#{:02X}{:02X}{:02X}{:02X}", b(c[0]), b(c[1]), b(c[2]), (c[3] * 255.0).round() as u8)
    } else {
        format!("#{:02X}{:02X}{:02X}", b(c[0]), b(c[1]), b(c[2]))
    }
}

/// Alpha-composite `fg` (with alpha) over an opaque `bg` (sRGB space, as browsers do).
pub fn composite(fg: [f32; 4], bg: [f32; 3]) -> [f32; 3] {
    let a = fg[3].clamp(0.0, 1.0);
    [fg[0] * a + bg[0] * (1.0 - a), fg[1] * a + bg[1] * (1.0 - a), fg[2] * a + bg[2] * (1.0 - a)]
}

/// WCAG relative luminance of an sRGB colour (components 0..255).
pub fn relative_luminance(c: [f32; 3]) -> f32 {
    let lin = |v: f32| {
        let s = (v / 255.0).clamp(0.0, 1.0);
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    };
    0.2126 * lin(c[0]) + 0.7152 * lin(c[1]) + 0.0722 * lin(c[2])
}

/// WCAG contrast ratio (1..21).
pub fn contrast_ratio(a: [f32; 3], b: [f32; 3]) -> f32 {
    let (la, lb) = (relative_luminance(a), relative_luminance(b));
    let (hi, lo) = if la > lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

/// WCAG "large scale" text: ≥ 18 pt (24 CSS px) or ≥ 14 pt bold (≈ 18.66 px).
pub fn is_large_text(font_px: f32, bold: bool) -> bool {
    font_px >= 24.0 || (bold && font_px >= 18.66)
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContrastVerdict {
    pub ratio: f32,
    pub large: bool,
    pub aa: bool,
    pub aaa: bool,
    /// Minimum ratio for AA at this size.
    pub required_aa: f32,
}

pub fn wcag(ratio: f32, large: bool) -> ContrastVerdict {
    let (aa_min, aaa_min) = if large { (3.0, 4.5) } else { (4.5, 7.0) };
    // WCAG compares the unrounded ratio; allow float noise only.
    let ok = |min: f32| ratio + 1e-4 >= min;
    ContrastVerdict { ratio: (ratio * 100.0).round() / 100.0, large, aa: ok(aa_min), aaa: ok(aaa_min), required_aa: aa_min }
}

/// Measure contrast of a rendered text box in a screenshot: the background is the
/// median luminance of the box, the text colour is the pixel cluster farthest from it
/// (5th or 95th luminance percentile). Robust to textured/gradient panels.
pub fn measured_contrast(img: &RgbaImage, x: u32, y: u32, w: u32, h: u32) -> Option<f32> {
    let (iw, ih) = img.dimensions();
    if w == 0 || h == 0 || x >= iw || y >= ih {
        return None;
    }
    let (x1, y1) = ((x + w).min(iw), (y + h).min(ih));
    let mut lum: Vec<f32> = Vec::with_capacity(((x1 - x) * (y1 - y)) as usize);
    for yy in y..y1 {
        for xx in x..x1 {
            let p = img.get_pixel(xx, yy);
            lum.push(relative_luminance([p[0] as f32, p[1] as f32, p[2] as f32]));
        }
    }
    if lum.len() < 16 {
        return None;
    }
    lum.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pick = |q: f32| lum[((lum.len() - 1) as f32 * q).round() as usize];
    let (bg, lo, hi) = (pick(0.5), pick(0.05), pick(0.95));
    let fg = if (hi - bg).abs() > (bg - lo).abs() { hi } else { lo };
    let (a, b) = if fg > bg { (fg, bg) } else { (bg, fg) };
    Some((a + 0.05) / (b + 0.05))
}

// ---------------------------------------------------------------- colour confusion

/// CIE L*a*b* (D65) of an sRGB colour.
pub fn lab(c: [u8; 3]) -> [f32; 3] {
    let (r, g, b) = (srgb_to_linear(c[0]), srgb_to_linear(c[1]), srgb_to_linear(c[2]));
    let x = (0.412_456_4 * r + 0.357_576_1 * g + 0.180_437_5 * b) / 0.950_47;
    let y = 0.212_672_9 * r + 0.715_152_2 * g + 0.072_175 * b;
    let z = (0.019_333_9 * r + 0.119_192 * g + 0.950_304_1 * b) / 1.088_83;
    let f = |t: f32| if t > 0.008_856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

/// CIE76 ΔE.
pub fn delta_e(a: [u8; 3], b: [u8; 3]) -> f32 {
    let (x, y) = (lab(a), lab(b));
    ((x[0] - y[0]).powi(2) + (x[1] - y[1]).powi(2) + (x[2] - y[2]).powi(2)).sqrt()
}

/// Up to `k` dominant colours (4-bit/channel histogram, ≥ 1 % coverage each), most common first.
pub fn dominant_colors(img: &RgbaImage, k: usize) -> Vec<([u8; 3], f32)> {
    let mut bins: std::collections::HashMap<u16, (u64, [u64; 3])> = std::collections::HashMap::new();
    let mut total = 0u64;
    let step = ((img.width().max(img.height()) / 320).max(1)) as usize;
    for y in (0..img.height()).step_by(step) {
        for x in (0..img.width()).step_by(step) {
            let p = img.get_pixel(x, y);
            if p[3] < 128 {
                continue;
            }
            let key = ((p[0] as u16 >> 4) << 8) | ((p[1] as u16 >> 4) << 4) | (p[2] as u16 >> 4);
            let e = bins.entry(key).or_insert((0, [0; 3]));
            e.0 += 1;
            for c in 0..3 {
                e.1[c] += p[c] as u64;
            }
            total += 1;
        }
    }
    let mut v: Vec<([u8; 3], f32)> = bins
        .values()
        .map(|(n, s)| ([(s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8], *n as f32 / total.max(1) as f32))
        .filter(|(_, f)| *f >= 0.01)
        .collect();
    v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
    // merge near-duplicates so neighbouring bins don't count as "pairs"
    let mut out: Vec<([u8; 3], f32)> = vec![];
    for (c, f) in v {
        match out.iter_mut().find(|(o, _)| delta_e(*o, c) < 8.0) {
            Some(o) => o.1 += f,
            None => out.push((c, f)),
        }
    }
    out.truncate(k);
    out
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfusablePair {
    pub cvd: Cvd,
    pub a: String,
    pub b: String,
    pub delta_e_original: f32,
    pub delta_e_simulated: f32,
    /// Smaller of the two colours' screen coverage (0..1).
    pub coverage: f32,
}

/// Pairs of dominant colours that are clearly different (ΔE ≥ 20) for typical vision but
/// nearly identical (ΔE < 10) under a deficiency — likely "colour-only" information.
pub fn confusable_pairs(img: &RgbaImage) -> Vec<ConfusablePair> {
    let cols = dominant_colors(img, 10);
    let mut out = vec![];
    for cvd in [Cvd::Protanopia, Cvd::Deuteranopia, Cvd::Tritanopia] {
        for i in 0..cols.len() {
            for j in i + 1..cols.len() {
                let (a, b) = (cols[i].0, cols[j].0);
                let d0 = delta_e(a, b);
                if d0 < 20.0 {
                    continue;
                }
                let d1 = delta_e(simulate_srgb(a, cvd), simulate_srgb(b, cvd));
                if d1 < 10.0 {
                    let rgb = |c: [u8; 3]| hex([c[0] as f32, c[1] as f32, c[2] as f32, 1.0]);
                    out.push(ConfusablePair {
                        cvd,
                        a: rgb(a),
                        b: rgb(b),
                        delta_e_original: (d0 * 10.0).round() / 10.0,
                        delta_e_simulated: (d1 * 10.0).round() / 10.0,
                        coverage: (cols[i].1.min(cols[j].1) * 1000.0).round() / 1000.0,
                    });
                }
            }
        }
    }
    out
}

// ---------------------------------------------------------------- flashes

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlashCell {
    pub row: u32,
    pub col: u32,
    /// Peak flashes per second among the cell's blocks.
    pub peak_flashes_per_sec: f32,
    /// Fraction of the cell whose blocks exceed 3 flashes/s.
    pub flashing_area: f32,
    /// Start time (s) of the worst one-second window.
    pub at_sec: f32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlashReport {
    pub frames: usize,
    pub fps: f32,
    pub duration_sec: f32,
    pub max_flashes_per_sec: f32,
    pub fail: bool,
    /// Cells over the limit (or the worst cell when none fail).
    pub cells: Vec<FlashCell>,
    pub notes: Vec<String>,
}

/// Downsampled linear-luminance frame for flash analysis.
#[derive(Debug, Clone)]
pub struct LumFrame {
    pub w: u32,
    pub h: u32,
    pub blocks: Vec<f32>,
}

/// Blocks per 3×3 cell side.
const FLASH_BLOCKS_PER_CELL: u32 = 8;

impl LumFrame {
    /// 24×24 block grid (8×8 blocks per 3×3 cell) of mean relative luminance.
    pub fn from_image(img: &RgbaImage) -> Self {
        let n = 3 * FLASH_BLOCKS_PER_CELL;
        let (iw, ih) = img.dimensions();
        let mut sums = vec![0f64; (n * n) as usize];
        let mut counts = vec![0u32; (n * n) as usize];
        // sample at most ~256×256 points
        let step = ((iw.max(ih) / 256).max(1)) as usize;
        for y in (0..ih).step_by(step) {
            let by = (y as u64 * n as u64 / ih.max(1) as u64) as u32;
            for x in (0..iw).step_by(step) {
                let bx = (x as u64 * n as u64 / iw.max(1) as u64) as u32;
                let p = img.get_pixel(x, y);
                let i = (by * n + bx) as usize;
                sums[i] += relative_luminance([p[0] as f32, p[1] as f32, p[2] as f32]) as f64;
                counts[i] += 1;
            }
        }
        let blocks = sums.iter().zip(&counts).map(|(s, c)| if *c > 0 { (*s / *c as f64) as f32 } else { 0.0 }).collect();
        Self { w: n, h: n, blocks }
    }
}

/// Times (frame indices) of WCAG luminance transitions in one series.
pub fn transitions(series: &[f32]) -> Vec<usize> {
    const DELTA: f32 = 0.10;
    const DARK: f32 = 0.80;
    let mut out = vec![];
    if series.is_empty() {
        return out;
    }
    let (mut lo, mut hi) = (series[0], series[0]);
    let mut dir = 0i8; // 1 rising, -1 falling
    let mut ext = series[0];
    for (i, &v) in series.iter().enumerate().skip(1) {
        match dir {
            0 => {
                lo = lo.min(v);
                hi = hi.max(v);
                if v - lo >= DELTA && lo < DARK {
                    out.push(i);
                    dir = 1;
                    ext = v;
                } else if hi - v >= DELTA && v < DARK {
                    out.push(i);
                    dir = -1;
                    ext = v;
                }
            }
            1 => {
                if v > ext {
                    ext = v;
                } else if ext - v >= DELTA && v < DARK {
                    out.push(i);
                    dir = -1;
                    ext = v;
                }
            }
            _ => {
                if v < ext {
                    ext = v;
                } else if v - ext >= DELTA && ext < DARK {
                    out.push(i);
                    dir = 1;
                    ext = v;
                }
            }
        }
    }
    out
}

/// Peak flashes (pairs of opposing transitions) in any one-second window, and where.
fn peak_flash_rate(trans: &[usize], fps: f32) -> (f32, f32) {
    let win = fps.max(1.0);
    let mut best = (0f32, 0f32);
    let mut j = 0;
    for i in 0..trans.len() {
        while (trans[i] as f32 - trans[j] as f32) >= win {
            j += 1;
        }
        let count = (i - j + 1) as f32 / 2.0;
        if count > best.0 {
            best = (count, trans[j] as f32 / fps.max(1e-3));
        }
    }
    best
}

/// Analyse a frame sequence captured at `fps`.
pub fn analyse_flashes(frames: &[LumFrame], fps: f32) -> FlashReport {
    const LIMIT: f32 = 3.0;
    const AREA: f32 = 0.25;
    let mut notes = vec![];
    if frames.len() < 3 || fps <= 0.0 {
        notes.push("need at least 3 frames to analyse flashing".into());
        return FlashReport { frames: frames.len(), fps, duration_sec: 0.0, max_flashes_per_sec: 0.0, fail: false, cells: vec![], notes };
    }
    if fps < 8.0 {
        notes.push(format!("{fps:.0} fps is too slow to see 3+ Hz flashing reliably; capture at ≥ 10 fps"));
    }
    let n = frames[0].w;
    let bpc = FLASH_BLOCKS_PER_CELL;
    let mut cells = vec![];
    let mut max_rate = 0f32;
    for row in 0..3 {
        for col in 0..3 {
            let (mut over, mut total, mut peak, mut at) = (0u32, 0u32, 0f32, 0f32);
            for by in row * bpc..(row + 1) * bpc {
                for bx in col * bpc..(col + 1) * bpc {
                    let i = (by * n + bx) as usize;
                    let series: Vec<f32> = frames.iter().map(|f| f.blocks.get(i).copied().unwrap_or(0.0)).collect();
                    let (rate, t) = peak_flash_rate(&transitions(&series), fps);
                    total += 1;
                    if rate > LIMIT {
                        over += 1;
                    }
                    if rate > peak {
                        peak = rate;
                        at = t;
                    }
                }
            }
            max_rate = max_rate.max(peak);
            let area = over as f32 / total.max(1) as f32;
            cells.push(FlashCell { row, col, peak_flashes_per_sec: peak, flashing_area: (area * 100.0).round() / 100.0, at_sec: (at * 100.0).round() / 100.0 });
        }
    }
    let fail = cells.iter().any(|c| c.flashing_area >= AREA);
    let mut shown: Vec<FlashCell> = cells.iter().filter(|c| c.flashing_area >= AREA).cloned().collect();
    if shown.is_empty() {
        if let Some(w) = cells.iter().max_by(|a, b| a.peak_flashes_per_sec.partial_cmp(&b.peak_flashes_per_sec).unwrap()) {
            shown.push(w.clone());
        }
    }
    notes.push("general-flash rule only (WCAG 2.3.1); saturated red flashes are not analysed".into());
    FlashReport {
        frames: frames.len(),
        fps,
        duration_sec: frames.len() as f32 / fps,
        max_flashes_per_sec: max_rate,
        fail,
        cells: shown,
        notes,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transfer_round_trips() {
        for c in [0u8, 1, 10, 50, 128, 200, 254, 255] {
            assert_eq!(linear_to_srgb(srgb_to_linear(c)), c);
        }
    }

    #[test]
    fn cvd_keeps_greys_and_confuses_red_green() {
        // every Machado row sums to 1 → neutral colours are unchanged
        for cvd in Cvd::ALL {
            for g in [0u8, 64, 128, 255] {
                let s = simulate_srgb([g, g, g], cvd);
                for ch in s {
                    assert!((ch as i32 - g as i32).abs() <= 1, "{cvd:?} grey {g} → {s:?}");
                }
            }
        }
        // protanopia: pure red keeps only the first column, (0.152, 0.115, 0) in linear RGB
        let p = simulate_linear([1.0, 0.0, 0.0], Cvd::Protanopia);
        assert!((p[0] - 0.152_286).abs() < 1e-6 && (p[1] - 0.114_503).abs() < 1e-6 && p[2] == 0.0);
        assert_eq!(simulate_srgb([255, 0, 0], Cvd::Protanopia), [linear_to_srgb(0.152_286), linear_to_srgb(0.114_503), 0]);
        // deuteranopia makes red and green far more similar than they really are
        let dist = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).map(|(x, y)| (*x as f32 - y as f32).powi(2)).sum::<f32>().sqrt();
        let (r, g) = ([220u8, 40, 40], [40u8, 180, 40]);
        let before = dist(r, g);
        let after = dist(simulate_srgb(r, Cvd::Deuteranopia), simulate_srgb(g, Cvd::Deuteranopia));
        assert!(after < before * 0.5, "{before} → {after}");
        // tritanopia: blue vs green-ish confusion, red/green stay distinct
        let tr = dist(simulate_srgb(r, Cvd::Tritanopia), simulate_srgb(g, Cvd::Tritanopia));
        assert!(tr > before * 0.6);
        // achromatopsia → grey with the right luminance
        let a = simulate_srgb([0, 255, 0], Cvd::Achromatopsia);
        assert_eq!(a[0], a[1]);
        assert_eq!(a[1], a[2]);
        assert_eq!(a[0], linear_to_srgb(0.7152));
    }

    #[test]
    fn sheet_layout() {
        let img = RgbaImage::from_pixel(40, 20, Rgba([200, 30, 30, 255]));
        let s = cvd_sheet(&img, 20);
        assert_eq!(s.dimensions(), (20 * 2 + 6, 10 * 3 + 12));
        assert_eq!(*s.get_pixel(1, 1), Rgba([200, 30, 30, 255]));
    }

    #[test]
    fn colour_parsing() {
        assert_eq!(parse_color("#fff"), Some([255.0, 255.0, 255.0, 1.0]));
        assert_eq!(parse_color("#00000080").map(|c| (c[3] * 255.0).round()), Some(128.0));
        assert_eq!(parse_color("rgb(255, 0, 0)"), Some([255.0, 0.0, 0.0, 1.0]));
        assert_eq!(parse_color("rgba(0,0,0,0.5)"), Some([0.0, 0.0, 0.0, 0.5]));
        assert_eq!(parse_color("White"), Some([255.0, 255.0, 255.0, 1.0]));
        assert_eq!(parse_color("transparent").unwrap()[3], 0.0);
        assert!(parse_color("var(--x)").is_none());
        assert!(parse_color("#12345").is_none());
        assert_eq!(hex([255.0, 128.0, 0.0, 1.0]), "#FF8000");
    }

    #[test]
    fn wcag_reference_ratios() {
        let w = [255.0, 255.0, 255.0];
        let b = [0.0, 0.0, 0.0];
        assert!((contrast_ratio(w, b) - 21.0).abs() < 0.01);
        assert!((contrast_ratio(w, w) - 1.0).abs() < 1e-6);
        // WCAG understanding docs: #777777 on white ≈ 4.48 (fails AA), #767676 ≈ 4.54 (passes)
        let r777 = contrast_ratio([119.0; 3], w);
        let r767 = contrast_ratio([118.0; 3], w);
        assert!((r777 - 4.48).abs() < 0.01, "{r777}");
        assert!((r767 - 4.54).abs() < 0.01, "{r767}");
        assert!(!wcag(r777, false).aa && wcag(r767, false).aa);
        assert!(wcag(r777, true).aa, "3:1 is enough for large text");
        // #595959 on white ≈ 7.0 → AAA
        assert!(wcag(contrast_ratio([89.0; 3], w), false).aaa);
        assert!(is_large_text(24.0, false) && is_large_text(19.0, true) && !is_large_text(19.0, false));
        // semi-transparent text over a dark panel
        let c = composite([255.0, 255.0, 255.0, 0.5], [0.0, 0.0, 0.0]);
        assert!((c[0] - 127.5).abs() < 1e-3);
    }

    #[test]
    fn measured_contrast_finds_text_on_panel() {
        let mut img = RgbaImage::from_pixel(60, 20, Rgba([30, 30, 30, 255]));
        for x in 10..50 {
            for y in 8..12 {
                img.put_pixel(x, y, Rgba([240, 240, 240, 255]));
            }
        }
        let r = measured_contrast(&img, 0, 0, 60, 20).unwrap();
        assert!(r > 12.0, "{r}");
        let flat = RgbaImage::from_pixel(20, 20, Rgba([90, 90, 90, 255]));
        assert!((measured_contrast(&flat, 0, 0, 20, 20).unwrap() - 1.0).abs() < 1e-6);
        assert!(measured_contrast(&flat, 30, 30, 5, 5).is_none());
    }

    fn frames(n: usize, f: impl Fn(usize, u32, u32) -> u8) -> Vec<LumFrame> {
        (0..n)
            .map(|i| {
                let mut img = RgbaImage::new(96, 96);
                for (x, y, p) in img.enumerate_pixels_mut() {
                    let v = f(i, x, y);
                    *p = Rgba([v, v, v, 255]);
                }
                LumFrame::from_image(&img)
            })
            .collect()
    }

    #[test]
    fn flash_detection() {
        // full-screen black/white toggling every frame at 30 fps = 15 flashes/s
        let fast = analyse_flashes(&frames(60, |i, _, _| if i % 2 == 0 { 0 } else { 255 }), 30.0);
        assert!(fast.fail);
        assert!(fast.max_flashes_per_sec >= 14.0, "{}", fast.max_flashes_per_sec);
        assert_eq!(fast.cells.len(), 9);
        // 1 Hz blink (15 frames on / 15 off) is fine
        let slow = analyse_flashes(&frames(90, |i, _, _| if (i / 15) % 2 == 0 { 0 } else { 255 }), 30.0);
        assert!(!slow.fail, "{:?}", slow.max_flashes_per_sec);
        assert!(slow.max_flashes_per_sec <= 1.5);
        // a fast flicker in a tiny corner (well under 25 % of a cell) does not fail
        let small = analyse_flashes(&frames(60, |i, x, y| if x < 4 && y < 4 && i % 2 == 0 { 255 } else { 0 }), 30.0);
        assert!(!small.fail);
        // low-contrast shimmer (5 % luminance change) never counts as a flash
        let shimmer = analyse_flashes(&frames(60, |i, _, _| if i % 2 == 0 { 100 } else { 110 }), 30.0);
        assert_eq!(shimmer.max_flashes_per_sec, 0.0);
        // bright flicker that never gets darker than 0.8 relative luminance is exempt
        let bright = analyse_flashes(&frames(60, |i, _, _| if i % 2 == 0 { 235 } else { 255 }), 30.0);
        assert!(!bright.fail);
        // a third of the screen flickering → the cells it covers fail
        let band = analyse_flashes(&frames(60, |i, x, _| if x < 32 && i % 2 == 0 { 255 } else { 0 }), 30.0);
        assert!(band.fail);
        assert!(band.cells.iter().all(|c| c.col == 0), "{:?}", band.cells);
    }

    #[test]
    fn confusable_colours_are_flagged() {
        // a red/green "health vs poison" bar: distinct normally, nearly identical for protan/deutan
        let mut img = RgbaImage::new(100, 50);
        for (x, _, p) in img.enumerate_pixels_mut() {
            *p = if x < 50 { Rgba([200, 60, 50, 255]) } else { Rgba([90, 150, 40, 255]) };
        }
        let pairs = confusable_pairs(&img);
        assert!(pairs.iter().any(|p| matches!(p.cvd, Cvd::Deuteranopia | Cvd::Protanopia)), "{pairs:?}");
        // black vs white is safe for everyone
        let mut bw = RgbaImage::new(100, 50);
        for (x, _, p) in bw.enumerate_pixels_mut() {
            *p = if x < 50 { Rgba([0, 0, 0, 255]) } else { Rgba([255, 255, 255, 255]) };
        }
        assert!(confusable_pairs(&bw).is_empty());
        assert!(delta_e([0, 0, 0], [255, 255, 255]) > 99.0);
    }

    #[test]
    fn transition_rule() {
        assert_eq!(transitions(&[0.0, 0.5, 0.0, 0.5]), vec![1, 2, 3]);
        assert!(transitions(&[0.0, 0.05, 0.0]).is_empty());
        assert!(transitions(&[0.85, 1.0, 0.85, 1.0]).is_empty(), "darker state ≥ 0.8 is exempt");
    }
}
