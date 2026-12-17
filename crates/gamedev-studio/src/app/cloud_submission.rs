//! Project-local submission journal for the legacy stdin-only adapter.
//! It returns a job ID after submission but cannot look up a request by
//! idempotency key. Keep an uncertain submission blocked across app restarts.
use super::super::cloud_records::valid_job;
use anyhow::{ensure, Context, Result};
use serde_json::Value;
use sha2::{Digest, Sha256};
use studio_core::db::Db;

const PREFIX: &str = "desktop-submit-v1:";

pub(super) struct Claim {
    key: String,
    token: String,
    prior: Option<String>,
}

pub(super) enum Decision {
    Send(Claim),
    Known(String),
    Uncertain,
}

fn fingerprint(body: &str) -> Result<String> {
    ensure!(body.len() <= 65536, "oversized request");
    let value: Value = serde_json::from_str(body)?;
    let action = value["action"].as_str().context("missing action")?;
    let input = value["input"].as_str().context("missing input")?;
    ensure!(
        super::cloud_payload(action, input).is_some(),
        "invalid request"
    );
    let mut normalized = if action == "studio/codex" {
        Value::String(input.to_owned())
    } else {
        serde_json::from_str(input)?
    };
    normalized.sort_all_objects();
    let encoded = serde_json::to_vec(&(action, normalized))?;
    let digest: String = Sha256::digest(encoded)
        .iter()
        .map(|v| format!("{v:02x}"))
        .collect();
    Ok(format!("{PREFIX}{digest}"))
}

/// Only an explicit, new task may replace a known receipt. The exact prior
/// receipt is compared in SQL so a stale confirmation cannot start a job.
pub(super) fn claim(db: &Db, body: &str, repeat: Option<&str>) -> Result<Decision> {
    let key = fingerprint(body)?;
    let token: String = db.with(|c| {
        c.query_row("SELECT 'pending-' || lower(hex(randomblob(16)))", [], |r| {
            r.get(0)
        })
    })?;
    let changed = if let Some(previous) = repeat {
        ensure!(valid_job(previous), "invalid prior receipt");
        db.with(|c| {
            c.execute(
                "UPDATE meta SET value=?2 WHERE key=?1 AND value=?3",
                [key.as_str(), &token, previous],
            )
        })?
    } else {
        db.with(|c| {
            c.execute(
                "INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO NOTHING",
                [&key, &token],
            )
        })?
    };
    if changed == 1 {
        return Ok(Decision::Send(Claim {
            key,
            token,
            prior: repeat.map(str::to_owned),
        }));
    }
    Ok(match db.meta_get(&key)? {
        Some(job) if valid_job(&job) => Decision::Known(job),
        _ => Decision::Uncertain,
    })
}

impl Claim {
    /// Called only when process creation failed, before stdin could be sent.
    pub(super) fn never_started(self, db: &Db) -> Result<()> {
        let n = if let Some(prior) = self.prior {
            db.with(|c| {
                c.execute(
                    "UPDATE meta SET value=?3 WHERE key=?1 AND value=?2",
                    [&self.key, &self.token, &prior],
                )
            })?
        } else {
            db.with(|c| {
                c.execute(
                    "DELETE FROM meta WHERE key=?1 AND value=?2",
                    [&self.key, &self.token],
                )
            })?
        };
        ensure!(n == 1, "submission changed");
        Ok(())
    }

    pub(super) fn acknowledge(&self, db: &Db, id: &str) -> Result<()> {
        ensure!(valid_job(id), "unexpected job ID");
        let n = db.with(|c| {
            c.execute(
                "UPDATE meta SET value=?3 WHERE key=?1 AND value=?2",
                [self.key.as_str(), &self.token, id],
            )
        })?;
        ensure!(n == 1, "receipt does not match pending submission");
        Ok(())
    }
}

type JournalHash = [u8; 32];

/// One ordered SQL read. Include the full request key and value, even when
/// the UI shows only a short reference or redacts the pending claim entirely.
fn verified_rows(db: &Db) -> Result<(Vec<(String, String)>, JournalHash)> {
    let rows = db.meta_prefixed(PREFIX)?;
    let mut digest = Sha256::new();
    for (key, value) in &rows {
        request_prefix(key)?;
        for field in [key, value] {
            digest.update((field.len() as u64).to_le_bytes());
            digest.update(field.as_bytes());
        }
    }
    Ok((rows, digest.finalize().into()))
}

pub(super) fn checked_counts(db: &Db) -> Result<((usize, usize), JournalHash)> {
    let (rows, digest) = verified_rows(db)?;
    let known = rows.iter().filter(|(_, value)| valid_job(value)).count();
    Ok(((known, rows.len() - known), digest))
}

pub(super) fn counts(db: &Db) -> Result<(usize, usize)> {
    Ok(checked_counts(db)?.0)
}

#[cfg(test)]
mod tests {
    use super::*;
    const JOB: &str = "cloud-12aabbcc-1122-4433-9abc-deadbeef1234";
    const NEXT: &str = "cloud-12aabbcc-1122-4433-9abc-deadbeef5678";
    fn body() -> String {
        super::super::cloud_payload("studio/codex", "private prompt").unwrap()
    }
    fn send(d: Decision) -> Claim {
        if let Decision::Send(t) = d {
            t
        } else {
            panic!("expected one dispatch")
        }
    }

    #[test]
    fn losing_an_ack_survives_restart_and_never_stores_request_text() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("lab.sqlite");
        {
            let db = Db::open(&file).unwrap();
            let in_flight = send(claim(&db, &body(), None).unwrap());
            assert!(in_flight.acknowledge(&db, "cloud-bad").is_err());
            assert!(matches!(
                claim(&db, &body(), Some(JOB)).unwrap(),
                Decision::Uncertain
            ));
        }
        let db = Db::open(&file).unwrap();
        assert!(matches!(
            claim(&db, &body(), None).unwrap(),
            Decision::Uncertain
        ));
        assert_eq!(counts(&db).unwrap(), (0, 1));
        assert!(!format!("{:?}", db.meta_prefixed(PREFIX).unwrap()).contains("private prompt"));
    }

    #[test]
    fn preserves_ack_and_rejects_stale_repeat_or_late_reply() {
        let db = Db::open_in_memory().unwrap();
        let first = send(claim(&db, &body(), None).unwrap());
        first.acknowledge(&db, JOB).unwrap();
        assert!(matches!(claim(&db,&body(),None).unwrap(),Decision::Known(id) if id==JOB));
        let second = send(claim(&db, &body(), Some(JOB)).unwrap());
        assert!(first.acknowledge(&db, NEXT).is_err());
        second.never_started(&db).unwrap();
        let second = send(claim(&db, &body(), Some(JOB)).unwrap());
        second.acknowledge(&db, NEXT).unwrap();
        assert!(matches!(claim(&db,&body(),Some(JOB)).unwrap(),Decision::Known(id) if id==NEXT));
        assert_eq!(counts(&db).unwrap(), (1, 0));
    }

    #[test]
    fn canonical_tool_input_and_concurrent_submit_reserve_once() {
        let db = Db::open_in_memory().unwrap();
        let two = [
            r#"{"a":{"n":3,"x":4},"b":2}"#,
            r#" { "b":2, "a":{"x":4, "n":3} }"#,
        ]
        .map(|s| {
            let db = db.clone();
            let body = super::super::cloud_payload("unity-systems/unity_compile", s).unwrap();
            std::thread::spawn(move || claim(&db, &body, None).unwrap())
        });
        let results = two.map(|h| h.join().unwrap());
        assert_eq!(
            results
                .iter()
                .filter(|d| matches!(d, Decision::Send(_)))
                .count(),
            1
        );
        assert_eq!(
            results
                .iter()
                .filter(|d| matches!(d, Decision::Uncertain))
                .count(),
            1
        );
        let fresh = send(claim(&db, &body(), None).unwrap());
        fresh.never_started(&db).unwrap();
        assert!(matches!(
            claim(&db, &body(), None).unwrap(),
            Decision::Send(_)
        ));
    }
}

/// Project-local journal, intentionally independent of a service's current
/// queue. Never expose the stored pending token or untrusted database text.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Receipt {
    pub prefix: String,
    pub id: Option<String>,
}

fn request_prefix(key: &str) -> Result<&str> {
    let digest = key.strip_prefix(PREFIX).context("unexpected journal key")?;
    ensure!(
        digest.len() == 64
            && digest
                .bytes()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()),
        "invalid journal key"
    );
    Ok(&digest[..12])
}

#[cfg(any(test, debug_assertions))]
pub(super) fn receipts(db: &Db) -> Result<Vec<Receipt>> {
    Ok(checked_receipts(db)?.0)
}

pub(super) fn checked_receipts(db: &Db) -> Result<(Vec<Receipt>, JournalHash)> {
    let (rows, digest) = verified_rows(db)?;
    let mut result = Vec::with_capacity(rows.len());
    for (key, value) in rows {
        result.push(Receipt {
            prefix: request_prefix(&key)?.into(),
            id: valid_job(&value).then_some(value),
        });
    }
    // Pending outcomes come first. Ordering by the stable request fingerprint
    // does not suggest that row order is a reliable chronology of retries.
    result.sort_by(|a, b| {
        a.id.is_some()
            .cmp(&b.id.is_some())
            .then(a.prefix.cmp(&b.prefix))
    });
    Ok((result, digest))
}

#[cfg(test)]
#[test]
fn same_visible_receipts_cannot_hide_a_changed_claim_or_colliding_short_key() {
    let db = Db::open_in_memory().unwrap();
    let a = format!("{PREFIX}{}a", "1".repeat(63));
    let b = format!("{PREFIX}{}b", "1".repeat(63));
    db.meta_set(&a, "pending-a").unwrap();
    let (visible, original) = checked_receipts(&db).unwrap();
    assert_eq!(checked_counts(&db).unwrap(), ((0, 1), original));
    db.meta_set(&a, "pending-b").unwrap();
    let (same, changed) = checked_receipts(&db).unwrap();
    assert_eq!(same, visible);
    assert_ne!(changed, original);
    db.meta_delete(&a).unwrap();
    db.meta_set(&b, "pending-b").unwrap();
    let (still_same, replaced) = checked_receipts(&db).unwrap();
    assert_eq!(still_same, visible);
    assert_ne!(replaced, changed);
    assert_eq!(checked_counts(&db).unwrap(), ((0, 1), replaced));
    db.meta_set(&b, "cloud-12aabbcc-1122-4433-9abc-deadbeef1234").unwrap();
    let (counts, confirmed) = checked_counts(&db).unwrap();
    assert_eq!(counts, (1, 0));
    assert_ne!(confirmed, replaced);
}

#[cfg(test)]
#[test]
fn receipt_view_redacts_pending_tokens_and_refuses_bad_fingerprints() {
    let db = Db::open_in_memory().unwrap();
    let key = |c: char| format!("{PREFIX}{}", c.to_string().repeat(64));
    let job = "cloud-12aabbcc-1122-4433-9abc-deadbeef1234";
    db.meta_set(&key('0'), job).unwrap();
    db.meta_set(&key('f'), "pending-do-not-display").unwrap();
    db.meta_set("another-project-key", "not-a-job").unwrap();
    let rows = receipts(&db).unwrap();
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows[0],
        Receipt {
            prefix: "f".repeat(12),
            id: None
        }
    );
    assert_eq!(rows[1].id.as_deref(), Some(job));
    assert!(!format!("{rows:?}").contains("do-not-display"));
    assert_eq!(counts(&db).unwrap(), (1, 1));
    db.meta_set(&format!("{PREFIX}bad"), job).unwrap();
    assert!(receipts(&db).is_err());
    assert!(counts(&db).is_err());
}
