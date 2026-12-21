//! Actual window-local drag, drop and restart in an explicitly marked offline
//! Lighting fixture. Coordinates come exclusively from the last GPUI paint.
use super::*;
use gpui::{AppContext, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, Point};
use std::{cell::Cell, fs, path::Path, rc::Rc};

mod blur;
mod quiet;
mod tabs;
type Rect = Bounds<Pixels>;
const EDGES: [&str; 4] = ["left", "right", "top", "bottom"];
const MARKS: [&str; 7] = [
    "tool-drag-title",
    "tool-drag-panel",
    "tool-drag-scene",
    "tool-edge-left",
    "tool-edge-right",
    "tool-edge-top",
    "tool-edge-bottom",
];

fn clean(root: &Path) -> bool {
    let prefs = root.join("Library/Preferences/gamedev-studio");
    let local = |p: &Path| p.canonicalize().ok().as_deref() == Some(p);
    let absent = |p: &Path| {
        p.symlink_metadata()
            .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    };
    local(root)
        && root.file_name().is_some_and(|s| s == "Project")
        && root.parent() == std::env::var_os("HOME").as_deref().map(Path::new)
        && studio_core::config::studio_config_dir().as_deref() == Some(&prefs)
        && [
            "Library",
            "Library/Preferences",
            "Library/AgentBridge/shots",
        ]
        .iter()
        .all(|key| local(&root.join(key)))
        && (absent(&prefs) || local(&prefs))
        && ["editor-layouts.json", "editor-named-layouts.json"]
            .iter()
            .all(|key| {
                let p = prefs.join(key);
                absent(&p)
                    || local(&p) && p.is_file() && p.metadata().is_ok_and(|m| m.len() < 16384)
            })
        && [".mags-disposable", ".mags-tool-drag"].iter().all(|key| {
            root.join(key)
                .symlink_metadata()
                .is_ok_and(|m| m.is_file() && m.len() == 0)
        })
        && [
            "ProjectSettings",
            ".git",
            "Library/AgentBridge/heartbeat.json",
        ]
        .iter()
        .all(|key| absent(&root.join(key)))
        && root
            .join("Library/AgentBridge/shots/saved.png")
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() > 8 && m.len() <= 16 * 1024 * 1024)
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && std::env::var("MAGS_CHECK_DRAW").as_deref() == Ok("1")
        && std::env::var("MAGS_EDITOR_START").as_deref()
            == Ok(
                if std::env::var("MAGS_TOOL_DRAG_PHASE").as_deref() == Ok("tabs-pair") {
                    "materials"
                } else {
                    "lighting"
                },
            )
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("tool-drag")
}

impl StudioApp {
    pub(super) fn check_tool_drag(&mut self, cx: &mut Context<Self>) {
        // Sample before MAGS_EDITOR_START routes to Lighting on the first paint.
        if std::env::var("MAGS_TOOL_DRAG_PHASE").as_deref() == Ok("tabs-cold") {
            let e = &self.editor;
            let fronts = e.dock.remembered_pages(e.mode, e.layouts.tools[e.mode as usize]);
            println!("MAGS_COLD_FRONTS {}", json!(fronts.map(|t| t.map(|t| crate::app::nav::meta(t).id)).as_slice()));
        }
        self._tasks.push(cx.spawn(async move |app, cx| {
            match replay(app, cx).await {
                Ok(()) => println!("MAGS_TOOL_DRAG_DONE"),
                Err(why) => eprintln!("MAGS_TOOL_DRAG_ABORT {why}"),
            }
            cx.update(|app| app.quit());
        }));
    }
}

struct Owner {
    root: PathBuf,
    window: gpui::AnyWindowHandle,
    keys: Arc<AtomicU8>,
    narrow: bool,
    lost: Rc<Cell<bool>>,
    _watch: gpui::Subscription,
}

fn rect(b: Rect) -> [f32; 4] {
    [b.left(), b.top(), b.right(), b.bottom()].map(f32::from)
}
fn valid(p: Point<Pixels>, w: &Window) -> bool {
    let size = w.viewport_size();
    p.x >= px(6.) && p.y >= px(8.) && p.x <= size.width - px(6.) && p.y <= size.height - px(22.)
}

fn app_focus() -> i32 {
    #[cfg(target_os = "macos")]
    {
        unsafe extern "C" {
            fn mags_preview_replay_foreground() -> std::ffi::c_int;
        }
        // SAFETY: only reached from the opt-in GPUI main-thread driver.
        // The observer latches a process resignation even between samples.
        unsafe { mags_preview_replay_foreground() }
    }
    #[cfg(not(target_os = "macos"))]
    {
        1
    } // Window ownership and the activation observer remain mandatory.
}

impl Owner {
    fn input_state(&self, w: &Window, cx: &gpui::App) -> quiet::Sample {
        quiet::Sample {
            app: app_focus(),
            active: w.is_window_active(),
            owner: w.window_handle() == self.window && cx.active_window() == Some(self.window),
            lost: self.lost.get(),
            pending: w.pending_input().is_some(),
            modified: w.modifiers().modified(),
        }
    }

    // No event is dispatched from this loop. Once it returns the ordinary
    // per-step checks run again before the one and only cancel/down delivery.
    async fn before_first_press(
        &self,
        this: &gpui::WeakEntity<StudioApp>,
        cx: &mut gpui::AsyncApp,
        typed: &Cell<bool>,
    ) -> Result<()> {
        let began = Instant::now();
        let mut press = quiet::FirstPress::default();
        let mut checks = 0;
        loop {
            checks += 1;
            let ready = cx.update_window(self.window, |_, w, cx| -> Result<bool> {
                let state = self.input_state(w, cx);
                let ready = press
                    .ready(began.elapsed().as_millis(), state, typed.get())
                    .map_err(anyhow::Error::msg)?;
                this.update(cx, |s, _| -> Result<()> {
                    self.owns(s, w, Tab::Lighting)?;
                    ensure!(
                        s.editor_unobstructed() && !s.editor.dock.scene_focus,
                        "tool covered or Scene focused"
                    );
                    Ok(())
                })??;
                if !ready {
                    w.refresh();
                }
                Ok(ready)
            })??;
            if ready {
                eprintln!(
                    "MAGS_DOCK_PREFLIGHT checks={checks} elapsedMs={}",
                    began.elapsed().as_millis()
                );
                return Ok(());
            }
            cx.background_executor()
                .timer(Duration::from_millis(90))
                .await;
        }
    }
    fn owns(&self, app: &StudioApp, w: &Window, tab: Tab) -> Result<()> {
        let e = &app.editor;
        ensure!(app.backend.studio().is_none(), "unexpected attached Studio");
        ensure!(app.editor_visible(), "editor hidden");
        ensure!(app.tab == tab, "active tool changed");
        ensure!(e.mode == Mode::Studio, "layout mode changed");
        ensure!(e.panel == Panel::Scene, "Scene panel changed");
        ensure!(!e.connected, "unexpected connection");
        ensure!(e.peer.is_none(), "unexpected peer");
        ensure!(e.link.as_ref().is_some_and(|link| link.root == self.root), "linked project changed");
        ensure!(e.picture.is_none(), "live picture replaced the fixture");
        ensure!(e.still.is_none(), "still request active");
        ensure!(e.cached.is_some(), "saved Scene missing");
        ensure!(!e.dock.expanded, "unexpected expanded dock");
        ensure!(!e.capture, "Game input captured");
        ensure!(e.camera_drag.is_none(), "camera drag active");
        ensure!(e.drag.is_none(), "object drag active");
        ensure!(e.windows.main == Some(self.window), "main window replaced");
        ensure!(w.window_handle() == self.window, "secondary window received event");
        ensure!(!self.lost.get(), "window deactivated");
        ensure!(Arc::ptr_eq(&self.keys, &e.keys), "navigation owner replaced");
        ensure!(self.keys.load(Ordering::Relaxed) == 0, "movement key still active");
        ensure!(e.lab.as_ref() == Some(&self.root), "fixture owner changed");
        ensure!(clean(&self.root), "workspace marker or preferences changed");
        Ok(())
    }

    fn sample(
        &self,
        app: &StudioApp,
        w: &Window,
        gesture: &mut Gesture,
        step: &str,
    ) -> Result<(Value, Option<Point<Pixels>>)> {
        self.owns(app, w, gesture.tool)?;
        ensure!(app.editor_unobstructed(), "tool covered by another panel");
        let e = &app.editor;
        let mut map = e.lab_targets.borrow_mut();
        // Consume marks even when a target disappears. A stale drop rectangle
        // from a previous edge never counts as proof of a new overlay.
        let [title, panel, scene, left, right, top, bottom] = MARKS.map(|key| map.remove(key));
        let panel = panel.ok_or_else(|| anyhow::anyhow!("tool panel was not painted"))?;
        let scene = scene.ok_or_else(|| anyhow::anyhow!("saved Scene was not painted"))?;
        let overlay = [left, right, top, bottom];
        let shown = overlay.iter().filter(|b| b.is_some()).count();
        let expected_edges = if self.narrow { 2 } else { 4 };
        ensure!(shown == 0 || shown == expected_edges, "partial overlay");
        if self.narrow && shown != 0 {
            ensure!(
                left.is_none() && right.is_none(),
                "narrow side targets should be unavailable"
            );
        }
        let slot = EDGES.iter().position(|d| *d == gesture.edge);
        let center = map.remove("tool-edge-center");
        let kept = map.remove("tool-edge-kept");
        let target = match gesture.edge {
            "center" => center,
            "duplicate" => kept,
            _ => slot.and_then(|n| overlay[n]),
        };
        let pos = match step {
            "start" | "placed" | "reopened" => {
                ensure!(
                    shown == 0 && title.is_some() && gesture.start.is_none(),
                    "incomplete drop at {step}: {shown} edges, title={}, grip={}, token={}",
                    title.is_some(), gesture.start.is_some(), e.dock.moving.is_some()
                );
                None
            }
            "split-hover" => {
                ensure!(shown == expected_edges && title.is_some() && e.dock.moving.is_some(),
                    "split drag has no active edge overlay");
                None
            }
            "down" => {
                ensure!(
                    shown == 0 && gesture.start.is_none(),
                    "unexpected active drag"
                );
                let at = title
                    .ok_or_else(|| anyhow::anyhow!("missing title"))?
                    .center();
                ensure!(
                    panel.contains(&at) && !scene.contains(&at),
                    "title outside tool"
                );
                gesture.start = Some(at);
                Some(at)
            }
            "grip" => {
                // GPUI anchors the drag badge using the first move above its
                // threshold. Keep that position inside the pressed handle.
                let mut at = gesture.start.unwrap();
                at.x += px(8.);
                ensure!(
                    shown == 0 && title.is_some_and(|b| b.contains(&at)),
                    "grip moved after press"
                );
                Some(at)
            }
            "activate" => {
                ensure!(shown == expected_edges, "grip did not activate overlay");
                Some(scene.center())
            }
            "hover" => {
                ensure!(shown == expected_edges, "no measured drop overlay");
                let at = if gesture.edge == "cancel" {
                    let p = gesture.start.unwrap();
                    ensure!(
                        overlay.iter().flatten().all(|b| !b.contains(&p)),
                        "cancel intersects target"
                    );
                    p
                } else {
                    target
                        .ok_or_else(|| anyhow::anyhow!("no measured edge"))?
                        .center()
                };
                gesture.hover = Some(at);
                Some(at)
            }
            "release" => {
                let at = gesture.hover.take().unwrap();
                if gesture.edge == "cancel" {
                    ensure!(
                        overlay.iter().flatten().all(|b| !b.contains(&at)) && !scene.contains(&at),
                        "cancel hit a target"
                    );
                } else {
                    ensure!(
                        target.is_some_and(|b| b.center() == at),
                        "drop moved after hover"
                    );
                }
                gesture.start = None;
                Some(at)
            }
            _ => anyhow::bail!("unknown step"),
        };
        ensure!(pos.is_none_or(|p| valid(p, w)), "pointer outside viewport");
        let path = self
            .root
            .join("Library/Preferences/gamedev-studio/editor-layouts.json");
        let (saved, modified) = if path.is_file() {
            let data = fs::read(&path).map_err(|_| anyhow::anyhow!("preferences unavailable"))?;
            let saved: Value = serde_json::from_slice(&data)
                .map_err(|_| anyhow::anyhow!("invalid persisted layout"))?;
            let modified = path
                .metadata()?
                .modified()?
                .duration_since(UNIX_EPOCH)?
                .as_nanos()
                .to_string();
            (Some(saved), Some(modified))
        } else {
            (None, None)
        };
        let layout: Value = serde_json::from_str(&serde_json::to_string(&e.layouts)?)?;
        let size = w.viewport_size();
        let sample = json!({
            "step":step,"edge":gesture.edge,"active":true,"tool":format!("{:?}",gesture.tool),"still":e.cached.as_ref().unwrap().label(false),
            "viewport":[f32::from(size.width),f32::from(size.height)],
            "layout":layout,"saved":saved,"modified":modified,
            "scene":rect(scene),"panel":rect(panel),"title":title.map(rect),
            "overlay":overlay.map(|v|v.map(rect)),
            "position":pos.map(|p|[f32::from(p.x),f32::from(p.y)])
        });
        let mut sample = sample;
        if matches!(gesture.edge, "center" | "duplicate" | "tabs") {
            sample["center"] = json!(center.map(rect));
            sample["kept"] = json!(kept.map(rect));
            sample["tabs"] = json!(tabs::MARKS.map(|key| map.remove(key).map(rect)));
        }
        Ok((sample, pos))
    }
}

struct Gesture {
    tool: Tab,
    edge: &'static str,
    start: Option<Point<Pixels>>,
    hover: Option<Point<Pixels>>,
}

fn deliver(step: &str, at: Point<Pixels>, w: &mut Window, cx: &mut gpui::App) {
    let button = MouseButton::Left;
    let moved = |pressed_button| {
        PlatformInput::MouseMove(MouseMoveEvent {
            position: at,
            pressed_button,
            modifiers: Default::default(),
        })
    };
    match step {
        "down" => {
            w.dispatch_event(moved(None), cx);
            w.dispatch_event(
                PlatformInput::MouseDown(MouseDownEvent {
                    position: at,
                    button,
                    first_mouse: false,
                    click_count: 1,
                    modifiers: Default::default(),
                }),
                cx,
            );
        }
        "grip" | "activate" | "hover" => {
            w.dispatch_event(moved(Some(button)), cx);
        }
        "release" => {
            w.dispatch_event(
                PlatformInput::MouseUp(MouseUpEvent {
                    position: at,
                    button,
                    click_count: 1,
                    modifiers: Default::default(),
                }),
                cx,
            );
        }
        _ => unreachable!(),
    }
}

async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) -> Result<()> {
    let phase = std::env::var("MAGS_TOOL_DRAG_PHASE")?;
    let narrow = matches!(phase.as_str(), "move-narrow" | "reopen-narrow");
    let center = matches!(
        phase.as_str(),
        "tabs"
            | "tabs-pair"
            | "tabs-cold"
            | "tabs-order"
            | "tabs-order-cold"
            | "tabs-pointer"
            | "tabs-pointer-cold"
            | "tabs-cross"
            | "tabs-cross-cold"
            | "tabs-cross-restored"
            | "tabs-cross-keys"
            | "tabs-lower"
            | "tabs-lower-cold"
            | "tabs-lower-restored"
            | "tabs-lower-resize"
            | "tabs-split-edit"
            | "tabs-split-cold"
            | "tabs-split-drop"
            | "tabs-group-edit"
            | "tabs-group-cold"
            | "tabs-group-drop"
            | "tabs-tab-edge"
            | "tabs-tab-edge-cold"
            | "tabs-keys"
            | "tabs-keys-cold"
            | "tabs-cycle"
            | "tabs-remap"
    );
    ensure!(
        narrow || center || matches!(phase.as_str(), "move" | "move-blur" | "reopen"),
        "phase"
    );
    let hold = std::env::var("MAGS_TOOL_DRAG_HOLD")
        .ok()
        .and_then(|v| v.parse::<u64>().ok())
        .filter(|n| (1..=12).contains(n))
        .unwrap_or(2);
    cx.background_executor()
        .timer(Duration::from_millis(1300))
        .await;
    let Some((root, window, keys)) = this.update(cx, |app, _| {
        let e = &app.editor;
        let root = e.lab.as_ref()?;
        (app.backend.studio().is_none() && clean(root) && !e.connected).then_some((
            root.clone(),
            e.windows.main?,
            e.keys.clone(),
        ))
    })?
    else {
        anyhow::bail!("unmarked lab")
    };
    // A local browser connection exists even when no Unity peer is attached.
    // Open the ordinary Saved still explicitly, after checking the marked root.
    let ready = Instant::now();
    loop {
        if this.update(cx, |app, cx| -> Result<bool> {
            let e = &mut app.editor;
            ensure!(
                app.backend.studio().is_none()
                    && clean(&root)
                    && !e.connected
                    && e.peer.is_none()
                    && e.lab.as_ref() == Some(&root)
                    && Arc::ptr_eq(&keys, &e.keys),
                "changed saved Scene owner"
            );
            let Some(link) = &e.link else {
                return Ok(false);
            };
            ensure!(
                link.root == root && !e.missing_capture,
                "unavailable saved Scene"
            );
            if e.cached.is_some() {
                return Ok(true);
            }
            if e.cache_request.is_none() {
                e.show_cached(cx);
            }
            Ok(false)
        })?? {
            break;
        }
        ensure!(
            ready.elapsed() < Duration::from_secs(7),
            "saved Scene timed out"
        );
        cx.background_executor()
            .timer(Duration::from_millis(80))
            .await;
    }
    let lost = Rc::new(Cell::new(false));
    let began = Instant::now();
    let watch = loop {
        let flag = lost.clone();
        let foreground = app_focus();
        ensure!(
            (0..=2).contains(&foreground),
            "application resigned during startup"
        );
        if let Some(watch) = cx.update_window(window, |_, w, cx| {
            if foreground != 1 || !w.is_window_active() || cx.active_window() != Some(window) {
                return None;
            }
            w.resize(gpui::size(px(if narrow { 850. } else { 1310. }), px(860.)));
            this.update(cx, |_, cx| {
                cx.observe_window_activation(w, move |_, w, cx| {
                    if !w.is_window_active() || cx.active_window() != Some(window) {
                        flag.set(true);
                    }
                })
            })
            .ok()
        })? {
            break watch;
        }
        ensure!(began.elapsed() < Duration::from_secs(5), "inactive display");
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
    };
    let owner = Owner {
        root,
        window,
        keys,
        narrow,
        lost,
        _watch: watch,
    };
    if center {
        return tabs::run(&owner, &this, cx, &phase, hold).await;
    }
    let typed = Rc::new(Cell::new(false));
    let flag = typed.clone();
    let _keyboard = cx.update(|app| app.observe_keystrokes(move |_, _, _| flag.set(true)));
    let drag = &["down", "grip", "activate", "hover", "release", "placed"];
    let trials: &[(&str, &[&str])] = if phase == "move-narrow" {
        &[
            ("bottom", &["start"]),
            ("cancel", drag),
            ("top", drag),
            ("bottom", drag),
        ]
    } else if matches!(phase.as_str(), "move" | "move-blur") {
        &[
            ("right", &["start"]),
            (
                "cancel",
                &["down", "grip", "activate", "hover", "release", "placed"],
            ),
            (
                "left",
                &["down", "grip", "activate", "hover", "release", "placed"],
            ),
            (
                "top",
                &["down", "grip", "activate", "hover", "release", "placed"],
            ),
            (
                "right",
                &["down", "grip", "activate", "hover", "release", "placed"],
            ),
            (
                "bottom",
                &["down", "grip", "activate", "hover", "release", "placed"],
            ),
        ]
    } else {
        &[("bottom", &["reopened"])]
    };
    for &(edge, steps) in trials {
        let mut gesture = Gesture {
            tool: Tab::Lighting,
            edge,
            start: None,
            hover: None,
        };
        for &step in steps {
            let delay = if matches!(step, "start" | "reopened") {
                1300
            } else if (edge == "left" || narrow && edge == "top") && step == "release" {
                hold * 1000
            } else {
                410
            };
            cx.background_executor()
                .timer(Duration::from_millis(delay))
                .await;
            if edge == "cancel" && step == "down" {
                owner
                    .before_first_press(&this, cx, &typed)
                    .await
                    .map_err(|e| anyhow::anyhow!("cancel down preflight: {e}"))?;
            }
            let result = cx.update_window(window, |_, w, cx| -> Result<()> {
                owner
                    .input_state(w, cx)
                    .idle()
                    .map_err(anyhow::Error::msg)?;
                ensure!(!typed.get(), "keyboard input during pointer replay");
                let (row, pos) =
                    this.update(cx, |app, _| owner.sample(app, w, &mut gesture, step))??;
                if let Some(at) = pos {
                    deliver(step, at, w, cx);
                }
                w.refresh();
                println!("MAGS_TOOL_DRAG {row}");
                Ok(())
            })?;
            if let Err(e) = result {
                anyhow::bail!("{edge} {step}: {e}");
            }
            if phase == "move-blur" && (edge, step) == ("cancel", "placed") {
                blur::check(&owner, &this, &typed, cx).await?;
            }
            if matches!((edge, step), ("bottom", "placed" | "reopened")) {
                cx.background_executor()
                    .timer(Duration::from_secs(hold))
                    .await;
            }
        }
    }
    Ok(())
}
