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
