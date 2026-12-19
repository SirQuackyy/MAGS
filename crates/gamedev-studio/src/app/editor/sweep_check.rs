//! Sustained pointer and key input for the marked North Pier fixture only.
//! No synthetic events are sent to macOS or to a user's Unity window.
use super::*;
use gpui::{
    AppContext, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput, point,
};

fn pointer(
    x: f32,
    y: f32,
    button: MouseButton,
    action: &str,
    alt: bool,
    w: &mut Window,
    cx: &mut gpui::App,
) {
    let position = point(px(x), px(y));
    let modifiers = gpui::Modifiers {
        alt,
        ..Default::default()
    };
    let event = match action {
        "down" => PlatformInput::MouseDown(MouseDownEvent {
            button,
            position,
            click_count: 1,
            first_mouse: false,
            modifiers,
        }),
        "up" => PlatformInput::MouseUp(MouseUpEvent {
            button,
            position,
            click_count: 1,
            modifiers,
        }),
        _ => PlatformInput::MouseMove(MouseMoveEvent {
            position,
            pressed_button: (action == "move").then_some(button),
            modifiers,
        }),
    };
    w.dispatch_event(event, cx);
}
fn click(x: f32, y: f32, w: &mut Window, cx: &mut gpui::App) {
    for a in ["hover", "down", "up"] {
        pointer(x, y, MouseButton::Left, a, false, w, cx);
    }
}
fn key(name: &'static str, down: bool, w: &mut Window, cx: &mut gpui::App) {
    let keystroke = Keystroke::parse(name).unwrap();
    if down {
        w.dispatch_keystroke(keystroke, cx);
    } else {
        w.dispatch_event(PlatformInput::KeyUp(gpui::KeyUpEvent { keystroke }), cx);
    }
}
fn clean(e: &Editor) -> bool {
    e.connected
        && !e.busy
        && e.rows.len() == 47
        && e.rows[3]["name"] == "Pier Lantern"
        && e.state["activeScene"] == "Assets/North Pier.unity"
        && e.state["dirty"] == false
        && e.state["playing"] == false
        && e.picture
            .as_ref()
            .is_some_and(|p| p.transform_preview && now().saturating_sub(p.capture) < 500)
}
impl StudioApp {
    pub(super) fn check_sweep(&mut self, cx: &mut Context<Self>) {
        if self.editor.lab.is_none() {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            macro_rules! wait {
                ($n:expr) => {
                    cx.background_executor()
                        .timer(Duration::from_millis($n))
                        .await
                };
            }
            macro_rules! guard {
                ($ok:expr,$reason:expr) => {
                    if !$ok {
                        println!("MAGS_SWEEP_ABORT {}", $reason);
                        let _ = this.update(cx, |s, _| {
                            s.editor.cancel_camera();
                            s.editor.finish(false);
                        });
                        wait!(600);
                        cx.update(|cx| cx.quit());
                        return;
                    }
                };
            }
            for _ in 0..100 {
                if this.update(cx, |s, _| clean(&s.editor)).unwrap_or(false) {
                    break;
                }
                wait!(150);
            }
            let window = cx.update(|cx| cx.windows()[0]);
            guard!(
                this.update(cx, |s, _| clean(&s.editor)).unwrap_or(false),
                "invalid fixture"
            );
            // Request focus once when the test window is ready. Never steal
            // it back after a gesture has started, or commit a background drag.
            cx.update_window(window, |_, w, cx| {
                cx.activate(true);
                w.activate_window();
            })
            .unwrap();
            let mut foreground = false;
            for _ in 0..24 {
                wait!(100);
                foreground = cx
                    .update_window(window, |_, w, _| w.is_window_active())
                    .unwrap_or(false);
                if foreground {
                    break;
                }
            }
            guard!(foreground, "window inactive before input");
            cx.update_window(window, |_, w, cx| key("ctrl-1", true, w, cx))
                .unwrap();
            let mut lantern = None;
            for _ in 0..36 {
                wait!(75);
                lantern = this
                    .update(cx, |s, _| {
                        s.editor
                            .lab_targets
                            .borrow()
                            .get("sweep-lantern")
                            .filter(|bounds| bounds.size.height > px(0.))
                            .map(|bounds| bounds.center())
                    })
                    .unwrap_or(None);
                if lantern.is_some() {
                    break;
                }
            }
            guard!(lantern.is_some(), "lantern row has no painted bounds");
            let at = lantern.unwrap();
            cx.update_window(window, |_, w, cx| {
                click(f32::from(at.x), f32::from(at.y), w, cx)
            })
            .unwrap();
            for _ in 0..60 {
                wait!(75);
                if this
                    .update(cx, |s, _| {
                        clean(&s.editor)
                            && s.editor.state["selection"]["id"] == s.editor.rows[3]["id"]
                    })
                    .unwrap_or(false)
                {
                    break;
                }
            }
            let original = this
                .update(cx, |s, _| s.editor.state["selection"].clone())
                .unwrap();
            guard!(
                this.update(cx, |s, _| clean(&s.editor)
                    && original["id"] == s.editor.rows[3]["id"])
                    .unwrap_or(false),
                "wrong lantern"
            );
            let duration = std::env::var("MAGS_SWEEP_MS")
                .ok()
                .and_then(|v| v.parse::<u64>().ok())
                .unwrap_or(8400)
                .clamp(8400, 120000);
            let immediate = std::env::var_os("MAGS_SWEEP_IMMEDIATE").is_some();
            if immediate {
                println!("MAGS_SWEEP_IMMEDIATE");
            }
            let handles = std::env::var_os("MAGS_SWEEP_HANDLES").is_some();
            if handles {
                println!("MAGS_SWEEP_HANDLES");
            }
            let lighting = handles && std::env::var_os("MAGS_SWEEP_LIGHTING").is_some();
            if lighting {
                println!("MAGS_SWEEP_LIGHTING");
            }
            for phase in [
                "translate",
                "rotate",
                "scale",
                "orbit",
                "pan",
                "look",
                "fly",
                "docked",
            ] {
                if !handles && phase == "scale" {
                    continue;
                }
                let edit = matches!(phase, "translate" | "rotate" | "scale");
                let scaling = phase == "scale";
                let rotating = phase == "rotate";
                if !edit {
                    cx.update_window(window, |_, w, cx| {
                        click(if lighting { 458. } else { 402. }, 51., w, cx)
                    })
                    .unwrap();
                    wait!(350);
                }
                if (lighting && phase == "translate") || (!lighting && phase == "docked") {
                    for (x, y) in [(99., 52.), (68., 148.), (70., 285.)] {
                        cx.update_window(window, |_, w, cx| click(x, y, w, cx))
                            .unwrap();
                        wait!(350);
                    }
                    guard!(
                        this.update(cx, |s, _| s.tab == Tab::Lighting)
                            .unwrap_or(false),
                        "lighting"
                    );
                }
                if lighting {
                    guard!(
                        this.update(cx, |s, _| s.tab == Tab::Lighting)
                            .unwrap_or(false),
                        "tool lost"
                    );
                }
                let bounds = this
                    .update(cx, |s, _| s.editor.camera_bounds.get())
                    .unwrap()
                    .unwrap();
                let mut dir = [1., 0.];
                let (x, y) = if edit && handles {
                    cx.update_window(window, |_, w, cx| {
                        if lighting {
                            click(267., 51., w, cx);
                        } else {
                            key("ctrl-1", true, w, cx);
                        }
                        key(
                            if rotating {
                                "e"
                            } else if scaling {
                                "r"
                            } else {
                                "w"
                            },
                            true,
                            w,
                            cx,
                        );
                    })
                    .unwrap();
                    let mut geometry = None;
                    for _ in 0..50 {
                        wait!(60);
                        geometry = this
                            .update(cx, |s, _| {
                                let e = &s.editor;
                                let frame = e.picture.as_ref()?;
                                let painted = e.align_paint.get()?;
                                let bounds = e.camera_bounds.get()?;
                                let g = e.gizmo(frame)?;
                                if painted.stream != frame.stream
                                    || painted.projection != g.revision()
                                    || now().saturating_sub(painted.captured) >= 250
                                {
                                    return None;
                                }
                                let geometry = g.test_handle(bounds, usize::from(rotating))?;
                                let ([x, y], _) = geometry;
                                let at = point(px(x), px(y));
                                let field = if rotating {
                                    "rotation"
                                } else if scaling {
                                    "scale"
                                } else {
                                    "position"
                                };
                                (shell::pick_point(bounds, at).is_some()
                                    && g.hit(bounds, at).is_some_and(|hit| hit.field == field))
                                .then_some(geometry)
                            })
                            .unwrap_or(None);
                        if geometry.is_some() {
                            break;
                        }
                    }
                    guard!(geometry.is_some(), "no projected handle");
                    let (start, unit) = geometry.unwrap();
                    dir = unit;
                    (start[0], start[1])
                } else {
                    match phase {
                        "translate" => (995., 178.),
                        "rotate" => (1045., 210.),
                        _ => (
                            f32::from(bounds.origin.x + bounds.size.width * 0.5),
                            f32::from(bounds.origin.y + bounds.size.height * 0.5),
                        ),
                    }
                };
                let button = match phase {
                    "look" | "fly" => MouseButton::Right,
                    "pan" => MouseButton::Middle,
                    _ => MouseButton::Left,
                };
                let alt = matches!(phase, "orbit" | "docked");
                let clean_start = this
                    .update(cx, |s, _| {
                        clean(&s.editor) && s.editor.state["selection"]["id"] == original["id"]
                    })
                    .unwrap_or(false);
                guard!(clean_start, "dirty or stale before press");
                guard!(
                    cx.update_window(window, |_, w, _| w.is_window_active())
                        .unwrap_or(false),
                    "window inactive before press"
                );
                let press = now();
                cx.update_window(window, |_, w, cx| {
                    pointer(x, y, button, "hover", alt, w, cx);
                    pointer(x, y, button, "down", alt, w, cx);
                })
                .unwrap();
                if !immediate {
                    wait!(550);
                }
                let ok = this
                    .update(cx, |s, _| {
                        let e = &s.editor;
                        let valid = if edit {
                            e.drag.as_ref().is_some_and(|d| {
                                (immediate || d.token.is_some())
                                    && d.handle.is_some() == handles
                                    && d.field
                                        == if rotating {
                                            "rotation"
                                        } else if scaling {
                                            "scale"
                                        } else {
                                            "position"
                                        }
                                    && d.axis == usize::from(rotating)
                            })
                        } else {
                            e.camera_drag.is_some()
                        };
                        println!(
                            "MAGS_SWEEP_READY {phase} drag={:?} clean={} active={valid}",
                            e.drag.as_ref().map(|d| (d.field, d.axis)),
                            if immediate { clean_start } else { clean(e) }
                        );
                        valid
                            && (immediate || clean(e))
                            && e.state["selection"]["id"] == original["id"]
                    })
                    .unwrap_or(false);
                guard!(ok, phase);
                let begin = Instant::now();
                println!(
                    "MAGS_SWEEP_BEGIN {phase} {}",
                    if immediate { press } else { now() }
                );
                let mut held = None;
                let mut last = x;
                let mut last_y = y;
                while begin.elapsed() < Duration::from_millis(duration) {
                    wait!(8);
                    let t = begin.elapsed().as_secs_f32();
                    let swing = 1. - ((t * 1.5 + 1.).rem_euclid(4.) - 2.).abs();
                    let offset = swing
                        * if handles && edit {
                            if rotating { 36. } else { 42. }
                        } else if rotating {
                            88.
                        } else if edit {
                            58.
                        } else {
                            36.
                        };
                    last = x + offset * dir[0];
                    last_y = y + offset * dir[1];
                    let active = cx
                        .update_window(window, |_, w, cx| {
                            if !w.is_window_active() {
                                return false;
                            }
                            if phase == "fly" {
                                let k = if (t * 2.) as i32 % 2 == 0 { "w" } else { "s" };
                                if held != Some(k) {
                                    if let Some(old) = held {
                                        key(old, false, w, cx);
                                    }
                                    key(k, true, w, cx);
                                    held = Some(k);
                                }
                            } else {
                                pointer(last, last_y, button, "move", alt, w, cx);
                            }
                            true
                        })
                        .unwrap_or(false);
                    guard!(active, "window lost focus during motion");
                }
                println!("MAGS_SWEEP_END {phase} {}", now());
                guard!(
                    cx.update_window(window, |_, w, _| w.is_window_active())
                        .unwrap_or(false),
                    "window inactive before release"
                );
                let proposed = this
                    .update(cx, |s, _| s.editor.drag.as_ref().map(|d| d.value))
                    .unwrap();
                cx.update_window(window, |_, w, cx| {
                    if let Some(k) = held {
                        key(k, false, w, cx);
                    }
                    if rotating || scaling {
                        key("escape", true, w, cx);
                    }
                    pointer(last, last_y, button, "up", alt, w, cx);
                })
                .unwrap();
                wait!(850);
                if phase == "translate" {
                    let changed = this
                        .update(cx, |s, _| {
                            let e = &s.editor;
                            let selected = &e.state["selection"];
                            e.connected
                                && !e.busy
                                && e.rows.len() == 47
                                && e.state["dirty"] == true
                                && selected["id"] == original["id"]
                                && selected["position"][0]
                                    .as_f64()
                                    .zip(original["position"][0].as_f64())
                                    .is_some_and(|(v, base)| {
                                        (v - base).abs() > 0.0001
                                            && proposed
                                                .is_some_and(|target| (v - target).abs() < 0.001)
                                            && (handles
                                                || (v - base - f64::from(last - x) * 0.02).abs()
                                                    < 0.001)
                                    })
                        })
                        .unwrap_or(false);
                    guard!(changed, "unconfirmed translation");
                    cx.update_window(window, |_, w, cx| key("ctrl-z", true, w, cx))
                        .unwrap();
                }
                // A successful Undo receipt can precede the first post-Undo
                // camera frame. Wait for the unchanged selection AND a fresh
                // image. Never repeat a command or move the timing interval.
                let check_start = now();
                let mut restored = false;
                for _ in 0..60 {
                    wait!(50);
                    guard!(
                        cx.update_window(window, |_, w, _| w.is_window_active())
                            .unwrap_or(false),
                        "window lost focus during restoration"
                    );
                    restored = this
                        .update(cx, |s, _| {
                            let e = &s.editor;
                            clean(e)
                                && e.drag.is_none()
                                && e.camera_drag.is_none()
                                && e.state["selection"] == original
                                && e.picture.as_ref().is_some_and(|p| p.capture >= check_start)
                        })
                        .unwrap_or(false);
                    if restored {
                        break;
                    }
                }
                println!(
                    "MAGS_SWEEP_SETTLED {phase} ms={}",
                    now().saturating_sub(check_start)
                );
                guard!(
                    restored,
                    "selection, dirty state or fresh frame unconfirmed"
                );
                println!("MAGS_SWEEP_RESTORED {phase}");
            }
            println!("MAGS_SWEEP_COMPLETE");
            cx.update(|cx| cx.quit());
        }));
    }
}

impl StudioApp {
    // Only navigation input. No picks, transform commands, saves or project switching.
    pub(super) fn check_flight(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.clone().filter(|r| {
            r.join(".mags-disposable").is_file() && r.join("Library/MagsFly/lease.json").is_file()
        }) else {
            return;
        };
        self._tasks.push(cx.spawn(async move |this, cx| {
            macro_rules! wait {
                ($n:expr) => {
                    cx.background_executor()
                        .timer(Duration::from_millis($n))
                        .await
                };
            }
            macro_rules! require {
                ($cond:expr, $why:expr) => {
                    if !$cond {
                        println!("MAGS_FLIGHT_ABORT {}", $why);
                        let _ = this.update(cx, |s, _| s.editor.cancel_camera());
                        cx.update(|app| app.quit());
                        return;
                    }
                };
            }
            for _ in 0..160 {
                if this
                    .update(cx, |app, _| clean(&app.editor))
                    .unwrap_or(false)
                {
                    break;
                }
                wait!(125);
            }
            let Some((window, prompt, tool, original, stream)) = this
                .update(cx, |s, _| {
                    let e = &s.editor;
                    (e.lab.as_ref() == Some(&root) && clean(e) && s.backend.studio().is_none())
                        .then_some((
                            e.windows.main?,
                            s.prompt.clone(),
                            e.tool,
                            e.state["selection"].clone(),
                            e.picture.as_ref()?.stream,
                        ))
                })
                .ok()
                .flatten()
            else {
                println!("MAGS_FLIGHT_ABORT no live marked Scene");
                cx.update(|app| app.quit());
                return;
            };
            cx.update_window(window, |_, w, cx| {
                cx.activate(true);
                w.activate_window();
            })
            .unwrap();
            wait!(650);
            let bounds = this
                .update(cx, |app, _| app.editor.camera_bounds.get())
                .ok()
                .flatten();
            require!(bounds.is_some(), "Scene not painted");
            let [left, top, width, height] = shell::image_rect(bounds.unwrap());
            let (x, y) = (left + width * 0.5, top + height * 0.5);
            let button = MouseButton::Right;
            let mut held = 0u8;
            let mut last = (x, y);
            let started = Instant::now();
            let mut samples = 0;
            let extended = std::env::var("MAGS_FLIGHT_DURATION").as_deref() == Ok("4");
            if extended {
                println!("MAGS_FLIGHT_DURATION 4");
            }
            for (stage, mask, ms) in [
                ("forward", 1u8, 1400u64),
                ("diagonal", 9, 1800),
                ("strafe", 8, 1250),
                ("back", 4, 1200),
                ("left", 2, 1200),
                ("opposed", 5, 1000),
                ("forward-again", 1, 1150),
                ("right-up", 1, 900),
                ("keys-up", 0, 600),
                ("escape", 1, 650),
                ("text", 1, 650),
            ] {
                let active = cx
                    .update_window(window, |_, w, cx| {
                        if !w.is_window_active() {
                            return false;
                        }
                        if matches!(stage, "forward" | "escape" | "text") {
                            pointer(x, y, button, "hover", false, w, cx);
                            pointer(x, y, button, "down", false, w, cx);
                        }
                        if extended && stage == "forward" {
                            // Move across the same small pier over a longer hold.
                            // Use the native speed control to reduce 4 m/s to 1 m/s.
                            w.dispatch_event(
                                PlatformInput::Scroll(gpui::ScrollEvent {
                                    position: point(px(x), px(y)),
                                    delta: gpui::ScrollDelta::Pixels(point(px(0.), px(-187.5))),
                                    ..Default::default()
                                }),
                                cx,
                            );
                        }
                        if stage == "right-up" {
                            pointer(last.0, last.1, button, "up", false, w, cx);
                        }
                        for (bit, k) in [(1, "w"), (2, "a"), (4, "s"), (8, "d")] {
                            if (held ^ mask) & bit != 0 {
                                key(k, mask & bit != 0, w, cx);
                            }
                        }
                        if stage == "escape" {
                            key("escape", true, w, cx);
                        }
                        if stage == "text" {
                            w.focus(&prompt.read(cx).focus_handle(), cx);
                        }
                        true
                    })
                    .unwrap_or(false);
                require!(active, "inactive before phase");
                held = mask;
                let moving = !matches!(stage, "right-up" | "keys-up" | "escape" | "text");
                let ms = if moving && extended { ms * 4 } else { ms };
                let start = Instant::now();
                println!("MAGS_FLIGHT_BEGIN {stage} {} {mask}", now());
                while start.elapsed().as_millis() < ms as u128 {
                    wait!(15);
                    if moving {
                        let t = started.elapsed().as_secs_f32();
                        last = (
                            x + width * 0.066 * (t * 2.25).sin(),
                            y - height * 0.040 * (t * 1.8).sin(),
                        );
                        require!(
                            cx.update_window(window, |_, w, cx| {
                                if !w.is_window_active() {
                                    return false;
                                }
                                pointer(last.0, last.1, button, "move", false, w, cx);
                                true
                            })
                            .unwrap_or(false),
                            "lost foreground"
                        );
                    }
                    samples += 1;
                    if samples % 5 == 0 {
                        let ok = this
                            .update(cx, |s, _| {
                                let e = &s.editor;
                                let axes = e.fly_axes();
                                let Some(p) = e.picture.as_ref() else {
                                    return false;
                                };
                                println!(
                                    "MAGS_FLIGHT_FRAME {stage} {} {} {} {} {}",
                                    now(),
                                    p.seq,
                                    p.capture,
                                    p.camera_ack.unwrap_or(0),
                                    axes.unwrap_or(0)
                                );
                                e.tool == tool
                                    && !e.capture
                                    && e.lab.as_ref() == Some(&root)
                                    && e.state["selection"] == original
                                    && e.state["dirty"] == false
                                    && e.state["playing"] == false
                                    && p.stream == stream
                                    && axes == moving.then_some(mask)
                            })
                            .unwrap_or(false);
                        require!(ok, "changed input owner, navigation or scene");
                    }
                }
                println!("MAGS_FLIGHT_END {stage} {}", now());
                if matches!(stage, "escape" | "text") {
                    cx.update_window(window, |_, w, cx| {
                        pointer(x, y, button, "up", false, w, cx);
                        key("w", false, w, cx);
                    })
                    .unwrap();
                    held = 0;
                }
            }
            println!("MAGS_FLIGHT_DONE");
            cx.update(|app| app.quit());
        }));
    }
}
