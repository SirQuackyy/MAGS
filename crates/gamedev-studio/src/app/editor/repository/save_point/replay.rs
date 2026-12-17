//! Window-local GPUI events in an explicitly marked, offline repository.
//! The fixture driver, outside the application, edits a file between reviews.
use super::*;
use crate::app::palette::Cmd;
use gpui::{
    AppContext, EntityInputHandler, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PlatformInput,
};

pub(super) fn legacy_requested() -> bool {
    std::env::var("MAGS_SAVE_LEGACY_READONLY").as_deref() == Ok("1")
}

pub(super) fn legacy_lab(lab: &std::path::Path) -> bool {
    legacy_requested()
        && allowed_lab(lab)
        && lab
            .join(".git/mags-save-legacy-only")
            .symlink_metadata()
            .is_ok_and(|m| m.is_file() && m.len() == 0)
        && std::env::var_os("HOME").is_some_and(|home| PathBuf::from(home).join("Lab") == lab)
}

impl StudioApp {
    pub(in crate::app::editor) fn check_save_point(&mut self, cx: &mut Context<Self>) {
        let Some(lab) = self.editor.lab.as_ref() else {
            return;
        };
        if self.backend.studio().is_some()
            || !allowed_lab(lab)
            || (legacy_requested() && !legacy_lab(lab))
            || studio_core::config::studio_config_dir()
                != Some(lab.join("Library/Preferences/gamedev-studio"))
        {
            return;
        }
        self._tasks.push(cx.spawn(replay));
    }
}

async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) {
    let legacy = legacy_requested();
    let same_size = std::env::var("MAGS_SAVE_SAME_SIZE").as_deref() == Ok("1");
    let revised = if same_size {
        "+revised"
    } else {
        "+revised content"
    };
    let steps: &[&str] = if legacy {
        &[
            "switch-shell",
            "legacy-save",
            "external-edit",
            "refresh-save",
            "finish",
        ]
    } else {
        &[
            "ctrl-k",
            "query",
            "enter",
            "down",
            "up",
            "escape",
            "review-save",
            "external-edit",
            "confirm-save",
            "refresh-save",
            "confirm-save",
            "escape",
            "finish",
        ]
    };
    for (i, step) in steps.iter().copied().enumerate() {
        cx.background_executor()
            .timer(Duration::from_millis(if i == 0 { 1400 } else { 370 }))
            .await;
        let mut sample = None;
        for _ in 0..120 {
            let Ok(event)=this.update(cx,|s,cx|{
                let e=&s.editor;
                let lab=e.lab.as_ref()?;
                if s.backend.studio().is_some() || e.connected || !allowed_lab(lab){return None}
                if legacy && (!legacy_lab(lab) || (i>0 && (!e.legacy || e.link.is_some())) || (i==0 && !s.editor_visible())) {return None}
                let b=&e.repo_browser;
                let mut json=json!({"i":i,"step":step,"tab":format!("{:?}",s.tab),"palette":s.palette_open,"legacy":e.legacy,
                    "autopilot":s.backend.config().autopilot.enabled});
                let label=match &b.save {
                    Save::Idle=>"idle",
                    Save::Working(..)=>return None,
                    Save::ApprovalChanged | Save::SavedForPlan(..)=>return None,
                    Save::Review(plan,index)=>{
                        let f=&plan.files()[*index];
                        json["branch"]=plan.branch().into();
                        json["parent"]=plan.head().into();
                        json["tree"]=plan.tree().into();
                        json["file"]=f.path.clone().into();
                        json["sha256"]=json!(f.sha256);
                        json["bytes"]=json!(f.bytes);
                        json["writable"]=b.save_scope.as_ref()?.writable().into();
                        json["count"]=plan.files().len().into();
                        json["staged"]=plan.files().iter().filter(|c|c.staged).count().into();
                        json["original"]=f.patch.iter().any(|v|v=="+preview").into();
                        json["edited"]=f.patch.iter().any(|v|v==revised).into();
                        json["binary"]=f.patch.iter().any(|v|v.contains("Binary files")).into();
                        "preview"
                    }
                    Save::Failed(err)=>{json["error"]=format!("{err:?}").into();"failed"}
                    Save::Committed(sha)=>{json["receipt"]=sha.clone().into();"saved"}
                };
                json["state"]=label.into();
                if !legacy && i>=3 && (s.tab!=Tab::Workspace || e.repo.as_ref().is_none_or(|r|r.details.is_none())){return None}
                if step=="enter" && (!s.palette_open || !s.palette_matches(cx).first().is_some_and(|hit|hit.item.cmd==Cmd::SavePoint && hit.item.keys.is_empty())) {return None}
                if legacy && i>=2 && (s.tab!=Tab::Workspace || label!="preview" || !e.lab_targets.borrow().contains_key("refresh-save")
                    || e.lab_targets.borrow().contains_key("confirm-save") || b.save_scope.as_ref()?.writable()) {return None}
                if ((legacy && i==3) || (!legacy && i==8)) && !lab.join(".git/mags-save-stale").is_file(){return None}
                let position=if matches!(step,"confirm-save"|"refresh-save"|"review-save"){
                    Some(e.lab_targets.borrow().get(step)?.center())
                }else{None};
                if step!="external-edit" || !legacy {e.lab_targets.borrow_mut().clear();}
                Some((e.windows.main?,s.palette_input.clone(),position,json,s.focus.clone()))
            })else{break};
            if event.is_some() {
                sample = event;
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(70))
                .await;
        }
        let Some((handle, search, position, state, focus)) = sample else {
            break;
        };
        println!("MAGS_SAVE {state}");
        if step == "finish" {
            break;
        }
        if step == "external-edit" {
            continue;
        }
        let dispatched = cx.update_window(handle, |_, w, cx| {
            if !w.is_window_active() || cx.active_window() != Some(handle) {
                return false;
            }
            if step == "switch-shell" {
                w.focus(&focus, cx);
                w.dispatch_action(
                    Box::new(crate::app::editor::shortcuts::EditorAction(Command::Legacy)),
                    cx,
                );
            } else if step == "legacy-save" {
                w.focus(&focus, cx);
                w.dispatch_action(Box::new(crate::app::palette::SavePoint), cx);
            } else if let Some(position) = position {
                let size = w.viewport_size();
                let (x, y) = (f32::from(position.x), f32::from(position.y));
                let (width, height) = (f32::from(size.width), f32::from(size.height));
                println!("MAGS_SAVE_POINT {step} {x} {y} {width} {height}");
                if !(0.0..width).contains(&x) || !(0.0..height).contains(&y) {
                    return false;
                }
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
            } else if step == "query" {
                if !search.read(cx).focus_handle().is_focused(w) {
                    return false;
                }
                search.update(cx, |input, cx| {
                    input.replace_text_in_range(None, "save point", w, cx)
                });
            } else {
                w.dispatch_keystroke(Keystroke::parse(step).unwrap(), cx);
            }
            true
        });
        if !matches!(dispatched, Ok(true)) {
            break;
        }
    }
    cx.update(|app| app.quit());
}
