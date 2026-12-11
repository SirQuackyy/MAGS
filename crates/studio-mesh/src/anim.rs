//! Animation sampling, pose evaluation, CPU linear-blend skinning and loop-seam checks.

use glam::{Mat4, Quat, Vec3, Vec4};
use serde::Serialize;

use crate::scene::{Channel, ChannelProperty, Interpolation, Scene, Transform};

/// Evaluated pose: local transforms and world matrices per node.
#[derive(Debug, Clone)]
pub struct Pose {
    pub local: Vec<Transform>,
    pub world: Vec<Mat4>,
}

impl Pose {
    /// World-space position of a node's origin.
    pub fn node_position(&self, node: usize) -> Vec3 {
        self.world[node].w_axis.truncate()
    }
}

/// Rest pose (authored local transforms).
pub fn rest_pose(scene: &Scene) -> Pose {
    let local: Vec<Transform> = scene.nodes.iter().map(|n| n.local).collect();
    compose(scene, local)
}

/// Sample `clip` at time `t` (seconds, clamped to the clip range).
///
/// `root_motion = false` produces an *in-place* pose: the horizontal (XZ)
/// translation of the clip's root-motion node is pinned to its value at t = 0.
pub fn sample_pose(scene: &Scene, clip: Option<usize>, t: f32, root_motion: bool) -> Pose {
    let mut local: Vec<Transform> = scene.nodes.iter().map(|n| n.local).collect();
    if let Some(ci) = clip {
        if let Some(c) = scene.clips.get(ci) {
            let t = t.clamp(0.0, c.duration_s.max(0.0));
            for ch in &c.channels {
                if ch.node >= local.len() {
                    continue;
                }
                apply_channel(&mut local[ch.node], ch, t);
            }
            if !root_motion {
                if let Some(rn) = scene.root_motion_node(ci) {
                    if let Some(ch) = c
                        .channels
                        .iter()
                        .find(|ch| ch.node == rn && ch.property == ChannelProperty::Translation)
                    {
                        let v0 = sample_vec3(ch, 0.0);
                        local[rn].translation.x = v0.x;
                        local[rn].translation.z = v0.z;
                    }
                }
            }
        }
    }
    compose(scene, local)
}

fn compose(scene: &Scene, local: Vec<Transform>) -> Pose {
    let mut world = vec![Mat4::IDENTITY; scene.nodes.len()];
    for &i in &scene.order {
        let m = local[i].matrix();
        world[i] = match scene.nodes[i].parent {
            Some(p) => world[p] * m,
            None => m,
        };
    }
    Pose { local, world }
}

fn apply_channel(tr: &mut Transform, ch: &Channel, t: f32) {
    match ch.property {
        ChannelProperty::Translation => tr.translation = sample_vec3(ch, t),
        ChannelProperty::Scale => tr.scale = sample_vec3(ch, t),
        ChannelProperty::Rotation => tr.rotation = sample_quat(ch, t),
    }
}

/// Locate the key segment for time `t`: returns (k0, k1, alpha, dt).
fn segment(times: &[f32], t: f32) -> (usize, usize, f32, f32) {
    let n = times.len();
    if n == 0 {
        return (0, 0, 0.0, 0.0);
    }
    if n == 1 || t <= times[0] {
        return (0, 0, 0.0, 0.0);
    }
    if t >= times[n - 1] {
        return (n - 1, n - 1, 0.0, 0.0);
    }
    let k1 = times.partition_point(|&x| x <= t).min(n - 1);
    let k0 = k1 - 1;
    let dt = times[k1] - times[k0];
    let a = if dt > 0.0 { (t - times[k0]) / dt } else { 0.0 };
    (k0, k1, a, dt)
}

fn key_value(ch: &Channel, k: usize) -> Vec4 {
    let idx = if ch.interpolation == Interpolation::CubicSpline { k * 3 + 1 } else { k };
    Vec4::from(ch.values.get(idx).copied().unwrap_or([0.0, 0.0, 0.0, 1.0]))
}

fn hermite(ch: &Channel, k0: usize, k1: usize, a: f32, dt: f32) -> Vec4 {
    let v = |i: usize| Vec4::from(ch.values.get(i).copied().unwrap_or([0.0; 4]));
    let p0 = v(k0 * 3 + 1);
    let m0 = v(k0 * 3 + 2) * dt; // out-tangent of k0
    let p1 = v(k1 * 3 + 1);
    let m1 = v(k1 * 3) * dt; // in-tangent of k1
    let a2 = a * a;
    let a3 = a2 * a;
    p0 * (2.0 * a3 - 3.0 * a2 + 1.0) + m0 * (a3 - 2.0 * a2 + a) + p1 * (-2.0 * a3 + 3.0 * a2) + m1 * (a3 - a2)
}

/// Sample a translation/scale channel.
pub fn sample_vec3(ch: &Channel, t: f32) -> Vec3 {
    let (k0, k1, a, dt) = segment(&ch.times, t);
    let v = match ch.interpolation {
        _ if k0 == k1 => key_value(ch, k0),
        Interpolation::Step => key_value(ch, k0),
        Interpolation::Linear => key_value(ch, k0).lerp(key_value(ch, k1), a),
        Interpolation::CubicSpline => hermite(ch, k0, k1, a, dt),
    };
    v.truncate()
}

/// Sample a rotation channel (normalized quaternion).
pub fn sample_quat(ch: &Channel, t: f32) -> Quat {
    let (k0, k1, a, dt) = segment(&ch.times, t);
    let q = |v: Vec4| Quat::from_vec4(v).normalize();
    match ch.interpolation {
        _ if k0 == k1 => q(key_value(ch, k0)),
        Interpolation::Step => q(key_value(ch, k0)),
        Interpolation::Linear => q(key_value(ch, k0)).slerp(q(key_value(ch, k1)), a),
        Interpolation::CubicSpline => q(hermite(ch, k0, k1, a, dt)),
    }
}

/// World-space positions of mesh `mesh_idx` under `pose` (skinned if the mesh has a skin).
pub fn skin_positions(scene: &Scene, pose: &Pose, mesh_idx: usize) -> Vec<Vec3> {
    let mesh = &scene.meshes[mesh_idx];
    match &mesh.skin {
        Some(skin) if !skin.joints.is_empty() => {
            let mats: Vec<Mat4> = skin
                .joints
                .iter()
                .zip(skin.inverse_bind.iter().chain(std::iter::repeat(&Mat4::IDENTITY)))
                .map(|(&j, ibm)| pose.world.get(j).copied().unwrap_or(Mat4::IDENTITY) * *ibm)
                .collect();
            // glTF: skinned vertices are in world space via joints; the mesh node
            // transform is ignored. Unweighted vertices fall back to the node.
            let node_m = pose.world.get(mesh.node).copied().unwrap_or(Mat4::IDENTITY);
            mesh.positions
                .iter()
                .enumerate()
                .map(|(i, p)| {
                    let p = Vec3::from(*p);
                    let ji = skin.joint_indices.get(i).copied().unwrap_or([0; 4]);
                    let w = skin.weights.get(i).copied().unwrap_or([0.0; 4]);
                    let sum: f32 = w.iter().sum();
                    if sum <= 1e-6 {
                        return node_m.transform_point3(p);
                    }
                    let mut acc = Vec3::ZERO;
                    for k in 0..4 {
                        if w[k] > 0.0 {
                            if let Some(m) = mats.get(ji[k] as usize) {
                                acc += m.transform_point3(p) * (w[k] / sum);
                            }
                        }
                    }
                    acc
                })
                .collect()
        }
        _ => {
            let m = pose.world.get(mesh.node).copied().unwrap_or(Mat4::IDENTITY);
            mesh.positions.iter().map(|p| m.transform_point3(Vec3::from(*p))).collect()
        }
    }
}

/// Axis-aligned bounds of all meshes under `pose` (meters). `None` if the scene has no geometry.
pub fn pose_bounds(scene: &Scene, pose: &Pose) -> Option<(Vec3, Vec3)> {
    let mut min = Vec3::splat(f32::INFINITY);
    let mut max = Vec3::splat(f32::NEG_INFINITY);
    let mut any = false;
    for mi in 0..scene.meshes.len() {
        for p in skin_positions(scene, pose, mi) {
            min = min.min(p);
            max = max.max(p);
            any = true;
        }
    }
    if !any {
        // Skeleton-only file: use joint positions.
        for j in scene.joint_nodes() {
            let p = pose.node_position(j);
            min = min.min(p);
            max = max.max(p);
            any = true;
        }
    }
    any.then_some((min, max))
}

/// Difference between a clip's first and last pose (in place, i.e. root XZ pinned).
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct LoopSeamError {
    /// Largest joint/node world-position delta between t=0 and t=end (meters).
    pub position_m: f32,
    /// Largest local rotation delta between t=0 and t=end (degrees).
    pub rotation_deg: f32,
    /// Node with the largest delta.
    pub worst_node: Option<String>,
    /// Heuristic verdict: position < 1 cm and rotation < 2°.
    pub seamless: bool,
}

/// Compare the first and last frames of `clip`.
pub fn loop_seam_error(scene: &Scene, clip: usize) -> LoopSeamError {
    let Some(c) = scene.clips.get(clip) else { return LoopSeamError::default() };
    let a = sample_pose(scene, Some(clip), 0.0, false);
    let b = sample_pose(scene, Some(clip), c.duration_s, false);
    let mut animated: Vec<usize> = c.channels.iter().map(|ch| ch.node).collect();
    animated.sort_unstable();
    animated.dedup();
    let candidates: Vec<usize> = if scene.joint_nodes().is_empty() { animated } else { scene.joint_nodes() };
    let mut worst = (0.0f32, 0.0f32, None::<usize>);
    let mut worst_score = 0.0f32;
    for &n in &candidates {
        let dp = (a.node_position(n) - b.node_position(n)).length();
        let dq = a.local[n].rotation.angle_between(b.local[n].rotation).to_degrees();
        worst.0 = worst.0.max(dp);
        worst.1 = worst.1.max(dq);
        let score = dp / 0.01 + dq / 2.0;
        if score > worst_score {
            worst_score = score;
            worst.2 = Some(n);
        }
    }
    LoopSeamError {
        position_m: worst.0,
        rotation_deg: worst.1,
        worst_node: worst.2.map(|n| scene.nodes[n].name.clone()),
        seamless: worst.0 < 0.01 && worst.1 < 2.0,
    }
}
