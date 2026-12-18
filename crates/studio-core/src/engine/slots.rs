//! Reservations follow the owning future, including cancellation before the
//! first poll. Never infer a dead agent from silence or a long Unity import.
use super::*;
pub(super) struct Reservation<F: FnOnce()>(Option<F>);
impl<F: FnOnce()> Drop for Reservation<F> {
    fn drop(&mut self) {
        if let Some(release) = self.0.take() {
            release()
        }
    }
}
pub(super) fn on_exit<F: FnOnce()>(release: F) -> Reservation<F> {
    Reservation(Some(release))
}
pub(super) struct Worker {
    owner: Arc<Studio>,
    idea: String,
    task: String,
    complete: bool,
    permit: Option<crate::agent_capacity::AgentPermit>,
}
impl Worker {
    pub(super) fn new(
        owner: Arc<Studio>,
        idea: String,
        task: String,
        permit: crate::agent_capacity::AgentPermit,
    ) -> Self {
        Self {
            owner,
            idea,
            task,
            complete: false,
            permit: Some(permit),
        }
    }
    pub(super) fn take_permit(&mut self) -> crate::agent_capacity::AgentPermit {
        self.permit
            .take()
            .expect("Worker permit was already transferred")
    }
    pub(super) fn finish(mut self, result: Result<()>) {
        self.owner
            .finish_worker(self.idea.clone(), self.task.clone(), result);
        self.complete = true;
    }
}
impl Drop for Worker {
    fn drop(&mut self) {
        let studio = &self.owner;
        if !self.complete {
            // Losing the worker is not evidence that its last effect failed.
            // Preserve terminal results and require a deliberate resume.
            let id = &self.idea;
            let task = &self.task;
            let mut signals = studio.pause_signals.lock();
            let parked=studio.db.with(|c|{
                let tx=c.unchecked_transaction()?;
                let changed=tx.execute("UPDATE tasks SET status='paused',updated_ms=?3,
                summary='Worker interrupted. Review the last checkpoint and any pending provider receipts before resuming.'||char(10)||COALESCE(summary,'')
                WHERE idea_id=?1 AND task_id=?2 AND status='running'
                AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-cancelled:'||?1,'mags-deleted:'||?1))",
                rusqlite::params![id,task,crate::db::now_ms()])?;
                if changed==1{
                    tx.execute("INSERT OR REPLACE INTO meta(key,value) VALUES(?1,'1'),(?2,'1'),(?3,'1')",
                        rusqlite::params![format!("mags-pause:{id}/{task}"),format!("mags-continue:{id}/{task}"),format!("mags-parked:{id}/{task}")])?;
                }
                tx.commit()?;Ok(changed)
            });
            if matches!(parked, Ok(1)) {
                studio.emit(StudioEvent::Task {
                    idea: id.clone(),
                    task: task.clone(),
                    status: TaskStatus::Paused,
                });
            } else if let Err(e) = parked {
                studio.log(
                    Level::Error,
                    "scheduler",
                    format!("Could not park {id}/{task}: {e:#}"),
                );
            }
            let _ = studio.db.settle_pause(id, task, false);
            signals.remove(&(id.clone(), task.clone()));
            drop(signals);
            studio.running.lock().remove(&(id.clone(), task.clone()));
        }
        studio.sweep_sessions();
        studio.wake.notify_waiters();
    }
}
impl Studio {
    /// The current project's disk admission warning. Running workers and
    /// owner holds do not change when a reading fails or recovers.
    pub fn storage_notice(&self) -> Option<String> {
        self.storage.state().detail()
    }

    pub(super) async fn refresh_storage(&self) {
        if self.storage.refresh(self.paths.clone()).await {
            self.wake.notify_waiters();
            self.emit(StudioEvent::BacklogChanged);
            if let Some(detail) = self.storage_notice() {
                self.log(Level::Warn, "storage", detail);
            } else {
                self.log(Level::Info, "storage", "Disk space verified. Checking queued tasks.");
            }
        }
    }

    /// Critics and workers compete on the same FIFO semaphore. Polling
    /// try_acquire alone lets a stream of new reviews jump past ready work.
    pub(super) async fn wait_worker(
        &self,
        id: &str,
        task: &str,
        shape: &str,
    ) -> Result<Option<(crate::agent_capacity::AgentPermit,crate::db::scheduler::Version)>> {
        let permit = self.parallel.clone().acquire_owned();
        tokio::pin!(permit);
        loop {
            let ready = tokio::select! {
                result=&mut permit=>Some(result),
                _=self.wake.notified()=>None,
                _=tokio::time::sleep(Duration::from_secs(2))=>None,
            };
            let view = if ready.is_some() { Some(self.db.scheduler_view(id)?) } else { None };
            if !self.session_ready() || self.storage.blocked() || self
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire)
                || self.draining()
                || !matches!(self.gate.status(), crate::resilience::GateStatus::Open)
                || self.db.manually_paused(id, None)?
                || self.db.manually_paused(id, Some(task))?
                || self.db.meta_get(&format!("mags-cancelled:{id}"))?.is_some()
                || self.db.meta_get(&format!("mags-deleted:{id}"))?.is_some()
                || self.budget.blocks_idea(id)
                || !self.resource_ready(id, task)?
                || self.input_wait(id,task).is_some()
            {
                return Ok(None);
            }
            if let (Some(lease), Some(view)) = (ready,view) {
                // A structurally changed node must be offered to admission
                // again with current resource claims, even if its ID survived.
                if view.version.shape != shape || view.held || view.cancelled || !view.approved { return Ok(None); }
                let satisfied = self.scheduler_assets(id, &view)?;
                let running = self
                    .running
                    .lock()
                    .iter()
                    .filter(|(idea, _)| idea == id)
                    .map(|(_, key)| key.clone())
                    .collect();
                if view.dag.ready_worker(task,&satisfied,&running)
                    && view.dag.get(task).is_some_and(|node|
                        self.require_local_deliveries(id, &node.deps).is_ok())
                {
                    return Ok(Some((lease,view.version)));
                }
                return Ok(None);
            }
        }
    }
    pub(super) fn sweep_sessions(&self) {
        // try_lock also works during shutdown. A borrow still held by a
        // reviewer or a remote runner postpones cleanup to the next sweep.
        if let Ok(mut pool) = self.sessions.try_lock() {
            let running = self.running.lock();
            pool.retain(|(key, _), s| {
                let mut p = key.split('\u{1f}');
                let id = p.next().unwrap_or_default();
                let task = p.nth(1).unwrap_or_default();
                Arc::strong_count(s) > 1
                    || (!task.is_empty() && running.contains(&(id.to_owned(), task.to_owned())))
            });
        }
        self.sweep_remote_sessions();
    }
    pub(super) fn executing_reservation(self: &Arc<Self>, id: &str) -> impl Drop + use<> {
        let s = self.clone();
        let id = id.to_owned();
        on_exit(move || {
            s.executing.lock().remove(&id);
            s.admission.lock().withdraw(&id);
            s.sweep_sessions();
            s.wake.notify_waiters();
        })
    }
    pub(super) fn planning_reservation(self: &Arc<Self>, key: i64) -> impl Drop + use<> {
        let s = self.clone();
        on_exit(move || {
            let mut a = s.autopilot.lock();
            a.submitting.remove(&key);
            a.immediate.remove(&key);
            drop(a);
            s.emit(StudioEvent::BacklogChanged);
            s.wake.notify_waiters();
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::worktree::tests::init_repo;
    #[test]
    fn scheduler_claim_fences_idle_sessions_on_wake_and_clock_rollback() {
        let state=AdmissionSession::Verified(120_000);
        assert!(state.current(120_000));
        assert!(state.current(209_999));
        for now in [119_999,210_000,i64::MAX] { assert!(!state.current(now)); }
        assert!(!AdmissionSession::Disconnected.current(120_001));
        assert!(AdmissionSession::Local.current(i64::MAX));
    }

    #[tokio::test]
    async fn scheduler_disconnection_and_low_disk_park_only_new_claims() -> Result<()> {
        let dir = init_repo();
        let (tx, _) = crate::events::channel();
        let s = Studio::open(dir.path(), StudioConfig::default(), tx).await?;
        let id=s.db.create_idea("gate","fixture","feature",None)?;
        s.db.set_gate(&id,GateState::Approved)?;
        let mut n=blueprint::quick_edit_blueprint("edit").to_dag()?.nodes().next().unwrap().clone();
        n.deps.clear();
        s.db.upsert_tasks(&id,&[n.clone()])?;
        let view=s.db.scheduler_view(&id)?;
        let try_claim=||s.wait_worker(&id,&n.id,&view.version.shape);
        s.set_session_ready(false);
        assert!(try_claim().await?.is_none());
        s.set_session_ready(true);
        s.storage.fixture(crate::coordination::load::storage::State::Low("project", 1024));
        assert!(try_claim().await?.is_none());
        s.storage.fixture(crate::coordination::load::storage::State::Ready);
        s.use_local_session();
        let (permit,current)=try_claim().await?.expect("verified opportunity");
        s.db.meta_set(&format!("mags-pause:{id}/{}",n.id),"1")?;
        assert!(!s.db.reserve_version(&id,&n.id,&current)?);
        drop(permit);
        let after=s.db.tasks(&id)?;
        assert_eq!(after[0].0.status,n.status);
        assert_eq!(after[0].0.attempts,n.attempts);
        Ok(())
    }

    #[tokio::test]
    async fn storage_holds_are_project_local_and_clear_without_retrying_work() -> Result<()> {
        use crate::coordination::load::storage::State;
        let one = init_repo();
        let two = init_repo();
        let (tx, _) = crate::events::channel();
        let s = Studio::open(one.path(), StudioConfig::default(), tx.clone()).await?;
        let other = Studio::open(two.path(), StudioConfig::default(), tx).await?;
        let seed = |studio: &Studio| -> Result<String> {
            let id = studio.db.create_idea("storage", "fixture", "feature", None)?;
            studio.db.set_gate(&id, GateState::Approved)?;
            let mut n = blueprint::quick_edit_blueprint("edit")
                .to_dag()?.nodes().next().unwrap().clone();
            n.id = "candidate".into();
            n.deps.clear();
            studio.db.upsert_tasks(&id, &[n])?;
            Ok(id)
        };
        let id = seed(&s)?;
        let unrelated = seed(&other)?;
        let running = seed(&s)?;
        let done = seed(&s)?;
        assert!(s.db.reserve_task(&running, "candidate")?);
        assert!(s.db.reserve_task(&done, "candidate")?);
        s.db.finish_task(&done, "candidate", TaskStatus::Done, "retained output")?;
        let view = s.db.scheduler_view(&id)?;
        let offer = || s.dispatch_order(
            &id, &view.dag, vec!["candidate".into()], &BTreeSet::new(), false,
        );
        assert_eq!(offer(), ["candidate"]);
        let (slot, version, proof) = s.authorized_worker(&id, "candidate", &view.version.shape)
            .await?.context("initial admission")?;
        s.storage.fixture(State::Slow);
        assert!(!s.claim_dispatch(&id, "candidate", &version, proof)?);
        drop(slot);
        let backlog_id = s.db.backlog_add("queued", &[], &[], 1)?;
        for state in [State::Checking, State::Unavailable("project"), State::Slow,
                      State::Low("project", 1024)] {
            s.storage.fixture(state);
            assert!(s.storage_notice().is_some());
            assert!(offer().is_empty());
            assert_eq!(s.db.decisions(&id)?["candidate"], state.reason().unwrap());
            assert!(s.wait_worker(&id, "candidate", &view.version.shape).await?.is_none());
            s.launch_backlog_item(s.db.backlog_item(backlog_id)?.unwrap(), true)?;
            assert_eq!(s.db.backlog_item(backlog_id)?.unwrap().status, BacklogStatus::Queued);
            assert_eq!(s.db.tasks(&running)?[0].0.status, TaskStatus::Running);
            assert_eq!(s.db.tasks(&done)?[0].0.status, TaskStatus::Done);
            assert_eq!(s.db.tasks(&done)?[0].2.as_deref(), Some("retained output"));
            assert_eq!(s.db.tasks(&id)?[0].0.attempts, 0);
            assert!(!s.db.manually_paused(&id, None)?);
        }
        let other_view = other.db.scheduler_view(&unrelated)?;
        assert!(other.wait_worker(&unrelated, "candidate", &other_view.version.shape).await?.is_some());
        s.storage.fixture(State::Ready);
        assert!(s.storage_notice().is_none());
        assert_eq!(offer(), ["candidate"]);
        assert!(!s.db.decisions(&id)?["candidate"].contains("disk"));
        assert!(s.wait_worker(&id, "candidate", &view.version.shape).await?.is_some());
        s.shutdown().await;
        other.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn asset_holds_and_resource_backoff_yield_the_workflow_slot() -> Result<()> {
        let dir = init_repo();
        let (tx, _) = crate::events::channel();
        let s = Studio::open(dir.path(), StudioConfig::default(), tx).await?;
        let id = s.db.create_idea("slot", "wait", "feature", None)?;
        let mut n = blueprint::quick_edit_blueprint("edit")
            .to_dag()?
            .nodes()
            .next()
            .unwrap()
            .clone();
        s.db.set_gate(&id, GateState::Approved)?;
        n.consumes_assets.push("rig".into());
        s.db.save_tasks(&id, &[n.clone()], None)?;
        assert_eq!(s.active_features()?, 0);
        n.consumes_assets.clear();
        s.db.save_tasks(&id, &[n.clone()], None)?;
        assert_eq!(s.active_features()?, 1);
        s.db.with(|c| {
            c.execute(
                "INSERT INTO resource_wait VALUES (?1,?2,'editor',1,?3)",
                rusqlite::params![id, n.id, crate::db::now_ms() + 60000],
            )
        })?;
        assert_eq!(s.active_features()?, 0);
        s.db.with(|c| c.execute("UPDATE resource_wait SET ready_ms=0", []))?;
        assert_eq!(s.active_features()?, 1);
        s.db.with(|c| c.execute("UPDATE resource_wait SET resource='desktop checkpoint storage'", []))?;
        s.storage.fixture(crate::coordination::load::storage::State::Low("project", 1024));
        assert!(!s.worker_resource_available("desktop checkpoint storage", 0)?);
        assert_eq!(s.active_features()?, 0);
        s.storage.fixture(crate::coordination::load::storage::State::Ready);
        assert_eq!(s.active_features()?, 1);

        s.shutdown().await;
        Ok(())
    }
    #[tokio::test]
    async fn live_settings_resize_capacity_and_keep_checkpoint_accounting_exact() -> Result<()> {
        let dir = init_repo();
        let (tx, _) = crate::events::channel();
        let mut cfg = StudioConfig::default();
        cfg.harness.max_parallel_agents = 1;
        let s = Studio::open(dir.path(), cfg.clone(), tx).await?;
        let active = s.parallel.clone().acquire_owned().await;
        cfg.harness.max_parallel_agents = 3;
        s.set_config(cfg.clone());
        assert_eq!(s.parallel.available_permits(), 2);
        assert!(!s.checkpoint_ready());
        let second = s.parallel.clone().acquire_owned().await;
        cfg.harness.max_parallel_agents = 1;
        s.set_config(cfg.clone());
        drop(active);
        assert_eq!(s.parallel.available_permits(), 0);
        assert!(!s.checkpoint_ready());
        drop(second);
        cfg.harness.max_parallel_agents = 16;
        s.set_config(cfg);
        assert_eq!(s.parallel.available_permits(), 16);
        assert!(s.try_start_checkpoint_drain()?);
        assert!(s.drained());
        s.abort_drain();
        s.shutdown().await;
        Ok(())
    }
    #[tokio::test]
    async fn cancellation_releases_slots_and_preserves_completed_work() -> Result<()> {
        let dir = init_repo();
        let (tx, _) = crate::events::channel();
        let s = Studio::open(dir.path(), StudioConfig::default(), tx).await?;
        let id = s.db.create_idea("slot", "work", "feature", None)?;
        let bp = blueprint::quick_edit_blueprint("edit");
        s.db.set_gate(&id, GateState::Approved)?;
        let mut n = bp.to_dag()?.nodes().next().unwrap().clone();
        n.status = TaskStatus::Running;
        s.db.save_tasks(&id, &[n.clone()], None)?;
        assert_eq!(s.active_features()?, 1);
        let pool = Arc::new(crate::agent_capacity::AgentCapacity::new(1));
        for done in [false, true] {
            if done {
                s.db.change_pause(&id, Some(&n.id), false, None)?;
                assert!(s.db.reserve_task(&id, &n.id)?);
                s.db.finish_task(&id, &n.id, TaskStatus::Done, "output saved")?;
            }
            let pair = (id.clone(), n.id.clone());
            s.running.lock().insert(pair.clone());
            let lease = Worker::new(
                s.clone(),
                id.clone(),
                n.id.clone(),
                pool.clone().acquire_owned().await,
            );
            let handle = tokio::spawn(async move {
                let _lease = lease;
                std::future::pending::<()>().await;
            });
            handle.abort();
            let _ = handle.await;
            assert!(s.running.lock().is_empty());
            assert_eq!(pool.available_permits(), 1);
            assert_eq!(s.active_features()?, 0);
            let tasks = s.db.tasks(&id)?;
            assert_eq!(
                tasks[0].0.status,
                if done {
                    TaskStatus::Done
                } else {
                    TaskStatus::Paused
                }
            );
            if done {
                assert_eq!(tasks[0].2.as_deref(), Some("output saved"));
            } else {
                assert!(s.db.manually_paused(&id, Some(&n.id))?);
            }
        }
        s.autopilot.lock().submitting.extend([8, 9]);
        s.executing.lock().insert(id.clone());
        drop(s.executing_reservation(&id));
        drop(s.planning_reservation(8));
        assert!(!s.executing.lock().contains(&id));
        assert_eq!(s.autopilot.lock().submitting, HashSet::from([9]));
        s.shutdown().await;
        Ok(())
    }
}
