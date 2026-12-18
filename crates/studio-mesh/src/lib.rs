//! `studio-mesh` — 3D asset tooling for MAGS.
//!
//! * [`scene`] — load `.glb`/`.gltf` (gltf crate) and `.fbx` (ufbx) into one
//!   model in meters, +Y up, +Z forward.
//! * [`anim`] — clip sampling, pose evaluation, CPU skinning, loop-seam checks.
//! * [`audit`] — `mesh_budget_and_rig_auditor`: tri/material/texture/bone
//!   budgets per tier, UVs, frozen scale, bottom-center pivot, humanoid naming.
//! * [`render`] — headless wgpu preview (offscreen + readback) with a CPU
//!   rasterizer fallback: turntable, wireframe, skeleton overlay, 1 m grid/ruler.
//! * [`contact_sheet`] — `animation_contact_sheet_renderer`: per-clip
//!   multi-angle 0/25/50/75/100 % keyframe PNG grids.

pub mod anim;
mod base_maps;
pub mod audit;
pub mod contact_sheet;
pub mod font;
pub mod render;
pub mod scene;
mod review_resources;
pub use review_resources::{gltf_review_resources, gltf_review_resources_from_slice};
pub mod topology;

pub use anim::{loop_seam_error, sample_pose, skin_positions, LoopSeamError, Pose};
pub use audit::{audit, audit_scene, AssetTier, AuditBudget, AuditReport, Issue, Severity};
pub use contact_sheet::{render_contact_sheets, ContactSheetOptions, ContactSheetReport, SheetInfo, ViewAngle};
pub use render::{Previewer, RenderParams};
pub use scene::{load_scene, Scene, SourceFormat};

#[cfg(test)]
mod send_tests {
    fn assert_send<T: Send>() {}

    #[test]
    fn previewer_and_scene_are_send() {
        assert_send::<crate::Previewer>();
        assert_send::<crate::Scene>();
    }
}
