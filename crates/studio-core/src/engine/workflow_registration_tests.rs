//! Exercise the real workflow execution loop with a disposable DB and an
//! offline account service. Never substitute a positive grant for recovery.
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

fn policy() -> RegistrationPolicy {
    RegistrationPolicy {
        policy: "a".repeat(64),
        binding: "b".repeat(64),
        scope: "c".repeat(40),
        sources: ["backlog", "desktop", "gdd", "quick"]
            .map(str::to_owned)
            .to_vec(),
        approvals: ["quick", "reviewed"].map(str::to_owned).to_vec(),
        max_tasks: 48,
        expires: crate::db::now_ms() / 1000 + 3600,
    }
}

fn waiting_callback() -> Arc<WorkflowRegistrar> {
    Arc::new(|_| Box::pin(std::future::pending()))
}

async fn stopped(s: &Studio, id: &str) -> Result<()> {
    tokio::time::timeout(Duration::from_secs(5), async {
        while s.executing.lock().contains(id) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .context("scheduler did not release the workflow execution reservation")?;
    Ok(())
}

#[tokio::test]
async fn registration_does_not_promote_legacy_queued_items_or_derived_jobs() -> Result<()> {
    let root = init_repo();
    bundle(root.path())?;
    let s = open_copy(root.path()).await?;
    let prompt = "quick: adjust speed";
    let old = s.enqueue_manual(prompt, &[], &[], 2)?;
    activate(&s, OWNER, permit())?;
    s.set_workflow_registrar(Some(policy()), Some(waiting_callback()))?;
    let imported = s.enqueue(prompt, &[], &[], 2)?;
    let new = s.enqueue_manual(prompt, &[], &[], 2)?;
    // The cached policy survives loss of connectivity. Submission still
    // links the queue and the approved quick-edit plan atomically.
    s.set_dispatch_authorizer(None);
    s.set_session_ready(false);
    for id in [old, imported, new] {
        assert!(s.db.claim_backlog(id)?);
        let idea = s
            .clone()
            .submit_origin(prompt.into(), vec![], None, Some(id))
            .await?
            .unwrap();
        assert_eq!(s.db.registration_required(&idea)?, id == new);
        assert_eq!(s.db.pending_registration(&idea)?.is_some(), id == new);
        let linked: String = s.db.with(|c| {
            c.query_row("SELECT idea_id FROM backlog WHERE id=?1", [id], |r| {
                r.get(0)
            })
        })?;
        assert_eq!(linked, idea);
        let node = s.db.tasks(&idea)?.remove(0).0;
        assert_eq!((node.status, node.attempts), (TaskStatus::Pending, 0));
    }
    s.set_workflow_registrar(None, None)?;
    let after = s
        .clone()
        .quick_edit("change after withdrawal".into())
        .await?;
    assert!(!s.db.registration_required(&after)?);
    s.shutdown().await;
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 3)]
async fn registration_in_flight_yields_capacity_and_cannot_cross_pause_or_generation() -> Result<()>
{
    let root = init_repo();
    bundle(root.path())?;
    let s = open_copy(root.path()).await?;
    let attempts = Arc::new(AtomicUsize::new(0));
    let (started, mut requests) = tokio::sync::mpsc::unbounded_channel();
    activate(
        &s,
        OWNER,
        Arc::new(|_| panic!("registration is not a task start")),
    )?;
    let calls = attempts.clone();
    s.set_workflow_registrar(
        Some(policy()),
        Some(Arc::new(move |request| {
            calls.fetch_add(1, Ordering::SeqCst);
            // A reply can belong only to its original request. A shared
            // Notify permit could otherwise leak from a dropped attempt.
            let (reply, response) = tokio::sync::oneshot::channel::<()>();
            started.send((request, reply)).unwrap();
            Box::pin(async move { response.await.map_err(|_| DispatchError::Unavailable) })
        })),
    )?;
    let slots = s.parallel.available_permits();
    let id = s.clone().quick_edit("adjust speed".into()).await?;
    let (original, first) = tokio::time::timeout(Duration::from_secs(5), requests.recv())
        .await
        .context("initial workflow registration never reached the adapter")?
        .unwrap();
    let req = s.db.pending_registration(&id)?.unwrap();
    assert_eq!(original, req);
    let node = s.db.tasks(&id)?.remove(0).0;
    let view = s.db.scheduler_view(&id)?;
    assert!(
        s.authorized_worker(&id, &node.id, &view.version.shape)
            .await?
            .is_none()
    );
    assert!(!s.db.has_pending_durable_dispatch()?);
    assert_eq!(s.parallel.available_permits(), slots);
    assert_eq!(s.active_features()?, 0);
    assert!(s.checkout_lock.try_lock().is_some());
    s.clone().execute(id.clone()).await;
    assert_eq!(attempts.load(Ordering::SeqCst), 1);
    s.clone().set_paused(id.clone(), None, true).await?;
    assert!(s.db.registration_required(&id)?);
    assert_eq!(s.db.tasks(&id)?[0].0.attempts, 0);
    s.clone().set_paused(id.clone(), None, false).await?;
    // Even if the pre-pause service reply arrives after resume, read back
    // the original receipt under the new generation before admitting work.
    let _ = first.send(());
    let (replay, second) = tokio::time::timeout(Duration::from_secs(5), requests.recv())
        .await
        .context("resume did not re-read the original registration")?
        .unwrap();
    assert_eq!(replay, req);
    s.set_dispatch_authorizer(None);
    s.set_session_ready(false);
    let _ = second.send(());
    assert_eq!(s.db.pending_registration(&id)?, Some(req));
    assert_eq!(attempts.load(Ordering::SeqCst), 2);
    assert!(s.db.registration_required(&id)?);
    s.clone().end_workflow(id.clone(), false).await?;
    stopped(&s, &id).await?;
    assert!(s.db.meta_get(&format!("mags-cancelled:{id}"))?.is_some());
    assert_eq!(s.db.tasks(&id)?[0].0.attempts, 0);
    s.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn registration_cancel_before_wait_does_not_sleep_offline() -> Result<()> {
    let (_tmp, s) = fixture().await?;
    let id = workflow(&s)?;
    s.set_session_ready(false);
    let view = s.db.scheduler_view(&id)?;
    assert!(view.approved && !view.cancelled && !view.held);
    drop(view);
    // Reproduce the interleaving between execute's view and the registration
    // wait. end_workflow's wake has already happened. There will be no retry
    // or later notification to rescue a missed cancellation.
    s.clone().end_workflow(id.clone(), false).await?;
    let mut wait = RegistrationWait::default();
    tokio::time::timeout(
        Duration::from_millis(500),
        s.await_registration(&id, &mut wait),
    )
    .await
    .context("cancelled workflow waited for an offline registration retry")?;
    s.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn registration_cancel_releases_unresponsive_adapter_without_a_retry() -> Result<()> {
    let root = init_repo();
    bundle(root.path())?;
    let s = open_copy(root.path()).await?;
    activate(&s, OWNER, Arc::new(|_| panic!("cancelled work started")))?;
    let (started, mut requests) = tokio::sync::mpsc::unbounded_channel();
    s.set_workflow_registrar(
        Some(policy()),
        Some(Arc::new(move |request| {
            started.send(request).unwrap();
            Box::pin(std::future::pending())
        })),
    )?;
    let id = s.clone().quick_edit("adjust speed".into()).await?;
    let request = tokio::time::timeout(Duration::from_secs(5), requests.recv())
        .await?
        .unwrap();
    assert_eq!(request.idea, id);
    s.clone().end_workflow(id.clone(), false).await?;
    stopped(&s, &id).await?;
    assert!(requests.try_recv().is_err());
    assert!(s.db.registration_required(&id)?);
    assert!(!s.db.has_pending_durable_dispatch()?);
    assert_eq!(s.db.tasks(&id)?[0].0.attempts, 0);
    s.shutdown().await;
    Ok(())
}

fn send_registration(
    server: &Mutex<Authority>,
    request: &WorkflowRegistration,
    desktop: &str,
) -> Result<Value> {
    let mut body = serde_json::to_value(request)?;
    assert!(body.get("binding").is_none() && body.get("scope").is_none());
    body["op"] = json!("register-workflow-v2");
    let reply = server
        .lock()
        .send(json!({"op":"register","desktop":desktop,"request":body}))?;
    assert_eq!(reply["status"], 200, "{reply}");
    let receipt = &reply["body"];
    assert_eq!(receipt["registered"], true);
    assert_eq!(receipt["manifest"], request.manifest);
    assert_eq!(receipt["birth"], request.birth);
    assert_eq!(receipt["scope"], request.scope);
    assert_eq!(receipt["idea"], request.idea);
    assert_eq!(receipt["policy"], request.policy);
    assert_eq!(receipt["count"], request.tasks.split(',').count());
    assert!(receipt.get("admitted").is_none() && receipt.get("ttlMs").is_none());
    Ok(receipt.clone())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn registration_lost_reply_reopens_on_a_second_desktop_without_duplicate_work() -> Result<()>
{
    let Some(path) = std::env::var_os("MAGS_TEST_DURABLE_AUTHORITY") else {
        return Ok(());
    };
    let (server, owner, hello) = Authority::open_bridge(Path::new(&path), true)?;
    let mut grant = policy();
    grant.scope = hello["scope"].as_str().unwrap().into();
    grant.binding = hello["binding"].as_str().unwrap().into();
    grant.policy = hello["policy"].as_str().unwrap().into();
    let root = init_repo();
    bundle(root.path())?;
    let a = open_copy(root.path()).await?;
    let (sender, mut messages) = tokio::sync::mpsc::unbounded_channel();
    let service = server.clone();
    activate(
        &a,
        &owner,
        Arc::new(|_| panic!("lost reply must never permit a task")),
    )?;
    a.set_workflow_registrar(
        Some(grant),
        Some(Arc::new(move |request| {
            let receipt = send_registration(&service, &request, "A").unwrap();
            sender.send((request, receipt)).unwrap();
            Box::pin(async { Err(DispatchError::Unavailable) })
        })),
    )?;
    let id = a
        .clone()
        .quick_edit("edit speed from a fresh approved prompt".into())
        .await?;
    let (original, receipt) = tokio::time::timeout(Duration::from_secs(10), messages.recv())
        .await?
        .unwrap();
    assert_eq!(original.idea, id);
    assert_eq!(a.db.pending_registration(&id)?, Some(original.clone()));
    assert!(!a.db.has_pending_durable_dispatch()?);
    assert_eq!(server.lock().send(json!({"op":"stats"}))?["starts"], 0);
    a.shutdown().await;
    stopped(&a, &id).await?;
    drop(a);
    let b = open_copy(root.path()).await?;
    let (client, mut agent) = crate::codex::client::fake::pair();
    b.inject_server(client).await;
    assert_eq!(b.db.pending_registration(&id)?, Some(original.clone()));
    activate(&b, &owner, Authority::adapter(server.clone(), "B"))?;
    let called = Arc::new(AtomicUsize::new(0));
    let (service, seen) = (server.clone(), called.clone());
    // The original delegation is no longer advertised. Only exact readback
    // can succeed, and it still requires a separate per-task start.
    b.set_workflow_registrar(
        None,
        Some(Arc::new(move |req| {
            assert_eq!(req, original);
            seen.fetch_add(1, Ordering::SeqCst);
            let replay = send_registration(&service, &req, "B").unwrap();
            assert_eq!(receipt["manifest"], replay["manifest"]);
            assert_ne!(receipt["session"], replay["session"]);
            Box::pin(async { Ok(()) })
        })),
    )?;
    assert_eq!(b.resume_incomplete()?, 1);
    let thread = tokio::time::timeout(Duration::from_secs(20), agent.recv()).await?;
    assert_eq!(thread["method"], "thread/start");
    agent
        .reply(&thread, json!({"thread":{"id":"t2"},"model":"m"}))
        .await;
    let turn = tokio::time::timeout(Duration::from_secs(10), agent.recv()).await?;
    assert_eq!(turn["method"], "turn/start");
    agent
        .reply(
            &turn,
            json!({"turn":{"id":"u2","items":[],"status":"inProgress"}}),
        )
        .await;
    let checkout = Path::new(thread["params"]["cwd"].as_str().unwrap());
    std::fs::write(
        checkout.join("Assets/_Project/Scripts/A.cs"),
        "class A { float speed = 9f; }\n",
    )?;
    agent.send(json!({"method":"item/agentMessage/delta","params":{"threadId":"t2","turnId":"u2","itemId":"m","delta":"Edited speed."}})).await;
    agent.send(json!({"method":"turn/completed","params":{"threadId":"t2","turn":{"id":"u2","items":[],"status":"completed"}}})).await;
    tokio::time::timeout(Duration::from_secs(30), async {
        loop {
            if b.db.tasks(&id).unwrap()[0].0.status == TaskStatus::Done
                && !b.db.has_pending_durable_dispatch().unwrap()
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        }
    })
    .await?;
    stopped(&b, &id).await?;
    assert_eq!(called.load(Ordering::SeqCst), 1);
    assert!(b.db.pending_registration(&id)?.is_none());
    let stats = server.lock().send(json!({"op":"stats"}))?;
    assert_eq!(stats["starts"], 1);
    assert_eq!(stats["settlements"], 1);
    assert_eq!(b.resume_incomplete()?, 0);
    eprintln!(
        "Verified new local Quick Edit, dropped registration reply, restored desktop B, one admitted scripted turn and one completion."
    );
    b.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn registration_shutdown_before_wait_releases_the_reservation_immediately() -> Result<()> {
    let root = init_repo();
    bundle(root.path())?;
    let studio = open_copy(root.path()).await?;
    let id = workflow(&studio)?;
    // The run loop checked shutdown, read its scheduler view and dropped it.
    // Shutdown can notify all waiters before this call subscribes to wakeups.
    studio.start_drain()?;
    let mut wait = RegistrationWait::default();
    tokio::time::timeout(
        Duration::from_millis(500),
        studio.await_registration(&id, &mut wait),
    )
    .await
    .context("registration slept after handoff had already signalled")?;
    studio.abort_drain();
    studio.shutdown().await;
    assert!(!studio.draining());
    tokio::time::timeout(
        Duration::from_millis(500),
        studio.await_registration(&id, &mut wait),
    )
    .await
    .context("registration slept after shutdown had already signalled")?;
    Ok(())
}
