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

#[test]
fn stale_side_is_reopened_by_path_after_row_moves_and_cannot_reuse_the_old_confirmation() {
    let (dir, repo, old) = ready(true);
    let root = dir.path();
    let mut index = repo.index().unwrap();
    let path = Path::new(old.path());
    let mut changed = index.get_path(path, 3).unwrap();
    changed.id = repo.blob(b"incoming revision two").unwrap();
    index.add(&changed).unwrap();
    // A new unmerged path sorts before the original row.
    let mut earlier = index.get_path(path, 2).unwrap();
    earlier.path = b"Earlier.txt".to_vec();
    index.add(&earlier).unwrap();
    index.write().unwrap();
    let original = fs::read(repo.path().join("index")).unwrap();
    assert_eq!(old.stage(root), Err(Stale));
    let (status, n) = reopen(root, old.branch(), old.head(), old.path()).unwrap();
    assert_eq!(n, 1);
    let items = status.details.unwrap().conflicts.unwrap();
    let latest = &items[n];
    assert_eq!(latest.exact_path(), Some(old.path()));
    let fresh = review(root, old.branch(), old.head(), latest).unwrap();
    assert_ne!(fresh, old);
    assert_eq!(fresh.copy.versions[2].blob, changed.id.to_string());
    assert_eq!(old.stage(root), Err(Stale));
    assert!(matches!(
        reopen(root, old.branch(), old.head(), "Missing.txt"),
        Err(Stale)
    ));
    assert!(matches!(
        reopen(root, "another", old.head(), old.path()),
        Err(Stale)
    ));
    assert!(matches!(
        reopen(root, old.branch(), "wrong", old.path()),
        Err(Stale)
    ));
    assert_eq!(fs::read(repo.path().join("index")).unwrap(), original);
    assert!(super::super::history::scan(root)
        .unwrap()
        .entries
        .is_empty());
}

#[test]
fn interrupted_identity_requires_consistent_index_and_original_blobs_even_after_rehash() {
    for phase in [Phase::Prepared, Phase::Installed] {
        let (dir, repo, plan) = ready(false);
        let root = dir.path();
        assert_eq!(plan.stage_until(root, |at| at == phase), Err(Pending));
        let git = repo.path();
        let index = fs::read(git.join("index")).unwrap();
        let mut note: Journal =
            serde_json::from_slice(&fs::read(git.join(PENDING)).unwrap()).unwrap();
        let folder = git.join(&note.folder);
        let mut manifest: serde_json::Value =
            serde_json::from_slice(&fs::read(folder.join("manifest.json")).unwrap()).unwrap();
        // Even a self-consistent set of replacement checksums cannot prove a
        // forged original that disagrees with its saved index entry.
        let changed = b"bogus";
        fs::write(folder.join("asset-ours.bin"), changed).unwrap();
        manifest["versions"][1]["sha256"] = sha256_hex(changed).into();
        manifest["versions"][1]["blob"] = repo.blob(changed).unwrap().to_string().into();
        let raw = serde_json::to_vec(&manifest).unwrap();
        note.manifest = sha256_hex(&raw);
        fs::write(folder.join("manifest.json"), &raw).unwrap();
        fs::write(
            folder.join("manifest.sha256"),
            format!("{}  manifest.json\n", note.manifest),
        )
        .unwrap();
        let note = serde_json::to_vec(&note).unwrap();
        fs::write(git.join(PENDING), &note).unwrap();
        fs::write(folder.join("resolution.json"), &note).unwrap();
        assert_eq!(interrupted(root), Some(Interrupted::Unknown));
        assert_eq!(plan.stage(root), Err(Pending));
        assert_eq!(fs::read(git.join("index")).unwrap(), index);
    }
}

#[test]
fn an_in_progress_reference_update_cannot_be_mistaken_for_a_stable_branch() {
    let (dir, repo, plan) = ready(true);
    let original = fs::read(repo.path().join("index")).unwrap();
    for rel in [
        "HEAD.lock".to_owned(),
        "packed-refs.lock".to_owned(),
        format!("refs/heads/{}.lock", plan.branch()),
    ] {
        let lock = repo.path().join(rel);
        fs::write(&lock, b"foreign").unwrap();
        assert_eq!(plan.stage(dir.path()), Err(Busy));
        assert_eq!(fs::read(&lock).unwrap(), b"foreign");
        fs::remove_file(lock).unwrap();
    }
    assert_eq!(fs::read(repo.path().join("index")).unwrap(), original);
    assert!(super::super::history::scan(dir.path())
        .unwrap()
        .entries
        .is_empty());
}

// The child creates a brand new Git fixture in a caller-owned private temporary
// directory. Its deliberate exit skips Rust cleanups and is never invoked by
// product code. The parent inspects the surviving files through the public API.
#[test]
fn real_process_exit_before_and_after_index_publication_has_no_replay() {
    const KEY: &str = "MAGS_TEST_RESOLVE_EXIT_BOUNDARY";
    if let Ok(mark) = std::env::var(KEY) {
        let parent = std::env::temp_dir().canonicalize().unwrap();
        assert!(parent
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("mags-stage-exit-"));
        assert_eq!(
            fs::read(parent.join(".mags-disposable")).unwrap(),
            mark.as_bytes()
        );
        let (dir, _repo, plan) = ready(false);
        assert_eq!(
            dir.path().canonicalize().unwrap().parent(),
            Some(parent.as_path())
        );
        let (phase, exit) = match mark.as_str() {
            "prepared" => (Phase::Prepared, 87),
            "installed" => (Phase::Installed, 88),
            _ => panic!("invalid test boundary"),
        };
        let _ = plan.stage_until(dir.path(), |at| {
            if at == phase {
                std::process::exit(exit);
            }
            false
        });
        panic!("did not reach the requested index boundary");
    }
    use crate::gitops::save_review;
    for (mark, exit, expected) in [
        ("prepared", 87, Interrupted::Prepared),
        ("installed", 88, Interrupted::Installed),
    ] {
        let parent = tempfile::Builder::new()
            .prefix("mags-stage-exit-")
            .tempdir()
            .unwrap();
        let scratch = parent.path().canonicalize().unwrap();
        fs::write(scratch.join(".mags-disposable"), mark).unwrap();
        let path = concat!(
            module_path!(),
            "::real_process_exit_before_and_after_index_publication_has_no_replay"
        );
        let exact = path.split_once("::").unwrap().1;
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", exact, "--test-threads=1"])
            .env(KEY, mark)
            .env("TMPDIR", &scratch)
            .env("TEMP", &scratch)
            .env("TMP", &scratch)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_ALLOW_PROTOCOL", "")
            .env("GIT_TERMINAL_PROMPT", "0")
            .current_dir(&scratch)
            .output()
            .unwrap();
        assert_eq!(
            output.status.code(),
            Some(exit),
            "unexpected child result at {mark}: {} {}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        let dirs = fs::read_dir(&scratch)
            .unwrap()
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|ty| ty.is_dir()))
            .map(|e| e.path())
            .collect::<Vec<_>>();
        assert_eq!(dirs.len(), 1);
        let root = &dirs[0];
        let git = root.join(".git");
        let index = fs::read(git.join("index")).unwrap();
        let raw = fs::read(git.join(PENDING)).unwrap();
        let note: Journal = serde_json::from_slice(&raw).unwrap();
        let lock = fs::read(git.join("index.lock")).ok();
        assert_eq!(
            sha256_hex(&index),
            if mark == "prepared" {
                &note.original
            } else {
                &note.candidate
            }
            .as_str()
        );
        assert_eq!(
            lock.as_deref().map(sha256_hex),
            (mark == "prepared").then(|| note.candidate.clone())
        );
        for _ in 0..2 {
            let status = inspect_workspace(root).unwrap();
            assert_eq!(status.head.as_deref(), Some(note.head.as_str()));
            assert_eq!(
                status.conflicts,
                Some(if mark == "prepared" { 1 } else { 0 })
            );
            assert_eq!(status.details.unwrap().interrupted, Some(expected.clone()));
            assert_eq!(
                save_review::prepare(root).err(),
                Some(save_review::Failure::Resolution)
            );
            assert!(matches!(
                reopen(root, &note.branch, &note.head, &note.path),
                Err(Pending)
            ));
            assert_eq!(super::super::history::scan(root).unwrap().entries.len(), 1);
            assert_eq!(fs::read(git.join("index")).unwrap(), index);
            assert_eq!(fs::read(git.join(PENDING)).unwrap(), raw);
            assert_eq!(fs::read(git.join("index.lock")).ok(), lock);
            assert_eq!(fs::read(root.join("Pier.txt")).unwrap(), b"other");
            assert_eq!(fs::read(root.join("Other.txt")).unwrap(), b"other working");
        }
    }
}

const MERGED_TEXT: &str = "Local and incoming\nOne reviewed document.\n";

fn edited_plan(root: &Path, original: &Review) -> Review {
    fs::write(root.join(original.path()), MERGED_TEXT).unwrap();
    assert_eq!(
        review(
            root,
            original.branch(),
            original.head(),
            &original.copy.target
        ),
        Err(Different)
    );
    let plan = review_merge(
        root,
        original.branch(),
        original.head(),
        &original.copy.target,
    )
    .unwrap();
    assert!(plan.edited());
    assert_eq!(plan.sha256(), sha256_hex(MERGED_TEXT.as_bytes()));
    assert_eq!(plan.text(), MERGED_TEXT);
    plan
}

#[test]
fn manual_result_is_inert_until_approved_and_keeps_all_four_versions() {
    let (dir, repo, side) = ready(true);
    let root = dir.path();
    fs::write(root.join(".gitattributes"), "*.txt text eol=lf\n").unwrap();
    let before = fs::read(repo.path().join("index")).unwrap();
    let plan = edited_plan(root, &side);
    let id = Oid::from_str(plan.blob()).unwrap();
    assert!(repo.find_blob(id).is_err());
    assert_eq!(fs::read(repo.path().join("index")).unwrap(), before);
    assert!(super::super::history::scan(root)
        .unwrap()
        .entries
        .is_empty());
    let unrelated = repo
        .index()
        .unwrap()
        .get_path(Path::new("Other.txt"), 0)
        .unwrap()
        .id;
    let receipt = plan.stage(root).unwrap();
    assert_eq!(receipt.blob, plan.blob());
    assert!(interrupted(root).is_none());
    assert_eq!(
        repo.find_blob(id).unwrap().content(),
        MERGED_TEXT.as_bytes()
    );
    let mut index = repo.index().unwrap();
    index.read(true).unwrap();
    assert!(!index.has_conflicts());
    assert_eq!(index.get_path(Path::new(plan.path()), 0).unwrap().id, id);
    assert_eq!(
        index.get_path(Path::new("Other.txt"), 0).unwrap().id,
        unrelated
    );
    assert_eq!(fs::read(root.join("Other.txt")).unwrap(), b"other working");
    assert_eq!(
        fs::read_to_string(root.join(plan.path())).unwrap(),
        MERGED_TEXT
    );
    assert_eq!(
        repo.head().unwrap().target().unwrap().to_string(),
        plan.head()
    );
    let backup = fs::read_dir(repo.path())
        .unwrap()
        .flatten()
        .find(|f| f.file_name().to_string_lossy().starts_with(PREFIX))
        .unwrap()
        .path();
    for (file, bytes) in [
        ("asset-base.bin", "old"),
        ("asset-ours.bin", "local"),
        ("asset-theirs.bin", "other"),
        (MERGED, MERGED_TEXT),
    ] {
        assert_eq!(
            read_file(&backup.join(file), MAX_DOC, true).unwrap(),
            bytes.as_bytes()
        );
    }
    assert_eq!(plan.stage(root), Err(Stale));
}

#[test]
fn manual_result_refuses_markers_lfs_a_side_or_an_edits_race() {
    let (dir, repo, original) = ready(false);
    let root = dir.path();
    let before = fs::read(repo.path().join("index")).unwrap();
    let file = root.join(original.path());
    for body in [
        "old",
        "",
        "  \n",
        "<<<<<<< HEAD\nlocal\n=======\nother\n>>>>>>> main",
        "version https://git-lfs.github.com/spec/v1\noid sha256:abc",
        "bad\0data",
        "unreviewable\u{202e}text",
    ] {
        fs::write(&file, body).unwrap();
        assert_eq!(
            review_merge(
                root,
                original.branch(),
                original.head(),
                &original.copy.target
            ),
            Err(UnsafeMerge)
        );
    }
    for side in ["local", "other"] {
        fs::write(&file, side).unwrap();
        assert_eq!(
            review_merge(
                root,
                original.branch(),
                original.head(),
                &original.copy.target
            ),
            Err(Stale)
        );
    }
    let plan = edited_plan(root, &original);
    fs::write(file, "Someone changed this").unwrap();
    assert_eq!(plan.stage(root), Err(Stale));
    assert!(repo.find_blob(Oid::from_str(plan.blob()).unwrap()).is_err());
    assert_eq!(fs::read(repo.path().join("index")).unwrap(), before);
    assert!(super::super::history::scan(root)
        .unwrap()
        .entries
        .is_empty());
}

#[test]
fn manual_result_rechecks_cached_and_live_attributes_and_never_invokes_a_filter() {
    let (dir, repo, original) = ready(true);
    let root = dir.path();
    let before = fs::read(repo.path().join("index")).unwrap();
    let plan = edited_plan(root, &original);
    let path = root.join(".gitattributes");
    repo.config()
        .unwrap()
        .set_str("filter.blocked.clean", "touch must-not-exist")
        .unwrap();
    for attr in [
        "filter=blocked",
        "filter=lfs",
        "ident",
        "working-tree-encoding=UTF-16",
        "conflict-marker-size=3",
        "merge=custom",
    ] {
        fs::write(&path, format!("*.txt {attr}\n")).unwrap();
        assert_eq!(plan.stage(root), Err(UnsafeMerge));
        assert_eq!(fs::read(repo.path().join("index")).unwrap(), before);
    }
    let mut index = repo.index().unwrap();
    index.add_path(Path::new(".gitattributes")).unwrap();
    index.write().unwrap();
    fs::remove_file(path).unwrap();
    assert_eq!(
        review_merge(
            root,
            original.branch(),
            original.head(),
            &original.copy.target
        ),
        Err(UnsafeMerge)
    );
    assert!(!root.join("must-not-exist").exists());
    assert!(repo.find_blob(Oid::from_str(plan.blob()).unwrap()).is_err());
    assert!(super::super::history::scan(root)
        .unwrap()
        .entries
        .is_empty());
}

#[test]
fn manual_result_lost_acknowledgement_needs_an_intact_fourth_copy() {
    for (phase, expected) in [
        (Phase::Prepared, Interrupted::Prepared),
        (Phase::Installed, Interrupted::Installed),
    ] {
        let (dir, repo, original) = ready(true);
        let root = dir.path();
        let plan = edited_plan(root, &original);
        assert_eq!(plan.stage_until(root, |p| p == phase), Err(Pending));
        let before = fs::read(repo.path().join("index")).unwrap();
        let note: Journal =
            serde_json::from_slice(&fs::read(repo.path().join(PENDING)).unwrap()).unwrap();
        assert_eq!(note.version, 2);
        assert_eq!(interrupted(root), Some(expected));
        fs::write(repo.path().join(note.folder).join(MERGED), "changed").unwrap();
        assert_eq!(interrupted(root), Some(Interrupted::Unknown));
        assert_eq!(plan.stage(root), Err(Pending));
        assert_eq!(fs::read(repo.path().join("index")).unwrap(), before);
    }
}

#[test]
fn archive_reads_exact_merged_bytes_after_the_worktree_moves_without_replaying() {
    let (dir, repo, original) = ready(true);
    let root = dir.path();
    let plan = edited_plan(root, &original);
    let receipt = plan.stage(root).unwrap();
    let index_before = fs::read(repo.path().join("index")).unwrap();
    fs::write(root.join(plan.path()), "later work").unwrap();
    let entry = super::super::history::scan(root).unwrap().entries.remove(0);
    for _ in 0..2 {
        let versions = entry.inspect(root).unwrap();
        assert_eq!(versions.len(), 4);
        let result = &versions[3];
        assert_eq!(result.identity.role, "merged");
        assert_eq!(result.identity.blob, receipt.blob);
        assert_eq!(result.identity.bytes, MERGED_TEXT.len());
        assert_eq!(result.identity.sha256, plan.sha256());
        assert!(result.preview.is_ok());
    }
    assert_eq!(fs::read(root.join(plan.path())).unwrap(), b"later work");
    assert_eq!(fs::read(repo.path().join("index")).unwrap(), index_before);
    assert!(!repo.path().join(PENDING).exists());
}

#[test]
fn archive_withholds_tampered_result_but_keeps_each_independently_verified_original() {
    for target in [MERGED, "resolution.json", BEFORE, AFTER] {
        let (dir, repo, original) = ready(true);
        let root = dir.path();
        let plan = edited_plan(root, &original);
        plan.stage(root).unwrap();
        let entry = super::super::history::scan(root).unwrap().entries.remove(0);
        let folder = fs::read_dir(repo.path())
            .unwrap()
            .flatten()
            .find(|f| f.file_name().to_string_lossy().starts_with(PREFIX))
            .unwrap()
            .path();
        fs::write(folder.join(target), b"changed").unwrap();
        let versions = entry.inspect(root).unwrap();
        assert_eq!(versions.len(), 4);
        assert!(versions[3].preview.is_err(), "{target}");
        assert!(versions[3].identity.blob.is_empty());
        assert!(versions[..3].iter().all(|item| item.preview.is_ok()));
    }
}

#[test]
fn archive_v1_side_resolution_does_not_invent_a_fourth_version() {
    let (dir, _, plan) = ready(true);
    let root = dir.path();
    plan.stage(root).unwrap();
    let versions = super::super::history::scan(root)
        .unwrap()
        .entries
        .remove(0)
        .inspect(root)
        .unwrap();
    assert_eq!(versions.len(), 3);
    assert!(versions.iter().all(|item| item.preview.is_ok()));
}

#[test]
fn interrupted_side_cannot_claim_a_missing_or_substituted_git_blob_even_if_index_and_backup_match()
{
    for phase in [Phase::Prepared, Phase::Installed] {
        for ours in [true, false] {
            let (dir, repo, plan) = ready(ours);
            let root = dir.path();
            assert_eq!(plan.stage_until(root, |p| p == phase), Err(Pending));
            let git = repo.path();
            let index = fs::read(git.join("index")).unwrap();
            let note = fs::read(git.join(PENDING)).unwrap();
            let expected = if phase == Phase::Installed {
                Interrupted::Installed
            } else {
                Interrupted::Prepared
            };
            assert_eq!(interrupted(root), Some(expected.clone()));
            let object = |id: &str| git.join("objects").join(&id[..2]).join(&id[2..]);
            let live = object(plan.blob());
            let retained = git.join("retained-reviewed-version");
            fs::rename(&live, &retained).unwrap();
            assert_eq!(interrupted(root), Some(Interrupted::Unknown));
            // A different valid loose blob of the same length at the selected
            // filename cannot stand in for the reviewed bytes.
            let substituted = repo.blob(b"OTHER").unwrap();
            fs::copy(object(&substituted.to_string()), &live).unwrap();
            assert_eq!(interrupted(root), Some(Interrupted::Unknown));
            assert_eq!(plan.stage(root), Err(Pending));
            assert_eq!(fs::read(git.join("index")).unwrap(), index);
            assert_eq!(fs::read(git.join(PENDING)).unwrap(), note);
            assert_eq!(
                fs::read(root.join(plan.path())).unwrap(),
                plan.text().as_bytes()
            );
            assert_eq!(super::super::history::scan(root).unwrap().entries.len(), 1);
            fs::rename(retained, live).unwrap();
            assert_eq!(interrupted(root), Some(expected));
        }
    }
}

#[test]
fn interruption_link_reopens_only_the_exact_private_result_without_index_or_lock_writes() {
    use super::super::history;
    for phase in [Phase::Prepared, Phase::Installed] {
        for role in ["ours", "theirs", "merged"] {
            let (dir, repo, original) = ready(role != "theirs");
            let root = dir.path();
            let plan = if role == "merged" {
                edited_plan(root, &original)
            } else {
                original
            };
            let other = plan.copy.export().unwrap();
            assert_eq!(plan.stage_until(root, |p| p == phase), Err(Pending));
            let stored = fs::read(repo.path().join(PENDING)).unwrap();
            let index = fs::read(repo.path().join("index")).unwrap();
            let lock = fs::read(repo.path().join("index.lock")).ok();
            let work = fs::read(root.join(plan.path())).unwrap();
            let current = inspect_workspace(root).unwrap().details.unwrap();
            let proof = current.interruption_proof.unwrap();
            assert_eq!(current.interrupted, Some(proof.state.clone()));
            assert_eq!(proof.candidate_lock, phase == Phase::Prepared);
            assert_eq!(proof.blob, plan.blob());
            assert_eq!(proof.working_sha256, plan.sha256());
            assert_eq!(proof.path, plan.path());
            assert_eq!(proof.manifest, other.sha256());
            assert_eq!(
                sha256_hex(&index),
                if proof.candidate_lock {
                    proof.original_index.clone()
                } else {
                    proof.reviewed_index.clone()
                }
            );
            let catalog = history::scan(root).unwrap();
            assert_eq!(catalog.entries.len(), 2);
            let duplicate = catalog.position_for_receipt(&other).unwrap();
            for _ in 0..2 {
                let at = catalog.position_for_interruption(root, &proof).unwrap();
                assert_ne!(at, duplicate);
                let data = catalog.entries[at].inspect(root).unwrap();
                let matching: Vec<_> = data
                    .iter()
                    .filter(|v| {
                        v.identity.stage != 1
                            && v.identity.blob == proof.blob
                            && v.identity.sha256 == proof.working_sha256
                            && v.preview.is_ok()
                    })
                    .collect();
                assert_eq!(matching.len(), 1);
                assert_eq!(matching[0].identity.role, role);
            }
            assert_eq!(stored, fs::read(repo.path().join(PENDING)).unwrap());
            assert_eq!(index, fs::read(repo.path().join("index")).unwrap());
            assert_eq!(lock, fs::read(repo.path().join("index.lock")).ok());
            assert_eq!(work, fs::read(root.join(plan.path())).unwrap());
        }
    }
}

#[test]
fn interruption_link_withholds_stale_or_damaged_evidence_without_selecting_another_copy() {
    use super::super::history;
    for change in 0..6 {
        let (dir, repo, plan) = ready(true);
        let root = dir.path();
        let other = plan.copy.export().unwrap();
        assert_eq!(
            plan.stage_until(root, |p| p == Phase::Installed),
            Err(Pending)
        );
        let index = fs::read(repo.path().join("index")).unwrap();
        let proof = interruption(root).1.unwrap();
        let catalog = history::scan(root).unwrap();
        let at = catalog.position_for_interruption(root, &proof).unwrap();
        let folder = repo.path().join(&proof.folder);
        match change {
            0 => fs::write(folder.join("resolution.json"), "changed").unwrap(),
            1 => fs::write(folder.join("asset-ours.bin"), "changed").unwrap(),
            2 => fs::rename(&folder, repo.path().join("retained-other-copy")).unwrap(),
            3 => fs::write(root.join(plan.path()), "new user edits").unwrap(),
            4 => fs::write(repo.path().join("index.lock"), "another operation").unwrap(),
            _ => {
                let tip = repo.head().unwrap().peel_to_commit().unwrap();
                repo.branch("same-tip", &tip, false).unwrap();
                repo.set_head("refs/heads/same-tip").unwrap();
            }
        }
        let (state, evidence) = interruption(root);
        assert_eq!(state, Some(Interrupted::Unknown));
        assert!(evidence.is_none());
        assert_eq!(
            catalog.position_for_interruption(root, &proof),
            Err(history::Issue::Replaced)
        );
        assert_ne!(catalog.position_for_receipt(&other).unwrap(), at);
        assert_eq!(plan.stage(root), Err(Pending));
        assert_eq!(index, fs::read(repo.path().join("index")).unwrap());
    }
}
