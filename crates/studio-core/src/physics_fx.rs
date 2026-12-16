//! Physics FX plans: ragdolls, cloth & hair, and destructible props.
//!
//! The Unity bridge executes these plans (`ragdoll_build`, `cloth_setup`, `destructible_build`);
//! everything that decides *what* gets built — the bone table with mass shares and joint limits,
//! the cloth presets and the max-distance gradient, fracture arguments and chunk masses — lives
//! here so it is unit-tested and identical on every machine.
//!
//! * **Ragdoll** mirrors Unity's built-in Ragdoll wizard (`RagdollBuilder`): pelvis box, chest
//!   box, head sphere, capsules for upper/lower arms and legs, `CharacterJoint`s with the same
//!   twist/swing limits, and the total mass split by anthropometric shares (feet and hands are
//!   optional extra bodies carved out of the lower limbs).
//! * **Cloth** presets (cape, flag, skirt, hair) set Unity `Cloth` stiffness/damping and the
//!   per-vertex max distance: pinned (0) at the anchor side, growing with
//!   `((t − pin) / (1 − pin))^exponent` towards the free edge. The same formula runs in the bridge.
//! * **Destruction**: Blender fractures a mesh (`fracture` recipe — Cell Fracture when the add-on
//!   exists, else Voronoi cells by bisecting with every neighbour's half-space), the chunks get
//!   masses from their volume × material density.

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

// ------------------------------------------------------------------------ ragdoll

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColliderKind {
    Box,
    Capsule,
    Sphere,
}

/// CharacterJoint limits in degrees (Unity's low/high twist, swing 1/2).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct JointLimits {
    pub low_twist: f32,
    pub high_twist: f32,
    pub swing1: f32,
    pub swing2: f32,
}

/// One body of the ragdoll. `bone` and `parent` are `HumanBodyBones` names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RagdollBone {
    pub bone: String,
    pub parent: Option<String>,
    pub collider: ColliderKind,
    /// The bone whose position ends the capsule (length = distance to it); None = bounds-based.
    pub end: Option<String>,
    /// Capsule/sphere radius as a fraction of the segment length.
    pub radius_scale: f32,
    pub mass_fraction: f32,
    pub joint: Option<JointLimits>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RagdollPlan {
    pub total_mass: f32,
    pub bones: Vec<RagdollBone>,
    /// Rigidbody drag / angular drag, joint projection, collision mode.
    pub drag: f32,
    pub angular_drag: f32,
    pub enable_projection: bool,
    pub continuous_collision: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct RagdollOptions {
    /// kg (Unity's wizard defaults to 20; a human is ~70).
    pub total_mass: f32,
    /// Add feet and hands as their own bodies.
    pub extremities: bool,
    pub continuous_collision: bool,
}

impl Default for RagdollOptions {
    fn default() -> Self {
        Self { total_mass: 70.0, extremities: false, continuous_collision: true }
    }
}

const LIMB_LEG: JointLimits = JointLimits { low_twist: -20.0, high_twist: 70.0, swing1: 30.0, swing2: 0.0 };
const LIMB_KNEE: JointLimits = JointLimits { low_twist: -80.0, high_twist: 0.0, swing1: 0.0, swing2: 0.0 };
const LIMB_ARM: JointLimits = JointLimits { low_twist: -70.0, high_twist: 10.0, swing1: 50.0, swing2: 0.0 };
const LIMB_ELBOW: JointLimits = JointLimits { low_twist: -90.0, high_twist: 0.0, swing1: 0.0, swing2: 0.0 };
const SPINE: JointLimits = JointLimits { low_twist: -20.0, high_twist: 20.0, swing1: 10.0, swing2: 0.0 };
const HEAD: JointLimits = JointLimits { low_twist: -40.0, high_twist: 25.0, swing1: 25.0, swing2: 0.0 };
const FOOT: JointLimits = JointLimits { low_twist: -30.0, high_twist: 30.0, swing1: 20.0, swing2: 0.0 };
const HAND: JointLimits = JointLimits { low_twist: -40.0, high_twist: 40.0, swing1: 30.0, swing2: 0.0 };

/// The ragdoll plan: bodies in parent-before-child order, mass shares summing to 1.
pub fn ragdoll_plan(o: &RagdollOptions) -> Result<RagdollPlan> {
    if !(1.0..=2000.0).contains(&o.total_mass) {
        bail!("total mass must be 1..2000 kg (got {})", o.total_mass);
    }
    use ColliderKind::*;
    let b = |bone: &str, parent: Option<&str>, collider: ColliderKind, end: Option<&str>, radius_scale: f32, mass: f32, joint: Option<JointLimits>| RagdollBone {
        bone: bone.into(),
        parent: parent.map(String::from),
        collider,
        end: end.map(String::from),
        radius_scale,
        mass_fraction: mass,
        joint,
    };
    // Anthropometric shares (Dempster-style, rounded): lower limbs include the foot/hand unless
    // extremities are split out.
    let (lower_leg, foot) = if o.extremities { (0.0465, 0.0145) } else { (0.061, 0.0) };
    let (lower_arm, hand) = if o.extremities { (0.016, 0.006) } else { (0.022, 0.0) };
    let mut bones = vec![
        b("Hips", None, Box, None, 0.0, 0.142, None),
        b("LeftUpperLeg", Some("Hips"), Capsule, Some("LeftLowerLeg"), 0.3, 0.1, Some(LIMB_LEG)),
        b("LeftLowerLeg", Some("LeftUpperLeg"), Capsule, Some("LeftFoot"), 0.25, lower_leg, Some(LIMB_KNEE)),
        b("RightUpperLeg", Some("Hips"), Capsule, Some("RightLowerLeg"), 0.3, 0.1, Some(LIMB_LEG)),
        b("RightLowerLeg", Some("RightUpperLeg"), Capsule, Some("RightFoot"), 0.25, lower_leg, Some(LIMB_KNEE)),
        b("Spine", Some("Hips"), Box, None, 0.0, 0.355, Some(SPINE)),
        b("Head", Some("Spine"), Sphere, None, 0.0, 0.081, Some(HEAD)),
        b("LeftUpperArm", Some("Spine"), Capsule, Some("LeftLowerArm"), 0.25, 0.028, Some(LIMB_ARM)),
        b("LeftLowerArm", Some("LeftUpperArm"), Capsule, Some("LeftHand"), 0.2, lower_arm, Some(LIMB_ELBOW)),
        b("RightUpperArm", Some("Spine"), Capsule, Some("RightLowerArm"), 0.25, 0.028, Some(LIMB_ARM)),
        b("RightLowerArm", Some("RightUpperArm"), Capsule, Some("RightHand"), 0.2, lower_arm, Some(LIMB_ELBOW)),
    ];
    if o.extremities {
        bones.push(b("LeftFoot", Some("LeftLowerLeg"), Box, None, 0.0, foot, Some(FOOT)));
        bones.push(b("RightFoot", Some("RightLowerLeg"), Box, None, 0.0, foot, Some(FOOT)));
        bones.push(b("LeftHand", Some("LeftLowerArm"), Box, None, 0.0, hand, Some(HAND)));
        bones.push(b("RightHand", Some("RightLowerArm"), Box, None, 0.0, hand, Some(HAND)));
    }
    // normalise against rounding so the shares sum to exactly 1
    let sum: f32 = bones.iter().map(|b| b.mass_fraction).sum();
    for bone in &mut bones {
        bone.mass_fraction /= sum;
    }
    Ok(RagdollPlan { total_mass: o.total_mass, bones, drag: 0.0, angular_drag: 0.05, enable_projection: true, continuous_collision: o.continuous_collision })
}

impl RagdollPlan {
    /// kg per body, in plan order.
    pub fn masses(&self) -> Vec<(String, f32)> {
        self.bones.iter().map(|b| (b.bone.clone(), (b.mass_fraction * self.total_mass * 1000.0).round() / 1000.0)).collect()
    }

    pub fn validate(&self) -> Result<()> {
        let mut seen = std::collections::BTreeSet::new();
        for b in &self.bones {
            if let Some(p) = &b.parent {
                if !seen.contains(p) {
                    bail!("bone {} comes before its parent {p}", b.bone);
                }
            }
            if !(0.0..1.0).contains(&b.mass_fraction) {
                bail!("bone {} has mass share {}", b.bone, b.mass_fraction);
            }
            if let Some(j) = b.joint {
                if j.low_twist > j.high_twist || !(-180.0..=180.0).contains(&j.low_twist) || !(-180.0..=180.0).contains(&j.high_twist) || !(0.0..=180.0).contains(&j.swing1) || !(0.0..=180.0).contains(&j.swing2) {
                    bail!("bone {} has invalid joint limits {j:?}", b.bone);
                }
            }
            seen.insert(b.bone.clone());
        }
        let sum: f32 = self.bones.iter().map(|b| b.mass_fraction).sum();
        if (sum - 1.0).abs() > 1e-3 {
            bail!("mass shares sum to {sum}");
        }
        Ok(())
    }

    /// Bridge arguments for `ragdoll_build`.
    pub fn bridge_args(&self, target: &str, prefab: Option<&str>) -> Value {
        let mut v = json!({
            "target": target,
            "totalMass": self.total_mass,
            "drag": self.drag,
            "angularDrag": self.angular_drag,
            "enableProjection": self.enable_projection,
            "continuousCollision": self.continuous_collision,
            "bones": self.bones,
        });
        if let Some(p) = prefab {
            v["prefab"] = json!(p);
        }
        v
    }
}

// ------------------------------------------------------------------------ cloth

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClothPreset {
    Cape,
    Flag,
    Skirt,
    Hair,
}

impl ClothPreset {
    pub const ALL: [ClothPreset; 4] = [Self::Cape, Self::Flag, Self::Skirt, Self::Hair];

    pub fn parse(s: &str) -> Result<Self> {
        Ok(match s.trim().to_ascii_lowercase().as_str() {
            "cape" | "cloak" => Self::Cape,
            "flag" | "banner" => Self::Flag,
            "skirt" | "dress" | "coat" => Self::Skirt,
            "hair" | "ponytail" => Self::Hair,
            other => bail!("unknown cloth preset `{other}` (cape, flag, skirt, hair)"),
        })
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::Cape => "Cape / cloak",
            Self::Flag => "Flag / banner",
            Self::Skirt => "Skirt / coat tails",
            Self::Hair => "Hair strands",
        }
    }
}

/// Which side of the mesh is pinned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClothAnchor {
    /// Highest vertices (local +Y) are pinned — capes, skirts, hair.
    Top,
    /// Lowest local X is pinned — a flag on a pole at its left edge.
    MinX,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ClothPlan {
    pub preset: ClothPreset,
    pub anchor: ClothAnchor,
    /// Share of the anchor→free span that stays fully pinned.
    pub pin_fraction: f32,
    /// Max distance (metres, before the mesh's scale) at the free edge.
    pub max_distance: f32,
    /// Curve exponent of the max-distance gradient.
    pub exponent: f32,
    pub stretching_stiffness: f32,
    pub bending_stiffness: f32,
    pub damping: f32,
    pub friction: f32,
    pub world_velocity_scale: f32,
    pub world_acceleration_scale: f32,
    pub use_gravity: bool,
    /// Capsule colliders between bone pairs (HumanBodyBones names) with a radius in metres.
    pub capsules: Vec<(String, String, f32)>,
    /// Sphere colliders on single bones.
    pub spheres: Vec<(String, f32)>,
}

pub fn cloth_plan(preset: ClothPreset) -> ClothPlan {
    let caps = |list: &[(&str, &str, f32)]| list.iter().map(|(a, b, r)| (a.to_string(), b.to_string(), *r)).collect();
    let sph = |list: &[(&str, f32)]| list.iter().map(|(a, r)| (a.to_string(), *r)).collect();
    match preset {
        ClothPreset::Cape => ClothPlan {
            preset,
            anchor: ClothAnchor::Top,
            pin_fraction: 0.12,
            max_distance: 0.6,
            exponent: 1.3,
            stretching_stiffness: 0.9,
            bending_stiffness: 0.4,
            damping: 0.15,
            friction: 0.5,
            world_velocity_scale: 0.5,
            world_acceleration_scale: 0.8,
            use_gravity: true,
            capsules: caps(&[("Hips", "Spine", 0.17), ("Spine", "Head", 0.16), ("LeftUpperLeg", "LeftLowerLeg", 0.09), ("RightUpperLeg", "RightLowerLeg", 0.09)]),
            spheres: sph(&[]),
        },
        ClothPreset::Flag => ClothPlan {
            preset,
            anchor: ClothAnchor::MinX,
            pin_fraction: 0.03,
            max_distance: 1.5,
            exponent: 1.0,
            stretching_stiffness: 0.95,
            bending_stiffness: 0.2,
            damping: 0.05,
            friction: 0.2,
            world_velocity_scale: 0.8,
            world_acceleration_scale: 1.0,
            use_gravity: true,
            capsules: vec![],
            spheres: vec![],
        },
        ClothPreset::Skirt => ClothPlan {
            preset,
            anchor: ClothAnchor::Top,
            pin_fraction: 0.2,
            max_distance: 0.25,
            exponent: 1.6,
            stretching_stiffness: 1.0,
            bending_stiffness: 0.6,
            damping: 0.2,
            friction: 0.6,
            world_velocity_scale: 0.4,
            world_acceleration_scale: 0.6,
            use_gravity: true,
            capsules: caps(&[("Hips", "Spine", 0.15), ("LeftUpperLeg", "LeftLowerLeg", 0.1), ("RightUpperLeg", "RightLowerLeg", 0.1), ("LeftLowerLeg", "LeftFoot", 0.07), ("RightLowerLeg", "RightFoot", 0.07)]),
            spheres: sph(&[]),
        },
        ClothPreset::Hair => ClothPlan {
            preset,
            anchor: ClothAnchor::Top,
            pin_fraction: 0.25,
            max_distance: 0.12,
            exponent: 1.8,
            stretching_stiffness: 1.0,
            bending_stiffness: 0.8,
            damping: 0.25,
            friction: 0.3,
            world_velocity_scale: 0.3,
            world_acceleration_scale: 0.5,
            use_gravity: true,
            capsules: caps(&[("Neck", "Head", 0.06), ("LeftShoulder", "LeftUpperArm", 0.06), ("RightShoulder", "RightUpperArm", 0.06)]),
            spheres: sph(&[("Head", 0.11)]),
        },
    }
}

impl ClothPlan {
    /// Max distance for a vertex at `t` (0 = anchor side, 1 = free edge).
    pub fn coefficient(&self, t: f32) -> f32 {
        let t = t.clamp(0.0, 1.0);
        if t <= self.pin_fraction {
            return 0.0;
        }
        let u = ((t - self.pin_fraction) / (1.0 - self.pin_fraction).max(1e-6)).clamp(0.0, 1.0);
        self.max_distance * u.powf(self.exponent)
    }

    /// Normalised position of each vertex between the anchor side (0) and the free edge (1).
    pub fn anchor_t(&self, vertices: &[[f32; 3]]) -> Vec<f32> {
        if vertices.is_empty() {
            return vec![];
        }
        let key = |v: &[f32; 3]| match self.anchor {
            ClothAnchor::Top => -v[1],
            ClothAnchor::MinX => v[0],
        };
        let lo = vertices.iter().map(key).fold(f32::INFINITY, f32::min);
        let hi = vertices.iter().map(key).fold(f32::NEG_INFINITY, f32::max);
        let span = (hi - lo).max(1e-6);
        vertices.iter().map(|v| (key(v) - lo) / span).collect()
    }

    /// Per-vertex max distances (what the bridge writes to `Cloth.coefficients`).
    pub fn coefficients(&self, vertices: &[[f32; 3]]) -> Vec<f32> {
        self.anchor_t(vertices).into_iter().map(|t| self.coefficient(t)).collect()
    }

    pub fn bridge_args(&self, target: &str, renderer: Option<&str>) -> Value {
        let mut v = json!({
            "target": target,
            "preset": self.preset,
            "anchor": self.anchor,
            "pinFraction": self.pin_fraction,
            "maxDistance": self.max_distance,
            "exponent": self.exponent,
            "stretchingStiffness": self.stretching_stiffness,
            "bendingStiffness": self.bending_stiffness,
            "damping": self.damping,
            "friction": self.friction,
            "worldVelocityScale": self.world_velocity_scale,
            "worldAccelerationScale": self.world_acceleration_scale,
            "useGravity": self.use_gravity,
            "capsules": self.capsules.iter().map(|(a, b, r)| json!({"from": a, "to": b, "radius": r})).collect::<Vec<_>>(),
            "spheres": self.spheres.iter().map(|(a, r)| json!({"bone": a, "radius": r})).collect::<Vec<_>>(),
        });
        if let Some(r) = renderer {
            v["renderer"] = json!(r);
        }
        v
    }
}

// ------------------------------------------------------------------------ destruction

/// kg/m³ for common prop materials.
pub const DENSITIES: &[(&str, f32)] = &[
    ("wood", 700.0),
    ("stone", 2400.0),
    ("concrete", 2300.0),
    ("brick", 1900.0),
    ("glass", 2500.0),
    ("ceramic", 2000.0),
    ("metal", 7850.0),
    ("plastic", 950.0),
    ("ice", 917.0),
];

pub fn density_of(material: &str) -> Result<f32> {
    let m = material.trim().to_ascii_lowercase();
    DENSITIES
        .iter()
        .find(|(n, _)| *n == m)
        .map(|(_, d)| *d)
        .ok_or_else(|| anyhow::anyhow!("unknown material `{material}` ({})", DENSITIES.iter().map(|d| d.0).collect::<Vec<_>>().join(", ")))
}

/// Mass of a chunk from its volume: `volume × density`, clamped to `[min_mass, max_mass]` so tiny
/// slivers stay simulatable and huge chunks don't make the solver explode.
pub fn chunk_mass(volume_m3: f32, density: f32, min_mass: f32, max_mass: f32) -> f32 {
    let m = volume_m3.max(0.0) * density.max(0.0);
    let m = m.clamp(min_mass.max(0.001), max_mass.max(min_mass.max(0.001)));
    (m * 1000.0).round() / 1000.0
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FractureMethod {
    /// Cell Fracture add-on when Blender has it, otherwise bisect.
    Auto,
    CellFracture,
    /// Voronoi cells by bisecting with every neighbour's half-space (always available).
    Bisect,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct FractureOptions {
    pub chunks: u32,
    pub seed: u64,
    pub method: FractureMethod,
    /// Gap between chunks (metres) so they don't start interpenetrating.
    pub margin: f32,
    /// Name of the material for the new inside faces (created if missing).
    pub interior_material: String,
    /// Cluster seed points towards the bounds' centre (0 = uniform, 1 = strongly centred).
    pub center_bias: f32,
}

impl Default for FractureOptions {
    fn default() -> Self {
        Self { chunks: 16, seed: 1, method: FractureMethod::Auto, margin: 0.001, interior_material: "Interior".into(), center_bias: 0.0 }
    }
}

impl FractureOptions {
    pub fn validate(&self) -> Result<()> {
        if !(2..=128).contains(&self.chunks) {
            bail!("chunks must be 2..128 (got {})", self.chunks);
        }
        if !(0.0..=0.05).contains(&self.margin) {
            bail!("margin must be 0..0.05 m");
        }
        if !(0.0..=1.0).contains(&self.center_bias) {
            bail!("centerBias must be 0..1");
        }
        if self.interior_material.trim().is_empty() || self.interior_material.len() > 64 {
            bail!("interiorMaterial must be 1..64 characters");
        }
        Ok(())
    }
}

/// Arguments for the `fracture` Blender recipe.
pub fn fracture_args(input: &Path, output: &Path, sidecar: &Path, o: &FractureOptions) -> Result<Value> {
    o.validate()?;
    Ok(json!({
        "input": input,
        "output": output,
        "sidecar": sidecar,
        "chunks": o.chunks,
        "seed": o.seed,
        "method": o.method,
        "margin": o.margin,
        "interiorMaterial": o.interior_material,
        "centerBias": o.center_bias,
    }))
}

/// One chunk reported by the recipe's sidecar (`<Name>_Fractured.chunks.json`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChunkInfo {
    pub name: String,
    /// m³ (closed meshes; open ones fall back to their bounds volume in the recipe).
    pub volume: f32,
    #[serde(default)]
    pub center: [f32; 3],
    #[serde(default)]
    pub triangles: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct DestructibleOptions {
    pub material: String,
    /// Health before breaking (damage units the runtime component receives).
    pub health: f32,
    /// Relative impact speed (m/s) that breaks it on collision (0 = only damage breaks it).
    pub impact_speed: f32,
    pub explosion_force: f32,
    pub explosion_radius: f32,
    /// Seconds before chunks start fading (0 = keep forever).
    pub chunk_lifetime: f32,
    pub min_chunk_mass: f32,
    pub max_chunk_mass: f32,
    /// Pre-instantiate this many fractured copies (pooling).
    pub pool: u32,
}

impl Default for DestructibleOptions {
    fn default() -> Self {
        Self { material: "wood".into(), health: 50.0, impact_speed: 8.0, explosion_force: 250.0, explosion_radius: 2.0, chunk_lifetime: 6.0, min_chunk_mass: 0.05, max_chunk_mass: 200.0, pool: 1 }
    }
}

impl DestructibleOptions {
    pub fn validate(&self) -> Result<()> {
        density_of(&self.material)?;
        if !(0.0..=1e6).contains(&self.health) || !(0.0..=200.0).contains(&self.impact_speed) {
            bail!("health 0..1e6 and impactSpeed 0..200 m/s");
        }
        if !(0.0..=1e5).contains(&self.explosion_force) || !(0.0..=50.0).contains(&self.explosion_radius) {
            bail!("explosionForce 0..1e5 and explosionRadius 0..50 m");
        }
        if !(0.0..=600.0).contains(&self.chunk_lifetime) || self.pool > 16 {
            bail!("chunkLifetime 0..600 s and pool 0..16");
        }
        if self.min_chunk_mass <= 0.0 || self.max_chunk_mass < self.min_chunk_mass {
            bail!("chunk mass range must be 0 < min ≤ max");
        }
        Ok(())
    }

    /// Chunk name → mass (kg).
    pub fn chunk_masses(&self, chunks: &[ChunkInfo]) -> Result<Vec<(String, f32)>> {
        let d = density_of(&self.material)?;
        Ok(chunks.iter().map(|c| (c.name.clone(), chunk_mass(c.volume, d, self.min_chunk_mass, self.max_chunk_mass))).collect())
    }

    /// Bridge arguments for `destructible_build`.
    pub fn bridge_args(&self, name: &str, intact: &str, fractured: &str, chunks: &[ChunkInfo]) -> Result<Value> {
        self.validate()?;
        let masses = self.chunk_masses(chunks)?;
        let total: f32 = masses.iter().map(|m| m.1).sum();
        Ok(json!({
            "name": name,
            "intact": intact,
            "fractured": fractured,
            "health": self.health,
            "impactSpeed": self.impact_speed,
            "explosionForce": self.explosion_force,
            "explosionRadius": self.explosion_radius,
            "chunkLifetime": self.chunk_lifetime,
            "pool": self.pool,
            "intactMass": r3(total),
            "chunkMasses": masses.iter().map(|(n, m)| json!({"name": n, "mass": r3(*m)})).collect::<Vec<_>>(),
            "defaultChunkMass": r3(chunk_mass(0.0, 0.0, self.min_chunk_mass, self.max_chunk_mass)),
        }))
    }
}

/// f32 → f64 rounded to 3 decimals (clean JSON numbers).
fn r3(v: f32) -> f64 {
    (v as f64 * 1000.0).round() / 1000.0
}

/// `Assets/…/Foo.fbx` → `Foo` (the prefab name).
pub fn asset_stem(path: &str) -> String {
    let file = path.rsplit('/').next().unwrap_or(path);
    let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
    let s: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' }).collect();
    if s.is_empty() {
        "Destructible".into()
    } else {
        s
    }
}

/// Prompt + one-task 3D Modeling blueprint for "fracture this model" (Quick-Edit fast path;
/// the FBX still goes through the Tier-2 asset review).
pub fn fracture_task(input: &str, chunks: u32, method: FractureMethod, seed: u64, material: &str) -> (String, crate::blueprint::FeatureBlueprint) {
    use crate::blueprint::{Architecture, BlueprintTask, FeatureBlueprint, ScopeEstimate, QUICK_EDIT_TASK};
    let method = serde_json::to_value(method).ok().and_then(|v| v.as_str().map(String::from)).unwrap_or_else(|| "auto".into());
    let prompt = format!(
        "Fracture `{input}` for a destructible prop: run fracture_mesh {{input: \"{input}\", chunks: {chunks}, method: \"{method}\", seed: {seed}}}. \
         Check the chunk count and warnings (re-run with a different seed or chunk count if chunks are slivers or the mesh was open), \
         then submit_for_review the _Fractured.fbx with its .chunks.json next to it. Note in your report that destructible_build \
         {{intact: \"{input}\", fractured: <accepted Assets path>, material: \"{material}\"}} is the next step."
    );
    let bp = FeatureBlueprint {
        title: format!("Fracture {}", asset_stem(input)),
        summary: prompt.clone(),
        activated_agents: vec![crate::Role::Modeling3d],
        architecture: Architecture { modules: vec![], event_channels: vec![], save_data_impact: "none".into(), integration_points: vec![] },
        assets: vec![],
        test_plan: vec![],
        tasks: vec![BlueprintTask { contract: Default::default(),
            id: QUICK_EDIT_TASK.into(),
            role: crate::Role::Modeling3d,
            title: format!("Fracture {} into {chunks} chunks", asset_stem(input)),
            detail: prompt.clone(),
            deps: vec![],
            produces_assets: vec![],
            consumes_assets: vec![],
            persona: None,
        }],
        risks: vec![],
        scope: ScopeEstimate { scripts: 0, models: 1, animations: 0, ui_screens: 0, sfx: 0 },
        critique: vec![],
        constraints: vec!["Fractured FBX + chunk sidecar only: no code or scene changes".into()],
        alternatives: vec![],
        gdd_sections: vec![],
    };
    (prompt, bp)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ragdoll_bone_table_and_masses() {
        for ext in [false, true] {
            let p = ragdoll_plan(&RagdollOptions { extremities: ext, ..Default::default() }).unwrap();
            p.validate().unwrap();
            assert_eq!(p.bones.len(), if ext { 15 } else { 11 });
            assert_eq!(p.bones[0].bone, "Hips");
            assert!(p.bones[0].joint.is_none(), "the root has no joint");
            let total: f32 = p.masses().iter().map(|m| m.1).sum();
            assert!((total - 70.0).abs() < 0.02, "{total}");
            // the torso is the heaviest body, the head heavier than an upper arm
            let m = |n: &str| p.masses().into_iter().find(|x| x.0 == n).unwrap().1;
            assert!(m("Spine") > m("Hips") && m("Hips") > m("LeftUpperLeg") && m("Head") > m("LeftUpperArm"));
            assert_eq!(m("LeftLowerLeg"), m("RightLowerLeg"), "symmetric");
            // knees and elbows only bend one way, like Unity's wizard
            let knee = p.bones.iter().find(|b| b.bone == "LeftLowerLeg").unwrap().joint.unwrap();
            assert_eq!((knee.low_twist, knee.high_twist, knee.swing1), (-80.0, 0.0, 0.0));
            let a = p.bridge_args("Player", None);
            assert_eq!(a["bones"].as_array().unwrap().len(), p.bones.len());
            assert_eq!(a["bones"][1]["massFraction"].as_f64().map(|v| v > 0.0), Some(true));
        }
        assert!(ragdoll_plan(&RagdollOptions { total_mass: 0.0, ..Default::default() }).is_err());
        let mut bad = ragdoll_plan(&RagdollOptions::default()).unwrap();
        bad.bones.swap(0, 1);
        assert!(bad.validate().unwrap_err().to_string().contains("before its parent"));
    }

    #[test]
    fn cloth_gradient_math() {
        let p = cloth_plan(ClothPreset::Cape);
        assert_eq!(p.coefficient(0.0), 0.0);
        assert_eq!(p.coefficient(p.pin_fraction), 0.0, "pinned band");
        assert!((p.coefficient(1.0) - p.max_distance).abs() < 1e-6, "free edge gets the max");
        let mid = p.coefficient(0.5);
        assert!(mid > 0.0 && mid < p.max_distance);
        // monotonic
        let mut last = -1.0;
        for i in 0..=20 {
            let c = p.coefficient(i as f32 / 20.0);
            assert!(c >= last);
            last = c;
        }
        // top anchor: the highest vertex is pinned, the lowest swings the most
        let verts = [[0.0, 1.0, 0.0], [0.0, 0.5, 0.0], [0.0, 0.0, 0.0]];
        let c = p.coefficients(&verts);
        assert_eq!(c[0], 0.0);
        assert!(c[1] > 0.0 && c[2] > c[1] && (c[2] - p.max_distance).abs() < 1e-6);
        // flag: pinned at the pole (min x)
        let f = cloth_plan(ClothPreset::Flag);
        let c = f.coefficients(&[[-1.0, 0.0, 0.0], [1.0, 0.0, 0.0]]);
        assert_eq!(c[0], 0.0);
        assert!((c[1] - f.max_distance).abs() < 1e-6);
        assert!(f.coefficients(&[]).is_empty());
        for pr in ClothPreset::ALL {
            let pl = cloth_plan(pr);
            assert!(pl.pin_fraction < 1.0 && pl.max_distance > 0.0 && (0.0..=1.0).contains(&pl.stretching_stiffness));
            let a = pl.bridge_args("Hero/Cape", None);
            assert_eq!(a["capsules"].as_array().unwrap().len(), pl.capsules.len());
        }
        assert_eq!(ClothPreset::parse("Cloak").unwrap(), ClothPreset::Cape);
        assert!(ClothPreset::parse("sail").is_err());
    }

    #[test]
    fn chunk_mass_from_volume() {
        let stone = density_of("Stone").unwrap();
        assert_eq!(chunk_mass(0.001, stone, 0.05, 100.0), 2.4);
        assert_eq!(chunk_mass(1e-7, stone, 0.05, 100.0), 0.05, "slivers get the minimum");
        assert_eq!(chunk_mass(10.0, stone, 0.05, 100.0), 100.0, "huge chunks are capped");
        assert_eq!(chunk_mass(-1.0, stone, 0.05, 100.0), 0.05);
        assert!(density_of("unobtainium").is_err());
        let o = DestructibleOptions { material: "wood".into(), ..Default::default() };
        let chunks = vec![ChunkInfo { name: "Chunk_000".into(), volume: 0.002, center: [0.0; 3], triangles: 40 }, ChunkInfo { name: "Chunk_001".into(), volume: 0.003, center: [0.0; 3], triangles: 50 }];
        let a = o.bridge_args("Crate", "Assets/Props/Crate.fbx", "Assets/Props/Crate_Fractured.fbx", &chunks).unwrap();
        assert_eq!(a["chunkMasses"][0]["mass"], 1.4);
        assert_eq!(a["chunkMasses"][1]["mass"], 2.1);
        assert_eq!(a["intactMass"], 3.5);
        assert!(DestructibleOptions { pool: 99, ..Default::default() }.validate().is_err());
    }

    /// `destructible_build` sets these serialized fields by name — keep them in sync with the kit.
    #[test]
    fn destructible_fields_match_the_starter_kit() {
        let kit = studio_templates::starter_kit("physics-fx").expect("physics-fx kit");
        let files = kit.files();
        let src = files.iter().find(|(p, _)| p.ends_with("Destructible.cs")).map(|(_, b)| String::from_utf8_lossy(b).into_owned()).unwrap();
        for f in ["public GameObject fracturedPrefab", "public float health", "public float impactSpeed", "public float explosionForce", "public float explosionRadius", "public float chunkLifetime", "public int poolSize"] {
            assert!(src.contains(f), "Destructible.cs lacks `{f}`");
        }
        assert!(src.contains("namespace Game.Starter.PhysicsFx"), "the bridge resolves Game.Starter.PhysicsFx.Destructible");
        assert!(files.iter().any(|(p, _)| p.ends_with("RagdollController.cs")));
    }

    #[test]
    fn fracture_arguments() {
        let o = FractureOptions { chunks: 24, seed: 9, method: FractureMethod::Bisect, ..Default::default() };
        let a = fracture_args(Path::new("/w/in.fbx"), Path::new("/w/out.fbx"), Path::new("/w/out.chunks.json"), &o).unwrap();
        assert_eq!(a["chunks"], 24);
        assert_eq!(a["method"], "bisect");
        assert_eq!(a["sidecar"], "/w/out.chunks.json");
        assert!(fracture_args(Path::new("a"), Path::new("b"), Path::new("c"), &FractureOptions { chunks: 1, ..Default::default() }).is_err());
        assert!(fracture_args(Path::new("a"), Path::new("b"), Path::new("c"), &FractureOptions { chunks: 500, ..Default::default() }).is_err());
        assert_eq!(asset_stem("Assets/Art/Big Crate.fbx"), "Big_Crate");
        let (prompt, bp) = fracture_task("Assets/Art/Crate.fbx", 12, FractureMethod::Bisect, 3, "wood");
        assert!(prompt.contains("fracture_mesh") && prompt.contains("\"bisect\"") && prompt.contains("chunks: 12"));
        assert_eq!(bp.tasks.len(), 1);
        assert_eq!(bp.tasks[0].role, crate::Role::Modeling3d);
    }
}
