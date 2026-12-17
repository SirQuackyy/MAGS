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

#[test]
fn sync_once_binds_the_same_folder_branch_head_and_index_before_an_adapter() {
    use super::sync_once::{SyncBlock::*, SyncImpact};
    for case in [
        "branch",
        "head",
        "index",
        "switch-detached",
        "lock",
        "content-status",
        "binding",
    ] {
        let (tmp, head, other) = fixture();
        let root = tmp.path();
        let repo = Repository::open(root).unwrap();
        let index_before = fs::read(root.join(".git/index")).unwrap();
        let review = SyncImpact::inspect(root).unwrap();
        assert_eq!(review.branch(), Some("pier"));
        assert_eq!(review.head(), Some(head.to_string()));
        assert_eq!(review.changes().unwrap().0, 0);
        assert!(!review.has_binding());
        assert_eq!(review.recheck(root), Ok(()));
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), index_before);
        match case {
            "branch" => {
                repo.reference("refs/heads/equal", head, false, "fixture")
                    .unwrap();
                repo.set_head("refs/heads/equal").unwrap();
            }
            "head" => {
                repo.reference("refs/heads/pier", other, true, "fixture")
                    .unwrap();
            }
            "index" => {
                let temp = root.join(".git/replace");
                fs::write(&temp, index_before).unwrap();
                fs::rename(temp, root.join(".git/index")).unwrap();
            }
            "switch-detached" => repo.set_head_detached(head).unwrap(),
            "lock" => fs::write(root.join(".git/index.lock"), "keep").unwrap(),
            "content-status" => fs::write(root.join("Lantern.txt"), "post review edit").unwrap(),
            "binding" => fs::write(root.join(".mags-workspace.json"), "private").unwrap(),
            _ => unreachable!(),
        }
        let expected = if case == "lock" { Busy } else { Changed };
        assert_eq!(review.recheck(root), Err(expected), "{case}");
        if case == "lock" {
            assert_eq!(fs::read(root.join(".git/index.lock")).unwrap(), b"keep");
        }
    }
}

#[test]
fn sync_once_checks_rows_after_the_visible_limit_and_never_stages() {
    use super::sync_once::{SyncBlock::*, SyncImpact};
    let (tmp, _, _) = fixture();
    let root = tmp.path();
    let index = fs::read(root.join(".git/index")).unwrap();
    for n in 0..105 {
        fs::write(root.join(format!("light{n:03}")), "x").unwrap();
    }
    let plan = SyncImpact::inspect(root).unwrap();
    let (count, rows) = plan.changes().unwrap();
    assert_eq!((count, rows.len()), (105, 100));
    let all = plan.review_rows().unwrap();
    assert_eq!(all.len(), 105);
    assert_eq!(&all[..100], rows);
    assert_eq!(all.last().unwrap().path, "light104");
    assert!(rows.iter().all(|r| r.working == "Untracked"));
    fs::write(root.join("light104"), "y").unwrap();
    assert_eq!(SyncImpact::inspect(root).unwrap().changes(), plan.changes());
    assert_eq!(plan.recheck(root), Err(Changed));
    fs::write(root.join("light104"), "x").unwrap();
    assert_eq!(plan.recheck(root), Ok(()));
    fs::rename(root.join("light104"), root.join("light105")).unwrap();
    let later = SyncImpact::inspect(root).unwrap();
    assert_eq!(later.changes(), plan.changes());
    assert_ne!(later.review_rows(), plan.review_rows());
    assert_eq!(
        later.review_rows().unwrap().last().unwrap().path,
        "light105"
    );
    assert_eq!(plan.recheck(root), Err(Changed));
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
}

#[test]
fn sync_once_preserves_non_git_folders_and_rejects_replaced_or_damaged_bindings() {
    use super::sync_once::{SyncBlock::*, SyncImpact};
    let parent = tempfile::tempdir().unwrap();
    let root = parent.path().join("Lab");
    fs::create_dir(&root).unwrap();
    let binding = root.join(".mags-workspace.json");
    fs::write(&binding, b"first").unwrap();
    let plan = SyncImpact::inspect(&root).unwrap();
    assert!(plan.has_binding() && plan.changes().is_none());
    assert_eq!(plan.recheck(&root), Ok(()));
    fs::write(&binding, b"other").unwrap();
    assert_eq!(plan.recheck(&root), Err(Changed));
    fs::write(&binding, vec![0; 65537]).unwrap();
    assert!(matches!(SyncImpact::inspect(&root), Err(Binding)));
    fs::rename(&root, parent.path().join("Previous")).unwrap();
    fs::create_dir(&root).unwrap();
    fs::write(&binding, b"first").unwrap();
    assert_eq!(plan.recheck(&root), Err(Changed));
    fs::write(root.join(".git"), "invalid mark").unwrap();
    assert!(matches!(SyncImpact::inspect(&root), Err(Unknown)));
}

#[cfg(unix)]
#[test]
fn sync_once_refuses_linked_binding_without_changing_its_target() {
    use super::sync_once::{SyncBlock::*, SyncImpact};
    let (tmp, _, _) = fixture();
    let root = tmp.path();
    let target = root.join("Lantern.txt");
    std::os::unix::fs::symlink(&target, root.join(".mags-workspace.json")).unwrap();
    assert!(matches!(SyncImpact::inspect(root), Err(Binding)));
    assert_eq!(fs::read(target).unwrap(), b"initial");
}

#[test]
fn sync_once_refuses_same_name_same_status_same_length_working_edits_including_nested_meta() {
    use super::sync_once::{SyncBlock::Changed, SyncImpact};
    let (tmp, _, _) = fixture();
    let root = tmp.path();
    let before = fs::read(root.join(".git/index")).unwrap();
    fs::create_dir_all(root.join("Assets/Art")).unwrap();
    let files = [
        "Lantern.txt",
        "Assets/Art/Sky.png",
        "Assets/Art/Sky.png.meta",
    ];
    for path in files {
        fs::write(root.join(path), "picture-a").unwrap();
    }
    let review = SyncImpact::inspect(root).unwrap();
    assert_eq!(review.changes().unwrap().0, files.len());
    for path in files {
        assert_eq!(review.recheck(root), Ok(()));
        fs::write(root.join(path), "picture-b").unwrap();
        let later = SyncImpact::inspect(root).unwrap();
        assert_eq!(review.changes(), later.changes());
        assert_eq!(review.recheck(root), Err(Changed), "{path}");
        assert_eq!(fs::read(root.join(path)).unwrap(), b"picture-b");
        fs::write(root.join(path), "picture-a").unwrap();
    }
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), before);
}

#[test]
fn sync_once_checks_staged_blob_and_executable_mode_even_with_the_same_working_copy() {
    use super::sync_once::{SyncBlock::Changed, SyncImpact};
    let (tmp, _, _) = fixture();
    let root = tmp.path();
    let repo = Repository::open(root).unwrap();
    let rel = Path::new("Lantern.txt");
    fs::write(root.join(rel), "working bytes").unwrap();
    let stage = |body: &[u8], mode| {
        let mut index = repo.index().unwrap();
        let mut entry = index.get_path(rel, 0).unwrap();
        entry.id = repo.blob(body).unwrap();
        entry.mode = mode;
        index.add(&entry).unwrap();
        index.write().unwrap();
    };
    stage(b"amber", 0o100644);
    let mut last = SyncImpact::inspect(root).unwrap();
    for (blob, mode) in [(b"white", 0o100644), (b"white", 0o100755)] {
        stage(blob, mode);
        let index = fs::read(root.join(".git/index")).unwrap();
        let current = SyncImpact::inspect(root).unwrap();
        assert_eq!(last.changes(), current.changes());
        assert_eq!(last.recheck(root), Err(Changed));
        assert_eq!(current.recheck(root), Ok(()));
        assert_eq!(fs::read(root.join(rel)).unwrap(), b"working bytes");
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
        last = current;
    }
}

#[test]
fn sync_once_preserves_reviewed_deletions_but_refuses_disappearance_and_recreation() {
    use super::sync_once::{SyncBlock::Changed, SyncImpact};
    let (tmp, _, _) = fixture();
    let root = tmp.path();
    let file = root.join("Lantern.txt");
    fs::write(&file, b"modified").unwrap();
    let before = SyncImpact::inspect(root).unwrap();
    fs::remove_file(&file).unwrap();
    assert_eq!(before.recheck(root), Err(Changed));
    let deleted = SyncImpact::inspect(root).unwrap();
    assert_eq!(deleted.changes().unwrap().1[0].working, "Deleted");
    assert_eq!(deleted.recheck(root), Ok(()));
    assert!(!file.exists());
    fs::write(&file, b"restored").unwrap();
    assert_eq!(deleted.recheck(root), Err(Changed));
    let repo = Repository::open(root).unwrap();
    fs::remove_file(&file).unwrap();
    let mut index = repo.index().unwrap();
    index.remove_path(Path::new("Lantern.txt")).unwrap();
    index.write().unwrap();
    let staged = SyncImpact::inspect(root).unwrap();
    assert_eq!(staged.changes().unwrap().1[0].staged, "Deleted");
    assert_eq!(staged.recheck(root), Ok(()));
}

#[cfg(unix)]
#[test]
fn sync_once_rejects_permissions_drift_even_when_git_ignores_filemode_and_refuses_links() {
    use super::sync_once::{SyncBlock::*, SyncImpact};
    use std::os::unix::fs::{symlink, PermissionsExt};
    let (tmp, _, _) = fixture();
    let root = tmp.path();
    Repository::open(root)
        .unwrap()
        .config()
        .unwrap()
        .set_bool("core.filemode", false)
        .unwrap();
    let file = root.join("Lantern.txt");
    fs::write(&file, b"modified").unwrap();
    let review = SyncImpact::inspect(root).unwrap();
    let mode = file.metadata().unwrap().permissions().mode();
    fs::set_permissions(&file, fs::Permissions::from_mode(mode ^ 0o100)).unwrap();
    assert_eq!(
        SyncImpact::inspect(root).unwrap().changes(),
        review.changes()
    );
    assert_eq!(review.recheck(root), Err(Changed));
    let outside = tempfile::tempdir().unwrap();
    let target = outside.path().join("Lantern.txt");
    fs::write(&target, b"modified").unwrap();
    fs::remove_file(&file).unwrap();
    symlink(&target, &file).unwrap();
    assert_eq!(review.recheck(root), Err(UnsafeFile));
    assert!(matches!(SyncImpact::inspect(root), Err(UnsafeFile)));
    assert_eq!(fs::read(target).unwrap(), b"modified");
}
