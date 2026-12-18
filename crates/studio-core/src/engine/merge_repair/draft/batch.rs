//! Build a deterministic preview of the remaining completed task tips in this
//! role. No worktree, branch, index on disk or user settings change here.
//! A temporary blob selected to continue a merge is never a resolution.
use super::*;
use std::collections::BTreeSet;

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Batch {
    pub tasks: Vec<(String, String)>,
    pub original: usize,
    pub variants: BTreeMap<String, Vec<String>>,
    pub candidate: String,
}
// Billing/retry identity only. A private candidate may be reconstructed as a
// new commit, or Git may encounter the same pair with ours and theirs swapped.
// Keep the base and modes, but never use this order-independent key to apply
// a patch. Approval always requires the stricter ordered repair snapshot.
fn collision(c: &git2::IndexConflict) -> Result<String> {
    let entry = |e: &git2::IndexEntry| (e.path.clone(), e.mode, e.id.to_string());
    let mut sides = [c.our.as_ref().map(entry), c.their.as_ref().map(entry)];
    sides.sort();
    planning::digest(&(c.ancestor.as_ref().map(entry), sides))
}

impl Studio {
    pub(in crate::engine::merge_repair) fn expand_review(
        &self,
        plan: &mut RepairView,
    ) -> Result<()> {
        self.expand_traced(plan, None, false)
    }

    pub(in crate::engine::merge_repair) fn automatic_conflicts(
        &self,
        plan: &mut RepairView,
    ) -> Result<BTreeSet<String>> {
        let mut rows = BTreeSet::new();
        self.expand_traced(plan, Some(&mut rows), false)?;
        ensure!(
            !rows.is_empty(),
            "No current Git conflict. Refresh the merge checks."
        );
        Ok(rows)
    }

    pub(super) fn expand_traced(
        &self,
        plan: &mut RepairView,
        mut trace: Option<&mut BTreeSet<String>>,
        single_only: bool,
    ) -> Result<()> {
        let mut original = plan.clone();
        if let Some(batch) = original.batch.take() {
            ensure!(batch.original <= original.files.len(), "Incomplete review");
            original.files.truncate(batch.original);
        }
        let pair = self.single_pair(&original)?;
        let repo = Repository::open(&pair.root)?;
        let dag = self.load_dag(&plan.id)?;
        let parent = repo.find_commit(pair.parent.parse()?)?;
        let mut tasks = vec![];
        let mut seen = BTreeSet::new();
        if plan.role == "integration" && plan.task == "project-base" {
            ensure!(
                plan.batch.is_none(),
                "Project base must be reviewed separately"
            );
            tasks.push((pair.task.clone(), pair.incoming.clone()));
        } else if plan.role == "integration" {
            let (_, _, _, pending) = self.integration_inputs(&plan.id)?;
            tasks.extend(
                pending
                    .into_iter()
                    .map(|(r, oid)| (r.dir().to_owned(), oid)),
            );
        } else {
            for id in dag.topo_order() {
                let node = dag.get(&id).context("Unknown task")?;
                if node.role != pair.role {
                    continue;
                }
                ensure!(node.status == TaskStatus::Done, "Unfinished task");
                let (_, branch) = self.task_checkout(&plan.id, node)?;
                let head = repo
                    .find_branch(&branch, git2::BranchType::Local)?
                    .get()
                    .peel_to_commit()?
                    .id();
                if head == parent.id()
                    || repo.graph_descendant_of(parent.id(), head)?
                    || !seen.insert(head)
                {
                    continue;
                }
                tasks.push((id, head.to_string()));
            }
        }
        ensure!(
            tasks.first() == Some(&(pair.task.clone(), pair.incoming.clone())),
            "Next task changed"
        );
        // A whole-side selection cannot silently choose among more than
        // two versions. Refuse before creating a synthetic merge tree.
        ensure!(!single_only || tasks.len() == 1, "Review all contributing branches together");
        if tasks.len() < 2 {
            ensure!(plan.batch.is_none(), "Task group changed");
            if let Some(rows) = trace {
                let incoming = repo.find_commit(pair.incoming.parse()?)?;
                let index = repo.merge_commits(&parent, &incoming, None)?;
                for c in index.conflicts()? {
                    rows.insert(collision(&c?)?);
                }
            }
            return Ok(());
        }
        let mut variants = BTreeMap::<String, Vec<String>>::new();
        let mut tip = parent.id();
        let who = git2::Signature::new("MAGS preview", "studio@localhost", &git2::Time::new(1, 0))?;
        for (_, head) in &tasks {
            let previous = repo.find_commit(tip)?;
            let next = repo.find_commit(head.parse()?)?;
            if tip == next.id() || repo.graph_descendant_of(tip, next.id())? {
                continue;
            }
            let mut index = repo.merge_commits(&previous, &next, None)?;
            let conflicts = index
                .conflicts()?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            for c in conflicts {
                if let Some(rows) = trace.as_deref_mut() {
                    rows.insert(collision(&c)?);
                }
                let ours = c.our.context("A deletion or rename needs review")?;
                let mut theirs = c.their.context("A deletion or rename needs review")?;
                let path = String::from_utf8(ours.path.clone())?;
                ensure!(
                    ours.path == theirs.path
                        && ours.mode == 0o100644
                        && theirs.mode == ours.mode
                        && c.ancestor.as_ref().is_none_or(|e| e.path == ours.path)
                        && pair.allows(&path, &plan.id),
                    "Unsupported conflict at {path}"
                );
                let ids = variants.entry(path.clone()).or_default();
                for id in [ours.id, theirs.id] {
                    if !ids.contains(&id.to_string()) {
                        ids.push(id.to_string())
                    }
                }
                // Continue discovery with a provisional base. build_patch
                // rejects any missing decision, even if a later tip reverts it.
                index.conflict_remove(Path::new(&path))?;
                theirs.flags &= !0x3000;
                index.add(&theirs)?;
            }
            ensure!(!index.has_conflicts(), "Unexamined conflict");
            let tree = repo.find_tree(index.write_tree_to(&repo)?)?;
            tip = repo.commit(
                None,
                &who,
                &who,
                "MAGS temporary comparison",
                &tree,
                &[&previous, &next],
            )?;
        }
        let tree = repo.find_commit(tip)?.tree()?;
        let original_count = original.files.len();
        for (path, ids) in &mut variants {
            // Give the agent each source version, including clean intermediate
            // edits and edits from task tips that lost a three-way conflict.
            for (_, head) in &tasks {
                if let Ok(e) = repo
                    .find_commit(head.parse()?)?
                    .tree()?
                    .get_path(Path::new(path))
                {
                    ensure!(e.filemode() == 0o100644, "Special task file");
                    if !ids.contains(&e.id().to_string()) {
                        ids.push(e.id().to_string())
                    }
                }
            }
            let incoming = tree
                .get_path(Path::new(path))
                .context("A later deletion needs review")?;
            ensure!(incoming.filemode() == 0o100644, "Special file");
            if !original.files.iter().any(|f| f.path == *path) {
                let local = match parent.tree()?.get_path(Path::new(path)) {
                    Ok(e) => {
                        ensure!(e.filemode() == 0o100644, "Special file");
                        Some(e.id().to_string())
                    }
                    Err(e) if e.code() == git2::ErrorCode::NotFound => None,
                    Err(e) => return Err(e.into()),
                };
                original.files.push(RepairFile {
                    path: path.clone(),
                    local,
                    committed: Some(incoming.id().to_string()),
                    change: "conflict".into(),
                })
            }
        }
        ensure!(
            original.files.len() <= 256,
            "Too many conflicts for one review"
        );
        let batch = Batch {
            tasks,
            original: original_count,
            variants,
            candidate: tip.to_string(),
        };
        ensure!(
            serde_json::to_vec(&batch)?.len() < 32000,
            "Too many source versions"
        );
        plan.files = original.files;
        plan.batch = Some(batch);
        Ok(())
    }

    pub(in crate::engine::merge_repair) fn check_expansion(
        &self,
        plan: &RepairView,
        scan: &RepairView,
    ) -> Result<()> {
        if plan.batch.is_some() {
            let mut fresh = scan.clone();
            self.expand_review(&mut fresh)?;
            ensure!(
                fresh.batch == plan.batch
                    && serde_json::to_vec(&fresh.files)? == serde_json::to_vec(&plan.files)?,
                "Combined review changed"
            );
        }
        Ok(())
    }
    pub(super) fn draft_pair(&self, v: &RepairView) -> Result<Pair> {
        let mut pair = self.single_pair(v)?;
        if let Some(batch) = &v.batch {
            let mut fresh = v.clone();
            self.expand_review(&mut fresh)?;
            ensure!(
                fresh.batch.as_ref() == Some(batch)
                    && serde_json::to_vec(&fresh.files)? == serde_json::to_vec(&v.files)?,
                "Task tips or combined comparison changed"
            );
            pair.incoming = batch.candidate.clone();
        }
        Ok(pair)
    }
}
