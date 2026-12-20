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

// Inert local state only. No workflow exists with this id and there is no
// button to approve it on the Projects tab. Never send an actual request.
const ABSENT: &str = "absent-workflow-marker";
const VERSION: &str = "inert-revision";

struct InertReview {
    owner: crate::app::decisions::Owner,
    controls: std::sync::Weak<()>,
    armed: std::sync::Weak<crate::app::studio::Confirmation>,
    input: Entity<TextInput>,
}

impl InertReview {
    fn seed(s: &mut StudioApp, from: &Fixture, cx: &mut Context<StudioApp>) -> Result<Self> {
        use crate::app::studio::Confirmation;
        ensure!(
            enabled()
                && owns(s, from)
                && s.tab == Tab::Workspace
                && s.workspace_section_key() == "Projects"
                && s.nav.repair_note.is_none()
                && s.nav.confirm_workflow.is_none()
                && s.nav.repair_confirm.is_none()
                && s.nav.film_sources.is_empty()
                && !s.model.ideas.contains_key(ABSENT)
        );
        let input = cx.new(|cx| {
            let mut text = TextInput::new(cx, "Offline note", true);
            text.text = format!("{} repair draft", from.label);
            text
        });
        let marker = if from.label == "Beta" {
            Confirmation::End {
                idea: ABSENT.into(),
                remove: true,
            }
        } else {
            Confirmation::Film {
                idea: ABSENT.into(),
                previous: VERSION.into(),
                options: json!(null),
                count: 0,
                cloud: true,
            }
        };
        let armed = Arc::new(marker);
        s.nav.confirm_workflow = Some(armed.clone());
        s.nav.repair_confirm = Some((ABSENT.into(), VERSION.into()));
        s.nav.repair_note = Some((ABSENT.into(), VERSION.into(), input.clone()));
        s.nav.film_sources.insert(ABSENT.into(), Default::default());
        s.nav.film_focus = ABSENT.into();
        s.nav.film_anchor = ABSENT.into();
        s.nav.film_cloud = true;
        cx.notify();
        Ok(Self {
            owner: crate::app::decisions::Owner::capture(s)
                .context("Unbound local decision owner")?,
            controls: Arc::downgrade(&s.nav.workflow_controls),
            armed: Arc::downgrade(&armed),
            input,
        })
    }

    fn painted(&self, s: &StudioApp, from: &Fixture, cx: &Context<StudioApp>) -> bool {
        s.tab == Tab::Workspace
            && self
                .owner
                .resolve(s)
                .is_some_and(|active| Arc::ptr_eq(&active, &from.owner))
            && owns(s, from)
            && self
                .controls
                .ptr_eq(&Arc::downgrade(&s.nav.workflow_controls))
            && s.nav
                .confirm_workflow
                .as_ref()
                .is_some_and(|v| self.armed.ptr_eq(&Arc::downgrade(v)))
            && s.nav
                .repair_confirm
                .as_ref()
                .is_some_and(|(id, h)| id == ABSENT && h == VERSION)
            && s.nav.film_sources.contains_key(ABSENT)
            && s.nav.film_cloud
            && self.input.read(cx).text == format!("{} repair draft", from.label)
    }

    fn retired(&self, s: &StudioApp, to: &Fixture, cx: &Context<StudioApp>) -> bool {
        owns(s, to)
            && self.owner.resolve(s).is_none()
            && !self
                .controls
                .ptr_eq(&Arc::downgrade(&s.nav.workflow_controls))
            && self.armed.upgrade().is_none()
            && self.input.read(cx).text.is_empty()
            && s.nav.confirm_workflow.is_none()
            && s.nav.repair_confirm.is_none()
            && s.nav.film_sources.is_empty()
            && s.nav.film_anchor.is_empty()
            && s.nav.film_focus.is_empty()
            && !s.nav.film_cloud
            && match (&s.nav.repair_note, to.label) {
                (None, "Alpha") => true,
                (Some((id, h, field)), "Beta") => {
                    id == ABSENT
                        && h == VERSION
                        && field != &self.input
                        && field.read(cx).text == "Beta repair draft"
                }
                _ => false,
            }
    }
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
        let previous_draft = if std::env::var("MAGS_RESUME_REQUEST").as_deref() == Ok("1") {
            Some(
                lab.this
                    .update(cx, |s, cx| s.request_visit(cx))?
                    .context("Missing original request")?,
            )
        } else {
            None
        };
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
        let review = if std::env::var("MAGS_THREAD_WORKFLOW_GUARDS").as_deref() == Ok("1") {
            let review = lab
                .this
                .update(cx, |s, cx| InertReview::seed(s, from, cx))??;
            wait(cx, 180).await;
            ensure!(
                lab.this.update(cx, |s, cx| review.painted(s, from, cx))?,
                "Missing inert review before {step}"
            );
            Some(review)
        } else {
            None
        };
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
        if let Some(previous) = previous_draft {
            let (focus, query, field) = lab.this.update(cx, |s, cx| -> Result<_> {
                ensure!(
                    owns(s, to)
                        && s.tab == Tab::Home
                        && !s.palette_open
                        && s.request_visit(cx).is_some_and(|now| now != previous)
                        && s.prompt.read(cx).text == to.label
                );
                s.queue_request_visit(previous, cx);
                Ok((s.focus.clone(), s.palette_input.clone(), s.prompt.clone()))
            })??;
            wait(cx, 180).await;
            ensure!(lab
                .this
                .update(cx, |s, _| owns(s, to) && s.tab == Tab::Home)?);
            let chord = if to.label == "Alpha" {
                "ctrl-k"
            } else {
                "cmd-k"
            };
            cx.update_window(lab.window, |_, w, cx| -> Result<()> {
                ensure!(
                    w.is_window_active()
                        && cx.active_window() == Some(lab.window)
                        && !w.modifiers().modified()
                        && w.pending_input().is_none()
                );
                w.focus(&focus, cx);
                w.dispatch_keystroke(Keystroke::parse(chord).unwrap(), cx);
                Ok(())
            })??;
            wait(cx, 220).await;
            ensure!(lab.this.update(cx, |s, _| owns(s, to) && s.palette_open)?);
            cx.update_window(lab.window, |_, w, cx| -> Result<()> {
                ensure!(
                    w.is_window_active()
                        && cx.active_window() == Some(lab.window)
                        && w.pending_input().is_none()
                        && query.read(cx).focus_handle().is_focused(w)
                );
                query.update(cx, |q, cx| {
                    q.replace_text_in_range(None, "resume draft", w, cx)
                });
                Ok(())
            })??;
            wait(cx, 180).await;
            ensure!(
                lab.this.update(cx, |s, cx| {
                    owns(s, to)
                        && s.palette_open
                        && s.palette_sel == Some(0)
                        && s.palette_matches(cx).first().is_some_and(|hit| {
                            matches!(
                        &hit.item.cmd,crate::app::palette::Cmd::ResumeDraft(ticket)
                            if Some(ticket)==s.request_visit(cx).as_ref())
                        })
                })?,
                "Resume command was not the first result"
            );
            cx.update_window(lab.window, |_, w, cx| -> Result<()> {
                ensure!(
                    w.is_window_active()
                        && cx.active_window() == Some(lab.window)
                        && w.pending_input().is_none()
                        && query.read(cx).focus_handle().is_focused(w)
                );
                w.dispatch_keystroke(Keystroke::parse("enter").unwrap(), cx);
                Ok(())
            })??;
            let start = Instant::now();
            loop {
                wait(cx, 50).await;
                let ready = lab.this.update(cx, |s, cx| -> Result<bool> {
                    ensure!(
                        owns(s, to) && s.prompt.read(cx).text == to.label,
                        "Project or request changed during focus transfer"
                    );
                    Ok(!s.palette_open
                        && s.workspace_section_key() == "Projects"
                        && s.request_context_visible()
                        && s.offline_lab_window(lab.hub) == Some(lab.window))
                })??;
                let focused = cx.update_window(lab.window, |_, w, cx| -> Result<bool> {
                    ensure!(
                        w.is_window_active() && cx.active_window() == Some(lab.window),
                        "Resume lost the active window"
                    );
                    ensure!(
                        w.pending_input().is_none(),
                        "Resume encountered pending keyboard input"
                    );
                    Ok(field.read(cx).focus_handle().is_focused(w)
                        && !query.read(cx).focus_handle().is_focused(w))
                })??;
                if ready && focused {
                    break;
                }
                ensure!(start.elapsed()<Duration::from_secs(2),
                    "Resume did not reach the composer (context ready={ready}, field focused={focused})");
            }
            println!("MAGS_DRAFT_FOCUS {} {chord} enter stale-rejected", to.label);
            wait(
                cx,
                std::env::var("MAGS_THREAD_HOLD_MS")?
                    .parse::<u64>()?
                    .min(3500),
            )
            .await;
        }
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
        let mut result = json!({"from":from.label,"to":to.label,"loaded":2,"reused":true,
            "policy":"keep-running","paused":"Alpha","service":false,"saved":true,"backgroundNotice":true});
        if let Some(review) = review {
            ensure!(
                lab.this.update(cx, |s, cx| review.retired(s, to, cx))?,
                "A workflow action or repair draft crossed owners"
            );
            result["workflowGuards"] = json!({"retired":true,"previousInputCleared":true,
                "repairDraft":if to.label=="Beta" {"restored"}else{"absent"}});
        }
        println!("MAGS_SWITCH {}", result);
    }
    Ok(())
}
