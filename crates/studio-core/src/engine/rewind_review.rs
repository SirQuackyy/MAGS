//! A checkpoint is local to one Studio and its exact task graph. Opening the
//! review never launches an agent, runs Git helpers, or restores a file.
use super::*;
use crate::db::CheckpointRow;
use anyhow::ensure;
use checkpoint::review::{self, Review};

fn affected(dag: &Dag, task: &str) -> Vec<String> {
    let mut reset = vec![task.to_owned()];
    let mut next = 0;
    while next < reset.len() {
        let current = reset[next].clone();
        for node in dag.nodes() {
            if node.deps.contains(&current) && !reset.contains(&node.id) {
                reset.push(node.id.clone());
            }
        }
        next += 1;
    }
    reset
}

impl Studio {
    fn rewind_context(&self, cp: &CheckpointRow) -> Result<(Role, Vec<String>, String)> {
        let id = &cp.idea_id;
        let idea = self.db.idea(id)?.context("Workflow unavailable.")?;
        ensure!(
            !self
                .shutting_down
                .load(std::sync::atomic::Ordering::Acquire)
                && idea.gate == GateState::Approved
                && self.main_merge_commit(id).is_none()
                && self.db.meta_get(&format!("mags-cancelled:{id}"))?.is_none()
                && self.db.meta_get(&format!("mags-deleted:{id}"))?.is_none()
                && self.db.meta_get(&format!("discarded:{id}"))?.is_none(),
            "Restore requires an approved, active workflow that has not merged into the project."
        );
        ensure!(
            !self.running.lock().iter().any(|(idea, _)| idea == id),
            "Wait for running tasks before restoring."
        );
        let tasks = self.db.tasks(id)?;
        let dag = self.load_dag(id)?;
        let role = dag
            .get(&cp.task_id)
            .context("The checkpoint task no longer exists.")?
            .role;
        let reset = affected(&dag, &cp.task_id);
        let selected = self
            .db
            .checkpoint(cp.id)?
            .context("Checkpoint unavailable.")?;
        ensure!(
            review::same_row(cp, &selected),
            "The checkpoint changed. Refresh before reviewing."
        );
        ensure!(
            dag.nodes()
                .all(|t| !matches!(t.status, TaskStatus::Running | TaskStatus::AwaitingReview))
                && !self.db.review_items(None)?.iter().any(|r| &r.idea_id == id
                    && matches!(r.status, ReviewStatus::Pending | ReviewStatus::SentBack)),
            "Finish active work and outstanding asset decisions before restoring."
        );
        let controls = self.db.meta_get(&format!("mags-control:{id}"))?;
        let fingerprint =
            crate::golden::sha256_hex(&serde_json::to_vec(&(cp, idea, tasks, dag, controls))?);
        Ok((role, reset, fingerprint))
    }

    /// Read only the selected checkpoint in an existing role or task checkout.
    pub fn review_rewind(&self, cp: &CheckpointRow) -> Result<Review> {
        ensure!(
            !self.executing.lock().contains(&cp.idea_id),
            "This workflow is busy."
        );
        let _guard = self.checkout_lock.lock();
        self.inspect_rewind(cp)
    }

    /// Opportunistic, historical observations only. Never queue the paired
    /// report behind a checkout mutation or turn a review into an execution.
    pub(super) fn checkpoint_observation(&self, cp: &CheckpointRow) -> Option<Review> {
        if self.executing.try_lock()?.contains(&cp.idea_id) {
            return None;
        }
        let _guard = self.checkout_lock.try_lock()?;
        let preview = self.inspect_rewind(cp).ok()?;
        let latest = self.db.checkpoint(cp.id).ok()??;
        review::same_row(cp, &latest).then_some(preview)
    }

    fn inspect_rewind(&self, cp: &CheckpointRow) -> Result<Review> {
        let (role, reset, workflow) = self.rewind_context(cp)?;
        let mut preview = review::inspect(&self.paths.root, cp, role, reset, workflow)?;
        preview.integration = self.db.meta_get(&format!("merge-done:{}", cp.idea_id))?;
        preview.read_history(&self.db)?;
        Ok(preview)
    }

    /// Preserve the engine API while requiring the same checkout safety as the desktop.
    pub async fn rewind(self: Arc<Self>, checkpoint_id: i64) -> Result<()> {
        let cp = self
            .db
            .checkpoint(checkpoint_id)?
            .context("Checkpoint not found.")?;
        let shown = Arc::new(self.review_rewind(&cp)?);
        self.rewind_reviewed(shown).await
    }

    /// Consume one exact review. If any step becomes uncertain, the durable
    /// pending ref prevents another restore and no automatic replay is issued.
    pub async fn rewind_reviewed(self: Arc<Self>, shown: Arc<Review>) -> Result<()> {
        self.rewind_reviewed_if(shown, || true).await.map(|_| ())
    }

    /// Recheck a local desktop visit at the last pre-publication boundary.
    /// The predicate must only read ownership. False means no restore began.
    /// It cannot override the workflow, checkpoint or Git checks.
    pub async fn rewind_reviewed_if(
        self: Arc<Self>,
        shown: Arc<Review>,
        allowed: impl FnOnce() -> bool + Send,
    ) -> Result<bool> {
        ensure!(
            shown.blocked.is_none(),
            "Resolve the blockers and inspect the checkpoint again."
        );
        let id = &shown.idea;
        ensure!(
            self.executing.lock().insert(id.clone()),
            "This workflow is already active."
        );
        let reservation = self.executing_reservation(id);
        let cp = self
            .db
            .checkpoint(shown.id)?
            .context("Checkpoint not found.")?;
        ensure!(
            &cp.idea_id == id && cp.task_id == shown.task,
            "The selected task changed."
        );
        {
            let _guard = self.checkout_lock.lock();
            if !shown.publish_if(&self.inspect_rewind(&cp)?, allowed)? {
                return Ok(false);
            }
        }
        // The old integration receipt is no longer authoritative even if
        // the separate thread operation below cannot be acknowledged.
        self.db.meta_delete(&format!("merge-done:{id}"))?;
        let verify_workflow = || -> Result<()> {
            ensure!(
                self.db.meta_get(&format!("merge-done:{id}"))?.is_none()
                    && self.rewind_context(&cp)?.2 == shown.workflow,
                "Workflow changed during restore. No tasks were restarted."
            );
            shown.verify_installed()
        };
        if let Some(plan) = checkpoint::rewind_plan(&cp) {
            let server = self.server().await?;
            verify_workflow()?;
            server
                .thread_revert(&plan.thread_id, &plan.before_turn_id)
                .await
                .context("Thread restore unconfirmed. Inspect before continuing.")?;
        }
        let mut dag = self.load_dag(id)?;
        let tasks = self.db.tasks(id)?;
        verify_workflow()?;
        self.db.with(|db| {
            let tx=db.unchecked_transaction()?;
            for task in &shown.reset {
                let (prior,_,_)=tasks.iter().find(|(t,_,_)|&t.id==task)
                    .ok_or(rusqlite::Error::QueryReturnedNoRows)?;
                let status=serde_json::to_value(prior.status).ok().and_then(|s|s.as_str().map(str::to_owned))
                    .ok_or(rusqlite::Error::InvalidQuery)?;
                let changed=tx.execute(
                    "UPDATE tasks SET status='pending',updated_ms=?3 WHERE idea_id=?1 AND task_id=?2
                     AND status=?4 AND attempts=?5 AND EXISTS (SELECT 1 FROM ideas WHERE id=?1 AND gate='approved')
                     AND NOT EXISTS (SELECT 1 FROM meta WHERE key IN ('mags-cancelled:'||?1,'mags-deleted:'||?1,'discarded:'||?1))",
                     rusqlite::params![id,task,crate::db::now_ms(),status,prior.attempts])?;
                if changed!=1 {
                    return Err(rusqlite::Error::QueryReturnedNoRows);
                }
            }
            // Persist only the old commit ID while resetting the task graph.
            // A still-pending Git marker takes precedence until acknowledgement.
            tx.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2)
                    ON CONFLICT(key) DO UPDATE SET value=excluded.value",
                rusqlite::params![shown.history_key(), &shown.head],
            )?;
            tx.commit()
        })?;
        for task in &shown.reset {
            dag.set_status(task, TaskStatus::Pending);
        }
        shown.acknowledge()?;
        self.log(
            Level::Info,
            "checkpoint",
            format!(
                "Restored {id}/{} to step {}. Prior commit retained at {}.",
                cp.task_id, cp.step, shown.recovery
            ),
        );
        self.emit(StudioEvent::Dag {
            idea: id.clone(),
            nodes: dag.nodes().cloned().collect(),
        });
        drop(reservation);
        tokio::spawn(self.clone().execute(id.clone()));
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
