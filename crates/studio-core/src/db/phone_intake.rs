use super::*;
use crate::phone_assets::digest;
use anyhow::ensure;
use uuid::Uuid;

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

impl Db {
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
            "CREATE TABLE ideas(id TEXT PRIMARY KEY,seq INTEGER NOT NULL);
             CREATE TABLE workflow_intake_v2(birth TEXT PRIMARY KEY);
             INSERT INTO ideas VALUES('idea-0004-existing',4);",
        )?;
        conn.execute_batch(include_str!("phone_intake.sql"))?;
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
    fn expired_invalid_or_preexisting_identities_do_not_create_reservations() -> Result<()> {
        let mut conn = database()?;
        let mut request = delivery();
        let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        assert!(reserve_identity(&tx, "account/project", "repo", &request, 20_000).is_err());
        request.prompt_digest = "d".repeat(64);
        assert!(reserve_identity(&tx, "account/project", "repo", &request, 10_000).is_err());
        request = delivery();
        tx.execute(
            "INSERT INTO ideas VALUES ('idea-0020-nf312d0eda729469fa50ea9d22fb8385c',20)",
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
