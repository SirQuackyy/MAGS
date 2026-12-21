//! Drive the actual ruler in a marked, disconnected GPUI window.
use super::*;
use gpui::{AppContext, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};
impl StudioApp {
    pub(in crate::app) fn trim_lab_window(&self) -> Option<(gpui::AnyWindowHandle, bool)> {
        self.story_lab_window(".mags-trim-test")
    }
    pub(in crate::app) fn story_lab_window(
        &self,
        marker: &str,
    ) -> Option<(gpui::AnyWindowHandle, bool)> {
        let lab = self.editor.lab.as_ref()?;
        if self.backend.studio().is_some()
            || self.editor.connected
            || self.tab != Tab::Cutscenes
            || !lab.join(".mags-disposable").is_file()
            || !lab.join(marker).is_file()
            || lab.join("ProjectSettings").exists()
            || std::env::var("MAGS_DISABLE_STREAM").as_deref() != Ok("1")
        {
            return None;
        }
        Some((self.editor.windows.main?, self.editor.cached.is_some()))
    }
    pub(super) fn check_story_scrub(&mut self, cx: &mut Context<Self>) {
        if std::env::var("MAGS_STORY_MIX").as_deref() == Ok("1") {
            if self
                .editor
                .lab
                .as_ref()
                .is_some_and(|p| p.join(".mags-mix-test").is_file())
                && self.backend.studio().is_none()
            {
                self.check_story_mix(cx);
            }
            return;
        }
        if std::env::var("MAGS_STORY_TRIM").as_deref() == Ok("1") {
            if self
                .editor
                .lab
                .as_ref()
                .is_some_and(|l| l.join(".mags-trim-test").is_file())
                && self.backend.studio().is_none()
            {
                self.check_story_trim(cx);
            }
            return;
        }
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
                ("audio", 2.530),
                ("release-audio", 2.530),
                ("down", 0.),
                ("down-animation", 0.),
                ("down-trigger", 0.),
                ("up-from-trigger", 0.),
                ("up", 0.),
                ("up-audio", 0.),
                ("up-dialogue", 0.),
                ("right-cue", 0.),
                ("left-cue", 0.),
                ("missing-cue", 5.412),
                ("release-missing", 5.412),
                ("palette", 0.),
                ("palette-row", 0.),
                ("escape", 0.),
                ("return-dialogue", 0.),
                ("return-trigger", 0.),
                ("go-to-shot", 0.),
                ("finish", 0.),
            ] {
                // Window-dispatched presses do not hold the physical mouse.
                // Keep each drag in one foreground turn so an unrelated OS
                // hover cannot report "no button" between its pointer events.
                // Still observe the real transport before every move and up.
                if !matches!(
                    step,
                    "blend" | "cut" | "missing" | "release-out" | "release"
                        | "release-audio" | "release-missing"
                ) {
                    cx.background_executor()
                        .timer(Duration::from_millis(match step {
                            "space" => 1900,
                            "up-from-trigger" | "go-to-shot" | "finish" => 2600,
                            _ => 790,
                        }))
                        .await;
                }
                let Ok(Some((handle, b, voice))) = this.update(cx, |app, _| {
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
                    let (lane, seconds, waveforms, voice) = app.storyboard_event();
                    println!(
                        "MAGS_SCRUB {}",
                        json!({"before":step,"frame":frame,"shot":shot,
                        "playing":playing,"board":board,"dragging":dragging,"blend":blend,
                        "trigger":app.storyboard_trigger(),
                        "lane":lane,"seconds":seconds,"waveforms":waveforms,"palette":app.palette_open,"scene":app.editor.cached.is_some()})
                    );
                    let target = if step == "go-to-shot" {
                        app.storyboard_trigger_jump()?
                    } else {
                        bounds?
                    };
                    Some((app.editor.windows.main?, target, voice?))
                }) else {
                    break;
                };
                if step == "finish" {
                    break;
                }
                let _ = cx.update_window(handle, |_, w, cx| {
                    let key = match step {
                        "palette" => Some("ctrl-k"),
                        "space" | "left" | "right" | "down" | "up" | "escape" => Some(step),
                        "palette-row" | "down-animation" | "down-trigger" => Some("down"),
                        "up-audio" | "up-dialogue" | "up-from-trigger"
                        | "return-dialogue" | "return-trigger" => Some("up"),
                        "right-cue" => Some("right"),
                        "left-cue" => Some("left"),
                        _ => None,
                    };
                    if let Some(key) = key {
                        w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                        return;
                    }
                    let y = if matches!(step, "audio" | "release-audio" | "missing-cue" | "release-missing") {
                        voice
                    } else {
                        b.center().y
                    };
                    let position = if step == "go-to-shot" {
                        b.center()
                    } else {
                        point(b.origin.x + b.size.width * (at / 9.4f32), y)
                    };
                    let button = MouseButton::Left;
                    let move_to = |pressed_button| {
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position,
                            pressed_button,
                            modifiers: Default::default(),
                        })
                    };
                    match step {
                        "press" | "rewind" | "audio" | "missing-cue" | "go-to-shot" => {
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
                            if step == "go-to-shot" {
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
                        }
                        "release" | "release-out" | "release-audio" | "release-missing" => {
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
