//! Cloud enrollment is durable and independent of connectivity. A successful
//! account probe permits synchronization. Only a one-use grant for this exact
//! candidate can cross the worker claim boundary of an enrolled checkout.
use super::*;
use crate::db::scheduler::Version;
use sha2::{Digest, Sha256};
use std::time::Instant;
use uuid::Uuid;
#[path = "durable_dispatch.rs"]
mod durable;
#[path = "workflow_registration.rs"]
mod registration;
pub use crate::workflow_registration::WorkflowRegistration;
pub use registration::{RegistrationPolicy, WorkflowRegistrar};
pub(super) use registration::RegistrationWait;
use durable::{DURABLE, Preparation};
pub use durable::{DispatchSettlement, DurableDispatch};

const MARKER: &str = "mags-authorized-dispatch-v1";
const LEASE: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DispatchIntent {
    pub id: String,
    pub idea: String,
    pub task: String,
    pub attempt: u32,
    pub version: String,
    pub stamp: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub durable: Option<DurableDispatch>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DispatchError {
    Conflict,
    Unavailable,
    Denied,
    /// Only an exact signed-in settlement response with advanced=false.
    NotStarted,
    /// Only a verified permanent refusal for an orphan. Never a launch grant.
    Fenced,
    /// Observations of a previously denied request. Even CheckReady must
    /// pass a new start decision and the ordinary local conditional claim.
    CheckReady,
    NotEnrolled,
    ActiveElsewhere,
    AlreadyComplete,
    AlreadyCancelled,
    RepairNeeded,
    Quarantined,
    HistoryRequired,
}

/// The application binds this callback to one project, writer, feed and
/// desktop generation. It must verify the complete echo and the 15s TTL.
/// A timeout or a lost response is never an admission.
pub type DispatchAuthorizer = dyn Fn(
        DispatchIntent,
    )
        -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), DispatchError>> + Send>>
    + Send
    + Sync;

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReviewRepairAdoption {
    pub idea: String,
    pub task: String,
    pub repair: String,
    pub original_inputs: String,
    pub link: String,
    pub integration: String,
    pub producer_result: String,
    pub review_result: String,
}

pub type ReviewRepairAdopter = dyn Fn(ReviewRepairAdoption)
        -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<String, DispatchError>> + Send>>
    + Send + Sync;

enum Enrollment {
    Legacy,
    Required(String),
    Invalid,
}

pub(super) struct Control {
    session: AdmissionSession,
    enrollment: Enrollment,
    callback: Option<Arc<DispatchAuthorizer>>,
    pub(super) repair_adopter: Option<Arc<ReviewRepairAdopter>>,
    settlement_only: bool,
    registration: registration::RegistrationChannel,
    generation: watch::Sender<()>,
    waits: HashMap<(String, String), (Instant, &'static str)>,
    durable: bool,
    flushing: Arc<std::sync::atomic::AtomicBool>,
    fence_waits: HashMap<String, Instant>,
}

fn binding(root: &Path) -> Result<Option<String>> {
    let file =
        crate::config::account_binding_path(root).context("Account configuration unavailable")?;
    let info = match file.symlink_metadata() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        result => result?,
    };
    anyhow::ensure!(
        info.is_file() && info.len() == 73,
        "Invalid account binding"
    );
    let text = std::fs::read_to_string(file)?;
    let (owner, project) = text.split_once('/').context("Invalid account binding")?;
    anyhow::ensure!(
        [owner, project]
            .iter()
            .all(|s| Uuid::parse_str(s).is_ok_and(|id| id.to_string() == *s)),
        "Invalid account binding"
    );
    Ok(Some(text))
}

impl Control {
    pub(super) fn load(db: &Db, root: &Path) -> Self {
        Self::from_binding(db, binding(root))
    }

    fn from_binding(db: &Db, external: Result<Option<String>>) -> Self {
        let mut enrollment = match (db.meta_get(MARKER), &external) {
            (Ok(None), Ok(_)) => Enrollment::Legacy,
            (Ok(Some(value)), Ok(Some(current))) if &value == current => {
                Enrollment::Required(value)
            }
            _ => Enrollment::Invalid,
        };
        let durable = match db.meta_get(DURABLE) {
            Ok(None) if matches!(db.has_pending_durable_dispatch(), Ok(false)) => false,
            Ok(Some(value)) if matches!(&enrollment, Enrollment::Required(bound) if bound == &value) => {
                true
            }
            _ => {
                enrollment = Enrollment::Invalid;
                true
            }
        };
        // A restored database can predate enrollment. No bound engine may
        // start from a default local session before the first account probe.
        let session = if matches!(enrollment, Enrollment::Legacy) && matches!(external, Ok(None)) {
            AdmissionSession::Local
        } else {
            AdmissionSession::Disconnected
        };
        Self {
            session,
            enrollment,
            callback: None,
            repair_adopter: None,
            settlement_only: false,
            registration: Default::default(),
            generation: watch::channel(()).0,
            waits: HashMap::new(),
            durable,
            flushing: Arc::default(),
            fence_waits: HashMap::new(),
        }
    }

    pub(super) fn invalidate(&mut self) {
        self.generation.send_replace(());
        self.waits.clear();
        self.fence_waits.clear();
    }

    fn project_hold(&self) -> Option<&'static str> {
        match &self.enrollment {
            Enrollment::Invalid => {
                Some("Cannot verify workflow admission · reconnect the original project account")
            }
            Enrollment::Required(_) if self.settlement_only => {
                Some("Project transfer in progress. Sending saved results only.")
            }
            Enrollment::Required(_) if self.callback.is_none() => {
                Some("Waiting for a verified desktop control connection")
            }
            _ => None,
        }
    }

    fn integrations_ready(&self, now: i64) -> bool {
        self.session.current(now) && self.project_hold().is_none()
    }

    fn block(&mut self) {
        self.invalidate();
        self.registration.reset();
        self.callback = None;
        self.repair_adopter = None;
        self.settlement_only = false;
        self.enrollment = Enrollment::Invalid;
        self.session = AdmissionSession::Disconnected;
    }

    fn enroll(&mut self, db: &Db, expected: &str, current: Result<Option<String>>) -> Result<()> {
        if current.ok().flatten().as_deref() != Some(expected)
            || matches!(&self.enrollment, Enrollment::Required(old) if old != expected)
        {
            self.block();
            bail!("Check the project account binding before enabling workflow starts.");
        }
        if matches!(&self.enrollment, Enrollment::Required(_)) {
            if db.meta_get(MARKER).ok().flatten().as_deref() == Some(expected) {
                return Ok(());
            }
            self.block();
            bail!("Workflow admission record changed. Reconnect the original account.");
        }
        // Close the legacy gate before writing. A failed or ambiguous commit
        // must not restore legacy dispatch in this process.
        self.block();
        let saved = db.with(|c| {
            c.execute(
                "INSERT OR IGNORE INTO meta(key,value) VALUES(?1,?2)",
                [MARKER, expected],
            )?;
            c.query_row("SELECT value FROM meta WHERE key=?1", [MARKER], |r| {
                r.get::<_, String>(0)
            })
        })?;
        anyhow::ensure!(
            saved == expected,
            "Workflow starts belong to another project binding."
        );
        self.enrollment = Enrollment::Required(saved);
        Ok(())
    }
}

struct Grant {
    intent: DispatchIntent,
    start: Instant,
    wall: i64,
}

impl Grant {
    fn matches(&self, idea: &str, task: &str, version: &Version) -> bool {
        self.intent.idea == idea
            && self.intent.task == task
            && self.intent.version == digest(version)
    }
    fn fresh(&self) -> bool {
        self.start.elapsed() < LEASE
            && (0..LEASE.as_millis() as i64)
                .contains(&crate::db::now_ms().saturating_sub(self.wall))
    }
}

fn digest(v: &Version) -> String {
    let mut hash = Sha256::new();
    hash.update(b"mags-task-admission-v1\0");
    hash.update(v.shape.as_bytes());
    for part in [v.cursor, v.policy, v.schema] {
        hash.update(part.to_be_bytes());
    }
    hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

/// Deliberately not Clone. A proof is consumed by a single conditional claim.
/// The transaction also records the nonce, protecting retries after restart.
pub(super) struct Proof {
    generation: watch::Receiver<()>,
    grant: Option<Grant>,
    prepared: Option<Preparation>,
}

impl Studio {
    pub fn requires_dispatch_authorizer(&self) -> bool {
        !matches!(self.dispatch_control.read().enrollment, Enrollment::Legacy)
    }

    pub fn enroll_dispatch_authorizer(&self, owner: &str, project: &str) -> Result<()> {
        let expected = format!("{owner}/{project}");
        let mut state = self.dispatch_control.write();
        if state.durable || !matches!(self.db.meta_get(DURABLE), Ok(None)) {
            state.block();
            bail!("Durable task admission is required. Reconnect with a compatible service.");
        }
        let result = state.enroll(&self.db, &expected, binding(&self.paths.root));
        drop(state);
        self.wake.notify_waiters();
        result
    }

    /// Install once per authenticated adapter generation. Replacing or
    /// revoking the callback fences all outstanding work, even on A→B→A.
    pub fn set_dispatch_authorizer(&self, callback: Option<Arc<DispatchAuthorizer>>) {
        let mut state = self.dispatch_control.write();
        state.invalidate();
        state.registration.reset();
        state.repair_adopter = None;
        state.settlement_only = false;
        state.callback = callback.filter(|_| matches!(state.enrollment, Enrollment::Required(_)));
        drop(state);
        self.wake.notify_waiters();
    }

    pub fn set_review_repair_adopter(&self, callback: Arc<ReviewRepairAdopter>) {
        let mut state = self.dispatch_control.write();
        if state.durable && !state.settlement_only && state.callback.is_some()
            && matches!(state.enrollment, Enrollment::Required(_))
        {
            state.repair_adopter = Some(callback);
        }
    }

    pub(super) fn review_repair_channel(&self) -> Option<(String, Arc<ReviewRepairAdopter>, watch::Receiver<()>)> {
        let state = self.dispatch_control.read();
        let Enrollment::Required(binding) = &state.enrollment else { return None };
        if !state.durable || !state.integrations_ready(crate::db::now_ms()) {
            return None;
        }
        Some((binding.clone(), state.repair_adopter.clone()?, state.generation.subscribe()))
    }

    /// A held incumbent may forward existing receipts, never start a task.
    pub fn set_settlement_authorizer(&self, callback: Arc<DispatchAuthorizer>) {
        let mut state = self.dispatch_control.write();
        state.invalidate();
        state.registration.reset();
        state.repair_adopter = None;
        state.settlement_only = true;
        state.callback = if state.durable && matches!(state.enrollment, Enrollment::Required(_)) {
            Some(callback)
        } else {
            None
        };
        drop(state);
        self.wake.notify_waiters();
    }

    pub(super) fn phone_planner_connection(
        &self, account_project: &str,
    ) -> Result<parking_lot::RwLockReadGuard<'_, Control>> {
        anyhow::ensure!(
            !self.draining() && !self.shutting_down.load(std::sync::atomic::Ordering::Acquire)
                && binding(&self.paths.root)?.as_deref() == Some(account_project),
            "The phone request's desktop session changed"
        );
        let state = self.dispatch_control.read();
        anyhow::ensure!(
            state.durable && matches!(&state.enrollment, Enrollment::Required(current) if current == account_project)
                && state.integrations_ready(crate::db::now_ms()),
            "Reconnect the original account before starting phone workflow planning"
        );
        Ok(state)
    }

    pub fn reserve_fenced_phone_workflow(
        &self, account_project: &str, desktop: &crate::db::PhoneDesktopSession<'_>,
        delivery: &crate::db::PhoneWorkflowDelivery,
    ) -> Result<(crate::db::PhoneWorkflowIdentity, String)> {
        let _connection = self.phone_planner_connection(account_project)?;
        self.db.reserve_fenced_phone_workflow(account_project, desktop, delivery)
    }

    pub fn pending_phone_launches(
        &self, account_project: &str, desktop: &crate::db::PhoneDesktopSession<'_>, scope: &str,
    ) -> Result<Vec<crate::db::PhonePlannerReservation>> {
        let _connection = self.phone_planner_connection(account_project)?;
        self.db.pending_phone_launches(account_project, desktop, scope)
    }

    /// Reserve the identity from a verified account delivery. The caller
    /// supplies the current desktop owner independently of the response.
    /// This does not create a runnable workflow or start the planner.
    pub fn reserve_phone_workflow(
        &self,
        account_project: &str,
        feed: &str,
        session: &str,
        generation: i64,
        delivery: &crate::db::PhoneWorkflowDelivery,
    ) -> Result<crate::db::PhoneWorkflowIdentity> {
        anyhow::ensure!(
            !self.draining() && !self.shutting_down.load(std::sync::atomic::Ordering::Acquire)
                && binding(&self.paths.root)?.as_deref() == Some(account_project)
                && delivery.feed == feed && delivery.session == session
                && delivery.generation == generation,
            "The phone request's desktop session changed"
        );
        let state = self.dispatch_control.read();
        anyhow::ensure!(
            state.durable && matches!(&state.enrollment, Enrollment::Required(current) if current == account_project)
                && state.integrations_ready(crate::db::now_ms()),
            "Reconnect the original account before reserving a phone workflow"
        );
        self.db.reserve_phone_workflow(account_project, delivery)
    }

    /// Consume the first authenticated planning grant before starting an agent.
    /// An identical response or a readback requires reconciliation instead.
    pub(super) fn consume_phone_planning(
        &self,
        account_project: &str,
        desktop: &crate::db::PhoneDesktopSession<'_>,
        delivery: &crate::db::PhoneWorkflowDelivery,
        reply: &crate::db::PhonePlanningReply,
        title: &str,
        kind: &str,
    ) -> Result<crate::db::PhonePlanningDecision> {
        anyhow::ensure!(
            !self.draining() && !self.shutting_down.load(std::sync::atomic::Ordering::Acquire)
                && binding(&self.paths.root)?.as_deref() == Some(account_project),
            "The phone request's desktop session changed"
        );
        let state = self.dispatch_control.read();
        anyhow::ensure!(
            state.durable && matches!(&state.enrollment, Enrollment::Required(current) if current == account_project)
                && state.integrations_ready(crate::db::now_ms()),
            "Reconnect the original account before starting phone workflow planning"
        );
        self.db.consume_phone_planning(account_project, desktop, delivery, reply, title, kind)
    }

    /// Losing an account session stops new starts without cancelling workers.
    pub fn set_session_ready(&self, ready: bool) {
        let now = crate::db::now_ms();
        let mut state = self.dispatch_control.write();
        let changed = state.session.current(now) != ready;
        if !ready || !state.session.current(now) || matches!(state.session, AdmissionSession::Local)
        {
            state.invalidate();
        }
        state.session = if ready {
            AdmissionSession::Verified(now)
        } else {
            AdmissionSession::Disconnected
        };
        drop(state);
        if changed {
            self.wake.notify_waiters();
        }
    }

    /// Only the account owner's explicit, matching unlink may erase an
    /// enrollment. Check both copies before touching either one. If the host
    /// dies between unlink and COMMIT, the retained DB marker blocks startup.
    pub fn unlink_dispatch_authorizer(&self, owner: &str, project: &str) -> Result<()> {
        let expected = format!("{owner}/{project}");
        self.unlink_checked(&expected, || {
            if binding(&self.paths.root)?.as_deref() != Some(&expected) {
                return Ok(false);
            }
            let file = crate::config::account_binding_path(&self.paths.root)
                .context("Account configuration unavailable")?;
            std::fs::remove_file(file)?;
            Ok(true)
        })
    }

    fn unlink_checked(&self, expected: &str, unlink: impl FnOnce() -> Result<bool>) -> Result<()> {
        use rusqlite::OptionalExtension;
        let mut state = self.dispatch_control.write();
        let strict = !matches!(state.enrollment, Enrollment::Legacy);
        let matched = !matches!(&state.enrollment, Enrollment::Required(old) if old != expected);
        state.block();
        let removed = self.db.with(|c| {
            let tx = c.unchecked_transaction()?;
            let marker: Option<String> = tx
                .query_row("SELECT value FROM meta WHERE key=?1", [MARKER], |r| {
                    r.get(0)
                })
                .optional()?;
            if !matched
                || (strict && marker.is_none())
                || marker.as_deref().is_some_and(|v| v != expected)
            {
                return Ok(false);
            }
            let saved: Option<String> = tx
                .query_row("SELECT value FROM meta WHERE key=?1", [DURABLE], |r| {
                    r.get(0)
                })
                .optional()?;
            if saved.is_some() != state.durable
                || saved.as_deref().is_some_and(|s| s != expected)
                || !crate::db::durable::can_unlink(&tx, expected)?
            {
                return Ok(false);
            }
            if state.durable {
                crate::db::durable::record_unlink(&tx, expected)?;
            }
            tx.execute("DELETE FROM meta WHERE key=?1", [DURABLE])?;
            tx.execute(
                "DELETE FROM meta WHERE key=?1 OR key GLOB 'dispatch-holds-v1:*'",
                [MARKER],
            )?;
            if !matches!(unlink(), Ok(true)) {
                return Ok(false);
            }
            tx.commit()?;
            Ok(true)
        })?;
        anyhow::ensure!(
            removed,
            "Could not verify the original project binding. Reconnect before unlinking."
        );
        state.durable = false;
        state.enrollment = Enrollment::Legacy;
        state.session = AdmissionSession::Local;
        drop(state);
        self.wake.notify_waiters();
        Ok(())
    }

    /// Legacy hosts may reset only a genuinely unbound, unenrolled session.
    pub fn use_local_session(&self) {
        let mut state = self.dispatch_control.write();
        state.invalidate();
        state.registration.reset();
        state.callback = None;
        if matches!(state.enrollment, Enrollment::Legacy)
            && matches!(binding(&self.paths.root), Ok(None))
            && !state.durable
            && matches!(self.db.meta_get(DURABLE), Ok(None))
            && matches!(self.db.meta_get(MARKER), Ok(None))
        {
            state.session = AdmissionSession::Local;
        } else {
            state.session = AdmissionSession::Disconnected;
        }
        drop(state);
        self.wake.notify_waiters();
    }

    pub fn session_ready(&self) -> bool {
        self.dispatch_control
            .read()
            .session
            .current(crate::db::now_ms())
    }

    // Running integrations can invoke Unity, repair agents and merge checks.
    // A settlement-only connection must remain usable for receipt delivery
    // without allowing new work. Local projects still start immediately.
    pub(super) fn integrations_ready(&self) -> bool {
        !self.draining()
            && !self.shutting_down.load(std::sync::atomic::Ordering::Acquire)
            && self.dispatch_control.read().integrations_ready(crate::db::now_ms())
    }

    pub(super) fn dispatch_holds(
        &self,
        idea: &str,
    ) -> (Option<&'static str>, HashMap<String, &'static str>) {
        let state = self.dispatch_control.read();
        let hold = state.project_hold();
        let now = Instant::now();
        let reasons = state
            .waits
            .iter()
            .filter(|((i, _), (until, _))| i == idea && *until > now)
            .map(|((_, task), (_, kind))| (task.clone(), *kind))
            .collect();
        (hold, reasons)
    }

    fn wait_for_dispatch(&self, proof: &Proof, idea: &str, task: &str, why: DispatchError) {
        let seconds = match why {
            DispatchError::Conflict => 4,
            DispatchError::Unavailable => 15,
            DispatchError::NotStarted | DispatchError::Denied => 12,
            DispatchError::Fenced | DispatchError::CheckReady => 15,
            DispatchError::ActiveElsewhere => 60,
            DispatchError::NotEnrolled => 120,
            DispatchError::AlreadyComplete
            | DispatchError::AlreadyCancelled
            | DispatchError::RepairNeeded
            | DispatchError::Quarantined
            | DispatchError::HistoryRequired => 600,
        };
        self.explain_hold(proof, idea, task, seconds, reason(why));
    }

    fn explain_hold(
        &self,
        proof: &Proof,
        idea: &str,
        task: &str,
        seconds: u64,
        note: &'static str,
    ) {
        let mut state = self.dispatch_control.write();
        if !matches!(proof.generation.has_changed(), Ok(false)) {
            return;
        }
        let now = Instant::now();
        state.waits.retain(|_, (until, _)| *until > now);
        state.waits.insert(
            (idea.to_owned(), task.to_owned()),
            (now + Duration::from_secs(seconds), note),
        );
        drop(state);
        let _ = self
            .db
            .explain_dispatch(idea, &[(task.to_owned(), note.to_owned())].into());
    }

    pub(super) async fn authorized_worker(
        &self,
        idea: &str,
        task: &str,
        shape: &str,
    ) -> Result<Option<(crate::agent_capacity::AgentPermit, Version, Proof)>> {
        // A stale nomination must not even allocate a start nonce for an
        // unregistered workflow. The durable transaction checks again.
        if self.db.registration_required(idea)? { return Ok(None); }
        // Establish the approved local plan before spending a cloud start.
        // The SQLite claim checks the same binding again after the RPC.
        self.execution_plan(idea)?;
        let (mut proof, callback, durable_binding) = {
            let state = self.dispatch_control.read();
            let callback = match &state.enrollment {
                Enrollment::Legacy => None,
                Enrollment::Required(_) if !state.settlement_only && state.callback.is_some() => {
                    state.callback.clone()
                }
                _ => return Ok(None),
            };
            (
                Proof {
                    generation: state.generation.subscribe(),
                    grant: None,
                    prepared: None,
                },
                callback,
                match &state.enrollment {
                    Enrollment::Required(binding) if state.durable => Some(binding.clone()),
                    _ => None,
                },
            )
        };
        let Some((permit, version)) = self.wait_worker(idea, task, shape).await? else {
            return Ok(None);
        };
        let Some(callback) = callback else {
            return Ok(Some((permit, version, proof)));
        };
        // Confirm nomination and local gates first, then give all capacity
        // back while calling the service. Another workflow may run meanwhile.
        drop(permit);
        let Some(suspended) = self.admission.lock().suspend(idea, task) else {
            return Ok(None);
        };
        self.wake.notify_waiters();
        let mut intent = {
            let view = self.db.scheduler_view(idea)?;
            if version != view.version || !matches!(proof.generation.has_changed(), Ok(false)) {
                return Ok(None);
            }
            let Some(node) = view.dag.get(task) else {
                return Ok(None);
            };
            DispatchIntent {
                id: Uuid::new_v4().to_string(),
                idea: idea.to_owned(),
                task: task.to_owned(),
                attempt: node.attempts,
                version: digest(&version),
                stamp: self.db.dispatch_stamp(idea)?,
                durable: None,
            }
        };
        if let Some(binding) = durable_binding {
            // A confirmed denial survives restarts. Reuse its identity to
            // inspect availability before recording any more preparations.
            // Do not occupy an agent slot while waiting for either decision.
            let prior = self
                .db
                .durable_denial_check(idea, task, &binding, intent.attempt);
            if let Ok(Some(check)) = &prior {
                let result = tokio::select! {
                    biased;
                    _ = proof.generation.changed() => return Ok(None),
                    reply = tokio::time::timeout(LEASE, callback(check.clone())) => reply,
                };
                let reason = match result {
                    Ok(Err(DispatchError::CheckReady)) => None,
                    Ok(Err(
                        why @ (DispatchError::NotEnrolled
                        | DispatchError::ActiveElsewhere
                        | DispatchError::AlreadyComplete
                        | DispatchError::AlreadyCancelled
                        | DispatchError::RepairNeeded
                        | DispatchError::Quarantined
                        | DispatchError::HistoryRequired),
                    )) => Some(why),
                    _ => Some(DispatchError::Unavailable),
                };
                if let Some(why) = reason {
                    if why == DispatchError::Unavailable {
                        self.explain_hold(&proof, idea, task, 60,
                            "Checking the previous start with the service. No new attempt will run yet.");
                    } else {
                        self.wait_for_dispatch(&proof, idea, task, why);
                    }
                    return Ok(None);
                }
                if !matches!(proof.generation.has_changed(), Ok(false)) {
                    return Ok(None);
                }
            }
            if let Err(error) = prior.and_then(|check| {
                self.db.prepare_durable_dispatch_checked(
                    &mut intent,
                    &binding,
                    check.as_ref().map(|v| v.id.as_str()),
                )
            }) {
                let note=error.downcast_ref::<crate::db::durable::Hold>().map(|h| h.0)
                    .unwrap_or("Could not verify the task journal. Check storage and reconnect before starting.");
                self.explain_hold(&proof, idea, task, 15, note);
                return Ok(None);
            }
            proof.prepared = Some(Preparation::new(self.db.clone(), binding, intent.clone()));
        }
        let grant = Grant {
            intent,
            start: Instant::now(),
            wall: crate::db::now_ms(),
        };
        let timeout = tokio::time::sleep(LEASE);
        tokio::pin!(timeout);
        let result = tokio::select! {
            biased;
            _ = proof.generation.changed() => return Ok(None),
            _ = &mut timeout => Err(DispatchError::Unavailable),
            result = callback(grant.intent.clone()) => result,
        };
        if let Err(why) = result {
            self.wait_for_dispatch(&proof, idea, task, why);
            return Ok(None);
        }
        if !grant.fresh() {
            return Ok(None);
        }
        let candidate = tokio::select! {
            biased;
            _ = proof.generation.changed() => return Ok(None),
            _ = &mut timeout => return Ok(None),
            result = self.wait_worker(idea,task,shape) => result?,
        };
        let Some((permit, current)) = candidate else {
            return Ok(None);
        };
        if current != version || !grant.fresh() {
            return Ok(None);
        }
        self.admission.lock().restore(suspended);
        proof.grant = Some(grant);
        Ok(Some((permit, version, proof)))
    }

    pub(super) fn claim_dispatch(
        &self,
        idea: &str,
        task: &str,
        version: &Version,
        mut proof: Proof,
    ) -> Result<bool> {
        let mut signals = self.pause_signals.lock();
        let state = self.dispatch_control.read();
        if !matches!(proof.generation.has_changed(), Ok(false))
            || !state.session.current(crate::db::now_ms())
            || self.storage.blocked()
            || self.draining()
            || self.shutting_down.load(gate_atomic::Ordering::Acquire)
            || !matches!(self.gate.status(), crate::resilience::GateStatus::Open)
        {
            return Ok(false);
        }
        let claimed = self
            .budget
            .admit(idea, || match (&state.enrollment, proof.grant) {
                (Enrollment::Legacy, None) => self.db.reserve_version(idea, task, version),
                (Enrollment::Required(binding), Some(grant))
                    if grant.matches(idea, task, version)
                        && grant.fresh()
                        && grant.intent.durable.is_some() == state.durable
                        && proof
                            .prepared
                            .as_ref()
                            .map_or(!state.durable, |p| p.matches(binding, &grant.intent)) =>
                {
                    self.db.reserve_authorized(
                        idea,
                        task,
                        version,
                        &grant.intent.stamp,
                        &grant.intent.id,
                        binding,
                        grant.intent.attempt,
                        || {
                            grant.fresh()
                                && state.session.current(crate::db::now_ms())
                                && !self.storage.blocked()
                                && !self.draining()
                                && !self.shutting_down.load(gate_atomic::Ordering::Acquire)
                        },
                    )
                }
                _ => Ok(false),
            })?;
        if claimed {
            if let Some(mut prepared) = proof.prepared.take() {
                prepared.consumed();
            }
            signals.insert((idea.to_owned(), task.to_owned()), watch::channel(false).0);
        }
        Ok(claimed)
    }
}

fn reason(error: DispatchError) -> &'static str {
    match error {
        DispatchError::Conflict => {
            "The service declined this start. Checking controls and the previous attempt."
        }
        DispatchError::Unavailable => {
            "Workflow authorization unavailable · reconnecting automatically"
        }
        DispatchError::Denied => "Desktop dispatch not authorized · verify the project connection",
        DispatchError::NotStarted => "Start was not confirmed. Waiting for the desktop receipt.",
        DispatchError::CheckReady => {
            "The previous request was checked. A new start still needs approval."
        }
        DispatchError::NotEnrolled => {
            "Waiting for task registration. Verify the approved workflow on the original desktop."
        }
        DispatchError::ActiveElsewhere => {
            "A start was already accepted. Check the original desktop for progress."
        }
        DispatchError::AlreadyComplete => {
            "The service recorded completion. Sync the original result before continuing."
        }
        DispatchError::AlreadyCancelled => {
            "The service recorded cancellation. Sync the original workflow before continuing."
        }
        DispatchError::RepairNeeded => {
            "The review reported a failed check. Waiting for its verified repair."
        }
        DispatchError::Quarantined => {
            "An operator closed the stopped attempt after reconciliation. It cannot be retried."
        }
        DispatchError::HistoryRequired => {
            "Task history differs. Restore the original project journal and check its saved results."
        }
        DispatchError::Fenced => "The old request was blocked. A new start still needs approval.",
    }
}

#[cfg(test)]
#[path = "integration_session_tests.rs"]
mod integration_session_tests;

#[cfg(test)]
#[path = "cloud_dispatch_tests.rs"]
mod tests;
