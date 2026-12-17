use super::*;
use crate::worktree::{git, tests::init_repo};

const SOURCE: &str = "Assets/_Project/Scripts/A.cs";

fn changed() -> (tempfile::TempDir, Preview) {
    let dir = init_repo();
    fs::write(dir.path().join(SOURCE), "new content\n").unwrap();
    let plan = prepare(dir.path()).unwrap();
    (dir, plan)
}

#[test]
fn lost_acknowledgements_never_replay_or_drop_a_pending_lock() {
    for (when, report, count) in [
        (Phase::Prepared, Failure::Prepared, "1"),
        (Phase::RefUpdated, Failure::Advanced, "2"),
        (Phase::IndexPersisted, Failure::Persisted, "2"),
    ] {
        let (dir, plan) = changed();
        let root = dir.path();
        let gitdir = root.join(".git");
        let pending = gitdir.join("mags-save.pending");
        let old = fs::read(gitdir.join("index")).unwrap();
        assert_eq!(
            plan.commit_until(root, |phase| phase == when),
            Err(Failure::Inspect)
        );
        assert_eq!(fs::read(pending.join("before.index")).unwrap(), old);
        let next = fs::read(pending.join("candidate.index")).unwrap();
        assert_ne!(next, old);
        let expected = if when == Phase::IndexPersisted {
            &next
        } else {
            &old
        };
        let lock = gitdir.join("index.lock");
        let receipt: serde_json::Value =
            serde_json::from_slice(&fs::read(pending.join("candidate.json")).unwrap()).unwrap();
        assert_eq!(receipt["parent"], plan.head());
        assert_eq!(receipt["tree"], plan.tree());
        assert_eq!(receipt["before_sha256"], crate::golden::sha256_hex(&old));
        assert_eq!(receipt["after_sha256"], crate::golden::sha256_hex(&next));
        for _ in 0..2 {
            assert_eq!(prepare(root).err(), Some(report));
            assert_eq!(plan.commit(root), Err(report));
            assert_eq!(
                git(root, &["rev-list", "--count", "HEAD"]).unwrap().trim(),
                count
            );
            assert_eq!(&fs::read(gitdir.join("index")).unwrap(), expected);
            if when == Phase::IndexPersisted {
                assert!(!lock.exists());
            } else {
                assert_eq!(fs::read(&lock).unwrap(), next);
            }
        }
        fs::write(pending.join("candidate.index"), "modified externally").unwrap();
        assert_eq!(prepare(root).err(), Some(Failure::Inspect));
        assert_eq!(&fs::read(gitdir.join("index")).unwrap(), expected);
    }
}

#[test]
fn replaced_lock_even_with_identical_bytes_is_never_installed_or_unlinked() {
    for when in [Phase::Prepared, Phase::RefUpdated] {
        let (dir, plan) = changed();
        let root = dir.path();
        let gitdir = root.join(".git");
        let old = fs::read(gitdir.join("index")).unwrap();
        let lock = gitdir.join("index.lock");
        let theirs = gitdir.join("other.index");
        let result = plan.commit_until(root, |phase| {
            if phase == when {
                fs::rename(&lock, &theirs).unwrap();
                fs::copy(&theirs, &lock).unwrap();
            }
            false
        });
        assert_eq!(result, Err(Failure::Inspect));
        assert_eq!(fs::read(&lock).unwrap(), fs::read(&theirs).unwrap());
        assert_eq!(fs::read(gitdir.join("index")).unwrap(), old);
        assert!(gitdir.join("mags-save.pending/candidate.json").exists());
        let head = git(root, &["rev-parse", "HEAD"]).unwrap();
        assert_eq!(head.trim() == plan.head(), when == Phase::Prepared);
    }
}

#[test]
fn unknown_or_incomplete_journal_blocks_both_entry_points() {
    let (dir, plan) = changed();
    let root = dir.path();
    let gitdir = root.join(".git");
    let pending = gitdir.join("mags-save.pending");
    fs::create_dir(&pending).unwrap();
    fs::write(pending.join("source.json"), "partial").unwrap();
    fs::write(gitdir.join("index.lock"), b"unrelated").unwrap();
    assert_eq!(prepare(root).err(), Some(Failure::Inspect));
    assert_eq!(plan.commit(root), Err(Failure::Inspect));
    assert_eq!(fs::read(gitdir.join("index.lock")).unwrap(), b"unrelated");
    assert_eq!(fs::read(pending.join("source.json")).unwrap(), b"partial");
}

#[test]
fn untrusted_helpers_are_denied_before_preview_and_rechecked_on_confirmation() {
    for (key, value) in [
        ("filter.custom.clean", "touch executed; cat"),
        ("filter.lfs.process", "touch executed"),
        ("lfs.extension.foo.clean", "touch executed; cat"),
        ("lfs.storage", "../linked-storage"),
    ] {
        let (dir, plan) = changed();
        let root = dir.path();
        let original = fs::read(root.join(".git/index")).unwrap();
        git(root, &["config", key, value]).unwrap();
        fs::write(root.join(".gitattributes"), "*.cs filter=custom\n").unwrap();
        assert_eq!(prepare(root).err(), Some(Failure::Helper));
        assert_eq!(plan.commit(root), Err(Failure::Helper));
        assert!(!root.join("executed").exists());
        assert!(!root.join(".git/index.lock").exists());
        assert!(!root.join(".git/mags-save.pending").exists());
        assert_eq!(fs::read(root.join(".git/index")).unwrap(), original);
        assert_eq!(
            git(root, &["rev-parse", "HEAD"]).unwrap().trim(),
            plan.head()
        );
    }
}

#[test]
fn unknown_attributes_do_not_silently_commit_unfiltered_bytes() {
    let dir = init_repo();
    let root = dir.path();
    fs::write(root.join(".gitattributes"), "*.raw filter=unknown\n").unwrap();
    fs::write(root.join("untrusted.raw"), [0, 2, 4]).unwrap();
    assert_eq!(prepare(root).err(), Some(Failure::Helper));
}

#[cfg(unix)]
#[test]
fn monitor_and_external_diff_are_not_dispatched_by_review() {
    use std::os::unix::fs::PermissionsExt;
    let dir = init_repo();
    let root = dir.path();
    let helper = root.join(".git/helper");
    fs::write(&helper, "#!/bin/sh\ntouch helper-ran\nexit 1\n").unwrap();
    fs::set_permissions(&helper, fs::Permissions::from_mode(0o755)).unwrap();
    for k in ["core.fsmonitor", "diff.external", "diff.preview.textconv"] {
        git(root, &["config", k, helper.to_str().unwrap()]).unwrap();
    }
    fs::write(root.join(".gitattributes"), "*.cs diff=preview\n").unwrap();
    fs::write(root.join(SOURCE), "new content\n").unwrap();
    let plan = prepare(root).unwrap();
    assert!(!root.join("helper-ran").exists());
    assert_eq!(plan.files().len(), 2);
}

#[test]
#[ignore = "requires a local Git LFS binary"]
fn real_lfs_is_private_until_exact_verified_confirmation() {
    assert!(studio_proc::Tool::GitLfs.resolve(None).is_some());
    for corrupt in [false, true] {
        let dir = init_repo();
        let root = dir.path();
        for (k, v) in [
            ("filter.lfs.clean", "git-lfs clean -- %f"),
            ("filter.lfs.process", "git-lfs filter-process"),
            ("filter.lfs.required", "true"),
        ] {
            git(root, &["config", k, v]).unwrap();
        }
        fs::write(
            root.join(".gitattributes"),
            "*.glb filter=lfs diff=lfs merge=lfs -text\n",
        )
        .unwrap();
        git(root, &["add", ".gitattributes"]).unwrap();
        let payload = b"local model\x00review me";
        let oid = crate::golden::sha256_hex(payload);
        let asset = root.join("Untracked model.glb");
        fs::write(&asset, payload).unwrap();
        let target = root
            .join(".git/lfs/objects")
            .join(&oid[..2])
            .join(&oid[2..4])
            .join(&oid);
        let plan = prepare(root).unwrap();
        assert!(!target.exists());
        if corrupt {
            fs::create_dir_all(target.parent().unwrap()).unwrap();
            fs::write(&target, b"bad").unwrap();
            assert_eq!(plan.commit(root), Err(Failure::Changed));
            assert_eq!(fs::read(&target).unwrap(), b"bad");
            assert_eq!(
                git(root, &["rev-parse", "HEAD"]).unwrap().trim(),
                plan.head()
            );
        } else {
            let id = plan.commit(root).unwrap();
            assert_eq!(git(root, &["rev-parse", "HEAD"]).unwrap().trim(), id);
            assert_eq!(fs::read(&target).unwrap(), payload);
            assert_eq!(fs::read(&asset).unwrap(), payload);
            let ptr = git(root, &["show", "HEAD:Untracked model.glb"]).unwrap();
            assert_eq!(
                super::super::inspection::lfs_pointer(ptr.as_bytes()),
                Some((oid.as_str(), payload.len() as u64))
            );
        }
    }
}

#[test]
fn already_staged_cache_tree_can_be_committed_without_false_interruption() {
    let dir = init_repo();
    let root = dir.path();
    fs::write(root.join(SOURCE), "fully staged\n").unwrap();
    git(root, &["add", SOURCE]).unwrap();
    let tree = git(root, &["write-tree"]).unwrap();
    let plan = prepare(root).unwrap();
    assert_eq!(plan.tree(), tree.trim());
    assert!(plan.files().iter().all(|f| f.staged));
    let receipt = plan.commit(root).unwrap();
    assert_eq!(git(root, &["rev-parse", "HEAD"]).unwrap().trim(), receipt);
    assert!(!root.join(".git/index.lock").exists());
    assert!(!root.join(".git/mags-save.pending").exists());
    assert!(git(root, &["status", "--porcelain"]).unwrap().is_empty());
}

#[test]
fn reviewed_publication_requires_exact_commit_branch_and_clean_files() {
    let (dir, plan) = changed();
    let root = dir.path();
    assert_eq!(plan.require_published(root, plan.head()), Err(Failure::Changed));
    let id = plan.commit(root).unwrap();
    plan.require_published(root, &id).unwrap();
    let other = init_repo();
    assert_eq!(plan.require_published(other.path(), &id), Err(Failure::Changed));
    fs::write(root.join(SOURCE), "new Content\n").unwrap();
    assert_eq!(plan.require_published(root, &id), Err(Failure::Changed));
    fs::write(root.join(SOURCE), "new content\n").unwrap();
    git(root, &["checkout", "-qb", "elsewhere"]).unwrap();
    assert_eq!(plan.require_published(root, &id), Err(Failure::Changed));
    assert_eq!(git(root, &["rev-parse", "HEAD"]).unwrap().trim(), id);
}

#[test]
fn replacing_a_file_at_the_same_count_and_size_cannot_sneak_into_a_save() {
    let dir = init_repo();
    let root = dir.path();
    let original = root.join("Original.txt");
    fs::write(&original, "alpha\n").unwrap();
    let plan = prepare(root).unwrap();
    let index = fs::read(root.join(".git/index")).unwrap();
    fs::rename(&original, root.join("Replaced.txt")).unwrap();
    assert_eq!(plan.commit(root), Err(Failure::Changed));
    fs::rename(root.join("Replaced.txt"), &original).unwrap();
    fs::write(original, "bravo\n").unwrap();
    assert_eq!(plan.commit(root), Err(Failure::Changed));
    assert_eq!(fs::read(root.join(".git/index")).unwrap(), index);
    assert_eq!(git(root, &["rev-parse", "HEAD"]).unwrap().trim(), plan.head());
}
