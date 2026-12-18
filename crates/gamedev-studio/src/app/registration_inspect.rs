//! Only the primary, current writer can receive an intake delegation. The
//! service remains authoritative about quotas, revocation, project and time.
use super::{RegistrationProof, inspect_request};
use anyhow::{Result, anyhow, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::time::{SystemTime, UNIX_EPOCH};
use studio_core::engine::RegistrationPolicy;
use uuid::Uuid;

// The response also carries workflow summaries and command pages. Preserve
// those untouched, but never let a duplicate field change writer or policy.
struct Object(Value);
impl<'de> Deserialize<'de> for Object {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        struct Unique;
        impl<'de> serde::de::Visitor<'de> for Unique {
            type Value = Object;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("an unambiguous desktop inspection")
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut map: A,
            ) -> Result<Self::Value, A::Error> {
                let mut fields = serde_json::Map::new();
                while let Some(key) = map.next_key::<String>()? {
                    let value = if key == "registrationPolicy" {
                        map.next_value::<Object>()?.0
                    } else {
                        map.next_value()?
                    };
                    if fields.insert(key, value).is_some() {
                        return Err(serde::de::Error::custom("ambiguous desktop inspection"));
                    }
                }
                Ok(Object(Value::Object(fields)))
            }
        }
        d.deserialize_map(Unique)
    }
}

pub(super) fn inspect(
    target: &str,
    mut read: impl FnMut(Value) -> Result<String>,
) -> Result<Value> {
    let mut request = inspect_request(target);
    request["workflowRegistration"] = json!("v1");
    request["desktopBuild"] = json!(86);
    let (raw, legacy) = match read(request) {
        Ok(reply) => (reply, false),
        // One read-only compatibility probe for servers predating the new
        // fields. Never resend a register operation or drop v2 negotiation.
        Err(e)
            if matches!(
                e.downcast_ref::<ureq::Error>(),
                Some(ureq::Error::StatusCode(400))
            ) =>
        {
            (read(inspect_request(target))?, true)
        }
        Err(e) => return Err(e),
    };
    let Object(state) =
        serde_json::from_str(&raw).map_err(|_| anyhow!("Invalid desktop inspection"))?;
    ensure!(
        !legacy
            || (state.get("workflowRegistration").is_none()
                && state.get("registrationPolicy").is_none()),
        "Unexpected intake delegation"
    );
    Ok(state)
}

fn integral(value: &Value) -> bool {
    match value {
        Value::Number(n) => n.is_i64() || n.is_u64(),
        Value::Array(a) => a.iter().all(integral),
        Value::Object(o) => o.values().all(integral),
        _ => true,
    }
}

fn binding(repository: &Value) -> Option<String> {
    if repository["fullName"].as_str()?.is_empty() || !integral(repository) {
        return None;
    }
    // Match the operator's sorted compact UTF-8 JSON, independent of the
    // order in which /me or a serde_json feature presents object fields.
    let mut value = repository.clone();
    value.sort_all_objects();
    Some(
        Sha256::digest(serde_json::to_vec(&value).ok()?)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect(),
    )
}

fn choices(values: &[String], allowed: &[&str]) -> bool {
    !values.is_empty()
        && values.windows(2).all(|v| v[0] < v[1])
        && values.iter().all(|s| allowed.contains(&s.as_str()))
}
fn id(s: &str) -> bool {
    Uuid::parse_str(s).is_ok_and(|v| v.to_string() == s)
}

pub(super) fn proof(
    me: &Value,
    row: &Value,
    target: &str,
    state: &Value,
    scope: &str,
    now: SystemTime,
) -> Option<RegistrationProof> {
    let account = me["accountId"].as_str()?;
    let project = row["projectId"].as_str()?;
    let mut devices = me["devices"]
        .as_array()?
        .iter()
        .filter(|d| d["current"] == true);
    if !id(account)
        || !id(project)
        || !id(target)
        || devices.next()?["id"] != target
        || devices.next().is_some()
        || row["status"] != "READY"
        || state["target"] != target
        || state["projectId"] != project
        || state["current"] != true
        || state["online"] != true
        || state["taskAdmission"] != "v2"
        || state["taskAdmissionReady"] != true
        || state.get("taskAdmissionDraining").is_some()
        || state.get("reason").is_some()
    {
        return None;
    }
    let binding = binding(&row["repository"])?;
    let policy = match (
        state.get("workflowRegistration"),
        state.get("registrationPolicy"),
    ) {
        // An active v2 writer can ask for an existing immutable receipt even
        // when its old delegation has expired or its quota has been spent.
        (None, None) => None,
        (Some(v), Some(value)) if v == "v1" && value.is_object() => {
            let p: RegistrationPolicy = serde_json::from_value(value.clone()).ok()?;
            if p.policy.len() != 64
                || !p
                    .policy
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                || p.binding != binding
                || p.scope != scope
                || !(1..=48).contains(&p.max_tasks)
                || !(1..=9_007_199_254_740_991).contains(&p.expires)
                || !choices(&p.sources, &["backlog", "desktop", "gdd", "phone", "quick"])
                || !choices(&p.approvals, &["quick", "reviewed"])
            {
                return None;
            }
            let now = now.duration_since(UNIX_EPOCH).ok()?.as_secs();
            (p.expires as u64 >= now.checked_add(15)?).then_some(p)
        }
        _ => return None,
    };
    Some(RegistrationProof {
        account: account.into(),
        project: project.into(),
        binding,
        policy,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    const ACCOUNT: &str = "00000000-0000-4000-8000-000000000002";
    const PROJECT: &str = "00000000-0000-4000-8000-000000000001";
    const TARGET: &str = "00000000-0000-4000-8000-000000000003";
    const SCOPE: &str = "2e77a9966ece9e52caa649429af55edc03aca330";
    const REPO: &str = "4cc8fdc3ee3816345cceb6317b844157c59b72941a2a338dbd46a4ca64c8db09";

    fn fixture() -> (Value, Value) {
        let me = json!({"accountId":ACCOUNT,"devices":[{"current":true,"id":TARGET}],
            "projects":[{"status":"READY","projectId":PROJECT,"workspace":"test-project",
            "repository":{"provider":{"name":"café","id":42},"fullName":format!("studio/mags-{PROJECT}")}}]});
        let state = json!({"projectId":PROJECT,"target":TARGET,"online":true,"current":true,
            "taskAdmission":"v2","taskAdmissionReady":true,"workflowRegistration":"v1",
            "registrationPolicy":{"policy":"b".repeat(64),"binding":REPO,"scope":SCOPE,
            "sources":["backlog","desktop","gdd","quick"],"approvals":["quick","reviewed"],
            "maxTasks":48,"expires":1_700_000_015}});
        (me, state)
    }

    #[test]
    fn registration_inspect_falls_back_only_once_on_unsupported_read() {
        let mut seen = vec![];
        let legacy = json!({"taskAdmission":"v2","taskAdmissionReady":true});
        let state = inspect(TARGET, |v| {
            seen.push(v);
            if seen.len() == 1 {
                return Err(ureq::Error::StatusCode(400).into());
            }
            Ok(legacy.to_string())
        })
        .unwrap();
        assert_eq!(state, legacy);
        assert_eq!(
            seen,
            vec![
                json!({"op":"inspect","target":TARGET,"taskAdmission":"v1",
            "taskAdmissionV2":true,"workflowRegistration":"v1","desktopBuild":86}),
                inspect_request(TARGET)
            ]
        );
        for status in [400, 401, 403, 404, 409, 503] {
            let mut calls = 0;
            assert!(
                inspect(TARGET, |_| {
                    calls += 1;
                    Err(ureq::Error::StatusCode(status).into())
                })
                .is_err()
            );
            assert_eq!(calls, if status == 400 { 2 } else { 1 });
        }
        let mut calls = 0;
        assert!(
            inspect(TARGET, |_| {
                calls += 1;
                if calls == 1 {
                    return Err(ureq::Error::StatusCode(400).into());
                }
                Ok(fixture().1.to_string())
            })
            .is_err()
        );
        for raw in [
            r#"{"taskAdmission":"v1","taskAdmission":"v2"}"#,
            r#"{"registrationPolicy":{"scope":"x","scope":"x"}}"#,
            r#"{"registrationPolicy":[]}"#,
            r#"{} {}"#,
        ] {
            assert!(inspect(TARGET, |_| Ok(raw.into())).is_err());
        }
    }

    #[test]
    fn registration_proof_requires_fresh_v2_same_desktop_repository_and_primary_scope() {
        let (me, state) = fixture();
        // Independent Python json.dumps(sort_keys=True,ensure_ascii=False,separators=(',',':')) digest.
        assert_eq!(
            binding(&me["projects"][0]["repository"]).as_deref(),
            Some(REPO)
        );
        let now = UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        let check =
            |me: &Value, state: &Value| proof(me, &me["projects"][0], TARGET, state, SCOPE, now);
        assert!(check(&me, &state).unwrap().policy.is_some());
        for (path, v) in [
            ("/target", json!(ACCOUNT)),
            ("/projectId", json!(ACCOUNT)),
            ("/online", json!(false)),
            ("/current", json!(false)),
            ("/taskAdmission", json!("v1")),
            ("/taskAdmissionReady", json!(false)),
            ("/workflowRegistration", json!("v2")),
            ("/registrationPolicy/scope", json!("e".repeat(40))),
            ("/registrationPolicy/binding", json!("e".repeat(64))),
            ("/registrationPolicy/policy", json!("E".repeat(64))),
            ("/registrationPolicy/sources", json!(["quick", "desktop"])),
            ("/registrationPolicy/sources", json!(["desktop", "desktop"])),
            ("/registrationPolicy/sources", json!(["third-party"])),
            ("/registrationPolicy/approvals", json!([])),
            ("/registrationPolicy/approvals", json!(["manual"])),
            ("/registrationPolicy/maxTasks", json!(49)),
            ("/registrationPolicy/maxTasks", json!(true)),
            ("/registrationPolicy/expires", json!(123.5)),
        ] {
            let mut changed = state.clone();
            *changed.pointer_mut(path).unwrap() = v;
            assert!(check(&me, &changed).is_none(), "{path}");
        }
        for key in ["taskAdmissionDraining", "reason"] {
            let mut changed = state.clone();
            changed[key] = json!(true);
            assert!(check(&me, &changed).is_none());
        }
        for key in ["workflowRegistration", "registrationPolicy"] {
            let mut missing = state.clone();
            missing.as_object_mut().unwrap().remove(key);
            assert!(check(&me, &missing).is_none());
        }
        let mut unknown = state.clone();
        unknown["registrationPolicy"]["extra"] = json!(true);
        assert!(check(&me, &unknown).is_none());
        for (path, v) in [
            ("/devices/0/id", json!(ACCOUNT)),
            ("/devices/0/current", json!(false)),
            (
                "/devices",
                json!([{"id":TARGET,"current":true},{"id":ACCOUNT,"current":true}]),
            ),
            ("/projects/0/repository/provider/id", json!(43)),
            ("/projects/0/repository/provider/id", json!(42.0)),
            ("/projects/0/status", json!("HELD")),
        ] {
            let mut other = me.clone();
            *other.pointer_mut(path).unwrap() = v;
            assert!(check(&other, &state).is_none(), "{path}");
        }
        let mut old = state.clone();
        old["registrationPolicy"]["expires"] = json!(1_700_000_014);
        assert!(check(&me, &old).unwrap().policy.is_none());
        old.as_object_mut().unwrap().remove("workflowRegistration");
        old.as_object_mut().unwrap().remove("registrationPolicy");
        let active = check(&me, &old).unwrap();
        assert!(active.policy.is_none() && active.binding == REPO);
    }
}
