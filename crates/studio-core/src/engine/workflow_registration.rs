//! Register a newly approved DAG once. Registration only creates task heads.
//! It never grants a start or replaces the per-task service and SQLite decisions.
use super::*;

const WAITING: &str = "Approved · waiting to register with the service. Reconnect the original desktop and verify project access.";
const REVIEW: &str = "Workflow registration needs review. Check the original desktop’s approval and project history.";
const AUTOMATION: &str =
    "Approved · waiting for autopilot and its project limits before registration.";

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RegistrationPolicy {
    pub policy: String,
    pub binding: String,
    pub scope: String,
    pub sources: Vec<String>,
    pub approvals: Vec<String>,
    pub max_tasks: i64,
    pub expires: i64,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkflowRegistration {
    pub policy: String,
    pub birth: String,
    pub idea: String,
    pub seq: i64,
    pub created_ms: i64,
    pub source: String,
    pub approval: String,
    pub blueprint: String,
    pub inputs: String,
    pub tasks: String,
    pub manifest: String,
    // These are independently established by the signed-in adapter. They
    // belong to the route and account proof, never the flat POST body.
    #[serde(skip_serializing)]
    pub scope: String,
    #[serde(skip_serializing)]
    pub binding: String,
}

/// Only a strictly validated, exact echo may return Ok. No start lease is
/// produced. Retrying the same immutable request is also the readback path.
pub type WorkflowRegistrar = dyn Fn(
        WorkflowRegistration,
    )
        -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<(), DispatchError>> + Send>>
    + Send
    + Sync;

pub(super) struct RegistrationChannel {
    callback: Option<Arc<WorkflowRegistrar>>,
    changed: watch::Sender<()>,
    // Separate from actual worker slots. Tokio queues permit waiters FIFO.
    limit: Arc<Semaphore>,
}

impl Default for RegistrationChannel {
    fn default() -> Self {
        Self {
            callback: None,
            changed: watch::channel(()).0,
            limit: Arc::new(Semaphore::new(3)),
        }
    }
}
impl RegistrationChannel {
    pub(super) fn reset(&mut self) {
        self.changed.send_replace(());
        self.callback = None;
    }
}

/// The execution reservation is unique per workflow. A timeout never consumes
/// the durable outbox entry, and an unrelated scheduler wake does not reset
/// the backoff or create a second registration attempt.
#[derive(Default)]
pub struct RegistrationWait {
    retry: Option<(Instant, watch::Receiver<()>, watch::Receiver<()>)>,
    failures: u32,
    last: Option<(&'static str, Instant)>,
}
impl RegistrationWait {
    fn defer(
        &mut self,
        generation: watch::Receiver<()>,
        policy: watch::Receiver<()>,
        review: bool,
    ) {
        let delay = if review {
            90
        } else {
            (2_u64 << self.failures.min(5)).min(60)
        };
        let jitter = (Uuid::new_v4().as_u128() % 1000) as u64;
        self.failures = self.failures.saturating_add(1);
        self.retry = Some((
            Instant::now() + Duration::from_millis(delay * 1000 + jitter),
            generation,
            policy,
        ));
    }
    fn remaining(&mut self) -> Option<Duration> {
        let (until, owner, policy) = self.retry.as_ref()?;
        if matches!(owner.has_changed(), Ok(false)) && matches!(policy.has_changed(), Ok(false)) {
            if let Some(t) = until.checked_duration_since(Instant::now()) {
                return Some(t);
            }
        } else {
            self.failures = 0;
        }
        self.retry = None;
        None
    }
}

impl Studio {
    /// The session host installs this only after a targeted authenticated
    /// inspection. A transient disconnect revokes the dispatch callback
    /// separately, preserving the cache. Explicit withdrawal clears the cache.
    pub fn set_workflow_registrar(
        &self,
        policy: Option<RegistrationPolicy>,
        callback: Option<Arc<WorkflowRegistrar>>,
    ) -> Result<()> {
        let mut state = self.dispatch_control.write();
        state.registration.reset();
        if callback.is_some() {
            let Enrollment::Required(owner) = &state.enrollment else {
                bail!("Reconnect the enrolled project before enabling workflow registration.")
            };
            anyhow::ensure!(
                state.durable && !state.settlement_only && state.callback.is_some(),
                "No active durable workflow connection."
            );
            self.db.cache_registration_policy(owner, policy.as_ref())?;
            state.registration.callback = callback;
        } else if let Enrollment::Required(owner) = &state.enrollment {
            anyhow::ensure!(
                policy.is_none(),
                "Workflow policy requires an authenticated registrar."
            );
            if state.durable {
                self.db.cache_registration_policy(owner, None)?;
            }
        }
        drop(state);
        self.wake.notify_waiters();
        Ok(())
    }

    fn registration_explanation(
        &self,
        idea: &str,
        wait: &mut RegistrationWait,
        message: &'static str,
    ) {
        let changed = wait.last.is_none_or(|(previous, _)| previous != message);
        if !changed
            && wait
                .last
                .is_some_and(|(_, stamp)| stamp.elapsed() < Duration::from_secs(15))
        {
            return;
        }
        if let Ok(view) = self.db.scheduler_view(idea) {
            let reasons = view
                .dag
                .nodes()
                .filter(|n| matches!(n.status, TaskStatus::Pending | TaskStatus::Ready))
                .map(|n| (n.id.clone(), message.to_string()))
                .collect();
            if self.db.explain_dispatch(idea, &reasons).is_ok() {
                wait.last = Some((message, Instant::now()));
                if changed {
                    self.log(
                        if message == REVIEW {
                            Level::Warn
                        } else {
                            Level::Info
                        },
                        "registration",
                        format!("{idea} · {message}"),
                    );
                    self.emit(StudioEvent::BacklogChanged);
                }
            }
        }
    }

    fn can_register(&self, request: &WorkflowRegistration) -> Result<Option<&'static str>> {
        if self.draining()
            || self.shutting_down.load(gate_atomic::Ordering::Acquire)
            || !self.session_ready()
            || self.ensure_open_workflow(&request.idea).is_err()
            || !matches!(self.gate.status(), crate::resilience::GateStatus::Open)
        {
            return Ok(Some(WAITING));
        }
        if let Some(why) = self.storage.state().reason() {
            return Ok(Some(why));
        }
        if self.budget.blocks_idea(&request.idea) {
            return Ok(Some("Waiting for budget approval"));
        }
        if self
            .db
            .meta_get(&format!(
                "autopilot-approved:{}:{}",
                request.idea, request.blueprint
            ))?
            .is_some()
            && self.can_automate().is_err()
        {
            return Ok(Some(AUTOMATION));
        }
        if self.execution_plan(&request.idea)?.is_none() {
            return Ok(Some(REVIEW));
        }
        for task in request.tasks.split(',') {
            if self.db.manually_paused(&request.idea, Some(task))? {
                return Ok(Some("Paused by owner"));
            }
        }
        Ok(None)
    }

    /// A caller holds only the per-workflow execution reservation. The
    /// registration queue, approval and account generation are rechecked after
    /// both awaits. A change always returns through a fresh scheduler view.
    pub(in crate::engine) async fn await_registration(
        &self,
        idea: &str,
        wait: &mut RegistrationWait,
    ) {
        // Subscribe before rechecking the durable workflow and terminal flags.
        // Cancellation after the scheduler's last view may already have sent
        // its only notification, even while disconnected or in backoff.
        let notified = self.wake.notified();
        if self.draining() || self.shutting_down.load(gate_atomic::Ordering::Acquire) {
            return;
        }
        let control = match self.db.registration_generation(idea) {
            Ok(Some(control)) => control,
            Ok(None) => return,
            Err(_) => {
                tokio::select! {_=notified=>{},_=tokio::time::sleep(Duration::from_secs(5))=>{}}
                return;
            }
        };
        let marker = format!("mags-registration-review:{idea}");
        let waiting = if matches!(self.db.meta_get(&marker), Ok(Some(_))) {
            REVIEW
        } else {
            WAITING
        };
        if let Some(delay) = wait.remaining() {
            self.registration_explanation(idea, wait, waiting);
            tokio::select! {_=notified=>{},_=tokio::time::sleep(delay.min(Duration::from_secs(15)))=>{}}
            return;
        }
        let channel = {
            let state = self.dispatch_control.read();
            match (&state.enrollment, &state.registration.callback) {
                (Enrollment::Required(owner), Some(cb))
                    if state.durable
                        && !state.settlement_only
                        && state.callback.is_some()
                        && state.session.current(crate::db::now_ms()) =>
                {
                    Some((
                        owner.clone(),
                        cb.clone(),
                        state.generation.subscribe(),
                        state.registration.changed.subscribe(),
                        state.registration.limit.clone(),
                    ))
                }
                _ => None,
            }
        };
        let Some((owner, callback, mut generation, mut policy, limit)) = channel else {
            self.registration_explanation(idea, wait, waiting);
            tokio::select! {_=notified=>{},_=tokio::time::sleep(Duration::from_secs(5))=>{}}
            return;
        };
        // A pause or cancellation must also release an in-flight registration
        // slot, even when the service never replies. Unrelated scheduler wakes
        // do not cancel or duplicate the immutable outbox request.
        let changed = async {
            loop {
                let next = self.wake.notified();
                if self.draining()
                    || self.shutting_down.load(gate_atomic::Ordering::Acquire)
                    || !matches!(self.db.registration_generation(idea), Ok(Some(ref token)) if token == &control)
                {
                    return;
                }
                next.await;
            }
        };
        tokio::pin!(changed);
        let _slot = tokio::select! {biased;
            _=generation.changed()=>return,
            _=policy.changed()=>return,
            _=&mut changed=>return,
            permit=limit.acquire_owned()=>match permit {Ok(p)=>p,Err(_)=>return}
        };
        let request = match self.db.pending_registration(idea) {
            Ok(Some(request)) => request,
            Ok(None) if matches!(self.db.registration_required(idea), Ok(false)) => return,
            Err(ref error) if crate::db::registration::registration_held(error) => {
                drop(_slot);
                self.registration_explanation(
                    idea,
                    wait,
                    "Waiting for the workflow or its tasks to resume",
                );
                tokio::select! {_=notified=>{},_=tokio::time::sleep(Duration::from_secs(5))=>{}}
                return;
            }
            Ok(None) | Err(_) => {
                // An isolated receipt without the strict binding cannot be
                // reconciled by spinning or by falling back to local starts.
                self.registration_explanation(idea, wait, REVIEW);
                let _ = self.db.meta_set(&marker, "1");
                wait.defer(generation, policy, true);
                return;
            }
        };
        if let Some(reason) = self.can_register(&request).unwrap_or(Some(REVIEW)) {
            drop(_slot);
            self.registration_explanation(idea, wait, reason);
            tokio::select! {_=notified=>{},_=tokio::time::sleep(Duration::from_secs(5))=>{}}
            return;
        }
        self.registration_explanation(idea, wait, waiting);
        let result = tokio::select! {biased;
            _=generation.changed()=>return,
            _=policy.changed()=>return,
            _=&mut changed=>return,
            result=async {tokio::time::timeout(LEASE,callback(request.clone())).await}=>result,
        };
        drop(_slot);
        let accepted = matches!(result, Ok(Ok(())));
        if accepted && !matches!(self.can_register(&request), Ok(None)) {
            return;
        }
        let state = self.dispatch_control.read();
        if !matches!(generation.has_changed(), Ok(false))
            || !matches!(policy.has_changed(), Ok(false))
            || !state.session.current(crate::db::now_ms())
            || self.draining()
            || !matches!(&state.enrollment,Enrollment::Required(current) if current==&owner)
        {
            return;
        }
        let confirmed = if accepted {
            match self.db.confirm_registration(&owner, &request, &control) {
                Ok(confirmed) => confirmed,
                // A concurrent hold is a scheduler change, not a failed
                // service response requiring a 90-second review backoff.
                Err(ref error) if crate::db::registration::registration_held(error) => return,
                Err(_) => false,
            }
        } else {
            false
        };
        drop(state);
        if confirmed {
            let _ = self.db.meta_delete(&marker);
            self.emit(StudioEvent::BacklogChanged);
            self.wake.notify_waiters();
            *wait = RegistrationWait::default();
            return;
        }
        // An explicit refusal may require operator repair. Network failure
        // alone has no such meaning. Retain the original request in both cases.
        let review = accepted
            || matches!(
                result,
                Ok(Err(DispatchError::Denied
                    | DispatchError::Conflict
                    | DispatchError::HistoryRequired))
            );
        if review {
            let _ = self.db.meta_set(&marker, "1");
            self.registration_explanation(idea, wait, REVIEW);
        }
        wait.defer(generation, policy, review);
    }
}
