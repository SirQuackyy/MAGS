//! Drive the editor window only while attached to the synthetic Save As peer.
use super::*;

impl StudioApp {
    pub(super) fn check_save_as(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.clone() else {
            return;
        };
        let camera = std::env::var("MAGS_SAVE_AS_CASE").as_deref() == Ok("camera");
        let stream_guard = if camera {
            root.join(".mags-chooser-camera").is_file()
                && std::env::var_os("MAGS_DISABLE_STREAM").is_none()
                && std::env::var("MAGS_TRACE_STREAM").as_deref() == Ok("1")
                && std::env::var("MAGS_PREVIEW_SIZE").as_deref() == Ok("960x540")
        } else {
            std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
        };
        if self.backend.studio().is_some()
            || !root.join(".mags-disposable").is_file()
            || !root.join(".mags-save-as-fixture").is_file()
            || root.join("ProjectSettings").exists()
            || !stream_guard
            || studio_core::config::studio_config_dir()
                != Some(root.join("Library/Preferences/gamedev-studio"))
        {
            return;
        }
        self._tasks.push(cx.spawn(async move |this, cx| {
            let case = std::env::var("MAGS_SAVE_AS_CASE").unwrap_or_default();
            let untitled = case == "untitled";
            let ctrl = if untitled { "ctrl-s" } else { "ctrl-shift-s" };
            let steps = [
                "focus",
                "ctrl-1",
                ctrl,
                if untitled { "cmd-s" } else { "cmd-shift-s" },
                "busy",
                "ctrl-shift-s",
                "held",
                "prompt",
                "ctrl-shift-s",
                "cmd-shift-s",
                "finish",
            ];
            let camera_steps = ["focus", "ctrl-1", ctrl, "busy", "resumed", "finish"];
            let steps = if camera { &camera_steps[..] } else { &steps[..] };
            for (i, &step) in steps.iter().enumerate() {
                let start = Instant::now();
                let ready = loop {
                    cx.background_executor()
                        .timer(Duration::from_millis(100))
                        .await;
                    if start.elapsed() > Duration::from_secs(20) {
                        println!("MAGS_INPUT_TIMEOUT {i}");
                        break None;
                    }
                    if case == "identity" && i == 3 {
                        let lost = this.update(cx, |app, _| {
                            let e = &app.editor;
                            if !e.connected && !e.busy {
                                println!("MAGS_SAVE_LOST {}", json!({
                                    "connected": e.connected, "busy": e.busy,
                                    "cancelled": e.message.contains("Save cancelled"),
                                    "changed": e.message.contains("Unity session changed"),
                                    "revision": e.state["revision"], "dirty": e.state["dirty"],
                                }));
                                return true;
                            }
                            false
                        }).unwrap_or(true);
                        if lost { break None; }
                        continue;
                    }
                    let ready = this
                        .update(cx, |app, _| {
                            let e = &app.editor;
                            if app.backend.studio().is_some()
                                || e.lab.as_ref() != Some(&root)
                                || e.link.as_ref()?.root != root
                                || e.version != "Save As fixture"
                                || e.state["epoch"] != "save-as-fixture"
                                || e.state["playing"] != false
                                || !e.connected
                                || !e.modern
                                || e.busy != (step == "busy")
                                || e.drag.is_some()
                                || e.capture
                                || !root.join(".mags-save-as-fixture").is_file()
                                || root.join("ProjectSettings").exists()
                            {
                                return None;
                            }
                            let mut state = json!({"i":i,"step":step,"panel":format!("{:?}",e.panel),"busy":e.busy,
                            "revision":e.state["revision"],"dirty":e.state["dirty"],
                            "scene":e.state["activeScene"],"id":e.state["selection"]["id"],
                            "cancelled":e.message.contains("Save cancelled"),
                            "stale":e.message.contains("Save As unconfirmed")});
                            if camera {
                                let frame = e.picture.as_ref()?;
                                let enabled = e.navigable(frame.stream);
                                if !root.join(".mags-chooser-camera").is_file()
                                    || frame.seq < 2
                                    || (step != "busy" && !enabled)
                                {
                                    return None;
                                }
                                state["camera"] = json!({"stream":frame.stream, "sequence":frame.seq,
                                    "capture":frame.capture, "navigable":enabled,
                                    "held":e.preview_gate.is_saving()});
                            }
                            Some((
                                e.windows.main?,
                                app.focus.clone(),
                                app.prompt.clone(),
                                state,
                            ))
                        })
                        .ok()
                        .flatten();
                    if ready.is_some() {
                        break ready;
                    }
                };
                let Some((handle, focus, prompt, mut state)) = ready else {
                    break;
                };
                let result = cx.update_window(handle, |_, w, cx| {
                    let field = prompt.read(cx).focus_handle();
                    state["field"] = field.is_focused(w).into();
                    state["root"] = focus.is_focused(w).into();
                    println!("MAGS_SAVE_AS {state}");
                    if i > 0
                        && (if i >= 8 {
                            !field.is_focused(w)
                        } else {
                            !focus.is_focused(w)
                        })
                    {
                        println!("MAGS_INPUT_GUARD wrong focus at {i}");
                        return false;
                    }
                    match step {
                        "finish" => return false,
                        "resumed" => {},
                        "focus" => w.focus(&focus, cx),
                        "prompt" => w.focus(&field, cx),
                        "held" => {
                            w.dispatch_event(
                                PlatformInput::KeyDown(gpui::KeyDownEvent {
                                    keystroke: Keystroke::parse("ctrl-shift-s").unwrap(),
                                    is_held: true,
                                    prefer_character_input: false,
                                }),
                                cx,
                            );
                        }
                        key => {
                            let key = if key == "busy" { ctrl } else { key };
                            w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                        }
                    }
                    true
                });
                if !matches!(result, Ok(true)) {
                    break;
                }
                cx.background_executor()
                    .timer(Duration::from_millis(if step == "resumed" { 1250 } else { 250 }))
                    .await;
            }
            cx.update(|app| app.quit());
        }));
    }
}
