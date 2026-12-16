//! Resource contention is a wait, never a failed implementation. The wait
//! remains attached to a single attempt across app restarts and manual holds.
use super::*;

impl Db {
    pub(crate) fn defer_worker(
        &self,
        idea: &str,
        id: &str,
        resource: &str,
        now: i64,
    ) -> Result<Option<i64>> {
        let mut c = self.conn.lock();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let count: i64 = tx
            .query_row(
                "SELECT failures FROM resource_wait WHERE idea_id=? AND task_id=? AND resource=?",
                params![idea, id, resource],
                |r| r.get(0),
            )
            .optional()?
            .unwrap_or(0);
        let delay = (10_i64 << count.clamp(0, 6)).min(600);
        let msg=format!("Waiting for {resource}. Automatic retry after {delay}s once available. Preserve existing changes and resume only unfinished verification.");
        let changed=tx.execute("UPDATE tasks SET status='pending',updated_ms=?3,summary=?4||char(10)||substr(COALESCE(summary,''),1,3300)
            WHERE idea_id=?1 AND task_id=?2 AND status='running'
            AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-cancelled:'||?1,'mags-deleted:'||?1,'mags-pause:'||?1,'mags-pause:'||?1||'/'||?2,'mags-drain:'||?1||'/'||?2))",
            params![idea,id,now,msg])?;
        if changed != 1 {
            return Ok(None);
        }
        tx.execute("INSERT OR REPLACE INTO resource_wait(idea_id,task_id,resource,failures,ready_ms) VALUES(?,?,?,?,?)",
            params![idea,id,resource,count+1,now+delay*1000])?;
        tx.commit()?;
        Ok(Some(delay))
    }

    pub(crate) fn worker_resource(&self, idea: &str, id: &str) -> Result<Option<(String, i64)>> {
        self.with(|c| {
            c.query_row(
                "SELECT resource,ready_ms FROM resource_wait WHERE idea_id=? AND task_id=?",
                params![idea, id],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
        })
    }

    // Old builds retried the task rows but left the queue at Failed. Reconcile
    // only linked, approved workflows with positive evidence of resumed work.
    pub(crate) fn reconcile_retries(&self) -> Result<usize> {
        self.with(|c|c.execute("UPDATE backlog SET status='running',finished_ms=NULL,note='Resumed from checkpoint'
            WHERE status='failed' AND EXISTS(SELECT 1 FROM ideas i WHERE i.id=backlog.idea_id AND gate='approved'
            AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-cancelled:'||i.id,'mags-deleted:'||i.id,'discarded:'||i.id))
            AND EXISTS(SELECT 1 FROM tasks WHERE idea_id=i.id)
            AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=i.id AND status IN ('failed','cancelled'))
            AND (EXISTS(SELECT 1 FROM tasks WHERE idea_id=i.id AND attempts>0)
                 OR EXISTS(SELECT 1 FROM meta WHERE key='merge-done:'||i.id)))",[]))
    }
}

impl Db {
    pub(crate) fn claim_recovered(
        &self,
        idea: &str,
        task: &str,
        summary: &str,
        queue: i64,
    ) -> Result<bool> {
        let mut c = self.conn.lock();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let changed=tx.execute("INSERT OR IGNORE INTO meta(key,value) SELECT 'resource-recovered:'||?1,?2
            WHERE EXISTS(SELECT 1 FROM ideas WHERE id=?1 AND gate='approved')
            AND EXISTS(SELECT 1 FROM backlog WHERE id=?4 AND idea_id=?1 AND status='failed')
            AND EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND task_id=?2 AND status='failed' AND summary=?3)
            AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND task_id!=?2 AND status NOT IN ('done','cancelled'))
            AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-pause:'||?1,'discarded:'||?1,'mags-cancelled:'||?1,'mags-deleted:'||?1,
               'merge-blocked:'||?1,'merge-done:'||?1,'main-merge:'||?1,'main-merge-undone:'||?1) OR instr(key,'mags-pause:'||?1||'/')=1)",
            params![idea,task,summary,queue])?;
        if changed == 0 {
            return Ok(false);
        }
        tx.execute("WITH RECURSIVE retry(id) AS (
            SELECT task_id FROM tasks WHERE idea_id=?1 AND task_id=?2
            UNION SELECT t.task_id FROM tasks t,json_each(t.deps) d JOIN retry ON retry.id=d.value
            WHERE t.idea_id=?1 AND t.status='cancelled')
            UPDATE tasks SET status='pending',retries=0,updated_ms=?3 WHERE idea_id=?1 AND task_id IN (SELECT id FROM retry)",
            params![idea,task,now_ms()])?;
        tx.execute("UPDATE backlog SET status='running',finished_ms=NULL,note='Recovered, resuming unfinished tasks' WHERE id=?",[queue])?;
        tx.commit()?;
        Ok(true)
    }
}
