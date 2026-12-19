use super::*;
use crate::worktree::tests::init_repo;
use crate::agent_capacity::AgentPermit;

const OWNER: &str = "11111111-1111-4111-8111-111111111111/22222222-2222-4222-8222-222222222222";

async fn fixture() -> Result<(tempfile::TempDir, Arc<Studio>)> {
    let root = init_repo();
    let (tx, _) = crate::events::channel();
    let mut cfg = StudioConfig::default();
    cfg.harness.max_parallel_agents = 1;
    let studio = Studio::open(root.path(), cfg, tx).await?;
    Ok((root, studio))
}

fn workflow(studio: &Studio) -> Result<String> {
    let idea = studio.db.create_idea("local", "test", "feature", None)?;
    studio.db.set_gate(&idea, GateState::Approved)?;
    let mut node = blueprint::quick_edit_blueprint("edit")
        .to_dag()?
        .nodes()
        .next()
        .unwrap()
        .clone();
    node.id = "candidate".into();
    node.deps.clear();
    node.attempts = 2;
    studio.db.upsert_tasks(&idea, &[node])?;
    Ok(idea)
}

// Inject only the external binding read. Do not write an account file or
// change process-global config, even while another test runs.
fn enroll(studio: &Studio) -> Result<()> {
    studio
        .dispatch_control
        .write()
        .enroll(&studio.db, OWNER, Ok(Some(OWNER.into())))
}

fn permit() -> Arc<DispatchAuthorizer> {
    Arc::new(|_| Box::pin(async { Ok(()) }))
}

fn offer(studio: &Studio, idea: &str) -> Result<String> {
    let view = studio.db.scheduler_view(idea)?;
    let ready = studio.dispatch_order(
        idea,
        &view.dag,
        vec!["candidate".into()],
        &BTreeSet::new(),
        false,
    );
    assert_eq!(ready, ["candidate"]);
    Ok(view.version.shape)
}

async fn request(studio: &Studio, idea: &str) -> Result<(AgentPermit, Version, Proof)> {
    let shape = offer(studio, idea)?;
    studio
        .authorized_worker(idea, "candidate", &shape)
        .await?
        .context("no admission")
}

#[tokio::test]
async fn enrollment_seals_legacy_claim_and_only_exact_current_grant_commits() -> Result<()> {
    let (_root, s) = fixture().await?;
    let idea = workflow(&s)?;
    let (permit, initial, legacy) = request(&s, &idea).await?;
    assert!(legacy.grant.is_none());
    enroll(&s)?;
    assert!(s.requires_dispatch_authorizer());
    assert!(!s.session_ready());
    assert!(!s.claim_dispatch(&idea, "candidate", &initial, legacy)?);
    drop(permit);
    s.set_session_ready(true);
    assert!(
        s.authorized_worker(&idea, "candidate", &initial.shape)
            .await?
            .is_none()
    );
    assert!(s.dispatch_holds(&idea).0.is_some());

    let calls = Arc::new(Mutex::new(Vec::new()));
    let observed = calls.clone();
    s.set_dispatch_authorizer(Some(Arc::new(move |intent| {
        observed.lock().push(intent);
        Box::pin(async { Ok(()) })
    })));
    let (lease, version, proof) = request(&s, &idea).await?;
    let grant = proof.grant.as_ref().unwrap().intent.clone();
    assert_eq!(*calls.lock(), vec![grant.clone()]);
    assert_eq!(grant.idea, idea);
    assert_eq!(grant.task, "candidate");
    assert_eq!(grant.attempt, 2);
    assert_eq!(grant.stamp, s.db.dispatch_stamp(&idea)?);
    assert_eq!(
        grant.stamp,
        s.db.account_activity()?[0]["stamp"].as_str().unwrap()
    );
    assert_eq!(grant.version.len(), 64);
    assert_eq!(grant.version, digest(&version));
    assert_eq!(Uuid::parse_str(&grant.id)?.to_string(), grant.id);
    // An ordinary same-identity refresh must not starve pending starts.
    enroll(&s)?;
    s.set_session_ready(true);
    assert!(s.claim_dispatch(&idea, "candidate", &version, proof)?);
    assert!(
        s.db.meta_get(&format!("dispatch-used-v1:{}", grant.id))?
            .is_some()
    );
    assert_eq!(s.db.tasks(&idea)?[0].0.status, TaskStatus::Running);
    assert!(!s.db.reserve_authorized(
        &idea,
        "candidate",
        &version,
        &grant.stamp,
        &grant.id,
        OWNER,
        grant.attempt,
        || true
    )?);
    drop(lease);
    Ok(())
}

#[tokio::test]
async fn stale_generation_stale_clocks_and_changed_policy_never_publish_running() -> Result<()> {
    let (_root, s) = fixture().await?;
    let idea = workflow(&s)?;
    enroll(&s)?;
    let callback = permit();
    s.set_dispatch_authorizer(Some(callback.clone()));
    s.set_session_ready(true);
    let mut ids = HashSet::new();
    for scenario in 0..9 {
        let (_slot, version, mut proof) = request(&s, &idea).await?;
        let grant = proof.grant.as_mut().unwrap();
        assert!(ids.insert(grant.intent.id.clone()));
        match scenario {
            0 => {
                s.set_session_ready(false);
                s.set_session_ready(true);
            }
            1 => {
                s.set_dispatch_authorizer(None);
                s.set_dispatch_authorizer(Some(callback.clone()));
            }
            2 => grant.start -= LEASE,
            3 => grant.wall -= LEASE.as_millis() as i64,
            4 => grant.wall += 60_000,
            5 => grant.intent.task = "another-task".into(),
            6 => {
                s.db.meta_set(&format!("mags-control:{idea}"), "external")?;
            }
            7 => grant.intent.attempt += 1,
            8 => {
                s.db.meta_set(&format!("mags-pause:{idea}/candidate"), "1")?;
            }
            _ => unreachable!(),
        }
        assert!(
            !s.claim_dispatch(&idea, "candidate", &version, proof)?,
            "scenario {scenario}"
        );
        assert!(s.pause_signals.lock().is_empty());
        let node = &s.db.tasks(&idea)?[0].0;
        assert_eq!(node.status, TaskStatus::Pending);
        assert_eq!(node.attempts, 2);
    }
    Ok(())
}

#[tokio::test]
async fn pending_grant_leaves_capacity_free_and_disconnect_cancels_it() -> Result<()> {
    let (_root, s) = fixture().await?;
    let first = workflow(&s)?;
    let second = workflow(&s)?;
    enroll(&s)?;
    let entered = Arc::new(Notify::new());
    let signal = entered.clone();
    let blocked = first.clone();
    s.set_dispatch_authorizer(Some(Arc::new(move |intent| {
        let stall = intent.idea == blocked;
        let signal = signal.clone();
        Box::pin(async move {
            if stall {
                signal.notify_one();
                std::future::pending::<()>().await;
            }
            Ok(())
        })
    })));
    s.set_session_ready(true);
    let shape = offer(&s, &first)?;
    let owner = s.clone();
    let old = first.clone();
    let ongoing =
        tokio::spawn(async move { owner.authorized_worker(&old, "candidate", &shape).await });
    tokio::time::timeout(Duration::from_secs(3), entered.notified()).await?;
    assert_eq!(s.parallel.available_permits(), 1);
    assert!(s.running.lock().is_empty());
    let (slot, version, proof) = request(&s, &second).await?;
    assert!(s.claim_dispatch(&second, "candidate", &version, proof)?);
    drop(slot);
    s.set_session_ready(false);
    s.set_session_ready(true);
    assert!(
        tokio::time::timeout(Duration::from_secs(2), ongoing)
            .await???
            .is_none()
    );
    assert_eq!(s.db.tasks(&first)?[0].0.status, TaskStatus::Pending);
    assert_eq!(s.db.tasks(&second)?[0].0.status, TaskStatus::Running);
    Ok(())
}

#[tokio::test]
async fn completion_during_authorization_releases_a_sibling_without_polling() -> Result<()> {
    let (_root, s) = fixture().await?;
    let id = workflow(&s)?;
    let candidate = s.db.tasks(&id)?.remove(0).0;
    let mut source = candidate.clone();
    source.id = "source".into();
    source.status = TaskStatus::Running;
    let mut child = candidate.clone();
    child.id = "child".into();
    child.deps = vec![source.id.clone()];
    s.db.upsert_tasks(&id, &[candidate, source, child])?;
    enroll(&s)?;
    s.set_session_ready(true);
    let (sent, mut calls) = tokio::sync::mpsc::unbounded_channel();
    s.set_dispatch_authorizer(Some(Arc::new(move |intent| {
        let (release, wait) = tokio::sync::oneshot::channel::<()>();
        sent.send((intent.task, release)).unwrap();
        Box::pin(async move {
            wait.await.unwrap();
            Err(DispatchError::Denied)
        })
    })));
    let observe = async {
        let (first, release) = calls.recv().await.unwrap();
        assert_eq!(first, "candidate");
        assert_eq!(s.parallel.available_permits(), 1);
        s.db.set_task_status(&id, "source", TaskStatus::Done)?;
        let start = Instant::now();
        s.wake.notify_waiters();
        release.send(()).unwrap();
        // The fallback poll is three seconds. The completion must survive
        // the time between the schedule snapshot and entering the wait.
        let (second, finish) = tokio::time::timeout(Duration::from_secs(1), calls.recv())
            .await?.unwrap();
        assert_eq!(second, "child");
        eprintln!("scheduler completion during authorization to sibling request {:?}", start.elapsed());
        finish.send(()).unwrap();
        tokio::task::yield_now().await;
        s.wake.notify_waiters();
        assert!(tokio::time::timeout(Duration::from_millis(60), calls.recv()).await.is_err());
        assert_eq!(s.dispatch_holds(&id).1.len(), 2);
        assert_eq!(s.parallel.available_permits(), 1);
        for (node, _, _) in s.db.tasks(&id)? {
            assert_eq!(node.attempts, 2);
            assert_eq!(node.status, if node.id == "source" { TaskStatus::Done } else { TaskStatus::Pending });
        }
        Ok(())
    };
    tokio::select! {
        _ = s.clone().execute(id.clone()) => panic!("workflow exited while its tasks were held"),
        result = tokio::time::timeout(Duration::from_secs(5), observe) => result?,
    }
}

#[tokio::test]
#[ignore = "file-backed fan-out benchmark, run separately from parallel tests"]
async fn fanout_commit_to_admission() -> Result<()> {
    for (size, samples) in [(1_000, 30), (10_000, 3)] {
        let (_root, s) = fixture().await?;
        let id = workflow(&s)?;
        let nodes: Vec<_> = (0..size).map(|i| {
            let name = if i == 0 { "candidate".to_owned() } else { format!("task-{i:05}") };
            let mut deps = Vec::new();
            if i >= 6 {
                deps.push("candidate".to_owned());
                for j in 1..=if i < 36 { 5 } else { 4 } {
                    deps.push(format!("task-{j:05}"));
                }
            }
            crate::dag::TaskNode {
                detail: format!("Write Assets/{name}.cs"),
                title: name.clone(),
                id: name,
                role: Role::UnitySystems,
                status: if i < 6 { TaskStatus::Done } else { TaskStatus::Pending },
                consumes_assets: vec![],
                attempts: 0,
                deps,
            }
        }).collect();
        assert_eq!(nodes.iter().map(|n| n.deps.len()).sum::<usize>(), size * 5);
        s.db.upsert_tasks(&id, &nodes)?;
        let mut frontier = Vec::new();
        let mut decisions = Vec::new();
        for _ in 0..samples {
            s.db.set_task_status(&id, "candidate", TaskStatus::Running)?;
            let before = s.db.scheduler_view(&id)?;
            assert!(before.dag.ready(&BTreeSet::new()).is_empty());
            drop(before);
            s.db.set_task_status(&id, "candidate", TaskStatus::Done)?;
            let start = Instant::now();
            let view = s.db.scheduler_view(&id)?;
            let assets = s.scheduler_assets(&id, &view)?;
            let ready = view.dag.ready_workers(&assets, &HashSet::new());
            frontier.push(start.elapsed());
            assert_eq!(ready.len(), size - 6);
            let selected = s.dispatch_view(&id, &view.dag, ready, &assets, false, &view);
            decisions.push(start.elapsed());
            assert_eq!(selected.len(), 1);
            assert!(selected[0].starts_with("task-"));
            assert!(view.dag.ready_worker(&selected[0], &assets, &HashSet::new()));
            assert!(s.running.lock().is_empty());
        }
        frontier.sort_unstable();
        decisions.sort_unstable();
        let p95 = (samples * 95usize).div_ceil(100) - 1;
        eprintln!("scheduler file-backed nodes={size} edges={} ready={} samples={samples} frontier_p95={:?} decision_p95={:?} first_and_warm_max={:?}",
            size * 5, size - 6, frontier[p95], decisions[p95], decisions[samples - 1]);
    }
    Ok(())
}

#[tokio::test]
async fn temporary_denial_preserves_attempts_and_releases_other_workflows() -> Result<()> {
    let (_root, s) = fixture().await?;
    let first = workflow(&s)?;
    let second = workflow(&s)?;
    enroll(&s)?;
    s.set_session_ready(true);
    for failure in [
        DispatchError::Conflict,
        DispatchError::Unavailable,
        DispatchError::Denied,
    ] {
        s.set_dispatch_authorizer(Some(Arc::new(move |_| {
            Box::pin(async move { Err(failure) })
        })));
        let shape = offer(&s, &first)?;
        assert!(
            s.authorized_worker(&first, "candidate", &shape)
                .await?
                .is_none()
        );
        assert_eq!(s.dispatch_holds(&first).1["candidate"], reason(failure));
        assert_eq!(s.db.decisions(&first)?["candidate"], reason(failure));
        assert!(s.dispatch_holds(&second).1.is_empty());
        assert_eq!(s.parallel.available_permits(), 1);
        assert_eq!(s.db.tasks(&first)?[0].0.attempts, 2);
        assert!(s.pause_signals.lock().is_empty());
    }
    let _shape = offer(&s, &second)?;
    Ok(())
}

#[tokio::test]
async fn enrollment_survives_reopen_and_corruption_never_restores_offline_mode() -> Result<()> {
    let (root, s) = fixture().await?;
    let cold = Control::from_binding(&s.db, Ok(Some(OWNER.into())));
    assert!(matches!(cold.enrollment, Enrollment::Legacy));
    assert!(!cold.session.current(crate::db::now_ms()));
    let offline = Control::from_binding(&s.db, Ok(None));
    assert!(matches!(offline.session, AdmissionSession::Local));
    let damaged = Control::from_binding(&s.db, Err(anyhow::anyhow!("unreadable")));
    assert!(matches!(damaged.enrollment, Enrollment::Invalid));
    enroll(&s)?;
    assert_eq!(s.db.meta_get(MARKER)?.as_deref(), Some(OWNER));
    let matched = Control::from_binding(&s.db, Ok(Some(OWNER.into())));
    assert!(matches!(&matched.enrollment, Enrollment::Required(scope) if scope == OWNER));
    assert!(!matched.session.current(crate::db::now_ms()));
    assert!(matched.callback.is_none());
    // There is deliberately no external binding for this isolated DB.
    let restored = Control::load(&s.db, root.path());
    assert!(matches!(restored.enrollment, Enrollment::Invalid));
    assert!(!restored.session.current(crate::db::now_ms()));
    // A different account must neither inherit nor overwrite the record.
    let other = OWNER.replace('1', "3");
    assert!(
        s.dispatch_control
            .write()
            .enroll(&s.db, &other, Ok(Some(other.clone())))
            .is_err()
    );
    assert_eq!(s.db.meta_get(MARKER)?.as_deref(), Some(OWNER));
    assert!(s.dispatch_holds("workflow").0.is_some());
    s.db.meta_set(MARKER, "invalid")?;
    assert!(enroll(&s).is_err());
    s.set_session_ready(true);
    s.set_dispatch_authorizer(Some(permit()));
    assert!(s.requires_dispatch_authorizer());
    assert!(s.dispatch_holds("workflow").0.is_some());
    s.db.meta_set("dispatch-holds-v1:x", "old")?;
    s.db.meta_set("dispatch-used-v1:x", "one-time")?;
    s.use_local_session();
    assert!(s.requires_dispatch_authorizer());
    assert!(!s.session_ready());
    assert!(
        s.unlink_checked(OWNER, || panic!("corrupt marker"))
            .is_err()
    );
    s.db.meta_set(MARKER, OWNER)?;
    // Repairing the binding invalidates predecessor stamps, even if the
    // account is restored to its previous value. Only a new hold is valid.
    assert!(s.db.meta_get("dispatch-holds-v1:x")?.is_none());
    assert_eq!(
        s.db.meta_get("dispatch-used-v1:x")?.as_deref(),
        Some("one-time")
    );
    s.db.meta_set("dispatch-holds-v1:x", "fresh")?;
    assert!(
        s.unlink_checked(&other, || panic!("wrong account"))
            .is_err()
    );
    assert!(s.unlink_checked(OWNER, || Ok(false)).is_err());
    assert_eq!(s.db.meta_get(MARKER)?.as_deref(), Some(OWNER));
    assert_eq!(
        s.db.meta_get("dispatch-holds-v1:x")?.as_deref(),
        Some("fresh")
    );
    s.unlink_checked(OWNER, || Ok(true))?;
    assert!(!s.requires_dispatch_authorizer());
    assert!(s.db.meta_get(MARKER)?.is_none());
    assert!(s.db.meta_get("dispatch-holds-v1:x")?.is_none());
    assert!(s.db.meta_get("dispatch-used-v1:x")?.is_some());
    Ok(())
}

#[path = "durable_dispatch_tests.rs"]
mod durable_tests;
