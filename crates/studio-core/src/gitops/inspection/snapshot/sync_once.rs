//! A local, temporary guard for the explicit desktop Sync once review.
//! Never read a remote, invoke Git helpers, or interpret a pairing secret.
//! Hash the staged revision, mode and bytes of Git-reported local changes.
//! The adapter still owns its manifest and conditional writes.
mod changed_files;
use super::{details, open, Handle, Path, Scope};
use crate::golden::sha256_hex;
use git2::{Repository, RepositoryState};
use std::{
    fs::File,
    io::{ErrorKind, Read},
    path::PathBuf,
    time::{Duration, Instant},
};

const MAX_BINDING: u64 = 64 * 1024;
const VALID_FOR: Duration = Duration::from_secs(120);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SyncBlock {
    Binding,
    Busy,
    Unresolved,
    UnsafeFile,
    Limit,
    Unknown,
    Changed,
    Expired,
}

/// Intentionally private. In particular the pairing digest must never be
/// displayed as an accepted service digest or copied into the activity log.
#[derive(PartialEq)]
struct Identity {
    path: PathBuf,
    folder: Handle,
    binding: Option<String>,
    checkout: Option<Scope>,
}

fn binding(root: &Path) -> Result<Option<String>, SyncBlock> {
    let path = root.join(".mags-workspace.json");
    let meta = match path.symlink_metadata() {
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(None),
        Ok(m) if m.is_file() && (1..=MAX_BINDING).contains(&m.len()) => m,
        _ => return Err(SyncBlock::Binding),
    };
    let file = File::open(&path).map_err(|_| SyncBlock::Binding)?;
    let mut bytes = Vec::new();
    (&file)
        .take(MAX_BINDING + 1)
        .read_to_end(&mut bytes)
        .map_err(|_| SyncBlock::Binding)?;
    if bytes.len() as u64 != meta.len()
        || Handle::from_file(file).map_err(|_| SyncBlock::Binding)?
            != Handle::from_path(&path).map_err(|_| SyncBlock::Binding)?
        || !path.symlink_metadata().is_ok_and(|m| m.is_file())
    {
        return Err(SyncBlock::Binding);
    }
    Ok(Some(sha256_hex(&bytes)))
}

impl Identity {
    fn capture(root: &Path) -> Result<(Self, Option<Repository>), SyncBlock> {
        use SyncBlock::*;
        let path = root.canonicalize().map_err(|_| Unknown)?;
        let folder = Handle::from_path(&path).map_err(|_| Unknown)?;
        let binding = binding(&path)?;
        // An existing but invalid marker is never an ordinary non-Git folder.
        let (repo, checkout) = match path.join(".git").symlink_metadata() {
            Err(e) if e.kind() == ErrorKind::NotFound => (None, None),
            Ok(m) if m.is_file() || m.is_dir() => {
                let repo = open(&path).ok_or(Unknown)?;
                if !repo
                    .path()
                    .join("index.lock")
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == ErrorKind::NotFound)
                {
                    return Err(Busy);
                }
                let scope = Scope::capture(&repo).ok_or(Unknown)?;
                if repo.state() != RepositoryState::Clean
                    || repo.index().map_err(|_| Unknown)?.has_conflicts()
                {
                    return Err(Unresolved);
                }
                if let Some(raw) = &scope.branch {
                    let name = raw.strip_prefix(b"refs/heads/").ok_or(Unknown)?;
                    if name.is_empty() || details::label(name).as_bytes() != name {
                        return Err(Unknown);
                    }
                } else if scope.head.is_none() {
                    return Err(Unknown);
                }
                (Some(repo), Some(scope))
            }
            _ => return Err(Unknown),
        };
        Ok((
            Self {
                path,
                folder,
                binding,
                checkout,
            },
            repo,
        ))
    }
}

pub struct SyncImpact {
    identity: Identity,
    changes: Option<Vec<details::Change>>,
    local_digest: Option<[u8; 32]>,
    checked: Instant,
}

impl SyncImpact {
    pub fn inspect(root: &Path) -> Result<Self, SyncBlock> {
        let (identity, repo) = Identity::capture(root)?;
        let (changes, local_digest) = if let Some(repo) = repo.as_ref() {
            let (rows, digest) = changed_files::capture(repo, &identity.path)?;
            (
                Some(details::display_changes(&rows, rows.len())),
                Some(digest),
            )
        } else {
            (None, None)
        };
        if Identity::capture(root)?.0 != identity {
            return Err(SyncBlock::Changed);
        }
        Ok(Self {
            identity,
            changes,
            local_digest,
            checked: Instant::now(),
        })
    }

    pub fn has_binding(&self) -> bool {
        self.identity.binding.is_some()
    }

    pub fn branch(&self) -> Option<&str> {
        let raw = self.identity.checkout.as_ref()?.branch.as_deref()?;
        std::str::from_utf8(raw.strip_prefix(b"refs/heads/")?).ok()
    }

    pub fn head(&self) -> Option<String> {
        self.identity
            .checkout
            .as_ref()?
            .head
            .map(|id| id.to_string())
    }

    /// At most 100 local display rows. Never use labels to address files.
    pub fn changes(&self) -> Option<(usize, &[details::Change])> {
        self.review_rows()
            .map(|rows| (rows.len(), &rows[..rows.len().min(details::ROW_LIMIT)]))
    }

    /// All reviewed status entries in Git order. The capture already limits
    /// this to 4096 files. Only the current page is rendered by the desktop.
    /// The labels are for display only and must never be passed to file APIs.
    pub fn review_rows(&self) -> Option<&[details::Change]> {
        self.changes.as_deref()
    }

    pub fn age(&self) -> Duration {
        self.checked.elapsed()
    }

    pub fn expired(&self) -> bool {
        self.age() >= VALID_FOR
    }

    /// Recheck only the exact scope offered for inspection. This cannot
    /// substitute for the adapter's own file hashes and conditional writes.
    pub fn recheck(&self, root: &Path) -> Result<(), SyncBlock> {
        if self.expired() {
            return Err(SyncBlock::Expired);
        }
        let current = Self::inspect(root)?;
        if self.expired() {
            return Err(SyncBlock::Expired);
        }
        if self.identity != current.identity || self.local_digest != current.local_digest {
            return Err(SyncBlock::Changed);
        }
        Ok(())
    }
}

#[test]
fn expired_local_snapshot_is_not_released_by_identical_facts() {
    let project = tempfile::tempdir().unwrap();
    let mut review = SyncImpact::inspect(project.path()).unwrap();
    review.checked = Instant::now() - VALID_FOR;
    assert_eq!(review.recheck(project.path()), Err(SyncBlock::Expired));
}

#[test]
fn interrupted_merge_is_not_a_syncable_checkout() {
    use std::fs;
    let project = tempfile::tempdir().unwrap();
    let repo = Repository::init(project.path()).unwrap();
    let review = SyncImpact::inspect(project.path()).unwrap();
    let marker = repo.path().join("MERGE_HEAD");
    fs::write(&marker, "a".repeat(40)).unwrap();
    assert_eq!(review.recheck(project.path()), Err(SyncBlock::Unresolved));
    assert_eq!(fs::read_to_string(&marker).unwrap(), "a".repeat(40));
}
