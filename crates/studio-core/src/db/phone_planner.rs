use super::*;

pub struct PhonePlannerReservation {
    pub identity: PhoneWorkflowIdentity,
    pub delivery: PhoneWorkflowDelivery,
    pub claim: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PhonePlannerLaunch {
    ticket: String,
    claim: String,
    scope: String,
    feed: String,
    session: String,
    generation: i64,
    idea: String,
    seq: i64,
    created_ms: i64,
    started: bool,
    expires: Option<i64>,
    state: Option<String>,
}

fn fence_checksum(ticket: &str, sid: &str, policy: &str, claim: &str) -> Result<String> {
    Ok(digest(&serde_json::to_string(&(
        "phone-planner-fence-v2",
        ticket,
        sid,
        policy,
        claim,
    ))?))
}

fn original_session<'a>(
    sid: &'a str,
    delivery: &'a PhoneWorkflowDelivery,
) -> PhoneDesktopSession<'a> {
    PhoneDesktopSession {
        sid,
        feed: &delivery.feed,
        session: &delivery.session,
        generation: delivery.generation,
    }
}

pub(super) fn validate_fence(
    c: &Connection,
    binding: &str,
    delivery: &PhoneWorkflowDelivery,
    identity: &PhoneWorkflowIdentity,
    claim: &str,
) -> Result<Option<String>> {
    // Early builds have no separate fence table. The regular database open
    // path installs it before loading production registrations.
    let (sid, policy, saved, check): (String, String, String, String) = match c
        .query_row(
            "SELECT desktop,policy,claim,checksum FROM phone_workflow_fenced_v2 WHERE ticket=?1",
            [&identity.ticket],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?
    {
        Some(row) => row,
        None => return Ok(None),
    };
    ensure!(
        delivery.policy == policy
            && saved == claim
            && claim
                == planning_digest(
                    binding,
                    &original_session(&sid, delivery),
                    delivery,
                    identity
                )?
            && check == fence_checksum(&identity.ticket, &sid, &policy, claim)?,
        BAD
    );
    Ok(Some(sid))
}

fn reserve_fenced(
    tx: &Connection,
    binding: &str,
    repository: &str,
    desktop: &PhoneDesktopSession<'_>,
    delivery: &PhoneWorkflowDelivery,
    clock: i64,
) -> Result<(PhoneWorkflowIdentity, String)> {
    ensure!(
        desktop.feed == delivery.feed
            && desktop.session == delivery.session
            && desktop.generation == delivery.generation,
        BAD
    );
    let identity = reserve_identity(tx, binding, repository, delivery, clock)?;
    let claim = planning_digest(binding, desktop, delivery, &identity)?;
    if let Some(sid) = validate_fence(tx, binding, delivery, &identity, &claim)? {
        ensure!(sid == desktop.sid, BAD);
    } else {
        ensure!(
            !tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM phone_workflow_planning_v1 WHERE ticket=?1)",
                [&identity.ticket],
                |r| r.get::<_, bool>(0),
            )?,
            BAD
        );
        tx.execute(
            "INSERT INTO phone_workflow_fenced_v2 VALUES (?1,?2,?3,?4,?5)",
            params![
                identity.ticket,
                desktop.sid,
                delivery.policy,
                claim,
                fence_checksum(&identity.ticket, desktop.sid, &delivery.policy, &claim)?
            ],
        )?;
    }
    Ok((identity, claim))
}

fn consume_launch(
    tx: &Connection,
    binding: &str,
    repository: &str,
    desktop: &PhoneDesktopSession<'_>,
    saved: &PhonePlannerReservation,
    reply: &PhonePlannerLaunch,
    clock: i64,
) -> Result<PhonePlanningDecision> {
    let delivery = &saved.delivery;
    // reserve_identity can only read here: a launch must bind the durable
    // reservation saved before requesting any service authority.
    ensure!(
        valid_number(clock)
            && tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM phone_workflow_fenced_v2 WHERE ticket=?1)",
                [&delivery.id],
                |r| r.get::<_, bool>(0),
            )?,
        BAD
    );
    let identity = reserve_identity(tx, binding, repository, delivery, clock)?;
    let sid = validate_fence(tx, binding, delivery, &identity, &saved.claim)?.context(BAD)?;
    ensure!(
        uuid(desktop.session).is_ok()
            && sid == desktop.sid
            && identity == saved.identity
            && desktop.feed == delivery.feed
            && valid_number(desktop.generation)
            && desktop.generation >= delivery.generation
            && (desktop.generation != delivery.generation || desktop.session == delivery.session)
            && reply.ticket == identity.ticket
            && reply.claim == saved.claim
            && reply.idea == identity.idea
            && reply.seq == identity.seq
            && reply.created_ms == identity.created_ms
            && reply.scope == delivery.scope
            && reply.feed == desktop.feed
            && reply.session == desktop.session
            && reply.generation == desktop.generation,
        BAD
    );
    let expires = match (reply.started, reply.expires, reply.state.as_deref()) {
        (true, Some(expires), None) if valid_number(expires) => expires,
        (false, None, Some("reconcile")) => 0,
        _ => anyhow::bail!(BAD),
    };
    record_planning_grant(tx, identity, &saved.claim, expires, clock, None)
}

impl Db {
    pub(crate) fn reserve_fenced_phone_workflow(
        &self,
        binding: &str,
        desktop: &PhoneDesktopSession<'_>,
        delivery: &PhoneWorkflowDelivery,
    ) -> Result<(PhoneWorkflowIdentity, String)> {
        let mut conn = self.conn.lock();
        durable::sync_writes(&conn)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let policy = registration::phone_intake_policy(&tx, binding)?;
        ensure!(
            policy.policy == delivery.policy && policy.scope == delivery.scope,
            BAD
        );
        let saved = reserve_fenced(&tx, binding, &policy.binding, desktop, delivery, now_ms())?;
        tx.commit()?;
        Ok(saved)
    }

    pub(crate) fn pending_phone_launches(
        &self,
        binding: &str,
        desktop: &PhoneDesktopSession<'_>,
        scope: &str,
    ) -> Result<Vec<PhonePlannerReservation>> {
        let c = self.conn.lock();
        let policy = registration::phone_intake_policy(&c, binding)?;
        ensure!(policy.scope == scope, BAD);
        read_pending(
            &c,
            binding,
            &policy.binding,
            &policy.policy,
            desktop,
            scope,
            now_ms(),
        )
    }

    pub(crate) fn consume_fenced_phone_launch(
        &self,
        binding: &str,
        desktop: &PhoneDesktopSession<'_>,
        saved: &PhonePlannerReservation,
        reply: &PhonePlannerLaunch,
        title: &str,
        kind: &str,
    ) -> Result<PhonePlanningDecision> {
        let mut conn = self.conn.lock();
        durable::sync_writes(&conn)?;
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let policy = registration::phone_intake_policy(&tx, binding)?;
        ensure!(
            policy.policy == saved.delivery.policy && policy.scope == saved.delivery.scope,
            BAD
        );
        let clock = now_ms();
        let decision = consume_launch(&tx, binding, &policy.binding, desktop, saved, reply, clock)?;
        if let PhonePlanningDecision::Start(identity) = &decision {
            registration::link_phone_draft(
                &tx,
                identity,
                binding,
                policy,
                &saved.delivery.prompt,
                kind,
            )?;
            save_phone_draft(&tx, identity, title, &saved.delivery.prompt, kind, clock)?;
        }
        tx.commit()?;
        Ok(decision)
    }
}

fn read_pending(
    c: &Connection,
    binding: &str,
    repository: &str,
    policy: &str,
    desktop: &PhoneDesktopSession<'_>,
    scope: &str,
    clock: i64,
) -> Result<Vec<PhonePlannerReservation>> {
    let mut stmt = c.prepare(
        "SELECT i.delivery,f.claim FROM phone_workflow_fenced_v2 f
         JOIN phone_workflow_intake_v1 i ON i.ticket=f.ticket
         LEFT JOIN phone_workflow_planning_v1 p ON p.ticket=f.ticket
         WHERE f.desktop=?1 AND f.policy=?2 AND i.binding=?3 AND i.repository=?4 AND p.ticket IS NULL
         ORDER BY i.seq LIMIT 256",
    )?;
    let rows = stmt.query_map(params![desktop.sid, policy, binding, repository], |r| {
        Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
    })?;
    let mut pending = Vec::new();
    for row in rows {
        let (raw, claim) = row?;
        let delivery: PhoneWorkflowDelivery = serde_json::from_str(&raw)?;
        if delivery.feed != desktop.feed || delivery.scope != scope {
            continue;
        }
        let identity = reserve_identity(c, binding, repository, &delivery, clock)?;
        ensure!(
            validate_fence(c, binding, &delivery, &identity, &claim)?.as_deref()
                == Some(desktop.sid),
            BAD
        );
        pending.push(PhonePlannerReservation {
            identity,
            delivery,
            claim,
        });
    }
    Ok(pending)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resumed_desktop_consumes_the_cloud_launch_once() -> Result<()> {
        let Some(path) = std::env::var_os("MAGS_TEST_PHONE_LAUNCH_WIRE") else {
            return Ok(());
        };
        #[derive(Deserialize)]
        struct Fixture {
            account: String,
            project: String,
            sid: String,
            delivery: PhoneWorkflowDelivery,
            first: PhonePlannerLaunch,
            replay: PhonePlannerLaunch,
        }
        let wire: Fixture = serde_json::from_slice(&std::fs::read(path)?)?;
        let binding = format!("{}/{}", wire.account, wire.project);
        let delivery = &wire.delivery;
        let original = original_session(&wire.sid, delivery);
        let reopened = PhoneDesktopSession {
            sid: &wire.sid,
            feed: &wire.first.feed,
            session: &wire.first.session,
            generation: wire.first.generation,
        };
        assert_ne!(original.session, reopened.session);
        let granted = (wire.first.expires.context(BAD)? - 8) * 1000;
        assert!(granted / 1000 > delivery.deliver_by);
        for lost in [false, true] {
            let mut db = Connection::open_in_memory()?;
            db.execute_batch("CREATE TABLE ideas(id TEXT PRIMARY KEY,seq INTEGER NOT NULL,title TEXT,prompt TEXT,
                               kind TEXT,gate TEXT,created_ms INTEGER,updated_ms INTEGER);
                               CREATE TABLE workflow_intake_v2(birth TEXT PRIMARY KEY);
                               INSERT INTO ideas(id,seq) VALUES('existing',4);")?;
            db.execute_batch(include_str!("phone_intake.sql"))?;
            db.execute_batch(include_str!("phone_planner.sql"))?;
            let tx = db.transaction()?;
            let (identity, claim) = reserve_fenced(
                &tx,
                &binding,
                "repo",
                &original,
                delivery,
                wire.first.created_ms,
            )?;
            assert_eq!(identity.idea, wire.first.idea);
            assert_eq!(claim, wire.first.claim);
            tx.commit()?;
            db.execute_batch(include_str!("phone_planner.sql"))?;
            let mut pending = read_pending(
                &db,
                &binding,
                "repo",
                &delivery.policy,
                &reopened,
                &delivery.scope,
                granted,
            )?;
            assert_eq!(pending.len(), 1);
            let saved = pending.remove(0);
            let tx = db.transaction()?;
            assert!(
                consume_launch(
                    &tx,
                    &binding,
                    "repo",
                    &original,
                    &saved,
                    &wire.first,
                    granted
                )
                .is_err()
            );
            let decision = consume_launch(
                &tx,
                &binding,
                "repo",
                &reopened,
                &saved,
                if lost { &wire.replay } else { &wire.first },
                granted,
            )?;
            if lost {
                assert_eq!(decision, PhonePlanningDecision::Reconcile);
            } else {
                let PhonePlanningDecision::Start(draft) = decision else {
                    anyhow::bail!(BAD);
                };
                save_phone_draft(
                    &tx,
                    &draft,
                    "Resume",
                    &delivery.prompt,
                    "Full-Feature",
                    granted,
                )?;
                assert_eq!(
                    registration_evidence(
                        &tx,
                        &draft.idea,
                        &binding,
                        "repo",
                        &delivery.policy,
                        &delivery.scope
                    )?
                    .ticket,
                    delivery.id
                );
            }
            tx.commit()?;
            assert!(
                read_pending(
                    &db,
                    &binding,
                    "repo",
                    &delivery.policy,
                    &reopened,
                    &delivery.scope,
                    granted
                )?
                .is_empty()
            );
            let tx = db.transaction()?;
            assert_eq!(
                consume_launch(
                    &tx,
                    &binding,
                    "repo",
                    &reopened,
                    &saved,
                    &wire.first,
                    granted
                )?,
                PhonePlanningDecision::Reconcile
            );
            assert_eq!(
                tx.query_row("SELECT COUNT(*) FROM ideas", [], |row| row
                    .get::<_, i64>(0))?,
                if lost { 1 } else { 2 }
            );
            tx.commit()?;
        }
        Ok(())
    }
}
