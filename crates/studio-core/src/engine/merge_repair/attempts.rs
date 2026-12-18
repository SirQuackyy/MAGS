//! Durable automatic-attempt receipts are deliberately less specific than
//! authorization. A repeated collision stops agent spending. It can never
//! authorize a choice, reapply an old draft, or advance a Git reference.
use super::*;
use std::collections::BTreeMap;

impl Studio {
    pub(super) fn repair_dependencies(&self, id: &str) -> Result<String> {
        // Probe the two exact receipt keys per task. This check runs before
        // agent turns and approval, so never scan unrelated project history.
        let receipts = self.db.with(|conn| {
            let mut q = conn.prepare(
                "SELECT t.task_id,o.value,c.value FROM tasks t
                LEFT JOIN meta o ON o.key='output-v1:'||t.idea_id||':'||t.task_id
                LEFT JOIN meta c ON c.key='cross-input-v1:'||t.idea_id||'/'||t.task_id
                WHERE t.idea_id=?1 ORDER BY t.task_id",
            )?;
            let rows = q.query_map([id], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, Option<String>>(2)?,
                ))
            })?;
            rows.collect::<rusqlite::Result<Vec<_>>>()
        })?;
        let mut tasks = self.db.tasks(id)?;
        tasks.sort_by(|a, b| a.0.id.cmp(&b.0.id));
        planning::digest(&(
            tasks,
            receipts,
            self.db.meta_get(&format!("task-links-v1:{id}"))?,
        ))
    }

    fn conflict_attempt_key(&self, plan: &mut RepairView, policy: &str) -> Result<String> {
        let id = plan.id.clone();
        let (branch, base, _): (String, String, String) =
            serde_json::from_str(&self.phone_pin(&id)?)?;
        let mut tips = BTreeMap::new();
        let repo = Repository::open(&self.paths.root)?;
        for (node, _, _) in self.db.tasks(&id)? {
            if !node.role.needs_worktree()
                && !crate::coordination::admission::needs_doc_checkout(&node)
            {
                continue;
            }
            let (_, name) = self.task_checkout(&id, &node)?;
            let head = repo
                .find_reference(&format!("refs/heads/{name}"))?
                .peel_to_commit()?;
            // Standalone worktrees have a committed delivery. A shared role
            // tip can itself be a synthetic merge of completed siblings.
            let version = if name == worktree::role_branch(&id, node.role) {
                head.tree_id().to_string()
            } else {
                head.id().to_string()
            };
            tips.insert(node.id, (name, version));
        }
        let collisions = self.automatic_conflicts(plan)?;
        planning::digest(&(
            "conflict-set-v1",
            &id,
            &branch,
            &base,
            policy,
            self.repair_dependencies(&id)?,
            tips,
            collisions,
        ))
    }

    pub(super) fn claim_automatic_repair(&self, before: &mut RepairView) -> Result<()> {
        let id = before.id.clone();
        ensure!(
            !before.files.is_empty(),
            "No resolvable files. Refresh the merge checks."
        );
        let policy = self.repair_policy(&id)?;
        let old = digest(&serde_json::to_string(&(
            self.phone_pin(&id)?,
            self.reviewed_heads(&id)?,
            &before.files,
            &policy,
        ))?);
        let stable = if before.reason == "conflict" {
            self.conflict_attempt_key(before, &policy)?
        } else {
            planning::digest(&("edits-v1", &old, self.repair_dependencies(&id)?))?
        };
        // Record the expanded group only while the strict checkout, policy,
        // task receipts and ordered sources all still match this inspection.
        let fresh = self.scan_repair(&id)?;
        ensure!(
            fresh.snapshot == before.snapshot,
            "Changed during conflict inspection"
        );
        self.check_expansion(before, &fresh)?;
        let latest = format!("merge-ai-attempt:{id}");
        let legacy = format!("merge-attempt-v2:{id}:{old}");
        let group = format!("merge-attempt-v3:{id}:{stable}");
        let allowed=self.db.with(|conn| {
            let tx=conn.unchecked_transaction()?;
            // Only one desktop process may claim a group. Keep legacy keys so
            // an older app cannot retry this exact checkout after a rollback.
            let first=tx.execute("INSERT OR IGNORE INTO meta(key,value) VALUES(?1,'started')",[&group])?==1;
            if !first {return Ok(false);}
            let legacy_attempt:bool=tx.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM meta WHERE key=?1 AND value='covered-v3')
                 AND EXISTS(SELECT 1 FROM meta WHERE key=?1 OR (key=?2 AND value=?3))",
                [&legacy,&latest,&old],|row|row.get(0))?;
            // Once migrated, use the full v3 dependency digest. The older
            // fingerprint did not include upstream receipts or graph edges.
            tx.execute("INSERT INTO meta(key,value) VALUES(?1,'covered-v3') ON CONFLICT(key) DO UPDATE SET value=excluded.value",[&legacy])?;
            if !legacy_attempt {
                tx.execute("INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[&latest,&old])?;
            }
            tx.commit()?;
            Ok(!legacy_attempt)
        })?;
        if !allowed {
            before.validation.push("Automatic repair already tried these file versions. Review the affected files, give the agent new context, or change a source or dependency before rechecking.".into());
            before.mark("inspected");
            self.save_repair(before)?;
            bail!("Repeated conflict. Review the files or provide new context.");
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::super::tests::{fixture, SCRIPT};
    use super::*;
    use crate::worktree::commit_all;

    #[tokio::test]
    async fn same_collision_across_task_and_candidate_stops_before_another_agent() -> Result<()> {
        let (_tmp, s, id, role, task) = fixture().await;
        commit_all(&role, "role changes")?;
        let candidate = s.worktrees.candidate(&id)?.path;
        let block = format!("merge-blocked:{id}");
        s.db.meta_set(
            &block,
            "Task integration paused. Conflict integrating move into unity-systems: A.cs",
        )?;
        let mut task_view = s.scan_repair(&id)?;
        assert_eq!(task_view.task, "move");
        s.claim_automatic_repair(&mut task_view)?;
        let attempts = s.db.tasks(&id)?[0].0.attempts;
        // Reconstruct an integration attempt with the same base and reversed
        // source blobs. The synthetic commit, queue text and role all differ.
        std::fs::write(candidate.join(SCRIPT), std::fs::read(task.join(SCRIPT))?)?;
        commit_all(&candidate, "private candidate, built from completed task")?;
        s.db.meta_set(&block, "merged 0 branches; conflicts: role at A.cs")?;
        s.db.meta_set(&format!("merge-ai-attempt:{id}"), "an-intervening-attempt")?;
        let mut integration = s.scan_repair(&id)?;
        assert_eq!(integration.role, "integration");
        assert_ne!(integration.snapshot, task_view.snapshot);
        assert_eq!(integration.files[0].local, task_view.files[0].committed);
        assert_eq!(integration.files[0].committed, task_view.files[0].local);
        let err = s.claim_automatic_repair(&mut integration).unwrap_err();
        assert!(err.to_string().contains("Repeated conflict"), "{err:#}");
        let visible = s.repair_view(&id)?;
        assert!(visible.validation.iter().any(|v| v.contains("new context")));
        assert!(visible.draft.is_none());
        assert_eq!(
            s.db.meta_prefixed(&format!("merge-attempt-v3:{id}:"))?
                .len(),
            1
        );
        assert_eq!(s.db.tasks(&id)?[0].0.attempts, attempts);
        assert!(s.main_merge_commit(&id).is_none());
        s.shutdown().await;
        Ok(())
    }

    #[tokio::test]
    async fn stale_review_never_spends_and_changed_dependency_can_unblock_repair() -> Result<()> {
        let (_tmp, s, id, role, _task) = fixture().await;
        commit_all(&role, "role changes")?;
        s.db.meta_set(
            &format!("merge-blocked:{id}"),
            "Task integration paused. Conflict integrating move into unity-systems: A.cs",
        )?;
        let mut initial = s.scan_repair(&id)?;
        s.claim_automatic_repair(&mut initial)?;
        let receipt = format!("cross-input-v1:{id}/move");
        s.db.meta_set(&receipt, r#"{"source":"updated"}"#)?;
        assert!(s
            .claim_automatic_repair(&mut initial)
            .unwrap_err()
            .to_string()
            .contains("Changed during"));
        assert_eq!(
            s.db.meta_prefixed(&format!("merge-attempt-v3:{id}:"))?
                .len(),
            1
        );
        let mut current = s.scan_repair(&id)?;
        assert_ne!(current.snapshot, initial.snapshot);
        s.claim_automatic_repair(&mut current)?;
        assert_eq!(
            s.db.meta_prefixed(&format!("merge-attempt-v3:{id}:"))?
                .len(),
            2
        );
        s.db.meta_delete(&receipt)?;
        let mut restored = s.scan_repair(&id)?;
        assert!(s.claim_automatic_repair(&mut restored).is_err());
        s.shutdown().await;
        Ok(())
    }
}
