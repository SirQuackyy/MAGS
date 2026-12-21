use super::*;
use crate::blueprint::tests::sample;
use crate::worktree::tests::init_repo;

async fn fixture() -> (tempfile::TempDir, Arc<Studio>) {
    let (dir, studio, _) = fixture_with_events().await;
    (dir, studio)
}

async fn fixture_with_events() -> (tempfile::TempDir, Arc<Studio>, crate::events::EventRx) {
    let dir = init_repo();
    for (p, v) in [
        (".gitignore", "/worktrees/\n/.gamedev-studio/\n/Library/\n"),
        (".gamedev-agent/GLOBAL_RULES.md", "rules"),
        ("Packages/com.studio.agentbridge/package.json", "{}"),
    ] {
        let path = dir.path().join(p);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, v).unwrap();
    }
    worktree::commit_all(dir.path(), "bundle").unwrap();
    let (tx, events) = crate::events::channel();
    let mut cfg = StudioConfig::default();
    cfg.harness.notifications = false;
    let s = Studio::open(dir.path(), cfg, tx).await.unwrap();
    let jobs = std::mem::take(&mut *s.background.lock());
    for job in &jobs {
        job.abort();
    }
    for job in jobs {
        let _ = job.await;
    }
    s.cfg.write().autopilot.enabled = true;
    s.cfg.write().autopilot.auto_approve_blueprints = true;
    (dir, s, events)
}
fn card(s: &Studio, prompt: &str, mut bp: FeatureBlueprint) -> (i64, String) {
    let id = s.db.backlog_add(prompt, &[], &[], 1).unwrap();
    assert!(s.db.claim_backlog(id).unwrap());
    assert!(!s.db.claim_backlog(id).unwrap());
    let i =
        s.db.create_linked_idea(prompt, prompt, "Full-Feature", None, None, Some(id), None)
            .unwrap()
            .unwrap();
    bp.title = prompt.lines().next().unwrap().into();
    let g = Graph::load(s, &s.db.backlog_items().unwrap()).unwrap();
    let d = g.inspect(s, &g.key(&i)).unwrap();
    s.db.publish_blueprint(&i, &bp, &stamp(&bp, &d).unwrap())
        .unwrap();
    (id, i)
}
fn finding(flag: &str) -> CritiqueFinding {
    CritiqueFinding {
        role: Role::QaTelemetry,
        severity: "major".into(),
        title: "Review test".into(),
        detail: String::new(),
        suggestion: "Ensure coverage".into(),
        owner: "self".into(),
        start_gate: flag.into(),
    }
}
#[tokio::test]
async fn storage_wait_keeps_direct_blueprint_enrolled_and_rechecks_on_recovery() {
    use crate::coordination::load::storage::State;
    let (_dir, s) = fixture().await;
    let (client, _peer) = crate::codex::client::fake::pair();
    s.inject_server(client).await;
    let id = s.db.create_idea("Direct", "Build a vehicle", "Full-Feature", None).unwrap();
    s.storage.fixture(State::Checking);
    s.enroll_direct(&id).unwrap();
    assert_eq!(s.db.meta_get(&format!("auto-plan:{id}")).unwrap().as_deref(), Some("enabled"));
    let graph = Graph::load(&s, &[]).unwrap();
    let deps = graph.inspect(&s, &graph.key(&id)).unwrap();
    let bp = sample();
    s.db.publish_blueprint(&id, &bp, &stamp(&bp, &deps).unwrap()).unwrap();
    // Prevent real agent turns while exercising the full approval transaction.
    s.executing.lock().insert(id.clone());
    for state in [State::Checking, State::Low("project", 0), State::Unavailable("project")] {
        s.storage.fixture(state);
        s.clone().autopilot_tick().await.unwrap();
        assert_eq!(s.db.idea(&id).unwrap().unwrap().gate, GateState::AwaitingApproval);
        assert!(s.db.tasks(&id).unwrap().is_empty());
    }
    s.storage.fixture(State::Ready);
    s.clone().autopilot_tick().await.unwrap();
    assert_eq!(s.db.idea(&id).unwrap().unwrap().gate, GateState::Approved);
    assert_eq!(s.db.tasks(&id).unwrap().len(), bp.tasks.len());
}

#[tokio::test]
async fn four_waiting_cards_consume_no_slots_only_eligible_one_starts() {
    let (_dir, s) = fixture().await;
    let mut blocked = sample();
    blocked.critique.push(finding("external"));
    let (_, hold) = card(&s, "CODE-1 — external prerequisite", blocked);
    let (_, dependent) = card(&s, "CODE-2 — locked\nDepends on CODE-1", sample());
    let mut clean = sample();
    // Former count limits must not cost an eligible workflow its slot.
    clean.scope.scripts = 100;
    clean.scope.models = 600;
    clean.critique.push(finding("advisory"));
    let (_, go) = card(&s, "CODE-3 — independent", clean);
    let (_, wait) = card(&s, "CODE-4 — next", sample());
    assert_eq!(s.active_features().unwrap(), 0);
    // Prevent actual paid agent turns while testing the complete approval transaction.
    s.executing.lock().insert(go.clone());
    s.clone().autopilot_tick().await.unwrap();
    assert_eq!(s.db.idea(&go).unwrap().unwrap().gate, GateState::Approved);
    assert_eq!(s.db.tasks(&go).unwrap().len(), 4);
    for id in [&hold, &dependent, &wait] {
        assert_eq!(
            s.db.idea(id).unwrap().unwrap().gate,
            GateState::AwaitingApproval
        );
    }
    assert_eq!(s.active_features().unwrap(), 1);
    let old = s.db.tasks(&go).unwrap().len();
    assert!(s
        .clone()
        .decide_gate(go.clone(), GateDecision::Approve)
        .await
        .is_err());
    assert_eq!(old, s.db.tasks(&go).unwrap().len());
    s.clone().autopilot_tick().await.unwrap();
    assert_eq!(
        s.db.idea(&wait).unwrap().unwrap().gate,
        GateState::AwaitingApproval
    );
}
#[tokio::test]
async fn missing_or_undone_merge_never_unlocks_and_approval_rechecks_actual_head() {
    let (_dir, s) = fixture().await;
    let (_, producer) = card(&s, "APP-1 — contracts", sample());
    let (_, child) = card(&s, "APP-2 — UI\nDepends on APP-1.", sample());
    s.db.meta_set(&format!("merge-done:{producer}"), "100")
        .unwrap();
    let inspect = || {
        let g = Graph::load(&s, &s.db.backlog_items().unwrap()).unwrap();
        g.inspect(&s, &g.key(&child)).unwrap()
    };
    assert!(inspect().require_ready().is_err());
    assert!(s
        .clone()
        .decide_gate(child.clone(), GateDecision::Approve)
        .await
        .is_err());
    let head = worktree::git(&s.paths.root, &["rev-parse", "HEAD"]).unwrap();
    s.db.meta_set(
        &main_merge_key(&producer),
        &json!({"commit":head.trim()}).to_string(),
    )
    .unwrap();
    assert!(inspect().require_ready().is_ok());
    let bp = s.db.idea(&child).unwrap().unwrap().blueprint.unwrap();
    assert!(
        s.checked_inputs(&child, true, &bp, None).is_err(),
        "approval from before merge must be re-reviewed"
    );
    s.db.meta_set(&format!("main-merge-undone:{producer}"), "yes")
        .unwrap();
    assert!(inspect().require_ready().is_err());
}
#[tokio::test]
async fn completed_task_input_uses_checkpoint_and_never_exports_unapproved_parent() {
    let (dir, s) = fixture().await;
    let (_, i) = card(&s, "API-01 — runtime", sample());
    s.db.set_gate(&i, GateState::Approved).unwrap();
    let mut dag = sample().to_dag().unwrap();
    dag.set_status("core", TaskStatus::Done);
    s.db.seed_fixture_tasks(&i, &dag.nodes().cloned().collect::<Vec<_>>())
        .unwrap();
    s.worktrees.ensure_integration_branch(&i).unwrap();
    let wt = s.worktrees.ensure(Role::UnitySystems, &i).unwrap().path;
    let path = "Assets/_Project/Scripts/Shared/Contract.cs";
    std::fs::create_dir_all(wt.join(path).parent().unwrap()).unwrap();
    std::fs::write(wt.join(path), "class Contract {}").unwrap();
    let pin = worktree::commit_all(&wt, "contract").unwrap().unwrap();
    assert!(s.task_input(&i, "core").is_err());
    checkpoint::create(
        &s.db,
        &wt,
        &i,
        "core",
        "after Solver",
        None,
        &json!({"status":"Completed"}),
    )
    .unwrap();
    std::fs::write(wt.join(path), "class Later {}").unwrap();
    worktree::commit_all(&wt, "unrelated later task").unwrap();
    assert_eq!(s.task_input(&i, "core").unwrap(), pin);
    let (_, consumer) = card(&s, "UX-1 — editor\nDepends on API-01/core", sample());
    let g = Graph::load(&s, &s.db.backlog_items().unwrap()).unwrap();
    let d = g.inspect(&s, &g.key(&consumer)).unwrap();
    d.require_ready().unwrap();
    s.seed_inputs(&consumer, &d, None).unwrap();
    let branch = worktree::integration_branch(&consumer);
    assert_eq!(
        worktree::git(dir.path(), &["show", &format!("{branch}:{path}")])
            .unwrap()
            .trim(),
        "class Contract {}"
    );
    assert!(!dir.path().join(path).exists());
    assert!(s.require_upstream_merges(&consumer).is_err());
    s.db.set_task_status(&i, "core", TaskStatus::Paused)
        .unwrap();
    assert!(s.task_input(&i, "core").is_err());
}
#[tokio::test]
async fn settings_hold_and_auto_approval_receipt_are_checked_at_commit() {
    let (_dir, s) = fixture().await;
    let (_, id) = card(&s, "Run this", sample());
    let bp = s.db.idea(&id).unwrap().unwrap().blueprint.unwrap();
    s.autopilot.lock().stopped = Some("failed".into());
    assert!(s.checked_inputs(&id, true, &bp, None).is_err());
    s.autopilot_clear_stop();
    s.cfg.write().autopilot.auto_approve_blueprints = false;
    assert!(s.checked_inputs(&id, true, &bp, None).is_err());
    s.cfg.write().autopilot.auto_approve_blueprints = true;
    s.db.meta_set(&format!("mags-pause:{id}"), "yes").unwrap();
    assert!(s.checked_inputs(&id, true, &bp, None).is_err());
    s.db.meta_delete(&format!("mags-pause:{id}")).unwrap();
    assert!(s.checked_inputs(&id, true, &bp, None).is_ok());
    let revision = digest(&bp).unwrap();
    let mut changed = bp.clone();
    changed.title = "other".into();
    s.db.set_blueprint(&id, &changed).unwrap();
    assert!(s
        .db
        .save_tasks(&id, &[], Some(("attempt", &revision)))
        .is_err());
    assert!(s.db.meta_get("attempt").unwrap().is_none());
    assert!(s.db.tasks(&id).unwrap().is_empty());
}
#[tokio::test]
async fn group_creation_is_atomic_even_when_selection_omits_a_parent() {
    let (_dir, s) = fixture().await;
    let plan = |key: &str, edges: &[&str]| BacklogProposal {
        key: key.into(),
        depends_on: edges.iter().map(|x| x.to_string()).collect(),
        title: key.into(),
        prompt: "Implement feature".into(),
        priority: 1,
        kind: "full-feature".into(),
        scope_estimate: Value::Null,
    };
    assert!(s.enqueue_proposals(&[plan("a", &["b"])]).is_err());
    assert!(s
        .enqueue_proposals(&[plan("a", &["b"]), plan("b", &["a"])])
        .is_err());
    assert!(s.db.backlog_items().unwrap().is_empty());
    let ids = s
        .enqueue_proposals(&[plan("a", &["b/api"]), plan("b", &[])])
        .unwrap();
    let first = s.db.backlog_item(ids[0]).unwrap().unwrap();
    assert!(first
        .prompt
        .contains(&format!("Depends on: #{}/api", ids[1])));
}
#[test]
fn substantive_and_advisory_are_independent_from_severity() {
    for flag in ["", "fix-before-start", "dependency", "external"] {
        assert!(autopilot::blocks_start(&finding(flag)));
    }
    assert!(!autopilot::blocks_start(&finding("advisory")));
    let mut hard = finding("advisory");
    hard.severity = "blocker".into();
    assert!(autopilot::blocks_start(&hard));
}

#[tokio::test]
async fn independent_reviews_revise_a_major_then_approve_and_release_on_completion() {
    let (_dir, s) = fixture().await;
    let (client, mut peer) = crate::codex::client::fake::pair();
    s.inject_server(client).await;
    let id =
        s.db.create_idea(
            "Test",
            "Build an independent grapple feature",
            "Full-Feature",
            None,
        )
        .unwrap();
    s.enroll_direct(&id).unwrap();
    let producer = s.clone();
    let idea = id.clone();
    let task = tokio::spawn(async move {
        let classification = router::classify("Implement the grapple feature", &["feature".into()]);
        producer.plan(&idea, &classification).await
    });
    let mut drafts = 0;
    let mut reviews = 0;
    let mut counter = 0;
    while drafts < 2 || reviews < 6 {
        let req = tokio::time::timeout(Duration::from_secs(10), peer.recv())
            .await
            .expect("missing plan or critique turn");
        counter += 1;
        match req["method"].as_str().unwrap() {
            "thread/start" => {
                peer.reply(
                    &req,
                    json!({"thread":{"id":format!("t{counter}")},"model":"test"}),
                )
                .await
            }
            "turn/start" => {
                let prompt = req["params"]["input"][0]["text"].as_str().unwrap();
                let text = if prompt.contains("ADVERSARIAL CRITIQUE PASS") {
                    reviews += 1;
                    if reviews == 1 {
                        json!({"findings":[{"owner":"self","startGate":"fix-before-start","severity":"major","title":"Missing isolation","detail":"Save data","suggestion":"Add test isolation"}]}).to_string()
                    } else {
                        json!({"findings":[]}).to_string()
                    }
                } else {
                    drafts += 1;
                    let mut bp = sample();
                    bp.tasks[1].produces_assets=vec!["hook-model".into()];
                    bp.tasks[2].consumes_assets=vec!["hook-model".into()];
                    if drafts == 2 {
                        assert!(prompt.contains("Missing isolation"));
                        bp.summary.push_str(" Use isolated save data.");
                    }
                    serde_json::to_string(&bp).unwrap()
                };
                let turn = format!("u{counter}");
                let thread = &req["params"]["threadId"];
                peer.reply(
                    &req,
                    json!({"turn":{"id":turn,"items":[],"status":"inProgress"}}),
                )
                .await;
                peer.send(json!({"method":"item/agentMessage/delta","params":{"threadId":thread,"turnId":turn,"itemId":"m","delta":text}})).await;
                peer.send(json!({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":turn,"items":[],"status":"completed"}}})).await;
            }
            what => panic!("Unexpected {what}"),
        }
    }
    tokio::time::timeout(Duration::from_secs(5), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let plan = s.db.idea(&id).unwrap().unwrap().blueprint.unwrap();
    assert!(plan.summary.contains("isolated save data") && plan.critique.is_empty());
    assert_eq!(
        s.db.meta_prefixed(&format!("blueprint-history:{id}:"))
            .unwrap()
            .len(),
        2
    );
    s.executing.lock().insert(id.clone());
    s.clone().autopilot_tick().await.unwrap();
    assert_eq!(s.db.idea(&id).unwrap().unwrap().gate, GateState::Approved);
    let (_, second) = card(&s, "Another feature", sample());
    s.executing.lock().insert(second.clone());
    s.clone().autopilot_tick().await.unwrap();
    assert_eq!(
        s.db.idea(&second).unwrap().unwrap().gate,
        GateState::AwaitingApproval
    );
    // Seed the already completed run for the planner's next approval.
    s.db.with(|c| c.execute("UPDATE tasks SET status='done' WHERE idea_id=?1", [&id])).unwrap();
    s.db.meta_set(&format!("merge-done:{id}"), "100").unwrap();
    s.clone().autopilot_tick().await.unwrap();
    assert_eq!(
        s.db.idea(&second).unwrap().unwrap().gate,
        GateState::Approved
    );
}
#[tokio::test]
async fn interrupted_review_cannot_reuse_an_unverified_approval() {
    let (_d, s) = fixture().await;
    let (_, id) = card(&s, "A new feature", sample());
    let bp = s.db.idea(&id).unwrap().unwrap().blueprint.unwrap();
    let key = format!("blueprint-attempt:{id}");
    s.db.meta_delete(&key).unwrap();
    assert!(s.db.claim_revision(&id, &bp, "in flight").unwrap());
    s.recover_planning().unwrap();
    assert_eq!(
        s.db.idea(&id).unwrap().unwrap().gate,
        GateState::AwaitingApproval
    );
    assert!(s.db.meta_get(&key).unwrap().is_none());
    assert!(s.checked_inputs(&id, true, &bp, None).is_err());
}

#[tokio::test]
async fn agent_bug_reports_keep_their_own_queue_identity_without_rebinding_features() {
    let (_dir, s) = fixture().await;
    let base = s.db.backlog_add("HJB-02 — Initial feature",&[],&[],1).unwrap();
    let child = s.db.backlog_add("HJB-03 — Consumer\nDepends on HJB-02",&[],&[],1).unwrap();
    let followup = s.db.backlog_add("HJB-02 — Supply the missing presentation contract\nDepends on HJB-02",
        &["agent".into(),"from:orchestrator".into(),"bug".into(),"hjb-02".into()],&[],1).unwrap();
    let explicit = s.db.backlog_add(&format!("HJB-12 — Presentation\nDepends on #{followup}"),&[],&[],1).unwrap();
    let mut items = s.db.backlog_items().unwrap();
    for _ in 0..2 {
        let graph = Graph::load(&s, &items).unwrap();
        let original = graph.inspect(&s,&format!("#{child}")).unwrap();
        assert_eq!(original.owners["HJB-02"],format!("#{base}"));
        assert!(!original.waits.is_empty());
        assert_eq!(graph.inspect(&s,&format!("#{followup}")).unwrap().owners["HJB-02"],format!("#{base}"));
        assert_eq!(graph.inspect(&s,&format!("#{explicit}")).unwrap().owners[&format!("#{followup}")],format!("#{followup}"));
        items.reverse();
    }
    items.iter_mut().find(|it|it.id==followup).unwrap().labels.clear();
    let ambiguous=Graph::load(&s,&items).unwrap();
    assert!(ambiguous.inspect(&s,&format!("#{child}")).is_err());
}

#[tokio::test]
async fn direct_retry_rejoins_without_inventing_a_backlog_item() -> Result<()> {
    let (_dir, s) = fixture().await;
    let (client, mut agent) = crate::codex::client::fake::pair();
    s.inject_server(client).await;
    let id = s.db.create_idea("Repair", "Repair producer", "full-feature", None)?;
    let bp = sample();
    let graph = Graph::load(&s, &[])?;
    let deps = graph.inspect(&s, &graph.key(&id))?;
    s.db.publish_blueprint(&id, &bp, &stamp(&bp, &deps)?)?;
    s.db.set_gate(&id, GateState::Approved)?;
    let mut nodes: Vec<_> = bp.to_dag()?.nodes().cloned().collect();
    for t in &mut nodes {
        t.status = if t.deps.is_empty() { TaskStatus::Failed } else { TaskStatus::Cancelled };
    }
    s.db.upsert_tasks(&id, &nodes)?;
    let revision = s.db.with(|c| Db::retry_revision(c, &id))?;
    assert!(s.db.pending_direct_retries()?.is_empty());
    assert_eq!(s.db.retry_failed_revision(&id, Some(("retry", &revision)))?, nodes.len());
    assert_eq!(s.db.pending_direct_retries()?, [id.clone()]);
    assert!(s.db.backlog_items()?.is_empty());
    let pause = format!("mags-pause:{id}");
    s.db.meta_set(&pause, "yes")?;
    s.clone().autopilot_tick().await?;
    assert!(!s.executing.lock().contains(&id));
    assert!(tokio::time::timeout(Duration::from_millis(50), agent.recv()).await.is_err());
    s.db.meta_delete(&pause)?;
    s.clone().autopilot_tick().await?;
    let call = tokio::time::timeout(Duration::from_secs(10), agent.recv()).await?;
    assert_eq!(call["method"], "thread/start");
    assert!(s.db.pending_direct_retries()?.is_empty());
    assert!(s.db.backlog_items()?.is_empty());
    Ok(())
}

#[tokio::test]
async fn retry_wakeup_rejects_changed_tasks_and_backlog_owners() -> Result<()> {
    let (_dir, s) = fixture().await;
    let (_, linked) = card(&s, "CODE-1 — linked", sample());
    let direct = s.db.create_idea("Direct", "Direct", "full-feature", None)?;
    for id in [&linked, &direct] {
        s.db.set_gate(id, GateState::Approved)?;
        let mut nodes: Vec<_> = sample().to_dag()?.nodes().cloned().collect();
        for t in &mut nodes { t.status = TaskStatus::Failed; }
        s.db.upsert_tasks(id, &nodes)?;
        let revision = s.db.with(|c| Db::retry_revision(c, id))?;
        assert_eq!(s.db.retry_failed_revision(id, Some((id, &revision)))?, nodes.len());
    }
    assert_eq!(s.db.pending_direct_retries()?, [direct.clone()]);
    s.db.with(|c| c.execute("UPDATE tasks SET updated_ms=updated_ms+1 WHERE idea_id=?", [&direct]))?;
    assert!(s.db.pending_direct_retries()?.is_empty());
    Ok(())
}

#[tokio::test]
async fn remote_requeue_only_reattaches_dormant_eligible_work() -> Result<()> {
    let (_dir,s)=fixture().await;
    let (_,id)=card(&s,"CODE-1 — dormant workflow",sample());
    s.db.set_gate(&id,GateState::Approved)?;
    let nodes=sample().to_dag()?.nodes().cloned().collect::<Vec<_>>();
    s.db.upsert_tasks(&id,&nodes)?;
    assert!(s.can_reattach(&id,&nodes)?);
    s.executing.lock().insert(id.clone());
    assert!(!s.can_reattach(&id,&nodes)?);
    s.executing.lock().remove(&id);
    for key in [format!("mags-pause:{id}"), format!("mags-cancelled:{id}"),
        format!("merge-blocked:{id}"), "account-auto-hold".into()] {
        s.db.meta_set(&key,"yes")?;
        assert!(!s.can_reattach(&id,&nodes)?);
        s.db.meta_delete(&key)?;
    }
    for state in [TaskStatus::Running, TaskStatus::Cancelled, TaskStatus::Done,
                  TaskStatus::Failed,TaskStatus::Paused,TaskStatus::AwaitingReview] {
        let mut changed=nodes.clone();
        for t in &mut changed {t.status=state;}
        assert!(!s.can_reattach(&id,&changed)?);
    }
    s.cfg.write().autopilot.enabled=false;
    assert!(!s.can_reattach(&id,&nodes)?);
    Ok(())
}

#[tokio::test]
async fn own_saved_output_beats_moving_role_tip_only_with_matched_checkpoint_pair() -> Result<()> {
    let (_dir,s)=fixture().await;
    let (_,id)=card(&s,"SYS-1 — saved result",sample());
    let dag=sample().to_dag()?;
    s.db.upsert_tasks(&id,&dag.nodes().cloned().collect::<Vec<_>>())?;
    let node=dag.get("core").unwrap();
    s.worktrees.ensure_integration_branch(&id)?;
    let wt=s.worktrees.ensure(node.role,&id)?.path;
    let rev=|| worktree::git(&wt,&["rev-parse","HEAD"]).unwrap().trim().to_owned();
    let pin=rev();
    checkpoint::create(&s.db,&wt,&id,"core","before Solver",None,&json!({}))?;
    let file=wt.join("Assets/_Project/Scripts/Shared/Contract.cs");
    std::fs::create_dir_all(file.parent().unwrap())?;
    std::fs::write(&file,"class Saved {}")?;
    worktree::commit_all(&wt,"Saved task output")?;
    assert!(s.verify_legacy_resume(&id,node,&wt,&pin,&rev()).is_err());
    checkpoint::create(&s.db,&wt,&id,"core","after Solver",None,&json!({"status":"Completed"}))?;
    s.verify_legacy_resume(&id,node,&wt,&pin,&rev())?;
    std::fs::write(&file,"class Unrelated {}")?;
    assert!(s.verify_legacy_resume(&id,node,&wt,&pin,&rev()).is_err());
    worktree::commit_all(&wt,"Unrelated sibling")?;
    assert!(s.verify_legacy_resume(&id,node,&wt,&pin,&rev()).is_err());
    Ok(())
}

#[tokio::test]
async fn a_stale_followup_cannot_release_a_qa_hold() -> Result<()> {
    let (_dir,s)=fixture().await;
    let (_,id)=card(&s,"CODE-1 — QA hold",sample());
    s.db.set_gate(&id,GateState::Approved)?;
    let mut nodes=sample().to_dag()?.nodes().cloned().collect::<Vec<_>>();
    for n in &mut nodes { n.status=TaskStatus::Done; }
    s.db.upsert_tasks(&id,&nodes)?;
    let qa=nodes.iter().find(|t|t.role==Role::QaTelemetry).unwrap();
    s.db.with(|c|c.execute("UPDATE tasks SET summary='QA verdict: FAIL' WHERE idea_id=?1 AND task_id=?2",
        [&id,&qa.id]))?;
    assert!(s.checked_followup(&id).is_err());
    let blocked=format!("merge-blocked:{id}");
    s.db.meta_set(&blocked,"held by QA")?;
    s.worktrees.ensure_integration_branch(&id)?;
    let head=worktree::git(&s.paths.root,&["rev-parse","HEAD"])?;
    let scope=json!({"idea":id,"base":"stale","head":head.trim(),
        "findings":{},"files":{},"bindings":{},"deferred":[]});
    assert!(s.stage_qa_followup(&id,&scope.to_string()).is_err());
    assert!(s.checked_followup(&id).is_err());
    assert_eq!(s.db.meta_get(&blocked)?.as_deref(),Some("held by QA"));
    assert!(s.db.meta_get(&format!("merge-done:{id}"))?.is_none());
    Ok(())
}
#[tokio::test]
async fn reviewed_save_rejects_changed_plan_or_same_length_substitution_before_approval() {
    let (dir, s) = fixture().await;
    s.cfg.write().autopilot.enabled = false;
    let (_, id) = card(&s, "Local save review", sample());
    // Even a broken guard in this test must not start a worker.
    s.executing.lock().insert(id.clone());
    let bp = s.db.idea(&id).unwrap().unwrap().blueprint.unwrap();
    let file = dir.path().join("Preview.txt");
    std::fs::write(&file, "north\n").unwrap();
    let plan = gitops::save_review::prepare(dir.path()).unwrap();
    let wrong_revision = "0".repeat(40);
    assert!(s.checked_inputs(&id, false, &bp, Some(&wrong_revision)).is_err());
    let mut changed = bp.clone();
    changed.summary.push_str("Updated");
    assert!(s.clone().save_reviewed_and_approve(id.clone(), &changed, &plan).await.is_err());
    std::fs::write(&file, "south\n").unwrap();
    let err = s.clone().save_reviewed_and_approve(id.clone(), &bp, &plan).await.unwrap_err();
    assert_eq!(err.downcast_ref::<gitops::save_review::Failure>(),
               Some(&gitops::save_review::Failure::Changed));
    assert_eq!(worktree::git(dir.path(), &["rev-parse", "HEAD"]).unwrap().trim(), plan.head());
    assert_eq!(std::fs::read(file).unwrap(), b"south\n");
    assert_eq!(s.db.idea(&id).unwrap().unwrap().gate, GateState::AwaitingApproval);
    assert!(s.db.tasks(&id).unwrap().is_empty());
    s.shutdown().await;
}

mod journey;

#[tokio::test]
async fn exact_checkout_uses_reviewed_commit_and_never_publishes_an_unmerged_base() -> Result<()> {
    let (dir, s) = fixture().await;
    let repo = git2::Repository::open(dir.path())?;
    let original = repo.head()?.peel_to_commit()?;
    let mut bp = sample();
    let before = digest(&bp)?;
    let mut raw = serde_json::to_value(&bp)?;
    if raw["tasks"][0].get("contract").is_none() {
        raw["tasks"][0]["contract"] = serde_json::json!({});
    }
    raw["tasks"][0]["contract"]["executionBase"] = serde_json::json!("");
    assert_eq!(before, digest(&serde_json::from_value::<FeatureBlueprint>(raw)?)?);
    let sig = git2::Signature::now("MAGS", "studio@localhost")?;
    let mut tree = repo.treebuilder(Some(&original.tree()?))?;
    tree.insert("fixture.txt", repo.blob(b"requested version")?, 0o100644)?;
    let input = repo.commit(Some("refs/heads/studio/source/qa-telemetry"), &sig, &sig,
        "exact reproduction", &repo.find_tree(tree.write()?)?, &[&original])?;
    let short = input.to_string()[..12].to_owned();
    let request = format!("Reproduce the failure on {short}.");
    bp.tasks[0].contract.execution_base = short;
    assert!(bp.to_dag().is_err());
    assert!(s.resolve_draft_base("Use the current project", &mut bp).is_err());
    s.resolve_draft_base(&request, &mut bp)?;
    assert_eq!(bp.execution_base(), Some(input.to_string().as_str()));
    bp.to_dag()?;
    let (_, id) = card(&s, &request, bp);
    let bp = s.db.idea(&id)?.unwrap().blueprint.unwrap();
    s.checked_inputs(&id, false, &bp, None)?;
    s.bind_plan(&id, &bp)?;
    let plan = s.execution_plan(&id)?.unwrap();
    assert!(plan.matches_start(&input.to_string(), &digest(&bp)?));
    assert!(bp.to_markdown().contains(&input.to_string()));
    let nodes = bp.to_dag()?;
    let (checkout, _) = s.prepare_dispatch(&id, nodes.get("core").unwrap(), &bp, plan)?;
    assert_eq!(std::fs::read(checkout.join("fixture.txt"))?, b"requested version");
    assert!(!dir.path().join("fixture.txt").exists());
    assert_eq!(repo.head()?.peel_to_commit()?.id(), original.id());
    assert!(s.require_upstream_merges(&id).is_err());
    assert!(s.seed_exact_base(&id, &original.id().to_string(), &original.id().to_string()).is_err());
    repo.reference(&repo.head()?.name().unwrap().to_owned(), input, true, "merged reviewed base")?;
    s.require_upstream_merges(&id)?;
    let mut invalid = bp.clone();
    invalid.tasks[1].contract.wait_for.push("source:#1/qa".into());
    assert!(invalid.to_dag().is_err());
    invalid.tasks[1].contract.wait_for[0] = "read:#1/qa".into();
    invalid.to_dag()?;
    invalid.tasks[1].contract.execution_base = input.to_string();
    assert!(invalid.to_dag().is_err());
    for bad in ["HEAD", "master~1", "d417ced", "ffffffffffffffffffffffffffffffffffffffff"] {
        invalid.tasks[0].contract.execution_base = bad.into();
        assert!(s.resolve_draft_base(bad, &mut invalid).is_err());
    }
    Ok(())
}

#[tokio::test]
async fn branch_retry_stays_enrolled_until_an_independent_worker_can_start() -> Result<()> {
    use crate::autopilot::{idea_outcome, Outcome};
    use crate::db::BacklogStatus;
    let (_dir, s) = fixture().await;
    let (row, id) = card(&s, "CODE-1 — two failures", sample());
    s.db.set_gate(&id, GateState::Approved)?;
    let mut nodes = sample().to_dag()?.nodes().cloned().collect::<Vec<_>>();
    for n in &mut nodes {
        n.status = if n.deps.is_empty() { TaskStatus::Failed } else { TaskStatus::Cancelled };
    }
    s.db.upsert_tasks(&id, &nodes)?;
    s.db.backlog_set_status(row, BacklogStatus::Failed, None, Some("two failures"))?;
    let p = s.db.branch_retry_plan(&id, "core")?.unwrap();
    assert_eq!(p.tasks, ["core"]);
    assert_eq!(s.db.retry_failed_branch(&id, "core", "ticket", &p.revision, None)?, 1);
    assert_eq!(s.db.backlog_item(row)?.unwrap().status, BacklogStatus::Running);
    let mut actual = s.db.tasks(&id)?.into_iter().map(|r| r.0).collect::<Vec<_>>();
    assert_eq!(idea_outcome(GateState::Approved, &actual, false, false), Outcome::InProgress);
    assert!(s.can_reattach(&id, &actual)?);
    s.db.meta_set(&format!("mags-pause:{id}/core"), "1")?;
    assert!(!s.can_reattach(&id, &actual)?);
    actual.iter_mut().find(|n| n.id=="core").unwrap().status = TaskStatus::Done;
    assert!(matches!(idea_outcome(GateState::Approved, &actual, false, false), Outcome::Failed(_)));
    actual.iter_mut().find(|n| n.id=="wire").unwrap().status = TaskStatus::Pending;
    assert!(matches!(idea_outcome(GateState::Approved, &actual, false, false), Outcome::Failed(_)));
    Ok(())
}
