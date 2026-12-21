//! Compose from the saved QA revision without declaring destination history
//! merged. Only the exact projected changes cross from the original branch.
//! Integration still has to reconcile the two histories in the merge queue.
use super::*;
use crate::db::retained::RetainedSource;

impl Studio {
    pub(in crate::engine) fn retained_source(
        &self,
        id: &str,
        task: &str,
    ) -> Result<Option<RetainedSource>> {
        self.db.with(|c| Ok(RetainedSource::read(c, id, task)))?
    }

    pub(super) fn retained_snapshot(
        &self,
        op: &RetainedSource,
        repo: &Repository,
        n: &TaskNode,
        plan: &Plan,
        producers: &[(TaskNode, Delivery)],
        pins: &BTreeMap<String, String>,
    ) -> Result<String> {
        self.db.with(|c| Ok(op.verify(c, repo)))??;
        ensure!(
            op.base == plan.base
                && op.revision == plan.revision
                && pins.len() == producers.len()
                && n.deps.len() == producers.len()
                && self
                    .remote_runner_for_task(&op.idea, &n.id, n.role)
                    .is_none(),
            "Isolated repair requires the approved local checkout and original prerequisites"
        );
        let mut next = repo.find_commit(op.source.parse()?)?;
        for layer in &op.layers {
            if let Some(pin) = pins.get(&layer.task) {
                ensure!(pin == &layer.output, "Retained producer changed");
                next = repo.find_commit(layer.projected.parse()?)?;
            }
        }
        for (producer, out) in producers {
            if op.layers.iter().any(|l| l.task == producer.id) {
                continue;
            }
            ensure!(
                out.input.retained.as_ref() == Some(op)
                    && pins.get(&producer.id) == Some(&out.commit),
                "Producer did not use the same isolated source"
            );
            let prev = repo.find_commit(out.commit.parse()?)?;
            ensure!(
                repo.graph_descendant_of(prev.id(), op.source.parse()?)?,
                "Producer no longer contains the retained source"
            );
            if next.id() == prev.id() || repo.graph_descendant_of(next.id(), prev.id())? {
                continue;
            }
            if repo.graph_descendant_of(prev.id(), next.id())? {
                next = prev;
                continue;
            }
            let mut index = repo.merge_commits(&next, &prev, None)?;
            ensure!(
                !index.has_conflicts(),
                "Conflicting isolated outputs. Review before dispatch."
            );
            let tree = repo.find_tree(index.write_tree_to(repo)?)?;
            let sig = prev.committer();
            let oid = repo.commit(
                None,
                &sig,
                &sig,
                &format!("Compose sealed input {} for {}", producer.id, n.id),
                &tree,
                &[&next, &prev],
            )?;
            next = repo.find_commit(oid)?;
        }
        Ok(next.id().to_string())
    }

    pub(super) fn check_displaced_input(
        &self,
        op: &RetainedSource,
        n: &TaskNode,
        prior: &Input,
    ) -> Result<()> {
        let name = WorktreeManager::task_name(&op.idea, n.role, &n.id);
        let wt = self.worktrees.path_for(&name);
        let r = Repository::open(&wt)?;
        ensure!(n.id==op.root && prior.snapshot==op.prior && prior.retained.is_none()
            && r.is_worktree() && r.commondir().canonicalize()?==Repository::open(&self.paths.root)?.commondir().canonicalize()?
            && r.head()?.shorthand()? == format!("studio/{}/{}",op.idea,name)
            && r.head()?.peel_to_commit()?.id().to_string()==op.prior
            && r.state()==git2::RepositoryState::Clean
            && git(&wt,&["status","--porcelain","--untracked-files=all"])?.is_empty(),
            "The original task has new work. Preserve it before switching the implementation checkout.");
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::retained::Layer;
    use crate::worktree::{commit_all, tests::init_repo};
    use std::fs;

    #[tokio::test]
    async fn isolated_repair_preserves_old_receipts_and_never_claims_destination_ancestry(
    ) -> Result<()> {
        let dir = init_repo();
        let root = dir.path();
        let file = "Assets/_Project/Scripts/A.cs";
        let extra = "Assets/_Project/Scripts/Extra.cs";
        git(root, &["switch", "-c", "saved"])?;
        fs::write(root.join("original-proof"), "qa")?;
        let source = commit_all(root, "Saved QA source")?.unwrap();
        let tree = git(root, &["rev-parse", "HEAD^{tree}"])?.trim().to_owned();
        fs::write(root.join(file), "class Confirmed {}\n")?;
        let projected = commit_all(root, "Same approved change")?.unwrap();
        fs::write(root.join("wrong"), "extra")?;
        let wrong = commit_all(root, "Unrelated work")?.unwrap();
        git(root, &["switch", "main"])?;
        fs::write(root.join("new-destination"), "local")?;
        let destination = commit_all(root, "Newer destination")?.unwrap();
        let (tx, _rx) = crate::events::channel();
        let s = Studio::open_for_review(root, StudioConfig::default(), tx)?;
        let id =
            s.db.create_idea("Isolated repair", "Source", "Full-Feature", None)?;
        let mut bp = crate::blueprint::tests::sample();
        bp.assets.clear();
        bp.test_plan.clear();
        bp.tasks.truncate(1);
        bp.tasks[0].detail = format!("Use saved QA source {source} for the isolated repair");
        bp.tasks[0].contract = blueprint::TaskContract {
            targets: vec![file.into()],
            required_files: vec![file.into()],
            checks: vec!["changed-files".into()],
            ..Default::default()
        };
        let mut consumer = bp.tasks[0].clone();
        consumer.deps = vec!["core".into()];
        consumer.id = "repair".into();
        consumer.contract.targets = vec![extra.into()];
        consumer.contract.required_files = vec![extra.into()];
        let mut later = consumer.clone();
        later.id = "review".into();
        later.role = Role::QaTelemetry;
        later.deps.push("repair".into());
        bp.tasks.extend([consumer, later]);
        s.db.set_blueprint(&id, &bp)?;
        s.db.set_gate(&id, GateState::Approved)?;
        let dag = bp.to_dag()?;
        s.db.save_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>(), None)?;
        s.worktrees.ensure_integration_branch(&id)?;
        s.bind_plan(&id, &bp)?;
        let plan = s.execution_plan(&id)?.unwrap();
        let mut core = dag.get("core").unwrap().clone();
        assert!(s.db.reserve_task(&id, &core.id)?);
        core.status = TaskStatus::Running;
        let producer = s.snapshot(&id, &core, &bp, plan.clone())?;
        fs::write(producer.join(file), "class Confirmed {}\n")?;
        let output = commit_all(&producer, "Sealed delivery")?.unwrap();
        s.seal_delivery(&id, &core, &producer, "Ready").await?;
        let mut n = dag.get("repair").unwrap().clone();
        let old = s.snapshot(&id, &n, &bp, plan.clone())?;
        let prior = git(&old, &["rev-parse", "HEAD"])?.trim().to_owned();
        s.db.set_task_status(&id, &n.id, TaskStatus::Failed)?;
        s.db.set_task_status(&id, "review", TaskStatus::Cancelled)?;
        let mut spec = RetainedSource {
            idea: id.clone(),
            root: n.id.clone(),
            base: plan.base.clone(),
            revision: plan.revision.clone(),
            prior: prior.clone(),
            source,
            tree,
            layers: vec![Layer {
                task: "core".into(),
                output: output.clone(),
                projected: wrong,
            }],
            tasks: BTreeSet::from([n.id.clone(), "review".into()]),
        };
        let retry =
            s.db.branch_retry_plan(&id, &n.id)?
                .context("Missing retry")?;
        let repo = Repository::open(root)?;
        assert!(s
            .db
            .retry_retained(&repo, &spec, "test", &retry.revision)
            .is_err());
        assert!(s.retained_source(&id, &n.id)?.is_none());
        spec.layers[0].projected = projected.clone();
        assert_eq!(
            s.db.retry_retained(&repo, &spec, "test", &retry.revision)?,
            2
        );
        assert_eq!(
            s.db.retry_retained(&repo, &spec, "test", &retry.revision)?,
            0
        );
        assert!(s.db.reserve_task(&id, &n.id)?);
        n.status = TaskStatus::Running;
        fs::write(old.join("unsaved"), "user")?;
        assert!(s.snapshot(&id, &n, &bp, plan.clone()).is_err());
        fs::remove_file(old.join("unsaved"))?;
        let original = s.db.meta_get(&format!("inputs-v1:{id}:{}", n.id))?.unwrap();
        let history = format!(
            "retained-input-history-v1:{id}:{}:{}",
            n.id,
            planning::digest(&original)?
        );
        s.db.meta_set(&history, "other")?;
        assert!(s.snapshot(&id, &n, &bp, plan.clone()).is_err());
        assert_eq!(
            s.db.meta_get(&format!("inputs-v1:{id}:{}", n.id))?.unwrap(),
            original
        );
        s.db.meta_delete(&history)?;
        let fresh = s.snapshot(&id, &n, &bp, plan.clone())?;
        assert_eq!(s.db.meta_get(&history)?.unwrap(), original);
        let key = format!("task-tree:{id}:{}", n.id);
        let binding = s.db.meta_get(&key)?.unwrap();
        s.db.meta_set(&key, "displaced")?;
        assert!(s.task_checkout(&id, &n).is_err());
        s.db.meta_set(&key, &binding)?;
        assert_ne!(old, fresh);
        assert_eq!(git(&old, &["rev-parse", "HEAD"])?.trim(), prior);
        assert_eq!(git(&fresh, &["rev-parse", "HEAD"])?.trim(), projected);
        assert_eq!(s.task_checkout(&id, &n)?.0, fresh);
        assert_eq!(s.snapshot(&id, &n, &bp, plan.clone())?, fresh);
        assert!(fresh.join("original-proof").is_file() && !fresh.join("new-destination").exists());
        assert!(!repo.graph_descendant_of(projected.parse()?, destination.parse()?)?);
        assert_eq!(s.delivery(&id, "core")?.unwrap().commit, output);
        fs::write(fresh.join(extra), "class Fixed {}\n")?;
        let repair = commit_all(&fresh, "Isolated repair")?.unwrap();
        s.seal_delivery(&id, &n, &fresh, "Ready").await?;
        let review = s.snapshot(&id, dag.get("review").unwrap(), &bp, plan)?;
        assert_eq!(git(&review, &["rev-parse", "HEAD"])?.trim(), repair);
        assert_eq!(git(root, &["rev-parse", "HEAD"])?.trim(), destination);
        assert_eq!(fs::read_to_string(root.join("new-destination"))?, "local");
        Ok(())
    }
}
