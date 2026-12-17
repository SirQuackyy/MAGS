//! Git + SQLite checkpoint time-travel.
//!
//! Before every major step the harness snapshots the worktree (tracked +
//! untracked, respecting `.gitignore`) into a dangling commit whose parent is
//! the current HEAD, pins it at `refs/checkpoints/<idea-id>.<task-id>/<step>`
//! and stores the agent thread state next to it in SQLite. "Rewind to step X"
//! restores the files and reverts the Codex thread to just before the turn
//! that followed the checkpoint (`thread/revert`).

pub mod review;

use crate::db::{CheckpointRow, Db};
use anyhow::{Context, Result};
use git2::{build::CheckoutBuilder, IndexAddOption, Oid, Repository, ResetType, Signature};
use std::path::Path;

pub fn ref_name(idea: &str, task: &str, step: i64) -> String {
    format!("refs/checkpoints/{idea}.{task}/{step}")
}

/// Snapshot the working tree without touching the user's index or HEAD.
pub fn snapshot_worktree(worktree: &Path, message: &str) -> Result<Oid> {
    let repo = Repository::open(worktree).with_context(|| format!("open {}", worktree.display()))?;
    let head = repo.head()?.peel_to_commit()?;
    let mut index = repo.index()?;
    let staged_tree = index.write_tree()?;
    index.add_all(["*"].iter(), IndexAddOption::DEFAULT, None)?;
    index.update_all(["*"].iter(), None)?;
    let snap_tree_oid = index.write_tree()?;
    // restore the real index exactly as it was
    index.read_tree(&repo.find_tree(staged_tree)?)?;
    index.write()?;
    let tree = repo.find_tree(snap_tree_oid)?;
    let sig = Signature::now("MAGS", "studio@localhost")?;
    Ok(repo.commit(None, &sig, &sig, message, &tree, &[&head])?)
}

/// Create a checkpoint for (idea, task) and record it in SQLite.
pub fn create(db: &Db, worktree: &Path, idea: &str, task: &str, label: &str, thread_id: Option<&str>, state: &serde_json::Value) -> Result<CheckpointRow> {
    let step = db.next_checkpoint_step(idea, task)?;
    let oid = snapshot_worktree(worktree, &format!("checkpoint {idea}/{task} #{step}: {label}"))?;
    let name = ref_name(idea, task, step);
    let repo = Repository::open(worktree)?;
    repo.reference(&name, oid, true, label)?;
    let id = db.insert_checkpoint(idea, task, step, label, worktree, &name, &oid.to_string(), thread_id, None, state)?;
    db.checkpoint(id)?.context("checkpoint row vanished")
}

/// Restore files: HEAD goes back to the checkpoint's parent, the working tree
/// to the snapshot (untracked files created later are removed; ignored files —
/// `Library/`, `_Staging/` — are left alone).
pub fn restore_files(worktree: &Path, commit_oid: &str) -> Result<()> {
    let repo = Repository::open(worktree)?;
    let commit = repo.find_commit(Oid::from_str(commit_oid)?)?;
    let parent = commit.parent(0)?;
    repo.reset(parent.as_object(), ResetType::Mixed, None)?;
    let mut co = CheckoutBuilder::new();
    co.force().remove_untracked(true).remove_ignored(false);
    repo.checkout_tree(commit.as_object(), Some(&mut co))?;
    // keep the index at HEAD so the snapshot content shows as unstaged changes
    let mut index = repo.index()?;
    index.read_tree(&parent.tree()?)?;
    index.write()?;
    Ok(())
}

/// What a rewind must do to the Codex thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadRewind {
    pub thread_id: String,
    pub before_turn_id: String,
}

pub fn rewind_plan(cp: &CheckpointRow) -> Option<ThreadRewind> {
    Some(ThreadRewind { thread_id: cp.thread_id.clone()?, before_turn_id: cp.next_turn_id.clone()? })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::{commit_all, tests::init_repo};

    #[test]
    fn snapshot_and_rewind() {
        let dir = init_repo();
        let db = Db::open_in_memory().unwrap();
        let wt = dir.path();
        std::fs::write(wt.join("Assets/_Project/Scripts/B.cs"), "class B { /* v1 */ }\n").unwrap();
        let cp = create(&db, wt, "idea-0001-x", "core", "before turn 1", Some("thr"), &serde_json::json!({"turns": 0})).unwrap();
        assert_eq!(cp.ref_name, "refs/checkpoints/idea-0001-x.core/1");
        // index untouched by snapshot
        let st = crate::worktree::git(wt, &["status", "--porcelain"]).unwrap();
        assert!(st.contains("?? Assets/_Project/Scripts/B.cs"), "{st}");

        // agent keeps working: edits B, adds C, commits
        std::fs::write(wt.join("Assets/_Project/Scripts/B.cs"), "class B { /* v2 */ }\n").unwrap();
        std::fs::write(wt.join("Assets/_Project/Scripts/C.cs"), "class C {}\n").unwrap();
        commit_all(wt, "agent work").unwrap();
        std::fs::write(wt.join("Assets/_Project/Scripts/D.cs"), "class D {}\n").unwrap();

        restore_files(wt, &cp.commit_oid).unwrap();
        assert_eq!(std::fs::read_to_string(wt.join("Assets/_Project/Scripts/B.cs")).unwrap(), "class B { /* v1 */ }\n");
        assert!(!wt.join("Assets/_Project/Scripts/C.cs").exists());
        assert!(!wt.join("Assets/_Project/Scripts/D.cs").exists());
        let log = crate::worktree::git(wt, &["log", "--oneline"]).unwrap();
        assert_eq!(log.lines().count(), 1, "HEAD back at checkpoint parent");

        db.set_checkpoint_turn(cp.id, "turn-7").unwrap();
        let cp = db.checkpoint(cp.id).unwrap().unwrap();
        assert_eq!(rewind_plan(&cp), Some(ThreadRewind { thread_id: "thr".into(), before_turn_id: "turn-7".into() }));
        assert_eq!(db.next_checkpoint_step("idea-0001-x", "core").unwrap(), 2);
    }
}
