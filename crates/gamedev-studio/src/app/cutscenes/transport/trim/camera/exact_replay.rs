//! Opt-in, disconnected native field test. Only the checker writes its
//! competing fixture revision. Inject text through the focused GPUI input
//! handler and send all clicks and keystrokes to the marked lab window.
use super::*;
use gpui::{AppContext, EntityInputHandler, Keystroke};
use std::time::Duration;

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
) {
    use Event::*;
    for (step, event) in [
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
    ] {
        cx.background_executor()
            .timer(Duration::from_millis(match step {
                "open" => 2450,
                "apply" => 2100,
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
            let d=t.draft.as_ref();
            let c=d.and_then(Draft::camera);
            let form=c.and_then(|c| c.exact.as_ref());
            let pos=match event {
                Click(slot)=>t.targets[slot].get()?.center(),
                Ruler=>{let b=c?.ruler.get()?; point(b.center().x,b.origin.y+px(8.))},
                _=>point(px(0.),px(0.)),
            };
            let state=serde_json::json!({
                "before":step,"scene":scene,"busy":s.cutscene_ui.busy.is_some(),"active":d.is_some(),
                "stale":d.map(|d|d.stale),"dirty":c.map(|c|c.modified(&c.frame)),
                "custom":c.map(|c|c.frame.custom),"selected":c.map(|c|c.frame.selected),
                "cursor":c.map(|c|c.frame.cursor),"duration":c.map(|c|c.duration),
                "keys":c.map(|c|&c.frame.keys),"undo":c.map(|c|c.undo.len()),"redo":c.map(|c|c.redo.len()),
                "notice":t.notice,"palette":s.palette_open,"planKeys":plan.shots[0].camera.keys,
                "fields":form.map(|f|f.fields.each_ref().map(|v|v.read(cx).text.clone())),
                "marked":form.is_some_and(|f|f.composing(cx)),
                "error":form.and_then(|f|f.error(t,c?,cx)),
            });
            Some((window,form.map(|f|f.fields.clone()),state,pos))
        }) else {break};
        let routed = cx.update_window(window, |_, w, cx| {
            let focus = fields.as_ref().and_then(|v| {
                v.iter()
                    .position(|f| f.read(cx).focus_handle().is_focused(w))
            });
            receipt["focus"] = serde_json::json!(focus);
            println!("MAGS_EXACT {receipt}");
            match event {
                Click(_) | Ruler => super::super::check::click(position, w, cx),
                Key(k) => {
                    w.dispatch_keystroke(Keystroke::parse(k).unwrap(), cx);
                }
                Mark | Type(_, _) => {
                    let Some(fields) = fields else { return false };
                    let i = if let Type(i, _) = event { i } else { 0 };
                    if focus != Some(i) {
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
        if !matches!(routed, Ok(true)) {
            break;
        }
    }
}
