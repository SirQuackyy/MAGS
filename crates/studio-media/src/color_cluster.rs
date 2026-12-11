//! Hand-drawn level import: average a photo / drawing over a `w × h` cell grid and cluster the
//! cell colours with deterministic k-means (farthest-point seeding, Lab distance), so the user
//! (or an agent) maps each colour to a tile type (`studio_core::level_sketch::from_clusters`).

use anyhow::{bail, Context, Result};
use image::{imageops::FilterType, DynamicImage, GenericImageView, RgbaImage};
use serde::Serialize;
use std::io::Cursor;
use std::path::Path;

pub const MAX_K: usize = 8;
const MAX_SIDE_PX: u32 = 2048;
const MAX_FILE_BYTES: u64 = 40 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Cluster {
    pub rgb: [u8; 3],
    pub hex: String,
    /// Fraction of cells (0..1).
    pub share: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Clustered {
    pub width: usize,
    pub height: usize,
    /// Most common colour first.
    pub palette: Vec<Cluster>,
    /// Palette index per cell, row-major (`y * width + x`).
    pub cells: Vec<u8>,
}

fn srgb_lin(c: f32) -> f32 {
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn lab(rgb: [f32; 3]) -> [f32; 3] {
    let (r, g, b) = (srgb_lin(rgb[0] / 255.0), srgb_lin(rgb[1] / 255.0), srgb_lin(rgb[2] / 255.0));
    let x = (0.4124 * r + 0.3576 * g + 0.1805 * b) / 0.95047;
    let y = 0.2126 * r + 0.7152 * g + 0.0722 * b;
    let z = (0.0193 * r + 0.1192 * g + 0.9505 * b) / 1.08883;
    let f = |t: f32| if t > 0.008856 { t.cbrt() } else { 7.787 * t + 16.0 / 116.0 };
    let (fx, fy, fz) = (f(x), f(y), f(z));
    [116.0 * fy - 16.0, 500.0 * (fx - fy), 200.0 * (fy - fz)]
}

fn d2(a: [f32; 3], b: [f32; 3]) -> f32 {
    (a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)
}

/// Average colour of every grid cell (transparent pixels count as white paper).
pub fn cell_colors(img: &RgbaImage, w: usize, h: usize) -> Vec<[f32; 3]> {
    let (iw, ih) = img.dimensions();
    let mut out = Vec::with_capacity(w * h);
    for cy in 0..h {
        for cx in 0..w {
            let x0 = (cx as u64 * iw as u64 / w as u64) as u32;
            let x1 = (((cx + 1) as u64 * iw as u64 / w as u64) as u32).max(x0 + 1).min(iw);
            let y0 = (cy as u64 * ih as u64 / h as u64) as u32;
            let y1 = (((cy + 1) as u64 * ih as u64 / h as u64) as u32).max(y0 + 1).min(ih);
            let (mut sum, mut n) = ([0f64; 3], 0f64);
            for y in y0..y1 {
                for x in x0..x1 {
                    let p = img.get_pixel(x, y).0;
                    let a = p[3] as f64 / 255.0;
                    for i in 0..3 {
                        sum[i] += p[i] as f64 * a + 255.0 * (1.0 - a);
                    }
                    n += 1.0;
                }
            }
            let n = n.max(1.0);
            out.push([(sum[0] / n) as f32, (sum[1] / n) as f32, (sum[2] / n) as f32]);
        }
    }
    out
}

/// Deterministic k-means over cell colours (Lab space). Returns palette (most common first) and
/// the palette index per cell. `k` is clamped to 1..=MAX_K and to the number of distinct colours.
pub fn kmeans(colors: &[[f32; 3]], k: usize) -> (Vec<[f32; 3]>, Vec<u8>) {
    if colors.is_empty() {
        return (vec![], vec![]);
    }
    let labs: Vec<[f32; 3]> = colors.iter().map(|c| lab(*c)).collect();
    let k = k.clamp(1, MAX_K);
    // farthest-point seeding from the darkest cell (stable for identical input)
    let first = (0..labs.len()).min_by(|&a, &b| labs[a][0].total_cmp(&labs[b][0]).then(a.cmp(&b))).unwrap();
    let mut centers = vec![labs[first]];
    while centers.len() < k {
        let (idx, far) = labs
            .iter()
            .enumerate()
            .map(|(i, l)| (i, centers.iter().map(|c| d2(*l, *c)).fold(f32::MAX, f32::min)))
            .max_by(|a, b| a.1.total_cmp(&b.1).then(b.0.cmp(&a.0)))
            .unwrap();
        if far < 4.0 {
            break; // no more distinct colours (ΔE < 2)
        }
        centers.push(labs[idx]);
    }
    let mut assign = vec![0u8; labs.len()];
    for _ in 0..25 {
        let mut changed = false;
        for (i, l) in labs.iter().enumerate() {
            let best = (0..centers.len()).min_by(|&a, &b| d2(*l, centers[a]).total_cmp(&d2(*l, centers[b])).then(a.cmp(&b))).unwrap() as u8;
            if assign[i] != best {
                assign[i] = best;
                changed = true;
            }
        }
        for (ci, c) in centers.iter_mut().enumerate() {
            let members: Vec<&[f32; 3]> = labs.iter().zip(&assign).filter(|(_, a)| **a as usize == ci).map(|(l, _)| l).collect();
            if !members.is_empty() {
                let n = members.len() as f32;
                *c = [members.iter().map(|m| m[0]).sum::<f32>() / n, members.iter().map(|m| m[1]).sum::<f32>() / n, members.iter().map(|m| m[2]).sum::<f32>() / n];
            }
        }
        if !changed {
            break;
        }
    }
    // palette in RGB = mean of member colours; order by count (desc), then darkness
    let mut groups: Vec<(usize, [f32; 3], usize)> = (0..centers.len())
        .map(|ci| {
            let m: Vec<&[f32; 3]> = colors.iter().zip(&assign).filter(|(_, a)| **a as usize == ci).map(|(c, _)| c).collect();
            let n = m.len().max(1) as f32;
            let mean = [m.iter().map(|c| c[0]).sum::<f32>() / n, m.iter().map(|c| c[1]).sum::<f32>() / n, m.iter().map(|c| c[2]).sum::<f32>() / n];
            (ci, mean, m.len())
        })
        .filter(|g| g.2 > 0)
        .collect();
    groups.sort_by(|a, b| b.2.cmp(&a.2).then(lab(a.1)[0].total_cmp(&lab(b.1)[0])));
    let mut remap = vec![0u8; centers.len()];
    for (new, g) in groups.iter().enumerate() {
        remap[g.0] = new as u8;
    }
    (groups.iter().map(|g| g.1).collect(), assign.iter().map(|a| remap[*a as usize]).collect())
}

pub fn cluster(img: &RgbaImage, w: usize, h: usize, k: usize) -> Result<Clustered> {
    if w == 0 || h == 0 || w > 256 || h > 256 {
        bail!("grid must be 1..=256 cells per side");
    }
    let colors = cell_colors(img, w, h);
    let (palette, cells) = kmeans(&colors, k);
    let total = cells.len().max(1) as f32;
    let palette = palette
        .iter()
        .enumerate()
        .map(|(i, c)| {
            let rgb = [c[0].round().clamp(0.0, 255.0) as u8, c[1].round().clamp(0.0, 255.0) as u8, c[2].round().clamp(0.0, 255.0) as u8];
            Cluster { rgb, hex: format!("#{:02X}{:02X}{:02X}", rgb[0], rgb[1], rgb[2]), share: cells.iter().filter(|&&x| x as usize == i).count() as f32 / total }
        })
        .collect();
    Ok(Clustered { width: w, height: h, palette, cells })
}

/// Decode an image file (PNG/JPEG/…; size-capped) downscaled to at most 2048 px.
pub fn load(path: &Path) -> Result<RgbaImage> {
    let len = std::fs::metadata(path).with_context(|| format!("{} not found", path.display()))?.len();
    if len > MAX_FILE_BYTES {
        bail!("{} is larger than 40 MB", path.display());
    }
    let img = image::open(path).with_context(|| format!("{} is not a readable image", path.display()))?;
    Ok(limit(img).to_rgba8())
}

fn limit(img: DynamicImage) -> DynamicImage {
    let (w, h) = img.dimensions();
    if w.max(h) > MAX_SIDE_PX {
        img.resize(MAX_SIDE_PX, MAX_SIDE_PX, FilterType::Triangle)
    } else {
        img
    }
}

/// Cluster an image file onto a grid whose height follows the image's aspect ratio when `h` is 0.
pub fn cluster_file(path: &Path, w: usize, h: usize, k: usize) -> Result<Clustered> {
    let img = load(path)?;
    let h = if h == 0 { ((w as f32) * img.height() as f32 / img.width().max(1) as f32).round().max(4.0) as usize } else { h };
    cluster(&img, w, h, k)
}

/// PNG preview (longest side ≤ `max_side`) for showing a sketch to a model or in the UI.
pub fn preview_png(path: &Path, max_side: u32) -> Result<Vec<u8>> {
    let img = image::open(path).with_context(|| format!("{} is not a readable image", path.display()))?;
    let (w, h) = img.dimensions();
    let img = if w.max(h) > max_side { img.resize(max_side, max_side, FilterType::Triangle) } else { img };
    let mut out = Cursor::new(Vec::new());
    img.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    /// 60×40 px "drawing": black border, white floor, a blue pond, a green dot.
    fn drawing() -> RgbaImage {
        let mut img = RgbaImage::from_pixel(60, 40, Rgba([250, 250, 250, 255]));
        for y in 0..40 {
            for x in 0..60 {
                if x < 5 || y < 5 || x >= 55 || y >= 35 {
                    img.put_pixel(x, y, Rgba([15, 15, 15, 255]));
                }
                if (30..45).contains(&x) && (15..25).contains(&y) {
                    img.put_pixel(x, y, Rgba([40, 90, 220, 255]));
                }
                if (10..15).contains(&x) && (10..15).contains(&y) {
                    img.put_pixel(x, y, Rgba([30, 200, 60, 255]));
                }
            }
        }
        img
    }

    #[test]
    fn clusters_a_synthetic_drawing() {
        let c = cluster(&drawing(), 12, 8, 4).unwrap();
        assert_eq!(c.cells.len(), 96);
        assert_eq!(c.palette.len(), 4);
        assert!(c.palette.windows(2).all(|w| w[0].share >= w[1].share), "most common first");
        let at = |x: usize, y: usize| c.palette[c.cells[y * 12 + x] as usize].rgb;
        assert!(at(0, 0).iter().all(|&v| v < 60), "border is dark: {:?}", at(0, 0));
        assert!(at(4, 5).iter().all(|&v| v > 200), "floor is light: {:?}", at(4, 5));
        let pond = at(7, 4);
        assert!(pond[2] > 180 && pond[0] < 80, "pond is blue: {pond:?}");
        let dot = at(2, 2);
        assert!(dot[1] > 150 && dot[0] < 100, "dot is green: {dot:?}");
        // deterministic
        assert_eq!(cluster(&drawing(), 12, 8, 4).unwrap(), c);
        // k larger than the distinct colours collapses
        let two = RgbaImage::from_fn(10, 10, |x, _| if x < 5 { Rgba([0, 0, 0, 255]) } else { Rgba([255, 255, 255, 255]) });
        assert_eq!(cluster(&two, 10, 10, 8).unwrap().palette.len(), 2);
        assert!(cluster(&two, 0, 10, 3).is_err());
    }

    #[test]
    fn transparent_pixels_are_paper() {
        let img = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 0]));
        let c = cell_colors(&img, 2, 2);
        assert!(c.iter().all(|p| p.iter().all(|&v| v > 254.0)));
    }

    #[test]
    fn files_and_previews() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("sketch.png");
        drawing().save(&p).unwrap();
        let c = cluster_file(&p, 30, 0, 4).unwrap();
        assert_eq!((c.width, c.height), (30, 20), "height follows the aspect ratio");
        let png = preview_png(&p, 32).unwrap();
        let back = image::load_from_memory(&png).unwrap();
        assert_eq!(back.width().max(back.height()), 32);
        assert!(load(&tmp.path().join("missing.png")).is_err());
    }
}
