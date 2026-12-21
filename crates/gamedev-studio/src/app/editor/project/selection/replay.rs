//! Native GPUI input in a marked, offline fixture only. Read the measured
//! asset grid after each layout change instead of assuming fixed tile sizes.
use super::*;
use crate::app::editor::shortcuts::{Command, EditorAction};
use gpui::{
    AppContext, EntityInputHandler, Keystroke, Modifiers, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, PlatformInput,
};

impl StudioApp {
    pub(in crate::app::editor) fn check_project_selection(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.as_ref() else {
            return;
        };
        if self.backend.studio().is_some()
            || root.join("ProjectSettings").exists()
            || !root.join(".mags-disposable").is_file()
            || std::env::var("MAGS_DISABLE_STREAM").as_deref() != Ok("1")
            || studio_core::config::studio_config_dir()
                != Some(root.join("Library/Preferences/gamedev-studio"))
        {
            return;
        }
        self._tasks.push(cx.spawn(replay));
    }
}

async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) {
    let keyboard = std::env::var("MAGS_PROJECT_SELECTION_KEYS").as_deref() == Ok("1");
    let steps: &[&str] = if keyboard {
        &[
            "ctrl-5",
            "held-all",
            "right",
            "repeat-right",
            "up",
            "down",
            "right",
            "ctrl-a",
            "f2",
            "left",
            "right",
            "cmd-a",
            "escape",
            "ctrl-1",
            "ctrl-a",
            "select-action",
            "ctrl-5",
            "ctrl-k",
            "ctrl-a",
            "select-action",
            "find-select",
            "enter",
            "escape",
            "select-action",
            "escape",
            "ctrl-f",
            "match",
            "cmd-a",
            "replace-other",
            "click:1",
            "ctrl-a",
            "escape",
            "escape",
            "ctrl-f",
            "missing",
            "ctrl-a",
            "escape",
            "finish",
        ]
    } else {
        &[
            "ctrl-5",
            "click:0",
            "shift:2",
            "shift:1",
            "cmd:2",
            "ctrl:1",
            "cmd:2",
            "ctrl:0",
            "shift:2",
            "shift:0",
            "ctrl-shift:1",
            "f2",
            "rename-action",
            "enter",
            "escape",
            "right",
            "cmd:0",
            "click:0",
            "ctrl:2",
            "escape",
            "ctrl-f",
            "match",
            "click:0",
            "shift:4",
            "ctrl-f",
            "other",
            "escape",
            "finish",
        ]
    };
    for (i, &step) in steps.iter().enumerate() {
        cx.background_executor()
            .timer(Duration::from_millis(if i == 0 { 1600 } else { 340 }))
            .await;
        let Ok(Some((handle, field, palette, position, state))) = this.update(cx, |s,cx| {
            let e = &s.editor;
            if s.backend.studio().is_some() || e.connected || e.modern || e.busy || e.drag.is_some() {
                return None;
            }
            let b = &e.project;
            let selected: Vec<_> = e.files.iter().enumerate().filter_map(|(i,path)| {
                (b.selected() == Some(path.as_path()) || b.group.as_ref().is_some_and(|g|g.contains(path))).then_some(i)
            }).collect();
            let state = json!({"i":i,"step":step,"tab":format!("{:?}",s.tab),"panel":format!("{:?}",e.panel),
                "count":e.lower_matches().len(),"selected":selected,"palette":s.palette_open,
                "page":b.page,"filter":e.search.field.as_ref().map(|f|f.read(cx).text.clone()),
                "primary":e.files.iter().position(|p|Some(p.as_path())==b.selected()),
                "preview":b.peek.as_ref().map(|p|p.sample(cx).0),
                "group":b.multiple(),"move":e.project_move_available(),"form":b.form.is_some(),
                "rename":e.can_rename_asset(),"busy":e.busy,"dirty":e.state["dirty"]==true});
            let position = if let Some((_, target))=step.split_once(':') {
                let path=e.files.get(target.parse::<usize>().ok()?)?;
                Some(e.asset_replay_point(path.to_str()?)?)
            } else {None};
            Some((e.windows.main?,e.search.field.clone(),s.palette_input.clone(),position,state))
        }) else {break};
        let sent = cx.update_window(handle, |_, w, cx| {
            println!("MAGS_PROJECT_SELECTION {state}");
            if let Some(position) = position {
                let modifiers = Modifiers {
                    control: step.starts_with("ctrl"),
                    platform: step.starts_with("cmd"),
                    shift: step.contains("shift"),
                    ..Default::default()
                };
                let button = MouseButton::Left;
                w.dispatch_event(
                    PlatformInput::MouseMove(MouseMoveEvent {
                        position,
                        pressed_button: None,
                        modifiers,
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseDown(MouseDownEvent {
                        position,
                        button,
                        click_count: 1,
                        first_mouse: false,
                        modifiers,
                    }),
                    cx,
                );
                w.dispatch_event(
                    PlatformInput::MouseUp(MouseUpEvent {
                        position,
                        button,
                        click_count: 1,
                        modifiers,
                    }),
                    cx,
                );
            } else if matches!(step, "match" | "other" | "replace-other" | "missing") {
                let Some(field) = field.filter(|f| f.read(cx).focus_handle().is_focused(w)) else {
                    return false;
                };
                field.update(cx, |p, cx| {
                    if step == "replace-other" {
                        // Only successful text Select All can replace the previous query.
                        p.replace_text_in_range(None, "other", w, cx);
                    } else {
                        p.replace_text_in_range(
                            Some(0..p.text.encode_utf16().count()),
                            step,
                            w,
                            cx,
                        );
                    }
                });
            } else if step == "find-select" {
                if !palette.read(cx).focus_handle().is_focused(w) {
                    return false;
                }
                palette.update(cx, |p, cx| {
                    p.replace_text_in_range(None, "Select all filtered Project assets", w, cx);
                });
            } else if matches!(step, "repeat-right" | "held-all") {
                let (key, count) = if step == "repeat-right" {
                    ("right", 79)
                } else {
                    ("ctrl-a", 1)
                };
                for _ in 0..count {
                    w.dispatch_event(
                        PlatformInput::KeyDown(gpui::KeyDownEvent {
                            keystroke: Keystroke::parse(key).unwrap(),
                            is_held: true,
                            prefer_character_input: false,
                        }),
                        cx,
                    );
                }
            } else if step == "select-action" {
                w.dispatch_action(Box::new(EditorAction(Command::SelectAllAssets)), cx);
            } else if step == "rename-action" {
                w.dispatch_action(Box::new(EditorAction(Command::Rename)), cx);
            } else if step != "finish" {
                let key = if step == "cmd-a" && !cfg!(target_os = "macos") {
                    "ctrl-a"
                } else {
                    step
                };
                w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
            }
            true
        });
        if !matches!(sent, Ok(true)) {
            break;
        }
    }
    cx.update(|cx| cx.quit());
}
