//! Waiting on an offline QA machine must not regenerate the candidate, replay
//! Unity, or resubmit completed work. Persist only the inputs to publication.
//! A wake-up gets the same project lock and all normal publication checks.
use super::*;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    inputs: Inputs,
    head: String,
    checks: Vec<merge_checks::Check>,
    runs: Vec<verification::Run>,
    failure: String,
}

impl Studio {
    pub(super) fn save_qa_wait(
        &self,
        id: &str,
        inputs: &Inputs,
        head: &str,
        checks: &[merge_checks::Check],
        runs: &[verification::Run],
        err: &anyhow::Error,
    ) -> Result<()> {
        let key = format!("qa-wait-v1:{id}");
        if !err.is::<verification::WaitingForSignatures>() {
            self.db.meta_delete(&key)?;
            return Ok(());
        }
        let message = format!("Could not publish the checked candidate. {err:#}");
        let pending = Pending {
            inputs: inputs.clone(),
            head: head.to_owned(),
            checks: checks.to_vec(),
            runs: runs.to_vec(),
            failure: crate::phone_assets::digest(&message),
        };
        self.db.meta_set(&key, &serde_json::to_string(&pending)?)
    }

    pub(in crate::engine) fn resume_signed_qa(self: &Arc<Self>, id: &str) -> Result<bool> {
        let key = format!("qa-wait-v1:{id}");
        let Some(raw) = self.db.meta_get(&key)? else {
            return Ok(false);
        };
        let pending: Pending = serde_json::from_str(&raw)?;
        let Some(reason) = self.db.meta_get(&format!("merge-blocked:{id}"))? else {
            return Ok(false);
        };
        if crate::phone_assets::digest(&reason) != pending.failure
            || !merge_checks::complete(&pending.checks)
            || !self
                .signed_qa_arrived(
                    id,
                    &pending.head,
                    &pending.runs,
                    &pending.inputs.acceptance_scope()?,
                )
                .unwrap_or(false)
            || !self.reserve_execution(id)
        {
            return Ok(false);
        }
        let _execution = self.executing_reservation(id);
        let _queue = self.write_guard(&format!("queue-{id}"))?;
        let policy = self.can_automate()?;
        if policy.stop_on_failure
            || self.team_settings().enabled
            || self.budget.blocks_idea(id)
            || self.db.manually_paused(id, None)?
            || crate::config::account_migration_held(&self.paths.root)
            || !self
                .db
                .idea(id)?
                .is_some_and(|row| row.gate == GateState::Approved)
            || self.main_merge_commit(id).is_some()
            || self.db.meta_get(&key)? != Some(raw)
            || self.db.meta_get(&format!("merge-blocked:{id}"))? != Some(reason)
            || self.db.meta_get(&format!("private-head:{id}"))?.as_ref() != Some(&pending.head)
        {
            return Ok(false);
        }
        for hold in [
            "mags-deleted",
            "mags-cancelled",
            "discarded",
            "main-merge-undone",
            "merge-recheck",
            "merge-repair",
        ] {
            if self.db.meta_get(&format!("{hold}:{id}"))?.is_some() {
                return Ok(false);
            }
        }
        // Read the exact existing checkout. Never recreate a deleted worktree,
        // reset a branch, or materialize developer changes in this recovery path.
        let name = format!("candidate-{id}");
        let candidate = WorktreeInfo {
            path: self.worktrees.path_for(&name),
            name,
            branch: format!("studio/{id}/candidate"),
            created: false,
            package_cache_linked: false,
        };
        let current = self.checked_inputs_at_head(id)?;
        // Also recover a crash after promotion but before saving the receipt.
        let mut expected = pending.inputs;
        if current.green == pending.head {
            expected.green = pending.head.clone();
        }
        if current != expected || self.inspect_candidate(id, &candidate, &expected)? != pending.head
        {
            return Ok(false);
        }
        self.require_upstream_merges(id)?;
        let (checked, pin) = self.publish_candidate(
            id,
            &candidate,
            &expected,
            &pending.head,
            &pending.checks,
            super::ExecutableEvidence::Local(pending.runs),
        )?;
        self.remember_checks(id, checked, Some(pin), None, pending.checks);
        self.emit(StudioEvent::MergeQueue{idea:id.into(),ok:true,message:
            "Signed QA evidence received. Revalidated the original candidate and completed checks.".into()});
        if let Ok(diff) = self.feature_diff(id) {
            self.emit(StudioEvent::DiffReady {
                idea: id.into(),
                quick: self.is_quick_edit(id),
                diff,
            });
        }
        self.db.meta_delete(&key)?;
        Ok(true)
    }
}
