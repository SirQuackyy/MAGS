//! Shared, isolated Unity importer for exact asset snapshots.
use anyhow::{ensure, Context, Result};
use gpui::RenderImage;
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use studio_core::review::forge::{self, SCRATCH_EDITOR};
use studio_core::unity::{CallOptions, UnityBridge};

mod failure;
pub(super) use failure::{is_storage_full, STORAGE_FULL_MESSAGE};

pub(super) struct MipPreview {
    pub level: u32,
    pub width: u32,
    pub height: u32,
    pub image: Arc<RenderImage>,
}

pub(super) struct Import {
    pub properties: Value,
    pub mips: Vec<MipPreview>,
}

pub(super) async fn measure(
    bytes: &[u8],
    metadata: Option<&[u8]>,
    resources: &std::collections::BTreeMap<String, Vec<u8>>,
    ext: &str,
    sha256: &str,
    editor_path: Option<PathBuf>,
) -> Result<Value> {
    Ok(
        import_asset(bytes, metadata, resources, ext, sha256, editor_path, false)
            .await?
            .properties,
    )
}

pub(super) async fn capture_mips(
    input: &studio_core::review::unity_comparison::Input,
    editor_path: Option<PathBuf>,
) -> Result<Import> {
    import_asset(
        &input.bytes,
        input.metadata.as_deref(),
        &input.resources,
        "png",
        &input.sha256,
        editor_path,
        true,
    )
    .await
}

async fn import_asset(
    bytes: &[u8],
    metadata: Option<&[u8]>,
    resources: &std::collections::BTreeMap<String, Vec<u8>>,
    ext: &str,
    sha256: &str,
    editor_path: Option<PathBuf>,
    capture_mips: bool,
) -> Result<Import> {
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
    let mut args = json!({
        "token": token, "path": relative, "sha256": sha256, "resources": hashes,
    });
    // A disposable import runs offline. On the target Editor, a blocked
    // Analytics callback can crash shutdown after the import receipt is written.
    let flags = [
        "-magsForgeScratch",
        &token,
        "-job-worker-count",
        "2",
        "-disableUnityAnalytics",
    ];
    let response = if capture_mips {
        args["mipPreview"] = true.into();
        bridge
            .call_batch_graphics_env("forge_preflight", args, &opts, &child_env, &flags)
            .await
    } else {
        bridge
            .call_batch_env("forge_preflight", args, &opts, &child_env, &flags)
            .await
    };
    let mut result = response
        .and_then(|response| response.into_result())
        .map_err(|error| failure::classify(error, &scratch))?;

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
    let mips = if capture_mips {
        let frames = read_mips(&scratch, &result)?;
        let properties = result
            .as_object_mut()
            .context("Missing import properties")?;
        for field in ["mipCaptures", "captureGraphics", "captureColorSpace"] {
            properties.remove(field);
        }
        frames
    } else {
        Vec::new()
    };
    Ok(Import {
        properties: result,
        mips,
    })
}

const MAX_MIP_EDGE: u32 = 256;
const MAX_MIP_BYTES: u64 = 384 * 1024;

#[derive(Deserialize)]
struct MipReceipt {
    level: u32,
    width: u32,
    height: u32,
    bytes: u64,
    sha256: String,
}

fn read_mips(scratch: &Path, receipt: &Value) -> Result<Vec<MipPreview>> {
    let dimension = |key: &str| -> Result<u32> {
        receipt[key]
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .filter(|n| *n > 0)
            .context("Missing imported texture dimensions")
    };
    ensure!(
        receipt["type"] == "Texture2D",
        "Expected an imported texture"
    );
    let (width, height, count) = (
        dimension("width")?,
        dimension("height")?,
        dimension("mipLevels")?,
    );
    let edge = width.max(height);
    ensure!(
        count <= u32::BITS - edge.leading_zeros(),
        "Invalid imported mip count"
    );
    let first = (0..count)
        .find(|level| edge >> level <= MAX_MIP_EDGE)
        .context("No native mip fits the preview bounds")?;
    let captures = receipt["mipCaptures"]
        .as_array()
        .context("Missing Unity mip captures")?;
    ensure!(
        captures.len() == (count - first) as usize && captures.len() <= 9,
        "Unity returned an incomplete mip chain"
    );

    let library = scratch.join("Library");
    let folder = library.join("MagsForgeMipPreview");
    for path in [&library, &folder] {
        ensure!(
            fs::symlink_metadata(path)?.file_type().is_dir(),
            "Invalid mip output directory"
        );
    }
    captures
        .iter()
        .zip(first..count)
        .map(|(capture, level)| {
            let frame: MipReceipt = serde_json::from_value(capture.clone())?;
            ensure!(
                frame.level == level
                    && frame.width == (width >> level).max(1)
                    && frame.height == (height >> level).max(1)
                    && (32..=MAX_MIP_BYTES).contains(&frame.bytes),
                "Invalid imported mip receipt"
            );
            let path = folder.join(format!("mip-{level}.png"));
            let meta = fs::symlink_metadata(&path)?;
            ensure!(
                meta.is_file() && meta.len() == frame.bytes,
                "Invalid mip preview file"
            );
            let mut bytes = Vec::with_capacity(frame.bytes as usize);
            fs::File::open(path)?
                .take(frame.bytes + 1)
                .read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() as u64 == frame.bytes && forge::digest(&bytes) == frame.sha256,
                "Unity mip preview contents changed"
            );
            let mut reader = image::ImageReader::with_format(
                std::io::Cursor::new(bytes),
                image::ImageFormat::Png,
            );
            let mut limits = image::Limits::default();
            limits.max_image_width = Some(frame.width);
            limits.max_image_height = Some(frame.height);
            limits.max_alloc = Some(1024 * 1024);
            reader.limits(limits);
            let decoded = reader.decode()?;
            ensure!(
                (decoded.width(), decoded.height()) == (frame.width, frame.height),
                "Unity mip image dimensions changed"
            );
            let mut bgra = decoded.into_rgba8();
            for pixel in bgra.pixels_mut() {
                pixel.0.swap(0, 2);
            }
            Ok(MipPreview {
                level,
                width: frame.width,
                height: frame.height,
                image: Arc::new(RenderImage::new(vec![image::Frame::new(bgra)])),
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{codecs::png::PngEncoder, ImageEncoder};

    fn receipt(folder: &Path) -> Value {
        let outputs = folder.join("Library/MagsForgeMipPreview");
        fs::create_dir_all(&outputs).unwrap();
        let mut captures = Vec::new();
        for (level, width) in [(1, 256), (2, 128)] {
            let mut png = Vec::new();
            let pixels = [70, 22, 9, 128].repeat(width as usize * 2);
            PngEncoder::new(&mut png)
                .write_image(&pixels, width, 2, image::ExtendedColorType::Rgba8)
                .unwrap();
            fs::write(outputs.join(format!("mip-{level}.png")), &png).unwrap();
            captures.push(json!({
                "level": level, "width": width, "height": if level == 1 { 2 } else { 1 },
                "bytes": png.len(), "sha256": forge::digest(&png),
            }));
        }
        json!({
            "type": "Texture2D", "width": 512, "height": 4, "mipLevels": 3,
            "mipCaptures": captures,
        })
    }

    #[test]
    fn checks_mip_chain_and_decodes_only_receipted_native_dimensions() {
        let scratch = tempfile::tempdir().unwrap();
        let mut doc = receipt(scratch.path());
        // The second image has a valid digest but contains one extra row.
        assert!(read_mips(scratch.path(), &doc).is_err());
        let mut png = Vec::new();
        PngEncoder::new(&mut png)
            .write_image(
                &[70, 22, 9, 128].repeat(128),
                128,
                1,
                image::ExtendedColorType::Rgba8,
            )
            .unwrap();
        fs::write(
            scratch.path().join("Library/MagsForgeMipPreview/mip-2.png"),
            &png,
        )
        .unwrap();
        doc["mipCaptures"][1]["bytes"] = json!(png.len());
        doc["mipCaptures"][1]["sha256"] = json!(forge::digest(&png));
        let previews = read_mips(scratch.path(), &doc).unwrap();
        assert_eq!(
            previews
                .iter()
                .map(|f| (f.level, f.width, f.height))
                .collect::<Vec<_>>(),
            [(1, 256, 2), (2, 128, 1)]
        );
        doc["mipCaptures"][1]["sha256"] = json!("different");
        assert!(read_mips(scratch.path(), &doc).is_err());
        doc["mipCaptures"].as_array_mut().unwrap().pop();
        assert!(read_mips(scratch.path(), &doc).is_err());
    }
}
