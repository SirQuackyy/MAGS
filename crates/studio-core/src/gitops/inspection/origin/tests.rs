use super::super::inspect_workspace;
use super::*;
use git2::{Signature, Time};
use std::{fs, os::unix::fs::symlink};

const BRANCH: &str = "refs/heads/pier";
const TRACKED: &str = "refs/remotes/origin/pier";

fn commit(repo: &Repository, title: &str, parents: &[Oid]) -> Oid {
    let who = Signature::new(
        "Workspace Lab",
        "studio@example.invalid",
        &Time::new(123456, 0),
    )
    .unwrap();
    let mut b = repo.treebuilder(None).unwrap();
    b.insert("Beacon.txt", repo.blob(title.as_bytes()).unwrap(), 0o100644)
        .unwrap();
    let tree = repo.find_tree(b.write().unwrap()).unwrap();
    let commits: Vec<_> = parents
        .iter()
        .map(|oid| repo.find_commit(*oid).unwrap())
        .collect();
    repo.commit(
        None,
        &who,
        &who,
        title,
        &tree,
        &commits.iter().collect::<Vec<_>>(),
    )
    .unwrap()
}

struct Pair {
    local: Repository,
    bare: Repository,
    root: PathBuf,
    path: PathBuf,
    base: Oid,
    _tmp: tempfile::TempDir,
}
impl Pair {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let parent = tmp.path().canonicalize().unwrap();
        let root = parent.join("Workspace");
        let path = parent.join("origin.git");
        let local = Repository::init(&root).unwrap();
        let bare = Repository::init_bare(&path).unwrap();
        let base = commit(&local, "Pier", &[]);
        assert_eq!(commit(&bare, "Pier", &[]), base);
        for repo in [&local, &bare] {
            repo.reference(BRANCH, base, true, "fixture").unwrap();
            repo.set_head(BRANCH).unwrap();
        }
        local
            .remote("origin", &format!("file://{}", path.display()))
            .unwrap();
        local.reference(TRACKED, base, true, "fixture").unwrap();
        local
            .find_branch("pier", BranchType::Local)
            .unwrap()
            .set_upstream(Some("origin/pier"))
            .unwrap();
        fs::write(root.join("Unsaved.txt"), "Keep this draft").unwrap();
        let mut index = local.index().unwrap();
        index.add_path(Path::new("Unsaved.txt")).unwrap();
        index.write().unwrap();
        Self {
            local,
            bare,
            root,
            path,
            base,
            _tmp: tmp,
        }
    }

    fn plan(&self) -> OriginReview {
        inspect_workspace(&self.root)
            .unwrap()
            .details
            .unwrap()
            .origin
            .unwrap()
    }

    fn advance(&self, name: &str) -> Oid {
        let base = self.bare.find_reference(BRANCH).unwrap().target().unwrap();
        let id = commit(&self.bare, name, &[base]);
        self.bare.reference(BRANCH, id, true, "fixture").unwrap();
        id
    }
}

fn tree(path: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut files = std::collections::BTreeMap::new();
    for e in fs::read_dir(path).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            files.extend(tree(&p));
        } else {
            files.insert(p.clone(), fs::read(p).unwrap());
        }
    }
    files
}

#[test]
fn equal_cached_branch_can_see_new_origin_commits_without_changing_either_repository() {
    let p = Pair::new();
    let view = inspect_workspace(&p.root).unwrap();
    assert_eq!(view.upstream, Some((0, 0)));
    let details = view.details.unwrap();
    assert!(details.transfer.is_none());
    let plan = details.origin.unwrap();
    assert_eq!(plan.preview(&p.root).unwrap().linear_ahead, Some(0));
    assert!(!format!("{plan:?}").contains(p.root.parent().unwrap().to_str().unwrap()));
    let first = p.advance("Ferry");
    let second = p.advance("Beacon");
    assert!(!p.local.odb().unwrap().exists(second));
    let before = tree(p.root.parent().unwrap());
    let result = plan.preview(&p.root).unwrap();
    assert_eq!(result.linear_ahead, Some(2));
    assert_eq!(result.tip, second.to_string());
    assert_eq!(
        result.recent,
        vec![
            (second.to_string(), "Beacon".into()),
            (first.to_string(), "Ferry".into())
        ]
    );
    assert_eq!(before, tree(p.root.parent().unwrap()));
    assert!(!p.local.odb().unwrap().exists(second));
}

#[test]
fn no_automatic_probe_and_no_pruning_or_guess_when_source_branch_is_missing() {
    let p = Pair::new();
    let plan = p.plan();
    p.bare.find_reference(BRANCH).unwrap().delete().unwrap();
    assert_eq!(p.plan(), plan);
    assert_eq!(plan.preview(&p.root), Err(OriginIssue::Missing));
    assert_eq!(
        p.local.find_reference(TRACKED).unwrap().target(),
        Some(p.base)
    );
    fs::rename(&p.path, p.path.with_extension("parked")).unwrap();
    assert_eq!(p.plan(), plan);
    assert!(plan.preview(&p.root).is_err());
}

#[test]
fn stale_ref_or_binding_during_read_rejects_all_results() {
    for which in 0..5 {
        let p = Pair::new();
        let review = p.plan();
        let local = commit(&p.local, "Local", &[p.base]);
        let result = review.read(&p.root, || match which {
            0 => {
                p.local.reference(BRANCH, local, true, "fixture").unwrap();
            }
            1 => {
                p.local.reference(TRACKED, local, true, "fixture").unwrap();
            }
            2 => {
                p.advance("Late update");
            }
            3 => {
                p.local
                    .remote_set_url("origin", p.path.to_str().unwrap())
                    .unwrap();
            }
            _ => {
                p.local.set_head_detached(p.base).unwrap();
            }
        });
        assert_eq!(result, Err(OriginIssue::Changed), "{which}");
    }
}

#[test]
fn same_ref_and_basename_are_insufficient_for_project_or_replaced_bare_identity() {
    let p = Pair::new();
    let other = Pair::new();
    let review = p.plan();
    assert_eq!(review.preview(&other.root), Err(OriginIssue::Changed));
    let result = review.read(&p.root, || {
        fs::rename(&p.path, p.path.with_extension("retained")).unwrap();
        fs::rename(&other.path, &p.path).unwrap();
    });
    assert_eq!(result, Err(OriginIssue::Changed));
}

#[test]
fn rejects_nonlocal_ambiguous_or_custom_origin_bindings_and_redirections() {
    let p = Pair::new();
    for url in [
        "https://example.invalid/repo",
        "git@example.invalid:x",
        "file://server/path",
        "file:////host/a",
        "/some/other/place.git",
        "origin.git",
        "../../origin",
        "/tmp/%2e%2e",
        "/tmp/repo.git?helper=1",
        "ext::reject",
        "file:///a/../b",
    ] {
        assert!(source(&p.root, url).is_none());
    }
    let original = p.path.to_str().unwrap();
    assert_eq!(source(&p.root, original), Some(p.path.clone()));
    let cfg = p.local.path().join("config");
    let clean = fs::read_to_string(&cfg).unwrap();
    for extra in [
        "[remote \"origin\"]\nurl = OTHER\n",
        "[remote \"origin\"]\nfetch = +refs/tags/*:refs/tags/*\n",
        "[url \"https://example.invalid\"]\ninsteadOf = file://\n",
        "[branch \"pier\"]\nmerge = refs/heads/other\n",
    ] {
        fs::write(&cfg, format!("{clean}\n{extra}")).unwrap();
        let repo = Repository::open(&p.root).unwrap();
        assert_eq!(prepare(&repo), None, "{extra}");
    }
}

#[test]
fn rejects_symbolic_remote_head_aliases_linked_paths_and_alternates() {
    for case in 0..3 {
        let p = Pair::new();
        let review = p.plan();
        match case {
            0 => {
                p.bare
                    .reference("refs/heads/elsewhere", p.base, true, "fixture")
                    .unwrap();
                p.bare
                    .reference_symbolic(BRANCH, "refs/heads/elsewhere", true, "fixture")
                    .unwrap();
            }
            1 => {
                let other = p.path.with_extension("original");
                fs::rename(&p.path, &other).unwrap();
                symlink(other, &p.path).unwrap();
            }
            _ => {
                fs::write(p.path.join("objects/info/alternates"), b"../objects").unwrap();
            }
        }
        assert_eq!(
            review.preview(&p.root),
            Err(OriginIssue::Unsupported),
            "{case}"
        );
    }
}

#[test]
fn merge_or_history_limit_never_claims_a_linear_update() {
    let p = Pair::new();
    let review = p.plan();
    let fork = commit(&p.bare, "Alternative", &[p.base]);
    let tip = p.advance("Next");
    let merge = commit(&p.bare, "Merge", &[tip, fork]);
    p.bare.reference(BRANCH, merge, true, "fixture").unwrap();
    assert_eq!(review.preview(&p.root).unwrap().linear_ahead, None);
    for i in 0..33 {
        p.advance(&format!("Commit {i}"));
    }
    let snapshot = review.preview(&p.root).unwrap();
    assert_eq!(snapshot.linear_ahead, None);
    assert_eq!(snapshot.recent.len(), 4);
}

#[test]
fn foreign_storage_and_unverified_commit_bytes_never_enter_an_origin_receipt() {
    for case in 0..6 {
        let p = Pair::new();
        let review = p.plan();
        let id = p.advance("Reviewed");
        let object = |id: Oid| {
            let hex = id.to_string();
            p.path.join("objects").join(&hex[..2]).join(&hex[2..])
        };
        let tip = object(id);
        let target = p.root.join("payload");
        match case {
            0 => {
                fs::rename(&tip, &target).unwrap();
                symlink(&target, &tip).unwrap();
            }
            1 => {
                symlink(&tip, p.path.join("objects/pack/foreign.pack")).unwrap();
            }
            2 => {
                let config = p.path.join("config");
                let source = fs::read_to_string(&config).unwrap();
                fs::write(config, format!("{source}\n[ InClUdE ]\npath = extra\n")).unwrap();
            }
            3 => {
                fs::write(p.path.join("objects/pack/file.promisor"), b"").unwrap();
            }
            4 => {
                let result = review.read(&p.root, || {
                    fs::rename(&tip, &target).unwrap();
                    fs::copy(object(p.base), &tip).unwrap();
                });
                assert_eq!(result, Err(OriginIssue::Changed));
                continue;
            }
            _ => {
                // Replace the reviewed commit's compressed bytes without
                // changing either the branch tip or the object's filename.
                fs::rename(&tip, &target).unwrap();
                fs::copy(object(p.base), &tip).unwrap();
            }
        }
        let rejected = review.preview(&p.root);
        assert!(
            matches!(
                rejected,
                Err(OriginIssue::Unsupported | OriginIssue::Unreadable)
            ),
            "{case}"
        );
    }
}

fn replace_tree(p: &Pair, tree_id: Oid) -> Oid {
    let who = Signature::now("Workspace Lab", "studio@example.invalid").unwrap();
    let base = p.bare.find_commit(p.base).unwrap();
    let tree = p.bare.find_tree(tree_id).unwrap();
    p.bare
        .commit(Some(BRANCH), &who, &who, "Tree change", &tree, &[&base])
        .unwrap()
}

#[test]
fn verified_origin_reports_one_net_modified_file_and_both_local_edits_without_importing_objects() {
    use super::super::LocalRisk;
    let p = Pair::new();
    let file = p.root.join("Beacon.txt");
    fs::write(&file, "Staged edit").unwrap();
    let mut index = p.local.index().unwrap();
    index.add_path(Path::new("Beacon.txt")).unwrap();
    index.write().unwrap();
    fs::write(&file, "Working changes stay local").unwrap();
    let plan = p.plan();
    p.advance("Ferry");
    let tip = p.advance("Beacon");
    let before = tree(p.root.parent().unwrap());
    let result = plan.preview(&p.root).unwrap();
    assert_eq!(result.linear_ahead, Some(2));
    let files = result.changes.unwrap();
    assert_eq!(files.len(), 1);
    let f = &files[0];
    assert_eq!(f.path, "Beacon.txt");
    assert_eq!(f.change, "Modified");
    assert_eq!(f.risk.file, LocalRisk::StagedAndWorking);
    assert_eq!(f.risk.companion, None);
    let version = |id| {
        let tree = p.bare.find_commit(id).unwrap().tree().unwrap();
        let entry = tree.get_name("Beacon.txt").unwrap();
        Some((0o100644, entry.id().to_string()))
    };
    assert_eq!(f.before, version(p.base));
    assert_eq!(f.after, version(tip));
    assert_eq!(before, tree(p.root.parent().unwrap()));
    assert!(!p.local.odb().unwrap().exists(tip));
}

#[test]
fn incoming_asset_flags_an_edited_meta_without_following_filters_or_external_tools() {
    use super::super::LocalRisk;
    let p = Pair::new();
    let mut assets = p.bare.treebuilder(None).unwrap();
    let mut top = p.bare.treebuilder(None).unwrap();
    assets
        .insert("Beacon.png", p.bare.blob(b"candidate").unwrap(), 0o100644)
        .unwrap();
    top.insert("Assets", assets.write().unwrap(), 0o040000)
        .unwrap();
    replace_tree(&p, top.write().unwrap());
    fs::create_dir(p.root.join("Assets")).unwrap();
    let meta = Path::new("Assets/Beacon.png.meta");
    fs::write(p.root.join(meta), "staged settings").unwrap();
    let mut index = p.local.index().unwrap();
    index.add_path(meta).unwrap();
    index.write().unwrap();
    fs::write(p.root.join(meta), "private import settings").unwrap();
    fs::write(p.root.join(".gitattributes"), "*.meta filter=fixture\n").unwrap();
    p.local
        .config()
        .unwrap()
        .set_str(
            "filter.fixture.clean",
            "mags-invalid-filter-should-never-run",
        )
        .unwrap();
    let plan = p.plan();
    let before = tree(p.root.parent().unwrap());
    let changes = plan.preview(&p.root).unwrap().changes.unwrap();
    assert_eq!(changes.len(), 2);
    let asset = changes
        .iter()
        .find(|f| f.path == "Assets/Beacon.png")
        .unwrap();
    assert_eq!(asset.change, "Added");
    assert_eq!(asset.risk.companion, Some(LocalRisk::StagedAndWorking));
    assert!(changes
        .iter()
        .any(|f| f.path == "Beacon.txt" && f.change == "Deleted"));
    assert_eq!(before, tree(p.root.parent().unwrap()));
}

#[test]
fn net_zero_and_non_linear_or_rebound_heads_are_distinct() {
    let p = Pair::new();
    let plan = p.plan();
    assert!(plan.preview(&p.root).unwrap().changes.is_none());
    let first = p.advance("Ferry");
    p.advance("Pier");
    let restored = plan.preview(&p.root).unwrap();
    assert_eq!(restored.linear_ahead, Some(2));
    assert_eq!(restored.changes, Some(Vec::new()));
    let other = commit(&p.local, "Local fork", &[p.base]);
    p.local.reference(BRANCH, other, true, "fixture").unwrap();
    assert_eq!(plan.preview(&p.root), Err(OriginIssue::Changed));
    assert!(p.plan().preview(&p.root).unwrap().changes.is_none());
    p.local.reference(BRANCH, p.base, true, "fixture").unwrap();
    let fork = commit(&p.bare, "Other history", &[]);
    let merge = commit(&p.bare, "Merge", &[first, fork]);
    p.bare.reference(BRANCH, merge, true, "fixture").unwrap();
    assert!(p.plan().preview(&p.root).unwrap().changes.is_none());
}

#[test]
fn unsupported_tree_entries_or_limits_do_not_publish_a_partial_list() {
    for case in 0..4 {
        let p = Pair::new();
        let mut builder = p.bare.treebuilder(None).unwrap();
        let file = p.bare.blob(b"sample").unwrap();
        builder.insert("A", file, 0o100644).unwrap();
        match case {
            0 => {
                builder.insert("link", file, 0o120000).unwrap();
            }
            1 => {
                builder.insert("a", file, 0o100644).unwrap();
            }
            2 => {
                builder.insert("hidden\nname", file, 0o100644).unwrap();
            }
            _ => {
                for n in 0..33 {
                    builder.insert(format!("path-{n}"), file, 0o100644).unwrap();
                }
            }
        }
        replace_tree(&p, builder.write().unwrap());
        let result = p.plan().preview(&p.root).unwrap();
        assert_eq!(result.linear_ahead, Some(1));
        assert!(result.changes.is_none(), "case {case}");
    }
}

#[test]
fn late_origin_tree_replacement_or_local_risk_change_retires_the_whole_receipt() {
    for case in 0..3 {
        let p = Pair::new();
        let plan = p.plan();
        let id = p.advance("New file contents");
        let tree_object = |id| {
            let hex = p.bare.find_commit(id).unwrap().tree_id().to_string();
            p.path.join("objects").join(&hex[..2]).join(&hex[2..])
        };
        let tip = tree_object(id);
        let result = plan.read(&p.root, || match case {
            0 => {
                // Loose Git objects are read-only. Replace the directory entry
                // without opening the old object for writing or chmodding it.
                let replacement = p.path.join("replacement-tree");
                fs::copy(tree_object(p.base), &replacement).unwrap();
                fs::rename(replacement, &tip).unwrap();
            }
            1 => {
                let linked = p.path.join("retained-tree");
                fs::rename(&tip, &linked).unwrap();
                symlink(&linked, &tip).unwrap();
            }
            _ => fs::write(p.local.path().join("mags-save.pending"), b"paused").unwrap(),
        });
        assert_eq!(result, Err(OriginIssue::Changed), "case {case}");
    }
}

fn already_fetched() -> (Pair, Oid, Oid) {
    let p = Pair::new();
    let first = p.advance("Ferry");
    let last = p.advance("Beacon");
    assert_eq!(first, commit(&p.local, "Ferry", &[p.base]));
    assert_eq!(last, commit(&p.local, "Beacon", &[first]));
    p.local.reference(TRACKED, last, true, "fixture").unwrap();
    (p, first, last)
}

#[test]
fn pull_can_be_two_commits_behind_even_when_fetch_is_current() {
    use super::super::LocalRisk;
    let (p, _, last) = already_fetched();
    let file = p.root.join("Beacon.txt");
    fs::write(&file, "Staged edit").unwrap();
    let mut index = p.local.index().unwrap();
    index.add_path(Path::new("Beacon.txt")).unwrap();
    index.write().unwrap();
    fs::write(&file, "Unsaved other edit").unwrap();
    let plan = p.plan();
    let before = tree(p.root.parent().unwrap());
    let preview = plan.preview(&p.root).unwrap();
    assert_eq!(plan.cached, last.to_string());
    assert_eq!(preview.linear_ahead, Some(0));
    assert!(preview.changes.is_none() && preview.recent.is_empty());
    let pull = preview.pull.unwrap();
    assert_eq!(pull.commits, 2);
    let files = pull.files.unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "Beacon.txt");
    assert_eq!(files[0].risk.file, LocalRisk::StagedAndWorking);
    let version = |id| {
        let tree = p.bare.find_commit(id).unwrap().tree().unwrap();
        let entry = tree.get_name("Beacon.txt").unwrap();
        Some((0o100644, entry.id().to_string()))
    };
    assert_eq!(files[0].before, version(p.base));
    assert_eq!(files[0].after, version(last));
    assert_eq!(before, tree(p.root.parent().unwrap()));
}

#[test]
fn pull_uses_checkout_not_cache_when_origin_advanced_again() {
    let (p, first, _) = already_fetched();
    let tip = p.advance("Light");
    p.local.reference(BRANCH, first, true, "fixture").unwrap();
    let plan = p.plan();
    let before = tree(p.root.parent().unwrap());
    let preview = plan.preview(&p.root).unwrap();
    assert_eq!(preview.linear_ahead, Some(1));
    assert!(preview.changes.is_none());
    assert_eq!(preview.recent, vec![(tip.to_string(), "Light".into())]);
    let pull = preview.pull.unwrap();
    assert_eq!(pull.commits, 2);
    let files = pull.files.unwrap();
    let old = p.local.find_commit(first).unwrap().tree().unwrap();
    let id = old.get_name("Beacon.txt").unwrap().id();
    assert_eq!(files[0].before, Some((0o100644, id.to_string())));
    assert!(!p.local.odb().unwrap().exists(tip));
    assert_eq!(before, tree(p.root.parent().unwrap()));
}

#[test]
fn pull_declines_a_local_fork_merge_or_unbounded_walk_without_losing_cached_result() {
    for case in 0..3 {
        let (p, _, tip) = already_fetched();
        let new_tip = match case {
            0 => {
                let fork = commit(&p.local, "Local fork", &[p.base]);
                p.local.reference(BRANCH, fork, true, "fixture").unwrap();
                tip
            }
            1 => {
                let mut ids = vec![];
                for repo in [&p.bare, &p.local] {
                    let fork = commit(repo, "Fork", &[p.base]);
                    ids.push(commit(repo, "Merge", &[tip, fork]));
                }
                assert_eq!(ids[0], ids[1]);
                ids[0]
            }
            _ => {
                let mut current = tip;
                for n in 0..31 {
                    let title = format!("Version {n}");
                    let local = commit(&p.local, &title, &[current]);
                    current = commit(&p.bare, &title, &[current]);
                    assert_eq!(local, current);
                }
                current
            }
        };
        p.bare.reference(BRANCH, new_tip, true, "fixture").unwrap();
        p.local
            .reference(TRACKED, new_tip, true, "fixture")
            .unwrap();
        let preview = p.plan().preview(&p.root).unwrap();
        assert_eq!(preview.linear_ahead, Some(0));
        assert!(preview.pull.is_none(), "case {case}");
    }
}

#[test]
fn pull_discards_stale_plan_after_checkout_movement_or_new_pending_operation() {
    for change in 0..3 {
        let (p, first, _) = already_fetched();
        let plan = p.plan();
        let result = plan.read(&p.root, || match change {
            0 => {
                p.local.reference(BRANCH, first, true, "fixture").unwrap();
            }
            1 => {
                p.local.reference(TRACKED, first, true, "fixture").unwrap();
            }
            _ => fs::write(p.local.path().join("mags-resolve.pending"), "fixture").unwrap(),
        });
        assert_eq!(result, Err(OriginIssue::Changed), "case {change}");
    }
}

fn outgoing_pair(dirty: bool) -> (Pair, Oid) {
    let p = Pair::new();
    let first = commit(&p.local, "Ferry", &[p.base]);
    let head = commit(&p.local, "Beacon", &[first]);
    p.local.reference(BRANCH, head, true, "fixture").unwrap();
    fs::remove_file(p.root.join("Unsaved.txt")).unwrap();
    let file = p.root.join("Beacon.txt");
    fs::write(&file, "Beacon").unwrap();
    let mut index = p.local.index().unwrap();
    index
        .read_tree(&p.local.find_commit(head).unwrap().tree().unwrap())
        .unwrap();
    if dirty {
        fs::write(&file, "Staged edit").unwrap();
        index.add_path(Path::new("Beacon.txt")).unwrap();
        fs::write(&file, "Working change").unwrap();
    }
    index.write().unwrap();
    (p, head)
}

#[test]
fn push_compares_only_committed_files_and_preserves_clean_and_dirty_inputs() {
    use super::super::LocalRisk;
    for dirty in [false, true] {
        let (p, head) = outgoing_pair(dirty);
        let plan = p.plan();
        let before = tree(p.root.parent().unwrap());
        let result = plan.preview(&p.root).unwrap();
        assert_eq!(result.tip, p.base.to_string());
        assert_eq!(result.linear_ahead, Some(0));
        assert!(result.pull.is_none() && result.changes.is_none());
        let PushPreview::FastForward { commits, files } = result.push else {
            panic!("No bounded Push preview");
        };
        assert_eq!(commits, 2);
        assert_eq!(files.len(), 1);
        let f = &files[0];
        assert_eq!(f.path, "Beacon.txt");
        assert_eq!(f.change, "Modified");
        let entry = |id| {
            let t = p.local.find_commit(id).unwrap().tree().unwrap();
            let entry = t.get_name("Beacon.txt").unwrap();
            Some((0o100644, entry.id().to_string()))
        };
        assert_eq!(f.before, entry(p.base));
        assert_eq!(f.after, entry(head));
        assert_eq!(
            f.risk.file,
            if dirty {
                LocalRisk::StagedAndWorking
            } else {
                LocalRisk::NoReportedChange
            }
        );
        assert_eq!(before, tree(p.root.parent().unwrap()));
        assert!(!p.bare.odb().unwrap().exists(head));
    }
}

#[test]
fn push_refuses_divergence_from_verified_origin_with_dirty_or_clean_checkout() {
    for dirty in [false, true] {
        let (p, _) = outgoing_pair(dirty);
        let updated = p.advance("Remote only");
        let plan = p.plan();
        let before = tree(p.root.parent().unwrap());
        let result = plan.preview(&p.root).unwrap();
        assert_eq!(result.tip, updated.to_string());
        assert_eq!(result.linear_ahead, Some(1));
        assert!(result.pull.is_none());
        assert_eq!(result.push, PushPreview::Diverged);
        assert_eq!(before, tree(p.root.parent().unwrap()));
        assert!(!p.local.odb().unwrap().exists(updated));
        // The same divergence is visible after a separate local ref refresh.
        assert_eq!(updated, commit(&p.local, "Remote only", &[p.base]));
        p.local
            .reference(TRACKED, updated, true, "fixture")
            .unwrap();
        let result = p.plan().preview(&p.root).unwrap();
        assert_eq!(result.linear_ahead, Some(0));
        assert_eq!(result.push, PushPreview::Diverged);
    }
}

#[test]
fn push_pins_the_approved_direct_origin_and_declines_alternate_destinations_and_modes() {
    for (key, value) in [
        (
            "remote.origin.pushurl",
            "https://fake-user@invalid.example/fake-private",
        ),
        ("remote.origin.mirror", "true"),
        ("remote.origin.push", "+refs/heads/*:refs/heads/*"),
        ("remote.origin.receivepack", "fake-private"),
        ("branch.pier.pushremote", "other"),
        ("remote.pushdefault", "other"),
        ("push.default", "matching"),
        ("push.followtags", "true"),
        ("push.recursesubmodules", "on-demand"),
        ("push.pushoption", "fake-private"),
        (
            "url.https://invalid.example/fake-private.pushinsteadof",
            "file://",
        ),
    ] {
        let (p, _) = outgoing_pair(false);
        let original = p.plan();
        let result = original.read(&p.root, || {
            p.local.config().unwrap().set_str(key, value).unwrap();
        });
        assert_eq!(result, Err(OriginIssue::Changed), "{key}");
        let plan = p.plan();
        let preview = plan.preview(&p.root).unwrap();
        assert_eq!(preview.push, PushPreview::Unbound, "{key}");
        assert!(!format!("{plan:?} {preview:?}").contains("fake-private"));
    }
}

#[test]
fn push_rejects_a_stale_checkout_or_recovery_and_never_updates_a_moved_tip() {
    for change in 0..4 {
        let (p, head) = outgoing_pair(false);
        let plan = p.plan();
        let result = plan.read(&p.root, || match change {
            0 => {
                p.local.reference(BRANCH, p.base, true, "fixture").unwrap();
            }
            1 => {
                p.advance("Remote only");
            }
            2 => {
                fs::write(p.root.join("Beacon.txt"), "late edit").unwrap();
            }
            _ => {
                fs::write(p.local.path().join("mags-save.pending"), "fixture").unwrap();
            }
        });
        assert_eq!(result, Err(OriginIssue::Changed), "{change}");
        assert!(!p.bare.odb().unwrap().exists(head));
    }
}

#[test]
fn push_never_guesses_an_unverified_source_or_suggests_forcing_a_ref() {
    let (p, head) = outgoing_pair(false);
    let first = p.advance("Ferry");
    // A real origin already contains part of the outgoing path but the
    // tracking ref has not caught up. Never recommend the cached proposal.
    assert_eq!(
        p.plan().preview(&p.root).unwrap().push,
        PushPreview::Unverified
    );
    p.local.reference(TRACKED, first, true, "fixture").unwrap();
    assert!(matches!(
        p.plan().preview(&p.root).unwrap().push,
        PushPreview::FastForward { commits: 1, .. }
    ));
    assert_eq!(p.advance("Beacon"), head);
    assert_eq!(
        p.plan().preview(&p.root).unwrap().push,
        PushPreview::Current
    );
    p.advance("Later");
    assert_eq!(p.plan().preview(&p.root).unwrap().push, PushPreview::Behind);
}

fn unrelated_conflict(p: &Pair) {
    let name = Path::new("Different.txt");
    fs::write(p.root.join(name), "preserve resolution draft").unwrap();
    let mut index = p.local.index().unwrap();
    index.add_path(name).unwrap();
    let mut entry = index.get_path(name, 0).unwrap();
    index.remove_path(name).unwrap();
    for (stage, text) in [(1, "base"), (2, "ours"), (3, "theirs")] {
        entry.id = p.local.blob(text.as_bytes()).unwrap();
        entry.flags = (entry.flags & !0x3000) | (stage << 12);
        index.add(&entry).unwrap();
    }
    index.write().unwrap();
    assert!(index.has_conflicts());
}

#[test]
fn origin_guard_blocks_unrelated_unmerged_files_before_and_during_checkout_review() {
    for dirty in [false, true] {
        let (p, _) = outgoing_pair(dirty);
        let plan = p.plan();
        assert_eq!(
            plan.read(&p.root, || unrelated_conflict(&p)),
            Err(OriginIssue::Changed)
        );
        let before = tree(p.root.parent().unwrap());
        assert_eq!(plan.preview(&p.root), Err(OriginIssue::Conflicts));
        let status = inspect_workspace(&p.root).unwrap();
        assert_eq!(status.conflicts, Some(1));
        let paths = status.details.unwrap().conflicts.unwrap();
        assert_eq!(paths.len(), 1);
        for stage in [&paths[0].base, &paths[0].local, &paths[0].incoming] {
            assert_eq!(stage.as_ref().unwrap().path, "Different.txt");
        }
        assert_eq!(before, tree(p.root.parent().unwrap()));
    }
}

#[test]
fn origin_guard_pending_operations_block_even_a_zero_delta_and_preserve_foreign_locks() {
    for (bare, relative) in [
        (false, "refs/heads/pier.lock"),
        (false, "refs/remotes/origin/pier.lock"),
        (false, "packed-refs.lock"),
        (false, "FETCH_HEAD.lock"),
        (false, "config.lock"),
        (false, "index.lock"),
        (false, "mags-resolve.pending"),
        (false, "mags-save.pending"),
        (false, "MERGE_HEAD"),
        (true, "refs/heads/pier.lock"),
        (true, "config.lock"),
        (true, "packed-refs.lock"),
    ] {
        let p = Pair::new();
        let plan = p.plan();
        let file = if bare {
            p.path.join(relative)
        } else {
            p.local.path().join(relative)
        };
        let payload = format!("{}\n", p.base);
        let result = plan.read(&p.root, || fs::write(&file, &payload).unwrap());
        assert_eq!(result, Err(OriginIssue::Changed), "in flight {relative}");
        let before = tree(p.root.parent().unwrap());
        assert_eq!(
            plan.preview(&p.root),
            Err(OriginIssue::Busy),
            "before {relative}"
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), payload);
        assert_eq!(before, tree(p.root.parent().unwrap()));
    }
}

#[test]
fn origin_guard_rejects_a_replaced_index_even_if_path_status_and_all_bytes_match() {
    let (p, _) = outgoing_pair(true);
    let plan = p.plan();
    let index = p.local.path().join("index");
    let original = fs::read(&index).unwrap();
    let result = plan.read(&p.root, || {
        let next = p.local.path().join("replacement-index");
        fs::write(&next, &original).unwrap();
        fs::rename(next, &index).unwrap();
    });
    assert_eq!(result, Err(OriginIssue::Changed));
    assert_eq!(fs::read(index).unwrap(), original);
    assert!(matches!(
        p.plan().preview(&p.root).unwrap().push,
        PushPreview::FastForward { .. }
    ));
}

#[test]
fn origin_guard_invalidates_changed_fetch_mapping_independently_of_the_push_binding() {
    let p = Pair::new();
    let mut cfg = p.local.config().unwrap();
    // The Push target is intentionally unbound. Fetch must not rely on its
    // config digest to notice a changed but still supported mapping.
    cfg.set_str("remote.origin.pushurl", "https://invalid.example/other")
        .unwrap();
    let original = p.plan();
    assert!(original.push_binding.is_none());
    assert_eq!(original.fetch, FetchMapping::AllHeads);
    let next = "+refs/heads/pier:refs/remotes/origin/pier";
    assert_eq!(
        original.read(&p.root, || cfg
            .set_str("remote.origin.fetch", next)
            .unwrap()),
        Err(OriginIssue::Changed)
    );
    let changed = p.plan();
    assert_eq!(changed.fetch, FetchMapping::CurrentBranch);
    assert_eq!(changed.preview(&p.root).unwrap().push, PushPreview::Unbound);
    for mapping in [
        "+refs/heads/*:refs/heads/*",
        "+refs/heads/pier:refs/remotes/another/pier",
        "+refs/heads/another:refs/remotes/origin/pier",
        "+refs/heads/*:refs/remotes/origin/archive/*",
        "^refs/heads/pier",
        "+refs/tags/*:refs/remotes/origin/*",
    ] {
        cfg.set_str("remote.origin.fetch", mapping).unwrap();
        let repo = Repository::open(&p.root).unwrap();
        assert!(prepare(&repo).is_none(), "{mapping}");
        assert_eq!(
            changed.preview(&p.root),
            Err(OriginIssue::Changed),
            "{mapping}"
        );
    }
}

#[test]
fn origin_guard_requires_a_new_review_if_same_branch_and_tree_have_a_new_commit() {
    let (p, current) = outgoing_pair(false);
    let old = p.plan();
    let replacement = commit(&p.local, "Beacon", &[current]);
    let tree_id = |oid| p.local.find_commit(oid).unwrap().tree_id();
    assert_ne!(current, replacement);
    assert_eq!(tree_id(current), tree_id(replacement));
    assert_eq!(
        old.read(&p.root, || {
            p.local
                .reference(BRANCH, replacement, true, "fixture")
                .unwrap();
        }),
        Err(OriginIssue::Changed)
    );
    let before = tree(p.root.parent().unwrap());
    assert_eq!(old.preview(&p.root), Err(OriginIssue::Changed));
    let fresh = p.plan();
    assert_eq!(fresh.branch, old.branch);
    assert_eq!(fresh.local, replacement.to_string());
    assert!(matches!(
        fresh.preview(&p.root).unwrap().push,
        PushPreview::FastForward { commits: 3, .. }
    ));
    assert_eq!(before, tree(p.root.parent().unwrap()));
}

#[test]
fn diverged_file_review_uses_both_stores_and_rechecks_the_branch_and_risks() {
    for dirty in [false, true] {
        let (p, head) = outgoing_pair(dirty);
        let remote = p.advance("Changed on origin");
        let plan = p.plan();
        let before = tree(p.root.parent().unwrap());
        let snapshot = plan.preview(&p.root).unwrap();
        let compare = snapshot.divergence.unwrap();
        assert_eq!(snapshot.push, PushPreview::Diverged);
        assert!(snapshot.pull.is_none() && snapshot.changes.is_none());
        assert_eq!((compare.local_commits, compare.origin_commits), (2, 1));
        assert_eq!(compare.base, p.base.to_string());
        assert_eq!(compare.paths.len(), 1);
        let row = &compare.paths[0];
        let file = |repo: &Repository, id| {
            let commit = repo.find_commit(id).unwrap();
            let files = commit.tree().unwrap();
            let entry = files.get_name("Beacon.txt").unwrap();
            Some((entry.filemode(), entry.id().to_string()))
        };
        assert_eq!(row.base, file(&p.local, p.base));
        assert_eq!(row.local, file(&p.local, head));
        assert_eq!(row.origin, file(&p.bare, remote));
        assert!(row.different_edits());
        assert_eq!(before, tree(p.root.parent().unwrap()));
        assert!(!p.local.odb().unwrap().exists(remote));
        assert!(!p.bare.odb().unwrap().exists(head));
        let changed = plan.read(&p.root, || {
            if dirty {
                p.advance("Newer origin");
            } else {
                fs::write(p.root.join("Beacon.txt"), "Unsaved").unwrap();
            }
        });
        assert_eq!(changed, Err(OriginIssue::Changed));
    }
}

#[test]
fn unreviewable_origin_path_keeps_divergence_blocked_without_partial_local_results() {
    let (p, _) = outgoing_pair(false);
    let mut b = p.bare.treebuilder(None).unwrap();
    b.insert("unsafe", p.bare.blob(b"other").unwrap(), 0o120000)
        .unwrap();
    replace_tree(&p, b.write().unwrap());
    let preview = p.plan().preview(&p.root).unwrap();
    assert_eq!(preview.push, PushPreview::Diverged);
    assert!(preview.divergence.is_none() && preview.pull.is_none());
}

#[test]
fn fetch_uses_cached_tree_even_when_checkout_has_a_different_starting_commit() {
    let (p, first, cached) = already_fetched();
    let tip = p.advance("Changed after Fetch");
    p.local.reference(BRANCH, first, true, "fixture").unwrap();
    let before = tree(p.root.parent().unwrap());
    let preview = p.plan().preview(&p.root).unwrap();
    assert_eq!(preview.linear_ahead, Some(1));
    assert!(preview.changes.is_none());
    let files = preview.tracking_files.unwrap();
    let checkout = preview.pull.unwrap().files.unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "Beacon.txt");
    assert_ne!(files[0].before, checkout[0].before);
    assert_eq!(files[0].after, checkout[0].after);
    let old_tree = p.bare.find_commit(cached).unwrap().tree().unwrap();
    let old_blob = old_tree.get_name("Beacon.txt").unwrap().id();
    assert_eq!(files[0].before, Some((0o100644, old_blob.to_string())));
    assert_eq!(before, tree(p.root.parent().unwrap()));
    assert!(!p.local.odb().unwrap().exists(tip));
}

#[test]
fn fetch_can_be_current_when_pull_is_pending_or_origin_differs_from_the_checkout() {
    let (p, _, _) = already_fetched();
    let snapshot = p.plan().preview(&p.root).unwrap();
    assert_eq!(snapshot.linear_ahead, Some(0));
    assert_eq!(snapshot.tracking_files, Some(vec![]));
    assert_eq!(snapshot.pull.unwrap().commits, 2);
    let (p, _) = outgoing_pair(false);
    p.advance("Only origin");
    let plan = p.plan();
    let snapshot = plan.preview(&p.root).unwrap();
    assert_eq!(snapshot.tracking_files.unwrap().len(), 1);
    assert_eq!(snapshot.push, PushPreview::Diverged);
    assert!(snapshot.pull.is_none());
    let stale = plan.read(&p.root, || {
        p.advance("Subsequent update");
    });
    assert_eq!(stale, Err(OriginIssue::Changed));
}
