//! Native window input for one marked and attached North Pier fixture only.
//! No simulated operating-system input, retries of gestures, saves or fallback.
use super::ui::catalog::Spot;
use super::*;
mod find;
mod nested;
mod prefab;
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

struct Replay {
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
                    && e.state["dirty"] == false
                    && e.components.stamp == self.stamp
                    && e.components.origin == identity(&e.state)
                    && e.components.token.is_some(),
                "unexpected input, revision or content change"
            );
            read(&e.components)
        })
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
        let ticket = self.clean(cx, |c| Ok(c.token.clone()))?;
        for attempt in 0..(14 + usize::from(hold_ms > 0)) {
            self.app.update(cx, |s, cx| {
                s.editor.lab_targets.borrow_mut().clear();
                cx.notify();
            })?;
            wait(cx, 150).await;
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
                        println!("MAGS_COMPONENT_CLICK {name}");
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
                                click_count: 1,
                                modifiers: Default::default(),
                                first_mouse: false,
                            }),
                            cx,
                        );
                        w.dispatch_event(
                            PlatformInput::MouseUp(MouseUpEvent {
                                position: at,
                                button: MouseButton::Left,
                                click_count: 1,
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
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
                if !w.is_window_active() || !owner.is_focused(w) {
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
    let find = std::env::var_os("MAGS_COMPONENT_FIND")
        .map(|_| std::env::var("MAGS_COMPONENT_FIND"))
        .transpose()?;
    let nested = std::env::var_os("MAGS_COMPONENT_NESTED").is_some();
    let prefab = std::env::var_os("MAGS_COMPONENT_PREFAB").is_some();
    let source_name = if prefab {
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
                r["name"] == source_name && r["scene"] == SCENE && (!prefab || r["id"] == id)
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
                || (prefab && !find::twins(&e.rows, &id))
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
    let test = Replay {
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
    };
    test.observe(cx, |_| Ok(()))?;
    cx.update_window(window, |_, w, cx| {
        w.dispatch_keystroke(Keystroke::parse("ctrl-3").unwrap(), cx);
    })?;
    test.idle(cx, "ctrl-3").await?;
    if prefab {
        return prefab::run(&test, cx).await;
    }
    if nested {
        return nested::run(&test, cx).await;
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
