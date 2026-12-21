//! Held-pointer exercise of the real XYZ canvas. Uses only the disconnected,
//! explicitly marked camera lab. No Unity lookup, script save or global input.
use super::*;
use gpui::{AppContext, Keystroke, PlatformInput, Point};
use std::time::Duration;

#[derive(Clone, Copy)]
enum Event {
    Open,
    Seek,
    Insert,
    Down(usize),
    Move(f32, f32),
    Release,
    Outside,
    Key(&'static str),
    Observe,
}

fn session(app: &StudioApp) -> Option<(&Transport, gpui::AnyWindowHandle)> {
    let (w, scene) = app.trim_lab_window()?;
    let t = &app.cutscene_ui.transport;
    let (root, rel, plan) = t.source.as_ref()?;
    if !scene
        || app.palette_open
        || app.cutscene_ui.busy.is_some()
        || app.backend.studio().is_some()
        || t.mix.open
        || t.started.is_some()
        || t.dragging
        || t.shot() != 0
        || root != &PathBuf::from(std::env::var_os("MAGS_EDITOR_LAB")?)
        || root.file_name()? != "Project"
        || root.join("ProjectSettings").exists()
        || root.join(".git").exists()
        || rel != "Design/cutscenes/pier-lights.toml"
        || plan.name != "pier-lights"
        || plan.shots.len() != 3
        || plan.shots[0].id != "approach"
        || plan.shots[0].end != 2.4
        || t.draft.as_ref().is_some_and(|d| {
            d.stale
                || d.camera().is_none_or(|c| {
                    c.review.is_some() || c.exact.is_some() || c.frame.imported.is_some()
                })
        })
    {
        return None;
    }
    for marker in [
        ".mags-disposable",
        ".mags-trim-test",
        ".mags-camera-test",
        ".mags-camera-drag",
    ] {
        let meta = root.join(marker).symlink_metadata().ok()?;
        if !meta.is_file() || meta.len() != 0 {
            return None;
        }
    }
    Some((t, w))
}

#[derive(Clone, Copy)]
struct Press {
    at: Point<Pixels>,
    span: f32,
    latest: Point<Pixels>,
}

fn step(
    app: &StudioApp,
    name: &str,
    event: Event,
    held: &mut Option<Press>,
) -> Option<(
    gpui::AnyWindowHandle,
    Option<Point<Pixels>>,
    serde_json::Value,
)> {
    let (t, w) = session(app)?;
    let c = t.draft.as_ref().and_then(Draft::camera);
    if c.is_some() == matches!(name, "open" | "finish") || c.is_some_and(|c| c.index != 0) {
        return None;
    }
    let bounds = c.and_then(|c| c.ruler.get());
    let plan = &t.source.as_ref()?.2;
    let draft = c.map(|c| &c.frame);
    let drag = c.and_then(|c| c.drag.as_ref());
    let preview = drag.and_then(|d| d.preview.as_ref());
    let pos = match event {
        Event::Open => Some(t.targets[8].get()?.center()),
        Event::Seek => Some(point(bounds?.center().x, bounds?.top() + px(8.))),
        Event::Insert => Some(t.targets[9].get()?.center()),
        Event::Down(axis) => {
            if held.is_some() || drag.is_some() {
                return None;
            }
            let (at, span) = c?.drag_lab_point(axis, 1)?;
            *held = Some(Press {
                at,
                span,
                latest: at,
            });
            Some(at)
        }
        Event::Move(fraction, dy) => {
            let press = held.as_mut()?;
            press.latest = point(press.at.x + px(fraction * press.span), press.at.y + px(dy));
            Some(press.latest)
        }
        Event::Release => Some(held.take()?.latest),
        Event::Outside => {
            let press = held.take()?;
            Some(point(press.latest.x, bounds?.top() - px(4.)))
        }
        Event::Key(_) | Event::Observe => None,
    };
    let rect = bounds.map(|b| [b.left(), b.top(), b.right(), b.bottom()].map(f32::from));
    let state = serde_json::json!({
        "before":name,"keys":draft.map(|f|&f.keys),"plan":&plan.shots[0].camera.keys,
        "cursor":draft.map(|f|f.cursor),"selected":draft.map(|f|f.selected),"held":drag.is_some(),
        "painted":drag.is_some_and(|d|d.painted.get()),"blocked":drag.is_some_and(|d|d.error.is_some()),
        "preview":preview.map(|p|&p.frame.keys),"previewPlan":preview.and_then(|p|p.projected.as_ref()),
        "undo":c.map(|s|s.undo.len()),"redo":c.map(|s|s.redo.len()),"notice":t.notice,
        "rect":rect,"position":pos.map(|p|[f32::from(p.x),f32::from(p.y)]),"scene":true
    });
    Some((w, pos, state))
}

pub(in crate::app::cutscenes::transport::trim) async fn run(
    this: gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
) {
    use Event::*;
    let inputs = [
        ("open", Open),
        ("seek", Seek),
        ("insert", Insert),
        ("time-down", Down(0)),
        ("time-first", Move(1. / 24., 0.)),
        ("time-second", Move(1. / 8., 3.)),
        ("time-up", Release),
        ("undo-time", Key("ctrl-z")),
        ("collision-down", Down(0)),
        ("collision", Move(0.5, 0.)),
        ("reject", Release),
        ("value-down", Down(1)),
        ("value", Move(0., -16.)),
        ("escape", Key("escape")),
        ("after-escape", Release),
        ("redo-time", Key("ctrl-shift-z")),
        ("outside-down", Down(0)),
        ("outside-move", Move(-1. / 8., 0.)),
        ("outside-up", Outside),
        ("height-down", Down(1)),
        ("height-first", Move(0., -8.)),
        ("height-second", Move(0., -16.)),
        ("height-preview", Observe),
        ("height-up", Release),
        ("undo-height", Key("ctrl-z")),
        ("redo-height", Key("ctrl-shift-z")),
        ("discard", Key("escape")),
        ("finish", Observe),
    ];
    let hold = std::env::var("MAGS_CAMERA_PREVIEW_SECONDS")
        .ok()
        .and_then(|n| n.parse::<u64>().ok())
        .filter(|n| (1..=12).contains(n))
        .unwrap_or(2);
    let mut held = None;
    let mut owner = None;
    for (name, event) in inputs {
        let delay = match name {
            "open" => 2600,
            "height-up" => 1000 * hold,
            _ => 435,
        };
        cx.background_executor()
            .timer(Duration::from_millis(delay))
            .await;
        let Ok(Some((window, pos, mut state))) =
            this.update(cx, |s, _| step(s, name, event, &mut held))
        else {
            eprintln!("MAGS_KEY_DRAG_ABORT {name} state");
            return;
        };
        if *owner.get_or_insert(window) != window {
            eprintln!("MAGS_KEY_DRAG_ABORT {name} window");
            return;
        }
        let sent = cx.update_window(window, |_, w, cx| {
            let size = w.viewport_size();
            if !w.is_window_active()
                || cx.active_window() != Some(window)
                || w.modifiers().modified()
                || w.pending_input().is_some()
                || pos.is_some_and(|p| {
                    p.x < px(8.)
                        || p.y < px(12.)
                        || p.x > size.width - px(8.)
                        || p.y > size.height - px(40.)
                })
            {
                return false;
            }
            state["viewport"] = serde_json::json!([f32::from(size.width), f32::from(size.height)]);
            if let Some(position) = pos {
                let button = MouseButton::Left;
                match event {
                    Down(_) => {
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
                                first_mouse: false,
                                click_count: 1,
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
                    }
                    Move(_, _) => {
                        w.dispatch_event(
                            PlatformInput::MouseMove(MouseMoveEvent {
                                position,
                                pressed_button: Some(button),
                                modifiers: Default::default(),
                            }),
                            cx,
                        );
                    }
                    Release | Outside => {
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
                    _ => super::super::check::click(position, w, cx),
                }
            } else if let Key(k) = event {
                w.dispatch_keystroke(Keystroke::parse(k).unwrap(), cx);
            }
            true
        });
        if !matches!(sent, Ok(true)) {
            eprintln!("MAGS_KEY_DRAG_ABORT {name} focus or target");
            return;
        }
        println!("MAGS_KEY_DRAG {state}");
    }
    println!("MAGS_KEY_DRAG_DONE");
}
