//! Only preview bytes belonging to the reviewed revision. A local LFS pointer
//! names a payload by size and digest, even when a smudged checkout is present.
use super::*;
use anyhow::ensure;
use sha2::{Digest, Sha256};
use std::io::{ErrorKind, Read};

pub const REVIEW_MEDIA_LIMIT: u64 = 256 * 1024 * 1024;

fn local_file(base: &Path, relative: &Path, size: u64, sha: &str) -> Result<Option<Vec<u8>>> {
    let mut p = base.canonicalize()?;
    for part in relative.components() {
        ensure!(
            matches!(part, std::path::Component::Normal(_)),
            "Invalid local media path"
        );
        p.push(part);
        match p.symlink_metadata() {
            Ok(m) => ensure!(!m.is_symlink(), "A local media path is linked"),
            Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        }
    }
    let m = p.symlink_metadata()?;
    ensure!(
        m.is_file() && m.len() == size && p.canonicalize()? == p,
        "Git LFS object size or location does not match the review"
    );
    let mut bytes = Vec::new();
    std::fs::File::open(p)?
        .take(size + 1)
        .read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 == size
            && Sha256::digest(&bytes)
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect::<String>()
                == sha,
        "Git LFS object does not match the reviewed SHA-256"
    );
    Ok(Some(bytes))
}

pub(super) fn read_blob(
    repo: &Repository,
    oid: Oid,
    limit: u64,
    checkout: Option<(&Path, &Path)>,
) -> Result<Option<Vec<u8>>> {
    let (size, kind) = repo.odb()?.read_header(oid)?;
    ensure!(
        kind == git2::ObjectType::Blob && size as u64 <= limit.max(1024),
        "File exceeds the review size limit"
    );
    let blob = repo.find_blob(oid)?;
    let bytes = blob.content();
    if !is_lfs_pointer(bytes) {
        ensure!(
            bytes.len() as u64 <= limit,
            "File exceeds the review size limit"
        );
        return Ok(Some(bytes.to_vec()));
    }
    let (sha, size) =
        crate::gitops::inspection::lfs_pointer(bytes).context("Invalid Git LFS pointer")?;
    ensure!(
        size <= limit,
        "Git LFS object exceeds the review size limit"
    );
    let sha = sha.to_ascii_lowercase();
    let object = Path::new("lfs/objects")
        .join(&sha[..2])
        .join(&sha[2..4])
        .join(&sha);
    if let Some(data) = local_file(repo.commondir(), &object, size, &sha)? {
        return Ok(Some(data));
    }
    if let Some((tree, path)) = checkout.filter(|(tree, _)| tree.is_dir() && !tree.is_symlink()) {
        return local_file(tree, path, size, &sha);
    }
    Ok(None)
}

/// Resolve the file or one of its dependencies from this exact tree. A current
/// checkout can only supply a missing LFS payload with the same SHA-256.
pub fn revision_media(
    root: &Path,
    revision: &str,
    path: &Path,
    expected: Option<&str>,
    checkout: Option<&Path>,
    limit: u64,
) -> Result<Vec<u8>> {
    let repo = Repository::open(root)?;
    let tree = repo.find_commit(Oid::from_str(revision)?)?.tree()?;
    let file = tree
        .get_path(path)
        .context("File is absent from the reviewed revision")?;
    ensure!(
        matches!(file.filemode(), 0o100644 | 0o100755),
        "Only regular files can be previewed"
    );
    if let Some(oid) = expected {
        ensure!(
            file.id().to_string() == oid,
            "The asset does not match the selected revision"
        );
    }
    read_blob(
        &repo,
        file.id(),
        limit.min(REVIEW_MEDIA_LIMIT),
        checkout.map(|tree| (tree, path)),
    )?
    .context(
        "The reviewed Git LFS object is missing locally. Retrieve it in Workspace and refresh.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::{commit_all, tests::init_repo};
    use std::fs;

    #[test]
    fn revision_media_ignores_newer_files_and_rejects_a_different_blob() {
        let dir = init_repo();
        let root = dir.path();
        let name = Path::new("Assets/sphere.bin");
        fs::write(root.join(name), b"first").unwrap();
        let rev = commit_all(root, "reviewed").unwrap().unwrap();
        fs::write(root.join(name), b"later").unwrap();
        commit_all(root, "next").unwrap();
        let read = |expected, limit| revision_media(root, &rev, name, expected, Some(root), limit);
        assert_eq!(read(None, 5).unwrap(), b"first");
        assert!(read(None, 4).is_err());
        assert!(read(Some("other"), 5).is_err());
    }

    #[test]
    fn a_smudged_checkout_must_match_the_reviewed_pointer() {
        let dir = init_repo();
        let root = dir.path();
        let name = Path::new("Assets/preview.png");
        let sha = Sha256::digest(b"PNG")
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let pin = format!("version https://git-lfs.github.com/spec/v1\noid sha256:{sha}\nsize 3\n");
        fs::write(root.join(name), pin).unwrap();
        let rev = commit_all(root, "pointer").unwrap().unwrap();
        let read = || revision_media(root, &rev, name, None, Some(root), 32);
        fs::write(root.join(name), b"BAD").unwrap();
        assert!(read().is_err());
        fs::write(root.join(name), b"PNG").unwrap();
        assert_eq!(read().unwrap(), b"PNG");
        let store = root
            .join(".git/lfs/objects")
            .join(&sha[..2])
            .join(&sha[2..4]);
        fs::create_dir_all(&store).unwrap();
        fs::write(store.join(&sha), b"BAD").unwrap();
        assert!(
            read().is_err(),
            "a corrupt object must not be masked by a checkout"
        );
        fs::write(store.join(&sha), b"PNG!").unwrap();
        assert!(read().is_err());
        #[cfg(unix)]
        {
            fs::remove_file(store.join(&sha)).unwrap();
            std::os::unix::fs::symlink(root.join(name), store.join(&sha)).unwrap();
            assert!(read().is_err());
        }
    }
}
