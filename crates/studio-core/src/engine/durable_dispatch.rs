//! A preparation belongs to one process and never outlives its grant in memory.
//! A persisted preparation alone cannot assert that a restored copy did not run.
//! The original caller can settle a saved result. After a crash, a separate
//! protocol may permanently bar an ungranted nonce. No timer grants a retry.
use super::*;
use std::sync::atomic::{AtomicBool, Ordering};

pub(super) const DURABLE: &str = "mags-durable-dispatch-v2";

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DurableDispatch {
    pub origin: String,
    pub previous: String,
    pub settlement: Option<DispatchSettlement>,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchSettlement {
    pub outcome: String,
    pub result: String,
}

/// This guard is deliberately not serializable or cloneable. A granted
/// permission can be dropped at many points before a claim. Only that
/// originating call is allowed to prove that it did not launch a child.
pub(super) struct Preparation {
    db: Db,
    binding: String,
    intent: DispatchIntent,
    armed: bool,
}
impl Preparation {
    pub(super) fn new(db: Db, binding: String, intent: DispatchIntent) -> Self {
        Self {
            db,
            binding,
            intent,
            armed: true,
        }
    }
    pub(super) fn matches(&self, binding: &str, intent: &DispatchIntent) -> bool {
        self.armed && binding == self.binding && &self.intent == intent
    }
    pub(super) fn consumed(&mut self) {
        self.armed = false;
    }
}
impl Drop for Preparation {
    fn drop(&mut self) {
        if self.armed {
            // Failed or uncertain storage leaves a durable hold. Never delete
            // a reservation on timer expiry or after a failed local commit.
            let _ = self.db.queue_durable_unstarted(&self.intent, &self.binding);
        }
    }
}

pub(in crate::engine) struct Execution {
    binding: String,
    intent: DispatchIntent,
}
impl Proof {
    pub(in crate::engine) fn execution(&self) -> Option<Execution> {
        let p = self.prepared.as_ref()?;
        Some(Execution {
            binding: p.binding.clone(),
            intent: p.intent.clone(),
        })
    }
}
impl Execution {
    pub(in crate::engine) fn preflight_stopped(self, studio: &Studio) {
        // Only a proven pre-turn pause or predecessor hold can take this path.
        // Never extend this to a provider interruption or ambiguous failure.
        if !matches!(
            studio
                .db
                .queue_durable_retryable(&self.intent, &self.binding),
            Ok(true)
        ) {
            studio.log(
                Level::Warn,
                "scheduler",
                format!(
                    "{}/{} needs confirmation of the last attempt before a retry.",
                    self.intent.idea, self.intent.task
                ),
            );
        }
    }
}
impl Control {
    pub(super) fn enroll_durable(
        &mut self,
        db: &Db,
        expected: &str,
        current: Result<Option<String>>,
    ) -> Result<()> {
        let existing = db.meta_get(DURABLE);
        if !matches!(&existing,Ok(None) if !self.durable)
            && !matches!(&existing,Ok(Some(saved)) if saved==expected)
        {
            self.block();
            bail!("Cannot verify durable task admission. Reconnect the original project account.");
        }
        // If the first marker alone survives, no v1 service call can succeed
        // against a v2 authority. Invalidate all pre-upgrade in-memory grants.
        self.enroll(db, expected, current)?;
        if self.durable && matches!(existing, Ok(Some(_))) {
            return Ok(());
        }
        self.block();
        let installing = matches!(existing, Ok(None));
        let enrolled=db.with(|c| {
            let tx = c.unchecked_transaction()?;
            // Never strand a legacy worker or a pending asset decision by
            // switching how its completion must be recorded mid-attempt.
            if installing && tx.query_row("SELECT EXISTS(SELECT 1 FROM tasks WHERE status IN ('running','awaiting-review'))",[],|r|r.get::<_,bool>(0))? {
                return Ok(false)
            }
            tx.execute(
                "INSERT OR IGNORE INTO meta(key,value) SELECT ?1,?2
                WHERE EXISTS(SELECT 1 FROM meta WHERE key=?3 AND value=?2)",
                [DURABLE, expected, MARKER],
            )?;
            let exact: bool = tx.query_row(
                "SELECT count(*)=2 FROM meta WHERE key IN (?1,?2) AND value=?3",
                [MARKER, DURABLE, expected],
                |r| r.get(0),
            )?;
            if !exact {return Ok(false)}
            tx.commit()?;
            Ok(true)
        })?;
        anyhow::ensure!(
            enrolled,
            "Finish active work and reviews, then verify the original account before enrolling this project"
        );
        self.durable = true;
        self.enrollment = Enrollment::Required(expected.to_owned());
        Ok(())
    }
}

struct Flushing(Arc<AtomicBool>);
impl Drop for Flushing {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

impl Studio {
    pub fn requires_durable_dispatch_authorizer(&self) -> bool {
        self.dispatch_control.read().durable
    }
    pub fn enroll_durable_dispatch_authorizer(&self, owner: &str, project: &str) -> Result<()> {
        let mut state = self.dispatch_control.write();
        let result = state.enroll_durable(
            &self.db,
            &format!("{owner}/{project}"),
            binding(&self.paths.root),
        );
        drop(state);
        self.wake.notify_waiters();
        result
    }

    /// Pump persisted settlements independently of the worker semaphore.
    /// A failed or cancelled send stays in the journal. The next authenticated
    /// pulse can retry it, including when no workflow is currently scheduled.
    pub fn flush_dispatch_settlements(self: &Arc<Self>) {
        let Ok(rt) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let (binding, callback, generation, guard) = {
            let state = self.dispatch_control.read();
            let (true, Enrollment::Required(binding), Some(callback)) =
                (state.durable, &state.enrollment, &state.callback)
            else {
                return;
            };
            if state.flushing.swap(true, Ordering::AcqRel) {
                return;
            }
            (
                binding.clone(),
                callback.clone(),
                state.generation.subscribe(),
                Flushing(state.flushing.clone()),
            )
        };
        let weak = Arc::downgrade(self);
        rt.spawn(async move {
            let _guard = guard;
            let Some(studio) = weak.upgrade() else { return };
            if let Err(e) = studio
                .deliver_settlements(&binding, callback, generation)
                .await
            {
                studio.log(
                    Level::Warn,
                    "scheduler",
                    format!("Could not save the task receipt. No repeat start is authorized. {e}"),
                );
            }
        });
    }

    pub(super) async fn deliver_settlements(
        &self,
        binding: &str,
        callback: Arc<DispatchAuthorizer>,
        mut generation: watch::Receiver<()>,
    ) -> Result<()> {
        // Limit each heartbeat so a persistently unavailable service does not
        // build an unbounded queue or occupy any task execution capacity.
        let pending = self.db.pending_durable_settlements(binding, 16);
        let orphaned = self.db.orphaned_durable_preparations(binding, 4);
        // Keep the two queues independent. A corrupt page in one must not
        // prevent progress in the other, including during a project hold.
        let mut receipts = pending.as_ref().ok().into_iter().flatten();
        let mut checks = orphaned.as_ref().ok().into_iter().flatten();
        let mut batch = Vec::with_capacity(20);
        for _ in 0..16 {
            batch.extend(receipts.next());
            batch.extend(checks.next());
        }
        for intent in batch {
            let outcome = intent
                .durable
                .as_ref()
                .and_then(|d| d.settlement.as_ref())
                .map(|s| s.outcome.as_str());
            let fence = outcome == Some("fence");
            if fence {
                let mut state = self.dispatch_control.write();
                let now = Instant::now();
                state.fence_waits.retain(|_, deadline| *deadline > now);
                if state.fence_waits.contains_key(&intent.id) {
                    continue;
                }
            }
            if !matches!(generation.has_changed(), Ok(false)) {
                break;
            }
            let result = tokio::select! {
                biased;
                _=generation.changed()=>break,
                reply=tokio::time::timeout(LEASE,callback(intent.clone()))=>reply,
            };
            let accepted = {
                let mut state = self.dispatch_control.write();
                if !matches!(generation.has_changed(), Ok(false))
                    || !state.durable
                    || !matches!(&state.enrollment,Enrollment::Required(b) if b==binding)
                {
                    break;
                }
                match (fence, result) {
                    (true, Ok(Err(DispatchError::Fenced))) => {
                        let accepted = self.db.acknowledge_durable_fence(intent, binding)?;
                        if accepted {
                            state
                                .waits
                                .remove(&(intent.idea.clone(), intent.task.clone()));
                            state.fence_waits.remove(&intent.id);
                        }
                        accepted
                    }
                    (true, Ok(Err(DispatchError::Conflict | DispatchError::Denied))) => {
                        // A real grant may already exist. Bound repeated
                        // probes without clearing a single journal entry.
                        state
                            .fence_waits
                            .insert(intent.id.clone(), Instant::now() + Duration::from_secs(600));
                        false
                    }
                    (false, Ok(Ok(()))) => {
                        self.db.acknowledge_durable_settlement(intent, binding)?
                    }
                    (false, Ok(Err(DispatchError::NotStarted))) if outcome == Some("unstarted") => {
                        self.db.acknowledge_durable_denial(intent, binding)?
                    }
                    _ => false,
                }
            };
            if accepted {
                self.wake.notify_waiters();
            } else if fence {
                let note = "The previous start is unresolved. Check the original desktop and any provider receipts.";
                self.log(
                    Level::Warn,
                    "scheduler",
                    format!("{}/{} · {note}", intent.idea, intent.task),
                );
            } else {
                self.log(Level::Warn,"scheduler",format!("{}/{} · waiting for the service to confirm this attempt. Retrying the receipt only.",intent.idea,intent.task));
            }
        }
        pending?;
        orphaned?;
        Ok(())
    }
}
