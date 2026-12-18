//! Shared, isolated Unity importer for exact asset snapshots.
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use std::{
    fs,
    path::{Path, PathBuf},
    time::Duration,
};
use studio_core::review::forge::{self, SCRATCH_EDITOR};
use studio_core::unity::{CallOptions, UnityBridge};

pub(super) async fn measure(
    bytes: &[u8],
    metadata: Option<&[u8]>,
    resources: &std::collections::BTreeMap<String, Vec<u8>>,
    ext: &str,
    sha256: &str,
    editor_path: Option<PathBuf>,
) -> Result<Value> {
    ensure!(
        matches!(ext, "glb" | "gltf" | "png" | "wav"),
        "Unsupported scratch asset"
    );
    let mut folders = tempfile::Builder::new();
    folders.prefix("mags-forge-check-").rand_bytes(16);
    // Bee builds a Unix socket path below TMPDIR. On macOS that address has
    // a 104-byte limit, independent of the scratch project's asset paths.
    #[cfg(target_os = "macos")]
    let temp = folders.tempdir_in("/private/tmp")?;
    #[cfg(not(target_os = "macos"))]
    let temp = folders.tempdir()?;
    let scratch = studio_core::guard::dunce_canonical(temp.path());
    #[cfg(target_os = "macos")]
    let child_env = vec![(
        "TMPDIR".to_owned(),
        scratch
            .to_str()
            .context("Invalid scratch directory path")?
            .to_owned(),
    )];
    #[cfg(not(target_os = "macos"))]
    let child_env = Vec::new();
    let token = forge::digest(scratch.as_os_str().as_encoded_bytes())[..32].to_owned();
    let relative = format!("Assets/_Project/forge/Candidate.{ext}");
    let model = scratch.join(&relative);
    let settings = scratch.join("ProjectSettings");
    fs::create_dir_all(model.parent().context("Missing scratch asset directory")?)?;
    fs::create_dir(&settings)?;
    fs::create_dir(scratch.join("Packages"))?;
    fs::write(scratch.join(".mags-forge-scratch"), &token)?;
    fs::write(&model, bytes)?;
    if let Some(metadata) = metadata {
        fs::write(scratch.join(format!("{relative}.meta")), metadata)?;
    }
    let linked = if matches!(ext, "glb" | "gltf") {
        studio_core::review::resources::gltf_review_resources_from_slice(bytes)?
    } else {
        Vec::new()
    };
    ensure!(
        linked.iter().all(|path| {
            path.to_str()
                .is_some_and(|name| resources.contains_key(name))
        }),
        "The staged model needs a verified copy of every linked file."
    );
    let parent = model.parent().context("Missing candidate folder")?;
    for (name, content) in resources {
        let asset_name = name.strip_suffix(".meta").unwrap_or(name);
        ensure!(
            linked.iter().any(|path| path.as_os_str() == asset_name)
                && Path::new(name)
                    .file_name()
                    .is_some_and(|file| file == name.as_str())
                && matches!(
                    Path::new(asset_name).extension().and_then(|e| e.to_str()),
                    Some("bin" | "png" | "jpg" | "jpeg")
                ),
            "Unexpected scratch dependency"
        );
        fs::write(parent.join(name), content)?;
    }
    let hashes = studio_core::review::unity_comparison::resource_hashes(resources);
    fs::write(
        settings.join("ProjectVersion.txt"),
        format!("m_EditorVersion: {SCRATCH_EDITOR}\n"),
    )?;
    fs::write(
        scratch.join("Packages/manifest.json"),
        include_bytes!("project/variants/scratch-packages.json"),
    )?;
    studio_core::unity_meta::update_bridge_package(&scratch)?;

    let bridge = UnityBridge::new(&scratch, editor_path);
    let opts = CallOptions {
        timeout: Duration::from_secs(45),
        role: "studio".into(),
        allow_batch: true,
    };
    let result = bridge
        .call_batch_env(
            "forge_preflight",
            json!({
                "token": token, "path": relative, "sha256": sha256, "resources": hashes,
            }),
            &opts,
            &child_env,
            &["-magsForgeScratch", &token, "-job-worker-count", "2"],
        )
        .await?
        .into_result()?;

    let meta = scratch.join(format!("{relative}.meta"));
    let guid = super::project::settings::identity(&scratch, Path::new(&relative));
    ensure!(
        result["token"] == token
            && result["path"] == relative
            && result["unityVersion"] == SCRATCH_EDITOR
            && result["sha256"] == sha256
            && result["metadata"] == forge::digest(&fs::read(meta)?)
            && result["guid"].as_str() == guid.as_deref()
            && guid.is_some()
            && (hashes.is_empty() && result.get("resources").is_none()
                || result["resources"] == serde_json::to_value(&hashes)?)
            && forge::digest(&fs::read(&model)?) == sha256,
        "Unity returned an unverified scratch import."
    );
    for (name, expected) in hashes {
        ensure!(
            forge::digest(&fs::read(parent.join(name))?) == expected,
            "A scratch dependency changed during import."
        );
    }
    ensure!(
        result["usable"] == true,
        "Unity could not load the staged asset."
    );
    Ok(result)
}
