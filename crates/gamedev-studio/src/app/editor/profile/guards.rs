//! Local GPUI events only. A coordinate grip without a bridge token can
//! exercise press/move/release cancellation, but can never write to Unity.
use crate::app::{
    editor::{
        gizmo::Grip,
        shortcuts::{Command, EditorAction},
        Drag,
    },
    palette::Cmd,
    StudioApp,
};
use gpui::{
    point, px, AppContext, Context, EntityInputHandler, KeyDownEvent, KeyUpEvent, Keystroke,
    Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PlatformInput,
};
use serde_json::json;
use std::time::Duration;

impl StudioApp {
    pub(in crate::app::editor) fn check_keyboard_guards(&mut self, cx: &mut Context<Self>) {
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
        self.prompt
            .update(cx, |p, _| p.lab_clipboard = Some(String::new()));
        self._tasks.push(cx.spawn(replay));
    }
}

async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) {
    let steps = &[
        "ctrl-1",
        "w",
        "e",
        "action-move",
        "e",
        "ctrl-k",
        "query-move",
        "enter",
        "tab",
        "insert",
        "ctrl-z",
        "ctrl-y",
        "ctrl-shift-z",
        "home",
        "delete",
        "ctrl-z",
        "cmd-a",
        "cmd-delete",
        "ctrl-z",
        "ctrl-n",
        "cmd-n",
        "ctrl-o",
        "cmd-o",
        "f2",
        "shift-f",
        "z",
        "x",
        "ctrl-shift-f",
        "cmd-shift-f",
        "v",
        "shift-v",
        "action-rotate",
        "shift-tab",
        "shift-click",
        "shift-tab",
        "ctrl-click",
        "shift-tab",
        "cmd-click",
        "ctrl-shift-drag",
        "shift-tab",
        "ctrl-k",
        "ctrl-n",
        "ctrl-o",
        "f2",
        "ctrl-shift-f",
        "action-rotate",
        "escape",
        "ctrl-1",
        "ctrl-n",
        "ctrl-o",
        "f2",
        "delete",
        "shift-f",
        "z",
        "x",
        "ctrl-shift-f",
        "grip-ctrl",
        "grip-cmd",
        "grip-v",
        "grip-shift-v",
        "grip-release",
        "grip-allow",
        "grip-mod-ctrl",
        "grip-mod-cmd",
        "finish",
    ];
    for (i, &step) in steps.iter().enumerate() {
        cx.background_executor()
            .timer(Duration::from_millis(if i == 0 { 1400 } else { 210 }))
            .await;
        let Ok(Some((handle,field,search,hit,mut state)))=this.update(cx,|s,cx|{
            let e=&s.editor;
            if s.backend.studio().is_some() || e.connected || e.modern || e.drag.is_some() || s.prompt.read(cx).lab_clipboard.is_none(){return None}
            if step=="enter" && !s.palette_matches(cx).first().is_some_and(|h|h.item.cmd==Cmd::Editor(Command::Tool(1))){return None}
            let sample=json!({"i":i,"step":step,"panel":format!("{:?}",e.panel),"tab":format!("{:?}",s.tab),
                "tool":e.tool,"busy":e.busy,"palette":s.palette_open,"text":s.prompt.read(cx).text,
                "vertex":e.vertex_held,"autopilot":s.backend.config().autopilot.enabled});
            let hit=e.lab_targets.borrow().get("guard-prompt")?.center();
            Some((e.windows.main?,s.prompt.clone(),s.palette_input.clone(),hit,sample))
        })else{break};
        if step.starts_with("grip-") {
            let injected = this.update(cx, |s, _| {
                let e = &mut s.editor;
                if e.connected || e.modern || e.drag.is_some() || e.camera_drag.is_some() {
                    return false;
                }
                e.drag = Some(Drag {
                    field: "position",
                    axis: 0,
                    origin: 200.,
                    handle: Some(Grip::guard_fixture()),
                    initial: 0.,
                    value: 0.,
                    token: None,
                    preview_since: None,
                    finish: None,
                });
                true
            });
            if !matches!(injected, Ok(true)) {
                break;
            }
        }
        let dispatched = cx.update_window(handle, |_, w, cx| {
            let focused = field.read(cx).focus_handle().is_focused(w);
            state["field"] = focused.into();
            state["query"] = search.read(cx).focus_handle().is_focused(w).into();
            println!("MAGS_GUARD {state}");
            match step {
                "finish" => return false,
                "action-move" | "action-rotate" => w.dispatch_action(
                    Box::new(EditorAction(Command::Tool(if step == "action-move" {
                        1
                    } else {
                        2
                    }))),
                    cx,
                ),
                "query-move" => {
                    if !search.read(cx).focus_handle().is_focused(w) {
                        return false;
                    }
                    search.update(cx, |p, cx| p.replace_text_in_range(None, "Move", w, cx));
                }
                "insert" => {
                    if !focused {
                        return false;
                    }
                    field.update(cx, |p, cx| p.replace_text_in_range(None, "A🌱B", w, cx));
                }
                "shift-click" | "ctrl-click" | "cmd-click" | "ctrl-shift-drag" => {
                    let modifiers = Modifiers {
                        shift: step.contains("shift"),
                        control: step.contains("ctrl"),
                        platform: step.starts_with("cmd"),
                        ..Default::default()
                    };
                    let button = MouseButton::Left;
                    println!("MAGS_FIELD_PRESS {step} {hit:?}");
                    w.dispatch_event(
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position: hit,
                            pressed_button: None,
                            modifiers,
                        }),
                        cx,
                    );
                    w.dispatch_event(
                        PlatformInput::MouseDown(MouseDownEvent {
                            position: hit,
                            button,
                            click_count: 1,
                            first_mouse: false,
                            modifiers,
                        }),
                        cx,
                    );
                    let position = if step.ends_with("drag") {
                        point(hit.x + px(12.), hit.y)
                    } else {
                        hit
                    };
                    w.dispatch_event(
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position,
                            pressed_button: Some(button),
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
                }
                key if key.starts_with("grip-") => {
                    let v = key.ends_with("-v");
                    let stroke = Keystroke::parse(if key == "grip-shift-v" {
                        "shift-v"
                    } else {
                        "v"
                    })
                    .unwrap();
                    if v {
                        w.dispatch_event(
                            PlatformInput::KeyDown(KeyDownEvent {
                                keystroke: stroke.clone(),
                                is_held: false,
                                prefer_character_input: false,
                            }),
                            cx,
                        );
                    }
                    let modifiers = Modifiers {
                        shift: matches!(key, "grip-ctrl" | "grip-cmd"),
                        control: matches!(key, "grip-ctrl" | "grip-allow"),
                        platform: key == "grip-cmd",
                        ..Default::default()
                    };
                    let button = MouseButton::Left;
                    let position = point(px(236.), px(200.));
                    w.dispatch_event(
                        PlatformInput::MouseMove(MouseMoveEvent {
                            position,
                            pressed_button: Some(button),
                            modifiers,
                        }),
                        cx,
                    );
                    if matches!(key, "grip-mod-ctrl" | "grip-mod-cmd") {
                        // No mouse sample contains the chord. The modifier
                        // listener alone must prevent free-move release.
                        let chord = Modifiers {
                            shift: true,
                            control: key == "grip-mod-ctrl",
                            platform: key == "grip-mod-cmd",
                            ..Default::default()
                        };
                        for modifiers in [chord, Modifiers::default()] {
                            w.dispatch_event(
                                PlatformInput::ModifiersChanged(gpui::ModifiersChangedEvent {
                                    modifiers,
                                    ..Default::default()
                                }),
                                cx,
                            );
                        }
                    }
                    let modifiers = if key == "grip-release" {
                        Modifiers {
                            control: true,
                            shift: true,
                            ..Default::default()
                        }
                    } else {
                        Modifiers::default()
                    };
                    w.dispatch_event(
                        PlatformInput::MouseUp(MouseUpEvent {
                            position,
                            button,
                            click_count: 1,
                            modifiers,
                        }),
                        cx,
                    );
                    if v {
                        w.dispatch_event(
                            PlatformInput::KeyUp(KeyUpEvent { keystroke: stroke }),
                            cx,
                        );
                    }
                }
                _ => {
                    w.dispatch_keystroke(Keystroke::parse(step).unwrap(), cx);
                }
            }
            true
        });
        if step.starts_with("grip-") {
            let _=this.update(cx,|s,_|{
                let e=&mut s.editor;
                if let Some(d)=e.drag.take(){
                    println!("MAGS_GRIP {}",json!({"step":step,"pending":d.finish,"value":d.value,"token":d.token.is_some(),
                        "vertex":e.vertex_held,"surfaceWarning":e.message.starts_with("Surface snap"),"vertexWarning":e.message.starts_with("Vertex snap")}));
                }
            });
        }
        if !matches!(dispatched, Ok(true)) {
            break;
        }
    }
    cx.update(|app| app.quit());
}
