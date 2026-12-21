//! Resolve Music project bindings through plain files inside Unity's Assets tree.
use anyhow::{ensure, Result};
use std::path::{Path, PathBuf};

pub fn audio_binding(rel: &str) -> bool {
    rel.starts_with("Assets/")
        && super::is_audio(rel)
        && !rel.contains(['\\', ':', '\0'])
        && rel.split('/').all(|part| !matches!(part, "" | "." | ".."))
}

/// Missing components may be created only when preparing a destination.
/// Never follow links or open a directory, pipe or device as audio.
pub fn audio_path(root: &Path, rel: &str, destination: bool) -> Result<PathBuf> {
    ensure!(
        audio_binding(rel),
        "Choose a project-relative audio file under Assets/"
    );
    let root = root.canonicalize()?;
    let mut full = root.clone();
    let mut parts = rel.split('/').peekable();
    while let Some(part) = parts.next() {
        full.push(part);
        match full.symlink_metadata() {
            Ok(meta) => {
                ensure!(!meta.is_symlink(), "Music bindings cannot follow links");
                #[cfg(windows)]
                {
                    use std::os::windows::fs::MetadataExt;
                    ensure!(
                        meta.file_attributes() & 0x400 == 0,
                        "Music bindings cannot follow reparse points"
                    );
                }
                if parts.peek().is_some() {
                    ensure!(meta.is_dir(), "Expected a folder in the audio path");
                } else {
                    ensure!(meta.is_file(), "Expected an audio file");
                    #[cfg(unix)]
                    if destination {
                        use std::os::unix::fs::MetadataExt;
                        ensure!(
                            meta.nlink() == 1,
                            "Cannot replace a multiply linked audio file"
                        );
                    }
                }
            }
            Err(e) if destination && e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(full)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn music_bindings_reject_traversal_and_require_regular_files() {
        let root = tempfile::tempdir().unwrap();
        for rel in [
            "../x.wav",
            "Assets/../../x.wav",
            "Assets/./x.wav",
            "Assets//x.wav",
            "Assets/bad\\name.wav",
            "Assets/bad:stream.wav",
            "Assets/not-audio.asset",
            "/x.wav",
        ] {
            assert!(audio_path(root.path(), rel, true).is_err(), "{rel}");
        }
        let rel = "Assets/Stem A.WAV";
        let file = audio_path(root.path(), rel, true).unwrap();
        assert!(audio_path(root.path(), rel, false).is_err());
        std::fs::create_dir_all(&file).unwrap();
        assert!(audio_path(root.path(), rel, true).is_err());
        std::fs::remove_dir(&file).unwrap();
        std::fs::write(&file, b"source").unwrap();
        assert_eq!(audio_path(root.path(), rel, false).unwrap(), file);
    }

    #[cfg(unix)]
    #[test]
    fn music_binding_does_not_follow_a_linked_folder_or_replace_an_alias() {
        use std::os::unix::fs::symlink;
        let root = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let original = other.path().join("voice.wav");
        std::fs::write(&original, b"preserved").unwrap();
        let assets = root.path().join("Assets");
        std::fs::create_dir(&assets).unwrap();
        symlink(other.path(), assets.join("linked")).unwrap();
        symlink(&original, assets.join("clip.wav")).unwrap();
        for dest in [false, true] {
            for rel in ["Assets/linked/voice.wav", "Assets/clip.wav"] {
                assert!(audio_path(root.path(), rel, dest).is_err());
            }
        }
        std::fs::hard_link(&original, assets.join("shared.wav")).unwrap();
        assert!(audio_path(root.path(), "Assets/shared.wav", true).is_err());
        assert_eq!(std::fs::read(&original).unwrap(), b"preserved");
    }
}
