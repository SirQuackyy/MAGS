//! Drive the actual ruler in a marked, disconnected GPUI window.
use super::*;
use gpui::{AppContext, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};
impl StudioApp {
    pub(super) fn check_story_scrub(&mut self, cx: &mut Context<Self>) {
        self._tasks.push(cx.spawn(async move |this, cx| {
            for (step, at) in [
                ("space", 0.),
                ("press", 0.8),
                ("blend", 2.2),
                ("cut", 2.4),
                ("missing", 8.),
                ("release-out", 10.),
                ("stray", 1.),
                ("left", 0.),
                ("rewind", 0.),
                ("release", 0.),
                ("right", 0.),
                ("palette", 0.),
                ("escape", 0.),
                ("finish", 0.),
            ] {
                cx.background_executor()
                    .timer(Duration::from_millis(if step == "space" {
                        1900
                    } else {
                        790
                    }))
                    .await;
                let Ok(Some((handle, b))) = this.update(cx, |app, _| {
                    let lab = app.editor.lab.as_ref()?;
                    if app.backend.studio().is_some()
                        || app.editor.connected
                        || app.tab != Tab::Cutscenes
                        || std::env::var("MAGS_DISABLE_STREAM").as_deref() != Ok("1")
                        || !lab.join(".mags-disposable").is_file()
                        || lab.join("ProjectSettings").exists()
                    {
                        return None;
                    }
                    let (bounds, dragging, blend) = app.storyboard_ruler();
                    let (frame, shot, playing, board) = app.storyboard_position();
                    println!(
                        "MAGS_SCRUB {}",
                        json!({"before":step,"frame":frame,"shot":shot,
                        "playing":playing,"board":board,"dragging":dragging,"blend":blend,
                        "palette":app.palette_open,"scene":app.editor.cached.is_some()})
                    );
                    Some((app.editor.windows.main?, bounds?))
                }) else {
                    break;
                };
                if step == "finish" {
                    break;
                }
                let _ = cx.update_window(handle, |_, w, cx| {
                    if matches!(step, "space" | "left" | "right" | "palette" | "escape") {
                        let key = if step == "palette" { "ctrl-k" } else { step };
                        w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                        return;
                    }
                    let position = point(b.origin.x + b.size.width * (at / 9.4f32), b.center().y);
                    let button = MouseButton::Left;
                    let move_to = |pressed_button| {
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position,
                            pressed_button,
                            modifiers: Default::default(),
                        })
                    };
                    match step {
                        "press" | "rewind" => {
                            w.dispatch_event(move_to(None), cx);
                            w.dispatch_event(
                                PlatformInput::MouseDown(MouseDownEvent {
                                    button,
                                    position,
                                    click_count: 1,
                                    first_mouse: false,
                                    modifiers: Default::default(),
                                }),
                                cx,
                            );
                        }
                        "release" | "release-out" => {
                            w.dispatch_event(
                                PlatformInput::MouseUp(MouseUpEvent {
                                    button,
                                    position,
                                    click_count: 1,
                                    modifiers: Default::default(),
                                }),
                                cx,
                            );
                        }
                        _ => {
                            w.dispatch_event(move_to(Some(button)), cx);
                        }
                    }
                });
            }
            cx.update(|app| app.quit());
        }));
    }
}
