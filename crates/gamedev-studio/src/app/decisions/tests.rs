use super::*;
use studio_core::blueprint::AssetKind;

fn ready(shown: &[ReviewItem], now: &[ReviewItem], scope: Option<&str>) -> bool {
    super::ready(shown, now, scope, &Default::default())
}

#[test]
fn batch_skips_only_checkouts_with_an_unconfirmed_revision() {
    let revising = row(1, "a", true);
    let mut clean = row(2, "b", true);
    clean.worktree = "role-audio".into();
    let items = vec![revising.clone(), clean.clone()];
    let held = BTreeSet::from([revising.worktree.clone()]);
    assert_eq!(
        passing(&items, None, &held)
            .iter()
            .map(|r| r.id)
            .collect::<Vec<_>>(),
        [clean.id]
    );
    assert!(super::ready(&[clean], &items, None, &held));
    assert!(!super::ready(&items, &items, None, &held));
}

fn row(id: i64, idea: &str, passed: bool) -> ReviewItem {
    ReviewItem {
        id,
        idea_id: idea.into(),
        asset_id: Some("lantern".into()),
        kind: AssetKind::Sprite,
        role: Role::UiDesign2d,
        worktree: "role-art".into(),
        path: "_Staging/feature/icon.png".into(),
        status: ReviewStatus::Pending,
        auto_report: serde_json::json!({"approved":passed}),
        auto_pass: passed,
        notes: String::new(),
        feedback: None,
        previews: vec!["proof.png".into()],
        sha256: "0".repeat(64),
        destination: None,
        revision: 1,
        created_ms: 123,
    }
}

#[test]
fn same_path_and_review_number_never_let_a_replacement_session_decide() {
    let first = Arc::new(("Pier", row(1, "feature", true)));
    let second = Arc::new(("Pier", row(1, "feature", true)));
    let visit = Arc::new(());
    let guard = Owner::new(&first, &visit, Tab::Review);
    assert!(same_row(&first.1, &second.1));
    assert!(guard.matches(&first, Some(&first), &visit, Tab::Review));
    assert!(!guard.matches(&second, Some(&second), &visit, Tab::Review));
    assert!(!guard.matches(&first, Some(&second), &visit, Tab::Review));
    assert!(!guard.matches(&first, None, &visit, Tab::Review));
    assert!(!guard.matches(&first, Some(&first), &Arc::new(()), Tab::Review));
    assert!(!guard.matches(&first, Some(&first), &visit, Tab::Blueprint));
    drop(first);
    assert!(!guard.matches(&second, Some(&second), &visit, Tab::Review));
}

#[test]
fn passing_batch_rechecks_exact_visible_scope_and_mixed_eligibility() {
    let mut accepted = row(4, "a", true);
    accepted.status = ReviewStatus::Accepted;
    let mut visible = vec![
        row(3, "a", true),
        row(2, "b", true),
        row(1, "a", false),
        accepted,
    ];
    let selected = vec![visible[0].clone()];
    let all = vec![visible[1].clone(), visible[0].clone()];
    assert!(ready(&selected, &visible, Some("a")));
    assert!(ready(&all, &visible, None));
    assert!(!ready(&selected, &visible, None));
    assert!(!ready(&all, &visible, Some("a")));
    assert!(!ready(&[], &visible, Some("empty")));
    visible.reverse();
    assert!(ready(&all, &visible, None));
    visible[1].auto_pass = true;
    assert!(!ready(&selected, &visible, Some("a")));
    visible[1].auto_pass = false;
    visible[2].status = ReviewStatus::Superseded;
    assert!(!ready(&all, &visible, None));
    assert!(ready(&selected, &visible, Some("a")));
    visible.push(row(3, "a", true));
    assert!(!ready(&selected, &visible, Some("a")));
    assert!(!ready(
        &[selected[0].clone(), selected[0].clone()],
        &visible,
        Some("a")
    ));
}

#[test]
fn stale_worktree_report_hash_revision_or_extra_files_block_the_entire_batch() {
    let rows = vec![row(1, "a", true), row(2, "a", true)];
    let changes: [fn(&mut ReviewItem); 9] = [
        |r| r.worktree = "other".into(),
        |r| r.auto_report["approved"] = false.into(),
        |r| r.sha256 = "f".repeat(64),
        |r| r.revision += 1,
        |r| r.previews.push("alternate.png".into()),
        |r| r.asset_id = None,
        |r| r.status = ReviewStatus::SentBack,
        |r| r.feedback = Some("Previous revision needs review".into()),
        |r| r.path.push('2'),
    ];
    for change in changes {
        let mut changed = rows.clone();
        change(&mut changed[1]);
        assert!(!same_row(&rows[1], &changed[1]));
        assert!(!ready(&rows, &changed, None));
    }
}

#[test]
fn separate_sqlite_queues_do_not_interchange_their_first_pending_review() {
    use studio_core::{db::Db, review::sha256_file};
    let scratch = tempfile::tempdir().unwrap();
    let relative = "_Staging/feature/sprites/lantern.png";
    let queue = |name: &str| {
        let root = scratch.path().join(name).join("Pier");
        let file = root.join(relative);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"offline comparison only").unwrap();
        let root = root.canonicalize().unwrap();
        let db = Arc::new(Db::open_in_memory().unwrap());
        let id = db
            .insert_review_item(
                "feature",
                Some("lantern"),
                AssetKind::Sprite,
                Role::UiDesign2d,
                &root,
                relative,
                &serde_json::json!({}),
                true,
                "",
                &[],
                &sha256_file(&file).unwrap(),
            )
            .unwrap();
        assert_eq!(id, 1);
        db
    };
    let (a, b) = (queue("Alpha"), queue("Beta"));
    let visible = a.review_items(Some(ReviewStatus::Pending)).unwrap();
    let foreign = b.review_items(Some(ReviewStatus::Pending)).unwrap();
    assert_eq!((visible.len(), foreign.len()), (1, 1));
    assert_eq!(visible[0].sha256, foreign[0].sha256);
    assert_eq!(visible[0].revision, foreign[0].revision);
    assert_ne!(visible[0].worktree, foreign[0].worktree);
    let visit = Arc::new(());
    let original = Owner::new(&a, &visit, Tab::Review);
    assert!(original.matches(&a, Some(&a), &visit, Tab::Review));
    assert!(!original.matches(&b, Some(&b), &visit, Tab::Review));
    assert!(!ready(&visible, &foreign, None));
    assert!(!ready(&foreign, &visible, Some("feature")));
    for (db, items) in [(a, visible), (b, foreign)] {
        assert!(ready(&items, &db.review_items(None).unwrap(), None));
        assert_eq!(
            db.review_item(1).unwrap().unwrap().status,
            ReviewStatus::Pending
        );
    }
}
