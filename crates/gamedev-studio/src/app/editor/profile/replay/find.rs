//! Native editor input only. Never read or modify the OS clipboard.
use super::*;
use gpui::{MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput};
use serde_json::json;

pub(super) async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) {
    let steps = [
        "ctrl-1",
        "ctrl-k",
        "open",
        "enter",
        "cmd-f",
        "query-save",
        "down",
        "up",
        "cmd-a",
        "query-none",
        "enter",
        "down",
        "backspace",
        "ctrl-a",
        "query-move",
        "enter",
        "e",
        "enter",
        "escape",
        "keys-draft",
        "down",
        "up",
        "keys-clear",
        "keys-find",
        "query-owner",
        "ctrl-3",
        "enter",
        "ctrl-3",
        "escape",
        "cmd-1",
        "cmd-2",
        "keys-fixed",
        "keys-clear",
        "ctrl-f",
        "composition",
        "ime-enter",
        "compose-done",
        "enter",
        "escape",
        "keys-find",
        "query-symbol",
        "enter",
        "escape",
        "escape",
        "w",
        "menu-rotate",
        "menu-move",
        "menu-keys",
        "escape",
        "finish",
    ];
    for (i, step) in steps.into_iter().enumerate() {
        cx.background_executor()
            .timer(Duration::from_millis(if i == 0 { 1450 } else { 265 }))
            .await;
        let Ok(Some((handle,palette,field,position,mut state)))=this.update(cx,|s,_|{
            let e=&s.editor;
            if s.backend.studio().is_some() || e.connected {return None}
            let p=e.keyboard.as_ref();
            let field=p.and_then(|p|p.search_field());
            let position=if step.starts_with("keys-"){Some(p?.target(step)?)}else{None};
            let state=json!({"step":step,"i":i,"tool":e.tool,"busy":e.busy,"palette":s.palette_open,
                "panel":p.map(|p|p.probe()),"move":shortcuts::key(Command::Tool(1))});
            Some((e.windows.main?,s.palette_input.clone(),field,position,state))
        })else{break};
        let sent = cx.update_window(handle, |_, w, cx| {
            let focused = field
                .as_ref()
                .is_some_and(|f| f.read(cx).focus_handle().is_focused(w));
            let marked = field
                .as_ref()
                .is_some_and(|f| f.update(cx, |p, cx| p.marked_text_range(w, cx).is_some()));
            state["typing"] = focused.into();
            state["marked"] = marked.into();
            println!("MAGS_FIND_INPUT {state}");
            if step == "ime-enter" {
                // A composing IME sends a key event before committing its
                // own text. Avoid dispatch_keystroke's synthetic newline.
                w.dispatch_event(
                    PlatformInput::KeyDown(gpui::KeyDownEvent {
                        keystroke: Keystroke::parse("enter").unwrap(),
                        is_held: false,
                        prefer_character_input: false,
                    }),
                    cx,
                );
            } else if step.starts_with("menu-") {
                let command = match step {
                    "menu-rotate" => Command::Tool(2),
                    "menu-move" => Command::Tool(1),
                    _ => Command::Keyboard,
                };
                let Some((_, name, action)) = menu_actions(cx)
                    .and_then(|items| items.into_iter().find(|(cmd, _, _)| *cmd == command))
                else {
                    return false;
                };
                if name != shortcuts::label(command) {
                    return false;
                }
                w.dispatch_action(action, cx);
            } else if let Some(position) = position {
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
            } else if step == "finish" {
                return false;
            } else if step == "open" {
                if !palette.read(cx).focus_handle().is_focused(w) {
                    return false;
                }
                palette.update(cx, |p, cx| {
                    p.replace_text_in_range(None, "keyboard shortcuts", w, cx)
                });
            } else if step.starts_with("query-") || step.starts_with("compos") {
                if !focused {
                    return false;
                }
                let query = match step {
                    "query-save" => "save scene",
                    "query-none" => "nonsense",
                    "query-move" => "move",
                    "query-owner" => "E",
                    "query-symbol" => "⌘⇧S",
                    "compose-done" => "undo",
                    _ => "水",
                };
                field.unwrap().update(cx, |p, cx| {
                    if step == "composition" {
                        p.replace_and_mark_text_in_range(None, query, Some(1..1), w, cx);
                    } else {
                        p.replace_text_in_range(None, query, w, cx);
                    }
                });
            } else {
                let key = if !cfg!(target_os = "macos") {
                    match step {
                        "cmd-f" => "ctrl-f",
                        "cmd-a" => "ctrl-a",
                        "cmd-1" => "ctrl-1",
                        "cmd-2" => "ctrl-2",
                        _ => step,
                    }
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
    cx.update(|app| app.quit());
}
