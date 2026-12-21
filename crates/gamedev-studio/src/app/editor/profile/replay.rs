//! Synthetic GPUI events stay inside one disposable window. Saving is enabled
//! only with the sandboxed preferences directory of an offline project.
use crate::app::{
    editor::shortcuts::{self, Command},
    StudioApp,
};
use gpui::{AppContext, Context, EntityInputHandler, Keystroke};
use std::time::Duration;
mod find;
mod ownership;
use shortcuts::EditorAction;

/// Verify the entries the platform actually accepted, including remapped
/// labels. Dispatch callers can extract the menu's own boxed GPUI action.
fn menu_actions(cx: &gpui::App) -> Option<Vec<(Command, String, Box<dyn gpui::Action>)>> {
    let mut output = Vec::new();
    for item in cx.get_menus()?.into_iter().flat_map(|m| m.items) {
        if let gpui::OwnedMenuItem::Action {
            name,
            action,
            disabled: false,
            ..
        } = item
        {
            if let Some(target) = action.as_any().downcast_ref::<EditorAction>() {
                output.push((target.0, name, action));
            }
        }
    }
    Some(output)
}

fn menu_report(cx: &gpui::App) -> Option<serde_json::Value> {
    let entries = menu_actions(cx)?;
    let equal = entries.len() == shortcuts::REGISTRY.len()
        && shortcuts::REGISTRY.iter().all(|(cmd, _, _)| {
            entries
                .iter()
                .filter(|(id, name, _)| id == cmd && name == &shortcuts::label(*cmd))
                .count()
                == 1
        });
    let name = entries
        .iter()
        .find(|(c, _, _)| *c == Command::Tool(1))
        .map(|e| e.1.as_str());
    Some(serde_json::json!({"count":entries.len(),"exact":equal,"move":name}))
}
impl StudioApp {
    pub(in crate::app::editor) fn check_shortcut_profile(&mut self, cx: &mut Context<Self>) {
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
        if super::replay_ownership() {
            self._tasks.push(cx.spawn(ownership::replay));
            return;
        }
        if std::env::var("MAGS_KEY_PHASE").as_deref() == Ok("find") {
            self._tasks.push(cx.spawn(find::replay));
            return;
        }
        self._tasks.push(cx.spawn(replay));
    }
}

async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) {
    let save = if cfg!(target_os = "macos") {
        "cmd-s"
    } else {
        "ctrl-s"
    };
    let steps: &[&str] = match std::env::var("MAGS_KEY_PHASE").as_deref() {
        Ok("edit") => &[
            "ctrl-1",
            "ctrl-k",
            "type",
            "enter",
            "tab",
            "enter",
            "down",
            "enter",
            "ctrl-z",
            "enter",
            "e",
            "enter",
            "ctrl-s",
            "w",
            "e",
            "ctrl-k",
            "type",
            "enter",
            "down",
            "enter",
            "i",
            "escape",
            "ctrl-k",
            "type-move",
            "escape",
            "finish",
        ],
        Ok("reopen") => &[
            "ctrl-1", "e", "w", "ctrl-k", "type", "enter", "down", "enter", "i", save, "e", "i",
            "ctrl-k", "type", "enter", "ctrl-r", "enter", "ctrl-s", "w", "e", "finish",
        ],
        Ok("defaults") => &["ctrl-1", "w", "e", "t", "u", "finish"],
        _ => return,
    };
    for (i, &step) in steps.iter().enumerate() {
        cx.background_executor()
            .timer(Duration::from_millis(if i == 0 { 1600 } else { 320 }))
            .await;
        let Ok(Some((handle,input)))=this.update(cx,|s,cx|{
            let e=&s.editor;
            if s.backend.studio().is_some() || e.connected {return None;}
            let state=serde_json::json!({"step":step,"i":i,"palette":s.palette_open,"panel":e.keyboard.as_ref().map(|p|p.probe()),
                "tool":e.tool,"move":shortcuts::key(Command::Tool(1)),"rotate":shortcuts::key(Command::Tool(2)),
                "label":shortcuts::label(Command::Tool(1)), "menu":menu_report(cx),
                "palette_move":s.palette_open.then(||s.palette_matches(cx).iter().find(|hit|hit.item.label=="Move").map(|hit|hit.item.keys.clone()))});
            println!("MAGS_SHORTCUT {state}");
            Some((e.windows.main?,s.palette_input.clone()))
        })else{break;};
        if step == "finish" {
            break;
        }
        let _ = cx.update_window(handle, |_, w, cx| {
            if matches!(step, "type" | "type-move") {
                let query = if step == "type" {
                    "keyboard shortcuts"
                } else {
                    "move"
                };
                if input.read(cx).focus_handle().is_focused(w) {
                    input.update(cx, |v, cx| v.replace_text_in_range(None, query, w, cx));
                }
            } else {
                w.dispatch_keystroke(Keystroke::parse(step).unwrap(), cx);
            }
        });
    }
    cx.update(|app| app.quit());
}
