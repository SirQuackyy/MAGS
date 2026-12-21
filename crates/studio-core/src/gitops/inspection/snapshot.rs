//! Accept one Workspace read only if the same checkout, branch, cached
//! tracking ref, push binding and Git index still describe it. There is no
//! lookup of a remote or cloud archive, and no writer lock or implicit retry.
pub(super) mod sync_once;
use super::{details, open, read, transfer, PushScope, RepositoryStatus};
use git2::{BranchType, Oid, Repository};
use same_file::Handle;
use std::{
    fs::File,
    io::{ErrorKind, Read, Seek, SeekFrom},
    path::Path,
    time::SystemTime,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceIssue {
    Unavailable,
    Changed,
}

// Git normally publishes a new index by rename. Keep the file identity alive
// and include its size, timestamp and checksum trailer to catch in-place writes
// too. A missing initial index is normal for an unborn branch. A journal and
// an existing index.lock must stay inspectable for interrupted-operation UX.
#[derive(PartialEq)]
pub(super) struct Index {
    file: Handle,
    size: u64,
    modified: SystemTime,
    tail: [u8; 32],
}

impl Index {
    pub(super) fn capture(path: &Path) -> Option<Option<Self>> {
        match path.symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => return Some(None),
            Ok(m) if m.is_file() => {}
            _ => return None,
        }
        let mut file = File::open(path).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        let size = meta.len();
        let mut tail = [0; 32];
        let offset = size.saturating_sub(tail.len() as u64);
        file.seek(SeekFrom::Start(offset)).ok()?;
        file.read_exact(&mut tail[..(size - offset) as usize])
            .ok()?;
        Some(Some(Self {
            file: Handle::from_file(file).ok()?,
            modified: meta.modified().ok()?,
            size,
            tail,
        }))
    }
}

#[derive(PartialEq)]
struct Scope {
    workdir: Handle,
    git: Handle,
    branch: Option<Vec<u8>>,
    head: Option<Oid>,
    tracked: Option<(Vec<u8>, Oid)>,
    push: Option<PushScope>,
    index: Option<Index>,
}

impl Scope {
    fn capture(repo: &Repository) -> Option<Self> {
        let raw = repo.find_reference("HEAD").ok()?;
        let branch = raw.symbolic_target_bytes().map(<[u8]>::to_vec);
        let head = match repo.head() {
            Ok(r) => Some(r.target()?),
            Err(e) if e.code() == git2::ErrorCode::UnbornBranch => None,
            Err(_) => return None,
        };
        let name = branch
            .as_deref()
            .and_then(|b| b.strip_prefix(b"refs/heads/"))
            .and_then(|b| std::str::from_utf8(b).ok());
        let tracked = name.and_then(|name| {
            let local = repo.find_branch(name, BranchType::Local).ok()?;
            let upstream = local.upstream().ok()?;
            let reference = upstream.get();
            Some((reference.name_bytes().to_vec(), reference.target()?))
        });
        let push = name.and_then(|name| transfer::push_scope(repo, name));
        Some(Self {
            workdir: Handle::from_path(repo.workdir()?).ok()?,
            git: Handle::from_path(repo.path()).ok()?,
            branch,
            head,
            tracked,
            push,
            index: Index::capture(&repo.path().join("index"))?,
        })
    }
}

pub fn inspect_workspace_checked(root: &Path) -> Result<RepositoryStatus, WorkspaceIssue> {
    checked(root, |repo| read(repo, true))
}

fn checked(
    root: &Path,
    scan: impl FnOnce(&Repository) -> RepositoryStatus,
) -> Result<RepositoryStatus, WorkspaceIssue> {
    use WorkspaceIssue::*;
    let root = root.canonicalize().map_err(|_| Unavailable)?;
    let repo = open(&root).ok_or(Unavailable)?;
    let before = Scope::capture(&repo).ok_or(Unavailable)?;
    let mut status = scan(&repo);
    // Read working files last. Large history and index walks can otherwise
    // leave an old clean sample on screen even before the first paint.
    let latest = open(&root).ok_or(Changed)?;
    let details = status.details.as_mut().ok_or(Changed)?;
    details.changes = details::changes(&latest);
    let expected_branch = before
        .branch
        .as_deref()
        .and_then(|b| b.strip_prefix(b"refs/heads/"))
        .and_then(|b| std::str::from_utf8(b).ok());
    if before != Scope::capture(&latest).ok_or(Changed)?
        || status.branch.as_deref() != expected_branch
        || status.head != before.head.map(|id| id.to_string())
        || details.push_scope != before.push
    {
        return Err(Changed);
    }
    Ok(status)
}

#[cfg(test)]
mod tests;
