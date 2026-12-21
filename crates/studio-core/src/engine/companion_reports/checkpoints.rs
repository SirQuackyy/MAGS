//! Only the identifiers and counts needed to interpret a past desktop check.
//! Do not serialize CheckpointRow, Review, their errors, or local Git paths.
use super::*;
use crate::checkpoint::review::Review;

const MAX_ROWS: usize = 40;
// A Git review can walk a checkout. Bound work independently of history length.
const MAX_INSPECTIONS: usize = 2;

fn valid_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
}

fn oid(s: &str) -> bool {
    s.len() == 40
        && s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        && s.bytes().any(|b| b != b'0')
}

#[derive(Debug, PartialEq)]
struct Slot {
    id: i64,
    idea: String,
    task: String,
    step: i64,
    snapshot: String,
    unique: bool,
    inspectable: bool,
}

impl Slot {
    fn valid(&self) -> bool {
        self.unique
            && self.step > 0
            && valid_id(&self.idea)
            && valid_id(&self.task)
            && oid(&self.snapshot)
    }

    fn point(&self, review: Option<Review>) -> Value {
        let mut point = json!({"idea":self.idea,"task":self.task,"step":self.step,
            "snapshot":self.snapshot,"state":"unavailable"});
        if let Some(r) = review.filter(|r| {
            r.id == self.id
                && r.idea == self.idea
                && r.task == self.task
                && r.step == self.step
                && r.snapshot == self.snapshot
                && oid(&r.head)
                && oid(&r.parent)
                && !r.reset.is_empty()
                && r.changes.len() <= 512
        }) {
            point["state"] = json!(if r.unconfirmed {
                "unconfirmed"
            } else if r.blocked.is_some() {
                "blocked"
            } else {
                "reviewed"
            });
            point["head"] = json!(r.head);
            point["parent"] = json!(r.parent);
            point["files"] = json!(r.changes.len());
            point["reset"] = json!(r.reset.len());
            point["thread"] = json!(r.reverts_thread);
        }
        point
    }
}

// Legacy databases do not enforce uniqueness of (idea, task, step). Group
// before LIMIT so even an older duplicate outside the page disqualifies a slot.
fn recent(db: &Db) -> Result<Vec<Slot>> {
    db.with(|c| {
        let mut q = c.prepare(
            "SELECT max(p.id), substr(p.idea_id,1,129), substr(p.task_id,1,129), p.step,
                    substr(p.commit_oid,1,41), count(*)=1 AND instr(p.commit_oid,char(0))=0,
                    length(cast(p.state AS blob)) <= 262144
                      AND length(cast(p.label AS blob)) <= 8192
                      AND length(cast(p.ref_name AS blob)) <= 4096
                      AND length(cast(p.worktree AS blob)) <= 4096
                      AND ifnull(length(cast(p.thread_id AS blob)),0) <= 1024
                      AND ifnull(length(cast(p.next_turn_id AS blob)),0) <= 1024
             FROM checkpoints p
             JOIN ideas i ON i.id=p.idea_id
             JOIN tasks t ON (t.idea_id,t.task_id)=(p.idea_id,p.task_id)
             WHERE NOT EXISTS (SELECT 1 FROM meta m WHERE m.key IN
                 ('mags-deleted:'||i.id, 'discarded:'||i.id, 'mags-cancelled:'||i.id))
               AND instr(p.idea_id,char(0))=0 AND instr(p.task_id,char(0))=0
             GROUP BY p.idea_id,p.task_id,p.step ORDER BY max(p.id) DESC LIMIT ?1",
        )?;
        let rows = q.query_map([MAX_ROWS as i64 + 1], |r| {
            Ok(Slot {
                id: r.get(0)?,
                idea: r.get(1)?,
                task: r.get(2)?,
                step: r.get(3)?,
                snapshot: r.get(4)?,
                unique: r.get(5)?,
                inspectable: r.get(6)?,
            })
        })?;
        rows.collect()
    })
}

pub(in crate::engine) fn report(studio: &Studio) -> Result<Value> {
    let slots = recent(&studio.db)?;
    let mut truncated = slots.len() > MAX_ROWS;
    let mut items = Vec::new();
    for slot in slots.iter().take(MAX_ROWS) {
        if !slot.valid() {
            truncated = true;
            continue;
        }
        let review = if items.len() < MAX_INSPECTIONS && slot.inspectable {
            studio
                .db
                .checkpoint(slot.id)
                .ok()
                .flatten()
                .filter(|cp| {
                    cp.idea_id == slot.idea
                        && cp.task_id == slot.task
                        && cp.step == slot.step
                        && cp.commit_oid == slot.snapshot
                })
                .and_then(|cp| studio.checkpoint_observation(&cp))
        } else {
            None
        };
        items.push(slot.point(review));
    }
    // Discard a torn batch if a restore, deletion or new checkpoint raced us.
    anyhow::ensure!(
        slots == recent(&studio.db)?,
        "Checkpoint list changed during observation"
    );
    Ok(json!({"v":1,"truncated":truncated,"items":items}))
}

#[cfg(test)]
mod tests {
    use super::*;
    const IDEA: &str = "idea-0001-beacon";
    const SHA: &str = "1111111111111111111111111111111111111111";
    fn insert(db: &Db, step: i64, sha: &str) {
        db.insert_checkpoint(
            IDEA,
            "light",
            step,
            "private-label",
            Path::new("private/location"),
            "refs/private/notes",
            sha,
            Some("private-thread"),
            Some("private-turn"),
            &json!({"prompt":"private-prompt"}),
        )
        .unwrap();
    }

    #[tokio::test]
    async fn bounded_slots_fail_closed_and_match_the_phone_reader() {
        let root = crate::worktree::tests::init_repo();
        let (tx, _) = crate::events::channel();
        let studio = Studio::open(root.path(), StudioConfig::default(), tx)
            .await
            .unwrap();
        let db = &studio.db;
        assert_eq!(
            db.create_idea("Beacon", "private-idea", "feature", None)
                .unwrap(),
            IDEA
        );
        insert(db, 1, SHA);
        assert_eq!(report(&studio).unwrap()["items"], json!([]));
        db.with(|c| c.execute("INSERT INTO tasks(idea_id,task_id,role,title,detail,deps,consumes,status,updated_ms)
            VALUES(?1,'light','unity-systems','private-title','private-detail','[]','[]','done',0)",[IDEA])).unwrap();
        let fixture: Value = serde_json::from_str(include_str!(
            "../../../../../ios/Tests/Fixtures/agent-checkpoints.json"
        ))
        .unwrap();
        assert_eq!(report(&studio).unwrap(), fixture);
        assert_eq!(
            studio.companion_reports()["project"]["agentCheckpoints"],
            fixture
        );
        let guard = studio.checkout_lock.lock();
        assert_eq!(report(&studio).unwrap(), fixture);
        drop(guard);
        for step in 2..=42 {
            insert(db, step, SHA);
        }
        insert(db, 1, SHA);
        let batch = report(&studio).unwrap();
        assert_eq!(batch["truncated"], true);
        let rows = batch["items"].as_array().unwrap();
        assert_eq!(rows.len(), 39);
        assert_eq!(rows[0]["step"], 42);
        assert!(!rows.iter().any(|r| r["step"] == 1));
        assert!(!batch.to_string().contains("private"));
        insert(db, 0, SHA);
        insert(db, 43, &"0".repeat(40));
        insert(db, 44, &"A".repeat(40));
        insert(db, 45, &format!("{}\0private", SHA));
        assert_eq!(report(&studio).unwrap()["items"][0]["step"], 42);
        for prefix in ["mags-cancelled", "discarded", "mags-deleted"] {
            let k = format!("{prefix}:{IDEA}");
            db.meta_set(&k, "yes").unwrap();
            assert_eq!(report(&studio).unwrap()["items"], json!([]));
            db.with(|c| c.execute("DELETE FROM meta WHERE key=?1", [&k]))
                .unwrap();
        }
    }

    #[test]
    fn ids_are_portable_and_digests_are_full_lowercase_nonzero() {
        assert!(valid_id("a-B_1") && valid_id(&"z".repeat(128)));
        for s in [
            "",
            "a.b",
            "x/y",
            "a b",
            "a\0",
            "a\n",
            "あ",
            &"a".repeat(129),
        ] {
            assert!(!valid_id(s));
        }
        assert!(oid(SHA));
        for s in [
            "",
            &"a".repeat(41),
            &"a".repeat(39),
            &"0".repeat(40),
            &"A".repeat(40),
            &"g".repeat(40),
        ] {
            assert!(!oid(s));
        }
    }
}
