//! CPU fallback rasterizer: z-buffered colored triangles + 1px lines.

use glam::{Vec2, Vec4};
use crate::base_maps::Surface;
use image::{Rgba, RgbaImage};

use super::{clip_segment_near, ClipVertex, FrameGeometry, RenderParams};

struct Target {
    w: usize,
    h: usize,
    color: Vec<[u8; 4]>,
    depth: Vec<f32>,
}

#[inline]
fn to_u8(c: [f32; 4]) -> [u8; 4] {
    [
        (c[0].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        (c[1].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        (c[2].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
        (c[3].clamp(0.0, 1.0) * 255.0 + 0.5) as u8,
    ]
}

/// Screen-space vertex: pixel x, pixel y (top-left origin), depth 0..1.
#[derive(Clone, Copy)]
struct Sv {
    x: f32,
    y: f32,
    z: f32,
}

#[inline]
fn to_screen(v: Vec4, w: f32, h: f32) -> Sv {
    let iw = 1.0 / v.w;
    Sv { x: (v.x * iw * 0.5 + 0.5) * w, y: (1.0 - (v.y * iw * 0.5 + 0.5)) * h, z: v.z * iw }
}

/// Clip a triangle polygon against the near plane (z >= 0) — Sutherland–Hodgman.
fn clip_near(tri: &[ClipVertex; 3], out: &mut Vec<ClipVertex>) {
    out.clear();
    for i in 0..3 {
        let a = tri[i];
        let b = tri[(i + 1) % 3];
        let (ia, ib) = (a.pos[2] >= 0.0, b.pos[2] >= 0.0);
        if ia {
            out.push(a);
        }
        if ia != ib {
            let t = a.pos[2] / (a.pos[2] - b.pos[2]);
            out.push(ClipVertex {
                uv: Vec2::from(a.uv).lerp(Vec2::from(b.uv), t).to_array(),
                pos: Vec4::from(a.pos).lerp(Vec4::from(b.pos), t).to_array(),
                color: Vec4::from(a.color).lerp(Vec4::from(b.color), t).to_array(),
            });
        }
    }
}

impl Target {
    fn tri(&mut self, verts: [ClipVertex; 3], map: Option<&Surface>) {
        if verts.iter().any(|v| v.pos[3] <= 0.0) {
            return;
        }
        let [a, b, c] = verts.map(|v| to_screen(Vec4::from(v.pos), self.w as f32, self.h as f32));
        let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        if area.abs() < 1e-8 {
            return;
        }
        let blend = map.is_some_and(|m| m.blend);
        if blend && area > 0. && map.is_some_and(|m| !m.double_sided) {
            return;
        }
        // Orient so the edge functions are positive inside.
        let (b, c, vertices) = if area < 0.0 { (c, b, [verts[0], verts[2], verts[1]]) } else { (b, c, verts) };
        let flat = (map.is_none() && verts[0].color == verts[1].color && verts[0].color == verts[2].color)
            .then(|| to_u8(verts[0].color));
        let inv_w = vertices.map(|v| 1.0 / v.pos[3]);
        let uv = vertices.map(|v| Vec2::from(v.uv));
        let colors = vertices.map(|v| Vec4::from(v.color));
        let area = area.abs();
        let minx = a.x.min(b.x).min(c.x).floor().max(0.0) as i32;
        let maxx = a.x.max(b.x).max(c.x).ceil().min(self.w as f32 - 1.0) as i32;
        let miny = a.y.min(b.y).min(c.y).floor().max(0.0) as i32;
        let maxy = a.y.max(b.y).max(c.y).ceil().min(self.h as f32 - 1.0) as i32;
        if minx > maxx || miny > maxy {
            return;
        }
        let inv_area = 1.0 / area;
        // Edge function e(p) = (v1 - v0) x (p - v0)
        let e = |v0: Sv, v1: Sv, px: f32, py: f32| (v1.x - v0.x) * (py - v0.y) - (v1.y - v0.y) * (px - v0.x);
        let (px0, py0) = (minx as f32 + 0.5, miny as f32 + 0.5);
        let mut w0_row = e(b, c, px0, py0);
        let mut w1_row = e(c, a, px0, py0);
        let mut w2_row = e(a, b, px0, py0);
        let (a0, b0) = (-(c.y - b.y), c.x - b.x);
        let (a1, b1) = (-(a.y - c.y), a.x - c.x);
        let (a2, b2) = (-(b.y - a.y), b.x - a.x);
        // Barycentric derivatives are constant across a triangle. Apply the
        // quotient rule at the sample to account for perspective foreshortening.
        let gradients = map.filter(|m| m.needs_footprint()).map(|_| {
            let axis = |du: f32, dv: f32, dw: f32| {
                let (i,j,k) = (du * inv_w[0], dv * inv_w[1], dw * inv_w[2]);
                (uv[0]*i + uv[1]*j + uv[2]*k, i+j+k)
            };
            [axis(a0,a1,a2), axis(b0,b1,b2)]
        });
        // Assign a shared edge to exactly one face. Transparent fragments do
        // not write depth, so drawing both triangles here would darken seams.
        let inclusive = |a: Sv, b: Sv| !blend || a.y > b.y || (a.y == b.y && a.x < b.x);
        let edge = [inclusive(b,c), inclusive(c,a), inclusive(a,b)];
        let inside = |v: f32, include| v > 0. || (v == 0. && include);
        for y in miny..=maxy {
            let (mut w0, mut w1, mut w2) = (w0_row, w1_row, w2_row);
            let row = y as usize * self.w;
            for x in minx..=maxx {
                if inside(w0,edge[0]) && inside(w1,edge[1]) && inside(w2,edge[2]) {
                    let z = (w0 * a.z + w1 * b.z + w2 * c.z) * inv_area;
                    let i = row + x as usize;
                    if (0.0..=1.0).contains(&z) && z < self.depth[i] {
                        let sample = flat.map(Some).unwrap_or_else(|| {
                            // Match the GPU's perspective-correct vertex interpolation.
                            let (u, v, w) = (w0 * inv_w[0], w1 * inv_w[1], w2 * inv_w[2]);
                            let color = (colors[0] * u + colors[1] * v + colors[2] * w) / (u + v + w);
                            if let Some(map) = map {
                                let st = (uv[0] * u + uv[1] * v + uv[2] * w) / (u + v + w);
                                let texel = if let Some([(sx,qx),(sy,qy)]) = gradients {
                                    let inv_q = (u + v + w).recip();
                                    map.sample_grad(st,(sx - st*qx)*inv_q,(sy - st*qy)*inv_q)
                                } else {
                                    map.sample(st)
                                };
                                if texel.w * color.w < map.cutoff {
                                    return None;
                                }
                                let mut rgb = (color.truncate() * texel.truncate()).to_array();
                                let mut alpha = 1.;
                                if blend {
                                    let a = (texel.w * color.w).clamp(0., 1.);
                                    if a == 0. { return None; }
                                    let dst = self.color[i];
                                    for k in 0..3 {
                                        rgb[k] = rgb[k].clamp(0., 1.) * a + crate::base_maps::linear(dst[k]) * (1. - a);
                                    }
                                    alpha = a + dst[3] as f32 / 255. * (1. - a);
                                }
                                let rgb = rgb.map(super::display_channel);
                                Some(to_u8([rgb[0], rgb[1], rgb[2], alpha]))
                            } else {
                                Some(to_u8(color.to_array()))
                            }
                        });
                        // A hole must leave both the color and the depth untouched.
                        if let Some(rgba) = sample {
                            if !blend { self.depth[i] = z; }
                            self.color[i] = rgba;
                        }
                    }
                }
                w0 += a0;
                w1 += a1;
                w2 += a2;
            }
            w0_row += b0;
            w1_row += b1;
            w2_row += b2;
        }
    }

    fn line(&mut self, a: Sv, b: Sv, color: [u8; 4], depth_test: bool) {
        let (dx, dy) = (b.x - a.x, b.y - a.y);
        let steps = dx.abs().max(dy.abs()).ceil().max(1.0) as i32;
        if steps > 16384 {
            return;
        }
        for s in 0..=steps {
            let t = s as f32 / steps as f32;
            let x = (a.x + dx * t).floor() as i32;
            let y = (a.y + dy * t).floor() as i32;
            if x < 0 || y < 0 || x >= self.w as i32 || y >= self.h as i32 {
                continue;
            }
            let i = y as usize * self.w + x as usize;
            if depth_test {
                let z = a.z + (b.z - a.z) * t;
                if z > self.depth[i] + 1e-5 || !(0.0..=1.0).contains(&z) {
                    continue;
                }
                self.depth[i] = z;
            }
            self.color[i] = color;
        }
    }
}

/// Rasterize a frame on the CPU.
pub(crate) fn render(geom: &FrameGeometry, p: &RenderParams, maps: &[Surface]) -> RgbaImage {
    let (w, h) = (p.width as usize, p.height as usize);
    let mut t = Target { w, h, color: vec![p.background; w * h], depth: vec![1.0; w * h] };
    let (wf, hf) = (w as f32, h as f32);
    let mut poly = Vec::with_capacity(4);
    let mut draw = |t: &mut Target, tri: &[ClipVertex; 3], map: Option<&Surface>| {
        if tri.iter().all(|c| c.pos[2] >= 0.0) {
            t.tri(*tri, map);
        } else {
            clip_near(tri, &mut poly);
            for k in 1..poly.len().saturating_sub(1) {
                t.tri([poly[0], poly[k], poly[k + 1]], map);
            }
        }
    };
    let mut surfaces = maps.iter().peekable();
    for (i, tri) in geom.triangles.as_chunks::<3>().0.iter().enumerate() {
        while surfaces.peek().is_some_and(|m| m.range.end <= i * 3) { surfaces.next(); }
        let map = surfaces.peek().copied().filter(|m| m.range.contains(&(i * 3)));
        if !map.is_some_and(|m| m.blend) { draw(&mut t, tri, map); }
    }
    let draw_lines = |t: &mut Target, lines: &[ClipVertex], depth_test: bool| {
        for seg in lines.as_chunks::<2>().0 {
            if let Some((a, b)) = clip_segment_near(Vec4::from(seg[0].pos), Vec4::from(seg[1].pos)) {
                if a.w <= 0.0 || b.w <= 0.0 {
                    continue;
                }
                t.line(to_screen(a, wf, hf), to_screen(b, wf, hf), to_u8(seg[0].color), depth_test);
            }
        }
    };
    draw_lines(&mut t, &geom.depth_lines, true);
    for &index in &geom.translucent {
        let map = &maps[index];
        for tri in geom.triangles[map.range.clone()].as_chunks::<3>().0 {
            draw(&mut t, tri, Some(map));
        }
    }
    draw_lines(&mut t, &geom.top_lines, false);
    let mut img = RgbaImage::new(p.width, p.height);
    for (dst, src) in img.pixels_mut().zip(t.color.iter()) {
        *dst = Rgba(*src);
    }
    img
}

/// Thick 2D line (overlay helper shared by both backends).
pub(crate) fn draw_line_2d(img: &mut RgbaImage, a: [f32; 2], b: [f32; 2], color: [u8; 4], thickness: i32) {
    let (a, b) = (Vec2::from(a), Vec2::from(b));
    let d = b - a;
    let steps = d.abs().max_element().ceil().max(1.0) as i32;
    if steps > 16384 {
        return;
    }
    for s in 0..=steps {
        let p = a + d * (s as f32 / steps as f32);
        draw_dot(img, p.to_array(), thickness / 2, color);
    }
}

/// Filled square dot of the given radius.
pub(crate) fn draw_dot(img: &mut RgbaImage, p: [f32; 2], radius: i32, color: [u8; 4]) {
    let (cx, cy) = (p[0].floor() as i32, p[1].floor() as i32);
    for y in cy - radius..=cy + radius {
        for x in cx - radius..=cx + radius {
            if x >= 0 && y >= 0 && (x as u32) < img.width() && (y as u32) < img.height() {
                img.put_pixel(x as u32, y as u32, Rgba(color));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn near_plane_clipping_preserves_color_and_reversed_winding() {
        let v = |pos, color| ClipVertex { pos, color, uv: [0.; 2] };
        let a = v([-0.8, -0.8, 0.5, 1.0], [1., 0., 0., 1.]);
        let b = v([0.8, -0.8, 0.5, 1.0], [0., 1., 0., 1.]);
        let c = v([0., 0.8, -0.5, 1.0], [0., 0., 1., 1.]);
        let mut clipped = vec![];
        clip_near(&[a, b, c], &mut clipped);
        assert_eq!(clipped.len(), 4);
        assert_eq!(clipped[2].color, [0., 0.5, 0.5, 1.]);
        assert_eq!(clipped[3].color, [0.5, 0., 0.5, 1.]);
        let params = RenderParams { width: 60, height: 60, ..Default::default() };
        for order in [vec![a, b, c], vec![b, a, c]] {
            let image = render(&FrameGeometry { triangles: order, ..Default::default() }, &params, &[]);
            assert_eq!(image.get_pixel(30, 12).0, params.background);
            assert!(image.get_pixel(14, 50).0[0] > 150);
            assert!(image.get_pixel(46, 50).0[1] > 150);
            assert!(image.get_pixel(30, 32).0[2] > 90);
        }
    }
}
