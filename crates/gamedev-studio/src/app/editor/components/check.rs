//! Native window input for one marked and attached North Pier fixture only.
//! No simulated operating-system input, retries of gestures, saves or fallback.
use super::ui::catalog::Spot;
use super::*;
mod enum_picker;
pub(super) use enum_picker::handoff_input;
mod find;
mod nested;
mod prefab;
mod prerequisite;
mod revert;
mod structure;
mod toggle;
use gpui::{
    AppContext, AsyncApp, EntityInputHandler, Keystroke, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, PlatformInput, ScrollDelta, ScrollEvent, WeakEntity,
};
use std::path::Path;

const SCENE: &str = "Assets/North Pier.unity";
const TRIGGER: &str = "m_IsTrigger";

fn marked(root: &Path) -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("components")
        && std::env::var("MAGS_COMPONENT_DISPOSABLE").as_deref() == Ok("1")
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        && root.canonicalize().ok().as_deref() == Some(root)
        && (std::env::var_os("MAGS_COMPONENT_FIND").is_none() || find::marked(root))
        && (std::env::var_os("MAGS_COMPONENT_NESTED").is_none() || nested::marked(root))
        && (std::env::var_os("MAGS_COMPONENT_PREFAB").is_none() || prefab::marked(root))
        && (std::env::var_os("MAGS_COMPONENT_REVERT").is_none() || revert::marked(root))
        && (std::env::var_os("MAGS_COMPONENT_TOGGLE").is_none() || toggle::marked(root))
        && (std::env::var_os("MAGS_COMPONENT_STRUCTURE").is_none() || structure::marked(root))
        && [
            ".mags-disposable",
            SCENE,
            "Assets/Editor/PierLab.cs",
            "Assets/Lantern.prefab",
        ]
        .iter()
        .all(|name| root.join(name).is_file() && !root.join(name).is_symlink())
        && root
            .join("Library/AgentBridge")
            .canonicalize()
            .ok()
            .as_ref()
            == Some(&root.join("Library/AgentBridge"))
}

impl StudioApp {
    pub(in crate::app::editor) fn check_components(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.clone() else {
            return;
        };
        if self.backend.studio().is_some() || !marked(&root) {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(err) = run(&this, cx, root).await {
                eprintln!("MAGS_COMPONENT_FAILED {err}");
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

// Only two strictly read-only replays can pause between completed inputs.
// The allowance is cumulative for the entire run, including identity pings.
const FOCUS_BUDGET: Duration = Duration::from_secs(4);
const FOCUS_STABLE: Duration = Duration::from_millis(150);

#[derive(Default)]
struct FocusWait {
    interrupted: Option<Instant>,
    active_since: Option<Instant>,
    spent: Duration,
    count: usize,
    poisoned: bool,
    dispatching: bool,
}

#[derive(Debug, PartialEq)]
enum FocusDecision {
    Ready,
    Wait,
    Verify(usize),
    Refuse,
}

impl FocusWait {
    fn elapsed(&self, now: Instant) -> Duration {
        self.interrupted
            .map_or(Duration::ZERO, |at| now.saturating_duration_since(at))
    }

    fn sample(
        &mut self,
        active: bool,
        same_owner: bool,
        quiet: bool,
        now: Instant,
    ) -> FocusDecision {
        if !active && (self.interrupted.is_none() || self.active_since.is_some()) {
            self.count += 1;
            self.interrupted.get_or_insert(now);
            self.active_since = None;
            println!(
                "MAGS_INSPECTOR_FOCUS interrupted={} elapsed_ms={}",
                self.count,
                self.elapsed(now).as_millis()
            );
        }
        self.poisoned |= !same_owner
            || !quiet
            || self.dispatching
            || self.spent + self.elapsed(now) >= FOCUS_BUDGET;
        if self.poisoned {
            return FocusDecision::Refuse;
        }
        if self.interrupted.is_none() {
            return FocusDecision::Ready;
        }
        if active
            && now.saturating_duration_since(*self.active_since.get_or_insert(now)) >= FOCUS_STABLE
        {
            return FocusDecision::Verify(self.count);
        }
        FocusDecision::Wait
    }

    fn verified(&mut self, generation: usize, now: Instant) -> bool {
        if self.poisoned
            || self.dispatching
            || self.interrupted.is_none()
            || self.count != generation
            || self
                .active_since
                .is_none_or(|start| now.saturating_duration_since(start) < FOCUS_STABLE)
            || self.spent + self.elapsed(now) >= FOCUS_BUDGET
        {
            self.poisoned = true;
            return false;
        }
        let elapsed = self.elapsed(now);
        self.spent += elapsed;
        println!(
            "MAGS_INSPECTOR_FOCUS verified={} wait_ms={} total_ms={}",
            generation,
            elapsed.as_millis(),
            self.spent.as_millis()
        );
        self.interrupted = None;
        self.active_since = None;
        true
    }
}

impl Drop for FocusWait {
    fn drop(&mut self) {
        if self.interrupted.is_some() || self.poisoned {
            println!(
                "MAGS_INSPECTOR_FOCUS refused={} wait_ms={}",
                self.count,
                self.elapsed(Instant::now()).as_millis()
            );
        }
    }
}

struct ReadFocus {
    state: std::rc::Rc<std::cell::RefCell<FocusWait>>,
    pane: gpui::FocusHandle,
    _activation: gpui::Subscription,
}

impl ReadFocus {
    fn idle(s: &StudioApp) -> bool {
        let e = &s.editor;
        s.editor_unobstructed()
            && e.panel == Panel::Inspector
            && e.components.field.is_none()
            && e.components.confirm.is_none()
            && e.components.catalog.is_null()
            && e.components.notice.is_empty()
            && e.drag.is_none()
            && e.camera_drag.is_none()
            && e.resizing.is_none()
            && !e.capture
            && !e.vertex_held
            && e.keys.load(Ordering::Acquire) == 0
            && e.delete_review.is_none()
    }

    fn watch(test: &Replay, pane: gpui::FocusHandle, cx: &mut AsyncApp) -> Result<Self> {
        let state = std::rc::Rc::new(std::cell::RefCell::new(FocusWait::default()));
        let watch = state.clone();
        let focus = pane.clone();
        let window = test.window;
        let activation = cx.update_window(window, |_, w, cx| {
            test.app.update(cx, |_, cx| {
                cx.observe_window_activation(w, move |s, w, cx| {
                    let owner = cx.active_window();
                    let quiet = Self::idle(s)
                        && focus.is_focused(w)
                        && !w.modifiers().modified()
                        && w.pending_input().is_none();
                    watch.borrow_mut().sample(
                        w.is_window_active() && owner == Some(window),
                        owner.is_none_or(|h| h == window),
                        quiet,
                        Instant::now(),
                    );
                })
            })
        })??;
        Ok(Self {
            state,
            pane,
            _activation: activation,
        })
    }
}

struct Replay {
    read_focus: Option<ReadFocus>,
    app: WeakEntity<StudioApp>,
    root: PathBuf,
    session: EditorSession,
    id: String,
    source_name: &'static str,
    window: gpui::AnyWindowHandle,
    owner: Arc<AtomicU8>,
    revision: Value,
    tree: Value,
    stamp: Value,
    // Set only after the one-shot prefab fixture has received its own edit.
    reviewing_override: bool,
    // Only within the armed structure run, between Add and its two Undos.
    reviewing_structure: bool,
}

fn trigger(data: &Value) -> Option<&Value> {
    let mut props = data["detail"]["properties"]
        .as_array()?
        .iter()
        .filter(|p| p["path"] == TRIGGER);
    let p = props.next()?;
    (props.next().is_none() && p["kind"] == "bool" && p["value"].is_boolean()).then_some(p)
}

impl Replay {
    fn observe<T>(
        &self,
        cx: &mut AsyncApp,
        read: impl FnOnce(&StudioApp) -> Result<T>,
    ) -> Result<T> {
        self.observe_selection(cx, None, read)
    }

    fn observe_selection<T>(
        &self,
        cx: &mut AsyncApp,
        target: Option<&str>,
        read: impl FnOnce(&StudioApp) -> Result<T>,
    ) -> Result<T> {
        ensure!(
            self.read_focus
                .as_ref()
                .is_none_or(|watch| !watch.state.borrow().poisoned),
            "unsafe window activation change during Inspector input"
        );
        self.app.update(cx, |s, _| {
            let e = &s.editor;
            let selection = &e.state["selection"];
            let expected = selection["id"] == self.id && selection["name"] == self.source_name;
            let followed = target
                .is_some_and(|id| selection["id"] == id && selection["name"] == "Pier Lantern");
            ensure!(
                s.backend.studio().is_none()
                    && marked(&self.root)
                    && e.lab.as_ref() == Some(&self.root)
                    && s.tab == Tab::Home
                    && s.editor_visible()
                    && !e.detached(Group::Inspector)
                    && e.connected
                    && e.modern
                    && !e.capture
                    && !e.save_unconfirmed
                    && e.drag.is_none()
                    && e.camera_drag.is_none()
                    && Arc::ptr_eq(&e.keys, &self.owner)
                    && !s.palette_open
                    && e.windows.main == Some(self.window)
                    && e.link.as_ref().is_some_and(|l| l.root == self.root)
                    && e.state["componentInspector"] == 1
                    && e.state["playing"] == false
                    && e.state["activeScene"] == SCENE
                    && selection["scene"] == SCENE
                    && (expected || followed)
                    && e.state["epoch"].as_str() == self.session.epoch.as_deref()
                    && self.session.validate().is_ok_and(|h| !h.is_playing),
                "lab owner, selection or session changed"
            );
            read(s)
        })?
    }

    fn clean<T>(
        &self,
        cx: &mut AsyncApp,
        read: impl FnOnce(&Components) -> Result<T>,
    ) -> Result<T> {
        self.observe(cx, |s| {
            let e = &s.editor;
            ensure!(
                e.panel == Panel::Inspector
                    && e.state["revision"] == self.revision
                    && e.state["treeRevision"] == self.tree
                    && e.state["dirty"] == (self.reviewing_override || self.reviewing_structure)
                    && (!self.reviewing_structure || structure::marked(&self.root))
                    && (!self.reviewing_override || revert::marked(&self.root))
                    && e.components.stamp == self.stamp
                    && e.components.origin == identity(&e.state)
                    && e.components.token.is_some(),
                "unexpected input, revision or content change"
            );
            read(&e.components)
        })
    }

    // Returning true requires a new paint pass. Nothing measured before a
    // blur can be used after it, and this method never sends window input.
    async fn stable_before_input(
        &self,
        cx: &mut AsyncApp,
        ticket: &Option<Arc<()>>,
        page: &Value,
    ) -> Result<bool> {
        let Some(guard) = &self.read_focus else {
            return Ok(false);
        };
        let mut verified = None;
        loop {
            self.clean(cx, |c| {
                ensure!(
                    c.accepts(ticket) && !c.pending && c.data == *page,
                    "Inspector ticket or property page changed during focus check"
                );
                Ok(())
            })?;
            let idle = self.observe(cx, |s| Ok(!s.editor.busy && ReadFocus::idle(s)))?;
            let check = cx.update_window(self.window, |_, w, cx| {
                let owner = cx.active_window();
                guard.state.borrow_mut().sample(
                    w.is_window_active() && owner == Some(self.window),
                    owner.is_none_or(|h| h == self.window),
                    idle && guard.pane.is_focused(w)
                        && w.pending_input().is_none()
                        && !w.modifiers().modified(),
                    Instant::now(),
                )
            })?;
            match check {
                FocusDecision::Ready => return Ok(false),
                FocusDecision::Refuse => anyhow::bail!(
                    "Inspector focus changed, input is pending or the stabilization budget expired"
                ),
                FocusDecision::Wait => {
                    ensure!(
                        verified.is_none(),
                        "window changed while verifying the Editor"
                    );
                    wait(cx, 40).await;
                }
                FocusDecision::Verify(generation) => {
                    if let Some(checked) = verified {
                        ensure!(
                            checked == generation
                                && guard.state.borrow_mut().verified(checked, Instant::now()),
                            "activation changed during identity verification"
                        );
                        return Ok(true);
                    }
                    let remaining = {
                        let state = guard.state.borrow();
                        FOCUS_BUDGET.saturating_sub(state.spent + state.elapsed(Instant::now()))
                    };
                    let root = self.root.clone();
                    let current = self
                        .app
                        .update(cx, |s, _| {
                            s.backend.rt.spawn(async move {
                                tokio::time::timeout(remaining, EditorSession::attach(&root)).await
                            })
                        })?
                        .await???;
                    ensure!(
                        current.pid == self.session.pid
                            && current.version == self.session.version
                            && current.epoch == self.session.epoch
                            && current.supports("editor_objects")
                            && current.validate().is_ok_and(|h| !h.is_playing),
                        "Editor changed during focus interruption"
                    );
                    verified = Some(generation);
                }
            }
        }
    }

    // Capture fresh paint geometry for each step. Scroll the Inspector only,
    // without ever clicking where a clipped control would have been.
    async fn click(&self, cx: &mut AsyncApp, name: &'static str) -> Result<()> {
        self.click_with_hold(cx, name, 0).await
    }

    async fn click_with_hold(
        &self,
        cx: &mut AsyncApp,
        name: &'static str,
        hold_ms: u64,
    ) -> Result<()> {
        self.visible_control(cx, name, hold_ms, true).await
    }

    // Paint verification can scroll but must never activate an edit control.
    async fn visible_control(
        &self,
        cx: &mut AsyncApp,
        name: &'static str,
        mut hold_ms: u64,
        click: bool,
    ) -> Result<()> {
        let (ticket, page) = self.clean(cx, |c| {
            Ok((
                c.token.clone(),
                self.read_focus
                    .as_ref()
                    .map(|_| c.data.clone())
                    .unwrap_or_default(),
            ))
        })?;
        for attempt in 0..(14 + usize::from(hold_ms > 0)) {
            loop {
                self.app.update(cx, |s, cx| {
                    s.editor.lab_targets.borrow_mut().clear();
                    cx.notify();
                })?;
                wait(cx, 150).await;
                if !self.stable_before_input(cx, &ticket, &page).await? {
                    break;
                }
            }
            self.clean(cx, |c| {
                ensure!(
                    c.accepts(&ticket) && !c.pending && c.field.is_none(),
                    "stale control {name}"
                );
                Ok(())
            })?;
            let (target, mask) = self.observe(cx, |s| {
                let hits = s.editor.lab_targets.borrow();
                Ok((
                    hits.get(name).copied(),
                    hits.get("component-viewport").copied(),
                ))
            })?;
            let Some(mask) = mask else {
                continue;
            };
            let mut hold_visible = false;
            let clicked = cx.update_window(self.window, |_, w, cx| -> Result<bool> {
                ensure!(w.is_window_active(), "test window inactive");
                if std::env::var_os("MAGS_COMPONENT_REVERT").is_some()
                    || std::env::var_os("MAGS_COMPONENT_TOGGLE").is_some()
                {
                    ensure!(
                        cx.active_window() == Some(self.window)
                            && w.pending_input().is_none()
                            && !w.modifiers().modified()
                            && self
                                .app
                                .upgrade()
                                .is_some_and(|app| app.read(cx).focus.is_focused(w)),
                        "lost focus before Inspector input"
                    );
                }
                if std::env::var_os("MAGS_COMPONENT_PREREQUISITE").is_some()
                    && matches!(
                        name,
                        "component-required-rigidbody" | "component-required-back"
                    )
                {
                    ensure!(
                        cx.active_window() == Some(self.window)
                            && w.pending_input().is_none()
                            && !w.modifiers().modified()
                            && self.app.upgrade().is_some_and(|app| app
                                .read(cx)
                                .editor
                                .components
                                .picker
                                .mounted(Spot::Row(0))
                                .is_some_and(|h| h.is_focused(w))),
                        "Lost focus before prerequisite click"
                    );
                }
                if std::env::var_os("MAGS_COMPONENT_STRUCTURE").is_some() {
                    let valid = self.app.upgrade().is_some_and(|app| {
                        let s = app.read(cx);
                        let c = &s.editor.components;
                        let spot = if name == "component-add-rigidbody" {
                            Some(Spot::Row(0))
                        } else if c.confirm.as_ref().is_some_and(|a| a["op"] == "add") {
                            Some(Spot::Review)
                        } else {
                            None
                        };
                        spot.and_then(|v| c.picker.mounted(v))
                            .is_some_and(|h| h.is_focused(w))
                            || s.focus.is_focused(w)
                    });
                    ensure!(
                        valid
                            && cx.active_window() == Some(self.window)
                            && w.pending_input().is_none()
                            && !w.modifiers().modified(),
                        "Lost focus before structural Inspector input"
                    );
                }
                let screen = w.viewport_size();
                let (x, y) = (f32::from(mask.origin.x), f32::from(mask.origin.y));
                let (width, height) = (f32::from(mask.size.width), f32::from(mask.size.height));
                ensure!(
                    x >= 0.
                        && y >= 0.
                        && width > 100.
                        && height > 80.
                        && width < f32::from(screen.width) * 0.75
                        && x + width <= f32::from(screen.width) + 1.
                        && y + height <= f32::from(screen.height) + 1.,
                    "unverified Inspector viewport"
                );
                let mut dy = if attempt == 0 { 2000. } else { -height * 0.55 };
                if let Some(hit) = target {
                    let at = point(
                        hit.origin.x + hit.size.width * 0.5,
                        hit.origin.y + hit.size.height * 0.5,
                    );
                    let (u, v) = (f32::from(at.x), f32::from(at.y));
                    if u > x + 2. && u < x + width - 2. && v > y + 4. && v < y + height - 4. {
                        if !click {
                            let width = f32::from(hit.size.width);
                            let height = f32::from(hit.size.height);
                            ensure!(width >= 12. && height >= 8., "collapsed label {name}");
                            println!(
                                "MAGS_PREFAB_PAINT {}",
                                json!({"tag":name,"w":width,"h":height})
                            );
                            return Ok(true);
                        }
                        if hold_ms != 0 {
                            hold_visible = true;
                            return Ok(false);
                        }
                        if let Some(guard) = &self.read_focus {
                            ensure!(
                                cx.active_window() == Some(self.window)
                                    && guard.pane.is_focused(w)
                                    && !guard.state.borrow().poisoned
                                    && guard.state.borrow().interrupted.is_none(),
                                "lost focus before Inspector click"
                            );
                            guard.state.borrow_mut().dispatching = true;
                        }
                        println!("MAGS_COMPONENT_CLICK {name}");
                        w.dispatch_event(
                            PlatformInput::MouseMove(MouseMoveEvent {
                                position: at,
                                pressed_button: None,
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
                        if let Some(guard) = &self.read_focus {
                            ensure!(
                                w.is_window_active()
                                    && cx.active_window() == Some(self.window)
                                    && !guard.state.borrow().poisoned,
                                "interrupted Inspector click"
                            );
                        }
                        w.dispatch_event(
                            PlatformInput::MouseDown(MouseDownEvent {
                                position: at,
                                button: MouseButton::Left,
                                click_count: 1,
                                modifiers: Default::default(),
                                first_mouse: false,
                            }),
                            cx,
                        );
                        if let Some(guard) = &self.read_focus {
                            ensure!(
                                w.is_window_active()
                                    && cx.active_window() == Some(self.window)
                                    && !guard.state.borrow().poisoned,
                                "interrupted Inspector click"
                            );
                        }
                        w.dispatch_event(
                            PlatformInput::MouseUp(MouseUpEvent {
                                position: at,
                                button: MouseButton::Left,
                                click_count: 1,
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
                        if let Some(guard) = &self.read_focus {
                            guard.state.borrow_mut().dispatching = false;
                            ensure!(
                                !guard.state.borrow().poisoned,
                                "interrupted Inspector click"
                            );
                        }
                        return Ok(true);
                    }
                    dy = (y + height * 0.5 - v).clamp(-height * 0.8, height * 0.8);
                }
                w.dispatch_event(
                    PlatformInput::Scroll(ScrollEvent {
                        position: point(px(x + width * 0.5), px(y + height * 0.5)),
                        delta: ScrollDelta::Pixels(point(px(0.), px(dy))),
                        ..Default::default()
                    }),
                    cx,
                );
                Ok(false)
            })??;
            if clicked {
                return Ok(());
            }
            if hold_visible {
                // The next iteration remeasures and revalidates the original
                // ticket after the optional capture delay.
                println!("MAGS_FIND_CAPTURE source");
                wait(cx, hold_ms).await;
                hold_ms = 0;
            }
        }
        anyhow::bail!("no visible {name}")
    }

    async fn idle(&self, cx: &mut AsyncApp, step: &str) -> Result<()> {
        for _ in 0..100 {
            wait(cx, 60).await;
            let done = self.observe(cx, |s| Ok(!s.editor.busy && !s.editor.components.pending))?;
            if done {
                return self.clean(cx, |c| {
                    ensure!(
                        !c.data.is_null() && c.notice.is_empty(),
                        "unconfirmed {step}"
                    );
                    println!(
                        "MAGS_COMPONENT_STEP {}",
                        json!({"step":step,"revision":self.revision,
                        "propertyPage":c.data["detail"]["page"],"catalogPage":c.catalog["page"],
                        "field":c.field.is_some(),"confirm":c.confirm.is_some()})
                    );
                    Ok(())
                });
            }
        }
        anyhow::bail!("timeout at {step}")
    }

    async fn press(&self, cx: &mut AsyncApp, name: &'static str) -> Result<()> {
        self.click(cx, name).await?;
        self.idle(cx, name).await
    }

    async fn search(&self, cx: &mut AsyncApp, query: Option<&str>) -> Result<()> {
        self.press(cx, "component-search").await?;
        self.search_input(cx, query).await
    }

    async fn search_input(&self, cx: &mut AsyncApp, query: Option<&str>) -> Result<()> {
        let input = self.clean(cx, |c| {
            let field = c
                .field
                .as_ref()
                .ok_or_else(|| anyhow::anyhow!("search dialog did not open"))?;
            ensure!(c.accepts(&field.ticket));
            Ok(field.input.clone())
        })?;
        wait(cx, 210).await;
        cx.update_window(self.window, |_, w, cx| -> Result<()> {
            ensure!(
                w.is_window_active() && input.read(cx).focus_handle().is_focused(w),
                "search field unfocused"
            );
            if let Some(query) = query {
                input.update(cx, |f, cx| f.replace_text_in_range(None, query, w, cx));
                ensure!(input.read(cx).text == query && !input.read(cx).composition_pending());
            }
            let key = if query.is_some() { "enter" } else { "escape" };
            w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            Ok(())
        })??;
        self.idle(
            cx,
            if query.is_some() {
                "search"
            } else {
                "cancel-search"
            },
        )
        .await?;
        self.clean(cx, |c| {
            ensure!(
                c.field.is_none() && c.catalog["query"].as_str() == query,
                "unexpected catalog"
            );
            Ok(())
        })
    }
}

impl Replay {
    /// Verify where focus landed naturally. Do not set focus or call the picker
    /// commands here. Dispatch both events to catch key-up activation as well.
    async fn picker_key(
        &self,
        cx: &mut AsyncApp,
        from: Spot,
        step: &str,
        key: &'static str,
    ) -> Result<()> {
        let held = step == "key-held";
        let ime = step == "key-ime";
        for _ in 0..20 {
            wait(cx, 75).await;
            let Some(owner) = self.clean(cx, |c| {
                ensure!(!c.pending && c.field.is_none() && !c.catalog.is_null());
                ensure!(c.confirm.is_some() == (from == Spot::Review));
                Ok(c.picker.mounted(from))
            })?
            else {
                continue;
            };
            if cx.update_window(self.window, |_, w, cx| {
                if !w.is_window_active()
                    || !owner.is_focused(w)
                    || cx.active_window() != Some(self.window)
                    || w.pending_input().is_some()
                    || w.modifiers().modified()
                {
                    return false;
                }
                let keystroke = Keystroke::parse(key).unwrap();
                println!(
                    "MAGS_COMPONENT_KEY {}",
                    json!({"step":step,"from":format!("{from:?}"),
                    "key":key,"held":held,"ime":ime})
                );
                w.dispatch_event(
                    PlatformInput::KeyDown(KeyDownEvent {
                        keystroke: keystroke.clone(),
                        is_held: held,
                        prefer_character_input: ime,
                    }),
                    cx,
                );
                w.dispatch_event(PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }), cx);
                true
            })? {
                return self.idle(cx, step).await;
            }
        }
        anyhow::bail!("wrong picker focus at {step}, expected {from:?}")
    }

    async fn navigate_picker(&self, cx: &mut AsyncApp) -> Result<()> {
        use Spot::Row;
        self.clean(cx, |c| {
            ensure!(
                c.catalog["page"] == 0
                    && c.catalog["pages"].as_u64().is_some_and(|p| p >= 2)
                    && c.catalog["items"]
                        .as_array()
                        .is_some_and(|items| items.len() == 8)
            );
            Ok(())
        })?;
        for (from, step, key, page) in [
            (Row(0), "key-down", "down", 0),
            (Row(1), "key-up", "up", 0),
            (Row(0), "key-end", "end", 0),
            (Row(7), "key-next", "down", 1),
            (Row(0), "key-prev", "up", 0),
            (Row(7), "key-home", "home", 0),
            (Row(0), "key-search", "/", 0),
        ] {
            self.picker_key(cx, from, step, key).await?;
            self.clean(cx, |c| {
                ensure!(
                    c.catalog["page"] == page
                        && c.confirm.is_none()
                        && c.field.is_some() == (step == "key-search"),
                    "picker moved unexpectedly at {step}"
                );
                Ok(())
            })?;
        }
        self.search_input(cx, Some("Rigidbody")).await?;
        self.clean(cx, |c| {
            let first = &c.catalog["items"][0];
            ensure!(
                first["type"]
                    .as_str()
                    .is_some_and(|t| t.starts_with("UnityEngine.Rigidbody,"))
                    && first["reason"] == "",
                "no eligible Rigidbody in the first row"
            );
            Ok(())
        })?;
        for step in ["key-held", "key-ime", "key-review"] {
            self.picker_key(cx, Row(0), step, "enter").await?;
        }
        Ok(())
    }
}

async fn run(app: &WeakEntity<StudioApp>, cx: &mut AsyncApp, root: PathBuf) -> Result<()> {
    let id = std::env::var("MAGS_COMPONENT_ID")?;
    let epoch = std::env::var("MAGS_COMPONENT_EPOCH")?;
    let pid = std::env::var("MAGS_COMPONENT_PID")?.parse::<u32>()?;
    let write = std::env::var("MAGS_COMPONENT_WRITE").as_deref() == Ok("1");
    let keys = std::env::var("MAGS_COMPONENT_KEYS").as_deref() == Ok("1");
    ensure!(!(write && keys), "keep the keyboard replay read only");
    let prerequisite = std::env::var_os("MAGS_COMPONENT_PREREQUISITE").is_some();
    ensure!(
        !prerequisite
            || (keys
                && !write
                && std::env::var("MAGS_COMPONENT_PREREQUISITE").as_deref() == Ok("1")),
        "Prerequisite checks require the read-only picker"
    );
    let find = std::env::var_os("MAGS_COMPONENT_FIND")
        .map(|_| std::env::var("MAGS_COMPONENT_FIND"))
        .transpose()?;
    let nested = std::env::var_os("MAGS_COMPONENT_NESTED").is_some();
    let prefab = std::env::var_os("MAGS_COMPONENT_PREFAB").is_some();
    let revert = std::env::var_os("MAGS_COMPONENT_REVERT").is_some();
    let toggle = std::env::var_os("MAGS_COMPONENT_TOGGLE").is_some();
    let structure = std::env::var_os("MAGS_COMPONENT_STRUCTURE").is_some();
    let source_name = if structure {
        ensure!(
            !toggle
                && !write
                && !keys
                && !prefab
                && !revert
                && !nested
                && find.is_none()
                && structure::marked(&root)
        );
        "Bell"
    } else if toggle {
        ensure!(
            !write
                && !keys
                && !prefab
                && !revert
                && !nested
                && find.is_none()
                && toggle::marked(&root)
        );
        "Bell"
    } else if revert {
        ensure!(write && !prefab && !keys && !nested && find.is_none() && revert::marked(&root));
        "Pier Lantern"
    } else if prefab {
        ensure!(!write && !keys && !nested && find.is_none() && prefab::marked(&root));
        "Pier Lantern"
    } else if nested {
        ensure!(!write && !keys && find.is_none() && nested::marked(&root));
        "Board"
    } else if let Some(target) = &find {
        ensure!(
            !write
                && !keys
                && find::marked(&root)
                && target.starts_with("GlobalObjectId_")
                && target != &id
        );
        "Main Camera"
    } else {
        "Bell"
    };
    ensure!(id.starts_with("GlobalObjectId_") && !epoch.is_empty() && pid > 0);
    let lab = root.clone();
    let session = app
        .update(cx, |s, _| {
            s.backend
                .rt
                .spawn(async move { EditorSession::attach(&lab).await.ok() })
        })?
        .await?
        .ok_or_else(|| anyhow::anyhow!("unavailable attached lab"))?;
    ensure!(
        session.pid == pid
            && session.epoch.as_deref() == Some(epoch.as_str())
            && session.version == "6000.5.10f1"
            && session.supports("editor_objects")
    );
    let start = Instant::now();
    let (window, owner, pane) = loop {
        wait(cx, 120).await;
        ensure!(
            start.elapsed() < Duration::from_secs(15),
            "no marked, clean scene with the expected saved source"
        );
        if let Some(value) = app.update(cx, |s, _| {
            let e = &mut s.editor;
            let mut rows = e.rows.iter().filter(|r| {
                r["name"] == source_name
                    && r["scene"] == SCENE
                    && (!(prefab || revert) || r["id"] == id)
            });
            let row = rows.next()?;
            if s.backend.studio().is_some()
                || e.lab.as_ref() != Some(&root)
                || e.link.as_ref()?.root != root
                || !marked(&root)
                || !e.connected
                || !e.modern
                || e.busy
                || e.drag.is_some()
                || e.capture
                || e.state["playing"] != false
                || e.state["dirty"] != false
                || e.state["activeScene"] != SCENE
                || e.state["componentInspector"] != 1
                || e.state["epoch"] != epoch
                || row["id"] != id
                || find
                    .as_deref()
                    .is_some_and(|target| !find::twins(&e.rows, target))
                || (nested && !nested::boards(&e.rows, &id))
                || ((prefab || revert) && !find::twins(&e.rows, &id))
                || (!nested && rows.next().is_some())
                || !session.validate().is_ok_and(|h| !h.is_playing)
            {
                return None;
            }
            let window = e.windows.main?;
            e.object("select", json!({"id":id}));
            Some((window, e.keys.clone(), s.focus.clone()))
        })? {
            break value;
        }
    };
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
        w.focus(&pane, cx);
    })?;
    let start = Instant::now();
    let (revision, tree, stamp) = loop {
        wait(cx, 100).await;
        ensure!(
            start.elapsed() < Duration::from_secs(12),
            "no component snapshot for the selected source"
        );
        if !cx.update_window(window, |_, w, _| w.is_window_active() && pane.is_focused(w))? {
            continue;
        }
        if let Some(result) = app.update(cx, |s, _| {
            let e = &s.editor;
            (!e.busy
                && e.state["selection"]["id"] == id
                && e.components.data["components"].is_array()
                && !e.components.stamp.is_null())
            .then(|| {
                (
                    e.state["revision"].clone(),
                    e.state["treeRevision"].clone(),
                    e.components.stamp.clone(),
                )
            })
        })? {
            break result;
        }
    };
    let mut test = Replay {
        read_focus: None,
        app: app.clone(),
        root,
        session,
        id,
        source_name,
        window,
        owner,
        revision,
        tree,
        stamp,
        reviewing_override: false,
        reviewing_structure: false,
    };
    test.observe(cx, |_| Ok(()))?;
    cx.update_window(window, |_, w, cx| {
        w.dispatch_keystroke(Keystroke::parse("ctrl-3").unwrap(), cx);
    })?;
    test.idle(cx, "ctrl-3").await?;
    if structure {
        return structure::run(&mut test, cx).await;
    }
    if toggle {
        return toggle::run(&mut test, cx).await;
    }
    if revert {
        return revert::run(&mut test, cx).await;
    }
    if nested || prefab {
        test.read_focus = Some(ReadFocus::watch(&test, pane.clone(), cx)?);
        if prefab {
            prefab::run(&test, cx).await?;
        } else {
            nested::run(&test, cx).await?;
        }
        // A blur during the last receipt or capture cannot be counted as
        // completion without the same validation as the next input boundary.
        let (ticket, page) = test.clean(cx, |c| Ok((c.token.clone(), c.data.clone())))?;
        test.stable_before_input(cx, &ticket, &page).await?;
        return Ok(());
    }
    if let Some(target) = find {
        return find::run(&test, cx, &target).await;
    }
    let key = test.clean(cx, |c| {
        let entries = c.data["components"].as_array().unwrap();
        let mut boxes = entries
            .iter()
            .filter(|v| matches!(v["name"].as_str(), Some("Box Collider" | "BoxCollider")));
        let entry = boxes
            .next()
            .ok_or_else(|| anyhow::anyhow!("no Box Collider"))?;
        ensure!(boxes.next().is_none() && entry["key"].as_str().is_some_and(|k| !k.is_empty()));
        Ok(entry["key"].clone())
    })?;
    test.press(cx, "component-read-box").await?;
    let pages = test.clean(cx, |c| {
        let d = &c.data["detail"];
        ensure!(d["key"] == key && d["page"] == 0);
        Ok(d["pages"].as_u64().unwrap_or(1))
    })?;
    if pages > 1 {
        test.press(cx, "property-next").await?;
        test.clean(cx, |c| {
            ensure!(c.data["detail"]["page"] == 1);
            Ok(())
        })?;
        test.press(cx, "property-prev").await?;
        test.clean(cx, |c| {
            ensure!(c.data["detail"]["page"] == 0);
            Ok(())
        })?;
    }
    test.press(cx, "component-fold").await?;
    test.clean(cx, |c| {
        ensure!(c.data["detail"].is_null());
        Ok(())
    })?;
    test.search(cx, None).await?;
    test.search(cx, Some("")).await?;
    if test.clean(cx, |c| Ok(c.catalog["pages"].as_u64().unwrap_or(1) > 1))? {
        test.press(cx, "catalog-next").await?;
        test.clean(cx, |c| {
            ensure!(c.catalog["page"] == 1);
            Ok(())
        })?;
        test.press(cx, "catalog-prev").await?;
        test.clean(cx, |c| {
            ensure!(c.catalog["page"] == 0);
            Ok(())
        })?;
    }
    if keys {
        test.navigate_picker(cx).await?;
    } else {
        test.search(cx, Some("Rigidbody")).await?;
        test.press(cx, "component-add-rigidbody").await?;
    }
    test.clean(cx, |c| {
        let Some(q) = &c.confirm else {
            anyhow::bail!("no Add prompt")
        };
        ensure!(
            q["op"] == "add"
                && q["type"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("UnityEngine.Rigidbody,"))
                && q["signature"].is_string()
                && q["signature"] == c.catalog["signature"]
        );
        Ok(())
    })?;
    if keys {
        let ticket = test.clean(cx, |c| Ok(c.token.clone()))?;
        test.picker_key(cx, Spot::Review, "key-repeat", "enter")
            .await?;
        test.clean(cx, |c| {
            ensure!(
                c.accepts(&ticket) && c.confirm.as_ref().is_some_and(|a| a["op"] == "add"),
                "Enter escaped or changed the pending review"
            );
            Ok(())
        })?;
        test.picker_key(cx, Spot::Review, "key-cancel", "escape")
            .await?;
    } else {
        test.press(cx, "component-cancel").await?;
    }
    test.clean(cx, |c| {
        ensure!(c.confirm.is_none() && c.catalog["query"] == "Rigidbody");
        Ok(())
    })?;
    if keys {
        test.picker_key(cx, Spot::Row(0), "key-close", "escape")
            .await?;
        ensure!(
            cx.update_window(window, |_, w, _| w.is_window_active() && pane.is_focused(w))?,
            "closing the picker lost the owning pane"
        );
    } else {
        test.press(cx, "component-close").await?;
    }
    test.clean(cx, |c| {
        ensure!(c.catalog.is_null());
        Ok(())
    })?;
    if prerequisite {
        prerequisite::run(&test, cx).await?;
    }
    test.press(cx, "component-read-box").await?;
    for page in 0..pages.min(64) {
        let found = test.clean(cx, |c| {
            let d = &c.data["detail"];
            ensure!(d["key"] == key && d["page"] == page);
            Ok(trigger(&c.data).is_some())
        })?;
        if found {
            break;
        }
        if page + 1 < pages {
            test.press(cx, "property-next").await?;
        }
    }
    let (ticket, signature, page) = test.clean(cx, |c| {
        let p = trigger(&c.data).ok_or_else(|| anyhow::anyhow!("missing Is Trigger property"))?;
        ensure!(
            p["value"] == true
                && (!write || p["editable"] == true)
                && c.data["signature"].as_str().is_some_and(|v| !v.is_empty())
        );
        Ok((
            c.token.clone(),
            c.data["signature"].clone(),
            c.data["detail"]["page"].clone(),
        ))
    })?;
    println!(
        "MAGS_COMPONENT_BASE {}",
        json!({"revision":test.revision,"page":page,
        "signature":signature,"key":key,"pages":pages,"trigger":true,"write":write})
    );
    if write {
        test.edit_and_undo(cx, &ticket, &key, &signature, &page)
            .await?;
    }
    println!("MAGS_COMPONENT_DONE {}", json!({"write":write}));
    Ok(())
}

impl Replay {
    async fn edit_and_undo(
        &self,
        cx: &mut AsyncApp,
        ticket: &Option<Arc<()>>,
        key: &Value,
        signature: &Value,
        page: &Value,
    ) -> Result<()> {
        self.clean(cx, |c| {
            ensure!(
                c.accepts(ticket)
                    && c.confirm.is_none()
                    && c.catalog.is_null()
                    && c.data["detail"]["key"] == *key
                    && c.data["signature"] == *signature
            );
            Ok(())
        })?;
        self.click(cx, "property-is-trigger").await?;
        let pending = self.observe(cx, |s| {
            let c = &s.editor.components;
            ensure!(
                s.editor.busy && c.pending && !c.accepts(ticket),
                "no edit ticket"
            );
            Ok(c.token.clone())
        })?;
        let start = Instant::now();
        let revision = loop {
            wait(cx, 8).await;
            ensure!(
                start.elapsed() < Duration::from_secs(6),
                "unconfirmed edit, no Undo"
            );
            if let Some(rev) = self.observe(cx, |s| {
                let e = &s.editor;
                if e.busy {
                    return Ok(None);
                }
                let c = &e.components;
                let state = &e.state;
                ensure!(
                    !c.pending
                        && !c.accepts(&pending)
                        && c.token.is_some()
                        && !c.accepts(ticket)
                        && c.notice == "Applied in Unity · Undo available"
                        && state["componentEdited"] == true
                        && state["dirty"] == true
                        && state["treeRevision"] == self.tree
                        && state["revision"].as_u64() > self.revision.as_u64()
                        && c.data == state["inspector"]
                        && c.data["detail"]["key"] == *key
                        && c.data["detail"]["page"] == *page
                        && c.data["signature"].is_string()
                        && c.data["signature"] != *signature
                        && trigger(&c.data).is_some_and(|p| p["value"] == false)
                        && e.panel == Panel::Inspector
                        && c.field.is_none()
                        && c.confirm.is_none(),
                    "edit identity or response uncertain, no Undo"
                );
                println!(
                    "MAGS_COMPONENT_EDIT {}",
                    json!({"revision":state["revision"],"trigger":false,
                    "signature":c.data["signature"],"dirty":true,"confirmed":true})
                );
                Ok(Some((state["revision"].clone(), s.focus.clone())))
            })? {
                break rev;
            }
        };
        // The actual shortcut dispatch occurs in this same GPUI turn. The
        // bridge verifies the supplied revision again before calling Undo.
        cx.update_window(self.window, |_, w, cx| -> Result<()> {
            ensure!(
                w.is_window_active() && revision.1.is_focused(w),
                "focus changed, no Undo"
            );
            w.dispatch_keystroke(Keystroke::parse("ctrl-z").unwrap(), cx);
            Ok(())
        })??;
        self.observe(cx, |s| {
            ensure!(s.editor.busy, "Undo was not dispatched");
            Ok(())
        })?;
        for _ in 0..100 {
            wait(cx, 60).await;
            if let Some(after) = self.observe(cx, |s| {
                let e = &s.editor;
                if e.busy {
                    return Ok(None);
                }
                ensure!(
                    e.state["revision"].as_u64() > revision.0.as_u64(),
                    "unconfirmed Undo"
                );
                Ok(Some(
                    json!({"revision":e.state["revision"],"dirty":e.state["dirty"]}),
                ))
            })? {
                println!("MAGS_COMPONENT_UNDO {after}");
                return Ok(());
            }
        }
        anyhow::bail!("Undo receipt not observed, verify in Unity")
    }
}

#[cfg(test)]
mod read_focus_tests {
    use super::{Duration, FocusDecision::*, FocusWait, Instant, FOCUS_BUDGET, FOCUS_STABLE};

    #[test]
    fn activation_requires_a_stable_window_and_a_matching_identity_check() {
        let start = Instant::now();
        let mut gate = FocusWait::default();
        assert_eq!(gate.sample(true, true, true, start), Ready);
        assert_eq!(gate.sample(false, true, true, start), Wait);
        let active = start + Duration::from_millis(1800);
        assert_eq!(gate.sample(true, true, true, active), Wait);
        assert_eq!(
            gate.sample(
                true,
                true,
                true,
                active + FOCUS_STABLE - Duration::from_millis(1)
            ),
            Wait
        );
        assert_eq!(
            gate.sample(true, true, true, active + FOCUS_STABLE),
            Verify(1)
        );
        assert!(gate.verified(1, active + FOCUS_STABLE));
        assert_eq!(gate.sample(true, true, true, active + FOCUS_STABLE), Ready);
        assert_eq!(gate.spent, Duration::from_millis(1950));
    }

    #[test]
    fn a_second_blur_invalidates_an_outstanding_identity_ping() {
        let start = Instant::now();
        let mut gate = FocusWait::default();
        gate.sample(false, true, true, start);
        gate.sample(true, true, true, start);
        assert_eq!(
            gate.sample(true, true, true, start + FOCUS_STABLE),
            Verify(1)
        );
        assert_eq!(gate.sample(false, true, true, start + FOCUS_STABLE), Wait);
        gate.sample(true, true, true, start + FOCUS_STABLE);
        assert_eq!(
            gate.sample(true, true, true, start + FOCUS_STABLE * 2),
            Verify(2)
        );
        assert!(!gate.verified(1, start + FOCUS_STABLE * 2));
        assert_eq!(
            gate.sample(true, true, true, start + FOCUS_STABLE * 2),
            Refuse
        );
    }

    #[test]
    fn changed_window_pending_input_and_partial_click_cannot_be_resumed() {
        for (owner, quiet, dispatching) in [
            (false, true, false),
            (true, false, false),
            (true, true, true),
        ] {
            let start = Instant::now();
            let mut gate = FocusWait::default();
            gate.dispatching = dispatching;
            assert_eq!(gate.sample(false, owner, quiet, start), Refuse);
            gate.dispatching = false;
            assert_eq!(gate.sample(true, true, true, start + FOCUS_STABLE), Refuse);
            assert!(!gate.verified(1, start + FOCUS_STABLE));
        }
    }

    #[test]
    fn deadline_is_cumulative_and_covers_the_final_identity_ping() {
        let start = Instant::now();
        let mut gate = FocusWait::default();
        gate.sample(false, true, true, start);
        let first = start + Duration::from_secs(2);
        gate.sample(true, true, true, first - FOCUS_STABLE);
        assert!(gate.verified(1, first));
        gate.sample(false, true, true, first);
        gate.sample(true, true, true, first);
        assert_eq!(
            gate.sample(true, true, true, first + FOCUS_STABLE),
            Verify(2)
        );
        assert!(!gate.verified(2, start + FOCUS_BUDGET));
        let mut never_returns = FocusWait::default();
        never_returns.sample(false, true, true, start);
        assert_eq!(
            never_returns.sample(false, true, true, start + FOCUS_BUDGET),
            Refuse
        );
    }
}
