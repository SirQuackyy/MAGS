use super::super::super::tests::conflict_fixture;
use super::*;
use crate::gitops::inspection::inspect_workspace;
use std::os::unix::fs::symlink;

fn ready(ours: bool) -> (tempfile::TempDir, Repository, Review) {
    let (dir, repo, branch, head, target) =
        conflict_fixture([Some(b"old"), Some(b"local"), Some(b"other")]);
    let path = dir.path().join("Pier.txt");
    fs::write(&path, if ours { "local" } else { "other" }).unwrap();
    fs::write(dir.path().join("Other.txt"), "other staged").unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("Other.txt")).unwrap();
    index.write().unwrap();
    fs::write(dir.path().join("Other.txt"), "other working").unwrap();
    let plan = review(dir.path(), &branch, &head, &target).unwrap();
    assert_eq!(plan.ours(), ours);
    (dir, repo, plan)
}

#[test]
fn accepts_only_matching_verified_bytes_and_preserves_unrelated_staging() {
    for ours in [true, false] {
        let (dir, repo, plan) = ready(ours);
        let root = dir.path();
        let untouched = fs::read(root.join("Pier.txt")).unwrap();
        let expected = repo
            .index()
            .unwrap()
            .get_path(Path::new("Other.txt"), 0)
            .unwrap()
            .id;
        let receipt = plan.stage(root).unwrap();
        assert!(interrupted(root).is_none());
        assert_eq!(receipt.blob, plan.blob());
        assert_eq!(fs::read(root.join("Pier.txt")).unwrap(), untouched);
        assert_eq!(fs::read(root.join("Other.txt")).unwrap(), b"other working");
        assert_eq!(
            repo.head().unwrap().target().unwrap().to_string(),
            plan.head()
        );
        let mut index = repo.index().unwrap();
        index.read(true).unwrap();
        assert!(!index.has_conflicts());
        assert_eq!(
            index
                .get_path(Path::new("Pier.txt"), 0)
                .unwrap()
                .id
                .to_string(),
            receipt.blob
        );
        assert_eq!(
            index.get_path(Path::new("Other.txt"), 0).unwrap().id,
            expected
        );
        let copies = super::super::history::scan(root).unwrap();
        assert_eq!(copies.entries.len(), 1);
        assert!(copies.entries[0]
            .inspect(root)
            .unwrap()
            .iter()
            .all(|v| v.preview.is_ok()));
        assert_eq!(plan.stage(root), Err(Stale));
    }
}

#[test]
fn newer_working_file_or_index_and_existing_locks_are_never_replaced() {
    let (dir, repo, plan) = ready(true);
    let root = dir.path();
    let original = fs::read(repo.path().join("index")).unwrap();
    fs::write(root.join("Pier.txt"), "manual merge").unwrap();
    assert_eq!(plan.stage(root), Err(Stale));
    assert_eq!(
        review(root, plan.branch(), plan.head(), &plan.copy.target),
        Err(Different)
    );
    assert_eq!(fs::read(root.join("Pier.txt")).unwrap(), b"manual merge");
    assert_eq!(fs::read(repo.path().join("index")).unwrap(), original);
    fs::write(root.join("Pier.txt"), "local").unwrap();
    let lock = repo.path().join("index.lock");
    fs::write(&lock, "other writer").unwrap();
    assert_eq!(plan.stage(root), Err(Busy));
    assert_eq!(fs::read(&lock).unwrap(), b"other writer");
    fs::remove_file(lock).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(Path::new("Other.txt")).unwrap();
    index.write().unwrap();
    let current = fs::read(repo.path().join("index")).unwrap();
    assert_eq!(plan.stage(root), Err(Stale));
    assert_eq!(fs::read(repo.path().join("index")).unwrap(), current);
    assert!(super::super::history::scan(root)
        .unwrap()
        .entries
        .is_empty());
}

#[test]
fn lost_ack_or_interruption_reports_observed_state_without_reissuing_the_stage() {
    for (phase, expected) in [
        (Phase::Prepared, Interrupted::Prepared),
        (Phase::Installed, Interrupted::Installed),
    ] {
        let (dir, repo, plan) = ready(true);
        let root = dir.path();
        assert_eq!(plan.stage_until(root, |p| p == phase), Err(Pending));
        let before = fs::read(repo.path().join("index")).unwrap();
        for _ in 0..2 {
            assert_eq!(interrupted(root), Some(expected.clone()));
            assert_eq!(
                inspect_workspace(root)
                    .unwrap()
                    .details
                    .unwrap()
                    .interrupted,
                Some(expected.clone())
            );
            assert_eq!(plan.stage(root), Err(Pending));
            assert_eq!(fs::read(repo.path().join("index")).unwrap(), before);
        }
        assert_eq!(
            repo.path().join("index.lock").exists(),
            phase == Phase::Prepared
        );
        fs::write(repo.path().join(PENDING), b"damaged").unwrap();
        assert_eq!(interrupted(root), Some(Interrupted::Unknown));
    }
}

#[test]
fn replaced_lock_even_with_the_same_content_is_not_installed() {
    let (dir, repo, plan) = ready(false);
    let root = dir.path();
    let before = fs::read(repo.path().join("index")).unwrap();
    let lock = repo.path().join("index.lock");
    assert_eq!(
        plan.stage_until(root, |p| {
            if p == Phase::Prepared {
                let held = repo.path().join("held");
                fs::rename(&lock, &held).unwrap();
                fs::copy(&held, &lock).unwrap();
            }
            false
        }),
        Err(Pending)
    );
    assert!(lock.is_file());
    assert_eq!(fs::read(repo.path().join("index")).unwrap(), before);
}

#[test]
fn managed_assets_non_documents_and_links_are_refused() {
    for path in [
        "Assets/Readme.txt",
        "ProjectSettings/Pier.md",
        "Library/t.txt",
        ".git/file.md",
        "Packages/doc.md",
        "Design/../notes.md",
        "Docs/escape//a.md",
        "README.meta",
        ".hidden.md",
        "A.prefab",
    ] {
        assert!(!supported(path), "{path}");
    }
    for data in [
        b"<<<<<<< HEAD\nold".as_slice(),
        b"\0",
        b"version https://git-lfs.github.com/spec/v1\n",
    ] {
        assert!(!document(data));
    }
    let (dir, repo, plan) = ready(false);
    let path = dir.path().join("Pier.txt");
    let before = fs::read(repo.path().join("index")).unwrap();
    fs::rename(&path, dir.path().join("target")).unwrap();
    symlink("target", path).unwrap();
    assert_eq!(plan.stage(dir.path()), Err(Unsupported));
    assert_eq!(fs::read(repo.path().join("index")).unwrap(), before);
}
