//! Recovery at a quiescent scheduler boundary. Never invent an accepted asset.
use super::*;

/// Only the final status block is authoritative. A summary may quote an earlier blocker.
pub(super) fn blocked_reason(message: &str) -> Option<String> {
    let mut lines = message.lines().rev();
    let mut notes = None;
    for line in &mut lines {
        let line = line.trim().trim_start_matches(['-', '*', '#', ' ', '`']).replace("**", "");
        let Some((key, value)) = line.split_once(':') else { continue };
        if key.trim().eq_ignore_ascii_case("notes") {
            notes = Some(value.trim().to_owned());
        }
        if !key.trim().eq_ignore_ascii_case("status") { continue; }
        let value = value.trim().trim_matches('`');
        let state = value.split(|c: char| !c.is_ascii_alphabetic() && c != '_').next().unwrap_or("");
        if state.eq_ignore_ascii_case("done") || state.eq_ignore_ascii_case("needs_review") {
            return None;
        }
        if state.eq_ignore_ascii_case("blocked") {
            let detail = value[state.len()..].trim_start_matches([' ', '-', '—', ':', '`']);
            let reason = if detail.is_empty() { notes.unwrap_or_default() } else { detail.to_owned() };
            return Some(if reason.is_empty() { "Agent reported a blocker without a reason".into() } else { reason });
        }
    }
    None
}

impl Studio {
    /// Called only with no running workers and no runnable tasks. Recheck state after
    /// the scheduler's separate task and running-set reads to avoid stale decisions.
    pub(super) fn recover_wait(&self, idea: &str) -> Result<bool> {
        let mut dag = self.load_dag(idea)?;
        let (satisfied, _) = self.satisfied_assets(idea)?;
        if dag.is_finished() || !dag.ready_workers(&satisfied, &HashSet::new()).is_empty() {
            return Ok(true);
        }
        if self.budget.blocks_idea(idea) || dag.nodes().any(|n| matches!(n.status, TaskStatus::Running | TaskStatus::Paused)) {
            return Ok(false);
        }

        // Review can land between the producer's last queue check and its status update.
        let waiting: BTreeSet<_> = dag.nodes().filter(|n| n.status == TaskStatus::AwaitingReview).map(|n| n.role).collect();
        for role in &waiting {
            if self.pending_reviews(idea, *role)? == 0 {
                self.settle_asset_task(idea, *role)?;
                return Ok(true);
            }
        }
        if !waiting.is_empty() { return Ok(false); }

        // A restart between recording failure and cancelling children used to disable Retry forever.
        let broken: Vec<_> = dag.nodes().filter(|n| matches!(n.status, TaskStatus::Failed | TaskStatus::Cancelled))
            .map(|n| n.id.clone()).collect();
        for id in broken {
            let children = dag.cancel_dependents(&id);
            if !children.is_empty() {
                for child in children {
                    self.db.set_task_status(idea, &child, TaskStatus::Cancelled)?;
                }
                return Ok(true);
            }
        }

        let Some(consumer) = dag.nodes().find(|n| matches!(n.status, TaskStatus::Pending | TaskStatus::Ready)
            && n.deps.iter().all(|dep| dag.get(dep).is_some_and(|p| p.status == TaskStatus::Done))) else {
            return Ok(false);
        };
        let Some(asset) = consumer.consumes_assets.iter().find(|a| !satisfied.contains(*a)) else {
            return Ok(false);
        };
        let bp = self.db.idea(idea)?.and_then(|row| row.blueprint).context("Missing workflow plan")?;
        let owner = bp.assets.iter().find(|a| a.id == *asset).map(|a| a.kind.owner());
        let candidates: Vec<_> = dag.nodes().filter(|n| Some(n.role) == owner && n.status == TaskStatus::Done
            && consumer.deps.contains(&n.id)).collect();
        let producer = candidates.iter().copied().find(|n| n.id == *asset || n.detail.contains(asset))
            .or_else(|| candidates.last().copied());
        if let Some(task) = producer {
            if self.pending_reviews(idea, task.role)? > 0 {
                self.db.set_task_status(idea, &task.id, TaskStatus::AwaitingReview)?;
            } else {
                let why = format!("Missing asset {asset} required by {}. Find the existing output and call submit_for_review with assetId={asset}. Do not repeat a paid request.", consumer.id);
                self.db.set_task_summary(idea, &task.id, &why)?;
                self.fail_or_retry(idea, &task.id, &why);
            }
        } else {
            // Re-running a consumer cannot create its own prerequisite. Give a precise
            // diagnostic and terminate this chain rather than busy-waiting indefinitely.
            let why = format!("Missing asset {asset}. The plan needs a producing task for this asset before {}.", consumer.id);
            self.db.set_task_summary(idea, &consumer.id, &why)?;
            self.fail_task(idea, &consumer.id, &why);
        }
        Ok(true)
    }

    pub(super) fn fail_task(&self, idea: &str, task: &str, why: &str) {
        let _ = self.db.set_task_status(idea, task, TaskStatus::Failed);
        self.emit(StudioEvent::Task { idea: idea.into(), task: task.into(), status: TaskStatus::Failed });
        if let Ok(mut dag) = self.load_dag(idea) {
            for d in dag.cancel_dependents(task) {
                let _ = self.db.set_task_status(idea, &d, TaskStatus::Cancelled);
            }
        }
        self.log(Level::Error, "task", format!("{idea}/{task}: {}", tail(why, 600)));
        self.toast("Task failed — intervention needed", &format!("{idea}/{task}: {}", tail(why, 120)));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn final_status_is_distinct_from_quoted_history() {
        assert_eq!(blocked_reason("Previously STATUS: BLOCKED. Works now."), None);
        assert_eq!(blocked_reason("STATUS: BLOCKED\nSTATUS: DONE"), None);
        assert_eq!(blocked_reason("**Status:** blocked — missing bridge"), Some("missing bridge".into()));
        assert_eq!(blocked_reason("STATUS: BLOCKED\nCHANGED: none\nNOTES: sign in"), Some("sign in".into()));
    }

    #[test]
    fn one_worker_per_worktree_keeps_other_roles_parallel() {
        let mut bp = crate::blueprint::tests::sample();
        bp.tasks[2].deps.clear();
        bp.tasks[2].consumes_assets.clear();
        let dag = bp.to_dag().unwrap();
        assert_eq!(dag.ready_workers(&BTreeSet::new(), &HashSet::new()), ["core", "hook"]);
        assert_eq!(dag.ready_workers(&BTreeSet::new(), &HashSet::from(["core".into()])), ["hook"]);
    }

    async fn workflow() -> (tempfile::TempDir, Arc<Studio>, String) {
        let repo = crate::worktree::tests::init_repo();
        let (tx, _rx) = crate::events::channel();
        let mut config = StudioConfig::default();
        config.harness.max_task_retries = 1;
        config.harness.notifications = false;
        let s = Studio::open(repo.path(), config, tx).await.unwrap();
        let bp = crate::blueprint::tests::sample();
        let id = s.db.create_idea("game", "new feature", "Feature", None).unwrap();
        s.db.set_blueprint(&id, &bp).unwrap();
        s.db.set_gate(&id, GateState::Approved).unwrap();
        let mut dag = bp.to_dag().unwrap();
        dag.set_status("core", TaskStatus::Done);
        dag.set_status("hook", TaskStatus::Done);
        s.db.upsert_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>()).unwrap();
        (repo, s, id)
    }

    #[tokio::test]
    async fn missing_asset_retries_producer_with_reason_and_terminates_at_limit() {
        let (_repo, s, id) = workflow().await;
        assert!(s.recover_wait(&id).unwrap());
        let tasks = s.db.tasks(&id).unwrap();
        assert_eq!(tasks[1].0.status, TaskStatus::Pending);
        assert_eq!(tasks[1].0.attempts, 1);
        assert!(tasks[1].2.as_deref().unwrap().contains("assetId=hook-model"));
        s.db.set_task_status(&id, "hook", TaskStatus::Done).unwrap();
        tokio::time::timeout(Duration::from_secs(3), s.clone().execute(id.clone())).await.unwrap();
        let dag = s.load_dag(&id).unwrap();
        assert_eq!(dag.get("hook").unwrap().status, TaskStatus::Failed);
        assert_eq!(dag.get("core").unwrap().status, TaskStatus::Done);
        assert_eq!(dag.get("qa").unwrap().status, TaskStatus::Cancelled);
        assert_eq!(s.db.retry_failed_tasks(&id).unwrap(), 3);
        s.shutdown().await;
    }

    #[tokio::test]
    async fn waiting_for_real_review_never_spends_a_retry_or_bypasses_the_gate() {
        let (repo, s, id) = workflow().await;
        let review = s.db.insert_review_item(&id, Some("hook-model"), crate::blueprint::AssetKind::Model,
            Role::Modeling3d, repo.path(), "_Staging/game/hook.glb", &json!({}), true, "", &[], "h").unwrap();
        assert!(s.recover_wait(&id).unwrap());
        assert!(!s.recover_wait(&id).unwrap());
        let dag = s.load_dag(&id).unwrap();
        assert_eq!(dag.get("hook").unwrap().status, TaskStatus::AwaitingReview);
        assert_eq!(dag.get("hook").unwrap().attempts, 0);
        s.db.decide_review(review, ReviewStatus::Imported, None, Some("Assets/Hook.glb")).unwrap();
        assert!(s.recover_wait(&id).unwrap());
        assert_eq!(s.load_dag(&id).unwrap().ready(&s.satisfied_assets(&id).unwrap().0), ["wire"]);
        s.shutdown().await;
    }

    #[tokio::test]
    async fn interrupted_cancellation_and_orphaned_inputs_settle_instead_of_spinning() {
        let (_repo, s, id) = workflow().await;
        s.db.set_task_status(&id, "core", TaskStatus::Failed).unwrap();
        assert!(s.recover_wait(&id).unwrap());
        assert!(s.load_dag(&id).unwrap().is_finished());
        let mut bp = crate::blueprint::tests::sample();
        bp.tasks.remove(1);
        bp.tasks[1].deps = vec!["core".into()];
        let mut dag = bp.to_dag().unwrap();
        dag.set_status("core", TaskStatus::Done);
        s.db.upsert_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>()).unwrap();
        assert!(s.recover_wait(&id).unwrap());
        let dag = s.load_dag(&id).unwrap();
        assert_eq!(dag.get("wire").unwrap().status, TaskStatus::Failed);
        assert!(dag.is_finished());
        s.shutdown().await;
    }
}
