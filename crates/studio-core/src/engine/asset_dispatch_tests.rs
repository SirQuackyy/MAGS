use super::*;
use crate::blueprint::{AssetKind, TaskContract};
use crate::codex::client::fake::pair;
use crate::review::{import_plan, ImportFailure, ImportReceipt, Recovery};
use std::fs;
use tokio::sync::Barrier;
use tokio::time::timeout;

const DELIVERY: &str = "Assets/_Project/Scripts/A.cs";
const FIXTURE_PNG: &str = "hook-icon.png";
const PHONE_REQUEST: &str = "fixture-phone-approval";
const PHONE_TICKET: &str = "mags-desktop-run:fixture-phone-approval";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Scenario {
    Desktop,
    DesktopLostReceipt,
    Companion,
    CompanionInterrupted,
}

impl Scenario {
    fn companion(self) -> bool {
        matches!(self, Self::Companion | Self::CompanionInterrupted)
    }
}

async fn approve_from_companion(
    studio: Arc<Studio>,
    request: &str,
    id: i64,
    revision: String,
) -> Result<()> {
    studio
        .companion_request(
            request.into(),
            "asset-accept".into(),
            String::new(),
            id.to_string(),
            revision,
        )
        .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn duplicate_approvals_start_one_dependent_worker() -> Result<()> {
    review_dispatch(Scenario::Desktop).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn recovering_a_lost_import_acknowledgement_starts_one_dependent_worker() -> Result<()> {
    review_dispatch(Scenario::DesktopLostReceipt).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn duplicate_companion_approvals_start_one_dependent_worker() -> Result<()> {
    review_dispatch(Scenario::Companion).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn restarting_after_companion_records_approval_starts_one_dependent_worker() -> Result<()> {
    review_dispatch(Scenario::CompanionInterrupted).await
}

async fn review_dispatch(scenario: Scenario) -> Result<()> {
    let repo = worktree::tests::init_repo();
    let root = repo.path().canonicalize()?;
    fs::write(
        root.join(".gitignore"),
        "/worktrees/\n/Library/\n/_Staging/\n/.gamedev-studio/\n",
    )?;
    fs::create_dir_all(root.join(".gamedev-agent"))?;
    fs::write(root.join(".gamedev-agent/GLOBAL_RULES.md"), "Fixture rules")?;
    crate::unity_meta::ensure_meta_files(&root)?;
    worktree::commit_all(&root, "Prepare disposable review project")?;
    let project_head = worktree::git(&root, &["rev-parse", "HEAD"])?;

    let mut cfg = StudioConfig::default();
    cfg.autopilot.enabled = false;
    cfg.harness.notifications = false;
    cfg.harness.max_task_retries = 0;
    cfg.unity.allow_batch = false;
    let (tx, rx) = crate::events::channel();
    let studio = Studio::open(&root, cfg.clone(), tx).await?;
    let (client, mut fake) = pair();
    studio.inject_server(client).await;

    let mut bp = crate::blueprint::tests::sample();
    bp.test_plan.clear();
    bp.tasks.remove(0);
    bp.activated_agents = vec![Role::UiDesign2d, Role::UnitySystems, Role::QaTelemetry];
    bp.assets[0].kind = AssetKind::Sprite;
    bp.tasks[0].role = Role::UiDesign2d;
    bp.tasks[0].produces_assets = vec!["hook-model".into()];
    bp.tasks[1].deps.retain(|dep| dep == "hook");
    bp.tasks[1].contract = TaskContract {
        targets: vec![DELIVERY.into()],
        required_files: vec![DELIVERY.into()],
        checks: vec!["changed-files".into()],
    };
    let graph = bp.to_dag()?;
    let idea = studio
        .db
        .create_idea("Hook", "Review dispatch fixture", "Full-Feature", None)?;
    studio.db.set_blueprint(&idea, &bp)?;
    studio.db.set_gate(&idea, GateState::Approved)?;
    studio
        .db
        .save_tasks(&idea, &graph.nodes().cloned().collect::<Vec<_>>(), None)?;
    studio
        .db
        .change_pause(&idea, Some("qa"), true, None)?
        .context("Pause QA in the fixture")?;
    studio.worktrees.ensure_integration_branch(&idea)?;
    studio.bind_plan(&idea, &bp)?;
    let plan = studio
        .execution_plan(&idea)?
        .context("Missing approved plan")?;
    let producer = graph.get("hook").context("Missing producer")?;
    assert!(studio.db.reserve_task(&idea, "hook")?);
    let checkout = studio.snapshot(&idea, producer, &bp, plan)?;
    studio
        .db
        .finish_task(&idea, "hook", TaskStatus::AwaitingReview, "Icon staged")?;

    let path = format!("_Staging/{idea}/sprites/{FIXTURE_PNG}");
    let staged = checkout.join(&path);
    fs::create_dir_all(staged.parent().unwrap())?;
    image::RgbaImage::from_pixel(4, 5, image::Rgba([25, 80, 210, 255])).save(&staged)?;
    let bytes = fs::read(&staged)?;
    let id = studio.db.insert_review_item(
        &idea,
        Some("hook-model"),
        AssetKind::Sprite,
        producer.role,
        &checkout,
        &path,
        &json!({}),
        true,
        "",
        &[],
        &review::sha256_file(&staged)?,
    )?;
    let before = worktree::git(&checkout, &["rev-parse", "HEAD"])?;
    let compared = import_plan(&studio.db.review_item(id)?.unwrap())?;
    let offer = if scenario.companion() {
        let offers = crate::phone_assets::pending(&root, &studio.db);
        assert_eq!(offers["items"].as_array().unwrap().len(), 1);
        assert_eq!(offers["items"][0]["id"], id.to_string());
        let offer = offers["items"][0]["body"]
            .as_str()
            .context("Missing Companion offer")?;
        let revision = crate::phone_assets::digest(offer);
        approve_from_companion(studio.clone(), "fixture-stale", id, "0".repeat(64)).await?;
        assert_eq!(
            studio
                .db
                .meta_get("mags-desktop-run:fixture-stale")?
                .as_deref(),
            Some("stale")
        );
        assert_eq!(
            studio.db.review_item(id)?.unwrap().status,
            ReviewStatus::Pending
        );
        assert_eq!(worktree::git(&checkout, &["rev-parse", "HEAD"])?, before);
        Some(revision)
    } else {
        None
    };
    let scheduler = if scenario == Scenario::CompanionInterrupted {
        None
    } else {
        let scheduler = tokio::spawn(studio.clone().execute(idea.clone()));
        assert!(timeout(Duration::from_millis(150), fake.recv())
            .await
            .is_err());
        Some(scheduler)
    };
    assert_eq!(
        studio.load_dag(&idea)?.get("wire").unwrap().status,
        TaskStatus::Pending
    );

    let recovered = if scenario == Scenario::DesktopLostReceipt {
        studio.db.with(|c| {
            c.execute_batch(
                "CREATE TRIGGER lose_review_ack BEFORE INSERT ON meta
             WHEN NEW.key LIKE 'review-import-v1:%'
             BEGIN SELECT RAISE(ABORT, 'fixture lost acknowledgement'); END;",
            )
        })?;
        let err = studio
            .clone()
            .accept_reviewed_output(id, compared.clone())
            .await
            .unwrap_err();
        assert!(matches!(
            err.downcast_ref::<ImportFailure>(),
            Some(ImportFailure::Inspect)
        ));
        assert_eq!(
            studio.db.review_item(id)?.unwrap().status,
            ReviewStatus::Pending
        );
        assert_ne!(worktree::git(&checkout, &["rev-parse", "HEAD"])?, before);
        assert!(timeout(Duration::from_millis(150), fake.recv())
            .await
            .is_err());
        assert_eq!(
            studio.load_dag(&idea)?.get("wire").unwrap().status,
            TaskStatus::Pending
        );
        studio
            .db
            .with(|c| c.execute_batch("DROP TRIGGER lose_review_ack"))?;
        let saved_plan = import_plan(&studio.db.review_item(id)?.unwrap())?;
        let Some(Recovery::Confirm(receipt)) = saved_plan.recovery else {
            bail!("Missing recoverable import receipt");
        };
        Some(receipt)
    } else if scenario == Scenario::CompanionInterrupted {
        // Stop at the actual durable boundary before the request handler can
        // settle the producer or wake the scheduler.
        let imported = studio
            .db
            .phone_asset_decision(
                &root,
                id,
                offer.as_deref().unwrap(),
                PHONE_TICKET,
                &ReviewDecision::Accept,
            )?
            .context("Companion approval was not recorded")?;
        assert_eq!(imported.status, ReviewStatus::Imported);
        assert_eq!(
            studio.db.meta_get(PHONE_TICKET)?.as_deref(),
            Some("started")
        );
        assert_eq!(
            studio.load_dag(&idea)?.get("hook").unwrap().status,
            TaskStatus::AwaitingReview
        );
        assert_eq!(
            studio.load_dag(&idea)?.get("wire").unwrap().status,
            TaskStatus::Pending
        );
        Some(ImportReceipt::read(&studio.db, &imported)?.context("Missing Companion receipt")?)
    } else {
        None
    };

    let (studio, rx, mut fake, scheduler) = if recovered.is_some() {
        studio.shutdown().await;
        if let Some(scheduler) = scheduler {
            timeout(Duration::from_secs(5), scheduler).await??;
        }
        drop(studio);

        let (tx, reopened_rx) = crate::events::channel();
        let reopened = Studio::open(&root, cfg, tx).await?;
        let (client, mut reopened_fake) = pair();
        reopened.inject_server(client).await;
        assert_eq!(
            reopened.db.review_item(id)?.unwrap().status,
            if scenario == Scenario::CompanionInterrupted {
                ReviewStatus::Imported
            } else {
                ReviewStatus::Pending
            }
        );
        if scenario == Scenario::CompanionInterrupted {
            assert_eq!(
                reopened.db.meta_get(PHONE_TICKET)?.as_deref(),
                Some("started")
            );
            approve_from_companion(reopened.clone(), PHONE_REQUEST, id, offer.clone().unwrap())
                .await?;
            assert_eq!(
                reopened.load_dag(&idea)?.get("hook").unwrap().status,
                TaskStatus::AwaitingReview
            );
        }
        assert_eq!(reopened.resume_incomplete()?, 1);
        if scenario == Scenario::DesktopLostReceipt {
            assert!(timeout(Duration::from_millis(150), reopened_fake.recv())
                .await
                .is_err());
        }
        (reopened, reopened_rx, reopened_fake, None)
    } else {
        (studio, rx, fake, scheduler)
    };

    let barrier = Arc::new(Barrier::new(2));
    let attempt = || {
        let studio = studio.clone();
        let barrier = barrier.clone();
        let compared = compared.clone();
        let recovered = recovered.clone();
        let offer = offer.clone();
        tokio::spawn(async move {
            barrier.wait().await;
            if let Some(revision) = offer {
                approve_from_companion(studio, PHONE_REQUEST, id, revision).await
            } else if let Some(receipt) = recovered {
                studio.restore_import_receipt(id, receipt).await
            } else {
                studio.accept_reviewed_output(id, compared).await
            }
        })
    };
    let (one, two) = tokio::join!(attempt(), attempt());
    let (one, two) = (one?, two?);
    if scenario.companion() {
        one?;
        two?;
        assert_eq!(
            studio.db.meta_get(PHONE_TICKET)?.as_deref(),
            Some("started")
        );
    } else {
        assert_ne!(
            one.is_ok(),
            two.is_ok(),
            "both decisions returned {one:?}, {two:?}"
        );
    }

    let row = studio.db.review_item(id)?.unwrap();
    let receipt = ImportReceipt::read(&studio.db, &row)?.context("Missing import receipt")?;
    assert_eq!(receipt.parent, before.trim());
    assert_eq!(
        worktree::git(&checkout, &["rev-parse", "HEAD"])?.trim(),
        receipt.commit
    );
    if let Some(original) = recovered {
        assert_eq!(receipt.commit, original.commit);
    }
    assert_eq!(fs::read(checkout.join(&receipt.destination))?, bytes);
    let thread = timeout(Duration::from_secs(10), fake.recv())
        .await
        .with_context(|| {
            format!(
                "{scenario:?} did not dispatch the dependent; tasks: {:?}",
                studio.db.tasks(&idea)
            )
        })?;
    assert_eq!(thread["method"], "thread/start");
    assert_eq!(
        studio.load_dag(&idea)?.get("hook").unwrap().status,
        TaskStatus::Done
    );
    let consumer = PathBuf::from(
        thread["params"]["cwd"]
            .as_str()
            .context("Missing worker path")?,
    );
    assert_eq!(
        consumer.file_name().unwrap(),
        WorktreeManager::task_name(&idea, Role::UnitySystems, "wire").as_str()
    );
    assert_eq!(fs::read(consumer.join(&receipt.destination))?, bytes);
    assert!(worktree::git(
        &consumer,
        &["merge-base", "--is-ancestor", &receipt.commit, "HEAD"]
    )
    .is_ok());
    fake.reply(
        &thread,
        json!({"thread":{"id":"wire-thread"},"model":"fixture"}),
    )
    .await;
    let turn = timeout(Duration::from_secs(10), fake.recv()).await?;
    assert_eq!(turn["method"], "turn/start");
    assert!(turn["params"]["input"][0]["text"]
        .as_str()
        .unwrap()
        .contains(&receipt.destination));

    // Repeat both entry points after admission, while the worker is still alive.
    assert!(studio
        .clone()
        .accept_reviewed_output(id, compared)
        .await
        .is_err());
    assert!(studio
        .clone()
        .restore_import_receipt(id, receipt.clone())
        .await
        .is_err());
    if let Some(revision) = offer {
        approve_from_companion(studio.clone(), "fixture-duplicate-device", id, revision).await?;
        assert_eq!(
            studio
                .db
                .meta_get("mags-desktop-run:fixture-duplicate-device")?
                .as_deref(),
            Some("stale")
        );
    }
    fs::write(consumer.join(DELIVERY), "class A { int verified = 1; }\n")?;
    fake.reply(
        &turn,
        json!({"turn":{"id":"wire-turn","items":[],"status":"inProgress"}}),
    )
    .await;
    fake.send(json!({"method":"item/agentMessage/delta","params":{
        "threadId":"wire-thread","turnId":"wire-turn","itemId":"result","delta":"Wired the reviewed icon."
    }})).await;
    fake.send(json!({"method":"turn/completed","params":{
        "threadId":"wire-thread","turn":{"id":"wire-turn","items":[],"status":"completed"}
    }}))
    .await;

    timeout(Duration::from_secs(15), async {
        loop {
            if let StudioEvent::Task {
                idea: owner,
                task,
                status,
            } = rx.recv().await.unwrap()
            {
                if owner == idea && task == "wire" && status.is_terminal() {
                    assert_eq!(
                        status,
                        TaskStatus::Done,
                        "{:?}",
                        studio.db.tasks(&idea).unwrap()
                    );
                    break;
                }
            }
        }
    })
    .await?;
    assert!(timeout(Duration::from_millis(150), fake.recv())
        .await
        .is_err());
    let starts: i64 = studio.db.with(|c| c.query_row(
        "SELECT COUNT(*) FROM workflow_events WHERE idea=?1 AND task='wire' AND kind='task' AND state='running'",
        [&idea], |r| r.get(0),
    ))?;
    assert_eq!(starts, 1);
    assert_eq!(
        studio.load_dag(&idea)?.get("qa").unwrap().status,
        TaskStatus::Paused
    );
    assert_eq!(worktree::git(&root, &["rev-parse", "HEAD"])?, project_head);
    assert_eq!(
        worktree::git(&checkout, &["rev-parse", "HEAD"])?.trim(),
        receipt.commit
    );
    assert_eq!(
        ImportReceipt::read(&studio.db, &studio.db.review_item(id)?.unwrap())?,
        Some(receipt.clone())
    );
    eprintln!(
        "{scenario:?} fixture approval #{id} · commit {} · dependent starts {starts}",
        receipt.commit
    );
    studio.shutdown().await;
    if let Some(scheduler) = scheduler {
        timeout(Duration::from_secs(5), scheduler).await??;
    } else {
        timeout(Duration::from_secs(5), async {
            while studio.executing.lock().contains(&idea) {
                tokio::task::yield_now().await;
            }
        })
        .await?;
    }
    Ok(())
}
