//! Input only in a marked, offline project with a private preferences folder.
use super::*;
use gpui::{
    AppContext, EntityInputHandler, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PlatformInput,
};

impl StudioApp {
    pub(in crate::app::editor) fn check_layout_library(&mut self, cx: &mut Context<Self>) {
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
        self._tasks.push(cx.spawn(replay));
    }
}

async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) {
    let steps: &[&str] = match std::env::var("MAGS_LAYOUT_PHASE").as_deref() {
        Ok("save") => &[
            "ctrl-1",
            "ctrl-k",
            "layouts",
            "enter",
            "new",
            "enter",
            "ctrl-k",
            "layouts",
            "enter",
            "duplicate",
            "enter",
            "escape",
            "ctrl-k",
            "layouts",
            "enter",
            "layout-playtest",
            "ctrl-k",
            "layouts",
            "enter",
            "second",
            "save-layout",
            "finish",
        ],
        Ok("restore") => &[
            "ctrl-k",
            "layouts",
            "enter",
            "rename-first",
            "ctrl-a",
            "renamed",
            "enter",
            "ctrl-k",
            "layouts",
            "enter",
            "down",
            "up",
            "enter",
            "ctrl-k",
            "layouts",
            "enter",
            "undo-layout",
            "ctrl-k",
            "layouts",
            "enter",
            "reset-layout",
            "finish",
        ],
        Ok("remove") => &[
            "ctrl-k",
            "layouts",
            "enter",
            "remove-layout",
            "enter",
            "cancel-removal",
            "ctrl-k",
            "layouts",
            "enter",
            "down",
            "remove-layout",
            "confirm-removal",
            "ctrl-k",
            "layouts",
            "enter",
            "escape",
            "finish",
        ],
        _ => return,
    };
    for (i, &step) in steps.iter().enumerate() {
        cx.background_executor()
            .timer(Duration::from_millis(if i == 0 { 1400 } else { 330 }))
            .await;
        let Ok(Some((handle, hit, input))) = this.update(cx, |app, cx| {
            let e = &app.editor;
            if app.backend.studio().is_some() || e.connected {
                return None;
            }
            let form = e.library.form.as_ref();
            let input = form
                .map(|f| f.input.clone())
                .unwrap_or_else(|| app.palette_input.clone());
            let state = json!({"step":step,"panel":form.is_some(),"mode":format!("{:?}",e.mode),
                "error":form.and_then(|f|f.error.as_deref()),"palette":app.palette_open,
                "selected":form.map(|f|f.selected),"renaming":form.and_then(|f|f.rename),
                "name":input.read(cx).text, "previous":e.library.previous.is_some(),
                "remove":form.and_then(|f|f.remove),
                "n":form.and_then(|f|f.shelf.as_ref()).map(|s|s.rows.len())});
            println!("MAGS_LAYOUT {state}");
            let hit = e.lab_targets.borrow_mut().remove(step);
            Some((e.windows.main?, hit, input))
        }) else {
            break;
        };
        if step == "finish" {
            break;
        }
        if matches!(
            step,
            "remove-layout"
                | "cancel-removal"
                | "confirm-removal"
                | "layout-playtest"
                | "save-layout"
                | "rename-first"
                | "undo-layout"
                | "reset-layout"
        ) && hit.is_none()
        {
            break;
        }
        let _ = cx.update_window(handle, |_, w, cx| {
            let text = match step {
                "layouts" => Some("Manage layouts"),
                "new" => Some("Lighting"),
                "duplicate" => Some("LIGHTING"),
                "second" => Some("Movement"),
                "renamed" => Some("Daylight"),
                _ => None,
            };
            if let Some(s) = text {
                if input.read(cx).focus_handle().is_focused(w) {
                    input.update(cx, |v, cx| v.replace_text_in_range(None, s, w, cx));
                }
            } else if let Some(bounds) = hit {
                let position = bounds.center();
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
            } else {
                w.dispatch_keystroke(Keystroke::parse(step).unwrap(), cx);
            }
        });
    }
    cx.update(|app| app.quit());
}
