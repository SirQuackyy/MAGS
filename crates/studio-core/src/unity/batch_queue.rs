//! Order local Editor requests across desktop and MCP processes. The original
//! batch lock is still the sole authority to launch, including during upgrades.
use super::*;
use std::fs::{self, File, TryLockError};
use tempfile::NamedTempFile;

fn open_lock(path: &Path) -> Result<File> {
    Ok(File::options()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(path)?)
}

fn acquire(file: &File) -> Result<bool> {
    match file.try_lock() {
        Ok(()) => Ok(true),
        Err(TryLockError::WouldBlock) => Ok(false),
        Err(TryLockError::Error(err)) => Err(err.into()),
    }
}

// Only hold the registration lock while inspecting or registering tickets.
// A task keeps its own ticket locked across sleeps. Cancelling the future
// unlinks it, and a process exit releases its lock even after a crash.
struct Registration {
    _guard: File,
    directory: PathBuf,
    active: Vec<u64>,
}

impl Registration {
    fn try_open(path: &Path) -> Result<Option<Self>> {
        let directory = path.with_extension("queue");
        fs::create_dir_all(&directory)?;
        let guard = open_lock(&directory.join("register.lock"))?;
        if !acquire(&guard)? {
            return Ok(None);
        }
        let mut active = vec![];
        for entry in fs::read_dir(&directory)? {
            let entry = entry?;
            let name = entry.file_name();
            let Some((number, _)) = name.to_str().and_then(|s| s.split_once(".wait-")) else {
                continue;
            };
            let Ok(number) = number.parse::<u64>() else {
                continue;
            };
            match entry.file_type() {
                Ok(kind) if kind.is_file() => {}
                Ok(_) => continue,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            }
            let file = match File::options().read(true).write(true).open(entry.path()) {
                Ok(file) => file,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
            };
            if acquire(&file)? {
                // A live registrant locks its ticket before releasing the guard.
                // An unlocked ticket cannot be a request still waiting to launch.
                drop(file);
                let _ = fs::remove_file(entry.path());
            } else {
                active.push(number);
            }
        }
        active.sort_unstable();
        Ok(Some(Self {
            _guard: guard,
            directory,
            active,
        }))
    }

    fn join(&self) -> Result<(u64, NamedTempFile)> {
        let next = self
            .active
            .last()
            .copied()
            .unwrap_or_default()
            .checked_add(1)
            .context("Unity queue ticket exhausted")?;
        let ticket = tempfile::Builder::new()
            .prefix(&format!("{next}.wait-"))
            .tempfile_in(&self.directory)?;
        anyhow::ensure!(
            acquire(ticket.as_file())?,
            "Unity queue ticket already in use"
        );
        Ok((next, ticket))
    }
}

pub(super) fn available(path: &Path) -> Result<bool> {
    let Some(registration) = Registration::try_open(path)? else {
        return Ok(false);
    };
    Ok(registration.active.is_empty() && acquire(&open_lock(path)?)?)
}

// One scope per MCP request. Desktop callers have their own progress channel.
// Cancellation applies only while waiting, never to an Editor already launched.
struct Observer {
    cancelled: Box<dyn Fn(bool) -> bool + Send + Sync>,
    report: Box<dyn Fn(u64, Option<usize>) + Send + Sync>,
}

tokio::task_local! {
    static OBSERVER: Observer;
}

pub async fn observe_batch_wait<F: std::future::Future>(
    cancelled: impl Fn(bool) -> bool + Send + Sync + 'static,
    report: impl Fn(u64, Option<usize>) + Send + Sync + 'static,
    work: F,
) -> F::Output {
    OBSERVER
        .scope(
            Observer {
                cancelled: Box::new(cancelled),
                report: Box::new(report),
            },
            work,
        )
        .await
}

fn check_cancelled(queued: bool) -> Result<()> {
    if OBSERVER
        .try_with(|o| (o.cancelled)(queued))
        .unwrap_or(false)
    {
        bail!("Unity batch request cancelled in the queue. No Editor was started.");
    }
    Ok(())
}

pub(super) async fn slot(path: &Path, wait: Duration) -> Result<super::BatchSlot> {
    let file = open_lock(path)?;
    let start = Instant::now();
    let mut ticket = None;
    let mut ahead = 0;
    let mut reported = None;
    loop {
        check_cancelled(ticket.is_some())?;
        if let Some(queue) = Registration::try_open(path)? {
            ahead = match &ticket {
                Some((order, _)) => queue
                    .active
                    .binary_search(order)
                    .map_err(|_| anyhow!("Unity queue registration disappeared before launch"))?,
                None => queue.active.len(),
            };
            if ahead == 0 && acquire(&file)? {
                let slot = super::BatchSlot(file);
                check_cancelled(ticket.is_some())?;
                if ticket.is_some() {
                    let _ = OBSERVER.try_with(|o| (o.report)(start.elapsed().as_secs(), None));
                }
                return Ok(slot);
            }
            if ticket.is_none() && start.elapsed() < wait {
                ticket = Some(queue.join()?);
                tracing::info!(ahead, "Waiting for the shared Unity batch slot");
            }
        }
        let elapsed = start.elapsed().as_secs();
        if ticket.is_some() && reported.is_none_or(|last| elapsed >= last + 30) {
            let _ = OBSERVER.try_with(|o| (o.report)(elapsed, Some(ahead)));
            reported = Some(elapsed);
        }
        if start.elapsed() >= wait {
            bail!("Unity batch queue busy after {wait:?}. Another verification is running. {ahead} earlier requests waiting. No second Editor was started.");
        }
        tokio::time::sleep(Duration::from_millis(200).min(wait.saturating_sub(start.elapsed())))
            .await;
    }
}

// Wait in FIFO order before launching scene tools. Acquiring a slot does
// not grant retries, switch to a live Editor, or extend the command itself.
pub(super) fn scene_check(command: &str, plain_batch: bool) -> bool {
    plain_batch
        && matches!(
            command,
            "blockout" | "scene_graph" | "prefab_wire" | "starter_scene"
        )
}

// QA captures use the same exclusive Editor as full suites. Allow the queue
// to outlast a cold import without granting these commands a retry or live route.
pub(super) fn play_check(command: &str, plain_batch: bool) -> bool {
    plain_batch && matches!(command, "input_replay" | "profiler_capture")
}

// The agent allows 90 minutes per tool call. Leave at least half for the
// Editor and retain the previous five-minute minimum for very long checks.
pub(crate) fn wait_budget(timeout: Duration) -> Duration {
    Duration::from_secs(5400)
        .saturating_sub(timeout)
        .saturating_sub(Duration::from_secs(600))
        .clamp(Duration::from_secs(300), Duration::from_secs(2700))
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::time::timeout;

    // On macOS a concurrent subprocess launch can briefly retain a file
    // description after close. Keep live-owner checks immediate, but allow
    // the next poll to reap a ticket after its last owner has gone away.
    async fn assert_released(path: &Path) -> Result<()> {
        timeout(Duration::from_secs(1), async {
            while !available(path)? {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            Ok::<_, anyhow::Error>(())
        })
        .await
        .context("Unity batch lock or abandoned ticket still blocking the queue")?
    }

    #[tokio::test]
    async fn oldest_registered_waiter_wins_even_when_polled_last() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("batch.lock");
        let owner = slot(&path, Duration::ZERO).await?;
        let mut first = Box::pin(slot(&path, Duration::MAX));
        let mut second = Box::pin(slot(&path, Duration::MAX));
        let poll = Duration::from_millis(25);
        assert!(timeout(poll, &mut first).await.is_err());
        assert!(timeout(poll, &mut second).await.is_err());
        assert_eq!(Registration::try_open(&path)?.unwrap().active, [1, 2]);
        drop(owner);
        assert!(!available(&path)?);
        assert!(slot(&path, Duration::ZERO).await.is_err());
        assert!(timeout(Duration::from_millis(250), &mut second)
            .await
            .is_err());
        let acquired = timeout(Duration::from_secs(2), &mut first).await??;
        assert!(!available(&path)?);
        drop(acquired);
        drop(timeout(Duration::from_secs(2), &mut second).await??);
        assert_released(&path).await?;
        Ok(())
    }

    #[tokio::test]
    async fn cancellation_timeout_and_abandoned_ticket_cannot_block_a_merge() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("batch.lock");
        let owner = slot(&path, Duration::ZERO).await?;
        let poll = Duration::from_millis(25);
        let mut cancelled = Box::pin(slot(&path, Duration::MAX));
        assert!(timeout(poll, &mut cancelled).await.is_err());
        assert!(slot(&path, poll)
            .await
            .unwrap_err()
            .to_string()
            .contains("Unity batch queue busy"));
        assert_eq!(Registration::try_open(&path)?.unwrap().active, [1]);
        drop(cancelled);
        drop(owner);
        let ticket = Registration::try_open(&path)?.unwrap().join()?.1;
        let (file, abandoned) = ticket.keep()?;
        drop(file);
        assert_released(&path).await?;
        assert!(!abandoned.exists());
        drop(slot(&path, Duration::from_secs(1)).await?);
        Ok(())
    }

    #[test]
    fn legacy_locks_and_cross_process_leases_are_respected() -> Result<()> {
        const CHILD: &str = "MAGS_TEST_BATCH_QUEUE_CHILD";
        if let Some(path) = std::env::var_os(CHILD) {
            assert!(!available(Path::new(&path))?);
            return Ok(());
        }
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("batch.lock");
        let probe = || {
            std::process::Command::new(std::env::current_exe()?)
            .arg("--exact").arg("unity::batch_queue::tests::legacy_locks_and_cross_process_leases_are_respected")
            .env(CHILD, &path).output()
        };
        let old = open_lock(&path)?;
        assert!(acquire(&old)?);
        for old_lock in [Some(old), None] {
            let ticket = if old_lock.is_none() {
                Some(Registration::try_open(&path)?.unwrap().join()?)
            } else {
                None
            };
            let output = probe()?;
            assert!(
                output.status.success()
                    && String::from_utf8_lossy(&output.stdout).contains("1 passed")
            );
            drop(ticket);
            drop(old_lock);
        }
        assert!(available(&path)?);
        Ok(())
    }

    #[test]
    fn qa_captures_can_wait_behind_a_cold_import_without_extending_builds() {
        for command in ["profiler_capture", "input_replay"] {
            assert!(play_check(command, true));
            assert!(!play_check(command, false));
        }
        for command in ["build_player", "capture", "run_tests", "play_mode"] {
            assert!(!play_check(command, true));
        }
        assert_eq!(
            wait_budget(Duration::from_secs(600)),
            Duration::from_secs(2700)
        );
    }

    #[tokio::test]
    async fn scene_queue_reports_then_cancels_without_stealing_a_slot() -> Result<()> {
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc,
        };
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("lock");
        let owner = slot(&path, Duration::ZERO).await?;
        let cancel = Arc::new(AtomicBool::new(false));
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut waiting = Box::pin(observe_batch_wait(
            {
                let cancel = cancel.clone();
                move |_| cancel.load(Ordering::Acquire)
            },
            move |_, ahead| tx.send(ahead).unwrap(),
            slot(&path, Duration::from_secs(30)),
        ));
        assert!(timeout(Duration::from_millis(30), &mut waiting)
            .await
            .is_err());
        assert_eq!(rx.try_recv()?, Some(0));
        cancel.store(true, Ordering::Release);
        drop(owner);
        assert!(timeout(Duration::from_secs(2), waiting)
            .await?
            .unwrap_err()
            .to_string()
            .contains("cancelled"));
        assert!(rx.try_recv().is_err());
        assert_released(&path).await
    }

    #[tokio::test]
    async fn disconnected_client_leaves_no_delayed_edit_or_ticket() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("lock");
        // A one-shot client can close stdin and collect an immediate result.
        let owner =
            observe_batch_wait(|queued| queued, |_, _| {}, slot(&path, Duration::ZERO)).await?;
        let wait = observe_batch_wait(
            |queued| queued,
            |_, _| {},
            slot(&path, Duration::from_secs(30)),
        );
        assert!(timeout(Duration::from_secs(2), wait)
            .await?
            .unwrap_err()
            .to_string()
            .contains("cancelled"));
        drop(owner);
        assert_released(&path).await
    }

    #[tokio::test]
    async fn only_the_queued_request_receives_its_admission() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("lock");
        let owner = slot(&path, Duration::ZERO).await?;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
        let mut waiting = Box::pin(observe_batch_wait(
            |_| false,
            move |_, ahead| tx.send(ahead).unwrap(),
            slot(&path, Duration::from_secs(3)),
        ));
        assert!(timeout(Duration::from_millis(30), &mut waiting)
            .await
            .is_err());
        assert_eq!(rx.try_recv()?, Some(0));
        drop(owner);
        drop(waiting.await?);
        assert_eq!(rx.try_recv()?, None);
        assert_released(&path).await
    }

    #[test]
    fn scene_wait_excludes_builds_live_code_and_custom_launches() {
        for command in ["blockout", "scene_graph", "prefab_wire", "starter_scene"] {
            assert!(scene_check(command, true));
            assert!(!scene_check(command, false));
            assert!(!play_check(command, true));
        }
        for command in [
            "eval",
            "build_player",
            "run_tests",
            "play_mode",
            "package_add",
        ] {
            assert!(!scene_check(command, true));
        }
    }

    #[test]
    fn ordinary_compile_has_time_for_cold_imports_ahead_of_it() {
        assert_eq!(
            wait_budget(Duration::from_secs(450)),
            Duration::from_secs(2700)
        );
        assert_eq!(
            wait_budget(Duration::from_secs(3600)),
            Duration::from_secs(1200)
        );
        assert_eq!(wait_budget(Duration::MAX), Duration::from_secs(300));
    }
}
