//! Project-local durable log and projection. State and outbox rows commit together.
//! No prompts, paths, stdout or tool inputs are put in the public event stream.
use super::*;
use crate::db::{now_ms, Db};
use anyhow::Result;
use rusqlite::{params, Connection};

pub(crate) fn migrate(c: &Connection) -> Result<()> {
    let current: bool = c.query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key='reliability-v2' AND value='1')",
        [],
        |r| r.get(0),
    )?;
    c.execute_batch("CREATE TABLE IF NOT EXISTS agent_assignments(seq INTEGER PRIMARY KEY,identity TEXT NOT NULL);
        CREATE INDEX IF NOT EXISTS by_agent ON agent_assignments(identity,seq)")?;
    if !current {
        c.execute_batch(include_str!("store.sql"))?;
    }
    // Change the projection atomically for both new and reliability-v2 databases.
    // Read-only opens of an up-to-date project must not take a writer lock.
    let projected = |conn: &Connection| conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='view' AND name='workflow_state_v2'
           AND instr(sql, 'repair-adopted-v1:')>0)", [], |r| r.get::<_, bool>(0),
    );
    if !projected(c)? {
        // Another opener may have completed the upgrade while this one waited.
        let tx = rusqlite::Transaction::new_unchecked(c, rusqlite::TransactionBehavior::Immediate)?;
        if !projected(&tx)? {
            tx.execute_batch(include_str!("workflow_state.sql"))?;
        }
        tx.commit()?;
    }
    // Existing projects already carry the reliability-v2 marker. Add these
    // indexes after the artifact table exists on either migration path.
    c.execute_batch(
        "CREATE INDEX IF NOT EXISTS history_recent ON tasks(updated_ms DESC,idea_id,task_id)
             WHERE status IN ('done','running');
         CREATE INDEX IF NOT EXISTS history_task_id ON tasks(task_id COLLATE NOCASE,updated_ms DESC,idea_id)
             WHERE status IN ('done','running');
         CREATE INDEX IF NOT EXISTS history_revision ON artifacts(revision COLLATE NOCASE,stamp,idea,task);",
    )?;
    Ok(())
}
pub(crate) fn history(c:&Connection) -> rusqlite::Result<BTreeMap<String,Vec<u64>>> {

    let mut history:BTreeMap<String,Vec<u64>>=BTreeMap::new();
    let mut stmt=c.prepare("SELECT role,elapsed FROM worker_samples WHERE elapsed BETWEEN 1000 AND 86400000 ORDER BY seq DESC LIMIT 1024")?;
    for row in stmt.query_map([],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)? as u64)))?{
        let (role,ms)=row?;history.entry(role).or_default().push(ms);
    }
    Ok(history)
}
impl Db {
    pub fn record_memory(
        &self,
        role: crate::roles::Role,
        bullet: &str,
        heading: Option<&str>,
    ) -> Result<()> {
        let clean = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
        let text = crate::doctor::Redactor::from_env(Vec::new())
            .redact(&clean(bullet.trim().trim_start_matches("- ")));
        let section = clean(heading.unwrap_or("Notes"));
        anyhow::ensure!(
            !text.is_empty() && text.len() <= 400 && section.len() <= 100,
            "Memory entry is empty or too long"
        );
        self.with(|c| {
            c.execute(
                "INSERT OR IGNORE INTO role_notes(role,section,body,at_ms) VALUES(?,?,?,?)",
                params![role.dir(), section, text, now_ms()],
            )
        })?;
        Ok(())
    }
    pub fn role_notes(&self, role: crate::roles::Role) -> Result<String> {
        self.with(|c| {
            let mut stmt = c.prepare(
                "SELECT section,body FROM role_notes WHERE role=? ORDER BY id DESC LIMIT 32",
            )?;
            let rows = stmt
                .query_map([role.dir()], |r| {
                    Ok(format!(
                        "- [{}] {}",
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?
                    ))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(rows.join("\n").chars().take(6000).collect())
        })
    }
    // Bind the configured agent to an actual running transition. A replayed
    // start cannot teach the estimator twice or reattribute a failed attempt.
    pub(crate) fn agent_history(&self,idea:&str,task:&str,identity:&str)->Result<Option<(u64,u64)>>{
        self.with(|c|{
            c.execute("INSERT OR IGNORE INTO agent_assignments(seq,identity)
              SELECT seq,?3 FROM workflow_events WHERE idea=?1 AND task=?2 AND kind='task' AND state='running' ORDER BY seq DESC LIMIT 1",params![idea,task,identity])?;
            let mut stmt=c.prepare("SELECT e.state,e.at_ms-s.at_ms FROM agent_assignments a
              JOIN workflow_events s ON a.seq=s.seq JOIN workflow_events e ON e.seq=(
              SELECT t.seq FROM workflow_events t WHERE t.idea=s.idea AND t.task=s.task AND t.kind='task'
              AND t.seq>s.seq AND t.state<>'awaiting-review' ORDER BY t.seq LIMIT 1)
              WHERE a.identity=? AND e.state IN ('done','failed') AND e.at_ms>=s.at_ms ORDER BY s.seq DESC LIMIT 128")?;
            let rows=stmt.query_map([identity],|r|Ok((r.get::<_,String>(0)?,r.get::<_,i64>(1)?)))?;
            let mut total=0u64;let mut times=Vec::new();
            for row in rows{
                let (state,elapsed)=row?;
                total+=1;
                if state=="done"{times.push(elapsed as u64)}
            }
            if total<3||times.is_empty(){return Ok(None)}
            times.sort_unstable();
            Ok(Some(((times.len() as u64+1)*100/(total+2),times[times.len()/2])))
        })
    }
    pub fn timing_history(&self) -> Result<BTreeMap<String, Vec<u64>>> {
        self.with(history)
    }
    pub fn decisions(&self, idea: &str) -> Result<BTreeMap<String, String>> {
        self.with(|c|{
            // The incumbent stops renewing offers during a checkpoint drain.
            // Overlay its actual admission barrier without refreshing a stale
            // reservation or overwriting more specific prerequisite holds.
            let mut stmt=c.prepare("WITH barrier AS (
                SELECT EXISTS(SELECT 1 FROM meta WHERE key='service-drain-v2') AS active
            )
            SELECT d.task, CASE WHEN barrier.active AND d.reason GLOB 'Ready · *'
                THEN 'Waiting for worker handoff · active tasks are finishing' ELSE d.reason END
            FROM dispatch_status d
            JOIN tasks t ON t.idea_id=d.idea AND t.task_id=d.task
            LEFT JOIN dispatch_heartbeat h ON h.idea=d.idea CROSS JOIN barrier
            WHERE d.idea=? AND t.status IN ('pending','ready') AND d.at_ms>=t.updated_ms
             AND (max(d.at_ms,coalesce(h.at_ms,0))>? OR (barrier.active AND d.reason GLOB 'Ready · *'))")?;
            let values=stmt.query_map(params![idea,now_ms()-30_000],|r|Ok((r.get(0)?,r.get(1)?)))?.collect();
            values
        })
    }
    pub fn explain_dispatch(&self, idea: &str, reasons: &BTreeMap<String, String>) -> Result<bool> {
        self.with(|c| {
            let tx=c.unchecked_transaction()?;
            let at=now_ms();
            let mut changed=false;
            // Read once. Rewriting the same explanation for every pending
            // task used to dominate WAL traffic on quiet projects.
            {
                let mut q=tx.prepare_cached("SELECT t.task_id,d.reason,d.at_ms,t.updated_ms
                    FROM tasks t LEFT JOIN dispatch_status d ON d.idea=t.idea_id AND d.task=t.task_id
                    WHERE t.idea_id=? AND t.status IN ('ready','pending')")?;
                let mut write=tx.prepare_cached("INSERT INTO dispatch_status(idea,task,reason,at_ms) VALUES(?1,?2,?3,?4)
                    ON CONFLICT(idea,task) DO UPDATE SET reason=excluded.reason,at_ms=excluded.at_ms")?;
                let mut rows=q.query([idea])?;
                let mut updates=Vec::new();
                while let Some(r)=rows.next()? {
                    let id=r.get::<_, String>(0)?;
                    let Some(reason)=reasons.get(&id) else { continue };
                    let prior=r.get::<_,Option<String>>(1)?;
                    let stamp=r.get::<_,Option<i64>>(2)?.unwrap_or(0);
                    if prior.as_ref()!=Some(reason) || stamp<r.get::<_,i64>(3)? || stamp>at {
                        updates.push((id,reason));
                    }
                }
                drop(rows);
                for (id,reason) in updates {
                    changed |= write.execute(params![idea,id,reason,at])? > 0;
                }
            }
            tx.execute("INSERT INTO dispatch_heartbeat(idea,at_ms) VALUES(?1,?2) ON CONFLICT(idea)
                DO UPDATE SET at_ms=excluded.at_ms WHERE dispatch_heartbeat.at_ms<?2-15000 OR dispatch_heartbeat.at_ms>?2",
                params![idea,at])?;
            tx.commit()?;
            Ok(changed)
        })
    }
    pub fn publish_note(&self, idea: &str, task: &str, note: &str) -> Result<()> {
        let scrubbed = crate::doctor::Redactor::from_env(Vec::new()).redact(note);
        let text = scrubbed.trim();
        if text.is_empty() || text.len() > 4096 {
            return Ok(());
        }
        let (kind, target) = if let Ok(v) = serde_json::from_str::<serde_json::Value>(text) {
            let kind = match v["kind"].as_str() {
                Some(
                    x @ ("request" | "contract" | "artifact" | "blocker" | "review" | "handoff"
                    | "ack"),
                ) => x.to_string(),
                _ => "note".into(),
            };
            let target = v["target"]
                .as_str()
                .filter(|s| s.len() <= 160)
                .unwrap_or(idea)
                .to_string();
            (kind, target)
        } else {
            ("note".to_string(), idea.to_string())
        };
        // Only a known task can send, routing is local to this project.
        self.with(|c|c.execute("INSERT OR IGNORE INTO team_messages(sender,task,kind,target,body,at_ms)
            SELECT ?1,?2,?3,?4,?5,?6 WHERE EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND task_id=?2 AND status='running')
            AND EXISTS(SELECT 1 FROM ideas WHERE id=?4) AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-deleted:'||?4,'mags-cancelled:'||?4))",
            params![idea,task,kind,target,text,now_ms()]))?;
        Ok(())
    }
    pub fn inbox(&self, idea: &str, task: &str) -> Result<Vec<serde_json::Value>> {
        self.with(|c|{
            let mut stmt=c.prepare("SELECT id,sender,task,kind,body FROM team_messages WHERE target=?1 AND NOT(sender=?1 AND task=?2) AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-deleted:'||sender,'mags-cancelled:'||sender)) ORDER BY id DESC LIMIT 12")?;
            let rows=stmt.query_map(params![idea,task],|r|Ok(serde_json::json!({"id":r.get::<_,i64>(0)?,"workflow":r.get::<_,String>(1)?,"task":r.get::<_,String>(2)?,"kind":r.get::<_,String>(3)?,"message":r.get::<_,String>(4)?})))?.collect();
            rows
        })
    }
}
