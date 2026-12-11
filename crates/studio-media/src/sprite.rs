//! Sprite / texture inspection and PNG optimisation (oxipng).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use image::RgbaImage;
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpriteIssue {
    /// `"error"` | `"warning"` | `"info"`
    pub severity: String,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpriteReport {
    pub path: PathBuf,
    pub width: u32,
    pub height: u32,
    pub power_of_two: bool,
    /// Both dimensions divisible by 4 (required for BC/DXT/ETC block compression).
    pub multiple_of_four: bool,
    /// The image has an alpha channel *and* at least one pixel with alpha < 255.
    pub has_alpha: bool,
    /// Fraction of pixels with alpha > 0.
    pub alpha_coverage: f32,
    /// Every pixel on the outer 1-px border has alpha 0 (prevents bleeding in atlases).
    pub fully_transparent_border: bool,
    /// Suggested 9-slice borders `[left, top, right, bottom]` in pixels, when the
    /// image has a stretchable uniform centre band on both axes.
    pub suggested_nine_slice: Option<[u32; 4]>,
    /// Number of mip levels Unity would generate for this size.
    pub mip_levels: u32,
    pub file_bytes: u64,
    pub issues: Vec<SpriteIssue>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct OptimizeReport {
    pub input: PathBuf,
    pub output: PathBuf,
    pub bytes_before: u64,
    pub bytes_after: u64,
    /// `false` when the optimised result was not smaller and the file was left untouched.
    pub written: bool,
}

fn issue(sev: &str, code: &str, msg: impl Into<String>) -> SpriteIssue {
    SpriteIssue { severity: sev.into(), code: code.into(), message: msg.into() }
}

/// Inspect a sprite/texture file.
pub fn inspect(path: &Path) -> Result<SpriteReport> {
    let file_bytes = std::fs::metadata(path).with_context(|| format!("stat {}", path.display()))?.len();
    let img = image::open(path).with_context(|| format!("decode {}", path.display()))?;
    let channel_has_alpha = img.color().has_alpha();
    let rgba = img.to_rgba8();
    Ok(inspect_image(path, &rgba, channel_has_alpha, file_bytes))
}

/// Inspect an in-memory RGBA image.
pub fn inspect_image(path: &Path, rgba: &RgbaImage, channel_has_alpha: bool, file_bytes: u64) -> SpriteReport {
    let (w, h) = rgba.dimensions();
    let total = (w as u64 * h as u64).max(1);
    let mut opaque_or_partial = 0u64;
    let mut any_translucent = false;
    for p in rgba.pixels() {
        if p[3] > 0 {
            opaque_or_partial += 1;
        }
        if p[3] < 255 {
            any_translucent = true;
        }
    }
    let has_alpha = channel_has_alpha && any_translucent;
    let alpha_coverage = opaque_or_partial as f32 / total as f32;

    let fully_transparent_border = w > 0
        && h > 0
        && (0..w).all(|x| rgba.get_pixel(x, 0)[3] == 0 && rgba.get_pixel(x, h - 1)[3] == 0)
        && (0..h).all(|y| rgba.get_pixel(0, y)[3] == 0 && rgba.get_pixel(w - 1, y)[3] == 0);

    let power_of_two = w.is_power_of_two() && h.is_power_of_two();
    let multiple_of_four = w % 4 == 0 && h % 4 == 0;
    let mip_levels = if w == 0 || h == 0 { 0 } else { 32 - w.max(h).leading_zeros() };
    let suggested_nine_slice = suggest_nine_slice(rgba);

    let mut issues = Vec::new();
    if !power_of_two {
        issues.push(issue(
            "warning",
            "non_power_of_two",
            format!("{w}x{h} is not power-of-two; pack into a POT atlas or disable mipmaps for UI sprites"),
        ));
    }
    if !multiple_of_four {
        issues.push(issue(
            "warning",
            "not_multiple_of_four",
            format!("{w}x{h} is not a multiple of 4; block compression (BC/DXT/ETC/ASTC 4x4) will pad or fail"),
        ));
    }
    if w > 4096 || h > 4096 {
        issues.push(issue("error", "too_large", format!("{w}x{h} exceeds 4096 px max texture size budget")));
    }
    if has_alpha && !fully_transparent_border && alpha_coverage < 0.999 {
        issues.push(issue(
            "info",
            "no_transparent_border",
            "sprite has transparency but no 1-px transparent border; colour may bleed when packed into an atlas",
        ));
    }
    if channel_has_alpha && !any_translucent {
        issues.push(issue("info", "unused_alpha", "alpha channel present but fully opaque; import as RGB to save memory"));
    }
    if file_bytes > 4 * 1024 * 1024 {
        issues.push(issue("warning", "large_file", format!("{} KiB on disk; run optimize_png", file_bytes / 1024)));
    }

    SpriteReport {
        path: path.to_path_buf(),
        width: w,
        height: h,
        power_of_two,
        multiple_of_four,
        has_alpha,
        alpha_coverage,
        fully_transparent_border,
        suggested_nine_slice,
        mip_levels,
        file_bytes,
        issues,
    }
}

fn px_close(a: &image::Rgba<u8>, b: &image::Rgba<u8>) -> bool {
    a.0.iter().zip(b.0.iter()).all(|(x, y)| x.abs_diff(*y) <= 2)
}

/// Find the maximal run of columns (rows) identical to the centre column
/// (row); borders are what lies outside the run on each side.
fn suggest_nine_slice(img: &RgbaImage) -> Option<[u32; 4]> {
    let (w, h) = img.dimensions();
    if w < 3 || h < 3 {
        return None;
    }
    let col_eq = |a: u32, b: u32| (0..h).all(|y| px_close(img.get_pixel(a, y), img.get_pixel(b, y)));
    let row_eq = |a: u32, b: u32| (0..w).all(|x| px_close(img.get_pixel(x, a), img.get_pixel(x, b)));

    let cx = w / 2;
    let mut l = cx;
    while l > 0 && col_eq(l - 1, cx) {
        l -= 1;
    }
    let mut r = cx;
    while r + 1 < w && col_eq(r + 1, cx) {
        r += 1;
    }
    let cy = h / 2;
    let mut t = cy;
    while t > 0 && row_eq(t - 1, cy) {
        t -= 1;
    }
    let mut b = cy;
    while b + 1 < h && row_eq(b + 1, cy) {
        b += 1;
    }
    let left = l;
    let right = w - 1 - r;
    let top = t;
    let bottom = h - 1 - b;
    // Uniform image (no borders) or nothing stretchable → no suggestion.
    if (left == 0 && right == 0) || (top == 0 && bottom == 0) {
        return None;
    }
    // A stretch band of a single pixel is a legit 9-slice; but borders that eat
    // the whole image are not.
    if left + right >= w || top + bottom >= h {
        return None;
    }
    Some([left, top, right, bottom])
}

/// Losslessly optimise a PNG with oxipng (`level` 0–6, clamped). Writes to
/// `out` (or in place) only when the result is smaller.
pub fn optimize_png(path: &Path, out: Option<&Path>, level: u8) -> Result<OptimizeReport> {
    let data = std::fs::read(path).with_context(|| format!("read {}", path.display()))?;
    let opts = oxipng::Options::from_preset(level.min(6));
    let optimized = oxipng::optimize_from_memory(&data, &opts).map_err(|e| anyhow::anyhow!("oxipng: {e}"))?;
    let target = out.unwrap_or(path).to_path_buf();
    let before = data.len() as u64;
    let after = optimized.len() as u64;
    let written = if after < before {
        let tmp = target.with_extension("png.tmp");
        std::fs::write(&tmp, &optimized)?;
        std::fs::rename(&tmp, &target)?;
        true
    } else {
        if out.is_some() && target != path {
            std::fs::write(&target, &data)?;
        }
        false
    };
    Ok(OptimizeReport {
        input: path.to_path_buf(),
        output: target,
        bytes_before: before,
        bytes_after: if written { after } else { before },
        written,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn save(img: &RgbaImage, p: &Path) {
        img.save(p).unwrap();
    }

    #[test]
    fn pot_and_alpha() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("a.png");
        let mut img = RgbaImage::from_pixel(64, 32, Rgba([255, 0, 0, 255]));
        img.put_pixel(3, 3, Rgba([0, 0, 0, 0]));
        save(&img, &p);
        let r = inspect(&p).unwrap();
        assert!(r.power_of_two && r.has_alpha && r.multiple_of_four);
        assert_eq!(r.mip_levels, 7);
        assert!(r.alpha_coverage < 1.0);

        let p2 = dir.path().join("b.png");
        save(&RgbaImage::from_pixel(100, 30, Rgba([1, 2, 3, 255])), &p2);
        let r2 = inspect(&p2).unwrap();
        assert!(!r2.power_of_two && !r2.has_alpha);
        assert!(r2.issues.iter().any(|i| i.code == "non_power_of_two"));
        assert!(r2.issues.iter().any(|i| i.code == "unused_alpha"));
    }

    #[test]
    fn nine_slice_on_bordered_panel() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("panel.png");
        let (w, h, bw) = (64u32, 48u32, 8u32);
        let img = RgbaImage::from_fn(w, h, |x, y| {
            // Border shading depends only on the distance to the nearest edge,
            // so the edge bands stretch; corners are rounded (transparent tips).
            let dx = x.min(w - 1 - x);
            let dy = y.min(h - 1 - y);
            if dx < bw && dy < bw {
                let (cx, cy) = (bw - dx, bw - dy);
                if cx * cx + cy * cy > bw * bw {
                    return Rgba([0, 0, 0, 0]);
                }
            }
            let d = dx.min(dy);
            if d < bw {
                Rgba([200 - d as u8 * 10, 120, 80, 255])
            } else {
                Rgba([40, 40, 60, 255])
            }
        });
        save(&img, &p);
        let r = inspect(&p).unwrap();
        assert_eq!(r.suggested_nine_slice, Some([bw, bw, bw, bw]), "{:?}", r.suggested_nine_slice);

        let p2 = dir.path().join("flat.png");
        save(&RgbaImage::from_pixel(16, 16, Rgba([9, 9, 9, 255])), &p2);
        assert_eq!(inspect(&p2).unwrap().suggested_nine_slice, None);
    }

    #[test]
    fn transparent_border_detected() {
        let img = RgbaImage::from_fn(8, 8, |x, y| {
            if x == 0 || y == 0 || x == 7 || y == 7 {
                Rgba([0, 0, 0, 0])
            } else {
                Rgba([255, 255, 255, 255])
            }
        });
        let r = inspect_image(Path::new("x.png"), &img, true, 10);
        assert!(r.fully_transparent_border);
    }

    #[test]
    fn oxipng_shrinks_unoptimized_png() {
        use image::codecs::png::{CompressionType, FilterType, PngEncoder};
        use image::ImageEncoder;
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("fat.png");
        let img = RgbaImage::from_fn(256, 256, |x, _| Rgba([(x / 16) as u8 * 16, 64, 128, 255]));
        let f = std::fs::File::create(&p).unwrap();
        PngEncoder::new_with_quality(f, CompressionType::Fast, FilterType::NoFilter)
            .write_image(img.as_raw(), 256, 256, image::ExtendedColorType::Rgba8)
            .unwrap();
        let out = dir.path().join("slim.png");
        let r = optimize_png(&p, Some(&out), 2).unwrap();
        assert!(r.written);
        assert!(r.bytes_after < r.bytes_before, "{} !< {}", r.bytes_after, r.bytes_before);
        let a = image::open(&p).unwrap().to_rgba8();
        let b = image::open(&out).unwrap().to_rgba8();
        assert_eq!(a.as_raw(), b.as_raw(), "optimisation must be lossless");
    }
}
