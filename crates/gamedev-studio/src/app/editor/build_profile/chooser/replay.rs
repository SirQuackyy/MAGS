//! Read-only preflight against the disposable protocol peer. The peer rejects
//! build, publish, Unity edits and every command outside its allowlist.
use super::*;
use crate::app::{editor::shortcuts::EditorAction, palette::Cmd};
use gpui::{AppContext, EntityInputHandler, Keystroke, PlatformInput};

impl StudioApp {
    pub(in crate::app::editor) fn check_build_picker(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.as_ref() else {
            return;
        };
        if self.backend.studio().is_some()
            || root.join("ProjectSettings").exists()
            || !root.join(".mags-disposable").is_file()
            || !root.join(".mags-profile-fixture").is_file()
            || std::env::var("MAGS_DISABLE_STREAM").as_deref() != Ok("1")
            || studio_core::config::studio_config_dir()
                != Some(root.join("Library/Preferences/gamedev-studio"))
        {
            return;
        }
        self._tasks.push(cx.spawn(replay));
    }
}

fn menu(action: Command, cx: &gpui::App) -> Option<Box<dyn gpui::Action>> {
    cx.get_menus()?
        .into_iter()
        .flat_map(|m| m.items)
        .find_map(|item| {
            let gpui::OwnedMenuItem::Action {
                name,
                action: owned,
                disabled: false,
                ..
            } = item
            else {
                return None;
            };
            (owned.as_any().downcast_ref::<EditorAction>()?.0 == action
                && name == shortcuts::label(action))
            .then_some(owned)
        })
}

async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) {
    let steps = [
        "ctrl-1",
        "ctrl-shift-b",
        "target-android",
        "enter",
        "enter",
        "down",
        "right",
        "right",
        "ctrl-b",
        "enter",
        "up",
        "down",
        "down",
        "cmd-b",
        "escape",
        "cmd-shift-b",
        "target-macos",
        "left",
        "right",
        "ctrl-k",
        "cmd-b",
        "palette-preview",
        "enter",
        "menu-chooser",
        "menu-preview",
        "prompt",
        "cmd-b",
        "ctrl-shift-b",
        "pane",
        "held-enter",
        "ctrl-k",
        "palette-use",
        "enter",
        "finish",
    ];
    for (i, step) in steps.into_iter().enumerate() {
        let start = Instant::now();
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(150))
                .await;
            if start.elapsed() > Duration::from_secs(12) {
                println!("MAGS_PICKER_TIMEOUT {step}");
                cx.update(|cx| cx.quit());
                return;
            }
            let ready = this
                .update(cx, |s, _| {
                    let e = &s.editor;
                    e.connected
                        && e.modern
                        && !e.busy
                        && !e.profile_pending()
                        && !e.rows.is_empty()
                        && e.state["activeScene"] == "Assets/North Pier.unity"
                })
                .unwrap_or(false);
            if ready && start.elapsed() >= Duration::from_millis(400) {
                break;
            }
        }
        let Ok(Some((handle, field, prompt, pane, hit))) = this.update(cx, |s, cx| {
            let e = &s.editor;
            if s.backend.studio().is_some()
                || e.drag.is_some()
                || e.state["dirty"] != false
                || e.capture
            {
                return None;
            }
            e.trace_profile(step, s.tab);
            let hit = if let Some(name) = step.strip_prefix("target-") {
                Some(e.lab_targets.borrow().get(name)?.center())
            } else {
                None
            };
            if s.palette_open && step == "enter" {
                let expected = if steps[i - 1] == "palette-use" {
                    Command::UseBuildTarget
                } else {
                    Command::BuildPreview
                };
                let matches = s.palette_matches(cx);
                if matches.first()?.item.cmd != Cmd::Editor(expected)
                    || matches.iter().any(|h| h.item.cmd == Cmd::Build)
                {
                    return None;
                }
            }
            Some((
                e.windows.main?,
                s.palette_input.clone(),
                s.prompt.clone(),
                s.focus.clone(),
                hit,
            ))
        }) else {
            break;
        };
        let sent = cx.update_window(handle, |_, w, cx| {
            println!(
                "MAGS_PICKER_FOCUS {}",
                json!({"i":i,"step":step,"pane":pane.is_focused(w),
                "palette":field.read(cx).focus_handle().is_focused(w),
                "prompt":prompt.read(cx).focus_handle().is_focused(w)})
            );
            let button = MouseButton::Left;
            if let Some(position) = hit {
                w.dispatch_event(
                    PlatformInput::MouseMove(gpui::MouseMoveEvent {
                        position,
                        pressed_button: None,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseDown(gpui::MouseDownEvent {
                        position,
                        button,
                        click_count: 1,
                        first_mouse: false,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseUp(gpui::MouseUpEvent {
                        position,
                        button,
                        click_count: 1,
                        modifiers: Default::default(),
                    }),
                    cx,
                );
            } else if step.starts_with("menu-") {
                let command = if step == "menu-chooser" {
                    Command::BuildProfiles
                } else {
                    Command::BuildPreview
                };
                let Some(action) = menu(command, cx) else {
                    return false;
                };
                w.dispatch_action(action, cx);
            } else if step.starts_with("palette-") {
                if !field.read(cx).focus_handle().is_focused(w) {
                    return false;
                }
                let text = if step == "palette-use" {
                    "Use previewed build target"
                } else {
                    "Review Build and Run settings"
                };
                field.update(cx, |p, cx| p.replace_text_in_range(None, text, w, cx));
            } else if step == "prompt" {
                w.focus(&prompt.read(cx).focus_handle(), cx);
            } else if step == "pane" {
                w.focus(&pane, cx);
            } else if step == "held-enter" {
                w.dispatch_event(
                    PlatformInput::KeyDown(KeyDownEvent {
                        keystroke: Keystroke::parse("enter").unwrap(),
                        is_held: true,
                        prefer_character_input: false,
                    }),
                    cx,
                );
            } else if step != "finish" {
                w.dispatch_keystroke(Keystroke::parse(step).unwrap(), cx);
            }
            true
        });
        if !matches!(sent, Ok(true)) {
            break;
        }
    }
    cx.update(|cx| cx.quit());
}
