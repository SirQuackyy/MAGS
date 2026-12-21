//! A task dependency supplies a verified commit, never the producer's live
//! checkout. The project merge is held until the producer itself passes review.
use super::*;
use anyhow::ensure;
use git2::{Oid, Repository};

// Resolve only literal object IDs. A branch, tag or revision expression must
// never change the meaning of a card between review and initial dispatch.
fn requested_commit(repo: &Repository, request: &str, pin: &str) -> Result<Oid> {
    ensure!((12..=40).contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_hexdigit()),
        "executionBase needs a literal Git commit ID of 12 to 40 hex digits");
    let odb = repo.odb()?;
    let oid = odb.exists_prefix(Oid::from_str(pin)?, pin.len())
        .context("Missing or ambiguous executionBase")?;
    let full = oid.to_string();
    ensure!(request.split(|c: char| !c.is_ascii_alphanumeric())
        .any(|word| (12..=40).contains(&word.len()) && full.starts_with(&word.to_ascii_lowercase())
            && Oid::from_str(word).is_ok_and(|prefix| odb.exists_prefix(prefix, word.len()).ok() == Some(oid))),
        "executionBase must match an unambiguous commit ID in the original request");
    repo.find_commit(oid).context("executionBase must identify a commit")?;
    Ok(oid)
}

impl Studio {
    pub(in crate::engine) fn resolve_draft_base(&self, request: &str, bp: &mut FeatureBlueprint) -> Result<()> {
        if let Some(pin) = bp.execution_base() {
            let repo = Repository::open(&self.paths.root)?;
            let oid = requested_commit(&repo, request, pin)?;
            bp.tasks[0].contract.execution_base = oid.to_string();
        }
        Ok(())
    }

    pub(super) fn seed_exact_base(&self, id: &str, request: &str, pin: &str) -> Result<()> {
        let repo = Repository::open(&self.paths.root)?;
        let oid = requested_commit(&repo, request, pin)?;
        ensure!(oid.to_string() == pin, "Review the full starting revision before approving");
        let head = repo.head()?.peel_to_commit()?.id();
        // Allow an investigation of a pinned local Studio result before it
        // lands. Do not import arbitrary objects from a fetch or a dangling ref.
        let mut local = head == oid || repo.graph_descendant_of(head, oid)?;
        if !local {
            for reference in repo.references_glob("refs/heads/studio/*")? {
                let Some(tip) = reference?.target() else { continue };
                if tip == oid || repo.graph_descendant_of(tip, oid)? {
                    local = true;
                    break;
                }
            }
        }
        ensure!(local, "The requested base is unavailable in this project or its Studio branches");
        let branch = worktree::integration_branch(id);
        match repo.refname_to_id(&format!("refs/heads/{branch}")) {
            Ok(existing) => ensure!(existing == oid, "Existing workflow has a different starting revision"),
            Err(error) if error.code() == git2::ErrorCode::NotFound => {
                repo.branch(&branch, &repo.find_commit(oid)?, false)?;
            }
            Err(error) => return Err(error.into()),
        }
        Ok(())
    }

    pub(in crate::engine) fn task_input(&self, idea: &str, task: &str) -> Result<String> {
        let commit = self.direct_task_input(idea, task)?;
        if self.execution_plan(idea)?.is_some() {
            let delivery = self.delivery(idea, task)?.context("Missing sealed source task")?;
            ensure!(delivery.commit == commit, "Source changed while resolving its inputs");
            self.check_source_lineage(idea, task, delivery.predecessors())?;
        }
        Ok(commit)
    }

    pub(in crate::engine) fn direct_task_input(&self, idea: &str, task: &str) -> Result<String> {
        ensure!(
            self.db
                .idea(idea)?
                .is_some_and(|i| i.gate == GateState::Approved),
            "producer not approved"
        );
        self.ensure_open_workflow(idea)?;
        let dag = self.load_dag(idea)?;
        if self.execution_plan(idea)?.is_some(){
            ensure!(dag.get(task).is_some_and(|n|n.status==TaskStatus::Done) && !self.db.manually_paused(idea,Some(task))?,"Producer is unfinished");
            return Ok(self.delivery(idea,task)?.context("Missing sealed task")?.commit);
        }
        let cp = self.db.checkpoints(idea)?;
        let repo = Repository::open(&self.paths.root)?;
        let mut stack = vec![task.to_string()];
        let mut closure = HashSet::new();
        let mut anchors = vec![];
        let mut guards = vec![];
        while let Some(k) = stack.pop() {
            if !closure.insert(k.clone()) {
                continue;
            }
            let n = dag.get(&k).with_context(|| format!("missing task {k}"))?;
            ensure!(
                n.status == TaskStatus::Done && !self.db.manually_paused(idea, Some(&k))?,
                "task {k} incomplete"
            );
            if !n.role.needs_worktree() && !crate::coordination::admission::needs_doc_checkout(n) {
                // A completed read-only planning dependency has a Studio
                // record, not a Git commit. Still validate its prerequisites.
                ensure!(k != task, "no committed output for {k}");
                stack.extend(n.deps.iter().cloned());
                continue;
            }
            let last = cp
                .iter()
                .filter(|c| c.task_id == k)
                .max_by_key(|c| c.step)
                .context("missing completion checkpoint")?;
            ensure!(
                last.label.starts_with("after ") && last.state["status"] == "Completed",
                "incomplete checkpoint"
            );
            let snapshot = repo.find_commit(Oid::from_str(&last.commit_oid)?)?;
            let parent = snapshot.parent(0)?;
            ensure!(
                repo.refname_to_id(&last.ref_name)? == snapshot.id()
                    && snapshot.tree_id() == parent.tree_id(),
                "unverified checkpoint"
            );
            let branch = self.task_checkout(idea, n)?.1;
            let tip = repo.refname_to_id(&format!("refs/heads/{branch}"))?;
            ensure!(
                tip == parent.id() || repo.graph_descendant_of(tip, parent.id())?,
                "producer branch changed"
            );
            anchors.push(parent.id());
            guards.push(crate::guard::WriteGuard::new(n.role, Some(idea)));
            stack.extend(n.deps.iter().cloned());
        }
        let pin = anchors[0];
        for &p in &anchors {
            ensure!(
                p == pin || repo.graph_descendant_of(pin, p)?,
                "upstream output absent from checkpoint"
            );
        }
        let head = repo.head()?.peel_to_commit()?.id();
        let base = repo.merge_base(head, pin)?;
        let diff = repo.diff_tree_to_tree(
            Some(&repo.find_commit(base)?.tree()?),
            Some(&repo.find_commit(pin)?.tree()?),
            None,
        )?;
        let reviews = self.db.review_items(None)?;
        let mut accepted = HashSet::<String>::new();
        for delta in diff.deltas() {
            for file in [delta.old_file(), delta.new_file()] {
                let path = file
                    .path()
                    .and_then(Path::to_str)
                    .context("invalid input path")?;
                if !accepted.contains(path) {
                    for r in reviews.iter().filter(|r| r.idea_id == idea
                        && guards.iter().any(|g| g.role == r.role)) {
                        if crate::engine::manifest::reviewed_input(&repo, pin, r, path)? {
                            accepted.insert(path.to_owned());
                            break;
                        }
                    }
                }
                ensure!(
                    matches!(
                        file.mode(),
                        git2::FileMode::Unreadable
                            | git2::FileMode::Blob
                            | git2::FileMode::BlobExecutable
                    ) && (accepted.contains(path) || guards
                        .iter()
                        .any(|g| forge::gate_allows(g, idea, &[], path))),
                    "protected input needs final merge: {path}"
                );
            }
        }
        ensure!(
            !reviews.iter().any(|r| r.idea_id == idea
                && matches!(r.status, ReviewStatus::Pending | ReviewStatus::SentBack)),
            "pending producer review"
        );
        Ok(pin.to_string())
    }

    pub(super) fn seed_inputs(&self, idea: &str, d: &Dependencies, saved_head: Option<&str>) -> Result<()> {
        let repo = Repository::open(&self.paths.root)?;
        let head = repo.head()?.peel_to_commit()?;
        if let Some(expected) = saved_head {
            ensure!(head.id().to_string() == expected, "Project moved after the reviewed save point");
        }
        let branch = worktree::integration_branch(idea);
        let target = format!("refs/heads/{branch}");
        let mut next = head.clone();
        for (producer, task, stamp) in &d.partial {
            ensure!(
                self.task_input(producer, task)? == *stamp,
                "Prerequisite changed"
            );
            let incoming = repo.find_commit(Oid::from_str(stamp)?)?;
            if next.id() == incoming.id() || repo.graph_descendant_of(next.id(), incoming.id())? {
                continue;
            }
            let mut idx = repo.merge_commits(&next, &incoming, None)?;
            ensure!(
                !idx.has_conflicts(),
                "Input conflicts with current project. Waiting for the producer merge."
            );
            let tree = repo.find_tree(idx.write_tree_to(&repo)?)?;
            let sig = git2::Signature::now("MAGS", "studio@localhost")?;
            let object = repo.commit(
                None,
                &sig,
                &sig,
                &format!("Use completed input {producer}/{task}"),
                &tree,
                &[&next, &incoming],
            )?;
            next = repo.find_commit(object)?;
        }
        ensure!(
            repo.head()?.peel_to_commit()?.id() == head.id(),
            "Project advanced during approval"
        );
        if let Ok(existing) = repo.refname_to_id(&target) {
            ensure!(
                existing == next.id()
                    || (repo.find_commit(existing)?.tree_id()==next.tree_id() && repo.graph_descendant_of(existing, head.id())?
                        && d.partial.iter().all(|(_, _, sha)| Oid::from_str(sha)
                            .is_ok_and(|oid| oid == existing
                                || repo.graph_descendant_of(existing, oid).unwrap_or(false)))),
                "Existing workflow branch has a different base"
            );
        } else {
            repo.branch(&branch, &next, false)?;
        }
        if !d.partial.is_empty() {
            self.db.meta_set(
                &format!("blueprint-inputs:{idea}"),
                &serde_json::to_string(&d.partial)?,
            )?;
        }
        Ok(())
    }

    pub(in crate::engine) fn require_upstream_merges(&self, idea: &str) -> Result<()> {
        ensure!(self.db.meta_get(&format!("repair-draft-link:{idea}"))?.is_none()
            && !self.db.idea(idea)?.is_some_and(|row| row.source.as_deref() == Some("producer-repair")),
            "Transfer the verified repair to the original workflow before publishing it.");
        if let Some(bp) = self.db.idea(idea)?.and_then(|row| row.blueprint) {
            if let Some(pin) = bp.execution_base() {
                let plan = self.execution_plan(idea)?.context("Missing exact execution plan")?;
                ensure!(plan.matches_start(pin, &super::digest(&bp)?),
                    "The approved starting revision changed");
                let repo = Repository::open(&self.paths.root)?;
                let head = repo.head()?.peel_to_commit()?.id();
                let input = Oid::from_str(pin)?;
                ensure!(input == head || repo.graph_descendant_of(head, input)?,
                    "Waiting for the pinned starting revision {pin} to merge into the project");
            }
        }
        self.require_cross_merges(idea)?;
        let Some(raw) = self.db.meta_get(&format!("blueprint-inputs:{idea}"))? else {
            return Ok(());
        };
        let pins: Vec<(String, String, String)> = serde_json::from_str(&raw)?;
        let repo = Repository::open(&self.paths.root)?;
        let head = repo.head()?.peel_to_commit()?.id();
        for (producer, task, sha) in pins {
            let merge = self
                .main_merge_commit(&producer)
                .with_context(|| format!("Waiting for project merge of {producer}/{task}"))?;
            let merged = Oid::from_str(&merge)?;
            let input = Oid::from_str(&sha)?;
            ensure!(
                (head == merged || repo.graph_descendant_of(head, merged)?)
                    && (input == merged || repo.graph_descendant_of(merged, input)?)
                    && self
                        .db
                        .meta_get(&format!("main-merge-undone:{producer}"))?
                        .is_none(),
                "Changed upstream task {producer}/{task}. Verify before merging."
            );
        }
        Ok(())
    }
}
