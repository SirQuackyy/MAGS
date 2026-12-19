//! Explicit recovery for upgrades which already crossed the schema boundary
//! without recording origins. A missing plan in a current journal is never
//! evidence of a legacy approval. Require a separate, trusted earlier backup.
use super::*;
use rusqlite::{OpenFlags, TransactionBehavior};
use std::path::Path;

fn card(c: &Connection, id: &str) -> Result<(i64, i64, String, String)> {
    Ok(c.query_row(
        "SELECT seq,created_ms,prompt,blueprint FROM ideas
         WHERE id=?1 AND gate='approved' AND seq>0 AND created_ms>0",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
    )
    .context("Missing approved card")?)
}

pub(super) fn check_tasks(c: &Connection, id: &str, raw: &str) -> Result<()> {
    let bp: FeatureBlueprint = serde_json::from_str(raw)?;
    let dag = bp.to_dag()?;
    let count: i64 = c.query_row("SELECT count(*) FROM tasks WHERE idea_id=?1", [id], |r| {
        r.get(0)
    })?;
    ensure!(
        count > 0 && count == bp.tasks.len() as i64,
        "Task membership changed"
    );
    let mut edges = BTreeSet::new();
    for n in dag.nodes() {
        ensure!(
            c.query_row(
                "SELECT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1
            AND task_id=?2 AND role=?3 AND title=?4 AND detail=?5 AND deps=?6 AND consumes=?7)",
                params![
                    id,
                    n.id,
                    n.role.dir(),
                    n.title,
                    n.detail,
                    serde_json::to_string(&n.deps)?,
                    serde_json::to_string(&n.consumes_assets)?
                ],
                |r| r.get::<_, bool>(0)
            )?,
            "Task definition changed for {}",
            n.id
        );
        for p in &n.deps {
            edges.insert((p.clone(), n.id.clone()));
        }
    }
    let mut links = c.prepare("SELECT producer,consumer FROM task_links WHERE idea=?1")?;
    let actual = links
        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<BTreeSet<(String, String)>>>()?;
    ensure!(
        !edges.is_empty() && actual == edges,
        "Task links disagree with card"
    );
    Ok(())
}

// Compare the checkpoint identity and its independent projection in both
// snapshots. Do not copy statuses, worker sessions or output into the project.
fn history(old: &Connection, live: &Connection, id: &str) -> Result<()> {
    let mut q = old.prepare(
        "SELECT c.id,c.task_id,c.step,c.commit_oid,c.created_ms FROM checkpoints c
       JOIN artifacts a ON a.idea=c.idea_id AND a.task=c.task_id AND a.step=c.step
        AND a.revision=c.commit_oid AND a.stamp=c.created_ms
       JOIN tasks t ON t.idea_id=c.idea_id AND t.task_id=c.task_id WHERE c.idea_id=?1",
    )?;
    let mut rows = q.query([id])?;
    let mut count = 0;
    while let Some(r) = rows.next()? {
        let oid: String = r.get(3)?;
        ensure!(
            oid.len() == 40 && !Oid::from_str(&oid)?.is_zero(),
            "Invalid checkpoint"
        );
        ensure!(
            live.query_row(
                "SELECT EXISTS(SELECT 1 FROM checkpoints c JOIN artifacts a
           ON a.idea=c.idea_id AND a.task=c.task_id AND a.step=c.step AND a.revision=c.commit_oid
           AND a.stamp=c.created_ms WHERE c.idea_id=?1 AND c.id=?2 AND c.task_id=?3
           AND c.step=?4 AND c.commit_oid=?5 AND c.created_ms=?6)",
                params![
                    id,
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, i64>(2)?,
                    oid,
                    r.get::<_, i64>(4)?
                ],
                |r| r.get::<_, bool>(0)
            )?,
            "Project checkpoint history differs"
        );
        count += 1;
    }
    let (checkpoints, artifacts): (i64, i64) = old.query_row(
        "SELECT
       (SELECT count(*) FROM checkpoints WHERE idea_id=?1),
       (SELECT count(*) FROM artifacts WHERE idea=?1)",
        [id],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )?;
    ensure!(
        count > 0 && count == checkpoints && count == artifacts,
        "Incomplete archive checkpoints"
    );
    let mut events =
        old.prepare("SELECT seq,task,kind,prior,state,at_ms FROM workflow_events WHERE idea=?1")?;
    let mut rows = events.query([id])?;
    while let Some(r) = rows.next()? {
        ensure!(
            live.query_row(
                "SELECT EXISTS(SELECT 1 FROM workflow_events WHERE idea=?1 AND seq=?2
            AND task IS ?3 AND kind=?4 AND prior IS ?5 AND state=?6 AND at_ms=?7)",
                params![
                    id,
                    r.get::<_, i64>(0)?,
                    r.get::<_, Option<String>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, Option<String>>(3)?,
                    r.get::<_, String>(4)?,
                    r.get::<_, i64>(5)?
                ],
                |r| r.get::<_, bool>(0)
            )?,
            "Project event history differs"
        );
    }
    Ok(())
}

fn restore(old: &Connection, live: &Connection, id: &str) -> Result<bool> {
    let (seq, created, prompt, raw) = card(old, id)?;
    let (now_seq, now_created, now_prompt, current) = card(live, id)?;
    ensure!(
        (seq, created, prompt) == (now_seq, now_created, now_prompt),
        "Different idea incarnation"
    );
    let fingerprint = crate::phone_assets::digest(&raw);
    for c in [old, live] {
        ensure!(
            approval(c, id)?.as_deref() == Some(&fingerprint),
            "Approval does not match archive"
        );
        ensure!(witness(c, id)?.is_none(), HOLD);
    }
    let bp: FeatureBlueprint = serde_json::from_str(&raw)?;
    ensure!(
        bp.tasks
            .iter()
            .all(|n| n.contract == blueprint::TaskContract::default()),
        HOLD
    );
    check_tasks(old, id, &raw)?;
    check_tasks(live, id, &current)?;
    history(old, live, id)?;
    let (primary, copy) = keys(id);
    ensure!(
        !live.query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key IN (?2,?3,'mags-pause:'||?1,
        'mags-cancelled:'||?1,'discarded:'||?1,'mags-deleted:'||?1,'mags-drain:'||?1))
        OR EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND status='running')
        OR EXISTS(SELECT 1 FROM workflow_intake_v2 WHERE idea=?1)
        OR EXISTS(SELECT 1 FROM dispatch_journal_v2 WHERE idea=?1)",
            params![id, primary, copy],
            |r| r.get::<_, bool>(0)
        )?,
        "Active, held or modern workflow"
    );
    let key = format!("legacy-card-v1:{id}");
    let pin = planning::digest(&("legacy-card-v1", id, seq, created, fingerprint))?;
    let inserted = live.execute(
        "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO NOTHING",
        params![key, pin],
    )? == 1;
    // Re-use the production resolver inside the transaction. It checks any
    // successor against its exact prior card and owner decision. A pending
    // asset reconciliation may recover its origin but cannot dispatch.
    if !can_reconcile(live, id)? {
        legacy(live, id, false)?;
    }
    if inserted {
        live.execute("DELETE FROM meta WHERE key='dispatch-holds-v1:'||?1", [id])?;
        ensure!(
            live.execute(
                "UPDATE scheduler_epoch SET policy=policy+1 WHERE singleton=1",
                []
            )? == 1,
            HOLD
        );
    }
    Ok(inserted)
}

impl crate::db::Db {
    /// Validate an explicitly selected backup without running schema migrations
    /// on either database. Default callers should preview before committing.
    pub fn restore_card_origins(
        journal: &Path,
        archive: &Path,
        ids: &[String],
        apply: bool,
    ) -> Result<usize> {
        ensure!(
            !ids.is_empty() && journal.canonicalize()? != archive.canonicalize()?,
            "Select a separate archive and at least one workflow"
        );
        let mut source = Connection::open_with_flags(archive, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        source.pragma_update(None, "trusted_schema", "OFF")?;
        let old = source.transaction()?;
        ensure!(
            pre_plan_schema(&old)?,
            "Backup is not from the pre-plan journal format"
        );
        let mut project = Connection::open_with_flags(journal, OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        project.busy_timeout(std::time::Duration::from_secs(5))?;
        project.pragma_update(None, "trusted_schema", "OFF")?;
        let tx = project.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut changed = 0;
        for id in ids {
            if restore(&old, &tx, id).with_context(|| format!("Cannot recover {id}"))? {
                changed += 1;
            }
        }
        if apply {
            tx.commit()?;
        } else {
            tx.rollback()?;
        }
        Ok(changed)
    }
}
