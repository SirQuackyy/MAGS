//! Exposure analysis of a rendered frame: luminance histogram, clipped highlights / crushed
//! shadows, mean / median / percentiles and a one-word verdict (used by the lighting assistant to
//! compare before/after screenshots).

use anyhow::{Context, Result};
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Luma ≥ this (0..255) counts as blown out.
pub const OVER_LUMA: u8 = 250;
/// Luma ≤ this counts as crushed black.
pub const UNDER_LUMA: u8 = 5;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Exposure {
    pub pixels: u64,
    pub mean: f32,
    pub median: u8,
    pub p5: u8,
    pub p95: u8,
    /// Percent of pixels with luma ≥ [`OVER_LUMA`].
    pub over_pct: f32,
    /// Percent of pixels with luma ≤ [`UNDER_LUMA`].
    pub under_pct: f32,
    /// 32 bins of 8 luma levels each.
    pub histogram: Vec<u32>,
    /// balanced | overexposed | underexposed | dark | bright | flat
    pub verdict: String,
    pub advice: String,
}

fn luma(r: u8, g: u8, b: u8) -> u8 {
    // Rec. 709 on the stored (sRGB) values — good enough for a histogram.
    (0.2126 * r as f32 + 0.7152 * g as f32 + 0.0722 * b as f32).round().clamp(0.0, 255.0) as u8
}

pub fn analyze(img: &RgbaImage) -> Exposure {
    let mut hist = [0u64; 256];
    let mut n = 0u64;
    for p in img.pixels() {
        if p.0[3] == 0 {
            continue;
        }
        hist[luma(p.0[0], p.0[1], p.0[2]) as usize] += 1;
        n += 1;
    }
    let pct_at = |q: f64| -> u8 {
        if n == 0 {
            return 0;
        }
        let target = (q * n as f64).ceil().max(1.0) as u64;
        let mut acc = 0u64;
        for (i, c) in hist.iter().enumerate() {
            acc += c;
            if acc >= target {
                return i as u8;
            }
        }
        255
    };
    let sum: f64 = hist.iter().enumerate().map(|(i, c)| i as f64 * *c as f64).sum();
    let mean = if n == 0 { 0.0 } else { (sum / n as f64) as f32 };
    let over = hist[OVER_LUMA as usize..].iter().sum::<u64>();
    let under = hist[..=UNDER_LUMA as usize].iter().sum::<u64>();
    let pct = |c: u64| if n == 0 { 0.0 } else { c as f32 / n as f32 * 100.0 };
    let (p5, p95) = (pct_at(0.05), pct_at(0.95));
    let mut histogram = vec![0u32; 32];
    for (i, c) in hist.iter().enumerate() {
        histogram[i / 8] += (*c).min(u32::MAX as u64) as u32;
    }
    let (over_pct, under_pct) = (pct(over), pct(under));
    let (verdict, advice) = if n == 0 {
        ("empty", "nothing rendered")
    } else if over_pct > 5.0 {
        ("overexposed", "lower post exposure or sun intensity, raise bloom threshold")
    } else if under_pct > 20.0 {
        ("underexposed", "shadows are crushed: raise ambient intensity or exposure, lighten fog")
    } else if mean < 55.0 {
        ("dark", "raise exposure / ambient a little unless the mood needs it")
    } else if mean > 195.0 {
        ("bright", "lower exposure; highlights lose detail")
    } else if (p95 as i32 - p5 as i32) < 60 {
        ("flat", "low contrast: raise contrast or reduce fog density")
    } else {
        ("balanced", "exposure looks good")
    };
    Exposure { pixels: n, mean, median: pct_at(0.5), p5, p95, over_pct, under_pct, histogram, verdict: verdict.into(), advice: advice.into() }
}

pub fn analyze_path(p: &Path) -> Result<Exposure> {
    let img = image::open(p).with_context(|| format!("reading {}", p.display()))?.to_rgba8();
    Ok(analyze(&img))
}

/// Encode RGBA bytes as PNG (for previews sent to agents or written to disk).
pub fn encode_png(width: u32, height: u32, rgba: Vec<u8>) -> Result<Vec<u8>> {
    let img = RgbaImage::from_raw(width, height, rgba).context("RGBA buffer does not match the size")?;
    let mut out = std::io::Cursor::new(vec![]);
    img.write_to(&mut out, image::ImageFormat::Png)?;
    Ok(out.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid(v: u8) -> RgbaImage {
        RgbaImage::from_pixel(64, 32, image::Rgba([v, v, v, 255]))
    }

    #[test]
    fn verdicts() {
        assert_eq!(analyze(&solid(255)).verdict, "overexposed");
        let black = analyze(&solid(0));
        assert_eq!(black.verdict, "underexposed");
        assert_eq!(black.under_pct, 100.0);
        assert_eq!(analyze(&solid(30)).verdict, "dark");
        assert_eq!(analyze(&solid(128)).verdict, "flat", "one grey level has no contrast");
        // a gradient 20..235 is balanced
        let mut g = RgbaImage::new(216, 4);
        for (x, _, p) in g.enumerate_pixels_mut() {
            let v = 20 + x as u8;
            *p = image::Rgba([v, v, v, 255]);
        }
        let e = analyze(&g);
        assert_eq!(e.verdict, "balanced", "{e:?}");
        assert_eq!(e.pixels, 864);
        assert!(e.p5 < 40 && e.p95 > 210 && (e.median as i32 - 128).abs() <= 2);
        assert_eq!(e.histogram.iter().map(|c| *c as u64).sum::<u64>(), 864);
        // transparent pixels are ignored
        let mut t = solid(255);
        t.pixels_mut().for_each(|p| p.0[3] = 0);
        assert_eq!(analyze(&t).verdict, "empty");
    }

    #[test]
    fn png_round_trip() {
        let bytes = encode_png(2, 1, vec![255, 0, 0, 255, 0, 255, 0, 255]).unwrap();
        let img = image::load_from_memory(&bytes).unwrap().to_rgba8();
        assert_eq!(img.get_pixel(1, 0).0, [0, 255, 0, 255]);
        assert!(encode_png(3, 1, vec![0; 8]).is_err());
    }
}
