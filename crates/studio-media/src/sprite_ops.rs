//! 2D sprite operations behind the `sprite_tool` MCP tool: atlas packing,
//! grid slicing, pixelation, palette quantisation / swapping, outlines,
//! trimming and padding. Everything works on RGBA in memory; the file
//! wrappers write PNGs and run them through oxipng.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use image::{Rgba, RgbaImage};
use serde::{Deserialize, Serialize};

use crate::style::rgb_to_lab;

// ---------------------------------------------------------------------------
// Colour helpers
// ---------------------------------------------------------------------------

/// Parse `#RRGGBB` / `RRGGBB` / `#RRGGBBAA`.
pub fn parse_color(s: &str) -> Result<[u8; 4]> {
    let h = s.trim().trim_start_matches('#');
    let v = u32::from_str_radix(h, 16).with_context(|| format!("bad colour `{s}`"))?;
    Ok(match h.len() {
        6 => [(v >> 16) as u8, (v >> 8) as u8, v as u8, 255],
        8 => [(v >> 24) as u8, (v >> 16) as u8, (v >> 8) as u8, v as u8],
        _ => bail!("bad colour `{s}` (use #RRGGBB or #RRGGBBAA)"),
    })
}

pub fn hex(c: [u8; 3]) -> String {
    format!("#{:02X}{:02X}{:02X}", c[0], c[1], c[2])
}

fn delta_e(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Nearest-colour mapper in CIELAB with a per-colour cache.
struct Nearest {
    pal: Vec<([u8; 3], [f32; 3])>,
    cache: HashMap<[u8; 3], [u8; 3]>,
}

impl Nearest {
    fn new(palette: &[[u8; 3]]) -> Self {
        Self { pal: palette.iter().map(|&c| (c, rgb_to_lab(c))).collect(), cache: HashMap::new() }
    }
    fn map(&mut self, c: [u8; 3]) -> [u8; 3] {
        if let Some(v) = self.cache.get(&c) {
            return *v;
        }
        let lab = rgb_to_lab(c);
        let best = self
            .pal
            .iter()
            .min_by(|a, b| delta_e(a.1, lab).total_cmp(&delta_e(b.1, lab)))
            .map(|p| p.0)
            .unwrap_or(c);
        self.cache.insert(c, best);
        best
    }
}

const BAYER4: [[f32; 4]; 4] = [[0.0, 8.0, 2.0, 10.0], [12.0, 4.0, 14.0, 6.0], [3.0, 11.0, 1.0, 9.0], [15.0, 7.0, 13.0, 5.0]];

/// Map every opaque pixel to the nearest palette colour (ΔE76 in CIELAB);
/// optional ordered (Bayer 4×4) dithering. Alpha is preserved.
pub fn quantize(img: &RgbaImage, palette: &[[u8; 3]], dither: bool) -> Result<RgbaImage> {
    if palette.is_empty() {
        bail!("no palette: pass `palette` or add hex colours to the style bible's Palette section");
    }
    let mut n = Nearest::new(palette);
    let mut out = img.clone();
    let spread = if dither { 48.0 } else { 0.0 };
    for (x, y, p) in out.enumerate_pixels_mut() {
        if p[3] == 0 {
            continue;
        }
        let t = if dither { BAYER4[(y % 4) as usize][(x % 4) as usize] / 16.0 - 0.5 } else { 0.0 };
        let adj = |v: u8| (v as f32 + t * spread).clamp(0.0, 255.0) as u8;
        let m = n.map([adj(p[0]), adj(p[1]), adj(p[2])]);
        *p = Rgba([m[0], m[1], m[2], p[3]]);
    }
    Ok(out)
}

/// Unique opaque colours (for reports / tests).
pub fn unique_colors(img: &RgbaImage) -> usize {
    let mut set = std::collections::HashSet::new();
    for p in img.pixels() {
        if p[3] > 0 {
            set.insert([p[0], p[1], p[2]]);
        }
    }
    set.len()
}

// ---------------------------------------------------------------------------
// Pixelate / trim / pad / outline / swap
// ---------------------------------------------------------------------------

/// Nearest-neighbour downscale by `factor` (each output pixel samples its
/// block's centre), optional hard alpha (0/255) and optional palette.
pub fn pixelate(img: &RgbaImage, factor: u32, hard_alpha: bool, palette: Option<&[[u8; 3]]>, upscale: bool) -> Result<RgbaImage> {
    if !(2..=64).contains(&factor) {
        bail!("factor must be 2..=64");
    }
    let (w, h) = img.dimensions();
    let (nw, nh) = ((w / factor).max(1), (h / factor).max(1));
    let mut small = RgbaImage::new(nw, nh);
    for y in 0..nh {
        for x in 0..nw {
            let sx = (x * factor + factor / 2).min(w - 1);
            let sy = (y * factor + factor / 2).min(h - 1);
            let mut p = *img.get_pixel(sx, sy);
            if hard_alpha {
                p[3] = if p[3] >= 128 { 255 } else { 0 };
            }
            small.put_pixel(x, y, p);
        }
    }
    if let Some(pal) = palette {
        small = quantize(&small, pal, false)?;
    }
    if upscale {
        small = image::imageops::resize(&small, nw * factor, nh * factor, image::imageops::FilterType::Nearest);
    }
    Ok(small)
}

/// Tight bounds of pixels with alpha > `threshold`: (x, y, w, h).
pub fn opaque_bounds(img: &RgbaImage, threshold: u8) -> Option<(u32, u32, u32, u32)> {
    let (w, h) = img.dimensions();
    let (mut x0, mut y0, mut x1, mut y1) = (w, h, 0u32, 0u32);
    let mut any = false;
    for (x, y, p) in img.enumerate_pixels() {
        if p[3] > threshold {
            any = true;
            x0 = x0.min(x);
            y0 = y0.min(y);
            x1 = x1.max(x);
            y1 = y1.max(y);
        }
    }
    any.then(|| (x0, y0, x1 - x0 + 1, y1 - y0 + 1))
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct TrimInfo {
    pub offset_x: u32,
    pub offset_y: u32,
    pub width: u32,
    pub height: u32,
    pub source_width: u32,
    pub source_height: u32,
}

pub fn trim(img: &RgbaImage, threshold: u8) -> Result<(RgbaImage, TrimInfo)> {
    let (x, y, w, h) = opaque_bounds(img, threshold).context("image is fully transparent")?;
    let out = image::imageops::crop_imm(img, x, y, w, h).to_image();
    Ok((out, TrimInfo { offset_x: x, offset_y: y, width: w, height: h, source_width: img.width(), source_height: img.height() }))
}

/// Transparent padding: `pixels` on every side, then (optionally) centred up to the next power of two.
pub fn pad(img: &RgbaImage, pixels: u32, to_pot: bool) -> RgbaImage {
    let (mut w, mut h) = (img.width() + 2 * pixels, img.height() + 2 * pixels);
    if to_pot {
        w = w.next_power_of_two();
        h = h.next_power_of_two();
    }
    let mut out = RgbaImage::new(w, h);
    let ox = (w - img.width()) / 2;
    let oy = (h - img.height()) / 2;
    image::imageops::overlay(&mut out, img, ox as i64, oy as i64);
    out
}

/// Solid outline `thickness` px around pixels with alpha > `threshold` (canvas grows by `thickness`).
pub fn outline(img: &RgbaImage, color: [u8; 4], thickness: u32, threshold: u8) -> Result<RgbaImage> {
    if thickness == 0 || thickness > 32 {
        bail!("thickness must be 1..=32");
    }
    let t = thickness as i64;
    let src = pad(img, thickness, false);
    let (w, h) = src.dimensions();
    let mut out = src.clone();
    let r2 = (t * t) as f32 + 0.5;
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            if src.get_pixel(x as u32, y as u32)[3] > threshold {
                continue;
            }
            let mut hit = false;
            'n: for dy in -t..=t {
                for dx in -t..=t {
                    if (dx * dx + dy * dy) as f32 > r2 {
                        continue;
                    }
                    let (nx, ny) = (x + dx, y + dy);
                    if nx >= 0 && ny >= 0 && nx < w as i64 && ny < h as i64 && src.get_pixel(nx as u32, ny as u32)[3] > threshold {
                        hit = true;
                        break 'n;
                    }
                }
            }
            if hit {
                out.put_pixel(x as u32, y as u32, Rgba(color));
            }
        }
    }
    Ok(out)
}

/// Replace colours within `tolerance` ΔE of each `from` with its `to` (alpha kept).
pub fn palette_swap(img: &RgbaImage, map: &[([u8; 3], [u8; 3])], tolerance: f32) -> (RgbaImage, usize) {
    let labs: Vec<([f32; 3], [u8; 3])> = map.iter().map(|(f, t)| (rgb_to_lab(*f), *t)).collect();
    let mut out = img.clone();
    let mut changed = 0;
    let mut cache: HashMap<[u8; 3], Option<[u8; 3]>> = HashMap::new();
    for p in out.pixels_mut() {
        if p[3] == 0 {
            continue;
        }
        let c = [p[0], p[1], p[2]];
        let to = *cache.entry(c).or_insert_with(|| {
            let lab = rgb_to_lab(c);
            labs.iter().filter(|(f, _)| delta_e(*f, lab) <= tolerance).min_by(|a, b| delta_e(a.0, lab).total_cmp(&delta_e(b.0, lab))).map(|(_, t)| *t)
        });
        if let Some(t) = to {
            *p = Rgba([t[0], t[1], t[2], p[3]]);
            changed += 1;
        }
    }
    (out, changed)
}

// ---------------------------------------------------------------------------
// Grid slicing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct GridCell {
    pub index: u32,
    pub col: u32,
    pub row: u32,
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
    pub empty: bool,
}

/// Cells of a sprite sheet: either fixed `cell_w × cell_h` or `cols × rows`, with outer `margin` and inner `spacing`.
pub fn grid_cells(width: u32, height: u32, cell: Option<(u32, u32)>, grid: Option<(u32, u32)>, margin: u32, spacing: u32) -> Result<Vec<GridCell>> {
    let (cw, ch) = match (cell, grid) {
        (Some((w, h)), _) if w > 0 && h > 0 => (w, h),
        (_, Some((c, r))) if c > 0 && r > 0 => {
            let iw = width.saturating_sub(2 * margin + spacing * (c - 1));
            let ih = height.saturating_sub(2 * margin + spacing * (r - 1));
            (iw / c, ih / r)
        }
        _ => bail!("pass cellWidth+cellHeight or columns+rows"),
    };
    if cw == 0 || ch == 0 {
        bail!("cells would be empty");
    }
    let mut out = vec![];
    let mut row = 0;
    let mut y = margin;
    while y + ch <= height.saturating_sub(margin) {
        let mut col = 0;
        let mut x = margin;
        while x + cw <= width.saturating_sub(margin) {
            out.push(GridCell { index: out.len() as u32, col, row, x, y, w: cw, h: ch, empty: false });
            col += 1;
            x += cw + spacing;
        }
        row += 1;
        y += ch + spacing;
    }
    if out.is_empty() {
        bail!("image {width}×{height} is smaller than one {cw}×{ch} cell");
    }
    Ok(out)
}

// ---------------------------------------------------------------------------
// Atlas packing (shelf, height-sorted)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct AtlasOptions {
    pub padding: u32,
    pub power_of_two: bool,
    pub max_size: u32,
    pub trim: bool,
    /// Duplicate edge pixels outward (prevents bleeding with bilinear filtering).
    pub extrude: u32,
}

impl Default for AtlasOptions {
    fn default() -> Self {
        Self { padding: 2, power_of_two: true, max_size: 4096, trim: true, extrude: 0 }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Rect {
    pub x: u32,
    pub y: u32,
    pub w: u32,
    pub h: u32,
}

/// TexturePacker-compatible frame record (+ `unityRect`, origin bottom-left, for sprite import).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AtlasFrame {
    pub filename: String,
    pub frame: Rect,
    pub rotated: bool,
    pub trimmed: bool,
    pub sprite_source_size: Rect,
    pub source_size: Rect,
    pub unity_rect: Rect,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AtlasReport {
    pub atlas: PathBuf,
    pub json: PathBuf,
    pub width: u32,
    pub height: u32,
    pub frames: Vec<AtlasFrame>,
    /// Fraction of atlas pixels covered by sprites.
    pub occupancy: f32,
}

/// Shelf placement for sizes (already including padding). Returns positions and used height.
fn shelf_pack(sizes: &[(u32, u32)], order: &[usize], width: u32) -> Option<(Vec<(u32, u32)>, u32)> {
    let mut pos = vec![(0, 0); sizes.len()];
    let (mut x, mut y, mut shelf_h) = (0u32, 0u32, 0u32);
    for &i in order {
        let (w, h) = sizes[i];
        if w > width {
            return None;
        }
        if x + w > width {
            y += shelf_h;
            x = 0;
            shelf_h = 0;
        }
        pos[i] = (x, y);
        x += w;
        shelf_h = shelf_h.max(h);
    }
    Some((pos, y + shelf_h))
}

/// Pack named images into one atlas. Returns the atlas image and frames (atlas coordinates, top-left origin).
pub fn pack(images: &[(String, RgbaImage)], opts: &AtlasOptions) -> Result<(RgbaImage, Vec<AtlasFrame>)> {
    if images.is_empty() {
        bail!("no input images");
    }
    let border = opts.padding + opts.extrude;
    let mut items = vec![];
    for (name, img) in images {
        let (cropped, info) = if opts.trim {
            match trim(img, 0) {
                Ok(t) => t,
                Err(_) => (RgbaImage::new(1, 1), TrimInfo { offset_x: 0, offset_y: 0, width: 1, height: 1, source_width: img.width(), source_height: img.height() }),
            }
        } else {
            (img.clone(), TrimInfo { offset_x: 0, offset_y: 0, width: img.width(), height: img.height(), source_width: img.width(), source_height: img.height() })
        };
        items.push((name.clone(), cropped, info));
    }
    let sizes: Vec<(u32, u32)> = items.iter().map(|(_, i, _)| (i.width() + 2 * border, i.height() + 2 * border)).collect();
    let mut order: Vec<usize> = (0..items.len()).collect();
    order.sort_by_key(|&i| (std::cmp::Reverse(sizes[i].1), std::cmp::Reverse(sizes[i].0)));
    let area: u64 = sizes.iter().map(|(w, h)| *w as u64 * *h as u64).sum();
    let widest = sizes.iter().map(|s| s.0).max().unwrap_or(1);
    let start = ((area as f64).sqrt() as u32).max(widest).max(1);
    let mut candidates: Vec<u32> = vec![];
    if opts.power_of_two {
        let mut w = start.next_power_of_two();
        while w <= opts.max_size {
            candidates.push(w);
            w *= 2;
        }
    } else {
        let mut w = start;
        while w <= opts.max_size {
            candidates.push(w);
            w += (w / 8).max(16);
        }
        candidates.push(opts.max_size);
    }
    // (area, width, height, positions)
    type Layout = (u64, u32, u32, Vec<(u32, u32)>);
    let mut best: Option<Layout> = None;
    for w in candidates {
        if w < widest {
            continue;
        }
        let Some((pos, used_h)) = shelf_pack(&sizes, &order, w) else { continue };
        let h = if opts.power_of_two { used_h.next_power_of_two() } else { used_h };
        if h > opts.max_size {
            continue;
        }
        let a = w as u64 * h as u64;
        if best.as_ref().map(|b| a < b.0 || (a == b.0 && w.abs_diff(h) < b.1.abs_diff(b.2))).unwrap_or(true) {
            best = Some((a, w, h, pos));
        }
    }
    let (_, aw, ah, pos) = best.with_context(|| format!("sprites do not fit in {0}×{0}; raise maxSize or split the atlas", opts.max_size))?;
    let mut atlas = RgbaImage::new(aw, ah);
    let mut frames = vec![];
    for (i, (name, img, info)) in items.iter().enumerate() {
        let (px, py) = pos[i];
        let (x, y) = (px + border, py + border);
        image::imageops::overlay(&mut atlas, img, x as i64, y as i64);
        if opts.extrude > 0 {
            extrude(&mut atlas, x, y, img.width(), img.height(), opts.extrude);
        }
        frames.push(AtlasFrame {
            filename: name.clone(),
            frame: Rect { x, y, w: img.width(), h: img.height() },
            rotated: false,
            trimmed: info.width != info.source_width || info.height != info.source_height,
            sprite_source_size: Rect { x: info.offset_x, y: info.offset_y, w: info.width, h: info.height },
            source_size: Rect { x: 0, y: 0, w: info.source_width, h: info.source_height },
            unity_rect: Rect { x, y: ah - y - img.height(), w: img.width(), h: img.height() },
        });
    }
    Ok((atlas, frames))
}

fn extrude(atlas: &mut RgbaImage, x: u32, y: u32, w: u32, h: u32, n: u32) {
    let (aw, ah) = atlas.dimensions();
    for e in 1..=n {
        for i in 0..w {
            let top = *atlas.get_pixel(x + i, y);
            let bot = *atlas.get_pixel(x + i, y + h - 1);
            if y >= e {
                atlas.put_pixel(x + i, y - e, top);
            }
            if y + h - 1 + e < ah {
                atlas.put_pixel(x + i, y + h - 1 + e, bot);
            }
        }
        for j in 0..h {
            let l = *atlas.get_pixel(x, y + j);
            let r = *atlas.get_pixel(x + w - 1, y + j);
            if x >= e {
                atlas.put_pixel(x - e, y + j, l);
            }
            if x + w - 1 + e < aw {
                atlas.put_pixel(x + w - 1 + e, y + j, r);
            }
        }
    }
}

// ---------------------------------------------------------------------------
// File wrappers
// ---------------------------------------------------------------------------

pub fn load(path: &Path) -> Result<RgbaImage> {
    Ok(image::open(path).with_context(|| format!("open {}", path.display()))?.to_rgba8())
}

/// Save as PNG (atomic) and losslessly optimise with oxipng (level 2).
pub fn save_png(img: &RgbaImage, path: &Path) -> Result<u64> {
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let tmp = path.with_extension("tmp.png");
    img.save_with_format(&tmp, image::ImageFormat::Png).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, path)?;
    let rep = crate::sprite::optimize_png(path, None, 2)?;
    Ok(rep.bytes_after)
}

/// Pack files into `out_png` and write `<out_png stem>.json` (TexturePacker hash-less array format).
pub fn pack_files(inputs: &[PathBuf], out_png: &Path, opts: &AtlasOptions) -> Result<AtlasReport> {
    let mut imgs = vec![];
    for p in inputs {
        let name = p.file_stem().and_then(|s| s.to_str()).unwrap_or("sprite").to_owned();
        if imgs.iter().any(|(n, _): &(String, RgbaImage)| *n == name) {
            bail!("duplicate sprite name `{name}`");
        }
        imgs.push((name, load(p)?));
    }
    let (atlas, frames) = pack(&imgs, opts)?;
    save_png(&atlas, out_png)?;
    let json_path = out_png.with_extension("json");
    let used: u64 = frames.iter().map(|f| f.frame.w as u64 * f.frame.h as u64).sum();
    let occupancy = used as f32 / (atlas.width() as u64 * atlas.height() as u64) as f32;
    let doc = serde_json::json!({
        "frames": frames,
        "meta": {
            "app": "gamedev-studio sprite_tool",
            "image": out_png.file_name().and_then(|n| n.to_str()).unwrap_or(""),
            "format": "RGBA8888",
            "size": {"w": atlas.width(), "h": atlas.height()},
            "scale": "1",
            "padding": opts.padding,
            "extrude": opts.extrude,
        }
    });
    std::fs::write(&json_path, serde_json::to_vec_pretty(&doc)?)?;
    Ok(AtlasReport { atlas: out_png.to_path_buf(), json: json_path, width: atlas.width(), height: atlas.height(), frames, occupancy })
}

/// Slice a sheet into `<stem>_<nn>.png` files in `out_dir` (empty cells skipped when `skip_empty`).
pub fn slice_file(input: &Path, out_dir: &Path, cells: &[GridCell], skip_empty: bool) -> Result<Vec<(GridCell, PathBuf)>> {
    let img = load(input)?;
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("sheet");
    let mut out = vec![];
    for c in cells {
        if c.x + c.w > img.width() || c.y + c.h > img.height() {
            continue;
        }
        let tile = image::imageops::crop_imm(&img, c.x, c.y, c.w, c.h).to_image();
        let empty = opaque_bounds(&tile, 0).is_none();
        if empty && skip_empty {
            continue;
        }
        let p = out_dir.join(format!("{stem}_{:02}.png", c.index));
        save_png(&tile, &p)?;
        out.push((GridCell { empty, ..c.clone() }, p));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blob(w: u32, h: u32, inset: u32, c: [u8; 4]) -> RgbaImage {
        RgbaImage::from_fn(w, h, |x, y| if x >= inset && y >= inset && x < w - inset && y < h - inset { Rgba(c) } else { Rgba([0, 0, 0, 0]) })
    }

    #[test]
    fn atlas_packs_without_overlap_and_trims() {
        let imgs: Vec<(String, RgbaImage)> = (0..9).map(|i| (format!("s{i}"), blob(20 + i * 4, 16 + i * 3, 2, [200, 50, i as u8 * 20, 255]))).collect();
        let (atlas, frames) = pack(&imgs, &AtlasOptions::default()).unwrap();
        assert!(atlas.width().is_power_of_two() && atlas.height().is_power_of_two());
        assert_eq!(frames.len(), 9);
        for (i, a) in frames.iter().enumerate() {
            assert!(a.trimmed);
            assert_eq!(a.sprite_source_size.x, 2);
            assert_eq!(a.unity_rect.y + a.frame.h + a.frame.y, atlas.height());
            for b in frames.iter().skip(i + 1) {
                let sep = a.frame.x + a.frame.w + 2 <= b.frame.x
                    || b.frame.x + b.frame.w + 2 <= a.frame.x
                    || a.frame.y + a.frame.h + 2 <= b.frame.y
                    || b.frame.y + b.frame.h + 2 <= a.frame.y;
                assert!(sep, "{a:?} overlaps {b:?}");
            }
            // pixels landed where the frame says
            assert_eq!(atlas.get_pixel(a.frame.x, a.frame.y)[0], 200);
        }
        let tiny = AtlasOptions { max_size: 16, ..Default::default() };
        assert!(pack(&imgs, &tiny).is_err());
    }

    #[test]
    fn atlas_files_and_json() {
        let dir = tempfile::tempdir().unwrap();
        let mut inputs = vec![];
        for i in 0..3 {
            let p = dir.path().join(format!("icon_{i}.png"));
            blob(32, 32, 0, [10, 20, 30, 255]).save(&p).unwrap();
            inputs.push(p);
        }
        let opts = AtlasOptions { extrude: 1, ..Default::default() };
        let rep = pack_files(&inputs, &dir.path().join("icons.png"), &opts).unwrap();
        let j: serde_json::Value = serde_json::from_slice(&std::fs::read(&rep.json).unwrap()).unwrap();
        assert_eq!(j["frames"].as_array().unwrap().len(), 3);
        assert_eq!(j["meta"]["image"], "icons.png");
        assert!(rep.occupancy > 0.1);
        let back = load(&rep.atlas).unwrap();
        let f = &rep.frames[0].frame;
        // extruded border copies the edge colour
        assert_eq!(back.get_pixel(f.x - 1, f.y)[3], 255);
    }

    #[test]
    fn slicing_grid() {
        let cells = grid_cells(64, 32, Some((16, 16)), None, 0, 0).unwrap();
        assert_eq!(cells.len(), 8);
        assert_eq!((cells[5].col, cells[5].row, cells[5].x, cells[5].y), (1, 1, 16, 16));
        let cells = grid_cells(70, 36, None, Some((4, 2)), 1, 2).unwrap();
        assert_eq!(cells.len(), 8);
        assert_eq!(cells[1].x, 1 + cells[0].w + 2);
        let dir = tempfile::tempdir().unwrap();
        let mut sheet = RgbaImage::new(64, 32);
        image::imageops::overlay(&mut sheet, &blob(16, 16, 1, [255, 0, 0, 255]), 0, 0);
        image::imageops::overlay(&mut sheet, &blob(16, 16, 1, [0, 255, 0, 255]), 16, 16);
        let p = dir.path().join("walk.png");
        sheet.save(&p).unwrap();
        let cells = grid_cells(64, 32, Some((16, 16)), None, 0, 0).unwrap();
        let out = slice_file(&p, &dir.path().join("frames"), &cells, true).unwrap();
        assert_eq!(out.len(), 2);
        assert!(out[1].1.ends_with("walk_05.png"));
        assert!(grid_cells(8, 8, Some((16, 16)), None, 0, 0).is_err());
    }

    #[test]
    fn pixelate_and_quantize() {
        let img = RgbaImage::from_fn(64, 64, |x, y| Rgba([(x * 4) as u8, (y * 4) as u8, 128, if x < 2 { 40 } else { 255 }]));
        let pal = [[0, 0, 0], [255, 255, 255], [255, 0, 0], [0, 0, 255]];
        let px = pixelate(&img, 4, true, Some(&pal), false).unwrap();
        assert_eq!(px.dimensions(), (16, 16));
        assert!(unique_colors(&px) <= 4);
        assert!(px.pixels().all(|p| p[3] == 0 || p[3] == 255));
        let up = pixelate(&img, 4, true, None, true).unwrap();
        assert_eq!(up.dimensions(), (64, 64));
        assert_eq!(up.get_pixel(4, 4), up.get_pixel(7, 7));
        let q = quantize(&img, &pal, true).unwrap();
        assert!(unique_colors(&q) <= 4);
        assert!(quantize(&img, &[], false).is_err());
        assert!(pixelate(&img, 1, true, None, false).is_err());
    }

    #[test]
    fn outline_trim_pad_swap() {
        let img = blob(20, 20, 6, [255, 255, 255, 255]);
        let o = outline(&img, [0, 0, 0, 255], 2, 0).unwrap();
        assert_eq!(o.dimensions(), (24, 24));
        // left of the shape (x=6+2-1) is now outline; far corner stays clear
        assert_eq!(*o.get_pixel(7, 12), Rgba([0, 0, 0, 255]));
        assert_eq!(o.get_pixel(0, 0)[3], 0);
        assert_eq!(*o.get_pixel(12, 12), Rgba([255, 255, 255, 255]));

        let (t, info) = trim(&img, 0).unwrap();
        assert_eq!(t.dimensions(), (8, 8));
        assert_eq!((info.offset_x, info.offset_y), (6, 6));
        assert!(trim(&RgbaImage::new(4, 4), 0).is_err());

        let p = pad(&t, 1, true);
        assert_eq!(p.dimensions(), (16, 16));
        assert_eq!(p.get_pixel(0, 0)[3], 0);
        assert_eq!(pad(&t, 3, false).dimensions(), (14, 14));

        let (s, n) = palette_swap(&img, &[([255, 255, 255], [10, 200, 10])], 2.0);
        assert_eq!(n, 64);
        assert_eq!(*s.get_pixel(10, 10), Rgba([10, 200, 10, 255]));
        assert_eq!(parse_color("#ff8000").unwrap(), [255, 128, 0, 255]);
        assert_eq!(parse_color("11223344").unwrap(), [0x11, 0x22, 0x33, 0x44]);
        assert!(parse_color("#123").is_err());
        assert_eq!(hex([255, 128, 0]), "#FF8000");
    }
}
