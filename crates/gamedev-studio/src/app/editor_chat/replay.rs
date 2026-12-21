//! Two local Studios in fresh, empty folders. The engine handoff is explicit.
//! Field input and preview controls use the actual GPUI window. This lab never
//! sends a request, starts Codex, attaches Unity or applies an edit.
use super::*;
mod events;
mod journal;
mod projects;
mod outputs;
mod restore;
use crate::app::{editor::shortcuts::Command, nav::meta};
use anyhow::{ensure, Context as _, Result};
use gpui::{
    AppContext, AsyncApp, Div, EntityInputHandler, Keystroke, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PlatformInput, Stateful, WeakEntity,
};
use serde_json::json;
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use studio_core::{config::StudioConfig, engine::Studio};

fn enabled() -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("thread-switch")
}

pub(super) fn refuse_dispatch() -> bool {
    if enabled() {
        eprintln!("MAGS_THREAD_BLOCKED");
        return true;
    }
    false
}

pub(super) fn mark(
    name: &'static str,
    view: Stateful<Div>,
    cx: &Context<StudioApp>,
) -> Stateful<Div> {
    if !enabled() {
        return view;
    }
    let weak = cx.weak_entity();
    view.relative().child(
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, w, cx| {
                if bounds.size.width > px(5.)
                    && bounds.size.height > px(5.)
                    && w.content_mask().bounds.contains(&bounds.center())
                {
                    if let Some(app) = weak.upgrade() {
                        app.read(cx)
                            .editor
                            .lab_targets
                            .borrow_mut()
                            .insert(name, bounds);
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

fn check_root(root: &Path, pristine: bool) -> Result<()> {
    ensure!(
        root.canonicalize()? == root
            && enabled()
            && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
            && std::env::var("GIT_ALLOW_PROTOCOL").as_deref() == Ok(""),
        "Unmarked test environment"
    );
    for name in [".mags-disposable", ".mags-thread-fixture"] {
        let m = root.join(name).symlink_metadata()?;
        ensure!(m.is_file() && m.len() == 0, "Wrong disposable marker");
    }
    ensure!(
        root.join("Assets").symlink_metadata()?.is_dir()
            && root.join("Assets").read_dir()?.next().is_none(),
        "Expected empty disposable Assets"
    );
    if pristine {
        ensure!(root.read_dir()?.count() == 3, "New fixture required");
    }
    for name in [
        "ProjectSettings",
        ".git",
        ".mags-workspace.json",
        "Library/AgentBridge/heartbeat.json",
    ] {
        ensure!(
            root.join(name)
                .symlink_metadata()
                .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound),
            "Unexpected project or Editor"
        );
    }
    let inbox = ec::inbox_dir(root);
    if inbox.exists() {
        ensure!(
            inbox.read_dir()?.next().is_none(),
            "Unexpected Chat dispatch"
        );
    }
    Ok(())
}

struct Fixture {
    owner: Arc<Studio>,
    label: &'static str,
    stream: ec::StreamWriter,
}

async fn open(home: &Path, label: &'static str) -> Result<Fixture> {
    let root = home.join(label).join("Pier");
    ensure!(
        home.canonicalize()? == home
            && matches!(label, "Alpha" | "Beta")
            && studio_core::config::studio_config_dir() == Some(home.join("prefs/gamedev-studio"))
            && studio_core::config::studio_data_dir() == Some(home.join("data/gamedev-studio"))
    );
    check_root(&root, true)?;
    let mut history = ChatHistory::default();
    let first = history.conversation_mut("primary", "Lantern rig", 20);
    first.thread_id = Some(format!("{label}-thread"));
    first.messages = vec![
        ChatMessage {
            id: "fixture-ready".into(),
            role: ChatRole::Assistant,
            state: MsgState::Ready,
            mode: ChatMode::Edit,
            idea: Some("fixture-edit".into()),
            text: format!("{label} · Edit ready for review"),
            ..Default::default()
        },
        ChatMessage {
            id: "fixture-stream".into(),
            role: ChatRole::Assistant,
            state: MsgState::Streaming,
            ..Default::default()
        },
    ];
    history.conversation_mut("second", "Material notes", 10);
    history.save(&root)?;
    let mut stream = ec::StreamWriter::new(&root, "primary", "fixture-stream", MsgState::Streaming);
    stream.set_text(&format!("{label} · Inspecting lights"));
    stream.flush(true)?;
    let mut cfg = StudioConfig::default();
    cfg.blender.host.clear();
    cfg.harness.notifications = false;
    let (tx, _rx) = studio_core::events::channel();
    let owner = Studio::open(&root, cfg, tx).await?;
    Ok(Fixture {
        owner,
        label,
        stream,
    })
}

impl StudioApp {
    pub(in crate::app) fn check_thread_switch(&mut self, cx: &mut Context<Self>) {
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let hub = home.join("ThreadLab");
        if !self.home_lab_empty()
            || self.output_root().as_ref() != Some(&hub)
            || check_root(&hub, true).is_err()
        {
            eprintln!("MAGS_THREAD_FAILED unsafe entry");
            cx.quit();
            return;
        }
        let open_pair = self.backend.rt.spawn(async move {
            let a = open(&home, "Alpha").await?;
            match open(&home, "Beta").await {
                Ok(b) => Ok((a, b)),
                Err(err) => {
                    a.owner.shutdown().await;
                    Err(err)
                }
            }
        });
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Ok(Ok((mut a, b))) = open_pair.await {
                let result = run(&this, cx, &hub, &mut a, &b).await;
                let closed = this.update(cx, |s, _| {
                    let mut active = s.backend.studio.lock().unwrap();
                    if active.as_ref().is_some_and(|current| {
                        Arc::ptr_eq(current, &a.owner) || Arc::ptr_eq(current, &b.owner)
                    }) {
                        active.take();
                    }
                    let backend = s.backend.clone();
                    s.backend.rt.spawn(async move {
                        if events::enabled() {
                            events::cleanup(&backend, &a, &b).await;
                        } else {
                            a.owner.shutdown().await;
                            b.owner.shutdown().await;
                        }
                    })
                });
                match (result, closed) {
                    (result, Ok(task)) => {
                        let ended = task.await.is_ok();
                        match result {
                            Err(err) => eprintln!("MAGS_THREAD_FAILED {err}"),
                            Ok(()) if ended => println!("MAGS_THREAD_DONE"),
                            _ => eprintln!("MAGS_THREAD_FAILED shutdown"),
                        }
                    }
                    _ => eprintln!("MAGS_THREAD_FAILED teardown"),
                }
            } else {
                eprintln!("MAGS_THREAD_FAILED opening isolated Studios");
            }
            cx.update(|cx| cx.quit());
        }));
    }
}

fn owns(s: &StudioApp, f: &Fixture) -> bool {
    (s.backend.config().projects.is_empty() || events::picker::paired_fixture(s))
        && s.workspace_ui.owns_draft(&f.owner)
        && s.backend
            .studio()
            .is_some_and(|cur| Arc::ptr_eq(&cur, &f.owner))
}

async fn wait(cx: &AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await;
}

struct Lab<'a> {
    this: &'a WeakEntity<StudioApp>,
    hub: &'a Path,
    window: gpui::AnyWindowHandle,
}

impl Lab<'_> {
    async fn switch(
        &self,
        cx: &mut AsyncApp,
        from: Option<&Fixture>,
        to: &Fixture,
        first: bool,
    ) -> Result<()> {
        check_root(&to.owner.paths.root, false)?;
        let stale = self.this.update(cx, |s, cx| -> Result<_> {
            ensure!(s.offline_lab_window(self.hub) == Some(self.window));
            if let Some(previous) = from {
                ensure!(owns(s, previous));
            } else {
                ensure!(s.home_lab_empty());
            }
            let old = Arc::downgrade(&s.chat_ui.controls);
            *s.backend.studio.lock().unwrap() = Some(to.owner.clone());
            // The prior page still exists until the next render.
            ensure!(
                s.chat_root().is_none(),
                "Old controls still own the new Studio"
            );
            cx.notify();
            Ok(old)
        })??;
        let start = Instant::now();
        loop {
            wait(cx, 120).await;
            ensure!(
                start.elapsed() < Duration::from_secs(6),
                "No project switch"
            );
            if self.this.update(cx, |s, _| owns(s, to))? {
                break;
            }
        }
        self.this.update(cx, |s, cx| -> Result<()> {
            ensure!(
                owns(s, to)
                    && s.offline_lab_window(self.hub) == Some(self.window)
                    && (from.is_none() || !stale.ptr_eq(&Arc::downgrade(&s.chat_ui.controls))),
                "Stale session binding"
            );
            if first {
                ensure!(
                    s.prompt.read(cx).text.is_empty()
                        && s.nav.modules.steps().is_empty()
                        && s.nav.notes.is_empty()
                        && s.backlog_input.read(cx).text.is_empty()
                );
                s.prompt.update(cx, |p, _| p.text = to.label.to_owned());
                s.backlog_input
                    .update(cx, |p, _| p.text = format!("Queue {}", to.label));
                for tab in [Tab::Lighting, Tab::Levels] {
                    s.nav.modules.add(tab);
                    let id = s.nav.modules.steps().last().context("Missing draft step")?.id;
                    let note = cx.new(|cx| {
                        let mut note = TextInput::new(cx, "Instructions", false);
                        note.text = format!("{} {}", to.label, meta(tab).label);
                        note
                    });
                    s.nav.notes.insert(id, note);
                }
                if to.label == "Alpha" {
                    s.nav.modules.earlier(Tab::Levels);
                }
            }
            s.editor_command(Command::Page(Tab::Chat), cx);
            cx.notify();
            Ok(())
        })??;
        wait(cx, 300).await;
        Ok(())
    }

    fn observe(
        &self,
        cx: &mut AsyncApp,
        f: &Fixture,
        step: &str,
        section: &str,
        text: &str,
        armed: bool,
    ) -> Result<Entity<TextInput>> {
        self.this.update(cx, |s, cx| -> Result<_> {
            let root = &f.owner.paths.root;
            check_root(root, false)?;
            let ui = &s.chat_ui;
            ensure!(
                owns(s, f) && s.offline_lab_window(self.hub) == Some(self.window)
                    && s.chat_root().as_ref() == Some(root)
                    && ui.draft.conversation.as_deref() == Some(section)
                    && ui.draft.mode == ChatMode::Ask && ui.confirm_apply.is_some() == armed,
                "Wrong owner, thread, mode or confirmation at {step}"
            );
            let field = ui.input.clone().context("Missing chat field")?;
            ensure!(
                field.read(cx).text == text && !field.read(cx).composition_pending(),
                "Draft changed at {step}"
            );
            let order = if f.label == "Alpha" {
                [Tab::Levels, Tab::Lighting]
            } else {
                [Tab::Lighting, Tab::Levels]
            };
            let goal = s.draft_request(&s.prompt.read(cx).text, cx);
            ensure!(
                s.prompt.read(cx).text == f.label
                    && s.backlog_input.read(cx).text == format!("Queue {}", f.label)
                    && s.nav.modules.steps() == order && s.nav.notes.len() == 2
                    && order.iter().all(|t| {
                        let title = meta(*t).label;
                        goal.contains(&format!("{title} instructions: {} {title}", f.label))
                    }),
                "Ordered draft crossed projects at {step}"
            );
            let primary = ui.history.conversation("primary").context("Missing saved thread")?;
            let stream = session::stream_for(root, "primary", "fixture-stream").context("Missing reply")?;
            ensure!(
                primary.thread_id.as_deref() == Some(format!("{}-thread", f.label).as_str())
                    && primary.messages.iter().any(|m| m.id == "fixture-stream" && m.state.is_pending())
                    && stream.text == f.stream.state.text && stream.state == MsgState::Streaming
                    && stream.seq == f.stream.state.seq,
                "Wrong saved or streaming thread at {step}"
            );
            println!(
                "MAGS_THREAD {}",
                json!({"step":step,"project":f.label,"thread":section,"characters":text.chars().count(),
                       "confirmed":armed,"steps":order.map(|t|meta(t).id),"sequence":stream.seq})
            );
            Ok(field)
        })?
    }

    async fn click(&self, cx: &mut AsyncApp, f: &Fixture, name: &'static str) -> Result<()> {
        self.click_on(cx, f, name, Tab::Chat).await
    }

    async fn click_on(
        &self,
        cx: &mut AsyncApp,
        f: &Fixture,
        name: &'static str,
        tab: Tab,
    ) -> Result<()> {
        let start = Instant::now();
        let at = loop {
            ensure!(
                start.elapsed() < Duration::from_secs(5),
                "No fresh visible {name} control"
            );
            self.this.update(cx, |s, cx| {
                s.editor.lab_targets.borrow_mut().clear();
                cx.notify();
            })?;
            wait(cx, 180).await;
            if let Some(hit) = self.this.update(cx, |s, _| {
                (owns(s, f) && s.offline_lab_window(self.hub) == Some(self.window) && s.tab == tab)
                    .then(|| s.editor.lab_targets.borrow().get(name).copied())
                    .flatten()
            })? {
                break hit.center();
            }
        };
        cx.update_window(self.window, |_, w, cx| -> Result<()> {
            let size = w.viewport_size();
            ensure!(
                w.is_window_active()
                    && cx.active_window() == Some(self.window)
                    && at.x > px(0.)
                    && at.y > px(0.)
                    && at.x < size.width
                    && at.y < size.height
                    && !w.modifiers().modified()
                    && w.pending_input().is_none(),
                "Unexpected window for {name}"
            );
            if name.starts_with("thread-") {
                println!("MAGS_THREAD_CLICK {name}");
            } else {
                println!("MAGS_PROJECTS click {name}");
            }
            w.dispatch_event(
                PlatformInput::MouseMove(MouseMoveEvent {
                    position: at,
                    pressed_button: None,
                    modifiers: Default::default(),
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position: at,
                    button: MouseButton::Left,
                    modifiers: Default::default(),
                    click_count: 1,
                    first_mouse: false,
                }),
                cx,
            );
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    position: at,
                    button: MouseButton::Left,
                    modifiers: Default::default(),
                    click_count: 1,
                }),
                cx,
            );
            Ok(())
        })??;
        wait(cx, 250).await;
        Ok(())
    }

    async fn edit(
        &self,
        cx: &mut AsyncApp,
        f: &Fixture,
        field: &Entity<TextInput>,
        value: &'static str,
    ) -> Result<()> {
        ensure!(self.this.update(cx, |s, _| owns(s, f)
            && s.chat_ui.input.as_ref() == Some(field)
            && s.tab == Tab::Chat
            && s.offline_lab_window(self.hub) == Some(self.window))?);
        cx.update_window(self.window, |_, w, cx| -> Result<()> {
            ensure!(
                w.is_window_active()
                    && cx.active_window() == Some(self.window)
                    && w.pending_input().is_none()
                    && !w.modifiers().modified()
                    && !field.read(cx).composition_pending()
            );
            let handle = field.read(cx).focus_handle();
            w.focus(&handle, cx);
            ensure!(handle.is_focused(w));
            if value.starts_with("ctrl-") {
                println!("MAGS_THREAD_KEY {value}");
                w.dispatch_keystroke(Keystroke::parse(value).unwrap(), cx);
            } else {
                field.update(cx, |f, cx| f.replace_text_in_range(None, value, w, cx));
            }
            Ok(())
        })??;
        wait(cx, 200).await;
        Ok(())
    }
}

async fn run(
    this: &WeakEntity<StudioApp>,
    cx: &mut AsyncApp,
    hub: &Path,
    a: &mut Fixture,
    b: &Fixture,
) -> Result<()> {
    let hold = std::env::var("MAGS_THREAD_HOLD_MS")?.parse::<u64>()?;
    ensure!(hold <= 3500);
    let start = Instant::now();
    let window = loop {
        ensure!(
            start.elapsed() < Duration::from_secs(10),
            "No offline editor window"
        );
        if let Some(w) = this.update(cx, |s, _| s.offline_lab_window(hub))? {
            break w;
        }
        wait(cx, 100).await;
    };
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
    })?;
    let lab = Lab { this, hub, window };
    if std::env::var_os("MAGS_WORKSPACE_JOURNAL").is_some(){
        return journal::run(&lab,cx,a,b,hold).await;
    }
    if std::env::var_os("MAGS_THREAD_RESTORE").is_some(){
        return restore::run(&lab,cx,a,b,hold).await;
    }
    lab.switch(cx, None, a, true).await?;
    let first = lab.observe(cx, a, "alpha-start", "primary", "", false)?;
    lab.edit(cx, a, &first, "First unsent").await?;
    lab.observe(cx, a, "alpha-draft", "primary", "First unsent", false)?;
    lab.click(cx, a, "thread-arm").await?;
    lab.observe(cx, a, "alpha-question", "primary", "First unsent", true)?;
    lab.switch(cx, Some(a), b, true).await?;
    let second = lab.observe(cx, b, "beta-start", "primary", "", false)?;
    ensure!(first != second);
    // Simulate a background stream update, plus a newer *different*
    // conversation. Restoring Alpha must still reopen the selected thread.
    a.stream.set_text("Alpha · Inspection continued");
    a.stream.flush(true)?;
    let mut history = ChatHistory::load(&a.owner.paths.root);
    history
        .conversation_mut("second", "Material notes", 30)
        .updated_ms = 30;
    history.save(&a.owner.paths.root)?;
    lab.edit(cx, b, &second, "Second unsent").await?;
    lab.observe(cx, b, "beta-draft", "primary", "Second unsent", false)?;
    lab.click(cx, b, "thread-second").await?;
    let other = lab.observe(cx, b, "beta-other", "second", "", false)?;
    ensure!(other != second);
    lab.edit(cx, b, &other, "Other thread").await?;
    lab.observe(cx, b, "beta-typed", "second", "Other thread", false)?;
    lab.edit(cx, b, &other, "ctrl-z").await?;
    lab.observe(cx, b, "beta-undo", "second", "", false)?;
    lab.edit(cx, b, &other, "ctrl-shift-z").await?;
    lab.observe(cx, b, "beta-redo", "second", "Other thread", false)?;
    lab.switch(cx, Some(b), a, false).await?;
    let back = lab.observe(cx, a, "alpha-return", "primary", "First unsent", false)?;
    ensure!(back != first && back != other);
    lab.edit(cx, a, &back, "ctrl-z").await?;
    lab.observe(cx, a, "alpha-history", "primary", "First unsent", false)?;
    wait(cx, hold).await;
    lab.switch(cx, Some(a), b, false).await?;
    lab.observe(cx, b, "beta-return", "second", "Other thread", false)?;
    lab.click(cx, b, "thread-primary").await?;
    lab.observe(cx, b, "beta-original", "primary", "Second unsent", false)?;
    if events::enabled() {
        events::run(&lab, cx, a, b).await?;
    } else if std::env::var("MAGS_PROJECTS_CHECK").as_deref() == Ok("1") {
        lab.project_history(cx, a, b, hold).await?;
    }
    if std::env::var_os("MAGS_THREAD_OUTPUTS").is_some() {
        outputs::run(&lab, cx, a, b, hold).await?;
    }
    wait(cx, hold).await;
    Ok(())
}
