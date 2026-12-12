//! 2D frame animation helpers: split a generated strip into frames, scale them to the base
//! sprite's size, align every frame on a common pivot (bottom-centre of the opaque bounds or the
//! alpha-weighted centre of mass), lock them to the base sprite's palette, onion-skin previews
//! and a uniform-cell spritesheet packer (padding, edge extrusion, optional power-of-two size).

use anyhow::{bail, Context, Result};
use image::{imageops, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

/// Where the shared pivot of all frames is taken from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum PivotMode {
    /// Centre of the opaque bounds horizontally, its bottom edge vertically (feet on the ground).
    #[default]
    BottomCenter,
    /// Alpha-weighted centre of mass horizontally (steadier for swinging limbs), bounds bottom vertically.
    CenterOfMass,
    /// Centre of the opaque bounds.
    Center,
}

impl PivotMode {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().replace('_', "-").as_str() {
            "bottom-center" | "bottom" | "feet" => Some(PivotMode::BottomCenter),
            "center-of-mass" | "com" | "mass" => Some(PivotMode::CenterOfMass),
            "center" | "middle" => Some(PivotMode::Center),
            _ => None,
        }
    }
}

/// Opaque bounds `(x, y, w, h)` (top-left origin) of pixels with alpha > `threshold`.
pub fn opaque_bounds(img: &RgbaImage, threshold: u8) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = img.dimensions();
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0u32, 0u32);
    for (x, y, p) in img.enumerate_pixels() {
        if p[3] > threshold {
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    if x0 == u32::MAX || w == 0 || h == 0 {
        return None;
    }
    Some((x0, y0, x1 - x0 + 1, y1 - y0 + 1))
}

/// Anchor point (sub-pixel, top-left origin, `y` grows down) of a frame.
pub fn anchor(img: &RgbaImage, mode: PivotMode, threshold: u8) -> Option<(f32, f32)> {
    let (x, y, w, h) = opaque_bounds(img, threshold)?;
    let bottom = (y + h) as f32;
    Some(match mode {
        PivotMode::BottomCenter => (x as f32 + w as f32 / 2.0, bottom),
        PivotMode::Center => (x as f32 + w as f32 / 2.0, y as f32 + h as f32 / 2.0),
        PivotMode::CenterOfMass => {
            let (mut sum, mut sx) = (0f64, 0f64);
            for (px, _, p) in img.enumerate_pixels() {
                if p[3] > threshold {
                    sum += p[3] as f64;
                    sx += p[3] as f64 * (px as f64 + 0.5);
                }
            }
            ((sx / sum.max(1.0)) as f32, bottom)
        }
    })
}

#[derive(Debug, Clone)]
pub struct Aligned {
    pub frames: Vec<RgbaImage>,
    /// Common cell size of every output frame.
    pub cell: (u32, u32),
    /// Pivot in pixels inside the cell (top-left origin).
    pub pivot_px: (u32, u32),
    /// Unity sprite pivot (0..1, bottom-left origin).
    pub pivot: [f32; 2],
    /// Offset applied to each source frame (so a frame's anchor lands on `pivot_px`).
    pub offsets: Vec<(i64, i64)>,
}

/// Translate every frame so their anchors coincide, cropped to the union of their opaque bounds
/// around the anchor plus `margin` pixels. Empty frames are an error.
pub fn align(frames: &[RgbaImage], mode: PivotMode, threshold: u8, margin: u32) -> Result<Aligned> {
    if frames.is_empty() {
        bail!("no frames to align");
    }
    let mut anchors = vec![];
    let (mut left, mut right, mut up, mut down) = (0f32, 0f32, 0f32, 0f32);
    for (i, f) in frames.iter().enumerate() {
        let (bx, by, bw, bh) = opaque_bounds(f, threshold).with_context(|| format!("frame {} is empty (no opaque pixels)", i + 1))?;
        let (ax, ay) = anchor(f, mode, threshold).unwrap();
        left = left.max(ax - bx as f32);
        right = right.max((bx + bw) as f32 - ax);
        up = up.max(ay - by as f32);
        down = down.max((by + bh) as f32 - ay);
        anchors.push((ax, ay));
    }
    let px = left.ceil() as u32 + margin;
    let py = up.ceil() as u32 + margin;
    let cw = px + right.ceil() as u32 + margin;
    let ch = py + down.ceil() as u32 + margin;
    let (cw, ch) = (cw.max(1), ch.max(1));
    let mut out = vec![];
    let mut offsets = vec![];
    for (f, (ax, ay)) in frames.iter().zip(&anchors) {
        let dx = (px as f32 - ax).round() as i64;
        let dy = (py as f32 - ay).round() as i64;
        let mut cell = RgbaImage::new(cw, ch);
        imageops::overlay(&mut cell, f, dx, dy);
        out.push(cell);
        offsets.push((dx, dy));
    }
    let pivot = [px as f32 / cw as f32, 1.0 - py as f32 / ch as f32];
    Ok(Aligned { frames: out, cell: (cw, ch), pivot_px: (px, py), pivot, offsets })
}

/// Split a horizontal strip into `n` equal-width cells.
pub fn split_strip(strip: &RgbaImage, n: u32) -> Result<Vec<RgbaImage>> {
    if n == 0 || n > 64 {
        bail!("frame count must be 1..64");
    }
    let (w, h) = strip.dimensions();
    if w < n {
        bail!("strip is narrower than {n} pixels");
    }
    let mut out = vec![];
    for i in 0..n {
        let x0 = (w as u64 * i as u64 / n as u64) as u32;
        let x1 = (w as u64 * (i as u64 + 1) / n as u64) as u32;
        out.push(imageops::crop_imm(strip, x0, 0, x1 - x0, h).to_image());
    }
    Ok(out)
}

/// Make near-uniform backgrounds transparent when a generated image has no alpha: pixels within
/// `tolerance` (0..255 per channel) of the corner colour become transparent.
pub fn key_out_background(img: &mut RgbaImage, tolerance: u8) -> bool {
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        return false;
    }
    if img.pixels().any(|p| p[3] < 250) {
        return false; // already has transparency
    }
    let corners = [*img.get_pixel(0, 0), *img.get_pixel(w - 1, 0), *img.get_pixel(0, h - 1), *img.get_pixel(w - 1, h - 1)];
    let bg = corners[0];
    let close = |a: &Rgba<u8>, b: &Rgba<u8>| (0..3).all(|c| a[c].abs_diff(b[c]) <= tolerance);
    if !corners.iter().all(|c| close(c, &bg)) {
        return false;
    }
    for p in img.pixels_mut() {
        if close(p, &bg) {
            p[3] = 0;
        }
    }
    true
}

/// Scale a frame so its opaque height becomes `target_h` (nearest for pixel art, Lanczos otherwise).
pub fn scale_to_height(img: &RgbaImage, target_h: u32, pixel_art: bool, threshold: u8) -> Result<RgbaImage> {
    let (_, _, _, bh) = opaque_bounds(img, threshold).context("frame is empty")?;
    if target_h == 0 {
        bail!("target height must be > 0");
    }
    let k = target_h as f64 / bh as f64;
    let (w, h) = img.dimensions();
    let nw = ((w as f64 * k).round() as u32).max(1);
    let nh = ((h as f64 * k).round() as u32).max(1);
    let filter = if pixel_art { imageops::FilterType::Nearest } else { imageops::FilterType::Lanczos3 };
    let mut out = imageops::resize(img, nw, nh, filter);
    if pixel_art {
        // hard alpha keeps pixel art crisp after resampling
        for p in out.pixels_mut() {
            p[3] = if p[3] >= 128 { 255 } else { 0 };
        }
    }
    Ok(out)
}

/// Up to `max` palette colours of a sprite (opaque pixels), most frequent first, after merging
/// colours within a 5-bit-per-channel bucket.
pub fn extract_palette(img: &RgbaImage, max: usize) -> Vec<[u8; 3]> {
    use std::collections::HashMap;
    let mut buckets: HashMap<[u8; 3], (u64, [u64; 3])> = HashMap::new();
    for p in img.pixels() {
        if p[3] < 128 {
            continue;
        }
        let key = [p[0] >> 3, p[1] >> 3, p[2] >> 3];
        let e = buckets.entry(key).or_insert((0, [0; 3]));
        e.0 += 1;
        for c in 0..3 {
            e.1[c] += p[c] as u64;
        }
    }
    let mut v: Vec<(u64, [u8; 3])> = buckets.into_values().map(|(n, s)| (n, [(s[0] / n) as u8, (s[1] / n) as u8, (s[2] / n) as u8])).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
    v.into_iter().take(max.max(1)).map(|(_, c)| c).collect()
}

/// Map every opaque pixel to the nearest palette colour (no dithering — keeps frames stable).
pub fn palette_lock(img: &RgbaImage, palette: &[[u8; 3]]) -> Result<RgbaImage> {
    crate::sprite_ops::quantize(img, palette, false)
}

/// Onion-skin composite: up to `before` previous frames tinted red and `after` next frames tinted
/// green behind the current frame, each fading with distance.
pub fn onion_skin(frames: &[RgbaImage], index: usize, before: usize, after: usize, opacity: f32) -> Result<RgbaImage> {
    let cur = frames.get(index).context("frame index out of range")?;
    let (w, h) = cur.dimensions();
    let mut out = RgbaImage::new(w, h);
    let tinted = |src: &RgbaImage, tint: [u8; 3], a: f32| {
        let mut t = RgbaImage::new(w, h);
        for (x, y, p) in src.enumerate_pixels() {
            if x < w && y < h && p[3] > 0 {
                let mix = |c: usize| ((p[c] as f32 * 0.35) + (tint[c] as f32 * 0.65)) as u8;
                t.put_pixel(x, y, Rgba([mix(0), mix(1), mix(2), (p[3] as f32 * a).round() as u8]));
            }
        }
        t
    };
    for d in (1..=before).rev() {
        if let Some(f) = index.checked_sub(d).and_then(|i| frames.get(i)) {
            imageops::overlay(&mut out, &tinted(f, [255, 70, 70], opacity / d as f32), 0, 0);
        }
    }
    for d in (1..=after).rev() {
        if let Some(f) = frames.get(index + d) {
            imageops::overlay(&mut out, &tinted(f, [70, 220, 110], opacity / d as f32), 0, 0);
        }
    }
    imageops::overlay(&mut out, cur, 0, 0);
    Ok(out)
}

/// Packed cell of a spritesheet (top-left origin) plus Unity's bottom-left rect.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SheetRect {
    pub name: String,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    /// `[x, y, w, h]` with Unity's bottom-left origin.
    pub unity_rect: [u32; 4],
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GridPack {
    pub padding: u32,
    pub extrude: u32,
    pub power_of_two: bool,
    /// 0 = choose a near-square grid.
    pub columns: u32,
    pub max_size: u32,
}

impl Default for GridPack {
    fn default() -> Self {
        Self { padding: 2, extrude: 0, power_of_two: false, columns: 0, max_size: 8192 }
    }
}

/// Columns for `n` cells of `cw`×`ch` so the sheet is close to square.
pub fn auto_columns(n: usize, cw: u32, ch: u32) -> u32 {
    if n == 0 {
        return 1;
    }
    let mut best = (u64::MAX, 1u32);
    for cols in 1..=n as u32 {
        let rows = (n as u32).div_ceil(cols);
        let (w, h) = (cols as u64 * cw as u64, rows as u64 * ch as u64);
        let score = w.max(h) * 1000 + w.abs_diff(h);
        if score < best.0 {
            best = (score, cols);
        }
    }
    best.1
}

/// Pack equally sized (aligned) frames into a grid sheet. Frames smaller than the largest are
/// placed bottom-centred in their cell, so a shared bottom-centre pivot stays valid.
pub fn pack_grid(frames: &[(String, RgbaImage)], opts: &GridPack) -> Result<(RgbaImage, Vec<SheetRect>)> {
    if frames.is_empty() {
        bail!("no frames to pack");
    }
    let mut seen = std::collections::BTreeSet::new();
    for (n, _) in frames {
        if !seen.insert(n.as_str()) {
            bail!("duplicate frame name `{n}`");
        }
    }
    let cw = frames.iter().map(|(_, f)| f.width()).max().unwrap();
    let ch = frames.iter().map(|(_, f)| f.height()).max().unwrap();
    let cols = if opts.columns == 0 { auto_columns(frames.len(), cw, ch) } else { opts.columns.min(frames.len() as u32).max(1) };
    let rows = (frames.len() as u32).div_ceil(cols);
    let border = opts.padding + opts.extrude;
    let stride_w = cw + 2 * border;
    let stride_h = ch + 2 * border;
    let mut w = cols * stride_w;
    let mut h = rows * stride_h;
    if opts.power_of_two {
        w = w.next_power_of_two();
        h = h.next_power_of_two();
    }
    if w > opts.max_size || h > opts.max_size {
        bail!("sheet would be {w}×{h} (max {}); use fewer frames per sheet or smaller frames", opts.max_size);
    }
    let mut sheet = RgbaImage::new(w, h);
    let mut rects = vec![];
    for (i, (name, f)) in frames.iter().enumerate() {
        let (c, r) = (i as u32 % cols, i as u32 / cols);
        let x = c * stride_w + border;
        let y = r * stride_h + border;
        let ox = (cw - f.width()) / 2;
        let oy = ch - f.height();
        imageops::overlay(&mut sheet, f, (x + ox) as i64, (y + oy) as i64);
        if opts.extrude > 0 {
            extrude_cell(&mut sheet, x, y, cw, ch, opts.extrude);
        }
        rects.push(SheetRect { name: name.clone(), x, y, w: cw, h: ch, unity_rect: [x, h - y - ch, cw, ch] });
    }
    Ok((sheet, rects))
}

fn extrude_cell(img: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, n: u32) {
    let (iw, ih) = img.dimensions();
    for e in 1..=n {
        for i in 0..w {
            let top = *img.get_pixel(x + i, y);
            let bottom = *img.get_pixel(x + i, y + h - 1);
            if y >= e {
                img.put_pixel(x + i, y - e, top);
            }
            if y + h - 1 + e < ih {
                img.put_pixel(x + i, y + h - 1 + e, bottom);
            }
        }
        for j in 0..h {
            let l = *img.get_pixel(x, y + j);
            let r = *img.get_pixel(x + w - 1, y + j);
            if x >= e {
                img.put_pixel(x - e, y + j, l);
            }
            if x + w - 1 + e < iw {
                img.put_pixel(x + w - 1 + e, y + j, r);
            }
        }
    }
}

/// True when no two rects overlap (padding included when `gap` > 0: rects must be ≥ gap apart).
pub fn no_overlaps(rects: &[SheetRect], gap: u32) -> bool {
    for (i, a) in rects.iter().enumerate() {
        for b in &rects[i + 1..] {
            let sep_x = a.x + a.w + gap <= b.x || b.x + b.w + gap <= a.x;
            let sep_y = a.y + a.h + gap <= b.y || b.y + b.h + gap <= a.y;
            if !(sep_x || sep_y) {
                return false;
            }
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A frame with a `w`×`h` opaque block whose top-left is at (x, y).
    fn block(cw: u32, ch: u32, x: u32, y: u32, w: u32, h: u32, c: [u8; 3]) -> RgbaImage {
        let mut img = RgbaImage::new(cw, ch);
        for yy in y..y + h {
            for xx in x..x + w {
                img.put_pixel(xx, yy, Rgba([c[0], c[1], c[2], 255]));
            }
        }
        img
    }

    #[test]
    fn bounds_and_anchors() {
        let f = block(32, 32, 5, 10, 6, 8, [255, 0, 0]);
        assert_eq!(opaque_bounds(&f, 0), Some((5, 10, 6, 8)));
        assert_eq!(anchor(&f, PivotMode::BottomCenter, 0), Some((8.0, 18.0)));
        assert_eq!(anchor(&f, PivotMode::Center, 0), Some((8.0, 14.0)));
        let com = anchor(&f, PivotMode::CenterOfMass, 0).unwrap();
        assert!((com.0 - 8.0).abs() < 1e-4 && com.1 == 18.0);
        assert_eq!(opaque_bounds(&RgbaImage::new(4, 4), 0), None);
        assert_eq!(PivotMode::parse("bottom_center"), Some(PivotMode::BottomCenter));
        assert_eq!(PivotMode::parse("COM"), Some(PivotMode::CenterOfMass));
    }

    #[test]
    fn align_puts_feet_on_one_pivot() {
        // same 6×8 body drawn at different places, plus a taller frame (arm raised)
        let frames = vec![block(40, 40, 2, 2, 6, 8, [255, 0, 0]), block(40, 40, 20, 25, 6, 8, [0, 255, 0]), block(40, 40, 10, 5, 6, 14, [0, 0, 255])];
        let a = align(&frames, PivotMode::BottomCenter, 0, 1).unwrap();
        assert_eq!(a.frames.len(), 3);
        // cell = 3 left + 3 right + 2 margin; up = 14, down = 0
        assert_eq!(a.cell, (8, 16));
        assert_eq!(a.pivot_px, (4, 15));
        for f in &a.frames {
            assert_eq!(f.dimensions(), a.cell);
            let (bx, by, bw, bh) = opaque_bounds(f, 0).unwrap();
            assert_eq!(by + bh, a.pivot_px.1, "feet on the pivot row");
            assert_eq!(bx * 2 + bw, a.pivot_px.0 * 2, "centred on the pivot column");
        }
        assert!((a.pivot[0] - 0.5).abs() < 1e-6 && (a.pivot[1] - (1.0 - 15.0 / 16.0)).abs() < 1e-6);
        assert!(align(&[RgbaImage::new(4, 4)], PivotMode::BottomCenter, 0, 0).is_err());
        assert!(align(&[], PivotMode::Center, 0, 0).is_err());
    }

    #[test]
    fn strip_split_scale_and_keying() {
        let mut strip = RgbaImage::from_pixel(90, 30, Rgba([250, 250, 250, 255]));
        for i in 0..3u32 {
            for y in 10..20 {
                for x in (i * 30 + 10)..(i * 30 + 15) {
                    strip.put_pixel(x, y, Rgba([20, 20, 20, 255]));
                }
            }
        }
        assert!(key_out_background(&mut strip, 12));
        assert!(!key_out_background(&mut strip, 12), "already transparent");
        let cells = split_strip(&strip, 3).unwrap();
        assert_eq!(cells.len(), 3);
        for c in &cells {
            assert_eq!(c.dimensions(), (30, 30));
            assert_eq!(opaque_bounds(c, 0), Some((10, 10, 5, 10)));
        }
        let up = scale_to_height(&cells[0], 20, true, 0).unwrap();
        assert_eq!(opaque_bounds(&up, 0).unwrap().3, 20);
        assert!(up.pixels().all(|p| p[3] == 0 || p[3] == 255), "hard alpha for pixel art");
        assert!(split_strip(&strip, 0).is_err() && split_strip(&RgbaImage::new(2, 2), 3).is_err());
    }

    #[test]
    fn palette_extract_and_lock() {
        let mut base = block(8, 8, 0, 0, 8, 4, [200, 40, 40]);
        for y in 4..8 {
            for x in 0..8 {
                base.put_pixel(x, y, Rgba([40, 40, 200, 255]));
            }
        }
        base.put_pixel(0, 0, Rgba([201, 41, 41, 255])); // same 5-bit bucket as the red
        let pal = extract_palette(&base, 8);
        assert_eq!(pal.len(), 2);
        let off = block(8, 8, 0, 0, 8, 8, [180, 60, 60]);
        let locked = palette_lock(&off, &pal).unwrap();
        let c = locked.get_pixel(3, 3);
        assert!(pal.iter().any(|p| p[0] == c[0] && p[1] == c[1] && p[2] == c[2]), "{c:?} not in {pal:?}");
        assert_eq!(extract_palette(&RgbaImage::new(2, 2), 4), Vec::<[u8; 3]>::new());
    }

    #[test]
    fn onion_skin_layers_neighbours_behind() {
        let frames = vec![block(10, 10, 0, 0, 3, 3, [255, 255, 255]), block(10, 10, 4, 4, 2, 2, [255, 255, 255]), block(10, 10, 7, 7, 3, 3, [255, 255, 255])];
        let o = onion_skin(&frames, 1, 1, 1, 0.5).unwrap();
        let prev = o.get_pixel(1, 1);
        let next = o.get_pixel(8, 8);
        let cur = o.get_pixel(4, 4);
        assert!(prev[0] > prev[1] && prev[3] > 0 && prev[3] < 255, "previous frame tinted red, translucent");
        assert!(next[1] > next[0] && next[3] > 0, "next frame tinted green");
        assert_eq!(*cur, Rgba([255, 255, 255, 255]), "current frame on top");
        assert!(onion_skin(&frames, 9, 1, 1, 0.5).is_err());
    }

    #[test]
    fn grid_packer_cells_padding_pot_and_unity_rects() {
        let frames: Vec<(String, RgbaImage)> = (0..5).map(|i| (format!("walk_{:02}", i + 1), block(12, 20, 2, 2, 8, 18, [255, 0, 0]))).collect();
        let opts = GridPack { padding: 2, extrude: 1, power_of_two: false, columns: 0, max_size: 4096 };
        let (sheet, rects) = pack_grid(&frames, &opts).unwrap();
        assert_eq!(rects.len(), 5);
        assert!(no_overlaps(&rects, 2 * (opts.padding + opts.extrude)), "cells keep the padding apart");
        for r in &rects {
            assert_eq!((r.w, r.h), (12, 20));
            assert!(r.x + r.w <= sheet.width() && r.y + r.h <= sheet.height());
            assert_eq!(r.unity_rect, [r.x, sheet.height() - r.y - r.h, r.w, r.h]);
            assert_eq!(*sheet.get_pixel(r.x + 3, r.y + 3), Rgba([255, 0, 0, 255]));
        }
        let cols = auto_columns(5, 12, 20);
        assert_eq!(sheet.width(), cols * (12 + 6));
        let (pot, _) = pack_grid(&frames, &GridPack { power_of_two: true, ..opts.clone() }).unwrap();
        assert!(pot.width().is_power_of_two() && pot.height().is_power_of_two());
        let (one_row, r1) = pack_grid(&frames, &GridPack { columns: 5, ..opts.clone() }).unwrap();
        assert_eq!(one_row.height(), 20 + 6);
        assert!(r1.iter().all(|r| r.y == r1[0].y));
        // smaller frames are bottom-centred in their cell
        let mixed = vec![("a".to_string(), block(10, 10, 0, 0, 10, 10, [0, 255, 0])), ("b".to_string(), block(4, 4, 0, 0, 4, 4, [0, 0, 255]))];
        let (s2, r2) = pack_grid(&mixed, &GridPack { padding: 0, ..Default::default() }).unwrap();
        let b = &r2[1];
        assert_eq!(*s2.get_pixel(b.x + 3, b.y + 6), Rgba([0, 0, 255, 255]));
        assert_eq!(s2.get_pixel(b.x + 3, b.y + 5)[3], 0);
        assert!(pack_grid(&[("x".into(), block(2, 2, 0, 0, 2, 2, [1, 1, 1])), ("x".into(), block(2, 2, 0, 0, 2, 2, [1, 1, 1]))], &opts).is_err());
        assert!(pack_grid(&frames, &GridPack { max_size: 16, ..opts }).is_err());
        assert!(!no_overlaps(&[SheetRect { name: "a".into(), x: 0, y: 0, w: 5, h: 5, unity_rect: [0; 4] }, SheetRect { name: "b".into(), x: 4, y: 4, w: 5, h: 5, unity_rect: [0; 4] }], 0));
    }
}
