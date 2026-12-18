//! Offer the same waiting job to one live desktop. This does not authorize
//! execution on that computer. Its local user must review the actual prompt.
use super::{uuid, Outcome, Record, Reply, View};
use anyhow::{ensure, Result};
use serde_json::{json, Value};
use std::collections::HashSet;

#[derive(Clone, PartialEq, Eq)]
pub struct Desktop {
    owner: String,
    project: String,
    id: String,
    pub label: String,
}

impl Desktop {
    pub(super) fn label_for(&self, owner: &str, project: &str, id: &str) -> Option<&str> {
        (self.owner == owner && self.project == project && self.id == id).then_some(&self.label)
    }
}

pub(super) fn targets(me: &Value, owner: &str, project: &str) -> Vec<Desktop> {
    if !uuid(owner)
        || !uuid(project)
        || me["accountId"] != owner
        || !me["projects"].as_array().is_some_and(|rows| {
            rows.iter()
                .any(|r| r["projectId"] == project && r["status"] == "READY")
        })
    {
        return vec![];
    }
    let mut seen = HashSet::new();
    let mut targets = vec![];
    for device in me["devices"].as_array().into_iter().flatten() {
        if device["localProject"] != project {
            continue;
        }
        let (Some(id), Some(name)) = (device["id"].as_str(), device["name"].as_str()) else {
            continue;
        };
        if !uuid(id) || !seen.insert(id) {
            return vec![];
        }
        // Device names are display data. Never use them in place of the
        // immutable session ID or let them reorder confirmation text.
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 80 || name.chars().any(|c| c.is_control()
            || matches!(c,'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}')) {continue}
        targets.push(Desktop {
            owner: owner.to_owned(),
            project: project.to_owned(),
            id: id.to_owned(),
            label: format!("{name} · {}", &id[..8]),
        });
    }
    targets.sort_by(|a, b| a.label.cmp(&b.label));
    // If even the short session labels collide, do not present an ambiguous choice.
    let mut names = HashSet::new();
    if !targets.iter().all(|t| names.insert(&t.label)) {
        return vec![];
    }
    targets
}

impl Record {
    pub fn local_wait(&self) -> bool {
        self.mode == "local" && self.kind == "codex" && self.status == "WAITING"
    }

    pub fn can_offer(&self) -> bool {
        self.local_wait()
            && self.pickup_protocol == Some(1)
            && self.device.as_deref().is_some_and(uuid)
            && self.generation < 9_007_199_254_740_991
            && self
                .retry_after_generation
                .is_none_or(|previous| (1..self.generation).contains(&previous))
            && self.effect_state.is_none()
            && self.provider_failure.is_none()
            && self.editor_state.is_none()
            && !self.checking_editor()
            && self.cleanup_state.is_none()
            && self.outbox_state.is_none()
            && self
                .recovery_issues
                .iter()
                .all(|issue| issue.notice.is_some())
            && self.repair_scopes.is_empty()
            && matches!(
                self.wait_reason.as_deref(),
                Some(
                    "declined"
                        | "offer-timeout"
                        | "interrupted"
                        | "lease-lost"
                        | "execution-unconfirmed"
                )
            )
    }

    pub fn uncertain_pickup(&self) -> bool {
        self.local_wait() && matches!(self.wait_reason.as_deref(), Some("execution-unconfirmed"))
    }

    pub(super) fn pickup_notice(&self) -> &'static str {
        if !self.can_offer() {
            "This service has not confirmed a safe pickup. Check the original desktop and refresh after the service updates. Other jobs can continue."
        } else if self.uncertain_pickup() {
            "This may have run. Check the original desktop for saved work first. Reopen Local Codex pickup there to check for a saved result. Other jobs can continue."
        } else if self.retry_after_generation.is_some() {
            "A previous attempt may have run. Check the original desktop for saved work before sending this request again."
        } else {
            "Choose a desktop that is waiting for a request. Someone there must accept before work starts."
        }
    }
}

#[derive(Clone, PartialEq, Eq)]
pub struct Offer {
    pub row: Record,
    pub target: Desktop,
}

impl Offer {
    pub fn belongs_to(&self, owner: &str, project: &str) -> bool {
        self.target.owner == owner
            && self.target.project == project
            && self.row.project_id == project
    }

    pub fn warning(&self) -> String {
        let target = &self.target.label;
        if self.row.uncertain_pickup() {
            format!("Send another attempt to {target}? The previous run may have changed files or used paid services. A new offer prevents the original result from syncing. Confirm only after checking the original desktop.")
        } else if self.row.retry_after_generation.is_some() {
            format!("Offer this request to {target}? An earlier run may have changed files or used paid services. Check the original desktop first.")
        } else {
            format!("Offer this job to {target}? It will wait for someone there to review and accept it.")
        }
    }
}

impl View {
    pub fn eligible(&self, row: &Record) -> bool {
        self.checked
            && self.pending.is_none()
            && row.can_offer()
            && !self.unconfirmed_offers.contains(&row.job_id)
    }

    pub fn select_offer(&mut self, row: &Record, target: &Desktop) {
        if self.eligible(row)
            && self.rows.contains(row)
            && self.targets.contains(target)
            && row.project_id == target.project
        {
            self.confirm = None;
            self.offer = Some(Offer {
                row: row.clone(),
                target: target.clone(),
            });
        }
    }

    pub fn confirms(&self, offer: &Offer, owner: &str, project: &str) -> bool {
        self.offer.as_ref() == Some(offer)
            && self.eligible(&offer.row)
            && self.rows.contains(&offer.row)
            && self.targets.contains(&offer.target)
            && offer.belongs_to(owner, project)
    }
}

pub(super) fn send_offer<F>(project: &str, offer: Offer, mut send: F) -> Result<Reply>
where
    F: FnMut(&str, Option<Value>) -> Result<Value>,
{
    let Offer { row, target } = offer;
    row.check(project)?;
    ensure!(
        row.can_offer() && target.project == project && uuid(&target.id) && uuid(&target.owner)
    );
    let base = format!("projects/{project}/jobs/{}", row.job_id);
    let status = format!("{base}/status");
    let decode = |data| -> Result<Record> {
        let current: Record = serde_json::from_value(data)?;
        current.check(project)?;
        ensure!(current.job_id == row.job_id && current.generation >= row.generation);
        Ok(current)
    };
    let before = decode(send(&status, None)?)?;
    if !before.can_offer() || before.clone().for_display() != row {
        return Ok(Reply::Checked(before, Outcome::Changed));
    }
    // Never fall back to another session, even on the same machine. This
    // final directory read also rechecks the selected account and project.
    let me = send("me", None)?;
    if !targets(&me, &target.owner, project).contains(&target) {
        return Ok(Reply::Checked(before, Outcome::DesktopUnavailable));
    }
    let mut body = json!({"device":target.id,"generation":row.generation});
    let retry = row.uncertain_pickup();
    if retry {
        body["confirmRetry"] = json!(true)
    }
    let ack = send(&format!("{base}/offer"), Some(body));
    // A missing or malformed acknowledgement is never a reason to resend.
    let after = decode(send(&status, None)?)?;
    let generation = row.generation + 1;
    let marker = if retry {
        Some(row.generation)
    } else {
        row.retry_after_generation
    };
    let accepted = after.generation == generation
        && after.device.as_deref() == Some(target.id.as_str())
        && after.kind == row.kind
        && after.mode == row.mode
        && after.retry_after_generation == marker
        && matches!(after.status.as_str(), "LOCAL" | "RUNNING" | "COMPLETE")
        && ack.is_ok_and(|value| {
            value["device"] == target.id
                && value["generation"] == generation
                && value["status"] == "LOCAL"
                && (!retry || value["retryAfterGeneration"] == row.generation)
                && value.get("projectId").is_none_or(|id| id == project)
                && value.get("jobId").is_none_or(|id| id == &row.job_id)
        });
    Ok(Reply::Checked(
        after,
        if accepted {
            Outcome::Offered
        } else {
            Outcome::OfferUnconfirmed
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::super::{exchange, Request};
    use super::*;

    const OWNER: &str = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa";
    const PROJECT: &str = "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb";
    const JOB: &str = "cccccccc-cccc-4ccc-8ccc-cccccccccccc";
    const PRIOR: &str = "dddddddd-dddd-4ddd-8ddd-dddddddddddd";
    const TARGET: &str = "eeeeeeee-eeee-4eee-8eee-eeeeeeeeeeee";

    fn directory() -> Value {
        json!({"accountId": OWNER,"projects":[{"projectId":PROJECT,"status":"READY"}],
            "devices":[{"name":"Waiting desktop","id":TARGET,"localProject":PROJECT},
            {"name":"Phone","id":OWNER,"localProject":null},
            {"name":"Other project","id":JOB,"localProject":OWNER}]})
    }
    fn waiting(reason: &str) -> Value {
        json!({"projectId":PROJECT,"jobId":JOB,"mode":"local","kind":"codex",
        "generation":3,"waitReason":reason,"status":"WAITING","device":PRIOR,"pickupProtocol":1})
    }
    fn review(value: Value) -> Offer {
        Offer {
            row: serde_json::from_value::<Record>(value)
                .unwrap()
                .for_display(),
            target: targets(&directory(), OWNER, PROJECT).pop().unwrap(),
        }
    }
    #[test]
    fn offer_binds_account_project_job_and_selected_session() {
        let choice = review(waiting("execution-unconfirmed"));
        let mut view = View {
            rows: vec![choice.row.clone()],
            targets: vec![choice.target.clone()],
            checked: true,
            ..Default::default()
        };
        assert!(!view.confirms(&choice, OWNER, PROJECT));
        view.select_offer(&choice.row, &choice.target);
        assert!(view.confirms(&choice, OWNER, PROJECT));
        assert!(!view.confirms(&choice, PROJECT, OWNER));
        assert!(choice.warning().contains("paid services"));
        assert!(choice.warning().contains("prevents the original result"));
        assert!(!choice.warning().contains(TARGET));
        assert_eq!(targets(&directory(), OWNER, PROJECT).len(), 1);
        for (field, value) in [
            ("name", json!("renamed")),
            ("localProject", Value::Null),
            ("id", json!(PRIOR)),
            ("name", json!("\u{202e}invisible")),
        ] {
            let mut me = directory();
            me["devices"][0][field] = value;
            let result = send_offer(PROJECT, choice.clone(), |path, body| {
                assert!(body.is_none());
                Ok(if path == "me" {
                    me.clone()
                } else {
                    waiting("execution-unconfirmed")
                })
            })
            .unwrap();
            assert!(matches!(
                result,
                Reply::Checked(_, Outcome::DesktopUnavailable)
            ));
        }
        assert!(targets(&directory(), PRIOR, PROJECT).is_empty());
        let mut me = directory();
        me["projects"][0]["status"] = json!("NEEDS_GITHUB");
        assert!(targets(&me, OWNER, PROJECT).is_empty());
        view.targets.clear();
        assert!(!view.confirms(&choice, OWNER, PROJECT));
    }
    #[test]
    fn rotation_completion_and_unknown_protocol_cannot_create_an_offer() {
        let mut original = waiting("execution-unconfirmed");
        for (key, value) in [
            ("pickupProtocol", Value::Null),
            ("pickupProtocol", json!(2)),
            ("waitReason", json!("unknown")),
            ("retryAfterGeneration", json!(3)),
            ("status", json!("COMPLETE")),
            ("effectState", json!("UNCERTAIN")),
        ] {
            let mut ineligible = original.clone();
            ineligible[key] = value;
            let offer = review(ineligible);
            assert!(!offer.row.can_offer());
            assert!(send_offer(PROJECT, offer, |_, _| panic!()).is_err());
        }
        let choice = review(original.clone());
        original["status"] = json!("COMPLETE");
        let reply = send_offer(PROJECT, choice, |path, body| {
            assert!(path.ends_with("/status") && body.is_none());
            Ok(original.clone())
        })
        .unwrap();
        assert!(matches!(reply, Reply::Checked(_, Outcome::Changed)));
    }
    #[test]
    fn exact_warning_controls_retry_and_lost_acks_never_repost() {
        for (reason, lost) in [
            ("execution-unconfirmed", false),
            ("execution-unconfirmed", true),
            ("declined", false),
            ("interrupted", false),
        ] {
            let risky = reason == "execution-unconfirmed";
            let mut calls = Vec::new();
            let answer = exchange(
                PROJECT,
                Request::Offer(review(waiting(reason))),
                |path, body| {
                    let op = path.rsplit('/').next().unwrap();
                    calls.push(op.to_string());
                    if op == "me" {
                        return Ok(directory());
                    }
                    if calls.len() == 1 {
                        return Ok(waiting(reason));
                    }
                    let mut result = json!({"status":"LOCAL","device":TARGET,"generation":4});
                    if risky {
                        result["retryAfterGeneration"] = json!(3)
                    }
                    if op == "offer" {
                        let mut expected = json!({"generation":3,"device":TARGET});
                        if risky {
                            expected["confirmRetry"] = json!(true)
                        }
                        assert_eq!(body, Some(expected));
                        if lost {
                            anyhow::bail!("dropped ACK")
                        }
                    } else {
                        assert!(body.is_none());
                        result["jobId"] = json!(JOB);
                        result["projectId"] = json!(PROJECT);
                        result["kind"] = json!("codex");
                        result["mode"] = json!("local");
                    }
                    Ok(result)
                },
            )
            .unwrap();
            assert_eq!(calls, ["status", "me", "offer", "status"]);
            let Reply::Checked(_, outcome) = answer else {
                panic!()
            };
            assert_eq!(
                outcome,
                if lost {
                    Outcome::OfferUnconfirmed
                } else {
                    Outcome::Offered
                }
            );
        }
    }
    #[test]
    fn unverifiable_offer_only_freezes_the_affected_job() {
        let offer = review(waiting("execution-unconfirmed"));
        let mut other = waiting("declined");
        other["jobId"] = json!(OWNER);
        let other = review(other).row;
        let ticket = uuid::Uuid::new_v4();
        let mut view = View {
            rows: vec![offer.row.clone(), other.clone()],
            targets: vec![offer.target.clone()],
            checked: true,
            pending: Some(ticket),
            offer: Some(offer.clone()),
            ..Default::default()
        };
        view.accept(ticket, false, Err(anyhow::anyhow!("disconnected")));
        assert!(!view.eligible(&offer.row));
        assert!(view.eligible(&other));
        view.pending = Some(ticket);
        view.accept(
            ticket,
            false,
            Ok(Reply::Checked(offer.row.clone(), Outcome::Refreshed)),
        );
        assert!(view.eligible(&offer.row));
    }
}
