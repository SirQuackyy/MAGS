use super::*;
use git2::Signature;
use std::fs;

const TRACKING: &str = "refs/remotes/origin/pier";

fn fixture() -> (tempfile::TempDir, Oid, Oid) {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let repo = Repository::init(root).unwrap();
    repo.set_head("refs/heads/pier").unwrap();
    let who = Signature::now("Workspace Lab", "fixture@example.invalid").unwrap();
    fs::write(root.join("Lantern.txt"), "initial").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("Lantern.txt")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let id = repo
        .commit(Some("HEAD"), &who, &who, "one", &tree, &[])
        .unwrap();
    let parent = repo.find_commit(id).unwrap();
    let next = repo
        .commit(None, &who, &who, "two", &tree, &[&parent])
        .unwrap();
    // Only local tracking refs. Nothing ever opens the configured origin.
    repo.remote("origin", "file:///fixture/absent.git").unwrap();
    repo.reference(TRACKING, id, true, "fixture").unwrap();
    repo.find_branch("pier", BranchType::Local)
        .unwrap()
        .set_upstream(Some("origin/pier"))
        .unwrap();
    (tmp, id, next)
}

#[test]
fn mixed_branch_commit_tracking_and_destination_reads_are_discarded_once() {
    for case in ["branch", "head", "detached", "tracking", "binding", "push"] {
        let (tmp, id, next) = fixture();
        let mut scans = 0;
        let result = checked(tmp.path(), |repo| {
            scans += 1;
            let status = read(repo, true);
            assert_eq!(status.upstream, Some((0, 0)));
            match case {
                "branch" => {
                    repo.reference("refs/heads/twin", id, false, "fixture")
                        .unwrap();
                    repo.set_head("refs/heads/twin").unwrap();
                }
                "head" => {
                    repo.reference("refs/heads/pier", next, true, "fixture")
                        .unwrap();
                }
                "detached" => repo.set_head_detached(id).unwrap(),
                "tracking" => {
                    repo.reference(TRACKING, next, true, "fixture").unwrap();
                }
                "binding" => {
                    repo.reference("refs/remotes/origin/twin", id, false, "fixture")
                        .unwrap();
                    repo.find_branch("pier", BranchType::Local)
                        .unwrap()
                        .set_upstream(Some("origin/twin"))
                        .unwrap();
                }
                "push" => repo
                    .config()
                    .unwrap()
                    .set_str("remote.origin.pushurl", "file:///fixture/other.git")
                    .unwrap(),
                _ => unreachable!(),
            }
            status
        });
        assert_eq!(scans, 1);
        assert_eq!(result, Err(WorkspaceIssue::Changed), "{case}");
        let latest = inspect_workspace_checked(tmp.path()).unwrap();
        if case == "tracking" {
            assert_eq!(latest.upstream, Some((0, 1)));
        }
    }
}

#[test]
fn replaced_index_cannot_relabel_an_old_pointer_even_with_same_head_and_row_count() {
    let (tmp, head, _) = fixture();
    let root = tmp.path();
    let pointer = format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 256\n",
        "bc".repeat(32)
    );
    let result = checked(root, |repo| {
        let status = read(repo, true);
        assert_eq!(status.pointers, Some(0));
        assert_eq!(status.total, 1);
        fs::write(root.join("Lantern.txt"), &pointer).unwrap();
        let mut index = repo.index().unwrap();
        index.add_path(Path::new("Lantern.txt")).unwrap();
        index.write().unwrap();
        status
    });
    assert_eq!(result, Err(WorkspaceIssue::Changed));
    let bytes = fs::read(root.join(".git/index")).unwrap();
    let latest = inspect_workspace_checked(root).unwrap();
    assert_eq!(latest.head, Some(head.to_string()));
    assert_eq!((latest.total, latest.pointers), (1, Some(1)));
    let details = latest.details.unwrap();
    assert_eq!(details.changes.unwrap().0, 1);
    assert_eq!(details.pointers[0].path, "Lantern.txt");
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), bytes);
    assert_eq!(
        fs::read_to_string(root.join("Lantern.txt")).unwrap(),
        pointer
    );
}

#[test]
fn late_working_edit_is_reported_while_lock_and_unborn_checkout_remain_readable() {
    let (tmp, _, _) = fixture();
    let root = tmp.path();
    let lock = root.join(".git/index.lock");
    fs::write(&lock, b"do not remove").unwrap();
    let status = checked(root, |repo| {
        let status = read(repo, true);
        fs::write(root.join("Lantern.txt"), "new unsaved work").unwrap();
        status
    })
    .unwrap();
    let (count, rows) = status.details.unwrap().changes.unwrap();
    assert_eq!(count, 1);
    assert_eq!(rows[0].working, "Modified");
    assert_eq!(fs::read(lock).unwrap(), b"do not remove");

    let empty = tempfile::tempdir().unwrap();
    Repository::init(empty.path()).unwrap();
    assert!(inspect_workspace_checked(empty.path())
        .unwrap()
        .head
        .is_none());
    assert!(!empty.path().join(".git/index").exists());
}

#[test]
fn late_pointer_is_outside_the_first_scan_and_must_remain_unknown() {
    let (tmp, _, _) = fixture();
    let repo = Repository::open(tmp.path()).unwrap();
    let mut index = repo.index().unwrap();
    let mut row = index.get_path(Path::new("Lantern.txt"), 0).unwrap();
    for i in 0..4095 {
        row.path = format!("Asset-{i:04}.txt").into_bytes();
        index.add(&row).unwrap();
    }
    row.path = b"Z-last.lfs".to_vec();
    row.id = repo
        .blob(
            format!(
                "version https://git-lfs.github.com/spec/v1\noid sha256:{}\nsize 5\n",
                "af".repeat(32)
            )
            .as_bytes(),
        )
        .unwrap();
    index.add(&row).unwrap();
    index.write().unwrap();
    let status = inspect_workspace_checked(tmp.path()).unwrap();
    assert_eq!(
        (status.inspected, status.total, status.pointers),
        (4096, 4097, Some(0))
    );
    assert!(status.details.unwrap().pointers.is_empty());
}
