//! Opt-in Mac lab. Drive only GPUI's owning windows and sample actual monitor
//! content at paint. No OS input, external calls, or live project connection.
use super::*;
use floating::Group::{GamePreview, ScenePreview};
use gpui::{AnyWindowHandle as Handle, AsyncApp, WeakEntity};
use moves::Move;
use std::{cell::RefCell, fs};

const NAME: &str = "Two screens";
const PREFS: &str = "Library/Preferences/gamedev-studio";
const GROUPS: [Group; 2] = [ScenePreview, GamePreview];
// Distinct logical content sizes, both smaller than the default 850 x 530.
// Cold startup and named restore must recover them without another resize.
const SIZES: [[f32; 2]; 2] = [[742., 454.], [644., 388.]];

unsafe extern "C" {
    fn mags_preview_replay_foreground() -> std::ffi::c_int;
}

const STARTUP_MS: u128 = 3000;

pub(super) fn app_focus() -> Result<i32> {
    // SAFETY: the macOS-only debug driver and all window updates run on
    // GPUI's main thread. The observer takes no arguments or Rust pointers.
    let state = unsafe { mags_preview_replay_foreground() };
    ensure!((0..=2).contains(&state), "application lost foreground");
    Ok(state)
}

fn foreground() -> Result<()> {
    ensure!(app_focus()? == 1, "no active application key window");
    Ok(())
}

thread_local! {
    static PAINT: RefCell<Option<(Handle,Group,Value)>> = const {RefCell::new(None)};
}

impl Editor {
    pub(in crate::app::editor) fn preview_probe(
        &self,
        group: Group,
        title: &'static str,
        detail: &str,
        image: bool,
        zoom: f32,
        offset: [f32; 2],
    ) -> Option<gpui::AnyElement> {
        if self.lab.is_none()
            || std::env::var("MAGS_CHECK_INPUT").as_deref() != Ok("preview-windows")
        {
            return None;
        }
        let detail = detail.to_owned();
        Some(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, w, _| {
                    let size = [f32::from(bounds.size.width), f32::from(bounds.size.height)];
                    let origin = w.bounds().origin;
                    let viewport = w.viewport_size();
                    let receipt = json!({
                        "origin":[f32::from(origin.x),f32::from(origin.y)],
                        "viewport":[f32::from(viewport.width),f32::from(viewport.height)],
                        "title": title, "detail": detail, "image": image,
                        "size": size, "platform": w.window_title(), "zoom": zoom, "offset":offset
                    });
                    PAINT.with(|slot| slot.replace(Some((w.window_handle(), group, receipt))));
                },
            )
            .absolute()
            .inset_0()
            .size_full()
            .into_any_element(),
        )
    }
}

fn clean(root: &Path) -> bool {
    let prefs = root.join(PREFS);
    let absent = |p: &Path| {
        p.symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    };
    let local = |p: &Path| p.canonicalize().ok().as_deref() == Some(p);
    root.file_name().is_some_and(|n| n == "Project")
        && local(root)
        && root.parent() == std::env::var_os("HOME").as_deref().map(Path::new)
        && studio_core::config::studio_config_dir().as_deref() == Some(&prefs)
        && ["Library/Preferences", "Library/AgentBridge/shots"]
            .iter()
            .all(|p| local(&root.join(p)))
        && (absent(&prefs) || local(&prefs))
        && ["editor-layouts.json", "editor-named-layouts.json"]
            .iter()
            .all(|p| {
                let file = prefs.join(p);
                absent(&file)
                    || local(&file)
                        && file.is_file()
                        && file.metadata().is_ok_and(|m| m.len() < 16_384)
            })
        && [".mags-disposable", ".mags-preview-windows"]
            .iter()
            .all(|p| {
                root.join(p)
                    .symlink_metadata()
                    .is_ok_and(|m| m.is_file() && m.len() == 0)
            })
        && [
            "ProjectSettings",
            ".git",
            "Library/AgentBridge/heartbeat.json",
        ]
        .iter()
        .all(|p| absent(&root.join(p)))
        && root
            .join("Library/AgentBridge/shots/saved.png")
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && (8..=16 * 1024 * 1024).contains(&m.len()))
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && std::env::var("MAGS_CHECK_DRAW").as_deref() == Ok("1")
        && std::env::var("MAGS_EDITOR_START").as_deref() == Ok("lighting")
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("preview-windows")
}

impl StudioApp {
    pub(in crate::app::editor) fn check_preview_windows(&mut self, cx: &mut Context<Self>) {
        self._tasks.push(cx.spawn(async move |app, cx| {
            match run(app, cx).await {
                Ok(()) => println!("MAGS_VIEWS_DONE"),
                Err(e) => eprintln!("MAGS_VIEWS_ABORT {e}"),
            }
            cx.update(|cx| cx.quit());
        }));
    }
}

struct Lab {
    app: WeakEntity<StudioApp>,
    root: PathBuf,
    main: Handle,
    keys: Arc<AtomicU8>,
    hold: u64,
}

async fn delay(cx: &AsyncApp, ms: u64) {
    cx.background_executor()
        .timer(Duration::from_millis(ms))
        .await
}

impl Lab {
    fn guard(&self, s: &StudioApp) -> Result<()> {
        let e = &s.editor;
        ensure!(
            s.backend.studio().is_none()
                && e.lab.as_ref() == Some(&self.root)
                && clean(&self.root)
                && s.editor_visible()
                && s.tab == Tab::Lighting
                && e.mode == Mode::Studio
                && e.panel == Panel::Scene
                && e.windows.main == Some(self.main)
                && Arc::ptr_eq(&e.keys, &self.keys)
                && !e.connected
                && e.link.as_ref().is_some_and(|link| link.root == self.root)
                && e.peer.is_none()
                && e.picture.is_none()
                && e.game.is_none()
                && e.still.is_none()
                && e.cached.is_some()
                && !e.capture
                && e.keys.load(Ordering::Relaxed) == 0
                && e.camera_drag.is_none()
                && e.drag.is_none()
                && e.resizing.is_none()
                && e.windows.panes[..3].iter().all(Option::is_none)
                && e.layouts.windows.iter().flatten().all(Option::is_none),
            "project, session, input or layout changed"
        );
        Ok(())
    }

    fn handles(&self, cx: &mut AsyncApp) -> Result<[Option<Handle>; 2]> {
        ensure!(app_focus()? != 0, "external foreground");
        self.app.update(cx, |s, _| {
            self.guard(s)?;
            Ok(GROUPS.map(|g| {
                s.editor.windows.panes[g as usize]
                    .as_ref()
                    .map(|p| p.handle)
            }))
        })?
    }

    // This is the only startup grace period. Never order a window forward here.
    // Once AppKit has observed this process resigning, even a later return is fatal.
    async fn first_foreground(&self, cx: &mut AsyncApp, phase: &str) -> Result<()> {
        let start = Instant::now();
        loop {
            let elapsed = start.elapsed().as_millis();
            ensure!(elapsed <= STARTUP_MS, "no initial foreground window");
            if app_focus()? == 1 {
                let panes = self.handles(cx)?;
                if let Some(h) = cx.update(|app| app.active_window()) {
                    let owner = if h == self.main {
                        "main"
                    } else if panes[0] == Some(h) {
                        "scene"
                    } else if panes[1] == Some(h) {
                        "game"
                    } else {
                        anyhow::bail!("unowned initial key window");
                    };
                    if cx.update_window(h, |_, w, cx| {
                        w.is_window_active() && cx.active_window() == Some(h)
                    })? {
                        foreground()?;
                        println!(
                            "MAGS_VIEWS_FOREGROUND {}",
                            json!({
                                "phase":phase, "window":owner, "waitMs":elapsed as u64
                            })
                        );
                        return Ok(());
                    }
                }
            }
            delay(cx, 75).await;
        }
    }

    async fn focus(&self, cx: &mut AsyncApp, handle: Handle) -> Result<()> {
        let panes = self.handles(cx)?;
        let ours = |h| h == self.main || panes.contains(&Some(h));
        ensure!(ours(handle), "unowned window");
        // Never activate the application. Switch within it only if it owns
        // the current foreground window, with no retries after a blur.
        foreground()?;
        let active = cx
            .update(|app| app.active_window())
            .filter(|&h| ours(h))
            .ok_or_else(|| anyhow::anyhow!("external foreground"))?;
        ensure!(
            cx.update_window(active, |_, w, _| w.is_window_active())?,
            "foreground window is not key"
        );
        if active != handle {
            cx.update_window(handle, |_, w, cx| -> Result<()> {
                foreground()?;
                ensure!(
                    cx.active_window() == Some(active),
                    "focus changed before switch"
                );
                w.activate_window();
                Ok(())
            })??;
        }
        for _ in 0..24 {
            delay(cx, 75).await;
            ensure!(app_focus()? != 0, "lost foreground during switch");
            if cx.update_window(handle, |_, w, cx| {
                w.is_window_active() && cx.active_window() == Some(handle)
            })? {
                foreground()?;
                return Ok(());
            }
        }
        anyhow::bail!("owned window did not receive focus")
    }

    async fn main_input(&self, cx: &mut AsyncApp, task: &str, step: &'static str) -> Result<()> {
        delay(cx, 260).await;
        cx.update_window(self.main, |_, w, cx| -> Result<()> {
            foreground()?;
            ensure!(
                w.is_window_active()
                    && cx.active_window() == Some(self.main)
                    && w.pending_input().is_none()
                    && !w.modifiers().modified(),
                "main focus or composition"
            );
            let text = self.app.update(cx, |s, cx| -> Result<_> {
                self.guard(s)?;
                let form = s.editor.library.form.as_ref();
                let input = form.map(|f| &f.input).unwrap_or(&s.palette_input);
                let field = input.read(cx);
                ensure!(!field.composition_pending(), "IME");
                let focused = field.focus_handle().is_focused(w);
                match step {
                    "ctrl-k" => ensure!(
                        s.editor_unobstructed() && s.focus.is_focused(w),
                        "main focus"
                    ),
                    "layouts" | "palette-enter" => {
                        ensure!(s.palette_open && form.is_none() && focused, "palette focus");
                        if step == "layouts" {
                            return Ok(Some((input.clone(), "Manage layouts")));
                        }
                        ensure!(field.text == "Manage layouts", "palette query");
                    }
                    "name" | "tab" | "save" | "restore" => {
                        let f = form.ok_or_else(|| anyhow::anyhow!("no form"))?;
                        ensure!(
                            f.moves.is_none() && focused && f.error.is_none() && !s.palette_open,
                            "layout focus"
                        );
                        ensure!(
                            field.text == if step == "save" { NAME } else { "" },
                            "layout name"
                        );
                        if step == "name" {
                            return Ok(Some((input.clone(), NAME)));
                        }
                        if step == "restore" {
                            ensure!(
                                f.shelf
                                    .as_ref()
                                    .and_then(|s| s.rows.get(f.selected))
                                    .is_some_and(|r| r.name == NAME
                                        && r.previews.iter().all(Option::is_some)),
                                "wrong named layout"
                            );
                        }
                    }
                    "end" | "up" | "open" => {
                        let m = form
                            .and_then(|f| f.moves.as_ref())
                            .ok_or_else(|| anyhow::anyhow!("no move menu"))?;
                        ensure!(m.replay_focused(&s.editor, s.tab, w), "move menu focus");
                        if step == "open" {
                            let group = if task == "scene" {
                                ScenePreview
                            } else {
                                GamePreview
                            };
                            ensure!(
                                m.entries.get(m.selected) == Some(&Move::Window(group, true)),
                                "different menu choice"
                            );
                        }
                    }
                    _ => anyhow::bail!("unexpected operation"),
                }
                Ok(None)
            })??;
            if let Some((input, value)) = text {
                input.update(cx, |v, cx| v.replace_text_in_range(None, value, w, cx));
            } else {
                let key = match step {
                    "palette-enter" | "open" | "save" | "restore" => "enter",
                    k => k,
                };
                w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            }
            Ok(())
        })??;
        println!("MAGS_VIEWS_INPUT {task} {step}");
        Ok(())
    }

    async fn layout(&self, cx: &mut AsyncApp, task: &str) -> Result<()> {
        self.focus(cx, self.main).await?;
        for step in ["ctrl-k", "layouts", "palette-enter"] {
            self.main_input(cx, task, step).await?
        }
        let steps: &[&'static str] = match task {
            // End is Game on the fresh layout and Undo after opening Scene.
            "scene" | "game" => &["tab", "end", "up", "open"],
            "save" => &["name", "save"],
            "restore" => &["restore"],
            _ => anyhow::bail!("unrecognized layout action"),
        };
        for step in steps {
            self.main_input(cx, task, step).await?
        }
        Ok(())
    }

    async fn resize_once(
        &self,
        cx: &mut AsyncApp,
        handles: [Option<Handle>; 2],
        i: usize,
    ) -> Result<()> {
        let handle = handles[i].ok_or_else(|| anyhow::anyhow!("no monitor to resize"))?;
        self.focus(cx, handle).await?;
        ensure!(
            handles == self.handles(cx)?,
            "monitor replaced before resize"
        );
        let to = SIZES[i];
        let from = cx.update_window(handle, |_, w, cx| -> Result<_> {
            foreground()?;
            ensure!(
                w.is_window_active()
                    && cx.active_window() == Some(handle)
                    && w.pending_input().is_none()
                    && !w.modifiers().modified(),
                "resize without exclusive monitor focus"
            );
            let size = w.viewport_size();
            let from = [f32::from(size.width), f32::from(size.height)];
            ensure!(from == [850., 530.], "unexpected initial monitor size");
            w.resize(gpui::size(px(to[0]), px(to[1])));
            Ok(from)
        })??;
        // NSWindow applies setContentSize asynchronously. Only observe it here.
        let start = Instant::now();
        loop {
            delay(cx, 75).await;
            ensure!(
                handles == self.handles(cx)?,
                "monitor replaced during resize"
            );
            let settled = cx.update_window(handle, |_, w, cx| -> Result<_> {
                ensure!(
                    w.is_window_active() && cx.active_window() == Some(handle),
                    "lost foreground during resize"
                );
                let size = w.viewport_size();
                Ok([f32::from(size.width), f32::from(size.height)] == to)
            })??;
            if settled {
                break;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(3),
                "resize not observed"
            );
        }
        println!(
            "MAGS_VIEWS_RESIZE {}",
            json!({
                "window":format!("{:?}", GROUPS[i]), "from":from, "to":to
            })
        );
        Ok(())
    }

    async fn inspect(
        &self,
        cx: &mut AsyncApp,
        step: &str,
        expected: [bool; 2],
    ) -> Result<[Option<Handle>; 2]> {
        let start = Instant::now();
        let handles = loop {
            delay(cx, 100).await;
            let handles = self.handles(cx)?;
            if handles.map(|h| h.is_some()) == expected
                && cx.update(|a| a.windows().len())
                    == 1 + expected.into_iter().filter(|v| *v).count()
            {
                break handles;
            }
            ensure!(
                start.elapsed() < Duration::from_secs(6),
                "window counts at {step}"
            );
        };
        match step {
            "scene" => self.resize_once(cx, handles, 0).await?,
            "pair" => self.resize_once(cx, handles, 1).await?,
            _ => {}
        }
        // Allow the real bounds observer and 350 ms preference write to settle.
        delay(cx, 850).await;
        ensure!(handles == self.handles(cx)?, "replaced windows");
        let mut panes = [Value::Null, Value::Null];
        for (i, handle) in handles.into_iter().enumerate() {
            let Some(h) = handle else { continue };
            PAINT.with(|p| p.take());
            cx.update_window(h, |_, w, cx| {
                w.refresh();
                w.draw(cx).clear(cx);
            })?;
            let (owner, g, row) = PAINT
                .with(|p| p.take())
                .ok_or_else(|| anyhow::anyhow!("missing monitor paint"))?;
            ensure!(
                h == owner && g == GROUPS[i],
                "paint belongs to another window"
            );
            panes[i] = row;
        }
        let layout = self.app.update(cx, |s, _| -> Result<_> {
            self.guard(s)?;
            ensure!(
                s.editor_unobstructed() && !s.editor.library.open() && !s.palette_open,
                "unexpected overlay"
            );
            let e = &s.editor;
            ensure!(
                GROUPS.map(|g| e.layouts.placement(e.mode, g).is_some()) == expected,
                "wrong layout"
            );
            Ok(serde_json::from_str::<Value>(&serde_json::to_string(
                &e.layouts,
            )?)?)
        })??;
        let load = |file: &str| -> Result<Value> {
            let path = self.root.join(PREFS).join(file);
            if path.exists() {
                Ok(serde_json::from_slice(&fs::read(path)?)?)
            } else {
                Ok(Value::Null)
            }
        };
        let saved = load("editor-layouts.json")?;
        let named = load("editor-named-layouts.json")?;
        ensure!(
            saved == layout || (step == "initial" && saved.is_null()),
            "active preferences differ at {step}"
        );
        println!(
            "MAGS_VIEWS_STATE {}",
            json!({"step":step,"panes":panes,"layout":layout,"saved":saved,"named":named})
        );
        Ok(handles)
    }

    async fn input(&self, cx: &mut AsyncApp, group: Group, actions: &[&'static str]) -> Result<()> {
        let handle = self.handles(cx)?[group.preview_index().unwrap()]
            .ok_or_else(|| anyhow::anyhow!("monitor missing"))?;
        self.focus(cx, handle).await?;
        for &action in actions {
            delay(cx, 145).await;
            let (point, consumed) = cx.update_window(handle, |_, w, cx| -> Result<_> {
                foreground()?;
                ensure!(
                    w.is_window_active()
                        && cx.active_window() == Some(handle)
                        && w.pending_input().is_none()
                        && !w.modifiers().modified(),
                    "monitor inactive or composing"
                );
                self.app.update(cx, |s, _| -> Result<()> {
                    self.guard(s)?;
                    ensure!(
                        s.editor_unobstructed()
                            && s.editor.windows.panes[group as usize]
                                .as_ref()
                                .is_some_and(|p| p.handle == handle && p.focus.is_focused(w)),
                        "monitor focus"
                    );
                    Ok(())
                })??;
                let size = w.viewport_size();
                let position = gpui::point(size.width * 0.5, size.height * 0.5);
                let button = MouseButton::Left;
                let modifiers = Default::default();
                let consumed = match action {
                    "zoom" | "fit" => {
                        let dy = if action == "zoom" { 180. } else { -180. };
                        w.dispatch_event(
                            PlatformInput::Scroll(gpui::ScrollEvent {
                                position,
                                delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), px(dy))),
                                ..Default::default()
                            }),
                            cx,
                        );
                        None
                    }
                    "pan" => {
                        w.dispatch_event(
                            PlatformInput::MouseMove(gpui::MouseMoveEvent {
                                position: gpui::point(position.x + px(36.), position.y),
                                pressed_button: Some(button),
                                modifiers,
                            }),
                            cx,
                        );
                        None
                    }
                    "down" => {
                        w.dispatch_event(
                            PlatformInput::MouseDown(MouseDownEvent {
                                position,
                                button,
                                modifiers,
                                click_count: 1,
                                first_mouse: false,
                            }),
                            cx,
                        );
                        None
                    }
                    "up" => {
                        w.dispatch_event(
                            PlatformInput::MouseUp(MouseUpEvent {
                                position,
                                button,
                                modifiers,
                                click_count: 1,
                            }),
                            cx,
                        );
                        None
                    }
                    "release" => {
                        w.dispatch_event(
                            PlatformInput::KeyUp(gpui::KeyUpEvent {
                                keystroke: Keystroke::parse("w").unwrap(),
                            }),
                            cx,
                        );
                        None
                    }
                    "waiting-escape" => {
                        // Mimic a project change between owner publication and
                        // the editor tick. Retain the cached image to check that
                        // the unbound monitor withholds it while accepting Escape.
                        let journal = self.app.update(cx, |s, _| {
                            std::mem::take(&mut s.editor.journal)
                        })?;
                        PAINT.with(|slot| slot.take());
                        w.refresh();
                        w.draw(cx).clear(cx);
                        let paint = PAINT.with(|slot| slot.take());
                        let consumed = w.dispatch_keystroke(Keystroke::parse("escape").unwrap(), cx);
                        self.app.update(cx, |s, _| s.editor.journal = journal)?;
                        ensure!(paint.is_some_and(|(owner, pane, row)| {
                            owner == handle && pane == group && row["image"] == false
                                && row["detail"] == "Waiting for the active project…"
                        }), "pending project change painted a frame or lost preview controls");
                        Some(consumed)
                    }
                    _ => Some(w.dispatch_keystroke(Keystroke::parse(action).unwrap(), cx)),
                };
                Ok(([f32::from(position.x), f32::from(position.y)], consumed))
            })??;
            let sample = self.app.update(cx, |s, _| -> Result<_> {
                self.guard(s)?;
                ensure!(
                    s.editor_unobstructed() && !s.palette_open && !s.layout_picker_open(),
                    "monitor input escaped"
                );
                let e = &s.editor;
                Ok(json!({
                    "window":format!("{group:?}"), "step":action, "consumed":consumed,
                    "center":point, "capture":e.capture, "mask":e.keys.load(Ordering::Relaxed),
                    "connected":e.connected
                }))
            })??;
            println!("MAGS_VIEWS_PROBE {sample}");
        }
        Ok(())
    }
}

async fn run(app: WeakEntity<StudioApp>, cx: &mut AsyncApp) -> Result<()> {
    let phase = std::env::var("MAGS_VIEWS_PHASE").unwrap_or_default();
    ensure!(matches!(phase.as_str(), "open" | "restart"), "phase");
    let hold = std::env::var("MAGS_VIEWS_HOLD")
        .ok()
        .and_then(|n| n.parse::<u64>().ok())
        .filter(|n| *n <= 8)
        .unwrap_or(2)
        * 1000;
    // Arm the process-local observer before waiting for the offline still.
    app_focus()?;
    let start = Instant::now();
    let lab = loop {
        delay(cx, 180).await;
        app_focus()?;
        if let Some(lab) = app.update(cx, |s, cx| {
            let e = &mut s.editor;
            let root = e.lab.as_ref()?;
            if s.backend.studio().is_none()
                && clean(root)
                && !e.connected
                && e.peer.is_none()
                && e.link.as_ref().is_some_and(|l| l.root == *root)
                && e.cached.is_none()
                && e.cache_request.is_none()
                && !e.missing_capture
            {
                e.show_cached(cx);
                return None;
            }
            let candidate = Lab {
                app: app.clone(),
                root: root.clone(),
                main: e.windows.main?,
                keys: e.keys.clone(),
                hold,
            };
            candidate.guard(s).is_ok().then_some(candidate)
        })? {
            break lab;
        }
        ensure!(
            start.elapsed() < Duration::from_secs(7),
            "disconnected still unavailable"
        );
    };
    lab.first_foreground(cx, &phase).await?;
    let pair = [true, true];
    let scene = [true, false];
    let none = [false, false];
    if phase == "open" {
        lab.inspect(cx, "initial", none).await?;
        let controls = ["down", "up", "w", "release", "ctrl-k", "shift-escape"];
        lab.layout(cx, "scene").await?;
        lab.inspect(cx, "scene", scene).await?;
        lab.input(cx, ScenePreview, &["zoom", "down", "pan", "up"])
            .await?;
        lab.inspect(cx, "magnified", scene).await?;
        delay(cx, lab.hold).await;
        lab.input(cx, ScenePreview, &["fit"]).await?;
        lab.input(cx, ScenePreview, &controls).await?;
        lab.inspect(cx, "scene-keys", scene).await?;
        delay(cx, lab.hold).await;
        lab.layout(cx, "game").await?;
        lab.inspect(cx, "pair", pair).await?;
        lab.input(cx, GamePreview, &controls).await?;
        lab.inspect(cx, "game-keys", pair).await?;
        delay(cx, lab.hold).await;
        lab.layout(cx, "save").await?;
        lab.inspect(cx, "saved", pair).await?;
    } else {
        let prior = lab.inspect(cx, "restarted", pair).await?;
        lab.input(cx, GamePreview, &["escape"]).await?;
        lab.inspect(cx, "game-closed", scene).await?;
        lab.input(cx, ScenePreview, &["waiting-escape"]).await?;
        lab.inspect(cx, "both-closed", none).await?;
        lab.layout(cx, "restore").await?;
        let restored = lab.inspect(cx, "restored", pair).await?;
        ensure!(
            restored.iter().all(|h| !prior.contains(h)),
            "retired preview handle reused"
        );
        delay(cx, lab.hold).await;
        lab.input(cx, ScenePreview, &["escape"]).await?;
        lab.inspect(cx, "scene-closed", [false, true]).await?;
        lab.input(cx, GamePreview, &["escape"]).await?;
        lab.inspect(cx, "finished", none).await?;
    }
    foreground()
}
