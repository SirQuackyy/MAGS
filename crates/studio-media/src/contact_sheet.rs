//! Contact sheets: a grid of frames (cutscene previews, storyboards) in one PNG.

use anyhow::{bail, Result};
use image::{imageops, Rgba, RgbaImage};
use serde::Serialize;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetLayout {
    pub cols: u32,
    pub rows: u32,
    pub cell_w: u32,
    pub cell_h: u32,
    pub gap: u32,
    pub width: u32,
    pub height: u32,
}

impl SheetLayout {
    /// Top-left pixel of cell `i` (row-major).
    pub fn origin(&self, i: u32) -> (u32, u32) {
        let (c, r) = (i % self.cols, i / self.cols);
        (self.gap + c * (self.cell_w + self.gap), self.gap + r * (self.cell_h + self.gap))
    }
}

/// Grid for `n` frames of `frame_w`×`frame_h`: at most `max_cols` columns, scaled down (never
/// up) so the sheet is at most `max_width` wide; cells keep the frame aspect.
pub fn layout(n: u32, frame_w: u32, frame_h: u32, max_cols: u32, max_width: u32, gap: u32) -> SheetLayout {
    let n = n.max(1);
    let (fw, fh) = (frame_w.max(1), frame_h.max(1));
    let cols = n.min(max_cols.max(1));
    let rows = n.div_ceil(cols);
    let avail = max_width.saturating_sub(gap * (cols + 1)).max(cols);
    let cell_w = fw.min(avail / cols).max(1);
    let cell_h = ((cell_w as u64 * fh as u64 + fw as u64 / 2) / fw as u64).max(1) as u32;
    SheetLayout { cols, rows, cell_w, cell_h, gap, width: cols * cell_w + gap * (cols + 1), height: rows * cell_h + gap * (rows + 1) }
}

/// Compose `frames` (missing/unreadable ones become dark cells) into `out`. The first readable
/// frame sets the aspect.
pub fn compose(frames: &[PathBuf], max_cols: u32, max_width: u32, out: &Path) -> Result<SheetLayout> {
    if frames.is_empty() {
        bail!("no frames to put on a contact sheet");
    }
    let imgs: Vec<Option<RgbaImage>> = frames.iter().map(|p| image::open(p).ok().map(|i| i.to_rgba8())).collect();
    let (fw, fh) = imgs.iter().flatten().next().map(|i| i.dimensions()).unwrap_or((320, 180));
    let l = layout(frames.len() as u32, fw, fh, max_cols, max_width, 8);
    let mut sheet = RgbaImage::from_pixel(l.width, l.height, Rgba([18, 18, 22, 255]));
    for (i, img) in imgs.iter().enumerate() {
        let (x, y) = l.origin(i as u32);
        let cell = match img {
            Some(im) if im.dimensions() == (l.cell_w, l.cell_h) => im.clone(),
            Some(im) => imageops::resize(im, l.cell_w, l.cell_h, imageops::FilterType::Triangle),
            None => RgbaImage::from_pixel(l.cell_w, l.cell_h, Rgba([48, 30, 30, 255])),
        };
        imageops::overlay(&mut sheet, &cell, x as i64, y as i64);
    }
    if let Some(d) = out.parent() {
        std::fs::create_dir_all(d)?;
    }
    sheet.save_with_format(out, image::ImageFormat::Png)?;
    Ok(l)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_wraps_and_scales_down() {
        // 7 frames of 480×270, 4 columns, ≤ 1000 px wide → 4×2 cells of 240×135
        let l = layout(7, 480, 270, 4, 1000, 8);
        assert_eq!((l.cols, l.rows), (4, 2));
        assert_eq!((l.cell_w, l.cell_h), (240, 135));
        assert_eq!((l.width, l.height), (4 * 240 + 5 * 8, 2 * 135 + 3 * 8));
        assert!(l.width <= 1000);
        assert_eq!(l.origin(0), (8, 8));
        assert_eq!(l.origin(5), (8 + 248, 8 + 143));
        // few small frames: never upscaled, one row
        let s = layout(2, 160, 90, 4, 2000, 4);
        assert_eq!((s.cols, s.rows, s.cell_w, s.cell_h), (2, 1, 160, 90));
        // degenerate input still yields a valid sheet
        let d = layout(0, 0, 0, 0, 0, 0);
        assert!(d.cols >= 1 && d.rows >= 1 && d.cell_w >= 1 && d.cell_h >= 1);
    }

    #[test]
    fn composes_frames_and_placeholders() {
        let dir = tempfile::tempdir().unwrap();
        let a = dir.path().join("a.png");
        RgbaImage::from_pixel(64, 36, Rgba([255, 0, 0, 255])).save(&a).unwrap();
        let out = dir.path().join("sheet/contact.png");
        let l = compose(&[a.clone(), dir.path().join("missing.png"), a], 2, 4096, &out).unwrap();
        assert_eq!((l.cols, l.rows, l.cell_w, l.cell_h), (2, 2, 64, 36));
        let img = image::open(&out).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (l.width, l.height));
        let (x0, y0) = l.origin(0);
        assert_eq!(*img.get_pixel(x0 + 5, y0 + 5), Rgba([255, 0, 0, 255]));
        let (x1, y1) = l.origin(1);
        assert_eq!(*img.get_pixel(x1 + 5, y1 + 5), Rgba([48, 30, 30, 255]), "missing frame placeholder");
        assert!(compose(&[], 2, 100, &out).is_err());
    }
}
