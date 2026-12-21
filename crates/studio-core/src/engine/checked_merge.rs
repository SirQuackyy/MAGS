//! Bind local Apply, Merge and autopilot to the same checks as paired review.
//! The target is the project HEAD, which need not equal the diff merge base.
use super::*;

/// A successful executable check on this exact integration candidate.
/// Digests identify the checked inputs and log without exposing local paths.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedRun {
    pub stage: String,
    pub result: String,
    pub log_sha256: String,
    pub editor_sha256: String,
    pub results_sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedMerge {
    idea: String,
    pub branch: String,
    pub base: String,
    pub head: String,
    pub checked_ms: i64,
    /// Empty when policy required no executable checks. The queue alone
    /// does not establish that the candidate was compiled.
    pub checks: Vec<CheckedRun>,
}

impl Studio {
    pub fn checked_merge_target(&self, idea: &str) -> Result<CheckedMerge> {
        anyhow::ensure!(
            self.main_merge_revert(idea)?.is_none(),
            "This workflow's merge was reverted. Its review is closed."
        );
        self.require_upstream_merges(idea)?;
        let checked = self
            .db
            .meta_get(&format!("merge-done:{idea}"))?
            .context("The merge queue has not finished checking this workflow.")?;
        let pin = self.phone_pin(idea)?;
        anyhow::ensure!(
            self.db.meta_get(&format!("phone-merge-pin:{idea}"))?
                == Some(format!("{checked}:{pin}")),
            "The target or integration revision is unchecked. Run the workflow checks again."
        );
        let (branch, base, head) = serde_json::from_str(&pin)?;
        let proof = self.verified(idea)?;
        anyhow::ensure!(
            proof.head == head
                && proof.inputs.branch == branch
                && proof.inputs.base == base
                && proof.checked.to_string() == checked,
            "The candidate no longer matches this review. Recheck the workflow."
        );
        let row = self.db.idea(idea)?.context("Unknown workflow")?;
        anyhow::ensure!(
            row.gate == GateState::Approved
                && !self.db.manually_paused(idea, None)?
                && self
                    .db
                    .meta_get(&format!("merge-blocked:{idea}"))?
                    .is_none()
                && self
                    .db
                    .meta_get(&format!("mags-cancelled:{idea}"))?
                    .is_none()
                && self.db.meta_get(&format!("mags-deleted:{idea}"))?.is_none()
                && self.db.meta_get(&format!("discarded:{idea}"))?.is_none()
                && self.db.meta_get(&main_merge_key(idea))?.is_none(),
            "This workflow is no longer available for merge."
        );
        let tasks = self.db.tasks(idea)?;
        anyhow::ensure!(
            !tasks.is_empty() && tasks.iter().all(|(n, _, _)| n.status == TaskStatus::Done),
            "Finish the open or failed workflow tasks first."
        );
        anyhow::ensure!(
            !self.db.review_items(None)?.iter().any(|r| r.idea_id == idea
                && matches!(r.status, ReviewStatus::Pending | ReviewStatus::SentBack)),
            "Resolve outstanding asset reviews first."
        );
        Ok(CheckedMerge {
            idea: idea.to_owned(),
            branch,
            base,
            head,
            checked_ms: checked.parse()?,
            checks: proof.runs.iter().map(verification::Run::receipt).collect(),
        })
    }
}

impl Studio {
    /// A file revert is a new, unchecked candidate. Keep the last verified
    /// integration available to other readers until the candidate passes.
    pub(crate) fn stage_review_revert(
        &self,
        idea: &str,
        shown: &CheckedMerge,
        set: &[&crate::review_diff::FileReview],
    ) -> Result<(String, DiffSummary)> {
        let _queue = self.write_guard(&format!("queue-{idea}"))?;
        let _project = self.write_guard("project")?;
        let wt = self.worktrees.candidate(idea)?;
        self.prepare_private(idea, &wt)?;
        let current = worktree::git(&wt.path, &["rev-parse", "HEAD"])?;
        anyhow::ensure!(
            current.trim() == shown.head && &self.checked_merge_target(idea)? == shown,
            "The candidate or review changed. Recheck before reverting."
        );
        let names: Vec<_> = set.iter().map(|f| f.path.as_str()).collect();
        // Revoke both write paths before changing the private tree, even if a
        // crash or a failed Git operation leaves the work unconfirmed.
        self.db.meta_delete(&format!("merge-done:{idea}"))?;
        self.db.meta_delete(&format!("phone-merge-pin:{idea}"))?;
        let commit = crate::review_diff::revert_paths(
            &wt.path,
            &shown.base,
            set,
            &format!("Review: revert {}", names.join(", ")),
        )?;
        let repo = git2::Repository::open(&wt.path)?;
        let revision = repo.find_commit(commit.parse()?)?;
        anyhow::ensure!(
            revision.parent_count() == 1
                && revision.parent_id(0)?.to_string() == shown.head
                && repo.head()?.shorthand()? == wt.branch
                && repo.head()?.target() == Some(revision.id()),
            "The candidate changed during the revert. Inspect it before continuing."
        );
        self.db.meta_set(&format!("private-head:{idea}"), &commit)?;
        self.db.meta_set(
            &format!("review-revert:{idea}"),
            &serde_json::to_string(&(&shown.base, &shown.head, &commit))?,
        )?;
        let diff = gitops::diff_summary(&self.paths.root, &shown.base, &commit)?;
        Ok((commit, diff))
    }

    pub(crate) fn pending_revert_head(&self, idea: &str) -> Result<Option<String>> {
        let Some(raw) = self.db.meta_get(&format!("review-revert:{idea}"))? else {
            return Ok(None);
        };
        let (base, previous, head): (String, String, String) = serde_json::from_str(&raw)?;
        let repo = git2::Repository::open(&self.paths.root)?;
        let tip = |branch: &str| {
            repo.refname_to_id(&format!("refs/heads/{branch}"))
                .map(|id| id.to_string())
        };
        Ok((repo.head()?.peel_to_commit()?.id().to_string() == base
            && tip(&worktree::integration_branch(idea))? == previous
            && tip(&format!("studio/{idea}/candidate")).ok().as_ref() == Some(&head)
            && self.db.meta_get(&format!("private-head:{idea}"))?.as_ref() == Some(&head)
            && self.db.meta_get(&format!("merge-done:{idea}"))?.is_none())
        .then_some(head))
    }
}
