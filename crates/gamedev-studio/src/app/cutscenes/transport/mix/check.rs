//! Window-only GPUI events. Device activation is forbidden in a lab.
use super::*;
use gpui::{AppContext, Keystroke, PlatformInput};

// Keep the first actual playback interruption until the following receipt,
// even when the window regains activation before the next input.
#[derive(Default)]
pub(super) struct ReplayFocus {
    step: Option<&'static str>,
    interruption: Option<serde_json::Value>,
}

impl Monitor {
    pub(super) fn note_focus_loss(&mut self, w: &gpui::Window) {
        let Some(after) = self.lab.step else { return };
        if self.silent && (self.playing() || self.checking()) && self.lab.interruption.is_none() {
            let reason = if w.is_window_active() {
                "focus-lost"
            } else {
                "window-deactivated"
            };
            self.lab.interruption = Some(serde_json::json!({
                "after": after, "reason": reason, "playing": self.playing()
            }));
        }
    }
}

impl StudioApp {
    pub(in crate::app) fn check_story_mix(&mut self, cx: &mut Context<Self>) {
        self._tasks.push(cx.spawn(replay));
    }
}

// App activation and editor focus are independent. Only the first observation
// of the marked window can request either one. Even a momentary loss resets
// the quiet interval, never the permission to claim focus.
async fn startup(
    this: &gpui::WeakEntity<StudioApp>,
    cx: &mut gpui::AsyncApp,
) -> Option<gpui::AnyWindowHandle> {
    let opt_in = std::env::var("MAGS_MIX_ACTIVATE_ONCE").as_deref() == Ok("1");
    let start = Instant::now();
    let losses = Rc::new(Cell::new(0u32));
    let mut guards = None;
    let mut owner = None;
    let mut previous = 0;
    let mut last_losses = 0;
    let mut samples = 0;
    let mut since = 0;
    for _ in 0..80 {
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        let ms = start.elapsed().as_millis() as u64;
        if ms > 8000 {
            break;
        }
        let target = this
            .read_with(cx, |s, _| {
                let (window, scene) = s.story_lab_window(".mags-mix-test")?;
                let root = s.output_root()?;
                let t = &s.cutscene_ui.transport;
                if !s.editor_visible()
                    || s.palette_open
                    || t.mix.open
                    || t.draft.is_some()
                    || s.cutscene_ui.busy.is_some()
                    || root.canonicalize().ok()? != root
                    || ![".mags-disposable", ".mags-mix-test"].iter().all(|name| {
                        root.join(name)
                            .symlink_metadata()
                            .is_ok_and(|m| m.is_file() && m.len() == 0)
                    })
                {
                    return None;
                }
                let ready = scene
                    && s.cutscene_ui.loaded_root.as_ref() == Some(&root)
                    && t.source
                        .as_ref()
                        .is_some_and(|(dir, _, plan)| dir == &root && !plan.audio.is_empty())
                    && t.ruler.get().is_some()
                    && t.mix.button.get().is_some();
                Some((window, s.focus.clone(), ready))
            })
            .ok()?;
        let Some((window, focus, ready)) = target else {
            if owner.is_some() {
                return None;
            }
            continue;
        };
        let first = owner.is_none();
        if *owner.get_or_insert(window) != window {
            return None;
        }
        let (active, focused, activate, focus_request) = cx
            .update_window(window, |_, w, cx| {
                if first {
                    let inactive = losses.clone();
                    let blur = losses.clone();
                    guards = this
                        .update(cx, |_, context| {
                            (
                                context.observe_window_activation(w, move |_, w, _| {
                                    if !w.is_window_active() {
                                        inactive.set(inactive.get() + 1);
                                    }
                                }),
                                context.on_blur(&focus, w, move |_, _, _| blur.set(blur.get() + 1)),
                            )
                        })
                        .ok();
                }
                let active = w.is_window_active();
                let focused = focus.is_focused(w);
                let activate = first && opt_in && !active && guards.is_some();
                let focus_request = first && opt_in && !focused && guards.is_some();
                if activate {
                    cx.activate(true);
                    w.activate_window();
                }
                if focus_request {
                    w.focus(&focus, cx);
                }
                (active, focused, activate, focus_request)
            })
            .ok()?;
        guards.as_ref()?;
        let count = losses.get();
        if !active || !focused || !ready || count != last_losses || ms - previous > 300 {
            samples = 0;
        }
        if active && focused && ready {
            if samples == 0 {
                since = ms;
            }
            samples += 1;
        }
        let stable = if samples > 0 { ms - since } else { 0 };
        println!(
            "MAGS_MIX_START {}",
            serde_json::json!({
                "ms":ms, "windowActive":active, "editorFocused":focused, "ready":ready,
                "activate":activate, "focus":focus_request, "losses":count,
                "samples":samples, "stableMs":stable
            })
        );
        if samples >= 5 && stable >= 500 {
            return Some(window);
        }
        previous = ms;
        last_losses = count;
    }
    None
}

async fn replay(this: gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) {
    let Some(owner) = startup(&this, cx).await else {
        eprintln!("MAGS_MIX_BLOCKED startup");
        cx.update(|app| app.quit());
        return;
    };
    let focus_cycle = std::env::var("MAGS_MIX_FOCUS_CYCLE").as_deref() == Ok("1");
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
        ("focus-play", "space"),
        ("focus-blur", "blur"),
        ("focus-return", "refocus"),
        ("focus-resume", "space"),
        ("focus-reset", "cue"),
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
        if !focus_cycle && step.starts_with("focus-") {
            continue;
        }
        cx.background_executor()
            .timer(Duration::from_millis(match step {
                "voice" => 0,
                "invalidated" => 3600,
                "play" | "replay" => 1550,
                "pause" | "palette" | "replace" => 950,
                _ => 650,
            }))
            .await;
        let Ok(Some((window, position, focus, mut state))) = this.update(cx, |s, _| {
            let (window,scene)=s.story_lab_window(".mags-mix-test")?;
            if window != owner { return None; }
            let lab = &mut s.cutscene_ui.transport.mix.lab;
            let interruption = lab.interruption.take();
            lab.step = Some(step);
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
                "interruption":interruption,
                "before":step,"scene":scene,"audio":m.open,"silent":m.silent,"running":m.playing(),
                "peak":m.mix.as_ref().map(|mix|mix.peak),"rates":m.mix.as_ref().map(|mix|&mix.rates),
                "over":m.mix.as_ref().map(|mix|mix.over),"monitor":m.sink.as_ref().and_then(|v|v.silent_peak()),
                "seconds":t.position(),"frame":t.frame,"palette":s.palette_open,
                "sample":m.inspected.map(|p|p.frame),"info":m.inspection(plan),
                "error":m.error,"editing":t.draft.is_some(),"job":s.cutscene_ui.busy.is_some(),
            });
            Some((window,position,s.focus.clone(),state))
        }) else {
            eprintln!("MAGS_MIX_BLOCKED target {step}");
            break;
        };
        let dispatch = cx.update_window(window, |_, w, cx| {
            state["windowActive"] = w.is_window_active().into();
            state["editorFocused"] = focus.is_focused(w).into();
            println!("MAGS_VOICE {state}");
            // The palette and explicit blur trial are the only planned focus changes.
            // Never issue a new Play, a retry, or an activation after losing the window.
            let expected_blur = matches!(step, "dismiss" | "focus-return");
            let event = &state["interruption"];
            if !w.is_window_active()
                || focus.is_focused(w) == expected_blur
                || (!event.is_null() && (!expected_blur || event["reason"] != "focus-lost"))
                || (step == "focus-return" && event["after"] != "focus-blur")
            {
                return false;
            }
            match key {
                "" => return true,
                "blur" => {
                    w.blur(cx);
                    return true;
                }
                "refocus" => {
                    w.focus(&focus, cx);
                    return true;
                }
                _ => {}
            }
            if !matches!(key, "mix" | "cue" | "time" | "peak" | "first" | "bar") {
                w.dispatch_keystroke(Keystroke::parse(key).unwrap(), cx);
                return true;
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
            true
        });
        if !matches!(dispatch, Ok(true)) {
            eprintln!("MAGS_MIX_BLOCKED input {step}");
            break;
        }
    }
    cx.update(|app| app.quit());
}
