use super::*;
use anyhow::ensure;
use std::time::Duration;
use tokio::process::Command;

const FIXTURE: &str = "MAGS_QUALIFICATION_CHECKPOINT_PROJECT";
const OWNER: &str = "engine::ownership::process_tests::interrupted_owner_fixture";
const COMPLETION: &str = "synthetic completion receipt";

#[tokio::test]
#[ignore = "self-spawned only in the isolated recovery test"]
async fn interrupted_owner_fixture() -> Result<()> {
    let root = PathBuf::from(std::env::var_os(FIXTURE).context("Missing fixture path")?);
    let (tx, _) = crate::events::channel();
    let studio = Studio::open(&root, StudioConfig::default(), tx).await?;
    let id = studio
        .db
        .create_idea("checkpoint", "synthetic workflow", "Feature", None)?;
    let mut dag = crate::blueprint::tests::sample().to_dag()?;
    dag.set_status("core", TaskStatus::Running);
    dag.set_status("hook", TaskStatus::Running);
    studio
        .db
        .upsert_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>())?;
    studio.db.set_gate(&id, GateState::Approved)?;
    studio.db.bump_retry(&id, "hook")?;
    studio.db.finish_delivery(
        &id,
        "hook",
        TaskStatus::Running,
        "Completed before interruption",
        Some(COMPLETION),
    )?;
    studio.db.change_pause(&id, None, true, None)?;

    let head = std::process::Command::new("git")
        .args(["rev-parse", "HEAD"])
        .current_dir(&root)
        .output()?;
    ensure!(head.status.success(), "Cannot resolve the fixture commit");
    let head = String::from_utf8(head.stdout)?.trim().to_owned();
    let checkpoint = studio.db.insert_checkpoint(
        &id,
        "core",
        1,
        "committed checkpoint",
        &root,
        "HEAD",
        &head,
        None,
        None,
        &serde_json::json!({"retained": true}),
    )?;
    studio.start_drain()?;

    // Model loss of power during an uncommitted checkpoint replacement.
    // The separate owner's project lease must survive a process suspension.
    let mut db = rusqlite::Connection::open(studio.paths.db_path())?;
    db.pragma_update(None, "cache_size", 1)?;
    let transaction = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    transaction.execute("DELETE FROM checkpoints WHERE id=?1", [checkpoint])?;
    transaction.execute(
        "DELETE FROM meta WHERE key=?1",
        [format!("output-v1:{id}:hook")],
    )?;
    transaction.execute(
        "UPDATE tasks SET attempts=99 WHERE idea_id=?1 AND task_id='hook'",
        [&id],
    )?;
    let ready = studio.paths.studio_dir().join("interrupted-owner.ready");
    let staged = ready.with_extension("tmp");
    std::fs::write(&staged, serde_json::to_vec(&(id, checkpoint, head))?)?;
    std::fs::rename(staged, ready)?;
    std::future::pending::<()>().await;
    drop(transaction);
    drop(studio);
    Ok(())
}

#[cfg(unix)]
async fn suspend_and_confirm(child: &mut tokio::process::Child) -> Result<()> {
    let pid = i32::try_from(child.id().context("Fixture owner already exited")?)?;
    // Only signal the exact child test executable started by this test.
    if unsafe { libc::kill(pid, libc::SIGSTOP) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            let mut status = 0;
            let observed =
                unsafe { libc::waitpid(pid, &mut status, libc::WUNTRACED | libc::WNOHANG) };
            if observed != 0 {
                ensure!(
                    observed == pid && libc::WIFSTOPPED(status),
                    "Fixture owner did not stop"
                );
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await?
}

#[tokio::test]
async fn interrupted_owner_keeps_exclusive_lease_and_successor_preserves_committed_state()
-> Result<()> {
    let dir = crate::worktree::tests::init_repo();
    let root = dir.path();
    let paths = ProjectPaths::new(root);
    let ready = paths.studio_dir().join("interrupted-owner.ready");
    let mut child = Command::new(std::env::current_exe()?)
        .args(["--ignored", "--exact", OWNER, "--nocapture"])
        .env(FIXTURE, root)
        .kill_on_drop(true)
        .spawn()?;
    let (idea, checkpoint, head): (String, i64, String) =
        tokio::time::timeout(Duration::from_secs(12), async {
            loop {
                ensure!(
                    child.try_wait()?.is_none(),
                    "Fixture owner exited before its transaction"
                );
                match std::fs::read(&ready) {
                    Ok(data) => break Ok::<_, anyhow::Error>(serde_json::from_slice(&data)?),
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => return Err(error.into()),
                }
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        })
        .await??;
    #[cfg(unix)]
    suspend_and_confirm(&mut child).await?;
    assert!(ProjectLease::try_acquire(root)?.is_none());

    let receipt_key = format!("output-v1:{idea}:hook");
    let reader = Db::open_read_only(&paths.db_path())?;
    assert!(reader.meta_get("service-drain-v2")?.is_some());
    assert_eq!(reader.meta_get(&receipt_key)?.as_deref(), Some(COMPLETION));
    assert_eq!(reader.checkpoint(checkpoint)?.unwrap().commit_oid, head);
    drop(reader);

    child.start_kill()?;
    assert!(
        !tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await??
            .success()
    );
    let (tx, _) = crate::events::channel();
    let successor = Studio::open(root, StudioConfig::default(), tx).await?;
    assert!(successor.db.meta_get("service-drain-v2")?.is_none());
    assert_eq!(successor.resume_incomplete()?, 1);
    assert_eq!(
        successor.db.meta_get(&receipt_key)?.as_deref(),
        Some(COMPLETION)
    );
    let saved = successor.db.checkpoint(checkpoint)?.unwrap();
    assert_eq!(saved.commit_oid, head);
    assert_eq!(saved.state, serde_json::json!({"retained": true}));
    let dag = successor.load_dag(&idea)?;
    let completed = dag.get("hook").unwrap();
    assert_eq!(
        (completed.status, completed.attempts),
        (TaskStatus::Done, 1)
    );
    assert_eq!(dag.get("core").unwrap().status, TaskStatus::Paused);
    assert!(successor.db.manually_paused(&idea, None)?);
    successor.shutdown().await;
    Ok(())
}
