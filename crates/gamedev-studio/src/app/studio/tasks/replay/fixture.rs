//! Synthetic records in an initially empty Git repository. No service, approval
//! action, worktree scheduler, provider run or Unity is involved in this fixture.
use super::*;
use serde_json::{json, Value};
use studio_core::{
    blueprint::{quick_edit_blueprint, BlueprintTask},
    config::{studio_config_dir, studio_data_dir, StudioConfig},
    golden::sha256_hex,
    worktree::git,
};

pub(super) struct Fixture {
    pub studio: Arc<Studio>,
    pub id: String,
    pub base: String,
    pub output: String,
    pub merged: String,
}

pub(super) fn check(root: &Path, pristine: bool) -> Result<()> {
    ensure!(
        root.canonicalize()? == root
            && root.join("Assets").symlink_metadata()?.is_dir()
            && root.join("Assets").read_dir()?.next().is_none()
    );
    for file in [".mags-disposable", ".mags-workflow-test"] {
        let m = root.join(file).symlink_metadata()?;
        ensure!(m.is_file() && m.len() == 0);
    }
    if pristine {
        ensure!(
            root.read_dir()?.count() == 3,
            "New empty workflow fixture required"
        );
    }
    for name in [
        "ProjectSettings",
        "Library/AgentBridge/heartbeat.json",
        ".mags-workspace.json",
    ] {
        ensure!(root
            .join(name)
            .symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound));
    }
    Ok(())
}

fn digest(value: impl serde::Serialize) -> Result<String> {
    Ok(sha256_hex(&serde_json::to_vec(&value)?))
}

fn task(id: &str, title: &str, role: Role, inputs: &[&str]) -> BlueprintTask {
    BlueprintTask {
        id: id.into(),
        title: title.into(),
        role,
        detail: "Offline workflow review fixture".into(),
        contract: Default::default(),
        produces_assets: vec![],
        consumes_assets: vec![],
        persona: None,
        deps: inputs.iter().map(|id| id.to_string()).collect(),
    }
}

pub(super) async fn open(home: PathBuf) -> Result<Fixture> {
    ensure!(
        home.canonicalize()? == home
            && studio_config_dir() == Some(home.join("prefs/gamedev-studio"))
            && studio_data_dir() == Some(home.join("data/gamedev-studio"))
            && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("workflow-tasks")
            && std::env::var("GIT_ALLOW_PROTOCOL").as_deref() == Ok("")
            && std::env::var("GIT_CONFIG_GLOBAL").as_deref() == Ok("/dev/null")
            && std::env::var("GIT_CONFIG_NOSYSTEM").as_deref() == Ok("1")
            && std::env::var("GIT_CEILING_DIRECTORIES").ok().as_deref() == home.to_str()
            && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
    );
    for (key, _) in std::env::vars_os() {
        let key = key.to_string_lossy();
        ensure!(
            !key.starts_with("GIT_")
                || matches!(
                    key.as_ref(),
                    "GIT_ALLOW_PROTOCOL"
                        | "GIT_CONFIG_GLOBAL"
                        | "GIT_CONFIG_NOSYSTEM"
                        | "GIT_CEILING_DIRECTORIES"
                        | "GIT_TERMINAL_PROMPT"
                        | "GIT_AUTHOR_NAME"
                        | "GIT_AUTHOR_EMAIL"
                        | "GIT_COMMITTER_NAME"
                        | "GIT_COMMITTER_EMAIL"
                )
        );
    }
    let root = home.join("Pier");
    check(&root, true)?;
    let run = |args: &[&str]| git(&root, args).map(|s| s.trim().to_owned());
    run(&["init", "-q", "--template=", "-b", "main"])?;
    let source = root.join("Task-note.txt");
    let commit = |value: &str| -> Result<String> {
        std::fs::write(&source, format!("{value}\n"))?;
        run(&["add", "--", "Task-note.txt"])?;
        run(&["commit", "-q", "-m", value])?;
        run(&["rev-parse", "HEAD"])
    };
    let base = commit("Unlit")?;
    let output = commit("Lantern lit")?;
    let tree = run(&["rev-parse", "HEAD^{tree}"])?;
    let blob = run(&["rev-parse", "HEAD:Task-note.txt"])?;
    let merged = run(&[
        "commit-tree",
        &tree,
        "-p",
        &base,
        "-p",
        &output,
        "-m",
        "Fixture task input",
    ])?;
    let mut cfg = StudioConfig::default();
    cfg.blender.host.clear();
    cfg.harness.notifications = false;
    let (tx, _rx) = studio_core::events::channel();
    let studio = Studio::open(&root, cfg, tx).await?;
    let mut bp = quick_edit_blueprint("Offline workflow inspection");
    bp.title = "Pier lighting · offline review".into();
    bp.constraints = vec!["Keep the existing lantern signal for callers.".into()];
    bp.activated_agents = vec![Role::UnitySystems, Role::QaTelemetry];
    bp.tasks = vec![
        task("base", "Lantern switch", Role::UnitySystems, &[]),
        task("light", "Connect the light", Role::UnitySystems, &["base"]),
        task("qa", "Test the pier", Role::QaTelemetry, &["base", "light"]),
    ];
    let id = studio
        .db
        .create_idea(&bp.title, "Offline review fixture", "Full-Feature", None)?;
    studio.db.set_blueprint(&id, &bp)?;
    let mut nodes = bp.to_dag()?.nodes().cloned().collect::<Vec<_>>();
    ensure!(
        nodes.len() == 3 && nodes[0].id == "base" && nodes[1].id == "light" && nodes[2].id == "qa"
    );
    nodes[0].status = TaskStatus::Done;
    if retry_check::enabled() {
        nodes[1].status = TaskStatus::Failed;
        nodes[2].status = TaskStatus::Cancelled;
    } else {
        nodes[1].status = TaskStatus::Paused;
    }
    studio.db.upsert_tasks(&id, &nodes)?;
    let set = |key: &str, value: Value| studio.db.meta_set(key, &serde_json::to_string(&value)?);
    let plan = json!({"base":base,"revision":digest(&bp)?,"fallbacks":{}});
    let input = |name: &str, snapshot: &str, pins: Value| {
        json!({
        "plan":plan,"task":name,"role":Role::UnitySystems,"predecessors":pins,
        "assets":{},"snapshot":snapshot,"scope":bp.tasks[0].contract,"outputs":[]})
    };
    let first = input("base", &base, json!({}));
    set(&format!("plan-v1:{id}"), plan.clone())?;
    set(&format!("inputs-v1:{id}:base"), first.clone())?;
    set(
        &format!("inputs-v1:{id}:light"),
        input("light", &merged, json!({"base":output})),
    )?;
    set(
        &format!("output-v1:{id}:base"),
        json!({"input":first,"commit":output,"tree":tree,
        "changes":{"Task-note.txt":blob},"assets":{},"result":digest("Ready")?,"runs":[]}),
    )?;
    run(&[
        "update-ref",
        &format!("refs/mags/outputs/{}", digest((&id, "base", &output))?),
        &output,
    ])?;
    run(&["update-ref", "refs/mags/fixture-input", &merged])?;
    for (thread, task) in [("light-thread", "light"), ("other-thread", "base")] {
        let role = if task == "light" && super::recorded_capture::enabled() {
            super::recorded_capture::role()
        } else if task == "light" && super::recorded_tool::shader_check() {
            Role::Modeling3d
        } else {
            Role::UnitySystems
        };
        studio.db.record_thread(
            thread,
            Some(&id),
            Some(task),
            role,
            &root,
            None,
        )?;
        studio.db.set_task_thread(&id, task, thread, None)?;
    }
    if super::recorded_tool::enabled() {
        use studio_core::{codex::protocol::method, timeline::Recorder};
        let (item, tool, result) = if super::recorded_tool::shader_check() {
            ("shader-check-fixture", "shader_check", json!({
                "pass": true, "lint": {"ok": true}, "compile": {"skipped": "fixture"},
                "budget": {"passes": 1, "variants": 4, "textureSamples": 2,
                    "platforms": [{"platform": "mobile", "pass": false}, {"platform": "desktop", "pass": true}]}
            }))
        } else {
            ("console-fixture", "unity_console", json!({"status": "ok", "count": 3}))
        };
        Recorder::new(studio.db.clone()).on_notification(method::ITEM_COMPLETED, &json!({
            "threadId":"light-thread", "turnId":"read-only-fixture",
            "item":{"type":"mcpToolCall", "id":item, "server":studio_core::codex::agent::STUDIO_MCP_SERVER,
                "tool":tool,"status":"completed","arguments":{},
                "result":{"structuredContent":result}}
        }));
        ensure!(studio.timeline_events("light-thread")?.len() == 1);
    }
    if super::recorded_capture::enabled() {
        super::recorded_capture::seed(&studio, &id, &home)?;
    }
    // An approval value in a disposable database only. Never call any
    // approval, scheduling, start or retry action to construct this snapshot.
    studio.db.set_gate(&id, GateState::Approved)?;
    ensure!(studio.db.tasks(&id)?.len() == 3);
    println!(
        "MAGS_FLOW_SEED {}",
        json!({"id":id,"base":base,"output":output,"snapshot":merged,
        "plan":plan["revision"],"synthetic":true})
    );
    Ok(Fixture {
        studio,
        id,
        base,
        output,
        merged,
    })
}
