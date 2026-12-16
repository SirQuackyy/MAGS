use super::*;
use crate::roles::Role;
use crate::worktree::tests::init_repo;

const STAGED: &str = "_Staging/pier/models/lamp.glb";
const DEST: &str = "Assets/_Project/Art/Models/pier/lamp.glb";

struct Lab {
    main: tempfile::TempDir,
    root: PathBuf,
    db: Db,
    id: i64,
    plan: ImportPlan,
    journal: PathBuf,
}
impl Lab {
    fn new() -> Self {
        let main = init_repo();
        let root = main.path().join("worktrees/3d-modeling-pier");
        git(
            main.path(),
            &[
                "worktree",
                "add",
                "-q",
                "-b",
                "studio/pier/3d-modeling",
                root.to_str().unwrap(),
                "HEAD",
            ],
        )
        .unwrap();
        let dest = root.join(DEST);
        let source = root.join(STAGED);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::create_dir_all(source.parent().unwrap()).unwrap();
        fs::write(&dest, b"old mesh").unwrap();
        fs::write(&source, b"new mesh").unwrap();
        fs::write(source.with_file_name("lamp_glow.png"), b"cool").unwrap();
        git(&root, &["config", "user.name", "Review lab"]).unwrap();
        git(&root, &["config", "user.email", "review@example.invalid"]).unwrap();
        git(&root, &["add", "-f", "--", DEST, STAGED]).unwrap();
        git(&root, &["commit", "-qm", "Before review"]).unwrap();
        fs::write(root.join("other.txt"), b"unrelated").unwrap();
        git(&root, &["add", "--", "other.txt"]).unwrap();
        let db = Db::open(&main.path().join("review.db")).unwrap();
        let id = db
            .insert_review_item(
                "pier",
                Some("lamp"),
                AssetKind::Model,
                Role::Modeling3d,
                &root,
                STAGED,
                &serde_json::json!({}),
                true,
                "",
                &[],
                &sha256_file(&source).unwrap(),
            )
            .unwrap();
        let plan = import_plan(&db.review_item(id).unwrap().unwrap()).unwrap();
        let journal = git2::Repository::open(&root)
            .unwrap()
            .path()
            .join("mags-review-import");
        Self {
            main,
            root,
            db,
            id,
            plan,
            journal,
        }
    }
    fn head(&self) -> String {
        git(&self.root, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .into()
    }
    fn decide(&self) -> Result<(ReviewItem, String)> {
        accept_compared(&self.db, self.id, &self.plan)
    }
    fn unchanged_index(&self) {
        assert_eq!(
            git(&self.root, &["diff", "--cached", "--name-only"]).unwrap(),
            "other.txt\n"
        );
    }
    #[cfg(unix)]
    fn hook(&self, text: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let hooks = self.main.path().join("lab-hooks");
        fs::create_dir(&hooks).unwrap();
        let path = hooks.join("pre-commit");
        fs::write(&path, format!("#!/bin/sh\n{text}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        git(
            &self.root,
            &["config", "core.hooksPath", hooks.to_str().unwrap()],
        )
        .unwrap();
        path
    }
}

#[test]
fn isolated_role_commit_verifies_parent_keeps_unrelated_index_and_reopens_receipt() {
    let lab = Lab::new();
    let head = lab.head();
    let main = git(lab.main.path(), &["rev-parse", "HEAD"]).unwrap();
    let (item, dest) = lab.decide().unwrap();
    assert_eq!(dest, DEST);
    assert_eq!(item.status, ReviewStatus::Imported);
    assert_eq!(git(lab.main.path(), &["rev-parse", "HEAD"]).unwrap(), main);
    assert_eq!(
        git(&lab.root, &["show", &format!("HEAD:{DEST}")]).unwrap(),
        "new mesh"
    );
    assert_eq!(
        git(
            &lab.root,
            &["show", "HEAD:Assets/_Project/Art/Models/pier/lamp_glow.png"]
        )
        .unwrap(),
        "cool"
    );
    assert!(git(&lab.root, &["show", &format!("HEAD:{STAGED}")]).is_err());
    assert!(!lab.root.join(STAGED).exists());
    assert!(!lab
        .root
        .join(STAGED)
        .with_file_name("lamp_glow.png")
        .exists());
    lab.unchanged_index();
    let db = Db::open(&lab.main.path().join("review.db")).unwrap();
    let row = db.review_item(lab.id).unwrap().unwrap();
    let receipt = ImportReceipt::read(&db, &row).unwrap().unwrap();
    assert_eq!(receipt.parent, head);
    assert_eq!(receipt.commit, lab.head());
    assert_eq!(receipt.branch, "studio/pier/3d-modeling");
    assert_eq!((receipt.files, receipt.replaced), (2, 1));
    assert!(!lab.journal.exists());
    assert!(lab.decide().is_err());
    assert_eq!(receipt.commit, lab.head());
}

#[test]
fn another_head_or_overlap_in_git_invalidates_the_comparison() {
    let lab = Lab::new();
    git(&lab.root, &["commit", "-qm", "other work"]).unwrap();
    let head = lab.head();
    assert!(lab.decide().is_err());
    let fresh = import_plan(&lab.db.review_item(lab.id).unwrap().unwrap()).unwrap();
    git(&lab.root, &["rm", "--cached", "-q", "--", STAGED]).unwrap();
    assert!(accept_compared(&lab.db, lab.id, &fresh).is_err());
    assert_eq!(lab.head(), head);
    assert_eq!(fs::read(lab.root.join(DEST)).unwrap(), b"old mesh");
    assert_eq!(fs::read(lab.root.join(STAGED)).unwrap(), b"new mesh");
    assert!(!lab.journal.exists());
}

#[cfg(unix)]
#[test]
fn rejected_commit_restores_old_files_and_allows_a_new_explicit_decision() {
    let lab = Lab::new();
    let head = lab.head();
    let hook = lab.hook("exit 1");
    assert!(matches!(
        lab.decide().err().unwrap().downcast_ref::<ImportFailure>(),
        Some(ImportFailure::Restored)
    ));
    assert_eq!(lab.head(), head);
    assert_eq!(fs::read(lab.root.join(DEST)).unwrap(), b"old mesh");
    assert_eq!(fs::read(lab.root.join(STAGED)).unwrap(), b"new mesh");
    assert!(!lab.root.join(DEST).with_file_name("lamp_glow.png").exists());
    assert!(!lab.root.join(format!("{DEST}.meta")).exists());
    assert!(!lab.root.join("Assets/_Project.meta").exists());
    assert!(!lab.journal.exists());
    assert_eq!(
        lab.db.review_item(lab.id).unwrap().unwrap().status,
        ReviewStatus::Pending
    );
    lab.unchanged_index();
    fs::remove_file(hook).unwrap();
    lab.decide().unwrap();
    lab.unchanged_index();
}

#[cfg(unix)]
#[test]
fn competing_edit_survives_failed_hook_and_blocks_replay() {
    let lab = Lab::new();
    let head = lab.head();
    let hook = lab.hook(&format!("printf outside > '{DEST}'\nexit 1"));
    assert!(matches!(
        lab.decide().err().unwrap().downcast_ref::<ImportFailure>(),
        Some(ImportFailure::Inspect)
    ));
    assert_eq!(fs::read(lab.root.join(DEST)).unwrap(), b"outside");
    assert_eq!(fs::read(lab.journal.join("old-0")).unwrap(), b"old mesh");
    assert!(lab.journal.join("plan.json").is_file());
    fs::remove_file(hook).unwrap();
    assert!(accept(&lab.db, lab.id).is_err());
    assert_eq!(lab.head(), head);
    lab.unchanged_index();
}

#[test]
fn importer_appearance_edit_or_deletion_invalidates_the_displayed_comparison() {
    let mut lab = Lab::new();
    let head = lab.head();
    let meta = lab.root.join(format!("{DEST}.meta"));
    fs::write(&meta, b"before").unwrap();
    assert!(lab.decide().is_err());
    let row = lab.db.review_item(lab.id).unwrap().unwrap();
    lab.plan = import_plan(&row).unwrap();
    fs::write(&meta, b"edited").unwrap();
    assert!(lab.decide().is_err());
    assert_eq!(fs::read(&meta).unwrap(), b"edited");
    fs::remove_file(&meta).unwrap();
    assert!(lab.decide().is_err());
    assert_eq!(lab.head(), head);
    assert_eq!(fs::read(lab.root.join(DEST)).unwrap(), b"old mesh");
    assert!(!lab.journal.exists());
    lab.unchanged_index();
}

#[cfg(unix)]
#[test]
fn importer_changed_by_commit_hook_cannot_receive_a_receipt_or_replay() {
    let mut lab = Lab::new();
    let head = lab.head();
    let meta = lab.root.join(format!("{DEST}.meta"));
    fs::write(&meta, b"before").unwrap();
    let row = lab.db.review_item(lab.id).unwrap().unwrap();
    lab.plan = import_plan(&row).unwrap();
    let hook = lab.hook(&format!("printf edited > '{DEST}.meta'"));
    assert!(matches!(
        lab.decide().err().unwrap().downcast_ref::<ImportFailure>(),
        Some(ImportFailure::Inspect)
    ));
    fs::remove_file(hook).unwrap();
    let committed = lab.head();
    assert_ne!(committed, head);
    assert_eq!(fs::read(&meta).unwrap(), b"edited");
    assert_eq!(fs::read(lab.root.join(STAGED)).unwrap(), b"new mesh");
    assert!(lab.journal.join("plan.json").is_file());
    assert!(!lab.journal.join("commit.json").exists());
    let pending = lab.db.review_item(lab.id).unwrap().unwrap();
    assert_eq!(pending.status, ReviewStatus::Pending);
    assert_eq!(
        import_plan(&pending).unwrap().recovery,
        Some(Recovery::Inspect)
    );
    assert!(accept(&lab.db, lab.id).is_err());
    assert_eq!(lab.head(), committed);
}

#[test]
fn recovery_distinguishes_generated_and_retained_importer_evidence() {
    let lab = Lab::new();
    lab.db.with(|c|c.execute_batch("CREATE TRIGGER stop_receipt BEFORE INSERT ON meta WHEN NEW.key LIKE 'review-import-v1:%' BEGIN SELECT RAISE(ABORT, 'test interruption'); END;")).unwrap();
    assert!(matches!(
        lab.decide().err().unwrap().downcast_ref::<ImportFailure>(),
        Some(ImportFailure::Inspect)
    ));
    let row = lab.db.review_item(lab.id).unwrap().unwrap();
    let path = lab.journal.join("plan.json");
    let mut evidence: serde_json::Value =
        serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    let importer = format!("{DEST}.meta");
    let expected = evidence["metadata"][&importer].clone();
    assert!(expected.is_string());
    let inspect = |evidence: &serde_json::Value| {
        fs::write(&path, serde_json::to_vec(evidence).unwrap()).unwrap();
        import_plan(&row).unwrap().recovery
    };
    // Earlier journals had only the generated metadata map.
    evidence
        .as_object_mut()
        .unwrap()
        .remove("retained_metadata");
    assert!(matches!(inspect(&evidence), Some(Recovery::Confirm(_))));
    let mut missing = evidence.clone();
    missing["metadata"]
        .as_object_mut()
        .unwrap()
        .remove(&importer);
    assert_eq!(inspect(&missing), Some(Recovery::Inspect));
    let mut ambiguous = evidence.clone();
    ambiguous["retained_metadata"][&importer] = expected.clone();
    assert_eq!(inspect(&ambiguous), Some(Recovery::Inspect));
    evidence["retained_metadata"]["Assets/Unrelated.glb.meta"] = expected;
    assert_eq!(inspect(&evidence), Some(Recovery::Inspect));
    assert!(lab.root.join(STAGED).is_file());
    assert!(lab.journal.is_dir());
}

#[test]
fn lost_sqlite_receipt_after_commit_preserves_journal_and_prevents_replay_on_reopen() {
    let mut lab = Lab::new();
    let meta = lab.root.join(format!("{DEST}.meta"));
    fs::write(&meta, b"before").unwrap();
    lab.plan = import_plan(&lab.db.review_item(lab.id).unwrap().unwrap()).unwrap();
    let head = lab.head();
    lab.db.with(|c|c.execute_batch("CREATE TRIGGER stop_receipt BEFORE INSERT ON meta WHEN NEW.key LIKE 'review-import-v1:%' BEGIN SELECT RAISE(ABORT, 'test interruption'); END;")).unwrap();
    assert!(matches!(
        lab.decide().err().unwrap().downcast_ref::<ImportFailure>(),
        Some(ImportFailure::Inspect)
    ));
    assert_ne!(lab.head(), head);
    let original = lab.head();
    assert_eq!(fs::read(lab.root.join(STAGED)).unwrap(), b"new mesh");
    let db = Db::open(&lab.main.path().join("review.db")).unwrap();
    assert_eq!(
        db.review_item(lab.id).unwrap().unwrap().status,
        ReviewStatus::Pending
    );
    db.with(|c| c.execute_batch("DROP TRIGGER stop_receipt"))
        .unwrap();
    let receipt: ImportReceipt =
        serde_json::from_slice(&fs::read(lab.journal.join("commit.json")).unwrap()).unwrap();
    assert_eq!(receipt.commit, original);
    assert!(accept(&db, lab.id).is_err());
    assert_eq!(lab.head(), original);
    assert!(reject(&db, lab.id, "stale rejection").is_err());
    assert!(send_back(&db, lab.id, "stale feedback").is_err());
    let row = db.review_item(lab.id).unwrap().unwrap();
    assert_eq!(
        import_plan(&row).unwrap().recovery,
        Some(Recovery::Confirm(receipt.clone()))
    );
    let mut stale = receipt.clone();
    stale.revision += 1;
    assert!(recover_receipt(&db, lab.id, &stale).is_err());
    let plan_path = lab.journal.join("plan.json");
    let plan = fs::read(&plan_path).unwrap();
    let mut legacy: serde_json::Value = serde_json::from_slice(&plan).unwrap();
    legacy.as_object_mut().unwrap().remove("retained_metadata");
    fs::write(&plan_path, serde_json::to_vec(&legacy).unwrap()).unwrap();
    assert_eq!(import_plan(&row).unwrap().recovery, Some(Recovery::Inspect));
    fs::write(plan_path, plan).unwrap();
    fs::write(&meta, b"edited").unwrap();
    assert_eq!(import_plan(&row).unwrap().recovery, Some(Recovery::Inspect));
    assert!(recover_receipt(&db, lab.id, &receipt).is_err());
    assert_eq!(fs::read(&meta).unwrap(), b"edited");
    fs::write(&meta, b"before").unwrap();
    let glow = lab.root.join(DEST).with_file_name("lamp_glow.png");
    fs::write(&glow, b"changed by artist").unwrap();
    assert_eq!(import_plan(&row).unwrap().recovery, Some(Recovery::Inspect));
    assert!(recover_receipt(&db, lab.id, &receipt).is_err());
    assert_eq!(fs::read(&glow).unwrap(), b"changed by artist");
    assert!(lab.journal.is_dir());
    fs::write(glow, b"cool").unwrap();
    let imported = recover_receipt(&db, lab.id, &receipt).unwrap();
    assert_eq!(imported.status, ReviewStatus::Imported);
    assert_eq!(
        ImportReceipt::read(&db, &imported).unwrap(),
        Some(receipt.clone())
    );
    assert!(recover_receipt(&db, lab.id, &receipt).is_err());
    assert!(!lab.journal.exists());
    assert!(!lab.root.join(STAGED).exists());
    assert_eq!(lab.head(), original);
    lab.unchanged_index();
}

#[test]
fn a_switched_role_checkout_cannot_be_approved_even_after_refresh() {
    let lab = Lab::new();
    git(&lab.root, &["switch", "-q", "-c", "another-role"]).unwrap();
    let row = lab.db.review_item(lab.id).unwrap().unwrap();
    assert!(import_plan(&row).is_err());
    assert!(accept(&lab.db, lab.id).is_err());
    assert!(!lab.journal.exists());
    assert_eq!(fs::read(lab.root.join(DEST)).unwrap(), b"old mesh");
}

#[test]
fn removed_tracked_unity_metadata_is_not_recreated_on_import() {
    let lab = Lab::new();
    let meta = lab.root.join(format!("{DEST}.meta"));
    fs::write(
        &meta,
        crate::unity_meta::meta_for_file("1234567890abcdef1234567890abcdef"),
    )
    .unwrap();
    git(&lab.root, &["add", "--", &format!("{DEST}.meta")]).unwrap();
    git(&lab.root, &["commit", "-qm", "existing Unity identity"]).unwrap();
    fs::remove_file(&meta).unwrap();
    let head = lab.head();
    assert!(accept(&lab.db, lab.id).is_err());
    assert_eq!(lab.head(), head);
    assert!(!meta.exists() && !lab.journal.exists());
    assert_eq!(fs::read(lab.root.join(DEST)).unwrap(), b"old mesh");
}
