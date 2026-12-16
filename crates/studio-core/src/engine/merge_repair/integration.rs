//! Role integration is a separate stage after completed tasks are collected.
//! Reconstruct the pending inputs from the DAG and the pinned repository,
//! never from branch names, paths or commands in a human-readable error.
use super::*;

type IntegrationInputs = (PathBuf, String, Vec<Role>, Vec<(Role, String)>);

impl Studio {
    pub(super) fn integration_inputs(&self, id: &str) -> Result<IntegrationInputs> {
        let root = self.worktrees.path_for(&format!("integration-{id}"));
        let repo = Repository::open(&root)?;
        ensure!(
            repo.is_worktree()
                && repo.state() == RepositoryState::Clean
                && repo.head()?.shorthand()? == worktree::integration_branch(id)
                && git(
                    &root,
                    &[
                        "--no-optional-locks",
                        "status",
                        "--porcelain=v1",
                        "--untracked-files=all"
                    ]
                )?
                .is_empty(),
            "Save changes and finish pending Git operations in the integration checkout"
        );
        let parent = repo.head()?.peel_to_commit()?;
        let dag = self.load_dag(id)?;
        let mut roles = vec![];
        let mut pending = vec![];
        let mut seen = BTreeSet::new();
        for key in dag.topo_order() {
            let node = dag.get(&key).context("Missing role task")?;
            ensure!(node.status == TaskStatus::Done, "Unfinished task");
            let role = node.role;
            if !role.needs_worktree() || roles.contains(&role) {
                continue;
            }
            let folder = self.worktrees.path_for(&format!("{}-{id}", role.dir()));
            if !folder.exists() {
                continue;
            }
            let branch = worktree::role_branch(id, role);
            let incoming = repo
                .find_branch(&branch, git2::BranchType::Local)?
                .get()
                .peel_to_commit()?;
            ensure!(
                Repository::open(&folder)?.head()?.shorthand()? == branch,
                "Role checkout changed"
            );
            if incoming.id() == parent.id()
                || repo.graph_descendant_of(parent.id(), incoming.id())?
            {
                roles.push(role);
                continue;
            }
            // The queue can skip roles that failed an earlier scope audit. Do
            // not treat a clean, unmerged role as a conflict or accept it here.
            if repo
                .merge_commits(&parent, &incoming, None)?
                .has_conflicts()
            {
                roles.push(role);
                if seen.insert(incoming.id()) {
                    pending.push((role, incoming.id().to_string()));
                }
            }
        }
        Ok((root, parent.id().to_string(), roles, pending))
    }

    pub(super) fn project_target(&self, id: &str) -> Result<String> {
        let (branch, base, head): (String, String, String) =
            serde_json::from_str(&self.phone_pin(id)?)?;
        ensure!(
            !branch.starts_with("studio/") && base != head,
            "Select a project branch"
        );
        let repo = Repository::open(&self.paths.root)?;
        ensure!(
            repo.merge_commits(
                &repo.find_commit(head.parse()?)?,
                &repo.find_commit(base.parse()?)?,
                None
            )?
            .has_conflicts(),
            "No pending project conflicts. Refresh merge checks."
        );
        Ok(base)
    }

    pub(super) fn inspect_integration(&self, v: &mut RepairView) -> Result<()> {
        let (root, _, owners, pending) = self.integration_inputs(&v.id)?;
        let (task, head) = if let Some((role, head)) = pending.first() {
            (role.dir(), head.clone())
        } else {
            ("project-base", self.project_target(&v.id)?)
        };
        v.role = "integration".into();
        v.task = task.into();
        v.files = conflicted(&root, &head, &v.role, None)?;
        ensure!(
            v.files
                .iter()
                .all(|f| owners.iter().any(|r| draft::eligible(&f.path, *r, &v.id))),
            "A conflict is outside the participating roles' allowed paths"
        );
        v.validation.push(format!(
            "Integration and {} changed the same files. The earlier task merges are saved.",
            task
        ));
        Ok(())
    }

    pub(super) fn with_inspection(&self, prior: RepairView) -> RepairView {
        match self.scan_repair(&prior.id) {
            Ok(mut next) if next.binding == prior.binding && !next.files.is_empty() => {
                next.backup = prior.backup;
                next
            }
            _ => prior,
        }
    }

    // A previous client could save stage=inspected with zero files even
    // though Git had reported role conflicts. Restore the inspection only.
    // This runs under the project lease, before pollers or remote commands.
    pub(in crate::engine) fn recover_empty_inspections(&self) {
        let rows = self.db.with(|c| {
            let mut q = c.prepare("SELECT value FROM meta WHERE key LIKE 'merge-repair:%' AND EXISTS (SELECT 1 FROM meta m WHERE m.key='merge-blocked:'||substr(meta.key,14))")?;
            let data = q.query_map([], |r|r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(data)
        });
        for raw in rows.unwrap_or_default() {
            let Ok(prior) = serde_json::from_str::<RepairView>(&raw) else {
                continue;
            };
            if !matches!(prior.stage.as_str(), "inspected" | "remaining")
                || prior.reason != "conflict"
                || !prior.files.is_empty()
                || prior.draft.is_some()
                || !prior.role.is_empty()
            {
                continue;
            }
            let v = self.with_inspection(prior);
            if !v.files.is_empty() {
                if let Err(e) = self.save_repair(&v) {
                    self.log(
                        Level::Warn,
                        "merge",
                        format!("Could not refresh role conflicts: {e:#}"),
                    );
                }
            }
        }
    }
}
