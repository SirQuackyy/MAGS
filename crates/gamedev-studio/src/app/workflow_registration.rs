//! One approved immutable workflow. This transport never starts a worker,
//! allocates a replacement birth, or supplies a task admission receipt.
use super::{
    DispatchError, MAX_GENERATION, Owner, Received, Studio,
    account::{self, DispatchProof, RegistrationProof},
    bounded_reply, hex, name, reply, uuid,
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::sync::Arc;
use studio_core::engine::{ReviewRepairAdoption, ReviewRepairAdopter, WorkflowRegistrar, WorkflowRegistration};

// No subscription or current policy is inferred from a session loss. On a
// successful active inspection, remove unknown or superseded intake authority
// immediately, even if the private adapter never delivers another heartbeat.
// The next real matching pulse is the only way to install a new policy.
#[derive(Default, Clone, PartialEq, Eq)]
pub(super) enum Cache {
    #[default]
    Unknown,
    Verified(Option<RegistrationProof>),
}
impl Cache {
    pub(super) fn observe(
        &mut self,
        proof: Option<&DispatchProof>,
        withdraw: impl FnOnce() -> anyhow::Result<()>,
    ) {
        let Some(proof) = proof.filter(|p| p.durable && p.starts && !p.draining) else {
            return;
        };
        let next = Self::Verified(proof.registration.clone());
        if *self != next && withdraw().is_ok() {
            *self = next;
        }
    }
}

pub(super) fn install(
    studio: &Studio,
    identity: &(String, String),
    owner: Owner,
    proof: DispatchProof,
    live: impl Fn(Received) -> bool + Send + Sync + 'static,
) -> anyhow::Result<()> {
    let Some(registration) = proof.registration.clone().filter(|r| {
        r.account == identity.0
            && r.project == identity.1
            && proof.scope == owner.scope
            && proof.durable
            && proof.starts
            && !proof.draining
    }) else {
        // This is a verified active inspection with no usable registration
        // authority. A transient disconnect instead clears the task callback
        // and preserves any cached delegation in the core.
        return studio.set_workflow_registrar(None, None);
    };
    let policy = registration.policy.clone();
    let live = Arc::new(live);
    let repair_live = live.clone();
    let repair_owner = owner.clone();
    let repair_proof = proof.clone();
    let project = registration.project.clone();
    let adopter: Arc<ReviewRepairAdopter> = Arc::new(move |request| {
        let started = Received::now();
        let live = repair_live.clone();
        let owner = repair_owner.clone();
        let proof = repair_proof.clone();
        let project = project.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let current = || live(started);
                adopt_repair(&project, &owner, &request, current, |path, body| {
                    account::admit_task(&proof, path, body, current)
                })
            }).await.unwrap_or(Err(DispatchError::Unavailable))
        })
    });
    studio.set_review_repair_adopter(adopter);
    let callback: Arc<WorkflowRegistrar> = Arc::new(move |request| {
        let started = Received::now();
        let live = live.clone();
        let owner = owner.clone();
        let proof = proof.clone();
        let registration = registration.clone();
        Box::pin(async move {
            tokio::task::spawn_blocking(move || {
                let current = || live(started);
                register(&registration, &owner, &request, current, |path, body| {
                    account::admit_task(&proof, path, body, current)
                })
            })
            .await
            .unwrap_or(Err(DispatchError::Unavailable))
        })
    });
    // Even a withdrawn or exhausted policy allows a matching historical
    // receipt to be read. The service must reject every new allocation.
    studio.set_workflow_registrar(policy, Some(callback))
}

fn manifest(project: &RegistrationProof, r: &WorkflowRegistration) -> String {
    let material = r.canonical_payload(&project.account, &project.project);
    Sha256::digest(material.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>()
}

fn request(
    project: &RegistrationProof,
    owner: &Owner,
    r: &WorkflowRegistration,
) -> Option<(Value, Value)> {
    if !uuid(&project.account)
        || !uuid(&project.project)
        || !uuid(&owner.feed)
        || !uuid(&owner.session)
        || !(1..=MAX_GENERATION).contains(&owner.generation)
        || !hex(&r.scope, 40)
        || r.scope != owner.scope
        || r.binding != project.binding
        || ![&r.binding, &r.policy, &r.blueprint, &r.inputs, &r.manifest]
            .iter()
            .all(|v| hex(v, 64))
        || !hex(&r.birth, 32)
        || !(1..=MAX_GENERATION as i64).contains(&r.seq)
        || !(1..=MAX_GENERATION as i64).contains(&r.created_ms)
        || r.idea != format!("idea-{:04}-n{}", r.seq, r.birth)
        || !match (r.source.as_str(), r.approval.as_str(), &r.phone) {
            ("phone", "reviewed", Some(phone)) => {
                uuid(&phone.ticket)
                    && phone.ticket.replace('-', "") == r.birth
                    && hex(&phone.seal, 64)
            }
            ("desktop", "reviewed", None)
            | ("quick", "quick", None)
            | ("backlog" | "gdd", "quick" | "reviewed", None) => true,
            _ => false,
        }
        || r.tasks.len() > 48 * 129 - 1
    {
        return None;
    }
    let tasks: Vec<_> = r.tasks.split(',').collect();
    if !(1..=48).contains(&tasks.len())
        || (r.approval == "quick" && tasks.len() != 1)
        || !tasks.iter().all(|t| name(t))
        || !tasks.windows(2).all(|w| w[0] < w[1])
        || manifest(project, r) != r.manifest
    {
        return None;
    }
    // Compare the advisory limits only for this exact policy. A different
    // policy cannot rewrite the sealed request after quota use or rotation.
    if let Some(policy) = project.policy.as_ref().filter(|p| p.policy == r.policy) {
        if policy.scope != r.scope
            || policy.binding != r.binding
            || tasks.len() as i64 > policy.max_tasks
            // Legacy heartbeat advertisements omit phone. The service
            // independently verifies the phone opt-in and immutable receipt.
            || (r.phone.is_none() && !policy.sources.contains(&r.source))
            || !policy.approvals.contains(&r.approval)
        {
            return None;
        }
    }
    let mut body = json!({"op":"register-workflow-v2","session":owner.session,"generation":owner.generation,
        "policy":r.policy,"birth":r.birth,"idea":r.idea,"seq":r.seq,"createdMs":r.created_ms,
        "source":r.source,"approval":r.approval,"blueprint":r.blueprint,"inputs":r.inputs,
        "tasks":r.tasks,"manifest":r.manifest});
    let mut expected = json!({"registered":true,"policy":r.policy,"birth":r.birth,"idea":r.idea,
        "manifest":r.manifest,"count":tasks.len(),"scope":owner.scope,"feed":owner.feed,
        "session":owner.session,"generation":owner.generation});
    if let Some(phone) = &r.phone {
        body["op"] = json!("register-phone-workflow-v2");
        body["phoneTicket"] = json!(phone.ticket);
        body["phoneSeal"] = json!(phone.seal);
        expected["phoneTicket"] = json!(phone.ticket);
        expected["phoneSeal"] = json!(phone.seal);
    }
    if body.to_string().len() > 8192 {
        return None;
    }
    Some((body, expected))
}

fn register(
    project: &RegistrationProof,
    owner: &Owner,
    r: &WorkflowRegistration,
    current: impl Fn() -> bool,
    send: impl FnOnce(&str, Value) -> anyhow::Result<String>,
) -> Result<(), DispatchError> {
    let (body, expected) = request(project, owner, r).ok_or(DispatchError::Denied)?;
    let path = format!(
        "v1/projects/{}/desktop-requests/{}/{}",
        project.project, owner.scope, owner.feed
    );
    if !current() {
        return Err(DispatchError::Unavailable);
    }
    let raw = send(&path, body).map_err(|e| match e.downcast_ref::<ureq::Error>() {
        Some(ureq::Error::StatusCode(409)) => DispatchError::Conflict,
        Some(ureq::Error::StatusCode(400 | 401 | 403 | 404 | 413)) => DispatchError::Denied,
        _ => DispatchError::Unavailable,
    })?;
    if !current() {
        return Err(DispatchError::Unavailable);
    }
    if reply(&raw).as_ref() != Some(&expected) {
        return Err(DispatchError::Denied);
    }
    Ok(())
}

fn adopt_repair(
    project: &str,
    owner: &Owner,
    request: &ReviewRepairAdoption,
    current: impl Fn() -> bool,
    send: impl FnOnce(&str, Value) -> anyhow::Result<String>,
) -> Result<String, DispatchError> {
    let mut body = serde_json::to_value(request).map_err(|_| DispatchError::Denied)?;
    body["op"] = json!("adopt-review-repair-v1");
    body["session"] = json!(owner.session);
    body["generation"] = json!(owner.generation);
    if body.to_string().len() > 4096 { return Err(DispatchError::Denied); }
    let path = format!("v1/projects/{project}/desktop-requests/{}/{}", owner.scope, owner.feed);
    if !current() { return Err(DispatchError::Unavailable); }
    let raw = send(&path, body.clone()).map_err(|error| match error.downcast_ref::<ureq::Error>() {
        Some(ureq::Error::StatusCode(409)) => DispatchError::Conflict,
        Some(ureq::Error::StatusCode(400 | 401 | 403 | 404 | 413)) => DispatchError::Denied,
        _ => DispatchError::Unavailable,
    })?;
    if !current() { return Err(DispatchError::Unavailable); }
    let mut response = bounded_reply(&raw, 4096).ok_or(DispatchError::Denied)?;
    let Some(receipt) = response.as_object_mut().and_then(|value| value.remove("receipt"))
        .and_then(|receipt| receipt.as_str().filter(|value| hex(value, 64)).map(str::to_owned))
        else { return Err(DispatchError::Denied); };
    body.as_object_mut().ok_or(DispatchError::Denied)?.remove("op");
    body["adopted"] = json!(true);
    body["feed"] = json!(owner.feed);
    body["scope"] = json!(owner.scope);
    if response != body { return Err(DispatchError::Denied); }
    Ok(receipt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;
    use studio_core::engine::RegistrationPolicy;
    #[test]
    fn a_repair_acknowledges_only_the_actual_request_and_current_owner() {
        let (project, owner, registration) = fixture();
        let request = ReviewRepairAdoption {
            idea: "idea-0001-original".into(), task: "qa".into(), repair: registration.idea,
            original_inputs: "1".repeat(64), link: "{}".into(), integration: "2".repeat(64),
            producer_result: "3".repeat(64), review_result: "4".repeat(64),
        };
        let receipt = "a".repeat(64);
        let current = Cell::new(true);
        let respond = |path: &str, mut body: Value| {
            assert_eq!(body["op"], "adopt-review-repair-v1");
            assert_eq!(path, format!("v1/projects/{}/desktop-requests/{}/{}", project.project, owner.scope, owner.feed));
            body.as_object_mut().unwrap().remove("op");
            body["adopted"] = json!(true);
            body["feed"] = json!(owner.feed);
            body["scope"] = json!(owner.scope);
            body["receipt"] = json!(receipt);
            body
        };
        assert_eq!(adopt_repair(&project.project, &owner, &request, || current.get(),
            |path, body| Ok(respond(path,body).to_string())), Ok(receipt.clone()));
        for (key, wrong) in [
            ("reviewResult", json!("b".repeat(64))), ("receipt", json!("invalid")),
            ("scope", json!("another")), ("generation", json!(999)), ("adopted", json!(false)),
        ] {
            assert_eq!(adopt_repair(&project.project, &owner, &request, || current.get(), |path, body| {
                let mut response = respond(path, body);
                response[key] = wrong;
                Ok(response.to_string())
            }), Err(DispatchError::Denied));
        }
        assert_eq!(adopt_repair(&project.project, &owner, &request, || current.get(), |path, body| {
            current.set(false);
            Ok(respond(path,body).to_string())
        }), Err(DispatchError::Unavailable));
    }

    const SCOPE: &str = "2e77a9966ece9e52caa649429af55edc03aca330";
    const REPO: &str = "4cc8fdc3ee3816345cceb6317b844157c59b72941a2a338dbd46a4ca64c8db09";
    fn fixture() -> (RegistrationProof, Owner, WorkflowRegistration) {
        let project = RegistrationProof {
            account: "00000000-0000-4000-8000-000000000002".into(),
            project: "00000000-0000-4000-8000-000000000001".into(),
            binding: REPO.into(),
            policy: Some(RegistrationPolicy {
                policy: "b".repeat(64),
                binding: REPO.into(),
                scope: SCOPE.into(),
                sources: vec!["desktop".into()],
                approvals: vec!["reviewed".into()],
                max_tasks: 3,
                expires: 1_800_000_000,
            }),
        };
        let owner = Owner {
            scope: SCOPE.into(),
            feed: "00000000-0000-4000-8000-000000000004".into(),
            session: "00000000-0000-4000-8000-000000000005".into(),
            generation: 3,
        };
        let birth = "a".repeat(32);
        // Independently computed compact UTF-8 JSON digest.
        let record = WorkflowRegistration {
            policy: "b".repeat(64),
            idea: format!("idea-0007-n{birth}"),
            birth,
            seq: 7,
            created_ms: 1_700_000_000_123,
            source: "desktop".into(),
            approval: "reviewed".into(),
            blueprint: "c".repeat(64),
            inputs: "d".repeat(64),
            tasks: "A-1,b_2,z".into(),
            manifest: "f4c6716950e2c9c4e2846ace8daa80cad3d9a278f0413ec2c949c6687d166db2".into(),
            scope: SCOPE.into(),
            binding: REPO.into(),
            phone: None,
        };
        (project, owner, record)
    }

    #[test]
    fn registration_withdrawal_precedes_another_pulse_and_survives_disconnect() {
        let (project, owner, _) = fixture();
        let mut proof = account::test_hold_proof(&owner.scope);
        proof.registration = Some(project);
        let mut cache = Cache::default();
        let calls = Cell::new(0);
        let withdraw = || {
            calls.set(calls.get() + 1);
            Ok(())
        };
        cache.observe(None, withdraw);
        cache.observe(Some(&proof), withdraw);
        assert_eq!(calls.get(), 0);
        proof.starts = true;
        proof.draining = false;
        cache.observe(Some(&proof), withdraw);
        cache.observe(None, withdraw);
        cache.observe(Some(&proof), withdraw);
        assert_eq!(calls.get(), 1);
        proof
            .registration
            .as_mut()
            .unwrap()
            .policy
            .as_mut()
            .unwrap()
            .policy = "a".repeat(64);
        cache.observe(Some(&proof), withdraw);
        assert_eq!(calls.get(), 2);
        proof.registration.as_mut().unwrap().policy = None;
        cache.observe(Some(&proof), || anyhow::bail!("store unavailable"));
        cache.observe(Some(&proof), withdraw);
        cache.observe(Some(&proof), withdraw);
        assert_eq!(calls.get(), 3);
        proof.registration = None;
        cache.observe(Some(&proof), withdraw);
        assert_eq!(calls.get(), 4);
    }

    #[test]
    fn registration_only_accepts_the_exact_receipt_and_does_not_retry() {
        let (project, owner, r) = fixture();
        let (body, receipt) = request(&project, &owner, &r).unwrap();
        assert_eq!(body.as_object().unwrap().len(), 14);
        assert_eq!(body["op"], "register-workflow-v2");
        assert!(body.get("binding").is_none() && body.get("scope").is_none());
        assert_eq!(receipt["count"], 3);
        let call = |raw: String| register(&project, &owner, &r, || true, |_, _| Ok(raw));
        assert_eq!(call(receipt.to_string()), Ok(()));
        for key in receipt.as_object().unwrap().keys() {
            let mut changed = receipt.clone();
            changed.as_object_mut().unwrap().remove(key);
            assert_eq!(call(changed.to_string()), Err(DispatchError::Denied));
            changed[key] = json!("different");
            assert_eq!(call(changed.to_string()), Err(DispatchError::Denied));
        }
        for key in ["admitted", "ttlMs", "settled", "advanced", "scopeExtra"] {
            let mut bad = receipt.clone();
            bad[key] = json!(true);
            assert!(call(bad.to_string()).is_err());
        }
        assert!(
            call(
                receipt
                    .to_string()
                    .replacen('{', r#"{"registered":true,"#, 1)
            )
            .is_err()
        );
        assert!(
            call(
                receipt
                    .to_string()
                    .replace(r#""count":3"#, r#""count":3.0"#)
            )
            .is_err()
        );
        assert!(call(receipt.to_string() + &" ".repeat(2049)).is_err());
        assert_eq!(
            register(
                &project,
                &owner,
                &r,
                || false,
                |_, _| panic!("sent from stale owner")
            ),
            Err(DispatchError::Unavailable)
        );
        let valid = Cell::new(true);
        assert_eq!(
            register(
                &project,
                &owner,
                &r,
                || valid.get(),
                |_, _| {
                    valid.set(false);
                    Ok(receipt.to_string())
                }
            ),
            Err(DispatchError::Unavailable)
        );
        for (status, error) in [
            (409, DispatchError::Conflict),
            (401, DispatchError::Denied),
            (413, DispatchError::Denied),
            (503, DispatchError::Unavailable),
        ] {
            let mut calls = 0;
            let got = register(
                &project,
                &owner,
                &r,
                || true,
                |_, _| {
                    calls += 1;
                    Err(ureq::Error::StatusCode(status).into())
                },
            );
            assert_eq!(got, Err(error));
            assert_eq!(calls, 1);
        }
    }

    #[test]
    fn registration_phone_acknowledges_only_exact_delivered_evidence() {
        let (project, owner, mut record) = fixture();
        let ticket = "f312d0ed-a729-469f-a50e-a9d22fb8385c";
        record.source = "phone".into();
        record.birth = ticket.replace('-', "");
        record.idea = format!("idea-{:04}-n{}", record.seq, record.birth);
        record.phone = Some(
            studio_core::workflow_registration::PhoneRegistrationEvidence {
                ticket: ticket.into(),
                seal: "e".repeat(64),
            },
        );
        record.manifest = manifest(&project, &record);
        let (body, ack) = request(&project, &owner, &record).unwrap();
        assert_eq!(body["op"], "register-phone-workflow-v2");
        assert_eq!(body["phoneTicket"], ticket);
        assert_eq!(body["phoneSeal"], ack["phoneSeal"]);
        for key in ["phoneTicket", "phoneSeal"] {
            let mut wrong = ack.clone();
            wrong[key] = json!("other");
            assert_eq!(
                register(
                    &project,
                    &owner,
                    &record,
                    || true,
                    |_, _| { Ok(wrong.to_string()) }
                ),
                Err(DispatchError::Denied)
            );
        }
        let mut mismatched = record.clone();
        mismatched.source = "desktop".into();
        mismatched.manifest = manifest(&project, &mismatched);
        assert!(request(&project, &owner, &mismatched).is_none());
        record.phone = None;
        record.manifest = manifest(&project, &record);
        assert!(request(&project, &owner, &record).is_none());
    }

    #[test]
    fn native_phone_registration_roundtrips_the_cloud_receipt() {
        let Some(path) = std::env::var_os("MAGS_TEST_PHONE_REGISTRATION_WIRE") else {
            return;
        };
        let doc: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        let field = |key: &str| doc[key].as_str().unwrap().to_owned();
        let mut fields = doc["request"].clone();
        let mut take = |key: &str| fields.as_object_mut().unwrap().remove(key).unwrap();
        assert_eq!(take("op"), "register-phone-workflow-v2");
        let owner = Owner {
            scope: field("scope"),
            feed: field("feed"),
            session: take("session").as_str().unwrap().into(),
            generation: take("generation").as_u64().unwrap(),
        };
        let phone = json!({"ticket":take("phoneTicket"), "seal":take("phoneSeal")});
        let project = RegistrationProof {
            account: field("account"),
            project: field("project"),
            binding: field("binding"),
            policy: None,
        };
        fields["phone"] = phone;
        fields["scope"] = json!(owner.scope);
        fields["binding"] = json!(project.binding);
        let record: WorkflowRegistration = serde_json::from_value(fields).unwrap();
        assert_eq!(
            register(
                &project,
                &owner,
                &record,
                || true,
                |path, body| {
                    assert_eq!(format!("/{path}"), field("path"));
                    assert_eq!(body, doc["request"]);
                    Ok(field("reply"))
                }
            ),
            Ok(())
        );
    }

    #[test]
    fn registration_quick_approval_always_binds_one_task() {
        let (mut project, owner, mut r) = fixture();
        let policy = project.policy.as_mut().unwrap();
        policy.sources = ["backlog", "desktop", "gdd", "quick"]
            .map(str::to_owned)
            .to_vec();
        policy.approvals = ["quick", "reviewed"].map(str::to_owned).to_vec();
        for source in ["quick", "backlog", "gdd", "desktop"] {
            r.source = source.into();
            if source != "desktop" {
                r.approval = "quick".into();
                r.tasks = "build".into();
                r.manifest = manifest(&project, &r);
                assert_eq!(request(&project, &owner, &r).unwrap().1["count"], 1);

                r.tasks = "build,qa".into();
                r.manifest = manifest(&project, &r);
                assert_eq!(
                    register(
                        &project,
                        &owner,
                        &r,
                        || true,
                        |_, _| panic!("sent invalid Quick Edit")
                    ),
                    Err(DispatchError::Denied)
                );
                let mut historical = project.clone();
                historical.policy = None;
                assert!(request(&historical, &owner, &r).is_none());
            }
            if source != "quick" {
                r.approval = "reviewed".into();
                r.tasks = "build,qa".into();
                r.manifest = manifest(&project, &r);
                assert_eq!(request(&project, &owner, &r).unwrap().1["count"], 2);
            }
        }
    }

    #[test]
    fn registration_validates_manifest_and_replays_only_unchanged_sealed_membership() {
        let (mut project, owner, r) = fixture();
        let (wire, receipt) = request(&project, &owner, &r).unwrap();
        for change in 0..16 {
            let mut value = r.clone();
            match change {
                0 => value.scope = "f".repeat(40),
                1 => value.binding = "f".repeat(64),
                2 => value.birth = "A".repeat(32),
                3 => value.idea = "idea-0007-old".into(),
                4 => value.seq += 1,
                5 => value.created_ms = 0,
                6 => value.approval = "quick".into(),
                7 => value.source = "phone".into(),
                8 => value.tasks = "z,z".into(),
                9 => value.tasks = "z,b".into(),
                10 => value.tasks = "a,b/2".into(),
                11 => value.tasks = "a,b,".into(),
                12 => value.tasks = "a".repeat(129),
                13 => {
                    value.tasks = (0..49)
                        .map(|n| format!("t{n:02}"))
                        .collect::<Vec<_>>()
                        .join(",")
                }
                14 => value.inputs = "c".repeat(64),
                15 => value.tasks = "A-1,b_2".into(),
                _ => unreachable!(),
            }
            if change < 14 {
                value.manifest = manifest(&project, &value);
            }
            assert!(request(&project, &owner, &value).is_none(), "{change}");
        }
        let mut other = owner.clone();
        other.scope = "e".repeat(40);
        assert!(request(&project, &other, &r).is_none());
        let mut changed = project.clone();
        changed.account = owner.feed.clone();
        assert!(request(&changed, &owner, &r).is_none());
        changed = project.clone();
        changed.project = owner.feed.clone();
        assert!(request(&changed, &owner, &r).is_none());
        project.policy.as_mut().unwrap().max_tasks = 2;
        assert!(request(&project, &owner, &r).is_none());
        project.policy.as_mut().unwrap().policy = "a".repeat(64);
        assert_eq!(request(&project, &owner, &r).unwrap().0, wire);
        project.policy = None;
        assert_eq!(request(&project, &owner, &r).unwrap().0, wire);
        let mut new = owner.clone();
        new.generation += 1;
        let (mut fresh, _) = request(&project, &new, &r).unwrap();
        fresh["generation"] = json!(owner.generation);
        assert_eq!(fresh, wire);
        assert_eq!(
            register(&project, &new, &r, || true, |_, _| Ok(receipt.to_string())),
            Err(DispatchError::Denied)
        );
    }

    #[test]
    fn registration_service_wire() {
        let Some(file) = std::env::var_os("MAGS_TEST_REGISTRATION_WIRE") else {
            return;
        };
        let doc: Value = serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap();
        let owner = Owner::parse(&doc["owner"].to_string()).unwrap();
        let project = RegistrationProof {
            account: doc["account"].as_str().unwrap().into(),
            project: doc["project"].as_str().unwrap().into(),
            binding: doc["binding"].as_str().unwrap().into(),
            policy: None,
        };
        assert_eq!(doc["method"], "POST");
        for (case, expected) in [
            (&doc, Ok(())),
            (&doc["replay"], Ok(())),
            (&doc["conflict"], Err(DispatchError::Conflict)),
        ] {
            let mut sealed = case["request"].clone();
            for key in ["op", "session", "generation"] {
                sealed.as_object_mut().unwrap().remove(key).unwrap();
            }
            sealed["scope"] = json!(owner.scope);
            sealed["binding"] = json!(project.binding);
            let r: WorkflowRegistration = serde_json::from_value(sealed).unwrap();
            let result = register(
                &project,
                &owner,
                &r,
                || true,
                |path, body| {
                    assert_eq!(format!("/{path}"), doc["path"].as_str().unwrap());
                    assert_eq!(body, case["request"]);
                    if case["status"] == 409 {
                        return Err(ureq::Error::StatusCode(409).into());
                    }
                    assert_eq!(case["status"], 200);
                    Ok(case["reply"].as_str().unwrap().to_owned())
                },
            );
            assert_eq!(result, expected);
            if expected.is_ok() {
                for task in r.tasks.split(',') {
                    let origin = json!(["mags-registered-origin-v1", r.manifest, task]);
                    assert_eq!(
                        doc["origins"][task],
                        Sha256::digest(origin.to_string().as_bytes())
                            .iter()
                            .map(|b| format!("{b:02x}"))
                            .collect::<String>()
                    );
                }
                assert!(
                    register(
                        &project,
                        &owner,
                        &r,
                        || true,
                        |_, _| Ok(doc["start"]["reply"].as_str().unwrap().into())
                    )
                    .is_err()
                );
            }
        }
    }
}
