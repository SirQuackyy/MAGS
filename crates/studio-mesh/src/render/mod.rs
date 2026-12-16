//! Asset preview renderer: headless wgpu (offscreen texture + readback) with a
//! CPU rasterizer fallback.
//!
//! Both backends consume the *same* clip-space geometry produced by
//! [`build_frame`] (CPU skinning, flat Lambert shading baked into vertex
//! colors), and the skeleton / label overlay is drawn on the final image by
//! shared CPU code, so GPU and CPU output are visually equivalent.

mod cpu;
mod gpu;

use std::collections::HashMap;

use glam::{Mat4, Vec3, Vec4};
use image::RgbaImage;
use serde::{Deserialize, Serialize};

use crate::anim;
use crate::font;
use crate::scene::Scene;

/// Viewport parameters.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct RenderParams {
    pub width: u32,
    pub height: u32,
    /// Orbit yaw around +Y in degrees. 0 = camera on +Z looking at the asset's front.
    pub yaw_deg: f32,
    /// Orbit pitch in degrees (positive = looking down).
    pub pitch_deg: f32,
    /// Zoom factor (1 = auto-framed, 2 = twice as close).
    pub zoom: f32,
    pub wireframe: bool,
    /// Show material and vertex factors without their embedded image.
    pub hide_maps: bool,
    pub show_skeleton: bool,
    /// 1 m ground grid on y = 0 plus a 1 m ruler bar.
    pub show_grid: bool,
    pub clip: Option<usize>,
    pub time_s: f32,
    pub root_motion: bool,
    pub background: [u8; 4],
    /// Frame the camera on these bounds instead of the rest-pose bounds.
    pub frame_bounds: Option<([f32; 3], [f32; 3])>,
}

impl Default for RenderParams {
    fn default() -> Self {
        Self {
            width: 512,
            height: 512,
            yaw_deg: 30.0,
            pitch_deg: 15.0,
            zoom: 1.0,
            wireframe: false,
            hide_maps: false,
            show_skeleton: false,
            show_grid: true,
            clip: None,
            time_s: 0.0,
            root_motion: false,
            background: [32, 34, 40, 255],
            frame_bounds: None,
        }
    }
}

/// Clip-space vertex shared by both backends (`#[repr(C)]` for GPU upload).
#[repr(C)]
#[derive(Debug, Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
pub(crate) struct ClipVertex {
    pub pos: [f32; 4],
    pub color: [f32; 4],
    pub uv: [f32; 2],
}

/// Everything a backend has to rasterize for one frame.
#[derive(Debug, Default)]
pub(crate) struct FrameGeometry {
    /// Filled triangles, 3 vertices each, opaque and masked geometry write depth.
    pub triangles: Vec<ClipVertex>,
    /// Back-to-front primitive indices. Avoid one GPU draw per triangle.
    pub translucent: Vec<usize>,
    /// Depth-tested lines (grid, ruler), 2 vertices each, occlude transparent geometry.
    pub depth_lines: Vec<ClipVertex>,
    /// Always-on-top lines (wireframe edges), 2 vertices each.
    pub top_lines: Vec<ClipVertex>,
}

/// Screen-space overlay drawn identically after either backend.
#[derive(Debug, Default)]
pub(crate) struct Overlay {
    /// Skeleton bones as screen-space segments with colors.
    pub bones: Vec<([f32; 2], [f32; 2], [u8; 4])>,
    pub joints: Vec<([f32; 2], [u8; 4])>,
    pub labels: Vec<([f32; 2], String, [u8; 4])>,
}

/// Headless preview renderer.
pub struct Previewer {
    gpu: Option<gpu::GpuRenderer>,
    backend: String,
    rest_bounds: HashMap<u64, (Vec3, Vec3)>,
}

impl Previewer {
    /// Create a renderer. With `prefer_gpu`, tries a headless wgpu adapter and
    /// falls back to the CPU rasterizer if none is available.
    pub fn new(prefer_gpu: bool) -> Self {
        let gpu = if prefer_gpu { gpu::GpuRenderer::try_new() } else { None };
        let backend = match &gpu {
            Some(g) => format!("wgpu ({})", g.adapter_name()),
            None => "cpu".to_string(),
        };
        Self { gpu, backend, rest_bounds: HashMap::new() }
    }

    /// CPU-only renderer.
    pub fn cpu() -> Self {
        Self::new(false)
    }

    /// `"cpu"` or `"wgpu (<adapter>)"`.
    pub fn backend_name(&self) -> &str {
        &self.backend
    }

    /// True when rendering on the GPU.
    pub fn is_gpu(&self) -> bool {
        self.gpu.is_some()
    }

    /// Rest-pose bounds of a scene (cached by scene id).
    pub fn rest_bounds(&mut self, scene: &Scene) -> (Vec3, Vec3) {
        *self.rest_bounds.entry(scene.id).or_insert_with(|| {
            let pose = if scene.meshes.is_empty() && !scene.clips.is_empty() {
                anim::sample_pose(scene, Some(0), 0.0, false)
            } else {
                anim::rest_pose(scene)
            };
            anim::pose_bounds(scene, &pose).unwrap_or((Vec3::splat(-0.5), Vec3::splat(0.5)))
        })
    }

    /// Render one frame.
    pub fn render(&mut self, scene: &Scene, p: &RenderParams) -> anyhow::Result<RgbaImage> {
        anyhow::ensure!(p.width > 0 && p.height > 0, "render size must be non-zero");
        let bounds = match p.frame_bounds {
            Some((a, b)) => (Vec3::from(a), Vec3::from(b)),
            None => self.rest_bounds(scene),
        };
        let (geom, overlay) = build_frame(scene, p, bounds);
        let maps = if p.hide_maps { &[][..] } else { &scene.maps[..] };
        let mut img = match self.gpu.as_mut() {
            Some(g) => match g.render(&geom, p, scene) {
                Ok(img) => img,
                Err(e) => {
                    tracing::warn!("wgpu render failed, switching to CPU rasterizer: {e:#}");
                    self.gpu = None;
                    self.backend = "cpu".to_string();
                    cpu::render(&geom, p, maps)
                }
            },
            None => cpu::render(&geom, p, maps),
        };
        draw_overlay(&mut img, &overlay);
        Ok(img)
    }
}

/// Camera matrices for a frame.
pub(crate) struct Camera {
    pub view_proj: Mat4,
    pub eye: Vec3,
    pub forward: Vec3,
    pub right: Vec3,
    pub up: Vec3,
}

pub(crate) fn camera(p: &RenderParams, bounds: (Vec3, Vec3)) -> Camera {
    let (bmin, bmax) = bounds;
    let center = (bmin + bmax) * 0.5;
    let radius = ((bmax - bmin).length() * 0.5).max(0.05);
    let fov = 35f32.to_radians();
    let aspect = p.width as f32 / p.height as f32;
    let fit = if aspect < 1.0 { (fov * 0.5).tan() * aspect } else { (fov * 0.5).tan() };
    let dist = radius / fit.max(1e-3) * 1.08 / p.zoom.max(0.05);
    let (yaw, pitch) = (p.yaw_deg.to_radians(), p.pitch_deg.to_radians().clamp(-1.55, 1.55));
    let dir = Vec3::new(yaw.sin() * pitch.cos(), pitch.sin(), yaw.cos() * pitch.cos());
    let eye = center + dir * dist;
    let view = glam::camera::rh::view::look_at_mat4(eye, center, Vec3::Y);
    let near = (dist - radius * 4.0).max(dist * 0.01).max(0.001);
    let far = dist + radius * 8.0 + 50.0;
    // wgpu/D3D convention: Z in [0, 1], Y up.
    let proj = glam::camera::rh::proj::directx::perspective(fov, aspect, near, far);
    let forward = (center - eye).normalize();
    let right = forward.cross(Vec3::Y).normalize_or(Vec3::X);
    let up = right.cross(forward);
    Camera { view_proj: proj * view, eye, forward, right, up }
}

// The render targets contain display-ready bytes. glTF vertex and material
// colors arrive in linear space, unlike the existing display-space palette.
fn display_channel(linear: f32) -> f32 {
    let x = linear.clamp(0.0, 1.0);
    if x <= 0.0031308 { 12.92 * x } else { 1.055 * x.powf(1.0 / 2.4) - 0.055 }
}

fn material_color(name: &str, slot: usize) -> Vec3 {
    // Muted, distinguishable palette keyed by material name.
    const PALETTE: [[f32; 3]; 8] = [
        [0.78, 0.74, 0.68],
        [0.55, 0.68, 0.82],
        [0.80, 0.60, 0.50],
        [0.60, 0.78, 0.60],
        [0.80, 0.72, 0.45],
        [0.70, 0.60, 0.80],
        [0.55, 0.75, 0.75],
        [0.82, 0.58, 0.68],
    ];
    let mut h: u32 = 2166136261;
    for b in name.bytes() {
        h = (h ^ b as u32).wrapping_mul(16777619);
    }
    let idx = if name.is_empty() { slot } else { h as usize };
    Vec3::from(PALETTE[idx % PALETTE.len()])
}

fn rgba(c: [u8; 4]) -> [f32; 4] {
    [c[0] as f32 / 255.0, c[1] as f32 / 255.0, c[2] as f32 / 255.0, c[3] as f32 / 255.0]
}

pub(crate) fn project_screen(cam: &Camera, p: Vec3, w: u32, h: u32) -> Option<[f32; 2]> {
    let c = cam.view_proj * p.extend(1.0);
    if c.w <= 1e-6 {
        return None;
    }
    let ndc = c.truncate() / c.w;
    Some([(ndc.x * 0.5 + 0.5) * w as f32, (1.0 - (ndc.y * 0.5 + 0.5)) * h as f32])
}

/// CPU skinning + shading → clip-space geometry and overlay.
pub(crate) fn build_frame(scene: &Scene, p: &RenderParams, bounds: (Vec3, Vec3)) -> (FrameGeometry, Overlay) {
    let cam = camera(p, bounds);
    let pose = anim::sample_pose(scene, p.clip, p.time_s, p.root_motion);
    let mut geom = FrameGeometry::default();
    let light = (-cam.forward + cam.up * 0.6 + cam.right * 0.35).normalize();
    let to_clip = |v: Vec3| -> [f32; 4] { (cam.view_proj * v.extend(1.0)).to_array() };

    let mut maps = scene.maps.iter().take(if p.hide_maps { 0 } else { scene.maps.len() }).peekable();
    let wire_color = rgba([150, 200, 255, 255]);
    for (mi, mesh) in scene.meshes.iter().enumerate() {
        let world = anim::skin_positions(scene, &pose, mi);
        let tri_count = mesh.indices.len() / 3;
        if p.wireframe {
            geom.top_lines.reserve(tri_count * 6);
        } else {
            geom.triangles.reserve(tri_count * 3);
        }
        let colors: Vec<Vec3> =
            mesh.material_slots.iter().enumerate().map(|(i, n)| material_color(n, i)).collect();
        for (ti, t) in mesh.indices.as_chunks::<3>().0.iter().enumerate() {
            let get = |i: u32| world.get(i as usize).copied().unwrap_or(Vec3::ZERO);
            let (a, b, c) = (get(t[0]), get(t[1]), get(t[2]));
            if p.wireframe {
                for (u, v) in [(a, b), (b, c), (c, a)] {
                    geom.top_lines.push(ClipVertex { uv: [0.; 2], pos: to_clip(u), color: wire_color });
                    geom.top_lines.push(ClipVertex { uv: [0.; 2], pos: to_clip(v), color: wire_color });
                }
                continue;
            }
            let n = (b - a).cross(c - a).normalize_or_zero();
            let slot = mesh.triangle_material.get(ti).copied().unwrap_or(0) as usize;
            let base = colors.get(slot).copied().unwrap_or(Vec3::splat(0.75));
            let facing = n.dot(cam.eye - a) >= 0.0;
            let lambert = n.dot(light).abs();
            let mut light_level = 0.28 + 0.72 * lambert;
            if !facing {
                // Visible back-faces (flipped normals / open meshes) render darker.
                light_level *= 0.55;
            }
            let fallback = (base * light_level).min(Vec3::ONE);
            let start = geom.triangles.len();
            while maps.peek().is_some_and(|map| map.range.end <= start) { maps.next(); }
            let map = maps.peek().filter(|m| m.range.contains(&start));
            for (&index, v) in t.iter().zip([a, b, c]) {
                let i = index as usize;
                let linear = mesh.preview_colors.get(i).copied().flatten();
                let (rgb, uv, alpha) = if let Some(map) = map {
                    let local = i.checked_sub(map.base);
                    let uv = local.and_then(|j| map.coords.get(j)).copied().unwrap_or_default();
                    let alpha = local.and_then(|j| map.vertex_alpha.get(j)).copied().unwrap_or(1.);
                    (Vec3::from(linear.unwrap_or([1.0; 3])) * light_level, uv, alpha * map.factor)
                } else {
                    (linear.map(|c| Vec3::from(c.map(|value| display_channel(value * light_level))))
                        .unwrap_or(fallback), [0.; 2], 1.)
                };
                geom.triangles.push(ClipVertex { pos: to_clip(v), color: rgb.extend(alpha).to_array(), uv });
            }
        }
    }

    // Clip w is positive eye-space distance for our perspective camera.
    // Sort only the transparent slices, leaving opaque/masked depth and UV ranges
    // intact. Intersecting primitives still need inspection in the target engine.
    if !p.wireframe && !p.hide_maps {
        let mut order = Vec::new();
        for (index, map) in scene.maps.iter().enumerate().filter(|(_, m)| m.blend) {
            let Some(vertices) = geom.triangles.get_mut(map.range.clone()) else { continue };
            let triangles = vertices.as_chunks_mut::<3>().0;
            let depth = |tri: &[ClipVertex; 3]| tri[0].pos[3] + tri[1].pos[3] + tri[2].pos[3];
            triangles.sort_unstable_by(|a, b| depth(b).total_cmp(&depth(a)));
            if let (Some(first), Some(last)) = (triangles.first(), triangles.last()) {
                order.push((index, depth(first) + depth(last)));
            }
        }
        order.sort_by(|a, b| b.1.total_cmp(&a.1));
        geom.translucent = order.into_iter().map(|(index, _)| index).collect();
    }

    let mut overlay = Overlay::default();
    if p.show_grid {
        let (bmin, bmax) = bounds;
        let ext_min = (bmin.min(Vec3::splat(-2.0)) - Vec3::ONE).floor();
        let ext_max = (bmax.max(Vec3::splat(2.0)) + Vec3::ONE).ceil();
        let grid = rgba([90, 94, 104, 255]);
        let x_axis = rgba([170, 80, 80, 255]);
        let z_axis = rgba([80, 110, 190, 255]);
        let mut x = ext_min.x;
        while x <= ext_max.x + 1e-3 {
            let col = if x.abs() < 1e-3 { z_axis } else { grid };
            geom.depth_lines.push(ClipVertex { uv: [0.; 2], pos: to_clip(Vec3::new(x, 0.0, ext_min.z)), color: col });
            geom.depth_lines.push(ClipVertex { uv: [0.; 2], pos: to_clip(Vec3::new(x, 0.0, ext_max.z)), color: col });
            x += 1.0;
        }
        let mut z = ext_min.z;
        while z <= ext_max.z + 1e-3 {
            let col = if z.abs() < 1e-3 { x_axis } else { grid };
            geom.depth_lines.push(ClipVertex { uv: [0.; 2], pos: to_clip(Vec3::new(ext_min.x, 0.0, z)), color: col });
            geom.depth_lines.push(ClipVertex { uv: [0.; 2], pos: to_clip(Vec3::new(ext_max.x, 0.0, z)), color: col });
            z += 1.0;
        }
        // 1 m ruler beside the asset with 10 cm ticks.
        let size = (bmax - bmin).max_element().max(0.1);
        let rx = bmax.x + (0.15 * size).max(0.1);
        let rz = (bmin.z + bmax.z) * 0.5;
        let ruler = rgba([235, 200, 80, 255]);
        let push = |g: &mut FrameGeometry, a: Vec3, b: Vec3| {
            g.depth_lines.push(ClipVertex { uv: [0.; 2], pos: to_clip(a), color: ruler });
            g.depth_lines.push(ClipVertex { uv: [0.; 2], pos: to_clip(b), color: ruler });
        };
        push(&mut geom, Vec3::new(rx, 0.0, rz), Vec3::new(rx, 1.0, rz));
        for i in 0..=10 {
            let y = i as f32 * 0.1;
            let half = if i % 5 == 0 { 0.06 } else { 0.03 };
            push(&mut geom, Vec3::new(rx - half, y, rz), Vec3::new(rx + half, y, rz));
        }
        if let Some(s) = project_screen(&cam, Vec3::new(rx, 1.0, rz), p.width, p.height) {
            overlay.labels.push(([s[0] + 4.0, s[1] - 4.0], "1M".to_string(), [235, 200, 80, 255]));
        }
    }

    if p.show_skeleton {
        let joints = scene.joint_nodes();
        let is_joint: Vec<bool> = scene.nodes.iter().map(|n| n.is_joint).collect();
        for &j in &joints {
            let Some(sj) = project_screen(&cam, pose.node_position(j), p.width, p.height) else { continue };
            overlay.joints.push((sj, [255, 220, 90, 255]));
            if let Some(parent) = scene.nodes[j].parent {
                if is_joint[parent] {
                    if let Some(sp) = project_screen(&cam, pose.node_position(parent), p.width, p.height) {
                        overlay.bones.push((sp, sj, [255, 150, 60, 255]));
                    }
                }
            }
        }
    }
    (geom, overlay)
}

/// Clip a clip-space segment against the near plane (z >= 0, wgpu depth convention).
pub(crate) fn clip_segment_near(a: Vec4, b: Vec4) -> Option<(Vec4, Vec4)> {
    let (da, db) = (a.z, b.z);
    match (da >= 0.0, db >= 0.0) {
        (true, true) => Some((a, b)),
        (false, false) => None,
        (true, false) => Some((a, a + (b - a) * (da / (da - db)))),
        (false, true) => Some((b + (a - b) * (db / (db - da)), b)),
    }
}

fn draw_overlay(img: &mut RgbaImage, ov: &Overlay) {
    for (a, b, c) in &ov.bones {
        cpu::draw_line_2d(img, *a, *b, *c, 2);
    }
    for (p, c) in &ov.joints {
        cpu::draw_dot(img, *p, 2, *c);
    }
    for (p, text, c) in &ov.labels {
        font::draw_label(img, p[0] as i32, p[1] as i32, text, 1, *c);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn near_clip() {
        let a = Vec4::new(0.0, 0.0, 1.0, 1.0);
        let b = Vec4::new(0.0, 0.0, -1.0, 1.0);
        let (_, nb) = clip_segment_near(a, b).unwrap();
        assert!(nb.z.abs() < 1e-6);
        assert!(clip_segment_near(b, b).is_none());
    }
}
