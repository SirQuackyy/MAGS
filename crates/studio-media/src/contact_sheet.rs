//! Contact sheets: a grid of frames (cutscene previews, storyboards) in one PNG.

use anyhow::{bail, ensure, Result};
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
    let gutters = |n: u32| gap.saturating_mul(n.saturating_add(1));
    let avail = max_width.saturating_sub(gutters(cols)).max(cols);
    let cell_w = fw.min(avail / cols).max(1);
    let cell_h = ((cell_w as u64 * fh as u64 + fw as u64 / 2) / fw as u64).max(1) as u32;
    SheetLayout { cols, rows, cell_w, cell_h, gap, width: cols.saturating_mul(cell_w).saturating_add(gutters(cols)), height: rows.saturating_mul(cell_h).saturating_add(gutters(rows)) }
}

/// Compose `frames` (missing/unreadable ones become dark cells) into `out`. The first readable
/// frame sets the aspect.
pub fn compose(frames: &[PathBuf], max_cols: u32, max_width: u32, out: &Path) -> Result<SheetLayout> {
    compose_inner(frames, max_cols, max_width, out, false)
}

/// A verified capture must have one readable, equal-sized image per requested slot.
/// The output is published only after every frame has passed and the PNG is encoded.
pub fn compose_verified(frames: &[PathBuf], max_cols: u32, max_width: u32, out: &Path) -> Result<SheetLayout> {
    compose_inner(frames, max_cols, max_width, out, true)
}

fn decode(path: &Path) -> Option<RgbaImage> {
    let mut reader = image::ImageReader::open(path).ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    Some(reader.decode().ok()?.into_rgba8())
}

fn compose_inner(frames: &[PathBuf], max_cols: u32, max_width: u32, out: &Path, strict: bool) -> Result<SheetLayout> {
    ensure!(!frames.is_empty(), "no frames to put on a contact sheet");
    let n = u32::try_from(frames.len())?;
    let read = |i: usize| -> Result<Option<RgbaImage>> {
        let image = decode(&frames[i]);
        ensure!(!strict || image.is_some(), "Unreadable or oversized contact sheet frame {}", i + 1);
        Ok(image)
    };
    // Keep only the first readable image until its turn. Earlier slots are
    // placeholders and later slots are decoded once, inside the paint loop.
    let mut first = None;
    let mut start = frames.len();
    for i in 0..frames.len() {
        if let Some(image) = read(i)? {
            start = i;
            first = Some(image);
            break;
        }
    }
    let size = first.as_ref().map(|img| img.dimensions()).unwrap_or((320, 180));
    let l = layout(n, size.0, size.1, max_cols, max_width, 8);
    ensure!(u64::from(l.width) * u64::from(l.height) <= 32 * 1024 * 1024, "Contact sheet exceeds 32 megapixels");
    let mut sheet = RgbaImage::from_pixel(l.width, l.height, Rgba([18, 18, 22, 255]));
    for i in 0..frames.len() {
        let img = if i < start { None } else if i == start { first.take() } else { read(i)? };
        let (x, y) = l.origin(i as u32);
        let cell = match img {
            Some(im) if strict && im.dimensions() != size => bail!("Contact sheet frame {} has different dimensions", i + 1),
            Some(im) if im.dimensions() == (l.cell_w, l.cell_h) => im,
            Some(im) => imageops::resize(&im, l.cell_w, l.cell_h, imageops::FilterType::Triangle),
            None => RgbaImage::from_pixel(l.cell_w, l.cell_h, Rgba([48, 30, 30, 255])),
        };
        imageops::overlay(&mut sheet, &cell, x as i64, y as i64);
    }
    let parent = out.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    std::fs::create_dir_all(parent)?;
    let temp = tempfile::NamedTempFile::new_in(parent)?;
    sheet.save_with_format(temp.path(), image::ImageFormat::Png)?;
    temp.persist(out)?;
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

    fn frame(dir: &Path, name: &str, w: u32, h: u32, red: u8) -> PathBuf {
        let path = dir.join(name);
        RgbaImage::from_pixel(w, h, Rgba([red, 0, 0, 255])).save(&path).unwrap();
        path
    }

    #[test]
    fn verified_frames_preserve_order_and_portrait_aspect() {
        let dir = tempfile::tempdir().unwrap();
        let frames = [3, 1, 2].map(|r| frame(dir.path(), &format!("{r}.png"), 20, 40, r));
        let out = dir.path().join("sheet.png");
        let grid = compose_verified(&frames, 2, 44, &out).unwrap();
        assert_eq!((grid.cell_w, grid.cell_h), (10, 20));
        let sheet = image::open(out).unwrap().into_rgba8();
        for (i, red) in [3, 1, 2].into_iter().enumerate() {
            let (x,y) = grid.origin(i as u32);
            assert_eq!(sheet.get_pixel(x+3,y+6)[0], red);
        }
    }

    #[test]
    fn verified_failure_preserves_previous_output_and_ordinary_previews_keep_placeholders() {
        let dir = tempfile::tempdir().unwrap();
        let a = frame(dir.path(), "a.png", 40, 20, 190);
        let b = frame(dir.path(), "b.png", 20, 40, 80);
        let corrupt = dir.path().join("broken.png");
        std::fs::write(&corrupt, b"broken").unwrap();
        let out = dir.path().join("sheet.png");
        std::fs::write(&out, b"existing").unwrap();
        for bad in [corrupt.clone(), b.clone(), dir.path().join("missing.png")] {
            assert!(compose_verified(&[a.clone(), bad], 2, 128, &out).is_err());
            assert_eq!(std::fs::read(&out).unwrap(), b"existing");
        }
        let grid = compose(&[corrupt, a, b], 2, 128, &out).unwrap();
        assert_eq!((grid.cell_w, grid.cell_h), (40,20));
        let sheet = image::open(out).unwrap().into_rgba8();
        for (i, red) in [48, 190, 80].into_iter().enumerate() {
            let (x,y) = grid.origin(i as u32);
            assert_eq!(sheet.get_pixel(x+3,y+6)[0], red);
        }
    }

    #[test]
    fn excessive_sheet_and_frame_dimensions_fail_before_publish() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("sheet.png");
        let huge = frame(dir.path(), "large.png", 4097, 1, 25);
        assert!(compose_verified(&[huge], 1, 256, &out).is_err());
        let frame = frame(dir.path(), "valid.png", 1024, 1024, 25);
        assert!(compose_verified(&vec![frame; 33], 1, 2048, &out).is_err());
        assert!(!out.exists());
        assert_eq!(layout(u32::MAX,1,1,1,1,u32::MAX).height, u32::MAX);
    }
}
