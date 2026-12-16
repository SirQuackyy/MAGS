//! Compare the indexed object with what the person reviewed. Re-running the
//! clean filter would only prove that a transformation was repeatable.
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::path::Path;

pub(crate) fn verify(
    repo: &git2::Repository,
    tree: &git2::Tree<'_>,
    path: &str,
    sha: &str,
    bytes: Option<u64>,
) -> Result<()> {
    let entry = tree
        .get_path(Path::new(path))
        .context("Missing reviewed asset")?;
    ensure!(
        matches!(entry.filemode(), 0o100644 | 0o100755),
        "Reviewed output is not a regular file"
    );
    let (length, kind) = repo.odb()?.read_header(entry.id())?;
    ensure!(
        kind == git2::ObjectType::Blob
            && length > 0
            && bytes.is_none_or(|n| length as u64 <= n.max(1024)),
        "Unexpected reviewed object size or type"
    );
    let blob = repo.find_blob(entry.id())?;
    let data = blob.content();
    if data.starts_with(b"version https://git-lfs.github.com/spec/") {
        let (oid, size) = crate::gitops::inspection::lfs_pointer(data)
            .context("Invalid Git LFS pointer in reviewed asset")?;
        let canonical =
            format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize {size}\n");
        ensure!(
            data == canonical.as_bytes()
                && oid == sha
                && size > 0
                && bytes.is_none_or(|n| n == size),
            "The LFS pointer differs from the reviewed asset"
        );
        // Resolve only the standard local store, including in linked task
        // checkouts. Do not fetch, smudge or trust an arbitrary storage path.
        ensure!(
            matches!(repo.config()?.get_entry("lfs.storage"), Err(e) if e.code() == git2::ErrorCode::NotFound),
            "Cannot certify an alternate LFS object store"
        );
        let mut object = repo.commondir().canonicalize()?;
        for part in ["lfs", "objects", &oid[..2], &oid[2..4]] {
            object.push(part);
            ensure!(
                object.symlink_metadata()?.is_dir(),
                "Unsafe LFS object folder"
            );
        }
        object.push(oid);
        let meta = object.symlink_metadata()?;
        ensure!(
            meta.is_file()
                && meta.len() == size
                && object.canonicalize()? == object
                && super::sha256_file(&object)? == sha,
            "The local LFS payload does not match the reviewed asset"
        );
    } else {
        ensure!(
            bytes.is_none_or(|n| n == data.len() as u64)
                && format!("{:x}", Sha256::digest(data)) == sha,
            "The Git object differs from the reviewed asset"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn reviewed_lfs_requires_the_exact_pointer_and_local_object() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let repo = git2::Repository::init(dir.path())?;
        let data = b"reviewed";
        let hash = format!("{:x}", Sha256::digest(data));
        let size = data.len() as u64;
        let pointer =
            format!("version https://git-lfs.github.com/spec/v1\noid sha256:{hash}\nsize {size}\n");
        let object = repo
            .commondir()
            .join("lfs/objects")
            .join(&hash[..2])
            .join(&hash[2..4])
            .join(&hash);
        let check = |payload: &str, bytes: u64| -> Result<()> {
            let mut b = repo.treebuilder(None)?;
            b.insert("voice.wav", repo.blob(payload.as_bytes())?, 0o100644)?;
            let tree = repo.find_tree(b.write()?)?;
            verify(&repo, &tree, "voice.wav", &hash, Some(bytes))
        };
        assert!(check(&pointer, size).is_err());
        fs::create_dir_all(object.parent().unwrap())?;
        fs::write(&object, data)?;
        check(&pointer, size)?;
        assert!(check(&pointer, size + 1).is_err());
        assert!(check(&(pointer.clone() + "size 8\n"), size).is_err());
        fs::write(&object, b"replaced")?;
        assert!(check(&pointer, size).is_err());
        Ok(())
    }
}
