use super::*;
use crate::{db::Db, roles::Role};
use std::sync::Arc;
fn task(id: &str, deps: &[&str]) -> TaskNode {
    TaskNode {
        id: id.into(),
        role: Role::UnitySystems,
        title: id.into(),
        detail: String::new(),
        deps: deps.iter().map(|s| s.to_string()).collect(),
        consumes_assets: vec![],
        attempts: 0,
        status: TaskStatus::Pending,
    }
}
#[test]
fn reduction_preserves_all_inputs_and_cycles_only_name_participants() {
    let dag = Dag::from_nodes(vec![
        task("a", &[]),
        task("b", &["a"]),
        task("qa", &["a", "b", "b"]),
    ])
    .unwrap();
    assert_eq!(dag.display_edges()["qa"], ["b"]);
    assert_eq!(dag.get("qa").unwrap().deps, ["a", "b"]);
    let stats = estimate(
        &dag,
        &BTreeMap::from([("unity-systems".into(), vec![60000; 10])]),
    );
    assert_eq!(stats.forecast_minutes, Some([3; 3]));
    assert_eq!(stats.impacted["a"], 2);
    assert_eq!(stats.path, ["a", "b", "qa"]);
    let bad = Dag::from_nodes(vec![
        task("a", &["b"]),
        task("b", &["a"]),
        task("c", &["b"]),
    ])
    .unwrap_err();
    assert_eq!(
        bad,
        crate::dag::DagError::Cycle(vec!["a".into(), "b".into()])
    );
}
#[test]
fn dispatch_ages_shares_and_releases_files_on_drop() {
    let q = Arc::new(parking_lot::Mutex::new(admission::Queue::default()));
    let mut n = task("edit", &[]);
    n.detail = "Write Assets/Player.cs".into();
    let dg = Dag::from_nodes(vec![n]).unwrap();
    let e = estimate(&dg, &Default::default());
    let now = admission::age_ms();
    for (idea, priority) in [("a", 1), ("b", 5)] {
        q.lock()
            .offer(idea, &dg, &["edit".into()], &e, priority, now);
    }
    let permit = admission::Queue::reserve(&q, "a", "edit", 8).unwrap();
    assert!(admission::Queue::reserve(&q, "b", "edit", 8).is_none());
    drop(permit);
    assert!(admission::Queue::reserve(&q, "b", "edit", 8).is_some());
    q.lock().pressure(now, 8);
    assert_eq!(q.lock().ceiling(now, 8), 4);
    assert_eq!(q.lock().ceiling(now + 30001, 8), 5);
}
#[test]
fn atomic_transitions_recheck_ready_and_route_messages() {
    let d = Db::open_in_memory().unwrap();
    let a = d.create_idea("a", "a", "Full-Feature", None).unwrap();
    let b = d.create_idea("b", "b", "Full-Feature", None).unwrap();
    d.upsert_tasks(&a, &[task("first", &[]), task("second", &["first"])])
        .unwrap();
    assert!(!d.reserve_task(&a, "second").unwrap());
    assert!(d.reserve_task(&a, "first").unwrap());
    let body = serde_json::json!({"kind":"request","target":b,"message":"check API"}).to_string();
    for _ in 0..2 {
        d.publish_note(&a, "first", &body).unwrap();
    }
    assert_eq!(d.inbox(&b, "answer").unwrap().len(), 1);
    d.set_task_status(&a, "first", TaskStatus::Done).unwrap();
    assert!(d.reserve_task(&a, "second").unwrap());
    assert_eq!(
        d.with(|c| c.query_row(
            "SELECT count(*) FROM workflow_events WHERE state='running'",
            [],
            |r| r.get::<_, i64>(0)
        ))
        .unwrap(),
        2
    );
    d.with(|c| c.execute_batch("BEGIN;UPDATE tasks SET status='done';ROLLBACK;"))
        .unwrap();
    assert_eq!(
        d.with(|c| c.query_row(
            "SELECT count(*) FROM workflow_events WHERE state='done'",
            [],
            |r| r.get::<_, i64>(0)
        ))
        .unwrap(),
        1
    );
    for _ in 0..2 {
        d.record_memory(Role::UnitySystems, "Entry", None).unwrap();
    }
    assert_eq!(
        d.role_notes(Role::UnitySystems)
            .unwrap()
            .matches("Entry")
            .count(),
        1
    );
}
#[test]
fn docs_ownership_is_scoped_to_written_deliverables() {
    let mut n = task("freeze", &[]);
    n.role = Role::Orchestrator;
    n.detail = "Write Docs/Design/HJB-28/Interactions.md, revision C1.".into();
    assert!(admission::needs_doc_checkout(&n));
    n.detail = "Inspect only Docs/Design/HJB-28/Interactions.md".into();
    assert!(!admission::needs_doc_checkout(&n));
    n.detail = "Record the dependency ledger.".into();
    let mut scope = crate::blueprint::TaskContract {
        targets: vec!["Docs/Design/HJB-26/contract-register.md".into()],
        ..Default::default()
    };
    assert!(admission::approved_doc_checkout(&n, &scope));
    scope.read_only = true;
    assert!(!admission::approved_doc_checkout(&n, &scope));
    scope.read_only = false;
    scope.targets = vec!["Assets/Other.cs".into()];
    assert!(!admission::approved_doc_checkout(&n, &scope));
}

#[test]
fn restored_graph_recomputes_indexes_and_rejects_missing_nodes() {
    let d = Dag::from_nodes(vec![task("z", &[]), task("a", &["z"])]).unwrap();
    let mut doc = serde_json::to_value(&d).unwrap();
    assert!(doc.get("children").is_none());
    doc["children"] = serde_json::json!({"a":["absent"]});
    let restored: Dag = serde_json::from_value(doc.clone()).unwrap();
    assert_eq!(restored.dependents("z"), ["a"]);
    assert_eq!(restored.topo_order(), ["z", "a"]);
    doc["order"] = serde_json::json!(["a"]);
    assert!(serde_json::from_value::<Dag>(doc).is_err());
}

#[test]
fn incremental_frontier_tracks_retries_and_preserves_asset_and_reservation_checks() {
    let mut last = task("last", &["x", "y", "x"]);
    last.consumes_assets.push("voice".to_owned());
    let mut dag = Dag::from_nodes(vec![
        last,
        task("x", &[]),
        task("y", &[]),
        task("other", &[]),
    ])
    .unwrap();
    let accepted = BTreeSet::from(["voice".to_owned()]);
    for (id, next) in [
        ("x", TaskStatus::Done),
        ("y", TaskStatus::Done),
        ("y", TaskStatus::Done),
        ("x", TaskStatus::Failed),
        ("x", TaskStatus::Ready),
        ("x", TaskStatus::Running),
        ("x", TaskStatus::Done),
        ("last", TaskStatus::Paused),
        ("last", TaskStatus::Ready),
    ] {
        dag.set_status(id, next);
        for assets in [&accepted, &BTreeSet::new()] {
            let expected: Vec<_> = dag
                .nodes()
                .filter(|n| {
                    matches!(n.status, TaskStatus::Ready | TaskStatus::Pending)
                        && n.deps
                            .iter()
                            .all(|p| dag.get(p).unwrap().status == TaskStatus::Done)
                        && n.consumes_assets.iter().all(|a| assets.contains(a))
                })
                .map(|n| n.id.clone())
                .collect();
            assert_eq!(dag.ready(assets), expected);
            let restored: Dag = serde_json::from_slice(&serde_json::to_vec(&dag).unwrap()).unwrap();
            assert_eq!(restored.ready(assets), expected);
        }
    }
    assert_eq!(dag.ready(&accepted), ["last", "other"]);
    assert_eq!(
        dag.ready_workers(&accepted, &HashSet::from(["x".to_owned()])),
        ["other"]
    );
}

#[test]
fn pool_limits_respect_in_flight_tasks_without_blocking_another_specialty() {
    let q = Arc::new(parking_lot::Mutex::new(admission::Queue::default()));
    let mut audio = task("sound", &[]);
    audio.role = Role::AudioSound;
    let dag = Dag::from_nodes(vec![task("a", &[]), task("b", &[]), audio]).unwrap();
    let estimate = estimate(&dag, &Default::default());
    let now = admission::age_ms();
    q.lock()
        .set_pool_limits(&BTreeMap::from([("implementation".into(), 1)]));
    q.lock().offer(
        "feature",
        &dag,
        &["a".into(), "b".into(), "sound".into()],
        &estimate,
        1,
        now,
    );
    let (nominated, wait) = q.lock().order(now, 3);
    assert_eq!(nominated.len(), 2);
    assert!(wait.values().next().unwrap().contains("Implementation"));
    let a = admission::Queue::reserve(&q, "feature", "a", 3).unwrap();
    assert!(admission::Queue::reserve(&q, "feature", "b", 3).is_none());
    let audio = admission::Queue::reserve(&q, "feature", "sound", 3).unwrap();
    drop(a);
    assert!(admission::Queue::reserve(&q, "feature", "b", 3).is_some());
    drop(audio);
}

#[test]
fn distinct_agent_outcomes_do_not_cross_identities() {
    let d = Db::open_in_memory().unwrap();
    let id = d.create_idea("sample","sample","Full-Feature",None).unwrap();
    d.upsert_tasks(&id,&[task("a",&[]),task("b",&[]),task("c",&[])]).unwrap();
    for k in ["a","b","c"] {
        d.set_task_status(&id,k,TaskStatus::Running).unwrap();
        d.agent_history(&id,k,"first").unwrap();
        d.agent_history(&id,k,"second").unwrap();
        d.set_task_status(&id,k,if k=="c"{TaskStatus::Failed}else{TaskStatus::Done}).unwrap();
    }
    assert_eq!(d.agent_history(&id,"c","first").unwrap().unwrap().0,60);
    assert!(d.agent_history(&id,"c","second").unwrap().is_none());
}

#[test]
fn healthy_admission_follows_live_increases_and_recovers_during_idle_time() {
    let mut queue = admission::Queue::default();
    let now = admission::age_ms();
    assert_eq!(queue.ceiling(now, 2), 2);
    assert_eq!(queue.ceiling(now, 16), 16);
    queue.pressure(now, 16);
    assert_eq!(queue.ceiling(now + 1, 16), 8);
    queue.pressure(now + 5_000, 16);
    assert_eq!(queue.ceiling(now + 34_999, 16), 8);
    assert_eq!(queue.ceiling(now + 95_100, 16), 11);
    assert_eq!(queue.ceiling(now + 125_000, 16), 12);
    assert_eq!(queue.ceiling(now + 245_000, 16), 16);
    assert_eq!(queue.ceiling(now + 245_001, 32), 32);
    queue.pressure(now + 245_002, 4);
    assert_eq!(queue.ceiling(now + 245_003, 4), 2);
    assert_eq!(queue.ceiling(now + 245_004, 1), 1);
}

#[test]
fn pressure_wait_explains_actual_limit_and_disappears_after_recovery() {
    let mut queue = admission::Queue::default();
    let now = admission::age_ms();
    queue.pressure_from(now, 2, "high CPU usage");
    let dag = Dag::from_nodes(vec![task("read", &[])]).unwrap();
    let costs = estimate(&dag, &Default::default());
    for idea in ["first", "second"] {
        queue.offer(idea, &dag, &["read".into()], &costs, 1, now);
    }
    let (winners, waiting) = queue.order(now, 2);
    assert_eq!(winners.len(), 1);
    let reason = waiting.values().next().unwrap();
    assert!(reason.contains("1 of 2 slots after high CPU usage"), "{reason}");
    for idea in ["first", "second"] {
        queue.offer(idea, &dag, &["read".into()], &costs, 1, now + 30_000);
    }
    assert_eq!(queue.order(now + 30_000, 2).0.len(), 2);
}
