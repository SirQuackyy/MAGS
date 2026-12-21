//! Opt-in, disconnected review only. Both projects, databases and checkouts
//! are created by this invocation. Never call rewind or start a task.
use super::*;
use crate::app::checkpoints::replay as receipt;
use std::{fs, io::Write};
use studio_core::{
    blueprint::GateState,
    checkpoint,
    dag::{TaskNode, TaskStatus},
    worktree::git,
    Role,
};

fn fresh(path: &Path, body: &str) -> Result<()> {
    fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(path)?
        .write_all(body.as_bytes())?;
    Ok(())
}

fn seed(owner: &Studio, label: &str) -> Result<String> {
    let root = &owner.paths.root;
    let home = PathBuf::from(std::env::var_os("HOME").context("Missing lab home")?);
    ensure!(
        receipt::enabled()
            && events::enabled()
            && matches!(label, "Alpha" | "Beta")
            && *root == home.join(label).join("Pier")
            && home.canonicalize()? == home
            && owner.db.ideas()?.is_empty()
            && [
                ("GIT_CONFIG_NOSYSTEM", "1"),
                ("GIT_CONFIG_GLOBAL", "/dev/null"),
                ("GIT_OPTIONAL_LOCKS", "0"),
                ("GIT_CONFIG_COUNT", "1"),
                ("GIT_CONFIG_KEY_0", "core.hooksPath"),
                ("GIT_CONFIG_VALUE_0", "/dev/null"),
                ("GIT_TERMINAL_PROMPT", "0"),
                ("GIT_ALLOW_PROTOCOL", "")
            ]
            .iter()
            .all(|(k, v)| std::env::var(k).as_deref() == Ok(*v))
            && std::env::vars_os().all(|(k, _)| !matches!(
                k.to_str(),
                Some(
                    "GIT_DIR"
                        | "GIT_COMMON_DIR"
                        | "GIT_WORK_TREE"
                        | "GIT_INDEX_FILE"
                        | "GIT_OBJECT_DIRECTORY"
                        | "GIT_ALTERNATE_OBJECT_DIRECTORIES"
                        | "GIT_CONFIG_PARAMETERS"
                        | "GIT_CONFIG"
                )
            ))
            && ["Beacon.txt", "worktrees", ".gitignore"]
                .iter()
                .all(|name| root
                    .join(name)
                    .symlink_metadata()
                    .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)),
        "Expected an empty, isolated Studio"
    );
    check_root(root, false)?;
    git(root, &["init", "--template=", "-q", "-b", "main"])?;
    git(root, &["config", "--local", "core.autocrlf", "false"])?;
    fresh(
        &root.join(".gitignore"),
        "/Library/\n/worktrees/\n/.gamedev-studio/\n*.cache\n",
    )?;
    fresh(&root.join("Beacon.txt"), "Project baseline\n")?;
    git(root, &["add", "--", ".gitignore", "Beacon.txt"])?;
    git(root, &["commit", "-qm", "Project baseline"])?;
    // Seed completed, paused data directly in this isolated database. There
    // is no approval event, scheduler action, user decision or thread.
    let id = owner
        .db
        .create_idea("Beacon", "Offline review", "feature", None)?;
    ensure!(id == "idea-0001-beacon");
    owner.db.meta_set(&format!("mags-pause:{id}"), "fixture")?;
    let node = |key: &str, role: Role, deps: Vec<String>| TaskNode {
        id: key.to_owned(),
        role,
        title: key.to_owned(),
        detail: String::new(),
        deps,
        consumes_assets: vec![],
        status: TaskStatus::Done,
        attempts: 1,
    };
    owner.db.upsert_tasks(
        &id,
        &[
            node("light", Role::UnitySystems, vec![]),
            node("qa", Role::QaTelemetry, vec!["light".to_owned()]),
        ],
    )?;
    owner.db.set_gate(&id, GateState::Approved)?;
    let task = owner.worktrees.ensure(Role::UnitySystems, &id)?;
    ensure!(
        task.created
            && task.path.canonicalize()? == root.join("worktrees/unity-systems-idea-0001-beacon")
    );
    let file = task.path.join("Beacon.txt");
    ensure!(file.symlink_metadata()?.is_file() && fs::read(&file)? == b"Project baseline\n");
    fs::write(&file, format!("{label} saved\n"))?;
    let cp = checkpoint::create(
        &owner.db,
        &task.path,
        &id,
        "light",
        "Before light",
        None,
        &json!({}),
    )?;
    ensure!(cp.id == 1 && cp.step == 1);
    fs::write(&file, format!("{label} current\n"))?;
    git(&task.path, &["add", "--", "Beacon.txt"])?;
    if receipt::filters() {
        fresh(
            &task.path.join("Z-Removed.txt"),
            &format!("{label} newer file\n"),
        )?;
        git(&task.path, &["add", "--", "Z-Removed.txt"])?;
    }
    git(&task.path, &["commit", "-qm", "Current task files"])?;
    fresh(&task.path.join("keep.cache"), "Private ignored bytes\n")?;
    fresh(&task.path.join("draft.txt"), "Private unsaved draft\n")?;
    Ok(id)
}

async fn barrier(cx: &mut AsyncApp, lab: &Lab<'_>, label: &str) -> Result<()> {
    println!("MAGS_RESTORE_READY {label}");
    std::io::stdout().flush()?;
    let started = Instant::now();
    let permit = lab
        .hub
        .parent()
        .context("Missing proof directory")?
        .join(format!("{label}.observed"));
    while !permit
        .symlink_metadata()
        .is_ok_and(|m| m.is_file() && m.len() == 0)
    {
        ensure!(
            started.elapsed() < Duration::from_secs(18),
            "No independent pre-review snapshot"
        );
        wait(cx, 80).await;
    }
    Ok(())
}

async fn visit(
    lab: &Lab<'_>,
    cx: &mut AsyncApp,
    f: &Fixture,
    prior: Option<&receipt::Ticket>,
    step: &str,
    hold: u64,
) -> Result<receipt::Ticket> {
    lab.click_on(cx, f, "restore-review", Tab::Checkpoints)
        .await?;
    let start = Instant::now();
    loop {
        ensure!(
            start.elapsed() < Duration::from_secs(12),
            "No completed review"
        );
        wait(cx, 160).await;
        let observed = lab
            .this
            .update(cx, |s, _| receipt::observe(s, &f.owner, prior))??;
        if let Some((ticket, evidence)) = observed {
            println!(
                "MAGS_RESTORE {}",
                json!({"project":f.label,"phase":step,"review":evidence})
            );
            if hold > 0 {
                wait(cx, hold).await;
            }
            return Ok(ticket);
        }
    }
}

pub(super) async fn run(
    lab: &Lab<'_>,
    cx: &mut AsyncApp,
    a: &Fixture,
    b: &Fixture,
    hold: u64,
) -> Result<()> {
    ensure!(
        receipt::enabled()
            && events::enabled()
            && [
                "MAGS_THREAD_PICKER",
                "MAGS_PROJECTS_CHECK",
                "MAGS_THREAD_WORKFLOW_GUARDS"
            ]
            .iter()
            .all(|k| std::env::var_os(k).is_none()),
        "Invalid restore lab"
    );
    let backend = lab.this.update(cx, |s, _| s.backend.clone())?;
    ensure!(backend.engines.loaded().is_empty() && backend.config().projects.is_empty());
    let mut prior = None;
    for (previous, f) in [(None, a), (Some(a), b)] {
        lab.switch(cx, previous, f, true).await?;
        let _channel = events::activate(&backend, f, true)
            .await?
            .context("Unexpected Studio slot")?;
        let studio = f.owner.clone();
        let label = f.label;
        let idea = backend
            .rt
            .spawn_blocking(move || seed(&studio, label))
            .await??;
        barrier(cx, lab, label).await?;
        lab.this.update(cx, |s, cx| -> Result<()> {
            ensure!(owns(s, f) && s.offline_lab_window(lab.hub) == Some(lab.window));
            s.model.selected_idea = Some(idea.clone());
            s.checkpoints = f.owner.db.checkpoints(&idea)?;
            ensure!(s.checkpoints.len() == 1);
            s.editor_command(Command::Page(Tab::Checkpoints), cx);
            cx.notify();
            Ok(())
        })??;
        wait(cx, 260).await;
        ensure!(
            lab.this.update(cx, |s, _| receipt::idle(s))?,
            "Old ticket survived a Studio switch"
        );
        let ticket = visit(
            lab,
            cx,
            f,
            prior.as_ref(),
            "review",
            if receipt::filters() { 0 } else { hold },
        )
        .await?;
        if receipt::filters() {
            for (name, removed) in [("restore-removed", true), ("restore-all", false)] {
                lab.click_on(cx, f, name, Tab::Checkpoints).await?;
                lab.this.update(cx, |s, cx| {
                    s.editor.lab_targets.borrow_mut().clear();
                    cx.notify();
                })?;
                let started = Instant::now();
                loop {
                    wait(cx, 120).await;
                    let painted = lab.this.update(cx, |s, _| -> Result<_> {
                        ensure!(
                            owns(s, f) && s.offline_lab_window(lab.hub) == Some(lab.window),
                            "Restore review lost its active window"
                        );
                        receipt::check_filter(s, &ticket, removed)
                    })??;
                    if painted {
                        break;
                    }
                    ensure!(
                        started.elapsed() < Duration::from_secs(4),
                        "Missing fresh visible control after {name}"
                    );
                }
                println!("MAGS_RESTORE_FILTER {label} {name}");
                std::io::stdout().flush()?;
                if removed && hold > 0 {
                    wait(cx, hold).await;
                }
            }
        }
        lab.click_on(cx, f, "restore-cancel", Tab::Checkpoints)
            .await?;
        ensure!(
            lab.this.update(cx, |s, _| receipt::idle(s))?,
            "Cancel failed"
        );
        println!("MAGS_RESTORE_CANCEL {label}");
        if previous.is_none() {
            prior = Some(visit(lab, cx, f, None, "held", 0).await?);
        }
    }
    ensure!(
        backend.engines.loaded().len() == 2
            && backend
                .engines
                .active()
                .is_some_and(|s| Arc::ptr_eq(&s, &b.owner))
    );
    println!("MAGS_RESTORE_DONE");
    Ok(())
}
