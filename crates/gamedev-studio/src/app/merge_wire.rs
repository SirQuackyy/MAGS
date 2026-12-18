//! Session-local delivery of the current merge checks. Only an adapter's own
//! poll can initiate a read. Never let a late full report roll back a refresh.
use serde_json::Value;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};
use studio_core::engine::Studio;
use tokio::task::JoinHandle;

#[derive(Default)]
pub(super) struct Reviews {
    pending: Option<(Option<u64>, JoinHandle<Value>)>,
    cached: Option<(u64, Instant, Value)>,
}

impl Reviews {
    pub(super) async fn collect(&mut self, active: &Arc<Studio>, response: &mut Value) {
        // Absence means a legacy adapter. Explicit null revokes an older
        // cached review while the replacement is still being collected.
        response["mergeProject"] = Value::Null;
        let owner = active.clone();
        let Ok((assets, merges, repairs, revision)) = tokio::task::spawn_blocking(move || {
            let assets = studio_core::phone_assets::pending(&owner.paths.root, &owner.db);
            let merges = owner.phone_merges();
            let repairs = owner.phone_repairs();
            // A scheduling hint only. Approval always verifies the entire live receipt.
            let mut hash = DefaultHasher::new();
            (&merges, &repairs).hash(&mut hash);
            (assets, merges, repairs, hash.finish())
        })
        .await
        else {
            if let Some(fields) = response.as_object_mut() {
                fields.remove("projectReports");
            }
            return;
        };
        response["assets"] = assets;
        response["merges"] = merges;
        response["repairs"] = repairs;
        let owner = active.clone();
        self.refresh(revision, response, move || owner.companion_merge_project())
            .await;
    }

    async fn refresh(
        &mut self,
        revision: u64,
        response: &mut Value,
        read: impl FnOnce() -> Value + Send + 'static,
    ) {
        // Never resurrect a cached approval across A → B → A changes.
        if self
            .cached
            .as_ref()
            .is_some_and(|(key, _, _)| *key != revision)
        {
            self.cached = None;
        }
        if let Some((key, _)) = &mut self.pending {
            if *key != Some(revision) {
                // Invalidate even if the old Git state reappears before this task finishes.
                *key = None;
            }
        }
        // Changes to offers or inspections bypass the interval. A periodic
        // recheck also catches Git-only changes to non-actionable reviews.
        if self
            .pending
            .as_ref()
            .is_some_and(|(key, job)| key.is_none() && job.is_finished())
        {
            self.pending = None;
        }
        if self.pending.is_none()
            && !self.cached.as_ref().is_some_and(|(key, at, _)| {
                *key == revision && at.elapsed() < Duration::from_secs(12)
            })
        {
            self.pending = Some((Some(revision), tokio::task::spawn_blocking(read)));
        }
        if let Some((key, job)) = self.pending.as_mut() {
            // Never hold up the review pipe for a slow repository audit.
            // A timed-out read stays in flight instead of spawning duplicates.
            if let Ok(done) = tokio::time::timeout(Duration::from_millis(90), job).await {
                if let Ok(project) = done {
                    if *key == Some(revision) {
                        self.cached = Some((revision, Instant::now(), project));
                    }
                }
                self.pending = None;
            }
        }
        if let Some((_, _, project)) = self
            .cached
            .as_ref()
            .filter(|(key, at, _)| *key == revision && at.elapsed() < Duration::from_secs(12))
        {
            if response.get("projectReports").is_some() {
                response["projectReports"]["project"] = project.clone();
            }
            response["mergeProject"] = project.clone();
        } else {
            // Do not send an older full report's ready row alongside a newly blocked repair.
            response["mergeProject"] = Value::Null;
            if let Some(report) = response
                .get_mut("projectReports")
                .and_then(Value::as_object_mut)
            {
                report.remove("project");
            }
        }
    }
}

pub(super) fn encode(response: &Value) -> serde_json::Result<Vec<u8>> {
    let mut bytes = serde_json::to_vec(response)?;
    bytes.push(b'\n');
    Ok(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn late_ready_report_and_inflight_audit_cannot_restore_a_superseded_approval() {
        let (send, receive) = tokio::sync::oneshot::channel();
        let mut state = Reviews {
            cached: Some((1, Instant::now(), json!({"mergeChecks":["ready"]}))),
            pending: Some((Some(1), tokio::spawn(async { receive.await.unwrap() }))),
        };
        for revision in [2, 1] {
            let mut reply =
                json!({"projectReports":{"project":{"mergeChecks":["ready"]},"usage":{"total":1}}});
            state
                .refresh(revision, &mut reply, || panic!("duplicate audit"))
                .await;
            assert_eq!(reply.get("mergeProject"), Some(&Value::Null));
            assert_eq!(reply["projectReports"], json!({"usage":{"total":1}}));
            assert!(state.cached.is_none() && state.pending.as_ref().unwrap().0.is_none());
        }
        send.send(json!({"mergeChecks":["ready"]})).unwrap();
        while !state.pending.as_ref().unwrap().1.is_finished() {
            tokio::task::yield_now().await;
        }
        let mut reply = json!({});
        let blocked = json!({"mergeChecks":["blocked"]});
        state
            .refresh(1, &mut reply, || json!({"mergeChecks":["blocked"]}))
            .await;
        // A loaded build host may need a second poll to collect this job.
        while state.pending.is_some() {
            state
                .refresh(1, &mut reply, || panic!("duplicate audit"))
                .await;
        }
        assert_eq!(reply["mergeProject"], blocked);
        state
            .refresh(1, &mut reply, || panic!("uncached repeated audit"))
            .await;
        assert_eq!(reply["mergeProject"], blocked);
    }
}
