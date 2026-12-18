//! Durable local half of fenced desktop starts. A preparation is a possible
//! remote effect even if the HTTP response was lost. Only its creating Db
//! instance can prove that it never spawned, or that an admitted retry is safe.
//! A completed/acknowledged journal entry is never recycled.
use super::*;
use crate::engine::{DispatchIntent, DispatchSettlement, DurableDispatch};
use sha2::{Digest, Sha256};
use uuid::Uuid;

const MARKER: &str = "mags-durable-dispatch-v2";
const BINDING: &str = "mags-authorized-dispatch-v1";
const INVALID: Hold =
    Hold("Cannot verify the saved task admission. Restore the original project journal.");
const OWNER: Hold = Hold("Reconnect the original project account before starting this task.");
const UNCERTAIN: Hold = Hold(
    "The last start may have executed. Check its activity and provider receipts before retrying.",
);
const PENDING: Hold = Hold("Waiting for the service to confirm the previous task result.");
const CLOSED: Hold =
    Hold("This task already finished or was cancelled. Its saved result is preserved.");
const CHANGED: Hold = Hold("The task changed. Checking the latest workflow and owner decisions.");

#[derive(Debug, Clone, Copy, thiserror::Error)]
#[error("{0}")]
pub(crate) struct Hold(pub &'static str);

fn check(condition: bool, error: Hold) -> Result<()> {
    if condition { Ok(()) } else { Err(error.into()) }
}

fn hash(bytes: impl AsRef<[u8]>) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn digest(value: impl Serialize) -> Result<String> {
    Ok(hash(serde_json::to_vec(&value)?))
}
pub(crate) fn version_digest(v: &scheduler::Version) -> String {
    let mut bytes = b"mags-task-admission-v1\0".to_vec();
    bytes.extend(v.shape.as_bytes());
    for n in [v.cursor, v.policy, v.schema] {
        bytes.extend(n.to_be_bytes());
    }
    hash(bytes)
}

fn origin(c: &Connection, idea: &str, task: &str) -> Result<String> {
    if registration::reserved(idea) {
        return registration::origin(c, idea, task);
    }
    let (seq, created): (i64, i64) = c
        .query_row(
            "SELECT seq,created_ms FROM ideas WHERE id=?1",
            [idea],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?
        .ok_or(INVALID)?;
    check(seq > 0 && created > 0, INVALID)?;
    digest(("mags-task-origin-v2", idea, seq, created, task))
}

fn marker(c: &Connection) -> rusqlite::Result<Option<String>> {
    c.query_row("SELECT value FROM meta WHERE key=?1", [MARKER], |r| {
        r.get(0)
    })
    .optional()
}
pub(crate) fn bound(c: &Connection, binding: &str) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT COUNT(*)=2 AND length(?3)>0 AND EXISTS(
        SELECT 1 FROM dispatch_binding_v2 WHERE mode='strict' AND binding=?3)
        FROM meta WHERE key IN (?1,?2) AND value=?3",
        params![MARKER, BINDING, binding],
        |r| r.get(0),
    )
}
pub(super) fn configure(c: &Connection) -> rusqlite::Result<()> {
    if c.query_row(
        "SELECT EXISTS(SELECT 1 FROM meta WHERE key=?1)",
        [MARKER],
        |r| r.get::<_, bool>(0),
    )? {
        c.pragma_update(None, "synchronous", "FULL")?;
        c.execute("INSERT OR IGNORE INTO dispatch_binding_v2 SELECT 1,value,'strict',0 FROM meta WHERE key=?1",[MARKER])?;
    }
    Ok(())
}
pub(super) fn sync_writes(c: &Connection) -> rusqlite::Result<()> {
    if c.pragma_query_value(None, "synchronous", |r| r.get::<_, i64>(0))? < 2 {
        c.pragma_update(None, "synchronous", "FULL")?;
    }
    Ok(())
}

fn valid_id(s: &str) -> bool {
    Uuid::parse_str(s).is_ok_and(|u| !u.is_nil() && u.to_string() == s)
}
fn hex(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn name(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

struct Entry {
    intent: DispatchIntent,
    binding: String,
    instance: String,
    phase: String,
}

impl Entry {
    fn extra(&self) -> Result<&DurableDispatch> {
        self.intent.durable.as_ref().ok_or_else(|| INVALID.into())
    }
    fn settlement(&self) -> Option<&DispatchSettlement> {
        self.intent.durable.as_ref()?.settlement.as_ref()
    }

    fn payload(&self) -> Result<(String, String)> {
        let i = &self.intent;
        let ext = self.extra()?;
        check(
            valid_id(&i.id)
                && name(&i.idea)
                && name(&i.task)
                && hex(&i.stamp)
                && hex(&i.version)
                && hex(&ext.origin)
                && hex(&self.instance)
                && !self.binding.is_empty()
                && (ext.previous.is_empty() || valid_id(&ext.previous) && ext.previous != i.id),
            INVALID,
        )?;
        match (self.phase.as_str(), self.settlement()) {
            ("prepared" | "claimed", None) => {}
            ("pending" | "acked" | "denied", Some(s))
                if hex(&s.result)
                    && matches!(
                        s.outcome.as_str(),
                        "unstarted" | "retryable" | "done" | "cancelled" | "repair-needed"
                    )
                    && (self.phase != "denied"
                        || s.outcome == "unstarted"
                            && s.result == self.result("unstarted", "", None)?) => {}
            _ => return Err(INVALID.into()),
        }
        let payload = serde_json::to_string(&self.intent)?;
        let checksum = digest((
            "dispatch-journal-v2",
            &self.binding,
            &self.instance,
            &self.phase,
            &payload,
        ))?;
        Ok((payload, checksum))
    }
    fn insert(&self, c: &Connection) -> Result<()> {
        let (payload, checksum) = self.payload()?;
        c.execute("INSERT INTO dispatch_journal_v2(nonce,idea,task,binding,previous,instance,phase,payload,checksum,rotation)
            VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,(SELECT coalesce(max(rotation),0)+1 FROM dispatch_journal_v2 WHERE binding=?4 AND phase=?7))",params![self.intent.id,self.intent.idea,self.intent.task,
            self.binding,self.extra()?.previous,self.instance,self.phase,payload,checksum])?;
        Ok(())
    }
    fn advance(&mut self, c: &Connection, phase: &str) -> Result<()> {
        let old = std::mem::replace(&mut self.phase, phase.into());
        let (payload, checksum) = self.payload()?;
        check(c.execute("UPDATE dispatch_journal_v2 SET phase=?3,payload=?4,checksum=?5,
            rotation=(SELECT coalesce(max(rotation),0)+1 FROM dispatch_journal_v2 WHERE binding=?6 AND phase=?3)
            WHERE nonce=?1 AND phase=?2",
            params![self.intent.id,old,phase,payload,checksum,self.binding])?==1, INVALID)
    }
    fn result(&self, outcome: &str, summary: &str, receipt: Option<&str>) -> Result<String> {
        digest((
            "dispatch-result-v2",
            &self.intent.id,
            outcome,
            summary,
            receipt,
        ))
    }

    fn queue(
        &mut self,
        c: &Connection,
        outcome: &str,
        summary: &str,
        receipt: Option<&str>,
    ) -> Result<()> {
        let result = self.result(outcome, summary, receipt)?;
        self.intent.durable.as_mut().ok_or(INVALID)?.settlement = Some(DispatchSettlement {
            outcome: outcome.into(),
            result,
        });
        self.advance(c, "pending")
    }

    /// A negative cannot supersede another live start or skip an acknowledged
    /// result. Check the actual history, including after a copy or restore.
    fn matches_history(&self, c: &Connection) -> Result<bool> {
        let parent: Option<String> = c
            .query_row(
                "SELECT nonce FROM dispatch_journal_v2 WHERE idea=?1 AND task=?2
             AND seq<(SELECT seq FROM dispatch_journal_v2 WHERE nonce=?3)
             AND phase!='denied' ORDER BY seq DESC LIMIT 1",
                params![self.intent.idea, self.intent.task, self.intent.id],
                |r| r.get(0),
            )
            .optional()?;
        let used: bool = c.query_row(
            "SELECT EXISTS(SELECT 1 FROM meta WHERE key='dispatch-used-v1:'||?1)
             OR EXISTS(SELECT 1 FROM dispatch_permit_v2 WHERE nonce=?1)",
            [&self.intent.id],
            |r| r.get(0),
        )?;
        Ok(!used && parent.as_deref().unwrap_or_default() == self.extra()?.previous)
    }

    /// A fence asks the service to prove a permanent refusal. It is never
    /// a statement that a worker did not run. The service can compare its
    /// result with a concurrent unstarted settlement from the original owner.
    fn fence_request(&self, c: &Connection, current: &str) -> Result<Option<DispatchIntent>> {
        if self.phase != "prepared" || self.instance == current {
            return Ok(None);
        }
        if !self.matches_history(c)? {
            return Ok(None);
        }
        let mut request = self.intent.clone();
        request.durable.as_mut().ok_or(INVALID)?.settlement = Some(DispatchSettlement {
            outcome: "fence".into(),
            result: self.result("unstarted", "", None)?,
        });
        Ok(Some(request))
    }

    fn predecessor(&self, next: u32) -> Result<()> {
        match self.phase.as_str() {
            "prepared" | "claimed" => return Err(UNCERTAIN.into()),
            "pending" => return Err(PENDING.into()),
            "acked" => {}
            _ => return Err(INVALID.into()),
        }
        let previous = self.intent.attempt;
        match self.settlement().ok_or(INVALID)?.outcome.as_str() {
            "unstarted" => check(next == previous, INVALID),
            "retryable" => check(
                next == previous || previous.checked_add(1) == Some(next),
                INVALID,
            ),
            _ => Err(CLOSED.into()),
        }
    }
}

fn by_id(c: &Connection, id: &str) -> Result<Entry> {
    let mut stmt = c.prepare_cached(
        "SELECT idea,task,binding,previous,instance,phase,payload,checksum
        FROM dispatch_journal_v2 WHERE nonce=?1 AND length(CAST(payload AS BLOB))<=4096",
    )?;
    let mut rows = stmt.query([id])?;
    let r = rows.next()?.ok_or(INVALID)?;
    let raw: String = r.get(6)?;
    let e = Entry {
        binding: r.get(2)?,
        instance: r.get(4)?,
        phase: r.get(5)?,
        intent: serde_json::from_str(&raw).map_err(|_| INVALID)?,
    };
    let (canonical, checksum) = e.payload()?;
    check(
        raw == canonical
            && e.intent.id == id
            && e.intent.idea == r.get::<_, String>(0)?
            && e.intent.task == r.get::<_, String>(1)?
            && e.extra()?.previous == r.get::<_, String>(3)?
            && checksum == r.get::<_, String>(7)?,
        INVALID,
    )?;
    Ok(e)
}

fn latest(c: &Connection, idea: &str, task: &str) -> Result<Option<Entry>> {
    // Read and validate the newest record *including* negative receipts.
    // A corrupt phase must not cause an unresolved start to vanish.
    let id: Option<String> = c
        .query_row(
            "SELECT nonce FROM dispatch_journal_v2 WHERE idea=?1 AND task=?2
        ORDER BY seq DESC LIMIT 1",
            params![idea, task],
            |r| r.get(0),
        )
        .optional()?;
    let Some(id) = id else { return Ok(None) };
    let latest = by_id(c, &id)?;
    check(latest.extra()?.origin == origin(c, idea, task)?, INVALID)?;
    Ok(Some(latest))
}

fn head(c: &Connection, idea: &str, task: &str) -> Result<Option<Entry>> {
    effective_head(c, idea, task, latest(c, idea, task)?)
}

fn effective_head(
    c: &Connection,
    idea: &str,
    task: &str,
    raw: Option<Entry>,
) -> Result<Option<Entry>> {
    let Some(latest) = raw else {
        return Ok(None);
    };
    let e = if latest.phase == "denied" {
        check(latest.matches_history(c)?, INVALID)?;
        let previous = &latest.extra()?.previous;
        if previous.is_empty() {
            return Ok(None);
        }
        let parent = by_id(c, previous)?;
        check(
            parent.intent.idea == idea
                && parent.intent.task == task
                && parent.binding == latest.binding,
            INVALID,
        )?;
        parent.predecessor(latest.intent.attempt)?;
        parent
    } else {
        latest
    };
    let ext = e.extra()?;
    check(ext.origin == origin(c, idea, task)?, INVALID)?;
    if !ext.previous.is_empty() {
        let parent = by_id(c, &ext.previous)?;
        check(
            parent.binding == e.binding
                && parent.intent.idea == idea
                && parent.intent.task == task
                && parent.extra()?.origin == ext.origin,
            INVALID,
        )?;
        parent.predecessor(e.intent.attempt)?;
    }
    Ok(Some(e))
}

fn instance(id: Uuid) -> String {
    hash(id.as_bytes())
}

impl Db {
    #[cfg(test)]
    pub(crate) fn prepare_durable_dispatch(
        &self,
        intent: &mut DispatchIntent,
        binding: &str,
    ) -> Result<()> {
        let prior =
            self.durable_denial_check(&intent.idea, &intent.task, binding, intent.attempt)?;
        self.prepare_durable_dispatch_checked(
            intent,
            binding,
            prior.as_ref().map(|i| i.id.as_str()),
        )
    }

    /// Never retry a prepared identity. A lost response leaves an unresolved
    /// reservation, not permission to create a successor. An availability
    /// check authorizes only the exact negative that was probed, even when
    /// a concurrent refusal did not change the local graph or task attempt.
    pub(crate) fn prepare_durable_dispatch_checked(
        &self,
        intent: &mut DispatchIntent,
        binding: &str,
        expected_denial: Option<&str>,
    ) -> Result<()> {
        let mut conn = self.conn.lock();
        sync_writes(&conn)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        check(bound(&tx, binding)?, OWNER)?;
        check(intent.durable.is_none() && valid_id(&intent.id), INVALID)?;
        registration::require_start(&tx, &intent.idea, &intent.task, binding)?;
        let raw = latest(&tx, &intent.idea, &intent.task)?;
        let denied = raw.as_ref().filter(|e| e.phase == "denied");
        check(
            denied.map(|e| e.intent.id.as_str()) == expected_denial,
            CHANGED,
        )?;
        if let Some(entry) = denied {
            check(entry.binding == binding, OWNER)?;
            check(entry.intent.attempt == intent.attempt, CHANGED)?;
        }
        let prior = effective_head(&tx, &intent.idea, &intent.task, raw)?;
        if let Some(ref entry) = prior {
            check(entry.binding == binding, OWNER)?;
            entry.predecessor(intent.attempt)?;
        }
        let (attempt,version):(u32,scheduler::Version)=tx.query_row(
            "SELECT t.attempts,v.shape,v.cursor,e.policy,p.schema_version FROM tasks t
             JOIN scheduler_versions v ON v.idea=t.idea_id JOIN scheduler_epoch e ON e.singleton=1
             JOIN pragma_schema_version p JOIN ideas i ON i.id=t.idea_id
             WHERE t.idea_id=?1 AND t.task_id=?2 AND t.status IN ('ready','pending') AND i.gate='approved'
               AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-pause:'||?1,'mags-pause:'||?1||'/'||?2,
                'mags-deleted:'||?1,'mags-cancelled:'||?1,'discarded:'||?1,'mags-drain:'||?1||'/'||?2,'service-drain-v2'))",
            params![intent.idea,intent.task],|r|Ok((r.get(0)?,scheduler::Version{shape:r.get(1)?,cursor:r.get(2)?,policy:r.get(3)?,schema:r.get(4)?})))
            .optional()?.ok_or(CHANGED)?;
        check(
            intent.attempt == attempt
                && intent.version == version_digest(&version)
                && intent.stamp == pause::revision(&tx, &intent.idea)?,
            CHANGED,
        )?;
        let mut proposed = intent.clone();
        proposed.durable = Some(DurableDispatch {
            origin: origin(&tx, &intent.idea, &intent.task)?,
            previous: prior.map_or_else(String::new, |e| e.intent.id),
            settlement: None,
        });
        let entry = Entry {
            intent: proposed,
            binding: binding.into(),
            instance: instance(self.durable_instance),
            phase: "prepared".into(),
        };
        entry.insert(&tx)?;
        tx.commit()?;
        *intent = entry.intent;
        Ok(())
    }

    fn queue_recovery(
        &self,
        intent: &DispatchIntent,
        binding: &str,
        unstarted: bool,
    ) -> Result<bool> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !bound(&tx, binding)? {
            return Ok(false);
        }
        let Some(mut e) = head(&tx, &intent.idea, &intent.task)? else {
            return Ok(false);
        };
        if e.binding != binding
            || e.intent != *intent
            || e.instance != instance(self.durable_instance)
        {
            return Ok(false);
        }
        let outcome = if unstarted {
            if e.phase != "prepared" {
                return Ok(false);
            }
            "unstarted"
        } else {
            if e.phase != "claimed" {
                return Ok(false);
            }
            let allowed=tx.query_row("SELECT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND task_id=?2
                AND status IN ('failed','paused','pending','ready') AND attempts IN (?3,?3+1)
                AND EXISTS(SELECT 1 FROM meta WHERE key='dispatch-used-v1:'||?4)
                AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-cancelled:'||?1,'mags-deleted:'||?1)))",
                params![intent.idea,intent.task,intent.attempt,intent.id], |r|r.get::<_,bool>(0))?;
            if !allowed {
                return Ok(false);
            }
            "retryable"
        };
        e.queue(&tx, outcome, "", None)?;
        tx.commit()?;
        Ok(true)
    }

    pub(crate) fn queue_durable_unstarted(
        &self,
        intent: &DispatchIntent,
        binding: &str,
    ) -> Result<bool> {
        self.queue_recovery(intent, binding, true)
    }
    /// Caller must have positive, same-process proof of a retryable outcome.
    /// A failed/paused task or lapsed timer alone is never such proof.
    pub(crate) fn queue_durable_retryable(
        &self,
        intent: &DispatchIntent,
        binding: &str,
    ) -> Result<bool> {
        self.queue_recovery(intent, binding, false)
    }
}

/// Called in the same IMMEDIATE transaction as the ordinary conditional claim.
/// Every subsequent failed check rolls the journal transition back too.
#[allow(clippy::too_many_arguments)]
pub(super) fn consume(
    c: &Connection,
    owner: Uuid,
    idea: &str,
    task: &str,
    v: &scheduler::Version,
    stamp: &str,
    nonce: &str,
    binding: &str,
    attempt: u32,
) -> Result<bool> {
    let Some(current) = marker(c)? else {
        return Ok(!registration::reserved(idea) && !required(c)?
            && !c.query_row(
                "SELECT EXISTS(SELECT 1 FROM dispatch_journal_v2
            WHERE nonce=?1)",
                [nonce],
                |r| r.get::<_, bool>(0),
            )?);
    };
    if current != binding || !bound(c, binding)? {
        return Ok(false);
    }
    registration::require_start(c, idea, task, binding)?;
    let Some(mut e) = head(c, idea, task)? else {
        return Ok(false);
    };
    let i = &e.intent;
    if e.phase != "prepared"
        || e.instance != instance(owner)
        || e.binding != binding
        || i.id != nonce
        || i.attempt != attempt
        || i.version != version_digest(v)
        || i.stamp != stamp
    {
        return Ok(false);
    }
    e.advance(c, "claimed")?;
    if registration::reserved(idea) {
        c.execute("INSERT INTO workflow_permit_v2 VALUES(1,?1)", [nonce])?;
    }
    c.execute("INSERT INTO dispatch_permit_v2 VALUES(1,?1)", [nonce])?;
    Ok(true)
}

impl Db {
    /// Pin the exact closed review to the separately approved repair. The
    /// outbox can still be waiting for its ACK while the new draft is prepared.
    pub(crate) fn repair_review_settlement(
        &self, idea: &str, review: &str, evidence: &str,
    ) -> Result<Option<(String, String)>> {
        let conn = self.conn.lock();
        let tx = conn.unchecked_transaction()?;
        if !required(&tx)? {
            return Ok(None);
        }
        let binding = marker(&tx)?.ok_or(OWNER)?;
        check(bound(&tx, &binding)?, OWNER)?;
        let entry = head(&tx, idea, review)?.ok_or(INVALID)?;
        check(entry.binding == binding && matches!(entry.phase.as_str(), "pending" | "acked"), INVALID)?;
        let receipt = entry.settlement().ok_or(INVALID)?;
        let summary: String = tx.query_row(
            "SELECT summary FROM tasks WHERE idea_id=?1 AND task_id=?2 AND status='failed'",
            params![idea, review], |r| r.get(0),
        )?;
        check(receipt.outcome == "repair-needed" &&
            receipt.result == entry.result("repair-needed", &summary, Some(evidence))?, INVALID)?;
        Ok(Some((entry.intent.id.clone(), receipt.result.clone())))
    }
}

/// An adoption must refer to the original project and positive service ACKs.
pub(crate) fn repair_settlement(
    c: &Connection, binding: &str, idea: &str, task: &str, outcome: &str,
) -> Result<Option<(String, String)>> {
    check(bound(c, binding)?, OWNER)?;
    let entry = head(c, idea, task)?.ok_or(INVALID)?;
    check(entry.binding == binding, OWNER)?;
    if entry.phase != "acked" {
        return Ok(None);
    }
    let settled = entry.settlement().ok_or(INVALID)?;
    check(settled.outcome == outcome, INVALID)?;
    Ok(Some((entry.intent.id.clone(), settled.result.clone())))
}

/// Commit terminal evidence and its outbox entry together. A pending asset
/// review is deliberately not terminal; approval may finish it after restart.
pub(crate) fn terminal(
    c: &Connection,
    idea: &str,
    task: &str,
    outcome: &str,
    summary: &str,
    receipt: Option<&str>,
) -> Result<()> {
    let Some(binding) = marker(c)? else {
        check(!c.query_row("SELECT EXISTS(SELECT 1 FROM dispatch_journal_v2 WHERE idea=?1 AND task=?2 AND phase='claimed')",
            params![idea,task], |r|r.get::<_,bool>(0))?,OWNER)?;
        return Ok(());
    };
    check(bound(c, &binding)?, OWNER)?;
    let Some(mut e) = head(c, idea, task)? else {
        // A workflow may cancel downstream nodes that never had a start.
        return check(outcome == "cancelled", INVALID);
    };
    if outcome == "cancelled" && e.phase != "claimed" {
        return Ok(());
    }
    check(e.phase == "claimed" && e.binding == binding, INVALID)?;
    // A verified reviewer finding closes this dispatch without opening a retry.
    // The task remains visibly failed until the distinct repair is verified.
    let status = if outcome == "repair-needed" {
        check(receipt.is_some(), INVALID)?;
        "failed"
    } else {
        outcome
    };
    check(c.query_row("SELECT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND task_id=?2 AND status=?3
        AND attempts IN (?4,?4+1) AND EXISTS(SELECT 1 FROM meta WHERE key='dispatch-used-v1:'||?5))",
        params![idea,task,status,e.intent.attempt,e.intent.id], |r|r.get::<_,bool>(0))?,INVALID)?;
    e.queue(c, outcome, summary, receipt)
}

pub(super) fn cancelled(c: &Connection, idea: &str) -> Result<()> {
    let mut q=c.prepare("SELECT j.task FROM dispatch_journal_v2 j JOIN tasks t
        ON t.idea_id=j.idea AND t.task_id=j.task WHERE j.idea=?1 AND j.phase='claimed' AND t.status='cancelled'")?;
    let rows = q
        .query_map([idea], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(q);
    for task in rows {
        terminal(c, idea, &task, "cancelled", "", None)?;
    }
    Ok(())
}

fn required(c: &Connection) -> rusqlite::Result<bool> {
    c.query_row("SELECT required FROM dispatch_required_v2", [], |r| {
        r.get(0)
    })
}
fn outstanding(c: &Connection) -> rusqlite::Result<bool> {
    c.query_row(
        "SELECT EXISTS(SELECT 1 FROM dispatch_journal_v2 WHERE phase NOT IN ('acked','denied'))",
        [],
        |r| r.get(0),
    )
}

/// Must be checked before unlink, under the same transaction as marker removal.
pub(crate) fn can_unlink(c: &Connection, binding: &str) -> rusqlite::Result<bool> {
    if outstanding(c)? {
        return Ok(false);
    }
    if let Some(owner) = marker(c)? {
        if owner != binding || !bound(c, binding)? {
            return Ok(false);
        }
    } else if required(c)? {
        return Ok(false);
    }
    // A damaged state label must not turn an uncertain effect into an ACK.
    let mut stmt = c.prepare("SELECT nonce FROM dispatch_journal_v2")?;
    let mut rows = stmt.query([])?;
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        if !by_id(c, &id).is_ok_and(|e| matches!(e.phase.as_str(), "acked" | "denied")) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Called in the verified unlink transaction while both binding pins still
/// exist. Missing pins without this exact high-water record are not an unlink.
pub(crate) fn record_unlink(c: &Connection, binding: &str) -> rusqlite::Result<()> {
    if !can_unlink(c, binding)? {
        return Err(rusqlite::Error::InvalidQuery);
    }
    if marker(c)?.is_some() && c.execute(
        "UPDATE dispatch_binding_v2 SET mode='detached',last_seq=(SELECT coalesce(max(seq),0) FROM dispatch_journal_v2)
           WHERE binding=?1 AND mode='strict'",[binding])?!=1 {
        return Err(rusqlite::Error::InvalidQuery)
    }
    c.execute("DELETE FROM workflow_policy_v2 WHERE binding=?1", [binding])?;
    Ok(())
}

impl Db {
    pub(crate) fn has_pending_durable_dispatch(&self) -> Result<bool> {
        self.with(|c| Ok(outstanding(c)? || (marker(c)?.is_none() && required(c)?)))
    }

    /// Rotate the selected page *before* any network call. A lost reply,
    /// blocked item, or corrupt payload cannot starve subsequent receipts.
    fn list_durable(
        &self,
        binding: &str,
        phase: &str,
        limit: usize,
        exclude_instance: Option<&str>,
    ) -> Result<Vec<DispatchIntent>> {
        if limit == 0 {
            return Ok(Vec::new());
        }
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        check(bound(&tx, binding)?, OWNER)?;
        let ids = {
            let mut stmt = tx.prepare(
                "SELECT nonce FROM dispatch_journal_v2 WHERE binding=?1 AND phase=?2
                AND (?4 IS NULL OR instance<>?4)
                ORDER BY rotation,seq LIMIT ?3",
            )?;
            let rows = stmt.query_map(
                params![binding, phase, limit.min(128) as i64, exclude_instance],
                |r| r.get::<_, String>(0),
            )?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        let mut result = Vec::with_capacity(ids.len());
        for id in &ids {
            tx.execute(
                "UPDATE dispatch_journal_v2 SET rotation=(SELECT coalesce(max(rotation),0)+1
                FROM dispatch_journal_v2 WHERE binding=?2 AND phase=?3) WHERE nonce=?1",
                params![id, binding, phase],
            )?;
            if let Ok(e) = by_id(&tx, id) {
                if e.binding == binding
                    && e.phase == phase
                    && head(&tx, &e.intent.idea, &e.intent.task)
                        .is_ok_and(|h| h.is_some_and(|last| last.intent == e.intent))
                {
                    if let Some(current) = exclude_instance {
                        if let Some(request) = e.fence_request(&tx, current)? {
                            result.push(request);
                        }
                    } else {
                        result.push(e.intent);
                    }
                }
            }
        }
        tx.commit()?;
        check(ids.is_empty() || !result.is_empty(), INVALID)?;
        Ok(result)
    }

    pub(crate) fn pending_durable_settlements(
        &self,
        binding: &str,
        limit: usize,
    ) -> Result<Vec<DispatchIntent>> {
        self.list_durable(binding, "pending", limit, None)
    }
    /// Diagnostic only. Another copy of a prepared database might have
    /// already spawned. Never infer non-execution from this listing.
    #[cfg(test)]
    pub(crate) fn pending_durable_preparations(
        &self,
        binding: &str,
        limit: usize,
    ) -> Result<Vec<DispatchIntent>> {
        self.list_durable(binding, "prepared", limit, None)
    }

    /// Only a prior instance's valid prepared head can be fenced. Exclude
    /// live preparations before limiting or rotating the page, including
    /// when the caller holds a clone of the original Db.
    pub(crate) fn orphaned_durable_preparations(
        &self,
        binding: &str,
        limit: usize,
    ) -> Result<Vec<DispatchIntent>> {
        self.list_durable(
            binding,
            "prepared",
            limit,
            Some(&instance(self.durable_instance)),
        )
    }

    /// Only call after verifying the service's permanent negative receipt.
    /// Re-read the original immutable head under the write lock. A start,
    /// receipt, owner change or another fence that won the race supersedes
    /// this response. The transient request never becomes a journal payload.
    pub(crate) fn acknowledge_durable_fence(
        &self,
        intent: &DispatchIntent,
        binding: &str,
    ) -> Result<bool> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !bound(&tx, binding)? {
            return Ok(false);
        }
        let Some(mut e) = head(&tx, &intent.idea, &intent.task)? else {
            return Ok(false);
        };
        if e.binding != binding
            || e.fence_request(&tx, &instance(self.durable_instance))?
                .as_ref()
                != Some(intent)
        {
            return Ok(false);
        }
        let result = e.result("unstarted", "", None)?;
        e.intent.durable.as_mut().ok_or(INVALID)?.settlement = Some(DispatchSettlement {
            outcome: "unstarted".into(),
            result,
        });
        e.advance(&tx, "denied")?;
        tx.commit()?;
        Ok(true)
    }

    /// A permanent refusal is not a new attempt. Probe only its exact identity
    /// and canonical result in one read snapshot, without creating an outbox
    /// entry or changing the predecessor used by a later approved start.
    pub(crate) fn durable_denial_check(
        &self,
        idea: &str,
        task: &str,
        binding: &str,
        attempt: u32,
    ) -> Result<Option<DispatchIntent>> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction()?;
        let Some(denied) = latest(&tx, idea, task)? else {
            return Ok(None);
        };
        if denied.phase != "denied" {
            return Ok(None);
        }
        check(denied.binding == binding && bound(&tx, binding)?, OWNER)?;
        check(denied.intent.attempt == attempt && tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND task_id=?2 AND attempts=?3)",
            params![idea, task, attempt], |r| r.get::<_,bool>(0)
        )?, CHANGED)?;
        // Validate the effective head (including its own predecessor) using
        // the same read snapshot. A denied first request has no predecessor.
        let mut probe = denied.intent.clone();
        let _ = effective_head(&tx, idea, task, Some(denied))?;
        let ext = probe.durable.as_mut().ok_or(INVALID)?;
        ext.settlement.as_mut().ok_or(INVALID)?.outcome = "check".into();
        Ok(Some(probe))
    }

    fn settle_ack(&self, intent: &DispatchIntent, binding: &str, absent: bool) -> Result<bool> {
        let mut conn = self.conn.lock();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !bound(&tx, binding)? {
            return Ok(false);
        }
        let mut e = by_id(&tx, &intent.id)?;
        if &e.intent != intent
            || e.binding != binding
            || e.settlement().is_none()
            || (absent && !e.settlement().is_some_and(|s| s.outcome == "unstarted"))
        {
            return Ok(false);
        }
        let phase = if absent { "denied" } else { "acked" };
        // An old ACK may be retried after a newer start. Never move its head.
        if e.phase == phase {
            return Ok(true);
        }
        if e.phase != "pending"
            || !head(&tx, &intent.idea, &intent.task)?.is_some_and(|h| h.intent == *intent)
        {
            return Ok(false);
        }
        e.advance(&tx, phase)?;
        tx.commit()?;
        Ok(true)
    }
    pub(crate) fn acknowledge_durable_settlement(
        &self,
        intent: &DispatchIntent,
        binding: &str,
    ) -> Result<bool> {
        self.settle_ack(intent, binding, false)
    }
    /// Only a verified, durable negative service receipt may remove a
    /// rejected preparation from the predecessor chain.
    pub(crate) fn acknowledge_durable_denial(
        &self,
        intent: &DispatchIntent,
        binding: &str,
    ) -> Result<bool> {
        self.settle_ack(intent, binding, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    include!("durable/fence_tests.rs");
    const ACCOUNT: &str =
        "11111111-1111-4111-8111-111111111111/22222222-2222-4222-8222-222222222222";

    fn fixture() -> Result<(tempfile::TempDir, Db, String)> {
        let dir = tempfile::tempdir()?;
        let db = Db::open(&dir.path().join("fixture.db"))?;
        let idea = db.create_idea("Durable", "fixture", "feature", None)?;
        db.set_gate(&idea, GateState::Approved)?;
        let mut t = crate::blueprint::quick_edit_blueprint("edit")
            .to_dag()?
            .nodes()
            .next()
            .unwrap()
            .clone();
        t.id = "a".into();
        t.deps.clear();
        t.consumes_assets.clear();
        t.status = TaskStatus::Pending;
        let mut b = t.clone();
        b.id = "b".into();
        db.upsert_tasks(&idea, &[t, b])?;
        db.meta_set(BINDING, ACCOUNT)?;
        db.meta_set(MARKER, ACCOUNT)?;
        Ok((dir, db, idea))
    }
    fn raw(db: &Db, idea: &str, task: &str) -> Result<DispatchIntent> {
        let view = db.scheduler_view(idea)?;
        Ok(DispatchIntent {
            id: Uuid::new_v4().to_string(),
            idea: idea.into(),
            task: task.into(),
            version: version_digest(&view.version),
            attempt: view.dag.get(task).unwrap().attempts,
            stamp: db.dispatch_stamp(idea)?,
            durable: None,
        })
    }
    fn prepare(db: &Db, idea: &str, task: &str) -> Result<DispatchIntent> {
        let mut intent = raw(db, idea, task)?;
        db.prepare_durable_dispatch(&mut intent, ACCOUNT)?;
        Ok(intent)
    }
    fn reserve(db: &Db, i: &DispatchIntent, fresh: bool) -> Result<bool> {
        let snapshot = db.scheduler_view(&i.idea)?;
        db.reserve_authorized(
            &i.idea,
            &i.task,
            &snapshot.version,
            &i.stamp,
            &i.id,
            ACCOUNT,
            i.attempt,
            || fresh,
        )
    }
    fn settlement(i: &DispatchIntent) -> &DispatchSettlement {
        i.durable.as_ref().unwrap().settlement.as_ref().unwrap()
    }

    #[test]
    fn copied_preparation_never_claims_or_proves_non_execution() -> Result<()> {
        let (_dir, db, idea) = fixture()?;
        let i = prepare(&db, &idea, "a")?;
        assert_eq!(i.durable.as_ref().unwrap().previous, "");
        assert_eq!(
            db.with(|c| c.pragma_query_value(None, "synchronous", |r| r.get::<_, i64>(0)))?,
            2
        );
        let clone_path = db.path().with_file_name("stale.db");
        db.with(|c| c.execute("VACUUM INTO ?1", [clone_path.to_str().unwrap()]))?;
        let stale = Db::open(&clone_path)?;
        let other = Db::open(db.path())?;
        assert_eq!(other.pending_durable_preparations(ACCOUNT, 1)?, [i.clone()]);
        assert!(!other.queue_durable_unstarted(&i, ACCOUNT)?);
        assert!(!reserve(&other, &i, true)?);
        assert!(!reserve(&db, &i, false)?);
        assert_eq!(db.pending_durable_preparations(ACCOUNT, 1)?, [i.clone()]);
        assert!(!db.with(|c| can_unlink(c, ACCOUNT))?);
        assert!(prepare(&db, &idea, "a").is_err());
        assert!(reserve(&db.clone(), &i, true)?);
        assert_eq!(stale.pending_durable_preparations(ACCOUNT, 1)?, [i.clone()]);
        assert!(!stale.queue_durable_unstarted(&i, ACCOUNT)?);
        assert!(prepare(&stale, &idea, "a").is_err());
        assert!(!reserve(&stale, &i, true)?);
        assert!(!reserve(&other, &i, true)?);
        assert!(!db.queue_durable_unstarted(&i, ACCOUNT)?);
        assert!(!db.queue_durable_retryable(&i, ACCOUNT)?);
        db.set_task_status(&idea, "a", TaskStatus::Failed)?;
        assert!(db.pending_durable_settlements(ACCOUNT, 1)?.is_empty());
        assert!(!other.queue_durable_retryable(&i, ACCOUNT)?);
        assert!(db.has_pending_durable_dispatch()?);
        assert!(db.queue_durable_retryable(&i, ACCOUNT)?);
        let pending = other
            .pending_durable_settlements(ACCOUNT, 1)?
            .pop()
            .unwrap();
        assert_eq!(settlement(&pending).outcome, "retryable");
        db.bump_retry(&idea, "a")?;
        db.set_task_status(&idea, "a", TaskStatus::Pending)?;
        assert!(prepare(&other, &idea, "a").is_err());
        assert!(other.acknowledge_durable_settlement(&pending, ACCOUNT)?);
        let next = prepare(&other, &idea, "a")?;
        assert_eq!(next.durable.as_ref().unwrap().previous, i.id);
        assert_eq!(next.attempt, i.attempt + 1);
        assert!(other.acknowledge_durable_settlement(&pending, ACCOUNT)?);
        assert!(reserve(&other, &next, true)?);
        Ok(())
    }

    #[test]
    fn negative_receipt_preserves_predecessor_and_outbox_is_fair() -> Result<()> {
        let (_dir, db, idea) = fixture()?;
        let first = prepare(&db, &idea, "a")?;
        assert!(db.queue_durable_unstarted(&first, ACCOUNT)?);
        let other = prepare(&db, &idea, "b")?;
        assert!(db.queue_durable_unstarted(&other, ACCOUNT)?);
        let a = db.pending_durable_settlements(ACCOUNT, 1)?.pop().unwrap();
        let b = db.pending_durable_settlements(ACCOUNT, 1)?.pop().unwrap();
        assert_ne!(a.id, b.id);
        assert_eq!(a.id, first.id);
        let mut forged = a.clone();
        forged
            .durable
            .as_mut()
            .unwrap()
            .settlement
            .as_mut()
            .unwrap()
            .result = "a".repeat(64);
        assert!(!db.acknowledge_durable_denial(&forged, ACCOUNT)?);
        assert!(db.acknowledge_durable_settlement(&a, ACCOUNT)?);
        assert!(!db.acknowledge_durable_denial(&a, ACCOUNT)?);
        assert!(db.acknowledge_durable_denial(&b, ACCOUNT)?);
        let denied = prepare(&db, &idea, "a")?;
        assert_eq!(denied.durable.as_ref().unwrap().previous, first.id);
        assert!(db.queue_durable_unstarted(&denied, ACCOUNT)?);
        let neg = db.pending_durable_settlements(ACCOUNT, 1)?.pop().unwrap();
        assert!(db.acknowledge_durable_denial(&neg, ACCOUNT)?);
        assert!(db.acknowledge_durable_denial(&neg, ACCOUNT)?);
        let next = prepare(&db, &idea, "a")?;
        assert_eq!(next.durable.as_ref().unwrap().previous, first.id);
        let from_zero = prepare(&db, &idea, "b")?;
        assert_eq!(from_zero.durable.as_ref().unwrap().previous, "");
        Ok(())
    }

    #[test]
    fn durable_delivery_and_cancellation_are_atomic_and_never_restart_success() -> Result<()> {
        for receipt in [None, Some("exact-receipt")] {
            let (_dir, db, idea) = fixture()?;
            let i = prepare(&db, &idea, "a")?;
            assert!(reserve(&db, &i, true)?);
            let other = prepare(&db, &idea, "b")?;
            assert!(reserve(&db, &other, true)?);
            db.with(|c| {
                c.execute_batch(
                    "CREATE TRIGGER fail_outbox BEFORE UPDATE ON dispatch_journal_v2
                WHEN NEW.phase='pending' BEGIN SELECT RAISE(ABORT,'outbox unavailable'); END;",
                )
            })?;
            assert!(
                db.finish_delivery(&idea, "a", TaskStatus::Running, "saved", receipt)
                    .is_err()
            );
            assert!(db.meta_get(&format!("output-v1:{idea}:a"))?.is_none());
            assert!(db.end_workflow(&idea, false, None).is_err());
            assert!(
                db.tasks(&idea)?
                    .iter()
                    .all(|(t, _, _)| t.status == TaskStatus::Running)
            );
            db.with(|c| c.execute_batch("DROP TRIGGER fail_outbox;"))?;
            if receipt.is_some() {
                db.finish_task(&idea, "a", TaskStatus::AwaitingReview, "review")?;
                assert!(db.pending_durable_settlements(ACCOUNT, 1)?.is_empty());
                db.finish_delivery(&idea, "a", TaskStatus::AwaitingReview, "saved", receipt)?;
            } else {
                db.finish_task(&idea, "a", TaskStatus::Done, "saved")?;
            }
            assert_eq!(
                db.meta_get(&format!("output-v1:{idea}:a"))?.as_deref(),
                receipt
            );
            let done = db.pending_durable_settlements(ACCOUNT, 1)?.pop().unwrap();
            assert_eq!(settlement(&done).outcome, "done");
            assert_eq!(
                settlement(&done).result,
                digest(("dispatch-result-v2", &i.id, "done", "saved", receipt))?
            );
            assert!(!db.acknowledge_durable_denial(&done, ACCOUNT)?);
            assert!(db.acknowledge_durable_settlement(&done, ACCOUNT)?);
            db.set_task_status(&idea, "a", TaskStatus::Pending)?;
            assert!(
                matches!(prepare(&db,&idea,"a").unwrap_err().downcast_ref::<Hold>(),Some(h) if h.0==CLOSED.0)
            );
            // Restore the intentionally rewound fixture after checking the closed receipt.
            db.with(|c| c.execute("UPDATE tasks SET status='done' WHERE idea_id=?1 AND task_id='a'", [&idea]))?;
            assert!(db.end_workflow(&idea, false, None)?.is_some());
            let reopened = Db::open(db.path())?;
            let cancelled = reopened.pending_durable_settlements(ACCOUNT, 2)?;
            assert_eq!(cancelled.len(), 1);
            assert_eq!(settlement(&cancelled[0]).outcome, "cancelled");
            assert!(reopened.acknowledge_durable_settlement(&cancelled[0], ACCOUNT)?);
            assert!(!reopened.has_pending_durable_dispatch()?);
        }
        Ok(())
    }

    #[test]
    fn producer_repair_closes_only_the_review_attempt_and_survives_reopen() -> Result<()> {
        let (_dir, db, idea) = fixture()?;
        let original = prepare(&db, &idea, "a")?;
        assert!(reserve(&db, &original, true)?);
        let finding = r#"{"commit":"original","reviewFailureSequence":1}"#;
        let record = |proof| db.with_durable_transaction(|tx| {
            tx.execute("UPDATE tasks SET status='failed',summary='Check failed' WHERE idea_id=?1 AND task_id='a'", [&idea])?;
            terminal(tx, &idea, "a", "repair-needed", "Check failed", proof)
        });
        assert!(record(None).is_err());
        assert_eq!(db.tasks(&idea)?[0].0.status, TaskStatus::Running);
        assert!(db.pending_durable_settlements(ACCOUNT, 1)?.is_empty());
        record(Some(finding))?;
        assert!(db.repair_review_settlement(&idea, "a", "changed finding").is_err());

        let reopened = Db::open(db.path())?;
        let pending = reopened.pending_durable_settlements(ACCOUNT, 2)?;
        assert_eq!(pending.len(), 1);
        assert_eq!(pending[0].id, original.id);
        assert_eq!(settlement(&pending[0]).outcome, "repair-needed");
        assert_eq!(reopened.repair_review_settlement(&idea, "a", finding)?,
            Some((original.id.clone(), settlement(&pending[0]).result.clone())));
        assert_eq!(settlement(&pending[0]).result,
            digest(("dispatch-result-v2", &original.id, "repair-needed", "Check failed", Some(finding)))?);
        assert!(reopened.acknowledge_durable_settlement(&pending[0], ACCOUNT)?);
        reopened.set_task_status(&idea, "a", TaskStatus::Pending)?;
        assert_eq!(prepare(&reopened, &idea, "a").unwrap_err().downcast_ref::<Hold>().map(|hold| hold.0),
            Some(CLOSED.0));
        assert!(reopened.pending_durable_settlements(ACCOUNT, 2)?.is_empty());
        Ok(())
    }

    #[test]
    fn old_writer_cannot_start_after_enrollment_or_marker_loss() -> Result<()> {
        let (_dir, db, idea) = fixture()?;
        let legacy = || {
            db.with(|c| {
                c.execute(
                    "UPDATE tasks SET status='running' WHERE idea_id=?1 AND task_id='a'",
                    [&idea],
                )
            })
        };
        assert!(legacy().is_err());
        let i = prepare(&db, &idea, "a")?;
        assert!(!reserve(&db, &i, false)?);
        assert!(legacy().is_err());
        assert!(db.queue_durable_unstarted(&i, ACCOUNT)?);
        let saved = db.pending_durable_settlements(ACCOUNT, 1)?.pop().unwrap();
        assert!(db.acknowledge_durable_denial(&saved, ACCOUNT)?);
        db.meta_delete(BINDING)?;
        db.meta_delete(MARKER)?;
        assert!(db.has_pending_durable_dispatch()?);
        assert!(legacy().is_err());
        assert!(!db.reserve_version(&idea, "a", &db.scheduler_view(&idea)?.version)?);
        assert!(!db.with(|c| can_unlink(c, ACCOUNT))?);
        db.meta_set(BINDING, ACCOUNT)?;
        db.meta_set(MARKER, ACCOUNT)?;
        db.with(|c| {
            let tx = c.unchecked_transaction()?;
            record_unlink(&tx, ACCOUNT)?;
            tx.execute("DELETE FROM meta WHERE key IN (?1,?2)", [BINDING, MARKER])?;
            tx.commit()
        })?;
        assert_eq!(legacy()?, 1);
        // Re-enrollment does not rewrite a running legacy task.
        db.meta_set(BINDING, ACCOUNT)?;
        db.meta_set(MARKER, ACCOUNT)?;
        assert_eq!(db.tasks(&idea)?[0].0.status, TaskStatus::Running);
        db.set_task_status(&idea, "a", TaskStatus::Pending)?;
        assert!(legacy().is_err());
        Ok(())
    }

    #[test]
    fn corrupted_or_unmatched_proofs_fail_closed_without_hiding_clean_receipts() -> Result<()> {
        let (_dir, db, idea) = fixture()?;
        let i = prepare(&db, &idea, "a")?;
        let mut other = i.clone();
        other.id = Uuid::new_v4().to_string();
        assert!(!reserve(&db, &other, true)?);
        assert!(!db.queue_durable_unstarted(&other, ACCOUNT)?);
        assert!(db.queue_durable_unstarted(&i, ACCOUNT)?);
        let j = prepare(&db, &idea, "b")?;
        assert!(db.queue_durable_unstarted(&j, ACCOUNT)?);
        db.with(|c| {
            c.execute(
                "UPDATE dispatch_journal_v2 SET payload='{}' WHERE nonce=?1",
                [&i.id],
            )
        })?;
        assert!(db.pending_durable_settlements(ACCOUNT, 1).is_err());
        assert_eq!(db.pending_durable_settlements(ACCOUNT, 1)?[0].id, j.id);
        assert!(prepare(&db, &idea, "a").is_err());
        db.with(|c| {
            c.execute(
                "UPDATE dispatch_journal_v2 SET phase='denied' WHERE nonce=?1",
                [&i.id],
            )
        })?;
        assert!(prepare(&db, &idea, "a").is_err());
        Ok(())
    }
}
