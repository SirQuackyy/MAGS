use super::*;
use crate::worktree::{commit_all, tests::init_repo};

const FILE: &str = "Assets/_Project/Scripts/A.cs";
const OTHER: &str = "Assets/_Project/Scripts/Independent.cs";

async fn fixture() -> Result<(tempfile::TempDir, Arc<Studio>, String, FeatureBlueprint)> {
    let dir = init_repo();
    let (tx, _rx) = crate::events::channel();
    let s = Studio::open(dir.path(), StudioConfig::default(), tx).await?;
    let id =
        s.db.create_idea("Restore", "Fixture", "Full-Feature", None)?;
    let mut bp = crate::blueprint::tests::sample();
    bp.assets.clear();
    bp.test_plan.clear();
    bp.tasks.truncate(1);
    bp.tasks[0].contract = blueprint::TaskContract {
        targets: vec![FILE.into()],
        required_files: vec![FILE.into()],
        outputs: vec![blueprint::contracts::Output {
            id: "script".into(),
            path: FILE.into(),
            media: "csharp".into(),
            version: 1,
        }],
        ..Default::default()
    };
    let mut other = bp.tasks[0].clone();
    other.id = "independent".into();
    other.contract = blueprint::TaskContract {
        targets: vec![OTHER.into()],
        required_files: vec![OTHER.into()],
        inputs: vec![blueprint::contracts::Input {
            producer: "core".into(),
            output: "script".into(),
            media: "csharp".into(),
            version: 1,
            optional: true,
        }],
        ..Default::default()
    };
    bp.tasks.push(other);
    let dag = bp.to_dag()?;
    assert!(dag.get("independent").unwrap().deps.is_empty());
    s.db.set_blueprint(&id, &bp)?;
    s.db.set_gate(&id, GateState::Approved)?;
    s.db.upsert_tasks(&id, &dag.nodes().cloned().collect::<Vec<_>>())?;
    s.worktrees.ensure_integration_branch(&id)?;
    s.bind_plan(&id, &bp)?;
    Ok((dir, s, id, bp))
}

fn task(s: &Studio, id: &str, key: &str) -> Result<TaskNode> {
    Ok(s.db
        .tasks(id)?
        .into_iter()
        .find(|(n, _, _)| n.id == key)
        .unwrap()
        .0)
}

#[tokio::test]
async fn exact_backup_preserves_typed_outputs_and_a_ready_optional_sibling() -> Result<()> {
    let (_dir, s, id, bp) = fixture().await?;
    let (primary, backup) = keys(&id);
    let original = s.db.meta_get(&primary)?.unwrap();
    s.db.meta_delete(&backup)?;
    s.db.with(|c| {
        c.execute(
            "DELETE FROM decision_v2 WHERE idea=?1 AND reference='bound-plan'",
            [&id],
        )
    })?;
    let plan = s.execution_plan(&id)?.unwrap(); // prior release upgrade
    assert!(s.db.meta_get(&backup)?.is_some());
    s.db.meta_delete(&primary)?;
    assert_eq!(s.execution_plan(&id)?, Some(plan.clone()));
    assert_eq!(s.db.meta_get(&primary)?, Some(original.clone()));
    assert!(s.db.reserve_task(&id, "core")?);
    let core = task(&s, &id, "core")?;
    let (wt, _) = s.prepare_dispatch(&id, &core, &bp, plan.clone())?;
    s.db.meta_delete(&primary)?;
    assert!(
        s.seal_delivery(&id, &core, &wt, "claimed success")
            .await
            .is_err()
    );
    assert_eq!(task(&s, &id, "core")?.status, TaskStatus::Running);
    assert_eq!(s.db.meta_get(&primary)?, Some(original));
    assert!(s.db.meta_get(&format!("output-v1:{id}:core"))?.is_none());

    assert!(s.db.reserve_task(&id, "independent")?);
    let other = task(&s, &id, "independent")?;
    let (wt, _) = s.prepare_dispatch(&id, &other, &bp, plan)?;
    std::fs::write(wt.join(OTHER), "class Independent {}\n")?;
    commit_all(&wt, "deliver independent work")?;
    s.seal_delivery(&id, &other, &wt, "kept").await?;
    let sealed = task(&s, &id, "independent")?;
    assert_eq!(sealed.status, TaskStatus::Done);
    let receipt =
        s.db.meta_get(&format!("output-v1:{id}:independent"))?
            .unwrap();
    s.db.meta_delete(&primary)?;
    s.db.meta_delete(&backup)?;
    assert!(s.verify_outputs_in_tree(&id, "unused").is_err());
    assert!(s.task_input(&id, "independent").is_err());
    let saved = task(&s, &id, "independent")?;
    assert_eq!(
        (saved.status, saved.attempts),
        (TaskStatus::Done, sealed.attempts)
    );
    assert_eq!(
        s.db.meta_get(&format!("output-v1:{id}:independent"))?,
        Some(receipt)
    );
    s.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn missing_modern_plan_refuses_preflight_claim_legacy_turn_completion_and_qa() -> Result<()> {
    let (dir, s, id, bp) = fixture().await?;
    let (primary, backup) = keys(&id);
    let raw = s.db.meta_get(&primary)?.unwrap();
    s.db.meta_delete(&primary)?;
    s.db.meta_delete(&backup)?;
    let snapshot = s.db.scheduler_view(&id)?;
    assert!(
        s.authorized_worker(&id, "core", &snapshot.version.shape)
            .await
            .is_err()
    );
    assert!(
        s.db.reserve_version(&id, "core", &snapshot.version)
            .is_err()
    );
    let before = task(&s, &id, "core")?;
    assert_eq!(before.status, TaskStatus::Pending);
    assert!(s.execution_plan(&id).is_err());
    // Recreate the original plan and start. Lose both copies before the turn.
    s.db.meta_set(&primary, &raw)?;
    let plan = s.execution_plan(&id)?.unwrap();
    assert!(s.db.reserve_task(&id, "core")?);
    let n = task(&s, &id, "core")?;
    let (checkout, frozen) = s.prepare_dispatch(&id, &n, &bp, plan.clone())?;
    s.db.meta_delete(&primary)?;
    s.db.meta_delete(&backup)?;
    assert!(
        s.admit_task_turn(&id, &n, &bp, &checkout, Some(&frozen), &[], None, "blocked")
            .is_err()
    );
    assert!(
        s.admit_task_turn(&id, &n, &bp, dir.path(), None, &[], None, "legacy")
            .is_err()
    );
    assert!(
        s.db.tasks(&id)?
            .iter()
            .all(|(_, thread, _)| thread.is_none())
    );
    assert!(
        s.seal_delivery(&id, &n, &checkout, "prose only")
            .await
            .is_err()
    );
    assert!(
        s.db.finish_delivery(&id, "core", TaskStatus::Running, "prose only", None)
            .is_err()
    );
    assert!(
        s.db.finish_task(&id, "core", TaskStatus::Done, "unverified")
            .is_err()
    );
    assert!(s.db.set_task_status(&id, "core", TaskStatus::Done).is_err());
    let mut forged = n.clone();
    forged.status = TaskStatus::Done;
    assert!(s.db.upsert_tasks(&id, &[forged]).is_err());
    assert!(s.verify_outputs_in_tree(&id, &plan.base).is_err());
    assert_eq!(task(&s, &id, "core")?.attempts, before.attempts);
    assert_eq!(task(&s, &id, "core")?.status, TaskStatus::Running);
    assert!(s.db.meta_get(&format!("output-v1:{id}:core"))?.is_none());
    s.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn only_matching_approved_card_and_incarnation_can_restore_a_plan() -> Result<()> {
    let (_dir, s, id, mut bp) = fixture().await?;
    let (primary, backup) = keys(&id);
    let copy = s.db.meta_get(&backup)?.unwrap();
    let mut other = s.execution_plan(&id)?.unwrap();
    other.base = "b".repeat(40);
    let altered = serde_json::to_string(&other)?;
    s.db.meta_set(&primary, &altered)?;
    assert!(s.execution_plan(&id).is_err());
    assert_eq!(s.db.meta_get(&primary)?, Some(altered));
    s.db.meta_delete(&primary)?;
    let mut forged: PlanCopy = serde_json::from_str(&copy)?;
    forged.plan.base = other.base;
    s.db.meta_set(&backup, &serde_json::to_string(&forged)?)?;
    assert!(s.execution_plan(&id).is_err());
    s.db.meta_set(&backup, &copy)?;
    s.db.set_gate(&id, GateState::Revising)?;
    assert!(s.execution_plan(&id).is_err());
    s.db.set_gate(&id, GateState::Approved)?;
    bp.title.push_str(" changed");
    s.db.set_blueprint(&id, &bp)?;
    assert!(s.execution_plan(&id).is_err());
    bp.title.truncate(bp.title.len() - " changed".len());
    s.db.set_blueprint(&id, &bp)?;
    s.db.with(|c| {
        c.execute(
            "UPDATE ideas SET created_ms=created_ms+1 WHERE id=?1",
            [&id],
        )
    })?;
    assert!(s.execution_plan(&id).is_err());
    assert_eq!(s.db.meta_get(&primary)?, None);
    assert_eq!(s.db.meta_get(&backup)?, Some(copy));
    s.shutdown().await;
    Ok(())
}

#[tokio::test]
async fn missing_receipts_cannot_be_replaced_by_a_weaker_contract() -> Result<()> {
    let (_dir, s, id, bp) = fixture().await?;
    let plan = s.execution_plan(&id)?.unwrap();
    assert!(s.db.reserve_task(&id, "core")?);
    let n = task(&s, &id, "core")?;
    let (wt, _) = s.prepare_dispatch(&id, &n, &bp, plan)?;
    let key = format!("inputs-v1:{id}:core");
    let original = s.db.meta_get(&key)?.unwrap();
    let mut input: Input = serde_json::from_str(&original)?;
    input.scope = Default::default();
    s.db.meta_set(&key, &serde_json::to_string(&input)?)?;
    assert!(
        s.seal_delivery(&id, &n, &wt, "claimed success")
            .await
            .is_err()
    );
    assert!(
        s.db.finish_delivery(&id, "core", TaskStatus::Running, "claimed success", None)
            .is_err()
    );
    assert_eq!(task(&s, &id, "core")?.status, TaskStatus::Running);
    assert!(s.db.meta_get(&format!("output-v1:{id}:core"))?.is_none());
    s.shutdown().await;
    Ok(())
}

#[test]
fn original_unbound_card_is_compatible_until_modern_evidence_appears() -> Result<()> {
    let db = crate::db::Db::open_in_memory()?;
    let id = db.create_idea("Legacy", "Continue", "Full-Feature", None)?;
    let bp = crate::blueprint::quick_edit_blueprint("legacy");
    db.set_blueprint(&id, &bp)?;
    db.set_gate(&id, GateState::Approved)?;
    let read = || db.with(|c| Ok(is_bound(c, &id)))?;
    let tasks = bp.to_dag()?.nodes().cloned().collect::<Vec<_>>();
    db.upsert_tasks(&id, &tasks)?;
    db.set_task_status(&id, &tasks[0].id, TaskStatus::Running)?;
    db.finish_task(&id, &tasks[0].id, TaskStatus::Done, "prior work")?;
    db.set_task_status(&id, &tasks[0].id, TaskStatus::Done)?;
    assert!(!read()?);
    for key in [
        "inputs-v1",
        "output-v1",
        "desktop-approved",
        "autopilot-approved",
    ] {
        let pin = format!("{key}:{id}:task");
        db.meta_set(&pin, "partial restore")?;
        assert!(read().is_err());
        db.meta_delete(&pin)?;
    }
    assert!(!read()?);
    Ok(())
}

fn staged_fixture(db: &crate::db::Db) -> Result<String> {
    let id = db.create_idea("Legacy", "Continue", "Full-Feature", None)?;
    let mut bp = crate::blueprint::tests::sample();
    bp.tasks[1].produces_assets.push("hook-model".into());
    let mut submit = bp.tasks[1].clone();
    submit.id = "submit".into();
    submit.title = "Submit staged hook".into();
    submit.detail = "Use submit_for_review for hook-model".into();
    submit.deps = vec!["hook".into()];
    submit.produces_assets.clear();
    submit.consumes_assets = vec!["hook-model".into()];
    bp.tasks.push(submit);
    db.set_blueprint(&id, &bp)?;
    db.set_gate(&id, GateState::Approved)?;
    let mut tasks = bp.to_dag()?.nodes().cloned().collect::<Vec<_>>();
    for task in &mut tasks {
        task.status = TaskStatus::Failed;
    }
    db.upsert_tasks(&id, &tasks)?;
    Ok(id)
}

#[test]
fn legacy_staged_owner_repair_never_authorizes_a_missing_modern_plan() -> Result<()> {
    let db = crate::db::Db::open_in_memory()?;
    let id = staged_fixture(&db)?;
    assert!(db.with(|c| Ok(is_bound(c, &id)))?.is_err());
    let proposal = db
        .propose_reconciliation(&id)?
        .context("expected owner review")?;
    let (_, backup) = keys(&id);
    db.meta_set(&backup, "partial restore")?;
    assert!(db.propose_reconciliation(&id)?.is_none());
    assert!(db.accept_reconciliation(&id, &proposal.revision).is_err());
    db.meta_delete(&backup)?;
    db.accept_reconciliation(&id, &proposal.revision)?;
    assert!(!db.with(|c| Ok(is_bound(c, &id)))??);
    db.meta_set(&format!("inputs-v1:{id}:submit"), "incomplete")?;
    assert!(db.with(|c| Ok(is_bound(c, &id)))?.is_err());
    Ok(())
}

#[tokio::test]
async fn missing_metadata_cannot_downgrade_a_bound_plain_quick_edit() -> Result<()> {
    let dir = init_repo();
    let (tx, _rx) = crate::events::channel();
    let s = Studio::open(dir.path(), StudioConfig::default(), tx).await?;
    let id =
        s.db.create_idea("Bound quick edit", "small", "Quick-Edit", None)?;
    let bp = crate::blueprint::quick_edit_blueprint("small");
    s.db.set_blueprint(&id, &bp)?;
    s.worktrees.ensure_integration_branch(&id)?;
    s.bind_plan(&id, &bp)?;
    s.db.set_gate(&id, GateState::Approved)?;
    let (primary, copy) = keys(&id);
    let mut p = s.execution_plan(&id)?.unwrap();
    s.db.meta_delete(&copy)?;
    p.base = "c".repeat(40);
    s.db.meta_set(&primary, &serde_json::to_string(&p)?)?;
    assert!(s.execution_plan(&id).is_err());
    assert_eq!(s.db.meta_get(&copy)?, None);
    s.db.meta_delete(&primary)?;
    assert!(s.execution_plan(&id).is_err());
    assert!(!s.db.with(|c| can_reconcile(c, &id))?);
    s.shutdown().await;
    Ok(())
}

// Reproduce just the incoming journal layout, using a disposable database.
// The old orchestration migration backfilled checkpoint and edge projections
// without inventing task creation events for the pre-existing approved card.
fn pre_event_fixture(
    path: &std::path::Path,
    keep_events: bool,
) -> Result<(String, String, String)> {
    let db = crate::db::Db::open(path)?;
    let id = staged_fixture(&db)?;
    let raw: String = db.with(|c| {
        c.query_row("SELECT blueprint FROM ideas WHERE id=?1", [&id], |r| {
            r.get(0)
        })
    })?;
    let ticket = format!(
        "autopilot-approved:{id}:{}",
        crate::phone_assets::digest(&raw)
    );
    db.meta_set(&ticket, "started")?;
    db.with(|c| {
        c.execute("UPDATE tasks SET status='done',summary='preserve',attempts=2 WHERE task_id='core'",[])?;
        c.execute("INSERT INTO checkpoints(idea_id,task_id,step,label,worktree,ref_name,commit_oid,state,created_ms)
            VALUES(?1,'core',1,'after','old','pin',?2,'{}',17)",params![id,"a".repeat(40)])?;
        if !keep_events { c.execute("DELETE FROM workflow_events",[])?; }
        let mut q=c.prepare("SELECT 'DROP '||type||' '||name FROM sqlite_schema
            WHERE (name GLOB 'scheduler_*' OR name GLOB 'durable_*_v2')
            AND type IN ('trigger','index')")?;
        let drop_sql=q.query_map([],|r| r.get::<_,String>(0))?.collect::<rusqlite::Result<Vec<_>>>()?;
        drop(q);
        for sql in drop_sql {c.execute_batch(&sql)?;}
        c.execute_batch("DROP TABLE dispatch_journal_v2; DROP TABLE dispatch_binding_v2;
            DROP TABLE dispatch_permit_v2; DROP TABLE dispatch_heartbeat;
            DROP TABLE scheduler_versions; DROP TABLE scheduler_delta; DROP TABLE scheduler_epoch;
            DELETE FROM meta WHERE key='scheduler-v1';")
    })?;
    Ok((id, ticket, raw))
}

#[test]
fn pre_event_approval_survives_only_its_exact_owner_review_and_reopen() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let path = dir.path().join("pre-event.db");
    let (id, ticket, raw) = pre_event_fixture(&path, false)?;
    let db = crate::db::Db::open(&path)?;
    assert!(db.meta_get(&format!("legacy-card-v1:{id}"))?.is_some());
    assert!(db.with(|c| Ok(is_bound(c, &id)))?.is_err());
    let review = db.propose_reconciliation(&id)?.context("owner review")?;
    db.accept_reconciliation(&id, &review.revision)?;
    drop(db);
    let db = crate::db::Db::open(&path)?;
    let read = || db.with(|c| Ok(is_bound(c, &id)))?;
    assert!(!read()?);
    let done = db
        .tasks(&id)?
        .into_iter()
        .find(|(n, _, _)| n.id == "core")
        .unwrap();
    assert_eq!(
        (done.0.status, done.0.attempts, done.2.as_deref()),
        (TaskStatus::Done, 2, Some("preserve"))
    );
    let prior = format!("prior-card-v2:{id}:{}", review.revision);
    assert_eq!(db.meta_get(&prior)?.as_deref(), Some(raw.as_str()));
    db.meta_set(&prior, &format!("{raw} "))?;
    assert!(read().is_err());
    db.meta_set(&prior, &raw)?;
    for key in [
        format!("inputs-v1:{id}:submit"),
        format!("autopilot-approved:{id}:{}", "f".repeat(64)),
        format!("preflight-v1:{id}"),
    ] {
        db.meta_set(&key, "started")?;
        assert!(read().is_err());
        db.meta_delete(&key)?;
    }
    assert!(!read()?);
    db.meta_delete(&ticket)?;
    assert!(read().is_err());
    db.meta_set(&ticket, "started")?;
    db.with(|c| {
        c.execute(
            "UPDATE ideas SET created_ms=created_ms+1 WHERE id=?1",
            [&id],
        )
    })?;
    assert!(read().is_err());
    Ok(())
}

#[test]
fn upgrade_cannot_reclassify_modern_or_unproven_autopilot_approvals() -> Result<()> {
    let dir = tempfile::tempdir()?;
    for reason in ["created", "checkpoint", "mixed", "ticket"] {
        let path = dir.path().join(reason);
        let (id, ticket, _) = pre_event_fixture(&path, reason == "created")?;
        {
            let c = Connection::open(&path)?;
            match reason {
                "checkpoint" => {
                    c.execute("UPDATE artifacts SET stamp=2", [])?;
                }
                "mixed" => {
                    c.execute(
                        "INSERT INTO meta VALUES('inputs-v1:other:task','retained')",
                        [],
                    )?;
                }
                "ticket" => {
                    c.execute("UPDATE meta SET value='changed' WHERE key=?1", [ticket])?;
                }
                _ => {}
            }
        }
        let db = crate::db::Db::open(&path)?;
        assert!(
            db.meta_get(&format!("legacy-card-v1:{id}"))?.is_none(),
            "{reason}"
        );
        assert!(db.propose_reconciliation(&id)?.is_none(), "{reason}");
        assert!(db.with(|c| Ok(is_bound(c, &id)))?.is_err());
    }
    Ok(())
}

#[test]
fn selected_pre_plan_backup_restores_only_its_exact_card_after_upgrade() -> Result<()> {
    use crate::db::Db;
    let dir = tempfile::tempdir()?;
    let old = dir.path().join("original.db");
    let live = dir.path().join("current.db");
    let (id, _, _) = pre_event_fixture(&old, true)?;
    Connection::open(&old)?.execute("VACUUM INTO ?1", [live.to_str().unwrap()])?;
    let db = Db::open(&live)?;
    let pin = format!("legacy-card-v1:{id}");
    let restore = |apply| Db::restore_card_origins(&live, &old, std::slice::from_ref(&id), apply);
    assert!(db.meta_get(&pin)?.is_none());
    assert_eq!(restore(false)?, 1);
    assert!(db.meta_get(&pin)?.is_none());
    assert!(Db::restore_card_origins(&live, &old, &[id.clone(), "missing".into()], true).is_err());
    assert!(db.meta_get(&pin)?.is_none());
    assert_eq!(restore(true)?, 1);
    assert_eq!(restore(true)?, 0);
    assert!(db.with(|c| Ok(is_bound(c, &id)))?.is_err()); // owner review still required
    let review = db.propose_reconciliation(&id)?.context("owner review")?;
    db.accept_reconciliation(&id, &review.revision)?;
    db.meta_delete(&pin)?;
    assert_eq!(restore(true)?, 1);
    assert!(!db.with(|c| Ok(is_bound(c, &id)))??);
    let done = db
        .tasks(&id)?
        .into_iter()
        .find(|t| t.0.id == "core")
        .unwrap();
    assert_eq!(
        (done.0.status, done.0.attempts, done.2.as_deref()),
        (TaskStatus::Done, 2, Some("preserve"))
    );
    Ok(())
}

#[test]
fn archive_rejects_changed_inputs_and_modern_workflows_atomically() -> Result<()> {
    use crate::db::Db;
    let dir = tempfile::tempdir()?;
    let old = dir.path().join("archive.db");
    let (id, _, _) = pre_event_fixture(&old, true)?;
    for (case, sql) in [
        (
            "metadata",
            "UPDATE ideas SET created_ms=created_ms+1 WHERE id=?1",
        ),
        (
            "membership",
            "DELETE FROM tasks WHERE idea_id=?1 AND task_id='hook'",
        ),
        ("scope", "UPDATE tasks SET detail='unsafe' WHERE idea_id=?1"),
        ("edges", "DELETE FROM task_links WHERE idea=?1"),
        (
            "approval",
            "DELETE FROM meta WHERE key GLOB 'autopilot-approved:'||?1||':*'",
        ),
        (
            "history",
            "UPDATE workflow_events SET at_ms=1 WHERE idea=?1",
        ),
        (
            "checkpoint",
            "UPDATE artifacts SET stamp=stamp+1 WHERE idea=?1",
        ),
        (
            "active",
            "UPDATE tasks SET status='running' WHERE idea_id=?1",
        ),
        ("new", "INSERT INTO meta VALUES('plan-v1:'||?1,'{}')"),
        (
            "typed",
            "INSERT INTO meta VALUES('inputs-v1:'||?1||':hook','{}')",
        ),
        (
            "witness",
            "INSERT INTO decision_v2 VALUES(?1,'plan','execution-v1','bound-plan','x',1)",
        ),
    ] {
        let live = dir.path().join(case);
        Connection::open(&old)?.execute("VACUUM INTO ?1", [live.to_str().unwrap()])?;
        let db = Db::open(&live)?;
        assert!(db.with(|c| c.execute(sql, [&id]))? > 0, "{case}");
        assert!(
            Db::restore_card_origins(&live, &old, std::slice::from_ref(&id), true).is_err(),
            "{case}"
        );
        assert!(
            db.meta_get(&format!("legacy-card-v1:{id}"))?.is_none(),
            "{case}"
        );
    }
    Ok(())
}
