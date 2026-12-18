//! A prepared source pin is usable only for the lifetime of its verifier.
//! The archived manifest and Git object alone never authorize scheduling.
use super::*;
use crate::config::SourceScheduling;

#[derive(Clone)]
pub(in crate::engine) struct Preparing {
    commit: String,
    compiled: bool,
}

pub(in crate::engine) struct SourceLease<'a> {
    studio: &'a Studio,
    key: (String, String),
}

impl SourceLease<'_> {
    pub(in crate::engine) fn compiled(&self, head: &str) -> Result<()> {
        let mut active = self.studio.preparing.lock();
        let pin = active.get_mut(&self.key).context("Source withdrawn")?;
        ensure!(
            pin.commit == head,
            "Compilation belongs to another source revision"
        );
        pin.compiled = true;
        self.studio.wake.notify_waiters();
        Ok(())
    }
}

impl Drop for SourceLease<'_> {
    fn drop(&mut self) {
        self.studio.preparing.lock().remove(&self.key);
        self.studio.wake.notify_waiters();
    }
}

fn source_contract(c: &blueprint::TaskContract) -> bool {
    !c.targets.is_empty()
        && !c.read_only
        && !c.handoff_review
        && c.checks.iter().all(|v| {
            matches!(
                v.as_str(),
                "changed-files" | "compile" | "edit-mode" | "play-mode"
            )
        })
        && c.inputs.iter().all(|v| v.media == "csharp")
        && c.outputs.iter().all(|v| v.media == "csharp")
}

impl Studio {
    pub(super) fn can_prepare_source(&self, n: &TaskNode, input: &Input) -> bool {
        self.cfg.read().harness.source_scheduling != SourceScheduling::Strict
            && n.role == Role::UnitySystems
            && n.status == TaskStatus::Running
            && input.assets.is_empty()
            && input.outputs.is_empty()
            && source_contract(&input.scope)
            && input.scope.checks.iter().any(|c| c == "changed-files")
            && input
                .scope
                .checks
                .iter()
                .any(|c| matches!(c.as_str(), "compile" | "edit-mode" | "play-mode"))
    }

    pub(super) fn prepare_source(
        &self,
        id: &str,
        n: &TaskNode,
        d: &Delivery,
    ) -> Result<Option<SourceLease<'_>>> {
        let repo = Repository::open(&self.paths.root)?;
        let head = repo.find_commit(d.commit.parse()?)?;
        let base = repo.find_commit(d.input.plan.base.parse()?)?;
        // Check the complete inherited delta. A clean final task alone cannot
        // make a mixed asset, package, symlink or settings change provisional.
        let diff = repo.diff_tree_to_tree(Some(&base.tree()?), Some(&head.tree()?), None)?;
        if diff.deltas().len() == 0
            || !diff.deltas().all(|delta| {
                let f = delta.new_file();
                f.mode() == git2::FileMode::Blob
                    && f.path().and_then(Path::to_str).is_some_and(|p| {
                        p.starts_with("Assets/")
                            && (p.ends_with(".cs") || p.ends_with(".cs.meta"))
                            && d.input.scope.allows(p)
                    })
            })
        {
            return Ok(None);
        }
        let key = (id.to_owned(), n.id.clone());
        let digest = planning::digest(&(id, &n.id, &d.commit))?;
        let name = format!("refs/mags/prepared/{digest}");
        let pin = repo
            .reference(
                &name,
                head.id(),
                false,
                "prepared source awaiting verification",
            )
            .or_else(|error| {
                if error.code() == git2::ErrorCode::Exists {
                    repo.find_reference(&name)
                } else {
                    Err(error)
                }
            })?;
        ensure!(
            pin.target() == Some(head.id()),
            "Prepared reference changed"
        );
        self.db.meta_set(
            &format!("prepared-source-v1:{digest}"),
            &serde_json::to_string(d)?,
        )?;
        let mut active = self.preparing.lock();
        ensure!(!active.contains_key(&key), "Source already verifying");
        active.insert(
            key.clone(),
            Preparing {
                commit: d.commit.clone(),
                compiled: false,
            },
        );
        drop(active);
        self.wake.notify_waiters();
        Ok(Some(SourceLease { studio: self, key }))
    }

    pub(in crate::engine) fn prepared_source(
        &self,
        producer: &str,
        task: &str,
        id: &str,
        consumer: &str,
        label: &str,
    ) -> Result<Option<String>> {
        let mode = self.cfg.read().harness.source_scheduling;
        let key = (producer.to_owned(), task.to_owned());
        let Some(active) = self.preparing.lock().get(&key).cloned() else {
            return Ok(None);
        };
        if mode == SourceScheduling::Strict
            || (mode == SourceScheduling::Balanced && !active.compiled)
        {
            return Ok(None);
        }
        let producer_dag = self.load_dag(producer)?;
        let n = producer_dag.get(task).context("Producer removed")?;
        if n.status != TaskStatus::Running {
            return Ok(None);
        }
        ensure!(
            !self.db.manually_paused(producer, Some(task))?,
            "Producer paused"
        );
        let digest = planning::digest(&(producer, task, &active.commit))?;
        let d: Delivery = serde_json::from_str(
            &self
                .db
                .meta_get(&format!("prepared-source-v1:{digest}"))?
                .context("Missing prepared pin")?,
        )?;
        let repo = Repository::open(&self.paths.root)?;
        let pin = repo.refname_to_id(&format!("refs/mags/prepared/{digest}"))?;
        let branch = self.task_checkout(producer, n)?.1;
        ensure!(
            d.commit == active.commit
                && d.input.task == task
                && pin.to_string() == d.commit
                && repo.find_commit(pin)?.tree_id().to_string() == d.tree
                && repo.refname_to_id(&format!("refs/heads/{branch}"))? == pin
                && self.execution_plan(producer)?.as_ref() == Some(&d.input.plan),
            "Producer changed during verification"
        );
        let owner = self.db.idea(producer)?.context("Missing producer")?;
        ensure!(
            owner.gate == GateState::Approved
                && planning::digest(&owner.blueprint.context("Missing producer plan")?)?
                    == d.input.plan.revision,
            "Producer approval changed"
        );
        let Some(plan) = self.execution_plan(id)? else {
            return Ok(None);
        };
        let row = self.db.idea(id)?.context("Missing consumer")?;
        let bp = row.blueprint.context("Missing consumer plan")?;
        let spec = bp
            .tasks
            .iter()
            .find(|t| t.id == consumer)
            .context("Missing consumer task")?;
        if row.gate != GateState::Approved
            || planning::digest(&bp)? != plan.revision
            || plan.base != d.input.plan.base
            || spec.role != Role::UnitySystems
            || !spec.produces_assets.is_empty()
            || !spec.consumes_assets.is_empty()
            || !source_contract(&spec.contract)
            || !spec.contract.wait_for.contains(&format!("source:{label}"))
            || spec.contract.targets.iter().any(|a| {
                d.input.scope.targets.iter().any(|b| {
                    let (a, b) = (a.to_lowercase(), b.to_lowercase());
                    a == b
                        || a.ends_with('/') && b.starts_with(&a)
                        || b.ends_with('/') && a.starts_with(&b)
                        || a == format!("{b}.meta")
                        || b == format!("{a}.meta")
                })
            })
        {
            return Ok(None);
        }
        ensure!(
            self.preparing
                .lock()
                .get(&key)
                .is_some_and(|p| p.commit == d.commit),
            "Source withdrawn"
        );
        Ok(Some(d.commit))
    }
}
