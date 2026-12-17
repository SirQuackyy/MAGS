#[test]
fn physical_copy_only_probes_and_cannot_clear_a_winning_claim() -> Result<()> {
    let (_dir, db, idea) = fixture()?;
    let prepared = prepare(&db, &idea, "a")?;
    let file = db.path().with_file_name("prior.db");
    db.with(|c| c.execute("VACUUM INTO ?1", [file.to_str().unwrap()]))?;
    let copy = Db::open(&file)?;
    let reopened = Db::open(db.path())?;
    let fence = copy
        .orphaned_durable_preparations(ACCOUNT, 1)?
        .pop()
        .unwrap();
    assert_eq!(settlement(&fence).outcome, "fence");
    assert_eq!(
        settlement(&fence).result,
        digest((
            "dispatch-result-v2",
            &prepared.id,
            "unstarted",
            "",
            Option::<&str>::None
        ))?
    );
    assert!(
        db.clone()
            .orphaned_durable_preparations(ACCOUNT, 1)?
            .is_empty()
    );
    assert!(!db.acknowledge_durable_fence(&fence, ACCOUNT)?);
    assert_eq!(
        reopened.orphaned_durable_preparations(ACCOUNT, 1)?,
        [fence.clone()]
    );
    assert!(reserve(&db, &prepared, true)?);
    assert!(!reopened.acknowledge_durable_fence(&fence, ACCOUNT)?);
    assert!(
        reopened
            .orphaned_durable_preparations(ACCOUNT, 1)?
            .is_empty()
    );
    // The copy cannot know who won remotely. Without an exact service
    // negative it can only probe, never enqueue an unstarted settlement.
    assert_eq!(
        copy.pending_durable_preparations(ACCOUNT, 1)?,
        [prepared.clone()]
    );
    assert!(copy.pending_durable_settlements(ACCOUNT, 1)?.is_empty());
    assert!(!copy.queue_durable_unstarted(&prepared, ACCOUNT)?);
    assert!(!copy.acknowledge_durable_settlement(&fence, ACCOUNT)?);
    assert!(!copy.acknowledge_durable_denial(&fence, ACCOUNT)?);
    assert!(prepare(&copy, &idea, "a").is_err());
    assert!(!reserve(&copy, &prepared, true)?);
    assert!(copy.has_pending_durable_dispatch()?);
    Ok(())
}

#[test]
fn only_exact_negative_can_advance_and_probes_never_persist() -> Result<()> {
    let (_dir, db, idea) = fixture()?;
    assert!(db.durable_denial_check(&idea, "a", ACCOUNT, 0)?.is_none());
    let i = prepare(&db, &idea, "a")?;
    drop(db);
    let db = Db::open(&_dir.path().join("fixture.db"))?;
    let request = db.orphaned_durable_preparations(ACCOUNT, 1)?.pop().unwrap();
    assert!(
        db.durable_denial_check(&idea, "a", ACCOUNT, i.attempt)?
            .is_none()
    );
    assert!(db.orphaned_durable_preparations("wrong", 1).is_err());
    assert!(!db.acknowledge_durable_fence(&request, "wrong")?);
    assert!(!db.acknowledge_durable_fence(&i, ACCOUNT)?);
    for field in 0..8 {
        let mut forged = request.clone();
        let ext = forged.durable.as_mut().unwrap();
        match field {
            0 => forged.id = Uuid::new_v4().to_string(),
            1 => forged.attempt += 1,
            2 => forged.version = "f".repeat(64),
            3 => forged.stamp = "f".repeat(64),
            4 => ext.origin = "f".repeat(64),
            5 => ext.previous = Uuid::new_v4().to_string(),
            6 => ext.settlement.as_mut().unwrap().outcome = "unstarted".into(),
            _ => ext.settlement.as_mut().unwrap().result = "f".repeat(64),
        }
        assert!(!db.acknowledge_durable_fence(&forged, ACCOUNT)?);
    }
    db.with(|c| {
        c.execute_batch(
            "CREATE TRIGGER failed_fence BEFORE UPDATE OF phase ON dispatch_journal_v2
        WHEN NEW.phase='denied' BEGIN SELECT RAISE(ABORT,'no receipt'); END;",
        )
    })?;
    assert!(db.acknowledge_durable_fence(&request, ACCOUNT).is_err());
    db.with(|c| c.execute_batch("DROP TRIGGER failed_fence;"))?;
    assert_eq!(db.pending_durable_preparations(ACCOUNT, 1)?, [i.clone()]);
    assert!(db.acknowledge_durable_fence(&request, ACCOUNT)?);
    assert!(!db.acknowledge_durable_fence(&request, ACCOUNT)?);
    assert!(!db.has_pending_durable_dispatch()?);
    let changes = db.conn.lock().total_changes();
    let probe = db
        .durable_denial_check(&idea, "a", ACCOUNT, i.attempt)?
        .unwrap();
    let mut expected = request.clone();
    expected
        .durable
        .as_mut()
        .unwrap()
        .settlement
        .as_mut()
        .unwrap()
        .outcome = "check".into();
    assert_eq!(probe, expected);
    assert_eq!(db.conn.lock().total_changes(), changes);
    assert!(
        db.durable_denial_check(&idea, "a", "wrong", i.attempt)
            .is_err()
    );
    assert!(
        db.durable_denial_check(&idea, "a", ACCOUNT, i.attempt + 1)
            .is_err()
    );
    let entry = by_id(&db.conn.lock(), &i.id)?;
    assert_eq!(entry.phase, "denied");
    assert_eq!(settlement(&entry.intent).outcome, "unstarted");
    assert_eq!(
        settlement(&entry.intent).result,
        settlement(&request).result
    );
    assert!(!db.acknowledge_durable_denial(&probe, ACCOUNT)?);
    assert!(!db.acknowledge_durable_fence(&probe, ACCOUNT)?);
    let next = prepare(&db, &idea, "a")?;
    assert_eq!(next.durable.as_ref().unwrap().previous, "");
    assert_eq!(next.attempt, i.attempt);
    assert!(
        db.durable_denial_check(&idea, "a", ACCOUNT, i.attempt)?
            .is_none()
    );
    assert!(!db.acknowledge_durable_fence(&request, ACCOUNT)?);
    Ok(())
}

#[test]
fn orphan_rotation_excludes_live_before_limit_and_advances_past_damage() -> Result<()> {
    let (_dir, db, idea) = fixture()?;
    let mut third = db.tasks(&idea)?[0].0.clone();
    third.id = "c".into();
    db.upsert_tasks(&idea, &[third])?;
    let live = prepare(&db, &idea, "a")?;
    let old = Db::open(db.path())?;
    let b = prepare(&old, &idea, "b")?;
    let c = prepare(&old, &idea, "c")?;
    let rotation = || {
        db.with(|conn| {
            conn.query_row(
                "SELECT rotation FROM dispatch_journal_v2 WHERE nonce=?1",
                [&live.id],
                |r| r.get::<_, i64>(0),
            )
        })
    };
    let initial = rotation()?;
    assert!(db.orphaned_durable_preparations(ACCOUNT, 0)?.is_empty());
    for task in ["b", "c", "b", "c"] {
        let page = db.orphaned_durable_preparations(ACCOUNT, 1)?;
        assert_eq!(page.len(), 1);
        assert_eq!(page[0].task, task);
    }
    assert_eq!(rotation()?, initial);
    db.with(|conn| {
        conn.execute(
            "UPDATE dispatch_journal_v2 SET checksum='damaged' WHERE nonce=?1",
            [&b.id],
        )
    })?;
    assert!(db.orphaned_durable_preparations(ACCOUNT, 1).is_err());
    assert_eq!(db.orphaned_durable_preparations(ACCOUNT, 1)?[0].id, c.id);
    assert_eq!(rotation()?, initial);
    Ok(())
}

#[test]
fn stale_fence_loses_to_pending_and_preserves_acknowledged_predecessor() -> Result<()> {
    let (_dir, db, idea) = fixture()?;
    let i = prepare(&db, &idea, "a")?;
    let other = Db::open(db.path())?;
    let stale = other
        .orphaned_durable_preparations(ACCOUNT, 1)?
        .pop()
        .unwrap();
    assert!(db.queue_durable_unstarted(&i, ACCOUNT)?);
    assert!(!other.acknowledge_durable_fence(&stale, ACCOUNT)?);
    assert!(other.orphaned_durable_preparations(ACCOUNT, 1)?.is_empty());
    let ack = other
        .pending_durable_settlements(ACCOUNT, 1)?
        .pop()
        .unwrap();
    assert_eq!(settlement(&stale).result, settlement(&ack).result);
    assert!(other.acknowledge_durable_settlement(&ack, ACCOUNT)?);
    assert!(
        other
            .durable_denial_check(&idea, "a", ACCOUNT, i.attempt)?
            .is_none()
    );
    let second = prepare(&db, &idea, "a")?;
    assert!(!other.acknowledge_durable_fence(&stale, ACCOUNT)?);
    let fence = other
        .orphaned_durable_preparations(ACCOUNT, 1)?
        .pop()
        .unwrap();
    assert_eq!(fence.id, second.id);
    assert!(other.acknowledge_durable_fence(&fence, ACCOUNT)?);
    let check = other
        .durable_denial_check(&idea, "a", ACCOUNT, i.attempt)?
        .unwrap();
    assert_eq!(check.durable.as_ref().unwrap().previous, i.id);
    let next = prepare(&other, &idea, "a")?;
    assert_eq!(next.durable.as_ref().unwrap().previous, i.id);
    Ok(())
}

#[test]
fn evidence_of_a_local_start_or_changed_origin_blocks_an_orphan_ack() -> Result<()> {
    for damage in ["used", "permit", "origin"] {
        let (_dir, db, idea) = fixture()?;
        let i = prepare(&db, &idea, "a")?;
        let other = Db::open(db.path())?;
        let fence = other
            .orphaned_durable_preparations(ACCOUNT, 1)?
            .pop()
            .unwrap();
        match damage {
            "used" => db.meta_set(&format!("dispatch-used-v1:{}", i.id), "used")?,
            "permit" => {
                db.with(|c| c.execute("INSERT INTO dispatch_permit_v2 VALUES(1,?1)", [&i.id]))?;
            }
            _ => {
                db.with(|c| {
                    c.execute(
                        "UPDATE ideas SET created_ms=created_ms+1 WHERE id=?1",
                        [&idea],
                    )
                })?;
            }
        }
        assert!(other.orphaned_durable_preparations(ACCOUNT, 1).is_err());
        assert!(!matches!(
            other.acknowledge_durable_fence(&fence, ACCOUNT),
            Ok(true)
        ));
        let e = by_id(&db.conn.lock(), &i.id)?;
        assert_eq!(e.phase, "prepared");
        assert_eq!(e.intent, i);
    }
    Ok(())
}

#[test]
fn denial_check_refuses_changed_attempt_ancestry_and_resealed_invalid_digest() -> Result<()> {
    for damage in ["attempt", "origin", "parent", "digest", "binding"] {
        let (_dir, db, idea) = fixture()?;
        let parent = prepare(&db, &idea, "a")?;
        assert!(db.queue_durable_unstarted(&parent, ACCOUNT)?);
        let a = db.pending_durable_settlements(ACCOUNT, 1)?.pop().unwrap();
        assert!(db.acknowledge_durable_settlement(&a, ACCOUNT)?);
        let i = prepare(&db, &idea, "a")?;
        assert!(db.queue_durable_unstarted(&i, ACCOUNT)?);
        let neg = db.pending_durable_settlements(ACCOUNT, 1)?.pop().unwrap();
        assert!(db.acknowledge_durable_denial(&neg, ACCOUNT)?);
        let probe = db
            .durable_denial_check(&idea, "a", ACCOUNT, i.attempt)?
            .unwrap();
        assert_eq!(settlement(&probe).outcome, "check");
        assert_eq!(settlement(&probe).result, settlement(&neg).result);
        match damage {
            "attempt" => {
                db.bump_retry(&idea, "a")?;
            }
            "origin" => {
                db.with(|c| {
                    c.execute(
                        "UPDATE ideas SET created_ms=created_ms+1 WHERE id=?1",
                        [&idea],
                    )
                })?;
            }
            "parent" => {
                db.with(|c| {
                    c.execute(
                        "DELETE FROM dispatch_journal_v2 WHERE nonce=?1",
                        [&parent.id],
                    )
                })?;
            }
            "binding" => db.meta_set(MARKER, "wrong")?,
            _ => {
                let mut entry = by_id(&db.conn.lock(), &i.id)?;
                entry
                    .intent
                    .durable
                    .as_mut()
                    .unwrap()
                    .settlement
                    .as_mut()
                    .unwrap()
                    .result = "e".repeat(64);
                let raw = serde_json::to_string(&entry.intent)?;
                let checksum = digest((
                    "dispatch-journal-v2",
                    &entry.binding,
                    &entry.instance,
                    &entry.phase,
                    &raw,
                ))?;
                db.with(|c| {
                    c.execute(
                        "UPDATE dispatch_journal_v2 SET payload=?1,checksum=?2 WHERE nonce=?3",
                        params![raw, checksum, i.id],
                    )
                })?;
            }
        }
        assert!(
            db.durable_denial_check(&idea, "a", ACCOUNT, i.attempt)
                .is_err(),
            "{damage}"
        );
    }
    Ok(())
}

#[test]
fn prepare_compares_negative_identity_across_availability_check() -> Result<()> {
    let (_dir, db, idea) = fixture()?;
    let other = Db::open(db.path())?;
    let mut candidate = raw(&db, &idea, "a")?;
    let deny = |expected: Option<&str>| -> Result<DispatchIntent> {
        let mut i = raw(&other, &idea, "a")?;
        other.prepare_durable_dispatch_checked(&mut i, ACCOUNT, expected)?;
        assert!(other.queue_durable_unstarted(&i, ACCOUNT)?);
        let negative = other
            .pending_durable_settlements(ACCOUNT, 1)?
            .pop()
            .unwrap();
        assert!(other.acknowledge_durable_denial(&negative, ACCOUNT)?);
        Ok(i)
    };
    assert!(
        db.durable_denial_check(&idea, "a", ACCOUNT, candidate.attempt)?
            .is_none()
    );
    // The other process recorded a refusal since the original empty read.
    let first = deny(None)?;
    assert!(
        db.prepare_durable_dispatch_checked(&mut candidate, ACCOUNT, None)
            .is_err()
    );
    let check = db
        .durable_denial_check(&idea, "a", ACCOUNT, candidate.attempt)?
        .unwrap();
    assert_eq!(check.id, first.id);
    // While CheckReady is on the wire another refusal becomes the head.
    let second = deny(Some(&first.id))?;
    assert!(
        db.prepare_durable_dispatch_checked(&mut candidate, ACCOUNT, Some(&check.id))
            .is_err()
    );
    assert!(candidate.durable.is_none());
    assert!(!db.has_pending_durable_dispatch()?);
    assert_eq!(
        db.durable_denial_check(&idea, "a", ACCOUNT, candidate.attempt)?
            .unwrap()
            .id,
        second.id
    );
    db.prepare_durable_dispatch_checked(&mut candidate, ACCOUNT, Some(&second.id))?;
    assert_eq!(candidate.durable.as_ref().unwrap().previous, "");
    assert_eq!(db.pending_durable_preparations(ACCOUNT, 1)?, [candidate]);
    Ok(())
}
