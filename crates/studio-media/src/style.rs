//! `style_bible_checker`: compare a rendered asset preview (or sprite) with
//! `.gamedev-agent/style-bible/` before it reaches the human review queue.
//!
//! **This is a deterministic, heuristic perceptual pre-filter — not CLIP or
//! any learned embedding.** It catches obvious drift (off-palette colours,
//! wrong value/saturation distribution, noisy or over-detailed surfaces) and
//! explains why. Agents with vision should still look at the image against
//! the reference sheets themselves; this score only gates the queue.
//!
//! Components (each in 0..1, combined with weights renormalised over the
//! components that are available):
//! * palette adherence (0.5) — per-pixel CIELAB ΔE76 to the nearest
//!   `STYLE_BIBLE.md` palette colour, mapped `1 − ΔE/40`;
//! * value-histogram similarity (0.2) and saturation-histogram similarity
//!   (0.15) — HSV histogram intersection against the mean of the reference
//!   images;
//! * edge-density similarity (0.15) — Sobel edge density relative to the
//!   references.
//!
//! Dominant colours are reported from a deterministic k-means (k = 6) in Lab.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use image::RgbaImage;
use regex::Regex;
use serde::Serialize;

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct StyleBible {
    pub palette: Vec<[u8; 3]>,
    pub reference_images: Vec<PathBuf>,
    pub roughness_range: Option<(f32, f32)>,
    pub metallic_range: Option<(f32, f32)>,
    /// Path of the markdown file the palette came from, if any.
    pub source: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DominantColor {
    pub hex: String,
    pub share: f32,
    /// ΔE76 to the closest palette colour (None without a palette).
    pub nearest_palette_delta_e: Option<f32>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct StyleReport {
    pub image: PathBuf,
    pub score: f32,
    pub threshold: f32,
    pub pass: bool,
    pub palette_adherence: Option<f32>,
    pub dominant_colors: Vec<DominantColor>,
    pub value_histogram_similarity: Option<f32>,
    pub saturation_similarity: Option<f32>,
    pub edge_density: f32,
    pub reference_edge_density: Option<f32>,
    pub notes: Vec<String>,
    pub method: &'static str,
}

const METHOD: &str = "heuristic: CIELAB palette ΔE + HSV histogram intersection + Sobel edge density (not CLIP)";

// ---------------------------------------------------------------------------
// Bible loading
// ---------------------------------------------------------------------------

fn parse_hex(s: &str) -> Option<[u8; 3]> {
    let h = s.trim_start_matches('#');
    if h.len() != 6 {
        return None;
    }
    let v = u32::from_str_radix(h, 16).ok()?;
    Some([(v >> 16) as u8, (v >> 8) as u8, v as u8])
}

fn hexes(text: &str) -> Vec<[u8; 3]> {
    let re = Regex::new(r"#([0-9A-Fa-f]{6})\b").unwrap();
    let mut out: Vec<[u8; 3]> = Vec::new();
    for c in re.captures_iter(text) {
        if let Some(rgb) = parse_hex(&c[1]) {
            if !out.contains(&rgb) {
                out.push(rgb);
            }
        }
    }
    out
}

/// Text of the first markdown section whose heading mentions "palette".
fn palette_section(md: &str) -> Option<String> {
    let mut lines = md.lines();
    let mut level = 0;
    let mut out = String::new();
    let mut found = false;
    for line in lines.by_ref() {
        let t = line.trim_start();
        if t.starts_with('#') {
            let l = t.chars().take_while(|&c| c == '#').count();
            if found {
                if l <= level {
                    break;
                }
            } else if t.to_ascii_lowercase().contains("palette") {
                found = true;
                level = l;
                continue;
            }
        }
        if found {
            out.push_str(line);
            out.push('\n');
        }
    }
    found.then_some(out)
}

fn parse_range(md: &str, word: &str) -> Option<(f32, f32)> {
    let re = Regex::new(&format!(r"(?i){word}[^0-9\n]{{0,24}}(\d*\.?\d+)\s*(?:–|—|-|to|\.\.)\s*(\d*\.?\d+)")).ok()?;
    let c = re.captures(md)?;
    let a: f32 = c[1].parse().ok()?;
    let b: f32 = c[2].parse().ok()?;
    Some((a.min(b), a.max(b)))
}

/// Load palette, reference images and PBR ranges from a style-bible directory
/// (`STYLE_BIBLE.md` + `*.png|*.jpg|*.jpeg`).
pub fn load_bible(style_dir: &Path) -> Result<StyleBible> {
    let mut bible = StyleBible::default();
    let md_path = ["STYLE_BIBLE.md", "style_bible.md", "StyleBible.md"]
        .iter()
        .map(|n| style_dir.join(n))
        .find(|p| p.is_file());
    if let Some(p) = &md_path {
        let md = std::fs::read_to_string(p).with_context(|| format!("read {}", p.display()))?;
        bible.palette = palette_section(&md).map(|s| hexes(&s)).filter(|v| !v.is_empty()).unwrap_or_else(|| hexes(&md));
        bible.roughness_range = parse_range(&md, "roughness");
        bible.metallic_range = parse_range(&md, "metallic");
        bible.source = Some(p.clone());
    }
    if style_dir.is_dir() {
        let mut imgs: Vec<PathBuf> = std::fs::read_dir(style_dir)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| {
                p.is_file()
                    && matches!(
                        p.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()).as_deref(),
                        Some("png" | "jpg" | "jpeg")
                    )
            })
            .collect();
        imgs.sort();
        bible.reference_images = imgs;
    }
    Ok(bible)
}

// ---------------------------------------------------------------------------
// Colour maths
// ---------------------------------------------------------------------------

fn srgb_to_lin(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

pub fn rgb_to_lab(rgb: [u8; 3]) -> [f32; 3] {
    let r = srgb_to_lin(rgb[0] as f32 / 255.0);
    let g = srgb_to_lin(rgb[1] as f32 / 255.0);
    let b = srgb_to_lin(rgb[2] as f32 / 255.0);
    let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883;
    let f = |t: f32| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

fn lab_to_rgb(lab: [f32; 3]) -> [u8; 3] {
    let fy = (lab[0] + 16.0) / 116.0;
    let fx = fy + lab[1] / 500.0;
    let fz = fy - lab[2] / 200.0;
    let inv = |t: f32| if t.powi(3) > 0.008856 { t.powi(3) } else { (t - 16.0 / 116.0) / 7.787 };
    let x = inv(fx) * 0.95047;
    let y = inv(fy);
    let z = inv(fz) * 1.08883;
    let r = 3.2406 * x - 1.5372 * y - 0.4986 * z;
    let g = -0.9689 * x + 1.8758 * y + 0.0415 * z;
    let b = 0.0557 * x - 0.2040 * y + 1.0570 * z;
    let enc = |c: f32| {
        let c = c.clamp(0.0, 1.0);
        let s = if c <= 0.0031308 { 12.92 * c } else { 1.055 * c.powf(1.0 / 2.4) - 0.055 };
        (s * 255.0).round().clamp(0.0, 255.0) as u8
    };
    [enc(r), enc(g), enc(b)]
}

fn de76(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

fn hsv(rgb: [u8; 3]) -> (f32, f32) {
    let r = rgb[0] as f32 / 255.0;
    let g = rgb[1] as f32 / 255.0;
    let b = rgb[2] as f32 / 255.0;
    let max = r.max(g).max(b);
    let min = r.min(g).min(b);
    let s = if max <= 0.0 { 0.0 } else { (max - min) / max };
    (s, max)
}

// ---------------------------------------------------------------------------
// Image features
// ---------------------------------------------------------------------------

struct Features {
    pixels: Vec<[u8; 3]>,
    value_hist: [f32; 16],
    sat_hist: [f32; 16],
    edge_density: f32,
}

fn load_small(path: &Path) -> Result<RgbaImage> {
    let img = image::open(path).with_context(|| format!("decode {}", path.display()))?;
    let (w, h) = (img.width(), img.height());
    let max = w.max(h);
    let img = if max > 128 {
        let s = 128.0 / max as f32;
        img.resize_exact(((w as f32 * s).round() as u32).max(1), ((h as f32 * s).round() as u32).max(1), image::imageops::FilterType::Triangle)
    } else {
        img
    };
    Ok(img.to_rgba8())
}

fn features(img: &RgbaImage) -> Features {
    let (w, h) = img.dimensions();
    let mut pixels = Vec::new();
    let mut vh = [0f32; 16];
    let mut sh = [0f32; 16];
    let mut lum = vec![0f32; (w * h) as usize];
    let mut mask = vec![false; (w * h) as usize];
    for (x, y, p) in img.enumerate_pixels() {
        let i = (y * w + x) as usize;
        if p[3] < 16 {
            continue;
        }
        let rgb = [p[0], p[1], p[2]];
        pixels.push(rgb);
        let (s, v) = hsv(rgb);
        vh[((v * 16.0) as usize).min(15)] += 1.0;
        sh[((s * 16.0) as usize).min(15)] += 1.0;
        lum[i] = (0.2126 * rgb[0] as f32 + 0.7152 * rgb[1] as f32 + 0.0722 * rgb[2] as f32) / 255.0;
        mask[i] = true;
    }
    let n = pixels.len().max(1) as f32;
    for b in vh.iter_mut().chain(sh.iter_mut()) {
        *b /= n;
    }
    // Sobel edge density over opaque interior pixels.
    let mut edges = 0usize;
    let mut counted = 0usize;
    if w >= 3 && h >= 3 {
        for y in 1..h - 1 {
            for x in 1..w - 1 {
                let i = (y * w + x) as usize;
                if !mask[i] {
                    continue;
                }
                let l = |dx: i32, dy: i32| lum[((y as i32 + dy) as u32 * w + (x as i32 + dx) as u32) as usize];
                let gx = -l(-1, -1) - 2.0 * l(-1, 0) - l(-1, 1) + l(1, -1) + 2.0 * l(1, 0) + l(1, 1);
                let gy = -l(-1, -1) - 2.0 * l(0, -1) - l(1, -1) + l(-1, 1) + 2.0 * l(0, 1) + l(1, 1);
                let mag = (gx * gx + gy * gy).sqrt() / 4.0;
                counted += 1;
                if mag > 0.1 {
                    edges += 1;
                }
            }
        }
    }
    Features { pixels, value_hist: vh, sat_hist: sh, edge_density: edges as f32 / counted.max(1) as f32 }
}

fn hist_intersection(a: &[f32; 16], b: &[f32; 16]) -> f32 {
    a.iter().zip(b).map(|(x, y)| x.min(*y)).sum::<f32>().clamp(0.0, 1.0)
}

/// Deterministic k-means in Lab: init from evenly spaced samples of the
/// lightness-sorted pixels.
fn kmeans(pixels: &[[u8; 3]], k: usize) -> Vec<([f32; 3], f32)> {
    if pixels.is_empty() {
        return vec![];
    }
    let labs: Vec<[f32; 3]> = pixels.iter().map(|p| rgb_to_lab(*p)).collect();
    let mut sorted = labs.clone();
    sorted.sort_by(|a, b| a[0].partial_cmp(&b[0]).unwrap_or(std::cmp::Ordering::Equal));
    let k = k.min(labs.len());
    let mut centers: Vec<[f32; 3]> = (0..k).map(|i| sorted[(i * 2 + 1) * sorted.len() / (2 * k)]).collect();
    let mut assign = vec![0usize; labs.len()];
    for _ in 0..12 {
        for (i, l) in labs.iter().enumerate() {
            assign[i] = (0..k).min_by(|&a, &b| de76(*l, centers[a]).partial_cmp(&de76(*l, centers[b])).unwrap()).unwrap();
        }
        let mut sums = vec![[0f32; 4]; k];
        for (i, l) in labs.iter().enumerate() {
            let s = &mut sums[assign[i]];
            s[0] += l[0];
            s[1] += l[1];
            s[2] += l[2];
            s[3] += 1.0;
        }
        for (c, s) in centers.iter_mut().zip(&sums) {
            if s[3] > 0.0 {
                *c = [s[0] / s[3], s[1] / s[3], s[2] / s[3]];
            }
        }
    }
    let mut counts = vec![0f32; k];
    for a in &assign {
        counts[*a] += 1.0;
    }
    let n = labs.len() as f32;
    let mut out: Vec<([f32; 3], f32)> = centers.into_iter().zip(counts).filter(|(_, c)| *c > 0.0).map(|(c, n_)| (c, n_ / n)).collect();
    out.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap());
    out
}

fn hex(rgb: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2])
}

// ---------------------------------------------------------------------------
// Check
// ---------------------------------------------------------------------------

/// Score `image` against the bible; `pass = score >= threshold` (0.6 is a sensible default).
pub fn check(image: &Path, bible: &StyleBible, threshold: f32) -> Result<StyleReport> {
    let img = load_small(image)?;
    let f = features(&img);
    let mut notes = Vec::new();
    let pal_lab: Vec<[f32; 3]> = bible.palette.iter().map(|c| rgb_to_lab(*c)).collect();

    let palette_adherence = if pal_lab.is_empty() || f.pixels.is_empty() {
        None
    } else {
        let s: f32 = f
            .pixels
            .iter()
            .map(|p| {
                let l = rgb_to_lab(*p);
                let d = pal_lab.iter().map(|q| de76(l, *q)).fold(f32::MAX, f32::min);
                (1.0 - d / 40.0).clamp(0.0, 1.0)
            })
            .sum();
        Some(s / f.pixels.len() as f32)
    };

    let dominant_colors: Vec<DominantColor> = kmeans(&f.pixels, 6)
        .into_iter()
        .map(|(c, share)| DominantColor {
            hex: hex(lab_to_rgb(c)),
            share,
            nearest_palette_delta_e: (!pal_lab.is_empty()).then(|| pal_lab.iter().map(|q| de76(c, *q)).fold(f32::MAX, f32::min)),
        })
        .collect();

    // Reference features.
    let mut refs = Vec::new();
    for p in &bible.reference_images {
        match load_small(p) {
            Ok(r) => refs.push(features(&r)),
            Err(e) => notes.push(format!("reference {} unreadable: {e}", p.display())),
        }
    }
    let (value_sim, sat_sim, ref_edge) = if refs.is_empty() {
        (None, None, None)
    } else {
        let n = refs.len() as f32;
        let mut vh = [0f32; 16];
        let mut sh = [0f32; 16];
        let mut e = 0.0;
        for r in &refs {
            for i in 0..16 {
                vh[i] += r.value_hist[i] / n;
                sh[i] += r.sat_hist[i] / n;
            }
            e += r.edge_density / n;
        }
        (Some(hist_intersection(&f.value_hist, &vh)), Some(hist_intersection(&f.sat_hist, &sh)), Some(e))
    };
    let edge_sim = ref_edge.map(|re| (1.0 - (f.edge_density - re).abs() / re.max(0.05)).clamp(0.0, 1.0));

    let comps: Vec<(f32, Option<f32>)> =
        vec![(0.5, palette_adherence), (0.2, value_sim), (0.15, sat_sim), (0.15, edge_sim)];
    let wsum: f32 = comps.iter().filter(|c| c.1.is_some()).map(|c| c.0).sum();
    let score = if wsum > 0.0 {
        comps.iter().filter_map(|(w, v)| v.map(|v| w * v)).sum::<f32>() / wsum
    } else {
        notes.push("style bible has no palette and no reference images: check skipped".into());
        1.0
    };

    if let Some(p) = palette_adherence {
        if p < 0.5 {
            let off: Vec<String> = dominant_colors
                .iter()
                .filter(|d| d.share > 0.08 && d.nearest_palette_delta_e.unwrap_or(0.0) > 20.0)
                .map(|d| format!("{} ({:.0}%)", d.hex, d.share * 100.0))
                .collect();
            notes.push(format!(
                "low palette adherence {p:.2}; off-palette dominant colours: {}",
                if off.is_empty() { "spread across many hues".into() } else { off.join(", ") }
            ));
        }
    }
    if let (Some(re), true) = (ref_edge, edge_sim.unwrap_or(1.0) < 0.5) {
        if f.edge_density > re {
            notes.push(format!(
                "edge density {:.2} vs references {:.2}: surface is busier/noisier than the style (simplify detail or texture noise)",
                f.edge_density, re
            ));
        } else {
            notes.push(format!(
                "edge density {:.2} vs references {:.2}: flatter/blurrier than the style",
                f.edge_density, re
            ));
        }
    }
    if value_sim.is_some_and(|v| v < 0.5) {
        notes.push("value (brightness) distribution differs strongly from references".into());
    }
    if sat_sim.is_some_and(|v| v < 0.5) {
        notes.push("saturation distribution differs strongly from references".into());
    }
    if f.pixels.is_empty() {
        notes.push("image is fully transparent".into());
    }

    Ok(StyleReport {
        image: image.to_path_buf(),
        score,
        threshold,
        pass: score >= threshold,
        palette_adherence,
        dominant_colors,
        value_histogram_similarity: value_sim,
        saturation_similarity: sat_sim,
        edge_density: f.edge_density,
        reference_edge_density: ref_edge,
        notes,
        method: METHOD,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    const BIBLE: &str = "# Style Bible\n\n## Visual Direction\nStylized low-poly painterly. Not #123456 (example in prose).\n\n\
## Color Palette\n| role | hex |\n|---|---|\n| primary | #2E4057 |\n| accent | #F4A259 |\n| foliage | #5B8E7D |\n| sand | #F4E285 |\n\n\
## Materials\nRoughness 0.4–0.8, metallic 0 - 0.2.\n";

    fn palette_img(w: u32, h: u32) -> RgbaImage {
        let pal = [[0x2E, 0x40, 0x57], [0xF4, 0xA2, 0x59], [0x5B, 0x8E, 0x7D], [0xF4, 0xE2, 0x85]];
        RgbaImage::from_fn(w, h, |x, y| {
            let c = pal[((x / 32 + y / 32) % 4) as usize];
            Rgba([c[0], c[1], c[2], 255])
        })
    }

    #[test]
    fn loads_palette_section_and_ranges() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("STYLE_BIBLE.md"), BIBLE).unwrap();
        palette_img(64, 64).save(dir.path().join("hero_ref_01.png")).unwrap();
        let b = load_bible(dir.path()).unwrap();
        assert_eq!(b.palette.len(), 4, "{:?}", b.palette);
        assert_eq!(b.palette[0], [0x2E, 0x40, 0x57]);
        assert_eq!(b.roughness_range, Some((0.4, 0.8)));
        assert_eq!(b.metallic_range, Some((0.0, 0.2)));
        assert_eq!(b.reference_images.len(), 1);
    }

    #[test]
    fn on_palette_scores_higher_than_noise() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("STYLE_BIBLE.md"), BIBLE).unwrap();
        palette_img(128, 128).save(dir.path().join("hero_ref_01.png")).unwrap();
        let b = load_bible(dir.path()).unwrap();

        let good = dir.path().join("good.png");
        palette_img(96, 160).save(&good).unwrap();
        // xorshift noise
        let mut s: u32 = 0x1234_5678;
        let mut rnd = move || {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            s
        };
        let noise = RgbaImage::from_fn(128, 128, |_, _| {
            let v = rnd();
            Rgba([v as u8, (v >> 8) as u8, (v >> 16) as u8, 255])
        });
        let bad = dir.path().join("noise.png");
        noise.save(&bad).unwrap();

        let rg = check(&good, &b, 0.6).unwrap();
        let rb = check(&bad, &b, 0.6).unwrap();
        assert!(rg.score > rb.score + 0.2, "good {} bad {}", rg.score, rb.score);
        assert!(rg.pass, "{rg:?}");
        assert!(!rb.pass, "{rb:?}");
        assert!(rg.palette_adherence.unwrap() > 0.9);
        assert!(!rb.notes.is_empty());
        assert!(rg.dominant_colors.len() >= 4);
    }

    #[test]
    fn empty_bible_passes_with_note() {
        let dir = tempfile::tempdir().unwrap();
        let img = dir.path().join("x.png");
        palette_img(32, 32).save(&img).unwrap();
        let r = check(&img, &StyleBible::default(), 0.6).unwrap();
        assert!(r.pass);
        assert!(r.notes.iter().any(|n| n.contains("skipped")));
    }

    #[test]
    fn lab_roundtrip() {
        for c in [[0u8, 0, 0], [255, 255, 255], [46, 64, 87], [244, 162, 89]] {
            let back = lab_to_rgb(rgb_to_lab(c));
            for k in 0..3 {
                assert!((back[k] as i32 - c[k] as i32).abs() <= 1, "{c:?} → {back:?}");
            }
        }
    }
}
