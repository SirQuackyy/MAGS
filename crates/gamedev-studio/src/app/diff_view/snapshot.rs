//! Decoders that reopen files must never read an unreviewed worktree.
//! Each side gets its own private, short-lived copy with the original extension.
use super::FileKind;
use anyhow::{Context, Result};
use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
};
use studio_core::review_diff::{revision_media, REVIEW_MEDIA_LIMIT};

pub(super) struct Snapshot {
    _folder: Option<tempfile::TempDir>,
    pub path: PathBuf,
    pub bytes: Vec<u8>,
}

pub(super) fn load(
    root: &Path,
    revision: &str,
    path: &str,
    oid: Option<&str>,
    checkout: Option<&Path>,
    kind: FileKind,
) -> Result<Option<Snapshot>> {
    let Some(oid) = oid else { return Ok(None) };
    let file = Path::new(path);
    let bytes = revision_media(
        root,
        revision,
        file,
        Some(oid),
        checkout,
        REVIEW_MEDIA_LIMIT,
    )?;
    if kind == FileKind::Texture {
        return Ok(Some(Snapshot {
            _folder: None,
            path: PathBuf::new(),
            bytes,
        }));
    }
    let folder = tempfile::tempdir()?;
    let suffix = file
        .extension()
        .and_then(|s| s.to_str())
        .context("Missing file extension")?
        .to_ascii_lowercase();
    let snapshot = folder.path().join(format!("preview.{suffix}"));
    fs::write(&snapshot, &bytes)?;
    if matches!(suffix.as_str(), "glb" | "gltf") {
        let mut remaining = REVIEW_MEDIA_LIMIT - bytes.len() as u64;
        for relative in studio_core::review::resources::gltf_review_resources(&snapshot)? {
            let source = file
                .parent()
                .unwrap_or_else(|| Path::new(""))
                .join(&relative);
            let bytes = revision_media(root, revision, &source, None, checkout, remaining)
                .with_context(|| {
                    format!(
                        "Missing or unverified model resource {}",
                        relative.display()
                    )
                })?;
            remaining -= bytes.len() as u64;
            let dst = folder.path().join(relative);
            fs::create_dir_all(dst.parent().context("Missing preview folder")?)?;
            fs::File::create_new(dst)?.write_all(&bytes)?;
        }
    }
    Ok(Some(Snapshot {
        _folder: Some(folder),
        path: snapshot,
        bytes: Vec::new(),
    }))
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_core::worktree::{commit_all, git};

    #[test]
    fn sidecars_come_from_the_same_commit_and_temp_files_are_retired() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-q", "--template="]).unwrap();
        let model = "Assets/hero.gltf";
        let buffer = "Assets/data/body v1.bin";
        fs::create_dir_all(root.join("Assets/data")).unwrap();
        fs::write(root.join(model),r#"{"asset":{"version":"2.0"},"buffers":[{"uri":"data/body%20v1.bin","byteLength":4}]}"#).unwrap();
        fs::write(root.join(buffer), b"base").unwrap();
        let first = commit_all(root, "first").unwrap().unwrap();
        let oid = git(root, &["rev-parse", "HEAD:Assets/hero.gltf"]).unwrap();
        fs::write(root.join(buffer), b"next").unwrap();
        let second = commit_all(root, "second").unwrap().unwrap();
        fs::write(root.join(buffer), b"live").unwrap();
        fs::write(root.join(model), b"newer edit").unwrap();
        let snapshot = |rev| {
            load(
                root,
                rev,
                model,
                Some(oid.trim()),
                Some(root),
                FileKind::Model,
            )
            .unwrap()
            .unwrap()
        };
        let before = snapshot(&first);
        let after = snapshot(&second);
        let earlier = before.path.parent().unwrap().join("data/body v1.bin");
        let later = after.path.parent().unwrap().join("data/body v1.bin");
        assert_eq!(fs::read(&earlier).unwrap(), b"base");
        assert_eq!(fs::read(&later).unwrap(), b"next");
        drop(before);
        assert!(!earlier.exists() && later.exists());
        drop(after);
        assert!(!later.exists());
        assert_eq!(fs::read(root.join(buffer)).unwrap(), b"live");
    }
}
