//! A new libgit2 checkout materializes every local Unity package. Before
//! publishing the checkout, let identical large archives share APFS blocks.
//! Clones have independent inodes. A failed optimization leaves Git's copy.
use crate::review::sha256_file;
use std::{
    ffi::CString,
    fs,
    os::unix::{ffi::OsStrExt, fs::MetadataExt},
    path::Path,
};

const MIN_BYTES: u64 = 1024 * 1024;

pub(super) fn reuse_archives(root: &Path, checkout: &Path) {
    let packages = checkout.join("Packages");
    let reference = root.join("Packages");
    if [&packages, &reference]
        .iter()
        .any(|p| !fs::symlink_metadata(p).is_ok_and(|m| m.is_dir()))
    {
        return;
    }
    let Ok(entries) = fs::read_dir(&packages) else {
        return;
    };
    for file in entries.flatten() {
        let dst = file.path();
        if dst.extension().is_some_and(|ext| ext == "tgz") {
            // No download, fallback copy, or mutation of existing worktrees.
            let _ = clone_archive(&reference.join(file.file_name()), &dst);
        }
    }
}

fn clone_archive(src: &Path, dst: &Path) -> anyhow::Result<bool> {
    let original = fs::symlink_metadata(dst)?;
    if !original.is_file() || original.len() < MIN_BYTES || original.nlink() != 1 {
        return Ok(false);
    }
    let source = fs::symlink_metadata(src)?;
    if !source.is_file() || source.len() != original.len() || source.dev() != original.dev() {
        return Ok(false);
    }
    let staging = tempfile::Builder::new()
        .prefix(".mags-clone-")
        .tempdir_in(dst.parent().unwrap())?;
    let staged = staging.path().join("archive");
    let from = CString::new(src.as_os_str().as_bytes())?;
    let to = CString::new(staged.as_os_str().as_bytes())?;
    let checkout = CString::new(dst.as_os_str().as_bytes())?;
    const CLONE_NOFOLLOW: u32 = 1;
    // SAFETY: all three paths are live NUL-terminated strings. Darwin accepts
    // null copyfile state and the metadata flags exclude the data fork.
    unsafe {
        if libc::clonefile(from.as_ptr(), to.as_ptr(), CLONE_NOFOLLOW) != 0
            || libc::copyfile(
                checkout.as_ptr(),
                to.as_ptr(),
                std::ptr::null_mut(),
                libc::COPYFILE_METADATA | libc::COPYFILE_NOFOLLOW,
            ) != 0
        {
            return Ok(false);
        }
    }
    let copy = fs::symlink_metadata(&staged)?;
    if !copy.is_file()
        || copy.mode() != original.mode()
        || copy.uid() != original.uid()
        || copy.gid() != original.gid()
        || sha256_file(&staged)? != sha256_file(dst)?
    {
        return Ok(false);
    }
    let current = fs::symlink_metadata(dst)?;
    if current.ino() != original.ino()
        || current.ctime() != original.ctime()
        || current.ctime_nsec() != original.ctime_nsec()
        || current.len() != original.len()
    {
        return Ok(false);
    }
    fs::rename(staged, dst)?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

    #[test]
    fn checkout_uses_branch_packages_and_never_replaces_an_existing_edit() -> anyhow::Result<()> {
        use crate::worktree::{commit_all, git, tests::init_repo, Role, WorktreeManager};
        let dir = init_repo();
        let root = dir.path();
        let bytes = vec![42; MIN_BYTES as usize];
        let other = vec![86; bytes.len()];
        fs::create_dir(root.join("Packages"))?;
        let unchanged = "Packages/shared.tgz";
        let divergent = "Packages/pinned.tgz";
        fs::write(root.join(unchanged), &bytes)?;
        fs::write(root.join(divergent), &bytes)?;
        commit_all(root, "pinned packages")?;
        fs::write(root.join(divergent), &other)?;
        let manager = WorktreeManager::new(root);
        let checkout = manager.ensure(Role::UnitySystems, "idea-0002-packages")?;
        let path = checkout.path.join(unchanged);
        assert!(checkout.created);
        assert!(git(&checkout.path, &["status", "--porcelain"])?.is_empty());
        assert_eq!(fs::read(checkout.path.join(divergent))?, bytes);
        assert_eq!(fs::read(root.join(divergent))?, other);
        assert_ne!(
            fs::metadata(&path)?.ino(),
            fs::metadata(root.join(unchanged))?.ino()
        );
        fs::write(&path, &other)?;
        let inode = fs::metadata(&path)?.ino();
        assert!(
            !manager
                .ensure(Role::UnitySystems, "idea-0002-packages")?
                .created
        );
        assert_eq!(fs::metadata(&path)?.ino(), inode);
        assert_eq!(fs::read(&path)?, other);
        assert_eq!(fs::read(root.join(unchanged))?, bytes);
        Ok(())
    }

    #[test]
    fn clones_are_private_and_never_substitute_a_different_package() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let src = dir.path().join("main.tgz");
        let dst = dir.path().join("branch.tgz");
        let bytes = vec![42; MIN_BYTES as usize];
        fs::write(&src, &bytes)?;
        fs::write(&dst, &bytes)?;
        assert!(clone_archive(&src, &dst)?);
        assert_ne!(fs::metadata(&src)?.ino(), fs::metadata(&dst)?.ino());
        fs::write(&dst, vec![43; bytes.len()])?;
        assert_eq!(fs::read(&src)?, bytes);
        assert!(!clone_archive(&src, &dst)?);
        assert_eq!(fs::read(&dst)?, vec![43; bytes.len()]);
        let link = dir.path().join("link.tgz");
        symlink(&src, &link)?;
        assert!(!clone_archive(&link, &dst)?);
        assert!(!clone_archive(&src, &link)?);
        assert!(link.is_symlink());
        Ok(())
    }
}
