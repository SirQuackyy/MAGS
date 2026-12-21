use anyhow::{Context, Result, ensure};
use std::{
    ffi::OsString,
    fs::{self, File},
    io::{ErrorKind, Read, Write},
    path::{Path, PathBuf},
};

use crate::app::{StudioApp, studio};
use gpui::Context as AppContext;
use studio_core::events::Level;

const STYLE_REFERENCES: &str = ".gamedev-agent/style-bible";

#[derive(Default)]
pub(super) struct SaveState {
    owner: std::sync::Weak<studio_core::engine::Studio>,
    pub pending: bool,
    pub summary: Option<String>,
}

impl SaveState {
    pub(super) fn owns(&self, studio: &std::sync::Arc<studio_core::engine::Studio>) -> bool {
        self.owner.ptr_eq(&std::sync::Arc::downgrade(studio))
    }
}

fn read_reference(path: &Path) -> Result<Vec<u8>> {
    let limit = studio::request_preview::MAX_BYTES;
    let metadata = path.metadata()?;
    ensure!(
        metadata.is_file() && metadata.len() <= limit,
        "Expected an image of at most 32 MiB."
    );
    let mut bytes = Vec::new();
    File::open(path)?.take(limit + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() as u64 <= limit, "The image exceeds 32 MiB.");
    Ok(bytes)
}

fn save_reference(dir: &Path, source: &Path) -> Result<(OsString, bool)> {
    ensure!(
        studio::request_image_path(source),
        "Choose a supported reference image."
    );
    let original = source
        .file_name()
        .context("The reference has no filename.")?;
    let stem = source
        .file_stem()
        .context("The reference has no filename.")?;
    let ext = source
        .extension()
        .context("The reference has no extension.")?;
    let bytes = read_reference(source)?;
    let mut pending = tempfile::NamedTempFile::new_in(dir)?;
    pending.write_all(&bytes)?;
    for index in 1..=1000 {
        let name = if index == 1 {
            original.to_owned()
        } else {
            let mut name = stem.to_owned();
            name.push(format!("-{index}."));
            name.push(ext);
            name
        };
        let destination = dir.join(&name);
        match pending.persist_noclobber(&destination) {
            Ok(_) => return Ok((name, true)),
            Err(error) if error.error.kind() == ErrorKind::AlreadyExists => {
                pending = error.file;
                if fs::symlink_metadata(&destination).is_ok_and(|metadata| {
                    metadata.is_file() && metadata.len() == bytes.len() as u64
                }) && read_reference(&destination).is_ok_and(|saved| saved == bytes)
                {
                    return Ok((name, false));
                }
            }
            Err(error) => return Err(error.error.into()),
        }
    }
    anyhow::bail!("No unused filename was available for this reference.");
}

type SaveResults = Vec<(PathBuf, Result<(OsString, bool)>)>;

fn save_references(root: &Path, sources: Vec<PathBuf>) -> Result<SaveResults> {
    let (dir, _) = studio_core::guard::resolve_in_root(root, STYLE_REFERENCES)?;
    fs::create_dir_all(&dir)?;
    Ok(sources
        .into_iter()
        .map(|source| {
            let result = save_reference(&dir, &source);
            (source, result)
        })
        .collect())
}

impl StudioApp {
    pub(super) fn save_style_references(&mut self, cx: &mut AppContext<Self>) {
        let Some(studio) = self
            .backend
            .studio()
            .filter(|studio| self.workspace_ui.owns_draft(studio))
        else {
            return;
        };
        if self.attachments.is_empty()
            || (self.forge.reference_save.owns(&studio) && self.forge.reference_save.pending)
        {
            return;
        }
        let root = studio.paths.root.clone();
        let sources = self.attachments.clone();
        let owner = std::sync::Arc::downgrade(&studio);
        self.forge.reference_save = SaveState {
            owner: owner.clone(),
            pending: true,
            summary: None,
        };
        let job = self
            .backend
            .rt
            .spawn_blocking(move || save_references(&root, sources));
        cx.spawn(async move |entity, cx| {
            let result = job
                .await
                .context("Reference copy interrupted.")
                .and_then(|outcome| outcome);
            let _ = entity.update(cx, move |app, cx| {
                if !app.forge.reference_save.owner.ptr_eq(&owner) {
                    return;
                }
                app.forge.reference_save.pending = false;
                if !app
                    .backend
                    .studio()
                    .is_some_and(|studio| app.forge.reference_save.owns(&studio))
                {
                    return;
                }
                let summary = match result {
                    Ok(results) => {
                        let mut added = 0;
                        let mut present = 0;
                        let mut failed = 0;
                        for (source, outcome) in results {
                            match outcome {
                                Ok((name, true)) => {
                                    added += 1;
                                    app.backend.log(
                                        Level::Info,
                                        "style",
                                        format!(
                                            "Saved Style Bible reference {}",
                                            name.to_string_lossy()
                                        ),
                                    );
                                }
                                Ok((_, false)) => present += 1,
                                Err(error) => {
                                    failed += 1;
                                    let name =
                                        source.file_name().unwrap_or_default().to_string_lossy();
                                    app.backend.log(
                                        Level::Warn,
                                        "style",
                                        format!("Could not save {name}. {error}"),
                                    );
                                }
                            }
                        }
                        if added > 0 {
                            app.scan_toolchain();
                        }
                        format!("{added} added · {present} already saved · {failed} failed")
                    }
                    Err(error) => {
                        app.backend.log(
                            Level::Warn,
                            "style",
                            format!("Could not save Style Bible references. {error}"),
                        );
                        "Could not open the project's Style Bible folder.".into()
                    }
                };
                app.forge.reference_save.summary = Some(summary);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn same_name_references_save_without_replacing_or_duplicating_on_retry() {
        let root = tempfile::tempdir().unwrap();
        let source = tempfile::tempdir().unwrap();
        let harbor = source.path().join("Harbor/beacon.png");
        let foundry = source.path().join("Foundry/beacon.png");
        for (path, bytes) in [(&harbor, b"blue"), (&foundry, b"rust")] {
            fs::create_dir(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }
        let sources = vec![harbor, foundry];
        for expected_new in [true, false] {
            let saved = save_references(root.path(), sources.clone()).unwrap();
            let outcomes: Vec<_> = saved
                .into_iter()
                .map(|(_, result)| result.unwrap())
                .collect();
            assert_eq!(
                outcomes,
                vec![
                    ("beacon.png".into(), expected_new),
                    ("beacon-2.png".into(), expected_new)
                ]
            );
        }
        let dir = root.path().join(STYLE_REFERENCES);
        assert_eq!(fs::read(dir.join("beacon.png")).unwrap(), b"blue");
        assert_eq!(fs::read(dir.join("beacon-2.png")).unwrap(), b"rust");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    }

    #[test]
    fn competing_same_name_copies_preserve_both_contents() {
        let root = tempfile::tempdir().unwrap();
        let first = tempfile::tempdir().unwrap();
        let second = tempfile::tempdir().unwrap();
        let left = first.path().join("beacon.png");
        let right = second.path().join("beacon.png");
        fs::write(&left, b"blue").unwrap();
        fs::write(&right, b"rust").unwrap();
        std::thread::scope(|scope| {
            let (root, left, right) = (root.path(), left, right);
            let one = scope.spawn(move || save_references(root, vec![left]));
            let two = scope.spawn(move || save_references(root, vec![right]));
            for result in [one, two] {
                let (_, saved) = result.join().unwrap().unwrap().pop().unwrap();
                assert!(saved.unwrap().1);
            }
        });
        let dir = root.path().join(STYLE_REFERENCES);
        let first = fs::read(dir.join("beacon.png")).unwrap();
        let second = fs::read(dir.join("beacon-2.png")).unwrap();
        assert!(matches!(
            (first.as_slice(), second.as_slice()),
            (b"blue", b"rust") | (b"rust", b"blue")
        ));
    }

    #[cfg(unix)]
    #[test]
    fn refuses_a_style_bible_directory_outside_the_project() {
        let root = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        fs::create_dir(root.path().join(".gamedev-agent")).unwrap();
        std::os::unix::fs::symlink(outside.path(), root.path().join(STYLE_REFERENCES)).unwrap();
        assert!(save_references(root.path(), Vec::new()).is_err());
    }
}
