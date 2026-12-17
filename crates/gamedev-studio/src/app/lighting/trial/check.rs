//! Native GPUI dispatch in a marked preview-only project. No OS input.
use super::*;
use gpui::{AppContext, EntityInputHandler, Keystroke, PlatformInput};

impl StudioApp {
    pub(in crate::app) fn check_light_trial(&mut self, cx: &mut Context<Self>) {
        if self.backend.studio().is_none()
            && crate::app::editor::lab().is_some_and(|root| !root.join("ProjectSettings").exists())
            && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        {
            if std::env::var_os("MAGS_PRESET_REPLAY").is_some() {
                self.check_lighting_comparison(cx);
                return;
            }
            self._tasks.push(cx.spawn(replay));
        }
    }
}

async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) {
    cx.background_executor()
        .timer(Duration::from_millis(950))
        .await;
    let _ = this.update(cx, |app, cx| {
        if matches!(app.lighting_lab_window(), Some((_, false))) && app.tab == Tab::Lighting {
            app.editor_command(crate::app::editor::shortcuts::Command::Still, cx);
        }
    });
    for (step, idx, pos) in [
        ("next", 1, 0.),
        ("press", 7, 0.2),
        ("drag", 7, 0.75),
        ("outside", 7, 1.3),
        ("stray", 7, 0.05),
        ("center", 6, 0.),
        ("unlock", 4, 0.),
        ("pin", 2, 0.),
        ("field", 5, 0.),
        ("invalid", 5, 0.),
        ("angle", 5, 0.),
        ("reset", 3, 0.),
        ("previous", 0, 0.),
        ("restore", 3, 0.),
        ("finish", 7, 0.),
    ] {
        // A replayed press does not hold an OS mouse button. Observe and
        // dispatch the moves and outside release in the same foreground turn.
        // Preserve the normal wait for preview rendering before the press.
        let held = matches!(step, "drag" | "outside");
        if !held {
            cx.background_executor()
                .timer(Duration::from_millis(if step == "next" {
                    1650
                } else if matches!(step, "press" | "pin") {
                    1400
                } else {
                    640
                }))
                .await;
        }
        let mut state = None;
        for _ in 0..80 {
            let Ok(s) = this.update(cx, |s, _| {
                if s.tab != Tab::Lighting || s.palette_open {
                    return None;
                }
                let (handle, scene) = s.lighting_lab_window()?;
                let ui = &s.lighting;
                let t = &ui.trial;
                if !t.ready(&ui.edit) || t.wipe.get().is_none() || !scene {
                    return None;
                }
                let pair = t.painted.as_ref()?;
                let bounds = if idx == 7 { t.wipe.get()? } else { t.buttons[idx].get()? };
                let input = t.angle.clone()?;
                let same = pair.a.as_bytes(0) == pair.b.as_bytes(0);
                let saved = ui.presets.get(ui.selected)?.1.is_some();
                println!("MAGS_LIGHT_TRIAL {}", json!({
                    "before": step, "a": pair.pair.a.name, "b": pair.pair.b.name,
                    "saved": saved, "pitch": ui.edit.sun.pitch, "same": same, "locked": t.locked,
                    "split": t.split, "dragging": t.dragging, "invalid": t.invalid,
                    "scene": scene, "busy": ui.busy.is_some(), "applied": ui.outcome.is_some()
                }));
                Some((handle, bounds, input))
            }) else { break; };
            if s.is_some() || held {
                state = s;
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(100))
                .await;
        }
        let Some((handle, b, input)) = state else {
            break;
        };
        if step == "finish" {
            break;
        }
        let _ = cx.update_window(handle, |_, w, cx| {
            if matches!(step, "invalid" | "angle") {
                if input.read(cx).focus_handle().is_focused(w) {
                    let text = if step == "invalid" { "110" } else { "31.5" };
                    let last = input.read(cx).text.encode_utf16().count();
                    input.update(cx, |field, cx| {
                        field.replace_text_in_range(Some(0..last), text, w, cx)
                    });
                    w.dispatch_keystroke(Keystroke::parse("enter").unwrap(), cx);
                }
                return;
            }
            let position = if idx == 7 {
                point(b.origin.x + b.size.width * pos, b.center().y)
            } else {
                b.center()
            };
            let button = MouseButton::Left;
            let moving = matches!(step, "drag" | "stray");
            if step != "outside" {
                w.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position,
                        pressed_button: moving.then_some(button),
                        modifiers: Default::default(),
                    }),
                    cx,
                );
            }
            if moving {
                return;
            }
            if step != "outside" {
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
            }
            if step != "press" {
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
        });
    }
    cx.update(|app| app.quit());
}
