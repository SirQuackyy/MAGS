//! Auto-LOD. `.glb` / `.gltf` models (the meshoptimizer capability's pipeline: Unity imports
//! them with glTFast) get LOD1/LOD2 written next to the source by gltfpack's simplifier
//! (`-si`), then the bridge's `lod_group_create` builds a prefab with a LODGroup. FBX models are
//! decimated by the 3D agent's `blender_batch decimate_lods` recipe instead (`<name>_LOD0..n`
//! meshes inside one FBX, which Unity turns into a LODGroup on import).

use anyhow::{bail, ensure, Context, Result};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// Default simplification ratios for LOD1, LOD2.
pub const RATIOS: &[f64] = &[0.5, 0.2];
/// Screen-relative transition heights for LOD0, LOD1, LOD2 (then culled).
pub const HEIGHTS: &[f64] = &[0.6, 0.25, 0.06];

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case", tag = "method")]
pub enum LodPlan {
    /// gltfpack simplification of a glTF model (meshoptimizer capability enabled + installed).
    Gltfpack { outputs: Vec<(f64, String)> },
    /// Use the Blender `decimate_lods` recipe (FBX / OBJ / blend sources).
    Blender { hint: String },
    Unsupported { reason: String },
}

/// `Assets/X/Rock.glb` → `[(0.5, Assets/X/Rock_LOD1.glb), (0.2, Assets/X/Rock_LOD2.glb)]`.
pub fn lod_outputs(rel: &str, ratios: &[f64]) -> Vec<(f64, String)> {
    let (stem, ext) = rel.rsplit_once('.').unwrap_or((rel, "glb"));
    ratios.iter().enumerate().map(|(i, r)| (*r, format!("{stem}_LOD{}.{ext}", i + 1))).collect()
}

/// Decide how a model gets LODs.
pub fn plan(rel: &str, meshopt_enabled: bool, gltfpack_available: bool) -> LodPlan {
    let ext = rel.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    match ext.as_str() {
        "glb" | "gltf" if meshopt_enabled && gltfpack_available => LodPlan::Gltfpack { outputs: lod_outputs(rel, RATIOS) },
        "glb" | "gltf" if !meshopt_enabled => LodPlan::Unsupported { reason: "enable the meshoptimizer capability (Settings → Capabilities) to simplify .glb models".into() },
        "glb" | "gltf" => LodPlan::Unsupported { reason: "gltfpack is not installed (Settings → Capabilities → meshoptimizer → Install)".into() },
        "fbx" | "obj" | "blend" => LodPlan::Blender { hint: format!("ask the 3D Modeling agent to run blender_batch decimate_lods on `{rel}` (ratios 1, {}, {}) — Unity builds the LODGroup from the _LOD0.._LOD2 meshes on import", RATIOS[0], RATIOS[1]) },
        _ => LodPlan::Unsupported { reason: format!("no LOD pipeline for .{ext} files") },
    }
}

/// gltfpack arguments for one LOD: the project's import compression (`-cc` etc. via
/// [`crate::capabilities::gltfpack_args`]) plus `-si <ratio>`; `-sa` lets low ratios through
/// even when topology limits a precise simplification.
pub fn gltfpack_lod_args(input: &Path, output: &Path, ratio: f64, compression_mode: &str) -> Vec<String> {
    let mut a = crate::capabilities::gltfpack_args(input, output, compression_mode, "none");
    a.push("-si".into());
    a.push(format!("{ratio}"));
    if ratio < 0.3 {
        a.push("-sa".into());
    }
    a
}

#[path = "lod_review.rs"]
mod review;
pub use review::LodReview;

async fn pack(exe: &Path, output: &Path, args: &[String]) -> Result<()> {
    let result = tokio::time::timeout(
        std::time::Duration::from_secs(300),
        studio_proc::tokio_command(exe).args(args).kill_on_drop(true).output(),
    )
    .await
    .context("gltfpack timed out")??;
    ensure!(
        result.status.success() && output.is_file(),
        "gltfpack failed: {}",
        String::from_utf8_lossy(&result.stderr).lines().last().unwrap_or_default()
    );
    Ok(())
}

/// Run gltfpack for every LOD of `rel` (a project-relative `.glb`/`.gltf`). Existing LOD files
/// are never overwritten. Returns the written project-relative paths.
pub async fn generate_gltf_lods(project: &Path, rel: &str, compression_mode: &str) -> Result<Vec<String>> {
    if !rel.starts_with("Assets/") || rel.contains("..") {
        bail!("`{rel}` must be a model under Assets/");
    }
    let exe = crate::capabilities::gltfpack_exe().context("gltfpack is not installed (Settings → Capabilities → meshoptimizer → Install)")?;
    let input = project.join(rel);
    if !input.is_file() {
        bail!("`{rel}` not found");
    }
    let mut written = vec![];
    for (ratio, out_rel) in lod_outputs(rel, RATIOS) {
        let out: PathBuf = project.join(&out_rel);
        if out.exists() {
            bail!("`{out_rel}` already exists — delete it first to regenerate");
        }
        let args = gltfpack_lod_args(&input, &out, ratio, compression_mode);
        if let Err(error) = pack(&exe, &out, &args).await {
            let _ = std::fs::remove_file(&out);
            return Err(error);
        }
        written.push(out_rel);
    }
    Ok(written)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plans_and_args() {
        assert_eq!(lod_outputs("Assets/_Project/Models/Rock.glb", RATIOS), vec![(0.5, "Assets/_Project/Models/Rock_LOD1.glb".to_string()), (0.2, "Assets/_Project/Models/Rock_LOD2.glb".to_string())]);
        assert!(matches!(plan("Assets/R.glb", true, true), LodPlan::Gltfpack { .. }));
        assert!(matches!(plan("Assets/R.glb", false, true), LodPlan::Unsupported { .. }));
        assert!(matches!(plan("Assets/R.gltf", true, false), LodPlan::Unsupported { reason } if reason.contains("not installed")));
        assert!(matches!(plan("Assets/R.FBX", true, true), LodPlan::Blender { .. }));
        assert!(matches!(plan("Assets/R.ma", true, true), LodPlan::Unsupported { .. }));
        let a = gltfpack_lod_args(Path::new("in.glb"), Path::new("out.glb"), 0.2, "cc");
        assert_eq!(&a[..4], &["-i", "in.glb", "-o", "out.glb"]);
        assert!(a.contains(&"-cc".to_string()) && a.ends_with(&["-si".to_string(), "0.2".into(), "-sa".into()]));
        let b = gltfpack_lod_args(Path::new("in.glb"), Path::new("out.glb"), 0.5, "none");
        assert!(!b.contains(&"-cc".to_string()) && b.ends_with(&["-si".to_string(), "0.5".into()]));
    }
}
