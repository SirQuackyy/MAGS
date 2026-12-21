//! Format-independent scene model plus glTF/GLB and FBX loaders.
//!
//! Conventions for everything downstream (audit, animation, rendering):
//! **meters, right-handed, +Y up, +Z forward** (the glTF convention; Unity's
//! FBX importer maps this to Unity's left-handed +Z-forward space).

use std::collections::HashMap;
use std::io::Cursor;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{anyhow, bail, Context, Result};
use glam::{Mat4, Quat, Vec3};

static NEXT_SCENE_ID: AtomicU64 = AtomicU64::new(1);

/// Which file format a [`Scene`] was loaded from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SourceFormat {
    Gltf,
    Glb,
    Fbx,
}

/// Translation / rotation / scale.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Transform {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl Default for Transform {
    fn default() -> Self {
        Self { translation: Vec3::ZERO, rotation: Quat::IDENTITY, scale: Vec3::ONE }
    }
}

impl Transform {
    /// Local-to-parent matrix.
    pub fn matrix(&self) -> Mat4 {
        Mat4::from_scale_rotation_translation(self.scale, self.rotation, self.translation)
    }
}

/// A node in the scene hierarchy.
#[derive(Debug, Clone)]
pub struct Node {
    pub name: String,
    pub parent: Option<usize>,
    pub children: Vec<usize>,
    /// Rest/bind local transform.
    pub local: Transform,
    /// True when the node is referenced as a skin joint or is an FBX bone.
    pub is_joint: bool,
    /// True for synthetic roots (the FBX scene root) that are not authored nodes.
    pub is_synthetic_root: bool,
}

/// Linear-blend skinning data for a [`Mesh`]. Vertex `i` is influenced by
/// `joints[joint_indices[i][k]]` with weight `weights[i][k]`.
#[derive(Debug, Clone)]
pub struct Skin {
    /// Node indices of the joints.
    pub joints: Vec<usize>,
    /// Mesh-node space → joint space, one per joint.
    pub inverse_bind: Vec<Mat4>,
    pub joint_indices: Vec<[u16; 4]>,
    pub weights: Vec<[f32; 4]>,
}

/// Triangle mesh (already triangulated, one vertex per index corner or shared).
#[derive(Debug, Clone)]
pub struct Mesh {
    pub name: String,
    /// Node the mesh hangs from (its world matrix positions unskinned meshes).
    pub node: usize,
    /// Positions in the mesh node's local space (meters).
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    pub uv0: Option<Vec<[f32; 2]>>,
    /// Linear glTF COLOR_0 multiplied by the material base color. Missing
    /// entries use white for textured primitives, otherwise the slot palette.
    pub preview_colors: Vec<Option<[f32; 3]>>,
    pub indices: Vec<u32>,
    /// Material name per triangle-range slot (see `triangle_material`).
    pub material_slots: Vec<String>,
    /// Slot index (into `material_slots`) per triangle.
    pub triangle_material: Vec<u16>,
    pub skin: Option<Skin>,
    /// Authored control-point / unique vertex count (what DCC tools report).
    pub source_vertex_count: usize,
}

impl Mesh {
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }
}

/// Texture metadata (decoded from the image header only).
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TextureInfo {
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// Where the texture lives (`embedded` or a path).
    pub source: String,
}

/// Animated property.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChannelProperty {
    Translation,
    Rotation,
    Scale,
}

/// Keyframe interpolation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interpolation {
    Step,
    Linear,
    /// glTF cubic spline: `values` holds `[in_tangent, value, out_tangent]` per key.
    CubicSpline,
}

/// One animated property of one node. Times are seconds from clip start.
#[derive(Debug, Clone)]
pub struct Channel {
    pub node: usize,
    pub property: ChannelProperty,
    pub interpolation: Interpolation,
    pub times: Vec<f32>,
    /// xyz for translation/scale (w ignored), xyzw for rotation.
    pub values: Vec<[f32; 4]>,
}

/// An animation clip (glTF animation / FBX anim stack).
#[derive(Debug, Clone)]
pub struct Clip {
    pub name: String,
    pub duration_s: f32,
    pub channels: Vec<Channel>,
    /// Authored frame rate when known (FBX), otherwise estimated from keys.
    pub fps: Option<f32>,
}

/// Loaded scene.
#[derive(Debug, Clone)]
pub struct Scene {
    /// Process-unique identity (used by renderers for caching).
    pub id: u64,
    pub path: PathBuf,
    pub source_format: SourceFormat,
    /// Authored unit expressed in meters (FBX: 0.01 for centimeter files). The
    /// loaded geometry is already converted to meters.
    pub unit_scale_to_m: f32,
    pub nodes: Vec<Node>,
    /// Node indices ordered parents-before-children.
    pub order: Vec<usize>,
    pub meshes: Vec<Mesh>,
    pub materials: Vec<String>,
    pub textures: Vec<TextureInfo>,
    pub(crate) maps: Vec<crate::base_maps::Surface>,
    requested_maps: usize,
    pub clips: Vec<Clip>,
}

impl Scene {
    /// Assemble a scene and compute derived data (children, topological order).
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        path: PathBuf,
        source_format: SourceFormat,
        unit_scale_to_m: f32,
        mut nodes: Vec<Node>,
        meshes: Vec<Mesh>,
        materials: Vec<String>,
        textures: Vec<TextureInfo>,
        clips: Vec<Clip>,
    ) -> Self {
        for n in nodes.iter_mut() {
            n.children.clear();
        }
        for i in 0..nodes.len() {
            if let Some(p) = nodes[i].parent {
                if p < nodes.len() && p != i {
                    nodes[p].children.push(i);
                } else {
                    nodes[i].parent = None;
                }
            }
        }
        let order = topo_order(&nodes);
        Self {
            id: NEXT_SCENE_ID.fetch_add(1, Ordering::Relaxed),
            path,
            source_format,
            unit_scale_to_m,
            nodes,
            order,
            meshes,
            materials,
            textures,
            maps: Vec::new(),
            requested_maps: 0,
            clips,
        }
    }

    /// Number of primitive instances with a decoded and requested base-color map.
    pub fn preview_maps(&self) -> (usize, usize) {
        (self.maps.len(), self.requested_maps)
    }

    /// Imported primitives whose embedded map can discard pixels in the preview.
    pub fn preview_cutouts(&self) -> usize {
        self.maps.iter().filter(|m| m.cutoff > 0.).count()
    }

    /// Embedded base maps composited after opaque geometry, in approximate depth order.
    pub fn preview_blends(&self) -> usize {
        self.maps.iter().filter(|m| m.blend).count()
    }

    /// Active preview samplers, counted per textured primitive. Does not infer
    /// Unity importer settings from the source model.
    pub fn preview_sampling(&self) -> String {
        let count = self.maps.len();
        if count == 0 {
            return "No embedded base map in this preview".into();
        }
        let point = self.maps.iter().filter(|map|map.nearest).count();
        let distant = self.maps.iter().filter(|map|map.min.nearest).count();
        let mipped = self.maps.iter().filter(|map|!map.mips.is_empty()).count();
        let blend = self.maps.iter().filter(|map|!map.mips.is_empty() && map.min.blend_levels).count();
        let filter = |n| if n==0 { "linear" } else if n==count { "nearest" } else { "mixed" };
        format!("Preview sampling · Close {} · Distant {} · Mipmaps {mipped}/{count} · Blended levels {blend}",
            filter(point),filter(distant))
    }

    pub fn preview_materials(&self) -> &'static str {
        match self.preview_maps() {
            (0, 0) => "Solid colors",
            (0, _) => "Base maps unavailable · Solid colors",
            (n, m) if n == m && self.preview_blends() > 0 => "Base color · Approximate transparency",
            (n, m) if n == m && self.preview_cutouts() > 0 => "Base color and cutout textures",
            (n, m) if n == m => "Base color textures",
            _ => "Some base maps unavailable",
        }
    }

    /// Depth of a node (roots = 0).
    pub fn depth(&self, node: usize) -> usize {
        let mut d = 0;
        let mut cur = self.nodes[node].parent;
        while let Some(p) = cur {
            d += 1;
            cur = self.nodes[p].parent;
            if d > self.nodes.len() {
                break;
            }
        }
        d
    }

    /// Unique joint node indices across all skins (plus FBX bones).
    pub fn joint_nodes(&self) -> Vec<usize> {
        let mut v: Vec<usize> = self
            .nodes
            .iter()
            .enumerate()
            .filter(|(_, n)| n.is_joint)
            .map(|(i, _)| i)
            .collect();
        v.sort_unstable();
        v
    }

    /// Total triangle count.
    pub fn triangle_count(&self) -> usize {
        self.meshes.iter().map(Mesh::triangle_count).sum()
    }

    /// Unique authored slot names in first-use order, as counted by the audit.
    pub fn material_slot_names(&self) -> Vec<&str> {
        let mut seen = std::collections::HashSet::new();
        self.meshes.iter()
            .flat_map(|mesh| mesh.material_slots.iter().map(String::as_str))
            .filter(|name| seen.insert(*name))
            .collect()
    }

    /// Node whose translation drives root motion for `clip`: the shallowest
    /// node with a translation channel (ties → first joint).
    pub fn root_motion_node(&self, clip: usize) -> Option<usize> {
        let clip = self.clips.get(clip)?;
        clip.channels
            .iter()
            .filter(|c| c.property == ChannelProperty::Translation)
            .map(|c| c.node)
            .min_by_key(|&n| (self.depth(n), !self.nodes[n].is_joint as u8, n))
    }
}

fn topo_order(nodes: &[Node]) -> Vec<usize> {
    let mut order = Vec::with_capacity(nodes.len());
    let mut visited = vec![false; nodes.len()];
    let mut stack: Vec<usize> =
        (0..nodes.len()).filter(|&i| nodes[i].parent.is_none()).rev().collect();
    while let Some(i) = stack.pop() {
        if visited[i] {
            continue;
        }
        visited[i] = true;
        order.push(i);
        for &c in nodes[i].children.iter().rev() {
            if !visited[c] {
                stack.push(c);
            }
        }
    }
    // Cycles (malformed files): append anything unvisited.
    for (i, v) in visited.iter().enumerate() {
        if !v {
            order.push(i);
        }
    }
    order
}

/// Load `.glb`, `.gltf` or `.fbx`.
pub fn load_scene(path: &Path) -> Result<Scene> {
    load_scene_inner(path, false)
}

/// Load a model already materialized with its verified sibling resources.
pub fn load_reviewed_scene(path: &Path) -> Result<Scene> {
    load_scene_inner(path, true)
}

fn load_scene_inner(path: &Path, linked_maps: bool) -> Result<Scene> {
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();
    match ext.as_str() {
        "gltf" | "glb" => load_gltf(path, None, linked_maps).with_context(|| format!("loading glTF {}", path.display())),
        "fbx" => load_fbx(path).with_context(|| format!("loading FBX {}", path.display())),
        other => bail!("unsupported mesh format '.{other}' (expected .glb, .gltf or .fbx)"),
    }
}

// ---------------------------------------------------------------------------
// glTF
// ---------------------------------------------------------------------------

pub(crate) fn load_gltf(path: &Path, mut review: Option<&mut crate::topology::UvSets>, linked_maps: bool) -> Result<Scene> {
    let gltf::Gltf { document, blob } = gltf::Gltf::open(path)?;
    let base = path.parent();
    let format = if blob.is_some() { SourceFormat::Glb } else { SourceFormat::Gltf };
    let buffers = gltf::import_buffers(&document, base, blob)?;
    let get = |b: gltf::Buffer| buffers.get(b.index()).map(|d| d.0.as_slice());

    // Nodes
    let mut nodes: Vec<Node> = document
        .nodes()
        .map(|n| {
            let (t, r, s) = n.transform().decomposed();
            Node {
                name: n.name().map(str::to_owned).unwrap_or_else(|| format!("node_{}", n.index())),
                parent: None,
                children: Vec::new(),
                local: Transform {
                    translation: Vec3::from(t),
                    rotation: Quat::from_array(r).normalize(),
                    scale: Vec3::from(s),
                },
                is_joint: false,
                is_synthetic_root: false,
            }
        })
        .collect();
    for n in document.nodes() {
        for c in n.children() {
            nodes[c.index()].parent = Some(n.index());
        }
    }
    for skin in document.skins() {
        for j in skin.joints() {
            nodes[j.index()].is_joint = true;
        }
    }

    // Materials
    let materials: Vec<String> = document
        .materials()
        .map(|m| m.name().map(str::to_owned).unwrap_or_else(|| format!("material_{}", m.index().unwrap_or(0))))
        .collect();

    let mut maps = crate::base_maps::Decoder::default();
    if linked_maps {
        maps.verified_folder = base.map(Path::to_path_buf);
    }
    let mut first = 0;
    // Meshes (one Mesh per glTF mesh instance node; primitives merged)
    let mut meshes = Vec::new();
    for node in document.nodes() {
        let Some(gmesh) = node.mesh() else { continue };
        let skin = node.skin();
        let mut positions: Vec<[f32; 3]> = Vec::new();
        let mut normals: Vec<[f32; 3]> = Vec::new();
        let mut uv0: Vec<[f32; 2]> = Vec::new();
        let mut all_have_uv = true;
        let mut preview_colors = Vec::new();
        let mut indices: Vec<u32> = Vec::new();
        let mut slots: Vec<String> = Vec::new();
        let mut tri_mat: Vec<u16> = Vec::new();
        let mut joints_v: Vec<[u16; 4]> = Vec::new();
        let mut weights_v: Vec<[f32; 4]> = Vec::new();
        for prim in gmesh.primitives() {
            if prim.mode() != gltf::mesh::Mode::Triangles {
                continue;
            }
            let reader = prim.reader(&get);
            let Some(pos) = reader.read_positions() else { continue };
            let base_v = positions.len() as u32;
            let p: Vec<[f32; 3]> = pos.collect();
            let count = p.len();
            positions.extend_from_slice(&p);
            let factor = prim.material().pbr_metallic_roughness().base_color_factor();
            let factor = [factor[0], factor[1], factor[2]];
            if let Some(colors) = reader.read_colors(0) {
                preview_colors.resize(base_v as usize, None);
                let start = preview_colors.len();
                for c in colors.into_rgb_f32().take(count + 1) {
                    preview_colors.push(Some(std::array::from_fn(|k| c[k] * factor[k])));
                }
                anyhow::ensure!(preview_colors.len() - start == count, "COLOR_0 count differs from POSITION");
            } else if factor != [1.0; 3] || prim.material().pbr_metallic_roughness().base_color_texture().is_some() {
                preview_colors.resize(base_v as usize, None);
                preview_colors.resize(positions.len(), Some(factor));
            }
            match reader.read_normals() {
                Some(n) => normals.extend(n),
                None => normals.extend(std::iter::repeat_n([0.0, 0.0, 0.0], count)),
            }
            if let Some(sets) = review.as_deref_mut() {
                if let Some(materials) = sets.materials.as_mut() {
                    materials.record(prim.material(), &buffers);
                }
                // Capture in the same primitive and instance order as the decoded positions.
                // Never replace UV0 in the scene used for rendering, export or budget checks.
                for (semantic, accessor) in prim.attributes() {
                    if let gltf::Semantic::TexCoords(set) = semantic {
                        if sets.accepts(set, count) && accessor.count() == count {
                            if let Some(values) = reader.read_tex_coords(set) {
                                sets.record(set, count, values.into_f32());
                            }
                        }
                    }
                }
                sets.advance(count);
            }
            match reader.read_tex_coords(0) {
                Some(t) => uv0.extend(t.into_f32()),
                None => {
                    all_have_uv = false;
                    uv0.extend(std::iter::repeat_n([0.0, 0.0], count));
                }
            }
            if skin.is_some() {
                match (reader.read_joints(0), reader.read_weights(0)) {
                    (Some(j), Some(w)) => {
                        joints_v.extend(j.into_u16());
                        weights_v.extend(w.into_f32());
                    }
                    _ => {
                        joints_v.extend(std::iter::repeat_n([0u16; 4], count));
                        weights_v.extend(std::iter::repeat_n([0.0f32; 4], count));
                    }
                }
            }
            let prim_idx: Vec<u32> = match reader.read_indices() {
                Some(ix) => ix.into_u32().map(|i| i + base_v).collect(),
                None => (0..count as u32).map(|i| i + base_v).collect(),
            };
            let mat_name = prim
                .material()
                .index()
                .and_then(|i| materials.get(i).cloned())
                .unwrap_or_else(|| "Default".to_string());
            let slot = match slots.iter().position(|s| *s == mat_name) {
                Some(s) => s,
                None => {
                    slots.push(mat_name);
                    slots.len() - 1
                }
            } as u16;
            let tris = prim_idx.len() / 3;
            if format == SourceFormat::Glb || linked_maps {
                maps.add(&prim, &buffers, base_v as usize, count, first..first + tris * 3);
            }
            first += tris * 3;
            indices.extend_from_slice(&prim_idx[..tris * 3]);
            tri_mat.extend(std::iter::repeat_n(slot, tris));
        }
        if positions.is_empty() {
            continue;
        }
        fill_missing_normals(&positions, &indices, &mut normals);
        let skin_data = skin.map(|s| {
            let joints: Vec<usize> = s.joints().map(|j| j.index()).collect();
            let ibm: Vec<Mat4> = s
                .reader(&get)
                .read_inverse_bind_matrices()
                .map(|it| it.map(|m| Mat4::from_cols_array_2d(&m)).collect())
                .unwrap_or_else(|| vec![Mat4::IDENTITY; joints.len()]);
            Skin { joints, inverse_bind: ibm, joint_indices: joints_v.clone(), weights: weights_v.clone() }
        });
        let count = positions.len();
        meshes.push(Mesh {
            name: gmesh
                .name()
                .or(node.name())
                .map(str::to_owned)
                .unwrap_or_else(|| format!("mesh_{}", gmesh.index())),
            node: node.index(),
            positions,
            normals,
            preview_colors,
            uv0: if all_have_uv { Some(uv0) } else { None },
            indices,
            material_slots: slots,
            triangle_material: tri_mat,
            skin: skin_data,
            source_vertex_count: count,
        });
    }

    // Textures (headers only)
    let mut textures = Vec::new();
    for img in document.images() {
        let name = img.name().map(str::to_owned).unwrap_or_else(|| format!("image_{}", img.index()));
        let (dims, source) = match img.source() {
            gltf::image::Source::View { view, .. } => {
                let data = get(view.buffer()).and_then(|b| b.get(view.offset()..view.offset() + view.length()));
                (data.and_then(image_dims_from_bytes), "embedded".to_string())
            }
            gltf::image::Source::Uri { uri, .. } => {
                if let Some(rest) = uri.strip_prefix("data:") {
                    let bytes = rest.split_once(";base64,").and_then(|(_, b64)| decode_base64(b64));
                    (bytes.as_deref().and_then(image_dims_from_bytes), "embedded".to_string())
                } else {
                    let p = base.map(|b| b.join(percent_decode(uri))).unwrap_or_else(|| PathBuf::from(uri));
                    (image_dims_from_file(&p), p.display().to_string())
                }
            }
        };
        let (width, height) = dims.unwrap_or((0, 0));
        textures.push(TextureInfo { name, width, height, source });
    }

    // Animations
    let mut clips = Vec::new();
    for anim in document.animations() {
        let mut channels = Vec::new();
        let mut duration = 0.0f32;
        for ch in anim.channels() {
            let reader = ch.reader(&get);
            let (Some(inputs), Some(outputs)) = (reader.read_inputs(), reader.read_outputs()) else { continue };
            let times: Vec<f32> = inputs.collect();
            let property;
            let values: Vec<[f32; 4]> = match outputs {
                gltf::animation::util::ReadOutputs::Translations(it) => {
                    property = ChannelProperty::Translation;
                    it.map(|v| [v[0], v[1], v[2], 0.0]).collect()
                }
                gltf::animation::util::ReadOutputs::Scales(it) => {
                    property = ChannelProperty::Scale;
                    it.map(|v| [v[0], v[1], v[2], 0.0]).collect()
                }
                gltf::animation::util::ReadOutputs::Rotations(it) => {
                    property = ChannelProperty::Rotation;
                    it.into_f32().collect()
                }
                gltf::animation::util::ReadOutputs::MorphTargetWeights(_) => continue,
            };
            let interpolation = match ch.sampler().interpolation() {
                gltf::animation::Interpolation::Step => Interpolation::Step,
                gltf::animation::Interpolation::Linear => Interpolation::Linear,
                gltf::animation::Interpolation::CubicSpline => Interpolation::CubicSpline,
            };
            if let Some(&last) = times.last() {
                duration = duration.max(last);
            }
            channels.push(Channel { node: ch.target().node().index(), property, interpolation, times, values });
        }
        // glTF times may not start at 0; normalize to clip start.
        let start = channels
            .iter()
            .filter_map(|c| c.times.first().copied())
            .fold(f32::INFINITY, f32::min);
        if start.is_finite() && start > 0.0 {
            for c in channels.iter_mut() {
                for t in c.times.iter_mut() {
                    *t -= start;
                }
            }
            duration -= start;
        }
        let fps = estimate_fps(&channels);
        clips.push(Clip {
            name: anim.name().map(str::to_owned).unwrap_or_else(|| format!("clip_{}", anim.index())),
            duration_s: duration.max(0.0),
            channels,
            fps,
        });
    }

    let mut scene = Scene::new(path.to_path_buf(), format, 1.0, nodes, meshes, materials, textures, clips);
    scene.maps = maps.maps;
    scene.requested_maps = maps.requested;
    Ok(scene)
}

/// Estimate frames-per-second from the median key spacing of the densest channel.
pub(crate) fn estimate_fps(channels: &[Channel]) -> Option<f32> {
    let ch = channels.iter().max_by_key(|c| c.times.len())?;
    if ch.times.len() < 3 {
        return None;
    }
    let mut d: Vec<f32> = ch.times.windows(2).map(|w| w[1] - w[0]).filter(|d| *d > 1e-5).collect();
    if d.is_empty() {
        return None;
    }
    d.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let med = d[d.len() / 2];
    Some((1.0 / med * 100.0).round() / 100.0)
}

fn fill_missing_normals(positions: &[[f32; 3]], indices: &[u32], normals: &mut Vec<[f32; 3]>) {
    if normals.len() != positions.len() {
        normals.resize(positions.len(), [0.0; 3]);
    }
    let missing: Vec<bool> = normals.iter().map(|n| n.iter().all(|c| *c == 0.0)).collect();
    if !missing.iter().any(|m| *m) {
        return;
    }
    let mut acc = vec![Vec3::ZERO; positions.len()];
    for t in indices.as_chunks::<3>().0 {
        let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
        if a >= positions.len() || b >= positions.len() || c >= positions.len() {
            continue;
        }
        let (pa, pb, pc) = (Vec3::from(positions[a]), Vec3::from(positions[b]), Vec3::from(positions[c]));
        let n = (pb - pa).cross(pc - pa);
        acc[a] += n;
        acc[b] += n;
        acc[c] += n;
    }
    for (i, m) in missing.iter().enumerate() {
        if *m {
            normals[i] = acc[i].normalize_or_zero().to_array();
        }
    }
}

fn image_dims_from_bytes(bytes: &[u8]) -> Option<(u32, u32)> {
    image::ImageReader::new(Cursor::new(bytes)).with_guessed_format().ok()?.into_dimensions().ok()
}

fn image_dims_from_file(path: &Path) -> Option<(u32, u32)> {
    image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.into_dimensions().ok()
}

pub(super) fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(v) = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|digits| u8::from_str_radix(digits, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Minimal standard base64 decoder (avoids an extra dependency).
fn decode_base64(s: &str) -> Option<Vec<u8>> {
    fn val(c: u8) -> Option<u32> {
        Some(match c {
            b'A'..=b'Z' => (c - b'A') as u32,
            b'a'..=b'z' => (c - b'a' + 26) as u32,
            b'0'..=b'9' => (c - b'0' + 52) as u32,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            _ => return None,
        })
    }
    let mut out = Vec::with_capacity(s.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0;
    for &c in s.as_bytes() {
        if c == b'=' || c.is_ascii_whitespace() {
            continue;
        }
        buf = (buf << 6) | val(c)?;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    Some(out)
}

// ---------------------------------------------------------------------------
// FBX (ufbx)
// ---------------------------------------------------------------------------

fn uv3(v: ufbx::Vec3) -> Vec3 {
    Vec3::new(v.x as f32, v.y as f32, v.z as f32)
}

fn uq(q: ufbx::Quat) -> Quat {
    Quat::from_xyzw(q.x as f32, q.y as f32, q.z as f32, q.w as f32).normalize()
}

fn umat(m: &ufbx::Matrix) -> Mat4 {
    Mat4::from_cols_array(&[
        m.m00 as f32, m.m10 as f32, m.m20 as f32, 0.0, //
        m.m01 as f32, m.m11 as f32, m.m21 as f32, 0.0, //
        m.m02 as f32, m.m12 as f32, m.m22 as f32, 0.0, //
        m.m03 as f32, m.m13 as f32, m.m23 as f32, 1.0,
    ])
}

fn load_fbx(path: &Path) -> Result<Scene> {
    let path_str = path.to_str().ok_or_else(|| anyhow!("non UTF-8 path"))?;
    let opts = ufbx::LoadOpts {
        target_axes: ufbx::CoordinateAxes::right_handed_y_up(),
        target_unit_meters: 1.0,
        space_conversion: ufbx::SpaceConversion::ModifyGeometry,
        generate_missing_normals: true,
        ignore_missing_external_files: true,
        load_external_files: false,
        ..Default::default()
    };
    let fbx = ufbx::load_file(path_str, opts).map_err(|e| anyhow!("ufbx: {}", e.description))?;
    let unit_scale = if fbx.settings.original_unit_meters > 0.0 {
        fbx.settings.original_unit_meters as f32
    } else {
        1.0
    };

    // Nodes: index = typed_id
    let mut nodes: Vec<Node> = Vec::with_capacity(fbx.nodes.len());
    for n in fbx.nodes.iter() {
        let lt = &n.local_transform;
        nodes.push(Node {
            name: if n.is_root { "RootNode".to_string() } else { n.element.name.to_string() },
            parent: n.parent.as_ref().map(|p| p.element.typed_id as usize),
            children: Vec::new(),
            local: Transform { translation: uv3(lt.translation), rotation: uq(lt.rotation), scale: uv3(lt.scale) },
            is_joint: n.bone.is_some(),
            is_synthetic_root: n.is_root,
        });
    }

    let materials: Vec<String> = fbx.materials.iter().map(|m| m.element.name.to_string()).collect();

    // Meshes: one per instancing node.
    let mut meshes = Vec::new();
    for node in fbx.nodes.iter() {
        let Some(mesh) = node.mesh.as_ref() else { continue };
        let node_idx = node.element.typed_id as usize;
        let geo_to_node = umat(&node.geometry_to_node);
        let normal_m = geo_to_node.inverse().transpose();
        let mut positions = Vec::new();
        let mut normals = Vec::new();
        let has_uv = mesh.vertex_uv.exists;
        let mut uv0 = Vec::new();
        let mut indices = Vec::new();
        let mut tri_mat = Vec::new();
        let mut corner_vertex: Vec<u32> = Vec::new();
        let mut tri_buf = vec![0u32; mesh.max_face_triangles * 3];
        for (fi, face) in mesh.faces.iter().enumerate() {
            let ntri = mesh.triangulate_face(&mut tri_buf, *face) as usize;
            let mat = mesh.face_material.get(fi).copied().unwrap_or(0) as u16;
            for &ix in &tri_buf[..ntri * 3] {
                let ix = ix as usize;
                let p = geo_to_node.transform_point3(uv3(mesh.vertex_position[ix]));
                positions.push(p.to_array());
                let nrm = if mesh.vertex_normal.exists {
                    normal_m.transform_vector3(uv3(mesh.vertex_normal[ix])).normalize_or_zero()
                } else {
                    Vec3::ZERO
                };
                normals.push(nrm.to_array());
                if has_uv {
                    let uv = mesh.vertex_uv[ix];
                    uv0.push([uv.x as f32, uv.y as f32]);
                }
                indices.push(indices.len() as u32);
                corner_vertex.push(mesh.vertex_indices.get(ix).copied().unwrap_or(0));
            }
            tri_mat.extend(std::iter::repeat_n(mat, ntri));
        }
        if positions.is_empty() {
            continue;
        }
        fill_missing_normals(&positions, &indices, &mut normals);
        let mut slots: Vec<String> = mesh.materials.iter().map(|m| m.element.name.to_string()).collect();
        if slots.is_empty() {
            slots.push("Default".to_string());
        }
        for m in tri_mat.iter_mut() {
            if *m as usize >= slots.len() {
                *m = 0;
            }
        }

        let skin = mesh.skin_deformers.first().map(|sd| {
            let mut joints = Vec::new();
            let mut ibm = Vec::new();
            let mut cluster_to_joint: Vec<Option<u16>> = Vec::new();
            for cl in sd.clusters.iter() {
                match cl.bone_node.as_ref() {
                    Some(b) => {
                        cluster_to_joint.push(Some(joints.len() as u16));
                        joints.push(b.element.typed_id as usize);
                        // geometry → bone, re-expressed for our node-space vertices.
                        ibm.push(umat(&cl.geometry_to_bone) * geo_to_node.inverse());
                    }
                    None => cluster_to_joint.push(None),
                }
            }
            let mut ji = Vec::with_capacity(corner_vertex.len());
            let mut wv = Vec::with_capacity(corner_vertex.len());
            for &v in &corner_vertex {
                let mut infl: Vec<(u16, f32)> = Vec::new();
                if let Some(sv) = sd.vertices.get(v as usize) {
                    for k in 0..sv.num_weights {
                        if let Some(w) = sd.weights.get((sv.weight_begin + k) as usize) {
                            if let Some(Some(j)) = cluster_to_joint.get(w.cluster_index as usize) {
                                infl.push((*j, w.weight as f32));
                            }
                        }
                    }
                }
                infl.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
                infl.truncate(4);
                let sum: f32 = infl.iter().map(|x| x.1).sum();
                let mut j4 = [0u16; 4];
                let mut w4 = [0f32; 4];
                for (k, (j, w)) in infl.iter().enumerate() {
                    j4[k] = *j;
                    w4[k] = if sum > 0.0 { w / sum } else { 0.0 };
                }
                ji.push(j4);
                wv.push(w4);
            }
            Skin { joints, inverse_bind: ibm, joint_indices: ji, weights: wv }
        });
        if let Some(s) = &skin {
            for &j in &s.joints {
                if let Some(n) = nodes.get_mut(j) {
                    n.is_joint = true;
                }
            }
        }
        meshes.push(Mesh {
            name: if mesh.element.name.is_empty() { node.element.name.to_string() } else { mesh.element.name.to_string() },
            node: node_idx,
            positions,
            normals,
            preview_colors: Vec::new(),
            uv0: if has_uv { Some(uv0) } else { None },
            indices,
            material_slots: slots,
            triangle_material: tri_mat,
            skin,
            source_vertex_count: mesh.num_vertices,
        });
    }

    // Textures: header-only, embedded content or file on disk.
    let mut textures = Vec::new();
    let base = path.parent();
    for tex in fbx.textures.iter() {
        if tex.type_ != ufbx::TextureType::File {
            continue;
        }
        let name = tex.element.name.to_string();
        let (dims, source) = if !tex.content.is_empty() {
            (image_dims_from_bytes(&tex.content), "embedded".to_string())
        } else {
            let candidates = [
                PathBuf::from(tex.absolute_filename.to_string()),
                base.map(|b| b.join(tex.relative_filename.to_string())).unwrap_or_default(),
                base.map(|b| b.join(Path::new(&tex.filename.to_string()).file_name().unwrap_or_default()))
                    .unwrap_or_default(),
            ];
            let found = candidates.iter().find(|p| !p.as_os_str().is_empty() && p.is_file());
            match found {
                Some(p) => (image_dims_from_file(p), p.display().to_string()),
                None => (None, tex.filename.to_string()),
            }
        };
        let (width, height) = dims.unwrap_or((0, 0));
        textures.push(TextureInfo { name, width, height, source });
    }

    // Animations: bake every anim stack to TRS keys per node.
    let mut clips = Vec::new();
    let fps = if fbx.settings.frames_per_second > 0.0 { Some(fbx.settings.frames_per_second as f32) } else { None };
    let typed_to_node: HashMap<u32, usize> = fbx.nodes.iter().map(|n| (n.element.typed_id, n.element.typed_id as usize)).collect();
    for stack in fbx.anim_stacks.iter() {
        let bake_opts = ufbx::BakeOpts { trim_start_time: true, ..Default::default() };
        let baked = match ufbx::bake_anim(&fbx, &stack.anim, bake_opts) {
            Ok(b) => b,
            Err(e) => {
                tracing::warn!("ufbx bake failed for stack {}: {}", stack.element.name, e.description);
                continue;
            }
        };
        let mut channels = Vec::new();
        for bn in baked.nodes.iter() {
            let Some(&node) = typed_to_node.get(&bn.typed_id) else { continue };
            if !bn.constant_translation || bn.translation_keys.len() > 1 {
                channels.push(Channel {
                    node,
                    property: ChannelProperty::Translation,
                    interpolation: Interpolation::Linear,
                    times: bn.translation_keys.iter().map(|k| k.time as f32).collect(),
                    values: bn.translation_keys.iter().map(|k| uv3(k.value).extend(0.0).to_array()).collect(),
                });
            }
            if !bn.constant_rotation || bn.rotation_keys.len() > 1 {
                channels.push(Channel {
                    node,
                    property: ChannelProperty::Rotation,
                    interpolation: Interpolation::Linear,
                    times: bn.rotation_keys.iter().map(|k| k.time as f32).collect(),
                    values: bn.rotation_keys.iter().map(|k| uq(k.value).to_array()).collect(),
                });
            }
            if !bn.constant_scale || bn.scale_keys.len() > 1 {
                channels.push(Channel {
                    node,
                    property: ChannelProperty::Scale,
                    interpolation: Interpolation::Linear,
                    times: bn.scale_keys.iter().map(|k| k.time as f32).collect(),
                    values: bn.scale_keys.iter().map(|k| uv3(k.value).extend(0.0).to_array()).collect(),
                });
            }
        }
        let duration = baked.playback_duration.max(0.0) as f32;
        let name = stack.element.name.to_string();
        clips.push(Clip {
            name: name.rsplit('|').next().unwrap_or(&name).to_string(),
            duration_s: duration,
            fps: fps.or_else(|| estimate_fps(&channels)),
            channels,
        });
    }

    Ok(Scene::new(path.to_path_buf(), SourceFormat::Fbx, unit_scale, nodes, meshes, materials, textures, clips))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_roundtrip() {
        assert_eq!(decode_base64("aGVsbG8=").unwrap(), b"hello");
        assert_eq!(decode_base64("AAEC").unwrap(), vec![0, 1, 2]);
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(percent_decode("my%20tex.png"), "my tex.png");
    }
}
