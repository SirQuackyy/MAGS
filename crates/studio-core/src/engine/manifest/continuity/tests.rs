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

#[test]
fn legacy_staged_owner_repair_never_authorizes_a_missing_modern_plan() -> Result<()> {
    let db = crate::db::Db::open_in_memory()?;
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
