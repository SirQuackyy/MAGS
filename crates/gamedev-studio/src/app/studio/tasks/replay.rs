//! Opt-in, disconnected native task navigation on a newly created fixture.
use super::*;
use crate::app::editor::shortcuts::Command;
use anyhow::{ensure, Context as _, Result};
use gpui::{
    AppContext, AsyncApp, Keystroke, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PlatformInput, WeakEntity,
};
use serde_json::json;
use std::{
    path::Path,
    time::{Duration, Instant},
};
mod fixture;
mod recorded_tool;
mod recorded_capture;
mod retry_check;
use fixture::Fixture;

pub(super) fn mark_action(
    action: &Action,
    view: Stateful<Div>,
    cx: &Context<StudioApp>,
) -> Stateful<Div> {
    let target = match action {
        Action::Cursor => "cursor",
        Action::Check(_) => "inputs",
        Action::Graph => "graph",
        Action::History(_, _) => "timeline",
        Action::Toggle(id) if id == "light" => "row-light",
        _ => return view,
    };
    mark(target, view, cx)
}

pub(in crate::app) fn mark(
    name: &'static str,
    view: Stateful<Div>,
    cx: &Context<StudioApp>,
) -> Stateful<Div> {
    if std::env::var("MAGS_CHECK_INPUT").as_deref() != Ok("workflow-tasks") {
        return view;
    }
    let weak = cx.weak_entity();
    // Do not override absolute positioning on DAG nodes.
    view.child(
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, w, cx| {
                if let Some(app) = weak.upgrade() {
                    let s = app.read(cx);
                    let mut targets = s.editor.lab_targets.borrow_mut();
                    let mask = w.content_mask().bounds;
                    if bounds.size.width > px(8.)
                        && bounds.size.height > px(8.)
                        && mask.contains(&bounds.center())
                    {
                        targets.insert(name, bounds);
                    }
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

impl StudioApp {
    pub(in crate::app) fn check_workflow_tasks(&mut self, cx: &mut Context<Self>) {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let lab = home.join(if recorded_capture::enabled() { "Pier" } else { "TaskLab" });
        if !self.home_lab_empty()
            || self.output_root().as_ref() != Some(&lab)
            || fixture::check(&lab, true).is_err()
        {
            eprintln!("MAGS_FLOW_FAILED unsafe entry");
            cx.quit();
            return;
        }
        let task = self.backend.rt.spawn(fixture::open(home));
        self._tasks.push(cx.spawn(async move |app, cx| {
            match task.await {
                Ok(Ok(fixture)) => {
                    let result = run(&app, cx, &fixture, &lab).await;
                    let closed = app.update(cx, |s, _| {
                        let mut current = s.backend.studio.lock().unwrap();
                        if current
                            .as_ref()
                            .is_some_and(|c| Arc::ptr_eq(c, &fixture.studio))
                        {
                            current.take();
                        }
                        let backend = s.backend.clone();
                        s.backend.rt.spawn(async move {
                            if (recorded_tool::enabled() || recorded_capture::enabled()) && backend.engines.active().is_some_and(|active| Arc::ptr_eq(&active, &fixture.studio)) {
                                backend.engines.shutdown_all().await;
                            } else {
                                fixture.studio.shutdown().await;
                            }
                        })
                    });
                    let done = if let Ok(job) = closed {
                        job.await.is_ok()
                    } else {
                        false
                    };
                    match result {
                        Err(e) => eprintln!("MAGS_FLOW_FAILED {e}"),
                        Ok(()) if done => println!("MAGS_FLOW_DONE"),
                        Ok(()) => eprintln!("MAGS_FLOW_FAILED teardown"),
                    }
                }
                Ok(Err(e)) => eprintln!("MAGS_FLOW_FAILED fixture · {e}"),
                Err(_) => eprintln!("MAGS_FLOW_FAILED worker"),
            }
            cx.update(|cx| cx.quit());
        }));
    }
}

async fn wait(cx: &AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

struct Lab<'a> {
    app: &'a WeakEntity<StudioApp>,
    hub: &'a Path,
    f: &'a Fixture,
    window: gpui::AnyWindowHandle,
}

impl Lab<'_> {
    fn check(&self, s: &StudioApp) -> Result<()> {
        let (recorded_tab, recorded_id) = recorded_tool::route();
        ensure!(
            (s.tab == Tab::Blueprint || recorded_tool::enabled() && s.tool_is_open(recorded_tab, recorded_id)
                || recorded_capture::enabled() && s.tab == Tab::Review)
                && s.backend.config().projects.is_empty()
                && s.offline_lab_window(self.hub) == Some(self.window)
                && s.model.selected_idea.as_ref() == Some(&self.f.id)
                && s.workspace_ui.owns_draft(&self.f.studio)
                && s.backend
                    .studio()
                    .is_some_and(|studio| Arc::ptr_eq(&studio, &self.f.studio)),
            "Wrong project, workflow or window"
        );
        Ok(())
    }

    fn observe(&self, cx: &mut AsyncApp, step: &str, selected: &str, graph: bool) -> Result<()> {
        self.app.update(cx, |s, _| -> Result<()> {
            self.check(s)?;
            let state = s.nav.workflow_inspector.0.as_ref();
            ensure!(
                s.nav.show_graph == graph && state.map_or("", |i| i.task.as_str()) == selected,
                "Unexpected graph or selection at {step}"
            );
            if let Some(item) = state {
                ensure!(item.view.owner(s).is_some() && item.view.current(&self.f.studio));
                let gate = item.view.rows.gate();
                ensure!(
                    !gate.warning
                        && gate.qa.is_some_and(|q| q.id == "qa")
                        && gate.text == "Final QA · 1 of 2 prerequisites complete · Pending",
                    "Wrong final QA evidence"
                );
            }
            let timeline = s
                .timeline_ui
                .at_workflow_task(&self.f.id, "light", "light-thread");
            ensure!(
                timeline == (step == "timeline"),
                "Wrong task history at {step}"
            );
            println!(
                "MAGS_FLOW_STATE {}",
                json!({"step":step,"selected":selected,"graph":graph,
                "timeline":timeline,"qa":state.map(|i|i.view.rows.gate().text)})
            );
            Ok(())
        })?
    }

    async fn click(&self, cx: &mut AsyncApp, target: &'static str) -> Result<()> {
        self.click_at(cx, target, |bounds| bounds.center()).await
    }

    async fn click_at(
        &self,
        cx: &mut AsyncApp,
        target: &'static str,
        position: impl FnOnce(gpui::Bounds<gpui::Pixels>) -> gpui::Point<gpui::Pixels>,
    ) -> Result<()> {
        let mut hit = None;
        for pass in 0..18 {
            self.app.update(cx, |s, cx| -> Result<()> {
                self.check(s)?;
                s.editor.lab_targets.borrow_mut().clear();
                if matches!(target, "recorded-open-tool" | "recorded-open-capture") {
                    let scroll = &s.nav.sections.scroll;
                    scroll.set_offset(point(px(0.), (-scroll.max_offset().y + px(82.) * pass as f32).min(px(0.))));
                } else if pass == 0 {
                    s.nav.sections.scroll.set_offset(Default::default());
                } else if pass >= 3 {
                    let handle = &s.nav.sections.scroll;
                    let next = handle.offset().y - px(82.);
                    handle.set_offset(point(px(0.), next));
                }
                cx.notify();
                Ok(())
            })??;
            wait(cx, 175).await;
            hit = self.app.update(cx, |s, _| -> Result<_> {
                self.check(s)?;
                Ok(s.editor.lab_targets.borrow().get(target).copied())
            })??;
            if hit.is_some() {
                break;
            }
        }
        let bounds = hit.with_context(|| format!("No visible {target} control"))?;
        let position = position(bounds);
        ensure!(bounds.contains(&position), "Click outside {target}");
        cx.update_window(self.window, |_, w, cx| -> Result<()> {
            let size = w.viewport_size();
            ensure!(
                w.is_window_active()
                    && cx.active_window() == Some(self.window)
                    && w.pending_input().is_none()
                    && !w.modifiers().modified()
                    && position.x > px(0.)
                    && position.y > px(0.)
                    && position.x < size.width
                    && position.y < size.height
            );
            println!("MAGS_FLOW_CLICK {target}");
            w.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position,
                    pressed_button: None,
                    modifiers: Default::default(),
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position,
                    button: MouseButton::Left,
                    click_count: 1,
                    first_mouse: false,
                    modifiers: Default::default(),
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    position,
                    button: MouseButton::Left,
                    click_count: 1,
                    modifiers: Default::default(),
                }),
                cx,
            );
            Ok(())
        })??;
        wait(cx, 205).await;
        Ok(())
    }

    async fn key(&self, cx: &mut AsyncApp, key: &'static str) -> Result<()> {
        let focus = self.app.update(cx, |s, _| -> Result<_> {
            self.check(s)?;
            if retry_check::enabled() {
                s.nav
                    .workflow_inspector
                    .2
                    .as_ref()
                    .map(|card| card.back.clone())
                    .context("Missing review")
            } else {
                s.nav
                    .workflow_inspector
                    .1
                    .get()
                    .cloned()
                    .context("Missing task cursor")
            }
        })??;
        cx.update_window(self.window, |_, w, cx| -> Result<()> {
            ensure!(
                focus.is_focused(w)
                    && w.is_window_active()
                    && cx.active_window() == Some(self.window)
                    && w.pending_input().is_none()
                    && !w.modifiers().modified(),
                "Wrong focus before {key}"
            );
            println!("MAGS_FLOW_KEY {key}");
            w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            Ok(())
        })??;
        wait(cx, 170).await;
        Ok(())
    }

    async fn receipt(&self, cx: &mut AsyncApp, task: &str) -> Result<()> {
        let begin = Instant::now();
        loop {
            ensure!(
                begin.elapsed() < Duration::from_secs(8),
                "Missing {task} result"
            );
            let ready = self.app.update(cx, |s, _| -> Result<_> {
                self.check(s)?;
                let Some(item) = s.nav.workflow_inspector.0.as_ref() else {
                    anyhow::bail!("No task")
                };
                ensure!(item.task == task && item.view.current(&self.f.studio));
                let Some((_, result)) = item.checked.as_ref().and_then(|v| v.result.as_ref())
                else {
                    return Ok(false);
                };
                match result {
                    Ok(lines) if task == "light" => {
                        ensure!(
                            lines
                                == &[
                                    format!("Plan base · {}", self.f.base),
                                    format!("Input snapshot · {}", self.f.merged),
                                    format!("base · {} merged as {}", self.f.output, self.f.merged)
                                ],
                            "Receipt disagrees with actual fixture parents"
                        );
                        println!("MAGS_FLOW_AUDIT {}", json!({"task":task,"lines":lines}));
                    }
                    Err(error)
                        if task == "qa"
                            && error == "No input snapshot yet. Check the prerequisites below." =>
                    {
                        println!("MAGS_FLOW_AUDIT {}", json!({"task":task,"missing":true}));
                    }
                    _ => anyhow::bail!("Unexpected input inspection at {task}"),
                }
                Ok(true)
            })??;
            if ready {
                return Ok(());
            }
            wait(cx, 120).await;
        }
    }
}

async fn run(
    app: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    f: &Fixture,
    hub: &Path,
) -> Result<()> {
    let hold = std::env::var("MAGS_WORKFLOW_HOLD_MS")?.parse::<u64>()?;
    ensure!(hold <= 3500);
    let start = Instant::now();
    let window = loop {
        ensure!(
            start.elapsed() < Duration::from_secs(10),
            "No offline window"
        );
        if let Some(w) = app.update(cx, |s, _| s.offline_lab_window(hub))? {
            break w;
        }
        wait(cx, 120).await;
    };
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
    })?;
    app.update(cx, |s, cx| -> Result<()> {
        ensure!(s.home_lab_empty());
        *s.backend.studio.lock().unwrap() = Some(f.studio.clone());
        cx.notify();
        Ok(())
    })??;
    let lab = Lab {
        app,
        hub,
        f,
        window,
    };
    let start = Instant::now();
    loop {
        ensure!(
            start.elapsed() < Duration::from_secs(7),
            "No active project"
        );
        if app.update(cx, |s, _| s.workspace_ui.owns_draft(&f.studio))? {
            break;
        }
        wait(cx, 120).await;
    }
    app.update(cx, |s, cx| {
        s.model.selected_idea = Some(f.id.clone());
        s.editor_command(Command::Page(Tab::Blueprint), cx);
        cx.notify();
    })?;
    wait(cx, 380).await;
    if retry_check::enabled() {
        return retry_check::run(&lab, cx, hold).await;
    }
    if recorded_tool::enabled() {
        return recorded_tool::run(&lab, cx, hold).await;
    }
    if recorded_capture::enabled() {
        return recorded_capture::run(&lab, cx, hold).await;
    }
    lab.observe(cx, "start", "", false)?;
    lab.click(cx, "cursor").await?;
    lab.observe(cx, "cursor", "light", false)?;
    for (key, task) in [
        ("shift-down", "light"),
        ("down", "qa"),
        ("left", "light"),
        ("right", "qa"),
        ("end", "base"),
        ("up", "qa"),
        ("home", "light"),
        ("escape", ""),
        ("enter", "light"),
        ("down", "qa"),
    ] {
        lab.key(cx, key).await?;
        lab.observe(cx, key, task, false)?;
    }
    lab.click(cx, "inputs").await?;
    lab.receipt(cx, "qa").await?;
    lab.observe(cx, "missing", "qa", false)?;
    lab.click(cx, "graph").await?;
    lab.observe(cx, "graph", "qa", true)?;
    lab.click(cx, "graph-base").await?;
    lab.observe(cx, "graph-select", "base", true)?;
    wait(cx, hold).await;
    lab.click(cx, "graph").await?;
    lab.observe(cx, "table", "base", false)?;
    lab.click(cx, "row-light").await?;
    lab.observe(cx, "row", "light", false)?;
    app.update(cx, |s, _| -> Result<()> {
        lab.check(s)?;
        let source = s
            .nav
            .workflow_inspector
            .0
            .as_ref()
            .context("Missing task")?
            .view
            .clone();
        let saved = s.model.selected_idea.replace("unrelated-workflow".into());
        let refused = source.owner(s).is_none();
        s.model.selected_idea = saved;
        ensure!(
            refused && source.owner(s).is_some(),
            "Stale painted owner accepted"
        );
        println!("MAGS_FLOW_GUARD changed-selection");
        Ok(())
    })??;
    lab.click(cx, "inputs").await?;
    lab.receipt(cx, "light").await?;
    lab.observe(cx, "verified", "light", false)?;
    wait(cx, hold).await;
    lab.click(cx, "timeline").await?;
    lab.observe(cx, "timeline", "light", false)?;
    fixture::check(&f.studio.paths.root, false)?;
    Ok(())
}
