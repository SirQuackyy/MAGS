//! A delegation authorizes brand new user intake only. No scan, restore,
//! approval, retry or missing cloud head may invent that intake later.
use super::*;
use crate::engine::{RegistrationPolicy, WorkflowRegistration};
use crate::phone_assets::digest;
use anyhow::ensure;
use ring::rand::{SecureRandom, SystemRandom};
use std::collections::BTreeSet;
use uuid::Uuid;

const BAD: &str = "Cannot verify this workflow's original registration. Restore its project journal before starting any tasks.";
#[derive(Debug, thiserror::Error)]
#[error(
    "Workflow registration is on hold. Resume the original workflow and reconnect its account."
)]
struct RegistrationHold;
pub(crate) fn registration_held(error: &anyhow::Error) -> bool {
    error.is::<RegistrationHold>()
}
const POLICY: &str = "The original service policy does not authorize this workflow. Keep the approved plan and check the registration policy.";
const MAX_SAFE: i64 = 9_007_199_254_740_991;

fn encode(value: impl Serialize) -> Result<String> {
    Ok(serde_json::to_string(&value)?)
}
fn hash(value: impl Serialize) -> Result<String> {
    Ok(digest(&encode(value)?))
}
fn hex(s: &str, length: usize) -> bool {
    s.len() == length
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
fn identity(binding: &str) -> Result<(&str, &str)> {
    let (a, p) = binding.split_once('/').context(BAD)?;
    ensure!(
        [a, p]
            .iter()
            .all(|v| Uuid::parse_str(v).is_ok_and(|id| !id.is_nil() && id.to_string() == *v)),
        BAD
    );
    Ok((a, p))
}
fn meta(c: &Connection, key: &str) -> rusqlite::Result<Option<String>> {
    c.query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
        .optional()
}
pub(super) fn reserved(id: &str) -> bool {
    id.strip_prefix("idea-")
        .and_then(|s| s.split_once('-'))
        .is_some_and(|(seq, tag)| {
            seq.bytes().all(|b| b.is_ascii_digit()) && tag.starts_with('n') && tag.len() == 33
        })
}
fn policy_json(p: &RegistrationPolicy) -> Result<String> {
    let sorted = |values: &[String], choices: &[&str]| {
        !values.is_empty()
            && values.iter().all(|x| choices.contains(&x.as_str()))
            && values.windows(2).all(|v| v[0] < v[1])
    };
    ensure!(
        hex(&p.policy, 64)
            && hex(&p.binding, 64)
            && hex(&p.scope, 40)
            && sorted(&p.sources, &["desktop", "backlog", "gdd", "phone", "quick"])
            && sorted(&p.approvals, &["reviewed", "quick"])
            && (1..=48).contains(&p.max_tasks)
            && (1..=MAX_SAFE).contains(&p.expires),
        POLICY
    );
    encode((
        "workflow-policy-v1",
        &p.policy,
        &p.binding,
        &p.scope,
        &p.sources,
        &p.approvals,
        p.max_tasks,
        p.expires,
    ))
}
fn parse_policy(raw: &str) -> Result<RegistrationPolicy> {
    let (_, policy, binding, scope, sources, approvals, max_tasks, expires): (
        String,
        String,
        String,
        String,
        Vec<String>,
        Vec<String>,
        i64,
        i64,
    ) = serde_json::from_str(raw).context(BAD)?;
    let p = RegistrationPolicy {
        policy,
        binding,
        scope,
        sources,
        approvals,
        max_tasks,
        expires,
    };
    ensure!(policy_json(&p)? == raw, BAD);
    Ok(p)
}

impl Db {
    // Only the authenticated Studio inspect path calls this. Losing the
    // network does not erase a valid cache. Explicit revocation does.
    pub(crate) fn cache_registration_policy(
        &self,
        binding: &str,
        policy: Option<&RegistrationPolicy>,
    ) -> Result<()> {
        identity(binding)?;
        let mut c = self.conn.lock();
        durable::sync_writes(&c)?;
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if let Some(policy) = policy {
            ensure!(durable::bound(&tx, binding)?, RegistrationHold);
            let raw = policy_json(policy)?;
            let checksum = hash(("workflow-policy-cache-v1", binding, &raw))?;
            tx.execute("INSERT INTO workflow_policy_v2 VALUES(1,?1,?2,?3)
              ON CONFLICT(singleton) DO UPDATE SET binding=excluded.binding,policy=excluded.policy,checksum=excluded.checksum
              WHERE binding<>excluded.binding OR policy<>excluded.policy OR checksum<>excluded.checksum",
              params![binding,raw,checksum])?;
        } else {
            tx.execute("DELETE FROM workflow_policy_v2 WHERE binding=?1", [binding])?;
        }
        tx.commit()?;
        Ok(())
    }
}

pub(super) fn phone_intake_policy(c: &Connection, binding: &str) -> Result<RegistrationPolicy> {
    identity(binding)?;
    ensure!(durable::bound(c, binding)?, RegistrationHold);
    let (raw, checksum): (String, String) = c.query_row(
        "SELECT policy,checksum FROM workflow_policy_v2 WHERE singleton=1 AND binding=?1",
        [binding],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    ensure!(checksum == hash(("workflow-policy-cache-v1", binding, &raw))?, BAD);
    let policy = parse_policy(&raw)?;
    // The service delivery proves phone enrollment. The desktop cache
    // advertises only legacy sources and must still pin the same policy.
    ensure!(
        policy.expires > now_ms() / 1000 && policy.approvals.iter().any(|value| value == "reviewed"),
        RegistrationHold
    );
    Ok(policy)
}

struct Intake {
    birth: String,
    binding: String,
    policy: String,
    repository: String,
    scope: String,
    source: String,
    request: String,
    backlog: Option<i64>,
    idea: Option<String>,
    seq: Option<i64>,
    created: Option<i64>,
    delegation: String,
}
impl Intake {
    fn checksum(&self) -> Result<String> {
        hash((
            "workflow-intake-v1",
            &self.birth,
            &self.binding,
            &self.policy,
            &self.repository,
            &self.scope,
            &self.source,
            &self.request,
            self.backlog,
            &self.idea,
            self.seq,
            self.created,
            &self.delegation,
        ))
    }
    fn policy(&self) -> Result<RegistrationPolicy> {
        let p = parse_policy(&self.delegation)?;
        identity(&self.binding)?;
        ensure!(
            self.policy == p.policy
                && self.repository == p.binding
                && self.scope == p.scope
                && hex(&self.birth, 32)
                && hex(&self.request, 64)
                && p.sources.contains(&self.source)
                && match self.source.as_str() {
                    "backlog" | "gdd" => self.backlog.is_some_and(|n| n > 0),
                    "desktop" | "quick" => self.backlog.is_none(),
                    "phone" => self.backlog.is_none() && p.approvals.iter().any(|v| v == "reviewed"),
                    _ => false,
                },
            BAD
        );
        match (&self.idea, self.seq, self.created) {
            (Some(id), Some(n), Some(at)) => ensure!(
                (1..=MAX_SAFE).contains(&n)
                    && (1..=MAX_SAFE).contains(&at)
                    && id == &format!("idea-{n:04}-n{}", self.birth),
                BAD
            ),
            (None, None, None) if self.backlog.is_some() => {}
            _ => anyhow::bail!(BAD),
        }
        Ok(p)
    }
    fn new(
        c: &Connection,
        source: &str,
        request: String,
        backlog: Option<i64>,
        task_count: usize,
    ) -> Result<Option<Self>> {
        let Some((binding, delegation, checksum)) = c
            .query_row(
                "SELECT binding,policy,checksum FROM workflow_policy_v2 WHERE singleton=1",
                [],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                    ))
                },
            )
            .optional()?
        else {
            return Ok(None);
        };
        ensure!(
            checksum == hash(("workflow-policy-cache-v1", &binding, &delegation))?,
            BAD
        );
        ensure!(durable::bound(c, &binding)?, RegistrationHold);
        let p = parse_policy(&delegation)?;
        if p.expires <= now_ms() / 1000
            || task_count > p.max_tasks as usize
            || !p.sources.iter().any(|v| v == source)
            || source == "desktop" && !p.approvals.iter().any(|v| v == "reviewed")
            || source == "quick" && !p.approvals.iter().any(|v| v == "quick")
        {
            return Ok(None);
        }
        let mut bytes = [0u8; 16];
        SystemRandom::new()
            .fill(&mut bytes)
            .map_err(|_| anyhow::anyhow!("Could not create the workflow identity"))?;
        let birth = bytes.iter().map(|b| format!("{b:02x}")).collect();
        Ok(Some(Self {
            birth,
            binding,
            policy: p.policy,
            repository: p.binding,
            scope: p.scope,
            source: source.into(),
            request,
            backlog,
            idea: None,
            seq: None,
            created: None,
            delegation,
        }))
    }
    fn insert(&self, c: &Connection) -> Result<()> {
        self.policy()?;
        c.execute(
            "INSERT INTO workflow_intake_v2 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13)",
            params![
                self.birth,
                self.binding,
                self.policy,
                self.repository,
                self.scope,
                self.source,
                self.request,
                self.backlog,
                self.idea,
                self.seq,
                self.created,
                self.delegation,
                self.checksum()?
            ],
        )?;
        Ok(())
    }
    fn get(c: &Connection, idea: Option<&str>, backlog: Option<i64>) -> Result<Option<Self>> {
        let row=c.query_row("SELECT birth,binding,policy,repository,scope,source,request,backlog,idea,seq,created_ms,delegation,checksum
            FROM workflow_intake_v2 WHERE idea=?1 OR backlog=?2",params![idea,backlog],|r| Ok((Self {
                birth:r.get(0)?,binding:r.get(1)?,policy:r.get(2)?,repository:r.get(3)?,scope:r.get(4)?,
                source:r.get(5)?,request:r.get(6)?,backlog:r.get(7)?,idea:r.get(8)?,seq:r.get(9)?,
                created:r.get(10)?,delegation:r.get(11)?},r.get::<_,String>(12)?))).optional()?;
        let Some((value, checksum)) = row else {
            return Ok(None);
        };
        ensure!(checksum == value.checksum()?, BAD);
        value.policy()?;
        if value.source == "phone" {
            ensure!(
                c.query_row(
                    "SELECT EXISTS(
                         SELECT 1 FROM phone_workflow_intake_v1 i
                         JOIN phone_workflow_planning_v1 p ON p.ticket=i.ticket
                         WHERE i.idea=?1 AND i.birth=?2 AND i.binding=?3 AND i.repository=?4
                           AND i.seq=?5 AND i.created_ms=?6 AND p.expires>0
                      )",
                    params![value.idea,value.birth,value.binding,value.repository,value.seq,value.created],
                    |row| row.get::<_, bool>(0),
                )?,
                BAD
            );
        }
        Ok(Some(value))
    }
}

pub(super) fn link_phone_draft(
    c: &Connection,
    identity: &super::PhoneWorkflowIdentity,
    binding: &str,
    mut policy: RegistrationPolicy,
    prompt: &str,
    kind: &str,
) -> Result<()> {
    // This call and the positive receipt belong to the same IMMEDIATE
    // transaction. A failed idea or intake insert cannot consume the grant.
    ensure!(c.query_row("SELECT EXISTS(
        SELECT 1 FROM phone_workflow_intake_v1 i
        JOIN phone_workflow_planning_v1 p ON p.ticket=i.ticket WHERE i.ticket=?1
        AND i.idea=?2 AND i.binding=?3 AND p.expires>0)",
        params![identity.ticket,identity.idea,binding], |row| row.get::<_, bool>(0))?, BAD);
    if !policy.sources.iter().any(|source| source == "phone") {
        policy.sources.push("phone".to_owned());
        policy.sources.sort();
    }
    Intake {
        birth: identity.birth.clone(),
        binding: binding.to_owned(),
        policy: policy.policy.clone(),
        repository: policy.binding.clone(),
        scope: policy.scope.clone(),
        source: "phone".to_owned(),
        request: hash(("workflow-request-v1", "phone", prompt, kind))?,
        backlog: None,
        idea: Some(identity.idea.clone()),
        seq: Some(identity.seq),
        created: Some(identity.created_ms),
        delegation: policy_json(&policy)?,
    }.insert(c)?;
    Ok(())
}

fn queued_request(c: &Connection, id: i64) -> Result<String> {
    let (prompt, labels, refs, at): (String, String, String, i64) = c
        .query_row(
            "SELECT prompt,labels,refs,created_ms FROM backlog WHERE id=?1",
            [id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .context(BAD)?;
    hash(("workflow-backlog-v1", id, prompt, labels, refs, at))
}

pub(super) fn queue(c: &Connection, source: &str, id: i64) -> Result<()> {
    if let Some(record) = Intake::new(c, source, queued_request(c, id)?, Some(id), 0)? {
        record.insert(c)?;
    }
    Ok(())
}

// A backlog retry can relink only its original, unfinished planner draft.
// No retry, reorder or policy change ever creates another birth.
pub(super) fn allocate(
    c: &Connection,
    class: &str,
    backlog: Option<i64>,
    seq: i64,
    now: i64,
    prompt: &str,
    kind: &str,
) -> Result<Option<(String, bool)>> {
    let rec = if let Some(n) = backlog {
        let Some(rec) = Intake::get(c, None, Some(n))? else {
            return Ok(None);
        };
        ensure!(
            durable::bound(c, &rec.binding)?
                && rec.request == queued_request(c, n)?
                && c.query_row(
                    "SELECT NOT EXISTS(SELECT 1 FROM workflow_removed_backlog_v2 WHERE backlog=?1)",
                    [n],
                    |r| r.get::<_, bool>(0)
                )?,
            BAD
        );
        if let Some(ref id) = rec.idea {
            pristine(c, id)?;
            ensure!(c.execute("UPDATE ideas SET gate='drafting',updated_ms=?1 WHERE id=?2 AND seq=?3 AND created_ms=?4
                AND prompt=?5 AND kind=?6 AND gate IN ('drafting','critiquing','revising') AND blueprint IS NULL
                AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN ('mags-deleted:'||?2,'mags-cancelled:'||?2,'discarded:'||?2,'mags-pause:'||?2))",
                params![now,id,rec.seq,rec.created,prompt,kind])?==1,BAD);
            return Ok(Some((id.clone(), true)));
        }
        rec
    } else if matches!(class, "desktop" | "quick") {
        let Some(rec) = Intake::new(
            c,
            class,
            hash(("workflow-request-v1", class, prompt, kind))?,
            None,
            0,
        )?
        else {
            return Ok(None);
        };
        rec
    } else {
        return Ok(None);
    };
    Ok(Some((attach(c, rec, seq, now)?, false)))
}

pub(super) fn allocate_repair(c: &Connection, seq: i64, now: i64, card: &FeatureBlueprint) -> Result<Option<String>> {
    let request = hash(("workflow-request-v1", "desktop", &card.summary, "Full-Feature"))?;
    let Some(intake) = Intake::new(c, "desktop", request, None, card.tasks.len())? else {
        return Ok(None);
    };
    Ok(Some(attach(c, intake, seq, now)?))
}

fn attach(c: &Connection, mut rec: Intake, seq: i64, now: i64) -> Result<String> {
    let id = format!("idea-{seq:04}-n{}", rec.birth);
    rec.idea = Some(id.clone());
    rec.seq = Some(seq);
    rec.created = Some(now);
    rec.policy()?;
    if rec.backlog.is_some() {
        ensure!(c.execute("UPDATE workflow_intake_v2 SET idea=?1,seq=?2,created_ms=?3,checksum=?4 WHERE birth=?5 AND idea IS NULL",
           params![id,seq,now,rec.checksum()?,rec.birth])?==1,BAD);
    } else {
        rec.insert(c)?;
    }
    Ok(id)
}

fn no_worker_history(c: &Connection, id: &str) -> Result<()> {
    ensure!(c.query_row("SELECT NOT (
           EXISTS(SELECT 1 FROM dispatch_journal_v2 WHERE idea=?1)
        OR EXISTS(SELECT 1 FROM workflow_events WHERE idea=?1 AND kind='task'
            AND (state IN ('running','failed','awaiting-review','done')
              OR prior IN ('running','failed','awaiting-review','done')))
        OR EXISTS(SELECT 1 FROM threads WHERE idea_id=?1 AND task_id IS NOT NULL)
        OR EXISTS(SELECT 1 FROM checkpoints WHERE idea_id=?1)
        OR EXISTS(SELECT 1 FROM artifacts WHERE idea=?1)
        OR EXISTS(SELECT 1 FROM failure_history WHERE idea=?1)
        OR EXISTS(SELECT 1 FROM review_items WHERE idea_id=?1)
        OR EXISTS(SELECT 1 FROM meta WHERE key IN ('main-merge:'||?1,'merge-done:'||?1,'verified-v1:'||?1)
            OR (key>='output-v1:'||?1||':' AND key<'output-v1:'||?1||';')
            OR (key>='inputs-v1:'||?1||':' AND key<'inputs-v1:'||?1||';')
            OR (key>='effect-v1:'||?1||':' AND key<'effect-v1:'||?1||';')))",
            [id],|r|r.get::<_,bool>(0))?,BAD);
    Ok(())
}
pub(super) fn pristine(c: &Connection, id: &str) -> Result<()> {
    active_queue(c, id)?;
    ensure!(c.query_row("SELECT NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1)
        AND NOT EXISTS(SELECT 1 FROM workflow_registration_v2 WHERE idea=?1)
        AND NOT EXISTS(SELECT 1 FROM workflow_events WHERE idea=?1 AND (kind='task' OR (kind='gate' AND state='approved')))",
        [id],|r|r.get::<_,bool>(0))?,BAD);
    no_worker_history(c, id)
}

// Removing a queue entry must not revive an unapproved draft or confirm
// a lost acknowledgement. It never erases existing settlement evidence.
fn active_queue(c: &Connection, id: &str) -> Result<()> {
    ensure!(
        c.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM workflow_intake_v2 i
        JOIN workflow_removed_backlog_v2 r ON r.birth=i.birth WHERE i.idea=?1)",
            [id],
            |r| r.get::<_, bool>(0)
        )?,
        RegistrationHold
    );
    Ok(())
}

fn unheld(c: &Connection, id: &str) -> Result<()> {
    active_queue(c, id)?;
    ensure!(
        c.query_row(
            "SELECT NOT EXISTS(SELECT 1 FROM meta WHERE key IN (
       'mags-cancelled:'||?1,'mags-deleted:'||?1,'discarded:'||?1,
       'mags-pause:'||?1,'mags-drain:'||?1,'budget-paused:'||?1,'service-drain-v2')
       OR (key>='mags-pause:'||?1||'/' AND key<'mags-pause:'||?1||'0')
       OR (key>='mags-drain:'||?1||'/' AND key<'mags-drain:'||?1||'0'))
       AND NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND status IN ('paused','cancelled'))",
            [id],
            |r| r.get::<_, bool>(0)
        )?,
        RegistrationHold
    );
    ensure!(c.query_row("SELECT NOT EXISTS(SELECT 1 FROM tasks WHERE idea_id=?1 AND (status NOT IN ('pending','ready')
         OR attempts<>0 OR retries<>0 OR thread_id IS NOT NULL OR last_turn_id IS NOT NULL OR summary IS NOT NULL))",
       [id],|r|r.get::<_,bool>(0))?,BAD);
    no_worker_history(c, id)
}

fn task_id(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}
fn payload(binding: &str, r: &WorkflowRegistration) -> Result<String> {
    let (account, project) = identity(binding)?;
    Ok(r.canonical_payload(account, project))
}
fn receipt(binding: &str, r: &WorkflowRegistration) -> Result<String> {
    encode((
        "registered-v1",
        binding,
        &r.scope,
        &r.birth,
        &r.idea,
        &r.manifest,
        r.tasks.split(',').count(),
    ))
}
fn checksum(r: &WorkflowRegistration, body: &str, ack: Option<&str>) -> Result<String> {
    hash((
        "workflow-outbox-v1",
        &r.birth,
        &r.idea,
        &r.manifest,
        body,
        ack,
    ))
}

fn load_intake(c: &Connection, id: &str) -> Result<Intake> {
    Intake::get(c, Some(id), None)?.context(BAD)
}

fn phone_evidence(
    c: &Connection,
    intake: &Intake,
) -> Result<Option<crate::workflow_registration::PhoneRegistrationEvidence>> {
    if intake.source != "phone" {
        return Ok(None);
    }
    Ok(Some(super::phone_intake::registration_evidence(
        c,
        intake.idea.as_deref().context(BAD)?,
        &intake.binding,
        &intake.repository,
        &intake.policy,
        &intake.scope,
    )?))
}

fn original_inputs(c: &Connection, i: &Intake, id: &str) -> Result<String> {
    let primary = meta(c, &format!("plan-v1:{id}"))?.context(BAD)?;
    let witness: String = c
        .query_row(
            "SELECT evidence FROM decision_v2 WHERE idea=?1 AND task='plan'
        AND revision='execution-v1' AND reference='bound-plan'",
            [id],
            |r| r.get(0),
        )
        .context(BAD)?;
    ensure!(
        hex(&witness, 64) && meta(c, &format!("plan-copy-v2:{id}"))?.is_some(),
        BAD
    );
    hash((
        "workflow-inputs-v1",
        &i.request,
        &primary,
        witness,
        meta(c, &format!("prepared-input:{id}"))?,
        meta(c, &format!("blueprint-inputs:{id}"))?,
        meta(c, &format!("task-links-v1:{id}"))?,
    ))
}

pub(crate) fn registered_repair_inputs(c: &Connection, id: &str, binding: &str) -> Result<Option<String>> {
    let saved = Stored::read(c, id)?;
    if !saved.ack {
        return Ok(None);
    }
    ensure!(saved.intake.binding == binding && saved.request == approved(c, &saved.intake)?
        && saved.request.source == "desktop" && saved.request.approval == "reviewed", BAD);
    Ok(Some(original_inputs(c, &saved.intake, id)?))
}

// Rebuild from canonical rows, never from an editable title, cache or the
// scheduler projection. Progress, retry counters and summaries are excluded
// once registered, so completing one sibling cannot strand another.
fn approved(c: &Connection, i: &Intake) -> Result<WorkflowRegistration> {
    let id = i.idea.as_deref().context(BAD)?;
    ensure!(durable::bound(c, &i.binding)?, RegistrationHold);
    let (card,prompt,kind):(String,String,String)=c.query_row(
        "SELECT blueprint,prompt,kind FROM ideas WHERE id=?1 AND gate='approved' AND seq=?2 AND created_ms=?3",
        params![id,i.seq,i.created],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).context(BAD)?;
    if let Some(n) = i.backlog {
        let removed = c
            .query_row(
                "SELECT birth FROM workflow_removed_backlog_v2 WHERE backlog=?1",
                [n],
                |r| r.get::<_, String>(0),
            )
            .optional()?;
        if let Some(birth) = removed {
            ensure!(
                birth == i.birth
                    && c.query_row(
                        "SELECT NOT EXISTS(SELECT 1 FROM backlog WHERE id=?1)",
                        [n],
                        |r| r.get::<_, bool>(0)
                    )?,
                BAD
            );
        } else {
            ensure!(
                i.request == queued_request(c, n)?
                    && c.query_row(
                        "SELECT EXISTS(SELECT 1 FROM backlog WHERE id=?1 AND idea_id=?2)",
                        params![n, id],
                        |r| r.get::<_, bool>(0)
                    )?,
                BAD
            );
        }
    } else {
        ensure!(
            i.request == hash(("workflow-request-v1", &i.source, prompt, kind))?,
            BAD
        );
    }
    ensure!(crate::engine::manifest::is_bound(c, id)?, BAD);
    let mut inputs = original_inputs(c, i, id)?;
    if let Some(link) = meta(c, &format!("repair-draft-link:{id}"))? {
        inputs = hash(("workflow-repair-inputs-v1", inputs, link))?;
    }
    let approval = match meta(c, &format!("quick-edit:{id}"))?.as_deref() {
        Some("1") => "quick",
        None => "reviewed",
        _ => anyhow::bail!(BAD),
    };
    let policy = i.policy()?;
    ensure!(
        policy.approvals.iter().any(|x| x == approval)
            && (!matches!(i.source.as_str(), "desktop" | "phone") || approval == "reviewed")
            && (i.source != "quick" || approval == "quick"),
        POLICY
    );
    let bp: FeatureBlueprint = serde_json::from_str(&card).context(BAD)?;
    let dag = bp.to_dag()?;
    let mut q=c.prepare("SELECT task_id,role,title,detail,deps,consumes,status,attempts FROM tasks WHERE idea_id=?1 ORDER BY task_id")?;
    let mut names = BTreeSet::new();
    for node in q.query_map([id], task_from_row)? {
        let mut node = node?;
        node.attempts = 0;
        node.status = TaskStatus::Pending;
        ensure!(
            task_id(&node.id) && dag.get(&node.id) == Some(&node) && names.insert(node.id),
            BAD
        );
    }
    ensure!(
        !names.is_empty()
            && names.len() == dag.nodes().count()
            && names.len() <= policy.max_tasks as usize
            && (approval != "quick" || names.len() == 1),
        POLICY
    );
    let mut request = WorkflowRegistration {
        policy: i.policy.clone(),
        birth: i.birth.clone(),
        idea: id.to_owned(),
        seq: i.seq.context(BAD)?,
        created_ms: i.created.context(BAD)?,
        source: i.source.clone(),
        approval: approval.into(),
        blueprint: digest(&card),
        inputs,
        tasks: names.into_iter().collect::<Vec<_>>().join(","),
        scope: i.scope.clone(),
        binding: i.repository.clone(),
        manifest: String::new(),
        phone: phone_evidence(c, i)?,
    };
    request.manifest = digest(&payload(&i.binding, &request)?);
    Ok(request)
}

pub(super) fn seal(c: &Connection, id: &str, approval: &str) -> Result<()> {
    let i = load_intake(c, id)?;
    let r = approved(c, &i)?;
    ensure!(r.approval == approval, BAD);
    let body = payload(&i.binding, &r)?;
    c.execute(
        "INSERT INTO workflow_registration_v2 VALUES(?1,?2,?3,?4,NULL,?5)",
        params![i.birth, id, r.manifest, body, checksum(&r, &body, None)?],
    )?;
    Ok(())
}

// A historical receipt is also used to settle an already running task. It
// remains meaningful through a later pause, cancel, policy change or hold.
// New starts separately compare the entire current approved plan below.
struct Stored {
    intake: Intake,
    request: WorkflowRegistration,
    body: String,
    ack: bool,
}
impl Stored {
    fn read(c: &Connection, id: &str) -> Result<Self> {
        let i = load_intake(c, id)?;
        let (manifest,body,ack,check):(String,String,Option<String>,String)=c.query_row(
           "SELECT manifest,payload,receipt,checksum FROM workflow_registration_v2 WHERE idea=?1 AND birth=?2",
           params![id,i.birth],|row|Ok((row.get(0)?,row.get(1)?,row.get(2)?,row.get(3)?))).context(BAD)?;
        let fields: Vec<serde_json::Value> = serde_json::from_str(&body).context(BAD)?;
        let phone = phone_evidence(c, &i)?;
        let expected_fields = if phone.is_some() { 17 } else { 15 };
        ensure!(fields.len() == expected_fields && digest(&body) == manifest, BAD);
        let tasks: Vec<String> = serde_json::from_value(fields[14].clone()).context(BAD)?;
        let policy = i.policy()?;
        let approval = fields[11].as_str().context(BAD)?;
        ensure!(
            !tasks.is_empty()
                && tasks.len() <= policy.max_tasks as usize
                && tasks.iter().all(|s| task_id(s))
                && tasks.windows(2).all(|v| v[0] < v[1])
                && policy.approvals.iter().any(|v| v == approval)
                && (!matches!(i.source.as_str(), "desktop" | "phone") || approval == "reviewed")
                && (i.source != "quick" || approval == "quick")
                && (approval != "quick" || tasks.len() == 1),
            BAD
        );
        let request = WorkflowRegistration {
            policy: i.policy.clone(),
            birth: i.birth.clone(),
            idea: id.into(),
            seq: i.seq.context(BAD)?,
            created_ms: i.created.context(BAD)?,
            source: i.source.clone(),
            approval: approval.into(),
            blueprint: fields[12].as_str().context(BAD)?.into(),
            inputs: fields[13].as_str().context(BAD)?.into(),
            tasks: tasks.join(","),
            manifest,
            phone,
            scope: i.scope.clone(),
            binding: i.repository.clone(),
        };
        ensure!(
            hex(&request.blueprint, 64)
                && hex(&request.inputs, 64)
                && payload(&i.binding, &request)? == body
                && checksum(&request, &body, ack.as_deref())? == check,
            BAD
        );
        if let Some(value) = &ack {
            ensure!(*value == receipt(&i.binding, &request)?, BAD);
        }
        Ok(Self {
            intake: i,
            request,
            body,
            ack: ack.is_some(),
        })
    }
}

// change_pause rotates mags-control in the same transaction as each workflow
// or task hold and release. The initial generation has no token. It is local
// only, so re-reading an existing service receipt uses the identical payload.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct RegistrationGeneration(Option<String>);

fn generation(c: &Connection, id: &str) -> rusqlite::Result<Option<RegistrationGeneration>> {
    c.query_row(
        "SELECT (SELECT value FROM meta WHERE key='mags-control:'||?1)
         FROM ideas WHERE id=?1 AND gate='approved'
         AND NOT EXISTS(SELECT 1 FROM meta WHERE key IN (
           'mags-cancelled:'||?1,'mags-deleted:'||?1,'mags-pause:'||?1))",
        [id],
        |r| Ok(RegistrationGeneration(r.get(0)?)),
    )
    .optional()
}

impl Db {
    pub(crate) fn registration_generation(
        &self,
        id: &str,
    ) -> Result<Option<RegistrationGeneration>> {
        self.with(|c| generation(c, id))
    }

    pub(crate) fn registration_required(&self, id: &str) -> Result<bool> {
        if !reserved(id) {
            return Ok(false);
        }
        self.with(|c|c.query_row("SELECT NOT EXISTS(
          SELECT 1 FROM workflow_registration_v2 r JOIN workflow_intake_v2 i ON i.birth=r.birth AND i.idea=r.idea
          JOIN dispatch_binding_v2 b ON b.binding=i.binding AND b.mode='strict'
          WHERE r.idea=?1 AND r.receipt IS NOT NULL AND
          (SELECT COUNT(*) FROM meta WHERE key IN ('mags-authorized-dispatch-v1','mags-durable-dispatch-v2') AND value=b.binding)=2)",
          [id],|row|row.get(0)))
    }
    pub(crate) fn pending_registration(&self, id: &str) -> Result<Option<WorkflowRegistration>> {
        if !reserved(id) {
            return Ok(None);
        }
        let mut c = self.conn.lock();
        let tx = c.transaction()?;
        let saved = Stored::read(&tx, id)?;
        if !saved.ack {
            unheld(&tx, id)?;
        }
        ensure!(saved.request == approved(&tx, &saved.intake)?, BAD);
        if saved.ack {
            return Ok(None);
        }
        Ok(Some(saved.request))
    }

    // Callback already authenticated and matched the entire service reply.
    // Never acknowledge a different approval, detached desktop or held DAG.
    pub(crate) fn confirm_registration(
        &self,
        binding: &str,
        r: &WorkflowRegistration,
        expected: &RegistrationGeneration,
    ) -> Result<bool> {
        if !reserved(&r.idea) {
            return Ok(false);
        }
        let mut c = self.conn.lock();
        durable::sync_writes(&c)?;
        let tx = c.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        if !durable::bound(&tx, binding)? {
            return Ok(false);
        }
        let saved = Stored::read(&tx, &r.idea)?;
        if saved.intake.binding != binding
            || &saved.request != r
            || approved(&tx, &saved.intake)? != *r
        {
            return Ok(false);
        }
        if saved.ack {
            return Ok(true);
        }
        // A complete pause and resume may leave the identical approved plan
        // and pending node statuses. Never consume a pre-pause reply then.
        ensure!(
            generation(&tx, &r.idea)?.as_ref() == Some(expected),
            RegistrationHold
        );
        unheld(&tx, &r.idea)?;
        let ack = receipt(binding, r)?;
        let count = tx.execute(
            "UPDATE workflow_registration_v2 SET receipt=?1,checksum=?2 WHERE birth=?3 AND idea=?4
           AND manifest=?5 AND payload=?6 AND receipt IS NULL AND checksum=?7",
            params![
                ack,
                checksum(r, &saved.body, Some(&ack))?,
                r.birth,
                r.idea,
                r.manifest,
                saved.body,
                checksum(r, &saved.body, None)?
            ],
        )?;
        ensure!(count == 1, BAD);
        tx.commit()?;
        Ok(true)
    }
}

pub(super) fn origin(c: &Connection, id: &str, task: &str) -> Result<String> {
    let saved = Stored::read(c, id)?;
    ensure!(
        saved.ack && saved.request.tasks.split(',').any(|s| s == task),
        BAD
    );
    hash(("mags-registered-origin-v1", saved.request.manifest, task))
}

pub(super) fn require_start(c: &Connection, id: &str, task: &str, binding: &str) -> Result<()> {
    if !reserved(id) {
        return Ok(());
    }
    let saved = Stored::read(c, id)?;
    ensure!(
        saved.ack
            && saved.intake.binding == binding
            && saved.request.tasks.split(',').any(|s| s == task)
            && saved.request == approved(c, &saved.intake)?,
        BAD
    );
    Ok(())
}

#[cfg(test)]
mod tests;
