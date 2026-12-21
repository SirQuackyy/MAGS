use anyhow::{bail, ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{Read, Write},
    path::{Path, PathBuf},
};
use studio_core::guard::resolve_in_root;

struct ReviewFile {
    relative: PathBuf,
    digest: String,
}

pub(super) struct MediaReview {
    stage: tempfile::TempDir,
    files: Vec<ReviewFile>,
    pub(super) label: String,
    pub(super) detail: String,
}

fn stream(path: &Path, mut output: impl Write) -> Result<String> {
    ensure!(
        fs::symlink_metadata(path)?.is_file(),
        "Expected a regular media file."
    );
    let mut input = fs::File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let count = input.read(&mut buffer)?;
        if count == 0 {
            return Ok(digest.finalize().iter().map(|byte| format!("{byte:02x}")).collect());
        }
        output.write_all(&buffer[..count])?;
        digest.update(&buffer[..count]);
    }
}

impl MediaReview {
    pub(super) fn stage(project: &Path) -> Result<tempfile::TempDir> {
        let (path, _) = resolve_in_root(project, ".gamedev-studio/store-kit")?;
        fs::create_dir_all(&path)?;
        tempfile::Builder::new()
            .prefix("preview-")
            .tempdir_in(path)
            .context("Preparing media preview")
    }

    pub(super) fn new(
        stage: tempfile::TempDir,
        paths: Vec<PathBuf>,
        label: String,
        detail: String,
    ) -> Result<Self> {
        ensure!(!paths.is_empty(), "The tool returned no media to review.");
        let mut files = Vec::with_capacity(paths.len());
        for path in paths {
            let relative = path.strip_prefix(stage.path())?.to_owned();
            ensure!(
                !relative.as_os_str().is_empty()
                    && relative
                        .components()
                        .all(|c| matches!(c, std::path::Component::Normal(_)))
                    && !files
                        .iter()
                        .any(|file: &ReviewFile| file.relative == relative),
                "Invalid or duplicate media output."
            );
            let digest = stream(&path, std::io::sink())?;
            files.push(ReviewFile { relative, digest });
        }
        Ok(Self {
            stage,
            files,
            label,
            detail,
        })
    }

    pub(super) fn paths(&self) -> Vec<PathBuf> {
        self.files
            .iter()
            .map(|file| self.stage.path().join(&file.relative))
            .collect()
    }

    fn assets(&self, project: &Path) -> Result<Vec<studio_core::tool_preview::Asset>> {
        let directory = self.stage.path().strip_prefix(project).or_else(|_| {
            // The staging guard resolves aliases such as macOS /var to /private/var.
            let canonical = studio_core::guard::canonical_local_path(project)?;
            self.stage.path().strip_prefix(canonical).context("Preview is outside the current project")
        })?;
        Ok(self
            .files
            .iter()
            .map(|file| studio_core::tool_preview::Asset {
                relative: directory.join(&file.relative),
                sha256: file.digest.clone(),
            })
            .collect())
    }

    pub(super) fn assets_for_selection(
        &self, project: &Path, index: usize,
    ) -> Result<Vec<studio_core::tool_preview::Asset>> {
        let mut assets = self.assets(project)?;
        ensure!(index < assets.len(), "The review selection is no longer available.");
        let selected = assets.remove(index);
        assets.insert(0, selected);
        Ok(assets)
    }

    /// Copy just the files displayed in the review. Publish the completed directory in one rename.
    pub(super) fn export(&self, project: &Path) -> Result<Vec<PathBuf>> {
        let pending = Self::stage(project)?;
        for file in &self.files {
            let relative = file
                .relative
                .to_str()
                .context("Invalid media output name.")?;
            let (source, _) = resolve_in_root(self.stage.path(), relative)?;
            let destination = pending.path().join(&file.relative);
            fs::create_dir_all(
                destination
                    .parent()
                    .context("Missing media output folder.")?,
            )?;
            let copy = fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(destination)?;
            if stream(&source, copy)? != file.digest {
                bail!("The reviewed media changed. Generate a new preview before exporting.");
            }
        }
        let destination =
            super::marketing_dir(project)?.join(format!("kit-{}", uuid::Uuid::new_v4()));
        fs::rename(pending.path(), &destination).context("Exporting the reviewed media set")?;
        Ok(self
            .files
            .iter()
            .map(|file| destination.join(&file.relative))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exports_only_reviewed_files_and_rejects_a_changed_batch() {
        let project = tempfile::tempdir().unwrap();
        let stage = MediaReview::stage(project.path()).unwrap();
        let clip = stage.path().join("clips/preview.gif");
        let cover = stage.path().join("store/cover.png");
        for (path, bytes) in [(&clip, b"clip".as_slice()), (&cover, b"cover".as_slice())] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        fs::write(stage.path().join("scratch.png"), b"unreviewed").unwrap();
        let review = MediaReview::new(
            stage,
            vec![clip.clone(), cover.clone()],
            "Fixture".into(),
            String::new(),
        )
        .unwrap();
        assert!(!project.path().join("Marketing").exists());
        let selected = review.assets_for_selection(project.path(), 1).unwrap();
        assert!(selected[0].relative.ends_with("store/cover.png"));
        assert!(selected[1].relative.ends_with("clips/preview.gif"));
        assert!(review.assets_for_selection(project.path(), 2).is_err());
        let unselected = review.assets_for_selection(project.path(), 0).unwrap();
        assert_eq!(selected[0].sha256, unselected[1].sha256);
        fs::write(&cover, b"other").unwrap();
        assert!(review
            .export(project.path())
            .unwrap_err()
            .to_string()
            .contains("changed"));
        let target = project
            .path()
            .join("Marketing")
            .join(super::super::local_date());
        assert!(!target.exists());
        fs::write(&cover, b"cover").unwrap();
        let paths = review.export(project.path()).unwrap();
        assert_eq!(fs::read(&paths[0]).unwrap(), b"clip");
        assert_eq!(fs::read(&paths[1]).unwrap(), b"cover");
        assert_eq!(fs::read_dir(&target).unwrap().count(), 1);
        assert!(!paths[1]
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .join("scratch.png")
            .exists());
        assert_eq!(fs::read(clip).unwrap(), b"clip");
    }
}
