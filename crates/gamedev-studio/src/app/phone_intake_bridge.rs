//! Phone drafts use the authenticated account transport, never the generic
//! Companion command channel. A lost reply is observed as reconciliation.
use super::{GRANT, Owner, Received, account};
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::json;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use studio_core::db::{PhoneDesktopSession, PhonePlanningReply, PhoneWorkflowDelivery};
use studio_core::engine::Studio;

pub(super) type Poll =
    Arc<dyn Fn() -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send + Sync>;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DeliveryEnvelope {
    delivery: Option<PhoneWorkflowDelivery>,
}

struct Flight(Arc<AtomicBool>);
impl Drop for Flight {
    fn drop(&mut self) {
        self.0.store(false, Ordering::Release);
    }
}

pub(super) fn poller(
    studio: &Arc<Studio>,
    identity: &(String, String),
    owner: Owner,
    proof: account::DispatchProof,
    live: impl Fn(Received) -> bool + Send + Sync + 'static,
) -> Poll {
    let studio = Arc::downgrade(studio);
    let account_project = format!("{}/{}", identity.0, identity.1);
    let path = format!(
        "v1/projects/{}/desktop-requests/{}/{}",
        identity.1, owner.scope, owner.feed
    );
    let live = Arc::new(live);
    let busy = Arc::new(AtomicBool::new(false));
    Arc::new(move || {
        let (studio, account_project, path, owner, proof, live, busy) = (
            studio.clone(),
            account_project.clone(),
            path.clone(),
            owner.clone(),
            proof.clone(),
            live.clone(),
            busy.clone(),
        );
        Box::pin(async move {
            if busy.swap(true, Ordering::AcqRel) {
                return Ok(());
            }
            let flight = Flight(busy);
            let Some(studio) = studio.upgrade() else {
                return Ok(());
            };
            let started = Received::now();
            let current = || live(started) && started.valid(Received::now(), GRANT);
            if !current() {
                return Ok(());
            }
            let worker = studio.clone();
            let owner_copy = owner.clone();
            let binding_copy = account_project.clone();
            let dest = proof.target.clone();
            let verify = live.clone();
            let result = tokio::task::spawn_blocking(move || -> Result<Option<_>> {
                let current = || verify(started);
                let message = account::admit_task(&proof, &path, json!({
                    "op":"poll-phone-start-v1","session":owner_copy.session,"generation":owner_copy.generation,
                }), current);
                let raw = match message {
                    Err(error) if matches!(error.downcast_ref::<ureq::Error>(),
                        Some(ureq::Error::StatusCode(400 | 403 | 404 | 409))) => return Ok(None),
                    other => other?,
                };
                let Some(delivery) = serde_json::from_str::<DeliveryEnvelope>(&raw)
                    .map_err(|_| anyhow::anyhow!("Invalid phone delivery receipt"))?
                    .delivery else {
                    return Ok(None);
                };
                ensure!(current() && delivery.scope == owner_copy.scope, "The phone delivery session changed");
                let identity = worker.reserve_phone_workflow(
                    &binding_copy, &owner_copy.feed, &owner_copy.session, owner_copy.generation as i64, &delivery,
                )?;
                let raw = account::admit_task(&proof, &path, json!({
                    "op":"claim-phone-planning-v1","session":owner_copy.session,"generation":owner_copy.generation,
                    "ticket":identity.ticket,"seal":delivery.seal,"seq":identity.seq,
                    "idea":identity.idea,"createdMs":identity.created_ms,
                }), current)?;
                let reply = serde_json::from_str::<PhonePlanningReply>(&raw)
                    .map_err(|_| anyhow::anyhow!("Invalid phone planning receipt"))?;
                Ok(Some((dest, delivery, reply)))
            }).await??;
            drop(flight);
            let Some((sid, delivery, reply)) = result else {
                return Ok(());
            };
            ensure!(current(), "The phone planning authorization expired");
            let desktop = PhoneDesktopSession {
                sid: &sid,
                feed: &owner.feed,
                session: &owner.session,
                generation: owner.generation as i64,
            };
            studio
                .plan_confirmed_phone_workflow(&account_project, &desktop, &delivery, &reply)
                .await?;
            Ok(())
        })
    })
}
