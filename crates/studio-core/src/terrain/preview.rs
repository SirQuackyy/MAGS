//! Top-down preview of a generated terrain: biome colours (splat-weighted layer colours) lit by
//! a hillshade, water tinted blue, roads and scatter instances drawn on top. Plain RGBA bytes
//! (row 0 = north edge, i.e. image up = +Z) so any UI can show it.

use super::{sample, ScatterKind, TerrainOutput};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewOptions {
    /// Longest image side in pixels.
    pub max_px: usize,
    pub show_scatter: bool,
    pub show_roads: bool,
    /// Light from (azimuth, altitude) degrees.
    pub sun: (f32, f32),
}

impl Default for PreviewOptions {
    fn default() -> Self {
        Self { max_px: 384, show_scatter: true, show_roads: true, sun: (315.0, 45.0) }
    }
}

pub struct Preview {
    pub width: usize,
    pub height: usize,
    pub rgba: Vec<u8>,
}

fn put(img: &mut [u8], w: usize, h: usize, x: i32, y: i32, c: [u8; 3]) {
    if x < 0 || y < 0 || x as usize >= w || y as usize >= h {
        return;
    }
    let i = (y as usize * w + x as usize) * 4;
    img[i..i + 3].copy_from_slice(&c);
    img[i + 3] = 255;
}

pub fn render(out: &TerrainOutput, o: &PreviewOptions) -> Preview {
    let max_px = o.max_px.clamp(32, 2048);
    let (sx, sz) = (out.size[0], out.size[2]);
    let (w, h) = if sx >= sz { (max_px, ((max_px as f32 * sz / sx).round() as usize).max(8)) } else { (((max_px as f32 * sx / sz).round() as usize).max(8), max_px) };
    let res = out.resolution;
    let ar = out.alpha_res;
    let (az, alt) = (o.sun.0.to_radians(), o.sun.1.to_radians());
    let light = [alt.cos() * az.sin(), alt.sin(), alt.cos() * az.cos()];
    let cell_x = sx / (w as f32);
    let cell_z = sz / (h as f32);
    let mut img = vec![0u8; w * h * 4];
    for py in 0..h {
        for px in 0..w {
            let u = (px as f32 + 0.5) / w as f32;
            let v = 1.0 - (py as f32 + 0.5) / h as f32; // image up = +Z
            let height = sample(&out.heights, res, u, v);
            // normal from neighbouring samples (world metres)
            let du = 1.0 / w as f32;
            let dv = 1.0 / h as f32;
            let hx = (sample(&out.heights, res, (u + du).min(1.0), v) - sample(&out.heights, res, (u - du).max(0.0), v)) * out.size[1] / (2.0 * cell_x);
            let hz = (sample(&out.heights, res, u, (v + dv).min(1.0)) - sample(&out.heights, res, u, (v - dv).max(0.0))) * out.size[1] / (2.0 * cell_z);
            let n = [-hx, 1.0, -hz];
            let len = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt();
            let shade = ((n[0] * light[0] + n[1] * light[1] + n[2] * light[2]) / len).clamp(0.0, 1.0);
            let shade = 0.35 + 0.65 * shade;
            let (ax, azi) = (((u * ar as f32) as usize).min(ar - 1), ((v * ar as f32) as usize).min(ar - 1));
            let mut col = [0.0f32; 3];
            for (l, c) in out.layer_colors.iter().enumerate() {
                let wgt = out.splat[l][azi * ar + ax];
                for k in 0..3 {
                    col[k] += c[k] * wgt;
                }
            }
            if height < out.water_level {
                let depth = ((out.water_level - height) / out.water_level.max(1e-3)).clamp(0.0, 1.0);
                let water = [0.16, 0.38 - 0.15 * depth, 0.62 - 0.2 * depth];
                for k in 0..3 {
                    col[k] = col[k] * 0.25 + water[k] * 0.75;
                }
            }
            let i = (py * w + px) * 4;
            for k in 0..3 {
                img[i + k] = ((col[k] * shade).clamp(0.0, 1.0) * 255.0) as u8;
            }
            img[i + 3] = 255;
        }
    }
    if o.show_roads {
        for r in &out.roads {
            for p in &r.points {
                let (x, y) = ((p[0] / sx * w as f32) as i32, ((1.0 - p[1] / sz) * h as f32) as i32);
                put(&mut img, w, h, x, y, [0xE8, 0xD8, 0xA8]);
            }
        }
    }
    if o.show_scatter {
        for s in &out.scatter {
            let c = match s.kind {
                ScatterKind::Tree => [0x1E, 0x4D, 0x22],
                ScatterKind::Prop => [0xC9, 0xC2, 0xB8],
                ScatterKind::Detail => continue,
            };
            // thin out dense layers so the preview stays readable
            let step = (s.points.len() / 6000).max(1);
            for p in s.points.iter().step_by(step) {
                let (x, y) = ((p[0] * w as f32) as i32, ((1.0 - p[1]) * h as f32) as i32);
                put(&mut img, w, h, x, y, c);
            }
        }
    }
    Preview { width: w, height: h, rgba: img }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::terrain::{generate, preset};

    #[test]
    fn preview_dimensions_and_determinism() {
        let mut s = preset("island").unwrap();
        s.resolution = 129;
        s.erosion.hydraulic_droplets = 1000;
        s.size = [400.0, 80.0, 200.0];
        let out = generate(&s).unwrap();
        let p = render(&out, &PreviewOptions { max_px: 200, ..Default::default() });
        assert_eq!((p.width, p.height), (200, 100));
        assert_eq!(p.rgba.len(), 200 * 100 * 4);
        assert!(p.rgba.chunks(4).all(|c| c[3] == 255));
        let q = render(&out, &PreviewOptions { max_px: 200, ..Default::default() });
        assert_eq!(p.rgba, q.rgba);
        // island corners are under water → blue-ish
        let c = &p.rgba[0..3];
        assert!(c[2] > c[0], "corner is water: {c:?}");
    }
}
