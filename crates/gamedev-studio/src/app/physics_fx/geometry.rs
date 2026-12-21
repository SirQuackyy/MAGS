use super::{reviewed_file, DestructionPreview};
use crate::app::lighting::to_render_image;
use anyhow::{ensure, Context as _, Result};
use gpui::RenderImage;
use std::{path::Path, sync::Arc};
use studio_mesh::{anim, load_scene, Previewer, RenderParams, Scene};

pub(super) const ANGLES: [f32; 4] = [30.0, 120.0, 210.0, 300.0];
type Frames = [Arc<RenderImage>; ANGLES.len()];

pub(super) struct Comparison {
    pub(super) intact: Frames,
    pub(super) fractured: Frames,
}

impl Comparison {
    pub(super) fn load(root: &Path, plan: &DestructionPreview) -> Result<Self> {
        let scratch = tempfile::tempdir()?;
        let load = |relative: &str, field: &str| -> Result<Scene> {
            let (bytes, hash) =
                reviewed_file(root, relative, 64 << 20, false)?.context("Missing model input")?;
            ensure!(
                plan.args["reviewedInputs"][field].as_str() == Some(hash.as_str()),
                "Reviewed model changed. Preview the prefab plan again."
            );
            let model = Path::new(relative);
            let name = model.file_name().context("Missing model filename")?;
            let extension = model.extension().and_then(|ext| ext.to_str()).unwrap_or("");
            ensure!(
                extension.eq_ignore_ascii_case("fbx") || extension.eq_ignore_ascii_case("glb"),
                "Model comparison supports standalone FBX and GLB files"
            );
            if extension.eq_ignore_ascii_case("glb") {
                ensure!(
                    studio_core::review::resources::gltf_review_resources_from_slice(&bytes)?
                        .is_empty(),
                    "Model comparison requires a self-contained GLB"
                );
            }
            let folder = scratch.path().join(field);
            std::fs::create_dir(&folder)?;
            let snapshot = folder.join(name);
            std::fs::write(&snapshot, bytes)?;
            load_scene(&snapshot).with_context(|| format!("Cannot preview {relative}"))
        };
        let intact = load(&plan.intact, "intact")?;
        let fractured = load(&plan.fractured, "fractured")?;
        let bounds = |scene: &Scene| -> Result<([f32; 3], [f32; 3])> {
            ensure!(
                (1..=200_000).contains(&scene.triangle_count()),
                "Model comparison requires between 1 and 200,000 triangles per model"
            );
            let (min, max) = anim::pose_bounds(scene, &anim::rest_pose(scene))
                .context("No visible model bounds")?;
            let span = max - min;
            ensure!(
                min.is_finite()
                    && max.is_finite()
                    && (max + min).is_finite()
                    && span.length_squared().is_finite()
                    && span.length_squared() > 0.,
                "Invalid model bounds"
            );
            Ok((min.to_array(), max.to_array()))
        };
        let (a_min, a_max) = bounds(&intact)?;
        let (b_min, b_max) = bounds(&fractured)?;
        let min: [f32; 3] = std::array::from_fn(|axis| a_min[axis].min(b_min[axis]));
        let max: [f32; 3] = std::array::from_fn(|axis| a_max[axis].max(b_max[axis]));
        let span_squared: f32 = min.iter().zip(max).map(|(lo, hi)| (hi - lo).powi(2)).sum();
        ensure!(
            span_squared.is_finite()
                && span_squared > 0.
                && min.iter().zip(max).all(|(lo, hi)| (lo + hi).is_finite()),
            "Invalid combined model bounds"
        );
        let frame_bounds = Some((min, max));
        let mut renderer = Previewer::new(true);
        let mut render = |scene: &Scene, wireframe| -> Result<Frames> {
            let mut frames = Vec::with_capacity(ANGLES.len());
            for yaw_deg in ANGLES {
                frames.push(to_render_image(renderer.render(
                    scene,
                    &RenderParams {
                        width: 320,
                        height: 240,
                        yaw_deg,
                        wireframe,
                        hide_maps: true,
                        show_grid: false,
                        frame_bounds,
                        ..Default::default()
                    },
                )?));
            }
            frames
                .try_into()
                .ok()
                .context("Incomplete model comparison")
        };
        Ok(Self {
            intact: render(&intact, false)?,
            fractured: render(&fractured, true)?,
        })
    }
}
