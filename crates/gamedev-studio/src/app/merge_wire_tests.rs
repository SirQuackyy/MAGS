//! Real Git, Studio DB, merge queue and paired-desktop JSON lines. No live
//! projects, account, plugins, Unity, models, providers or network are needed.
use super::merge_wire::{encode, Reviews};
use anyhow::{ensure, Context, Result};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, path::Path, process::Command, sync::Arc, time::Duration};
use studio_core::{
    blueprint::{quick_edit_blueprint, GateState},
    config::StudioConfig,
    dag::TaskStatus,
    engine::Studio,
    worktree::{commit_all, git},
    Role,
};

const IMAGE: &str = "Assets/_Project/Scripts/Icon.PNG";
const SCRIPT: &str = "Assets/_Project/Scripts/A.cs";
const PRIVATE: &str = "wire-private-summary-marker";
const NONCE: &str = "00000000-0000-4000-8000-000000000080";

// Studio::open reads machine-local configuration and starts its normal
// maintenance pollers. Keep all of that in a child with a private HOME.
#[test]
fn desktop_merge_wire() -> Result<()> {
    const OUTPUT: &str = "MAGS_TEST_MERGE_WIRE";
    const CHILD: &str = "MAGS_TEST_MERGE_CHILD";
    if std::env::var_os(CHILD).is_some() {
        let root = tempfile::tempdir()?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let mut lines = vec![];
        for case in ["binary", "stale", "qa"] {
            let response = runtime
                .block_on(scenario(root.path(), case))
                .with_context(|| format!("desktop merge scenario {case}"))?;
            lines.extend(encode(&response)?);
        }
        std::io::Write::write_all(&mut fs::File::create_new("verified.jsonl")?, &lines)?;
        return Ok(());
    }
    let sandbox = tempfile::tempdir()?;
    let dir = sandbox.path();
    let mut child = Command::new(std::env::current_exe()?);
    child.env_clear().current_dir(dir);
    for name in [
        "PATH",
        "SYSTEMROOT",
        "WINDIR",
        "PATHEXT",
        "SystemDrive",
        "COMSPEC",
    ] {
        if let Some(v) = std::env::var_os(name) {
            child.env(name, v);
        }
    }
    for key in [
        "HOME",
        "USERPROFILE",
        "XDG_CONFIG_HOME",
        "XDG_DATA_HOME",
        "APPDATA",
        "LOCALAPPDATA",
        "MAGS_CONFIG_DIR",
        "TMPDIR",
        "TMP",
        "TEMP",
    ] {
        child.env(key, dir);
    }
    let result = child
        .env(CHILD, "1")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join("isolated.gitconfig"))
        .env("GIT_TERMINAL_PROMPT", "0")
        .args([
            "--exact",
            "app::settings::merge_wire_tests::desktop_merge_wire",
            "--nocapture",
        ])
        .output()?;
    ensure!(
        result.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&result.stdout),
        String::from_utf8_lossy(&result.stderr)
    );
    let lines = fs::read_to_string(dir.join("verified.jsonl"))?;
    ensure!(lines.lines().count() == 3);
    if let Some(path) = std::env::var_os(OUTPUT) {
        std::io::Write::write_all(&mut fs::File::create_new(path)?, lines.as_bytes())?;
    }
    Ok(())
}

async fn setup(root: &Path, case: &str) -> Result<(Arc<Studio>, String)> {
    fs::create_dir_all(root.join("Assets/_Project/Scripts"))?;
    git(root, &["init", "-q", "-b", "main"])?;
    git(root, &["config", "core.autocrlf", "false"])?;
    fs::write(
        root.join(".gitignore"),
        "/worktrees/\n/.gamedev-studio/\n/Library/\n/_Staging/\n",
    )?;
    fs::write(root.join(SCRIPT), "class A {}\n")?;
    commit_all(root, "base")?;
    let mut config = StudioConfig::default();
    config.unity.allow_batch = false;
    config.autopilot.enabled = false;
    config.autopilot.auto_merge_to_main = false;
    config.autopilot.auto_resolve_conflicts = false;
    let (tx, _) = studio_core::events::channel();
    let s = Studio::open(root, config, tx).await?;
    let id = s.db.create_idea(case, PRIVATE, "Full-Feature", None)?;
    let role = if case == "binary" {
        Role::UnitySystems
    } else {
        Role::QaTelemetry
    };
    s.db.set_gate(&id, GateState::Approved)?;
    // Seed an existing completed task, never a runnable or queued task.
    s.db.with(|conn| conn.execute(
        "INSERT INTO tasks(idea_id,task_id,role,title,detail,deps,consumes,status,attempts,updated_ms)
         VALUES(?1,'review',?2,'Review','','[]','[]','done',2,1)",
        [id.as_str(), role.dir()]))?;
    s.db.set_task_summary(&id, "review", "Result: PASS. All tests passed.")?;
    let role_tree = s.worktrees.ensure(role, &id)?;
    if case == "binary" {
        let task = s.worktrees.ensure_task(role, &id, "review")?;
        s.db.meta_set(&format!("task-tree:{id}:review"), &task.name)?;
        fs::write(role_tree.path.join(IMAGE), b"\0local-binary-marker")?;
        fs::write(task.path.join(IMAGE), b"\0incoming-binary-marker")?;
        commit_all(&role_tree.path, "local icon")?;
        commit_all(&task.path, "completed icon")?;
    } else {
        if case == "qa" {
            let mut bp = quick_edit_blueprint("Collect ten pears");
            bp.tasks[0].id = "review".into();
            bp.tasks[0].role = role;
            bp.tasks[0].contract.checks = vec!["independent-peers".into()];
            bp.tasks[0].contract.required_files = vec!["Tests/Peer.txt".into()];
            bp.activated_agents = vec![role];
            s.db.set_blueprint(&id, &bp)?;
        }
        let wt = s.worktrees.ensure_integration(&id)?;
        fs::write(
            wt.path.join(SCRIPT),
            "class A { public const int Goal = 10; }\n",
        )?;
        commit_all(&wt.path, "ten pears")?;
    }
    Ok((s, id))
}

async fn frame(wire: &mut Reviews, s: &Arc<Studio>, previous: &Value) -> Result<Value> {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            let mut reply = json!({"nonce":NONCE, "tool":null, "projectReports":previous});
            wire.collect(s, &mut reply).await;
            if reply["mergeProject"].is_object() {
                let data = encode(&reply)?;
                ensure!(
                    data.last() == Some(&b'\n')
                        && data.iter().filter(|b| **b == b'\n').count() == 1
                );
                let text = std::str::from_utf8(&data)?;
                for private in [
                    PRIVATE,
                    "local-binary-marker",
                    "incoming-binary-marker",
                    s.paths.root.to_str().unwrap(),
                ] {
                    ensure!(
                        !text.contains(private),
                        "private material in review response"
                    );
                }
                let decoded: Value = serde_json::from_slice(&data)?;
                ensure!(decoded["projectReports"]["project"] == decoded["mergeProject"]);
                return Ok(decoded);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?
}

async fn scenario(parent: &Path, case: &str) -> Result<Value> {
    let root = parent.join(case);
    let (s, id) = setup(&root, case).await?;
    let mut wire = Reviews::default();
    let mut initial = s.companion_reports();
    let result = s.clone().check_finished_merge(&id).await;
    let gate = match case {
        "binary" => {
            let failure = result.unwrap_err().to_string();
            ensure!(failure.contains("Conflict integrating review"), "{failure}");
            let digest = s.repair_view(&id)?.digest();
            s.clone()
                .companion_request(
                    "inspect".into(),
                    "repair-inspect".into(),
                    String::new(),
                    id.clone(),
                    digest,
                )
                .await?;
            "conflicts"
        }
        "qa" => {
            let failure = result.unwrap_err().to_string();
            ensure!(
                failure.contains("Missing required test fixture Tests/Peer.txt"),
                "{failure}"
            );
            "integration"
        }
        "stale" => {
            result?;
            let ready = frame(&mut wire, &s, &initial).await?;
            initial = ready["projectReports"].clone();
            ensure!(initial["project"]["mergeChecks"][0]["state"] == "ready");
            let body = ready["merges"]["items"][0]["body"]
                .as_str()
                .context("Missing verified offer")?;
            let digest: String = Sha256::digest(body.as_bytes())
                .iter()
                .map(|byte| format!("{byte:02x}"))
                .collect();
            fs::write(root.join("Destination.txt"), "destination advanced")?;
            commit_all(&root, "destination advanced")?;
            let head = git(&root, &["rev-parse", "HEAD"])?;
            s.clone()
                .companion_request(
                    "late".into(),
                    "merge".into(),
                    String::new(),
                    id.clone(),
                    digest,
                )
                .await?;
            ensure!(s.db.meta_get("mags-desktop-run:late")?.as_deref() == Some("stale"));
            ensure!(git(&root, &["rev-parse", "HEAD"])? == head);
            "revisions"
        }
        _ => unreachable!(),
    };
    let response = frame(&mut wire, &s, &initial).await?;
    let check = &response["mergeProject"]["mergeChecks"][0];
    ensure!(
        check["id"] == id && check["state"] == if case == "stale" { "stale" } else { "blocked" },
        "{check}"
    );
    ensure!(
        check["rows"].as_array().is_some_and(|rows| rows
            .iter()
            .any(|row| row["gate"] == gate && row["state"] == "blocked")),
        "{check}"
    );
    ensure!(response["merges"]["items"] == json!([]));
    if case == "qa" {
        let repair: Value = serde_json::from_str(
            response["repairs"][0]["body"]
                .as_str()
                .context("Missing QA diagnostic")?,
        )?;
        ensure!(
            repair["validation"]
                .as_array()
                .is_some_and(|rows| rows.iter().any(|row| row
                    .as_str()
                    .is_some_and(|msg| msg.starts_with("A required test fixture is missing")))),
            "{repair}"
        );
        ensure!(!response.to_string().contains("Tests/Peer.txt"));
    }
    if case == "binary" {
        let body: Value = serde_json::from_str(
            response["repairs"][0]["body"]
                .as_str()
                .context("Missing repair")?,
        )?;
        let f = &body["files"][0];
        ensure!(
            body["stage"] == "inspected"
                && body["sideSelection"] == true
                && body["wholeFiles"] == json!([0]),
            "{body}"
        );
        ensure!(
            f["path"] == IMAGE
                && f["local"] != f["committed"]
                && ["local", "committed"].iter().all(|field| f[*field]
                    .as_str()
                    .is_some_and(|id| id.len() == 40 && id.bytes().all(|b| b.is_ascii_hexdigit())))
        );
    }
    let tasks = s.db.tasks(&id)?;
    ensure!(tasks.len() == 1 && tasks[0].0.status == TaskStatus::Done && tasks[0].0.attempts == 2);
    ensure!(
        s.main_merge_commit(&id).is_none()
            && fs::read_to_string(root.join(SCRIPT))? == "class A {}\n"
    );
    s.shutdown().await;
    Ok(json!({"case":case, "workflow":id, "response":response}))
}
