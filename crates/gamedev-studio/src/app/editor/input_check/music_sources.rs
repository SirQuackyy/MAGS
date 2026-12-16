//! Pointer handoff from a selected Music layer to Review. No device or service is opened.
use super::*;
use crate::app::music::Sel;
use studio_core::music::{template, Template};

impl StudioApp {
    pub(super) fn check_music_sources(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.editor.lab.clone() else {
            return;
        };
        if !root.join(".mags-music-sources").is_file()
            || !root.join(".mags-disposable").is_file()
            || root.join("ProjectSettings").exists()
            || self.backend.studio().is_some()
            || self.editor.connected
            || std::env::var("MAGS_DISABLE_STREAM").as_deref() != Ok("1")
        {
            return;
        }
        let mut p = template(Template::Action, "Local");
        let Some(cue) = p.cues.iter_mut().find(|c| c.id == "explore") else {
            return;
        };
        cue.layers.truncate(2);
        let [base, selected] = cue.layers.as_mut_slice() else {
            return;
        };
        base.file = "Assets/Bed.wav".into();
        selected.file = "Assets/Detail.wav".into();
        self.tab = Tab::Music;
        self.music_ui.sel = Sel::Layer(cue.id.clone(), selected.id.clone());
        self.music_ui.cue = Some(cue.id.clone());
        self.music_ui.loaded_root = Some(root.clone());
        self.music_ui.project = Some(p);
        let root_for_peaks = root.clone();
        self._tasks.push(cx.spawn(async move |this,cx|{
            let peaks = cx.background_executor().spawn(async move {
                ["Assets/Bed.wav","Assets/Detail.wav"].map(|file| {
                    (file.to_owned(), crate::backend::music::peaks(&root_for_peaks,file))
                })
            }).await;
            let _=this.update(cx,|app,cx|{
                if app.backend.studio().is_none() && app.editor.lab.as_ref()==Some(&root) {
                    for (file, result) in peaks {
                        if let Ok(values) = result {app.music_ui.seed_lab_peaks(file, values);}
                    }
                    cx.notify();
                }
            });
            if std::env::var("MAGS_MUSIC_MANUAL").as_deref()==Ok("1") {
                return;
            }
            let direct = std::env::var("MAGS_MUSIC_ACTION").as_deref() == Ok("direct");
            for step in ["open","return","finish"] {
                cx.background_executor().timer(Duration::from_millis(1950)).await;
                let Ok(Some((window, hit)))=this.update(cx,|app,cx|{
                    if app.backend.studio().is_some() || app.editor.connected || app.output_root().as_ref()!=Some(&root) {
                        return None;
                    }
                    let target=app.editor.lab_targets.borrow_mut().remove(if direct {"inspect-stem"} else {"inspect-output"});
                    let (name,kind,duration,state,count)=app.editor.outputs.lab_audio_source(cx);
                    let active=app.music_ui.review_sources(&root)?.focus;
                    println!("MAGS_STEMS {}",serde_json::json!({
                        "before":step,"tab":format!("{:?}",app.tab),"active":active,
                        "scene":app.editor.cached.is_some(),"target":target.is_some(),
                        "source":name,"kind":kind,"duration":duration,"state":state,"count":count,
                        "mix":app.music_ui.playing.is_some(),"peaks":app.music_ui.lab_peak_count()
                    }));
                    Some((app.editor.windows.main?,target))
                }) else {break};
                if step=="finish" {break}
                let _=cx.update_window(window,|_,w,cx|{
                    if step=="return" { w.dispatch_keystroke(Keystroke::parse("escape").unwrap(),cx);return }
                    let Some(hit)=hit else{return};
                    let position=hit.center();
                    let button=MouseButton::Left;
                    w.dispatch_event(PlatformInput::MouseMove(MouseMoveEvent{position,pressed_button:None,modifiers:Default::default()}),cx);
                    w.dispatch_event(PlatformInput::MouseDown(MouseDownEvent{position,button,click_count:1,first_mouse:false,modifiers:Default::default()}),cx);
                    w.dispatch_event(PlatformInput::MouseUp(MouseUpEvent{position,button,click_count:1,modifiers:Default::default()}),cx);
                });
            }
            cx.update(|app|app.quit());
        }));
    }
}
