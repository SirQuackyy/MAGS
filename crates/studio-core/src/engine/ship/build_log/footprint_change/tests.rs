use super::*;

fn start(db: &Db) -> Attempt {
    Attempt::start(db, BuildTarget::Webgl, true, false, false)
}

fn success(a: &mut Attempt, head: char, len: u64, files: usize, marker: char) {
    let source = Source {
        head: head.to_string().repeat(40),
        clean: true,
        checkout: "1".repeat(64),
    };
    a.row.start = Some(source.clone());
    a.row.end = Some(source);
    a.row.errors = Some(0);
    a.row.outcome = Outcome::Succeeded;
    a.row.elapsed_ms = Some(0);
    a.row.path_hash = Some("2".repeat(64));
    a.row.output = Some(Footprint {
        files,
        bytes: len,
        sha256: Some(marker.to_string().repeat(64)),
    });
}

fn read(db: &Db) -> Result<Receipt> {
    Ok(serde_json::from_str(
        &db.meta_get(&key(BuildTarget::Webgl))?.unwrap(),
    )?)
}

#[test]
fn atomic_last_attempt_is_a_single_comparable_baseline() -> Result<()> {
    let db = Db::open_in_memory()?;
    let mut first = start(&db);
    success(&mut first, 'b', 31, 2, 'a');
    assert!(first.persist(&db)?);
    let raw = db.meta_get(&first.row.key())?.unwrap();
    assert!(!raw.contains("previous"));
    let mut next = start(&db);
    assert!(read(&db)?.footprint_change(Evidence::Matched).is_none());
    success(&mut next, 'c', 27, 1, 'b');
    assert!(next.persist(&db)?);
    let current = read(&db)?;
    let change = current.footprint_change(Evidence::Matched).unwrap();
    assert_eq!(change.previous_head, "b".repeat(40));
    assert_eq!(
        (
            change.previous_bytes,
            change.previous_files,
            change.bytes,
            change.files
        ),
        (31, 2, -4, -1)
    );
    assert!(change.manifest_changed);
    for proof in [
        Evidence::Changed,
        Evidence::Pending,
        Evidence::Dirty,
        Evidence::TooLarge,
        Evidence::Missing,
        Evidence::SourceChanged,
        Evidence::ReturnedOnly,
        Evidence::UnverifiedSource,
    ] {
        assert!(current.footprint_change(proof).is_none());
    }
    let mut third = start(&db);
    success(&mut third, 'd', 27, 1, 'c');
    assert!(third.persist(&db)?);
    let row = read(&db)?;
    let change = row.footprint_change(Evidence::Matched).unwrap();
    assert_eq!(change.previous_head, "c".repeat(40));
    assert_eq!(
        (change.bytes, change.files, change.manifest_changed),
        (0, 0, true)
    );
    let raw = db.meta_get(&first.row.key())?.unwrap();
    assert!(raw.len() < 8192 && raw.matches("\"previous\"").count() == 1);
    let mut fourth = start(&db);
    success(&mut fourth, 'd', 27, 1, 'c');
    assert!(fourth.persist(&db)?);
    assert!(
        !read(&db)?
            .footprint_change(Evidence::Matched)
            .unwrap()
            .manifest_changed
    );
    Ok(())
}

#[test]
fn incomparable_or_unsafe_records_cannot_produce_a_delta() -> Result<()> {
    let db = Db::open_in_memory()?;
    let mut a = start(&db);
    success(&mut a, 'b', 31, 2, 'a');
    let original = a.row;
    let sample = Previous::record(&original).unwrap();
    assert!(sample.comparable(&original));
    let reject = |mutate: fn(&mut Receipt)| {
        let mut row = original.clone();
        mutate(&mut row);
        assert!(!sample.comparable(&row));
    };
    reject(|r| r.target = BuildTarget::Ios);
    reject(|r| r.integration = true);
    reject(|r| r.runner = true);
    reject(|r| r.development = false);
    reject(|r| r.started_ms -= 1);
    reject(|r| r.path_hash = Some("d".repeat(64)));
    reject(|r| r.end.as_mut().unwrap().head = "a".repeat(40));
    reject(|r| r.end.as_mut().unwrap().clean = false);
    reject(|r| r.start.as_mut().unwrap().clean = false);
    reject(|r| {
        r.start.as_mut().unwrap().checkout = "f".repeat(64);
        r.end = r.start.clone()
    });
    reject(|r| r.output.as_mut().unwrap().sha256 = None);
    reject(|r| r.output.as_mut().unwrap().bytes = HASH_LIMIT + 1);
    reject(|r| r.output.as_mut().unwrap().files = ENTRY_LIMIT + 1);
    reject(|r| r.output.as_mut().unwrap().bytes = 29);
    reject(|r| r.errors = None);
    reject(|r| r.elapsed_ms = Some(u64::MAX));
    for outcome in [
        Outcome::Pending,
        Outcome::Unknown,
        Outcome::Reported,
        Outcome::Cancelled,
        Outcome::Refused,
        Outcome::Failed,
    ] {
        let mut row = original.clone();
        row.outcome = outcome;
        assert!(Previous::record(&row).is_none());
    }
    Ok(())
}

#[test]
fn no_comparison_across_failed_interrupted_or_replaced_attempts() -> Result<()> {
    let db = Db::open_in_memory()?;
    let mut first = start(&db);
    success(&mut first, 'a', 3, 1, 'c');
    assert!(first.persist(&db)?);
    let mut replaced = start(&db);
    let mut latest = start(&db);
    success(&mut replaced, 'd', 4, 1, 'e');
    success(&mut latest, 'e', 5, 2, 'f');
    assert!(!replaced.persist(&db)?);
    assert!(latest.persist(&db)?);
    assert!(read(&db)?.previous.is_none());
    let mut failed = start(&db);
    failed.complete(None);
    assert!(failed.persist(&db)?);
    assert!(read(&db)?.previous.is_none());
    assert!(start(&db).previous.is_none());
    for invalid in ["not-json".to_owned(), "x".repeat(8192)] {
        db.meta_set(&first.row.key(), &invalid)?;
        let new = start(&db);
        assert!(new.initial.is_some() && new.previous.is_none());
        assert_eq!(read(&db)?.outcome, Outcome::Pending);
    }
    Ok(())
}
