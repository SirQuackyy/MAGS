//! Evidence must remain in the private archive. Neither a checkout link nor a
//! replacement run directory may redirect a verifier to another candidate.
use anyhow::{ensure, Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) fn directory(parent: &Path, name: &str, create: bool) -> Result<PathBuf> {
    ensure!(
        !name.is_empty()
            && name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_' | b'.'))
            && !matches!(name, "." | ".."),
        "Invalid QA directory"
    );
    let dir = parent.join(name);
    if create {
        match fs::create_dir(&dir) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(e.into()),
            _ => {}
        }
    }
    ensure!(
        dir.symlink_metadata()?.is_dir(),
        "Linked or invalid QA directory"
    );
    Ok(dir)
}

pub(super) fn candidate(root: &Path, head: &str, create: bool) -> Result<PathBuf> {
    ensure!(
        head.len() == 40 && head.bytes().all(|b| b.is_ascii_hexdigit()),
        "Invalid QA revision"
    );
    let studio = directory(root, ".gamedev-studio", false)?;
    let folder = directory(&studio, "verification", create)?;
    directory(&folder, head, create)
}

pub(super) fn run(root: &Path, head: &str, name: &str) -> Result<PathBuf> {
    ensure!(
        name.starts_with("run-")
            && name.len() > 4
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-'),
        "Invalid QA run"
    );
    directory(&candidate(root, head, false)?, name, false)
}

pub(super) fn regular(path: &Path) -> Result<()> {
    ensure!(
        path.symlink_metadata()
            .context("Missing QA evidence")?
            .is_file(),
        "Linked or invalid QA evidence"
    );
    Ok(())
}

/// Use one strict Git LFS policy for both the producer's typed output check
/// and the Unity export. Never follow a linked cache shard or accept a pointer
/// whose declared byte count disagrees with the local object.
pub(in crate::engine) fn cached_lfs<'a>(
    common: &Path,
    bytes: &'a [u8],
    path: &str,
) -> Result<Option<(PathBuf, &'a str, u64)>> {
    cached_lfs_with_cache(common, None, bytes, path)
}

pub(super) fn cached_lfs_with_cache<'a>(
    common: &Path,
    objects: Option<&Path>,
    bytes: &'a [u8],
    path: &str,
) -> Result<Option<(PathBuf, &'a str, u64)>> {
    const PREFIX: &[u8] = b"version https://git-lfs.github.com/spec/v1";
    if !bytes.starts_with(PREFIX) {
        return Ok(None);
    }
    ensure!(bytes.len() <= 1024, "Oversized LFS pointer for {path}");
    let mut lines = std::str::from_utf8(bytes)?.lines();
    ensure!(
        lines.next().map(str::as_bytes) == Some(PREFIX),
        "Malformed LFS pointer for {path}"
    );
    let hash = lines
        .next()
        .and_then(|s| s.strip_prefix("oid sha256:"))
        .filter(|s| {
            s.len() == 64
                && s.bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        })
        .with_context(|| format!("Invalid LFS digest for {path}"))?;
    let size = lines
        .next()
        .and_then(|s| s.strip_prefix("size "))
        .filter(|n| n.bytes().all(|b| b.is_ascii_digit()))
        .and_then(|s| s.parse::<u64>().ok())
        .filter(|size| *size < u64::MAX)
        .with_context(|| format!("Invalid LFS size for {path}"))?;
    ensure!(lines.next().is_none(), "Unsupported LFS pointer for {path}");
    let mut cache = if let Some(objects) = objects {
        ensure!(objects.symlink_metadata()?.is_dir() && objects.canonicalize()? == objects,
                "Missing or unsafe hosted LFS cache");
        objects.to_owned()
    } else {
        directory(&directory(common, "lfs", false)?, "objects", false)?
    };
    for part in [&hash[..2], &hash[2..4]] {
        cache = directory(&cache, part, false)
            .with_context(|| format!("Missing or unsafe cached LFS object for {path}"))?;
    }
    let file = cache.join(hash);
    let meta = file
        .symlink_metadata()
        .with_context(|| format!("Missing cached LFS object for {path}"))?;
    ensure!(
        meta.is_file() && meta.len() == size,
        "Wrong LFS object size or type for {path}"
    );
    Ok(Some((file, hash, size)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn export_and_delivery_require_the_same_lfs_object_and_exact_length() -> Result<()> {
        let root = tempfile::tempdir()?;
        let hash = "a".repeat(64);
        let pointer =
            format!("version https://git-lfs.github.com/spec/v1\noid sha256:{hash}\nsize 4\n");
        let inspect =
            |bytes: &[u8]| cached_lfs(root.path(), bytes, "clip").map(|meta| meta.map(|m| m.2));
        assert_eq!(inspect(b"raw asset")?, None);
        assert!(inspect(pointer.as_bytes()).is_err());
        let shard = root.path().join("lfs/objects/aa/aa");
        fs::create_dir_all(&shard)?;
        fs::write(shard.join(&hash), b"abcd")?;
        assert_eq!(inspect(pointer.as_bytes())?, Some(4));
        for bad in [
            pointer.replace("size 4", "size 5"),
            pointer.replace("size 4", "size +4"),
            format!("{pointer}size 4\n"),
        ] {
            assert!(inspect(bad.as_bytes()).is_err());
        }
        #[cfg(unix)]
        {
            let other = root.path().join("foreign");
            fs::rename(&shard, &other)?;
            std::os::unix::fs::symlink(&other, &shard)?;
            assert!(inspect(pointer.as_bytes()).is_err());
        }
        Ok(())
    }

    #[test]
    fn archives_require_a_candidate_and_one_private_run() -> Result<()> {
        let root = tempfile::tempdir()?;
        let root = root.path();
        let head = "a".repeat(40);
        fs::create_dir(root.join(".gamedev-studio"))?;
        let folder = candidate(root, &head, true)?;
        fs::create_dir(folder.join("run-live"))?;
        assert_eq!(run(root, &head, "run-live")?, folder.join("run-live"));
        for name in ["run-", "../run-live", "run-live/..", "run-\\live", "run-."] {
            assert!(run(root, &head, name).is_err());
        }
        assert!(candidate(root, "../x", true).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(folder.join("run-live"), folder.join("run-alias"))?;
            assert!(run(root, &head, "run-alias").is_err());
            let log = folder.join("run-live/Compile.log");
            fs::write(&log, "unchanged bytes")?;
            let alias = log.with_extension("alias");
            std::os::unix::fs::symlink(&log, &alias)?;
            assert!(regular(&alias).is_err());
            let original = folder.with_file_name("original");
            fs::rename(&folder, &original)?;
            std::os::unix::fs::symlink(&original, &folder)?;
            assert!(run(root, &head, "run-live").is_err());
        }
        Ok(())
    }
}
