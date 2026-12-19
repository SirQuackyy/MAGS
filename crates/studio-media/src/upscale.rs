//! Texture upscaling & clean-up (`texture_upscale`, Materials tab → Upscale & clean up).
//!
//! Three families, picked per image:
//!
//! * **AI** — Real-ESRGAN (ncnn-vulkan portable build, BSD-3-Clause), installed by the
//!   `ai-upscaler` capability into the studio's tools folder. Models: `realesrgan-x4plus`
//!   (photos / realistic textures, also removes JPEG artefacts and noise), `realesrgan-x4plus-anime`
//!   (illustrations, hand-painted art) and `realesr-animevideov3` (fast, ×2/×3/×4). The x4plus
//!   models only run at ×4, so other factors are ×4 + Lanczos down-sampling. "Clean up" (×1) is
//!   ×4 → back to the original size, which keeps the size but removes compression blocks.
//!   It needs a Vulkan-capable GPU; without one the binary fails and the studio says so (use the
//!   pixel / smooth modes instead).
//! * **Pixel art** — never the ML model (it would smear the pixels): nearest-neighbour or the
//!   EPX/AdvMAME Scale2x / Scale3x edge-aware scalers, implemented here, deterministic. They only
//!   copy existing pixels, so the palette is preserved by construction.
//! * **Smooth** — Lanczos-3 resampling (no tool needed).
//!
//! Shared handling: tileable textures are padded by wrapping before scaling and cropped after,
//! so the borders still tile (checked with [`crate::tile::check_image`]); images with
//! transparency are split — colour (with colour bled into transparent pixels so no dark fringes
//! appear) and alpha are scaled separately and merged; `preserve_palette` maps the result back
//! onto the source's colours when the source has at most 256 of them.

use anyhow::{bail, Context, Result};
use image::{imageops, GrayImage, Luma, Rgba, RgbaImage};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// The Real-ESRGAN model to use.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpscaleModel {
    /// `realesrgan-x4plus`: photos, scans, realistic PBR textures; also denoises / de-blocks.
    General,
    /// `realesrgan-x4plus-anime`: illustrations, cel-shaded and hand-painted art.
    Anime,
    /// `realesr-animevideov3`: small and fast, native ×2 / ×3 / ×4.
    Fast,
}

impl UpscaleModel {
    pub const ALL: &'static [UpscaleModel] = &[UpscaleModel::General, UpscaleModel::Anime, UpscaleModel::Fast];

    /// The `-n` model name inside the portable build's `models/` folder.
    pub fn model_name(self) -> &'static str {
        match self {
            UpscaleModel::General => "realesrgan-x4plus",
            UpscaleModel::Anime => "realesrgan-x4plus-anime",
            UpscaleModel::Fast => "realesr-animevideov3",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            UpscaleModel::General => "Realistic / photo (removes noise & JPEG blocks)",
            UpscaleModel::Anime => "Illustration / hand-painted",
            UpscaleModel::Fast => "Fast (smaller model)",
        }
    }

    /// Factors the model runs at natively.
    pub fn native_scales(self) -> &'static [u32] {
        match self {
            UpscaleModel::Fast => &[2, 3, 4],
            _ => &[4],
        }
    }

    /// The native factor to run for a requested one: the requested factor when the model has
    /// it, otherwise the smallest native factor that is at least as large (then down-sampled).
    pub fn run_scale(self, requested: u32) -> u32 {
        let n = self.native_scales();
        if n.contains(&requested) {
            return requested;
        }
        n.iter().copied().find(|s| *s >= requested).unwrap_or(4)
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "general" | "realistic" | "photo" | "realesrgan-x4plus" | "x4plus" => Some(UpscaleModel::General),
            "anime" | "illustration" | "painted" | "realesrgan-x4plus-anime" => Some(UpscaleModel::Anime),
            "fast" | "video" | "realesr-animevideov3" => Some(UpscaleModel::Fast),
            _ => None,
        }
    }
}

/// Pixel-art scalers (no ML).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PixelAlgo {
    /// Blocky, exact (any integer factor).
    Nearest,
    /// EPX / AdvMAME2x: rounds diagonal edges (×2, ×4 = twice).
    Scale2x,
    /// AdvMAME3x (×3).
    Scale3x,
}

impl PixelAlgo {
    pub fn parse(s: &str) -> Option<Self> {
        match s.trim().to_ascii_lowercase().as_str() {
            "nearest" | "nn" | "blocky" => Some(PixelAlgo::Nearest),
            "scale2x" | "epx" | "advmame2x" => Some(PixelAlgo::Scale2x),
            "scale3x" | "advmame3x" => Some(PixelAlgo::Scale3x),
            _ => None,
        }
    }

    /// Whether the algorithm supports a factor.
    pub fn supports(self, k: u32) -> bool {
        match self {
            PixelAlgo::Nearest => (1..=8).contains(&k),
            PixelAlgo::Scale2x => k == 2 || k == 4,
            PixelAlgo::Scale3x => k == 3,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "kebab-case")]
pub enum UpscaleMode {
    Ai { model: UpscaleModel },
    Pixel { algo: PixelAlgo },
    /// Lanczos-3 resampling.
    Smooth,
}

impl UpscaleMode {
    pub fn needs_tool(self) -> bool {
        matches!(self, UpscaleMode::Ai { .. })
    }

    pub fn label(self) -> String {
        match self {
            UpscaleMode::Ai { model } => format!("AI ({})", model.model_name()),
            UpscaleMode::Pixel { algo } => format!("pixel art ({algo:?})"),
            UpscaleMode::Smooth => "smooth (Lanczos)".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpscaleOptions {
    pub mode: UpscaleMode,
    /// 1 = clean up at the same size (AI only), 2, 3 or 4.
    pub scale: u32,
    /// Resize the result to exactly this size afterwards (Lanczos; pixel modes: nearest).
    pub target: Option<(u32, u32)>,
    /// Pad by wrapping before scaling and crop after, so the texture still tiles.
    pub tileable: bool,
    /// Map the result back onto the source's colours (≤ 256 colours in the source).
    pub preserve_palette: bool,
    /// Scale the alpha channel with the AI model too (default Lanczos — cleaner edges for masks).
    pub ai_alpha: bool,
}

impl Default for UpscaleOptions {
    fn default() -> Self {
        Self { mode: UpscaleMode::Ai { model: UpscaleModel::General }, scale: 2, target: None, tileable: false, preserve_palette: false, ai_alpha: false }
    }
}

impl UpscaleOptions {
    pub fn validate(&self) -> Result<()> {
        if !(1..=4).contains(&self.scale) {
            bail!("scale must be 1 (clean up), 2, 3 or 4 (got {})", self.scale);
        }
        match self.mode {
            UpscaleMode::Pixel { algo } if !algo.supports(self.scale) => bail!("{algo:?} supports {}, not ×{}", if algo == PixelAlgo::Scale3x { "×3" } else { "×2 and ×4" }, self.scale),
            UpscaleMode::Pixel { .. } | UpscaleMode::Smooth if self.scale == 1 && self.target.is_none() => {
                bail!("×1 (clean up) needs the AI mode; pixel and smooth modes only enlarge")
            }
            _ => {}
        }
        if let Some((w, h)) = self.target {
            if w == 0 || h == 0 || w > 16384 || h > 16384 {
                bail!("target size must be 1–16384 px per side (got {w}×{h})");
            }
        }
        Ok(())
    }

    /// Output size for a source size.
    pub fn output_size(&self, w: u32, h: u32) -> (u32, u32) {
        self.target.unwrap_or((w * self.scale, h * self.scale))
    }
}

/// Largest source the tools accept (the AI model tiles internally, but 4096² × 4 is 16k² RGBA = 1 GB).
pub const MAX_SOURCE_PIXELS: u64 = 4096 * 4096;
/// Largest result (16384² is Unity's hard texture limit).
pub const MAX_OUTPUT_SIDE: u32 = 16384;

// ------------------------------------------------------------------ pixel scalers

/// Integer nearest-neighbour enlargement.
pub fn scale_nearest(img: &RgbaImage, k: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    RgbaImage::from_fn(w * k, h * k, |x, y| *img.get_pixel(x / k, y / k))
}

fn get_clamped(img: &RgbaImage, x: i64, y: i64) -> Rgba<u8> {
    let (w, h) = img.dimensions();
    *img.get_pixel(x.clamp(0, w as i64 - 1) as u32, y.clamp(0, h as i64 - 1) as u32)
}

/// EPX / AdvMAME2x (Scale2x). Edge pixels use clamped neighbours.
pub fn scale2x(img: &RgbaImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    let mut out = RgbaImage::new(w * 2, h * 2);
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            let p = get_clamped(img, x, y);
            let a = get_clamped(img, x, y - 1); // up
            let b = get_clamped(img, x + 1, y); // right
            let c = get_clamped(img, x - 1, y); // left
            let d = get_clamped(img, x, y + 1); // down
            let (mut e0, mut e1, mut e2, mut e3) = (p, p, p, p);
            if c == a && c != d && a != b {
                e0 = a;
            }
            if a == b && a != c && b != d {
                e1 = b;
            }
            if d == c && d != b && c != a {
                e2 = c;
            }
            if b == d && b != a && d != c {
                e3 = d;
            }
            let (ox, oy) = (x as u32 * 2, y as u32 * 2);
            out.put_pixel(ox, oy, e0);
            out.put_pixel(ox + 1, oy, e1);
            out.put_pixel(ox, oy + 1, e2);
            out.put_pixel(ox + 1, oy + 1, e3);
        }
    }
    out
}

/// AdvMAME3x (Scale3x).
pub fn scale3x(img: &RgbaImage) -> RgbaImage {
    let (w, h) = img.dimensions();
    let mut out = RgbaImage::new(w * 3, h * 3);
    for y in 0..h as i64 {
        for x in 0..w as i64 {
            let g = |dx: i64, dy: i64| get_clamped(img, x + dx, y + dy);
            let (a, b, c) = (g(-1, -1), g(0, -1), g(1, -1));
            let (d, e, f) = (g(-1, 0), g(0, 0), g(1, 0));
            let (gg, hh, i) = (g(-1, 1), g(0, 1), g(1, 1));
            let mut o = [e; 9];
            if b != hh && d != f {
                o[0] = if d == b { d } else { e };
                o[1] = if (d == b && e != c) || (b == f && e != a) { b } else { e };
                o[2] = if b == f { f } else { e };
                o[3] = if (d == b && e != gg) || (d == hh && e != a) { d } else { e };
                o[4] = e;
                o[5] = if (b == f && e != i) || (hh == f && e != c) { f } else { e };
                o[6] = if d == hh { d } else { e };
                o[7] = if (d == hh && e != i) || (hh == f && e != gg) { hh } else { e };
                o[8] = if hh == f { f } else { e };
            }
            let (ox, oy) = (x as u32 * 3, y as u32 * 3);
            for (n, px) in o.iter().enumerate() {
                out.put_pixel(ox + (n % 3) as u32, oy + (n / 3) as u32, *px);
            }
        }
    }
    out
}

/// Pixel-art enlargement by `k` with `algo` (see [`PixelAlgo::supports`]).
pub fn pixel_scale(img: &RgbaImage, algo: PixelAlgo, k: u32) -> Result<RgbaImage> {
    if !algo.supports(k) {
        bail!("{algo:?} cannot scale by {k}");
    }
    Ok(match (algo, k) {
        (PixelAlgo::Nearest, k) => scale_nearest(img, k),
        (PixelAlgo::Scale2x, 2) => scale2x(img),
        (PixelAlgo::Scale2x, _) => scale2x(&scale2x(img)),
        (PixelAlgo::Scale3x, _) => scale3x(img),
    })
}

// ---------------------------------------------------------------------- palette

/// The distinct colours of an image when there are at most `max` (otherwise `None`).
pub fn palette_of(img: &RgbaImage, max: usize) -> Option<Vec<[u8; 4]>> {
    let mut set = std::collections::BTreeSet::new();
    for p in img.pixels() {
        set.insert(p.0);
        if set.len() > max {
            return None;
        }
    }
    Some(set.into_iter().collect())
}

/// Replace every pixel with the nearest palette colour (RGBA distance, alpha weighted ×2).
pub fn enforce_palette(img: &RgbaImage, palette: &[[u8; 4]]) -> RgbaImage {
    if palette.is_empty() {
        return img.clone();
    }
    let mut cache: std::collections::HashMap<[u8; 4], [u8; 4]> = std::collections::HashMap::new();
    let mut out = img.clone();
    for p in out.pixels_mut() {
        let key = p.0;
        let best = *cache.entry(key).or_insert_with(|| {
            *palette
                .iter()
                .min_by_key(|c| {
                    let d = |i: usize| (c[i] as i32 - key[i] as i32).pow(2);
                    d(0) + d(1) + d(2) + 4 * d(3)
                })
                .unwrap()
        });
        p.0 = best;
    }
    out
}

// ------------------------------------------------------------------ tile padding

/// Pad an image by `pad` pixels on every side, wrapping around (what a tiling texture would show).
pub fn wrap_pad(img: &RgbaImage, pad: u32) -> RgbaImage {
    let (w, h) = img.dimensions();
    RgbaImage::from_fn(w + 2 * pad, h + 2 * pad, |x, y| {
        let sx = (x as i64 - pad as i64).rem_euclid(w as i64) as u32;
        let sy = (y as i64 - pad as i64).rem_euclid(h as i64) as u32;
        *img.get_pixel(sx, sy)
    })
}

/// Padding used for a tileable source: an eighth of the short side, at least 4 and at most 64 px.
pub fn tile_pad_for(w: u32, h: u32) -> u32 {
    (w.min(h) / 8).clamp(4, 64)
}

/// Crop `(x, y, w, h)` out of `img`.
pub fn crop_to(img: &RgbaImage, x: u32, y: u32, w: u32, h: u32) -> RgbaImage {
    imageops::crop_imm(img, x, y, w, h).to_image()
}

// ------------------------------------------------------------------------- alpha

/// Whether any pixel is not fully opaque.
pub fn has_alpha(img: &RgbaImage) -> bool {
    img.pixels().any(|p| p.0[3] != 255)
}

/// Split into an opaque colour image (colour bled into transparent pixels, so resampling does
/// not pull dark/garbage fringes in) and the alpha channel.
pub fn split_alpha(img: &RgbaImage) -> (RgbaImage, GrayImage) {
    let (w, h) = img.dimensions();
    let alpha = GrayImage::from_fn(w, h, |x, y| Luma([img.get_pixel(x, y).0[3]]));
    let mut known: Vec<bool> = img.pixels().map(|p| p.0[3] >= 8).collect();
    let mut rgb = RgbaImage::from_fn(w, h, |x, y| {
        let p = img.get_pixel(x, y).0;
        Rgba([p[0], p[1], p[2], 255])
    });
    // Bleed: up to 16 dilation passes from known pixels into the transparent area.
    for _ in 0..16 {
        let mut changed = false;
        let mut next = known.clone();
        let snapshot = rgb.clone();
        for y in 0..h {
            for x in 0..w {
                let i = (y * w + x) as usize;
                if known[i] {
                    continue;
                }
                let (mut sum, mut n) = ([0u32; 3], 0u32);
                for (dx, dy) in [(-1i64, 0i64), (1, 0), (0, -1), (0, 1), (-1, -1), (1, -1), (-1, 1), (1, 1)] {
                    let (nx, ny) = (x as i64 + dx, y as i64 + dy);
                    if nx < 0 || ny < 0 || nx >= w as i64 || ny >= h as i64 {
                        continue;
                    }
                    let j = (ny as u32 * w + nx as u32) as usize;
                    if known[j] {
                        let q = snapshot.get_pixel(nx as u32, ny as u32).0;
                        for c in 0..3 {
                            sum[c] += q[c] as u32;
                        }
                        n += 1;
                    }
                }
                if let (Some(r), Some(g), Some(b)) = (sum[0].checked_div(n), sum[1].checked_div(n), sum[2].checked_div(n)) {
                    rgb.put_pixel(x, y, Rgba([r as u8, g as u8, b as u8, 255]));
                    next[i] = true;
                    changed = true;
                }
            }
        }
        known = next;
        if !changed {
            break;
        }
    }
    // Anything still unknown (far from any colour): the mean opaque colour.
    if known.iter().any(|k| !k) {
        let (mut sum, mut n) = ([0u64; 3], 0u64);
        for (p, k) in rgb.pixels().zip(&known) {
            if *k {
                for c in 0..3 {
                    sum[c] += p.0[c] as u64;
                }
                n += 1;
            }
        }
        let mean = sum.map(|c| c.checked_div(n).unwrap_or(0) as u8);
        for (p, k) in rgb.pixels_mut().zip(&known) {
            if !*k {
                p.0 = [mean[0], mean[1], mean[2], 255];
            }
        }
    }
    (rgb, alpha)
}

/// Put an alpha channel back onto a colour image of the same size.
pub fn merge_alpha(rgb: &RgbaImage, alpha: &GrayImage) -> Result<RgbaImage> {
    if rgb.dimensions() != alpha.dimensions() {
        bail!("alpha is {:?}, colour is {:?}", alpha.dimensions(), rgb.dimensions());
    }
    Ok(RgbaImage::from_fn(rgb.width(), rgb.height(), |x, y| {
        let p = rgb.get_pixel(x, y).0;
        Rgba([p[0], p[1], p[2], alpha.get_pixel(x, y).0[0]])
    }))
}

fn gray_to_rgba(g: &GrayImage) -> RgbaImage {
    RgbaImage::from_fn(g.width(), g.height(), |x, y| {
        let v = g.get_pixel(x, y).0[0];
        Rgba([v, v, v, 255])
    })
}

fn rgba_to_gray(img: &RgbaImage) -> GrayImage {
    GrayImage::from_fn(img.width(), img.height(), |x, y| Luma([img.get_pixel(x, y).0[0]]))
}

pub fn resize_lanczos(img: &RgbaImage, w: u32, h: u32) -> RgbaImage {
    if img.dimensions() == (w, h) {
        return img.clone();
    }
    imageops::resize(img, w, h, imageops::FilterType::Lanczos3)
}

fn resize_gray(g: &GrayImage, w: u32, h: u32, nearest: bool) -> GrayImage {
    if g.dimensions() == (w, h) {
        return g.clone();
    }
    imageops::resize(g, w, h, if nearest { imageops::FilterType::Nearest } else { imageops::FilterType::Lanczos3 })
}

// ------------------------------------------------------------- Real-ESRGAN binary

/// The installed Real-ESRGAN portable build.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AiUpscaler {
    pub exe: PathBuf,
    pub models_dir: PathBuf,
    /// `-t` tile size (0 / `None` = auto); smaller tiles need less GPU memory.
    pub tile: Option<u32>,
    /// `-g` GPU index.
    pub gpu: Option<u32>,
}

impl AiUpscaler {
    /// The install folder of the `ai-upscaler` capability: `<dir>/realesrgan-ncnn-vulkan[.exe]` + `<dir>/models/`.
    pub fn in_dir(dir: &Path) -> Self {
        let exe = dir.join(if cfg!(windows) { "realesrgan-ncnn-vulkan.exe" } else { "realesrgan-ncnn-vulkan" });
        Self { exe, models_dir: dir.join("models"), tile: None, gpu: None }
    }

    pub fn is_installed(&self) -> bool {
        self.exe.is_file() && self.models_dir.is_dir()
    }

    /// Command-line arguments (documented in Real-ESRGAN-ncnn-vulkan's README).
    pub fn args(&self, input: &Path, output: &Path, model: UpscaleModel, scale: u32) -> Vec<String> {
        let mut a = vec![
            "-i".to_string(),
            input.to_string_lossy().into_owned(),
            "-o".into(),
            output.to_string_lossy().into_owned(),
            "-n".into(),
            model.model_name().into(),
            "-s".into(),
            model.run_scale(scale).to_string(),
            "-m".into(),
            self.models_dir.to_string_lossy().into_owned(),
            "-f".into(),
            "png".into(),
        ];
        if let Some(t) = self.tile.filter(|t| *t >= 32) {
            a.push("-t".into());
            a.push(t.to_string());
        }
        if let Some(g) = self.gpu {
            a.push("-g".into());
            a.push(g.to_string());
        }
        a
    }

    /// Run the model on one PNG.
    pub fn run(&self, input: &Path, output: &Path, model: UpscaleModel, scale: u32, timeout: Duration) -> Result<()> {
        if !self.is_installed() {
            bail!("{}", NOT_INSTALLED);
        }
        ensure_executable(&self.exe);
        let _ = std::fs::remove_file(output);
        let mut cmd = studio_proc::std_command(&self.exe);
        cmd.args(self.args(input, output, model, scale))
            .current_dir(self.exe.parent().unwrap_or(Path::new(".")))
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        let (status, _out, err) = upscale_run_with_timeout(cmd, timeout)?;
        if !status.success() || !output.is_file() {
            bail!("{}", explain_failure(&err, status.code()));
        }
        Ok(())
    }
}

pub const NOT_INSTALLED: &str = "the AI upscaler (Real-ESRGAN) is not installed — turn on the `ai-upscaler` capability (Settings → Capabilities, ~50 MB download, SHA-256 pinned) or use mode pixel / smooth";

/// A readable reason from Real-ESRGAN's stderr.
pub fn explain_failure(stderr: &str, code: Option<i32>) -> String {
    let low = stderr.to_ascii_lowercase();
    let tail: String = stderr.lines().rev().take(4).collect::<Vec<_>>().into_iter().rev().collect::<Vec<_>>().join(" | ");
    if low.contains("vkcreateinstance") || low.contains("invalid gpu") || low.contains("no vulkan") || low.contains("vulkan") && low.contains("fail") {
        return format!("Real-ESRGAN needs a Vulkan-capable GPU and driver, and none was usable here ({tail}). Use mode `smooth` or `pixel`, or update the GPU driver.");
    }
    if low.contains("out of memory") || low.contains("vkallocatememory") {
        return format!("the GPU ran out of memory — retry with a smaller tile size (e.g. 128) ({tail})");
    }
    format!("Real-ESRGAN failed (exit {}): {tail}", code.map(|c| c.to_string()).unwrap_or_else(|| "?".into()))
}

#[cfg(unix)]
fn ensure_executable(p: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(m) = std::fs::metadata(p) {
        if m.permissions().mode() & 0o111 == 0 {
            let _ = std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755));
        }
    }
}

#[cfg(not(unix))]
fn ensure_executable(_: &Path) {}

fn upscale_run_with_timeout(mut cmd: std::process::Command, timeout: Duration) -> Result<(std::process::ExitStatus, String, String)> {
    use std::io::Read;
    let mut child = cmd.spawn().context("starting realesrgan-ncnn-vulkan")?;
    let mut so = child.stdout.take();
    let mut se = child.stderr.take();
    let t_out = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(o) = so.as_mut() {
            let _ = o.take(1 << 20).read_to_string(&mut s);
        }
        s
    });
    let t_err = std::thread::spawn(move || {
        let mut s = String::new();
        if let Some(e) = se.as_mut() {
            let _ = e.take(1 << 20).read_to_string(&mut s);
        }
        s
    });
    let start = Instant::now();
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if start.elapsed() > timeout {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Real-ESRGAN timed out after {} s", timeout.as_secs());
        }
        std::thread::sleep(Duration::from_millis(50));
    };
    Ok((status, t_out.join().unwrap_or_default(), t_err.join().unwrap_or_default()))
}

// --------------------------------------------------------------------- pipeline

/// What happened to one image.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpscaleOutcome {
    pub input_size: (u32, u32),
    pub output_size: (u32, u32),
    pub mode: String,
    pub alpha_separate: bool,
    pub tile_pad: u32,
    /// Seam report of the result (tileable runs only).
    pub seam: Option<crate::tile::SeamReport>,
    /// Colours of the source when ≤ 256 (pixel art / palettised).
    pub palette_colors: Option<usize>,
    pub notes: Vec<String>,
}

/// Scale `img` with any backend. `ai` is only needed for [`UpscaleMode::Ai`]; `work` is a
/// scratch folder for the PNGs the binary reads and writes.
pub fn upscale_image(img: &RgbaImage, opts: &UpscaleOptions, ai: Option<&AiUpscaler>, work: &Path, timeout: Duration) -> Result<(RgbaImage, UpscaleOutcome)> {
    opts.validate()?;
    let (w, h) = img.dimensions();
    if w == 0 || h == 0 {
        bail!("empty image");
    }
    if w as u64 * h as u64 > MAX_SOURCE_PIXELS {
        bail!("source is {w}×{h}; at most 4096×4096 (downscale it first)");
    }
    let (ow, oh) = opts.output_size(w, h);
    if ow > MAX_OUTPUT_SIDE || oh > MAX_OUTPUT_SIDE {
        bail!("the result would be {ow}×{oh}; Unity textures stop at 16384 px — pick a smaller factor");
    }
    let mut notes = vec![];
    let palette = palette_of(img, 256);
    let pad = if opts.tileable {
        match opts.mode {
            UpscaleMode::Pixel { .. } => 2,
            _ => tile_pad_for(w, h),
        }
    } else {
        0
    };
    let src = if pad > 0 { wrap_pad(img, pad) } else { img.clone() };
    // Pixel scalers copy whole RGBA pixels (transparency is part of the colour), so only the
    // resampling modes split the alpha channel off.
    let transparent = has_alpha(&src) && !matches!(opts.mode, UpscaleMode::Pixel { .. });
    let (rgb_src, alpha_src) = if transparent {
        let (c, a) = split_alpha(&src);
        (c, Some(a))
    } else {
        (src.clone(), None)
    };
    // integer factor applied before the final resize
    let k = opts.scale.max(1);
    let (pw, ph) = src.dimensions();
    let (big_w, big_h) = (pw * k, ph * k);
    let rgb_big = match opts.mode {
        UpscaleMode::Pixel { algo } => pixel_scale(&rgb_src, algo, k)?,
        UpscaleMode::Smooth => resize_lanczos(&rgb_src, big_w, big_h),
        UpscaleMode::Ai { model } => {
            let ai = ai.context(NOT_INSTALLED)?;
            let ran = run_ai_rgba(ai, &rgb_src, model, k, work, "rgb", timeout)?;
            if ran.dimensions() != (big_w, big_h) {
                if model.run_scale(k) != k {
                    notes.push(format!("{} runs at ×{}; down-sampled to ×{k} (Lanczos)", model.model_name(), model.run_scale(k)));
                }
                resize_lanczos(&ran, big_w, big_h)
            } else {
                ran
            }
        }
    };
    let alpha_big = alpha_src.map(|a| -> Result<GrayImage> {
        Ok(match opts.mode {
            UpscaleMode::Pixel { algo } => rgba_to_gray(&pixel_scale(&gray_to_rgba(&a), algo, k)?),
            UpscaleMode::Ai { model } if opts.ai_alpha => {
                let ran = run_ai_rgba(ai.context(NOT_INSTALLED)?, &gray_to_rgba(&a), model, k, work, "alpha", timeout)?;
                rgba_to_gray(&resize_lanczos(&ran, big_w, big_h))
            }
            _ => resize_gray(&a, big_w, big_h, false),
        })
    });
    let alpha_big = alpha_big.transpose()?;
    // crop the wrap padding back off
    let (rgb_c, alpha_c) = if pad > 0 {
        let (cx, cy, cw, ch) = (pad * k, pad * k, w * k, h * k);
        (crop_to(&rgb_big, cx, cy, cw, ch), alpha_big.map(|a| imageops::crop_imm(&a, cx, cy, cw, ch).to_image()))
    } else {
        (rgb_big, alpha_big)
    };
    let mut out = match &alpha_c {
        Some(a) => merge_alpha(&rgb_c, a)?,
        None => rgb_c,
    };
    if transparent {
        notes.push("transparency: colour and alpha were scaled separately (colour bled under transparent pixels)".into());
    }
    // exact target size
    if out.dimensions() != (ow, oh) {
        out = match opts.mode {
            UpscaleMode::Pixel { .. } => imageops::resize(&out, ow, oh, imageops::FilterType::Nearest),
            _ => resize_lanczos(&out, ow, oh),
        };
    }
    if opts.preserve_palette {
        match &palette {
            Some(p) => {
                if !matches!(opts.mode, UpscaleMode::Pixel { algo: PixelAlgo::Nearest | PixelAlgo::Scale2x | PixelAlgo::Scale3x }) || out.dimensions() != (w * k, h * k) {
                    out = enforce_palette(&out, p);
                }
                notes.push(format!("palette preserved ({} colours)", p.len()));
            }
            None => notes.push("preserve_palette skipped: the source has more than 256 colours".into()),
        }
    }
    let seam = if opts.tileable { crate::tile::check_image(&out).ok() } else { None };
    if let Some(s) = &seam {
        if !s.tileable {
            notes.push("the result does not tile cleanly — run texture_tileable (blend) on it".into());
        }
    }
    let outcome = UpscaleOutcome {
        input_size: (w, h),
        output_size: out.dimensions(),
        mode: opts.mode.label(),
        alpha_separate: transparent,
        tile_pad: pad,
        seam,
        palette_colors: palette.map(|p| p.len()),
        notes,
    };
    Ok((out, outcome))
}

fn run_ai_rgba(ai: &AiUpscaler, img: &RgbaImage, model: UpscaleModel, k: u32, work: &Path, tag: &str, timeout: Duration) -> Result<RgbaImage> {
    std::fs::create_dir_all(work)?;
    let inp = work.join(format!("{tag}-in.png"));
    let outp = work.join(format!("{tag}-out.png"));
    img.save(&inp).with_context(|| format!("writing {}", inp.display()))?;
    // ×1 clean-up runs the model's native ×4 and is resized by the caller
    ai.run(&inp, &outp, model, if k == 1 { 4 } else { k }, timeout)?;
    let out = image::open(&outp).with_context(|| format!("reading {}", outp.display()))?.to_rgba8();
    let _ = std::fs::remove_file(&inp);
    let _ = std::fs::remove_file(&outp);
    Ok(out)
}

/// Default output path next to the input: `<stem>@<k>x.png` (`<stem>_clean.png` for ×1).
pub fn default_output(input: &Path, opts: &UpscaleOptions) -> PathBuf {
    let stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("texture");
    let name = match (opts.scale, opts.target) {
        (_, Some((w, h))) => format!("{stem}_{w}x{h}.png"),
        (1, None) => format!("{stem}_clean.png"),
        (k, None) => format!("{stem}@{k}x.png"),
    };
    input.with_file_name(name)
}

/// Result of [`upscale_file`].
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpscaleFileReport {
    pub input: PathBuf,
    pub output: PathBuf,
    #[serde(flatten)]
    pub outcome: UpscaleOutcome,
    /// `<output>.provenance.json`.
    pub provenance: PathBuf,
    /// `<output>.license.json` copied from the source's library licence sidecar, when it had one.
    pub license: Option<PathBuf>,
    pub millis: u64,
}

/// Upscale one image file into `output` (PNG) and write the provenance sidecar. When the source
/// has a `<stem>.license.json` (CC0 library / external model texture), the result gets one too,
/// marked `derivedFrom`, so the licence audit and the credits keep following it.
pub fn upscale_file(input: &Path, output: &Path, opts: &UpscaleOptions, ai: Option<&AiUpscaler>, work: &Path, timeout: Duration) -> Result<UpscaleFileReport> {
    upscale_file_with_preview(input, output, opts, ai, work, timeout, |_, _| {})
}

/// Pass the exact input and result pixels to an optional preview publisher
/// after the image and its sidecars have been written.
pub fn upscale_file_with_preview(
    input: &Path,
    output: &Path,
    opts: &UpscaleOptions,
    ai: Option<&AiUpscaler>,
    work: &Path,
    timeout: Duration,
    preview: impl FnOnce(&RgbaImage, &RgbaImage),
) -> Result<UpscaleFileReport> {
    let t0 = Instant::now();
    if output.extension().and_then(|e| e.to_str()).map(|e| e.to_ascii_lowercase()) != Some("png".into()) {
        bail!("output must be a .png");
    }
    let img = image::open(input).with_context(|| format!("reading {}", input.display()))?.to_rgba8();
    let (out, outcome) = upscale_image(&img, opts, ai, work, timeout)?;
    if let Some(d) = output.parent() {
        std::fs::create_dir_all(d)?;
    }
    out.save(output).with_context(|| format!("writing {}", output.display()))?;
    let stem = output.file_stem().and_then(|s| s.to_str()).unwrap_or("texture").to_owned();
    let provenance = output.with_file_name(format!("{stem}.provenance.json"));
    let tool = match opts.mode {
        UpscaleMode::Ai { .. } => format!("Real-ESRGAN ncnn-vulkan {} (BSD-3-Clause)", REALESRGAN_VERSION),
        _ => "studio-media upscale (built in)".to_string(),
    };
    std::fs::write(
        &provenance,
        serde_json::to_vec_pretty(&serde_json::json!({
            "generator": "studio-upscale",
            "tool": tool,
            "mode": outcome.mode,
            "scale": opts.scale,
            "target": opts.target,
            "tileable": opts.tileable,
            "derivedFrom": input.file_name().and_then(|n| n.to_str()),
            "inputSize": outcome.input_size,
            "outputSize": outcome.output_size,
        }))?,
    )?;
    let src_stem = input.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    let src_license = input.with_file_name(format!("{src_stem}.license.json"));
    let license = if src_license.is_file() {
        let mut v: serde_json::Value = serde_json::from_slice(&std::fs::read(&src_license)?).unwrap_or(serde_json::Value::Null);
        if v.is_object() {
            v["derivedFrom"] = serde_json::json!(input.file_name().and_then(|n| n.to_str()));
            v["derivation"] = serde_json::json!(format!("upscaled ({})", outcome.mode));
        }
        let dst = output.with_file_name(format!("{stem}.license.json"));
        std::fs::write(&dst, serde_json::to_vec_pretty(&v)?)?;
        Some(dst)
    } else {
        None
    };
    let millis = t0.elapsed().as_millis() as u64;
    preview(&img, &out);
    Ok(UpscaleFileReport { input: input.to_path_buf(), output: output.to_path_buf(), outcome, provenance, license, millis })
}

/// Release of the pinned portable build (see `studio_core::capabilities::REALESRGAN`).
pub const REALESRGAN_VERSION: &str = "v0.2.5.0 (20220424)";

/// Side-by-side preview: the source enlarged with nearest-neighbour (left, so its real pixels are
/// visible) next to the result (right), both fitted at a common height within
/// a `max_side` square per side.
pub fn before_after(src: &RgbaImage, out: &RgbaImage, max_side: u32) -> RgbaImage {
    let max_side = max_side.max(1);
    let height_at_limit = |image: &RgbaImage| {
        u64::from(image.height()) * u64::from(max_side) / u64::from(image.width().max(1))
    };
    let h = u64::from(out.height().min(max_side))
        .min(height_at_limit(src))
        .min(height_at_limit(out))
        .max(1) as u32;
    let fit = |img: &RgbaImage, nearest: bool| {
        let w = ((img.width() as f32 * h as f32 / img.height().max(1) as f32).round() as u32).clamp(1, max_side);
        imageops::resize(img, w, h, if nearest { imageops::FilterType::Nearest } else { imageops::FilterType::Triangle })
    };
    let (a, b) = (fit(src, true), fit(out, false));
    let gap = 6;
    let mut canvas = RgbaImage::from_pixel(a.width() + gap + b.width(), h, Rgba([24, 24, 28, 255]));
    imageops::overlay(&mut canvas, &a, 0, 0);
    imageops::overlay(&mut canvas, &b, (a.width() + gap) as i64, 0);
    canvas
}

/// Image files a folder batch picks up.
pub fn batch_inputs(dir: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && matches!(crate::library::ext_lower(p).as_str(), "png" | "jpg" | "jpeg" | "tga" | "bmp"))
        .filter(|p| {
            let n = p.file_name().and_then(|n| n.to_str()).unwrap_or("");
            !n.contains("@2x") && !n.contains("@3x") && !n.contains("@4x") && !n.contains("_clean.") && !n.contains(".preview")
        })
        .collect();
    v.sort();
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn px(r: u8, g: u8, b: u8) -> Rgba<u8> {
        Rgba([r, g, b, 255])
    }

    /// 3×3 checker-ish pixel sprite with a diagonal edge.
    fn sprite() -> RgbaImage {
        let k = px(0, 0, 0);
        let w = px(255, 255, 255);
        let mut img = RgbaImage::from_pixel(3, 3, w);
        img.put_pixel(0, 0, k);
        img.put_pixel(1, 0, k);
        img.put_pixel(0, 1, k);
        img
    }

    #[test]
    fn nearest_is_blocky_and_exact() {
        let img = sprite();
        let out = scale_nearest(&img, 4);
        assert_eq!(out.dimensions(), (12, 12));
        for y in 0..12 {
            for x in 0..12 {
                assert_eq!(out.get_pixel(x, y), img.get_pixel(x / 4, y / 4));
            }
        }
    }

    #[test]
    fn scale2x_rounds_a_diagonal_and_keeps_flat_areas() {
        let img = sprite();
        let out = scale2x(&img);
        assert_eq!(out.dimensions(), (6, 6));
        // the white pixel at (1,1) touches black above (1,0) and left (0,1): its top-left
        // sub-pixel becomes black (EPX rule 1), the rest stays white
        assert_eq!(*out.get_pixel(2, 2), px(0, 0, 0));
        assert_eq!(*out.get_pixel(3, 2), px(255, 255, 255));
        assert_eq!(*out.get_pixel(2, 3), px(255, 255, 255));
        // a flat region stays flat
        let flat = RgbaImage::from_pixel(4, 4, px(10, 20, 30));
        assert!(scale2x(&flat).pixels().all(|p| *p == px(10, 20, 30)));
    }

    #[test]
    fn scale3x_has_the_right_size_and_preserves_the_palette() {
        let img = sprite();
        let out = scale3x(&img);
        assert_eq!(out.dimensions(), (9, 9));
        let pal = palette_of(&img, 256).unwrap();
        assert_eq!(palette_of(&out, 256).unwrap(), pal, "edge-aware scalers only copy source colours");
        let out4 = pixel_scale(&img, PixelAlgo::Scale2x, 4).unwrap();
        assert_eq!(out4.dimensions(), (12, 12));
        assert_eq!(palette_of(&out4, 256).unwrap(), pal);
        assert!(pixel_scale(&img, PixelAlgo::Scale3x, 2).is_err());
    }

    #[test]
    fn enforce_palette_maps_to_the_nearest_colour() {
        let pal = vec![[0, 0, 0, 255], [255, 0, 0, 255], [255, 255, 255, 255]];
        let img = RgbaImage::from_fn(3, 1, |x, _| match x {
            0 => Rgba([20, 10, 5, 255]),
            1 => Rgba([200, 40, 30, 255]),
            _ => Rgba([240, 250, 245, 255]),
        });
        let out = enforce_palette(&img, &pal);
        assert_eq!(out.get_pixel(0, 0).0, [0, 0, 0, 255]);
        assert_eq!(out.get_pixel(1, 0).0, [255, 0, 0, 255]);
        assert_eq!(out.get_pixel(2, 0).0, [255, 255, 255, 255]);
        assert!(palette_of(&RgbaImage::from_fn(20, 20, |x, y| Rgba([x as u8, y as u8, 0, 255])), 256).is_none(), "400 colours > 256");
    }

    #[test]
    fn wrap_pad_then_crop_round_trips_and_wraps() {
        let img = RgbaImage::from_fn(8, 6, |x, y| Rgba([x as u8 * 30, y as u8 * 40, 7, 255]));
        let p = wrap_pad(&img, 3);
        assert_eq!(p.dimensions(), (14, 12));
        // top-left of the padding is the bottom-right of the source
        assert_eq!(p.get_pixel(0, 0), img.get_pixel(5, 3));
        assert_eq!(p.get_pixel(2, 3), img.get_pixel(7, 0));
        assert_eq!(crop_to(&p, 3, 3, 8, 6), img);
        assert_eq!(tile_pad_for(1024, 512), 64);
        assert_eq!(tile_pad_for(16, 16), 4);
    }

    #[test]
    fn alpha_split_bleeds_colour_and_merges_back() {
        let mut img = RgbaImage::from_pixel(5, 5, Rgba([0, 0, 0, 0]));
        img.put_pixel(2, 2, Rgba([200, 100, 50, 255]));
        assert!(has_alpha(&img));
        let (rgb, a) = split_alpha(&img);
        assert!(rgb.pixels().all(|p| p.0[3] == 255));
        // transparent neighbours now carry the opaque colour, not black
        assert_eq!(rgb.get_pixel(0, 0).0, [200, 100, 50, 255]);
        assert_eq!(a.get_pixel(2, 2).0[0], 255);
        assert_eq!(a.get_pixel(0, 0).0[0], 0);
        let back = merge_alpha(&rgb, &a).unwrap();
        assert_eq!(back.get_pixel(2, 2).0, [200, 100, 50, 255]);
        assert_eq!(back.get_pixel(0, 0).0[3], 0);
        assert!(merge_alpha(&rgb, &GrayImage::new(2, 2)).is_err());
    }

    #[test]
    fn pixel_pipeline_keeps_transparency_palette_and_tiling() {
        let work = tempfile::tempdir().unwrap();
        // a transparent sprite with two colours
        let mut img = RgbaImage::from_pixel(8, 8, Rgba([0, 0, 0, 0]));
        for y in 2..6 {
            for x in 2..6 {
                img.put_pixel(x, y, if (x + y) % 2 == 0 { Rgba([255, 0, 0, 255]) } else { Rgba([0, 0, 255, 255]) });
            }
        }
        let opts = UpscaleOptions { mode: UpscaleMode::Pixel { algo: PixelAlgo::Scale2x }, scale: 2, preserve_palette: true, ..Default::default() };
        let (out, o) = upscale_image(&img, &opts, None, work.path(), Duration::from_secs(5)).unwrap();
        assert_eq!(out.dimensions(), (16, 16));
        assert!(!o.alpha_separate, "pixel scalers keep RGBA pixels whole");
        assert_eq!(out.get_pixel(0, 0).0[3], 0, "transparent stays transparent");
        let pal = palette_of(&img, 256).unwrap();
        assert!(out.pixels().all(|p| pal.contains(&p.0)), "only source colours");
        // smooth upscale of the same sprite splits alpha (no dark fringe from the transparent black)
        let opts = UpscaleOptions { mode: UpscaleMode::Smooth, scale: 2, ..Default::default() };
        let (out, o) = upscale_image(&img, &opts, None, work.path(), Duration::from_secs(5)).unwrap();
        assert!(o.alpha_separate);
        let edge = out.get_pixel(3, 6).0; // just outside the opaque block: colour comes from the block, not black
        assert!(edge[0] > 40 || edge[2] > 40, "{edge:?}");
        // tileable smooth upscale of a tiling stripe texture stays tileable
        let wave = |x: u32| (128.0 + 100.0 * (x as f32 * std::f32::consts::TAU / 32.0).sin()) as u8;
        let stripes = RgbaImage::from_fn(32, 32, |x, y| Rgba([wave(x), wave(y), 90, 255]));
        assert!(crate::tile::check_image(&stripes).unwrap().tileable, "the source tiles");
        let opts = UpscaleOptions { mode: UpscaleMode::Smooth, scale: 2, tileable: true, ..Default::default() };
        let (out, o) = upscale_image(&stripes, &opts, None, work.path(), Duration::from_secs(5)).unwrap();
        assert_eq!(out.dimensions(), (64, 64));
        assert_eq!(o.tile_pad, 4);
        assert!(o.seam.as_ref().unwrap().tileable, "{:?}", o.seam);
    }

    #[test]
    fn options_validation_and_sizes() {
        let mut o = UpscaleOptions { mode: UpscaleMode::Smooth, scale: 1, ..Default::default() };
        assert!(o.validate().is_err(), "smooth cannot clean up at ×1");
        o.mode = UpscaleMode::Ai { model: UpscaleModel::General };
        assert!(o.validate().is_ok());
        o.scale = 5;
        assert!(o.validate().is_err());
        o.scale = 3;
        o.mode = UpscaleMode::Pixel { algo: PixelAlgo::Scale2x };
        assert!(o.validate().is_err());
        o.mode = UpscaleMode::Ai { model: UpscaleModel::General };
        assert_eq!(o.output_size(100, 50), (300, 150));
        o.target = Some((256, 128));
        assert_eq!(o.output_size(100, 50), (256, 128));
        assert_eq!(UpscaleModel::General.run_scale(2), 4);
        assert_eq!(UpscaleModel::Fast.run_scale(3), 3);
        assert_eq!(UpscaleModel::Fast.run_scale(1), 2);
        assert_eq!(UpscaleModel::parse("anime"), Some(UpscaleModel::Anime));
        assert_eq!(PixelAlgo::parse("EPX"), Some(PixelAlgo::Scale2x));
    }

    #[test]
    fn realesrgan_command_line() {
        let dir = Path::new("/tools/realesrgan");
        let mut ai = AiUpscaler::in_dir(dir);
        let a = ai.args(Path::new("/w/in.png"), Path::new("/w/out.png"), UpscaleModel::General, 2);
        assert_eq!(&a[..8], ["-i", "/w/in.png", "-o", "/w/out.png", "-n", "realesrgan-x4plus", "-s", "4"].map(String::from).as_slice(), "x4plus only runs at ×4");
        assert!(a.windows(2).any(|w| w[0] == "-m" && w[1].ends_with("models")));
        assert!(a.windows(2).any(|w| w == ["-f", "png"]));
        assert!(!a.contains(&"-t".to_string()) && !a.contains(&"-g".to_string()));
        ai.tile = Some(128);
        ai.gpu = Some(1);
        let a = ai.args(Path::new("in.png"), Path::new("out.png"), UpscaleModel::Fast, 3);
        assert!(a.windows(2).any(|w| w == ["-s", "3"]) && a.windows(2).any(|w| w == ["-t", "128"]) && a.windows(2).any(|w| w == ["-g", "1"]));
        assert!(ai.exe.ends_with(if cfg!(windows) { "realesrgan-ncnn-vulkan.exe" } else { "realesrgan-ncnn-vulkan" }));
        assert!(!ai.is_installed());
        let e = ai.run(Path::new("a.png"), Path::new("b.png"), UpscaleModel::General, 2, Duration::from_secs(1)).unwrap_err();
        assert!(format!("{e}").contains("ai-upscaler"));
    }

    #[test]
    fn failure_messages_are_actionable() {
        assert!(explain_failure("vkCreateInstance failed -9", Some(255)).contains("Vulkan"));
        assert!(explain_failure("vkAllocateMemory failed", Some(1)).contains("tile size"));
        assert!(explain_failure("something odd", Some(3)).contains("exit 3"));
    }

    #[test]
    fn ai_mode_without_the_tool_explains_how_to_get_it() {
        let work = tempfile::tempdir().unwrap();
        let img = RgbaImage::from_pixel(4, 4, px(1, 2, 3));
        let e = upscale_image(&img, &UpscaleOptions::default(), None, work.path(), Duration::from_secs(1)).unwrap_err();
        assert!(format!("{e:#}").contains("ai-upscaler"));
    }

    #[test]
    fn file_pipeline_writes_provenance_and_carries_the_license() {
        let d = tempfile::tempdir().unwrap();
        let src = d.path().join("rock.png");
        RgbaImage::from_fn(16, 16, |x, y| Rgba([(x * 15) as u8, (y * 15) as u8, 90, 255])).save(&src).unwrap();
        std::fs::write(d.path().join("rock.license.json"), r#"{"credit":{"name":"Rock","source":"polyhaven","license":"CC0 1.0"}}"#).unwrap();
        let opts = UpscaleOptions { mode: UpscaleMode::Smooth, scale: 2, ..Default::default() };
        let out = default_output(&src, &opts);
        assert!(out.ends_with("rock@2x.png"));
        let r = upscale_file(&src, &out, &opts, None, &d.path().join("work"), Duration::from_secs(5)).unwrap();
        assert_eq!(r.outcome.output_size, (32, 32));
        let prov: serde_json::Value = serde_json::from_slice(&std::fs::read(&r.provenance).unwrap()).unwrap();
        assert_eq!(prov["generator"], "studio-upscale");
        let lic: serde_json::Value = serde_json::from_slice(&std::fs::read(r.license.unwrap()).unwrap()).unwrap();
        assert_eq!(lic["credit"]["license"], "CC0 1.0");
        assert_eq!(lic["derivedFrom"], "rock.png");
        assert!(upscale_file(&src, &d.path().join("x.jpg"), &opts, None, d.path(), Duration::from_secs(1)).is_err());
        // batch picks the source, not the result
        assert_eq!(batch_inputs(d.path()), vec![src.clone()]);
        let cmp = before_after(&image::open(&src).unwrap().to_rgba8(), &image::open(&out).unwrap().to_rgba8(), 24);
        assert_eq!(cmp.height(), 24);
        assert_eq!(cmp.width(), 24 + 6 + 24);
        let clean = UpscaleOptions { scale: 1, ..Default::default() };
        assert!(default_output(&src, &clean).ends_with("rock_clean.png"));
    }
}
