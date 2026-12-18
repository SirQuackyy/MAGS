use super::*;
use serde_json::json;

fn repository() -> Result<tempfile::TempDir> {
    let dir = tempfile::tempdir()?;
    let root = dir.path();
    git2::Repository::init_opts(
        root,
        git2::RepositoryInitOptions::new()
            .initial_head("main")
            .external_template(false),
    )?;
    fs::write(
        root.join(".gitignore"),
        "/Builds/\n/.gamedev-studio/\n/.gamedev-agent/\n/Library/\n/worktrees/\n",
    )?;
    commit(root, "first")?;
    Ok(dir)
}

fn commit(root: &Path, text: &str) -> Result<()> {
    let repo = git2::Repository::open(root)?;
    fs::write(root.join("source.txt"), text)?;
    let mut index = repo.index()?;
    index.add_path(Path::new("source.txt"))?;
    index.add_path(Path::new(".gitignore"))?;
    index.write()?;
    let tree = repo.find_tree(index.write_tree()?)?;
    let who = git2::Signature::now("Fixture", "build@example.invalid")?;
    let previous = repo.head().ok().and_then(|h| h.peel_to_commit().ok());
    repo.commit(
        Some("HEAD"),
        &who,
        &who,
        text,
        &tree,
        &previous.iter().collect::<Vec<_>>(),
    )?;
    Ok(())
}

fn report(path: &Path) -> Value {
    json!({"target":"webgl","development":true,"outputPath":path,"result":"Succeeded",
        "totalErrors":0,"totalWarnings":2,"totalSizeBytes":1234,"errors":[],"unused":["private /secret/file"]})
}

fn begin(db: &Db) -> Attempt {
    Attempt::start(db, BuildTarget::Webgl, true, false, false)
}

#[test]
fn final_reply_cannot_overwrite_a_newer_failed_or_unfinished_attempt() -> Result<()> {
    let db = Db::open_in_memory()?;
    let mut first = begin(&db);
    first.dispatched(None);
    let mut second = begin(&db);
    let key = first.row.key();
    first.complete(Some(Path::new("private")));
    assert!(!first.persist(&db)?);
    assert_eq!(db.meta_get(&key)?, second.initial);
    second.complete(None);
    assert!(second.persist(&db)?);
    assert!(!first.persist(&db)?);
    let row: Receipt = serde_json::from_str(&db.meta_get(&key)?.unwrap())?;
    assert_eq!(row.outcome, Outcome::Refused);
    assert_eq!(verify(&row, None, None), Evidence::NoOutput);
    assert_eq!(row.id, second.row.id);
    assert!(db.meta_get(&super::key(BuildTarget::Android))?.is_none());
    Ok(())
}

#[test]
fn mismatched_or_legacy_reports_never_prove_the_output_or_leak_messages() -> Result<()> {
    let db = Db::open_in_memory()?;
    let output = Path::new("private/output");
    let mut a = begin(&db);
    for (field, value) in [
        ("development", json!(false)),
        ("target", json!("android")),
        ("totalErrors", json!(2)),
        ("errors", json!(["private discrepancy"])),
        ("outputPath", json!("elsewhere")),
        ("result", Value::Null),
    ] {
        let mut reply = report(output);
        reply[field] = value;
        a.unity_report(&reply, output);
        assert_ne!(a.row.outcome, Outcome::Succeeded);
    }
    for (name, expected) in [
        ("Failed", Outcome::Failed),
        ("Cancelled", Outcome::Cancelled),
        ("Unknown", Outcome::Unknown),
        ("Succeeded", Outcome::Succeeded),
    ] {
        let mut reply = report(output);
        reply["result"] = json!(name);
        a.unity_report(&reply, output);
        assert_eq!(a.row.outcome, expected);
    }
    a.dispatched(None);
    a.complete(Some(output));
    assert!(a.persist(&db)?);
    let raw = db.meta_get(&a.row.key())?.unwrap();
    assert!(!raw.contains("private") && !raw.contains("secret"));
    assert_eq!(a.row.warnings, Some(2));
    assert_eq!(a.row.unity_bytes, Some(1234));
    Ok(())
}

#[test]
fn missing_acknowledgement_is_distinct_from_a_unity_failure() -> Result<()> {
    let db = Db::open_in_memory()?;
    let mut attempt = begin(&db);
    attempt.dispatched(None);
    attempt.complete(None);
    assert_eq!(attempt.row.outcome, Outcome::Unknown);
    assert!(attempt.persist(&db)?);
    assert_eq!(verify(&attempt.row, None, None), Evidence::NoOutput);
    Ok(())
}

#[test]
fn fingerprint_distinguishes_equal_sizes_names_and_separate_limits() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let root = dir.path().canonicalize()?;
    fs::create_dir(root.join("Data"))?;
    fs::write(root.join("index.html"), "web")?;
    let script = root.join("Data/app.js");
    fs::write(&script, "run")?;
    let first = footprint(&root, 6)?;
    assert_eq!((first.files, first.bytes), (2, 6));
    assert!(first.sha256.is_some());
    assert!(footprint(&root, 5)?.sha256.is_none());
    fs::write(&script, "bad")?;
    assert_ne!(footprint(&root, 6)?, first);
    fs::write(&script, "run")?;
    assert_eq!(footprint(&root, 6)?, first);
    fs::rename(&script, root.join("Data/other.js"))?;
    assert_ne!(footprint(&root, 6)?, first);
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(root.join("index.html"), &script)?;
        assert!(footprint(&root, 6).is_err());
        assert!(footprint(&script, 6).is_err());
    }
    Ok(())
}

#[test]
fn revision_checks_reject_changed_dirty_or_unavailable_sources() -> Result<()> {
    let db = Db::open_in_memory()?;
    let dir = repository()?;
    let root = dir.path().canonicalize()?;
    let output = root.join("Builds/WebGL");
    let mut a = begin(&db);
    a.dispatched(Some(&root));
    fs::create_dir_all(&output)?;
    fs::write(output.join("index.html"), "abc")?;
    a.unity_report(&report(&output), &output);
    a.complete(Some(&output));
    a.row.output = Some(footprint(&output, 3)?);
    let check = |r: &Receipt| {
        verify(
            r,
            source(&root).as_ref(),
            footprint(&output, 3).ok().as_ref(),
        )
    };
    assert_eq!(check(&a.row), Evidence::Matched);
    assert_eq!(
        verify(&a.row, None, a.row.output.as_ref()),
        Evidence::UnverifiedSource
    );
    let mut other = a.row.clone();
    other.runner = true;
    assert_eq!(check(&other), Evidence::UnverifiedSource);
    let mut unconfirmed = a.row.clone();
    unconfirmed.start.as_mut().unwrap().clean = false;
    assert_eq!(check(&unconfirmed), Evidence::Dirty);
    fs::write(output.join("index.html"), "xyz")?;
    assert_eq!(check(&a.row), Evidence::Changed);
    fs::write(output.join("index.html"), "abc")?;
    fs::write(root.join("source.txt"), "dirty")?;
    assert_eq!(check(&a.row), Evidence::Dirty);
    commit(&root, "second")?;
    assert_eq!(check(&a.row), Evidence::SourceChanged);
    a.row.end = source(&root);
    assert_eq!(check(&a.row), Evidence::SourceChanged);
    Ok(())
}

#[tokio::test]
async fn checked_studio_receipt_requires_recorded_path_and_exact_bytes() -> Result<()> {
    let dir = repository()?;
    let root = dir.path().canonicalize()?;
    let (tx, _rx) = crate::events::channel();
    let studio = Studio::open(&root, crate::config::StudioConfig::default(), tx).await?;
    let check = || inspect(&studio, BuildTarget::Webgl).map(|r| r.map(|(_, e)| e));
    let output = studio.webgl_build_dir();
    assert_eq!(check()?, None);
    let mut a = begin(&studio.db);
    assert_eq!(check()?, Some(Evidence::Pending));
    a.dispatched(Some(&root));
    fs::create_dir_all(&output)?;
    fs::write(output.join("index.html"), "old")?;
    studio
        .db
        .meta_set("build-out:webgl", output.to_str().unwrap())?;
    a.unity_report(&report(&output), &output);
    a.finish(&studio, Some(&output));
    assert_eq!(check()?, Some(Evidence::Matched));
    fs::write(output.join("index.html"), "new")?;
    assert_eq!(check()?, Some(Evidence::Changed));
    studio
        .db
        .meta_set("build-out:webgl", root.join("Assets").to_str().unwrap())?;
    assert_eq!(check()?, Some(Evidence::Missing));
    assert!(inspect(&studio, BuildTarget::Android)?.is_none());
    studio.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn large_player_fingerprints_detect_equal_size_changes_and_keep_size_only_receipts() -> Result<()> {
    use std::io::{Seek, SeekFrom, Write};

    let dir = repository()?;
    let root = dir.path().canonicalize()?;
    let (tx, _rx) = crate::events::channel();
    let studio = Studio::open(&root, crate::config::StudioConfig::default(), tx).await?;
    let output = studio.webgl_build_dir();
    fs::create_dir_all(&output)?;
    fs::write(output.join("index.html"), "game")?;
    let data = fs::File::create(output.join("data.bin"))?;
    let old_limit = 128 * 1024 * 1024;
    data.set_len(old_limit + 1)?;
    studio.db.meta_set("build-out:webgl", output.to_str().unwrap())?;

    let mut attempt = begin(&studio.db);
    attempt.dispatched(Some(&root));
    attempt.unity_report(&report(&output), &output);
    attempt.finish(&studio, Some(&output));
    let (row, match_status) = inspect(&studio, BuildTarget::Webgl)?.unwrap();
    assert_eq!(match_status, Evidence::Matched);
    assert!(row.output.as_ref().unwrap().sha256.is_some());

    let mut data = data;
    data.seek(SeekFrom::Start(old_limit))?;
    data.write_all(b"x")?;
    let (_, changed) = inspect(&studio, BuildTarget::Webgl)?.unwrap();
    assert_eq!(changed, Evidence::Changed);

    let mut legacy = row;
    legacy.output.as_mut().unwrap().sha256 = None;
    studio.db.meta_set(&legacy.key(), &serde_json::to_string(&legacy)?)?;
    let (_, status) = inspect(&studio, BuildTarget::Webgl)?.unwrap();
    assert_eq!(status, Evidence::TooLarge);
    studio.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn integration_is_compared_with_its_own_checkout_even_after_main_advances() -> Result<()> {
    let dir = repository()?;
    let root = dir.path().canonicalize()?;
    let (tx, _rx) = crate::events::channel();
    let studio = Studio::open(&root, crate::config::StudioConfig::default(), tx).await?;
    let integration = studio.worktrees.ensure_integration("idea-0042-build")?.path;
    let target = BuildTarget::Webgl;
    let output = target.folder(&studio.build_root(&integration));
    let mut attempt = Attempt::start(&studio.db, target, true, false, true);
    attempt.dispatched(Some(&integration));
    fs::create_dir_all(&output)?;
    fs::write(output.join("index.html"), "integration")?;
    studio
        .db
        .meta_set("build-out:webgl", output.to_str().unwrap())?;
    attempt.unity_report(&report(&output), &output);
    attempt.finish(&studio, Some(&output));
    commit(&root, "main moved")?;
    assert_eq!(inspect(&studio, target)?.unwrap().1, Evidence::Matched);
    commit(&integration, "integration moved")?;
    assert_eq!(
        inspect(&studio, target)?.unwrap().1,
        Evidence::SourceChanged
    );
    studio.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn local_profile_delta_tracks_exact_bytes_across_revisions_and_disappears_on_drift(
) -> Result<()> {
    let dir = repository()?;
    let root = dir.path().canonicalize()?;
    let (tx, _rx) = crate::events::channel();
    let studio = Studio::open(&root, crate::config::StudioConfig::default(), tx).await?;
    let output = studio.webgl_build_dir();
    fs::create_dir_all(&output)?;
    studio
        .db
        .meta_set("build-out:webgl", output.to_str().unwrap())?;
    let record = |bytes: &[u8]| -> Result<()> {
        let mut a = begin(&studio.db);
        a.dispatched(Some(&root));
        fs::write(output.join("index.html"), bytes)?;
        a.unity_report(&report(&output), &output);
        a.finish(&studio, Some(&output));
        Ok(())
    };
    record(b"first")?;
    let check = || inspect(&studio, BuildTarget::Webgl).map(|v| v.unwrap());
    let (first, proof) = check()?;
    assert_eq!(proof, Evidence::Matched);
    assert!(first.footprint_change(proof).is_none());
    commit(&root, "second")?;
    record(b"changed")?;
    let (next, proof) = check()?;
    assert_eq!(proof, Evidence::Matched);
    let change = next.footprint_change(proof).unwrap();
    assert_eq!(Some(change.previous_head), first.head());
    assert_ne!(next.head(), first.head());
    assert_eq!((change.bytes, change.files), (2, 0));
    fs::write(output.join("index.html"), b"altered")?;
    let (now, proof) = check()?;
    assert_eq!(proof, Evidence::Changed);
    assert!(now.footprint_change(proof).is_none());
    studio.shutdown().await;
    Ok(())
}
