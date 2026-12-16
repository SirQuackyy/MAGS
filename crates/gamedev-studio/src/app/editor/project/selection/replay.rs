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
    let steps = [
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
    ];
    for (i, step) in steps.into_iter().enumerate() {
        cx.background_executor()
            .timer(Duration::from_millis(if i == 0 { 1600 } else { 340 }))
            .await;
        let Ok(Some((handle, field, position, state))) = this.update(cx, |s,cx| {
            let e = &s.editor;
            if s.backend.studio().is_some() || e.connected || e.modern || e.busy || e.drag.is_some() {
                return None;
            }
            let b = &e.project;
            let selected: Vec<_> = e.files.iter().enumerate().filter_map(|(i,path)| {
                (b.selected() == Some(path.as_path()) || b.group.as_ref().is_some_and(|g|g.contains(path))).then_some(i)
            }).collect();
            let state = json!({"i":i,"step":step,"tab":format!("{:?}",s.tab),"panel":format!("{:?}",e.panel),
                "count":e.lower_matches().len(),"selected":selected,
                "primary":e.files.iter().position(|p|Some(p.as_path())==b.selected()),
                "preview":b.peek.as_ref().map(|p|p.sample(cx).0),
                "group":b.multiple(),"move":e.project_move_available(),"form":b.form.is_some(),
                "rename":e.can_rename_asset(),"busy":e.busy,"dirty":e.state["dirty"]==true});
            let position = if let Some((_, target))=step.split_once(':') {
                let path=e.files.get(target.parse::<usize>().ok()?)?;
                Some(e.asset_replay_point(path.to_str()?)?)
            } else {None};
            Some((e.windows.main?,e.search.field.clone(),position,state))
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
            } else if matches!(step, "match" | "other") {
                let Some(field) = field.filter(|f| f.read(cx).focus_handle().is_focused(w)) else {
                    return false;
                };
                field.update(cx, |p, cx| {
                    p.replace_text_in_range(Some(0..p.text.encode_utf16().count()), step, w, cx)
                });
            } else if step == "rename-action" {
                w.dispatch_action(Box::new(EditorAction(Command::Rename)), cx);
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
