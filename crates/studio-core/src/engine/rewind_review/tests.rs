//! An opt-in local restore through the Studio owner. No credentials, external
//! tools, Editor, live agent, cloud adapter or user repository are needed.
use super::*;
use crate::{dag::TaskNode, events::EventRx};
use git2::{Repository, RepositoryInitOptions, Signature};
use std::{env, fs, io::Write, process::Command};

const ID: &str = "idea-0001-beacon";
const CASE: &str = "MAGS_TEST_PRIVATE_RESTORE";
const FILE: &str = "Beacon.txt";
const CUTOFF: i32 = 87;

// Launch only this test in an empty, marked directory. The child always
// creates its own project. It cannot be pointed at an existing checkout.
fn child(phase: &str, exit: i32) -> tempfile::TempDir {
    let dir = tempfile::Builder::new()
        .prefix("mags-rewind-")
        .tempdir()
        .unwrap();
    let scratch = dir.path().canonicalize().unwrap();
    fs::write(scratch.join(".mags-disposable"), phase).unwrap();
    let path = concat!(
        module_path!(),
        "::checkpoint_restore_owner_and_process_restart"
    );
    let mut cmd = Command::new(env::current_exe().unwrap());
    cmd.current_dir(&scratch)
        .args([
            "--ignored",
            "--exact",
            path.split_once("::").unwrap().1,
            "--test-threads=1",
        ])
        .env_clear()
        .env(CASE, phase)
        .env("PATH", scratch.join("no-programs"))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", scratch.join("no-global-git-config"))
        .env("GIT_ALLOW_PROTOCOL", "")
        .env("GIT_TERMINAL_PROMPT", "0");
    for key in [
        "HOME",
        "USERPROFILE",
        "XDG_CONFIG_HOME",
        "APPDATA",
        "TMPDIR",
        "TMP",
        "TEMP",
    ] {
        cmd.env(key, &scratch);
    }
    for key in [
        "SYSTEMROOT",
        "DYLD_LIBRARY_PATH",
        "DYLD_FALLBACK_LIBRARY_PATH",
        "LD_LIBRARY_PATH",
    ] {
        if let Some(value) = env::var_os(key) {
            cmd.env(key, value);
        }
    }
    let output = cmd.output().unwrap();
    assert_eq!(
        output.status.code(),
        Some(exit),
        "{phase} failed: {} {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    if exit == 0 {
        assert!(
            String::from_utf8_lossy(&output.stdout).contains("1 passed"),
            "child did not execute"
        );
    }
    dir
}

async fn open(root: &Path) -> (Arc<Studio>, EventRx) {
    let (tx, rx) = crate::events::channel();
    let mut cfg = StudioConfig::default();
    cfg.autopilot.enabled = false;
    cfg.harness.notifications = false;
    let owner = Studio::open(root, cfg, tx).await.unwrap();
    // This test runs on the current thread. Cancel all pollers synchronously
    // before yielding, including health probes. Keep the real scheduler.
    let handles = std::mem::take(&mut *owner.background.lock());
    for h in &handles {
        h.abort();
    }
    for h in handles {
        assert!(h.await.unwrap_err().is_cancelled());
    }
    (owner, rx)
}

fn commit(repo: &Repository, content: &[u8]) -> String {
    let path = repo.workdir().unwrap();
    fs::write(path.join(FILE), content).unwrap();
    let mut index = repo.index().unwrap();
    for file in [".gitignore", FILE] {
        index.add_path(Path::new(file)).unwrap();
    }
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let previous = repo.head().ok().map(|h| h.peel_to_commit().unwrap());
    let sig = Signature::now("Fixture", "fixture@localhost").unwrap();
    repo.commit(
        Some("HEAD"),
        &sig,
        &sig,
        "Private checkpoint fixture",
        &tree,
        &previous.iter().collect::<Vec<_>>(),
    )
    .unwrap()
    .to_string()
}

async fn seed(root: &Path) -> (Arc<Studio>, EventRx, CheckpointRow, Arc<Review>) {
    fs::create_dir(root).unwrap();
    let repo = Repository::init_opts(
        root,
        RepositoryInitOptions::new()
            .initial_head("main")
            .external_template(false),
    )
    .unwrap();
    repo.config()
        .unwrap()
        .set_bool("core.autocrlf", false)
        .unwrap();
    fs::write(
        root.join(".gitignore"),
        b"/worktrees/\n/.gamedev-studio/\n*.cache\n",
    )
    .unwrap();
    let main = commit(&repo, b"project\n");
    let (s, rx) = open(root).await;
    let id =
        s.db.create_idea("Beacon", "Local restore", "feature", None)
            .unwrap();
    assert_eq!(id, ID);
    // Inert fixture records only. Never call the approval or start API.
    s.db.meta_set(&format!("mags-pause:{ID}"), "fixture")
        .unwrap();
    let node = |id: &str, role: Role, deps: &[&str]| TaskNode {
        id: id.into(),
        role,
        title: id.into(),
        detail: String::new(),
        deps: deps.iter().map(|d| d.to_string()).collect(),
        consumes_assets: vec![],
        status: TaskStatus::Done,
        attempts: 2,
    };
    s.db.upsert_tasks(
        ID,
        &[
            node("light", Role::UnitySystems, &[]),
            node("independent", Role::UnitySystems, &[]),
            node("qa", Role::QaTelemetry, &["light", "independent"]),
        ],
    )
    .unwrap();
    s.db.set_gate(ID, GateState::Approved).unwrap();
    assert!(s.db.manually_paused(ID, None).unwrap());
    let wt = s.worktrees.ensure(Role::UnitySystems, ID).unwrap();
    assert!(wt.created);
    fs::write(wt.path.join(FILE), b"checkpoint\n").unwrap();
    let cp = checkpoint::create(
        &s.db,
        &wt.path,
        ID,
        "light",
        "Before light",
        None,
        &json!({}),
    )
    .unwrap();
    assert_eq!(cp.id, 1);
    assert!(checkpoint::rewind_plan(&cp).is_none());
    let later = commit(&Repository::open(&wt.path).unwrap(), b"later\n");
    fs::write(wt.path.join("draft.txt"), b"artist draft").unwrap();
    fs::write(wt.path.join("keep.cache"), b"ignored").unwrap();
    let plan = Arc::new(s.review_rewind(&cp).unwrap());
    assert_eq!(plan.blocked, None);
    assert!(!plan.reverts_thread);
    assert_eq!(plan.reset, ["light", "qa"]);
    let paired = companion_reports::checkpoints::report(&s).unwrap();
    assert_eq!(paired["items"][0], json!({
        "state":"reviewed", "idea":ID, "task":"light", "step":cp.step,
        "snapshot":cp.commit_oid, "head":later, "parent":main,
        "files":plan.changes.len(), "reset":2, "thread":false
    }));
    {
        let _guard = s.checkout_lock.lock();
        let unavailable = companion_reports::checkpoints::report(&s).unwrap();
        assert_eq!(unavailable["items"][0]["state"], "unavailable");
        assert!(unavailable["items"][0].get("head").is_none());
    }
    assert_eq!(plan.head, later);
    assert_eq!(plan.parent, main);
    assert_eq!(plan.branch, format!("studio/{ID}/unity-systems"));
    assert_eq!(plan.changes.len(), 1);
    assert_eq!(plan.changes[0].path, FILE);
    (s, rx, cp, plan)
}

fn verify_files(s: &Studio, cp: &CheckpointRow, old: &str, pending: bool) -> String {
    let root = &s.paths.root;
    let main = Repository::open(root).unwrap();
    let repo = Repository::open(&cp.worktree).unwrap();
    let baseline = repo
        .find_commit(cp.commit_oid.parse().unwrap())
        .unwrap()
        .parent_id(0)
        .unwrap();
    for (r, branch) in [
        (&main, "refs/heads/main".into()),
        (&repo, format!("refs/heads/studio/{ID}/unity-systems")),
    ] {
        let head = r.head().unwrap();
        assert_eq!(head.name().unwrap(), branch);
        assert_eq!(head.target(), Some(baseline));
        assert_eq!(
            r.find_reference("HEAD").unwrap().symbolic_target().unwrap(),
            Some(branch.as_str())
        );
        assert_eq!(
            r.index().unwrap().write_tree().unwrap(),
            head.peel_to_commit().unwrap().tree_id()
        );
    }
    assert_eq!(fs::read(root.join(FILE)).unwrap(), b"project\n");
    for (key, bytes) in [
        (FILE, "checkpoint\n"),
        ("draft.txt", "artist draft"),
        ("keep.cache", "ignored"),
    ] {
        assert_eq!(fs::read(cp.worktree.join(key)).unwrap(), bytes.as_bytes());
    }
    let recovery = format!("refs/mags/restore/1/{old}/{}", cp.commit_oid);
    let saved = repo
        .find_reference(&recovery)
        .unwrap()
        .peel_to_commit()
        .unwrap();
    assert_eq!(saved.id().to_string(), old);
    assert_ne!(saved.id(), baseline);
    assert_eq!(saved.parent_id(0).unwrap(), baseline);
    let blob = saved
        .tree()
        .unwrap()
        .get_path(Path::new(FILE))
        .unwrap()
        .id();
    assert_eq!(repo.find_blob(blob).unwrap().content(), b"later\n");
    let marker = format!("refs/mags/restore-pending/unity-systems-{ID}");
    if pending {
        assert_eq!(
            repo.find_reference(&marker)
                .unwrap()
                .peel_to_blob()
                .unwrap()
                .content(),
            recovery.as_bytes()
        );
    } else {
        assert_eq!(
            repo.find_reference(&marker).err().unwrap().code(),
            git2::ErrorCode::NotFound
        );
    }
    recovery
}

fn statuses(nodes: &[TaskNode], reset: bool) {
    assert_eq!(nodes.len(), 3);
    for id in ["light", "independent", "qa"] {
        let node = nodes.iter().find(|t| t.id == id).unwrap();
        assert_eq!(node.attempts, 2);
        assert_eq!(
            node.status,
            if reset && id != "independent" {
                TaskStatus::Pending
            } else {
                TaskStatus::Done
            }
        );
    }
}

async fn evidence(s: &Studio, rx: &EventRx, reset: bool, dags: usize) {
    assert!(s.db.manually_paused(ID, None).unwrap());
    let tasks =
        s.db.tasks(ID)
            .unwrap()
            .into_iter()
            .map(|(t, _, _)| t)
            .collect::<Vec<_>>();
    statuses(&tasks, reset);
    assert!(s.running.lock().is_empty());
    assert!(s.sessions.lock().await.is_empty());
    assert!(s.server.lock().await.is_none());
    let mut seen = 0;
    while let Ok(event) = rx.try_recv() {
        match event {
            StudioEvent::Dag { idea, nodes } => {
                assert_eq!(idea, ID);
                statuses(&nodes, reset);
                seen += 1;
            }
            StudioEvent::Log {
                level: Level::Info,
                source,
                ..
            } if source == "checkpoint" => {}
            unexpected => panic!("unexpected restore event {unexpected:?}"),
        }
    }
    assert_eq!(seen, dags);
}

async fn successful(root: &Path) {
    let (s, rx, cp, plan) = seed(root).await;
    assert!(!s
        .clone()
        .rewind_reviewed_if(plan.clone(), || false)
        .await
        .unwrap());
    tokio::task::yield_now().await;
    assert!(s.executing.lock().is_empty());
    assert!(s.db.meta_get(&plan.history_key()).unwrap().is_none());
    evidence(&s, &rx, false, 0).await;
    let reviewed = Arc::new(s.review_rewind(&cp).unwrap());
    assert!(reviewed.as_ref() == plan.as_ref());
    let plan = reviewed;
    let (first, duplicate) = tokio::join!(
        s.clone().rewind_reviewed(plan.clone()),
        s.clone().rewind_reviewed(plan.clone())
    );
    assert_ne!(
        first.is_ok(),
        duplicate.is_ok(),
        "expected one accepted restore: {first:?} {duplicate:?}"
    );
    // First the owner's reset receipt. Only after we yield can the new
    // scheduler acquire one reservation and publish its own DAG.
    evidence(&s, &rx, true, 1).await;
    tokio::time::timeout(Duration::from_secs(2), async {
        while !s.executing.lock().contains(ID) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert_eq!(s.executing.lock().len(), 1);
    evidence(&s, &rx, true, 1).await;
    assert_eq!(verify_files(&s, &cp, &plan.head, false), plan.recovery);
    assert!(s.clone().rewind_reviewed(plan.clone()).await.is_err());
    assert!(s.review_rewind(&cp).is_err());
    s.shutdown().await;
    tokio::time::timeout(Duration::from_secs(2), async {
        while !s.executing.lock().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    evidence(&s, &rx, true, 0).await;
    drop(s);
    let (s, rx) = open(root).await;
    let stale = s.review_rewind(&cp).unwrap();
    assert!(stale.blocked.is_some());
    assert_ne!(stale.recovery, plan.recovery);
    assert_eq!(stale.retained.as_ref(), Some(&plan.recovery));
    assert_eq!(
        s.db.meta_get(&plan.history_key()).unwrap().as_ref(),
        Some(&plan.head)
    );
    assert!(s.clone().rewind_reviewed(plan.clone()).await.is_err());
    assert_eq!(verify_files(&s, &cp, &plan.head, false), plan.recovery);
    // Independently recover the actual content into a *different* local
    // branch in this fixture. Never move HEAD or reset the restored files.
    {
        let main = Repository::open(root).unwrap();
        let prior = main
            .find_reference(&plan.recovery)
            .unwrap()
            .peel_to_commit()
            .unwrap();
        let branch = main
            .branch("fixture-prior", &prior, false)
            .unwrap()
            .into_reference();
        let path = root.join("worktrees/fixture-prior");
        main.worktree(
            "fixture-prior",
            &path,
            Some(git2::WorktreeAddOptions::new().reference(Some(&branch))),
        )
        .unwrap();
        assert_eq!(fs::read(path.join(FILE)).unwrap(), b"later\n");
        assert_eq!(
            Repository::open(&path).unwrap().head().unwrap().target(),
            Some(prior.id())
        );
    }
    assert_eq!(verify_files(&s, &cp, &plan.head, false), plan.recovery);
    evidence(&s, &rx, true, 0).await;
    s.shutdown().await;
}

async fn interrupted() {
    let dir = child("published", CUTOFF);
    let root = dir.path().canonicalize().unwrap().join("Pier");
    let old = fs::read_to_string(dir.path().join("prior-tip")).unwrap();
    let (s, rx) = open(&root).await;
    let cp = s.db.checkpoint(1).unwrap().unwrap();
    assert_eq!(cp.idea_id, ID);
    assert_eq!(
        cp.worktree,
        root.join(format!("worktrees/unity-systems-{ID}"))
    );
    let recovery = verify_files(&s, &cp, &old, true);
    let shown = Arc::new(s.review_rewind(&cp).unwrap());
    assert!(shown.blocked.unwrap().contains("unconfirmed"));
    let paired = companion_reports::checkpoints::report(&s).unwrap();
    assert_eq!(paired["items"][0]["state"], "unconfirmed");
    assert_eq!(paired["items"][0]["head"], shown.head);
    assert!(s.db.meta_get(&shown.history_key()).unwrap().is_none());
    assert_eq!(shown.retained.as_ref(), Some(&recovery));
    assert_ne!(
        shown.recovery, recovery,
        "current HEAD must not replace the original evidence"
    );
    assert!(s.clone().rewind_reviewed(shown).await.is_err());
    assert!(s.clone().rewind(cp.id).await.is_err());
    tokio::task::yield_now().await;
    assert!(s.executing.lock().is_empty());
    assert_eq!(verify_files(&s, &cp, &old, true), recovery);
    evidence(&s, &rx, false, 0).await;
    s.shutdown().await;
}

#[tokio::test(flavor = "current_thread")]
#[ignore = "explicit isolated Git, SQLite and process-exit rehearsal"]
async fn checkpoint_restore_owner_and_process_restart() {
    let Ok(phase) = env::var(CASE) else {
        let _private = child("isolated", 0);
        return;
    };
    let scratch = env::current_dir().unwrap().canonicalize().unwrap();
    assert_eq!(scratch, env::temp_dir().canonicalize().unwrap());
    assert_eq!(env::var_os("HOME").unwrap(), scratch.as_os_str());
    assert!(scratch
        .file_name()
        .unwrap()
        .to_string_lossy()
        .starts_with("mags-rewind-"));
    assert_eq!(
        fs::read(scratch.join(".mags-disposable")).unwrap(),
        phase.as_bytes()
    );
    let root = scratch.join("Pier");
    match phase.as_str() {
        "isolated" => {
            successful(&root).await;
            interrupted().await;
        }
        "published" => {
            let (s, _rx, cp, plan) = seed(&root).await;
            let prior = scratch.join("prior-tip");
            fs::File::create_new(&prior)
                .unwrap()
                .write_all(plan.head.as_bytes())
                .unwrap();
            plan.publish(&s.review_rewind(&cp).unwrap()).unwrap();
            // Process death after publication, before acknowledging or
            // changing task rows. Intentionally skip destructor cleanup.
            std::process::exit(CUTOFF);
        }
        _ => panic!("unknown private test phase"),
    }
}
