//! Optional native replay. Restrict all persisted preferences to the fresh
//! offline lab, including when a process is restarted between clicks.
use super::*;
pub(super) mod access;
pub(super) mod sound;
pub(super) mod catalog;
mod shader;
use gpui::{
    AppContext, EntityInputHandler, Keystroke, MouseDownEvent, MouseMoveEvent, MouseUpEvent,
    PlatformInput,
};
impl StudioApp {
    pub(super) fn check_tool_favorites(&mut self, cx: &mut Context<Self>) {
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
    if catalog::enabled() {
        if let Err(reason) = catalog::run(&this, cx).await {
            eprintln!("MAGS_CATALOG_ABORT {reason}");
        }
        cx.update(|app| app.quit());
        return;
    }
    if access::enabled() {
        if let Err(reason) = access::run(&this, cx).await {
            eprintln!("MAGS_ACCESS_ABORT {reason}");
        }
        cx.update(|app| app.quit());
        return;
    }
    if sound::enabled() {
        if let Err(reason) = sound::run(&this, cx).await {
            eprintln!("MAGS_SOUND_ABORT {reason}");
        }
        cx.update(|app| app.quit());
        return;
    }
    cx.background_executor()
        .timer(Duration::from_millis(950))
        .await;
    let rig = std::env::var("MAGS_PIN_PHASE").as_deref() == Ok("rig");
    let combat = std::env::var("MAGS_PIN_PHASE").as_deref() == Ok("combat");
    let form = std::env::var("MAGS_PIN_PHASE").as_deref() == Ok("form");
    let project_file = std::env::var("MAGS_PIN_PHASE").as_deref() == Ok("project-file");
    let _ = this.update(cx, |app, cx| {
        if !app.editor.connected
            && app.editor.cached.is_none()
            && app.editor.cache_request.is_none()
            && app.backend.studio().is_none()
        {
            app.editor_command(Command::Still, cx);
            if form {
                app.prompt.update(cx, |draft, cx| {
                    draft.text = "Check the ability name".into();
                    cx.notify();
                });
            }
        }
        if project_file && app.editor.lab.as_ref().is_some_and(|root| {
            root.join("Assets/Lantern.shader").is_file() && !root.join(".git").exists()
        }) {
            app.editor.inspect_asset(PathBuf::from("Assets/Lantern.shader"), cx);
            app.editor_command(Command::Locate(Tab::Materials, "shader_check"), cx);
        }
    });
    let steps: &[&str] = match std::env::var("MAGS_PIN_PHASE").as_deref() {
        Ok("pin") => &[
            "ctrl-k", "type", "enter", "pin", "ctrl-1", "cmd-k", "enter", "finish",
        ],
        Ok("reopen") => &["Favorites", "pin", "ctrl-1", "ctrl-k", "escape", "finish"],
        Ok("recent") => &["Recent", "finish"],
        Ok("rig") => &[
            "ctrl-k","type","enter","rig-example","rig-aim","rig-half","rig-reverse",
            "rig-platform","rig-tall","rig-square","rig-wide","finish",
        ],
        Ok("combat") => &[
            "ctrl-k","type","enter","combat-example","combat-level","combat-target",
            "combat-ability","combat-all","combat-reset","finish",
        ],
        Ok("project-file") => &["form-open", "project-file", "ctrl-z", "ctrl-shift-z", "finish"],
        Ok("form") => &[
            "ctrl-k",
            "type",
            "enter",
            "form-open",
            "fill",
            "form-view",
            "form-add",
            "ctrl-z",
            "ctrl-shift-z",
            "finish",
        ],
        _ => return,
    };
    for (i, &step) in steps.iter().enumerate() {
        cx.background_executor()
            .timer(Duration::from_millis(if i == 0 { 1900 } else { 740 }))
            .await;
        let Ok(Some((handle,hit,input)))=this.update(cx,|s,cx|{
                    let e=&s.editor;
                    if s.backend.studio().is_some() || e.connected {return None}
                    let first=s.palette_open.then(||s.palette_matches(cx).first().map(|item|item.item.label.clone())).flatten();
                    let state=json!({"step":step,"tab":format!("{:?}",s.tab),"detail":e.tool_detail.map(|p|p.1),
                        "pinned":e.tool_list.favorites,"recent":e.tool_list.recent,"palette":s.palette_open,"first":first,
                        "still":e.cached.is_some()});
                    println!("MAGS_FAVORITE {state}");
                    let hit=e.lab_targets.borrow_mut().remove(step);
                    if project_file {
                        let input=e.tool_form.as_ref().and_then(|f|f.lab_input());
                        println!("MAGS_PROJECT_FILE {}", json!({"step":step,"scene":e.cached.is_some(),
                            "detail":e.tool_detail.map(|detail|detail.1),"click":hit.is_some(),
                            "field":input.map(|input|input.read(cx).text.clone()),
                            "draft_empty":s.prompt.read(cx).text.is_empty(),
                            "selected":e.project.selected().and_then(|path|path.to_str())}));
                    }
                    if form {
                        let draft=&s.prompt.read(cx).text;
                        let pushed=concat!("Check the ability name\nMAGS tool · ability_build ",r#"{"name":"LanternDash"}"#);
                        let trace=json!({"step":step, "composer":e.dock.context == tool_dock::ContextTab::Agent, "form":e.tool_form.as_ref().map(|form|form.tray(cx)), "click":hit.is_some(),
                            "draft":if draft==pushed {"inserted"}else if draft=="Check the ability name" {"initial"}else{"unexpected"}});
                        println!("MAGS_FORM {trace}");
                    }
                    if rig {
                        let trace=json!({"step":step,"report":e.tool_form.as_ref().and_then(|f| f.rig_receipt(cx)),
                            "click":hit.is_some(),"empty":s.prompt.read(cx).text.is_empty()});
                        println!("MAGS_RIG {trace}");
                    }
                    if combat {
                        let trace=json!({"step":step,"report":e.tool_form.as_ref().and_then(|f| f.comparison_state(cx)),
                            "click":hit.is_some(),"empty":s.prompt.read(cx).text.is_empty()});
                        println!("MAGS_COMBAT {trace}");
                    }
                    let input=if step=="fill"{e.tool_form.as_ref()?.lab_input()?}else{s.palette_input.clone()};
                    Some((e.windows.main?,hit,input))
                })else{break};
        if form && matches!(step, "ctrl-z" | "ctrl-shift-z" | "finish") {
            let prompt = this.update(cx, |s, _| s.prompt.clone()).unwrap();
            let shown = cx.update_window(handle, |_, w, cx| {
                prompt.read(cx).focus_handle().is_focused(w)
            });
            if !matches!(shown, Ok(true)) {
                eprintln!("MAGS_CHECK_FAILED Missing draft focus");
                break;
            }
        }
        if step == "finish" {
            break;
        }
        if matches!(step,"form-add"|"combat-all"|"rig-square") {
            cx.background_executor()
                .timer(Duration::from_millis(2400))
                .await;
        }
        if (step.starts_with("combat-") || step.starts_with("rig-") || step == "project-file")
            && hit.is_none() {break;}
        if matches!(
            step,
            "pin" | "Favorites" | "Recent" | "form-open" | "form-view" | "form-add"
        ) && hit.is_none()
        {
            break;
        }
        let _ = cx.update_window(handle, |_, w, cx| {
            if (rig || project_file) && (!w.is_window_active() || cx.active_window() != Some(handle)) {
                eprintln!("MAGS_CHECK_FAILED Inactive tool window");
                return;
            }
            if matches!(step, "type" | "fill") {
                if input.read(cx).focus_handle().is_focused(w) {
                    input.update(cx, |v, cx| {
                        v.replace_text_in_range(
                            None,
                            if step == "fill" {
                                "LanternDash"
                            } else if rig {
                                "camera_rig"
                            } else if combat {
                                "ability_design"
                            } else if form {
                                "ability_build"
                            } else {
                                "material_generate"
                            },
                            w,
                            cx,
                        )
                    });
                }
            } else if let Some(b) = hit {
                let position = b.center();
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
