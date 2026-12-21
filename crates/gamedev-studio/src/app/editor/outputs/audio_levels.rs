//! Native input, silent output. Test only the two marked Review snapshots.
mod seam;
use super::*;
use gpui::{AppContext, Keystroke, MouseUpEvent, PlatformInput};

impl StudioApp {
    pub(super) fn check_audio_levels(&mut self, cx: &mut Context<Self>) {
        if std::env::var_os("MAGS_CHECK_AUDIO_SEAM").is_some() {
            self.check_seam_audio(cx);
            return;
        }
        let eligible = self.backend.studio().is_none()
            && std::env::var("MAGS_DISABLE_STREAM").as_deref() == Ok("1")
            && std::env::var("MAGS_REVIEW_FIXTURE").as_deref() == Ok("1")
            && self.editor.lab.as_ref().is_some_and(|p| {
                p.join(".mags-disposable").is_file()
                    && p.join(".mags-listen").is_file()
                    && !p.join("ProjectSettings").exists()
            });
        if !eligible {
            return;
        }
        let cue = std::env::var("MAGS_CHECK_AUDIO_CUE").as_deref() == Ok("1");
        self._tasks.push(cx.spawn(async move |this, cx| {
            let steps = if cue {
                ["open","sound","cue","left","right","cue-long","left","right","return","finish"]
            } else {
                ["open","sound","match","left","right","original","left","right","return","finish"]
            };
            for step in steps {
                cx.background_executor().timer(Duration::from_millis(
                    if matches!(step, "open" | "sound") { 1500 } else { 600 }
                )).await;
                let needs_levels = !matches!(step, "open" | "sound" | "finish");
                if needs_levels {
                    for _ in 0..80 {
                        if this.read_with(cx, |s, cx| s.editor.outputs.viewer.as_ref()
                            .is_some_and(|v| v.read(cx).level_probe().is_some())).unwrap_or(false) {
                            break;
                        }
                        cx.background_executor().timer(Duration::from_millis(50)).await;
                    }
                }
                let Ok(Some((handle, point))) = this.read_with(cx, |s, cx| {
                    let b=&s.editor.outputs;
                    if s.backend.studio().is_some() || s.editor.connected || !s.editor.lab.as_ref()
                        .is_some_and(|p| p.join(".mags-listen").is_file() && !p.join("ProjectSettings").exists())
                        || b.pending.is_some() || b.confirm
                    { return None; }
                    let mut target = None;
                    let sample = if needs_levels {
                        if s.tab != Tab::Review { return None; }
                        let preview = b.viewer.as_ref()?.read(cx);
                        let (mut sample, targets) = preview.level_probe()?;
                        if cue {
                            sample["position"] = json!(preview.review_playhead());
                            if matches!(step, "cue" | "cue-long") {
                                target = Some(preview.cue_point(if step=="cue" {0.4} else {2.5/3.})?);
                            }
                        }
                        if matches!(step,"match" | "original") {
                            target = Some(targets[usize::from(step=="match")]);
                        }
                        sample
                    } else {
                        if step=="sound" {
                            if s.tab != Tab::Review || b.loaded.is_none() { return None; }
                            target=Some(gpui::point(px(993.),px(365.)));
                        }
                        Value::Null
                    };
                    let row=json!({"step":step, "review":s.tab==Tab::Review, "current":b.media_current,
                        "sample":sample, "snapshot":s.editor.cached.is_some()});
                    println!("MAGS_LEVELS {row}");
                    Some((s.editor.windows.main?,target))
                }) else { break };
                if step=="finish" { break; }
                if cx.update_window(handle, |_,w,cx| {
                    if let Some(position) = point {
                        let button = MouseButton::Left;
                        w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent {position,pressed_button:None,modifiers:Default::default()}),cx);
                        w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent {position,button,click_count:1,first_mouse:false,modifiers:Default::default()}),cx);
                        w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent {position,button,click_count:1,modifiers:Default::default()}),cx);
                    } else {
                        let key=match step { "open"=>"ctrl-shift-i","return"=>"ctrl-1", other=>other };
                        w.dispatch_keystroke(Keystroke::parse(key).unwrap(),cx);
                    }
                }).is_err() { break; }
            }
            cx.update(|app| app.quit());
        }));
    }
}
