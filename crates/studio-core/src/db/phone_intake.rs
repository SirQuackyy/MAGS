use super::*;
use crate::phone_assets::digest;
use anyhow::{Context, ensure};
use uuid::Uuid;

#[path = "phone_planner.rs"]
mod fenced;
pub use fenced::{PhonePlannerLaunch, PhonePlannerReservation};

const BAD: &str = "Cannot verify the delivered phone workflow identity";
const SAFE_INTEGER: i64 = 9_007_199_254_740_991;

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhoneWorkflowDelivery {
    pub op: String,
    pub id: String,
    pub policy: String,
    pub prompt: String,
    pub prompt_digest: String,
    pub seal: String,
    pub scope: String,
    pub feed: String,
    pub session: String,
    pub generation: i64,
    pub deliver_by: i64,
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhoneWorkflowIdentity {
    pub ticket: String,
    pub birth: String,
    pub idea: String,
    pub seq: i64,
    pub created_ms: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhonePlanningReply {
    pub ticket: String,
    pub birth: String,
    pub idea: String,
    pub seq: i64,
    pub created_ms: i64,
    pub claim: String,
    pub scope: String,
    pub feed: String,
    pub session: String,
    pub generation: i64,
    pub claimed: bool,
    pub expires: Option<i64>,
    pub state: Option<String>,
}

pub struct PhoneDesktopSession<'a> {
    pub sid: &'a str,
    pub feed: &'a str,
    pub session: &'a str,
    pub generation: i64,
}

#[derive(Debug, PartialEq, Eq)]
pub enum PhonePlanningDecision {
    Start(PhoneWorkflowIdentity),
    Reconcile,
}

fn uuid(value: &str) -> Result<Uuid> {
    let id = Uuid::parse_str(value)?;
    ensure!(!id.is_nil() && id.to_string() == value, BAD);
    Ok(id)
}

fn hex(value: &str, size: usize) -> bool {
    value.len() == size
        && value
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

fn valid_number(value: i64) -> bool {
    (1..=SAFE_INTEGER).contains(&value)
}

fn checksum(
    identity: &PhoneWorkflowIdentity,
    binding: &str,
    repository: &str,
    delivery: &str,
) -> Result<String> {
    Ok(digest(&serde_json::to_string(&(
        "phone-workflow-intake-v1",
        identity,
        binding,
        repository,
        delivery,
    ))?))
}

// Desktop-created workflows and pending phone deliveries draw from the same
// sequence under the caller's IMMEDIATE transaction.
pub(super) fn next_sequence(c: &Connection) -> rusqlite::Result<i64> {
    c.query_row(
        "SELECT MAX(COALESCE((SELECT MAX(seq) FROM ideas),0),
                   COALESCE((SELECT MAX(seq) FROM phone_workflow_intake_v1),0))+1",
        [],
        |row| row.get(0),
    )
}

pub(super) fn reserve_identity(
    tx: &Connection,
    binding: &str,
    repository: &str,
    delivery: &PhoneWorkflowDelivery,
    clock: i64,
) -> Result<PhoneWorkflowIdentity> {
    let birth = uuid(&delivery.id)?.simple().to_string();
    uuid(&delivery.feed)?;
    uuid(&delivery.session)?;
    ensure!(
        delivery.op == "confirmed-phone-start-v1"
            && valid_number(delivery.generation)
            && valid_number(delivery.deliver_by)
            && hex(&delivery.policy, 64)
            && hex(&delivery.scope, 40)
            && hex(&delivery.seal, 64)
            && !delivery.prompt.trim().is_empty()
            && delivery.prompt.len() <= 24_000
            && !delivery.prompt.contains('\0')
            && digest(&delivery.prompt) == delivery.prompt_digest,
        BAD
    );
    let raw = serde_json::to_string(delivery)?;
    let existing = tx
        .query_row(
            "SELECT birth,idea,seq,created_ms,binding,repository,delivery,checksum
             FROM phone_workflow_intake_v1 WHERE ticket=?1",
            [&delivery.id],
            |row| {
                Ok((
                    PhoneWorkflowIdentity {
                        ticket: delivery.id.clone(),
                        birth: row.get(0)?,
                        idea: row.get(1)?,
                        seq: row.get(2)?,
                        created_ms: row.get(3)?,
                    },
                    row.get::<_, String>(4)?,
                    row.get::<_, String>(5)?,
                    row.get::<_, String>(6)?,
                    row.get::<_, String>(7)?,
                ))
            },
        )
        .optional()?;
    if let Some((identity, saved_binding, saved_repository, saved_delivery, saved_checksum)) =
        existing
    {
        ensure!(
            saved_binding == binding
                && saved_repository == repository
                && saved_delivery == raw
                && identity.birth == birth
                && valid_number(identity.seq)
                && valid_number(identity.created_ms)
                && identity.idea == format!("idea-{:04}-n{birth}", identity.seq)
                && saved_checksum == checksum(&identity, binding, repository, &raw)?,
            BAD
        );
        return Ok(identity);
    }

    ensure!(
        valid_number(clock) && clock / 1000 < delivery.deliver_by,
        BAD
    );
    let seq = next_sequence(tx)?;
    ensure!(valid_number(seq), BAD);
    let identity = PhoneWorkflowIdentity {
        ticket: delivery.id.clone(),
        idea: format!("idea-{seq:04}-n{birth}"),
        birth,
        seq,
        created_ms: clock,
    };
    // A restored database without the reservation cannot adopt an extant
    // workflow as fresh intake.
    let collision = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM ideas WHERE id LIKE '%-n' || ?1)
          OR EXISTS(SELECT 1 FROM workflow_intake_v2 WHERE birth=?1)",
        [&identity.birth],
        |row| row.get::<_, bool>(0),
    )?;
    ensure!(!collision, BAD);
    tx.execute(
        "INSERT INTO phone_workflow_intake_v1
         (ticket,birth,idea,seq,created_ms,binding,repository,delivery,checksum)
         VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
        params![
            identity.ticket,
            identity.birth,
            identity.idea,
            identity.seq,
            identity.created_ms,
            binding,
            repository,
            raw,
            checksum(&identity, binding, repository, &raw)?
        ],
    )?;
    Ok(identity)
}

fn planning_digest(
    binding: &str,
    desktop: &PhoneDesktopSession<'_>,
    delivery: &PhoneWorkflowDelivery,
    identity: &PhoneWorkflowIdentity,
) -> Result<String> {
    let (account, project) = binding.split_once('/').context(BAD)?;
    uuid(account)?;
    uuid(project)?;
    uuid(desktop.sid)?;
    Ok(digest(&serde_json::to_string(&serde_json::json!([
        "mags-phone-planning-v1",
        account,
        project,
        delivery.scope,
        delivery.feed,
        delivery.session,
        delivery.generation,
        desktop.sid,
        delivery.policy,
        delivery.prompt_digest,
        delivery.id,
        delivery.seal,
        identity.birth,
        identity.idea,
        identity.seq,
        identity.created_ms,
    ]))?))
}

fn planning_checksum(ticket: &str, claim: &str, expires: i64, consumed: i64) -> Result<String> {
    Ok(digest(&serde_json::to_string(&(
        "phone-workflow-planning-consumed-v1",
        ticket,
        claim,
        expires,
        consumed,
    ))?))
}

// A consumed grant authorizes the historical intake after its short deadline.
pub(super) fn registration_evidence(
    c: &Connection,
    idea: &str,
    binding: &str,
    repository: &str,
    policy: &str,
    scope: &str,
) -> Result<crate::workflow_registration::PhoneRegistrationEvidence> {
    let (identity, raw, check, claim, expires, recorded, grant_check): (
        PhoneWorkflowIdentity,
        String,
        String,
        String,
        i64,
        i64,
        String,
    ) = c
        .query_row(
            "SELECT i.ticket,i.birth,i.seq,i.created_ms,i.delivery,i.checksum,
                p.claim,p.expires,p.recorded_ms,p.checksum
         FROM phone_workflow_intake_v1 i
         JOIN phone_workflow_planning_v1 p ON i.ticket=p.ticket
         WHERE i.idea=?1 AND i.binding=?2 AND i.repository=?3",
            params![idea, binding, repository],
            |r| {
                Ok((
                    PhoneWorkflowIdentity {
                        ticket: r.get(0)?,
                        birth: r.get(1)?,
                        idea: idea.to_owned(),
                        seq: r.get(2)?,
                        created_ms: r.get(3)?,
                    },
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                    r.get(8)?,
                    r.get(9)?,
                ))
            },
        )
        .context(BAD)?;
    let delivery: PhoneWorkflowDelivery = serde_json::from_str(&raw).context(BAD)?;
    ensure!(
        delivery.op == "confirmed-phone-start-v1"
            && delivery.id == identity.ticket
            && uuid(&identity.ticket)?.simple().to_string() == identity.birth
            && identity.idea == format!("idea-{:04}-n{}", identity.seq, identity.birth)
            && delivery.policy == policy
            && delivery.scope == scope
            && hex(&delivery.seal, 64)
            && digest(&delivery.prompt) == delivery.prompt_digest
            && check == checksum(&identity, binding, repository, &raw)?
            && hex(&claim, 64)
            && valid_number(recorded)
            && valid_number(expires)
            && recorded / 1000 < expires
            && (fenced::validate_fence(c, binding, &delivery, &identity, &claim)?.is_some()
                || expires <= delivery.deliver_by)
            && grant_check == planning_checksum(&identity.ticket, &claim, expires, recorded)?,
        BAD
    );
    Ok(crate::workflow_registration::PhoneRegistrationEvidence {
        ticket: identity.ticket,
        seal: delivery.seal,
    })
}

fn consume_planning(
    tx: &Connection,
    binding: &str,
    repository: &str,
    desktop: &PhoneDesktopSession<'_>,
    delivery: &PhoneWorkflowDelivery,
    reply: &PhonePlanningReply,
    clock: i64,
) -> Result<PhonePlanningDecision> {
    ensure!(
        valid_number(clock)
            && desktop.feed == delivery.feed
            && desktop.session == delivery.session
            && desktop.generation == delivery.generation
            && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM phone_workflow_intake_v1 WHERE ticket=?1)",
                [&delivery.id],
                |row| row.get::<_, bool>(0),
            )?,
        BAD
    );
    let identity = reserve_identity(tx, binding, repository, delivery, clock)?;
    let claim = planning_digest(binding, desktop, delivery, &identity)?;
    ensure!(
        reply.ticket == identity.ticket
            && reply.idea == identity.idea
            && reply.birth == identity.birth
            && reply.seq == identity.seq
            && reply.created_ms == identity.created_ms
            && reply.claim == claim
            && reply.scope == delivery.scope
            && reply.feed == delivery.feed
            && reply.session == delivery.session
            && reply.generation == delivery.generation,
        BAD
    );
    let expires = match (reply.claimed, reply.expires, reply.state.as_deref()) {
        (true, Some(expires), None) if valid_number(expires) => expires,
        (false, None, Some("reconcile")) => 0,
        _ => anyhow::bail!(BAD),
    };
    ensure!(
        fenced::validate_fence(tx, binding, delivery, &identity, &claim)?.is_none(),
        BAD
    );
    record_planning_grant(
        tx,
        identity,
        &claim,
        expires,
        clock,
        Some(delivery.deliver_by),
    )
}

fn record_planning_grant(
    tx: &Connection,
    identity: PhoneWorkflowIdentity,
    claim: &str,
    expires: i64,
    clock: i64,
    deliver_by: Option<i64>,
) -> Result<PhonePlanningDecision> {
    let existing = tx.query_row(
        "SELECT claim,expires,recorded_ms,checksum FROM phone_workflow_planning_v1 WHERE ticket=?1",
        [&identity.ticket],
        |row| Ok((row.get::<_, String>(0)?,row.get::<_, i64>(1)?,row.get::<_, i64>(2)?,
            row.get::<_, String>(3)?)),
    ).optional()?;
    if let Some((saved, deadline, recorded, checksum)) = existing {
        ensure!(
            saved == claim
                && valid_number(recorded)
                && (deadline == 0 || recorded / 1000 < deadline)
                && checksum == planning_checksum(&identity.ticket, &saved, deadline, recorded)?,
            BAD
        );
        return Ok(PhonePlanningDecision::Reconcile);
    }
    // A lost reply followed by readback is also a durable fence. A stale
    // positive echo must never override a prior reconciliation decision.
    ensure!(
        expires == 0
            || (clock / 1000 < expires
                && deliver_by.is_none_or(|limit| expires <= limit)
                && expires <= clock / 1000 + 20),
        BAD
    );
    tx.execute(
        "INSERT INTO phone_workflow_planning_v1(ticket,claim,expires,recorded_ms,checksum)
         VALUES (?1,?2,?3,?4,?5)",
        params![
            identity.ticket,
            claim,
            expires,
            clock,
            planning_checksum(&identity.ticket, claim, expires, clock)?
        ],
    )?;
    if expires == 0 {
        Ok(PhonePlanningDecision::Reconcile)
    } else {
        Ok(PhonePlanningDecision::Start(identity))
    }
}

fn save_phone_draft(
    tx: &Connection,
    identity: &PhoneWorkflowIdentity,
    title: &str,
    prompt: &str,
    kind: &str,
    clock: i64,
) -> Result<()> {
    ensure!(
        tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM phone_workflow_planning_v1 p
         JOIN phone_workflow_intake_v1 i ON i.ticket=p.ticket WHERE i.idea=?1 AND p.expires>0)",
            [&identity.idea],
            |row| row.get::<_, bool>(0),
        )?,
        BAD
    );
    tx.execute(
        "INSERT INTO ideas(id,seq,title,prompt,kind,gate,created_ms,updated_ms)
         VALUES (?1,?2,?3,?4,?5,'drafting',?6,?7)",
        params![
            identity.idea,
            identity.seq,
            title,
            prompt,
            kind,
            identity.created_ms,
            clock
        ],
    )?;
    Ok(())
}

impl Db {
    pub(crate) fn consume_phone_planning(
        &self,
        binding: &str,
        desktop: &PhoneDesktopSession<'_>,
        delivery: &PhoneWorkflowDelivery,
        reply: &PhonePlanningReply,
        title: &str,
        kind: &str,
    ) -> Result<PhonePlanningDecision> {
        let mut conn = self.conn.lock();
        durable::sync_writes(&conn)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let policy = registration::phone_intake_policy(&tx, binding)?;
        ensure!(
            policy.policy == delivery.policy && policy.scope == delivery.scope,
            BAD
        );
        let clock = now_ms();
        let permit = consume_planning(
            &tx,
            binding,
            &policy.binding,
            desktop,
            delivery,
            reply,
            clock,
        )?;
        if let PhonePlanningDecision::Start(identity) = &permit {
            registration::link_phone_draft(&tx, identity, binding, policy, &delivery.prompt, kind)?;
            save_phone_draft(&tx, identity, title, &delivery.prompt, kind, clock)?;
        }
        tx.commit()?;
        Ok(permit)
    }

    pub(crate) fn reserve_phone_workflow(
        &self,
        binding: &str,
        delivery: &PhoneWorkflowDelivery,
    ) -> Result<PhoneWorkflowIdentity> {
        let mut conn = self.conn.lock();
        durable::sync_writes(&conn)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let policy = registration::phone_intake_policy(&tx, binding)?;
        ensure!(
            policy.policy == delivery.policy && policy.scope == delivery.scope,
            BAD
        );
        let identity = reserve_identity(&tx, binding, &policy.binding, delivery, now_ms())?;
        tx.commit()?;
        Ok(identity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn database() -> Result<Connection> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch(
            "CREATE TABLE ideas(id TEXT PRIMARY KEY,seq INTEGER NOT NULL,title TEXT,prompt TEXT,
              kind TEXT,gate TEXT,created_ms INTEGER,updated_ms INTEGER);
             CREATE TABLE workflow_intake_v2(birth TEXT PRIMARY KEY);
             INSERT INTO ideas(id,seq) VALUES('idea-0004-existing',4);",
        )?;
        conn.execute_batch(include_str!("phone_intake.sql"))?;
        conn.execute_batch(include_str!("phone_planner.sql"))?;
        Ok(conn)
    }

    fn delivery() -> PhoneWorkflowDelivery {
        let prompt = "Test a café checkpoint\n保留当前工作".to_string();
        PhoneWorkflowDelivery {
            op: "confirmed-phone-start-v1".into(),
            id: "f312d0ed-a729-469f-a50e-a9d22fb8385c".into(),
            policy: "a".repeat(64),
            prompt_digest: digest(&prompt),
            prompt,
            seal: "b".repeat(64),
            scope: "c".repeat(40),
            feed: "baa4fc81-0767-415d-ab24-36b6687030ee".into(),
            session: "da4dd8fc-1017-48e4-a5a4-1f52e88d6c44".into(),
            generation: 1,
            deliver_by: 20,
        }
    }

    #[test]
    fn one_phone_ticket_reserves_one_sequence_and_replays_without_creating_a_draft() -> Result<()> {
        let mut conn = database()?;
        let mut request = delivery();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let identity = reserve_identity(&tx, "account/project", "repo", &request, 10_000)?;
        assert_eq!(identity.seq, 5);
        assert_eq!(identity.idea, "idea-0005-nf312d0eda729469fa50ea9d22fb8385c");
        tx.commit()?;

        conn.execute_batch(include_str!("phone_intake.sql"))?;
        conn.execute_batch(include_str!("phone_planner.sql"))?;
        assert_eq!(next_sequence(&conn)?, 6);
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let retry = reserve_identity(&tx, "account/project", "repo", &request, 25_000)?;
        assert_eq!(retry, identity);
        assert!(reserve_identity(&tx, "other/project", "repo", &request, 11_000).is_err());
        request.session = "7ae34013-e000-45fa-a8aa-3f5376ce49e2".into();
        assert!(reserve_identity(&tx, "account/project", "repo", &request, 11_000).is_err());
        assert_eq!(
            tx.query_row("SELECT COUNT(*) FROM ideas", [], |r| r.get::<_, i64>(0))?,
            1
        );
        tx.commit()?;
        assert!(
            conn.execute("DELETE FROM phone_workflow_intake_v1", [])
                .is_err()
        );
        assert!(
            conn.execute("UPDATE phone_workflow_intake_v1 SET seq=1", [])
                .is_err()
        );
        Ok(())
    }

    #[test]
    fn current_service_delivery_can_reserve_the_same_identity_after_migration_replay() -> Result<()>
    {
        let Some(path) = std::env::var_os("MAGS_TEST_PHONE_DELIVERY") else {
            return Ok(());
        };
        let delivery: PhoneWorkflowDelivery = serde_json::from_slice(&std::fs::read(path)?)?;
        let mut conn = database()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let clock = (delivery.deliver_by - 5) * 1000;
        let first = reserve_identity(&tx, "fixture/project", "repo", &delivery, clock)?;
        tx.commit()?;
        conn.execute_batch(include_str!("phone_intake.sql"))?;
        conn.execute_batch(include_str!("phone_planner.sql"))?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        assert_eq!(
            reserve_identity(&tx, "fixture/project", "repo", &delivery, clock + 10_000)?,
            first
        );
        assert_eq!(first.birth, delivery.id.replace('-', ""));
        tx.commit()?;
        Ok(())
    }

    #[test]
    fn a_verified_grant_is_consumed_once_and_reconciliation_is_a_durable_fence() -> Result<()> {
        let mut input = delivery();
        input.deliver_by = 120;
        let binding = "1f933521-4acf-4f06-9873-ec5b3a0b0232/2cb565b4-3452-4b61-8749-6bdeb1d5f782";
        let desktop = PhoneDesktopSession {
            sid: "acc9df9e-bcfd-4a25-a5e9-3f7c93261453",
            feed: &input.feed,
            session: &input.session,
            generation: input.generation,
        };
        for lost in [false, true] {
            let mut conn = database()?;
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let identity = reserve_identity(&tx, binding, "repo", &input, 10_000)?;
            let mut reply = PhonePlanningReply {
                ticket: identity.ticket.clone(),
                birth: identity.birth.clone(),
                idea: identity.idea.clone(),
                seq: identity.seq,
                created_ms: identity.created_ms,
                claim: planning_digest(binding, &desktop, &input, &identity)?,
                scope: input.scope.clone(),
                feed: input.feed.clone(),
                session: input.session.clone(),
                generation: desktop.generation,
                claimed: !lost,
                expires: (!lost).then_some(25),
                state: lost.then(|| "reconcile".into()),
            };
            assert_eq!(
                consume_planning(&tx, binding, "repo", &desktop, &input, &reply, 11_000)?,
                if lost {
                    PhonePlanningDecision::Reconcile
                } else {
                    PhonePlanningDecision::Start(identity)
                }
            );
            tx.commit()?;
            conn.execute_batch(include_str!("phone_intake.sql"))?;
            conn.execute_batch(include_str!("phone_planner.sql"))?;
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            reply.claimed = true;
            reply.expires = Some(25);
            reply.state = None;
            assert_eq!(
                consume_planning(&tx, binding, "repo", &desktop, &input, &reply, 12_000)?,
                PhonePlanningDecision::Reconcile
            );
            reply.created_ms += 1;
            assert!(
                consume_planning(&tx, binding, "repo", &desktop, &input, &reply, 12_000).is_err()
            );
            tx.commit()?;
            assert!(
                conn.execute("DELETE FROM phone_workflow_planning_v1", [])
                    .is_err()
            );
            assert_eq!(
                conn.query_row("SELECT COUNT(*) FROM ideas", [], |r| r.get::<_, i64>(0))?,
                1
            );
        }
        Ok(())
    }

    #[test]
    fn validates_a_real_service_planning_grant_and_readback() -> Result<()> {
        let Some(path) = std::env::var_os("MAGS_TEST_PHONE_PLANNING") else {
            return Ok(());
        };
        #[derive(Deserialize)]
        struct Fixture {
            delivery: PhoneWorkflowDelivery,
            first: PhonePlanningReply,
            replay: PhonePlanningReply,
            binding: String,
            sid: String,
            clock: i64,
        }
        let fixture: Fixture = serde_json::from_slice(&std::fs::read(path)?)?;
        let delivery = &fixture.delivery;
        let desktop = PhoneDesktopSession {
            sid: &fixture.sid,
            feed: &delivery.feed,
            session: &delivery.session,
            generation: delivery.generation,
        };
        let mut conn = database()?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let identity = reserve_identity(&tx, &fixture.binding, "repo", delivery, fixture.clock)?;
        tx.commit()?;

        for conflict in [true, false] {
            let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
            let decision = consume_planning(
                &tx,
                &fixture.binding,
                "repo",
                &desktop,
                delivery,
                &fixture.first,
                fixture.clock,
            )?;
            let PhonePlanningDecision::Start(draft) = decision else {
                anyhow::bail!("Expected an unconsumed grant");
            };
            assert_eq!(draft, identity);
            if conflict {
                tx.execute(
                    "INSERT INTO ideas(id,seq) VALUES (?1,?2)",
                    params![draft.idea, draft.seq],
                )?;
                assert!(
                    save_phone_draft(
                        &tx,
                        &draft,
                        "Feature",
                        &delivery.prompt,
                        "Full-Feature",
                        fixture.clock
                    )
                    .is_err()
                );
                tx.rollback()?;
                assert_eq!(
                    conn.query_row("SELECT COUNT(*) FROM phone_workflow_planning_v1", [], |r| r
                        .get::<_, i64>(0))?,
                    0
                );
            } else {
                save_phone_draft(
                    &tx,
                    &draft,
                    "Feature",
                    &delivery.prompt,
                    "Full-Feature",
                    fixture.clock,
                )?;
                tx.commit()?;
            }
        }
        let gate: String = conn.query_row(
            "SELECT gate FROM ideas WHERE id=?1",
            [&identity.idea],
            |r| r.get(0),
        )?;
        assert_eq!(gate, "drafting");
        let evidence = registration_evidence(
            &conn,
            &identity.idea,
            &fixture.binding,
            "repo",
            &delivery.policy,
            &delivery.scope,
        )?;
        assert_eq!(evidence.ticket, delivery.id);
        assert_eq!(evidence.seal, delivery.seal);
        assert!(
            registration_evidence(
                &conn,
                &identity.idea,
                &fixture.binding,
                "other",
                &delivery.policy,
                &delivery.scope,
            )
            .is_err()
        );
        assert!(
            registration_evidence(
                &conn,
                &identity.idea,
                &fixture.binding,
                "repo",
                &"f".repeat(64),
                &delivery.scope,
            )
            .is_err()
        );
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        assert_eq!(
            consume_planning(
                &tx,
                &fixture.binding,
                "repo",
                &desktop,
                delivery,
                &fixture.first,
                fixture.clock
            )?,
            PhonePlanningDecision::Reconcile
        );
        tx.commit()?;
        let mut restored = database()?;
        let tx = restored.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        reserve_identity(&tx, &fixture.binding, "repo", delivery, fixture.clock)?;
        assert_eq!(
            consume_planning(
                &tx,
                &fixture.binding,
                "repo",
                &desktop,
                delivery,
                &fixture.replay,
                fixture.clock
            )?,
            PhonePlanningDecision::Reconcile
        );
        assert_eq!(
            consume_planning(
                &tx,
                &fixture.binding,
                "repo",
                &desktop,
                delivery,
                &fixture.first,
                fixture.clock
            )?,
            PhonePlanningDecision::Reconcile
        );
        assert!(
            registration_evidence(
                &tx,
                &identity.idea,
                &fixture.binding,
                "repo",
                &delivery.policy,
                &delivery.scope,
            )
            .is_err()
        );
        tx.commit()?;
        Ok(())
    }

    #[test]
    fn expired_invalid_or_preexisting_identities_do_not_create_reservations() -> Result<()> {
        let mut conn = database()?;
        let mut request = delivery();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        assert!(reserve_identity(&tx, "account/project", "repo", &request, 20_000).is_err());
        request.prompt_digest = "d".repeat(64);
        assert!(reserve_identity(&tx, "account/project", "repo", &request, 10_000).is_err());
        request = delivery();
        tx.execute(
            "INSERT INTO ideas(id,seq) VALUES ('idea-0020-nf312d0eda729469fa50ea9d22fb8385c',20)",
            [],
        )?;
        assert!(reserve_identity(&tx, "account/project", "repo", &request, 10_000).is_err());
        assert_eq!(
            tx.query_row("SELECT COUNT(*) FROM phone_workflow_intake_v1", [], |r| r
                .get::<_, i64>(
                0
            ))?,
            0
        );
        tx.commit()?;
        Ok(())
    }
}
