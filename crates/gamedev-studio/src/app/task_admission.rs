//! A service opt-in and a confirmed Companion writer are independent gates.
//! Only the exact worker claim can consume a successful admission response.
use super::{account, Connections};
use serde::Deserialize;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};
use studio_core::engine::{DispatchAuthorizer, DispatchError, DispatchIntent, Studio};
use uuid::Uuid;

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
    fn parse(raw: &str) -> Option<Self> {
        if raw.len() > 384 {
            return None;
        }
        let value: Self = serde_json::from_str(raw).ok()?;
        (hex(&value.scope, 40)
            && uuid(&value.feed)
            && uuid(&value.session)
            && (1..=MAX_GENERATION).contains(&value.generation))
        .then_some(value)
    }
}

// Decode directly from the HTTP body. Unknown and duplicate keys, missing
// fields, coerced integer strings and alternative TTLs are not grants.
#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct Receipt {
    admitted: bool,
    id: String,
    session: String,
    generation: u64,
    idea: String,
    task: String,
    attempt: u32,
    version: String,
    stamp: String,
    feed: String,
    scope: String,
    ttl_ms: u64,
}
impl Receipt {
    fn matches(&self, owner: &Owner, intent: &DispatchIntent) -> bool {
        self.admitted
            && self.ttl_ms == 15_000
            && self.id == intent.id
            && self.scope == owner.scope
            && self.feed == owner.feed
            && self.session == owner.session
            && self.generation == owner.generation
            && self.idea == intent.idea
            && self.task == intent.task
            && self.attempt == intent.attempt
            && self.version == intent.version
            && self.stamp == intent.stamp
    }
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
    let body = json!({"op":"admit-task","id":intent.id,"session":owner.session,"generation":owner.generation,
        "idea":intent.idea,"task":intent.task,"attempt":intent.attempt,"version":intent.version,"stamp":intent.stamp});
    if !current() {
        return Err(DispatchError::Unavailable);
    }
    let raw = send(&path, body).map_err(|e| match e.downcast_ref::<ureq::Error>() {
        Some(ureq::Error::StatusCode(409)) => DispatchError::Conflict,
        Some(ureq::Error::StatusCode(400 | 401 | 403 | 404)) => DispatchError::Denied,
        _ => DispatchError::Unavailable,
    })?;
    if raw.len() > 2048
        || !serde_json::from_str::<Receipt>(&raw).is_ok_and(|r| r.matches(owner, intent))
    {
        return Err(DispatchError::Denied);
    }
    if !current() {
        return Err(DispatchError::Unavailable);
    }
    Ok(())
}

#[derive(Default, Clone)]
pub(super) struct Admission {
    proof: Option<account::DispatchProof>,
    // Remains pinned across a transient loss. A new generation needs a new adapter.
    pinned: Option<Owner>,
    confirmed: Option<(Uuid, Received)>,
}
impl Admission {
    fn revoke(&mut self, studio: &Studio) {
        if self.confirmed.take().is_some() {
            studio.set_dispatch_authorizer(None);
        }
    }
    pub(super) fn observed(&mut self, studio: &Studio, proof: Option<account::DispatchProof>) {
        if self.proof != proof {
            self.revoke(studio);
            self.proof = proof;
        }
    }
    pub(super) fn ended(&mut self, studio: &Studio) {
        self.revoke(studio);
        self.pinned = None;
    }
    pub(super) fn expire(&mut self, studio: &Studio) {
        if self
            .confirmed
            .is_some_and(|(_, at)| !at.valid(Received::now(), PULSE))
        {
            self.revoke(studio);
        }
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
        if !studio.requires_dispatch_authorizer() {
            return true;
        }
        let Some(owner) = line.strip_prefix("MAGS_TASK_OWNER ").and_then(Owner::parse) else {
            self.revoke(studio);
            return line != "MAGS_TASK_OWNER_CHANGED";
        };
        if self.pinned.as_ref().is_some_and(|old| old != &owner) {
            self.revoke(studio);
            return false;
        }
        let Some(proof) = self.proof.clone() else {
            return true;
        };
        if proof.scope != owner.scope {
            self.revoke(studio);
            return false;
        }
        self.expire(studio);
        if let Some((_, at)) = &mut self.confirmed {
            *at = Received::now();
            return true;
        }
        let id = Uuid::new_v4();
        self.pinned = Some(owner.clone());
        self.confirmed = Some((id, Received::now()));
        let weak = Arc::downgrade(studio);
        let connections = Arc::downgrade(state);
        let expected = expected.clone();
        let callback: Arc<DispatchAuthorizer> = Arc::new(move |intent| {
            let started = Received::now();
            let weak = weak.clone();
            let connections = connections.clone();
            let expected = expected.clone();
            let owner = owner.clone();
            let proof = proof.clone();
            Box::pin(async move {
                tokio::task::spawn_blocking(move || {
                    let current = || {
                        let (Some(studio), Some(state)) = (weak.upgrade(), connections.upgrade())
                        else {
                            return false;
                        };
                        let root = &studio.paths.root;
                        if epoch != account::epoch()
                            || studio.draining()
                            || !studio.session_ready()
                            || !studio.requires_dispatch_authorizer()
                            || studio_core::config::account_migration_held(root)
                            || account::binding(root).as_ref() != Some(&expected)
                        {
                            return false;
                        }
                        let Ok(map) = state.lock() else { return false };
                        let now = Received::now();
                        started.valid(now, GRANT)
                            && map.get(root).is_some_and(|v| {
                                v.owns_adapter(adapter, epoch, &expected)
                                    && v.last_tick
                                        .is_some_and(|t| !crate::worker::needs_recheck(t, now.1))
                                    && v.admission.proof.as_ref() == Some(&proof)
                                    && v.admission.confirmed.is_some_and(|(active, at)| {
                                        active == id && at.valid(now, PULSE)
                                    })
                            })
                    };
                    admit(&expected.1, &owner, &intent, current, |path, body| {
                        account::admit_task(&proof, path, body, current)
                    })
                })
                .await
                .unwrap_or(Err(DispatchError::Unavailable))
            })
        });
        studio.set_dispatch_authorizer(Some(callback));
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    const PROJECT: &str = "00000000-0000-4000-8000-000000000001";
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
        };
        let receipt = json!({"admitted":true,"id":i.id,"idea":i.idea,"task":i.task,
            "session":owner.session,"generation":owner.generation,"attempt":i.attempt,
            "version":i.version,"stamp":i.stamp,"scope":owner.scope,"feed":owner.feed,"ttlMs":15000});
        (owner, i, receipt)
    }

    /// The Node harness calls the real service handler with a synthetic owner
    /// and exports both replies. Build the actual Rust HTTP request, stopping
    /// before send. This path never uses a credential store or a socket.
    #[test]
    fn task_admission_service_wire() {
        let Some(file) = std::env::var_os("MAGS_TEST_ADMISSION_WIRE") else {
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
        for (case, expected) in [
            (&doc, Ok(())),
            (&doc["denied"], Err(DispatchError::Conflict)),
        ] {
            let req = &case["request"];
            let intent = DispatchIntent {
                id: req["id"].as_str().unwrap().to_owned(),
                idea: req["idea"].as_str().unwrap().to_owned(),
                task: req["task"].as_str().unwrap().to_owned(),
                attempt: req["attempt"].as_u64().unwrap().try_into().unwrap(),
                version: req["version"].as_str().unwrap().to_owned(),
                stamp: req["stamp"].as_str().unwrap().to_owned(),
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
            if expected.is_err() {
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
