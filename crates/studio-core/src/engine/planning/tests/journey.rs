//! Local workflow acceptance with scripted provider turns. The scheduler,
//! approvals, SQLite state, worktrees, verification and Git operations are real.
use super::*;
use crate::codex::client::fake::{pair, FakeServer};
use crate::events::EventRx;
use std::fs;
use tokio::time::timeout;

const REQUEST: &str = "Implement the North Pier beacon signal system.";
const CONSTRAINT: &str = "Keep the existing signal name for callers.";
const SOURCE: &str = "Design/levels/north-pier-beacon.txt";
const QA_REPORT: &str = "Docs/QA/north-pier-beacon.txt";
const SIGNAL: &str = "ExistingSignal=BeaconReady\n";

fn blueprint(revised: bool) -> FeatureBlueprint {
    let mut card = sample();
    card.title = "North Pier beacon".into();
    card.summary = if revised {
        "Retain ExistingSignal for callers."
    } else {
        "Add the beacon signal to the level contract."
    }
    .into();
    card.architecture.modules.clear();
    card.architecture.event_channels = vec!["ExistingSignal".into()];
    card.architecture.integration_points.clear();
    card.assets.clear();
    card.scope.scripts = 0;
    card.scope.models = 0;
    card.test_plan.clear();
    card.risks.clear();
    card.tasks
        .retain(|task| matches!(task.id.as_str(), "core" | "qa"));
    card.tasks[0].title = "Write the beacon level contract".into();
    card.tasks[1].title = "Check the beacon contract in its delivered revision".into();
    for (task, file) in card.tasks.iter_mut().zip([SOURCE, QA_REPORT]) {
        task.contract.targets = vec![file.into()];
        task.contract.required_files = vec![file.into()];
    }
    card.tasks[1].deps = vec!["core".into()];
    card
}

async fn start(fake: &mut FakeServer, thread: &str, expected: impl FnOnce(&Path)) {
    let request = fake.recv().await;
    assert_eq!(request["method"], "thread/start");
    expected(Path::new(request["params"]["cwd"].as_str().unwrap()));
    fake.reply(&request, json!({"thread":{"id":thread},"model":"fixture"}))
        .await;
}

async fn accept_turn(fake: &mut FakeServer, request: &Value) -> String {
    assert_eq!(request["method"], "turn/start");
    let id = request["params"]["threadId"].as_str().unwrap();
    fake.reply(
        request,
        json!({"turn":{"id":id,"items":[],"status":"inProgress"}}),
    )
    .await;
    id.into()
}

async fn complete(fake: &mut FakeServer, id: &str, text: &str) {
    fake.send(json!({"method":"item/agentMessage/delta","params":{
        "threadId":id,"turnId":id,"itemId":"reply","delta":text}}))
        .await;
    fake.send(json!({"method":"turn/completed","params":{
        "threadId":id,"turn":{"id":id,"items":[],"status":"completed"}}}))
        .await;
}

async fn plan(fake: &mut FakeServer, root: &Path, prefix: &str, revised: bool) {
    start(fake, prefix, |path| assert_eq!(path, root)).await;
    let request = fake.recv().await;
    let prompt = request["params"]["input"][0]["text"].as_str().unwrap();
    assert!(prompt.contains(REQUEST));
    assert_eq!(prompt.contains(CONSTRAINT), revised);
    let turn = accept_turn(fake, &request).await;
    complete(
        fake,
        &turn,
        &serde_json::to_string(&blueprint(revised)).unwrap(),
    )
    .await;

    review(fake, root, prefix, [Role::UnitySystems, Role::QaTelemetry]).await;
}

async fn review<const N: usize>(
    fake: &mut FakeServer,
    root: &Path,
    prefix: &str,
    roles: [Role; N],
) {
    let mut started = 0;
    let mut reviewed = std::collections::BTreeSet::new();
    while reviewed.len() < roles.len() {
        let request = fake.recv().await;
        if request["method"] == "thread/start" {
            assert!(started < roles.len());
            assert_eq!(request["params"]["cwd"], root.to_str().unwrap());
            started += 1;
            fake.reply(
                &request,
                json!({"thread":{"id":format!("{prefix}-review-{started}")},
                                        "model":"fixture"}),
            )
            .await;
            continue;
        }
        let prompt = request["params"]["input"][0]["text"].as_str().unwrap();
        assert!(prompt.contains("ADVERSARIAL CRITIQUE PASS"));
        let role = roles
            .iter()
            .copied()
            .find(|role| prompt.contains(&format!("as the {} agent", role.display_name())))
            .expect("expected an independent reviewer");
        assert!(reviewed.insert(role));
        let turn = accept_turn(fake, &request).await;
        complete(fake, &turn, r#"{"findings":[]}"#).await;
    }
}

#[tokio::test]
async fn scoped_routes_keep_their_blueprints_and_rejections_separate() {
    timeout(Duration::from_secs(20), scoped_routes())
        .await
        .expect("Scoped route fixture timed out");
}

async fn scoped_routes() {
    let (dir, studio) = fixture().await;
    let root = crate::guard::dunce_canonical(dir.path());
    crate::unity_meta::ensure_meta_files(&root).unwrap();
    worktree::commit_all(&root, "Save existing Unity metadata").unwrap();
    {
        let mut config = studio.cfg.write();
        config.autopilot.enabled = false;
        config.unity.allow_batch = false;
        config.codex.path = Some(root.join("no-provider-executable"));
    }
    let cfg = studio.cfg.read().clone();
    let (client, mut fake) = pair();
    studio.inject_server(client).await;

    let code_prompt = "Fix the NullReferenceException in SaveManager when loading slot 2";
    let code_review = async {
        start(&mut fake, "code-plan", |path| assert_eq!(path, root)).await;
        let request = fake.recv().await;
        let prompt = request["params"]["input"][0]["text"].as_str().unwrap();
        assert!(prompt.contains("classified as Code-Only"));
        assert!(prompt.contains("): unity-systems, qa-telemetry."));
        assert!(prompt.contains(code_prompt));
        let turn = accept_turn(&mut fake, &request).await;
        complete(
            &mut fake,
            &turn,
            &serde_json::to_string(&blueprint(false)).unwrap(),
        )
        .await;
        review(
            &mut fake,
            &root,
            "code",
            [Role::UnitySystems, Role::QaTelemetry],
        )
        .await;
    };
    let (id, ()) = tokio::join!(
        studio.clone().submit(code_prompt.into(), vec![], None),
        code_review
    );
    let code = id.unwrap().unwrap();

    // Prompt alone routes to Full Feature. The issue label intentionally
    // scopes it to asset work and adds Audio to the suggested roles.
    let asset_prompt = "Produce a lantern prop mesh for the inventory system";
    let asset_review = async {
        start(&mut fake, "asset-plan", |path| assert_eq!(path, root)).await;
        let request = fake.recv().await;
        let prompt = request["params"]["input"][0]["text"].as_str().unwrap();
        assert!(prompt.contains("classified as Asset-Only"));
        assert!(prompt.contains("): 3d-modeling, audio-sound."));
        assert!(prompt.contains(asset_prompt));
        let mut card = sample();
        card.tasks
            .retain(|task| matches!(task.id.as_str(), "hook" | "qa"));
        card.architecture.modules.clear();
        card.architecture.event_channels.clear();
        card.architecture.integration_points.clear();
        card.scope.scripts = 0;
        card.test_plan.clear();
        card.tasks[0].produces_assets = vec![card.assets[0].id.clone()];
        card.tasks[1].contract.targets = vec![QA_REPORT.into()];
        card.tasks[1].contract.required_files = vec![QA_REPORT.into()];
        card.tasks[1].deps = vec!["hook".into()];
        let turn = accept_turn(&mut fake, &request).await;
        complete(&mut fake, &turn, &serde_json::to_string(&card).unwrap()).await;
        review(
            &mut fake,
            &root,
            "asset",
            [Role::UnitySystems, Role::QaTelemetry, Role::Modeling3d],
        )
        .await;
    };
    let (id, ()) = tokio::join!(
        studio
            .clone()
            .submit(asset_prompt.into(), vec!["audio".into()], None),
        asset_review
    );
    let asset = id.unwrap().unwrap();

    for (id, kind, request) in [
        (&code, crate::router::TaskKind::CodeOnly, code_prompt),
        (&asset, crate::router::TaskKind::AssetOnly, asset_prompt),
    ] {
        let row = studio.db.idea(id).unwrap().unwrap();
        assert_eq!(row.kind, kind.label());
        assert_eq!(row.prompt, request);
        assert_eq!(row.gate, GateState::AwaitingApproval);
        assert!(studio.db.tasks(id).unwrap().is_empty());
    }
    studio
        .clone()
        .decide_gate(
            code.clone(),
            GateDecision::Reject {
                reason: "Handled by a separate change.".into(),
            },
        )
        .await
        .unwrap();

    studio.shutdown().await;
    drop(studio);
    let (restored, _events) = reopen(&root, cfg).await;
    let (client, mut fake) = pair();
    restored.inject_server(client).await;
    let constraint = "Deliver a mesh only. Keep inventory code unchanged.";
    let revise = async {
        let mut card = restored
            .db
            .idea(&asset)
            .unwrap()
            .unwrap()
            .blueprint
            .unwrap();
        card.summary = constraint.into();
        start(&mut fake, "asset-revision", |path| assert_eq!(path, root)).await;
        let request = fake.recv().await;
        let prompt = request["params"]["input"][0]["text"].as_str().unwrap();
        assert!(prompt.contains("classified as Asset-Only"));
        assert!(prompt.contains("): 3d-modeling, audio-sound."));
        assert!(prompt.contains(constraint));
        let turn = accept_turn(&mut fake, &request).await;
        complete(&mut fake, &turn, &serde_json::to_string(&card).unwrap()).await;
        review(
            &mut fake,
            &root,
            "asset-revised",
            [Role::UnitySystems, Role::QaTelemetry, Role::Modeling3d],
        )
        .await;
    };
    let (revision, ()) = tokio::join!(
        restored.clone().decide_gate(
            asset.clone(),
            GateDecision::EditConstraints {
                constraints: vec![constraint.into()]
            },
        ),
        revise
    );
    revision.unwrap();
    let code = restored.db.idea(&code).unwrap().unwrap();
    let asset = restored.db.idea(&asset).unwrap().unwrap();
    assert_eq!(code.gate, GateState::Rejected);
    assert_eq!(asset.gate, GateState::AwaitingApproval);
    assert_eq!(asset.blueprint.as_ref().unwrap().constraints, [constraint]);
    assert_eq!(restored.db.ideas().unwrap().len(), 2);
    assert!(restored.db.tasks(&code.id).unwrap().is_empty());
    assert!(restored.db.tasks(&asset.id).unwrap().is_empty());
    assert!(restored.worktrees.list().unwrap().is_empty());

    // Follow the revised route through the actual scheduler. The fake provider
    // seeds a staged submission at the same durable boundary as the role tool.
    restored
        .clone()
        .decide_gate(asset.id.clone(), GateDecision::Approve)
        .await
        .unwrap();
    let mut model_checkout = None;
    start(&mut fake, "asset-delivery", |path| {
        assert!(path.starts_with(root.join("worktrees")));
        model_checkout = Some(path.to_path_buf());
    })
    .await;
    let model_checkout = model_checkout.unwrap();
    let request = fake.recv().await;
    let turn = accept_turn(&mut fake, &request).await;
    let staged = format!("_Staging/{}/models/hook.obj", asset.id);
    const MESHDATA: &str = "o Hook\nv 0 0 0\nv 1 0 0\nv 0 1 0\nf 1 2 3\n";
    put(&model_checkout, &staged, MESHDATA);
    let submitted = restored
        .db
        .insert_review_item(
            &asset.id,
            Some("hook-model"),
            crate::blueprint::AssetKind::Model,
            Role::Modeling3d,
            &model_checkout,
            &staged,
            &json!({}),
            true,
            "",
            &[],
            &crate::review::sha256_file(&model_checkout.join(&staged)).unwrap(),
        )
        .unwrap();
    complete(&mut fake, &turn, "STATUS: DONE").await;
    while restored
        .load_dag(&asset.id)
        .unwrap()
        .get("hook")
        .unwrap()
        .status
        == TaskStatus::Running
    {
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    let graph = restored.load_dag(&asset.id).unwrap();
    assert_eq!(
        graph.get("hook").unwrap().status,
        TaskStatus::AwaitingReview
    );
    assert_eq!(graph.get("qa").unwrap().status, TaskStatus::Pending);
    assert!(timeout(Duration::from_millis(150), fake.recv())
        .await
        .is_err());

    let item = restored.db.review_item(submitted).unwrap().unwrap();
    let compared = crate::review::import_plan(&item).unwrap();
    restored
        .clone()
        .accept_reviewed_output(submitted, compared.clone())
        .await
        .unwrap();
    assert!(restored
        .clone()
        .accept_reviewed_output(submitted, compared)
        .await
        .is_err());
    let imported = restored.db.review_item(submitted).unwrap().unwrap();
    let imported_path = imported.destination.unwrap();
    assert!(!root.join(&imported_path).exists());

    let mut qa_checkout = None;
    start(&mut fake, "asset-qa", |path| {
        assert!(path.starts_with(root.join("worktrees")));
        assert_ne!(path, model_checkout);
        assert_eq!(
            fs::read_to_string(path.join(&imported_path)).unwrap(),
            MESHDATA
        );
        qa_checkout = Some(path.to_path_buf());
    })
    .await;
    let request = fake.recv().await;
    let turn = accept_turn(&mut fake, &request).await;
    put(
        &qa_checkout.unwrap(),
        QA_REPORT,
        "The imported mesh matches the accepted bytes.\n",
    );
    complete(&mut fake, &turn, "STATUS: DONE").await;

    wait_for_candidate(&restored, &asset.id).await;
    let checked = restored.checked_merge_target(&asset.id).unwrap();
    let tasks = restored.db.tasks(&asset.id).unwrap();
    assert_eq!(tasks.len(), 2);
    for (node, thread, _) in tasks {
        let expected = match node.role {
            Role::Modeling3d => "asset-delivery",
            Role::QaTelemetry => "asset-qa",
            other => panic!("unexpected Asset-Only role: {other}"),
        };
        assert_eq!(thread.as_deref(), Some(expected));
        assert_eq!(node.status, TaskStatus::Done);
        assert_eq!(node.attempts, 0);
    }
    restored.merge_reviewed_target(&asset.id, &checked).unwrap();
    let merged = restored.main_merge_commit(&asset.id).unwrap();
    let parents = worktree::git(&root, &["show", "-s", "--format=%P", &merged]).unwrap();
    assert_eq!(parents.trim(), format!("{} {}", checked.base, checked.head));
    assert_eq!(
        fs::read_to_string(root.join(&imported_path)).unwrap(),
        MESHDATA
    );
    assert!(root.join(QA_REPORT).is_file());
    restored.shutdown().await;
}

#[tokio::test]
async fn code_only_delivers_the_reviewed_commit_without_an_asset_lane() {
    timeout(Duration::from_secs(25), async {
        const PROMPT: &str = "Fix the NullReferenceException in SaveManager when loading slot 2";
        const CODE: &str = "Assets/_Project/Scripts/SaveManager.cs";
        const FIX: &str = "public static class SaveManager { public static string SlotName(string value) => value ?? \"Slot 2\"; }\n";

        let (dir, studio) = fixture().await;
        let root = crate::guard::dunce_canonical(dir.path());
        crate::unity_meta::ensure_meta_files(&root).unwrap();
        worktree::commit_all(&root, "Save existing Unity metadata").unwrap();
        {
            let mut cfg = studio.cfg.write();
            cfg.autopilot.enabled = false;
            cfg.unity.allow_batch = false;
            cfg.codex.path = Some(root.join("no-provider-executable"));
        }
        let (client, mut fake) = pair();
        studio.inject_server(client).await;

        let mut card = blueprint(false);
        card.title = "Save Manager slot fallback".into();
        card.summary = "Handle a missing save slot name.".into();
        card.activated_agents = vec![Role::UnitySystems, Role::QaTelemetry];
        card.architecture.event_channels.clear();
        card.scope.scripts = 1;
        card.tasks[0].title = "Handle a missing save slot name".into();
        card.tasks[0].contract.targets = vec![CODE.into()];
        card.tasks[0].contract.required_files = vec![CODE.into()];
        card.tasks[1].title = "Verify the slot fallback in the delivered code".into();

        let (submitted, ()) = tokio::join!(studio.clone().submit(PROMPT.into(), vec![], None), async {
            start(&mut fake, "code-plan", |path| assert_eq!(path, root)).await;
            let request = fake.recv().await;
            assert!(request["params"]["input"][0]["text"]
                .as_str().unwrap().contains("classified as Code-Only"));
            let turn = accept_turn(&mut fake, &request).await;
            complete(&mut fake, &turn, &serde_json::to_string(&card).unwrap()).await;
            review(&mut fake, &root, "code-only", [Role::UnitySystems, Role::QaTelemetry]).await;
        });
        let id = submitted.unwrap().unwrap();
        assert_eq!(studio.db.idea(&id).unwrap().unwrap().gate, GateState::AwaitingApproval);
        assert!(studio.db.tasks(&id).unwrap().is_empty());
        studio.clone().decide_gate(id.clone(), GateDecision::Approve).await.unwrap();

        let mut systems = None;
        start(&mut fake, "code-worker", |path| {
            assert!(path.starts_with(root.join("worktrees")));
            assert!(!path.join(CODE).exists());
            systems = Some(path.to_path_buf());
        }).await;
        let request = fake.recv().await;
        let turn = accept_turn(&mut fake, &request).await;
        let systems = systems.unwrap();
        put(&systems, CODE, FIX);
        complete(&mut fake, &turn, "STATUS: DONE").await;

        let mut qa = None;
        start(&mut fake, "code-qa", |path| {
            assert!(path.starts_with(root.join("worktrees")));
            assert_ne!(path, systems);
            assert_eq!(fs::read_to_string(path.join(CODE)).unwrap(), FIX);
            assert!(!root.join(CODE).exists());
            qa = Some(path.to_path_buf());
        }).await;
        let request = fake.recv().await;
        let turn = accept_turn(&mut fake, &request).await;
        put(&qa.unwrap(), QA_REPORT, "The delivered source contains the missing-name fallback.\n");
        complete(&mut fake, &turn, "STATUS: DONE").await;

        wait_for_candidate(&studio, &id).await;
        let tasks = studio.db.tasks(&id).unwrap();
        assert_eq!(tasks.len(), 2);
        for (node, thread, _) in tasks {
            let expected = match node.role {
                Role::UnitySystems => "code-worker",
                Role::QaTelemetry => "code-qa",
                other => panic!("unexpected Code-Only role: {other}"),
            };
            assert_eq!(thread.as_deref(), Some(expected));
            assert_eq!(node.status, TaskStatus::Done);
            assert_eq!(node.attempts, 0);
        }
        let checked = studio.checked_merge_target(&id).unwrap();
        assert!(studio.db.review_items(None).unwrap().is_empty());
        studio.merge_reviewed_target(&id, &checked).unwrap();
        let merged = studio.main_merge_commit(&id).unwrap();
        let verified_parents = worktree::git(&root, &["show", "-s", "--format=%P", &merged]).unwrap();
        assert_eq!(verified_parents.trim(), format!("{} {}", checked.base, checked.head));
        assert_eq!(fs::read_to_string(root.join(CODE)).unwrap(), FIX);
        assert!(root.join(QA_REPORT).is_file());
        studio.shutdown().await;
    }).await.expect("Code-Only delivery fixture timed out");
}

fn put(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

async fn wait_for_candidate(studio: &Studio, id: &str) {
    while studio.executing.lock().contains(id) {
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test]
async fn ideation_saves_only_completed_turns_in_the_active_project() {
    timeout(Duration::from_secs(15), ideation_journey())
        .await
        .expect("Ideation fixture timed out");
}

async fn ideation_journey() {
    let (dir, studio) = fixture().await;
    let root = crate::guard::dunce_canonical(dir.path());
    let cfg = studio.cfg.read().clone();
    let (client, mut fake) = pair();
    studio.inject_server(client).await;

    let answer = "## Pier signals\nRe-use the existing beacon.";
    let json = |reply: &str| json!({
        "reply": reply,
        "pitches": [{
            "title": "Pier signal",
            "pitch": "Add a route along the pier.",
            "buildsOn": ["Existing beacon"],
            "scope": {"scripts": 1, "models": 0, "animations": 0, "uiScreens": 0, "sfx": 0}
        }]
    });
    let prompt = "Brainstorm ideas for the pier.";
    let (first, ()) = tokio::join!(studio.clone().submit(prompt.into(), vec![], None), async {
        start(&mut fake, "ideation-thread", |path| assert_eq!(path, root)).await;
        ideation_turn(&mut fake, "accepted", "completed", &json(answer)).await;
    });
    assert_eq!(first.unwrap(), None);
    let pitches = studio.db.pitches().unwrap();
    assert_eq!(pitches.len(), 1);
    assert!(pitches[0].body.contains("Existing beacon"));
    assert_eq!(pitches[0].cost["scripts"], 1);

    let (failed, ()) = tokio::join!(studio.clone().submit(prompt.into(), vec![], None), async {
        ideation_turn(&mut fake, "partial", "failed", &json("Unfinished draft")).await;
    });
    assert!(failed.unwrap_err().to_string().contains("ideation turn Failed"));
    assert!(studio.db.ideas().unwrap().is_empty());

    studio.shutdown().await;
    drop(studio);
    let (restored, _events) = reopen(&root, cfg).await;
    assert_eq!(restored.db.latest_ideation_reply().unwrap().as_deref(), Some(answer));
    assert_eq!(restored.db.pitches().unwrap().len(), 1);
    assert!(!root.join("worktrees").exists() || fs::read_dir(root.join("worktrees")).unwrap().next().is_none());

    let (_other_dir, other) = fixture().await;
    assert_eq!(other.db.latest_ideation_reply().unwrap(), None);
    assert!(other.db.pitches().unwrap().is_empty());
    other.shutdown().await;
    restored.shutdown().await;
}

#[tokio::test]
async fn ideation_finishes_after_switch_without_loading_into_the_new_project() {
    use crate::workspace::{BackgroundPolicy, Engines};

    timeout(Duration::from_secs(15), async {
        let (engines, _, events) = Engines::for_desktop();
        let [pier, foundry] = [init_repo(), init_repo()];
        let [pier_root, foundry_root] =
            [&pier, &foundry].map(|dir| crate::guard::dunce_canonical(dir.path()));
        let open = |root: PathBuf| {
            move |tx| async move {
                let mut cfg = StudioConfig::default();
                cfg.blender.host.clear();
                cfg.harness.notifications = false;
                let studio = Studio::open(&root, cfg, tx).await?;
                for job in studio.background.lock().drain(..) {
                    job.abort();
                }
                Ok(studio)
            }
        };
        let (source, _) = engines
            .activate(
                &pier_root,
                BackgroundPolicy::KeepRunning,
                1,
                open(pier_root.clone()),
            )
            .await
            .unwrap();
        let (client, mut fake) = pair();
        source.inject_server(client).await;

        let reply = "Use the existing beacon at the pier.";
        let data = json!({
            "reply": reply,
            "pitches": [{
                "title": "Pier signal",
                "pitch": "Guide the player to the existing beacon.",
                "buildsOn": ["Existing beacon"],
                "scope": {"scripts": 0, "models": 0, "animations": 0, "uiScreens": 0, "sfx": 0}
            }]
        });
        let (submitted, destination) = tokio::join!(
            source
                .clone()
                .submit("Brainstorm ideas for the pier.".into(), vec![], None),
            async {
                start(&mut fake, "pier-ideation", |path| {
                    assert_eq!(path, pier_root)
                })
                .await;
                let request = fake.recv().await;
                let turn = accept_turn(&mut fake, &request).await;
                assert_eq!(source.db.latest_ideation_reply().unwrap(), None);
                let (destination, switched) = engines
                    .activate(
                        &foundry_root,
                        BackgroundPolicy::KeepRunning,
                        1,
                        open(foundry_root.clone()),
                    )
                    .await
                    .unwrap();
                assert!(switched.closed.is_empty() && switched.paused.is_empty());
                assert_eq!(
                    engines.active_root().as_deref(),
                    Some(foundry_root.as_path())
                );
                complete(&mut fake, &turn, &data.to_string()).await;
                destination
            }
        );
        assert_eq!(submitted.unwrap(), None);

        // This warning travels behind the completed reply in Pier's event channel.
        // Wait for it before asserting that neither inbox got the original reply.
        source.emit(StudioEvent::log(
            Level::Warn,
            "fixture",
            "Pier turn finished",
        ));
        loop {
            let batch = events.next_batch().await.unwrap();
            assert!(batch.iter().all(|event| !matches!(event, StudioEvent::IdeationReply { .. })));
            if batch.iter().any(|event| {
                matches!(event, StudioEvent::Log { source, message, .. }
                    if source.ends_with("/fixture") && message == "Pier turn finished")
            }) {
                break;
            }
        }
        assert!(engines.desktop_events(&source).is_empty());
        assert!(
            engines
                .desktop_events(&destination)
                .iter()
                .all(|event| { !matches!(event, StudioEvent::IdeationReply { .. }) })
        );
        assert_eq!(destination.db.latest_ideation_reply().unwrap(), None);
        assert!(destination.db.pitches().unwrap().is_empty());
        assert!(destination.db.ideas().unwrap().is_empty());

        let (restored, switched) = engines
            .activate(
                &pier_root,
                BackgroundPolicy::KeepRunning,
                1,
                open(pier_root.clone()),
            )
            .await
            .unwrap();
        assert!(switched.reused && Arc::ptr_eq(&source, &restored));
        assert_eq!(
            restored.db.latest_ideation_reply().unwrap().as_deref(),
            Some(reply)
        );
        assert_eq!(restored.db.pitches().unwrap().len(), 1);
        assert!(restored.db.ideas().unwrap().is_empty());
        assert!(
            engines
                .desktop_events(&restored)
                .iter()
                .all(|event| { !matches!(event, StudioEvent::IdeationReply { .. }) })
        );
        engines.shutdown_all().await;
    })
    .await
    .expect("Ideation switch never reached the background event barrier");
}

async fn ideation_turn(fake: &mut FakeServer, turn: &str, status: &str, data: &Value) {
    let request = fake.recv().await;
    assert_eq!(request["method"], "turn/start");
    let thread = request["params"]["threadId"].as_str().unwrap();
    assert_eq!(thread, "ideation-thread");
    assert!(request["params"]["input"][0]["text"].as_str().unwrap().contains("game_context_snapshot"));
    fake.reply(&request, json!({"turn":{"id":turn,"items":[],"status":"inProgress"}})).await;
    fake.send(json!({"method":"item/agentMessage/delta","params":{
        "threadId":thread,"turnId":turn,"itemId":"reply","delta":data.to_string()}})).await;
    fake.send(json!({"method":"turn/completed","params":{
        "threadId":thread,"turn":{"id":turn,"items":[],"status":status}}})).await;
}

async fn reopen(root: &Path, cfg: StudioConfig) -> (Arc<Studio>, EventRx) {
    let (tx, rx) = crate::events::channel();
    let owner = Studio::open(root, cfg, tx).await.unwrap();
    for job in owner.background.lock().drain(..) {
        job.abort();
    }
    (owner, rx)
}

#[tokio::test]
async fn north_pier_request_revision_qa_merge_and_recovery() {
    timeout(Duration::from_secs(35), exercise())
        .await
        .expect("North Pier workflow timed out");
}

async fn exercise() {
    let (dir, studio, events) = fixture_with_events().await;
    let root = crate::guard::dunce_canonical(dir.path());
    // A saved Unity checkout already has metadata for existing assets. Seed the
    // fixture's metadata before approval to keep it out of role deliveries.
    crate::unity_meta::ensure_meta_files(&root).unwrap();
    worktree::commit_all(&root, "Save metadata for existing project files")
        .unwrap()
        .unwrap();
    {
        let mut config = studio.cfg.write();
        config.autopilot.enabled = false;
        config.codex.path = Some(root.join("no-provider-executable"));
    }
    let cfg = studio.cfg.read().clone();
    let (client, mut fake) = pair();
    studio.inject_server(client).await;

    let submission = studio.clone().submit(REQUEST.into(), vec![], None);
    let (id, ()) = tokio::join!(submission, plan(&mut fake, &root, "draft", false));
    let id = id.unwrap().unwrap();
    let initial = studio.db.idea(&id).unwrap().unwrap();
    assert_eq!(initial.gate, GateState::AwaitingApproval);
    assert!(studio.db.tasks(&id).unwrap().is_empty());
    let stale_digest = digest(initial.blueprint.as_ref().unwrap()).unwrap();

    let revision = studio.clone().decide_gate(
        id.clone(),
        GateDecision::EditConstraints {
            constraints: vec![CONSTRAINT.into()],
        },
    );
    let (result, ()) = tokio::join!(revision, plan(&mut fake, &root, "revision", true));
    result.unwrap();
    let revised = studio.db.idea(&id).unwrap().unwrap().blueprint.unwrap();
    assert_eq!(revised.constraints, [CONSTRAINT]);
    assert_ne!(digest(&revised).unwrap(), stale_digest);
    assert!(studio
        .clone()
        .decide_gate_checked(
            id.clone(),
            GateDecision::Approve,
            Some(("stale-north-pier", &stale_digest))
        )
        .await
        .is_err());
    assert!(studio.db.tasks(&id).unwrap().is_empty());
    studio
        .clone()
        .decide_gate(id.clone(), GateDecision::Approve)
        .await
        .unwrap();
    assert!(studio
        .clone()
        .decide_gate(id.clone(), GateDecision::Approve)
        .await
        .is_err());

    let mut systems = None;
    start(&mut fake, "systems", |path| {
        assert!(path.starts_with(root.join("worktrees")));
        assert!(!path.join(SOURCE).exists());
        systems = Some(path.to_path_buf());
    })
    .await;
    let request = fake.recv().await;
    assert!(request["params"]["input"][0]["text"]
        .as_str()
        .unwrap()
        .contains(&format!("## Approved human constraints\n- {CONSTRAINT}")));
    let turn = accept_turn(&mut fake, &request).await;
    let systems = systems.unwrap();
    put(&systems, SOURCE, SIGNAL);
    assert!(!root.join(SOURCE).exists());
    complete(
        &mut fake,
        &turn,
        "STATUS: DONE\nNOTES: Wrote the level contract.",
    )
    .await;

    let mut qa = None;
    start(&mut fake, "qa", |path| {
        assert!(path.starts_with(root.join("worktrees")));
        assert_ne!(path, systems, "QA must use its own delivery checkout");
        assert_eq!(fs::read_to_string(path.join(SOURCE)).unwrap(), SIGNAL);
        qa = Some(path.to_path_buf());
    })
    .await;
    let request = fake.recv().await;
    let prompt = request["params"]["input"][0]["text"].as_str().unwrap();
    assert!(
        prompt.starts_with("TASK: Check the beacon contract")
            && prompt.contains(&format!("## Approved human constraints\n- {CONSTRAINT}")),
        "unexpected QA prompt: {}",
        prompt.lines().next().unwrap_or_default()
    );
    let turn = accept_turn(&mut fake, &request).await;
    put(
        &qa.unwrap(),
        QA_REPORT,
        "ExistingSignal maps to BeaconReady.\n",
    );
    complete(
        &mut fake,
        &turn,
        "STATUS: DONE\nNOTES: Checked the delivered contract.",
    )
    .await;
    wait_for_candidate(&studio, &id).await;
    timeout(Duration::from_secs(5), async {
        loop {
            if matches!(events.recv().await.unwrap(), StudioEvent::Toast { title, .. } if title == "Feature ready") {
                break;
            }
        }
    })
    .await
    .expect("initial completion announces the candidate");
    let tasks = studio.db.tasks(&id).unwrap();
    assert_eq!(tasks.len(), 2);
    for (node, thread, summary) in tasks {
        assert_eq!(node.status, TaskStatus::Done, "{}: {summary:?}", node.id);
        let expected_thread = match node.id.as_str() {
            "core" => "systems",
            "qa" => "qa",
            other => panic!("unexpected task: {other}"),
        };
        assert_eq!(thread.as_deref(), Some(expected_thread));
        assert_eq!(node.attempts, 0, "{} was retried", node.id);
    }
    let git = |args: &[&str]| worktree::git(&root, args).unwrap().trim().to_owned();
    let reviewed = studio.checked_merge_target(&id).unwrap_or_else(|err| {
        panic!(
            "{err:#}; {:?}",
            studio.db.meta_get(&format!("merge-blocked:{id}"))
        )
    });
    assert!(git(&["remote"]).is_empty());
    assert_eq!(reviewed.base, git(&["rev-parse", "HEAD"]));

    put(&root, "local-save.txt", "Unrelated local work.\n");
    let saved = worktree::commit_all(&root, "Unrelated local save")
        .unwrap()
        .unwrap();
    assert!(studio.merge_reviewed_target(&id, &reviewed).is_err());
    assert_eq!(git(&["rev-parse", "HEAD"]), saved);
    studio.clone().check_finished_merge(&id).await.unwrap();
    let recheck_events: Vec<_> = std::iter::from_fn(|| events.try_recv().ok()).collect();
    assert!(recheck_events.iter().any(|event| matches!(
        event, StudioEvent::MergeQueue { idea, ok: true, .. } if idea == &id
    )));
    assert!(recheck_events.iter().any(|event| matches!(
        event, StudioEvent::DiffReady { idea, .. } if idea == &id
    )));
    assert!(!recheck_events.iter().any(|event| matches!(
        event, StudioEvent::Toast { title, .. } if title == "Feature ready"
    )));
    let checked = studio.checked_merge_target(&id).unwrap();
    assert_eq!(checked.base, saved);
    assert_ne!(checked.head, reviewed.head);
    studio.merge_reviewed_target(&id, &checked).unwrap();
    let merge = studio.main_merge_commit(&id).unwrap();
    assert_eq!(
        git(&["show", "-s", "--format=%P", &merge]),
        format!("{saved} {}", checked.head)
    );
    assert_eq!(
        git(&["rev-parse", "HEAD^{tree}"]),
        git(&["show", "-s", "--format=%T", &checked.head])
    );
    assert_eq!(fs::read_to_string(root.join(SOURCE)).unwrap(), SIGNAL);
    assert!(root.join(QA_REPORT).is_file());

    studio.undo_merge(&id).unwrap();
    assert!(studio.undo_merge(&id).is_err());
    let revert = git(&["rev-parse", "HEAD"]);
    assert_eq!(git(&["rev-parse", "HEAD^"]), merge);
    assert_eq!(
        git(&["rev-parse", "HEAD^{tree}"]),
        git(&["show", "-s", "--format=%T", &saved])
    );
    assert!(git(&["status", "--porcelain"]).is_empty());
    drop(studio);

    let (recovered, _events) = reopen(&root, cfg).await;
    assert_eq!(
        recovered
            .db
            .meta_get(&format!("main-merge-undone:{id}"))
            .unwrap()
            .unwrap(),
        revert
    );
    assert!(recovered.main_merge_commit(&id).is_none());
    assert!(recovered.checked_merge_target(&id).is_err());
    assert!(!root.join(SOURCE).exists());
    assert!(root.join("local-save.txt").is_file());
    println!(
        "MAGS_NORTH_PIER_FIXTURE {}",
        json!({
            "base": reviewed.base, "staleCandidate": reviewed.head, "saved": saved,
            "checkedCandidate": checked.head, "merge": merge, "revert": revert,
            "scope": "scripted app-server, real Studio scheduler and isolated Git"
        })
    );
}
