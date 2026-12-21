//! Real linked task checkouts, confined to directories created by this test.
use super::*;
use crate::{
    checkpoint,
    db::Db,
    worktree::{commit_all, tests::init_repo},
};

const ID: &str = "idea-0001-restore";
const TASK: &str = "first-task";
const ROLE: Role = Role::UnitySystems;
const A: &str = "Assets/_Project/Scripts/A.cs";

fn fixture(isolated: bool) -> (tempfile::TempDir, CheckpointRow) {
    let project = init_repo();
    let manager = WorktreeManager::new(project.path());
    let task = if isolated {
        manager.ensure_task(ROLE, ID, TASK)
    } else {
        manager.ensure(ROLE, ID)
    }
    .unwrap();
    let wt = &task.path;
    fs::write(wt.join(A), b"checkpoint bytes\n").unwrap();
    fs::write(wt.join("new note.txt"), b"checkpoint addition\n").unwrap();
    let db = Db::open_in_memory().unwrap();
    let cp = checkpoint::create(
        &db,
        wt,
        ID,
        TASK,
        "before",
        Some("test-thread"),
        &serde_json::json!({}),
    )
    .unwrap();
    fs::write(wt.join(A), b"later task bytes\n").unwrap();
    fs::remove_file(wt.join("new note.txt")).unwrap();
    fs::write(wt.join("later note.txt"), b"later task file\n").unwrap();
    commit_all(wt, "later task").unwrap().unwrap();
    (project, cp)
}

fn sample(root: &Path, cp: &CheckpointRow) -> Review {
    inspect(
        root,
        cp,
        ROLE,
        vec![TASK.to_owned(), "qa".to_owned()],
        "flow-v1".to_owned(),
    )
    .unwrap()
}
fn current(path: &Path) -> String {
    Repository::open(path)
        .unwrap()
        .head()
        .unwrap()
        .target()
        .unwrap()
        .to_string()
}

#[test]
fn restore_review_preserves_untracked_and_ignored_files_and_requires_a_verified_receipt() {
    for isolated in [true, false] {
        let (project, cp) = fixture(isolated);
        let root = project.path();
        let path = &cp.worktree;
        let main = current(root);
        fs::create_dir_all(path.join("Library")).unwrap();
        fs::write(path.join("Library/private.cache"), b"ignored").unwrap();
        fs::write(path.join("draft.txt"), b"local draft").unwrap();
        let plan = sample(root, &cp);
        assert_eq!(plan.blocked, None);
        assert_eq!(plan.changes.len(), 3);
        for item in &plan.changes {
            let expected = match item.path.as_str() {
                "new note.txt" => (0, b"checkpoint addition\n".len(), Difference::Added),
                "later note.txt" => (b"later task file\n".len(), 0, Difference::Removed),
                A => (b"later task bytes\n".len(), b"checkpoint bytes\n".len(), Difference::TextLine(1)),
                other => panic!("unreviewed file {other}"),
            };
            assert_eq!((item.before_bytes, item.bytes, item.difference), expected);
        }
        assert!(plan
            .changes
            .iter()
            .any(|c| c.path == "later note.txt" && c.action == "Remove"));
        assert!(plan
            .changes
            .iter()
            .any(|c| c.path == "new note.txt" && c.action == "Add"));
        assert!(plan
            .changes
            .iter()
            .any(|c| c.path == A && c.action == "Replace"));
        assert_eq!(plan.head, current(path));
        assert!(!plan.reverts_thread);
        plan.publish(&sample(root, &cp)).unwrap();
        assert_eq!(current(root), main);
        assert_eq!(current(path), plan.parent);
        assert_eq!(fs::read(path.join(A)).unwrap(), b"checkpoint bytes\n");
        assert_eq!(
            fs::read(path.join("new note.txt")).unwrap(),
            b"checkpoint addition\n"
        );
        assert!(!path.join("later note.txt").exists());
        assert_eq!(
            fs::read(path.join("Library/private.cache")).unwrap(),
            b"ignored"
        );
        assert_eq!(fs::read(path.join("draft.txt")).unwrap(), b"local draft");
        let repo = Repository::open(path).unwrap();
        assert_eq!(
            repo.find_reference(&plan.recovery)
                .unwrap()
                .target()
                .unwrap()
                .to_string(),
            plan.head
        );
        assert!(!missing_ref(&repo, &plan.pending));
        assert!(plan.publish(&plan).is_err());
        let pending = sample(root, &cp);
        assert!(pending.blocked.unwrap().contains("unconfirmed"));
        assert_ne!(pending.recovery, plan.recovery);
        assert_eq!(pending.retained.as_ref(), Some(&plan.recovery));
        assert_eq!(
            retained(&repo, &plan.pending, cp.id + 1, &cp.commit_oid),
            None
        );
        plan.acknowledge().unwrap();
        assert!(missing_ref(&repo, &plan.pending));
        assert!(plan.acknowledge().is_err());
        assert!(!missing_ref(&repo, &plan.recovery));
        assert_eq!(fs::read(root.join(A)).unwrap(), b"class A {}\n");
    }
}

#[test]
fn restore_review_refuses_ignored_and_untracked_destination_collisions_without_a_ref_or_write() {
    for ignored in [false, true] {
        let (project, cp) = fixture(false);
        let root = project.path();
        let wt = &cp.worktree;
        let repo = Repository::open(wt).unwrap();
        let shown = sample(root, &cp);
        if ignored {
            fs::create_dir_all(repo.commondir().join("info")).unwrap();
            fs::write(repo.commondir().join("info/exclude"), b"new note.txt\n").unwrap();
        }
        fs::write(wt.join("new note.txt"), b"artist edits").unwrap();
        assert_eq!(
            repo.status_should_ignore(Path::new("new note.txt"))
                .unwrap(),
            ignored
        );
        let updated = sample(root, &cp);
        assert!(updated.blocked.is_some());
        assert!(shown.publish(&updated).is_err());
        assert!(updated.publish(&updated).is_err());
        assert_eq!(current(wt), shown.head);
        assert_eq!(fs::read(wt.join("new note.txt")).unwrap(), b"artist edits");
        assert!(missing_ref(&repo, &shown.pending) && missing_ref(&repo, &shown.recovery));
    }
}

#[test]
fn restore_review_is_invalidated_by_same_size_changes_branch_or_checkpoint_replacement() {
    for change in 0..7 {
        let (project, mut cp) = fixture(false);
        let root = project.path();
        let path = cp.worktree.clone();
        let repo = Repository::open(&path).unwrap();
        let shown = sample(root, &cp);
        let old = cp.clone();
        match change {
            0 => {
                let mut data = fs::read(path.join(A)).unwrap();
                data[0] ^= 1;
                fs::write(path.join(A), data).unwrap();
            }
            1 => {
                repo.branch(
                    "other",
                    &repo.head().unwrap().peel_to_commit().unwrap(),
                    false,
                )
                .unwrap();
                repo.set_head("refs/heads/other").unwrap();
            }
            2 => {
                cp.next_turn_id = Some("later".into());
                assert!(!same_row(&cp, &old));
            }
            3 => {
                repo.reference(
                    &cp.ref_name,
                    shown.head.parse().unwrap(),
                    true,
                    "different checkpoint",
                )
                .unwrap();
            }
            4 => {
                fs::create_dir_all(path.join("Temp")).unwrap();
                fs::write(path.join("Temp/UnityLockfile"), b"busy").unwrap();
            }
            5 => {
                fs::write(path.join(A), b"new head").unwrap();
                commit_all(&path, "other task work").unwrap();
            }
            _ => {
                fs::write(repo.path().join("index.lock"), b"other operation").unwrap();
            }
        }
        let prior = (
            current(&path),
            fs::read(path.join(A)).unwrap(),
            fs::read(repo.path().join("index")).unwrap(),
        );
        if let Ok(fresh) = inspect(root, &cp, ROLE, shown.reset.clone(), "flow-v1".into()) {
            assert!(shown.publish(&fresh).is_err());
        }
        assert_eq!(
            prior,
            (
                current(&path),
                fs::read(path.join(A)).unwrap(),
                fs::read(repo.path().join("index")).unwrap()
            )
        );
        assert!(missing_ref(&repo, &shown.pending) && missing_ref(&repo, &shown.recovery));
    }
}

#[test]
fn restore_review_requires_one_exact_owner_even_for_equal_checkpoint_numbers() {
    let (first, cp) = fixture(false);
    let (second, other) = fixture(false);
    assert_eq!(other.id, cp.id);
    let a = sample(first.path(), &cp);
    let b = sample(second.path(), &other);
    assert!(a.publish(&b).is_err());
    for invalid in [first.path().to_owned(), other.worktree.clone()] {
        let mut moved = cp.clone();
        moved.worktree = invalid;
        assert!(inspect(
            first.path(),
            &moved,
            ROLE,
            a.reset.clone(),
            "flow-v1".to_owned()
        )
        .is_err());
    }
    let drift = inspect(
        first.path(),
        &cp,
        ROLE,
        a.reset.clone(),
        "flow-v2".to_owned(),
    )
    .unwrap();
    assert!(a.publish(&drift).is_err());
    assert_eq!(current(&cp.worktree), a.head);
    assert_eq!(current(&other.worktree), b.head);
}

#[test]
fn restore_review_will_not_clear_a_replaced_pending_marker_even_after_correct_checkout() {
    let (project, cp) = fixture(false);
    let shown = sample(project.path(), &cp);
    shown.publish(&sample(project.path(), &cp)).unwrap();
    let repo = Repository::open(&cp.worktree).unwrap();
    let different = repo.blob(b"refs/heads/main").unwrap();
    repo.reference(&shown.pending, different, true, "foreign marker")
        .unwrap();
    assert!(shown.acknowledge().is_err());
    let reopened = sample(project.path(), &cp);
    assert!(reopened.blocked.unwrap().contains("unconfirmed"));
    assert_eq!(reopened.retained, None);
    assert_eq!(
        repo.find_reference(&shown.pending).unwrap().target(),
        Some(different)
    );
    assert_eq!(
        repo.find_reference(&shown.recovery)
            .unwrap()
            .target()
            .unwrap()
            .to_string(),
        shown.head
    );
}

#[test]
fn restore_review_reopens_only_the_exact_retained_commit_and_never_masks_a_pending_receipt() {
    let (project, cp) = fixture(false);
    let root = project.path();
    let db = Db::open_in_memory().unwrap();
    let plan = sample(root, &cp);
    let repo = Repository::open(&cp.worktree).unwrap();
    plan.publish(&sample(root, &cp)).unwrap();
    db.meta_set(&plan.history_key(), &plan.head).unwrap();
    plan.acknowledge().unwrap();
    let reopen = || {
        let mut shown = sample(root, &cp);
        shown.read_history(&db).unwrap();
        shown
    };
    let shown = reopen();
    assert_eq!(shown.head, plan.parent);
    assert_ne!(shown.recovery, plan.recovery);
    assert_eq!(shown.retained.as_ref(), Some(&plan.recovery));
    let mut other = sample(root, &cp);
    other.checkout.push_str("-another");
    other.read_history(&db).unwrap();
    assert!(other.retained.is_none());
    for invalid in [
        "refs/heads/main",
        &plan.snapshot,
        &plan.parent,
        &"f".repeat(40),
    ] {
        db.meta_set(&plan.history_key(), invalid).unwrap();
        assert!(reopen().retained.is_none());
    }
    db.meta_set(&plan.history_key(), &plan.head).unwrap();
    let unrelated = repo.blob(b"unknown").unwrap();
    repo.reference(&plan.pending, unrelated, false, "fixture pending")
        .unwrap();
    let blocked = reopen();
    assert!(blocked.blocked.unwrap().contains("unconfirmed"));
    assert!(blocked.retained.is_none());
    repo.find_reference(&plan.pending)
        .unwrap()
        .delete()
        .unwrap();
    assert_eq!(reopen().retained.as_ref(), Some(&plan.recovery));
    repo.reference(
        &plan.recovery,
        plan.parent.parse().unwrap(),
        true,
        "replaced recovery",
    )
    .unwrap();
    assert!(reopen().retained.is_none());
    repo.find_reference(&plan.recovery)
        .unwrap()
        .delete()
        .unwrap();
    assert!(reopen().retained.is_none());
    assert_eq!(current(&cp.worktree), plan.parent);
    assert_eq!(
        fs::read(cp.worktree.join(A)).unwrap(),
        b"checkpoint bytes\n"
    );
}

#[test]
fn restore_review_departure_before_publication_preserves_index_and_allows_new_inspection() {
    let (project, cp) = fixture(true);
    let root = project.path();
    let shown = sample(root, &cp);
    let repo = Repository::open(&cp.worktree).unwrap();
    let index = repo.path().join("index");
    let initial = (
        fs::read(&index).unwrap(),
        Handle::from_path(&index).unwrap(),
    );
    let mut reached = false;
    let published = shown
        .publish_if(&sample(root, &cp), || {
            // The predicate is evaluated only after the final Git locks and
            // checkout validation. No receipt may already have been recorded.
            reached = true;
            assert!(missing_ref(&repo, &shown.pending) && missing_ref(&repo, &shown.recovery));
            false
        })
        .unwrap();
    assert!(reached && !published);
    assert!(missing_ref(&repo, &shown.pending) && missing_ref(&repo, &shown.recovery));
    assert_eq!(current(&cp.worktree), shown.head);
    assert_eq!(fs::read(&index).unwrap(), initial.0);
    assert!(Handle::from_path(&index).unwrap() == initial.1);
    assert_eq!(
        fs::read(cp.worktree.join(A)).unwrap(),
        b"later task bytes\n"
    );
    assert!(cp.worktree.join("later note.txt").is_file());
    assert!(!cp.worktree.join("new note.txt").exists());
    let reviewed = sample(root, &cp);
    assert_eq!(reviewed.blocked, None);
    assert!(reviewed == shown);
}
