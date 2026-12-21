//! Local-only failure injection. Each case owns a fresh project and role checkout.
use super::tests::{fixture, DEST, STAGED, TEXTURE};
use super::*;
use crate::review::{self, ImportFailure, ImportReceipt, Recovery, ReviewDecision};
use crate::worktree::git;
use std::fs;

fn journal(wt: &Path) -> std::path::PathBuf {
    git2::Repository::open(wt)
        .unwrap()
        .path()
        .join("mags-review-import")
}

#[test]
fn competing_phone_tickets_publish_one_import_and_one_receipt() -> Result<()> {
    let (dir, wt, db, id, hash) = fixture();
    let before = git(&wt, &["rev-parse", "HEAD"])?;
    let base = git(dir.path(), &["rev-parse", "HEAD"])?;
    let barrier = std::sync::Barrier::new(2);
    let decide = |ticket: &str| {
        barrier.wait();
        db.phone_asset_decision(dir.path(), id, &hash, ticket, &ReviewDecision::Accept)
    };
    let (a, b) = std::thread::scope(|scope| {
        let a = scope.spawn(|| decide("ticket-a"));
        let b = scope.spawn(|| decide("ticket-b"));
        (a.join().unwrap(), b.join().unwrap())
    });
    let (a, b) = (a?, b?);
    assert_ne!(a.is_some(), b.is_some());
    let item = a.or(b).unwrap();
    let receipt = ImportReceipt::read(&db, &item)?.unwrap();
    assert_eq!((receipt.files, receipt.replaced), (2, 0));
    assert_eq!(receipt.parent, before.trim());
    assert_eq!(receipt.commit, git(&wt, &["rev-parse", "HEAD"])?.trim());
    assert_eq!(base, git(dir.path(), &["rev-parse", "HEAD"])?);
    for ticket in ["ticket-a", "ticket-b"] {
        assert!(db
            .phone_asset_decision(dir.path(), id, &hash, ticket, &ReviewDecision::Accept)?
            .is_none());
    }
    let mut states = [
        db.meta_get("ticket-a")?.unwrap(),
        db.meta_get("ticket-b")?.unwrap(),
    ];
    states.sort();
    assert_eq!(states, ["stale", "started"]);
    assert!(!journal(&wt).exists() && !wt.join(STAGED).exists() && !wt.join(TEXTURE).exists());
    Ok(())
}

#[test]
fn lost_phone_receipt_preserves_sources_and_recovers_without_reimport() -> Result<()> {
    let (dir, wt, db, id, hash) = fixture();
    let before = git(&wt, &["rev-parse", "HEAD"])?;
    db.with(|c| {
        c.execute_batch(
            "CREATE TRIGGER interrupt_receipt BEFORE INSERT ON meta
        WHEN NEW.key LIKE 'review-import-v1:%' BEGIN SELECT RAISE(ABORT, 'lab interruption'); END;",
        )
    })?;
    let accept = |ticket: &str| {
        db.phone_asset_decision(dir.path(), id, &hash, ticket, &ReviewDecision::Accept)
    };
    let error = accept("original").err().unwrap();
    assert!(matches!(
        error.downcast_ref::<ImportFailure>(),
        Some(ImportFailure::Inspect)
    ));
    let commit = git(&wt, &["rev-parse", "HEAD"])?;
    assert_ne!(commit, before);
    assert_eq!(db.meta_get("original")?.as_deref(), Some("uncertain"));
    assert!(journal(&wt).join("commit.json").is_file());
    assert_eq!(fs::read(wt.join(STAGED))?, b"model");
    assert_eq!(fs::read(wt.join(TEXTURE))?, b"texture");
    let row = db.review_item(id)?.unwrap();
    assert_eq!(row.status, ReviewStatus::Pending);
    assert!(db.meta_get(&ImportReceipt::key(id))?.is_none());
    assert!(offer(dir.path(), &row).is_err());
    // Even if a desktop action passed its preflight before the phone
    // claimed the writer, the pending row must remain recoverable.
    let resubmit = || {
        db.insert_review_item(
            &row.idea_id,
            row.asset_id.as_deref(),
            row.kind,
            row.role,
            &wt,
            STAGED,
            &serde_json::json!({}),
            true,
            "",
            &[],
            &row.sha256,
        )
    };
    assert!(resubmit().is_err());
    assert!(db
        .decide_review(id, ReviewStatus::Rejected, Some("stale"), None)
        .is_err());
    assert!(db
        .decide_review(id, ReviewStatus::SentBack, Some("stale"), None)
        .is_err());
    db.with(|c| c.execute_batch("DROP TRIGGER interrupt_receipt"))?;
    db.meta_set("unrelated", "uncertain")?;
    let hidden = journal(&wt).with_file_name("parked-by-fixture");
    fs::rename(journal(&wt), &hidden)?;
    assert!(
        review::accept(&db, id).is_err(),
        "a missing journal must not permit a second import"
    );
    assert!(resubmit().is_err());
    assert!(db
        .decide_review(id, ReviewStatus::Rejected, Some("stale"), None)
        .is_err());
    assert_eq!(git(&wt, &["rev-parse", "HEAD"])?, commit);
    fs::rename(hidden, journal(&wt))?;
    assert!(accept("original")?.is_none());
    assert!(accept("another")?.is_none());
    assert_eq!(db.meta_get("another")?.as_deref(), Some("stale"));
    let Some(Recovery::Confirm(receipt)) = review::import_plan(&row)?.recovery else {
        anyhow::bail!("Expected a recoverable import");
    };
    let mut wrong = receipt.clone();
    wrong.recorded_ms += 1;
    let marker = journal(&wt).join("commit.json");
    fs::write(&marker, serde_json::to_vec(&wrong)?)?;
    assert!(review::recover_receipt(&db, id, &wrong).is_err());
    assert_eq!(db.meta_get("original")?.as_deref(), Some("uncertain"));
    assert_eq!(db.review_item(id)?.unwrap().status, ReviewStatus::Pending);
    fs::write(marker, serde_json::to_vec(&receipt)?)?;
    let recovered = review::recover_receipt(&db, id, &receipt)?;
    assert_eq!(db.meta_get("original")?.as_deref(), Some("started"));
    assert_eq!(db.meta_get("another")?.as_deref(), Some("stale"));
    assert_eq!(db.meta_get("unrelated")?.as_deref(), Some("uncertain"));
    assert!(accept("original")?.is_none());
    assert!(accept("after")?.is_none());
    assert!(review::recover_receipt(&db, id, &receipt).is_err());
    assert_eq!(ImportReceipt::read(&db, &recovered)?, Some(receipt));
    assert_eq!(git(&wt, &["rev-parse", "HEAD"])?, commit);
    assert!(!journal(&wt).exists() && !wt.join(STAGED).exists() && !wt.join(TEXTURE).exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn rewritten_primary_and_sidecar_are_rejected_before_git_commit() -> Result<()> {
    for name in ["Basket.glb", "Basket_Base.png"] {
        let (dir, wt, db, id, hash) = fixture();
        let before = git(&wt, &["rev-parse", "HEAD"])?;
        fs::write(
            wt.join(".gitattributes"),
            format!("{name} filter=fixture\n"),
        )?;
        git(&wt, &["config", "filter.fixture.clean", "tr a-z A-Z"])?;
        let e = db
            .phone_asset_decision(dir.path(), id, &hash, "converted", &ReviewDecision::Accept)
            .err()
            .unwrap();
        assert!(matches!(
            e.downcast_ref::<ImportFailure>(),
            Some(ImportFailure::Restored)
        ));
        assert_eq!(git(&wt, &["rev-parse", "HEAD"])?, before);
        assert_eq!(db.review_item(id)?.unwrap().status, ReviewStatus::Pending);
        assert!(db.meta_get(&ImportReceipt::key(id))?.is_none());
        assert!(wt.join(STAGED).exists() && wt.join(TEXTURE).exists());
        assert!(!journal(&wt).exists() && !wt.join(DEST).exists());
        assert_eq!(db.meta_get("converted")?.as_deref(), Some("failed"));
        fs::remove_file(wt.join(".gitattributes"))?;
        assert!(db
            .phone_asset_decision(dir.path(), id, &hash, "converted", &ReviewDecision::Accept)?
            .is_none());
        assert_eq!(git(&wt, &["rev-parse", "HEAD"])?, before);
    }
    Ok(())
}

#[cfg(unix)]
#[test]
fn hook_changed_index_cannot_publish_a_receipt_or_replay() -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let (dir, wt, db, id, hash) = fixture();
    let hooks = dir.path().join("test-hooks");
    fs::create_dir(&hooks)?;
    let hook = hooks.join("pre-commit");
    let sidecar = DEST.replace(".glb", "_Base.png");
    fs::write(&hook, format!(
        "#!/bin/sh\nset -eu\noid=$(printf altered | git hash-object -w --stdin)\ngit update-index --cacheinfo 100644,\"$oid\",{sidecar}\n"
    ))?;
    fs::set_permissions(&hook, fs::Permissions::from_mode(0o700))?;
    git(&wt, &["config", "core.hooksPath", hooks.to_str().unwrap()])?;
    let accept =
        || db.phone_asset_decision(dir.path(), id, &hash, "mutated", &ReviewDecision::Accept);
    let e = accept().err().unwrap();
    assert!(matches!(
        e.downcast_ref::<ImportFailure>(),
        Some(ImportFailure::Inspect)
    ));
    let head = git(&wt, &["rev-parse", "HEAD"])?;
    assert_eq!(git(&wt, &["show", &format!("HEAD:{sidecar}")])?, "altered");
    assert_eq!(db.meta_get("mutated")?.as_deref(), Some("uncertain"));
    assert!(db.meta_get(&ImportReceipt::key(id))?.is_none());
    let pending = db.review_item(id)?.unwrap();
    assert_eq!(pending.status, ReviewStatus::Pending);
    assert_eq!(
        review::import_plan(&pending)?.recovery,
        Some(Recovery::Inspect)
    );
    assert!(wt.join(STAGED).exists() && wt.join(TEXTURE).exists());
    assert!(accept()?.is_none());
    assert_eq!(git(&wt, &["rev-parse", "HEAD"])?, head);
    Ok(())
}
