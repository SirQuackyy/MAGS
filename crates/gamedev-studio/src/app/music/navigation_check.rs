//! Marked, disconnected Music lab. Only the pending request token is synthesized.
//! No stem, player, service, clipboard or document writer is used.
use super::{Confirm, Sel, StudioApp, TextTarget};
use crate::app::Tab;
use anyhow::{ensure, Result};
use gpui::{AppContext, Context, EntityInputHandler, KeyDownEvent, Keystroke, PlatformInput};
use std::time::{Duration, Instant};
use studio_core::music::{template, Template};

const STEPS: &[&str] = &[
    "wrong",
    "focus",
    "empty-m",
    "first",
    "mute",
    "held-m",
    "next",
    "solo",
    "held-s",
    "ime-next",
    "held-next",
    "edge",
    "previous",
    "up",
    "held-left",
    "arm-space",
    "held-space",
    "space",
    "rearm",
    "late-space",
    "ime-escape",
    "escape",
    "late-escape",
    "open-field",
    "compose",
    "text-next",
    "text-m",
    "text-tab",
    "unmark",
    "cancel-field",
    "back-tab",
    "refocus",
    "confirm",
    "confirm-next",
    "confirm-m",
    "dismiss",
    "leave",
    "outside",
    "done",
];

impl StudioApp {
    pub(in crate::app) fn check_music_navigation(&mut self, cx: &mut Context<Self>) {
        self._tasks.push(cx.spawn(async move |this, cx| {
            match run(&this, cx).await {
                Ok(()) => println!("MAGS_MUSIC_KEYS_DONE"),
                Err(e) => println!("MAGS_MUSIC_KEYS_ABORT {e}"),
            }
            cx.update(|app| app.quit());
        }));
    }
}

async fn run(this: &gpui::WeakEntity<StudioApp>, cx: &mut gpui::AsyncApp) -> Result<()> {
    let fixture = template(Template::Action, "Keyboard only");
    let start = Instant::now();
    let (window, root, mix) = loop {
        cx.background_executor()
            .timer(Duration::from_millis(100))
            .await;
        ensure!(
            start.elapsed() < Duration::from_secs(10),
            "no marked offline window"
        );
        if let Some(setup) = this.update(cx, |app, cx| {
            let window = app.music_navigation_lab_window()?;
            app.tab = Tab::Music;
            let ui = &mut app.music_ui;
            ui.project = Some(fixture.clone());
            ui.cue = Some("explore".into());
            ui.sel = Sel::Project;
            cx.notify();
            Some((window, app.focus.clone(), ui.focus.clone()))
        })? {
            break setup;
        }
    };
    cx.update_window(window, |_, w, cx| {
        cx.activate(true);
        w.activate_window();
        w.focus(&root, cx);
    })?;
    let start = Instant::now();
    loop {
        cx.background_executor()
            .timer(Duration::from_millis(150))
            .await;
        ensure!(start.elapsed() < Duration::from_secs(8), "inactive startup");
        if cx.update_window(window, |_, w, _| w.is_window_active() && root.is_focused(w))? {
            break;
        }
    }
    let mut prior = None;
    let mut active = None;
    for &step in STEPS {
        let mut tabs = 0;
        loop {
            cx.background_executor()
                .timer(Duration::from_millis(180))
                .await;
            let ready = this.update(cx, |app, _| {
                let ui = &app.music_ui;
                app.music_navigation_lab_window() == Some(window)
                    && app.tab == Tab::Music
                    && ui.project.as_ref() == Some(&fixture)
                    && ui.cue.as_deref() == Some("explore")
                    && ui.player.is_none()
                    && ui.playing.is_none()
                    && ui.loaded_root.is_none()
                    && ui.saved_at.is_none()
                    && ui.busy.is_none()
            })?;
            ensure!(ready, "fixture changed before {step}");
            let field = this.update(cx, |app, _| app.music_ui.text.clone())?;
            let finished = cx.update_window(window, |_, w, cx| -> Result<bool> {
                ensure!(w.is_window_active(), "lost focus at {step}");
                let focused = mix.is_focused(w);
                let editing = field.read(cx).focus_handle().is_focused(w);
                if matches!(step, "focus" | "refocus") {
                    if focused {
                        ensure!(tabs > 0, "focus bypassed Tab");
                        return Ok(true);
                    }
                    ensure!(tabs < 24, "mix unreachable by Tab");
                    tabs += 1;
                    w.dispatch_keystroke(Keystroke::parse("tab").unwrap(), cx);
                    return Ok(false);
                }
                if matches!(
                    step,
                    "compose" | "text-next" | "text-m" | "text-tab" | "unmark" | "cancel-field"
                ) {
                    ensure!(editing && !focused, "lost field at {step}");
                } else if !matches!(step, "wrong" | "outside" | "done") {
                    ensure!(focused && !editing, "lost mix at {step}");
                }
                match step {
                    "arm-space" | "rearm" => {
                        let receipt = this.update(cx, |s, _| s.music_ui.preview_request.start())?;
                        if step == "arm-space" {
                            prior = Some(receipt)
                        } else {
                            active = Some(receipt)
                        }
                    }
                    "late-space" | "late-escape" => {
                        let receipt = if step == "late-space" {
                            prior.take()
                        } else {
                            active.take()
                        };
                        let receipt = receipt.ok_or_else(|| anyhow::anyhow!("missing request"))?;
                        ensure!(
                            receipt.strong_count() == 0
                                && !this.update(cx, |s, _| s
                                    .music_ui
                                    .preview_request
                                    .finish(&receipt))?,
                            "stale request accepted"
                        );
                    }
                    "open-field" => this.update(cx, |s, cx| {
                        s.music_begin_text(TextTarget::CueTitle("explore".into()), "", w, cx);
                        cx.notify();
                    })?,
                    "compose" => field.update(cx, |v, cx| {
                        v.replace_and_mark_text_in_range(None, "音", Some(1..1), w, cx);
                    }),
                    "unmark" => field.update(cx, |v, cx| v.unmark_text(w, cx)),
                    "confirm" | "dismiss" => this.update(cx, |s, cx| {
                        s.music_ui.confirm =
                            (step == "confirm").then_some(Confirm::Delete(Sel::Project));
                        cx.notify();
                    })?,
                    "done" => (),
                    _ => {
                        let chord = match step {
                            "wrong" | "first" | "next" | "held-next" | "ime-next" | "edge"
                            | "text-next" | "confirm-next" | "outside" => "shift-down",
                            "empty-m" | "mute" | "held-m" | "text-m" | "confirm-m" => "m",
                            "solo" | "held-s" => "s",
                            "previous" => "shift-up",
                            "held-left" => "left",
                            "held-space" => "space",
                            "ime-escape" | "cancel-field" => "escape",
                            "text-tab" => "tab",
                            "back-tab" | "leave" => "shift-tab",
                            other => other,
                        };
                        let keystroke = Keystroke::parse(chord).unwrap();
                        if step.starts_with("held-")
                            || step.starts_with("ime-")
                            || step.starts_with("text-")
                        {
                            w.dispatch_event(
                                PlatformInput::KeyDown(KeyDownEvent {
                                    keystroke,
                                    is_held: step.starts_with("held-"),
                                    prefer_character_input: step.starts_with("ime-"),
                                }),
                                cx,
                            );
                        } else {
                            w.dispatch_keystroke(keystroke, cx);
                        }
                    }
                }
                Ok(true)
            })??;
            if finished {
                break;
            }
        }
        cx.background_executor()
            .timer(Duration::from_millis(105))
            .await;
        cx.update_window(window, |_, w, cx| -> Result<()> {
            ensure!(w.is_window_active(), "lost focus after {step}");
            this.update(cx, |app, cx| -> Result<()> {
                let ui = &app.music_ui;
                ensure!(app.music_navigation_lab_window() == Some(window)
                    && app.tab == Tab::Music && ui.project.as_ref() == Some(&fixture)
                    && ui.cue.as_deref() == Some("explore")
                    && ui.player.is_none() && ui.playing.is_none() && ui.loaded_root.is_none()
                    && ui.saved_at.is_none() && ui.busy.is_none(), "unsafe receipt");
                let layer = match &ui.sel {
                    Sel::Layer(owner,id) if owner == "explore" => Some(id.as_str()),
                    Sel::Project => None,
                    _ => anyhow::bail!("unexpected selection")
                };
                let lanes = ui.lanes.iter().map(|(name,lane)| (name.as_str(), [lane.mute, lane.solo]))
                    .collect::<std::collections::BTreeMap<_,_>>();
                let text = ui.text.read(cx);
                println!("MAGS_MUSIC_KEYS {}",serde_json::json!({
                    "after":step, "layer":layer, "lanes":lanes,
                    "intensity":(ui.intensity * 100.).round() as i32,
                    "pending":ui.preview_request.active(), "confirm":ui.confirm.is_some(),
                    "focus":mix.is_focused(w), "tabs":tabs, "editing":ui.editing.is_some(),
                    "field":text.focus_handle().is_focused(w), "marked":text.composition_pending(),
                    "text":text.text, "player":ui.player.is_some(),
                }));
                Ok(())
            })??;
            Ok(())
        })??;
        if step == "solo" {
            let seconds = std::env::var("MAGS_MUSIC_HOLD")
                .ok()
                .and_then(|s| s.parse::<u64>().ok())
                .unwrap_or(0)
                .min(8);
            cx.background_executor()
                .timer(Duration::from_secs(seconds))
                .await;
        }
    }
    Ok(())
}
