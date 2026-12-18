//! Static, index-based geometry diagnostics and UV maps for asset review.
//! Split vertices stay split. This deliberately makes no manifold or overlap
//! claims about a hypothetical welded mesh or a different LOD.
pub mod materials;
use crate::scene::Mesh;
use glam::{DVec2, Vec3};
use image::{Rgba, RgbaImage};
use std::collections::HashMap;

const MAX_FACES: usize = 100_000;
const SIZE: u32 = 448;
const OUTSIDE: Rgba<u8> = Rgba([254, 177, 87, 255]);
const COLLAPSED: Rgba<u8> = Rgba([255, 108, 134, 255]);
const NORMAL: Rgba<u8> = Rgba([111, 200, 255, 255]);

#[derive(Default)]
pub struct Statistics {
    pub faces: usize,
    pub invalid_geometry: usize,
    pub flat_faces: usize,
    pub missing_normals: usize,
    pub boundary_edges: usize,
    pub shared_by_many: usize,
    pub mapped: usize,
    pub tiled: usize,
    pub collapsed: usize,
    pub partial: bool,
}
pub struct Inspection {
    pub stats: Statistics,
    pub atlas: Option<RgbaImage>,
    pub issues: Option<RgbaImage>,
}

struct Face {
    uv: [DVec2; 3],
    color: Rgba<u8>,
}

/// Fit the authored coordinates and unit tile without stretching either axis.
/// Project before rasterizing so extreme tiling cannot increase line length.
fn atlas(faces: &[Face]) -> (RgbaImage, RgbaImage) {
    let (mut lo, mut hi) = (DVec2::ZERO, DVec2::ONE);
    for point in faces.iter().flat_map(|f| f.uv) {
        lo = lo.min(point);
        hi = hi.max(point);
    }
    let mid = (lo + hi) * 0.5;
    let scale = (SIZE - 24) as f64 / (hi - lo).max_element();
    let project = |p: DVec2| (p - mid) * scale + DVec2::splat(SIZE as f64 * 0.5);
    let mut canvas = RgbaImage::from_fn(SIZE, SIZE, |x, y| {
        let v = if (x / 28 + y / 28) % 2 == 0 { 23 } else { 29 };
        Rgba([v, v + 7, v + 17, 255])
    });
    for i in 0..=8 {
        let f = i as f64 / 8.;
        let col = if i == 0 || i == 8 {
            Rgba([129, 151, 185, 255])
        } else {
            Rgba([48, 65, 85, 255])
        };
        line(
            &mut canvas,
            project(DVec2::new(f, 0.)),
            project(DVec2::new(f, 1.)),
            col,
        );
        line(
            &mut canvas,
            project(DVec2::new(0., f)),
            project(DVec2::new(1., f)),
            col,
        );
    }
    let mut issues = canvas.clone();
    // Keep collapsed edges visible on top of otherwise valid geometry.
    for color in [NORMAL, OUTSIDE, COLLAPSED] {
        for f in faces.iter().filter(|f| f.color == color) {
            let p = f.uv.map(project);
            for i in 0..3 {
                let a = p[i];
                let b = p[(i + 1) % 3];
                line(&mut canvas, a, b, color);
                if color != NORMAL {
                    line(&mut issues, a, b, color)
                }
            }
        }
    }
    (canvas, issues)
}
fn line(img: &mut RgbaImage, a: DVec2, b: DVec2, c: Rgba<u8>) {
    let n = (b - a).abs().max_element().ceil().clamp(1., SIZE as f64) as usize;
    for i in 0..=n {
        let [x, y] = a.lerp(b, i as f64 / n as f64).round().as_uvec2().to_array();
        // A two-pixel stroke survives downsampling in the compact dock.
        for dy in 0..2 {
            for dx in 0..2 {
                if x + dx < SIZE && y + dy < SIZE {
                    img.put_pixel(x + dx, y + dy, c)
                }
            }
        }
    }
}

const MAX_VERTICES: usize = 500_000;
const MAX_SETS: u32 = 4;

#[derive(Default)]
pub(crate) struct UvSets {
    pub(crate) materials: Option<materials::Maps>,
    vertices: usize,
    channels: std::collections::BTreeMap<u32, Vec<[f32; 2]>>,
    skipped: bool,
}

impl UvSets {
    pub(crate) fn accepts(&mut self, set: u32, count: usize) -> bool {
        if set >= MAX_SETS || count > MAX_VERTICES.saturating_sub(self.vertices) {
            self.skipped = true;
            return false;
        }
        self.channels.entry(set).or_default();
        true
    }
    pub(crate) fn record(
        &mut self,
        set: u32,
        count: usize,
        values: impl Iterator<Item = [f32; 2]>,
    ) {
        let values_for_set = self.channels.entry(set).or_default();
        // Missing attributes on one primitive must leave a hole, not shift the
        // next primitive's coordinates onto the wrong faces.
        values_for_set.resize(self.vertices, [f32::NAN; 2]);
        values_for_set.extend(values.take(count));
    }
    pub(crate) fn advance(&mut self, count: usize) {
        self.vertices = self.vertices.saturating_add(count);
    }
    fn complete(mut self) -> Self {
        self.channels.entry(0).or_default();
        for coords in self.channels.values_mut() {
            coords.resize(self.vertices.min(MAX_VERTICES), [f32::NAN; 2]);
        }
        self
    }

    fn inspect(self, meshes: &[Mesh]) -> UvReview {
        let complete = self.complete();
        UvReview {
            maps: complete
                .channels
                .into_iter()
                .map(|(set, coords)| (set, inspect_coords(meshes, Some(&coords))))
                .collect(),
            skipped: complete.skipped,
        }
    }
}

/// Coordinates and geometry from one decode. The orbit viewer and texture
/// review stay bound to the same mesh even after a project file changes.
pub struct UvSource {
    scene: std::sync::Arc<crate::Scene>,
    sets: UvSets,
}

impl UvSource {
    /// Authored normal and metallic-roughness images for referenced materials.
    pub fn materials(&self) -> Option<&materials::Maps> {
        self.sets
            .materials
            .as_ref()
            .filter(|s| !s.items().is_empty())
    }

    /// These are authored set numbers. Set zero also reports missing mappings.
    pub fn channels(&self) -> impl Iterator<Item = u32> + '_ {
        self.sets.channels.keys().copied()
    }

    pub fn skipped(&self) -> bool {
        self.sets.skipped
    }

    /// Rasterize just the requested channel on a worker. No filesystem reads.
    pub fn inspect(&self, channel: u32) -> Option<Inspection> {
        let coords = self.sets.channels.get(&channel)?;
        Some(inspect_coords(&self.scene.meshes, Some(coords)))
    }
}

/// Load an admitted glTF once, deferring the optional atlas work until a user
/// asks to see one of the coordinate sets. The regular scene loader is unchanged.
pub fn load_for_inspection(
    path: &std::path::Path,
) -> anyhow::Result<(std::sync::Arc<crate::Scene>, UvSource)> {
    inspect_scene(path, false)
}

/// Inspect a private Review snapshot with its verified sibling textures.
pub fn load_reviewed_for_inspection(
    path: &std::path::Path,
) -> anyhow::Result<(std::sync::Arc<crate::Scene>, UvSource)> {
    inspect_scene(path, true)
}

fn inspect_scene(
    path: &std::path::Path,
    linked_maps: bool,
) -> anyhow::Result<(std::sync::Arc<crate::Scene>, UvSource)> {
    let mut sets = UvSets {
        materials: Some(materials::Maps::default()),
        ..UvSets::default()
    };
    let scene = std::sync::Arc::new(crate::scene::load_gltf(path, Some(&mut sets), linked_maps)?);
    let source = UvSource {
        scene: scene.clone(),
        sets: sets.complete(),
    };
    Ok((scene, source))
}

pub struct UvReview {
    pub maps: Vec<(u32, Inspection)>,
    pub skipped: bool,
}

/// Inspect UV sets 0 through 3 while loading a previously validated local glTF.
/// The ordinary scene loader does not allocate review maps.
pub fn load_for_review(path: &std::path::Path) -> anyhow::Result<(crate::Scene, UvReview)> {
    let mut sets = UvSets::default();
    let scene = crate::scene::load_gltf(path, Some(&mut sets), false)?;
    let review = sets.inspect(&scene.meshes);
    Ok((scene, review))
}

/// Run on a worker after the scene has been decoded. All counts refer to the
/// same bounded subset, including when a file exceeds the inspection limit.
pub fn inspect(meshes: &[Mesh]) -> Inspection {
    inspect_coords(meshes, None)
}

fn inspect_coords(meshes: &[Mesh], coordinates: Option<&[[f32; 2]]>) -> Inspection {
    let mut stats = Statistics::default();
    let mut mapped = Vec::new();
    let mut vertices_left = MAX_VERTICES;
    for m in meshes {
        if m.positions.len() > vertices_left || m.triangle_count() > MAX_FACES - stats.faces {
            stats.partial = true;
            break;
        }
        let start = MAX_VERTICES - vertices_left;
        vertices_left -= m.positions.len();
        let mapping = match coordinates {
            Some(values) => values.get(start..start + m.positions.len()),
            None => m.uv0.as_deref().filter(|u| u.len() == m.positions.len()),
        };
        stats.missing_normals += (0..m.positions.len())
            .filter(|&i| {
                m.normals.get(i).is_none_or(|v| {
                    let n = Vec3::from(*v);
                    !n.is_finite() || n.length_squared() < 1e-12
                })
            })
            .count();
        let mut edges = HashMap::<(u32, u32), u32>::new();
        let (tris, rest) = m.indices.as_chunks::<3>();
        stats.partial |= !rest.is_empty();
        for indices in tris {
            stats.faces += 1;
            let idx = indices.map(|i| i as usize);
            if !idx.iter().all(|i| {
                m.positions
                    .get(*i)
                    .is_some_and(|v| Vec3::from(*v).is_finite())
            }) {
                stats.invalid_geometry += 1;
                continue;
            }
            let [a, b, c] = idx.map(|i| Vec3::from(m.positions[i]));
            if (b - a).cross(c - a).length_squared() < 1e-14 {
                stats.flat_faces += 1;
            } else {
                for i in 0..3 {
                    let (a, b) = (indices[i], indices[(i + 1) % 3]);
                    *edges.entry((a.min(b), a.max(b))).or_default() += 1;
                }
            }
            let Some(uvs) = mapping else {
                continue;
            };
            let uv = idx.map(|i| DVec2::new(uvs[i][0] as f64, uvs[i][1] as f64));
            if uv.iter().any(|v| !v.is_finite()) {
                continue;
            }
            stats.mapped += 1;
            let outside = uv
                .iter()
                .any(|v| v.min_element() < -1e-4 || v.max_element() > 1.0001);
            let flat = (uv[1] - uv[0]).perp_dot(uv[2] - uv[0]).abs() <= 1e-12;
            stats.tiled += usize::from(outside);
            stats.collapsed += usize::from(flat);
            mapped.push(Face {
                uv,
                color: if flat {
                    COLLAPSED
                } else if outside {
                    OUTSIDE
                } else {
                    NORMAL
                },
            });
        }
        stats.boundary_edges += edges.values().filter(|&&n| n == 1).count();
        stats.shared_by_many += edges.values().filter(|&&n| n > 2).count();
    }
    let (atlas, issues) = if mapped.is_empty() {
        (None, None)
    } else {
        let (all, flags) = atlas(&mapped);
        (
            Some(all),
            (stats.collapsed + stats.tiled > 0).then_some(flags),
        )
    };
    Inspection {
        stats,
        atlas,
        issues,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn square() -> Mesh {
        Mesh {
            name: "tile".into(),
            node: 0,
            positions: vec![[0., 0., 0.], [1., 0., 0.], [0., 1., 0.], [1., 1., 0.]],
            normals: vec![[0., 0., 1.]; 4],
            uv0: Some(vec![[0., 0.], [1., 0.], [0., 1.], [1., 1.]]),
            indices: vec![0, 1, 2, 1, 3, 2],
            preview_colors: vec![],
            material_slots: vec![],
            triangle_material: vec![],
            skin: None,
            source_vertex_count: 4,
        }
    }
    #[test]
    fn missing_channels_do_not_shift_or_borrow_from_other_instances() {
        let mut sets = UvSets::default();
        let uv = square().uv0.unwrap();
        assert!(sets.accepts(0, 4));
        sets.record(0, 4, uv.iter().copied());
        sets.advance(4);
        assert!(sets.accepts(2, 4));
        sets.record(2, 4, uv.iter().map(|p| [p[0] + 2., p[1]]));
        sets.advance(4);
        assert!(!sets.accepts(4, 4));
        assert!(!sets.accepts(3, MAX_VERTICES));
        let review = sets.inspect(&[square(), square(), square()]);
        assert!(review.skipped);
        assert_eq!(review.maps.len(), 2);
        let summary = review
            .maps
            .iter()
            .map(|(i, r)| (*i, r.stats.faces, r.stats.mapped, r.stats.tiled))
            .collect::<Vec<_>>();
        assert_eq!(summary, [(0, 6, 2, 0), (2, 6, 2, 2)]);
    }
    #[test]
    fn shared_diagonal_and_split_boundaries() {
        let r = inspect(&[square(), square()]);
        assert_eq!(
            (r.stats.faces, r.stats.mapped, r.stats.boundary_edges),
            (4, 4, 8)
        );
        assert_eq!(r.stats.shared_by_many, 0);
        assert!(r.atlas.unwrap().pixels().any(|p| *p == NORMAL));
        assert!(r.issues.is_none());
    }
    #[test]
    fn out_of_tile_and_collapsed_are_separate_from_missing() {
        let mut m = square();
        m.uv0.as_mut().unwrap()[3] = [2., -1.];
        let mut absent = square();
        absent.uv0 = None;
        let r = inspect(&[m, absent]);
        assert_eq!(
            (r.stats.mapped, r.stats.collapsed, r.stats.tiled),
            (2, 1, 1)
        );
        let flags = r.issues.unwrap();
        assert!(flags.pixels().any(|p| *p == COLLAPSED));
        assert!(!flags.pixels().any(|p| *p == NORMAL));
        assert!(r.atlas.unwrap().pixels().any(|p| *p == NORMAL));
    }
    #[test]
    fn invalid_indices_nonfinite_coordinates_and_missing_normals_are_reported() {
        let mut m = square();
        m.indices.extend([1, 2, 3, 0, 0, 2, 999, 2, 0]);
        m.normals.clear();
        m.uv0.as_mut().unwrap()[1] = [f32::NAN, 0.];
        let r = inspect(&[m]);
        assert_eq!(
            (
                r.stats.invalid_geometry,
                r.stats.flat_faces,
                r.stats.missing_normals
            ),
            (1, 1, 4)
        );
        assert_eq!((r.stats.shared_by_many, r.stats.mapped), (1, 1));
    }
    #[test]
    fn extreme_coordinates_and_work_limits() {
        let mut m = square();
        m.uv0.as_mut().unwrap()[1] = [f32::MAX, -f32::MAX];
        let r = inspect(&[m]);
        assert_eq!(r.stats.tiled, 2);
        let mut m = square();
        m.indices = vec![0; (MAX_FACES + 1) * 3];
        let r = inspect(&[m]);
        assert!(r.stats.partial && r.atlas.is_none());
    }
}
