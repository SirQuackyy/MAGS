//! Admission barrier. This never sends an interrupt, pauses a user task,
//! consumes a retry or treats queued prerequisites as running work.
use super::*;
use std::sync::atomic::Ordering;
impl Studio {
    pub(super) fn can_reattach(&self, id: &str, nodes: &[crate::dag::TaskNode]) -> Result<bool> {
        if !nodes.iter().any(|t| matches!(t.status,TaskStatus::Ready|TaskStatus::Pending))
            // Failed siblings cannot supply dependencies. ready_workers
            // below still admits an independent pending branch.
            || nodes.iter().any(|t| t.status==TaskStatus::Running)
            || self.running.lock().iter().any(|(i,_)|i == id)
            || self.executing.lock().contains(id)
            || self.can_automate().is_err() || self.capacity_waiting()
            || self.budget.blocks_idea(id) || self.ensure_open_workflow(id).is_err()
            || self.db.manually_paused(id,None)? || self.main_merge_commit(id).is_some()
            || self.db.meta_get("account-auto-hold")?.as_deref()==Some("yes")
            || self.check_declared_dependencies(id).is_err() {
            return Ok(false);
        }
        let (assets,_) = self.satisfied_assets(id)?;
        let dag = self.load_dag(id)?;
        for t in dag.ready_workers(&assets, &HashSet::new()) {
            if !self.db.manually_paused(id,Some(&t))? && self.input_wait(id,&t).is_none()
                && dag.get(&t).is_some_and(|node| self.require_local_deliveries(id, &node.deps).is_ok())
                && self.db.worker_resource(id,&t)?.is_none_or(|(_,ms)|ms<=crate::db::now_ms()) {
                return Ok(true);
            }
        }
        Ok(false)
    }
    pub fn draining(&self) -> bool {
        self.draining.closed()
    }
    pub(super) fn reserve_execution(&self, idea: &str) -> bool {
        let Some(_claim) = self.draining.enter() else { return false };
        self.executing.lock().insert(idea.to_owned())
    }
    pub fn start_drain(&self) -> Result<()> {
        anyhow::ensure!(
            self.draining.close(),
            "A transfer is already pending"
        );
        self.persist_drain()
    }

    /// An optimistic read of the current checkpoint boundary.
    pub fn checkpoint_ready(&self) -> bool {
        self.draining.idle() && self.checkpoint_quiet(true)
    }

    /// Close admission for a planned update only after ongoing work settles.
    pub fn try_start_checkpoint_drain(&self) -> Result<bool> {
        if !self.checkpoint_ready() || !self.draining.close_if_idle() {
            return Ok(false);
        }
        // The optimistic check may have raced with a published reservation.
        // The closed barrier keeps subsequent admissions out of this check.
        if !self.checkpoint_quiet(true) {
            self.draining.reopen();
            return Ok(false);
        }
        self.persist_drain()?;
        Ok(true)
    }

    fn persist_drain(&self) -> Result<()> {
        // A later abort must not revive responses issued before the handoff.
        self.dispatch_control.write().invalidate();
        if let Err(e) = self.db.meta_set("service-drain-v2", &crate::db::now_ms().to_string()) {
            self.draining.reopen();
            return Err(e);
        }
        self.wake.notify_waiters();
        Ok(())
    }
    pub fn abort_drain(self: &Arc<Self>) {
        if !self.draining.begin_reopen() || self.try_abort_drain() {
            return;
        }
        self.log(
            Level::Warn,
            "scheduler",
            "Handoff cancellation waiting for the project database. New tasks are held while MAGS retries.",
        );
        let owner = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                let Some(studio) = owner.upgrade() else { break };
                if studio.shutting_down.load(Ordering::Acquire) || studio.try_abort_drain() {
                    break;
                }
            }
        });
    }

    fn try_abort_drain(self: &Arc<Self>) -> bool {
        if !matches!(self.db.try_clear_service_drain(), Ok(true)) {
            return false;
        }
        self.draining.reopen();
        // Schedulers that exited on the admission barrier can reattach to
        // pending work. Never reinterpret a still-live turn as a crash.
        for idea in self.db.ideas().unwrap_or_default() {
            if idea.gate != GateState::Approved
                || self.executing.lock().contains(&idea.id)
                || self.running.lock().iter().any(|(i, _)| i == &idea.id)
            {
                continue;
            }
            let Ok(tasks) = self.db.tasks(&idea.id) else { continue };
            if !tasks.iter().any(|(t, _, _)| t.status == TaskStatus::Running)
                && tasks.iter().any(|(t, _, _)| !t.status.is_terminal())
            {
                tokio::spawn(self.clone().execute(idea.id));
            }
        }
        self.wake.notify_waiters();
        true
    }
    pub fn drained(&self) -> bool {
        // This is a local process barrier. A saved outbox transfers with
        // the same project database to the next process. Cloud ownership
        // transfer and explicit unlink have their own strict receipt checks.
        self.draining.settled() && self.checkpoint_quiet(false)
    }

    pub(super) async fn wait_at_checkpoint(
        &self,
        idea: &str,
        notified: impl std::future::Future<Output = ()>,
        delay: Duration,
    ) {
        self.checkpoint_waiters.lock().insert(idea.to_owned());
        let _waiting = slots::on_exit(|| { self.checkpoint_waiters.lock().remove(idea); });
        if !self.draining() {
            tokio::select! {
                _ = notified => {}
                _ = tokio::time::sleep(delay) => {}
            }
        }
    }

    fn checkpoint_quiet(&self, allow_parked: bool) -> bool {
        if self.running_count() != 0
            || !self.runners.active().is_empty()
            || !self.parallel.idle()
        {
            return false;
        }
        {
            let executing = self.executing.lock();
            // Only scheduler loops explicitly parked at a wait boundary can
            // remain when closing admission. They still have to exit before
            // the project lease can be transferred.
            if !executing.is_empty()
                && (!allow_parked || !executing.is_subset(&self.checkpoint_waiters.lock()))
            {
                return false;
            }
        }
        {
            let ap = self.autopilot.lock();
            if !ap.submitting.is_empty() || !ap.revising.is_empty() {
                return false;
            }
        }
        self.db
            .with(|c| {
                c.query_row(
                    "SELECT NOT EXISTS(SELECT 1 FROM tasks WHERE status='running')
          AND NOT EXISTS(SELECT 1 FROM meta WHERE key GLOB 'merge-recheck:*' OR key GLOB 'blueprint-flight:*'
           OR key GLOB 'mags-drain:*' OR (key GLOB 'merge-repair:*' AND CASE WHEN json_valid(value)
           THEN json_extract(value,'$.stage') IN ('working','queued','checking','validating') ELSE 1 END))",
                    [],
                    |r| r.get::<_, bool>(0),
                )
            })
            .unwrap_or(false)
    }
}

impl Studio {
    pub(super) fn validation_version(&self) -> Result<String> {
        let policy = self.paths.root.join(".gamedev-agent/architecture.toml");
        let text = match std::fs::read_to_string(policy) {
            Ok(s) => s,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(e) => return Err(e.into()),
        };
        planning::digest(&(
            "rules-v2",
            include_str!("../code_health/guardrails/check.rs"),
            include_str!("../code_health/guardrails/gate.rs"),
            include_str!("../../../../tools/semantic/Program.cs"),
            text,
        ))
    }
    // One eligible stale architecture result per idle cycle. Full normal
    // validation is still required; this never dispatches tasks or merges main.
    pub(super) async fn recheck_changed_rules(self: &Arc<Self>) -> Result<()> {
        if self.draining() || self.can_automate().is_err() {
            return Ok(());
        }
        let ids=self.db.with(|c| {
            let mut q=c.prepare("SELECT w.idea FROM workflow_state_v2 w WHERE w.phase='architecture'
              AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-deleted:'||w.idea,'discarded:'||w.idea,'main-merge-undone:'||w.idea,'merge-repair:'||w.idea))
              ORDER BY w.releases DESC,w.downstream DESC,w.affected DESC,w.idea")?;
            let rows=q.query_map([],|r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows)
        })?;
        if ids.is_empty() {
            return Ok(());
        }
        let version = self.validation_version()?;
        for id in ids {
            if self.db.manually_paused(&id, None)? {
                continue;
            }
            let Ok(pin) = self.phone_pin(&id) else { continue };
            let key = format!("arch-check-v2:{id}");
            let fingerprint = planning::digest(&(&version, pin, self.reviewed_heads(&id)?))?;
            if self.db.meta_get(&key)?.as_deref() == Some(&fingerprint) {
                continue;
            }
            self.can_automate()?;
            self.log(
                Level::Info,
                "revalidation",
                format!("{id} · Rechecking changed architecture evidence. Completed tasks are preserved."),
            );
            let result = self.clone().check_finished_merge(&id).await;
            if result
                .as_ref()
                .err()
                .is_none_or(|e| !e.to_string().contains("already executing"))
            {
                self.db.meta_set(&key, &fingerprint)?;
            }
            if let Err(e) = result {
                self.log(Level::Warn, "revalidation", format!("{id} · {e:#}"));
            }
            self.wake.notify_waiters();
            break;
        }
        Ok(())
    }
}

// Run on the integration poller. An older desktop may have left
// completed tasks behind a verifier it can never satisfy. Rebuild the
// candidate through the normal queue, without replaying workers or applying it.
impl Studio {
    pub(super) async fn recheck_legacy_verification(self: &Arc<Self>) -> Result<()> {
        if !self.cfg.read().unity.allow_batch || self.can_automate().is_err()
            || crate::config::account_migration_held(&self.paths.root)
            || (self.paths.is_unity_project() && !crate::unity::batch_available()?) {
            return Ok(());
        }
        let ids = self.db.with(|c| {
            let mut q=c.prepare("SELECT i.id FROM ideas i
                JOIN meta b ON b.key='merge-blocked:'||i.id
                WHERE i.gate='approved' AND instr(b.value,'merge-gate violations: Required executable checks: ')>0
                AND EXISTS(SELECT 1 FROM tasks WHERE idea_id=i.id)
                AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=i.id AND status!='done')
                AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('merge-done:'||i.id,
                    'main-merge:'||i.id,'main-merge-undone:'||i.id,'discarded:'||i.id,
                    'mags-cancelled:'||i.id,'mags-deleted:'||i.id,'mags-pause:'||i.id,
                    'merge-recheck:'||i.id,'mags-drain:'||i.id)
                    OR (key='merge-repair:'||i.id AND CASE WHEN json_valid(value)
                        THEN coalesce(json_extract(value,'$.stage'),'') NOT IN ('passed','inspected','remaining') ELSE 1 END)
                    OR (key='unity-verifier:'||i.id AND value=CASE WHEN i.id=?2 THEN ?3 ELSE ?1 END
                        AND NOT EXISTS(SELECT 1 FROM meta s WHERE s.key IN ('unity-scratch-wait:'||i.id, 'unity-editor-wait:'||i.id))))
                ORDER BY (SELECT releases FROM workflow_state_v2 WHERE idea=i.id) DESC,
                    (SELECT downstream FROM workflow_state_v2 WHERE idea=i.id) DESC, i.seq")?;
            let (review_id, review_policy) = verification::review_policy();
            let ids=q.query_map([verification::POLICY, review_id, review_policy],|r| r.get::<_,String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids)
        })?;
        for id in ids {
            if self.executing.lock().contains(&id) || self.budget.blocks_idea(&id)
                || qa_hold::require_clear(&self.db.tasks(&id)?).is_err() {
                continue;
            }
            let Ok(pin) = self.phone_pin(&id) else { continue };
            if let Some(pending) = self.executable_wait(&id)? {
                // Stay parked while the local Editor is unavailable. If the
                // workflow changed, discard this retry and require a fresh review.
                if pending.workflow_pin != pin {
                    self.db.meta_delete(&format!("unity-editor-wait:{id}"))?;
                    self.db.meta_set(&format!("unity-verifier:{id}"),verification::policy_for(&id))?;
                    continue;
                }
                if self.verification_editor(&id).is_err() { continue; }
            }
            let waiting_for_space = self.db.meta_get(&format!("unity-scratch-wait:{id}"))?
                .and_then(|value| value.parse::<u64>().ok());
            if let Some(bytes) = waiting_for_space {
                if !verification::storage::check_job_storage(&self.paths.root, bytes) {
                    continue;
                }
            }
            // Opening the inspector on a lost executable log creates an empty
            // inspection. It has no decisions to apply. Preserve all real edits,
            // proposals, backups, QA decisions, and incomplete/unknown records.
            let key = format!("merge-repair:{id}");
            let mut inspection = None;
            if let Some(raw) = self.db.meta_get(&key)? {
                let state = serde_json::from_str::<serde_json::Value>(&raw)?;
                if state["stage"] == "remaining" {
                    if !self.remaining_check_only(&id, &state) { continue; }
                    inspection = Some(raw);
                } else if state["stage"] != "passed" {
                    let Ok(v) = serde_json::from_str::<merge_repair::RepairView>(&raw) else { continue };
                    if v.id != id || v.stage != "inspected" || v.reason != "rules" || v.qa
                        || !v.files.is_empty() || !v.role.is_empty() || v.backup.is_some()
                        || !v.agent.is_empty() || !v.advice.is_empty() || !v.choices.is_empty()
                        || !v.task.is_empty() || v.draft.is_some() || v.batch.is_some()
                        || v.side_selection || !v.whole_files.is_empty() || !v.validation.is_empty() { continue; }
                    inspection = Some(raw);
                }
            }
            let failure = self.db.meta_get(&format!("merge-blocked:{id}"))?.unwrap_or_default();
            let storage_retry = format!("merge-storage-retry-v1:{id}");
            if let Some(needed) = verification::storage::needed_from_report(&failure) {
                let allowed = self.db.meta_get(&storage_retry)?
                    .and_then(|value| value.parse::<i64>().ok()).unwrap_or_default();
                if allowed > crate::db::now_ms()
                    || !verification::storage::check_job_storage(&self.paths.root, needed) {
                    continue;
                }
            }
            self.can_automate()?;
            self.log(Level::Info,"revalidation",format!("{id} · Rechecking Unity against the saved candidate. Completed tasks are preserved."));
            let result=self.clone().check_finished_merge(&id).await;
            if result.is_ok() {
                self.db.meta_delete(&storage_retry)?;
                if let Some(raw) = inspection {
                    // A phone may have opened a new review during the checks.
                    self.db.with(|c| {
                        c.execute("DELETE FROM meta WHERE key=?1 AND value=?2", [&key,&raw])?;
                        Ok(())
                    })?;
                }
            }
            if let Err(e)=result {
                if verification::storage::needed_from_report(&format!("{e:#}")).is_some() {
                    self.db.meta_set(&storage_retry, &(crate::db::now_ms() + 60_000).to_string())?;
                } else if !self.draining() && !self.shutting_down.load(Ordering::Acquire)
                    && !self.db.manually_paused(&id,None)? && !e.to_string().contains("already executing")
                    && self.db.meta_get(&format!("unity-scratch-wait:{id}"))?.is_none()
                    && self.executable_wait(&id)?.is_none() {
                    self.db.meta_set(&format!("unity-verifier:{id}"),verification::policy_for(&id))?;
                    self.db.meta_delete(&storage_retry)?;
                }
                self.log(Level::Warn,"revalidation",format!("{id} · {e:#}"));
            }
            self.wake.notify_waiters();
            break;
        }
        Ok(())
    }
}

// Revisit work which the original completion callback could not finish.
// Never replay an agent for a missing local precondition, consume a draft,
// turn a manual recheck into consent, or publish a PR in this loop.
impl Studio {
    pub fn rechecking_integration(&self, id: &str) -> bool {
        let active = self.executing.lock().contains(id);
        active && (self.db.meta_get(&format!("merge-recheck:{id}")).is_ok_and(|v| v.is_some())
            || self.db.meta_get(&format!("merge-repair:{id}")).ok().flatten()
                .and_then(|raw|serde_json::from_str::<serde_json::Value>(&raw).ok())
                .is_some_and(|v|matches!(v["stage"].as_str(),Some("checking"|"validating"))))
    }

    pub(super) fn integration_candidates(&self, marker: &str) -> Result<Vec<String>> {
        self.db.with(|c| {
            let mut q = c.prepare("SELECT i.id FROM ideas i JOIN workflow_state_v2 w ON w.idea=i.id
                JOIN meta m ON m.key=?1||':'||i.id
                WHERE i.gate='approved' AND w.completed=w.total AND w.total>0
                  AND (?1!='merge-done' OR (i.source IS NOT 'producer-repair'
                    AND NOT EXISTS(SELECT 1 FROM meta WHERE key='repair-draft-link:'||i.id)))
                  AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('main-merge:'||i.id,
                    'main-merge-undone:'||i.id,'discarded:'||i.id,'mags-cancelled:'||i.id,
                    'mags-deleted:'||i.id,'mags-pause:'||i.id,'merge-recheck:'||i.id,
                    'mags-drain:'||i.id) OR (key='merge-repair:'||i.id AND ?1!='hosted-repair-staged'
                      AND CASE WHEN json_valid(value) THEN coalesce(json_extract(value,'$.stage'),'')!='passed'
                        AND NOT (?1='merge-blocked' AND coalesce(json_extract(value,'$.reason'),'')='hosted-checks')
                        ELSE 1 END))
                ORDER BY w.releases DESC,w.downstream DESC,w.affected DESC,i.seq")?;
            let ids=q.query_map([marker], |r| r.get::<_,String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(ids)
        })
    }

    // Generated QA suites use the Quick Edit transport. They still carry
    // the coverage proof and the user's automatic merge policy. Ordinary
    // quick edits, upgrades and previews retain their explicit Apply action.
    pub(super) fn manual_apply_only(&self,id:&str) -> bool {
        self.is_quick_edit(id) && !self.db.idea(id).is_ok_and(|row|
            row.is_some_and(|r| r.source.as_deref()==Some("coverage")))
    }

    pub(super) fn finish_ready(self: &Arc<Self>) -> Result<bool> {
        let Ok(policy) = self.can_automate() else { return Ok(false) };
        if !policy.auto_merge_to_main || self.team_settings().enabled
            || crate::config::account_migration_held(&self.paths.root) { return Ok(false); }
        for id in self.integration_candidates("merge-done")? {
            if self.executing.lock().contains(&id) || self.manual_apply_only(&id)
                || self.db.meta_get(&format!("merge-blocked:{id}"))?.is_some()
                || self.db.manually_paused(&id,None)? || self.budget.blocks_idea(&id)
                || crate::models::auto_merge_blocked(&self.db,&id)
                || !self.qa_allows_automatic_merge(&id) || self.require_upstream_merges(&id).is_err()
                { continue; }
            let Ok(proof) = self.verified(&id) else { continue; };
            let tasks = self.db.tasks(&id)?;
            if qa_hold::require_clear(&tasks).is_err() { continue; }
            let nodes = tasks.into_iter().map(|(node,_,_)| node).collect::<Vec<_>>();
            // Sync constantly changes Studio reports and activity files. Apply
            // the same staged/overlap checks here and under the writer lock.
            let clean = evidence::project_ready(&self.paths.root, proof.inputs.base.parse()?, proof.head.parse()?).is_ok();
            if !autopilot::should_auto_merge(&nodes,&policy,clean)
                || !self.reserve_execution(&id) { continue; }
            let _slot = self.executing_reservation(&id);
            if !self.can_automate()?.auto_merge_to_main || self.db.manually_paused(&id,None)? {
                return Ok(false);
            }
            // merge_to_main rechecks the current tree and proof under the project lock.
            match self.apply_to_main(&id,true) {
                Ok(_) => return Ok(true),
                Err(e) => self.log(Level::Warn,"merge",format!("{id} · {e:#}")),
            }
        }
        Ok(false)
    }

    pub(super) async fn service_integrations(self: &Arc<Self>) -> Result<()> {
        self.stage_pending_review_repairs()?;
        if self.resume_recorded_hosted_verification().await? {
            return Ok(());
        }
        if crate::config::account_migration_held(&self.paths.root) { return Ok(()); }
        for id in self.integration_candidates("hosted-repair-staged")? {
            match self.resume_staged_hosted_repair(&id).await {
                Ok(true) => return Ok(()),
                Ok(false) => (),
                Err(error) => self.log(Level::Warn, "verification", format!("{id} · Staged Unity repair: {error:#}")),
            }
        }
        match self.service_repair_returns() {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) => self.log(Level::Warn, "review", format!("Repair adoption: {error:#}")),
        }
        match self.service_cloud_repair_returns().await {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) => self.log(Level::Warn, "review", format!("Cloud repair adoption: {error:#}")),
        }
        let Ok(policy)=self.can_automate() else { return Ok(()) };
        if self.finish_ready()? { return Ok(()); }
        // Only resume a fully checked, still-pinned candidate held solely for
        // external signatures. The usual merge policy still controls Apply.
        if !policy.stop_on_failure && !self.team_settings().enabled {
            for id in self.integration_candidates("qa-wait-v1")? {
                if self.executing.lock().contains(&id) || self.budget.blocks_idea(&id)
                    || self.manual_apply_only(&id) || crate::models::auto_merge_blocked(&self.db,&id)
                    || self.db.manually_paused(&id,None)? {continue;}
                match self.resume_signed_qa(&id) {
                    Ok(true)=>return Ok(()),
                    Ok(false)=>(),
                    Err(e)=>self.log(Level::Warn,"verification",format!("{id} · Waiting for valid QA evidence. {e:#}")),
                }
            }
        }
        // After a desktop update an existing proof may be stale even on the
        // same Git tip. Do not wait for an unrelated long-lived run to end.
        for id in self.integration_candidates("merge-done")? {
            if self.executing.lock().contains(&id) || self.budget.blocks_idea(&id)
                || self.db.meta_get(&format!("merge-blocked:{id}"))?.is_some()
                || self.db.manually_paused(&id,None)? || self.manual_apply_only(&id)
                || !self.qa_allows_automatic_merge(&id) { continue; }
            if self.advanced_integration(&id).unwrap_or(false)
                && (!self.paths.is_unity_project() || crate::unity::batch_available()?) {
                self.can_automate()?;
                self.clone().check_finished_merge(&id).await?;
                return Ok(());
            }
        }
        self.recheck_legacy_verification().await?;
        if !policy.auto_resolve_conflicts || policy.stop_on_failure || self.team_settings().enabled
            || self.capacity_waiting() || self.parallel.available_permits()==0 { return Ok(()); }
        for id in self.integration_candidates("merge-blocked")? {
            if self.executing.lock().contains(&id) || self.budget.blocks_idea(&id)
                || self.manual_apply_only(&id) || crate::models::auto_merge_blocked(&self.db,&id)
                || self.db.meta_get(&format!("merge-done:{id}"))?.is_some()
                || !self.qa_allows_automatic_merge(&id) { continue; }
            match self.service_hosted_repair(&id).await {
                Ok(true) => return Ok(()),
                Ok(false) => (),
                Err(error) => self.log(Level::Warn, "verification", format!("{id} · Unity repair: {error:#}")),
            }
            let Ok(view) = self.repair_view(&id) else { continue };
            if view.qa || view.at!=0 || view.stage!="blocked" || !matches!(view.reason.as_str(),"conflict"|"edits") { continue; }
            let (Ok(pin), Ok(heads)) = (self.phone_pin(&id), self.reviewed_heads(&id)) else { continue };
            let receipt = planning::digest(&(&view.binding, pin, heads))?;
            let key = format!("repair-poll-v1:{id}");
            if self.db.meta_get(&key)?.as_ref()==Some(&receipt)
                || !self.reserve_execution(&id) { continue; }
            let _slot = self.executing_reservation(&id);
            if !self.can_automate()?.auto_resolve_conflicts || self.db.manually_paused(&id,None)? {
                return Ok(());
            }
            // A second, per-draft receipt in auto_repair_loop guards actual model spend.
            self.db.meta_set(&key,&receipt)?;
            self.log(Level::Info,"merge",format!("{id} · Inspecting an unresolved integration"));
            self.clone().resolve_new_block(&id).await;
            break;
        }
        Ok(())
    }
}
