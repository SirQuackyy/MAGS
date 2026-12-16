//! Bind local Apply, Merge and autopilot to the same checks as paired review.
//! The target is the project HEAD, which need not equal the diff merge base.
use super::*;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedMerge {
    idea: String,
    pub branch: String,
    pub base: String,
    pub head: String,
    pub checked_ms: i64,
}

impl Studio {
    pub fn checked_merge_target(&self, idea: &str) -> Result<CheckedMerge> {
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
        let row = self.db.idea(idea)?.context("Unknown workflow")?;
        anyhow::ensure!(
            row.gate == GateState::Approved
                && !self.db.manually_paused(idea, None)?
                && self.db.meta_get(&format!("merge-blocked:{idea}"))?.is_none()
                && self.db.meta_get(&format!("mags-cancelled:{idea}"))?.is_none()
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
        })
    }
}
