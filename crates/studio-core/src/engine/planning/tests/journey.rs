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

    let mut started = 0;
    let mut reviewed = std::collections::BTreeSet::new();
    while reviewed.len() < 2 {
        let request = fake.recv().await;
        if request["method"] == "thread/start" {
            assert!(started < 2);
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
        let role = [Role::UnitySystems, Role::QaTelemetry]
            .into_iter()
            .find(|role| prompt.contains(&format!("as the {} agent", role.display_name())))
            .expect("expected a Unity Systems or QA reviewer");
        assert!(reviewed.insert(role));
        let turn = accept_turn(fake, &request).await;
        complete(fake, &turn, r#"{"findings":[]}"#).await;
    }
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
    let (dir, studio) = fixture().await;
    let root = dir.path().canonicalize().unwrap();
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
