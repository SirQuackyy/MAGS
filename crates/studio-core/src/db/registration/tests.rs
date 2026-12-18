use super::*;
use crate::{autopilot::BacklogProposal, engine::DispatchIntent};

const OWNER: &str = "11111111-1111-4111-8111-111111111111/22222222-2222-4222-8222-222222222222";
const MARKER: &str = "mags-durable-dispatch-v2";
const BINDING: &str = "mags-authorized-dispatch-v1";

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
        expires: now_ms() / 1000 + 3600,
    }
}
fn activate(db: &Db) -> Result<()> {
    db.meta_set(BINDING, OWNER)?;
    db.meta_set(MARKER, OWNER)?;
    db.cache_registration_policy(OWNER, Some(&policy()))
}
fn create(db: &Db, quick: bool) -> Result<String> {
    let kind = if quick { "quick" } else { "desktop" };
    db.create_intake_idea("T", "Add fruit", kind, None, None, None, kind)?
        .context("missing workflow")
}
fn card(db: &Db, id: &str, quick: bool) -> Result<(FeatureBlueprint, Vec<TaskNode>)> {
    let mut bp = crate::blueprint::quick_edit_blueprint("Add fruit");
    bp.tasks[0].id = "build".into();
    if !quick {
        let mut n = bp.tasks[0].clone();
        n.id = "test".into();
        n.deps.push("build".into());
        bp.tasks.push(n);
        db.set_gate(id, GateState::AwaitingApproval)?;
    } else {
        db.meta_set(&format!("quick-edit:{id}"), "1")?;
    }
    db.set_blueprint(id, &bp)?;
    let data = db.idea(id)?.context("missing workflow")?;
    // Same canonical field order as engine/manifest.rs::Plan.
    #[derive(Serialize)]
    struct Plan {
        base: String,
        revision: String,
        fallbacks: std::collections::BTreeMap<String, String>,
    }
    let plan = Plan {
        base: "1".repeat(40),
        revision: hash(&bp)?,
        fallbacks: Default::default(),
    };
    let witness = hash(("plan-copy-v2", id, data.seq, data.created_ms, &plan))?;
    db.meta_set(&format!("plan-v1:{id}"), &encode(&plan)?)?;
    db.meta_set(
        &format!("plan-copy-v2:{id}"),
        &format!(r#"{{"plan":{},"checksum":"{}"}}"#, encode(&plan)?, witness),
    )?;
    db.with(|c| {
        c.execute(
            "INSERT INTO decision_v2 VALUES(?1,'plan','execution-v1','bound-plan',?2,1)",
            params![id, witness],
        )
    })?;
    let nodes = bp.to_dag()?.nodes().cloned().collect();
    Ok((bp, nodes))
}
fn waiting(db: &Db, quick: bool) -> Result<WorkflowRegistration> {
    let id = create(db, quick)?;
    let (bp, nodes) = card(db, &id, quick)?;
    if quick {
        db.approve_quick(&id, &bp, &nodes)?;
    } else {
        db.save_tasks(&id, &nodes, Some((&format!("approve:{id}"), &hash(&bp)?)))?;
    }
    db.pending_registration(&id)?
        .context("registration missing")
}
fn intent(db: &Db, id: &str) -> Result<DispatchIntent> {
    let view = db.scheduler_view(id)?;
    Ok(DispatchIntent {
        id: Uuid::new_v4().to_string(),
        idea: id.to_owned(),
        task: "build".into(),
        attempt: 0,
        stamp: db.dispatch_stamp(id)?,
        version: durable::version_digest(&view.version),
        durable: None,
    })
}
fn reserve(db: &Db, i: &DispatchIntent) -> Result<bool> {
    let view = db.scheduler_view(&i.idea)?;
    db.reserve_authorized(
        &i.idea,
        &i.task,
        &view.version,
        &i.stamp,
        &i.id,
        OWNER,
        0,
        || true,
    )
}

#[test]
fn repair_draft_waits_for_delegation_and_seals_a_fresh_reviewed_workflow() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("db");
    let db = Db::open(&file)?;
    let parent = db.create_idea("Feature", "Add fruit", "Full-Feature", None)?;
    let (plan, tasks) = card(&db, &parent, false)?;
    db.set_gate(&parent, GateState::Approved)?;
    db.save_tasks(&parent, &tasks, None)?;
    db.with(|conn| conn.execute("UPDATE tasks SET status='done' WHERE idea_id=?1 AND task_id='build'", [&parent]))?;
    db.meta_set(&format!("output-v1:{parent}:build"), r#"{"commit":"original"}"#)?;
    db.set_task_status(&parent, "test", TaskStatus::Failed)?;
    let seq: i64 = db.with(|conn| conn.query_row(
        "SELECT max(seq) FROM workflow_events WHERE idea=?1 AND task='test' AND kind='task'",
        [&parent], |row| row.get(0),
    ))?;
    let request = format!("review-repair-v1:{parent}:test:original");
    let raw = serde_json::json!({"review":"test","reviewFailureSequence":seq}).to_string();
    let link = serde_json::json!({"parent":parent,"producer":"build","review":"test","request":request,
        "commit":"original"}).to_string();
    let queued = format!("repair-draft-queued-v1:{request}");
    db.meta_set(&request, &raw)?;
    db.meta_set(&queued, &parent)?;
    db.meta_set(BINDING, OWNER)?;
    db.meta_set(MARKER, OWNER)?;
    assert!(db.create_repair_draft(&request, &raw, &link, &plan).context("Stage repair draft")?.is_none());
    assert_eq!(db.ideas()?.len(), 1);
    assert_eq!(db.meta_get(&queued)?, Some(parent.clone()));

    drop(db);
    let db = Db::open(&file)?;
    let mut restricted = policy();
    restricted.max_tasks = 1;
    db.cache_registration_policy(OWNER, Some(&restricted)).context("Cache restricted policy")?;
    assert!(db.create_repair_draft(&request, &raw, &link, &plan).context("Stage repair draft")?.is_none());
    restricted.sources.retain(|source| source != "desktop");
    db.cache_registration_policy(OWNER, Some(&restricted)).context("Cache restricted policy")?;
    assert!(db.create_repair_draft(&request, &raw, &link, &plan).context("Stage repair draft")?.is_none());
    db.cache_registration_policy(OWNER, Some(&policy()))?;
    let repair = db.create_repair_draft(&request, &raw, &link, &plan).context("Stage repair draft")?.context("Missing repair")?;
    assert!(reserved(&repair));
    assert_eq!(db.idea(&repair)?.unwrap().gate, GateState::AwaitingApproval);
    assert!(db.tasks(&repair)?.is_empty());
    assert!(db.create_repair_draft(&request, &raw, &link, &plan).context("Stage repair draft")?.is_none());
    assert_eq!(db.ideas()?.len(), 2);
    assert!(db.meta_get(&queued)?.is_none());

    let (bp, nodes) = card(&db, &repair, false)?;
    db.save_tasks(&repair, &nodes, Some((&format!("approve:{repair}"), &hash(&bp)?))).context("Seal approved repair")?;
    let registration = db.pending_registration(&repair).context("Read sealed repair")?.context("Missing repair registration")?;
    assert_eq!(registration.source, "desktop");
    assert_eq!(registration.approval, "reviewed");
    assert_eq!(registration.tasks, "build,test");
    assert!(db.prepare_durable_dispatch(&mut intent(&db, &repair)?, OWNER).is_err());
    db.meta_set(&format!("repair-draft-link:{repair}"), "changed link")?;
    assert!(db.pending_registration(&repair).is_err());
    db.meta_set(&format!("repair-draft-link:{repair}"), &link)?;
    assert_eq!(db.pending_registration(&repair)?, Some(registration.clone()));
    let generation = db.registration_generation(&repair)?.unwrap();
    assert!(db.confirm_registration(OWNER, &registration, &generation).context("Confirm service registration")?);
    let claim = &mut intent(&db, &repair)?;
    db.prepare_durable_dispatch(claim, OWNER).context("Prepare registered repair start")?;
    assert!(reserve(&db, claim).context("Reserve registered repair start")?);
    assert_eq!(db.tasks(&parent)?[1].0.status, TaskStatus::Failed);
    Ok(())
}

#[test]
fn registration_reopen_replays_only_original_approval_and_binds_both_claims() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("db");
    let db = Db::open(&file)?;
    activate(&db)?;
    let r = waiting(&db, false)?;
    let id = &r.idea;
    assert!(reserved(id));
    assert_eq!(r.tasks, "build,test");
    assert!(db.registration_required(id)?);
    assert!(
        db.prepare_durable_dispatch(&mut intent(&db, id)?, OWNER)
            .is_err()
    );
    assert!(!db.with(|c| c.query_row(
        "SELECT EXISTS(SELECT 1 FROM dispatch_journal_v2)",
        [],
        |r| r.get::<_, bool>(0)
    ))?);
    let copy = Db::open(&file)?;
    assert_eq!(copy.pending_registration(id)?.unwrap(), r);
    let first = copy.registration_generation(id)?.unwrap();
    let mut changed = r.clone();
    changed.inputs = "f".repeat(64);
    assert!(!copy.confirm_registration(OWNER, &changed, &first)?);
    assert!(!copy.confirm_registration("another/account", &r, &first)?);
    copy.change_pause(id, Some("test"), true, None)?;
    assert!(db.confirm_registration(OWNER, &r, &first).is_err());
    assert!(registration_held(&db.pending_registration(id).unwrap_err()));
    copy.change_pause(id, Some("test"), false, None)?;
    // Neither the approved payload nor the task statuses reveal a full
    // pause/resume cycle. The pre-hold receipt must still be fenced, across
    // connections and even when the same millisecond timestamp is reused.
    assert!(registration_held(
        &db.confirm_registration(OWNER, &r, &first).unwrap_err()
    ));
    let resumed = db.registration_generation(id)?.unwrap();
    assert_ne!(first, resumed);
    db.change_pause(id, None, true, None)?;
    db.change_pause(id, None, false, None)?;
    assert!(registration_held(
        &copy.confirm_registration(OWNER, &r, &resumed).unwrap_err()
    ));
    assert!(copy.registration_required(id)?);
    let current = copy.registration_generation(id)?.unwrap();
    assert_ne!(current, resumed);
    db.meta_set("service-drain-v2", "1")?;
    assert!(copy.confirm_registration(OWNER, &r, &current).is_err());
    db.meta_delete("service-drain-v2")?;
    copy.cache_registration_policy(OWNER, None)?;
    assert_eq!(db.pending_registration(id)?.unwrap(), r);
    assert!(copy.confirm_registration(OWNER, &r, &current)?);
    // Reading a previously confirmed receipt never creates a new grant.
    db.change_pause(id, None, true, None)?;
    assert!(db.confirm_registration(OWNER, &r, &first)?);
    assert!(
        db.prepare_durable_dispatch(&mut intent(&db, id)?, OWNER)
            .is_err()
    );
    db.change_pause(id, None, false, None)?;
    assert!(!db.registration_required(id)?);
    let mut start = intent(&db, id)?;
    db.prepare_durable_dispatch(&mut start, OWNER)?;
    assert_eq!(
        start.durable.as_ref().unwrap().origin,
        hash(("mags-registered-origin-v1", &r.manifest, "build"))?
    );
    let key = format!("plan-copy-v2:{id}");
    let backup = db.meta_get(&key)?.unwrap();
    copy.meta_delete(&key)?;
    assert!(reserve(&db, &start).is_err());
    copy.meta_set(&key, &backup)?;
    assert!(reserve(&db, &start)?);
    assert!(!reserve(&db, &start)?);
    assert!(copy.with(|c| c.query_row(
        "SELECT NOT EXISTS(SELECT 1 FROM workflow_permit_v2)",
        [],
        |r| r.get::<_, bool>(0)
    ))?);
    assert!(
        copy.with(|c| c.execute("DELETE FROM tasks WHERE idea_id=?1", [id]))
            .is_err()
    );
    assert!(
        copy.with(|c| c.execute("UPDATE tasks SET role='other' WHERE idea_id=?1", [id]))
            .is_err()
    );
    Ok(())
}

#[test]
fn registration_portable_receipt_fixture() -> Result<()> {
    let db = Db::open_in_memory()?;
    activate(&db)?;
    let r = waiting(&db, false)?;
    let control = db.registration_generation(&r.idea)?.unwrap();
    assert!(db.confirm_registration(OWNER, &r, &control)?);
    let Some(target) = std::env::var_os("MAGS_TEST_REGISTRATION_DB") else {
        return Ok(());
    };
    let file = PathBuf::from(target);
    ensure!(file.is_absolute(), "Use a private absolute output path");
    let tmp = tempfile::NamedTempFile::new_in(file.parent().context("Missing parent")?)?;
    db.with(|c| c.execute("VACUUM INTO ?1", [tmp.path().to_str().unwrap()]))?;
    tmp.persist_noclobber(&file)?;
    Ok(())
}

#[test]
fn registration_approval_rolls_back_partial_dag_and_preserves_cancelled_intake() -> Result<()> {
    let db = Db::open_in_memory()?;
    activate(&db)?;
    let id = create(&db, false)?;
    db.record_thread(
        "plan",
        Some(&id),
        None,
        Role::Orchestrator,
        Path::new("."),
        None,
    )?;
    db.record_thread(
        "critique",
        Some(&id),
        None,
        Role::QaTelemetry,
        Path::new("."),
        None,
    )?;
    let (bp, nodes) = card(&db, &id, false)?;
    let revision = hash(&bp)?;
    let cmd = Some(("review-one", revision.as_str()));
    assert!(db.save_tasks(&id, &nodes[..1], cmd).is_err());
    let mut duplicate = nodes.clone();
    duplicate.push(nodes[0].clone());
    assert!(db.save_tasks(&id, &duplicate, cmd).is_err());
    assert!(db.tasks(&id)?.is_empty() && db.meta_get("review-one")?.is_none());
    assert_eq!(db.idea(&id)?.unwrap().gate, GateState::AwaitingApproval);
    assert!(db.upsert_tasks(&id, &nodes).is_err());
    db.save_tasks(&id, &nodes, cmd)?;
    let first = db.pending_registration(&id)?.unwrap();
    let control = db.registration_generation(&id)?.unwrap();
    assert!(db.end_workflow(&id, false, None)?.is_some());
    assert!(db.confirm_registration(OWNER, &first, &control).is_err());
    assert!(db.pending_registration(&id).is_err());
    assert!(db.end_workflow(&id, true, None)?.is_some());
    assert!(Stored::read(&db.conn.lock(), &id)?.request == first);
    assert!(
        db.with(|c| c.execute("DELETE FROM workflow_intake_v2 WHERE idea=?1", [&id]))
            .is_err()
    );
    Ok(())
}

#[test]
fn registration_quick_intake_is_unique_and_reserved_ids_cannot_run_detached() -> Result<()> {
    let db = Db::open_in_memory()?;
    activate(&db)?;
    let one = waiting(&db, true)?;
    let two = waiting(&db, true)?;
    assert_ne!(one.birth, two.birth);
    assert_eq!(
        (one.source.as_str(), one.approval.as_str()),
        ("quick", "quick")
    );
    let control = db.registration_generation(&one.idea)?.unwrap();
    assert!(db.confirm_registration(OWNER, &one, &control)?);
    db.with(|c| {
        durable::record_unlink(c, OWNER)?;
        c.execute(
            "DELETE FROM meta WHERE key IN (?1,?2)",
            params![MARKER, BINDING],
        )
    })?;
    assert!(db.registration_required(&one.idea)?);
    assert!(
        db.with(|c| c.execute(
            "UPDATE tasks SET status='running' WHERE idea_id=?1",
            [&one.idea]
        ))
        .is_err()
    );
    assert!(!reserved(&create(&db, false)?));
    assert!(db.pending_registration(&two.idea).is_err());
    Ok(())
}

#[test]
fn registration_gdd_preserves_final_edges_and_retries_only_original_draft() -> Result<()> {
    let db = Db::open_in_memory()?;
    let old = db.backlog_add_intake("queued", &[], &[], 1)?;
    activate(&db)?;
    assert!(db.claim_backlog(old)?);
    assert!(!reserved(
        &db.create_intake_idea("T", "queued", "feature", None, None, Some(old), "desktop")?
            .unwrap()
    ));
    let item = |key: &str, deps: Vec<String>| BacklogProposal {
        key: key.into(),
        depends_on: deps,
        title: key.into(),
        prompt: "request".into(),
        kind: "code-only".into(),
        priority: 1,
        scope_estimate: serde_json::Value::Null,
    };
    let ids = db.enqueue_group(&[
        item("first", vec![]),
        item("next", vec!["first/build".into()]),
    ])?;
    let n = ids[1];
    let row = db.backlog_item(n)?.unwrap();
    assert!(
        row.prompt
            .ends_with(&format!("Depends on: #{}/build", ids[0]))
    );
    let birth = Intake::get(&db.conn.lock(), None, Some(n))?.unwrap().birth;
    assert!(db.claim_backlog(n)?);
    let start =
        || db.create_intake_idea("T", &row.prompt, "feature", None, None, Some(n), "desktop");
    let id = start()?.unwrap();
    assert!(id.ends_with(&birth));
    db.with(|c| {
        c.execute(
            "UPDATE backlog SET idea_id=NULL,status='queued' WHERE id=?1",
            [n],
        )
    })?;
    assert!(db.claim_backlog(n)?);
    assert_eq!(start()?.unwrap(), id);
    db.backlog_set_status(n, BacklogStatus::Failed, None, None)?;
    assert!(db.backlog_remove(n)?);
    assert!(db.with(|c| c.query_row(
        "SELECT EXISTS(SELECT 1 FROM workflow_removed_backlog_v2 WHERE birth=?1)",
        [&birth],
        |r| r.get::<_, bool>(0)
    ))?);
    assert!(start().is_err());
    let manual = db.backlog_add_intake("manual", &[], &[], 2)?;
    db.with(|c| {
        c.execute(
            "UPDATE backlog SET prompt='replacement' WHERE id=?1",
            [manual],
        )
    })?;
    assert!(db.claim_backlog(manual)?);
    assert!(
        db.create_intake_idea(
            "T",
            "replacement",
            "feature",
            None,
            None,
            Some(manual),
            "desktop"
        )
        .is_err()
    );
    Ok(())
}

#[test]
fn registration_refuses_imports_expired_cache_and_previous_phone_tickets() -> Result<()> {
    let db = Db::open_in_memory()?;
    let p = policy();
    assert!(db.cache_registration_policy(OWNER, Some(&p)).is_err());
    activate(&db)?;
    let id = db
        .create_intake_idea(
            "T",
            "request",
            "feature",
            Some("issue:317"),
            None,
            None,
            "desktop",
        )?
        .unwrap();
    assert!(!reserved(&id));
    let phone = || {
        db.create_intake_idea(
            "T",
            "request",
            "feature",
            None,
            Some("mags-desktop-run:1"),
            None,
            "desktop",
        )
    };
    assert!(!reserved(&phone()?.unwrap()));
    assert!(phone()?.is_none());
    let mut p = p;
    p.expires = 1;
    db.cache_registration_policy(OWNER, Some(&p))?;
    assert!(!reserved(&create(&db, false)?));
    Ok(())
}

#[test]
fn phone_draft_and_its_one_use_planning_receipt_commit_together() -> Result<()> {
    use crate::db::{PhoneDesktopSession, PhonePlanningDecision, PhonePlanningReply, PhoneWorkflowDelivery};

    let db = Db::open_in_memory()?;
    activate(&db)?;
    let prompt = "Plan a co-op tutorial";
    let now = now_ms() / 1000;
    let delivery = PhoneWorkflowDelivery {
        op: "confirmed-phone-start-v1".into(),
        id: "706bb3ca-1fce-403c-aaf7-198b1ca739c6".into(),
        policy: policy().policy,
        prompt: prompt.into(),
        prompt_digest: digest(prompt),
        seal: "d".repeat(64),
        scope: policy().scope,
        feed: "3d5959eb-5946-4ddd-844b-7989e11ccb03".into(),
        session: "5df1c090-6b60-4873-8c99-c5263a96cc85".into(),
        generation: 2,
        deliver_by: now + 120,
    };
    let desktop = PhoneDesktopSession {
        sid: "5cbe4d71-993d-465b-ac9d-42ef1269b57b",
        feed: &delivery.feed,
        session: &delivery.session,
        generation: delivery.generation,
    };
    let identity = db.reserve_phone_workflow(OWNER, &delivery)?;
    let (account, project) = OWNER.split_once('/').unwrap();
    let claim = digest(&serde_json::to_string(&serde_json::json!([
        "mags-phone-planning-v1",account,project,delivery.scope,delivery.feed,delivery.session,
        delivery.generation,desktop.sid,delivery.policy,delivery.prompt_digest,delivery.id,delivery.seal,
        identity.birth,identity.idea,identity.seq,identity.created_ms,
    ]))?);
    let reply = PhonePlanningReply {
        ticket: identity.ticket,
        birth: identity.birth,
        idea: identity.idea.clone(),
        seq: identity.seq,
        created_ms: identity.created_ms,
        claim,
        scope: delivery.scope.clone(),
        feed: delivery.feed.clone(),
        session: delivery.session.clone(),
        generation: delivery.generation,
        claimed: true,
        expires: Some(now + 15),
        state: None,
    };
    assert!(db.idea(&identity.idea)?.is_none());
    assert!(matches!(
        db.consume_phone_planning(OWNER, &desktop, &delivery, &reply, "Tutorial", "Full-Feature")?,
        PhonePlanningDecision::Start(_)
    ));
    assert_eq!(db.idea(&identity.idea)?.context("Missing drafted workflow")?.gate, GateState::Drafting);
    {
        let c = db.conn.lock();
        let intake = Intake::get(&c, Some(&identity.idea), None)?.context("Missing phone intake")?;
        assert_eq!(intake.source, "phone");
    }
    assert!(db.registration_required(&identity.idea)?);
    assert!(db.tasks(&identity.idea)?.is_empty());
    assert_eq!(
        db.consume_phone_planning(OWNER, &desktop, &delivery, &reply, "Tutorial", "Full-Feature")?,
        PhonePlanningDecision::Reconcile
    );
    Ok(())
}
