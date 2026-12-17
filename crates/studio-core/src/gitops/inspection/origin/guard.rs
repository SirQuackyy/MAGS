//! A path-only delta can miss an unresolved file elsewhere, an empty net
//! change, or a ref currently being published. Inspect without taking a lock.
//! A lock or journal belongs to its creator. Never delete, resume or retry it.
use super::super::snapshot::Index;
use super::{OriginIssue, OriginReview};
use git2::{Repository, RepositoryState};
use std::{io::ErrorKind, path::Path};

// Do not follow a linked intermediate component while inspecting a lock.
// Unknown permissions, malformed parents and a symlink at the leaf block it.
fn absent(root: &Path, relative: &str) -> bool {
    let mut path = root.to_path_buf();
    let mut parts = relative.split('/').peekable();
    while let Some(name) = parts.next() {
        path.push(name);
        match path.symlink_metadata() {
            Err(error) => return error.kind() == ErrorKind::NotFound,
            Ok(meta) if parts.peek().is_some() && meta.is_dir() => {}
            Ok(_) => return false,
        }
    }
    false
}

pub(super) fn idle_store(git: &Path, branch: &str) -> Result<(), OriginIssue> {
    if [
        "config.lock",
        "HEAD.lock",
        "packed-refs.lock",
        "shallow.lock",
    ]
    .iter()
    .any(|file| !absent(git, file))
        || !absent(git, &format!("refs/heads/{branch}.lock"))
    {
        return Err(OriginIssue::Busy);
    }
    Ok(())
}

pub(super) fn checkout(root: &Path, plan: &OriginReview) -> Result<Option<Index>, OriginIssue> {
    let git = root.join(".git");
    idle_store(&git, &plan.branch)?;
    if [
        "index.lock",
        "FETCH_HEAD.lock",
        "ORIG_HEAD.lock",
        "mags-save.pending",
        "mags-resolve.pending",
        "MERGE_HEAD",
        "CHERRY_PICK_HEAD",
        "REVERT_HEAD",
        "MERGE_HEAD.lock",
        "CHERRY_PICK_HEAD.lock",
        "REVERT_HEAD.lock",
        "REBASE_HEAD.lock",
    ]
    .iter()
    .any(|file| !absent(&git, file))
        || !absent(&git, &format!("refs/remotes/origin/{}.lock", plan.branch))
    {
        return Err(OriginIssue::Busy);
    }
    let stamp = Index::capture(&git.join("index")).ok_or(OriginIssue::Checkout)?;
    let repo = Repository::open(root).map_err(|_| OriginIssue::Checkout)?;
    let index = repo.index().map_err(|_| OriginIssue::Checkout)?;
    if index.has_conflicts() {
        return Err(OriginIssue::Conflicts);
    }
    if repo.state() != RepositoryState::Clean {
        return Err(OriginIssue::Busy);
    }
    Ok(stamp)
}
