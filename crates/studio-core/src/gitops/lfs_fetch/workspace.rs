//! Full local-only handoff from Workspace inspection to reviewed LFS cache
//! installs. No remote process, push, working checkout, or synthetic client.
use super::*;
use crate::gitops::inspection::inspect_workspace;
use git2::{Oid, Signature, Time};
use std::os::unix::fs::{symlink, MetadataExt};

const HEAD: &str = "refs/heads/art/pier";
const TRACKED: &str = "refs/remotes/origin/art/pier";
const ASSETS: [(&str, &[u8]); 2] = [
    ("Beacon.glb", b"reviewed beacon"),
    ("Lantern.glb", b"reviewed lantern"),
];

fn pointer(data: &[u8]) -> String {
    let hash = crate::golden::sha256_hex(data);
    format!(
        "version https://git-lfs.github.com/spec/v1\noid sha256:{hash}\nsize {}\n",
        data.len()
    )
}

fn object(git: &Path, target: &Pointer) -> PathBuf {
    let oid = &target.sha256;
    git.join("lfs/objects")
        .join(&oid[..2])
        .join(&oid[2..4])
        .join(oid)
}

fn commit(repo: &Repository, base: Option<Oid>) -> Oid {
    let who = Signature::new("Workspace", "test@example.invalid", &Time::new(123456, 0)).unwrap();
    let mut assets = repo.treebuilder(None).unwrap();
    for (name, bytes) in ASSETS {
        assets
            .insert(
                name,
                repo.blob(pointer(bytes).as_bytes()).unwrap(),
                0o100644,
            )
            .unwrap();
    }
    let mut root = repo.treebuilder(None).unwrap();
    root.insert("Assets", assets.write().unwrap(), 0o040000)
        .unwrap();
    if base.is_some() {
        root.insert("Notes.md", repo.blob(b"new origin note").unwrap(), 0o100644)
            .unwrap();
    }
    let tree = repo.find_tree(root.write().unwrap()).unwrap();
    let parent = base.map(|id| repo.find_commit(id).unwrap());
    repo.commit(
        Some(HEAD),
        &who,
        &who,
        "lighting",
        &tree,
        &parent.iter().collect::<Vec<_>>(),
    )
    .unwrap()
}

struct Pair {
    local: Repository,
    root: PathBuf,
    origin: PathBuf,
    base: Oid,
    tip: Oid,
    _tmp: tempfile::TempDir,
}

impl Pair {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().canonicalize().unwrap();
        let root = parent.join("Lab");
        let origin = parent.join("origin.git");
        let local = Repository::init_opts(
            &root,
            git2::RepositoryInitOptions::new().external_template(false),
        )
        .unwrap();
        let remote = Repository::init_opts(
            &origin,
            git2::RepositoryInitOptions::new()
                .bare(true)
                .external_template(false),
        )
        .unwrap();
        let base = commit(&local, None);
        assert_eq!(commit(&remote, None), base);
        local.set_head(HEAD).unwrap();
        remote.set_head(HEAD).unwrap();
        let tip = commit(&remote, Some(base));
        local
            .remote("origin", &format!("file://{}", origin.display()))
            .unwrap();
        local.reference(TRACKED, base, true, "fixture").unwrap();
        local
            .find_branch("art/pier", git2::BranchType::Local)
            .unwrap()
            .set_upstream(Some("origin/art/pier"))
            .unwrap();
        fs::create_dir(root.join("Assets")).unwrap();
        let mut index = local.index().unwrap();
        index
            .read_tree(&local.find_commit(base).unwrap().tree().unwrap())
            .unwrap();
        for (name, data) in ASSETS {
            fs::write(root.join("Assets").join(name), pointer(data)).unwrap();
        }
        fs::write(root.join("Assets/Beacon.glb"), b"artist draft").unwrap();
        fs::write(root.join("Notes.md"), b"staged note").unwrap();
        index.add_path(Path::new("Notes.md")).unwrap();
        index.write().unwrap();
        fs::write(root.join("Notes.md"), b"unsaved note").unwrap();
        Self {
            local,
            root,
            origin,
            base,
            tip,
            _tmp: temp,
        }
    }

    fn targets(&self) -> [Pointer; 2] {
        let view = inspect_workspace(&self.root).unwrap();
        assert_eq!(view.upstream, Some((0, 0)));
        let info = view.details.unwrap();
        assert!(info.transfer.is_none());
        let delta = info.origin.unwrap().preview(&self.root).unwrap();
        assert_eq!(delta.linear_ahead, Some(1));
        assert_eq!(delta.tip, self.tip.to_string());
        let files = delta.changes.unwrap();
        assert_eq!(files.len(), 1);
        assert_eq!(files[0].path, "Notes.md");
        assert_eq!(
            files[0].risk.file,
            crate::gitops::inspection::LocalRisk::StagedAndWorking
        );
        info.pointers.try_into().unwrap()
    }

    fn plan(&self, target: &Pointer) -> Plan {
        assert_eq!(
            check_cached_pointer(&self.root, target),
            CacheCheck::Missing
        );
        let plan = prepare(&self.root, target).unwrap();
        assert!(plan.is_local_fixture(&self.root));
        assert_eq!(plan.branch(), "art/pier");
        assert_eq!(plan.head(), self.base);
        assert_eq!(
            plan.origin_id(),
            inspect_workspace(&self.root)
                .unwrap()
                .details
                .unwrap()
                .origin
                .unwrap()
                .origin_id
        );
        plan
    }
}

#[test]
#[ignore = "requires local git-lfs and file transfer support"]
fn bare_preview_and_partial_cache_repair_do_not_advance_git_or_replace_artist_work() {
    let pair = Pair::new();
    let [first, second] = pair.targets();
    let path = |t| object(pair.local.path(), t);
    let staged = fs::read(pair.local.path().join("index")).unwrap();
    let unchanged = || {
        assert_eq!(pair.local.head().unwrap().target(), Some(pair.base));
        assert_eq!(
            pair.local.find_reference(TRACKED).unwrap().target(),
            Some(pair.base)
        );
        assert!(!pair.local.odb().unwrap().exists(pair.tip));
        assert!(!pair.local.path().join("FETCH_HEAD").exists());
        assert_eq!(fs::read(pair.local.path().join("index")).unwrap(), staged);
        assert_eq!(
            fs::read(pair.root.join("Assets/Beacon.glb")).unwrap(),
            b"artist draft"
        );
        assert_eq!(
            fs::read(pair.root.join("Notes.md")).unwrap(),
            b"unsaved note"
        );
        assert_eq!(
            fs::read_to_string(pair.root.join("Assets/Lantern.glb")).unwrap(),
            pointer(ASSETS[1].1)
        );
        assert_eq!(pair.targets(), [first.clone(), second.clone()]);
    };
    let supply = |target: &Pointer, bytes| {
        let file = object(&pair.origin, target);
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::OpenOptions::new()
            .create_new(true)
            .write(true)
            .open(file)
            .unwrap()
            .write_all(bytes)
            .unwrap();
    };
    supply(&first, ASSETS[0].1);
    let plan = pair.plan(&first);
    plan.fetch().unwrap();
    let first_identity = || {
        let data = fs::read(path(&first)).unwrap();
        assert_eq!(data, ASSETS[0].1);
        let m = path(&first).metadata().unwrap();
        let source = object(&pair.origin, &first).metadata().unwrap();
        assert_ne!((m.dev(), m.ino()), (source.dev(), source.ino()));
        (
            m.dev(),
            m.ino(),
            m.mtime(),
            m.mtime_nsec(),
            source.ctime(),
            source.ctime_nsec(),
        )
    };
    let saved = first_identity();
    assert_eq!(plan.fetch(), Err(Failure::Changed));
    assert_eq!(
        check_cached_pointer(&pair.root, &first),
        CacheCheck::Matched
    );
    unchanged();

    assert_eq!(pair.plan(&second).fetch(), Err(Failure::Download));
    assert_eq!(
        check_cached_pointer(&pair.root, &second),
        CacheCheck::Missing
    );
    assert!(!path(&second).exists());
    assert_eq!(first_identity(), saved);
    unchanged();

    supply(&second, ASSETS[1].1);
    pair.plan(&second).fetch().unwrap();
    assert_eq!(
        check_cached_pointer(&pair.root, &second),
        CacheCheck::Matched
    );
    assert_eq!(fs::read(path(&second)).unwrap(), ASSETS[1].1);
    assert_eq!(first_identity(), saved);
    unchanged();
}

#[test]
#[ignore = "requires a discoverable git-lfs binary, never runs it"]
fn review_rejects_replaced_checkout_or_bare_origin_at_the_same_url() {
    let pair = Pair::new();
    let [first, _] = pair.targets();
    let plan = pair.plan(&first);
    let backup = pair.origin.with_extension("prior");
    fs::rename(&pair.origin, &backup).unwrap();
    Repository::init_bare(&pair.origin).unwrap();
    assert_eq!(plan.recheck(), Err(Failure::Changed));
    fs::rename(&pair.origin, pair.origin.with_extension("other")).unwrap();
    symlink(&backup, &pair.origin).unwrap();
    assert!(matches!(
        prepare(&pair.root, &first),
        Err(Failure::Unsupported)
    ));
    fs::remove_file(&pair.origin).unwrap();
    fs::rename(backup, &pair.origin).unwrap();
    assert_eq!(plan.recheck(), Ok(()));
    // Same .git, branch, HEAD, index, URL and target under a new project directory.
    let saved = pair.root.with_extension("prior");
    fs::rename(&pair.root, &saved).unwrap();
    fs::create_dir(&pair.root).unwrap();
    for name in [".git", "Assets", "Notes.md"] {
        fs::rename(saved.join(name), pair.root.join(name)).unwrap();
    }
    let fresh = prepare(&pair.root, &first).unwrap();
    assert_eq!(plan.recheck(), Err(Failure::Changed));
    // Moving just the Git directory must also retire the fresh review,
    // even when every file, branch, lock and ref is moved back unchanged.
    let git = pair.root.join(".git");
    let old = saved.join("prior-git");
    fs::rename(&git, &old).unwrap();
    fs::create_dir(&git).unwrap();
    for entry in fs::read_dir(old).unwrap() {
        let entry = entry.unwrap();
        fs::rename(entry.path(), git.join(entry.file_name())).unwrap();
    }
    assert!(prepare(&pair.root, &first).is_ok());
    assert_eq!(fresh.recheck(), Err(Failure::Changed));
    assert!(!object(pair.local.path(), &first).exists());
}
