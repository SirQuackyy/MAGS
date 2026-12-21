use super::*;
use crate::blueprint::{AssetKind, TaskContract};
use crate::codex::client::fake::{pair, FakeServer};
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

struct ReviewFixture {
    _repo: tempfile::TempDir,
    root: PathBuf,
    cfg: StudioConfig,
    studio: Arc<Studio>,
    rx: crate::events::EventRx,
    fake: FakeServer,
    id: i64,
    idea: String,
    checkout: PathBuf,
    staged: PathBuf,
    bytes: Vec<u8>,
    project_head: String,
}

async fn review_fixture() -> Result<ReviewFixture> {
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
    let (client, fake) = pair();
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
        ..Default::default()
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
    Ok(ReviewFixture {
        _repo: repo,
        root,
        cfg,
        studio,
        rx,
        fake,
        id,
        idea,
        checkout,
        staged,
        bytes,
        project_head,
    })
}

async fn review_dispatch(scenario: Scenario) -> Result<()> {
    let ReviewFixture {
        _repo,
        root,
        cfg,
        studio,
        rx,
        mut fake,
        id,
        idea,
        checkout,
        bytes,
        project_head,
        ..
    } = review_fixture().await?;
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

const REVISION_NOTE: &str = "Use a wider blue outline.";
const REVISION_TICKET: &str = "mags-desktop-run:fixture-revision";

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn interrupted_companion_send_back_returns_to_review_before_worker_admission() -> Result<()> {
    interrupted_send_back(false, false).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn interrupted_companion_send_back_preserves_evidence_after_worker_admission() -> Result<()> {
    interrupted_send_back(true, false).await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reissuing_send_back_uses_the_owning_task_and_delivers_only_the_new_revision() -> Result<()>
{
    interrupted_send_back(false, true).await
}

async fn interrupted_send_back(worker_admitted: bool, reissue: bool) -> Result<()> {
    let ReviewFixture {
        _repo,
        root,
        cfg,
        studio,
        mut fake,
        id,
        idea,
        checkout,
        staged,
        bytes,
        project_head,
        ..
    } = review_fixture().await?;
    let pending = studio.db.review_item(id)?.context("Missing review")?;
    let head = worktree::git(&checkout, &["rev-parse", "HEAD"])?;
    let offer = crate::phone_assets::offer(&root, &pending)?;
    let revision = crate::phone_assets::digest(&offer);
    let decision = ReviewDecision::SendBack {
        feedback: REVISION_NOTE.into(),
    };
    let sent_back = studio
        .db
        .phone_asset_decision(&root, id, &revision, REVISION_TICKET, &decision)?
        .context("Companion revision was not recorded")?;
    assert_eq!(sent_back.status, ReviewStatus::SentBack);
    if worker_admitted {
        // The production request starts this same turn after the durable decision.
        // End its future after the server accepted the turn, before its response
        // or a new submission can reach Studio.
        let worker = tokio::spawn({
            let studio = studio.clone();
            let item = sent_back.clone();
            async move { studio.inject_revision(&item, REVISION_NOTE).await }
        });
        let thread = timeout(Duration::from_secs(10), fake.recv()).await?;
        assert_eq!(thread["method"], "thread/start");
        assert_eq!(
            thread["params"]["cwd"].as_str().map(Path::new),
            Some(checkout.as_path())
        );
        fake.reply(
            &thread,
            json!({"thread":{"id":"revise-thread"},"model":"fixture"}),
        )
        .await;
        let turn = timeout(Duration::from_secs(10), fake.recv()).await?;
        assert_eq!(turn["method"], "turn/start");
        assert!(turn["params"]["input"][0]["text"]
            .as_str()
            .unwrap()
            .contains(REVISION_NOTE));
        fake.reply(
            &turn,
            json!({"turn":{"id":"revision-turn","items":[],"status":"inProgress"}}),
        )
        .await;
        fs::write(&staged, b"partially revised bytes")?;
        worker.abort();
        assert!(worker.await.unwrap_err().is_cancelled());
    }
    studio.shutdown().await;
    drop(studio);

    let (tx, _rx) = crate::events::channel();
    let reopened = Studio::open(&root, cfg.clone(), tx).await?;
    let (client, mut fake) = pair();
    reopened.inject_server(client).await;
    let returned = reopened
        .db
        .review_item(id)?
        .context("Missing recovered review")?;
    assert_eq!(returned.status, ReviewStatus::Pending);
    assert_eq!(returned.revision, pending.revision);
    assert_eq!(returned.sha256, pending.sha256);
    let saved_feedback = returned.feedback.as_deref().unwrap();
    assert!(saved_feedback.starts_with(REVISION_NOTE));
    assert!(saved_feedback.contains("Studio restarted before a new revision was confirmed"));
    let mut permitted = cfg.autopilot;
    permitted.enabled = true;
    permitted.auto_accept_passing_assets = true;
    assert!(crate::autopilot::should_auto_accept(&pending, &permitted));
    assert!(!crate::autopilot::should_auto_accept(&returned, &permitted));
    assert_eq!(
        reopened.db.meta_get(REVISION_TICKET)?.as_deref(),
        Some("started")
    );

    // Replay the original ticket, then try a different ticket with the original
    // digest. A fresh offer requires the user to see the recovery feedback.
    for ticket in ["fixture-revision", "fixture-obsolete-revision"] {
        reopened
            .clone()
            .companion_request(
                ticket.into(),
                "asset-send-back".into(),
                REVISION_NOTE.into(),
                id.to_string(),
                revision.clone(),
            )
            .await?;
    }
    assert_eq!(
        reopened
            .db
            .meta_get("mags-desktop-run:fixture-obsolete-revision")?
            .as_deref(),
        Some("stale")
    );
    assert_eq!(reopened.resume_incomplete()?, 1);
    assert!(timeout(Duration::from_millis(300), fake.recv())
        .await
        .is_err());
    assert_eq!(
        reopened.db.review_item(id)?.unwrap().feedback,
        returned.feedback
    );
    assert_eq!(
        reopened.load_dag(&idea)?.get("hook").unwrap().status,
        TaskStatus::AwaitingReview
    );
    assert_eq!(
        reopened.load_dag(&idea)?.get("wire").unwrap().status,
        TaskStatus::Pending
    );
    assert_eq!(worktree::git(&checkout, &["rev-parse", "HEAD"])?, head);
    assert_eq!(worktree::git(&root, &["rev-parse", "HEAD"])?, project_head);
    assert!(ImportReceipt::read(&reopened.db, &returned)?.is_none());
    if worker_admitted {
        assert_eq!(fs::read(&staged)?, b"partially revised bytes");
        assert!(reopened
            .clone()
            .review_decision(id, ReviewDecision::Accept)
            .await
            .is_err());
    } else {
        assert_eq!(fs::read(&staged)?, bytes);
        let fresh = crate::phone_assets::offer(&root, &returned)?;
        assert_ne!(crate::phone_assets::digest(&fresh), revision);
    }
    eprintln!("reopened review #{id} after interrupted Send Back · worker admitted {worker_admitted} · no replay");
    if reissue {
        reissue_send_back(&reopened, &mut fake, &returned).await?;
    }
    reopened.shutdown().await;
    Ok(())
}

async fn reissue_send_back(
    studio: &Arc<Studio>,
    fake: &mut FakeServer,
    original: &crate::db::ReviewItem,
) -> Result<()> {
    let id = original.id;
    let idea = &original.idea_id;
    let checkout = &original.worktree;
    let revision =
        crate::phone_assets::digest(&crate::phone_assets::offer(&studio.paths.root, original)?);
    let compare_old = import_plan(original)?;
    let head = worktree::git(checkout, &["rev-parse", "HEAD"])?;
    let human_note = checkout.join("reviewer-uncommitted.txt");
    let feedback = "Keep the warmth and make the outline six pixels wide.";

    studio
        .clone()
        .companion_request(
            "fixture-fresh-revision".into(),
            "asset-send-back".into(),
            feedback.into(),
            id.to_string(),
            revision.clone(),
        )
        .await?;
    let thread = timeout(Duration::from_secs(10), fake.recv()).await?;
    assert_eq!(thread["method"], "thread/start");
    assert_eq!(
        thread["params"]["cwd"].as_str().map(Path::new),
        Some(checkout.as_path())
    );
    fake.reply(
        &thread,
        json!({"thread":{"id":"revision-thread"},"model":"fixture"}),
    )
    .await;
    let turn = timeout(Duration::from_secs(10), fake.recv()).await?;
    assert_eq!(turn["method"], "turn/start");
    let task: Option<String> = studio.db.with(|c| {
        c.query_row(
            "SELECT task_id FROM threads WHERE thread_id='revision-thread'",
            [],
            |row| row.get(0),
        )
    })?;
    assert_eq!(
        task.as_deref(),
        Some("hook"),
        "Revision thread must belong to its producer"
    );
    assert!(turn["params"]["input"][0]["text"]
        .as_str()
        .unwrap()
        .contains(feedback));
    fake.reply(
        &turn,
        json!({"turn":{"id":"revision-turn","items":[],"status":"inProgress"}}),
    )
    .await;

    studio
        .clone()
        .companion_request(
            "fixture-fresh-revision".into(),
            "asset-send-back".into(),
            feedback.into(),
            id.to_string(),
            revision,
        )
        .await?;
    let staged = checkout.join(&original.path);
    image::RgbaImage::from_pixel(6, 6, image::Rgba([32, 118, 224, 255])).save(&staged)?;
    let revised = fs::read(&staged)?;
    let revised_hash = review::sha256_file(&staged)?;
    assert_ne!(revised_hash, original.sha256);
    let new_id = studio.db.insert_review_item(
        idea,
        original.asset_id.as_deref(),
        original.kind,
        original.role,
        checkout,
        &original.path,
        &json!({}),
        true,
        "Verified revised outline",
        &[],
        &revised_hash,
    )?;
    let queued = studio
        .db
        .review_item(new_id)?
        .context("Missing resubmission")?;
    assert_eq!(queued.revision, original.revision + 1);
    assert_eq!(queued.status, ReviewStatus::Pending);
    assert_eq!(
        studio.db.review_item(id)?.unwrap().status,
        ReviewStatus::Superseded
    );
    assert!(studio.db.review_revision_busy(checkout)?);
    let held_offers = crate::phone_assets::pending(&studio.paths.root, &studio.db);
    assert_eq!(held_offers["items"], json!([]));
    let fresh = crate::phone_assets::offer(&studio.paths.root, &queued)?;
    let offer = crate::phone_assets::digest(&fresh);
    let plan = import_plan(&queued)?;
    let approving = studio.clone();
    let accepting = studio.clone();
    let (desktop, phone) = tokio::join!(
        tokio::spawn(async move { approving.accept_reviewed_output(new_id, plan).await }),
        tokio::spawn(async move {
            approve_from_companion(accepting, "fixture-while-revising", new_id, offer).await
        }),
    );
    assert!(
        desktop?.is_err(),
        "Desktop imported before the revision turn ended"
    );
    phone??;
    assert_eq!(
        studio
            .db
            .meta_get("mags-desktop-run:fixture-while-revising")?
            .as_deref(),
        Some("stale"),
        "Companion imported before the revision turn ended"
    );
    assert_eq!(
        studio.db.review_item(new_id)?.unwrap().status,
        ReviewStatus::Pending
    );
    assert!(ImportReceipt::read(&studio.db, &queued)?.is_none());
    assert_eq!(worktree::git(checkout, &["rev-parse", "HEAD"])?, head);
    assert!(staged.exists());
    assert!(studio
        .clone()
        .review_decision(
            new_id,
            ReviewDecision::Reject {
                reason: "Needs more work".into()
            }
        )
        .await
        .is_err());
    assert!(studio
        .clone()
        .review_decision(
            new_id,
            ReviewDecision::SendBack {
                feedback: "Try a sharper outline".into()
            }
        )
        .await
        .is_err());
    assert_eq!(
        studio.load_dag(idea)?.get("wire").unwrap().status,
        TaskStatus::Pending
    );
    assert!(timeout(Duration::from_millis(150), fake.recv())
        .await
        .is_err());
    fs::write(&human_note, "Private reviewer note, leave uncommitted.")?;
    fake.send(json!({"method":"turn/completed","params":{
        "threadId":"revision-thread","turn":{"id":"revision-turn","items":[],"status":"completed"}
    }}))
    .await;
    timeout(Duration::from_secs(10), async {
        loop {
            let completed = studio.db.with(|c| c.query_row(
                "SELECT last_turn_id='revision-turn' FROM tasks WHERE idea_id=?1 AND task_id='hook'",
                [idea], |row| row.get::<_, Option<bool>>(0),
            ))?;
            if completed == Some(true) { return Ok::<_, anyhow::Error>(()); }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }).await??;
    assert_eq!(
        fs::read_to_string(&human_note)?,
        "Private reviewer note, leave uncommitted."
    );
    assert_eq!(worktree::git(checkout, &["rev-parse", "HEAD"])?, head);
    assert!(worktree::git(checkout, &["status", "--porcelain"])?
        .contains("?? reviewer-uncommitted.txt"));
    assert!(!studio.db.review_revision_busy(checkout)?);
    assert!(timeout(Duration::from_millis(150), fake.recv())
        .await
        .is_err());

    assert!(studio
        .clone()
        .accept_reviewed_output(id, compare_old)
        .await
        .is_err());
    assert_eq!(
        studio.load_dag(idea)?.get("wire").unwrap().status,
        TaskStatus::Pending
    );
    assert!(ImportReceipt::read(&studio.db, &queued)?.is_none());
    assert!(studio
        .clone()
        .accept_reviewed_output(new_id, import_plan(&queued)?)
        .await
        .is_err());
    // Remove only the test's own untracked note after confirming approval honored it.
    fs::remove_file(human_note)?;
    // Keep the two normal settlement paths queued behind the same checkout
    // lock until SQLite records the import. Both must see one certified output.
    let settlement = studio.review_settlement_lock(checkout);
    let guard = settlement.clone().lock_owned().await;
    let approving = studio.clone();
    let plan = import_plan(&queued)?;
    let approval =
        tokio::spawn(async move { approving.accept_reviewed_output(new_id, plan).await });
    timeout(Duration::from_secs(10), async {
        loop {
            if studio
                .db
                .review_item(new_id)?
                .is_some_and(|row| row.status == ReviewStatus::Imported)
            {
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .context("Receipt did not land while settlement was held")??;
    let recovering = studio.clone();
    let workflow = idea.clone();
    let recovery = tokio::spawn(async move { recovering.recover_wait(&workflow).await });
    timeout(Duration::from_secs(10), async {
        while Arc::strong_count(&settlement) < 4 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .context("Both settlement paths must contend before the checkout is released")?;
    drop(guard);
    timeout(Duration::from_secs(15), approval).await???;
    timeout(Duration::from_secs(15), recovery).await???;
    let imported = studio
        .db
        .review_item(new_id)?
        .context("Missing revised import")?;
    let receipt = ImportReceipt::read(&studio.db, &imported)?.context("Missing revised receipt")?;
    assert_eq!(receipt.parent, head.trim());
    assert_eq!(fs::read(checkout.join(&receipt.destination))?, revised);
    let repo = git2::Repository::open(checkout)?;
    let commit = repo.find_commit(receipt.commit.parse()?)?;
    let blob = commit
        .tree()?
        .get_path(Path::new(&receipt.destination))?
        .to_object(&repo)?
        .peel_to_blob()?;
    assert_eq!(blob.content(), revised);
    let accepted_png_hex = blob
        .content()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect::<String>();
    eprintln!("Accepted PNG fixture {accepted_png_hex}");
    assert_eq!(
        studio.load_dag(idea)?.get("hook").unwrap().status,
        TaskStatus::Done,
        "{:?}",
        studio.db.tasks(idea)?
    );
    let downstream = timeout(Duration::from_secs(15), fake.recv())
        .await
        .with_context(|| {
            format!(
                "Dependent thread did not start: {:?}",
                studio.db.tasks(idea)
            )
        })?;
    assert_eq!(downstream["method"], "thread/start");
    let consumer = Path::new(
        downstream["params"]["cwd"]
            .as_str()
            .context("Missing dependent checkout")?,
    );
    assert_eq!(fs::read(consumer.join(&receipt.destination))?, revised);
    worktree::git(
        consumer,
        &["merge-base", "--is-ancestor", &receipt.commit, "HEAD"],
    )?;
    fake.reply(
        &downstream,
        json!({"thread":{"id":"resubmission-wire"},"model":"fixture"}),
    )
    .await;
    let wiring = timeout(Duration::from_secs(15), fake.recv())
        .await
        .with_context(|| format!("Dependent turn did not start: {:?}", studio.db.tasks(idea)))?;
    assert_eq!(wiring["method"], "turn/start");
    assert!(wiring["params"]["input"][0]["text"]
        .as_str()
        .unwrap()
        .contains(&receipt.destination));
    fake.reply(
        &wiring,
        json!({"turn":{"id":"wire-revised","items":[],"status":"inProgress"}}),
    )
    .await;
    fs::write(consumer.join(DELIVERY), "class A { int revised = 2; }\n")?;
    fake.send(json!({"method":"item/agentMessage/delta","params":{
        "threadId":"resubmission-wire","turnId":"wire-revised","itemId":"result","delta":"Wired the revised icon."
    }})).await;
    fake.send(json!({"method":"turn/completed","params":{
        "threadId":"resubmission-wire","turn":{"id":"wire-revised","items":[],"status":"completed"}
    }}))
    .await;
    timeout(Duration::from_secs(10), async {
        loop {
            let status = studio
                .load_dag(idea)?
                .get("wire")
                .context("Missing dependent")?
                .status;
            if status.is_terminal() {
                assert_eq!(status, TaskStatus::Done);
                return Ok::<_, anyhow::Error>(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .with_context(|| format!("Dependent turn did not finish: {:?}", studio.db.tasks(idea)))??;
    assert!(timeout(Duration::from_millis(150), fake.recv())
        .await
        .is_err());
    eprintln!(
        "Approved r{} · {} · asset {} · dependent finished",
        queued.revision, receipt.commit, revised_hash
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lost_terminal_event_holds_a_resubmission_until_reopen() -> Result<()> {
    let ReviewFixture {
        _repo,
        root,
        cfg,
        studio,
        rx,
        mut fake,
        id,
        staged,
        checkout,
        ..
    } = review_fixture().await?;
    let original = studio
        .db
        .review_item(id)?
        .context("Missing fixture review")?;
    let offer = crate::phone_assets::digest(&crate::phone_assets::offer(&root, &original)?);
    studio
        .clone()
        .companion_request(
            "fixture-lost-terminal".into(),
            "asset-send-back".into(),
            REVISION_NOTE.into(),
            id.to_string(),
            offer,
        )
        .await?;
    let thread = timeout(Duration::from_secs(10), fake.recv()).await?;
    assert_eq!(thread["method"], "thread/start");
    fake.reply(
        &thread,
        json!({"thread":{"id":"uncertain-thread"},"model":"fixture"}),
    )
    .await;
    let turn = timeout(Duration::from_secs(10), fake.recv()).await?;
    assert_eq!(turn["method"], "turn/start");
    fake.reply(
        &turn,
        json!({"turn":{"id":"uncertain-turn","items":[],"status":"inProgress"}}),
    )
    .await;
    image::RgbaImage::from_pixel(5, 6, image::Rgba([32, 118, 224, 255])).save(&staged)?;
    let data = fs::read(&staged)?;
    let hash = review::sha256_file(&staged)?;
    let revised = studio.db.insert_review_item(
        &original.idea_id,
        original.asset_id.as_deref(),
        original.kind,
        original.role,
        &checkout,
        &original.path,
        &json!({}),
        true,
        "",
        &[],
        &hash,
    )?;
    drop(fake);
    timeout(Duration::from_secs(10), async {
        loop {
            if let StudioEvent::Log { message, .. } = rx.recv().await.unwrap() {
                if message.contains("Could not confirm the revision turn") {
                    break;
                }
            }
        }
    })
    .await?;
    let queued = studio.db.review_item(revised)?.unwrap();
    assert_eq!(queued.status, ReviewStatus::Pending);
    assert!(queued.feedback.is_none());
    assert!(studio.db.review_revision_busy(&checkout)?);
    assert!(studio
        .clone()
        .accept_reviewed_output(revised, import_plan(&queued)?)
        .await
        .is_err());
    studio.shutdown().await;
    timeout(Duration::from_secs(5), async {
        while studio.executing.lock().contains(&original.idea_id) {
            tokio::task::yield_now().await;
        }
    })
    .await?;
    let old_owner = Arc::downgrade(&studio);
    drop(studio);
    timeout(Duration::from_secs(5), async {
        while old_owner.strong_count() > 0 {
            tokio::task::yield_now().await;
        }
    })
    .await?;

    let (tx, _rx) = crate::events::channel();
    let reopened = Studio::open(&root, cfg, tx).await?;
    let (client, mut fake) = pair();
    reopened.inject_server(client).await;
    let returned = reopened.db.review_item(revised)?.unwrap();
    assert_eq!(returned.status, ReviewStatus::Pending);
    assert_eq!(
        (returned.id, returned.revision, returned.sha256),
        (queued.id, queued.revision, hash)
    );
    assert!(returned
        .feedback
        .as_deref()
        .unwrap()
        .contains("Studio restarted before a new revision was confirmed"));
    assert!(!reopened.db.review_revision_busy(&checkout)?);
    assert_eq!(fs::read(&staged)?, data);
    let pending = crate::phone_assets::pending(&root, &reopened.db);
    assert_eq!(pending["items"][0]["id"], revised.to_string());
    assert_eq!(reopened.resume_incomplete()?, 1);
    assert!(timeout(Duration::from_millis(300), fake.recv())
        .await
        .is_err());
    reopened.shutdown().await;
    Ok(())
}
