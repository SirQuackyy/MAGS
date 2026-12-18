use super::*;
use crate::config::SourceScheduling::*;
use crate::dag::TaskNode;
use std::fs;

const FILE: &str = "Assets/_Project/Scripts/A.cs";
const OTHER: &str = "Assets/_Project/Scripts/B.cs";

fn plan(path: &str, wait: Vec<String>) -> FeatureBlueprint {
    let mut bp = sample();
    bp.tasks.truncate(1);
    bp.assets.clear();
    bp.test_plan.clear();
    bp.tasks[0].contract = blueprint::TaskContract {
        targets: vec![path.into()],
        required_files: vec![path.into()],
        wait_for: wait,
        checks: vec!["changed-files".into()],
        ..Default::default()
    };
    bp
}

fn bind(s: &Studio, title: &str, bp: &FeatureBlueprint) -> Result<(i64, String)> {
    let (q, id) = add(s, title, bp)?;
    s.bind_task_links(&id, bp)?;
    s.bind_plan(&id, bp)?;
    Ok((q, id))
}

fn checkout(s: &Studio, id: &str, bp: &FeatureBlueprint) -> Result<(TaskNode, PathBuf)> {
    assert!(s.db.reserve_task(id, "core")?);
    let task = s.load_dag(id)?.get("core").unwrap().clone();
    let wt = s
        .prepare_dispatch(id, &task, bp, s.execution_plan(id)?.unwrap())?
        .0;
    s.attach_inputs(id, "core", &wt, false, true)?;
    Ok((task, wt))
}

#[tokio::test]
async fn source_mode_controls_start_but_never_delivery_or_main() -> Result<()> {
    let (dir, s) = fixture().await;
    fs::create_dir_all(dir.path().join("ProjectSettings"))?;
    fs::write(
        dir.path().join("ProjectSettings/ProjectVersion.txt"),
        "m_EditorVersion: 6000.0.0f1",
    )?;
    worktree::commit_all(dir.path(), "fixture project")?;
    assert_eq!(s.config().harness.source_scheduling, Strict);
    s.cfg.write().unity.version = "fixture-runner".into();
    s.cfg.write().harness.source_scheduling = Accelerated;
    let mut bp = plan(FILE, vec![]);
    bp.tasks[0].contract.checks.push("edit-mode".into());
    let mut owner_qa = sample().tasks.pop().unwrap();
    owner_qa.deps = vec!["core".into()];
    bp.tasks.push(owner_qa);
    let (q, owner) = bind(&s, "Solver", &bp)?;
    let label = format!("#{q}/core");
    let source = format!("source:{label}");
    let next = plan(OTHER, vec![source.clone()]);
    let (cq, consumer) = bind(&s, "Consumer", &next)?;
    let (_, plain) = bind(&s, "Sealed only", &plan(OTHER, vec![label.clone()]))?;
    let (_, signal) = bind(&s, "Read only", &plan(OTHER, vec![format!("read:{label}")]))?;
    let (_, overlap) = bind(&s, "Overlapping", &plan(FILE, vec![source.clone()]))?;
    let mut qa = next.clone();
    qa.tasks[0].role = Role::QaTelemetry;
    let (_, review) = bind(&s, "QA", &qa)?;
    let (_, independent) = bind(&s, "Independent", &plan(OTHER, vec![]))?;
    let (n, wt) = checkout(&s, &owner, &bp)?;
    fs::write(wt.join(FILE), "class Solver {}")?;
    let sha = worktree::commit_all(&wt, "source")?.unwrap();
    let slot = crate::unity::verification_slot().await?;
    let mut verify = Box::pin(s.seal_delivery(&owner, &n, &wt, "source"));
    tokio::select! {
        result = &mut verify => panic!("producer finished before the verifier was available {result:?}"),
        _ = tokio::time::sleep(Duration::from_millis(80)) => {}
    }
    assert!(s.delivery(&owner, "core")?.is_none());
    assert_eq!(s.cross_inputs(&consumer, "core")?[&label], sha);
    for held in [&plain, &signal, &overlap, &review] {
        assert!(
            s.input_wait(held, "core").is_some(),
            "{held} bypassed a gate"
        );
    }
    for mode in [Strict, Balanced] {
        s.cfg.write().harness.source_scheduling = mode;
        assert!(s.input_wait(&consumer, "core").is_some());
    }
    s.cfg.write().harness.source_scheduling = Accelerated;
    s.db.set_task_summary(&owner, "qa", "QA result: blocked")?;
    assert!(s.input_wait(&consumer, "core").unwrap().contains("QA held"));
    s.db.set_task_summary(&owner, "qa", "")?;
    let pause = format!("mags-pause:{owner}/core");
    s.db.meta_set(&pause, "1")?;
    assert!(s.input_wait(&consumer, "core").is_some());
    assert!(s.input_wait(&independent, "core").is_none());
    s.db.meta_delete(&pause)?;
    let (cn, cw) = checkout(&s, &consumer, &next)?;
    assert_eq!(fs::read_to_string(cw.join(FILE))?, "class Solver {}");
    fs::write(cw.join(OTHER), "class UseSolver {}")?;
    worktree::commit_all(&cw, "consume")?;
    let mut seal = Box::pin(s.seal_delivery(&consumer, &cn, &cw, "consumer"));
    tokio::select! {
        result = &mut seal => panic!("consumer delivered before verification {result:?}"),
        _ = tokio::time::sleep(Duration::from_millis(80)) => {}
    }
    assert!(s.delivery(&consumer, "core")?.is_none());
    assert!(s.require_cross_merges(&consumer).is_err());
    s.cfg.write().harness.source_scheduling = Balanced;
    drop(slot);
    // Poll the real verifier future up to the notification emitted after
    // compile. Hold the future there so EditMode cannot race the assertion.
    loop {
        tokio::select! {
            biased;
            _ = s.wake.notified() => if s.input_wait(&consumer, "core").is_none() {break},
            result = &mut verify => panic!("missing compile milestone {result:?}"),
        }
    }
    assert!(s.delivery(&owner, "core")?.is_none());
    assert!(s.input_wait(&plain, "core").is_some());
    s.cfg.write().harness.source_scheduling = Strict;
    assert!(s.input_wait(&consumer, "core").is_some());
    verify.await?;
    seal.await?;
    assert_eq!(s.task_input(&owner, "core")?, sha);
    assert!(s.task_input(&consumer, "core").is_ok());
    assert!(s.require_cross_merges(&consumer).is_err());
    assert!(!dir.path().join(OTHER).exists());
    assert!(s.preparing.lock().is_empty());
    let (_, downstream) = bind(
        &s,
        "Downstream",
        &plan(
            "Assets/_Project/Scripts/C.cs",
            vec![format!("source:#{cq}/core")],
        ),
    )?;
    assert!(s.input_wait(&downstream, "core").is_none());
    s.db.meta_set(&pause, "1")?;
    assert!(s.input_wait(&downstream, "core").is_some());
    assert!(s.input_wait(&independent, "core").is_none());
    s.db.meta_delete(&pause)?;
    assert!(s.input_wait(&downstream, "core").is_none());
    s.db.set_task_status(&owner, "core", TaskStatus::Pending)?;
    assert!(s.input_wait(&downstream, "core").is_some());
    assert!(s.delivery(&consumer, "core")?.is_some());
    Ok(())
}

#[tokio::test]
async fn withdrawal_never_reuses_a_prepared_pin_or_switches_the_checkout() -> Result<()> {
    let (_dir, s) = fixture().await;
    s.cfg.write().harness.source_scheduling = Accelerated;
    s.cfg.write().unity.version = "fixture-runner".into();
    let mut bp = plan(FILE, vec![]);
    bp.tasks[0].contract.checks.push("compile".into());
    let (q, owner) = bind(&s, "Owner", &bp)?;
    let next = plan(OTHER, vec![format!("source:#{q}/core")]);
    let (_, consumer) = bind(&s, "Consumer", &next)?;
    let (n, wt) = checkout(&s, &owner, &bp)?;
    fs::write(wt.join(FILE), "class Original {}")?;
    worktree::commit_all(&wt, "original")?;
    let _slot = crate::unity::verification_slot().await?;
    let mut verify = Box::pin(s.seal_delivery(&owner, &n, &wt, "source"));
    tokio::select! {
        result = &mut verify => panic!("unexpected result {result:?}"),
        _ = tokio::time::sleep(Duration::from_millis(80)) => {}
    }
    let (cn, cw) = checkout(&s, &consumer, &next)?;
    fs::write(cw.join(OTHER), "class LocalWork {}")?;
    worktree::commit_all(&cw, "preserve me")?;
    drop(verify);
    assert!(s.input_wait(&consumer, "core").is_some());
    let err = s
        .seal_delivery(&consumer, &cn, &cw, "consumer")
        .await
        .unwrap_err();
    assert!(err.downcast_ref::<InputChanged>().is_some());
    fs::write(wt.join(FILE), "class Replacement {}")?;
    worktree::commit_all(&wt, "replacement")?;
    let mut retry = Box::pin(s.seal_delivery(&owner, &n, &wt, "retry"));
    tokio::select! {
        result = &mut retry => panic!("unexpected retry {result:?}"),
        _ = tokio::time::sleep(Duration::from_millis(80)) => {}
    }
    assert!(s
        .input_wait(&consumer, "core")
        .unwrap()
        .contains("updated prerequisite"));
    assert_eq!(fs::read_to_string(cw.join(FILE))?, "class Original {}");
    assert_eq!(fs::read_to_string(cw.join(OTHER))?, "class LocalWork {}");
    assert!(s.delivery(&consumer, "core")?.is_none());
    Ok(())
}

#[tokio::test]
async fn restored_missing_output_holds_only_consumers_and_recovers_the_same_receipt() -> Result<()> {
    let dir = init_repo();
    let (events, _) = crate::events::channel();
    let s = Studio::open_for_review(dir.path(), StudioConfig::default(), events)?;
    use crate::blueprint::contracts::{Input, Output};
    let mut producer = plan(FILE, vec![]);
    producer.tasks[0].contract.outputs.push(Output {
        id: "source-code".into(),
        path: FILE.into(),
        media: "csharp".into(),
        version: 1,
    });
    let mut optional = plan(OTHER, vec![]).tasks.remove(0);
    optional.id = "optional".into();
    optional.contract.inputs.push(Input {
        producer: "core".into(),
        output: "source-code".into(),
        media: "csharp".into(),
        version: 1,
        optional: true,
    });
    let mut mandatory = optional.clone();
    mandatory.id = "mandatory".into();
    mandatory.contract.inputs[0].optional = false;
    mandatory.contract.targets = vec!["Assets/_Project/Scripts/C.cs".into()];
    mandatory.contract.required_files = mandatory.contract.targets.clone();
    producer.tasks.extend([optional, mandatory]);
    let (queue, owner) = bind(&s, "Artifact producer", &producer)?;
    let (node, path) = checkout(&s, &owner, &producer)?;
    let payload = b"class RestoredRequiredArtifact {}\n";
    fs::write(path.join(FILE), payload)?;
    worktree::commit_all(&path, "Seal the required artifact")?;
    s.seal_delivery(&owner, &node, &path, "Verified artifact").await?;
    let pin = s.task_input(&owner, "core")?;

    let consumer = plan(OTHER, vec![format!("#{queue}/core")]);
    let (_, held) = bind(&s, "Required consumer", &consumer)?;
    let producer_rows = s.db.tasks(&owner)?;
    let output_key = format!("output-v1:{owner}:core");
    let previous_receipt = s.db.meta_get(&output_key)?.context("Missing fixture receipt")?;
    let db_path = s.db.path().to_owned();
    let backup = tempfile::tempdir()?;
    let saved_db = backup.path().join("studio.db");
    s.db.with(|c| c.execute("VACUUM INTO ?1", [saved_db.to_str().unwrap()]))?;
    s.shutdown().await;
    drop(s);

    // Restore the real SQLite snapshot, with a Git commit and ref present
    // but its required loose blob absent. No production repository is used.
    let repo = Repository::open(dir.path())?;
    let artifact = repo.find_commit(pin.parse()?)?.tree()?.get_path(Path::new(FILE))?.id();
    let digest = artifact.to_string();
    let object = repo.commondir().join("objects").join(&digest[..2]).join(&digest[2..]);
    let missing = backup.path().join("withheld-git-object");
    fs::rename(&object, &missing)?;
    fs::copy(&saved_db, &db_path)?;
    let (events, _) = crate::events::channel();
    let restored = Studio::open_for_review(dir.path(), StudioConfig::default(), events)?;
    assert_eq!(restored.db.tasks(&owner)?, producer_rows);
    let dag = restored.load_dag(&held)?;
    assert!(restored.dispatch_order(&held, &dag, vec!["core".into()], &BTreeSet::new(), false).is_empty());
    let reason = &restored.db.decisions(&held)?["core"];
    assert!(reason.contains(&format!("#{queue}/core")) && reason.contains(FILE), "{reason}");
    assert_eq!(restored.db.tasks(&held)?[0].0.attempts, 0);

    let local = restored.load_dag(&owner)?;
    assert_eq!(restored.dispatch_order(&owner, &local, vec!["mandatory".into(), "optional".into()],
        &BTreeSet::new(), false), ["optional"]);
    assert!(restored.db.decisions(&owner)?["mandatory"].contains(FILE));
    assert!(restored.db.reserve_task(&owner, "optional")?);
    let worker = restored.load_dag(&owner)?.get("optional").unwrap().clone();
    let (output, _) = restored.prepare_dispatch(&owner, &worker, &producer,
        restored.execution_plan(&owner)?.unwrap())?;
    fs::write(output.join(OTHER), "class IndependentlyDelivered {}\n")?;
    worktree::commit_all(&output, "Complete optional work")?;
    restored.seal_delivery(&owner, &worker, &output, "Optional done").await?;
    let task_row = |name: &str| -> Result<_> {
        restored.db.tasks(&owner)?.into_iter().find(|row| row.0.id == name).context("Missing task")
    };
    let optional_saved = task_row("optional")?;
    assert_eq!(optional_saved.0.status, TaskStatus::Done);
    let optional_starts = || restored.db.with(|c| {
        c.query_row(
            "SELECT count(*) FROM workflow_events
             WHERE idea=?1 AND task='optional' AND kind='task' AND state='running'",
            [&owner], |r| r.get::<_, i64>(0),
        )
    });
    assert_eq!(optional_starts()?, 1);
    assert!(restored.delivery(&owner, "optional")?.is_some());
    assert_eq!(task_row("mandatory")?.0.attempts, 0);
    assert_eq!(restored.active_features()?, 0, "held consumers must yield workflow capacity");

    // Restoring the exact bytes releases the gate, without replacing the
    // completed producer's receipt or reserving another attempt on it.
    fs::rename(&missing, &object)?;
    assert_eq!(restored.cross_inputs(&held, "core")?[&format!("#{queue}/core")], pin);
    assert_eq!(restored.dispatch_order(&held, &dag, vec!["core".into()], &BTreeSet::new(), false), ["core"]);
    assert_eq!(task_row("core")?, *producer_rows.iter().find(|row| row.0.id == "core").unwrap());
    assert_eq!(restored.dispatch_order(&owner, &restored.load_dag(&owner)?, vec!["mandatory".into()],
        &BTreeSet::new(), false), ["mandatory"]);
    assert_eq!(restored.db.meta_get(&output_key)?.as_deref(), Some(previous_receipt.as_str()));
    assert_eq!(task_row("optional")?, optional_saved);
    assert_eq!(optional_starts()?, 1);
    restored.shutdown().await;
    Ok(())
}
