//! Bind a manual review to the exact local changes without opening Git blobs
//! for display, running helpers or treating display labels as file names.
use super::{Path, Read, Repository, SyncBlock, SyncBlock::*};
use git2::{ObjectType, Status, StatusOptions, Statuses};
use sha2::{Digest, Sha256};
use std::{
    fs::{File, Metadata},
    io::{self, ErrorKind},
};

const MAX_FILES: usize = 4096;
const MAX_FILE: u64 = 64 * 1024 * 1024;
const MAX_TOTAL: u64 = MAX_FILE * 4;

pub(super) fn capture<'a>(
    repo: &'a Repository,
    root: &Path,
) -> Result<(Statuses<'a>, [u8; 32]), SyncBlock> {
    // Workspace summaries can group a new folder as a single row. A review
    // must cover the individual files, even beyond the last displayed page.
    let mut opts = StatusOptions::new();
    opts.include_untracked(true)
        .include_unreadable(true)
        .recurse_untracked_dirs(true)
        .include_ignored(false)
        .exclude_submodules(true)
        .update_index(false)
        .no_refresh(true);
    let rows = repo.statuses(Some(&mut opts)).map_err(|_| Unknown)?;
    if rows.len() > MAX_FILES {
        return Err(Limit);
    }
    let index = repo.index().map_err(|_| Unknown)?;
    let odb = repo.odb().map_err(|_| Unknown)?;
    let mut budget = MAX_TOTAL;
    let mut hash = Sha256::new();
    for row in rows.iter() {
        let flags = row.status();
        if flags.intersects(Status::WT_UNREADABLE | Status::CONFLICTED) {
            return Err(Unresolved);
        }
        let raw = row.path_bytes();
        let path = relative(raw)?;
        hash.update((raw.len() as u64).to_le_bytes());
        hash.update(raw);
        hash.update(flags.bits().to_le_bytes());
        // Stage zero identifies the reviewed blob even if a subsequent edit
        // leaves both the worktree bytes and the displayed status unchanged.
        match index.get_path(path, 0) {
            Some(entry)
                if entry.path == raw
                    && matches!(entry.mode, 0o100644 | 0o100755)
                    && matches!(odb.read_header(entry.id), Ok((_, ObjectType::Blob))) =>
            {
                hash.update(entry.mode.to_le_bytes());
                hash.update(entry.id.as_bytes());
            }
            None if flags.intersects(Status::WT_NEW | Status::INDEX_DELETED) => {
                hash.update(0u32.to_le_bytes());
            }
            _ => return Err(UnsafeFile),
        }
        working_file(root, path, flags, &mut budget, &mut hash)?;
    }
    Ok((rows, hash.finalize().into()))
}

fn relative(raw: &[u8]) -> Result<&Path, SyncBlock> {
    // Reject paths whose interpretation could differ between Git and the OS.
    let text = std::str::from_utf8(raw).map_err(|_| UnsafeFile)?;
    if raw.len() > 4096
        || text.contains(['\\', '\0'])
        || text.split('/').count() > 64
        || text.split('/').any(|c| {
            matches!(c, "" | "." | "..")
                || c.eq_ignore_ascii_case(".git")
                || cfg!(windows) && (c.contains(':') || c.ends_with(['.', ' ']))
        })
    {
        return Err(UnsafeFile);
    }
    Ok(Path::new(text))
}

fn working_file(
    root: &Path,
    path: &Path,
    flags: Status,
    budget: &mut u64,
    hash: &mut Sha256,
) -> Result<(), SyncBlock> {
    let mut file = match open(root, path) {
        Ok(f) => f,
        Err(e) if e.kind() == ErrorKind::NotFound => {
            // A Git-reported deletion is a legitimate reviewed state. Never
            // silently reinterpret a disappearing modified file as a deletion.
            if flags.intersects(Status::WT_DELETED | Status::INDEX_DELETED)
                && !flags.intersects(Status::WT_NEW | Status::WT_MODIFIED | Status::WT_TYPECHANGE)
            {
                hash.update([0]);
                return Ok(());
            }
            return Err(Changed);
        }
        Err(_) => return Err(UnsafeFile),
    };
    if flags.contains(Status::WT_DELETED) {
        return Err(Changed);
    }
    let before = file.metadata().map_err(|_| UnsafeFile)?;
    if !before.is_file() {
        return Err(UnsafeFile);
    }
    let size = before.len();
    if size > MAX_FILE || size > *budget {
        return Err(Limit);
    }
    *budget -= size;
    let modified = before.modified().map_err(|_| UnsafeFile)?;
    hash.update([1]);
    hash.update(mode(&before).to_le_bytes());
    hash.update(size.to_le_bytes());
    let mut remaining = size;
    let mut buffer = [0u8; 32 * 1024];
    while remaining != 0 {
        let n = remaining.min(buffer.len() as u64) as usize;
        file.read_exact(&mut buffer[..n]).map_err(|_| Changed)?;
        hash.update(&buffer[..n]);
        remaining -= n as u64;
    }
    // Check both the original descriptor and a fresh, no-follow lookup.
    // Reject growth, replacement or an in-place rewrite during observation.
    let current = open(root, path).map_err(|_| Changed)?;
    for item in [&file, &current] {
        let after = item.metadata().map_err(|_| Changed)?;
        if !after.is_file()
            || after.len() != size
            || mode(&after) != mode(&before)
            || after.modified().ok() != Some(modified)
        {
            return Err(Changed);
        }
    }
    if same_file::Handle::from_file(file).map_err(|_| Changed)?
        != same_file::Handle::from_file(current).map_err(|_| Changed)?
    {
        return Err(Changed);
    }
    Ok(())
}

#[cfg(unix)]
fn mode(meta: &Metadata) -> u32 {
    use std::os::unix::fs::MetadataExt;
    meta.mode()
}
#[cfg(not(unix))]
fn mode(meta: &Metadata) -> u32 {
    u32::from(meta.permissions().readonly())
}

#[cfg(unix)]
fn open(root: &Path, relative: &Path) -> io::Result<File> {
    use std::{
        ffi::CString,
        os::unix::{
            ffi::OsStrExt,
            fs::OpenOptionsExt,
            io::{AsRawFd, FromRawFd},
        },
    };
    let mut current = File::options()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(root)?;
    let mut parts = relative.iter().peekable();
    while let Some(part) = parts.next() {
        let name = CString::new(part.as_bytes()).map_err(io::Error::other)?;
        let mut flags =
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY;
        if parts.peek().is_some() {
            flags |= libc::O_DIRECTORY;
        }
        // SAFETY: current owns a valid directory fd for this call. name is
        // one NUL-terminated component. O_CREAT is absent. Only a successful
        // openat supplies a fresh fd whose ownership passes to File exactly once.
        let fd = unsafe { libc::openat(current.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        current = unsafe { File::from_raw_fd(fd) };
    }
    Ok(current)
}

#[cfg(not(unix))]
fn open(root: &Path, relative: &Path) -> io::Result<File> {
    let mut path = root.to_owned();
    for part in relative {
        path.push(part);
        let meta = path.symlink_metadata()?;
        if meta.is_symlink() {
            return Err(io::Error::other("Linked path"));
        }
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            if meta.file_attributes() & 0x400 != 0 {
                return Err(io::Error::other("Reparse point"));
            }
        }
    }
    let mut options = File::options();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        options.custom_flags(0x0020_0000); // FILE_FLAG_OPEN_REPARSE_POINT
    }
    let file = options.open(&path)?;
    if path.canonicalize()? != root.canonicalize()?.join(relative) {
        return Err(io::Error::other("Path changed"));
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn staged_fingerprint_binds_exact_object_and_mode_and_requires_an_available_blob() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let repo = Repository::init(root).unwrap();
        let rel = Path::new("A");
        fs::write(root.join(rel), "initial").unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(rel).unwrap();
        index.write().unwrap();
        fs::write(root.join(rel), "working copy").unwrap();
        let stage = |id, mode| {
            let mut index = repo.index().unwrap();
            let mut entry = index.get_path(rel, 0).unwrap();
            entry.id = id;
            entry.mode = mode;
            index.add(&entry).unwrap();
            index.write().unwrap();
        };
        let snapshot = || {
            let (rows, digest) = capture(&repo, root).unwrap();
            assert_eq!(rows.len(), 1);
            (rows.get(0).unwrap().status(), digest)
        };
        let (status, a) = snapshot();
        let id = repo.blob(b"updated").unwrap();
        stage(id, 0o100644);
        let (second, b) = snapshot();
        stage(id, 0o100755);
        let (third, c) = snapshot();
        assert_eq!((status, status), (second, third));
        assert_ne!(a, b);
        assert_ne!(b, c);
        // A repository-backed Index refuses to stage absent data. Open
        // only this disposable, unbound index to simulate a lost blob.
        let mut damaged = git2::Index::open(&repo.path().join("index")).unwrap();
        let mut entry = damaged.get_path(rel, 0).unwrap();
        entry.id = git2::Oid::from_bytes(&[0x11; 20]).unwrap();
        damaged.add(&entry).unwrap();
        damaged.write().unwrap();
        let repo = Repository::open(root).unwrap();
        assert!(matches!(capture(&repo, root), Err(UnsafeFile)));
        assert_eq!(fs::read(root.join(rel)).unwrap(), b"working copy");
    }

    #[test]
    fn unsafe_or_ambiguous_relative_paths_are_never_opened() {
        for raw in [
            "",
            "../a",
            "/outside",
            "Assets//x",
            "Assets/./file",
            ".GIT/index",
            "sub/../target",
            "a\\b",
        ] {
            assert_eq!(relative(raw.as_bytes()), Err(UnsafeFile));
        }
        assert_eq!(relative(&[0xff]), Err(UnsafeFile));
    }

    #[test]
    fn missing_changed_file_and_exhausted_or_oversized_reads_are_not_empty_snapshots() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let path = Path::new("Image.raw");
        let check =
            |mut budget| working_file(root, path, Status::WT_NEW, &mut budget, &mut Sha256::new());
        assert_eq!(check(MAX_TOTAL), Err(Changed));
        let file = File::create(root.join(path)).unwrap();
        file.set_len(5).unwrap();
        assert_eq!(check(5), Ok(()));
        assert_eq!(check(4), Err(Limit));
        file.set_len(MAX_FILE + 1).unwrap();
        assert_eq!(check(MAX_TOTAL), Err(Limit));
        let repo = Repository::init(root).unwrap();
        assert!(matches!(capture(&repo, root), Err(Limit)));
        assert_eq!(file.metadata().unwrap().len(), MAX_FILE + 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_parent_symlink_is_not_followed_even_for_a_reported_deletion() {
        let tmp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        fs::write(other.path().join("A"), b"preview").unwrap();
        std::os::unix::fs::symlink(other.path(), tmp.path().join("Assets")).unwrap();
        for flag in [Status::WT_DELETED, Status::WT_NEW] {
            let mut budget = MAX_TOTAL;
            assert_eq!(
                working_file(
                    tmp.path(),
                    Path::new("Assets/A"),
                    flag,
                    &mut budget,
                    &mut Sha256::new()
                ),
                Err(UnsafeFile)
            );
            assert_eq!(budget, MAX_TOTAL);
        }
    }
}
