//! The desktop stages exact standalone GLB variants outside Unity's Assets
//! folder. A preview or cancel never publishes an asset.

use super::{lod_outputs, pack, RATIOS};
use crate::review::{resources::lod_glb_resources, sha256_file};
use anyhow::{ensure, Context, Result};
use std::{fs, io, path::{Component, Path, PathBuf}};

pub struct LodReview {
    scratch: tempfile::TempDir,
    project: PathBuf,
    variants: Vec<Variant>,
    previews: Vec<crate::tool_preview::Asset>,
    pub source: String,
    pub prefab: String,
}

struct Variant {
    destination: String,
    file: PathBuf,
    hash: String,
}

impl LodReview {
    pub async fn prepare(project: &Path, source: String, compression: &str) -> Result<Self> {
        let exe = crate::capabilities::gltfpack_exe().context("Install gltfpack in Settings → Capabilities → meshoptimizer.")?;
        Self::prepare_with(project, source, compression, &exe).await
    }

    async fn prepare_with(project: &Path, source: String, compression: &str, exe: &Path) -> Result<Self> {
        let project = project.canonicalize()?;
        let stem = source.rsplit_once('.')
            .filter(|(_, extension)| extension.eq_ignore_ascii_case("glb"))
            .map(|(stem, _)| stem)
            .context("Use a self-contained GLB for interactive LOD review.")?;
        let prefab = format!("{stem}_LODs.prefab");
        let input = asset_path(&project, &source)?;
        let source_hash = sha256_file(&input)?;
        let outputs = lod_outputs(&source, RATIOS);
        for dest in std::iter::once(&prefab).chain(outputs.iter().map(|(_, name)| name)) {
            vacant(&asset_path(&project, dest)?)?;
        }
        let local = project.join(".gamedev-studio");
        match fs::create_dir(&local) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error.into()),
        }
        ensure!(local.symlink_metadata()?.is_dir(), "LOD preview directory is redirected");
        let scratch = tempfile::Builder::new().prefix("lod-review-").tempdir_in(local)?;
        let original = scratch.path().join("LOD0.glb");
        fs::copy(&input, &original)?;
        ensure!(sha256_file(&original)? == source_hash, "The GLB changed while preparing the review.");
        ensure!(
            lod_glb_resources(&original)?.is_empty(),
            "This GLB references other files. Export a self-contained GLB before reviewing LODs."
        );
        let mut review = Self {
            scratch, project, prefab, source, variants: Vec::new(), previews: Vec::new(),
        };
        review.variants.push(Variant { destination: review.source.clone(), file: original, hash: source_hash });
        for (index, (ratio, destination)) in outputs.into_iter().enumerate() {
            let file = review.scratch.path().join(format!("apply-LOD{}.glb", index + 1));
            let args = super::gltfpack_lod_args(&review.variants[0].file, &file, ratio, compression);
            pack(exe, &file, &args).await?;
            review.variants.push(Variant { destination, hash: sha256_file(&file)?, file });
        }
        for (index, variant) in review.variants.iter().enumerate() {
            // Decode the exact candidate without a second simplification pass.
            // Unquantized positions let the built-in geometry viewer open it.
            let view = review.scratch.path().join(format!("Preview-LOD{index}.glb"));
            let mut args = crate::capabilities::gltfpack_args(&variant.file, &view, "none", "none");
            args.push("-noq".into());
            pack(exe, &view, &args).await?;
            review.previews.push(crate::tool_preview::Asset {
                relative: view.strip_prefix(&review.project)?.to_owned(),
                sha256: sha256_file(&view)?,
            });
        }
        review.check()?;
        Ok(review)
    }

    pub fn previews(&self) -> Vec<crate::tool_preview::Asset> {
        self.previews.clone()
    }

    pub fn targets(&self) -> impl Iterator<Item = (&str, &str)> {
        self.variants.iter().map(|v| (v.destination.as_str(), v.hash.as_str()))
    }

    fn check(&self) -> Result<()> {
        ensure!(
            sha256_file(&asset_path(&self.project, &self.source)?)? == self.variants[0].hash,
            "The source GLB changed. Prepare a new review."
        );
        vacant(&asset_path(&self.project, &self.prefab)?)?;
        for v in &self.variants[1..] {
            vacant(&asset_path(&self.project, &v.destination)?)?;
            ensure!(sha256_file(&v.file)? == v.hash, "A staged LOD changed. Prepare a new review.");
        }
        Ok(())
    }

    /// Prepare all writes before installing any file. Exact destination names
    /// fail closed if Unity or another window creates a file after review.
    pub fn publish_variants(&self) -> Result<()> {
        self.check()?;
        let mut pending = Vec::new();
        for v in &self.variants[1..] {
            let path = asset_path(&self.project, &v.destination)?;
            // Dot-prefixed staging files are ignored by Unity's importer.
            let mut file = tempfile::Builder::new().prefix(".mags-lod-")
                .tempfile_in(path.parent().context("Missing LOD directory")?)?;
            io::copy(&mut fs::File::open(&v.file)?, file.as_file_mut())?;
            file.as_file().sync_all()?;
            ensure!(sha256_file(file.path())? == v.hash, "A staged LOD changed. Prepare a new review.");
            pending.push((path, file));
        }
        self.check()?;
        let mut published = Vec::new();
        for (path, file) in pending {
            file.persist_noclobber(&path).map_err(|error| {
                anyhow::anyhow!("Couldn't publish {}: {}. Published variants: {}.",
                    path.file_name().unwrap_or_default().to_string_lossy(), error.error,
                    if published.is_empty() { "none".to_owned() } else { published.join(", ") })
            })?;
            published.push(path.file_name().unwrap_or_default().to_string_lossy().into_owned());
        }
        Ok(())
    }
}

fn asset_path(project: &Path, relative: &str) -> Result<PathBuf> {
    ensure!(
        !relative.contains(['\\', ':'])
            && !relative.chars().any(char::is_control),
        "LOD assets must be under Assets/"
    );
    let names = relative.strip_prefix("Assets/").context("LOD assets must be under Assets/")?;
    let path = Path::new(names);
    ensure!(
        !names.is_empty() && names.split('/').all(|name| !matches!(name, "" | "." | ".."))
            && path.components().all(|component| matches!(component, Component::Normal(_))),
        "Use normalized LOD asset paths"
    );
    let mut directory = project.join("Assets");
    ensure!(ordinary(&directory.symlink_metadata()?, true), "LOD asset directory is redirected");
    if let Some(parent) = path.parent() {
        for segment in parent.components() {
            directory.push(segment.as_os_str());
            ensure!(ordinary(&directory.symlink_metadata()?, true), "LOD asset directory is redirected");
        }
    }
    let path = directory.join(path.file_name().context("Missing LOD asset name")?);
    match path.symlink_metadata() {
        Ok(metadata) => ensure!(ordinary(&metadata, false), "LOD assets must be regular files"),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(path)
}

fn ordinary(metadata: &fs::Metadata, directory: bool) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const REPARSE_POINT: u32 = 0x0400;
        if metadata.file_attributes() & REPARSE_POINT != 0 {
            return false;
        }
    }
    if directory { metadata.is_dir() } else { metadata.is_file() }
}

fn vacant(path: &Path) -> Result<()> {
    let name = path.file_name().context("Missing asset name")?;
    let mut meta = name.to_os_string();
    meta.push(".meta");
    for candidate in [path.to_owned(), path.with_file_name(meta)] {
        match candidate.symlink_metadata() {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Err(error) => return Err(error.into()),
            Ok(_) => anyhow::bail!("{} already exists.", candidate.file_name().unwrap_or_default().to_string_lossy()),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_paths_require_the_same_normalized_spelling_as_unity() -> Result<()> {
        let (_root, review) = draft()?;
        assert!(asset_path(&review.project, "Assets/./Bridge.glb").is_err());
        assert!(asset_path(&review.project, "Assets//Bridge.glb").is_err());
        assert!(asset_path(&review.project, "Assets/Inner/../Bridge.glb").is_err());
        assert!(asset_path(&review.project, &review.source)?.is_file());
        Ok(())
    }

    #[cfg(unix)]
    #[test]
    fn publish_refuses_a_reviewed_directory_redirected_inside_assets() -> Result<()> {
        let (root, mut review) = draft()?;
        let assets = root.path().join("Assets");
        let original = assets.join("Original");
        let reviewed = assets.join("Reviewed");
        fs::create_dir(&reviewed)?;
        fs::rename(root.path().join(&review.source), reviewed.join("Bridge.glb"))?;
        for path in std::iter::once(&mut review.source)
            .chain(std::iter::once(&mut review.prefab))
            .chain(review.variants.iter_mut().map(|variant| &mut variant.destination))
        {
            *path = path.replacen("Assets/", "Assets/Reviewed/", 1);
        }
        review.check()?;
        fs::rename(&reviewed, &original)?;
        std::os::unix::fs::symlink(&original, &reviewed)?;

        assert!(review.publish_variants().unwrap_err().to_string().contains("redirected"));
        assert!(!original.join("Bridge_LOD1.glb").exists());
        assert!(!original.join("Bridge_LOD2.glb").exists());
        assert_eq!(fs::read(original.join("Bridge.glb"))?, [0]);
        Ok(())
    }

    fn draft() -> Result<(tempfile::TempDir, LodReview)> {
        let project = tempfile::tempdir()?;
        let root = project.path().canonicalize()?;
        let scratch = tempfile::tempdir_in(&root)?;
        fs::create_dir(root.join("Assets"))?;
        let source = "Assets/Bridge.glb".to_owned();
        let prefab = "Assets/Bridge_LODs.prefab".to_owned();
        let mut variants = Vec::new();
        for (index, destination) in [source.clone(), "Assets/Bridge_LOD1.glb".into(), "Assets/Bridge_LOD2.glb".into()]
            .into_iter().enumerate()
        {
            let file = scratch.path().join(format!("staged-{index}.glb"));
            fs::write(&file, [index as u8])?;
            variants.push(Variant { destination, hash: sha256_file(&file)?, file });
        }
        fs::write(root.join(&source), [0])?;
        let review = LodReview { scratch, project: root, source, prefab, variants, previews: Vec::new() };
        Ok((project, review))
    }

    #[test]
    fn a_stale_source_or_occupied_second_destination_writes_neither_level() -> Result<()> {
        let (project, review) = draft()?;
        let root = project.path();
        fs::write(root.join(&review.source), [9])?;
        assert!(review.publish_variants().is_err());
        assert!(!root.join(&review.variants[1].destination).exists());

        fs::write(root.join(&review.source), [0])?;
        let metadata = root.join("Assets/Bridge_LOD2.glb.meta");
        fs::write(&metadata, "other import")?;
        assert!(review.publish_variants().is_err());
        assert!(!root.join(&review.variants[1].destination).exists());
        assert_eq!(fs::read_to_string(metadata)?, "other import");
        Ok(())
    }

    #[test]
    fn publish_checks_staged_bytes_and_never_overwrites_apply() -> Result<()> {
        let (project, review) = draft()?;
        let root = project.path();
        fs::write(&review.variants[2].file, [9])?;
        assert!(review.publish_variants().is_err());
        assert!(!root.join(&review.variants[1].destination).exists());

        fs::write(&review.variants[2].file, [2])?;
        review.publish_variants()?;
        assert!(review.publish_variants().is_err());
        for (path, expected) in review.targets() {
            assert_eq!(sha256_file(&root.join(path))?, expected);
        }
        assert!(!root.join(&review.prefab).exists());
        let scratch = review.scratch.path().to_owned();
        drop(review);
        assert!(!scratch.exists());
        Ok(())
    }

    #[test]
    fn compressed_input_still_reports_external_resources() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let path = scratch.path().join("model.glb");
        let mut json = br#"{"asset":{"version":"2.0"},"extensionsRequired":["EXT_meshopt_compression"],"buffers":[{"uri":"mesh.bin","byteLength":4}]}"#.to_vec();
        while json.len() % 4 != 0 {
            json.push(b' ');
        }
        let mut bytes = Vec::from(*b"glTF");
        bytes.extend(2u32.to_le_bytes());
        bytes.extend(((20 + json.len()) as u32).to_le_bytes());
        bytes.extend((json.len() as u32).to_le_bytes());
        bytes.extend(*b"JSON");
        bytes.extend(json);
        fs::write(&path, bytes)?;
        assert_eq!(lod_glb_resources(&path)?, [PathBuf::from("mesh.bin")]);
        Ok(())
    }
}
