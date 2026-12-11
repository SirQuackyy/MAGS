//! Procedural particle textures for the VFX generator (white RGB, shape in alpha, so particle
//! colour tints them) and the offline "sketch" renderer the VFX panel uses for preset
//! thumbnails without a Unity Editor.
//!
//! Textures: `soft_circle`, `spark`, `smoke`, `ring`, `flare` — 128×128, deterministic.

use anyhow::{bail, Context, Result};
use image::{ImageBuffer, Rgba, RgbaImage};
use std::path::{Path, PathBuf};

pub const SIZE: u32 = 128;
pub const NAMES: &[&str] = &["soft_circle", "spark", "smoke", "ring", "flare"];

fn smoothstep(e0: f32, e1: f32, x: f32) -> f32 {
    let t = ((x - e0) / (e1 - e0)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn hash(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(374_761_393) ^ (y as u32).wrapping_mul(668_265_263) ^ seed.wrapping_mul(2_246_822_519);
    h = (h ^ (h >> 13)).wrapping_mul(1_274_126_177);
    ((h ^ (h >> 16)) & 0xffff) as f32 / 65535.0
}

fn value_noise(x: f32, y: f32, seed: u32) -> f32 {
    let (xi, yi) = (x.floor() as i32, y.floor() as i32);
    let (fx, fy) = (x - x.floor(), y - y.floor());
    let s = |t: f32| t * t * (3.0 - 2.0 * t);
    let (sx, sy) = (s(fx), s(fy));
    let a = hash(xi, yi, seed);
    let b = hash(xi + 1, yi, seed);
    let c = hash(xi, yi + 1, seed);
    let d = hash(xi + 1, yi + 1, seed);
    a + (b - a) * sx + (c - a) * sy + (a - b - c + d) * sx * sy
}

fn fbm(x: f32, y: f32) -> f32 {
    let mut v = 0.0;
    let mut amp = 0.5;
    let mut f = 1.0;
    for o in 0..4 {
        v += amp * value_noise(x * f, y * f, 17 + o);
        amp *= 0.5;
        f *= 2.0;
    }
    v
}

/// Alpha (0..1) of texture `name` at normalized coordinates u, v ∈ [0, 1].
pub fn alpha_at(name: &str, u: f32, v: f32) -> f32 {
    let (x, y) = (u * 2.0 - 1.0, v * 2.0 - 1.0);
    let r = (x * x + y * y).sqrt();
    match name {
        "soft_circle" => (1.0 - smoothstep(0.0, 1.0, r)).powf(1.6),
        "spark" => {
            // thin bright streak along x
            let across = (1.0 - smoothstep(0.0, 0.18, y.abs())).powf(1.5);
            let along = 1.0 - smoothstep(0.4, 1.0, x.abs());
            across * along
        }
        "smoke" => {
            let n = fbm(u * 5.0, v * 5.0);
            let edge = 1.0 - smoothstep(0.35, 1.0, r + (n - 0.5) * 0.45);
            (edge * (0.55 + n * 0.6)).clamp(0.0, 1.0)
        }
        "ring" => {
            let d = (r - 0.7).abs();
            (1.0 - smoothstep(0.0, 0.18, d)) * (1.0 - smoothstep(0.92, 1.0, r))
        }
        "flare" => {
            let core = (1.0 - smoothstep(0.0, 0.35, r)).powf(2.0);
            let rays = (1.0 - smoothstep(0.0, 0.06, x.abs())) * (1.0 - smoothstep(0.2, 1.0, y.abs())) + (1.0 - smoothstep(0.0, 0.06, y.abs())) * (1.0 - smoothstep(0.2, 1.0, x.abs()));
            let glow = (1.0 - smoothstep(0.0, 1.0, r)) * 0.35;
            (core + rays * 0.9 + glow).clamp(0.0, 1.0)
        }
        _ => 0.0,
    }
}

/// Render texture `name` (white RGB, shape in alpha).
pub fn render(name: &str) -> Result<RgbaImage> {
    if !NAMES.contains(&name) {
        bail!("unknown procedural texture `{name}` (one of {})", NAMES.join(", "));
    }
    Ok(ImageBuffer::from_fn(SIZE, SIZE, |px, py| {
        let a = alpha_at(name, (px as f32 + 0.5) / SIZE as f32, (py as f32 + 0.5) / SIZE as f32);
        Rgba([255, 255, 255, (a * 255.0).round() as u8])
    }))
}

/// Write the textures in `names` to `<root>/Assets/_Project/VFX/Textures/vfx_<name>.png` when
/// missing or different. Returns the project-relative paths written.
pub fn ensure(root: &Path, names: &[String]) -> Result<Vec<String>> {
    let mut written = vec![];
    for n in names {
        let rel = format!("Assets/_Project/VFX/Textures/vfx_{n}.png");
        let path = root.join(&rel);
        let mut bytes = vec![];
        render(n)?.write_to(&mut std::io::Cursor::new(&mut bytes), image::ImageFormat::Png)?;
        if std::fs::read(&path).ok().as_deref() == Some(bytes.as_slice()) {
            continue;
        }
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&path, &bytes).with_context(|| format!("writing {rel}"))?;
        written.push(rel);
    }
    Ok(written)
}

/// One sprite of a sketch (side view, metres; colour 0..1).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SketchSprite {
    pub x: f32,
    pub y: f32,
    pub r: f32,
    pub rgba: [f32; 4],
    pub stretch: f32,
    pub angle: f32,
}

/// Draw `sprites` additively (or alpha-blended) on a dark background, framed to `bounds`
/// (`[min_x, min_y, max_x, max_y]` in metres), and write a PNG.
pub fn render_sketch(sprites: &[SketchSprite], bounds: [f32; 4], additive: bool, size: u32, out: &Path) -> Result<PathBuf> {
    let size = size.clamp(32, 1024);
    let (w, h) = (size as usize, size as usize);
    let mut acc = vec![[0.07f32, 0.08, 0.1]; w * h];
    let span = (bounds[2] - bounds[0]).max(bounds[3] - bounds[1]).max(0.2) * 1.15;
    let cx = (bounds[0] + bounds[2]) / 2.0;
    let cy = (bounds[1] + bounds[3]) / 2.0;
    let scale = size as f32 / span;
    for s in sprites {
        let px = (s.x - cx) * scale + size as f32 / 2.0;
        let py = size as f32 / 2.0 - (s.y - cy) * scale;
        let rr = (s.r * scale).max(0.75);
        let len = rr * s.stretch.max(1.0);
        let (ca, sa) = (s.angle.cos(), s.angle.sin());
        let ext = len.max(rr).ceil() as i32 + 1;
        for oy in -ext..=ext {
            for ox in -ext..=ext {
                let (ix, iy) = (px as i32 + ox, py as i32 + oy);
                if ix < 0 || iy < 0 || ix >= w as i32 || iy >= h as i32 {
                    continue;
                }
                // sprite-local coordinates (screen y down → flip the angle)
                let (dx, dy) = (ix as f32 + 0.5 - px, iy as f32 + 0.5 - py);
                let lx = dx * ca - dy * sa;
                let ly = dx * sa + dy * ca;
                let d = ((lx / len).powi(2) + (ly / rr).powi(2)).sqrt();
                if d >= 1.0 {
                    continue;
                }
                let a = (1.0 - smoothstep(0.0, 1.0, d)) * s.rgba[3];
                let p = &mut acc[iy as usize * w + ix as usize];
                for c in 0..3 {
                    p[c] = if additive { p[c] + s.rgba[c] * a } else { p[c] * (1.0 - a) + s.rgba[c] * a };
                }
            }
        }
    }
    let img = ImageBuffer::from_fn(size, size, |x, y| {
        let p = acc[y as usize * w + x as usize];
        // soft tone map so dense additive cores stay readable
        let t = |v: f32| ((1.0 - (-v * 1.6).exp()) * 255.0).round().clamp(0.0, 255.0) as u8;
        Rgba([t(p[0]), t(p[1]), t(p[2]), 255])
    });
    if let Some(d) = out.parent() {
        std::fs::create_dir_all(d)?;
    }
    img.save(out).with_context(|| format!("writing {}", out.display()))?;
    Ok(out.to_path_buf())
}

/// ffmpeg arguments turning `frame_000.png`, `frame_001.png`, … in `dir` into a looping GIF.
pub fn gif_from_frames_args(dir: &Path, fps: u32, out: &Path) -> Vec<String> {
    vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-framerate".into(),
        fps.clamp(1, 60).to_string(),
        "-i".into(),
        dir.join("frame_%03d.png").to_string_lossy().into_owned(),
        "-vf".into(),
        "split[a][b];[a]palettegen=reserve_transparent=0[p];[b][p]paletteuse".into(),
        "-loop".into(),
        "0".into(),
        out.to_string_lossy().into_owned(),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn textures_have_their_shapes() {
        for n in NAMES {
            let img = render(n).unwrap();
            assert_eq!(img.dimensions(), (SIZE, SIZE));
            assert!(img.pixels().all(|p| p[0] == 255 && p[1] == 255 && p[2] == 255), "{n}: white RGB");
            let a = |x: u32, y: u32| img.get_pixel(x, y)[3];
            assert_eq!(a(0, 0), 0, "{n}: transparent corner");
            assert_eq!(render(n).unwrap(), img, "{n}: deterministic");
        }
        let a = |n: &str, u: f32, v: f32| alpha_at(n, u, v);
        assert!(a("soft_circle", 0.5, 0.5) > 0.95 && a("soft_circle", 0.5, 0.95) < 0.05);
        assert!(a("spark", 0.5, 0.5) > 0.9 && a("spark", 0.5, 0.8) < 0.05, "spark is a thin horizontal streak");
        assert!(a("spark", 0.7, 0.5) > a("spark", 0.5, 0.7));
        assert!(a("ring", 0.5, 0.5) < 0.05 && a("ring", 0.5, 0.15) > 0.8, "ring is hollow");
        assert!(a("flare", 0.5, 0.2) > 0.3 && a("flare", 0.15, 0.15) < 0.25, "flare has rays, not corners");
        let smoke = render("smoke").unwrap();
        let mid: Vec<u8> = (40..88).map(|x| smoke.get_pixel(x, 64)[3]).collect();
        assert!(mid.iter().any(|&v| v != mid[0]), "smoke is noisy");
        assert!(render("lava").is_err());
    }

    #[test]
    fn ensure_writes_once() {
        let t = tempfile::tempdir().unwrap();
        let w = ensure(t.path(), &["spark".into(), "ring".into()]).unwrap();
        assert_eq!(w, vec!["Assets/_Project/VFX/Textures/vfx_spark.png", "Assets/_Project/VFX/Textures/vfx_ring.png"]);
        assert!(ensure(t.path(), &["spark".into()]).unwrap().is_empty(), "unchanged files are not rewritten");
        let img = image::open(t.path().join("Assets/_Project/VFX/Textures/vfx_ring.png")).unwrap();
        assert_eq!(img.width(), SIZE);
    }

    #[test]
    fn sketch_renders_inside_the_frame() {
        let t = tempfile::tempdir().unwrap();
        let s = [SketchSprite { x: 0.0, y: 0.0, r: 0.5, rgba: [1.0, 0.5, 0.0, 1.0], stretch: 1.0, angle: 0.0 }, SketchSprite { x: 1.0, y: 1.0, r: 0.2, rgba: [0.2, 0.6, 1.0, 1.0], stretch: 3.0, angle: 0.5 }];
        let out = render_sketch(&s, [-0.5, -0.5, 1.2, 1.2], true, 96, &t.path().join("a/sketch.png")).unwrap();
        let img = image::open(out).unwrap().to_rgba8();
        assert_eq!(img.dimensions(), (96, 96));
        let bg = img.get_pixel(1, 95);
        let lit = img.pixels().filter(|p| p[0] > bg[0] + 40).count();
        assert!(lit > 50, "sprites drawn ({lit})");
        let args = gif_from_frames_args(Path::new("/tmp/f"), 12, Path::new("/tmp/o.gif"));
        assert!(args.iter().any(|a| a.ends_with("frame_%03d.png")) && args.iter().any(|a| a.contains("palettegen")) && args.last().unwrap() == "/tmp/o.gif");
    }
}
