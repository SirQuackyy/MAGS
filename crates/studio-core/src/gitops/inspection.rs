//! Local-only Git evidence. No refresh from origin, no smudge filters, no
//! implicit parent-repository discovery and no assumption about cloud storage.
mod cache;
mod playtest;
pub use playtest::{playtest_revision, PlaytestRevision};
mod compare;
pub use compare::recovery;
pub use compare::{compare_conflict, compare_conflict_pair, Comparison, CompareError, StagePreview};
mod details;
mod snapshot;
pub use snapshot::sync_once::{SyncBlock, SyncImpact};
pub use snapshot::{inspect_workspace_checked, WorkspaceIssue};
mod transfer;
mod origin;
pub use origin::{
    Divergence, ForkPath, OriginChange, OriginIssue, OriginReview, OriginSnapshot, PullPreview,
    PushPreview,
};
pub use transfer::{
    BranchPreview, BranchRisk, LocalRisk, PushNotice, PushScope, TransferFile, TransferRisk,
};
pub use cache::{check_cached_pointer, CacheCheck};
pub use details::{Change, Conflict, Details, Pointer, Revision, Stage};
use git2::{BranchType, Repository};
use std::path::Path;

#[derive(Clone, Debug, Default, PartialEq)]
pub struct RepositoryStatus {
    pub branch: Option<String>,
    pub head: Option<String>,
    pub upstream: Option<(usize, usize)>,
    pub conflicts: Option<usize>,
    pub pointers: Option<usize>,
    pub inspected: usize,
    pub total: usize,
    pub detached: bool,
    pub details: Option<Details>,
}

pub fn lfs_pointer(content: &[u8]) -> Option<(&str, u64)> {
    let mut lines = std::str::from_utf8(content).ok()?.lines();
    if lines.next() != Some("version https://git-lfs.github.com/spec/v1") {
        return None;
    }
    let mut oid = None;
    let mut size = None;
    for line in lines {
        if let Some(value) = line.strip_prefix("oid sha256:") {
            if oid.is_some() || value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
                return None;
            }
            oid = Some(value);
        } else if let Some(value) = line.strip_prefix("size ") {
            if size.is_some() || !value.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            size = Some(value.parse().ok()?);
        } else if !line.starts_with("ext-") {
            return None;
        }
    }
    Some((oid?, size?))
}

// A visible LFS row can be selected from Project. Never let a lossy
// label impersonate a different path, or a conflict stage act as stage zero.
fn selectable_pointer_path(raw: &[u8], flags: u16) -> Option<String> {
    if (flags & 0x3000) != 0 {
        return None;
    }
    let label = details::label(raw);
    (label.as_bytes() == raw).then_some(label)
}

pub fn inspect(root: &Path) -> Option<RepositoryStatus> {
    let root = root.canonicalize().ok()?;
    let repo = open(&root)?;
    Some(read(&repo, false))
}

/// Called only on a worker while browsing Workspace. No speculative scans
/// of the worktree during Scene manipulation or while another tool is open.
pub fn inspect_workspace(root: &Path) -> Option<RepositoryStatus> {
    inspect_workspace_checked(root).ok()
}

fn open(root: &Path) -> Option<Repository> {
    let repo = Repository::open(root).ok()?;
    (repo.workdir()?.canonicalize().ok()? == root).then_some(repo)
}

fn read(repo: &Repository, browse: bool) -> RepositoryStatus {
    let mut result = RepositoryStatus::default();
    let mut transfer = None;
    if let Ok(head) = repo.head() {
        result.detached = !head.is_branch();
        result.head = head.target().map(|id| id.to_string());
        if head.is_branch() {
            result.branch = head.shorthand().ok().map(str::to_owned);
            result.upstream = (|| {
                let branch = repo
                    .find_branch(result.branch.as_deref()?, BranchType::Local)
                    .ok()?;
                let upstream = branch.upstream().ok()?;
                let local = head.target()?;
                let tracked = upstream.get().target()?;
                let counts = repo.graph_ahead_behind(local, tracked).ok()?;
                if browse && local != tracked {
                    transfer = transfer::preview(repo, local, tracked).map(|mut plan| {
                        plan.tracked_ref = std::str::from_utf8(upstream.get().name_bytes())
                            .ok()
                            .filter(|name| details::label(name.as_bytes()) == *name)
                            .map(str::to_owned);
                        plan
                    });
                }
                Some(counts)
            })();
        }
    } else {
        result.branch = repo.find_reference("HEAD").ok().and_then(|r| {
            r.symbolic_target()
                .ok()??
                .strip_prefix("refs/heads/")
                .map(str::to_owned)
        });
    }
    if browse {
        let mut details = Details::read(repo, result.head.as_deref());
        // Only the full Workspace view inspects push configuration. An equal
        // upstream, or no upstream at all, does not establish where a push goes.
        details.push_scope = result
            .branch
            .as_deref()
            .and_then(|branch| transfer::push_scope(repo, branch));
        if let Some(plan) = transfer.as_mut() {
            plan.push_scope = details.push_scope.clone();
        }
        details.transfer = transfer;
        if result.upstream.is_some() {
            details.origin = origin::prepare(repo).filter(|plan| {
                Some(&plan.branch) == result.branch.as_ref() && Some(&plan.local) == result.head.as_ref()
                    && details.transfer.as_ref().map_or_else(
                        || result.upstream == Some((0, 0)) && plan.cached == plan.local,
                        |delta| delta.upstream == plan.cached)
            });
        }
        result.details = Some(details);
    }
    if let Ok(index) = repo.index() {
        result.total = index.len();
        result.conflicts = details::conflicts(&index, result.details.as_mut());
        if let Ok(db) = repo.odb() {
            let mut count = 0;
            for entry in index.iter().take(4096) {
                // Avoid dereferencing untrusted workspace links, large binary
                // blobs, submodules, and missing promisor data.
                if matches!(entry.mode, 0o100644 | 0o100755) {
                    let Ok((length, _)) = db.read_header(entry.id) else {
                        break;
                    };
                    if length <= 1024 {
                        let Ok(blob) = db.read(entry.id) else { break };
                        if let Some((sha256, bytes)) = lfs_pointer(blob.data()) {
                            count += 1;
                            if let Some(data) = &mut result.details {
                                if data.pointers.len() < details::ROW_LIMIT {
                                    if let Some(path) =
                                        selectable_pointer_path(&entry.path, entry.flags)
                                    {
                                        data.pointers.push(Pointer {
                                            path,
                                            sha256: sha256.into(),
                                            bytes,
                                        });
                                    }
                                }
                            }
                        }
                    }
                }
                result.inspected += 1;
            }
            result.pointers = Some(count);
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn actionable_pointer_rows_require_stage_zero_and_an_exact_label() {
        let raw = b"Assets/Art/Main Lantern.glb";
        assert_eq!(selectable_pointer_path(raw, 32).unwrap().as_bytes(), raw);
        for flags in [0x1000, 0x2000, 0x3000] {
            assert!(selectable_pointer_path(raw, flags).is_none());
        }
        for bytes in [
            b"Assets/Art/Main\tLantern.glb".as_slice(),
            b"Assets/invalid\xff.glb",
            &[b'x'; 241],
        ] {
            assert!(selectable_pointer_path(bytes, 0).is_none());
        }
    }

    #[test]
    fn no_parent_or_remote_inference() {
        let dir = tempfile::tempdir().unwrap();
        assert!(inspect(dir.path()).is_none());
        let repo = Repository::init(dir.path()).unwrap();
        let child = dir.path().join("other");
        std::fs::create_dir(&child).unwrap();
        assert!(inspect(&child).is_none());
        let value = inspect(dir.path()).unwrap();
        assert_eq!((value.head, value.upstream), (None, None));
        let pointer = format!(
            "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 88\n",
            "ab".repeat(32)
        );
        std::fs::write(dir.path().join("mesh"), pointer).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("mesh")).unwrap();
        index.write().unwrap();
        let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
        let author = git2::Signature::now("Fixture", "fixture@example.invalid").unwrap();
        let id = repo
            .commit(Some("HEAD"), &author, &author, "local", &tree, &[])
            .unwrap();
        let value = inspect(dir.path()).unwrap();
        assert_eq!(value.head, Some(id.to_string()));
        assert_eq!(value.pointers, Some(1));
        assert_eq!(value.conflicts, Some(0));
        assert_eq!(value.upstream, None);
        repo.set_head_detached(id).unwrap();
        let value = inspect(dir.path()).unwrap();
        assert!(value.detached && value.branch.is_none());
    }
}
