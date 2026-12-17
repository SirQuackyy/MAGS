use super::*;

fn seed(db: &Db) {
    db.with(|c| c.execute_batch(r#"
INSERT INTO ideas(id,seq,title,prompt,kind,gate,created_ms,updated_ms)
  VALUES('pier',1,'Pier','Light','Full-Feature','approved',1,1);
INSERT INTO tasks(idea_id,task_id,role,title,detail,deps,consumes,status,attempts,retries,updated_ms) VALUES
 ('pier','base','unity-systems','Switch','','[]','[]','done',1,1,1),
 ('pier','lamp','unity-systems','Lamp','','["base"]','[]','failed',3,2,2),
 ('pier','bell','unity-systems','Bell','','["base"]','[]','failed',2,1,3),
 ('pier','wire','unity-systems','Both','','["bell","lamp"]','[]','cancelled',0,0,4),
 ('pier','qa','qa-telemetry','Test','','["wire"]','[]','cancelled',0,0,5),
 ('pier','side','unity-systems','Unrelated','','[]','[]','cancelled',0,0,6);
"#)).unwrap();
}

fn fixture() -> Db {
    let db = Db::open_in_memory().unwrap();
    seed(&db);
    db
}

fn attempt(db: &Db, proof: &RetryReview) -> Result<usize> {
    db.retry_checked("pier", None, Some(proof))
}

#[test]
fn review_after_restart_retries_exact_closure_once_including_shared_qa() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("review.db");
    let db = Db::open(&path).unwrap();
    seed(&db);
    let old = db.review_retry("pier").unwrap();
    drop(db);
    let db = Db::open(&path).unwrap();
    assert!(attempt(&db, &old).is_err());
    let proof = db.review_retry("pier").unwrap();
    assert_eq!(proof.revision(), old.revision());
    assert_eq!(proof.kept(), 2);
    assert_eq!(
        proof
            .selected()
            .iter()
            .map(|n| n.id.as_str())
            .collect::<Vec<_>>(),
        ["lamp", "bell", "wire", "qa"]
    );
    assert_eq!(proof.blocked(), None);
    assert_eq!(attempt(&db, &proof).unwrap(), 4);
    assert!(attempt(&db, &proof).is_err());
    drop(db);
    let db = Db::open(&path).unwrap();
    let tasks = db.tasks("pier").unwrap();
    assert_eq!(
        tasks.iter().map(|(n, _, _)| n.status).collect::<Vec<_>>(),
        [
            TaskStatus::Done,
            TaskStatus::Pending,
            TaskStatus::Pending,
            TaskStatus::Pending,
            TaskStatus::Pending,
            TaskStatus::Cancelled
        ]
    );
    assert_eq!(tasks[1].0.attempts, 3);
    assert_eq!(
        db.with(|c| c.query_row("SELECT sum(retries) FROM tasks", [], |r| r.get::<_, i64>(0)))
            .unwrap(),
        1
    );
    assert_eq!(
        db.meta_get(&format!("mags-local-retry:{}", proof.revision()))
            .unwrap()
            .as_deref(),
        Some("pier")
    );
}

#[test]
fn identical_project_ids_are_not_interchangeable() {
    let (one, two) = (fixture(), fixture());
    let review = one.review_retry("pier").unwrap();
    assert_eq!(
        review.revision(),
        two.review_retry("pier").unwrap().revision()
    );
    assert!(attempt(&two, &review).is_err());
    assert_eq!(two.tasks("pier").unwrap()[1].0.status, TaskStatus::Failed);
}

#[test]
fn reviewed_retry_checks_task_content_gate_overlapping_cancellations_and_existing_receipts() {
    for sql in [
        "UPDATE tasks SET detail='different' WHERE task_id='base'",
        "UPDATE tasks SET deps='[\"lamp\"]' WHERE task_id='wire'",
        "UPDATE tasks SET retries=3 WHERE task_id='lamp'",
        "UPDATE tasks SET last_turn_id='changed' WHERE task_id='lamp'",
        "UPDATE tasks SET status='running' WHERE task_id='bell'",
        "UPDATE ideas SET gate='rejected'",
        "UPDATE ideas SET blueprint='changed'",
        "INSERT INTO meta VALUES('effect-v1:pier:lamp','{\"state\":\"confirmed\"}')",
        "INSERT INTO meta VALUES('mags-pause:pier','1')",
        "INSERT INTO meta VALUES('mags-pause:pier/qa','1')",
        "INSERT INTO meta VALUES('discarded:pier','1')",
        "INSERT INTO meta VALUES('merge-done:pier','1')",
    ] {
        let db = fixture();
        let review = db.review_retry("pier").unwrap();
        db.with(|c| c.execute_batch(sql)).unwrap();
        assert!(attempt(&db, &review).is_err(), "{sql}");
        assert_eq!(db.tasks("pier").unwrap()[1].0.status, TaskStatus::Failed);
    }
    let db = fixture();
    db.with(|c| {
        c.execute_batch("UPDATE tasks SET deps='[\"lamp\",\"side\"]' WHERE task_id='wire'")
    })
    .unwrap();
    assert!(db
        .review_retry("pier")
        .unwrap()
        .blocked()
        .unwrap()
        .contains("predecessor"));
}

#[test]
fn unconfirmed_or_unreadable_provider_receipts_cannot_be_retried() {
    for value in [
        r#"{"state":"uncertain"}"#,
        "not JSON",
        r#"{"state":"started"}"#,
    ] {
        let db = fixture();
        db.meta_set("effect-v1:pier:lamp", value).unwrap();
        let proof = db.review_retry("pier").unwrap();
        assert!(proof.blocked().unwrap().contains("provider"));
        assert!(attempt(&db, &proof).is_err());
        db.meta_set("effect-v1:pier:lamp", r#"{"state":"confirmed"}"#)
            .unwrap();
        assert!(attempt(&db, &proof).is_err());
        assert_eq!(attempt(&db, &db.review_retry("pier").unwrap()).unwrap(), 4);
    }
}

#[test]
fn durable_duplicate_refused_even_if_old_tasks_are_restored_exactly() {
    let db = fixture();
    let review = db.review_retry("pier").unwrap();
    db.meta_set(&format!("mags-local-retry:{}", review.revision()), "pier")
        .unwrap();
    assert!(attempt(&db, &review).is_err());
    let proof = db.review_retry("pier").unwrap();
    assert!(proof.blocked().unwrap().contains("already"));
}

#[test]
fn rolled_back_receipt_never_leaves_tasks_requeued() {
    let db = fixture();
    let proof = db.review_retry("pier").unwrap();
    db.with(|c| {
        c.execute_batch(
            "CREATE TRIGGER broken BEFORE INSERT ON meta BEGIN SELECT RAISE(ABORT, 'disk'); END;",
        )
    })
    .unwrap();
    assert!(attempt(&db, &proof).is_err());
    assert_eq!(db.tasks("pier").unwrap()[1].0.status, TaskStatus::Failed);
}
