//! Pre-import budget & rig auditor (`mesh_budget_and_rig_auditor`).
//!
//! Verifies triangle/material/texture/bone budgets per asset tier, UVs,
//! frozen (1,1,1) scale, bottom-center pivot at the origin, humanoid bone
//! naming, and per-clip duration / frame rate / loop seams.

use std::path::Path;
use std::time::Instant;

use glam::Vec3;
use serde::{Deserialize, Serialize};

use crate::anim::{self, LoopSeamError};
use crate::scene::{self, Scene, SourceFormat, TextureInfo};

/// Asset tier → default budgets.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum AssetTier {
    /// Small props: < 3k tris, ≤ 2 materials, ≤ 1024² textures.
    #[default]
    Prop,
    /// Characters: < 20k tris, ≤ 4 materials, ≤ 2048² textures, ≤ 100 bones.
    Character,
    /// Hero assets: < 50k tris, ≤ 6 materials, ≤ 4096² textures, ≤ 150 bones.
    Hero,
    /// Environment / modular pieces: < 10k tris, ≤ 3 materials, ≤ 2048² textures.
    Environment,
    /// Animation-only files: no geometry budget, must contain clips.
    Animation,
}

/// Budget limits; `None` disables a check.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AuditBudget {
    pub tier: Option<AssetTier>,
    pub max_tris: Option<u32>,
    pub max_materials: Option<u32>,
    pub max_texture_px: Option<u32>,
    pub max_bones: Option<u32>,
    pub require_uvs: bool,
    pub require_unit_scale: bool,
    /// Require pivot at bottom-center (0,0,0).
    pub require_bottom_center_pivot: bool,
    pub require_clips: bool,
    /// Expected animation frame rates (Hz).
    pub allowed_fps: Vec<f32>,
    /// Pivot tolerance as a fraction of the largest bounds extent (min 1 cm).
    pub pivot_tolerance: f32,
}

impl Default for AuditBudget {
    fn default() -> Self {
        Self::for_tier(AssetTier::Prop)
    }
}

impl AuditBudget {
    /// Tier defaults overlaid with a (possibly partial) camelCase JSON object,
    /// e.g. `{"maxTris": 5000}`. A `tier` key in `overrides` selects the base.
    pub fn from_tier_with_overrides(tier: AssetTier, overrides: &serde_json::Value) -> anyhow::Result<Self> {
        let tier = match overrides.get("tier") {
            Some(t) if !t.is_null() => serde_json::from_value(t.clone())?,
            _ => tier,
        };
        let mut base = serde_json::to_value(Self::for_tier(tier))?;
        if let (Some(b), Some(o)) = (base.as_object_mut(), overrides.as_object()) {
            for (k, v) in o {
                b.insert(k.clone(), v.clone());
            }
        }
        Ok(serde_json::from_value(base)?)
    }

    /// Maximum bottom-center distance on any one axis of the rest bounds.
    pub fn pivot_limit_m(&self, longest_side_m: f32) -> f32 {
        (longest_side_m * self.pivot_tolerance).max(0.01)
    }

    /// Default budget for a tier.
    pub fn for_tier(tier: AssetTier) -> Self {
        let (tris, mats, tex, bones) = match tier {
            AssetTier::Prop => (Some(3_000), Some(2), Some(1024), Some(32)),
            AssetTier::Character => (Some(20_000), Some(4), Some(2048), Some(100)),
            AssetTier::Hero => (Some(50_000), Some(6), Some(4096), Some(150)),
            AssetTier::Environment => (Some(10_000), Some(3), Some(2048), Some(16)),
            AssetTier::Animation => (None, None, None, Some(150)),
        };
        Self {
            tier: Some(tier),
            max_tris: tris,
            max_materials: mats,
            max_texture_px: tex,
            max_bones: bones,
            require_uvs: tier != AssetTier::Animation,
            require_unit_scale: true,
            require_bottom_center_pivot: tier != AssetTier::Animation,
            require_clips: tier == AssetTier::Animation,
            allowed_fps: vec![30.0, 60.0],
            pivot_tolerance: 0.02,
        }
    }
}

/// Issue severity. Any `Error` fails the audit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum Severity {
    Info,
    Warning,
    Error,
}

/// One finding.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Issue {
    pub severity: Severity,
    /// Stable machine code, e.g. `tri_budget_exceeded`.
    pub code: String,
    pub message: String,
}

/// UV statistics.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UvIssues {
    pub meshes_missing_uv0: Vec<String>,
    pub uvs_out_of_unit_range: usize,
    pub total_uvs: usize,
}

/// Pivot verdict.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PivotCheck {
    /// Bottom-center of the rest-pose bounds (meters); ideal is (0,0,0).
    pub bottom_center: [f32; 3],
    pub ok: bool,
    pub tolerance_m: f32,
}

/// Per-clip summary.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ClipInfo {
    pub name: String,
    pub duration_s: f32,
    pub fps_guess: Option<f32>,
    pub frame_count: Option<u32>,
    pub loop_seam_error: LoopSeamError,
    /// Root-motion node name if the clip translates one.
    pub root_motion_node: Option<String>,
    /// Horizontal distance the root travels across the clip (meters).
    pub root_travel_m: f32,
}

/// Full audit report.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuditReport {
    pub path: String,
    pub format: SourceFormat,
    pub budget: AuditBudget,
    pub triangles: usize,
    pub vertices: usize,
    pub meshes: usize,
    pub materials: Vec<String>,
    pub textures: Vec<TextureInfo>,
    pub has_uv0: bool,
    pub uv_issues: UvIssues,
    pub degenerate_triangles: usize,
    pub root_scale: [f32; 3],
    pub non_unit_scale_nodes: Vec<String>,
    pub authored_unit_m: f32,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    pub size_m: [f32; 3],
    pub pivot: PivotCheck,
    pub bones: usize,
    pub bone_names: Vec<String>,
    pub humanoid_guess: bool,
    pub humanoid_missing: Vec<String>,
    pub clips: Vec<ClipInfo>,
    pub issues: Vec<Issue>,
    pub pass: bool,
    pub audit_ms: f64,
}

/// Load `path` and audit it.
pub fn audit(path: &Path, budget: &AuditBudget) -> anyhow::Result<AuditReport> {
    let t0 = Instant::now();
    let scene = scene::load_scene(path)?;
    let mut r = audit_scene(&scene, budget);
    r.audit_ms = t0.elapsed().as_secs_f64() * 1000.0;
    Ok(r)
}

fn issue(issues: &mut Vec<Issue>, severity: Severity, code: &str, message: String) {
    issues.push(Issue { severity, code: code.to_string(), message });
}

/// Audit an already-loaded scene.
pub fn audit_scene(scene: &Scene, budget: &AuditBudget) -> AuditReport {
    let t0 = Instant::now();
    let mut issues = Vec::new();

    // Geometry
    let triangles = scene.triangle_count();
    let vertices: usize = scene.meshes.iter().map(|m| m.source_vertex_count).sum();
    let mut materials: Vec<String> = Vec::new();
    for m in &scene.meshes {
        for s in &m.material_slots {
            if !materials.contains(s) {
                materials.push(s.clone());
            }
        }
    }
    if let Some(max) = budget.max_tris {
        if triangles as u64 > max as u64 {
            issue(
                &mut issues,
                Severity::Error,
                "tri_budget_exceeded",
                format!("{triangles} triangles exceeds the {max} budget{}", tier_suffix(budget)),
            );
        }
    }
    if let Some(max) = budget.max_materials {
        if materials.len() as u32 > max {
            issue(
                &mut issues,
                Severity::Error,
                "material_budget_exceeded",
                format!("{} materials ({}) exceeds the {max} budget", materials.len(), materials.join(", ")),
            );
        }
    }
    let mut degenerate = 0usize;
    for m in &scene.meshes {
        for t in m.indices.as_chunks::<3>().0 {
            let p = |i: u32| Vec3::from(m.positions.get(i as usize).copied().unwrap_or([0.0; 3]));
            if (p(t[1]) - p(t[0])).cross(p(t[2]) - p(t[0])).length_squared() < 1e-14 {
                degenerate += 1;
            }
        }
    }
    if degenerate > 0 {
        issue(&mut issues, Severity::Warning, "degenerate_triangles", format!("{degenerate} zero-area triangles"));
    }
    if scene.meshes.is_empty() && budget.tier != Some(AssetTier::Animation) {
        issue(&mut issues, Severity::Warning, "no_geometry", "file contains no triangle meshes".to_string());
    }

    // UVs
    let mut uv = UvIssues::default();
    for m in &scene.meshes {
        match &m.uv0 {
            None => uv.meshes_missing_uv0.push(m.name.clone()),
            Some(uvs) => {
                uv.total_uvs += uvs.len();
                uv.uvs_out_of_unit_range +=
                    uvs.iter().filter(|u| u[0] < -1e-4 || u[0] > 1.0001 || u[1] < -1e-4 || u[1] > 1.0001).count();
            }
        }
    }
    let has_uv0 = uv.meshes_missing_uv0.is_empty() && !scene.meshes.is_empty();
    if budget.require_uvs && !uv.meshes_missing_uv0.is_empty() {
        issue(
            &mut issues,
            Severity::Error,
            "missing_uv0",
            format!("meshes without UV0: {}", uv.meshes_missing_uv0.join(", ")),
        );
    }
    if uv.uvs_out_of_unit_range > 0 {
        issue(
            &mut issues,
            Severity::Info,
            "uv_outside_0_1",
            format!("{} of {} UVs lie outside 0..1 (fine for tiling, bad for atlases/lightmaps)", uv.uvs_out_of_unit_range, uv.total_uvs),
        );
    }

    // Textures
    for t in &scene.textures {
        if t.width == 0 {
            issue(&mut issues, Severity::Warning, "texture_unreadable", format!("texture '{}' ({}) could not be read", t.name, t.source));
            continue;
        }
        if let Some(max) = budget.max_texture_px {
            if t.width.max(t.height) > max {
                issue(
                    &mut issues,
                    Severity::Error,
                    "texture_budget_exceeded",
                    format!("texture '{}' is {}x{}, budget is {max}px", t.name, t.width, t.height),
                );
            }
        }
        if !t.width.is_power_of_two() || !t.height.is_power_of_two() {
            issue(
                &mut issues,
                Severity::Warning,
                "texture_not_pot",
                format!("texture '{}' is {}x{} (not power-of-two)", t.name, t.width, t.height),
            );
        }
    }

    // Scale
    let mesh_nodes: Vec<usize> = scene.meshes.iter().map(|m| m.node).collect();
    let roots: Vec<usize> = scene
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.parent.is_none() || n.parent.map(|p| scene.nodes[p].is_synthetic_root).unwrap_or(false))
        .filter(|(_, n)| !n.is_synthetic_root)
        .map(|(i, _)| i)
        .collect();
    let root_scale = roots.first().map(|&r| scene.nodes[r].local.scale).unwrap_or(Vec3::ONE);
    let mut non_unit = Vec::new();
    let mut hard_non_unit = Vec::new();
    for (i, n) in scene.nodes.iter().enumerate() {
        if n.is_synthetic_root {
            continue;
        }
        if (n.local.scale - Vec3::ONE).abs().max_element() > 1e-3 {
            non_unit.push(format!("{} ({:.3},{:.3},{:.3})", n.name, n.local.scale.x, n.local.scale.y, n.local.scale.z));
            if roots.contains(&i) || mesh_nodes.contains(&i) {
                hard_non_unit.push(n.name.clone());
            }
        }
    }
    if budget.require_unit_scale && !non_unit.is_empty() {
        let sev = if hard_non_unit.is_empty() { Severity::Warning } else { Severity::Error };
        issue(
            &mut issues,
            sev,
            "non_unit_scale",
            format!("transforms not frozen to (1,1,1): {}", non_unit.join(", ")),
        );
    }
    if (scene.unit_scale_to_m - 1.0).abs() > 1e-4 {
        issue(
            &mut issues,
            Severity::Info,
            "authored_units",
            format!("authored in {} m units; converted to meters on load", scene.unit_scale_to_m),
        );
    }

    // Bounds & pivot (rest pose, or first frame for animation-only files)
    let rest = if scene.meshes.is_empty() && !scene.clips.is_empty() {
        anim::sample_pose(scene, Some(0), 0.0, false)
    } else {
        anim::rest_pose(scene)
    };
    let (bmin, bmax) = anim::pose_bounds(scene, &rest).unwrap_or((Vec3::ZERO, Vec3::ZERO));
    let size = bmax - bmin;
    let tol = budget.pivot_limit_m(size.max_element());
    let bottom_center = Vec3::new((bmin.x + bmax.x) * 0.5, bmin.y, (bmin.z + bmax.z) * 0.5);
    let pivot_ok = bottom_center.abs().max_element() <= tol;
    if budget.require_bottom_center_pivot && !scene.meshes.is_empty() && !pivot_ok {
        issue(
            &mut issues,
            Severity::Warning,
            "pivot_not_bottom_center",
            format!(
                "bottom-center of bounds is at ({:.3}, {:.3}, {:.3}) m; expected (0,0,0) ± {:.3} m",
                bottom_center.x, bottom_center.y, bottom_center.z, tol
            ),
        );
    }
    if size.max_element() > 200.0 {
        issue(
            &mut issues,
            Severity::Warning,
            "suspicious_size",
            format!("asset is {:.1} m across — check export units (1 unit = 1 m)", size.max_element()),
        );
    } else if !scene.meshes.is_empty() && size.max_element() < 0.01 {
        issue(
            &mut issues,
            Severity::Warning,
            "suspicious_size",
            format!("asset is only {:.4} m across — check export units (1 unit = 1 m)", size.max_element()),
        );
    }

    // Bones
    let joints = scene.joint_nodes();
    let bone_names: Vec<String> = joints.iter().map(|&j| scene.nodes[j].name.clone()).collect();
    if let Some(max) = budget.max_bones {
        if joints.len() as u32 > max {
            issue(
                &mut issues,
                Severity::Error,
                "bone_budget_exceeded",
                format!("{} bones exceeds the {max} budget", joints.len()),
            );
        }
    }
    let (humanoid, missing) = humanoid_guess(&bone_names);
    if !joints.is_empty() && !humanoid && matches!(budget.tier, Some(AssetTier::Character | AssetTier::Hero)) {
        issue(
            &mut issues,
            Severity::Info,
            "not_humanoid",
            format!("rig does not look Humanoid (missing: {}); import as Generic or rename bones", missing.join(", ")),
        );
    }
    for m in &scene.meshes {
        if let Some(s) = &m.skin {
            let unweighted = s.weights.iter().filter(|w| w.iter().sum::<f32>() <= 1e-6).count();
            if unweighted > 0 {
                issue(
                    &mut issues,
                    Severity::Warning,
                    "unweighted_vertices",
                    format!("mesh '{}' has {unweighted} vertices without skin weights", m.name),
                );
            }
        }
    }

    // Clips
    let mut clips = Vec::new();
    for (ci, c) in scene.clips.iter().enumerate() {
        let seam = anim::loop_seam_error(scene, ci);
        let fps = c.fps.or_else(|| scene::estimate_fps(&c.channels));
        let rm = scene.root_motion_node(ci);
        let travel = rm
            .map(|n| {
                let a = anim::sample_pose(scene, Some(ci), 0.0, true).node_position(n);
                let b = anim::sample_pose(scene, Some(ci), c.duration_s, true).node_position(n);
                Vec3::new(b.x - a.x, 0.0, b.z - a.z).length()
            })
            .unwrap_or(0.0);
        if c.duration_s <= 1e-4 {
            issue(&mut issues, Severity::Warning, "empty_clip", format!("clip '{}' has zero duration", c.name));
        }
        if let Some(f) = fps {
            if !budget.allowed_fps.is_empty() && !budget.allowed_fps.iter().any(|a| (a - f).abs() < 0.5) {
                issue(
                    &mut issues,
                    Severity::Warning,
                    "unexpected_fps",
                    format!("clip '{}' is ~{f} fps; export at {:?}", c.name, budget.allowed_fps),
                );
            }
        }
        clips.push(ClipInfo {
            name: c.name.clone(),
            duration_s: c.duration_s,
            fps_guess: fps,
            frame_count: fps.map(|f| (c.duration_s * f).round() as u32 + 1),
            loop_seam_error: seam,
            root_motion_node: rm.map(|n| scene.nodes[n].name.clone()),
            root_travel_m: travel,
        });
    }
    if budget.require_clips && scene.clips.is_empty() {
        issue(&mut issues, Severity::Error, "no_clips", "animation file contains no clips".to_string());
    }

    let pass = !issues.iter().any(|i| i.severity == Severity::Error);
    AuditReport {
        path: scene.path.display().to_string(),
        format: scene.source_format,
        budget: budget.clone(),
        triangles,
        vertices,
        meshes: scene.meshes.len(),
        materials,
        textures: scene.textures.clone(),
        has_uv0,
        uv_issues: uv,
        degenerate_triangles: degenerate,
        root_scale: root_scale.to_array(),
        non_unit_scale_nodes: non_unit,
        authored_unit_m: scene.unit_scale_to_m,
        bounds_min: bmin.to_array(),
        bounds_max: bmax.to_array(),
        size_m: size.to_array(),
        pivot: PivotCheck { bottom_center: bottom_center.to_array(), ok: pivot_ok, tolerance_m: tol },
        bones: joints.len(),
        bone_names,
        humanoid_guess: humanoid,
        humanoid_missing: missing,
        clips,
        issues,
        pass,
        audit_ms: t0.elapsed().as_secs_f64() * 1000.0,
    }
}

fn tier_suffix(b: &AuditBudget) -> String {
    b.tier.map(|t| format!(" for tier {t:?}")).unwrap_or_default()
}

/// Heuristic Unity-Humanoid check on bone names. Returns (is_humanoid, missing categories).
pub fn humanoid_guess(bones: &[String]) -> (bool, Vec<String>) {
    if bones.is_empty() {
        return (false, vec!["(no bones)".to_string()]);
    }
    let norm: Vec<String> = bones
        .iter()
        .map(|b| {
            let b = b.rsplit([':', '|']).next().unwrap_or(b);
            b.to_ascii_lowercase()
        })
        .collect();
    let has = |pred: &dyn Fn(&str) -> bool| norm.iter().any(|n| pred(n));
    let left = |n: &str| {
        n.contains("left") || n.starts_with("l_") || n.ends_with("_l") || n.ends_with(".l") || n.starts_with("l ")
            || n.contains("_l_") || n.ends_with(" l") || n.contains(".l.")
    };
    let right = |n: &str| {
        n.contains("right") || n.starts_with("r_") || n.ends_with("_r") || n.ends_with(".r") || n.starts_with("r ")
            || n.contains("_r_") || n.ends_with(" r") || n.contains(".r.")
    };
    let arm = |n: &str| n.contains("arm") || n.contains("shoulder") || n.contains("clavicle");
    let leg = |n: &str| n.contains("leg") || n.contains("thigh") || n.contains("upleg") || n.contains("calf") || n.contains("shin");
    let cats: [(&str, bool); 7] = [
        ("hips", has(&|n| n.contains("hip") || n.contains("pelvis"))),
        ("spine", has(&|n| n.contains("spine") || n.contains("chest") || n.contains("torso"))),
        ("head", has(&|n| n.contains("head"))),
        ("left arm", has(&|n| arm(n) && left(n))),
        ("right arm", has(&|n| arm(n) && right(n))),
        ("left leg", has(&|n| leg(n) && left(n))),
        ("right leg", has(&|n| leg(n) && right(n))),
    ];
    let missing: Vec<String> = cats.iter().filter(|(_, ok)| !ok).map(|(c, _)| c.to_string()).collect();
    (missing.is_empty(), missing)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn humanoid_names() {
        let bones: Vec<String> = [
            "mixamorig:Hips", "mixamorig:Spine", "mixamorig:Head", "mixamorig:LeftArm", "mixamorig:RightArm",
            "mixamorig:LeftUpLeg", "mixamorig:RightUpLeg",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        assert!(humanoid_guess(&bones).0);
        let blender: Vec<String> =
            ["pelvis", "spine_01", "head", "upperarm_l", "upperarm_r", "thigh_l", "thigh_r"].iter().map(|s| s.to_string()).collect();
        assert!(humanoid_guess(&blender).0);
        let (ok, missing) = humanoid_guess(&["Bone".to_string(), "Bone.001".to_string()]);
        assert!(!ok);
        assert!(missing.contains(&"hips".to_string()));
    }

    #[test]
    fn tier_defaults() {
        assert_eq!(AuditBudget::for_tier(AssetTier::Prop).max_tris, Some(3000));
        assert_eq!(AuditBudget::for_tier(AssetTier::Character).max_tris, Some(20000));
        assert_eq!(AuditBudget::for_tier(AssetTier::Hero).max_tris, Some(50000));
        assert_eq!(AuditBudget::for_tier(AssetTier::Environment).max_tris, Some(10000));
        let b: AuditBudget = serde_json::from_str(r#"{"maxTris": 10}"#).unwrap();
        assert_eq!(b.max_tris, Some(10));
        assert!(b.require_unit_scale);
    }
}
