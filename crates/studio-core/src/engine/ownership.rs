//! Recovery of running rows is safe only after the previous local engine exits.
//! The lock is per canonical project, never per account or shared workspace.
use super::*;
use sha2::{Digest, Sha256};
use std::fs::{File, OpenOptions, TryLockError};

/// Keep the open file description alive through the last worker's checkpoint.
/// Never unlink this file, even on a clean exit. A new inode would split ownership.
pub struct ProjectLease {
    pub(super) paths: ProjectPaths,
    guard: File,
}

impl Drop for ProjectLease {
    fn drop(&mut self) {
        // A concurrent fork can briefly inherit the open file description
        // before close-on-exec. Closing just our descriptor then leaves the
        // next Studio locked out. Only the final lease owner releases it.
        // Closing the file remains the fallback on error.
        let _ = self.guard.unlock();
    }
}

impl ProjectLease {
    pub fn try_acquire(root: &Path) -> Result<Option<Self>> {
        let paths = ProjectPaths::new(root);
        std::fs::create_dir_all(paths.studio_dir())?;
        let lock = paths.studio_dir().join("scheduler.lock");
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(&lock)?;
        match file.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => return Ok(None),
            Err(TryLockError::Error(e)) => return Err(e.into()),
        }
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" });
        if let Some(home) = home {
            let sessions = PathBuf::from(home).join(".mags-private/sessions");
            if legacy_owner(&paths, &sessions)? {
                return Ok(None);
            }
        }
        Ok(Some(Self {
            paths,
            guard: file,
        }))
    }
}

// Older desktops have no scheduler.lock. Their paired adapter holds an
// IMMEDIATE transaction while watching. Never infer ownership from a leftover
// marker or a PID, both of which may outlive a process.
fn session_key(root: &Path) -> String {
    Sha256::digest(root.to_string_lossy().as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn legacy_owner(paths: &ProjectPaths, sessions: &Path) -> Result<bool> {
    use rusqlite::{Connection, ErrorCode, OpenFlags};
    let key = session_key(&paths.root);
    let lock = sessions.join(format!("{key}.sqlite"));
    if !paths.db_path().try_exists()?
        || !lock.try_exists()?
        || !sessions.join(format!("{key}.active")).try_exists()?
    {
        return Ok(false);
    }
    let db = Connection::open_with_flags(paths.db_path(), OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(3))?;
    if !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE name='tasks' AND type='table')",
        [],
        |r| r.get::<_, bool>(0),
    )? || !db.query_row(
        "SELECT EXISTS(SELECT 1 FROM tasks WHERE status IN ('running','ready','pending','awaiting-review'))",
        [],
        |r| r.get::<_, bool>(0),
    )? {
        return Ok(false);
    }
    let guard = Connection::open_with_flags(lock, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
    guard.busy_timeout(Duration::ZERO)?;
    match guard.execute_batch("BEGIN IMMEDIATE; ROLLBACK;") {
        Ok(()) => Ok(false),
        Err(e)
            if matches!(
                e.sqlite_error_code(),
                Some(ErrorCode::DatabaseBusy | ErrorCode::DatabaseLocked)
            ) =>
        {
            Ok(true)
        }
        Err(e) => Err(e.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events;

    #[cfg(unix)]
    #[test]
    fn inherited_descriptor_does_not_delay_reopen_after_last_owner() {
        let temp = tempfile::tempdir().unwrap();
        let acquire = || ProjectLease::try_acquire(temp.path()).unwrap();
        let lease = Arc::new(acquire().unwrap());
        let worker = Arc::clone(&lease);
        // Model the inherited descriptor without forking the test runtime.
        let inherited = lease.guard.try_clone().unwrap();
        drop(lease);
        assert!(acquire().is_none(), "worker must retain ownership");
        drop(worker);
        let next = acquire().expect("last owner should release immediately");
        drop(inherited);
        assert!(acquire().is_none(), "a stale close must not release the new lease");
        drop(next);
        assert!(acquire().is_some());
    }

    #[tokio::test]
    async fn shutdown_joins_pollers_but_keeps_the_last_workers_lease() {
        let dir = crate::worktree::tests::init_repo();
        let (tx, _) = events::channel();
        let studio = Studio::open(dir.path(), StudioConfig::default(), tx)
            .await
            .unwrap();
        let outstanding_worker = Arc::clone(&studio);
        let old = Arc::downgrade(&studio);
        studio.shutdown().await;
        drop(studio);
        assert!(ProjectLease::try_acquire(dir.path()).unwrap().is_none());
        drop(outstanding_worker);
        // No yield or sleep. On this single-threaded runtime, a pending
        // cancellation cannot run between shutdown returning and this check.
        assert!(old.upgrade().is_none(), "a poller still owns the Studio");
        assert!(ProjectLease::try_acquire(dir.path()).unwrap().is_some());
    }

    #[tokio::test]
    async fn second_engine_cannot_reset_live_work_and_other_projects_can_open() {
        let dir = crate::worktree::tests::init_repo();
        let other = tempfile::tempdir().unwrap();
        let (tx, _) = events::channel();
        let first = Studio::open(dir.path(), StudioConfig::default(), tx.clone())
            .await
            .unwrap();
        let id = first
            .db
            .create_idea("owner", "work", "Feature", None)
            .unwrap();
        let mut dag = crate::blueprint::tests::sample().to_dag().unwrap();
        dag.set_status("core", TaskStatus::Running);
        dag.set_status("hook", TaskStatus::Done);
        first
            .db
            .upsert_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>())
            .unwrap();
        first.db.set_gate(&id, GateState::Approved).unwrap();
        assert!(
            Studio::open(&dir.path().join("."), StudioConfig::default(), tx.clone())
                .await
                .is_err()
        );
        assert!(ProjectLease::try_acquire(other.path()).unwrap().is_some());
        first.start_drain().unwrap();
        assert!(!first.drained());
        assert!(first.start_drain().is_err());
        assert!(first.db.meta_get("service-drain-v2").unwrap().is_some());
        // Abandoning a standby must leave the existing active operation intact.
        first.abort_drain();
        assert!(!first.draining());
        assert!(first.db.meta_get("service-drain-v2").unwrap().is_none());
        assert_eq!(
            first.load_dag(&id).unwrap().get("core").unwrap().status,
            TaskStatus::Running
        );
        first
            .db
            .change_pause(&id, None, true, None)
            .unwrap()
            .unwrap();
        first.shutdown().await;
        drop(first);
        let next = Studio::open(dir.path(), StudioConfig::default(), tx)
            .await
            .unwrap();
        assert_eq!(next.resume_incomplete().unwrap(), 1);
        let dag = next.load_dag(&id).unwrap();
        assert_eq!(dag.get("hook").unwrap().status, TaskStatus::Done);
        assert_eq!(dag.get("core").unwrap().status, TaskStatus::Paused);
        next.shutdown().await;
    }
    #[tokio::test]
    async fn planned_handoff_preserves_activity_until_reservations_and_running_tasks_finish() -> Result<()> {
        let repository = crate::worktree::tests::init_repo();
        let (events, _) = events::channel();
        let studio = Studio::open(repository.path(), StudioConfig::default(), events).await?;
        let reservation = studio.draining.enter().expect("admission is initially open");
        assert!(!studio.try_start_checkpoint_drain()?);
        assert!(!studio.draining());
        drop(reservation);

        let idea = studio.db.create_idea("planned checkpoint", "finish current work", "Feature", None)?;
        let mut dag = crate::blueprint::tests::sample().to_dag()?;
        dag.set_status("core", TaskStatus::Running);
        dag.set_status("hook", TaskStatus::Done);
        studio.db.seed_fixture_tasks(&idea, &dag.nodes().cloned().collect::<Vec<_>>())?;
        assert!(!studio.try_start_checkpoint_drain()?);
        assert!(!studio.draining());
        assert!(studio.db.meta_get("service-drain-v2")?.is_none());
        assert!(studio.draining.enter().is_some());

        dag.set_status("core", TaskStatus::Done);
        studio.db.seed_fixture_tasks(&idea, &dag.nodes().cloned().collect::<Vec<_>>())?;
        assert!(studio.try_start_checkpoint_drain()?);
        assert!(studio.drained());
        assert!(studio.draining.enter().is_none());
        assert!(studio.db.meta_get("service-drain-v2")?.is_some());
        assert_eq!(studio.load_dag(&idea)?.get("hook").unwrap().status, TaskStatus::Done);
        studio.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn planned_handoff_releases_a_parked_approved_scheduler() -> Result<()> {
        let repository = crate::worktree::tests::init_repo();
        let (events, _) = events::channel();
        let studio = Studio::open(repository.path(), StudioConfig::default(), events).await?;
        let idea = studio.db.create_idea("paused handoff", "retain owner pause", "Feature", None)?;
        let mut dag = crate::blueprint::tests::sample().to_dag()?;
        dag.set_status("hook", TaskStatus::Done);
        studio.db.seed_fixture_tasks(&idea, &dag.nodes().cloned().collect::<Vec<_>>())?;
        studio.db.set_gate(&idea, GateState::Approved)?;
        studio.db.change_pause(&idea, None, true, None)?;
        assert_eq!(studio.resume_incomplete()?, 1);
        tokio::time::timeout(Duration::from_secs(5), async {
            while !studio.checkpoint_waiters.lock().contains(&idea) {
                tokio::task::yield_now().await;
            }
        }).await?;
        assert!(studio.executing.lock().contains(&idea));
        assert!(studio.try_start_checkpoint_drain()?);
        tokio::time::timeout(Duration::from_secs(5), async {
            while !studio.drained() {
                tokio::task::yield_now().await;
            }
        }).await?;
        assert!(studio.db.manually_paused(&idea, None)?);
        assert_eq!(studio.load_dag(&idea)?.get("hook").unwrap().status, TaskStatus::Done);
        studio.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn cancelled_handoff_retries_a_busy_sqlite_writer_without_losing_the_checkpoint() -> Result<()> {
        let dir = crate::worktree::tests::init_repo();
        let root = dir.path();
        let (tx, _) = events::channel();
        let studio = Studio::open(root, StudioConfig::default(), tx.clone()).await?;
        let id = studio.db.create_idea("checkpoint", "preserve it", "Feature", None)?;
        let mut dag = crate::blueprint::tests::sample().to_dag()?;
        dag.set_status("core", TaskStatus::Running);
        dag.set_status("hook", TaskStatus::Done);
        studio.db.upsert_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>())?;
        studio.db.set_gate(&id, GateState::Approved)?;
        studio.db.change_pause(&id, None, true, None)?;
        studio.db.with(|c| {
            c.execute("UPDATE tasks SET attempts=1 WHERE idea_id=?1 AND task_id='hook'", [&id])
        })?;
        let head = std::process::Command::new("git")
            .args(["rev-parse", "HEAD"]).current_dir(root).output()?;
        assert!(head.status.success());
        let head = String::from_utf8(head.stdout)?.trim().to_owned();
        let state = serde_json::json!({"completed": "hook", "pending": "core"});
        let checkpoint = studio.db.insert_checkpoint(
            &id, "core", 1, "retained task", root, "HEAD", &head, None, None, &state,
        )?;
        studio.start_drain()?;
        let mut writer = rusqlite::Connection::open(studio.paths.db_path())?;
        let lock = writer.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;

        studio.abort_drain();
        studio.abort_drain();
        assert!(studio.draining());
        assert!(!studio.drained());
        assert!(studio.draining.enter().is_none());
        assert!(studio.db.meta_get("service-drain-v2")?.is_some());
        assert!(ProjectLease::try_acquire(root)?.is_none());

        lock.rollback()?;
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
            while studio.draining() {
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        }).await?;
        assert!(studio.db.meta_get("service-drain-v2")?.is_none());
        assert!(studio.draining.enter().is_some());
        assert!(ProjectLease::try_acquire(root)?.is_none());
        assert!(studio.db.manually_paused(&id, None)?);

        studio.shutdown().await;
        drop(studio);
        let successor = Studio::open(root, StudioConfig::default(), tx).await?;
        assert_eq!(successor.resume_incomplete()?, 1);
        let saved = successor.db.checkpoint(checkpoint)?.unwrap();
        assert_eq!(saved.commit_oid, head);
        assert_eq!(saved.state, state);
        let dag = successor.load_dag(&id)?;
        let completed = dag.get("hook").unwrap();
        assert_eq!((completed.status, completed.attempts), (TaskStatus::Done, 1));
        assert_eq!(dag.get("core").unwrap().status, TaskStatus::Paused);
        successor.shutdown().await;
        Ok(())
    }

    #[test]
    fn paired_legacy_owner_protects_queued_and_running_tasks() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ProjectPaths::new(dir.path());
        let db = Db::open(&paths.db_path()).unwrap();
        let key = session_key(&paths.root);
        let lock = rusqlite::Connection::open(dir.path().join(format!("{key}.sqlite"))).unwrap();
        std::fs::write(dir.path().join(format!("{key}.active")), "old").unwrap();
        lock.execute_batch("BEGIN IMMEDIATE").unwrap();
        assert!(!legacy_owner(&paths, dir.path()).unwrap());
        let id = db.create_idea("legacy", "test", "Feature", None).unwrap();
        let mut dag = crate::blueprint::tests::sample().to_dag().unwrap();
        dag.set_status("core", TaskStatus::Pending);
        db.upsert_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>())
            .unwrap();
        assert!(legacy_owner(&paths, dir.path()).unwrap());
        dag.set_status("core", TaskStatus::Running);
        db.upsert_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>())
            .unwrap();
        assert!(legacy_owner(&paths, dir.path()).unwrap());
        drop(lock);
        assert!(!legacy_owner(&paths, dir.path()).unwrap());
    }
}

#[cfg(test)]
mod process_tests;
