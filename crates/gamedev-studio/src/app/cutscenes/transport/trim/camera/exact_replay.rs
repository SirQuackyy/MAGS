//! Opt-in, disconnected native field test. Only the checker writes its
//! competing fixture revision. Inject text through the focused GPUI input
//! handler and send all clicks and keystrokes to the marked lab window.
use super::*;
use gpui::{AppContext, EntityInputHandler, KeyDownEvent, Keystroke, PlatformInput};
use std::time::Duration;

fn abort(step: &str, reason: &str) {
    eprintln!(
        "MAGS_EXACT_ABORT {}",
        serde_json::json!({"before":step,"reason":reason})
    );
}

enum Event {
    Click(usize),
    Ruler,
    Type(usize, &'static str),
    Mark,
    Key(&'static str),
    Observe,
}

pub(in crate::app::cutscenes::transport::trim) async fn run(
    this: gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
    duplicate: bool,
    whole_path: bool,
) {
    use Event::*;
    let mode = std::env::var("MAGS_CAMERA_EXACT").ok();
    let distance = whole_path && mode.as_deref() == Some("distance");
    let retime = distance || (whole_path && mode.as_deref() == Some("retime"));
    let steps = if retime {
        let mut steps = vec![
            ("open", Click(8)),
            ("next", Click(23)),
            ("retime", Click(4)),
            ("unchanged", Click(1)), // disabled, text focus must stay put
            ("mark", Mark),
            ("ime-enter", Key("enter")),
            ("invalid", Type(0, "2.4")),
            ("reject", Click(1)),
            ("start", Type(0, "0.3")),
            ("focus-end", Key("tab")),
            ("narrow", Type(1, "0.301")),
            ("block", Click(1)),
            ("end", Type(1, if distance { "1.501" } else { "1.5" })),
            ("preview", Observe),
            ("apply", Click(1)),
            ("undo", Key("ctrl-z")),
            ("redo", Key("ctrl-shift-z")),
            ("edit-again", Click(4)),
            ("alter", Type(0, "0.1")),
            ("cancel", Click(2)),
            ("edit-race", Click(4)),
            ("change", Type(0, "0.125")),
            ("race", Observe),
            ("stale-apply", Click(1)),
            ("close", Click(2)),
            ("discard", Key("escape")),
            ("finish", Observe),
        ];
        if distance {
            // Names are unique. Insert before the same action in the ordinary
            // replay, exercising both scopes without changing its receipts.
            for (before, action) in [
                ("mark", "balance"),
                ("mark", "revert"),
                ("invalid", "compose-click"),
                ("narrow", "pace"),
                ("alter", "balance-again"),
                ("change", "pace-race"),
            ] {
                let i = steps.iter().position(|(step, _)| *step == before).unwrap();
                steps.insert(i, (action, Click(6)));
            }
        }
        steps
    } else if whole_path {
        vec![
            ("open", Click(8)),
            ("next", Click(23)),
            ("exact", Click(0)),
            ("scope", Click(6)),
            ("mark", Mark),
            ("ime-enter", Click(6)), // blocked while a field is composing
            ("invalid", Type(0, "1.25")),
            ("reject", Click(1)),
            ("restore", Type(0, "1.125123")),
            ("focus-x", Key("tab")),
            ("overflow", Type(1, "995")), // the third key, not the anchor
            ("block", Click(1)),
            ("x", Type(1, "-2")),
            ("focus-y", Key("tab")),
            ("y", Type(2, "9")),
            ("focus-z", Key("tab")),
            ("z", Type(3, "18")),
            ("single", Click(6)),
            ("local", Observe),
            ("resume", Click(6)),
            ("preview", Observe),
            ("apply", Click(1)),
            ("undo", Key("ctrl-z")),
            ("redo", Key("ctrl-shift-z")),
            ("edit-again", Click(0)),
            ("all-again", Click(6)),
            ("back-x", Key("tab")),
            ("alter", Type(1, "8")),
            ("cancel", Click(2)),
            ("edit-race", Click(0)),
            ("race-all", Click(6)),
            ("race-x", Key("tab")),
            ("change", Type(1, "7")),
            ("race", Observe),
            ("stale-apply", Click(1)),
            ("close", Click(2)),
            ("discard", Key("escape")),
            ("finish", Observe),
        ]
    } else if duplicate {
        vec![
            ("open", Click(8)),
            ("nudge", Click(14)),
            ("seek", Ruler),
            ("duplicate", Click(6)),
            ("preview", Observe),
            ("collision", Type(0, "0")),
            ("reject", Click(1)),
            ("time", Type(0, "0.875")),
            ("apply", Click(1)),
            ("undo", Key("ctrl-z")),
            ("redo", Key("ctrl-shift-z")),
            ("again", Click(6)),
            ("cancel", Click(2)),
            ("seek-again", Ruler),
            ("copy-race", Click(6)),
            ("race", Observe),
            ("stale-apply", Click(1)),
            ("close", Click(2)),
            ("discard", Key("escape")),
            ("finish", Observe),
        ]
    } else {
        vec![
            ("open", Click(8)),
            ("seek", Ruler),
            ("insert", Click(9)),
            ("exact", Click(0)),
            ("mark", Mark),
            ("ime-enter", Key("enter")),
            ("invalid", Type(0, "2.4")),
            ("reject", Click(1)),
            ("time", Type(0, "1.375")),
            ("field-undo", Key("ctrl-z")),
            ("field-redo", Key("ctrl-shift-z")),
            ("focus-x", Key("tab")),
            ("x", Type(1, "-3.125")),
            ("focus-y", Key("tab")),
            ("y", Type(2, "4.25")),
            ("focus-z", Key("tab")),
            ("z", Type(3, "8.75")),
            ("field-save", Key("ctrl-s")),
            ("preview", Observe),
            ("apply", Click(1)),
            ("undo", Key("ctrl-z")),
            ("redo", Key("ctrl-shift-z")),
            ("edit-again", Click(0)),
            ("replace", Type(0, "0.875")),
            ("cancel", Click(2)),
            ("edit-race", Click(0)),
            ("change", Type(0, "1.625")),
            ("race", Observe),
            ("stale-apply", Click(1)),
            ("close", Click(2)),
            ("discard", Key("escape")),
            ("finish", Observe),
        ]
    };
    for (step, event) in steps {
        cx.background_executor()
            .timer(Duration::from_millis(match step {
                "open" => 2450,
                "apply" if whole_path => 4500,
                "collision" | "apply" => 2100,
                "stale-apply" => 1600,
                _ => 540,
            }))
            .await;
        let Ok(Some((window,fields,mut receipt,position)))=this.update(cx,|s,cx|{
            let (window,scene)=s.trim_lab_window()?;
            s.story_lab_window(".mags-camera-test")?;
            s.story_lab_window(".mags-camera-exact")?;
            let t=&s.cutscene_ui.transport;
            let (root,rel,plan)=t.source.as_ref()?;
            if !root.join(".mags-camera-exact").is_file() || !root.join(".mags-camera-test").is_file()
                || rel != "Design/cutscenes/pier-lights.toml" || t.shot()!=0 || plan.shots.first()?.id!="approach" {return None}
            if duplicate || whole_path {
                if distance {
                    s.story_lab_window(".mags-camera-distance")?;
                    let marker=root.join(".mags-camera-distance").symlink_metadata().ok()?;
                    if !marker.is_file() || marker.len()!=0 {return None}
                }
                if retime {
                    s.story_lab_window(".mags-camera-retime")?;
                    let marker=root.join(".mags-camera-retime").symlink_metadata().ok()?;
                    if !marker.is_file() || marker.len()!=0 {return None}
                }
                let marker = if whole_path { ".mags-camera-path" } else { ".mags-camera-duplicate" };
                s.story_lab_window(marker)?;
                if !scene || s.palette_open || s.cutscene_ui.busy.is_some() || t.mix.open || t.started.is_some()
                    || t.dragging || root != &PathBuf::from(std::env::var_os("MAGS_EDITOR_LAB")?)
                    || root.file_name()?.to_str()? != "Project" || root.join(".git").exists()
                    || root.join("ProjectSettings").exists() {return None}
                for name in [".mags-disposable",".mags-trim-test",".mags-camera-test",".mags-camera-exact",marker] {
                    let m=root.join(name).symlink_metadata().ok()?;
                    if !m.is_file() || m.len()!=0 {return None}
                }
            }
            let d=t.draft.as_ref();
            let c=d.and_then(Draft::camera);
            let form=c.and_then(|c| c.exact.as_ref());
            if whole_path {
                let editing = !matches!(step, "open"|"next"|"exact"|"retime"|"undo"|"redo"|"edit-again"|
                    "edit-race"|"discard"|"finish");
                let selected = usize::from(step != "next");
                if c.is_some() != !matches!(step, "open"|"finish") || c.is_some() != d.is_some()
                    || form.is_some() != editing || form.is_some_and(|f| f.duplicate || f.retiming()!=retime)
                    || c.is_some_and(|c| c.index!=0 || c.review.is_some() || c.frame.imported.is_some()
                        || c.frame.keys.len()!=3 || c.frame.selected!=selected
                        || c.frame.interpolation!=CameraInterpolation::Linear)
                    || (d.is_some_and(|d| d.stale) && !matches!(step,"stale-apply"|"close"|"discard"))
                {return None}
            }
            if duplicate {
                let editing = matches!(step, "preview"|"collision"|"reject"|"time"|"apply"|
                    "cancel"|"race"|"stale-apply"|"close");
                if c.is_some() != !matches!(step, "open"|"finish") || c.is_some() != d.is_some()
                    || form.is_some() != editing || form.is_some_and(|f| !f.duplicate)
                    || c.is_some_and(|c| c.index!=0 || c.review.is_some() || c.frame.imported.is_some())
                    || (d.is_some_and(|d| d.stale) && !matches!(step,"stale-apply"|"close"|"discard"))
                {return None}
            }
            let pos=match event {
                Click(slot)=>t.targets[slot].get()?.center(),
                Ruler=>{let b=c?.ruler.get()?; point(b.center().x,b.origin.y+px(8.))},
                _=>point(px(0.),px(0.)),
            };
            let marked = form.is_some_and(|f| f.composing(cx));
            let error = form.and_then(|f| f.error(t, c?, cx));
            let can_apply = form.map(|f| exact::Form::can_apply(
                d.is_some_and(|d| d.stale), marked, error.as_deref()
            ) && (!retime || c.is_some_and(|c| f.preview(c,cx).is_ok_and(|p|p.projected.is_some()))));
            let mut state=serde_json::json!({
                "before":step,"scene":scene,"busy":s.cutscene_ui.busy.is_some(),"active":d.is_some(),
                "stale":d.map(|d|d.stale),"dirty":c.map(|c|c.modified(&c.frame)),
                "custom":c.map(|c|c.frame.custom),"selected":c.map(|c|c.frame.selected),
                "cursor":c.map(|c|c.frame.cursor),"duration":c.map(|c|c.duration),
                "keys":c.map(|c|&c.frame.keys),"undo":c.map(|c|c.undo.len()),"redo":c.map(|c|c.redo.len()),
                "notice":t.notice,"palette":s.palette_open,"planKeys":plan.shots[0].camera.keys,
                "fields":form.map(|f|f.fields.each_ref().map(|v|v.read(cx).text.clone())),
                "marked":marked, "error":error, "applyEnabled":can_apply,
            });
            if whole_path {
                let preview=form.filter(|_|can_apply==Some(true)).and_then(|f| f.preview(c?,cx).ok());
                state["path"]=serde_json::json!({
                    "all":form.map(|f|f.whole_path),
                    "keys":preview.as_ref().map(|p|&p.frame.keys),
                    "projected":preview.as_ref().and_then(|p|p.projected.as_ref()),
                    "mode":plan.shots[0].camera_interpolation,
                    "slot":if let Click(slot)=event {Some(slot)} else {None},
                    "hit":matches!(event,Click(_)).then_some([f32::from(pos.x),f32::from(pos.y)])
                });
            }
            if retime {
                let preview = form.filter(|_| can_apply == Some(true)).and_then(|f| f.preview(c?,cx).ok());
                if distance {
                    let pace = form.and_then(|f| f.distance_readout(preview.as_ref()));
                    state["distance"] = serde_json::json!({
                        "active":pace.as_ref().map(|p| p.0),
                        "speed":pace.and_then(|p| p.1),
                    });
                }
                state["timing"] = serde_json::json!({
                    "open":form.is_some_and(|f| f.retiming()),
                    "selected":preview.as_ref().map(|p|p.frame.selected),
                    "cursor":preview.as_ref().map(|p|p.frame.cursor),
                    "scriptKeys":c.map(|c|&c.original.shots[0].camera.keys),
                });
            }
            if duplicate {
                let preview=form.filter(|_|can_apply==Some(true)).and_then(|f| f.preview(c?,cx).ok());
                state["copy"]=serde_json::json!({
                    "duplicate":form.map(|f|f.duplicate),
                    "selected":preview.as_ref().map(|p|p.frame.selected),
                    "keys":preview.as_ref().map(|p|&p.frame.keys),
                    "projected":preview.as_ref().and_then(|p|p.projected.as_ref()),
                    "hit":matches!(event,Click(_)|Ruler).then_some([f32::from(pos.x),f32::from(pos.y)])
                });
            }
            Some((window,form.map(|f|f.fields.clone()),state,pos))
        }) else {
            abort(step, "disconnected lab, shot identity or rendered target unavailable");
            break;
        };
        let routed = cx.update_window(window, |_, w, cx| {
            let focus = fields.as_ref().and_then(|v| {
                v.iter()
                    .position(|f| f.read(cx).focus_handle().is_focused(w))
            });
            receipt["focus"] = serde_json::json!(focus);
            receipt["windowActive"] = w.is_window_active().into();
            println!("MAGS_EXACT {receipt}");
            if whole_path && !w.is_window_active() {
                abort(step, "camera lab window lost activation");
                return false;
            }
            if receipt["marked"] != matches!(step, "ime-enter" | "compose-click" | "invalid") {
                abort(step, "unexpected IME composition state");
                return false;
            }
            match event {
                Click(_) | Ruler => super::super::check::click(position, w, cx),
                Key("enter") if step == "ime-enter" => {
                    if focus != Some(0) {
                        abort(step, "composing Time field lost focus");
                        return false;
                    }
                    // The focused handler already has marked text. dispatch_keystroke
                    // simulates a second IME and inserts a newline when Enter bubbles
                    // back to it. Dispatch the actual key-down only, as the platform
                    // does before deciding whether to commit the composition.
                    w.dispatch_event(
                        PlatformInput::KeyDown(KeyDownEvent {
                            keystroke: Keystroke::parse("enter").unwrap(),
                            is_held: false,
                            prefer_character_input: false,
                        }),
                        cx,
                    );
                }
                Key(k) => {
                    w.dispatch_keystroke(Keystroke::parse(k).unwrap(), cx);
                }
                Mark | Type(_, _) => {
                    let Some(fields) = fields else {
                        abort(step, "exact form is no longer open");
                        return false;
                    };
                    let i = if let Type(i, _) = event { i } else { 0 };
                    if focus != Some(i) {
                        abort(
                            step,
                            &format!(
                                "expected field {i}, focused {focus:?}, window active {}",
                                w.is_window_active()
                            ),
                        );
                        return false;
                    }
                    fields[i].update(cx, |f, cx| {
                        if let Type(_, text) = event {
                            let range = (!f.composition_pending())
                                .then(|| 0..f.text.encode_utf16().count());
                            f.replace_text_in_range(range, text, w, cx);
                        } else {
                            f.replace_and_mark_text_in_range(None, "1", Some(1..1), w, cx);
                        }
                    });
                }
                Observe => {}
            }
            true
        });
        match routed {
            Ok(true) => {}
            Ok(false) => break,
            Err(_) => {
                abort(step, "marked window unavailable");
                break;
            }
        }
    }
}
