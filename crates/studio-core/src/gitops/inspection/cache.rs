//! Optional verification of one standard local Git LFS cache entry. There
//! is no fallback to the network, an alternate object store or a smudge tool.
use super::{inspect_workspace, Pointer};
use sha2::{Digest, Sha256};
use std::io::{ErrorKind, Read};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CacheCheck {
    Matched,
    Missing,
    Different,
    Stale,
    Unsupported,
    Oversize,
    Unreadable,
}

fn current(root: &Path, pointer: &Pointer) -> bool {
    inspect_workspace(root)
        .and_then(|r| r.details)
        .is_some_and(|d| d.pointers.contains(pointer))
}

/// A receipt refers only to the declared object at the time of inspection.
/// The displayed path is never joined to the repository or executed.
pub fn check_cached_pointer(root: &Path, pointer: &Pointer) -> CacheCheck {
    let Ok(root) = root.canonicalize() else {
        return CacheCheck::Unreadable;
    };
    let Ok(repo) = git2::Repository::open(&root) else {
        return CacheCheck::Unreadable;
    };
    let git = root.join(".git");
    let default_store = repo.config().is_ok_and(|config| {
        matches!(config.get_entry("lfs.storage"), Err(e) if e.code() == git2::ErrorCode::NotFound)
    });
    if !git.symlink_metadata().is_ok_and(|m| m.is_dir())
        || repo.path().canonicalize().ok().as_ref() != Some(&git)
        || repo.commondir().canonicalize().ok().as_ref() != Some(&git)
        || !default_store
    {
        return CacheCheck::Unsupported;
    }
    let oid = &pointer.sha256;
    if oid.len() != 64 || !oid.bytes().all(|b| b.is_ascii_hexdigit()) || !current(&root, pointer) {
        return CacheCheck::Stale;
    }
    if pointer.bytes > 256 * 1024 * 1024 {
        return CacheCheck::Oversize;
    }
    let mut path = git;
    for part in ["lfs", "objects", &oid[..2], &oid[2..4], oid.as_str()] {
        path.push(part);
        match path.symlink_metadata() {
            Ok(m) if part == oid && m.is_file() => {
                if m.len() != pointer.bytes {
                    return CacheCheck::Different;
                }
            }
            Ok(m) if part != oid && m.is_dir() => {}
            Ok(_) => return CacheCheck::Unsupported,
            Err(e) if e.kind() == ErrorKind::NotFound => return CacheCheck::Missing,
            Err(_) => return CacheCheck::Unreadable,
        }
    }
    if path.canonicalize().ok().as_ref() != Some(&path) {
        return CacheCheck::Unsupported;
    }
    let Ok(file) = std::fs::File::open(&path) else {
        return CacheCheck::Unreadable;
    };
    let mut hash = Sha256::new();
    let mut data = file.take(pointer.bytes + 1);
    let mut buffer = vec![0; 64 * 1024];
    let mut read = 0;
    loop {
        match data.read(&mut buffer) {
            Ok(0) => break,
            Ok(n) => {
                hash.update(&buffer[..n]);
                read += n as u64;
            }
            Err(err) if err.kind() == ErrorKind::Interrupted => continue,
            Err(_) => return CacheCheck::Unreadable,
        }
    }
    if !current(&root, pointer) {
        return CacheCheck::Stale;
    }
    let actual: String = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    if read != pointer.bytes || actual != *oid {
        return CacheCheck::Different;
    }
    CacheCheck::Matched
}

#[test]
fn only_the_exact_local_object_earns_a_match() {
    use std::fs;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let repo = git2::Repository::init(root).unwrap();
    let oid = crate::golden::sha256_hex(b"test");
    let pointer = Pointer {
        path: "Asset.pointer".into(),
        sha256: oid.clone(),
        bytes: 4,
    };
    let path = root.join(&pointer.path);
    fs::write(
        &path,
        format!("version https://git-lfs.github.com/spec/v1\noid sha256:{oid}\nsize 4\n"),
    )
    .unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(&pointer.path)).unwrap();
    index.write().unwrap();
    let object = repo
        .path()
        .join("lfs/objects")
        .join(&oid[..2])
        .join(&oid[2..4])
        .join(&oid);
    let check = || check_cached_pointer(root, &pointer);
    assert_eq!(check(), CacheCheck::Missing);
    fs::create_dir_all(object.parent().unwrap()).unwrap();
    fs::write(&object, b"test").unwrap();
    assert_eq!(check(), CacheCheck::Matched);
    fs::write(&object, b"tEst").unwrap();
    assert_eq!(check(), CacheCheck::Different);
    fs::write(&object, b"x").unwrap();
    assert_eq!(check(), CacheCheck::Different);
    #[cfg(unix)]
    {
        fs::remove_file(&object).unwrap();
        std::os::unix::fs::symlink(&path, &object).unwrap();
        assert_eq!(check(), CacheCheck::Unsupported);
    }
    index.remove_path(Path::new(&pointer.path)).unwrap();
    index.write().unwrap();
    assert_eq!(check(), CacheCheck::Stale);
}
