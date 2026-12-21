//! A workflow hold and each of its task holds are independent. Only a hold
//! created here can release a parked row. Budget and cloud holds have other owners.
use super::*;
use sha2::{Digest, Sha256};

fn key(idea: &str, task: Option<&str>) -> String {
    task.map_or_else(
        || format!("mags-pause:{idea}"),
        |id| format!("mags-pause:{idea}/{id}"),
    )
}

fn has(c: &Connection, k: &str) -> rusqlite::Result<bool> {
    c.query_row("SELECT EXISTS(SELECT 1 FROM meta WHERE key=?)", [k], |r| {
        r.get(0)
    })
}
fn held(c: &Connection, idea: &str, id: &str) -> rusqlite::Result<bool> {
    Ok(has(c, &key(idea, None))? || has(c, &key(idea, Some(id)))?)
}
pub(super) fn revision(c: &Connection, idea: &str) -> rusqlite::Result<String> {
    let state:String=c.query_row(
        "SELECT COALESCE(group_concat(s,'|'),'') FROM (SELECT task_id||'.'||status||'.'||attempts||'.'||updated_ms AS s FROM tasks WHERE idea_id=? ORDER BY task_id)",
        [idea],|r|r.get(0))?;
    let stamp: String = c.query_row(
        "SELECT COALESCE((SELECT value FROM meta WHERE key=?),'')",
        [format!("mags-control:{idea}")],
        |r| r.get(0),
    )?;
    let version: String = c
        .query_row(
            "SELECT gate||'.'||updated_ms FROM ideas WHERE id=?",
            [idea],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or_default();
    Ok(activity_digest(&state,&stamp,&version))
}
fn activity_digest(state:&str, stamp:&str, version:&str) -> String {
    Sha256::digest(format!("{state}\n{stamp}\n{version}").as_bytes()).iter().map(|v|format!("{v:02x}")).collect()
}

// A phone can send a hold for the exact state just before an authorized
// start. Keep only a contiguous suffix of starts which are *still running*.
// The durable per-grant receipt is independent of this bounded, disposable
// history. Losing any evidence removes the exception, never the normal CAS.
const MAX_STARTS: usize = 64;
const BINDING: &str = "mags-authorized-dispatch-v1";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    before: String,
    task: String,
    nonce: String,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Starts {
    scope: String,
    cursor: i64,
    after: String,
    starts: Vec<Start>,
}

fn start_key(idea: &str) -> String {
    format!("dispatch-holds-v1:{idea}")
}

fn used(nonce: &str) -> String {
    format!("dispatch-used-v1:{nonce}")
}

fn digest(value: impl Serialize) -> Result<String> {
    Ok(Sha256::digest(serde_json::to_vec(&value)?)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}

impl Starts {
    // Shape rotates on graph edits, cursor advances on status/attempt ABA.
    // The scheduler's global policy still fences new claims. After a claim,
    // scoped triggers invalidate its bridge on that workflow's owner, gate,
    // plan or hold edits without invalidating unrelated workflows.
    fn scope(c: &Connection, idea: &str) -> Result<Option<(String, i64)>> {
        let row = c
            .query_row(
                "SELECT v.shape,v.cursor,p.schema_version,i.seq,i.created_ms,i.blueprint,m.value
             FROM scheduler_versions v JOIN ideas i ON i.id=v.idea
             JOIN pragma_schema_version p
             JOIN meta m ON m.key=?2
             WHERE v.idea=?1 AND i.gate='approved' AND length(m.value)>0
               AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN (
                   'mags-cancelled:'||?1,'mags-deleted:'||?1,'discarded:'||?1))",
                params![idea, BINDING],
                |r| {
                    Ok((
                        r.get::<_, i64>(1)?,
                        (
                            r.get::<_, String>(0)?,
                            r.get::<_, i64>(2)?,
                            r.get::<_, i64>(3)?,
                            r.get::<_, i64>(4)?,
                            r.get::<_, Option<String>>(5)?,
                            r.get::<_, String>(6)?,
                        ),
                    ))
                },
            )
            .optional()?;
        row.map(|(cursor, generation)| Ok((digest((idea, generation))?, cursor)))
            .transpose()
    }

    fn live(&self, c: &Connection, idea: &str) -> Result<bool> {
        let Some(last) = self.starts.last() else {
            return Ok(false);
        };
        if self.starts.len() > MAX_STARTS || self.cursor < self.starts.len() as i64 {
            return Ok(false);
        }
        let Some((scope, cursor)) = Self::scope(c, idea)? else {
            return Ok(false);
        };
        if self.scope != scope || self.cursor != cursor {
            return Ok(false);
        }
        if !c.query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key='mags-control:'||?1 AND value=?2)",
            params![idea, last.nonce],
            |r| r.get::<_, bool>(0),
        )? {
            return Ok(false);
        }
        let mut proof = c.prepare_cached(
            "SELECT EXISTS(SELECT 1 FROM scheduler_delta d
             JOIN tasks t ON t.idea_id=d.idea AND t.task_id=d.task
             JOIN meta m ON m.key=?4 AND m.value=?5
             WHERE d.idea=?1 AND d.cursor=?2 AND d.task=?3
               AND d.status='running' AND t.status='running' AND d.attempts=t.attempts)",
        )?;
        let mut unique = std::collections::BTreeSet::new();
        for (offset, start) in self.starts.iter().rev().enumerate() {
            let position = cursor - offset as i64;
            if !unique.insert(&start.task)
                || !proof.query_row(
                    params![
                        idea,
                        position,
                        start.task,
                        used(&start.nonce),
                        digest((&scope, position, start))?
                    ],
                    |r| r.get::<_, bool>(0),
                )?
            {
                return Ok(false);
            }
        }
        Ok(true)
    }

    fn load(c: &Connection, idea: &str, current: Option<&str>) -> Result<Option<Self>> {
        let raw: Option<String> = c
            .query_row(
                "SELECT value FROM meta WHERE key=?1 AND length(CAST(value AS BLOB))<=65536",
                [start_key(idea)],
                |r| r.get(0),
            )
            .optional()?;
        let Some(history) = raw.and_then(|s| serde_json::from_str::<Self>(&s).ok()) else {
            return Ok(None);
        };
        let matches = match current {
            Some(stamp) => history.after == stamp,
            None => history.after == revision(c, idea)?,
        };
        Ok((matches && history.live(c, idea)?).then_some(history))
    }

    fn save(&mut self, c: &Connection, idea: &str) -> Result<()> {
        self.after = revision(c, idea)?;
        c.execute(
            "INSERT OR REPLACE INTO meta VALUES(?1,?2)",
            params![start_key(idea), serde_json::to_string(self)?],
        )?;
        Ok(())
    }

    fn covers(&self, c: &Connection, idea: &str, before: &str, task: Option<&str>) -> Result<bool> {
        let Some(offset) = self.starts.iter().position(|s| s.before == before) else {
            return Ok(false);
        };
        let Some(id) = task else { return Ok(true) };
        if self.starts[offset..].iter().any(|s| s.task == id) {
            return Ok(true);
        }
        // If only its siblings started, the uninterrupted cursor proof
        // establishes that this pending task is still the one displayed.
        Ok(c.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND task_id=?2
               AND status IN ('pending','ready'))",
            params![idea, id],
            |r| r.get(0),
        )?)
    }
}

// Recording a running worker's thread also updates the time in the legacy
// phone stamp. Carry a verified history over exactly this bookkeeping write
// inside the same transaction. Never restamp an already stale history.
pub(super) fn record_thread(
    conn: &mut Connection,
    idea: &str,
    task: &str,
    update: impl FnOnce(&Connection) -> rusqlite::Result<()>,
) -> Result<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let prior = has(&tx, &start_key(idea))?;
    let history = if prior {
        Starts::load(&tx, idea, None)?
    } else {
        None
    };
    update(&tx)?;
    if let Some(mut h) = history.filter(|h| h.starts.iter().any(|s| s.task == task)) {
        if h.live(&tx, idea)? {
            h.save(&tx, idea)?;
            return Ok(tx.commit()?);
        }
    }
    if prior {
        // Once broken, no timestamp rollback can resurrect this chain.
        tx.execute("DELETE FROM meta WHERE key=?", [start_key(idea)])?;
    }
    tx.commit()?;
    Ok(())
}

fn park(c: &Connection, idea: &str, id: &str) -> rusqlite::Result<()> {
    let n=c.execute("UPDATE tasks SET status='paused',updated_ms=?3 WHERE idea_id=?1 AND task_id=?2 AND status IN ('ready','pending','running')",params![idea,id,now_ms()])?;
    if n > 0 {
        c.execute(
            "INSERT OR REPLACE INTO meta VALUES(?,'1')",
            [format!("mags-parked:{idea}/{id}")],
        )?;
    }
    Ok(())
}

impl Db {
    // Claim exactly once before the external RPC. Ambiguous delivery must never
    // cause an automatic second steer, even after a process restart.
    pub(crate) fn claim_message(&self,ticket:&str,idea:&str,task:&str,thread:&str,digest:&str)->Result<bool> {
        let mut conn=self.conn.lock();
        let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if has(&tx,ticket)? {return Ok(false)}
        let valid=revision(&tx,idea)?==digest && !held(&tx,idea,task)? &&
            tx.query_row("SELECT EXISTS(SELECT 1 FROM tasks t JOIN ideas i ON i.id=t.idea_id
                WHERE t.idea_id=?1 AND t.task_id=?2 AND t.thread_id=?3 AND t.status='running' AND i.gate='approved'
                AND NOT EXISTS(SELECT 1 FROM meta WHERE key='mags-deleted:'||i.id OR key='mags-cancelled:'||i.id))",
                params![idea,task,thread],|r|r.get::<_,bool>(0))?;
        tx.execute("INSERT INTO meta VALUES(?,?)",params![ticket,if valid {"delivering"}else{"stale"}])?;
        tx.commit()?;
        Ok(valid)
    }
    pub(crate) fn finish_message(&self,ticket:&str,thread:&str,turn:&str,text:&str)->Result<()> {
        let mut conn=self.conn.lock();
        let tx=conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if tx.execute("UPDATE meta SET value='started' WHERE key=? AND value='delivering'",[ticket])?==1 {
            tx.execute("INSERT INTO thread_events(thread_id,turn_id,item_id,ts_ms,kind,title,body)
                VALUES(?,?,?,?,'phone-message','You',?)",params![thread,turn,ticket,now_ms(),text])?;
        }
        tx.commit()?;
        Ok(())
    }

    pub fn manually_paused(&self, idea: &str, task: Option<&str>) -> Result<bool> {
        self.with(|c| has(c, &key(idea, task)))
    }
    // Commit the request, all pending reservations, and its phone receipt together.
    pub(crate) fn change_pause(
        &self,
        idea: &str,
        task: Option<&str>,
        pause: bool,
        request: Option<(&str, &str)>,
    ) -> Result<Option<Vec<String>>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let flag = key(idea, task);
        if let Some((ticket, digest)) = request {
            if has(&tx, ticket)? {
                return Ok(None);
            }
            let current = revision(&tx, idea)?;
            if current != digest {
                if !pause {
                    return Ok(None);
                }
                let Some(starts) = Starts::load(&tx, idea, Some(&current))? else {
                    return Ok(None);
                };
                if !starts.covers(&tx, idea, digest, task)? {
                    return Ok(None);
                }
            }
        }
        if has(&tx, &flag)? == pause
            || !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM ideas WHERE id=? AND gate='approved' AND NOT EXISTS(SELECT 1 FROM meta WHERE key='mags-deleted:'||ideas.id))",
                [idea],
                |r| r.get::<_, bool>(0),
            )?
        {
            return Ok(None);
        }
        let rows = {
            let mut st = tx.prepare(
                "SELECT task_id,status FROM tasks WHERE idea_id=?1 AND (?2 IS NULL OR task_id=?2)",
            )?;
            let result = st
                .query_map(params![idea, task], |r| {
                    Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
                })?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            result
        };
        let mut eligible = false;
        for (id, state) in &rows {
            if matches!(state.as_str(), "pending" | "ready" | "running")
                || task.is_none() && matches!(state.as_str(), "paused" | "awaiting-review")
                || state == "paused" && has(&tx, &format!("mags-parked:{idea}/{id}"))?
            {
                eligible = true;
                break;
            }
        }
        if rows.is_empty() || pause && !eligible {
            return Ok(None);
        }
        if pause {
            tx.execute("INSERT INTO meta VALUES(?,'1')", [&flag])?;
        } else {
            tx.execute("DELETE FROM meta WHERE key=?", [&flag])?;
        }
        let mut drain = vec![];
        for (id, state) in rows {
            let mine = format!("mags-parked:{idea}/{id}");
            if pause {
                if state == "running" {
                    tx.execute(
                        "INSERT OR REPLACE INTO meta VALUES(?,'1')",
                        [format!("mags-drain:{idea}/{id}")],
                    )?;
                    drain.push(id);
                } else if matches!(state.as_str(), "pending" | "ready") {
                    park(&tx, idea, &id)?;
                }
            } else if state == "paused" && has(&tx, &mine)? && !held(&tx, idea, &id)? {
                tx.execute("UPDATE tasks SET status='pending',updated_ms=?3 WHERE idea_id=?1 AND task_id=?2 AND status='paused'",params![idea,id,now_ms()])?;
                tx.execute("DELETE FROM meta WHERE key=?", [mine])?;
            }
        }
        tx.execute("DELETE FROM meta WHERE key=?", [start_key(idea)])?;
        let stamp = uuid::Uuid::new_v4().to_string();
        tx.execute(
            "INSERT OR REPLACE INTO meta VALUES(?,?)",
            params![format!("mags-control:{idea}"), stamp],
        )?;
        tx.execute(
            "UPDATE ideas SET updated_ms=? WHERE id=?",
            params![now_ms(), idea],
        )?;
        if let Some((ticket, _)) = request {
            tx.execute("INSERT INTO meta VALUES(?,'started')", [ticket])?;
        }
        tx.commit()?;
        Ok(Some(drain))
    }

    /// Claim and manual pause serialize even if a stale DAG was read a moment ago.
    #[cfg(test)]
    pub(crate) fn reserve_task(&self, idea: &str, id: &str) -> Result<bool> {
        let view=self.scheduler_view(idea)?;
        self.claim_checked(idea,id,&view.version,false)
    }

    pub(crate) fn reserve_version(&self, idea: &str, id: &str, version: &scheduler::Version) -> Result<bool> {
        self.claim_checked(idea,id,version,true)
    }

    fn claim_checked(
        &self,
        idea: &str,
        id: &str,
        version: &scheduler::Version,
        approved: bool,
    ) -> Result<bool> {
        self.try_admit(|c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let claimed = Self::claim_row(&tx, idea, id, version, approved, None)?;
            tx.commit()?;
            Ok(claimed)
        })
    }

    pub(crate) fn dispatch_stamp(&self, idea: &str) -> Result<String> {
        self.with(|c| {
            let tx = c.unchecked_transaction()?;
            let stamp = revision(&tx, idea)?;
            tx.commit()?;
            Ok(stamp)
        })
    }

    /// Consume an authorized dispatch exactly once, in the same transaction
    /// as the ordinary eligibility CAS. The deadline check must be local.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reserve_authorized(
        &self,
        idea: &str,
        id: &str,
        version: &scheduler::Version,
        stamp: &str,
        nonce: &str,
        expected_binding: &str,
        expected_attempt: u32,
        fresh: impl FnOnce() -> bool,
    ) -> Result<bool> {
        if expected_binding.is_empty()
            || !uuid::Uuid::parse_str(nonce).is_ok_and(|u| !u.is_nil() && u.to_string() == nonce)
        {
            return Ok(false);
        }
        self.try_admit(|c| {
            let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            if has(&tx, &used(nonce))? || revision(&tx, idea)? != stamp
                || !tx.query_row(
                    "SELECT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND task_id=?2 AND attempts=?3)",
                    params![idea, id, expected_attempt], |r| r.get::<_, bool>(0),
                )? {
                return Ok(false);
            }
            if !durable::consume(&tx, self.durable_instance, idea, id, version, stamp, nonce, expected_binding, expected_attempt)? {
                return Ok(false);
            }
            let prior = Starts::load(&tx, idea, Some(stamp))?;
            if !Self::claim_row(&tx, idea, id, version, true, Some(expected_binding))? {
                return Ok(false);
            }
            let Some((scope, cursor)) = Starts::scope(&tx, idea)? else { return Ok(false) };
            if version.cursor.checked_add(1) != Some(cursor) {
                return Ok(false);
            }
            let mut starts = prior.map_or_else(Vec::new, |h| h.starts);
            if starts.len() == MAX_STARTS {
                starts.remove(0);
            }
            let start = Start { before: stamp.into(), task: id.into(), nonce: nonce.into() };
            tx.execute(
                "INSERT INTO meta VALUES(?1,?2)",
                params![used(nonce), digest((&scope, cursor, &start))?],
            )?;
            // Make a subsequent retry a different generation even if the
            // clock repeats and all visible task fields return to old values.
            tx.execute(
                "INSERT OR REPLACE INTO meta VALUES(?1,?2)",
                params![format!("mags-control:{idea}"), nonce],
            )?;
            starts.push(start);
            let mut history = Starts { scope, cursor, after: String::new(), starts };
            if !history.live(&tx, idea)? {
                return Ok(false);
            }
            history.save(&tx, idea)?;
            if !fresh() {
                return Ok(false);
            }
            tx.commit()?;
            Ok(true)
        })
    }

    pub(crate) fn try_clear_service_drain(&self) -> Result<bool> {
        self.try_admit(|connection| {
            connection.execute("DELETE FROM meta WHERE key='service-drain-v2'", [])?;
            Ok(true)
        })
    }

    fn try_admit(&self, attempt: impl FnOnce(&mut Connection) -> Result<bool>) -> Result<bool> {
        // Admission is optional work. Back off immediately if the writer is
        // busy rather than delaying a cancellation or checkpoint behind it.
        let Some(mut c) = self.conn.try_lock() else {
            return Ok(false);
        };
        c.busy_timeout(std::time::Duration::ZERO)?;
        let result = attempt(&mut c);
        c.busy_timeout(std::time::Duration::from_secs(10))?;
        match result {
            Err(e)
                if matches!(
                    e.downcast_ref::<rusqlite::Error>()
                        .and_then(|e| e.sqlite_error_code()),
                    Some(rusqlite::ErrorCode::DatabaseBusy | rusqlite::ErrorCode::DatabaseLocked)
                ) =>
            {
                Ok(false)
            }
            other => other,
        }
    }

    fn claim_row(
        c: &Connection,
        idea: &str,
        id: &str,
        version: &scheduler::Version,
        approved: bool,
        binding: Option<&str>,
    ) -> Result<bool> {
        crate::engine::manifest::is_bound(c, idea)?;
        let changed = c.execute("UPDATE tasks SET status='running',updated_ms=?3 WHERE idea_id=?1 AND task_id=?2 AND status IN ('pending','ready')
            AND EXISTS (SELECT 1 FROM scheduler_versions WHERE idea=?1 AND shape=?6 AND cursor=?7)
            AND (SELECT policy FROM scheduler_epoch WHERE singleton=1)=?8
            AND (SELECT schema_version FROM pragma_schema_version)=?9
            AND (?10=0 OR EXISTS(SELECT 1 FROM ideas WHERE id=?1 AND gate='approved'))
            AND ((?11 IS NULL AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN (?12,'mags-durable-dispatch-v2'))
                  AND NOT (SELECT required FROM dispatch_required_v2))
              OR EXISTS(SELECT 1 FROM meta WHERE key=?12 AND value=?11))
            AND NOT EXISTS (SELECT 1 FROM meta WHERE key IN (?4,?5,'mags-cancelled:'||?1,'mags-deleted:'||?1,
                'mags-drain:'||?1||'/'||?2,'discarded:'||?1,'service-drain-v2'))
            AND NOT EXISTS (SELECT 1 FROM resource_wait WHERE idea_id=?1 AND task_id=?2 AND ready_ms>?3)
            AND NOT EXISTS (SELECT 1 FROM task_links l LEFT JOIN tasks p ON p.idea_id=l.idea AND p.task_id=l.producer WHERE l.idea=?1 AND l.consumer=?2 AND COALESCE(p.status,'missing')<>'done')
            AND (thread_id IS NULL OR EXISTS (SELECT 1 FROM meta WHERE key='task-tree:'||?1||':'||?2)
                OR NOT EXISTS (SELECT 1 FROM tasks peer WHERE peer.idea_id=?1 AND peer.status='running' AND peer.role=tasks.role AND peer.thread_id IS NOT NULL
                AND NOT EXISTS (SELECT 1 FROM meta WHERE key='task-tree:'||?1||':'||peer.task_id)))",
            params![idea,id,now_ms(),key(idea,None),key(idea,Some(id)),version.shape,version.cursor,version.policy,version.schema,approved,binding,BINDING])?;
        Ok(changed == 1)
    }

    /// Settle an interrupted worker once, including a quit during Pause or
    /// a rapid Pause then Resume. A committed result always wins this race.
    pub(crate) fn settle_pause(&self, idea: &str, id: &str, restart: bool) -> Result<bool> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let drain = format!("mags-drain:{idea}/{id}");
        let requested = has(&tx, &drain)?;
        let status: String = tx.query_row(
            "SELECT status FROM tasks WHERE idea_id=? AND task_id=?",
            params![idea, id],
            |r| r.get(0),
        )?;
        if status == "running" && (requested || restart) {
            if held(&tx, idea, id)? {
                park(&tx, idea, id)?;
            } else {
                tx.execute("UPDATE tasks SET status='pending',updated_ms=?3 WHERE idea_id=?1 AND task_id=?2 AND status='running'",params![idea,id,now_ms()])?;
            }
            tx.execute(
                "INSERT OR REPLACE INTO meta VALUES(?,'1')",
                [format!("mags-continue:{idea}/{id}")],
            )?;
        }
        if status == "done" || status == "awaiting-review" {
            tx.execute(
                "DELETE FROM meta WHERE key IN (?,?)",
                params![key(idea, Some(id)), format!("mags-continue:{idea}/{id}")],
            )?;
        }
        tx.execute("DELETE FROM meta WHERE key=?", [drain])?;
        if (status != "running" || requested || restart)
            && has(&tx, &start_key(idea))? && Starts::load(&tx, idea, None)?.is_none() {
            tx.execute("DELETE FROM meta WHERE key=?", [start_key(idea)])?;
        }
        tx.commit()?;
        Ok(requested || status != "running")
    }
}

impl Db {
    /// Terminal history lives outside the active list. Preserve task evidence,
    /// the idea sequence, usage accounting, Git worktrees and committed files.
    pub(crate) fn end_workflow(
        &self,
        idea: &str,
        remove: bool,
        request: Option<(&str, &str)>,
    ) -> Result<Option<Vec<String>>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some((ticket, digest)) = request {
            if has(&tx, ticket)? || revision(&tx, idea)? != digest {
                return Ok(None);
            }
        }
        let deleted = format!("mags-deleted:{idea}");
        let cancelled = format!("mags-cancelled:{idea}");
        if has(&tx, &deleted)? {
            return Ok(None);
        }
        let gate: Option<String> = tx
            .query_row("SELECT gate FROM ideas WHERE id=?", [idea], |r| r.get(0))
            .optional()?;
        let Some(gate) = gate else { return Ok(None) };
        let active:bool=tx.query_row("SELECT EXISTS(SELECT 1 FROM tasks WHERE idea_id=? AND status NOT IN ('done','failed','cancelled'))",[idea],|r|r.get(0))?;
        if remove {
            let finished = matches!(gate.as_str(), "rejected" | "approved")
                || has(&tx, &format!("mags-plan-error:{idea}"))?;
            if active || !finished {
                return Ok(None);
            }
        } else if !(gate == "approved" && active || gate == "awaiting-approval") {
            return Ok(None);
        }
        let mut workers = vec![];
        if !remove {
            let mut st =
                tx.prepare("SELECT task_id FROM tasks WHERE idea_id=? AND status='running'")?;
            workers = st
                .query_map([idea], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            tx.execute("UPDATE tasks SET status='cancelled',updated_ms=? WHERE idea_id=? AND status NOT IN ('done','failed','cancelled')",params![now_ms(),idea])?;
            durable::cancelled(&tx, idea)?;
            tx.execute(
                "UPDATE ideas SET gate='rejected',updated_ms=? WHERE id=?",
                params![now_ms(), idea],
            )?;
            for prefix in [
                "mags-pause:",
                "mags-parked:",
                "mags-drain:",
                "mags-continue:",
                "budget-paused:",
            ] {
                let k = format!("{prefix}{idea}");
                tx.execute(
                    "DELETE FROM meta WHERE key=?1 OR substr(key,1,length(?1)+1)=?1||'/'",
                    [k],
                )?;
            }
        }
        tx.execute("UPDATE review_items SET status='superseded',decided_ms=? WHERE idea_id=? AND status IN ('pending','sent-back')",params![now_ms(),idea])?;
        tx.execute("DELETE FROM meta WHERE key=?", [start_key(idea)])?;
        tx.execute(
            "INSERT INTO meta VALUES(?,'1')",
            [if remove { deleted } else { cancelled }],
        )?;
        if let Some((ticket, _)) = request {
            tx.execute("INSERT INTO meta VALUES(?,'started')", [ticket])?;
        }
        tx.commit()?;
        Ok(Some(workers))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dag::Dag;
    fn fixture() -> (tempfile::TempDir, Db, String) {
        let dir = tempfile::tempdir().unwrap();
        let db = Db::open(&dir.path().join("studio.db")).unwrap();
        let idea = db.create_idea("Game", "test", "Feature", None).unwrap();
        db.set_gate(&idea, GateState::Approved).unwrap();
        let mut tasks = crate::blueprint::tests::sample()
            .to_dag()
            .unwrap()
            .nodes()
            .cloned()
            .collect::<Vec<_>>();
        tasks.truncate(3);
        for (i, node) in tasks.iter_mut().enumerate() {
            node.id = format!("t{i}");
            node.deps = if i == 0 { vec![] } else { vec!["t0".into()] };
            node.consumes_assets.clear();
            node.status = if i == 0 {
                TaskStatus::Done
            } else {
                TaskStatus::Pending
            };
        }
        assert_eq!(tasks.len(), 3);
        db.upsert_tasks(&idea, &tasks).unwrap();
        (dir, db, idea)
    }
    fn status(db: &Db, id: &str, t: &str) -> TaskStatus {
        db.tasks(id)
            .unwrap()
            .into_iter()
            .find(|(n, _, _)| n.id == t)
            .unwrap()
            .0
            .status
    }

    const OWNER: &str = "owner/project";
    fn authorized_start(db: &Db, idea: &str, task: &str, nonce: &str) -> Result<bool> {
        db.reserve_authorized(
            idea,
            task,
            &db.scheduler_view(idea)?.version,
            &db.dispatch_stamp(idea)?,
            nonce,
            OWNER,
            0,
            || true,
        )
    }

    #[test]
    fn authorized_dispatch_is_atomic_and_never_reuses_a_receipt() -> Result<()> {
        let (_dir, db, id) = fixture();
        let nonce = uuid::Uuid::new_v4().to_string();
        let version = db.scheduler_view(&id)?.version;
        let before = db.dispatch_stamp(&id)?;
        assert_eq!(db.account_activity()?[0]["stamp"], before);
        assert!(!authorized_start(&db, &id, "t1", &nonce)?);
        db.meta_set(BINDING, OWNER)?;
        assert!(!db.reserve_version(&id, "t1", &version)?);
        assert!(!db.reserve_authorized(&id, "t1", &version, &before, &nonce, OWNER, 1, || true)?);
        for (stamp, binding, fresh) in [
            ("stale", OWNER, true),
            (before.as_str(), "other/project", true),
            (before.as_str(), OWNER, false),
        ] {
            assert!(!db.reserve_authorized(
                &id,
                "t1",
                &version,
                stamp,
                &nonce,
                binding,
                0,
                || fresh
            )?);
            assert_eq!(status(&db, &id, "t1"), TaskStatus::Pending);
            assert_eq!(db.dispatch_stamp(&id)?, before);
            assert!(db.meta_get(&used(&nonce))?.is_none());
            assert!(db.meta_get(&start_key(&id))?.is_none());
        }
        assert!(!authorized_start(&db, &id, "t1", "invalid")?);
        assert!(authorized_start(&db, &id, "t1", &nonce)?);
        assert_ne!(before, db.dispatch_stamp(&id)?);
        assert!(!authorized_start(&db, &id, "t2", &nonce)?);
        db.settle_pause(&id, "t1", true)?;
        assert_eq!(status(&db, &id, "t1"), TaskStatus::Pending);
        let reopened = Db::open(db.path())?;
        assert!(!authorized_start(&reopened, &id, "t1", &nonce)?);
        assert!(reopened.meta_get(&used(&nonce))?.is_some());
        assert!(reopened.meta_get(&start_key(&id))?.is_none());
        assert_eq!(status(&reopened, &id, "t0"), TaskStatus::Done);
        Ok(())
    }

    #[test]
    fn holds_cross_only_proven_parallel_starts_and_thread_bookkeeping() -> Result<()> {
        for target in [None, Some("t1"), Some("t2")] {
            let (_dir, db, id) = fixture();
            let companion = Db::open(db.path())?;
            db.meta_set(BINDING, OWNER)?;
            let original = companion.dispatch_stamp(&id)?;
            assert!(authorized_start(
                &db,
                &id,
                "t1",
                &uuid::Uuid::new_v4().to_string()
            )?);
            db.set_task_thread(&id, "t1", "session-1", None)?;
            let intermediate = db.dispatch_stamp(&id)?;
            assert!(companion
                .change_pause(&id, Some("unknown"), true, Some(("missing", &original)))?
                .is_none());
            assert!(authorized_start(
                &db,
                &id,
                "t2",
                &uuid::Uuid::new_v4().to_string()
            )?);
            db.set_task_thread(&id, "t2", "session-2", Some("turn"))?;
            db.set_task_thread(&id, "t1", "session-1", Some("turn-2"))?;
            assert!(companion
                .change_pause(&id, Some("t1"), true, Some(("older-start", &intermediate)))?
                .is_none());
            assert!(companion
                .end_workflow(&id, false, Some(("cancel", &original)))?
                .is_none());
            assert!(companion
                .end_workflow(&id, true, Some(("delete", &original)))?
                .is_none());
            let request = Some(("phone-hold", original.as_str()));
            let mut drain = companion.change_pause(&id, target, true, request)?.unwrap();
            drain.sort();
            assert_eq!(drain, target.map_or(vec!["t1", "t2"], |t| vec![t]));
            assert!(companion
                .change_pause(&id, target, true, request)?
                .is_none());
            assert_eq!(db.meta_get("phone-hold")?.as_deref(), Some("started"));
            assert!(db.meta_get(&start_key(&id))?.is_none());
            assert!(companion
                .change_pause(&id, target, false, Some(("resume", &original)))?
                .is_none());
            for task in ["t1", "t2"] {
                let paused = target.is_none() || target == Some(task);
                assert_eq!(db.settle_pause(&id, task, false)?, paused);
                assert_eq!(
                    status(&db, &id, task),
                    if paused {
                        TaskStatus::Paused
                    } else {
                        TaskStatus::Running
                    }
                );
            }
            assert_eq!(status(&db, &id, "t0"), TaskStatus::Done);
        }
        Ok(())
    }

    #[test]
    fn pending_sibling_hold_survives_an_unrelated_workflow_policy_change() -> Result<()> {
        let (_dir, db, id) = fixture();
        let other = db.create_idea("Other", "test", "feature", None)?;
        db.set_gate(&other, GateState::Approved)?;
        let tasks: Vec<_> = db.tasks(&id)?.into_iter().map(|row| row.0).collect();
        db.upsert_tasks(&other, &tasks)?;
        db.meta_set(BINDING, OWNER)?;
        let shown = db.dispatch_stamp(&id)?;
        assert!(authorized_start(
            &db,
            &id,
            "t1",
            &uuid::Uuid::new_v4().to_string()
        )?);
        let pending = db.scheduler_view(&id)?.version;
        let after = db.dispatch_stamp(&id)?;
        assert!(db.change_pause(&other, None, true, None)?.is_some());
        db.meta_set(&format!("output-v1:{other}:t0"), "published")?;
        db.with(|c| {
            c.execute(
                "INSERT INTO decision_v2 VALUES(?1,'t2','v1','requested','approved',1)",
                [&other],
            )
        })?;
        assert_ne!(pending.policy, db.scheduler_view(&id)?.version.policy);
        // Global admission stays fenced even though only the other workflow
        // changed. Only the original phone hold can cross the proven start.
        assert!(!db.reserve_authorized(
            &id,
            "t2",
            &pending,
            &after,
            &uuid::Uuid::new_v4().to_string(),
            OWNER,
            0,
            || true
        )?);
        assert_eq!(
            db.change_pause(&id, Some("t2"), true, Some(("hold", &shown)))?,
            Some(vec![])
        );
        assert_eq!(status(&db, &id, "t2"), TaskStatus::Paused);
        assert_eq!(status(&db, &id, "t1"), TaskStatus::Running);
        assert!(!authorized_start(
            &db,
            &id,
            "t2",
            &uuid::Uuid::new_v4().to_string()
        )?);
        Ok(())
    }

    #[test]
    fn scoped_hold_guards_reinstall_and_reject_local_policy_aba() -> Result<()> {
        let (_dir, db, id) = fixture();
        db.with(|c| {
            c.execute_batch(
                "DROP TRIGGER dispatch_hold_meta_insert;
            DROP TRIGGER dispatch_hold_owner_documents_v2_delete;",
            )
        })?;
        let db = Db::open(db.path())?;
        db.meta_set(BINDING, OWNER)?;
        for event in ["plan", "output", "cross-input", "pause", "owner", "binding"] {
            let before = db.dispatch_stamp(&id)?;
            let nonce = uuid::Uuid::new_v4().to_string();
            assert!(authorized_start(&db, &id, "t1", &nonce)?);
            let after = db.dispatch_stamp(&id)?;
            match event {
                "binding" => {
                    db.meta_delete(BINDING)?;
                    db.meta_set(BINDING, OWNER)?;
                }
                "owner" => {
                    db.with(|c| c.execute(
                        "INSERT INTO owner_documents_v2 VALUES(?1,'t1','v1','ref','body','owner',NULL)", [&id],
                    ))?;
                    db.with(|c| c.execute("DELETE FROM owner_documents_v2 WHERE idea=?1", [&id]))?;
                }
                _ => {
                    let key = match event {
                        "plan" => format!("plan-v1:{id}"),
                        "output" => format!("output-v1:{id}:t1"),
                        "cross-input" => format!("cross-input-v1:{id}/t2"),
                        _ => format!("mags-pause:{id}/t2"),
                    };
                    db.meta_set(&key, "intervention")?;
                    db.meta_delete(&key)?;
                }
            }
            assert_eq!(db.dispatch_stamp(&id)?, after);
            assert!(db.meta_get(&start_key(&id))?.is_none(), "{event}");
            assert!(db.meta_get(&used(&nonce))?.is_some(), "{event}");
            assert!(
                db.change_pause(&id, Some("t2"), true, Some(("hold", &before)))?
                    .is_none(),
                "{event}"
            );
            db.settle_pause(&id, "t1", true)?;
        }
        Ok(())
    }

    #[test]
    fn holds_refuse_aba_unproven_starts_owner_changes_and_damaged_history() -> Result<()> {
        for event in [
            "status",
            "attempt",
            "graph",
            "gate",
            "control",
            "receipt",
            "binding",
            "delta",
            "history",
            "completion",
        ] {
            let (_dir, db, id) = fixture();
            db.meta_set(BINDING, OWNER)?;
            let before = db.dispatch_stamp(&id)?;
            let nonce = uuid::Uuid::new_v4().to_string();
            assert!(authorized_start(&db, &id, "t1", &nonce)?);
            let started = db.dispatch_stamp(&id)?;
            match event {
                "status" | "attempt" | "graph" | "gate" => {
                    // Preserve every field in the phone stamp, including ms.
                    let (table, field, changed, restored) = match event {
                        "status" => ("tasks", "status", "'pending'", "'running'"),
                        "attempt" => ("tasks", "attempts", "attempts+1", "attempts-1"),
                        "graph" => (
                            "tasks",
                            "title",
                            "title||'x'",
                            "substr(title,1,length(title)-1)",
                        ),
                        _ => ("ideas", "gate", "'rejected'", "'approved'"),
                    };
                    let target = if table == "tasks" {
                        "idea_id=?1 AND task_id='t1'"
                    } else {
                        "id=?1"
                    };
                    for expr in [changed, restored] {
                        db.with(|c| {
                            c.execute(
                                &format!("UPDATE {table} SET {field}={expr} WHERE {target}"),
                                [&id],
                            )
                        })?;
                    }
                    assert_eq!(db.dispatch_stamp(&id)?, started);
                }
                "control" => db.meta_set(&format!("mags-control:{id}"), "replaced")?,
                "receipt" => db.meta_delete(&used(&nonce))?,
                "binding" => db.meta_set(BINDING, "other/project")?,
                "delta" => {
                    db.with(|c| c.execute("DELETE FROM scheduler_delta WHERE idea=?", [&id]))?;
                }
                "history" => db.meta_set(&start_key(&id), "{bad json")?,
                "completion" => db.finish_task(&id, "t1", TaskStatus::Done, "saved")?,
                _ => unreachable!(),
            }
            // A later thread write must not make a previously invalid proof live.
            db.set_task_thread(&id, "t1", "late-thread", None)?;
            assert!(
                db.change_pause(&id, None, true, Some(("hold", &before)))?
                    .is_none(),
                "{event}"
            );
            assert!(!db.manually_paused(&id, None)?);
            assert_eq!(status(&db, &id, "t0"), TaskStatus::Done);
        }
        Ok(())
    }

    #[test]
    fn a_phone_hold_before_start_invalidates_both_the_grant_and_stale_resume() -> Result<()> {
        let (_dir, db, id) = fixture();
        db.meta_set(BINDING, OWNER)?;
        let version = db.scheduler_view(&id)?.version;
        let stamp = db.dispatch_stamp(&id)?;
        let nonce = uuid::Uuid::new_v4().to_string();
        let claim =
            || db.reserve_authorized(&id, "t1", &version, &stamp, &nonce, OWNER, 0, || true);
        assert_eq!(
            db.change_pause(&id, Some("t1"), true, Some(("hold", &stamp)))?,
            Some(vec![])
        );
        assert!(!claim()?);
        assert!(db
            .change_pause(&id, Some("t1"), false, Some(("resume", &stamp)))?
            .is_none());
        assert!(authorized_start(
            &db,
            &id,
            "t2",
            &uuid::Uuid::new_v4().to_string()
        )?);
        assert!(db.change_pause(&id, Some("t1"), false, None)?.is_some());
        assert!(!claim()?);
        assert!(db.meta_get(&used(&nonce))?.is_none());
        Ok(())
    }

    #[test]
    fn phone_message_is_bound_to_one_running_thread_and_revision() {
        let (_dir,db,id)=fixture();
        db.with(|c|c.execute("UPDATE tasks SET status='running',thread_id='thread-A' WHERE idea_id=? AND task_id='t1'",[&id])).unwrap();
        let digest=db.with(|c|revision(c,&id)).unwrap();
        for (ticket,task,thread,stamp) in [("a","t0","thread-A",&digest[..]),("b","t1","thread-B",&digest[..]),("c","t1","thread-A","old")] {
            assert!(!db.claim_message(ticket,&id,task,thread,stamp).unwrap());
            assert_eq!(db.meta_get(ticket).unwrap().as_deref(),Some("stale"));
        }
        assert!(db.claim_message("d",&id,"t1","thread-A",&digest).unwrap());
        assert!(!db.claim_message("d",&id,"t1","thread-A",&digest).unwrap());
        db.finish_message("d","thread-A","turn-1","hello").unwrap();
        db.finish_message("d","thread-A","turn-1","other").unwrap();
        assert_eq!(db.meta_get("d").unwrap().as_deref(),Some("started"));
        let texts:String=db.with(|c|c.query_row("SELECT group_concat(body) FROM thread_events WHERE kind='phone-message'",[],|r|r.get(0))).unwrap();
        assert_eq!(texts,"hello");
        db.change_pause(&id,None,true,None).unwrap();
        let held_digest=db.with(|c|revision(c,&id)).unwrap();
        assert!(!db.claim_message("e",&id,"t1","thread-A",&held_digest).unwrap());
    }
    #[test]
    fn account_activity_retains_oldest_running_and_exact_pause_digests() {
        let (_dir,db,id)=fixture();
        db.with(|c| {
            c.execute("UPDATE tasks SET status='running' WHERE idea_id=? AND task_id='t1'",[&id])?;
            c.execute("WITH RECURSIVE ids(n) AS (SELECT 1 UNION ALL SELECT n+1 FROM ids WHERE n<1001)
                INSERT INTO ideas(id,seq,title,prompt,kind,gate,created_ms,updated_ms)
                SELECT 'other-'||n,n,'Archived','','feature','approved',0,9223372036854775000 FROM ids",[])?;
            c.execute("INSERT INTO meta VALUES('mags-deleted:other-1001','yes')",[])?;
            Ok(())
        }).unwrap();
        let rows=db.account_activity().unwrap();
        assert_eq!(rows.len(),1001);
        assert_eq!(rows[0]["idea"],id);
        assert_eq!(rows.iter().filter(|r|r["running"]==1).count(),1);
        for row in [&rows[0],&rows[999]] {
            let digest=db.with(|c|revision(c,row["idea"].as_str().unwrap())).unwrap();
            assert_eq!(row["stamp"],digest);
        }
        let receipt="test:auto:received";
        assert_eq!(db.account_auto_request(receipt,true).unwrap(),"started");
        assert_eq!(db.account_auto_request("test:auto:resume",false).unwrap(),"started");
        assert_eq!(db.account_auto_request(receipt,true).unwrap(),"started");
        assert_eq!(db.meta_get("account-auto-hold").unwrap().as_deref(),Some("no"));
    }
    #[test]
    fn account_pause_receipts_only_apply_at_the_displayed_revision() {
        let (_dir,db,id)=fixture();
        let before=db.account_activity().unwrap();
        assert_eq!(before[0]["total"],3);
        assert_eq!(before[0]["done"],1);
        assert_eq!(before[0]["controllable"],true);
        assert!(before[0].get("prompt").is_none());
        let stamp=before[0]["stamp"].as_str().unwrap();
        assert!(db.change_pause(&id,None,true,Some(("phone-1",stamp))).unwrap().is_some());
        assert!(db.change_pause(&id,None,false,Some(("phone-2",stamp))).unwrap().is_none());
        let paused=db.account_activity().unwrap();
        assert_eq!(paused[0]["paused"],true);
        assert_eq!(paused[0]["running"],0);
        let now=paused[0]["stamp"].as_str().unwrap();
        assert_ne!(stamp,now);
        assert!(db.change_pause(&id,None,false,Some(("phone-1",now))).unwrap().is_none());
        assert!(db.change_pause(&id,None,false,Some(("phone-2",now))).unwrap().is_some());
        assert_eq!(db.account_activity().unwrap()[0]["done"],1);
    }
    #[test]
    #[ignore="requires an isolated paused cutover snapshot"]
    fn build_68_frozen_migration(){
        let path=std::env::var_os("MAGS_68_OFFLINE_COPY").unwrap();
        let path=std::path::Path::new(&path);
        assert_eq!(path.file_name().unwrap(),"disposable-68.db");
        let db=Db::open(path).unwrap();
        let before=db.account_activity().unwrap();
        let held:Vec<_>=before.iter().filter(|r|r["paused"]==true).collect();
        assert_eq!(held.len(),2);
        assert!(before.iter().all(|r|r["running"]==0));
        let done=|db:&Db|db.with(|c|c.query_row("SELECT group_concat(idea_id||'/'||task_id||'/'||updated_ms,';') FROM (SELECT * FROM tasks WHERE status='done' ORDER BY idea_id,task_id)",[],|r|r.get::<_,String>(0))).unwrap();
        let initial=done(&db);
        for row in held {
            let id=row["idea"].as_str().unwrap();
            assert!(db.change_pause(id,None,false,Some((&format!("disposable-{id}"),row["stamp"].as_str().unwrap()))).unwrap().is_some());
        }
        assert_eq!(done(&db),initial);
        assert_eq!(db.with(|c|c.query_row("SELECT count(*) FROM tasks WHERE status='pending'",[],|r|r.get::<_,i64>(0))).unwrap(),25);
        assert_eq!(db.with(|c|c.query_row("SELECT count(*) FROM tasks WHERE status='running'",[],|r|r.get::<_,i64>(0))).unwrap(),0);
    }
    #[test]
    fn concurrent_submissions_serialize_revisions_per_role_and_worktree() {
        let folder = tempfile::tempdir().unwrap();
        let file = folder.path().join("reviews.db");
        let first = Db::open(&file).unwrap();
        let second = Db::open(&file).unwrap();
        let barrier = std::sync::Barrier::new(2);
        let submit = |conn: &Db, role: Role| {
            conn.insert_review_item(
                "pier",
                None,
                AssetKind::Model,
                role,
                folder.path(),
                "same.glb",
                &serde_json::json!({}),
                true,
                "",
                &[],
                "digest",
            )
            .unwrap()
        };
        let other = submit(&first, Role::AnimationRigging);
        std::thread::scope(|scope| {
            for db in [&first, &second] {
                let start = &barrier;
                let add = &submit;
                scope.spawn(move || {
                    start.wait();
                    add(db, Role::Modeling3d)
                });
            }
        });
        let rows = first.review_items(None).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].id, other);
        assert_eq!(rows[0].status, ReviewStatus::Pending);
        assert_eq!(rows[1].revision, 1);
        assert_eq!(rows[1].status, ReviewStatus::Superseded);
        assert_eq!(rows[2].revision, 2);
        assert_eq!(rows[2].status, ReviewStatus::Pending);
    }

    #[test]
    fn parallel_reviews_of_the_same_path_keep_independent_revisions_and_gates() {
        use crate::{
            review,
            worktree::{git, WorktreeManager},
        };
        let (dir, db, id) = fixture();
        let role = Role::Modeling3d;
        let repo = crate::worktree::tests::init_repo();
        let manager = WorktreeManager::new(repo.path());
        let left = manager.ensure_task(role, &id, "t0").unwrap();
        let right = manager.ensure_task(role, &id, "t2").unwrap();
        let mut tasks: Vec<_> = db
            .tasks(&id)
            .unwrap()
            .into_iter()
            .map(|(n, _, _)| n)
            .collect();
        for task in &mut tasks {
            if task.id == "t1" {
                task.consumes_assets = vec!["lamp".into()];
            } else {
                task.deps.clear();
                task.role = role;
                task.status = TaskStatus::AwaitingReview;
            }
        }
        // Start the test with both synthetic producers awaiting review.
        // Upsert intentionally preserves the fixture's previously completed t0.
        db.set_task_status(&id, "t0", TaskStatus::AwaitingReview).unwrap();
        db.upsert_tasks(&id, &tasks).unwrap();
        let ready = || {
            let tasks = db
                .tasks(&id)
                .unwrap()
                .into_iter()
                .map(|(n, _, _)| n)
                .collect();
            let dag = Dag::from_nodes(tasks).unwrap();
            assert!(dag.parallel_role(role));
            dag.ready(&db.accepted_assets(&id).unwrap())
        };
        let rel = format!("_Staging/{id}/models/lamp.glb");
        let submit = |conn: &Db, tree: &Path, asset: &str, bytes: &[u8]| {
            let file = tree.join(&rel);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, bytes).unwrap();
            conn.insert_review_item(
                &id,
                Some(asset),
                AssetKind::Model,
                role,
                tree,
                &rel,
                &serde_json::json!({}),
                true,
                "",
                &[],
                &review::sha256_file(&file).unwrap(),
            )
            .unwrap()
        };
        let peer = Db::open(&dir.path().join("studio.db")).unwrap();
        let first = submit(&db, &left.path, "lamp", b"draft");
        let stale = review::import_plan(&db.review_item(first).unwrap().unwrap()).unwrap();
        review::send_back(&db, first, "soften glass").unwrap();
        let sibling = submit(&peer, &right.path, "beacon", b"other lamp");
        assert_eq!(
            db.review_item(first).unwrap().unwrap().status,
            ReviewStatus::SentBack
        );
        assert_eq!(db.review_item(sibling).unwrap().unwrap().revision, 1);
        assert!(!db
            .finish_reviewed_task(&id, "t0", role, Some(&left.path))
            .unwrap());
        let revised = submit(&db, &left.path, "lamp", b"corrected");
        drop(peer);
        let peer = Db::open(&dir.path().join("studio.db")).unwrap();
        assert_eq!(
            peer.review_item(first).unwrap().unwrap().status,
            ReviewStatus::Superseded
        );
        let next = peer.review_item(revised).unwrap().unwrap();
        assert_eq!(next.revision, 2);
        assert!(review::accept_compared(&peer, revised, &stale).is_err());
        assert!(ready().is_empty());
        let plan = review::import_plan(&next).unwrap();
        let (approved, dest) = review::accept_compared(&peer, revised, &plan).unwrap();
        assert!(review::accept_compared(&db, revised, &plan).is_err());
        let receipt = review::ImportReceipt::read(&db, &approved)
            .unwrap()
            .unwrap();
        assert_eq!(receipt.branch, left.branch);
        assert_eq!(
            receipt.commit,
            git(&left.path, &["rev-parse", "HEAD"]).unwrap().trim()
        );
        assert_eq!(
            receipt.parent,
            git(&right.path, &["rev-parse", "HEAD"]).unwrap().trim()
        );
        assert_eq!(std::fs::read(left.path.join(&dest)).unwrap(), b"corrected");
        assert_eq!(std::fs::read(right.path.join(&rel)).unwrap(), b"other lamp");
        assert!(!right.path.join(dest).exists());
        assert_eq!(
            db.review_item(sibling).unwrap().unwrap().status,
            ReviewStatus::Pending
        );
        assert!(!peer
            .finish_reviewed_task(&id, "t2", role, Some(&right.path))
            .unwrap());
        assert!(ready().is_empty());
        assert!(db
            .finish_reviewed_task(&id, "t0", role, Some(&left.path))
            .unwrap());
        assert_eq!(ready(), ["t1"]);
        assert!(peer.reserve_task(&id, "t1").unwrap());
        assert!(!db.reserve_task(&id, "t1").unwrap());
        assert!(ready().is_empty());
    }

    #[test]
    fn review_completion_is_scoped_once_and_keeps_manual_holds() {
        let (dir, db, id) = fixture();
        let role = db
            .tasks(&id)
            .unwrap()
            .into_iter()
            .find(|(n, _, _)| n.id == "t0")
            .unwrap()
            .0
            .role;
        db.set_task_status(&id, "t0", TaskStatus::AwaitingReview)
            .unwrap();
        let peer = Db::open(&dir.path().join("studio.db")).unwrap();
        let other = dir.path().join("other");
        std::fs::create_dir(&other).unwrap();
        let add = |root: &Path, name: &str| {
            peer.insert_review_item(
                &id,
                None,
                AssetKind::Model,
                role,
                root,
                name,
                &serde_json::json!({}),
                true,
                "",
                &[],
                "digest",
            )
            .unwrap()
        };
        let own = add(dir.path(), "a.glb");
        add(&other, "b.glb");
        let finish = || {
            db.finish_reviewed_delivery(&id, "t0", role, Some(dir.path()), Some("proof"))
                .unwrap()
        };
        assert!(!finish());
        assert_eq!(peer.meta_get(&format!("output-v1:{id}:t0")).unwrap(), None);
        peer.decide_review(own, ReviewStatus::SentBack, Some("change"), None)
            .unwrap();
        assert!(!finish());
        assert_eq!(peer.meta_get(&format!("output-v1:{id}:t0")).unwrap(), None);
        peer.decide_review(own, ReviewStatus::Pending, None, None)
            .unwrap();
        peer.decide_review(own, ReviewStatus::Imported, None, Some("Assets/a.glb"))
            .unwrap();
        assert!(!db.finish_reviewed_task(&id, "t0", role, None).unwrap());
        db.change_pause(&id, None, true, None).unwrap().unwrap();
        assert!(finish());
        assert!(!peer
            .finish_reviewed_delivery(&id, "t0", role, Some(dir.path()), Some("late"))
            .unwrap());
        assert_eq!(db.meta_get(&format!("output-v1:{id}:t0")).unwrap().as_deref(), Some("proof"));
        assert_eq!(status(&peer, &id, "t0"), TaskStatus::Done);
        // A synthetic receipt without a plan correctly fails closed. Remove
        // the test marker before exercising the legacy workflow's pause.
        assert!(peer.reserve_task(&id, "t1").is_err());
        db.meta_delete(&format!("output-v1:{id}:t0")).unwrap();
        assert!(!peer.reserve_task(&id, "t1").unwrap());
        db.change_pause(&id, None, false, None).unwrap().unwrap();
        let dag = Dag::from_nodes(
            peer.tasks(&id)
                .unwrap()
                .into_iter()
                .map(|(n, _, _)| n)
                .collect(),
        )
        .unwrap();
        assert!(dag.ready(&Default::default()).contains(&"t1".to_owned()));
        assert!(peer.reserve_task(&id, "t1").unwrap());
    }

    #[test]
    fn old_decision_cannot_finish_a_cancelled_workflow() {
        let (_dir, db, id) = fixture();
        let role = db
            .tasks(&id)
            .unwrap()
            .into_iter()
            .find(|(n, _, _)| n.id == "t0")
            .unwrap()
            .0
            .role;
        db.set_task_status(&id, "t0", TaskStatus::AwaitingReview)
            .unwrap();
        db.end_workflow(&id, false, None).unwrap().unwrap();
        assert!(!db.finish_reviewed_task(&id, "t0", role, None).unwrap());
        assert_eq!(status(&db, &id, "t0"), TaskStatus::Cancelled);
    }

    #[test]
    fn upgrade_reloads_graph_and_resumes_independent_tasks_only() {
        let (dir, db, id) = fixture();
        assert!(db.reserve_task(&id, "t1").unwrap());
        db.change_pause(&id, None, true, None).unwrap().unwrap();
        assert!(!db.reserve_task(&id, "t2").unwrap());
        drop(db);
        let db = Db::open(&dir.path().join("studio.db")).unwrap();
        db.settle_pause(&id, "t1", true).unwrap();
        assert_eq!(status(&db, &id, "t1"), TaskStatus::Paused);
        db.change_pause(&id, Some("t2"), true, None)
            .unwrap()
            .unwrap();
        db.change_pause(&id, None, false, None).unwrap().unwrap();
        assert_eq!(status(&db, &id, "t2"), TaskStatus::Paused);
        db.change_pause(&id, Some("t2"), false, None)
            .unwrap()
            .unwrap();
        let dag = Dag::from_nodes(
            db.tasks(&id)
                .unwrap()
                .into_iter()
                .map(|(n, _, _)| n)
                .collect(),
        )
        .unwrap();
        assert_eq!(
            dag.ready_workers(&Default::default(), &Default::default()),
            vec!["t1", "t2"]
        );
        assert_eq!(status(&db, &id, "t0"), TaskStatus::Done);
    }
    #[test]
    fn duplicate_phone_requests_completion_races_and_other_owners() {
        let (_dir, db, id) = fixture();
        db.set_task_status(&id, "t2", TaskStatus::Paused).unwrap();
        db.reserve_task(&id, "t1").unwrap();
        let digest = revision(&db.conn.lock(), &id).unwrap();
        let req = Some(("receipt", digest.as_str()));
        assert!(db.change_pause(&id, None, true, req).unwrap().is_some());
        assert!(db.change_pause(&id, None, true, req).unwrap().is_none());
        assert!(db
            .change_pause(&id, None, false, Some(("other", &digest)))
            .unwrap()
            .is_none());
        db.finish_task(&id, "t1", TaskStatus::Done, "saved")
            .unwrap();
        db.settle_pause(&id, "t1", false).unwrap();
        db.change_pause(&id, None, false, None).unwrap().unwrap();
        assert_eq!(status(&db, &id, "t1"), TaskStatus::Done);
        assert_eq!(status(&db, &id, "t2"), TaskStatus::Paused);
    }
    #[test]
    fn fast_resume_cancel_and_remove_preserve_results() {
        let (_dir, db, id) = fixture();
        db.reserve_task(&id, "t1").unwrap();
        db.change_pause(&id, Some("t1"), true, None)
            .unwrap()
            .unwrap();
        db.change_pause(&id, Some("t1"), false, None)
            .unwrap()
            .unwrap();
        db.settle_pause(&id, "t1", false).unwrap();
        assert!(db.reserve_task(&id, "t1").unwrap());
        assert!(db.end_workflow(&id, true, None).unwrap().is_none());
        assert_eq!(
            db.end_workflow(&id, false, None).unwrap().unwrap(),
            vec!["t1"]
        );
        assert!(!db.reserve_task(&id, "t2").unwrap());
        assert!(db.finish_task(&id, "t1", TaskStatus::Done, "late").is_err());
        assert!(db.end_workflow(&id, true, None).unwrap().is_some());
        assert!(db.ideas().unwrap().is_empty());
        assert_eq!(status(&db, &id, "t0"), TaskStatus::Done);
    }
    #[test]
    fn deleting_failed_history_rejects_late_retry_and_duplicate_receipts() {
        let (_dir, db, id) = fixture();
        db.set_task_status(&id, "t1", TaskStatus::Failed).unwrap();
        db.set_task_status(&id, "t2", TaskStatus::Cancelled)
            .unwrap();
        let digest = revision(&db.conn.lock(), &id).unwrap();
        let ticket = Some(("remove", &*digest));
        assert!(db.end_workflow(&id, true, ticket).unwrap().is_some());
        assert!(db.end_workflow(&id, true, ticket).unwrap().is_none());
        assert_eq!(db.retry_failed_tasks(&id).unwrap(), 0);
        assert!(!db.reserve_task(&id, "t1").unwrap());
        assert_eq!(status(&db, &id, "t1"), TaskStatus::Failed);
    }
}

impl Db {
    /// Produce all visible workflow counters and pause digests in one SQLite
    /// snapshot. Pages are a transport boundary, never a limit on the work set.
    pub fn account_activity(&self) -> Result<Vec<serde_json::Value>> {
        self.with(|c| {
            let mut q = c.prepare_cached(
                "SELECT i.id,i.title,i.gate,COUNT(t.task_id),
                  COALESCE(SUM(t.status='done'),0),COALESCE(SUM(t.status='running'),0),
                  COALESCE(SUM(t.status IN ('ready','pending','running')),0),
                  EXISTS(SELECT 1 FROM meta WHERE key='mags-pause:'||i.id),
                  COALESCE(group_concat(t.task_id||'.'||t.status||'.'||t.attempts||'.'||t.updated_ms,
                                        '|' ORDER BY t.task_id),''),
                  COALESCE((SELECT value FROM meta WHERE key='mags-control:'||i.id),''),
                  i.gate||'.'||i.updated_ms
                 FROM ideas i LEFT JOIN tasks t ON t.idea_id=i.id
                 WHERE NOT EXISTS (SELECT 1 FROM meta WHERE key='mags-deleted:'||i.id)
                 GROUP BY i.id ORDER BY (COALESCE(SUM(t.status='running'),0)>0) DESC,i.id")?;
            let rows = q.query_map([], |row| {
                let idea:String = row.get(0)?;
                let title:String = row.get(1)?;
                let title = title.split_whitespace().collect::<Vec<_>>().join(" ");
                let title:String = title.chars().filter(|c| !c.is_control() && !matches!(*c,'\u{200b}'..='\u{200f}'|'\u{feff}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}')).take(120).collect();
                let paused:bool = row.get(7)?;
                let available = row.get::<_,String>(2)?=="approved" && (paused || row.get::<_,i64>(6)?>0);
                let state:String=row.get(8)?;
                let stamp:String=row.get(9)?;
                let version:String=row.get(10)?;
                Ok(serde_json::json!({
                    "title": if title.trim().is_empty() { &idea } else { &title },
                    "stamp":activity_digest(&state,&stamp,&version),"idea":idea,"paused":paused,"controllable":available,
                    "total":row.get::<_,i64>(3)?,"done":row.get::<_,i64>(4)?,"running":row.get::<_,i64>(5)?
                }))
            })?;
            rows.collect()
        })
    }

    /// Apply the desired state and its idempotency receipt together. A retry
    /// must never undo a subsequent change made on this desktop.
    pub fn account_auto_request(&self, ticket: &str, pause: bool) -> Result<String> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(saved) = tx.query_row("SELECT value FROM meta WHERE key=?", [ticket], |r| r.get::<_,String>(0)).optional()? {
            return Ok(saved);
        }
        let held=tx.query_row("SELECT EXISTS(SELECT 1 FROM meta WHERE key='account-auto-hold' AND value='yes')", [], |r|r.get::<_,bool>(0))?;
        let state = if held==pause { "stale" } else { "started" };
        if held!=pause {
            tx.execute("INSERT OR REPLACE INTO meta VALUES('account-auto-hold',?)", [if pause {"yes"} else {"no"}])?;
        }
        tx.execute("INSERT INTO meta VALUES(?,?)",params![ticket,state])?;
        tx.commit()?;
        Ok(state.to_owned())
    }
}
