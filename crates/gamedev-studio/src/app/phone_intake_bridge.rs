//! Phone drafts use the authenticated account transport, never the generic
//! Companion command channel. A lost reply is observed as reconciliation.
use super::{GRANT, Owner, Received, account};
use anyhow::{Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use studio_core::db::{
    PhoneDesktopSession, PhonePlannerLaunch, PhonePlannerReservation, PhonePlanningReply,
    PhoneWorkflowDelivery,
};
use studio_core::engine::Studio;

pub(super) type Poll =
    Arc<dyn Fn(bool) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send + Sync>;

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
    if proof.phone_planner_v2 {
        return fenced_poller(studio, identity, owner, proof, live);
    }
    let studio = Arc::downgrade(studio);
    let account_project = format!("{}/{}", identity.0, identity.1);
    let path = format!(
        "v1/projects/{}/desktop-requests/{}/{}",
        identity.1, owner.scope, owner.feed
    );
    let live = Arc::new(live);
    let busy = Arc::new(AtomicBool::new(false));
    Arc::new(move |probe_delivery| {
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
            if !probe_delivery {
                return Ok(());
            }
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

fn request_fenced_launch(
    studio: &Studio,
    binding: &str,
    scope: &str,
    desktop: &PhoneDesktopSession<'_>,
    current: impl Fn() -> bool,
    send: impl Fn(Value) -> Result<String>,
    cursor: &AtomicUsize,
    probe_delivery: bool,
) -> Result<Option<(PhonePlannerReservation, PhonePlannerLaunch)>> {
    let mut pending = studio.pending_phone_launches(binding, desktop, scope)?;
    let delivery = if probe_delivery {
        let delivery = send(json!({
            "op":"poll-phone-start-v1","session":desktop.session,"generation":desktop.generation,
        }));
        match delivery {
            Ok(raw) => serde_json::from_str::<DeliveryEnvelope>(&raw)?.delivery,
            // A renewed desktop can recover older reservations even if the
            // currently queued delivery belonged to its previous session.
            Err(ref error)
                if matches!(
                    error.downcast_ref::<ureq::Error>(),
                    Some(ureq::Error::StatusCode(409))
                ) =>
            {
                None
            }
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    let mut fresh = None;
    if let Some(delivery) = delivery {
        ensure!(
            current() && delivery.scope == scope,
            "The phone delivery session changed"
        );
        let (identity, claim) =
            studio.reserve_fenced_phone_workflow(binding, desktop, &delivery)?;
        let raw = send(json!({
            "op":"claim-phone-planning-v2","session":desktop.session,"generation":desktop.generation,
            "ticket":identity.ticket,"seal":delivery.seal,"seq":identity.seq,
            "idea":identity.idea,"createdMs":identity.created_ms,
        }))?;
        let echo: Value = serde_json::from_str(&raw)?;
        ensure!(
            echo == json!({
                "state":"reserved","policy":delivery.policy,"ticket":identity.ticket,"birth":identity.birth,
                "idea":identity.idea,"seq":identity.seq,"createdMs":identity.created_ms,"claim":claim,
                "scope":delivery.scope,"feed":delivery.feed,"session":delivery.session,
                "generation":delivery.generation,
            }),
            "Invalid phone planner reservation"
        );
        pending = studio.pending_phone_launches(binding, desktop, scope)?;
        if let Some(index) = pending.iter().position(|saved| saved.identity == identity) {
            fresh = Some(pending.swap_remove(index));
        }
    }
    let saved = if let Some(candidate) = fresh {
        candidate
    } else if pending.is_empty() {
        return Ok(None);
    } else {
        let index = cursor.fetch_add(1, Ordering::Relaxed) % pending.len();
        pending.swap_remove(index)
    };
    ensure!(current(), "The phone planning authorization expired");
    let identity = &saved.identity;
    let result = send(json!({
        "op":"start-phone-planner-v2","session":desktop.session,"generation":desktop.generation,
        "ticket":identity.ticket,"seal":saved.delivery.seal,"seq":identity.seq,
        "idea":identity.idea,"createdMs":identity.created_ms,
        "claim":saved.claim,"policy":saved.delivery.policy,
    }));
    match result {
        Ok(raw) => Ok(Some((saved, serde_json::from_str(&raw)?))),
        Err(ref error)
            if matches!(
                error.downcast_ref::<ureq::Error>(),
                Some(ureq::Error::StatusCode(409))
            ) =>
        {
            Ok(None)
        }
        Err(error) => Err(error),
    }
}

fn fenced_poller(
    studio: &Arc<Studio>,
    identity: &(String, String),
    owner: Owner,
    proof: account::DispatchProof,
    live: impl Fn(Received) -> bool + Send + Sync + 'static,
) -> Poll {
    let studio = Arc::downgrade(studio);
    let binding = format!("{}/{}", identity.0, identity.1);
    let path = format!(
        "v1/projects/{}/desktop-requests/{}/{}",
        identity.1, owner.scope, owner.feed
    );
    let live = Arc::new(live);
    let busy = Arc::new(AtomicBool::new(false));
    let cursor = Arc::new(AtomicUsize::new(0));
    Arc::new(move |probe_delivery| {
        let (studio, binding, path, owner, proof, live, busy, cursor) = (
            studio.clone(),
            binding.clone(),
            path.clone(),
            owner.clone(),
            proof.clone(),
            live.clone(),
            busy.clone(),
            cursor.clone(),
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
            let current = move |live: &dyn Fn(Received) -> bool| {
                live(started) && started.valid(Received::now(), GRANT)
            };
            if !current(live.as_ref()) {
                return Ok(());
            }
            let worker = studio.clone();
            let binding_copy = binding.clone();
            let verify = live.clone();
            let owner_copy = owner.clone();
            let sid = proof.target.clone();
            let dest = sid.clone();
            let result = tokio::task::spawn_blocking(move || {
                let desktop = PhoneDesktopSession {
                    sid: &dest,
                    feed: &owner_copy.feed,
                    session: &owner_copy.session,
                    generation: owner_copy.generation as i64,
                };
                request_fenced_launch(
                    &worker,
                    &binding_copy,
                    &owner_copy.scope,
                    &desktop,
                    || current(verify.as_ref()),
                    |body| account::admit_task(&proof, &path, body, || current(verify.as_ref())),
                    &cursor,
                    probe_delivery,
                )
            })
            .await??;
            drop(flight);
            if let Some((saved, reply)) = result {
                ensure!(
                    current(live.as_ref()),
                    "The phone planning authorization expired"
                );
                let desktop = PhoneDesktopSession {
                    sid: &sid,
                    feed: &owner.feed,
                    session: &owner.session,
                    generation: owner.generation as i64,
                };
                studio
                    .plan_fenced_phone_workflow(&binding, &desktop, &saved, &reply)
                    .await?;
            }
            Ok(())
        })
    })
}
