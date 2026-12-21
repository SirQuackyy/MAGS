//! Exercise actual GPUI key routing in a marked offline, no-backend lab.
//! The input owns an in-memory clipboard for this run. Never access the
//! user's pasteboard, live Unity project, Codex account or scheduler.
use crate::app::{palette::Cmd, StudioApp};
use gpui::{AppContext, Context, EntityInputHandler, KeyDownEvent, Keystroke, PlatformInput};
use std::time::Duration;

impl StudioApp {
    pub(in crate::app::editor) fn check_keyboard_acceptance(&mut self, cx: &mut Context<Self>) {
        let Some(lab) = self.editor.lab.as_ref() else {
            return;
        };
        if self.backend.studio().is_some()
            || !lab.join(".mags-disposable").is_file()
            || lab.join("ProjectSettings").exists()
            || std::env::var("MAGS_DISABLE_STREAM").as_deref() != Ok("1")
            || studio_core::config::studio_config_dir()
                != Some(lab.join("Library/Preferences/gamedev-studio"))
        {
            return;
        }
        self.prompt
            .update(cx, |v, _| v.lab_clipboard = Some("seed".into()));
        self._tasks.push(cx.spawn(replay));
    }
}

async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) {
    let steps = &[
        "ctrl-1",
        "tab",
        "shift-tab",
        "tab",
        "insert",
        "ctrl-a",
        "ctrl-shift-c",
        "ctrl-c",
        "end",
        "ctrl-v",
        "cmd-a",
        "cmd-x",
        "ctrl-z",
        "ctrl-shift-z",
        "cmd-v",
        "ctrl-a",
        "ctrl-x",
        "ctrl-v",
        "cmd-a",
        "cmd-c",
        "priority-x",
        "compose",
        "tab",
        "ctrl-z",
        "ime-enter",
        "ctrl-shift-enter",
        "commit",
        "cmd-z",
        "cmd-shift-z",
        "ctrl-z",
        "replace",
        "ctrl-shift-z",
        "shift-enter",
        "ctrl-shift-s",
        "ctrl-p",
        "ctrl-k",
        "shift-tab",
        "ctrl-shift-s",
        "cmd-shift-s",
        "held-save",
        "ctrl-k",
        "tab",
        "ctrl-shift-enter",
        "escape",
        "tab",
        "alt-enter",
        "held-enter",
        "enter",
        "ctrl-shift-enter",
        "cmd-shift-enter",
        "shift-tab",
        "ctrl-shift-a",
        "cmd-shift-a",
        "ctrl-k",
        "find-save",
        "escape",
        "ctrl-k",
        "find-auto",
        "escape",
        "finish",
    ];
    for (i, &step) in steps.iter().enumerate() {
        cx.background_executor()
            .timer(Duration::from_millis(if i == 0 { 1400 } else { 250 }))
            .await;
        let sample = this.update(cx, |s, cx| {
            if s.backend.studio().is_some()
                || s.editor.connected
                || s.prompt.read(cx).lab_clipboard.is_none()
            {
                return None;
            }
            let matches = if s.palette_open {
                s.palette_matches(cx)
            } else {
                Vec::new()
            };
            let shortcut = |cmd| {
                matches
                    .iter()
                    .find(|h| h.item.cmd == cmd)
                    .map(|h| h.item.keys.clone())
            };
            let state = serde_json::json!({"i":i,"step":step,"tab":format!("{:?}",s.tab),
                    "tool":s.editor.tool,"palette":s.palette_open,"busy":s.editor.busy,
                    "autopilot":s.backend.config().autopilot.enabled,
                    "gitKey":shortcut(Cmd::SavePoint),"autoKey":shortcut(Cmd::Autopilot)});
            Some((
                s.editor.windows.main?,
                s.prompt.clone(),
                s.focus.clone(),
                s.palette_input.clone(),
                state,
            ))
        });
        let Ok(Some((handle, prompt, focus, search, mut state))) = sample else {
            break;
        };
        let result = cx.update_window(handle, |_, w, cx| {
            let field = prompt.read(cx).focus_handle().is_focused(w);
            let root = focus.is_focused(w);
            prompt.update(cx, |p, cx| {
                let marked = p.marked_text_range(w, cx);
                let selection = p.selected_text_range(false, w, cx).map(|s| s.range);
                state["field"] = field.into();
                state["root"] = root.into();
                state["text"] = serde_json::json!(p.text);
                state["clipboard"] = serde_json::json!(p.lab_clipboard);
                state["marked"] = serde_json::json!(marked);
                state["selection"] = serde_json::json!(selection);
                println!("MAGS_EDIT_INPUT {state}");
            });
            if step == "finish" {
                return false;
            }
            if matches!(
                step,
                "ctrl-c"
                    | "ctrl-x"
                    | "ctrl-v"
                    | "cmd-c"
                    | "cmd-x"
                    | "cmd-v"
                    | "ctrl-shift-c"
                    | "priority-x"
            ) && !field
            {
                return false;
            }
            match step {
                "find-save" | "find-auto" => {
                    if !search.read(cx).focus_handle().is_focused(w) {
                        return false;
                    }
                    let query = if step == "find-save" {
                        "save point"
                    } else {
                        "autopilot"
                    };
                    search.update(cx, |p, cx| p.replace_text_in_range(None, query, w, cx));
                }
                "insert" | "replace" | "compose" | "commit" => {
                    if !field {
                        return false;
                    }
                    prompt.update(cx, |p, cx| match step {
                        "compose" => {
                            p.replace_and_mark_text_in_range(None, "su", Some(2..2), w, cx);
                            p.replace_and_mark_text_in_range(None, "水", Some(1..1), w, cx);
                        }
                        "commit" => p.replace_text_in_range(None, "水🌱", w, cx),
                        "replace" => p.replace_text_in_range(None, "B", w, cx),
                        _ => p.replace_text_in_range(None, "A🌱水", w, cx),
                    });
                }
                "held-save" | "held-enter" | "priority-x" | "ime-enter" => {
                    let key = match step {
                        "held-save" => "ctrl-shift-s",
                        "held-enter" | "ime-enter" => "enter",
                        _ => "ctrl-x",
                    };
                    w.dispatch_event(
                        PlatformInput::KeyDown(KeyDownEvent {
                            keystroke: Keystroke::parse(key).unwrap(),
                            is_held: step.starts_with("held-"),
                            prefer_character_input: step == "priority-x",
                        }),
                        cx,
                    );
                }
                _ => {
                    let key = if !cfg!(target_os = "macos") {
                        match step {
                            "cmd-x" => "ctrl-x",
                            "cmd-v" => "ctrl-v",
                            "cmd-a" => "ctrl-a",
                            "cmd-c" => "ctrl-c",
                            "cmd-z" => "ctrl-z",
                            "cmd-shift-z" => "ctrl-shift-z",
                            "cmd-shift-s" => "ctrl-shift-s",
                            "cmd-shift-enter" => "ctrl-shift-enter",
                            "cmd-shift-a" => "ctrl-shift-a",
                            _ => step,
                        }
                    } else {
                        step
                    };
                    w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                }
            }
            true
        });
        if !matches!(result, Ok(true)) {
            break;
        }
    }
    cx.update(|app| app.quit());
}
