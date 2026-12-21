//! Opt-in, provider-free Quick Edit integration probe. Only the Codex replies
//! are scripted in the native case. The isolated Roslyn case also substitutes
//! the Editor. Each compiler independently checks the exported Git candidate.
#[cfg(not(test))]
mod active;
#[cfg(test)]
mod archive;
mod native;
use super::*;
use crate::codex::client::fake::{pair, FakeServer};
#[cfg(not(test))]
pub use active::{start_active_quick_review, ActiveQuickReview};
use tokio::time::timeout;

pub(super) const MARKER: &str = "ProjectSettings/MagsQuickCompile.test";
const TAG: &str = "mags-disposable-quick-compile-v1";
const SOURCE: &str = "Assets/_Project/Scripts/A.cs";
const BROKEN: &str = "public static class A { public const int Speed = MissingSpeed; }\n";
const CORRECTED: &str = "public static class A { public const int Speed = 7; }\n";

fn sdk() -> Result<PathBuf> {
    let p = PathBuf::from(
        std::env::var_os("MAGS_QUICK_ROSLYN_SDK")
            .context("Opt in with MAGS_QUICK_ROSLYN_SDK pointing to Unity's local DotNetSdk")?,
    );
    ensure!(
        p.is_absolute() && p.join("dotnet").is_file(),
        "Missing local SDK"
    );
    Ok(p)
}

async fn compile(root: &Path) -> Result<Value> {
    ensure!(
        fs::read_to_string(root.join(MARKER))? == TAG,
        "Wrong fixture"
    );
    let script = root.join(SOURCE);
    let bytes = fs::read_to_string(&script)?;
    ensure!(
        matches!(bytes.as_str(), BROKEN | CORRECTED),
        "Unexpected C# input"
    );
    let sdk = sdk()?;
    let compiler = sdk.join("sdk/8.0.318/Roslyn/bincore/csc.dll");
    let reference =
        sdk.join("packs/NETStandard.Library.Ref/2.1.0/ref/netstandard2.1/netstandard.dll");
    let dir = tempfile::tempdir()?;
    let file = dir.path().join("A.cs");
    let dll = dir.path().join("A.dll");
    fs::write(&file, &bytes)?;
    let mut cmd = tokio::process::Command::new(sdk.join("dotnet"));
    cmd.current_dir(dir.path())
        .env_clear()
        .env("HOME", dir.path())
        .env("TMPDIR", dir.path())
        .env("DOTNET_CLI_HOME", dir.path())
        .env("DOTNET_ROOT", &sdk)
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("DOTNET_MULTILEVEL_LOOKUP", "0")
        .env("DOTNET_NOLOGO", "1")
        .args([compiler.as_os_str()])
        .args([
            "-noconfig",
            "-nologo",
            "-nostdlib+",
            "-deterministic+",
            "-target:library",
            "-warnaserror+",
            "-langversion:9.0",
        ])
        .arg(format!("-reference:{}", reference.display()))
        .args(["-out:A.dll", "A.cs"])
        .stdin(Stdio::null())
        .kill_on_drop(true);
    let output = timeout(Duration::from_secs(30), cmd.output()).await??;
    let diagnostics = String::from_utf8(output.stdout)?;
    ensure!(
        output.stderr.is_empty() && fs::read_to_string(&script)? == bytes,
        "Input changed or compiler failed"
    );
    let diagnostic = if output.status.success() {
        ensure!(
            diagnostics.trim().is_empty() && fs::read(&dll)?.starts_with(b"MZ"),
            "No clean DLL"
        );
        None
    } else {
        ensure!(
            output.status.code() == Some(1)
                && !dll.exists()
                && diagnostics.contains("error CS0103:")
                && diagnostics.contains("MissingSpeed"),
            "Unexpected Roslyn failure"
        );
        Some("error CS0103")
    };
    Ok(
        json!({"compiler":review::sha256_file(&compiler)?,"source":review::sha256_file(&file)?,
         "reference":review::sha256_file(&reference)?, "diagnostic":diagnostic}),
    )
}

// Called only by the existing cfg(test) fixture process inside the verifier's
// clean export. Preserve diagnostics in the log even when the process exits 0,
// exercising the verifier's compiler-error check independently of exit status.
#[cfg(test)]
pub(super) fn compile_export(log: &Path) -> Result<()> {
    ensure!(log.file_name().is_some_and(|n| n == "Compile.log"));
    let result = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?
        .block_on(compile(Path::new(".")))?;
    fs::File::create_new(log)?.write_all(&serde_json::to_vec(&result)?)?;
    Ok(())
}

async fn begin(fake: &mut FakeServer, id: &str, expected: &Path, phrase: &str) -> Result<()> {
    let req = fake.recv().await;
    assert_eq!(req["method"], "thread/start");
    assert_eq!(
        Path::new(
            req["params"]["cwd"]
                .as_str()
                .context("No worker checkout")?
        )
        .canonicalize()?,
        expected.canonicalize()?
    );
    fake.reply(&req, json!({"thread":{"id":id},"model":"fixture"}))
        .await;
    let turn = fake.recv().await;
    assert_eq!(turn["method"], "turn/start");
    assert_eq!(turn["params"]["threadId"], id);
    ensure!(
        turn["params"]["input"][0]["text"]
            .as_str()
            .is_some_and(|v| v.contains(phrase)),
        "Unexpected prompt for {id}"
    );
    fake.reply(
        &turn,
        json!({"turn":{"id":id,"items":[],"status":"inProgress"}}),
    )
    .await;
    Ok(())
}

async fn finish(fake: &mut FakeServer, id: &str, text: &str) {
    fake.send(json!({"method":"item/agentMessage/delta","params":{
        "threadId":id,"turnId":id,"itemId":"message","delta":text}}))
        .await;
    fake.send(json!({"method":"turn/completed","params":{"threadId":id,
        "turn":{"id":id,"items":[],"status":"completed"}}}))
        .await;
}

#[cfg(not(test))]
type Finish<'a> = &'a mut active::Builder;

#[cfg(test)]
enum Finish<'a> {
    Apply,
    Discard,
    Archive(&'a archive::Output),
}

#[cfg(test)]
async fn exercise(apply: bool, seed: Option<&native::Seed>) -> Result<()> {
    run(
        if apply {
            Finish::Apply
        } else {
            Finish::Discard
        },
        seed,
    )
    .await
}

async fn run(finish_mode: Finish<'_>, seed: Option<&native::Seed>) -> Result<()> {
    #[cfg(test)]
    let project = crate::worktree::tests::init_repo();
    #[cfg(not(test))]
    let project = finish_mode.project()?;
    let root = project.path().canonicalize()?;
    fs::write(
        root.join(".gitignore"),
        "/worktrees/\n/Library/\n/_Staging/\n/.gamedev-studio/\n",
    )?;
    for path in [
        ".gamedev-agent",
        "Packages/com.studio.agentbridge",
        "ProjectSettings",
    ] {
        fs::create_dir_all(root.join(path))?;
    }
    fs::write(root.join(".gamedev-agent/GLOBAL_RULES.md"), "fixture")?;
    let mut cfg = StudioConfig::default();
    if let Some(seed) = seed {
        seed.install(&root, &mut cfg)?;
    } else {
        cfg.unity.version = "fixture-runner".into();
        fs::write(
            root.join("Packages/com.studio.agentbridge/package.json"),
            "{}",
        )?;
        fs::write(
            root.join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.5.10f1\n",
        )?;
        fs::write(root.join(MARKER), TAG)?;
        crate::unity_meta::ensure_meta_files(&root)?;
    }
    let base = worktree::commit_all(&root, "Disposable compile fixture")?.unwrap();

    cfg.unity.allow_batch = true;
    cfg.autopilot.enabled = false;
    cfg.harness.notifications = false;
    let (tx, rx) = crate::events::channel();
    let studio = Studio::open(&root, cfg, tx).await?;
    // Current-thread Tokio, before yielding to any integration/health poller.
    for handle in std::mem::take(&mut *studio.background.lock()) {
        handle.abort();
    }
    let (client, mut fake) = pair();
    *studio.server.lock().await = Some(client);
    let id = studio
        .clone()
        .quick_edit("Set the speed constant in A.cs to 7".into())
        .await?;
    if let Some(seed) = seed {
        seed.pin(&studio, &id)?;
    }
    assert!(studio.is_quick_edit(&id));
    assert_eq!(studio.db.idea(&id)?.unwrap().gate, GateState::Approved);
    let tasks = studio.db.tasks(&id)?;
    assert_eq!(tasks.len(), 1);
    let node = &tasks[0].0;
    assert_eq!(node.role, Role::UnitySystems);
    assert_eq!(node.id, blueprint::QUICK_EDIT_TASK);
    let role = studio.task_checkout(&id, node)?.0;
    assert!(role.starts_with(root.join("worktrees")));
    begin(&mut fake, "broken", &role, "unity_compile").await?;
    fs::write(role.join(SOURCE), BROKEN)?;
    let bad = compile(&role).await?;
    assert_eq!(bad["diagnostic"], "error CS0103");
    finish(
        &mut fake,
        "broken",
        "STATUS: BLOCKED\nNOTES: Compile reported error CS0103 for MissingSpeed.",
    )
    .await;
    begin(&mut fake, "diagnose", &role, "CS0103").await?;
    finish(
        &mut fake,
        "diagnose",
        &json!({"cause":"MissingSpeed is undefined.",
        "repair":"Use the integer literal 7.","verify":"Compile the same file again.",
        "needs_input":false})
        .to_string(),
    )
    .await;
    while studio.executing.lock().contains(&id) {
        tokio::task::yield_now().await;
    }
    let failed = studio.db.tasks(&id)?;
    assert_eq!(failed[0].0.status, TaskStatus::Failed);
    ensure!(failed[0]
        .2
        .as_deref()
        .is_some_and(|s| s.contains("CS0103") && s.contains("Retry failed tasks")));
    assert!(studio.checked_merge_target(&id).is_err());
    assert!(studio.can_recheck_finished_merge(&id).is_err());
    assert_eq!(fs::read_to_string(root.join(SOURCE))?, "class A {}\n");
    let checkpoint = studio
        .db
        .checkpoints(&id)?
        .into_iter()
        .max_by_key(|c| c.step)
        .unwrap();
    let broken_head = checkpoint.commit_oid;
    assert_ne!(broken_head, base);
    // The independently exported broken checkpoint must also fail verification.
    let err = studio
        .verify_runs(&id, None, &base, &broken_head)
        .await
        .unwrap_err();
    ensure!(
        err.to_string().contains("Compiler failure") || err.to_string().contains("failed with compiler diagnostics")
            || (seed.is_some() && err.to_string().starts_with("Compile failed (")),
        "Unexpected gate error: {err}"
    );
    let archives = studio.paths.studio_dir().join("verification");
    let broken = fs::read_dir(archives.join(&broken_head))?
        .next()
        .unwrap()?
        .path()
        .join("Compile.log");
    if let Some(seed) = seed {
        seed.confirm(&fs::read(&broken)?, true)?;
    } else {
        assert_eq!(serde_json::from_slice::<Value>(&fs::read(&broken)?)?, bad);
    }

    #[cfg(not(test))]
    active::stage("correction");
    let retry = tokio::spawn(studio.clone().retry_failed(id.clone()));
    begin(&mut fake, "fix", &role, "unity_compile").await?;
    assert_eq!(fs::read_to_string(role.join(SOURCE))?, BROKEN);
    fs::write(role.join(SOURCE), CORRECTED)?;
    #[cfg(not(test))]
    active::stage("roslyn");
    let good = compile(&role).await?;
    assert!(good["diagnostic"].is_null());
    assert_ne!(good["source"], bad["source"]);
    finish(
        &mut fake,
        "fix",
        "STATUS: DONE\nNOTES: Corrected the speed constant and compiled it locally.",
    )
    .await;
    #[cfg(not(test))]
    active::stage("integration");
    retry.await??;
    #[cfg(not(test))]
    active::stage("gates");
    if seed.is_some() {
        // Surface the refusal (including a rewritten input), never reuse a
        // completed role turn as a substitute for a checked integration.
        if let Some(why) = studio.db.meta_get(&format!("merge-blocked:{id}"))? {
            bail!("Unity candidate was refused: {why}");
        }
    }
    #[cfg(not(test))]
    active::stage("target");
    let mut ready = vec![];
    while let Ok(event) = rx.try_recv() {
        if let StudioEvent::DiffReady { idea, quick, diff } = event {
            assert_eq!(idea, id);
            assert!(quick);
            ready.push(diff);
        }
    }
    assert_eq!(ready.len(), 1);
    let shown = studio.checked_merge_target(&id)?;
    let visible = studio.review_diff(&id)?;
    assert_eq!(visible.base, base);
    assert_eq!(visible.head, shown.head);
    assert_eq!(ready[0].head, shown.head);
    assert_eq!(shown.base, base);
    assert_ne!(shown.head, broken_head);
    assert_eq!(visible.files.len(), 1);
    let file = &visible.files[0];
    assert_eq!(file.path, SOURCE);
    assert_eq!(file.kind, crate::review_diff::FileKind::CSharp);
    let repo = Repository::open(&root)?;
    let blob = repo.find_blob(file.new_oid.as_deref().unwrap().parse()?)?;
    assert_eq!(blob.content(), CORRECTED.as_bytes());
    assert_eq!(
        repo.find_commit(shown.head.parse()?)?
            .tree()?
            .get_path(Path::new(SOURCE))?
            .id(),
        blob.id()
    );
    #[cfg(not(test))]
    active::stage("proof");
    let proof = studio.verified(&id)?;
    assert_eq!(proof.runs.len(), 1);
    let record = &proof.runs[0];
    assert_eq!(record.head, shown.head);
    assert_eq!(record.stage, "Compile");
    assert_eq!(record.result, "Passed");
    assert_eq!(shown.checks.len(), 1);
    let badge = &shown.checks[0];
    assert_eq!(badge.stage, record.stage);
    assert_eq!(badge.result, record.result);
    assert_eq!(badge.log_sha256, record.log);
    assert_eq!(badge.editor_sha256, record.editor);
    assert!(badge.results_sha256.is_none());
    #[cfg(not(test))]
    active::stage("history");
    let (bound, history) = studio.checked_merge_review(&id)?;
    assert_eq!(bound, shown);
    assert_eq!(
        history,
        Some(QuickCompileHistory::Rejected {
            head: broken_head.clone(),
            diagnostic: "CS0103".into(),
            log_sha256: review::sha256_file(&broken)?,
        })
    );
    #[cfg(not(test))]
    {
        let seed = seed.context("An active review requires a sealed Editor seed")?;
        let log = archives
            .join(&shown.head)
            .join(&record.archive)
            .join("Compile.log");
        active::stage("compiler-log");
        seed.confirm(&fs::read(&log)?, false)?;
        ensure!(record.editor == native::EDITOR && review::sha256_file(&log)? == record.log);
        // The app receives the same still-open Studio. The executable hash,
        // completed task, checkout ownership and checked receipt stay intact.
        active::stage("ownership");
        finish_mode.ready(
            project,
            studio,
            id,
            shown,
            history.context("No rejected compile")?,
            visible,
        )
    }
    #[cfg(test)]
    {
        if let Finish::Archive(output) = finish_mode {
            let seed = seed.context("Archive requires a native Editor")?;
            let log = archives
                .join(&shown.head)
                .join(&record.archive)
                .join("Compile.log");
            let original = fs::read(&log)?;
            assert_eq!(record.editor, native::EDITOR);
            seed.confirm(&original, false)?;
            ensure!(review::sha256_file(&log)? == record.log);
            output.publish(&studio, &id, &shown, &visible, &broken_head, &proof.tree)?;
            studio.shutdown().await;
            return Ok(());
        }
        if seed.is_none() {
            // Historical evidence is neither a grant nor a gate. Damaging just
            // that old log hides its code and digest, but not the current check.
            let bytes = fs::read(&broken)?;
            fs::write(&broken, "error CS9999: history changed")?;
            assert_eq!(
                studio.checked_merge_review(&id)?,
                (shown.clone(), Some(QuickCompileHistory::Unavailable))
            );
            fs::write(&broken, bytes)?;
            assert_eq!(studio.checked_merge_review(&id)?, (shown.clone(), history));
        }
        let apply = matches!(finish_mode, Finish::Apply);
        let mut replaced = shown.clone();
        replaced.checks[0].log_sha256 = "0".repeat(64);
        assert!(studio.merge_reviewed_target(&id, &replaced).is_err());
        assert_eq!(studio.checked_merge_target(&id)?, shown);
        let log = archives
            .join(&shown.head)
            .join(&record.archive)
            .join("Compile.log");
        let original = fs::read(&log)?;
        if let Some(seed) = seed {
            assert_eq!(record.editor, native::EDITOR);
            seed.confirm(&original, false)?;
        } else {
            assert_eq!(serde_json::from_slice::<Value>(&original)?, good);
        }
        assert_eq!(review::sha256_file(&log)?, record.log);
        assert!(studio.verify_tool(&id, &proof.runs, &base, &broken_head).is_err());
        fs::write(&log, fs::read(&broken)?)?;
        assert!(studio.merge_reviewed_target(&id, &shown).is_err());
        assert_eq!(repo.head()?.peel_to_commit()?.id().to_string(), base);
        fs::write(&log, original)?;
        assert_eq!(studio.checked_merge_target(&id)?, shown);
        if apply {
            studio.merge_reviewed_target(&id, &shown)?;
            let merged = repo.head()?.peel_to_commit()?;
            assert_eq!(merged.parent_count(), 2);
            assert_eq!(merged.parent_id(0)?.to_string(), base);
            assert_eq!(merged.parent_id(1)?.to_string(), shown.head);
            assert_eq!(fs::read_to_string(root.join(SOURCE))?, CORRECTED);
        } else {
            assert!(studio
                .discard_reviewed_quick(&id, &base, &broken_head)
                .is_err());
            studio.discard_reviewed_quick(&id, &base, &shown.head)?;
            assert!(!role.exists());
            assert_eq!(studio.db.idea(&id)?.unwrap().gate, GateState::Rejected);
            assert_eq!(repo.head()?.peel_to_commit()?.id().to_string(), base);
            assert_eq!(fs::read_to_string(root.join(SOURCE))?, "class A {}\n");
        }
        eprintln!(
            "MAGS_QUICK_COMPILE {}",
            json!({"decision":if apply {"Apply"} else {"Discard"},
        "base":base,"failed":broken_head,"head":shown.head,"blob":blob.id().to_string(),
        "log":record.log,"roslyn":good,"failure":bad,"staleProofRefused":true})
        );
        studio.shutdown().await;
        Ok(())
    }
}

#[cfg(test)]
#[tokio::test(flavor = "current_thread")]
#[ignore = "Opt-in local Unity DotNetSdk Roslyn probe. No Editor, providers or real project."]
async fn quick_edit_compiler_recovery_and_both_decisions() -> Result<()> {
    sdk()?;
    for apply in [true, false] {
        timeout(Duration::from_secs(120), exercise(apply, None)).await??;
    }
    Ok(())
}
