//! A service opt-in and a confirmed Companion writer are independent gates.
//! Only the exact worker claim can consume a successful admission response.
use super::{account, Connections};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use studio_core::engine::{DispatchAuthorizer, DispatchError, DispatchIntent, Studio};
use uuid::Uuid;

#[path = "workflow_registration.rs"]
mod registration;
#[path = "phone_intake_bridge.rs"]
mod phone;

const PULSE: Duration = Duration::from_secs(60);
const GRANT: Duration = Duration::from_secs(15);
const MAX_GENERATION: u64 = (1 << 53) - 1;

#[derive(Clone, Copy)]
struct Received(Instant, SystemTime);
impl Received {
    fn now() -> Self {
        Self(Instant::now(), SystemTime::now())
    }
    fn valid(self, now: Self, ttl: Duration) -> bool {
        let Some(elapsed) = now.0.checked_duration_since(self.0) else {
            return false;
        };
        let Ok(wall) = now.1.duration_since(self.1) else {
            return false;
        };
        elapsed < ttl && wall < ttl && elapsed.abs_diff(wall) < Duration::from_secs(2)
    }
}

fn uuid(s: &str) -> bool {
    Uuid::parse_str(s).is_ok_and(|id| id.to_string() == s)
}
fn hex(s: &str, n: usize) -> bool {
    s.len() == n
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn name(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
}

#[derive(Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
struct Owner {
    scope: String,
    feed: String,
    session: String,
    generation: u64,
}
impl Owner {
    fn decode(fields: Value) -> Option<Self> {
        let value: Self = serde_json::from_value(fields).ok()?;
        (hex(&value.scope, 40)
            && uuid(&value.feed)
            && uuid(&value.session)
            && (1..=MAX_GENERATION).contains(&value.generation))
        .then_some(value)
    }

    #[cfg(test)]
    fn parse(raw: &str) -> Option<Self> {
        if raw.len() > 384 {
            return None;
        }
        Self::decode(reply(raw)?)
    }

    fn pulse(raw: &str) -> Option<(Self, bool)> {
        if raw.len() > 384 {
            return None;
        }
        let mut fields=reply(raw)?;
        let probe_delivery = fields
            .as_object_mut()?
            .remove("phoneQueue")
            .as_ref()
            .and_then(Value::as_str)
            != Some("idle");
        Some((Self::decode(fields)?, probe_delivery))
    }
}

// Keep the response flat and reject duplicate fields even if their values
// agree. A permissive JSON Value parser would keep only the final occurrence.
fn reply(raw: &str) -> Option<Value> {
    bounded_reply(raw, 2048)
}

fn bounded_reply(raw: &str, limit: usize) -> Option<Value> {
    struct Fields;
    impl<'de> serde::de::Visitor<'de> for Fields {
        type Value = Value;
        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("a flat task receipt")
        }
        fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Value, A::Error> {
            let mut result = serde_json::Map::new();
            while let Some((k, v)) = map.next_entry::<String, Value>()? {
                if v.is_array() || v.is_object() || v.is_null() || result.insert(k, v).is_some() {
                    return Err(serde::de::Error::custom("invalid task receipt"));
                }
            }
            Ok(Value::Object(result))
        }
    }
    if raw.len() > limit {
        return None;
    }
    let mut de = serde_json::Deserializer::from_str(raw);
    let fields = serde::Deserializer::deserialize_map(&mut de, Fields).ok()?;
    de.end().ok()?;
    Some(fields)
}

fn allowed(durable: bool, starts: bool, required: bool, intent: &DispatchIntent) -> bool {
    durable == required
        && durable == intent.durable.is_some()
        && (starts
            || intent
                .durable
                .as_ref()
                .and_then(|d| d.settlement.as_ref())
                .is_some_and(|done| {
                    matches!(
                        done.outcome.as_str(),
                        "done" | "retryable" | "unstarted" | "cancelled" | "repair-needed" | "fence"
                    )
                }))
}

fn admit(
    project: &str,
    owner: &Owner,
    intent: &DispatchIntent,
    current: impl Fn() -> bool,
    send: impl FnOnce(&str, Value) -> anyhow::Result<String>,
) -> Result<(), DispatchError> {
    if !uuid(project)
        || !uuid(&intent.id)
        || !name(&intent.idea)
        || !name(&intent.task)
        || !hex(&intent.version, 64)
        || !hex(&intent.stamp, 64)
    {
        return Err(DispatchError::Denied);
    }
    let path = format!(
        "v1/projects/{project}/desktop-requests/{}/{}",
        owner.scope, owner.feed
    );
    let mut body = json!({"op":"admit-task","id":intent.id,"session":owner.session,"generation":owner.generation,
        "idea":intent.idea,"task":intent.task,"attempt":intent.attempt,"version":intent.version,"stamp":intent.stamp});
    let mut outcome = None;
    if let Some(durable) = &intent.durable {
        if !hex(&durable.origin, 64)
            || (!durable.previous.is_empty()
                && (!uuid(&durable.previous) || durable.previous == intent.id))
        {
            return Err(DispatchError::Denied);
        }
        body["origin"] = json!(durable.origin);
        body["previous"] = json!(durable.previous);
        body["op"] = json!("start-task-v2");
        if let Some(done) = &durable.settlement {
            if !matches!(
                done.outcome.as_str(),
                "done" | "retryable" | "unstarted" | "cancelled" | "repair-needed" | "fence" | "check"
            ) || !hex(&done.result, 64)
            {
                return Err(DispatchError::Denied);
            }
            outcome = Some(done.outcome.as_str());
            body["result"] = json!(done.result);
            match done.outcome.as_str() {
                // Neither recovery request asserts the outcome of a winner.
                "fence" => body["op"] = json!("fence-task-v2"),
                "check" => body["op"] = json!("check-task-v2"),
                _ => {
                    body["op"] = json!("settle-task-v2");
                    body["outcome"] = json!(done.outcome);
                }
            }
        }
    }
    // Exact echo, including an explicitly empty predecessor for first starts.
    // Admission, settlement and recovery replies are mutually exclusive.
    let mut expected = body.clone();
    expected
        .as_object_mut()
        .expect("task request object")
        .remove("op");
    expected["scope"] = json!(owner.scope);
    expected["feed"] = json!(owner.feed);
    match outcome {
        Some("fence") => {
            expected["fenced"] = json!(true);
            expected["advanced"] = json!(false);
        }
        Some("check") => expected["checked"] = json!(true),
        Some(_) => expected["settled"] = json!(true),
        None => {
            expected["admitted"] = json!(true);
            expected["ttlMs"] = json!(15000);
        }
    }
    if !current() {
        return Err(DispatchError::Unavailable);
    }
    let raw = send(&path, body).map_err(|e| match e.downcast_ref::<ureq::Error>() {
        Some(ureq::Error::StatusCode(409)) => DispatchError::Conflict,
        Some(ureq::Error::StatusCode(400 | 401 | 403 | 404)) => DispatchError::Denied,
        _ => DispatchError::Unavailable,
    })?;
    let received = reply(&raw).ok_or(DispatchError::Denied)?;
    if !current() {
        return Err(DispatchError::Unavailable);
    }
    if outcome == Some("check") {
        // Availability describes an observation. Even "ready" requires
        // a separate, fresh, one-use start decision.
        let status = match received["availability"].as_str() {
            Some("ready") => DispatchError::CheckReady,
            Some("unseeded") => DispatchError::NotEnrolled,
            Some("running") => DispatchError::ActiveElsewhere,
            Some("done") => DispatchError::AlreadyComplete,
            Some("cancelled") => DispatchError::AlreadyCancelled,
            Some("repair-needed") => DispatchError::RepairNeeded,
            Some("quarantined") => DispatchError::Quarantined,
            Some("history") => DispatchError::HistoryRequired,
            _ => return Err(DispatchError::Denied),
        };
        expected["availability"] = received["availability"].clone();
        return Err(if received == expected {
            status
        } else {
            DispatchError::Denied
        });
    }
    if outcome == Some("fence") {
        // Never return worker authorization or a normal settlement ACK
        // for a recovery request, including on exact success.
        return Err(if received == expected {
            DispatchError::Fenced
        } else {
            DispatchError::Denied
        });
    }
    if received == expected {
        return Ok(());
    }
    if outcome == Some("unstarted") {
        // Only this exact, authenticated settlement is proof that the
        // original nonce did not win and is fenced against a late start.
        expected["advanced"] = json!(false);
        if received == expected {
            return Err(DispatchError::NotStarted);
        }
    }
    Err(DispatchError::Denied)
}

// Ephemeral continuity only. A new adapter, login, target or owner must
// never bootstrap from an inspect reply. The original pulse is required
// before the first hold inspection. Only that exact held SID can extend it.
#[derive(Clone)]
struct DrainPin {
    owner: Owner,
    adapter: Uuid,
    epoch: u64,
    identity: (String, String),
    target: String,
    seen: Received,
}
impl DrainPin {
    fn refresh(
        &mut self,
        now: Received,
        owner: &Owner,
        adapter: Uuid,
        epoch: u64,
        identity: &(String, String),
        proof: &account::DispatchProof,
    ) -> bool {
        if !proof.durable
            || !proof.draining
            || proof.starts
            || proof.scope != self.owner.scope
            || proof.target != self.target
            || !self.seen.valid(now, PULSE)
            || owner != &self.owner
            || self.adapter != adapter
            || self.epoch != epoch
            || &self.identity != identity
        {
            return false;
        }
        self.seen = now;
        true
    }
}

#[derive(Default, Clone)]
pub(super) struct Admission {
    proof: Option<account::DispatchProof>,
    // Remains pinned across a transient loss. A new generation needs a new adapter.
    pinned: Option<Owner>,
    drain_pin: Option<DrainPin>,
    confirmed: Option<(Uuid, Received)>,
    registration_retry: bool,
    registration_cache: registration::Cache,
    phone_poll: Option<phone::Poll>,
    phone_polled_at: Option<(Instant, bool)>,
    phone_queue_idle: bool,
}
impl Admission {
    pub(super) fn confirmed_durable(&self) -> bool {
        self.confirmed.is_some() && self.proof.as_ref().is_some_and(|p| p.durable)
    }
    pub(super) fn phone_poll(&mut self) -> Option<(phone::Poll, bool)> {
        let probe_delivery = !self.phone_queue_idle;
        if !probe_delivery && !self.proof.as_ref().is_some_and(|proof| proof.phone_planner_v2) {
            return None;
        }
        let now = Instant::now();
        if self.phone_polled_at.is_some_and(|(previous, probed)| {
            (probed || !probe_delivery) && now.duration_since(previous) < Duration::from_secs(8)
        }) {
            return None;
        }
        let callback = self.phone_poll.clone()?;
        self.phone_polled_at = Some((now, probe_delivery));
        Some((callback, probe_delivery))
    }
    pub(super) fn needs_drain_recovery(&self) -> bool {
        self.proof.as_ref().is_some_and(|p| p.draining) && !self.confirmed_durable()
    }
    fn revoke(&mut self, studio: &Studio) {
        self.registration_retry = false;
        self.phone_poll = None;
        self.phone_polled_at = None;
        self.phone_queue_idle = false;
        if self.confirmed.take().is_some() {
            studio.set_dispatch_authorizer(None);
        }
    }
    pub(super) fn observed(&mut self, studio: &Studio, proof: Option<account::DispatchProof>) {
        if self.proof != proof {
            self.revoke(studio);
            self.registration_cache
                .observe(proof.as_ref(), || studio.set_workflow_registrar(None, None));
            let leaving_hold = self.proof.as_ref().is_some_and(|p| p.draining)
                && !proof.as_ref().is_some_and(|p| p.draining);
            if leaving_hold
                || !proof.as_ref().is_some_and(|p| {
                    p.durable
                        && self
                            .drain_pin
                            .as_ref()
                            .is_some_and(|pin| p.target == pin.target && p.scope == pin.owner.scope)
                })
            {
                self.drain_pin = None;
            }
            self.proof = proof;
        }
    }
    pub(super) fn ended(&mut self, studio: &Studio) {
        self.revoke(studio);
        self.pinned = None;
        self.drain_pin = None;
    }
    pub(super) fn expire(&mut self, studio: &Studio) {
        if self
            .drain_pin
            .as_ref()
            .is_some_and(|pin| !pin.seen.valid(Received::now(), PULSE))
        {
            self.drain_pin = None;
            self.revoke(studio);
        }
        if self
            .confirmed
            .is_some_and(|(_, at)| !at.valid(Received::now(), PULSE))
        {
            self.revoke(studio);
        }
    }
    fn held_pin(
        &mut self,
        now: Received,
        adapter: Uuid,
        expected: &(String, String),
        epoch: u64,
    ) -> Option<(Owner, account::DispatchProof)> {
        let proof = self.proof.as_ref()?;
        let owner = self.pinned.as_ref()?;
        self.drain_pin
            .as_mut()?
            .refresh(now, owner, adapter, epoch, expected, proof)
            .then(|| (owner.clone(), proof.clone()))
    }
    fn keep_on_missed_pulse(&self) -> bool {
        self.confirmed.is_some()
            && self.drain_pin.is_some()
            && self
                .proof
                .as_ref()
                .is_some_and(|p| p.draining && p.durable && !p.starts)
    }
    // Called only after a fresh, successful authenticated self-inspection
    // on a still-open adapter. A normal owner pulse is never synthesized.
    pub(super) fn refresh_drain(
        &mut self,
        studio: &Arc<Studio>,
        state: &Connections,
        adapter: Uuid,
        expected: &(String, String),
        epoch: u64,
    ) -> bool {
        if !self.proof.as_ref().is_some_and(|p| p.draining) {
            return false;
        }
        let Some((owner, proof)) = self
            .held_pin(Received::now(), adapter, expected, epoch)
            .filter(|_| studio.requires_durable_dispatch_authorizer() && studio.session_ready())
        else {
            self.drain_pin = None;
            self.revoke(studio);
            return false;
        };
        self.confirm(studio, state, adapter, expected, epoch, owner, proof)
    }
    pub(super) fn pulse(
        &mut self,
        studio: &Arc<Studio>,
        state: &Connections,
        adapter: Uuid,
        expected: &(String, String),
        epoch: u64,
        line: &str,
    ) -> bool {
        self.phone_queue_idle = false;
        if !studio.requires_dispatch_authorizer() {
            return true;
        }
        // A rejected heartbeat during a hold must immediately fence starts.
        // It cannot refresh a held lease. Only /studio self-inspect can.
        if line == "MAGS_TASK_OWNER null" {
            self.expire(studio);
            if !self.keep_on_missed_pulse() {
                self.revoke(studio);
            }
            return true;
        }
        let Some((owner, probe_delivery)) = line
            .strip_prefix("MAGS_TASK_OWNER ")
            .and_then(Owner::pulse)
        else {
            self.drain_pin = None;
            self.revoke(studio);
            return line != "MAGS_TASK_OWNER_CHANGED";
        };
        if self.pinned.as_ref().is_some_and(|old| old != &owner) {
            self.drain_pin = None;
            self.revoke(studio);
            return false;
        }
        let Some(proof) = self.proof.clone() else {
            return true;
        };
        if proof.scope != owner.scope
            || proof.durable != studio.requires_durable_dispatch_authorizer()
        {
            self.revoke(studio);
            return false;
        }
        self.expire(studio);
        if proof.draining {
            // A late pulse cannot establish, refresh or upgrade a held writer.
            return true;
        }
        if proof.durable && proof.starts {
            self.drain_pin = Some(DrainPin {
                owner: owner.clone(),
                adapter,
                epoch,
                identity: expected.clone(),
                target: proof.target.clone(),
                seen: Received::now(),
            });
        }
        self.phone_queue_idle = !probe_delivery;
        self.confirm(studio, state, adapter, expected, epoch, owner, proof)
    }
    #[allow(clippy::too_many_arguments)]
    fn confirm(
        &mut self,
        studio: &Arc<Studio>,
        state: &Connections,
        adapter: Uuid,
        expected: &(String, String),
        epoch: u64,
        owner: Owner,
        proof: account::DispatchProof,
    ) -> bool {
        let (id, first) = if let Some((id, at)) = &mut self.confirmed {
            *at = Received::now();
            if !self.registration_retry {
                return true;
            }
            (*id, false)
        } else {
            let id = Uuid::new_v4();
            self.pinned = Some(owner.clone());
            self.confirmed = Some((id, Received::now()));
            (id, true)
        };
        let weak = Arc::downgrade(studio);
        let connections = Arc::downgrade(state);
        let identity = expected.clone();
        let verified = proof.clone();
        let writer = owner.clone();
        // The two transports share the exact same owner and epoch check.
        // Registration never accepts a settlement-only or legacy proof.
        let live = Arc::new(move |started: Received, intent: Option<&DispatchIntent>| {
            let (Some(studio), Some(state)) = (weak.upgrade(), connections.upgrade()) else {
                return false;
            };
            let root = &studio.paths.root;
            let durable = studio.requires_durable_dispatch_authorizer();
            let permitted = match intent {
                Some(task) => allowed(verified.durable, verified.starts, durable, task),
                None => {
                    durable
                        && verified.durable
                        && verified.starts
                        && !verified.draining
                        && verified.registration.is_some()
                }
            };
            if !permitted
                || epoch != account::epoch()
                || studio.draining()
                || !studio.session_ready()
                || !studio.requires_dispatch_authorizer()
                || studio_core::config::account_migration_held(root)
                || account::binding(root).as_ref() != Some(&identity)
            {
                return false;
            }
            let Ok(map) = state.lock() else {
                return false;
            };
            let now = Received::now();
            started.valid(now, GRANT)
                && map.get(root).is_some_and(|v| {
                    v.owns_adapter(adapter, epoch, &identity)
                        && v.last_tick
                            .is_some_and(|t| !crate::worker::needs_recheck(t, now.1))
                        && v.admission.proof.as_ref() == Some(&verified)
                        && v.admission.pinned.as_ref() == Some(&writer)
                        && v.admission
                            .confirmed
                            .is_some_and(|(active, at)| active == id && at.valid(now, PULSE))
                })
        });
        if first {
            let settlement_only = proof.durable && !proof.starts;
            let live = live.clone();
            let project = expected.1.clone();
            let owner = owner.clone();
            let proof = proof.clone();
            let callback: Arc<DispatchAuthorizer> = Arc::new(move |intent| {
                let started = Received::now();
                let live = live.clone();
                let project = project.clone();
                let owner = owner.clone();
                let proof = proof.clone();
                Box::pin(async move {
                    tokio::task::spawn_blocking(move || {
                        let current = || live(started, Some(&intent));
                        admit(&project, &owner, &intent, current, |path, body| {
                            account::admit_task(&proof, path, body, current)
                        })
                    })
                    .await
                    .unwrap_or(Err(DispatchError::Unavailable))
                })
            });
            if settlement_only {
                studio.set_settlement_authorizer(callback);
            } else {
                studio.set_dispatch_authorizer(Some(callback));
            }
        }
        if self.phone_poll.is_none() && proof.durable && proof.starts && !proof.draining && proof.registration.is_some() {
            let live = live.clone();
            self.phone_poll = Some(phone::poller(studio, expected, owner.clone(), proof.clone(), move |started| {
                live(started, None)
            }));
        }
        // Installation failure must not strand independent private v2 jobs.
        // Retry only the local callback installation on the next good pulse.
        self.registration_retry = proof.durable
            && proof.starts
            && !proof.draining
            && registration::install(studio, expected, owner, proof, move |started| {
                live(started, None)
            })
            .is_err();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use studio_core::engine::{DispatchSettlement, DurableDispatch};

    const PROJECT: &str = "00000000-0000-4000-8000-000000000001";
    #[test]
    fn queue_hint_leaves_the_confirmed_owner_unchanged() {
        let mut message = pulse();
        let (original, probe) = Owner::pulse(&message.to_string()).unwrap();
        assert!(probe);
        for (hint, expected) in [("idle", false), ("pending", true), ("unknown", true)] {
            message["phoneQueue"] = json!(hint);
            let (owner, probe) = Owner::pulse(&message.to_string()).unwrap();
            assert!(owner == original);
            assert_eq!(probe, expected);
        }
        let duplicate = message.to_string().replacen('{', r#"{"phoneQueue":"idle","#, 1);
        assert!(Owner::pulse(&duplicate).is_none());
    }

    #[test]
    fn pending_queue_can_poll_after_an_idle_recovery_tick() {
        let mut proof = account::test_hold_proof(&"e".repeat(40));
        proof.phone_planner_v2 = true;
        let mut admission = Admission {
            proof: Some(proof),
            phone_poll: Some(Arc::new(|_| Box::pin(async { Ok(()) }))),
            phone_queue_idle: true,
            ..Admission::default()
        };
        assert_eq!(admission.phone_poll().map(|(_, probe)| probe), Some(false));
        assert!(admission.phone_poll().is_none());

        admission.phone_queue_idle = false;
        assert_eq!(admission.phone_poll().map(|(_, probe)| probe), Some(true));
        assert!(admission.phone_poll().is_none());

        admission.phone_queue_idle = true;
        admission.phone_polled_at = None;
        admission.proof.as_mut().unwrap().phone_planner_v2 = false;
        assert!(admission.phone_poll().is_none());
    }

    fn pulse() -> Value {
        json!({"scope":"e".repeat(40),"feed":"00000000-0000-4000-8000-000000000012",
            "session":"00000000-0000-4000-8000-0000000000fa","generation":3})
    }
    fn fixture() -> (Owner, DispatchIntent, Value) {
        let owner = Owner::parse(&pulse().to_string()).unwrap();
        let i = DispatchIntent {
            id: "00000000-0000-4000-8000-000000000019".to_owned(),
            idea: "HJB-02".to_owned(),
            task: "contract_v2".to_owned(),
            attempt: 2,
            version: "b".repeat(64),
            stamp: "c".repeat(64),
            durable: None,
        };
        let receipt = json!({"admitted":true,"id":i.id,"idea":i.idea,"task":i.task,
            "session":owner.session,"generation":owner.generation,"attempt":i.attempt,
            "version":i.version,"stamp":i.stamp,"scope":owner.scope,"feed":owner.feed,"ttlMs":15000});
        (owner, i, receipt)
    }

    /// The Node harness calls the real service handler with a synthetic owner
    /// and exports its replies. Build the actual Rust HTTP request, stopping
    /// before send. This path never uses a credential store or a socket.
    #[test]
    fn task_admission_service_wire() {
        service_wire("MAGS_TEST_ADMISSION_WIRE", false);
    }
    #[test]
    fn task_admission_service_wire_v2() {
        service_wire("MAGS_TEST_ADMISSION_WIRE_V2", true);
    }
    fn service_wire(variable: &str, durable: bool) {
        let Some(file) = std::env::var_os(variable) else {
            return;
        };
        let doc: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        let project = doc["project"].as_str().unwrap();
        let owner = Owner::parse(&doc["owner"].to_string()).unwrap();
        assert_eq!(
            owner.scope,
            account::primary_scope(doc["workspace"].as_str().unwrap())
        );
        assert_eq!(doc["method"], "POST");
        assert_eq!(doc["status"], 200);
        assert_eq!(doc["denied"]["status"], 409);
        assert_ne!(doc["request"]["id"], doc["denied"]["request"]["id"]);
        let mut cases = vec![
            (&doc, Ok(())),
            (&doc["denied"], Err(DispatchError::Conflict)),
        ];
        if durable {
            assert_eq!(doc["settlement"]["status"], 200);
            assert_eq!(doc["unstarted"]["status"], 200);
            cases.push((&doc["settlement"], Ok(())));
            cases.push((&doc["unstarted"], Err(DispatchError::NotStarted)));
            assert_eq!(doc["fence"]["status"], 200);
            assert_eq!(doc["fenceDenied"]["status"], 409);
            assert_ne!(doc["fence"]["request"]["id"], doc["request"]["id"]);
            assert_eq!(doc["fenceDenied"]["request"]["id"], doc["request"]["id"]);
            cases.push((&doc["fence"], Err(DispatchError::Fenced)));
            cases.push((&doc["fenceDenied"], Err(DispatchError::Conflict)));
            for (name, status) in [
                ("checkReady", DispatchError::CheckReady),
                ("checkUnseeded", DispatchError::NotEnrolled),
                ("checkRunning", DispatchError::ActiveElsewhere),
            ] {
                assert_eq!(doc[name]["status"], 200);
                assert_eq!(doc[name]["request"]["op"], "check-task-v2");
                cases.push((&doc[name], Err(status)));
            }
            assert_eq!(
                doc["checkRunning"]["request"]["id"],
                doc["fence"]["request"]["id"]
            );
        }
        for (case, expected) in cases {
            let req = &case["request"];
            let intent = DispatchIntent {
                id: req["id"].as_str().unwrap().to_owned(),
                idea: req["idea"].as_str().unwrap().to_owned(),
                task: req["task"].as_str().unwrap().to_owned(),
                attempt: req["attempt"].as_u64().unwrap().try_into().unwrap(),
                version: req["version"].as_str().unwrap().to_owned(),
                stamp: req["stamp"].as_str().unwrap().to_owned(),
                durable: durable.then(|| DurableDispatch {
                    origin: req["origin"].as_str().unwrap().to_owned(),
                    previous: req["previous"].as_str().unwrap().to_owned(),
                    settlement: if matches!(
                        req["op"].as_str(),
                        Some("fence-task-v2" | "check-task-v2")
                    ) {
                        assert!(req.get("outcome").is_none());
                        Some(DispatchSettlement {
                            outcome: if req["op"] == "fence-task-v2" {
                                "fence"
                            } else {
                                "check"
                            }
                            .to_owned(),
                            result: req["result"].as_str().unwrap().to_owned(),
                        })
                    } else {
                        req.get("outcome").map(|outcome| DispatchSettlement {
                            outcome: outcome.as_str().unwrap().to_owned(),
                            result: req["result"].as_str().unwrap().to_owned(),
                        })
                    },
                }),
            };
            let raw = case["reply"].as_str().unwrap();
            let actual = admit(
                project,
                &owner,
                &intent,
                || true,
                |path, body| {
                    assert_eq!(path, doc["path"].as_str().unwrap());
                    let (post, text) =
                        account::build_post(path, "Bearer offline-fixture".into(), body);
                    assert_eq!(
                        post.method_ref().unwrap().as_str(),
                        doc["method"].as_str().unwrap()
                    );
                    assert_eq!(
                        post.uri_ref().unwrap().to_string(),
                        format!("{}/{}", account::API, path)
                    );
                    assert_eq!(&serde_json::from_str::<Value>(&text).unwrap(), req);
                    let status = case["status"].as_u64().unwrap().try_into().unwrap();
                    if status != 200 {
                        return Err(ureq::Error::StatusCode(status).into());
                    }
                    Ok(raw.to_owned())
                },
            );
            assert_eq!(actual, expected);
            if case["status"] == 409 {
                // Even an intermediary replacing the error status with 200
                // cannot turn the error body or a prior success into a grant.
                for reply in [raw, doc["reply"].as_str().unwrap()] {
                    assert_eq!(
                        admit(
                            project,
                            &owner,
                            &intent,
                            || true,
                            |_, _| Ok(reply.to_owned())
                        ),
                        Err(DispatchError::Denied)
                    );
                }
            }
        }
    }

    fn durable_fixture(outcome: Option<&str>) -> (Owner, DispatchIntent, Value) {
        let (owner, mut intent, mut receipt) = fixture();
        let durable = DurableDispatch {
            origin: "a".repeat(64),
            previous: "00000000-0000-4000-8000-000000000010".into(),
            settlement: outcome.map(|name| DispatchSettlement {
                outcome: name.into(),
                result: "d".repeat(64),
            }),
        };
        receipt["origin"] = json!(durable.origin);
        receipt["previous"] = json!(durable.previous);
        if let Some(value) = &durable.settlement {
            let row = receipt.as_object_mut().unwrap();
            row.remove("admitted");
            row.remove("ttlMs");
            if value.outcome == "fence" {
                receipt["fenced"] = json!(true);
                receipt["advanced"] = json!(false);
            } else if value.outcome == "check" {
                receipt["checked"] = json!(true);
                receipt["availability"] = json!("ready");
            } else {
                receipt["settled"] = json!(true);
                receipt["outcome"] = json!(value.outcome);
            }
            receipt["result"] = json!(value.result);
        }
        intent.durable = Some(durable);
        (owner, intent, receipt)
    }

    #[test]
    fn task_admission_v2_binds_every_field_and_separates_settlement_from_launch() {
        for outcome in [
            None,
            Some("done"),
            Some("cancelled"),
            Some("repair-needed"),
            Some("retryable"),
            Some("unstarted"),
            Some("fence"),
            Some("check"),
        ] {
            let (owner, intent, expected) = durable_fixture(outcome);
            let submit = |wire: String| {
                admit(
                    PROJECT,
                    &owner,
                    &intent,
                    || true,
                    |_, body| {
                        let op = match outcome {
                            Some("fence") => "fence-task-v2",
                            Some("check") => "check-task-v2",
                            Some(_) => "settle-task-v2",
                            None => "start-task-v2",
                        };
                        let mut sent = json!({"op":op,
                    "id":intent.id,"session":owner.session,"generation":owner.generation,
                    "idea":intent.idea,"task":intent.task,"attempt":intent.attempt,"version":intent.version,
                    "stamp":intent.stamp,"origin":"a".repeat(64),"previous":"00000000-0000-4000-8000-000000000010"});
                        if let Some(done) = outcome {
                            if !matches!(done, "fence" | "check") {
                                sent["outcome"] = json!(done);
                            }
                            sent["result"] = json!("d".repeat(64));
                        }
                        assert_eq!(body, sent);
                        Ok(wire)
                    },
                )
            };
            let success = match outcome {
                Some("fence") => Err(DispatchError::Fenced),
                Some("check") => Err(DispatchError::CheckReady),
                _ => Ok(()),
            };
            assert_eq!(submit(expected.to_string()), success);
            for key in expected.as_object().unwrap().keys() {
                let mut receipt = expected.clone();
                receipt.as_object_mut().unwrap().remove(key);
                assert_eq!(submit(receipt.to_string()), Err(DispatchError::Denied));
                receipt[key] = json!("other");
                assert_eq!(submit(receipt.to_string()), Err(DispatchError::Denied));
            }
            for value in [json!(null), json!(true), json!("false"), json!(0)] {
                let mut receipt = expected.clone();
                receipt["advanced"] = value;
                assert_eq!(submit(receipt.to_string()), Err(DispatchError::Denied));
            }
            let mut fenced = expected.clone();
            fenced["advanced"] = json!(false);
            let error = match outcome {
                Some("unstarted") => DispatchError::NotStarted,
                Some("fence") => DispatchError::Fenced,
                _ => DispatchError::Denied,
            };
            assert_eq!(submit(fenced.to_string()), Err(error));
            for raw in [
                fenced.to_string().replacen('{', r#"{"advanced":false,"#, 1),
                expected.to_string().replacen('{', r#"{"previous":"","#, 1),
                format!("{}{{}}", expected),
                fixture().2.to_string(),
            ] {
                assert_eq!(submit(raw), Err(DispatchError::Denied));
            }
            assert_eq!(
                admit(
                    PROJECT,
                    &owner,
                    &intent,
                    || true,
                    |_, _| Err(ureq::Error::StatusCode(409).into())
                ),
                Err(DispatchError::Conflict)
            );
        }
    }

    #[test]
    fn task_admission_checks_are_observations_only_and_never_allowed_during_drain() {
        let (owner, intent, expected) = durable_fixture(Some("check"));
        let submit = |i: &DispatchIntent, ack: &Value| {
            admit(PROJECT, &owner, i, || true, |_, _| Ok(ack.to_string()))
        };
        assert!(allowed(true, true, true, &intent));
        for (durable, starts, required) in [
            (true, false, true),
            (true, true, false),
            (false, true, true),
            (false, true, false),
        ] {
            assert!(!allowed(durable, starts, required, &intent));
        }
        for (status, signal) in [
            ("ready", DispatchError::CheckReady),
            ("unseeded", DispatchError::NotEnrolled),
            ("running", DispatchError::ActiveElsewhere),
            ("done", DispatchError::AlreadyComplete),
            ("cancelled", DispatchError::AlreadyCancelled),
            ("repair-needed", DispatchError::RepairNeeded),
            ("quarantined", DispatchError::Quarantined),
            ("history", DispatchError::HistoryRequired),
        ] {
            let mut ack = expected.clone();
            ack["availability"] = json!(status);
            assert_eq!(submit(&intent, &ack), Err(signal));
            for other in [
                None,
                Some("done"),
                Some("retryable"),
                Some("unstarted"),
                Some("cancelled"),
                Some("fence"),
            ] {
                let (_, request, other_ack) = durable_fixture(other);
                assert_eq!(submit(&intent, &other_ack), Err(DispatchError::Denied));
                assert_eq!(submit(&request, &ack), Err(DispatchError::Denied));
            }
        }
        for invalid in [
            json!(true),
            json!(1),
            json!(""),
            json!("Ready"),
            json!("failed"),
            json!("ready "),
            json!(["running"]),
            json!(null),
        ] {
            let mut ack = expected.clone();
            ack["availability"] = invalid;
            assert_eq!(submit(&intent, &ack), Err(DispatchError::Denied));
        }
        for (key, value) in [
            ("advanced", json!(false)),
            ("settled", json!(true)),
            ("fenced", json!(true)),
            ("admitted", json!(true)),
            ("outcome", json!("check")),
            ("result", json!("0".repeat(64))),
            ("checked", json!(false)),
        ] {
            let mut ack = expected.clone();
            ack[key] = value;
            assert_eq!(submit(&intent, &ack), Err(DispatchError::Denied));
        }
        for invalid in [
            String::new(),
            "b".repeat(63),
            "A".repeat(64),
            "g".repeat(64),
            "b".repeat(65),
        ] {
            let mut bad = intent.clone();
            bad.durable
                .as_mut()
                .unwrap()
                .settlement
                .as_mut()
                .unwrap()
                .result = invalid;
            assert_eq!(
                admit(
                    PROJECT,
                    &owner,
                    &bad,
                    || true,
                    |_, _| panic!("invalid check sent")
                ),
                Err(DispatchError::Denied)
            );
        }
        assert_eq!(
            admit(
                PROJECT,
                &owner,
                &intent,
                || true,
                |_, _| Ok(expected
                    .to_string()
                    .replacen('{', r#"{"availability":"ready","#, 1))
            ),
            Err(DispatchError::Denied)
        );
        let held = Cell::new(false);
        assert_eq!(
            admit(
                PROJECT,
                &owner,
                &intent,
                || allowed(true, !held.get(), true, &intent),
                |_, _| {
                    held.set(true);
                    Ok(expected.to_string())
                }
            ),
            Err(DispatchError::Unavailable)
        );
        assert_eq!(
            admit(
                PROJECT,
                &owner,
                &intent,
                || allowed(true, false, true, &intent),
                |_, _| panic!("check sent during handoff")
            ),
            Err(DispatchError::Unavailable)
        );
    }

    #[test]
    fn task_admission_fence_proves_only_a_never_won_nonce() {
        let (owner, intent, receipt) = durable_fixture(Some("fence"));
        let check = |i: &DispatchIntent, ack: &Value| {
            admit(PROJECT, &owner, i, || true, |_, _| Ok(ack.to_string()))
        };
        assert!(allowed(true, false, true, &intent));
        assert!(!allowed(false, true, false, &intent));
        assert_eq!(check(&intent, &receipt), Err(DispatchError::Fenced));
        // The same task, nonce, result and owner cannot cross proof types.
        for other in [
            None,
            Some("done"),
            Some("retryable"),
            Some("cancelled"),
            Some("unstarted"),
        ] {
            let (_, request, mut ack) = durable_fixture(other);
            assert_eq!(check(&request, &receipt), Err(DispatchError::Denied));
            assert_eq!(check(&intent, &ack), Err(DispatchError::Denied));
            if other == Some("unstarted") {
                ack["advanced"] = json!(false);
                assert_eq!(check(&request, &ack), Err(DispatchError::NotStarted));
                assert_eq!(check(&intent, &ack), Err(DispatchError::Denied));
            }
        }
        for (key, value) in [
            ("admitted", json!(true)),
            ("ttlMs", json!(15000)),
            ("outcome", json!("fence")),
            ("settled", json!(true)),
            ("fenced", json!(false)),
            ("advanced", json!(true)),
            ("result", json!("e".repeat(64))),
            ("id", json!(Uuid::new_v4().to_string())),
        ] {
            let mut other = receipt.clone();
            other[key] = value;
            assert_eq!(check(&intent, &other), Err(DispatchError::Denied));
        }
        for invalid in [
            String::new(),
            "a".repeat(63),
            "A".repeat(64),
            "g".repeat(64),
            "a".repeat(65),
        ] {
            let mut bad = intent.clone();
            bad.durable
                .as_mut()
                .unwrap()
                .settlement
                .as_mut()
                .unwrap()
                .result = invalid;
            assert_eq!(
                admit(
                    PROJECT,
                    &owner,
                    &bad,
                    || true,
                    |_, _| panic!("invalid fence sent")
                ),
                Err(DispatchError::Denied)
            );
        }
        let current = Cell::new(true);
        assert_eq!(
            admit(
                PROJECT,
                &owner,
                &intent,
                || current.get(),
                |_, _| {
                    current.set(false);
                    Ok(receipt.to_string())
                }
            ),
            Err(DispatchError::Unavailable)
        );
        let mut first = intent.clone();
        first.durable.as_mut().unwrap().previous.clear();
        let mut ack = receipt.clone();
        ack["previous"] = json!("");
        assert_eq!(check(&first, &ack), Err(DispatchError::Fenced));
    }

    #[test]
    fn task_admission_v2_no_downgrade_and_only_settlements_during_hold() {
        let (_, v1, _) = fixture();
        let (owner, mut start, mut reply) = durable_fixture(None);
        let (_, settle, _) = durable_fixture(Some("done"));
        assert!(allowed(false, true, false, &v1));
        assert!(!allowed(false, true, true, &v1));
        assert!(!allowed(true, true, true, &v1));
        assert!(!allowed(true, true, false, &start));
        assert!(!allowed(true, false, true, &start));
        assert!(allowed(true, true, true, &start));
        assert!(allowed(true, false, true, &settle));
        start.durable.as_mut().unwrap().previous.clear();
        reply["previous"] = json!("");
        assert_eq!(
            admit(
                PROJECT,
                &owner,
                &start,
                || true,
                |_, body| {
                    assert_eq!(body["previous"], "");
                    Ok(reply.to_string())
                }
            ),
            Ok(())
        );
        let mut renewed = owner.clone();
        renewed.generation += 1;
        let (_, _, ack) = durable_fixture(Some("done"));
        assert_eq!(
            admit(
                PROJECT,
                &renewed,
                &settle,
                || true,
                |_, _| Ok(ack.to_string())
            ),
            Err(DispatchError::Denied)
        );
        let mut invalid = settle.clone();
        for (field, bad) in [
            ("previous", start.id.clone()),
            ("previous", "invalid".into()),
            ("origin", "e".repeat(63)),
            ("outcome", "started".into()),
            ("result", "F".repeat(64)),
        ] {
            let proof = invalid.durable.as_mut().unwrap();
            match field {
                "previous" => proof.previous = bad,
                "origin" => proof.origin = bad,
                "outcome" => proof.settlement.as_mut().unwrap().outcome = bad,
                _ => proof.settlement.as_mut().unwrap().result = bad,
            }
            assert_eq!(
                admit(
                    PROJECT,
                    &owner,
                    &invalid,
                    || true,
                    |_, _| panic!("invalid request")
                ),
                Err(DispatchError::Denied)
            );
            invalid = settle.clone();
        }
    }

    #[test]
    fn task_admission_held_writer_survives_missed_heartbeat_only_with_fresh_self_inspect() {
        let now = Received::now();
        let later = |s| {
            Received(
                now.0 + Duration::from_secs(s),
                now.1 + Duration::from_secs(s),
            )
        };
        let owner = Owner::parse(&pulse().to_string()).unwrap();
        let held = account::test_hold_proof(&owner.scope);
        let adapter = Uuid::new_v4();
        let identity = ("account".to_owned(), PROJECT.to_owned());
        let pin = DrainPin {
            owner: owner.clone(),
            adapter,
            epoch: 3,
            identity: identity.clone(),
            target: held.target.clone(),
            seen: now,
        };
        let live = Admission {
            pinned: Some(owner.clone()),
            proof: Some(held.clone()),
            drain_pin: Some(pin),
            confirmed: Some((Uuid::new_v4(), now)),
            ..Admission::default()
        };
        // Hold arrives first, then a failed heartbeat. The failure itself
        // cannot refresh the hold or convert it into launch permission.
        let mut a = live.clone();
        assert!(a.keep_on_missed_pulse());
        assert!(!a.needs_drain_recovery());
        assert!(a.held_pin(later(60), adapter, &identity, 3).is_none());
        // A failed heartbeat arrives before the held inspection: the prior
        // callback is revoked. The original in-memory pin is still required.
        let mut a = live.clone();
        a.proof.as_mut().unwrap().draining = false;
        a.proof.as_mut().unwrap().starts = true;
        assert!(!a.keep_on_missed_pulse());
        a.confirmed = None;
        assert!(a.held_pin(later(1), adapter, &identity, 3).is_none());
        a.proof = Some(held.clone());
        for sec in [12, 24, 36, 48, 60, 72, 84, 96, 108, 120] {
            let (same, proof) = a.held_pin(later(sec), adapter, &identity, 3).unwrap();
            assert!(same == owner && proof.draining && !proof.starts);
            let (_, start, _) = durable_fixture(None);
            let (_, settle, _) = durable_fixture(Some("done"));
            assert!(!allowed(proof.durable, proof.starts, true, &start));
            assert!(allowed(proof.durable, proof.starts, true, &settle));
        }
        assert!(a.held_pin(later(180), adapter, &identity, 3).is_none());
        let mut cold = Admission {
            proof: Some(held.clone()),
            ..Admission::default()
        };
        assert!(cold.held_pin(later(1), adapter, &identity, 3).is_none());
        assert!(cold.needs_drain_recovery());
        let mut cold = live.clone();
        cold.drain_pin = None;
        assert!(cold.held_pin(later(1), adapter, &identity, 3).is_none());

        for change in 0..13 {
            let mut a = live.clone();
            let mut account = identity.clone();
            let mut process = adapter;
            let mut epoch = 3;
            let mut tick = later(1);
            let proof = a.proof.as_mut().unwrap();
            let owner = a.pinned.as_mut().unwrap();
            match change {
                0 => owner.feed = Uuid::new_v4().to_string(),
                1 => owner.session = Uuid::new_v4().to_string(),
                2 => owner.generation += 1,
                3 => owner.scope = "a".repeat(40),
                4 => proof.target = Uuid::new_v4().to_string(),
                5 => proof.scope = "b".repeat(40),
                6 => proof.starts = true,
                7 => proof.durable = false,
                8 => process = Uuid::new_v4(),
                9 => account.0 = "other".into(),
                10 => account.1 = "other".into(),
                11 => epoch += 1,
                _ => tick = Received(now.0 + Duration::from_secs(20), now.1),
            }
            assert!(
                a.held_pin(tick, process, &account, epoch).is_none(),
                "change {change}"
            );
        }
    }

    #[test]
    fn ownership_pulse_is_strict_and_bound_to_safe_identifiers() {
        for (k, v) in [
            ("generation", json!(0)),
            ("generation", json!(MAX_GENERATION + 1)),
            ("generation", json!("3")),
            ("feed", json!("../tasks")),
            ("session", json!("00000000-0000-4000-8000-0000000000FA")),
            ("scope", json!("a".repeat(41))),
            ("scope", json!("A".repeat(40))),
            ("x", json!(true)),
        ] {
            let mut raw = pulse();
            raw[k] = v;
            assert!(Owner::parse(&raw.to_string()).is_none(), "{k}");
        }
        for raw in ["null", "{}", "", &" ".repeat(385)] {
            assert!(Owner::parse(raw).is_none());
        }
    }

    #[test]
    fn exact_admission_route_body_and_receipt() {
        let (owner, i, receipt) = fixture();
        assert_eq!(
            admit(
                PROJECT,
                &owner,
                &i,
                || true,
                |path, body| {
                    assert_eq!(
                        path,
                        format!(
                            "v1/projects/{PROJECT}/desktop-requests/{}/{}",
                            owner.scope, owner.feed
                        )
                    );
                    assert_eq!(
                        body,
                        json!({"op":"admit-task","id":i.id,"session":owner.session,
                "generation":3,"idea":"HJB-02","task":"contract_v2","attempt":2,
                "version":"b".repeat(64),"stamp":"c".repeat(64)})
                    );
                    Ok(receipt.to_string())
                }
            ),
            Ok(())
        );
        let deny = |raw: String| {
            assert_eq!(
                admit(PROJECT, &owner, &i, || true, |_, _| Ok(raw)),
                Err(DispatchError::Denied)
            )
        };
        for (key, value) in receipt.as_object().unwrap() {
            let mut missing = receipt.clone();
            missing.as_object_mut().unwrap().remove(key);
            deny(missing.to_string());
            let mut wrong = receipt.clone();
            wrong[key] = match value {
                Value::Bool(_) => json!(false),
                Value::Number(n) => json!(n.as_u64().unwrap() + 1),
                _ => json!("other"),
            };
            deny(wrong.to_string());
        }
        let mut extra = receipt.clone();
        extra["grant"] = json!("unexpected");
        deny(extra.to_string());
        deny(receipt.to_string().replacen('{', r#"{"admitted":true,"#, 1));
        deny(receipt.to_string().replacen("15000", r#""15000""#, 1));
        deny(format!("{}{}", receipt, " ".repeat(2048)));
    }

    #[test]
    fn lost_denied_or_superseded_admission_cannot_start_or_resend() {
        let (owner, i, receipt) = fixture();
        let current = Cell::new(true);
        assert_eq!(
            admit(
                PROJECT,
                &owner,
                &i,
                || current.get(),
                |_, _| {
                    current.set(false);
                    Ok(receipt.to_string())
                }
            ),
            Err(DispatchError::Unavailable)
        );
        assert_eq!(
            admit(
                PROJECT,
                &owner,
                &i,
                || current.get(),
                |_, _| panic!("revoked")
            ),
            Err(DispatchError::Unavailable)
        );
        for (code, why) in [
            (409, DispatchError::Conflict),
            (403, DispatchError::Denied),
            (401, DispatchError::Denied),
            (503, DispatchError::Unavailable),
        ] {
            assert_eq!(
                admit(
                    PROJECT,
                    &owner,
                    &i,
                    || true,
                    |_, _| Err(ureq::Error::StatusCode(code).into())
                ),
                Err(why)
            );
        }
        let calls = Cell::new(0);
        assert_eq!(
            admit(
                PROJECT,
                &owner,
                &i,
                || true,
                |_, _| {
                    calls.set(calls.get() + 1);
                    anyhow::bail!("lost response")
                }
            ),
            Err(DispatchError::Unavailable)
        );
        assert_eq!(calls.get(), 1);
        for bad in [
            DispatchIntent {
                task: "a/b".into(),
                ..i.clone()
            },
            DispatchIntent {
                idea: "a".repeat(129),
                ..i.clone()
            },
            DispatchIntent {
                version: "b".repeat(63),
                ..i.clone()
            },
            DispatchIntent {
                stamp: "B".repeat(64),
                ..i.clone()
            },
            DispatchIntent {
                id: "".into(),
                ..i.clone()
            },
        ] {
            assert_eq!(
                admit(PROJECT, &owner, &bad, || true, |_, _| panic!("malformed")),
                Err(DispatchError::Denied)
            );
        }
    }

    #[test]
    fn clock_discontinuity_or_exact_deadline_requires_fresh_ownership() {
        let t = Received::now();
        for limit in [GRANT, PULSE] {
            let safe = limit - Duration::from_millis(1);
            assert!(t.valid(Received(t.0 + safe, t.1 + safe), limit));
            assert!(!t.valid(Received(t.0 + limit, t.1 + limit), limit));
            assert!(!t.valid(Received(t.0, t.1 + Duration::from_secs(2)), limit));
            assert!(!t.valid(Received(t.0, t.1 - Duration::from_millis(1)), limit));
        }
    }
}
