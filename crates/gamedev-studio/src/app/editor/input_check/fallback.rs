//! Native Scene toolbar replay, strictly for the synthetic protocol-1 peer.
//! Exercise the real handoff checks, then intercept before OS activation.
use super::*;
use gpui::{Div, Stateful};
use std::path::Path;

fn enabled() -> bool {
    std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("scene-still")
        && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
}

fn disposable(root: &Path) -> bool {
    enabled()
        && root.canonicalize().ok().as_deref() == Some(root)
        && ["ProjectSettings", ".git"].iter().all(|f| {
            root.join(f)
                .symlink_metadata()
                .is_err_and(|err| err.kind() == std::io::ErrorKind::NotFound)
        })
        && [".mags-disposable", ".mags-still-fixture"].iter().all(|f| {
            root.join(f)
                .symlink_metadata()
                .is_ok_and(|s| s.is_file() && s.len() == 0)
        })
}

pub(in crate::app::editor) fn simulated_pid(e: &Editor) -> Option<u32> {
    let root = e.lab.as_ref()?;
    let peer = e.peer.as_ref()?;
    (e.connected
        && e.version == "Still fixture"
        && peer.pid > 0
        && peer.pid <= i32::MAX as u32
        && &peer.project == root
        && &e.link.as_ref()?.root == root
        && disposable(root)
        && std::env::var("MAGS_STILL_PID").ok()? == peer.pid.to_string())
    .then_some(peer.pid)
}

pub(in crate::app::editor) fn button(
    name: &'static str,
    view: Stateful<Div>,
    cx: &mut Context<StudioApp>,
) -> Stateful<Div> {
    if !enabled() {
        return view;
    }
    let weak = cx.entity().downgrade();
    view.relative().child(
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, _, cx| {
                if let Some(app) = weak.upgrade() {
                    app.read(cx)
                        .editor
                        .lab_targets
                        .borrow_mut()
                        .insert(name, bounds);
                }
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

pub(in crate::app::editor) fn surface(view: Div, e: &Editor, label: Option<&str>) -> Div {
    if e.lab.is_none() || !enabled() {
        return view;
    }
    let key = match label {
        None => "fallback-game",
        Some("Camera still") => "fallback-camera",
        Some(s)
            if s.starts_with("Saved still · Read-only · ")
                && s.ends_with(" · Screenshot unavailable") =>
        {
            "fallback-saved"
        }
        Some(s) if s.starts_with("No readable saved still") => "fallback-missing",
        Some(s) if s.starts_with("No frames · choose") => "fallback-empty",
        Some(_) => "fallback-other",
    };
    let targets = e.lab_targets.clone();
    view.relative().child(
        gpui::canvas(
            |_, _, _| {},
            move |bounds, _, _, _| {
                targets.borrow_mut().insert(key, bounds);
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full(),
    )
}

impl StudioApp {
    pub(super) fn check_scene_still(&mut self, cx: &mut Context<Self>) {
        if self.backend.studio().is_some() || !self.editor.lab.as_deref().is_some_and(disposable) {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            if let Err(error) = replay(&this, cx).await {
                eprintln!("MAGS_STILL_FAILED {error}");
            }
            cx.update(|app| app.quit());
        }));
    }
}

fn ready(s: &StudioApp) -> bool {
    let e = &s.editor;
    simulated_pid(e).is_some()
        && s.backend.studio().is_none()
        && s.editor_visible()
        && s.editor_unobstructed()
        && s.tab == Tab::Home
        && e.rows.len() == 1
        && e.state["activeScene"] == "Assets/Still.unity"
        && e.state["dirty"] == false
        && e.state["playing"] == false
        && e.drag.is_none()
        && e.camera_drag.is_none()
        && e.picture.is_none()
        && e.game.is_none()
        && !e.capture
        && !e.game_ready()
}

async fn replay(this: &gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) -> Result<()> {
    let case = std::env::var("MAGS_STILL_CASE")?;
    let expected = match case.as_str() {
        "legacy" => "fallback-camera",
        "saved" | "retired" => "fallback-saved",
        "missing" => "fallback-missing",
        _ => anyhow::bail!("unknown case"),
    };
    let hold = std::env::var("MAGS_STILL_HOLD")?
        .parse::<u64>()?
        .clamp(1, 12);
    let started = Instant::now();
    let (window, focus, owner) = loop {
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        ensure!(
            started.elapsed() < Duration::from_secs(12),
            "missing fixture"
        );
        if let Some(setup) = this.update(cx, |s, _| {
            ready(s).then_some((
                s.editor.windows.main?,
                s.focus.clone(),
                s.editor.keys.clone(),
            ))
        })? {
            break setup;
        }
    };
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
        w.focus(&focus, cx);
    })?;
    let start = Instant::now();
    while !cx.update_window(window, |_, w, _| w.is_window_active())? {
        ensure!(start.elapsed() < Duration::from_secs(4), "inactive display");
        cx.background_executor()
            .timer(Duration::from_millis(75))
            .await;
    }
    for step in [
        "show", "inspect", "split", "game", "return", "open", "hide", "done",
    ] {
        let split = matches!(step, "game" | "return");
        let surface = if step == "show" || (step == "done" && case != "missing") {
            "fallback-empty"
        } else {
            expected
        };
        let began = Instant::now();
        let (position, record) = loop {
            cx.background_executor()
                .timer(Duration::from_millis(115))
                .await;
            ensure!(
                began.elapsed() < Duration::from_secs(6),
                "missing paint or reply before {step}"
            );
            if let Some(sample)=this.update(cx,|s,_|{
                let e=&s.editor;
                if !ready(s) || e.windows.main!=Some(window) || !Arc::ptr_eq(&owner,&e.keys)
                    || e.busy || e.opening_unity || e.cache_request.is_some()
                    || (e.mode==Mode::Playtest)!=split {return None;}
                let mut hits=e.lab_targets.borrow_mut();
                let scene=*hits.get(surface)?;
                let game=hits.remove("fallback-game");
                if scene.size.width<px(80.) || scene.size.height<px(50.) || game.is_some()!=split
                    || game.is_some_and(|b| b.origin.x<scene.origin.x+scene.size.width-px(1.) || b.size.width<px(80.)) {
                    return None;
                }
                let position=match step {
                    "show"|"hide"=>hits.get("fallback-still")?.center(),
                    "open"=>hits.get("fallback-open")?.center(),
                    "game"=>game?.center(),
                    _=>scene.center(),
                };
                let proof=serde_json::json!({
                    "step":step,"surface":surface,"split":split,"modern":e.modern,
                    "visible":e.showing_reference(),"live":e.still.is_some(),"saved":e.cached.is_some(),
                    "missing":e.missing_capture,"button":e.still_label(),"open":hits.contains_key("fallback-open"),
                    "requests":e.unity_focus_requests,"capture":e.capture,"play":e.state["playing"],
                    "dirty":e.state["dirty"],"freshGame":e.game.is_some(),
                    "handoff":if step=="hide"{Some(e.message.clone())}else{None},
                });
                hits.clear();
                Some((position, proof))
            })? {break sample;}
        };
        println!("MAGS_STILL_INPUT {record}");
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(w.is_window_active(), "window deactivated before {step}");
            match step {
                "split" | "return" => {
                    w.focus(&focus, cx);
                    w.dispatch_keystroke(
                        Keystroke::parse(if split { "ctrl-1" } else { "ctrl-2" }).unwrap(),
                        cx,
                    );
                }
                "done" => {}
                "hide" if case == "missing" => {}
                _ => {
                    let button = MouseButton::Left;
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
                            button,
                            click_count: 1,
                            first_mouse: false,
                            modifiers: Default::default(),
                        }),
                        cx,
                    );
                    w.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent {
                            position,
                            button,
                            click_count: 1,
                            modifiers: Default::default(),
                        }),
                        cx,
                    );
                }
            }
            Ok(())
        })??;
        if step == "inspect" {
            cx.background_executor()
                .timer(Duration::from_secs(hold))
                .await;
        }
    }
    println!("MAGS_STILL_DONE");
    Ok(())
}
