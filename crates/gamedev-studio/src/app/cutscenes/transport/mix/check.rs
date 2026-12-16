//! Window-only GPUI events. Device activation is forbidden in a lab.
use super::*;
use gpui::{AppContext, Keystroke, PlatformInput};

impl StudioApp {
    pub(in crate::app) fn check_story_mix(&mut self, cx: &mut Context<Self>) {
        self._tasks.push(cx.spawn(replay));
    }
}

async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) {
    for (step, key) in [
        ("voice", "cue"),
        ("open", "mix"),
        ("play", "space"),
        ("pause", "space"),
        ("hold", ""),
        ("seek", "time"),
        ("go", "space"),
        ("find-peak", "peak"),
        ("first-over", "first"),
        ("bar", "bar"),
        ("bar-play", "space"),
        ("scrub", "cue"),
        ("continue", "space"),
        ("palette", "ctrl-k"),
        ("dismiss", "escape"),
        ("resume", "space"),
        ("replace", ""),
        ("invalidated", "space"),
        ("close", "mix"),
        ("reopen", "mix"),
        ("replay", "space"),
        ("stop", "mix"),
        ("finish", ""),
    ] {
        cx.background_executor()
            .timer(Duration::from_millis(match step {
                "voice" => 2600,
                "invalidated" => 3600,
                "play" | "replay" => 1550,
                "pause" | "palette" | "replace" => 950,
                _ => 650,
            }))
            .await;
        let Ok(Some((window, position))) = this.update(cx, |s, _| {
            let (window,scene)=s.story_lab_window(".mags-mix-test")?;
            let t=&s.cutscene_ui.transport;
            let (_,_,plan)=t.source.as_ref()?;
            let m=&t.mix;
            if m.open && !m.silent{return None;}
            let position=match key{
                "mix"=>m.button.get()?.center(),
                "peak"|"first"=>m.jumps[usize::from(key=="first")].get()?.center(),
                "bar"=>{
                    let bounds=t.ruler.get()?;
                    point(bounds.origin.x+bounds.size.width*(3.011/plan.duration)as f32,bounds.origin.y+px(t.tracks.height()+8.))
                }
                "cue"|"time"=>{
                    let bounds=t.ruler.get()?;
                    let (seconds,y)=if key=="cue"{(plan.audio.first()?.time,t.tracks.row(tracks::Lane::Voice)+8.)}else{(1.4,8.)};
                    point(bounds.origin.x+bounds.size.width*(seconds/plan.duration)as f32,bounds.origin.y+px(y))
                }
                _=>point(px(0.),px(0.)),
            };
            let state=serde_json::json!({
                "before":step,"scene":scene,"audio":m.open,"silent":m.silent,"running":m.playing(),
                "peak":m.mix.as_ref().map(|mix|mix.peak),"rates":m.mix.as_ref().map(|mix|&mix.rates),
                "over":m.mix.as_ref().map(|mix|mix.over),"monitor":m.sink.as_ref().and_then(|v|v.silent_peak()),
                "seconds":t.position(),"frame":t.frame,"palette":s.palette_open,
                "sample":m.inspected.map(|p|p.frame),"info":m.inspection(plan),
                "error":m.error,"editing":t.draft.is_some(),"job":s.cutscene_ui.busy.is_some(),
            });
            println!("MAGS_VOICE {state}");
            Some((window,position))
        }) else { break; };
        if key.is_empty() {
            continue;
        }
        let _ = cx.update_window(window, |_, w, cx| {
            if !matches!(key, "mix" | "cue" | "time" | "peak" | "first" | "bar") {
                w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                return;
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
                    first_mouse: false,
                    click_count: 1,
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
        });
    }
    cx.update(|app| app.quit());
}
