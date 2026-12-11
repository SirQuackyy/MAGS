//! Before/after image comparison for the visual diff review: changed-pixel stats,
//! bounding box of the change and a heat-map (dimmed new image + red→yellow overlay).

use anyhow::{Context, Result};
use image::{imageops, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImageDiffStats {
    pub old_size: (u32, u32),
    pub new_size: (u32, u32),
    /// Pixels whose max channel delta (incl. alpha) exceeds the threshold.
    pub changed_pixels: u64,
    pub total_pixels: u64,
    /// `(x, y, w, h)` of the changed region in new-image coordinates.
    pub bbox: Option<(u32, u32, u32, u32)>,
    pub max_delta: u8,
    pub mean_delta: f32,
}

impl ImageDiffStats {
    pub fn changed_pct(&self) -> f32 {
        if self.total_pixels == 0 {
            0.0
        } else {
            self.changed_pixels as f32 * 100.0 / self.total_pixels as f32
        }
    }

    pub fn size_changed(&self) -> bool {
        self.old_size != self.new_size
    }

    pub fn describe(&self) -> String {
        let mut s = if self.size_changed() {
            format!("{}×{} → {}×{} · ", self.old_size.0, self.old_size.1, self.new_size.0, self.new_size.1)
        } else {
            format!("{}×{} · ", self.new_size.0, self.new_size.1)
        };
        if self.changed_pixels == 0 {
            s += "pixels identical";
        } else {
            s += &format!("{:.1}% of pixels changed (max Δ {}, mean Δ {:.1})", self.changed_pct(), self.max_delta, self.mean_delta);
            if let Some((x, y, w, h)) = self.bbox {
                s += &format!(" in {w}×{h} at ({x}, {y})");
            }
        }
        s
    }
}

pub struct ImageDiff {
    pub stats: ImageDiffStats,
    pub heatmap: RgbaImage,
}

/// Decode PNG/JPEG/TGA/BMP bytes.
pub fn decode(bytes: &[u8]) -> Result<RgbaImage> {
    Ok(image::load_from_memory(bytes).context("decoding image")?.to_rgba8())
}

/// Compare `old` and `new` (old is resampled to new's size when they differ).
/// Pixels with a channel delta ≤ `threshold` count as unchanged.
pub fn compare(old: &RgbaImage, new: &RgbaImage, threshold: u8) -> ImageDiff {
    let (w, h) = new.dimensions();
    let resized;
    let a = if old.dimensions() == (w, h) {
        old
    } else {
        resized = imageops::resize(old, w.max(1), h.max(1), imageops::FilterType::Triangle);
        &resized
    };
    let mut heat = RgbaImage::new(w, h);
    let (mut changed, mut sum, mut max) = (0u64, 0u64, 0u8);
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for (x, y, pn) in new.enumerate_pixels() {
        let po = a.get_pixel(x, y);
        let d = (0..4).map(|c| po.0[c].abs_diff(pn.0[c])).max().unwrap_or(0);
        sum += d as u64;
        max = max.max(d);
        // dimmed luma of the new image as backdrop (alpha-weighted over dark grey)
        let luma = (0.299 * pn.0[0] as f32 + 0.587 * pn.0[1] as f32 + 0.114 * pn.0[2] as f32) * (pn.0[3] as f32 / 255.0);
        let g = (24.0 + luma * 0.3) as u8;
        let px = if d > threshold {
            changed += 1;
            (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y));
            let t = d as f32 / 255.0;
            Rgba([255, (64.0 + 191.0 * t) as u8, (32.0 * (1.0 - t)) as u8, 255])
        } else {
            Rgba([g, g, g, 255])
        };
        heat.put_pixel(x, y, px);
    }
    let total = w as u64 * h as u64;
    let stats = ImageDiffStats {
        old_size: old.dimensions(),
        new_size: (w, h),
        changed_pixels: changed,
        total_pixels: total,
        bbox: (changed > 0).then(|| (x0, y0, x1 - x0 + 1, y1 - y0 + 1)),
        max_delta: max,
        mean_delta: if total == 0 { 0.0 } else { sum as f32 / total as f32 },
    };
    ImageDiff { stats, heatmap: heat }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn heatmap_and_stats() {
        let old = RgbaImage::from_pixel(8, 4, Rgba([10, 10, 10, 255]));
        let mut new = old.clone();
        for x in 2..4 {
            for y in 1..3 {
                new.put_pixel(x, y, Rgba([250, 10, 10, 255]));
            }
        }
        new.put_pixel(7, 3, Rgba([12, 10, 10, 255])); // below threshold
        let d = compare(&old, &new, 4);
        assert_eq!(d.stats.changed_pixels, 4);
        assert_eq!(d.stats.bbox, Some((2, 1, 2, 2)));
        assert_eq!(d.stats.max_delta, 240);
        assert!((d.stats.changed_pct() - 12.5).abs() < 1e-4);
        assert_eq!(d.heatmap.get_pixel(2, 1).0[0], 255);
        assert_eq!(d.heatmap.get_pixel(0, 0).0[0], d.heatmap.get_pixel(0, 0).0[1]);
        assert!(d.stats.describe().contains("12.5% of pixels changed"));
        let same = compare(&old, &old, 0);
        assert_eq!((same.stats.changed_pixels, same.stats.bbox), (0, None));
        assert!(same.stats.describe().ends_with("pixels identical"));
    }

    #[test]
    fn resized_and_decoded() {
        let old = RgbaImage::from_pixel(4, 4, Rgba([0, 0, 0, 255]));
        let new = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 255]));
        let d = compare(&old, &new, 0);
        assert!(d.stats.size_changed());
        assert_eq!(d.stats.changed_pixels, 0);
        assert!(d.stats.describe().starts_with("4×4 → 8×8"));
        let mut png = std::io::Cursor::new(vec![]);
        new.write_to(&mut png, image::ImageFormat::Png).unwrap();
        assert_eq!(decode(png.get_ref()).unwrap().dimensions(), (8, 8));
        assert!(decode(b"nope").is_err());
    }
}
