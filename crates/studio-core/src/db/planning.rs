//! Durable queue references. A proposal group is visible to the runner all at once.
use super::*;
use crate::autopilot::BacklogProposal;
use anyhow::ensure;
use std::collections::{BTreeMap, BTreeSet};
impl Db {
    pub(crate) fn enqueue_group(&self, items: &[BacklogProposal]) -> Result<Vec<i64>> {
        let mut conn = self.conn.lock();
        durable::sync_writes(&conn)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let mut pos: i64 =
            tx.query_row("SELECT COALESCE(MAX(position),0) FROM backlog", [], |r| {
                r.get(0)
            })?;
        let mut keys = BTreeMap::new();
        let mut ids = vec![];
        for p in items {
            ensure!(!p.prompt.trim().is_empty(), "Missing workflow request");
            pos += 1;
            tx.execute("INSERT INTO backlog(position,prompt,labels,refs,priority,status,created_ms) VALUES(?,?,?,'[]',?,'queued',?)",
                params![pos,p.queued_prompt(),serde_json::to_string(&p.labels())?,p.priority.clamp(1,5),now_ms()])?;
            let id = tx.last_insert_rowid();
            ids.push(id);
            if !p.key.is_empty() {
                ensure!(
                    p.key.len() <= 80
                        && p.key
                            .bytes()
                            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
                        && keys.insert(&p.key, id).is_none(),
                    "Invalid or duplicate workflow key {}",
                    p.key
                );
            }
        }
        let mut deps = BTreeMap::new();
        for (p, id) in items.iter().zip(&ids) {
            let mut parents = BTreeSet::new();
            let mut links = BTreeSet::new();
            for key in &p.depends_on {
                let (base, suffix) = key.split_once('/').unwrap_or((key, ""));
                ensure!(
                    !key.contains('/')
                        || (!suffix.is_empty()
                            && suffix.len() <= 96
                            && suffix.bytes().all(|c| c.is_ascii_lowercase()
                                || c.is_ascii_digit()
                                || c == b'-')),
                    "Invalid task edge {key}"
                );
                let parent = *keys
                    .get(&base.to_owned())
                    .with_context(|| format!("Select prerequisite {key} for {}", p.title))?;
                parents.insert(parent);
                links.insert(if suffix.is_empty() {
                    format!("#{parent}")
                } else {
                    format!("#{parent}/{suffix}")
                });
            }
            if !parents.is_empty() {
                let list = links.into_iter().collect::<Vec<_>>().join(", ");
                tx.execute(
                    "UPDATE backlog SET prompt=prompt||? WHERE id=?",
                    params![format!("\n\nDepends on: {list}"), id],
                )?;
            }
            registration::queue(&tx, "gdd", *id)?;
            deps.insert(*id, parents);
        }
        while !deps.is_empty() {
            let first = deps
                .iter()
                .find(|(_, v)| v.is_empty())
                .map(|(k, _)| *k)
                .context("Workflow dependency cycle. Edit the plan before queuing.")?;
            deps.remove(&first);
            for d in deps.values_mut() {
                d.remove(&first);
            }
        }
        tx.commit()?;
        Ok(ids)
    }
    pub(crate) fn claim_backlog(&self, id: i64) -> Result<bool> {
        self.with(|c|c.execute("UPDATE backlog SET status='running',started_ms=?,note='Starting' WHERE id=? AND status='queued' AND idea_id IS NULL",params![now_ms(),id]).map(|n|n==1))
    }
    pub(crate) fn queue_note(&self, id: i64, note: &str) -> Result<bool> {
        self.with(|c|c.execute("UPDATE backlog SET note=?2 WHERE id=?1 AND status IN ('queued','running') AND note IS NOT ?2",params![id,note]).map(|n|n==1))
    }
    pub(crate) fn claim_revision(
        &self,
        idea: &str,
        bp: &FeatureBlueprint,
        stamp: &str,
    ) -> Result<bool> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.execute("UPDATE ideas SET gate='revising',updated_ms=?3 WHERE id=?1 AND gate='awaiting-approval' AND blueprint=?2
            AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1)
            AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-cancelled:'||?1,'mags-deleted:'||?1,'mags-pause:'||?1,'discarded:'||?1))
            AND NOT EXISTS(SELECT 1 FROM meta WHERE key='blueprint-attempt:'||?1 AND value=?4)",
            params![idea,serde_json::to_string(bp)?,now_ms(),stamp])?!=1{return Ok(false)}
        tx.execute(
            "INSERT OR REPLACE INTO meta VALUES(?,?)",
            params![format!("blueprint-flight:{idea}"), stamp],
        )?;
        tx.commit()?;
        Ok(true)
    }
    // Publish the final critique and gate together. A crash cannot leave a fresh
    // plan paired with the previous plan's permission to start.
    pub(crate) fn publish_blueprint(
        &self,
        idea: &str,
        bp: &FeatureBlueprint,
        stamp: &str,
    ) -> Result<()> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        ensure!(tx.execute("UPDATE ideas SET title=?2, blueprint=?3,gate='awaiting-approval',updated_ms=?4
            WHERE id=?1 AND gate IN ('drafting','revising','critiquing')
            AND NOT EXISTS (SELECT 1 FROM meta WHERE key IN ('mags-deleted:'||?1,'mags-cancelled:'||?1))
            AND NOT EXISTS (SELECT 1 FROM tasks WHERE idea_id=?1)",params![idea,bp.title,serde_json::to_string(bp)?,now_ms()])?==1,"Blueprint is no longer editable");
        tx.execute(
            "INSERT OR REPLACE INTO meta VALUES(?,?)",
            params![format!("blueprint-attempt:{idea}"), stamp],
        )?;
        tx.execute(
            "DELETE FROM meta WHERE key IN ('mags-plan-error:'||?1,'blueprint-flight:'||?1,'mags-plan-retry:'||?1)",
            [idea],
        )?;
        tx.commit()?;
        Ok(())
    }
}

impl Db {
    pub(crate) fn claim_local_review(
        &self,
        id: &str,
        bp: &FeatureBlueprint,
        changes: Option<&[String]>,
    ) -> Result<()> {
        let gate = if changes.is_some() {
            "revising"
        } else {
            "rejected"
        };
        let raw = serde_json::to_string(bp)?;
        let notes = changes.map(serde_json::to_string).transpose()?;
        let n = self.with(|c| {
            c.execute(
                "UPDATE ideas SET gate=?2, constraints=COALESCE(?3,constraints),updated_ms=?4
            WHERE id=?1 AND gate='awaiting-approval' AND blueprint=?5
            AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1)",
                params![id, gate, notes, now_ms(), raw],
            )
        })?;
        ensure!(n == 1, "Blueprint changed. Refresh the plan.");
        Ok(())
    }
}
