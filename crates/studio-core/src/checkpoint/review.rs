//! Project-bound, read-only review of a local agent checkpoint. A checkpoint
//! records both the desired working tree and its parent (the resulting index).
use super::{ref_name, rewind_plan};
use crate::{
    db::CheckpointRow,
    golden::sha256_hex,
    worktree::{self, WorktreeManager},
    Role,
};
use anyhow::{ensure, Context, Result};
use git2::{
    Delta, FileMode, ObjectType, Oid, Repository, RepositoryState, StatusOptions,
    WorktreeLockStatus,
};
use same_file::Handle;
use std::{
    fs,
    io::{ErrorKind, Read},
    path::{Path, PathBuf},
};

mod apply;
mod impact;
pub use impact::Difference;
#[cfg(test)]
mod tests;

const MAX_INDEX: u64 = 32 * 1024 * 1024;
const MAX_FILE: u64 = 32 * 1024 * 1024;
const MAX_TOTAL: u64 = 128 * 1024 * 1024;

#[derive(PartialEq)]
pub struct Review {
    pub id: i64,
    pub idea: String,
    pub task: String,
    pub step: i64,
    pub checkout: String,
    pub branch: String,
    pub head: String,
    pub parent: String,
    pub snapshot: String,
    pub changes: Vec<Change>,
    pub reset: Vec<String>,
    pub reverts_thread: bool,
    pub blocked: Option<&'static str>,
    pub(crate) unconfirmed: bool,
    pub recovery: String,
    pub retained: Option<String>,
    root: PathBuf,
    path: PathBuf,
    checkpoint: String,
    checkpoint_ref: String,
    index: String,
    identity: [Handle; 4],
    pending: String,
    pub(crate) workflow: String,
    pub(crate) integration: Option<String>,
}

#[derive(PartialEq)]
pub struct Change {
    pub path: String,
    pub action: &'static str,
    pub before: Option<String>,
    pub after: Option<String>,
    pub bytes: usize,
    pub before_bytes: usize,
    pub difference: Difference,
    pub mode_changed: bool,
}

pub fn same_row(a: &CheckpointRow, b: &CheckpointRow) -> bool {
    a.id == b.id
        && a.idea_id == b.idea_id
        && a.task_id == b.task_id
        && a.step == b.step
        && a.label == b.label
        && a.worktree == b.worktree
        && a.ref_name == b.ref_name
        && a.commit_oid == b.commit_oid
        && a.thread_id == b.thread_id
        && a.next_turn_id == b.next_turn_id
        && a.state == b.state
        && a.created_ms == b.created_ms
}

fn absent(path: &Path) -> bool {
    path.symlink_metadata()
        .is_err_and(|e| e.kind() == ErrorKind::NotFound)
}
fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 180
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn valid_path(path: &str) -> bool {
    path.len() <= 512
        && !path.chars().any(char::is_control)
        && !path.contains(['\\', ':'])
        && path.split('/').all(|p| {
            !p.is_empty()
                && !matches!(p, "." | "..")
                && !p.eq_ignore_ascii_case(".git")
                && p.trim() == p
                && !p.ends_with('.')
        })
}
fn bounded(path: &Path, limit: u64) -> Result<Vec<u8>> {
    let m = path.symlink_metadata()?;
    ensure!(
        m.is_file() && m.len() <= limit,
        "A file is linked, too large or unavailable."
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        ensure!(m.nlink() == 1, "A file has multiple hard links.");
    }
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(limit + 1)
        .read_to_end(&mut bytes)?;
    ensure!(m.len() == bytes.len() as u64, "File changed during review.");
    Ok(bytes)
}
fn matches_file(root: &Path, path: &str, expected: Option<&str>) -> bool {
    let mut here = root.to_owned();
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        here.push(part);
        if absent(&here) {
            return expected.is_none();
        }
        if parts.peek().is_some() && !here.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            return false;
        }
    }
    let Some(id) = expected.and_then(|v| Oid::from_str(v).ok()) else {
        return false;
    };
    bounded(&here, MAX_FILE).is_ok_and(|data| {
        Oid::hash_object_ext(ObjectType::Blob, &data, id.object_format()).ok() == Some(id)
    })
}
fn blob<'r>(repo: &'r Repository, id: Oid, used: &mut u64) -> Result<git2::Blob<'r>> {
    let (size, kind) = repo.odb()?.read_header(id)?;
    ensure!(
        kind == ObjectType::Blob && size as u64 <= MAX_FILE && *used + size as u64 <= MAX_TOTAL,
        "Restore exceeds the bounded file review."
    );
    *used += size as u64;
    let blob = repo.find_blob(id)?;
    ensure!(
        blob.content().len() == size
            && Oid::hash_object_ext(kind, blob.content(), id.object_format())? == id,
        "Checkpoint content is damaged."
    );
    ensure!(
        crate::gitops::inspection::lfs_pointer(blob.content()).is_none(),
        "Inspect LFS-backed changes in the task checkout before restoring."
    );
    Ok(blob)
}
fn identity(repo: &Repository, path: &Path) -> Result<[Handle; 4]> {
    Ok([
        Handle::from_path(repo.commondir())?,
        Handle::from_path(repo.path())?,
        Handle::from_path(path)?,
        Handle::from_path(repo.path().join("index"))?,
    ])
}
fn missing_ref(repo: &Repository, name: &str) -> bool {
    repo.find_reference(name)
        .is_err_and(|e| e.code() == git2::ErrorCode::NotFound)
}

// The checkout may have moved to the checkpoint parent by the time
// Workspace reopens. Read the recorded recovery identity, never infer the
// earlier tip from today's HEAD. Do not follow arbitrary refs from a blob.
fn retained(repo: &Repository, pending: &str, checkpoint: i64, snapshot: &str) -> Option<String> {
    let id = repo.find_reference(pending).ok()?.target()?;
    let (size, kind) = repo.odb().ok()?.read_header(id).ok()?;
    if size > 256 || kind != ObjectType::Blob {
        return None;
    }
    let record = repo.find_blob(id).ok()?;
    let data = record.content();
    if data.len() != size || Oid::hash_object_ext(kind, data, id.object_format()).ok()? != id {
        return None;
    }
    let key = std::str::from_utf8(data).ok()?;
    verified_recovery(repo, key, checkpoint, snapshot)
}

fn verified_recovery(
    repo: &Repository,
    key: &str,
    checkpoint: i64,
    snapshot: &str,
) -> Option<String> {
    let previous = key
        .strip_prefix(&format!("refs/mags/restore/{checkpoint}/"))?
        .strip_suffix(&format!("/{snapshot}"))?;
    if previous.len() != snapshot.len() {
        return None;
    }
    let tip = Oid::from_str(previous).ok()?;
    if tip.to_string() != previous
        || repo.find_reference(key).ok()?.target() != Some(tip)
        || repo.find_commit(tip).is_err()
    {
        return None;
    }
    Some(key.to_owned())
}

impl Review {
    // Acknowledgement removes the pending marker. HEAD then points at the
    // checkpoint parent, so it cannot tell us which commit we retained.
    pub(crate) fn history_key(&self) -> String {
        format!(
            "mags-restore-tip:{}/{}/{}/{}",
            self.checkout, self.task, self.id, self.snapshot
        )
    }

    pub(crate) fn read_history(&mut self, db: &crate::db::Db) -> Result<()> {
        if self.retained.is_some() {
            return Ok(());
        }
        let Some(tip) = db.meta_get(&self.history_key())? else {
            return Ok(());
        };
        if tip.len() != self.snapshot.len() {
            return Ok(());
        }
        let repo = Repository::open(&self.path)?;
        // Even a damaged pending marker outranks an older receipt. Never
        // substitute a previous restore for an unconfirmed one.
        if missing_ref(&repo, &self.pending) {
            let key = format!("refs/mags/restore/{}/{tip}/{}", self.id, self.snapshot);
            self.retained = verified_recovery(&repo, &key, self.id, &self.snapshot);
        }
        Ok(())
    }
}

pub(crate) fn inspect(
    project: &Path,
    cp: &CheckpointRow,
    role: Role,
    reset: Vec<String>,
    workflow: String,
) -> Result<Review> {
    ensure!(
        valid_id(&cp.idea_id)
            && valid_id(&cp.task_id)
            && cp.step > 0
            && cp.id > 0
            && cp.ref_name == ref_name(&cp.idea_id, &cp.task_id, cp.step),
        "This checkpoint has no supported task identity."
    );
    let root = project.canonicalize()?;
    let path = cp.worktree.canonicalize()?;
    ensure!(
        path != root
            && cp.worktree.symlink_metadata()?.is_dir()
            && cp
                .worktree
                .parent()
                .context("Missing worktree parent.")?
                .symlink_metadata()?
                .is_dir()
            && path.join(".git").symlink_metadata()?.is_file(),
        "Only a registered agent checkout can be restored."
    );
    let manager = WorktreeManager::new(&root);
    let task = WorktreeManager::task_name(&cp.idea_id, role, &cp.task_id);
    let shared = format!("{}-{}", role.dir(), cp.idea_id);
    let (name, branch) = if path == manager.path_for(&task) {
        (task.clone(), format!("studio/{}/{task}", cp.idea_id))
    } else {
        ensure!(
            path == manager.path_for(&shared),
            "The checkpoint belongs to another checkout."
        );
        (shared, worktree::role_branch(&cp.idea_id, role))
    };
    let main = Repository::open(&root)?;
    let wt = main.find_worktree(&name)?;
    wt.validate()?;
    let repo = Repository::open(&path)?;
    ensure!(
        main.workdir().context("Missing project.")?.canonicalize()? == root
            && wt.path().canonicalize()? == path
            && wt.is_locked()? == WorktreeLockStatus::Unlocked
            && repo.is_worktree()
            && repo
                .workdir()
                .context("Missing checkout.")?
                .canonicalize()?
                == path
            && repo.commondir().canonicalize()? == main.commondir().canonicalize()?
            && repo.path().canonicalize()?
                == main
                    .commondir()
                    .canonicalize()?
                    .join("worktrees")
                    .join(&name),
        "The registered task checkout moved or is locked."
    );
    let reference = format!("refs/heads/{branch}");
    let head = repo.head()?;
    ensure!(
        head.is_branch()
            && head.name()? == reference
            && repo.find_reference("HEAD")?.symbolic_target()? == Some(reference.as_str()),
        "The task branch changed. Reopen its original checkout."
    );
    let tip = head.peel_to_commit()?;
    let snapshot = repo.find_commit(cp.commit_oid.parse()?)?;
    ensure!(
        snapshot.parent_count() == 1
            && snapshot.id().to_string() == cp.commit_oid
            && repo.find_reference(&cp.ref_name)?.target() == Some(snapshot.id()),
        "The saved checkpoint is missing or was replaced."
    );
    let parent = snapshot.parent(0)?;
    ensure!(
        tip.id() == parent.id() || repo.graph_descendant_of(tip.id(), parent.id())?,
        "The current task history no longer descends from this checkpoint."
    );
    let ids = identity(&repo, &path)?;
    let bytes = bounded(&repo.path().join("index"), MAX_INDEX)?;
    let index = repo.index()?;
    ensure!(
        !index.has_conflicts()
            && index.iter().all(|e| e.flags & 0x8000 == 0
                && e.flags_extended & 0x6000 == 0
                && e.mode != 0o160000),
        "The checkout has conflicts, hidden index entries or submodules."
    );
    let mut status = StatusOptions::new();
    status
        .include_untracked(false)
        .include_ignored(false)
        .update_index(false);
    let pending = format!("refs/mags/restore-pending/{name}");
    let recovery = format!("refs/mags/restore/{}/{}/{}", cp.id, tip.id(), snapshot.id());
    let unconfirmed = !missing_ref(&repo, &pending);
    let retained = if unconfirmed {
        retained(&repo, &pending, cp.id, &cp.commit_oid)
    } else if repo
        .find_reference(&recovery)
        .is_ok_and(|r| r.target() == Some(tip.id()))
    {
        Some(recovery.clone())
    } else {
        None
    };
    let mut blocked = if unconfirmed {
        Some("An earlier restore is unconfirmed. Inspect the task checkout and its recovery ref before continuing.")
    } else if !missing_ref(&repo, &recovery) {
        Some("This exact restore has already been attempted. Inspect the recovery ref before proceeding.")
    } else if !idle(&repo, &path, &reference) {
        Some("Close Unity in this task checkout and finish any Git operation before restoring.")
    } else if !repo.statuses(Some(&mut status))?.is_empty() {
        Some("This task checkout has staged or edited files. Preserve local changes before restoring.")
    } else {
        None
    };
    let mut changes = Vec::new();
    let mut used = 0;
    let diff = repo.diff_tree_to_tree(Some(&tip.tree()?), Some(&snapshot.tree()?), None)?;
    ensure!(
        diff.deltas().len() <= 512,
        "More than 512 changed files. Review this checkpoint in Git."
    );
    let mut names = std::collections::BTreeSet::new();
    for delta in diff.deltas() {
        let old = delta.old_file();
        let new = delta.new_file();
        let key = std::str::from_utf8(
            new.path_bytes()
                .or_else(|| old.path_bytes())
                .context("Missing file identity.")?,
        )?;
        ensure!(
            valid_path(key)
                && names.insert(key.to_lowercase())
                && [old.mode(), new.mode()].iter().all(|mode| matches!(
                    mode,
                    FileMode::Unreadable | FileMode::Blob | FileMode::BlobExecutable
                )),
            "Linked files, submodules and ambiguous paths require review in Git."
        );
        let (action, from, to) = match delta.status() {
            Delta::Added => ("Add", None, Some(new.id())),
            Delta::Deleted => ("Remove", Some(old.id()), None),
            Delta::Modified => ("Replace", Some(old.id()), Some(new.id())),
            _ => anyhow::bail!("A file changed type. Review this checkpoint in Git."),
        };
        let before = from.map(|id| id.to_string());
        let after = to.map(|id| id.to_string());
        if !matches_file(&path, key, before.as_deref()) {
            blocked.get_or_insert(
                "A changed, ignored or untracked file would be overwritten. Preserve it first.",
            );
        }
        let previous = from.map(|id| blob(&repo, id, &mut used)).transpose()?;
        let saved = to.map(|id| blob(&repo, id, &mut used)).transpose()?;
        let before_bytes = previous.as_ref().map_or(0, |b| b.content().len());
        let bytes = saved.as_ref().map_or(0, |b| b.content().len());
        let difference = impact::difference(
            previous.as_ref().map(|b| b.content()),
            saved.as_ref().map(|b| b.content()),
        );
        changes.push(Change {
            action,
            path: key.to_owned(),
            before,
            after,
            bytes,
            before_bytes,
            difference,
            mode_changed: old.mode() != new.mode() && from.is_some() && to.is_some(),
        });
    }
    ensure!(
        identity(&repo, &path)? == ids
            && bounded(&repo.path().join("index"), MAX_INDEX)? == bytes
            && repo.head()?.target() == Some(tip.id()),
        "Checkout changed while reading the checkpoint."
    );
    Ok(Review {
        id: cp.id,
        idea: cp.idea_id.clone(),
        task: cp.task_id.clone(),
        step: cp.step,
        checkout: name,
        branch,
        head: tip.id().to_string(),
        parent: parent.id().to_string(),
        snapshot: cp.commit_oid.clone(),
        changes,
        reset,
        reverts_thread: rewind_plan(cp).is_some(),
        blocked,
        unconfirmed,
        recovery,
        retained,
        root,
        path,
        checkpoint: sha256_hex(&serde_json::to_vec(cp)?),
        checkpoint_ref: cp.ref_name.clone(),
        index: sha256_hex(&bytes),
        identity: ids,
        pending,
        workflow,
        integration: None,
    })
}

fn idle(repo: &Repository, path: &Path, branch: &str) -> bool {
    repo.state() == RepositoryState::Clean
        && absent(&path.join("Temp/UnityLockfile"))
        && [
            "HEAD.lock",
            "index.lock",
            "mags-save.pending",
            "mags-resolve.pending",
        ]
        .iter()
        .all(|s| absent(&repo.path().join(s)))
        && absent(&repo.commondir().join(format!("{branch}.lock")))
        && absent(&repo.commondir().join("packed-refs.lock"))
}
