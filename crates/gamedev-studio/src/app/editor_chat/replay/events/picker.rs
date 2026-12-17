//! Enter through the actual Projects dock and switch the two running, isolated
//! Studios. No service marker, provider, approval, or project open is allowed.
use super::*;

pub(super) fn enabled() -> bool {
    super::enabled()
        && std::env::var("MAGS_THREAD_PICKER").as_deref() == Ok("1")
        && std::env::var("MAGS_PROJECTS_CHECK").as_deref() == Ok("1")
}

fn configured(cfg: &StudioConfig, home: &Path) -> bool {
    cfg.projects.len() == 2
        && cfg
            .projects
            .iter()
            .zip(["Alpha", "Beta"])
            .all(|(entry, label)| {
                entry.path == home.join(label).join("Pier") && entry.name == "Pier"
            })
        && cfg.workspace.background == BackgroundPolicy::KeepRunning
        && cfg.workspace.max_background == 1
        && cfg.workspace.daily_cap.is_none()
}

/// Both fixture projects must still be the two authorized test roots.
pub(in crate::app::editor_chat::replay) fn paired_fixture(s: &StudioApp) -> bool {
    enabled()
        && std::env::var_os("HOME")
            .is_some_and(|home| configured(&s.backend.config(), Path::new(&home)))
}

fn loaded(backend: &Backend, a: &Fixture, b: &Fixture) -> bool {
    let slots = backend.engines.loaded();
    slots.len() == 2
        && slots.iter().filter(|slot| slot.2).count() == 1
        && [a, b].into_iter().all(|f| {
            slots
                .iter()
                .any(|(root, s, _, _)| *root == f.owner.paths.root && Arc::ptr_eq(s, &f.owner))
        })
}

pub(super) async fn run(
    lab: &Lab<'_>,
    cx: &mut AsyncApp,
    a: &Fixture,
    b: &Fixture,
    amber: &EventTx,
    blue: &EventTx,
) -> Result<()> {
    let home = lab.hub.parent().context("Missing fixture home")?;
    let config = home.join("prefs/gamedev-studio/config.toml");
    let backend = lab.this.update(cx, |s, cx| -> Result<_> {
        ensure!(
            enabled()
                && owns(s, b)
                && s.offline_lab_window(lab.hub) == Some(lab.window)
                && s.backend.config_path.as_ref() == Some(&config)
                && s.backend.config().projects.is_empty()
                && loaded(&s.backend, a, b)
        );
        for f in [a, b] {
            let root = &f.owner.paths.root;
            check_root(root, false)?;
            ensure!(
                *root == home.join(f.label).join("Pier")
                    && f.owner.db.meta_get("mags-sync-paused")?.is_none()
            );
        }
        // Model an existing pause in only one database. Nothing is paired,
        // connected or resumed, and a newly opened engine is forbidden.
        a.owner.db.meta_set("mags-sync-paused", "yes")?;
        {
            let mut cfg = s.backend.config.lock().unwrap();
            ensure!(cfg.projects.is_empty());
            cfg.add_project(&a.owner.paths.root);
            cfg.add_project(&b.owner.paths.root);
            cfg.workspace.background = BackgroundPolicy::KeepRunning;
            cfg.workspace.max_background = 1;
            ensure!(configured(&cfg, home));
        }
        s.refresh_workspace(true, cx);
        Ok(s.backend.clone())
    })??;
    for (from, to, previous, next, step, lane, draft) in [
        (b, a, blue, amber, "alpha-switch", "A", "First unsent"),
        (a, b, amber, blue, "beta-switch", "B", "Second unsent"),
    ] {
        let old = lab
            .this
            .update(cx, |s, _| Arc::downgrade(&s.chat_ui.controls))?;
        lab.click_on(cx, from, "editor-home", Tab::Chat).await?;
        lab.this.update(cx, |s, _| -> Result<()> {
            ensure!(
                owns(s, from)
                    && s.workspace_section_key() == "Projects"
                    && loaded(&s.backend, a, b)
                    && s.backend
                        .engines
                        .active()
                        .is_some_and(|v| Arc::ptr_eq(&v, &from.owner))
            );
            Ok(())
        })??;
        lab.click_on(cx, from, "recent-switch", Tab::Workspace)
            .await?;
        let begin = Instant::now();
        loop {
            ensure!(
                begin.elapsed() < Duration::from_secs(10),
                "No acknowledged switch to {step}"
            );
            if lab.this.update(cx, |s, _| {
                owns(s, to)
                    && s.tab == Tab::Home
                    && s.offline_lab_window(lab.hub) == Some(lab.window)
                    && !old.ptr_eq(&Arc::downgrade(&s.chat_ui.controls))
                    && loaded(&s.backend, a, b)
                    && s.backend
                        .engines
                        .active()
                        .is_some_and(|v| Arc::ptr_eq(&v, &to.owner))
                    && s.backend.config().last_project.as_ref() == Some(&to.owner.paths.root)
            })? {
                break;
            }
            wait(cx, 90).await;
        }
        let saved = StudioConfig::load(&config)?;
        ensure!(
            configured(&saved, home) && saved.last_project.as_ref() == Some(&to.owner.paths.root)
        );
        for f in [a, b] {
            check_root(&f.owner.paths.root, false)?;
        }
        ensure!(
            a.owner.db.meta_get("mags-sync-paused")?.as_deref() == Some("yes")
                && b.owner.db.meta_get("mags-sync-paused")?.is_none()
        );
        send(previous, delta("late-after-switch"))?;
        send(previous, StudioEvent::log(Level::Warn, "probe", step))?;
        send(next, delta(lane))?;
        send(&backend.tx, StudioEvent::log(Level::Info, "fixture", step))?;
        observe(lab, cx, to, to, lane, step, false).await?;
        lab.this.update(cx, |s, cx| -> Result<()> {
            ensure!(
                owns(s, to)
                    && s.model
                        .rows
                        .iter()
                        .filter(|r| r.source == "Pier/probe" && r.text == step)
                        .count()
                        == 1
                    && !s.model.rows.iter().any(|r| r.source == "probe")
            );
            s.editor_command(Command::Page(Tab::Chat), cx);
            cx.notify();
            Ok(())
        })??;
        wait(cx, 320).await;
        lab.observe(cx, to, step, "primary", draft, false)?;
        println!(
            "MAGS_SWITCH {}",
            json!({"from":from.label,"to":to.label,"loaded":2,"reused":true,
            "policy":"keep-running","paused":"Alpha","service":false,"saved":true,"backgroundNotice":true})
        );
    }
    Ok(())
}
