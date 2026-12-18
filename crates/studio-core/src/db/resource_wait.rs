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
        self.defer_active_worker(idea, id, resource, now, TaskStatus::Running)
    }

    pub(crate) fn defer_active_worker(
        &self,
        idea: &str,
        id: &str,
        resource: &str,
        now: i64,
        expected: TaskStatus,
    ) -> Result<Option<i64>> {
        anyhow::ensure!(matches!(expected, TaskStatus::Running | TaskStatus::AwaitingReview));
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
            WHERE idea_id=?1 AND task_id=?2 AND status=?5
            AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-cancelled:'||?1,'mags-deleted:'||?1,'mags-pause:'||?1,'mags-pause:'||?1||'/'||?2,'mags-drain:'||?1||'/'||?2))",
            params![idea,id,now,msg,enum_str(&expected)])?;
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
    // Check the complete failure set in the same transaction as the reset.
    // A new failure, hold, manual retry or another owner invalidates this claim.
    pub(crate) fn claim_recovered(
        &self,
        idea: &str,
        failures: &[(String, String)],
        queue: i64,
        incident: &str,
    ) -> Result<bool> {
        self.claim_recovered_with_inputs(idea,failures,queue,incident,None)
    }
    pub(crate) fn claim_recovered_with_inputs(
        &self, idea:&str, failures:&[(String,String)], queue:i64, incident:&str,
        inputs:Option<(&str,&str)>,
    )->Result<bool>{
        if failures.is_empty() {
            return Ok(false);
        }
        let mut c = self.conn.lock();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let key = format!("resource-recovered-v2:{idea}:{incident}");
        if tx.execute("INSERT OR IGNORE INTO meta(key,value) SELECT ?3,?4
            WHERE EXISTS(SELECT 1 FROM ideas WHERE id=?1 AND gate='approved')
            AND EXISTS(SELECT 1 FROM backlog WHERE id=?2 AND idea_id=?1 AND status='failed')
            AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND status NOT IN ('done','failed','cancelled'))
            AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-pause:'||?1,'discarded:'||?1,'mags-cancelled:'||?1,'mags-deleted:'||?1,
               'merge-blocked:'||?1,'merge-done:'||?1,'main-merge:'||?1,'main-merge-undone:'||?1) OR instr(key,'mags-pause:'||?1||'/')=1 OR instr(key,'mags-drain:'||?1||'/')=1)",
            params![idea,queue,key,now_ms().to_string()])?!=1{return Ok(false)}
        let observed = tx.prepare("SELECT task_id,COALESCE(summary,'') FROM tasks WHERE idea_id=? AND status='failed' ORDER BY task_id")?
            .query_map([idea],|r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?)))?.collect::<rusqlite::Result<Vec<_>>>()?;
        if observed != failures {
            return Ok(false);
        }
        if let Some((incident_key,links))=inputs {
            if tx.execute("INSERT OR IGNORE INTO meta(key,value) SELECT 'task-links-v1:'||?1,?2
                WHERE EXISTS(SELECT 1 FROM meta WHERE key=?3 AND value=?4)",
                params![idea,links,incident_key,incident])?!=1 {return Ok(false)}
        }
        tx.execute("WITH RECURSIVE retry(id) AS (
            SELECT task_id FROM tasks WHERE idea_id=?1 AND status='failed'
            UNION SELECT t.task_id FROM tasks t,json_each(t.deps) d JOIN retry ON retry.id=d.value
            WHERE t.idea_id=?1 AND t.status='cancelled')
            UPDATE tasks SET status='pending',retries=0,updated_ms=?2 WHERE idea_id=?1 AND task_id IN (SELECT id FROM retry)",
            params![idea,now_ms()])?;
        let note=if inputs.is_some(){"Waiting for verified workflow inputs"}else{"Recovered, resuming unfinished tasks"};
        tx.execute("UPDATE backlog SET status='running',finished_ms=NULL,note=? WHERE id=?",params![note,queue])?;
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn claim_plan_retry(&self, item: &BacklogItem, idea: &str) -> Result<bool> {
        let mut c = self.conn.lock();
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.execute("UPDATE backlog SET status='running',finished_ms=NULL,note='Retrying blueprint on the original workflow'
            WHERE id=?2 AND idea_id=?1 AND status='failed' AND note IS ?3 AND finished_ms IS ?4
            AND EXISTS(SELECT 1 FROM ideas WHERE id=?1 AND gate IN ('drafting','revising','critiquing') AND blueprint IS NULL)
            AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1)
            AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-pause:'||?1,'discarded:'||?1,'mags-cancelled:'||?1,'mags-deleted:'||?1,
               'merge-blocked:'||?1,'merge-done:'||?1,'main-merge:'||?1,'main-merge-undone:'||?1,'blueprint-flight:'||?1))",
            params![idea,item.id,item.note,item.finished_ms])?!=1{return Ok(false)}
        tx.execute("INSERT OR REPLACE INTO meta(key,value) SELECT 'mags-plan-retry:'||?1,value FROM meta WHERE key='mags-plan-error:'||?1",[idea])?;
        tx.execute("INSERT INTO meta(key,value) VALUES('planner-backoff:'||?1,'1')
            ON CONFLICT(key) DO UPDATE SET value=CAST(min(5,CAST(meta.value AS INTEGER)+1) AS TEXT)",[idea])?;
        tx.execute("DELETE FROM meta WHERE key='mags-plan-error:'||?1", [idea])?;
        tx.execute(
            "UPDATE ideas SET gate='drafting',updated_ms=?2 WHERE id=?1",
            params![idea, now_ms()],
        )?;
        tx.commit()?;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn retry_claim_is_atomic_scoped_and_fenced_by_holds_and_evidence() {
        let tmp = tempfile::tempdir().unwrap();
        let db = Db::open(&tmp.path().join("studio.db")).unwrap();
        let idea = db
            .create_idea("queue", "prompt", "Full-Feature", None)
            .unwrap();
        let q = db.backlog_add("prompt", &[], &[], 1).unwrap();
        db.backlog_set_status(q, BacklogStatus::Failed, Some(&idea), Some("capacity"))
            .unwrap();
        let item = db.backlog_item(q).unwrap().unwrap();
        let hold = format!("mags-pause:{idea}");
        db.meta_set(&hold, "1").unwrap();
        assert!(!db.claim_plan_retry(&item, &idea).unwrap());
        db.meta_delete(&hold).unwrap();
        db.meta_set(&format!("mags-plan-error:{idea}"), "capacity")
            .unwrap();
        assert!(db.claim_plan_retry(&item, &idea).unwrap());
        assert!(!db.claim_plan_retry(&item, &idea).unwrap());
        assert_eq!(db.ideas().unwrap().len(), 1);
        assert!(db
            .meta_get(&format!("mags-plan-error:{idea}"))
            .unwrap()
            .is_none());
        db.set_gate(&idea, GateState::Approved).unwrap();
        let dag = crate::blueprint::tests::sample().to_dag().unwrap();
        let mut nodes: Vec<_> = dag.nodes().cloned().collect();
        nodes[0].status = TaskStatus::Done;
        nodes[1].status = TaskStatus::Failed;
        nodes[2].status = TaskStatus::Failed;
        nodes[3].status = TaskStatus::Cancelled;
        nodes[3].deps = vec![nodes[2].id.clone()];
        db.upsert_tasks(&idea, &nodes).unwrap();
        db.backlog_set_status(q, BacklogStatus::Failed, None, Some("capacity"))
            .unwrap();
        let mut failed = vec![
            (nodes[1].id.clone(), "".to_string()),
            (nodes[2].id.clone(), "".to_string()),
        ];
        failed.sort();
        let claim = |list: &[(String, String)]| db.claim_recovered(&idea, list, q, "test").unwrap();
        assert!(!claim(&failed[..1]));
        let hold = format!("mags-pause:{idea}/{}", nodes[1].id);
        db.meta_set(&hold, "true").unwrap();
        assert!(!claim(&failed));
        db.meta_delete(&hold).unwrap();
        assert!(claim(&failed));
        assert!(!claim(&failed));
        let tasks = db.tasks(&idea).unwrap();
        assert_eq!(tasks[0].0.status, TaskStatus::Done);
        assert!(tasks[1..]
            .iter()
            .all(|(n, _, _)| n.status == TaskStatus::Pending));
        assert_eq!(
            db.backlog_item(q).unwrap().unwrap().status,
            BacklogStatus::Running
        );
    }
}
