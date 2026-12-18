//! A revision turn owns its checkout until its terminal result is confirmed.
use super::*;
use std::collections::BTreeSet;

pub(crate) fn worktree_has_revision(c: &Connection, worktree: &Path) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM review_revision_turns WHERE worktree=?1)",
        [worktree.to_string_lossy()],
        |r| r.get(0),
    )
}

pub(super) fn require_idle(c: &Connection, worktree: &Path) -> Result<()> {
    anyhow::ensure!(
        !worktree_has_revision(c, worktree)?,
        "Review decisions are paused until the revision turn is confirmed."
    );
    Ok(())
}

impl Db {
    pub fn review_revision_checkouts(&self) -> Result<BTreeSet<PathBuf>> {
        self.with(|c| {
            let mut stmt = c.prepare("SELECT worktree FROM review_revision_turns")?;
            let rows = stmt.query_map([], |row| row.get::<_, String>(0).map(PathBuf::from))?;
            rows.collect()
        })
    }

    pub(crate) fn review_revision_busy(&self, worktree: &Path) -> Result<bool> {
        self.with(|c| worktree_has_revision(c, worktree))
    }

    pub(crate) fn begin_review_revision(&self, item: &ReviewItem) -> Result<()> {
        let inserted = self.with(|c| {
            c.execute(
                "INSERT OR IGNORE INTO review_revision_turns(worktree, review_id)
                 SELECT worktree, id FROM review_items
                 WHERE id=?1 AND status='sent-back' AND worktree=?2",
                params![item.id, item.worktree.to_string_lossy()],
            )
        })?;
        anyhow::ensure!(
            inserted == 1,
            "This revision request changed before admission. Refresh Review."
        );
        Ok(())
    }

    pub(crate) fn finish_review_revision(&self, item: &ReviewItem) -> Result<()> {
        let removed = self.with(|c| {
            c.execute(
                "DELETE FROM review_revision_turns WHERE worktree=?1 AND review_id=?2",
                params![item.worktree.to_string_lossy(), item.id],
            )
        })?;
        anyhow::ensure!(removed == 1, "Revision turn no longer owns its review hold");
        Ok(())
    }

    /// Call once at startup under the project's exclusive engine lease.
    /// Preserve submissions and feedback from the last owner without replaying a turn.
    pub(crate) fn reopen_interrupted_reviews(&self) -> Result<usize> {
        let message = "Studio restarted before a new revision was confirmed. Check the staged file and any agent work before requesting another revision.";
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            let reopened = tx.execute(
                "UPDATE review_items
                 SET status='pending', decided_ms=NULL,
                     feedback=CASE WHEN COALESCE(feedback, '')='' THEN ?1
                                   ELSE feedback || char(10,10) || ?1 END
                 WHERE (status='sent-back' OR (status='pending' AND EXISTS
                     (SELECT 1 FROM review_revision_turns WHERE worktree=review_items.worktree)))
                   AND NOT EXISTS (SELECT 1 FROM meta
                       WHERE key IN ('mags-cancelled:'||idea_id,'mags-deleted:'||idea_id))",
                [message],
            )?;
            tx.execute("DELETE FROM review_revision_turns", [])?;
            tx.commit()?;
            Ok(reopened)
        })
    }
}
