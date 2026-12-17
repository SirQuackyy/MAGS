//! Desktop-only local retry previews. Companion has its own request/revision wire contract.
use super::*;
use crate::{dag::Dag, golden::sha256_hex};
use std::{collections::BTreeSet, sync::Weak};

/// Use exactly the same closure for the preview and UPDATE. UNION deduplicates
/// descendants when more than one parent failed.
pub(super) const ELIGIBLE: &str = "WITH RECURSIVE retry(id) AS (
    SELECT task_id FROM tasks WHERE idea_id=?1 AND status='failed'
    UNION
    SELECT t.task_id FROM tasks t, json_each(t.deps) d JOIN retry ON retry.id=d.value
    WHERE t.idea_id=?1 AND t.status='cancelled'
)";

/// No public constructor or deserialization. The session is part of the proof,
/// even across a reopen of the same SQLite file with identical task IDs.
#[derive(Clone)]
pub struct RetryReview {
    owner: Weak<Mutex<Connection>>,
    idea: String,
    revision: String,
    selected: Vec<TaskNode>,
    kept: usize,
    blocked: Option<&'static str>,
}

impl RetryReview {
    pub fn idea(&self) -> &str {
        &self.idea
    }
    pub fn revision(&self) -> &str {
        &self.revision
    }
    pub fn selected(&self) -> &[TaskNode] {
        &self.selected
    }
    pub fn kept(&self) -> usize {
        self.kept
    }
    pub fn blocked(&self) -> Option<&'static str> {
        self.blocked
    }
    pub(super) fn record(&self, tx: &Connection, changed: usize) -> Result<()> {
        anyhow::ensure!(
            changed > 0 && changed == self.selected.len(),
            "The retry set changed"
        );
        tx.execute(
            "INSERT INTO meta(key,value) VALUES(?,?)",
            params![format!("mags-local-retry:{}", self.revision), self.idea],
        )?;
        Ok(())
    }
}

fn has(c: &Connection, key: &str) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key=?)",
        [key],
        |r| r.get(0),
    )
}

impl Db {
    /// Read one SQLite snapshot, including all the tasks that will be kept.
    pub fn review_retry(&self, idea: &str) -> Result<RetryReview> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let review = self.retry_snapshot(&tx, idea)?;
        tx.commit()?;
        Ok(review)
    }

    pub(super) fn review_matches(
        &self,
        tx: &Connection,
        idea: &str,
        review: &RetryReview,
    ) -> Result<bool> {
        if review.idea != idea
            || review.blocked.is_some()
            || !review.owner.ptr_eq(&Arc::downgrade(&self.conn))
        {
            return Ok(false);
        }
        let current = self.retry_snapshot(tx, idea)?;
        Ok(current.blocked.is_none() && current.revision == review.revision)
    }

    fn retry_snapshot(&self, tx: &Connection, idea: &str) -> Result<RetryReview> {
        let header: String = tx.query_row(
            "SELECT json_array(id,seq,title,prompt,kind,gate,blueprint,constraints,source,created_ms,updated_ms)
             FROM ideas WHERE id=? AND gate='approved'", [idea], |r| r.get(0)
        )?;
        let rows = Self::task_rows(tx, idea)?;
        let dag = Dag::from_nodes(rows.iter().map(|(n, _, _)| n.clone()).collect())?;
        anyhow::ensure!(
            dag.nodes().all(|n| n.status.is_terminal()),
            "Wait for all tasks to finish"
        );
        let selected_ids = tx
            .prepare(&format!("{ELIGIBLE} SELECT id FROM retry"))?
            .query_map([idea], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<BTreeSet<_>>>()?;
        anyhow::ensure!(!selected_ids.is_empty(), "No failed tasks to retry");
        let selected: Vec<_> = dag
            .nodes()
            .filter(|n| selected_ids.contains(&n.id))
            .cloned()
            .collect();
        let stamps = tx.prepare("SELECT task_id,retries,last_turn_id,updated_ms FROM tasks WHERE idea_id=? ORDER BY rowid")?
            .query_map([idea], |r|Ok((r.get::<_, String>(0)?,r.get::<_,i64>(1)?,r.get::<_,Option<String>>(2)?,r.get::<_,i64>(3)?)))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let effects = tx
            .prepare("SELECT key,value FROM meta WHERE substr(key,1,length(?1))=?1 ORDER BY key")?
            .query_map([format!("effect-v1:{idea}:")], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let revision = sha256_hex(&serde_json::to_vec(&(
            "retry-v1", header, &rows, stamps, &effects,
        ))?);
        let mut held = has(tx, &format!("mags-pause:{idea}"))?;
        for node in &selected {
            held |= has(tx, &format!("mags-pause:{idea}/{}", node.id))?;
        }
        let blocked = if has(tx, &format!("mags-local-retry:{revision}"))? {
            Some("This retry has already been requested. Check Activity before continuing.")
        } else if has(tx, &format!("mags-cancelled:{idea}"))?
            || has(tx, &format!("mags-deleted:{idea}"))?
            || has(tx, &format!("merge-done:{idea}"))?
            || has(tx, &format!("discarded:{idea}"))?
        {
            Some("This workflow is closed. Refresh the workflow list.")
        } else if held {
            Some("This workflow or a task is paused. Review the hold before retrying.")
        } else if effects.iter().any(|(_, v)| {
            !serde_json::from_str::<serde_json::Value>(v).is_ok_and(|v| v["state"] == "confirmed")
        }) {
            Some("A provider request is unconfirmed. Check provider history before retrying.")
        } else if selected.iter().flat_map(|n| &n.deps).any(|id| {
            !selected_ids.contains(id) && !dag.get(id).is_some_and(|n| n.status == TaskStatus::Done)
        }) {
            Some("A required predecessor was cancelled independently. Review the plan first.")
        } else {
            None
        };
        Ok(RetryReview {
            owner: Arc::downgrade(&self.conn),
            idea: idea.to_owned(),
            revision,
            kept: rows.len() - selected.len(),
            selected,
            blocked,
        })
    }
}

#[cfg(test)]
mod tests;
