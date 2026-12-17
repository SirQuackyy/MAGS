use super::*;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

fn activate(s: &Studio, owner: &str, callback: Arc<DispatchAuthorizer>) -> Result<()> {
    s.dispatch_control
        .write()
        .enroll_durable(&s.db, owner, Ok(Some(owner.to_owned())))?;
    assert!(s.requires_dispatch_authorizer() && s.requires_durable_dispatch_authorizer());
    s.set_session_ready(true);
    s.set_dispatch_authorizer(Some(callback));
    Ok(())
}
async fn settle(studio: &Studio, owner: &str) -> Result<()> {
    let (callback, generation) = {
        let state = studio.dispatch_control.read();
        (
            state.callback.clone().unwrap(),
            state.generation.subscribe(),
        )
    };
    studio
        .deliver_settlements(owner, callback, generation)
        .await
}

#[tokio::test]
async fn durable_authority_lost_reply_cannot_reauthorize_an_uncertain_start() -> Result<()> {
    let (_tmp, s) = fixture().await?;
    let idea = workflow(&s)?;
    let invocations = Arc::new(Mutex::new(Vec::new()));
    let seen = invocations.clone();
    activate(
        &s,
        OWNER,
        Arc::new(move |intent| {
            seen.lock().push(intent);
            Box::pin(async { Err(DispatchError::Unavailable) })
        }),
    )?;
    let shape = offer(&s, &idea)?;
    assert!(
        s.authorized_worker(&idea, "candidate", &shape)
            .await?
            .is_none()
    );
    assert_eq!(invocations.lock().len(), 1);
    let first = invocations.lock()[0].clone();
    assert!(first.durable.as_ref().unwrap().previous.is_empty());
    let pending = s.db.pending_durable_settlements(OWNER, 2)?;
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].id, first.id);
    assert_eq!(
        pending[0]
            .durable
            .as_ref()
            .unwrap()
            .settlement
            .as_ref()
            .unwrap()
            .outcome,
        "unstarted"
    );
    settle(&s, OWNER).await?;
    assert!(s.db.has_pending_durable_dispatch()?);
    assert!(
        s.unlink_checked(OWNER, || panic!("outstanding start must prevent unlink"))
            .is_err()
    );
    activate(&s, OWNER, permit())?;
    assert!(
        s.authorized_worker(&idea, "candidate", &shape)
            .await?
            .is_none()
    );
    settle(&s, OWNER).await?;
    assert!(!s.db.has_pending_durable_dispatch()?);
    s.set_dispatch_authorizer(Some(permit()));
    let (_lease, version, proof) = request(&s, &idea).await?;
    let retry = proof.grant.as_ref().unwrap().intent.clone();
    assert_eq!(retry.durable.as_ref().unwrap().previous, first.id);
    assert_ne!(retry.id, first.id);
    assert!(s.claim_dispatch(&idea, "candidate", &version, proof)?);
    assert!(s.db.has_pending_durable_dispatch()?);
    assert!(s.db.pending_durable_settlements(OWNER, 2)?.is_empty());
    s.db.finish_delivery(&idea, "candidate", TaskStatus::Running, "saved", None)?;
    let result = s.db.pending_durable_settlements(OWNER, 2)?;
    assert_eq!(result.len(), 1);
    assert_eq!(
        result[0]
            .durable
            .as_ref()
            .unwrap()
            .settlement
            .as_ref()
            .unwrap()
            .outcome,
        "done"
    );
    s.set_dispatch_authorizer(Some(Arc::new(|_| {
        Box::pin(async { Err(DispatchError::NotStarted) })
    })));
    settle(&s, OWNER).await?;
    assert!(s.db.has_pending_durable_dispatch()?);
    s.set_dispatch_authorizer(Some(permit()));
    settle(&s, OWNER).await?;
    assert!(!s.db.has_pending_durable_dispatch()?);
    assert_eq!(s.db.tasks(&idea)?[0].0.status, TaskStatus::Done);
    assert!(s.enroll_dispatch_authorizer("other", "project").is_err());
    assert!(s.requires_durable_dispatch_authorizer());
    Ok(())
}

#[tokio::test]
async fn durable_dropped_proof_cannot_escape_through_disconnect_or_a_new_generation() -> Result<()>
{
    let (_tmp, s) = fixture().await?;
    let idea = workflow(&s)?;
    activate(&s, OWNER, permit())?;
    let (permit_a, v, proof) = request(&s, &idea).await?;
    let first = proof.grant.as_ref().unwrap().intent.clone();
    s.set_session_ready(false);
    s.set_session_ready(true);
    assert!(!s.claim_dispatch(&idea, "candidate", &v, proof)?);
    drop(permit_a);
    assert_eq!(s.db.pending_durable_settlements(OWNER, 2)?[0].id, first.id);
    let _ = s.start_drain()?;
    assert!(
        s.drained(),
        "saved outbox must not block a local process handoff"
    );
    assert!(s.db.has_pending_durable_dispatch()?);
    s.set_dispatch_authorizer(Some(Arc::new(|_| {
        Box::pin(async { Err(DispatchError::NotStarted) })
    })));
    settle(&s, OWNER).await?;
    assert!(!s.db.has_pending_durable_dispatch()?);
    assert_eq!(s.db.tasks(&idea)?[0].0.status, TaskStatus::Pending);
    assert_eq!(s.db.tasks(&idea)?[0].0.attempts, 2);
    s.unlink_checked(OWNER, || Ok(true))?;
    assert!(!s.requires_durable_dispatch_authorizer());
    assert!(!s.requires_dispatch_authorizer());
    Ok(())
}

// The private runner uses the production account handler with an in-memory
// SDK fixture. Provide its absolute path explicitly to run this integration.
struct Authority {
    child: Child,
    writer: ChildStdin,
    reader: BufReader<ChildStdout>,
}
impl Drop for Authority {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
impl Authority {
    fn start(path: &Path) -> Result<(Arc<Mutex<Self>>, String)> {
        anyhow::ensure!(
            path.is_absolute()
                && path.file_name().and_then(|s| s.to_str()) == Some("durable-authority-stdio.mjs")
        );
        let mut child = Command::new("node")
            .arg("--disable-warning=ExperimentalWarning")
            .arg(path)
            .arg("--offline")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()?;
        let writer = child.stdin.take().unwrap();
        let reader = BufReader::new(child.stdout.take().unwrap());
        let mut bridge = Self {
            child,
            writer,
            reader,
        };
        let hello = bridge.receive()?;
        assert_eq!(hello["ready"], true);
        let owner = format!(
            "{}/{}",
            hello["account"].as_str().unwrap(),
            hello["project"].as_str().unwrap()
        );
        Ok((Arc::new(Mutex::new(bridge)), owner))
    }
    fn receive(&mut self) -> Result<Value> {
        let mut line = String::new();
        anyhow::ensure!(self.reader.read_line(&mut line)? > 0, "authority exited");
        Ok(serde_json::from_str(&line)?)
    }
    fn send(&mut self, msg: Value) -> Result<Value> {
        writeln!(&mut self.writer, "{msg}")?;
        self.writer.flush()?;
        self.receive()
    }
    fn adapter(bridge: Arc<Mutex<Self>>, desktop: &'static str) -> Arc<DispatchAuthorizer> {
        Arc::new(move |intent| {
            let q = bridge.clone();
            Box::pin(async move {
                let reply = tokio::task::spawn_blocking(move || {
                    q.lock()
                        .send(json!({"op":"dispatch","desktop":desktop,"intent":intent}))
                })
                .await
                .unwrap()
                .unwrap();
                match reply["status"].as_u64() {
                    Some(200) if reply["body"]["advanced"] == false => {
                        Err(DispatchError::NotStarted)
                    }
                    Some(200)
                        if reply["body"]["admitted"] == true
                            || reply["body"]["settled"] == true =>
                    {
                        Ok(())
                    }
                    Some(409) => Err(DispatchError::Conflict),
                    _ => panic!("unexpected authority reply {reply}"),
                }
            })
        })
    }
}

#[tokio::test]
async fn durable_upgrade_does_not_change_a_live_v1_completion_contract() -> Result<()> {
    for status in [TaskStatus::Running, TaskStatus::AwaitingReview] {
        let (_tmp, s) = fixture().await?;
        let idea = workflow(&s)?;
        enroll(&s)?;
        s.db.set_task_status(&idea, "candidate", status)?;
        assert!(
            s.dispatch_control
                .write()
                .enroll_durable(&s.db, OWNER, Ok(Some(OWNER.to_owned())))
                .is_err()
        );
        assert!(s.db.meta_get(DURABLE)?.is_none());
        s.db.finish_delivery(&idea, "candidate", status, "v1 finished", None)?;
        activate(&s, OWNER, permit())?;
        assert_eq!(s.db.tasks(&idea)?[0].0.status, TaskStatus::Done);
    }
    Ok(())
}

fn bundle(path: &Path) -> Result<()> {
    std::fs::write(
        path.join(".gitignore"),
        "/worktrees/\n/Library/\n/_Staging/\n/.gamedev-studio/\n",
    )?;
    std::fs::create_dir_all(path.join(".gamedev-agent"))?;
    std::fs::write(path.join(".gamedev-agent/GLOBAL_RULES.md"), "rules")?;
    std::fs::create_dir_all(path.join("Packages/com.studio.agentbridge"))?;
    std::fs::write(
        path.join("Packages/com.studio.agentbridge/package.json"),
        "{}",
    )?;
    worktree::commit_all(path, "bundle")?;
    Ok(())
}

fn plan(studio: &Studio) -> Result<(String, String, String)> {
    let bp = blueprint::quick_edit_blueprint("change a fixture");
    let idea = studio.db.create_idea(
        "Test",
        "change a fixture",
        TaskKind::QuickEdit.label(),
        None,
    )?;
    studio.db.meta_set(&format!("quick-edit:{idea}"), "1")?;
    studio.db.set_blueprint(&idea, &bp)?;
    let nodes: Vec<_> = bp.to_dag()?.nodes().cloned().collect();
    studio.db.upsert_tasks(&idea, &nodes)?;
    studio.worktrees.ensure_integration_branch(&idea)?;
    studio.bind_plan(&idea, &bp)?;
    studio.set_gate(&idea, GateState::Approved)?;
    let task = nodes[0].id.clone();
    let (seq, created): (i64, i64) = studio.db.with(|c| {
        c.query_row(
            "SELECT seq,created_ms FROM ideas WHERE id=?1",
            [&idea],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
    })?;
    let hash = Sha256::digest(serde_json::to_vec(&(
        "mags-task-origin-v2",
        &idea,
        seq,
        created,
        &task,
    ))?)
    .iter()
    .map(|b| format!("{b:02x}"))
    .collect();
    Ok((idea, task, hash))
}

async fn open_copy(root: &Path) -> Result<Arc<Studio>> {
    let (tx, _) = crate::events::channel();
    let mut cfg = StudioConfig::default();
    cfg.harness.notifications = false;
    Studio::open(root, cfg, tx).await
}

// An actual worker turn on A is still in flight after the service's short
// grant expires. Neither a live nor a freshly restored copy may execute it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn durable_two_desktops_one_scripted_turn_across_expiry_and_restore() -> Result<()> {
    let Some(driver) = std::env::var_os("MAGS_TEST_DURABLE_AUTHORITY") else {
        return Ok(());
    };
    use crate::codex::client::fake::pair;
    let (server, owner) = Authority::start(Path::new(&driver))?;
    let ra = init_repo();
    bundle(ra.path())?;
    let a = open_copy(ra.path()).await?;
    let (client, mut agent) = pair();
    a.inject_server(client).await;
    let (idea, task, origin) = plan(&a)?;
    activate(&a, &owner, Authority::adapter(server.clone(), "A"))?;
    assert_eq!(
        server
            .lock()
            .send(json!({"op":"seed","idea":idea,"task":task,"origin":origin,"attempt":0}))?["status"],
        200
    );
    let snapshot = ra.path().join(".gamedev-studio/before-start.sqlite");
    a.db.with(|c| c.execute("VACUUM INTO ?1", [snapshot.to_str().unwrap()]))?;
    let job = tokio::spawn(a.clone().execute(idea.clone()));
    let thread = tokio::time::timeout(Duration::from_secs(20), agent.recv()).await?;
    assert_eq!(thread["method"], "thread/start");
    agent
        .reply(&thread, json!({"thread":{"id":"t1"},"model":"m"}))
        .await;
    let turn = tokio::time::timeout(Duration::from_secs(10), agent.recv()).await?;
    assert_eq!(turn["method"], "turn/start");
    agent
        .reply(
            &turn,
            json!({"turn":{"id":"u1","items":[],"status":"inProgress"}}),
        )
        .await;
    assert_eq!(
        server.lock().send(json!({"op":"advance","ms":17000}))?["status"],
        200
    );
    for done in [false, true] {
        let rb = init_repo();
        bundle(rb.path())?;
        let paths = ProjectPaths::new(rb.path());
        std::fs::create_dir_all(paths.studio_dir())?;
        std::fs::copy(&snapshot, paths.db_path())?;
        let b = open_copy(rb.path()).await?;
        let (peer, mut no_turn) = pair();
        b.inject_server(peer).await;
        activate(&b, &owner, Authority::adapter(server.clone(), "B"))?;
        let view = b.db.scheduler_view(&idea)?;
        assert_eq!(
            b.dispatch_order(
                &idea,
                &view.dag,
                vec![task.clone()],
                &BTreeSet::new(),
                false
            ),
            [task.clone()]
        );
        assert!(
            b.authorized_worker(&idea, &task, &view.version.shape)
                .await?
                .is_none()
        );
        assert_eq!(b.db.tasks(&idea)?[0].0.status, TaskStatus::Pending);
        assert_eq!(b.db.pending_durable_settlements(&owner, 2)?.len(), 1);
        settle(&b, &owner).await?;
        assert!(!b.db.has_pending_durable_dispatch()?);
        assert!(
            tokio::time::timeout(Duration::from_millis(50), no_turn.recv())
                .await
                .is_err()
        );
        let stats = server.lock().send(json!({"op":"stats"}))?;
        assert_eq!(stats["starts"], 1);
        assert_eq!(stats["settlements"], if done { 1 } else { 0 });
        assert_eq!(stats["denied"], if done { 2 } else { 1 });
        b.shutdown().await;
        if !done {
            let checkout = std::path::Path::new(thread["params"]["cwd"].as_str().unwrap());
            std::fs::write(
                checkout.join("Assets/_Project/Scripts/A.cs"),
                "class A { float speed = 7f; }\n",
            )?;
            agent.send(json!({"method":"item/agentMessage/delta","params":{"threadId":"t1","turnId":"u1","itemId":"m","delta":"Modified the disposable fixture."}})).await;
            agent.send(json!({"method":"turn/completed","params":{"threadId":"t1","turn":{"id":"u1","items":[],"status":"completed"}}})).await;
            tokio::time::timeout(Duration::from_secs(30), async {
                loop {
                    if a.db.tasks(&idea).unwrap()[0].0.status == TaskStatus::Done
                        && !a.db.has_pending_durable_dispatch().unwrap()
                    {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(75)).await;
                }
            })
            .await?;
        }
    }
    tokio::time::timeout(Duration::from_secs(20), job).await??;
    eprintln!(
        "Verified one scripted turn, one completion, and two stale-copy denials across 17 seconds and restore"
    );
    a.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn durable_pre_turn_pause_settles_after_parking_and_never_calls_agent() -> Result<()> {
    let root = init_repo();
    bundle(root.path())?;
    let s = open_copy(root.path()).await?;
    let (client, mut fake) = crate::codex::client::fake::pair();
    s.inject_server(client).await;
    let (idea, task, _) = plan(&s)?;
    let observed = Arc::new(Mutex::new(Vec::<DispatchIntent>::new()));
    let trace = observed.clone();
    activate(
        &s,
        OWNER,
        Arc::new(move |intent| {
            trace.lock().push(intent);
            Box::pin(async { Ok(()) })
        }),
    )?;
    let job = tokio::spawn(s.clone().execute(idea.clone()));
    let call = tokio::time::timeout(Duration::from_secs(30), fake.recv()).await?;
    assert_eq!(call["method"], "thread/start");
    s.clone()
        .set_paused(idea.clone(), Some(task.clone()), true)
        .await?;
    fake.reply(&call, json!({"thread":{"id":"hold"},"model":"m"}))
        .await;
    tokio::time::timeout(Duration::from_secs(15), async {
        while observed.lock().len() < 2 || s.db.has_pending_durable_dispatch().unwrap() {
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await?;
    let trace = observed.lock().clone();
    assert_eq!(trace.len(), 2);
    assert_eq!(trace[0].id, trace[1].id);
    assert_eq!(
        trace[1]
            .durable
            .as_ref()
            .unwrap()
            .settlement
            .as_ref()
            .unwrap()
            .outcome,
        "retryable"
    );
    assert_eq!(s.db.tasks(&idea)?[0].0.status, TaskStatus::Paused);
    assert!(
        tokio::time::timeout(Duration::from_millis(100), fake.recv())
            .await
            .is_err()
    );
    s.start_drain()?;
    tokio::time::timeout(Duration::from_secs(10), job).await??;
    s.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn durable_held_incumbent_only_sends_existing_settlements() -> Result<()> {
    let (_tmp, s) = fixture().await?;
    let idea = workflow(&s)?;
    activate(&s, OWNER, permit())?;
    let (slot, _, proof) = request(&s, &idea).await?;
    drop(proof);
    drop(slot);
    let n = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let count = n.clone();
    s.set_settlement_authorizer(Arc::new(move |intent| {
        assert!(intent.durable.unwrap().settlement.is_some());
        count.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Box::pin(async { Ok(()) })
    }));
    assert!(
        s.dispatch_holds(&idea)
            .0
            .unwrap()
            .contains("Sending saved results")
    );
    let shape = s.db.scheduler_view(&idea)?.version.shape;
    assert!(
        s.authorized_worker(&idea, "candidate", &shape)
            .await?
            .is_none()
    );
    settle(&s, OWNER).await?;
    assert_eq!(n.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(!s.db.has_pending_durable_dispatch()?);
    assert_eq!(s.db.tasks(&idea)?[0].0.status, TaskStatus::Pending);
    Ok(())
}
