//! Compare the source and mastered signal of one synthesized take. Only an explicit Play can open
//! an audio device. A preview never starts a task or writes a project file.
use super::*;
use gpui::{AppContext, Bounds, Pixels};
use std::time::Duration;
use studio_media::player::AudioPlayer;
#[cfg(debug_assertions)]
mod lab;
mod render;
use render::{Plan, Take};

pub(super) struct Preview {
    plan: Result<Plan, &'static str>,
    index: u32,
    ticket: Arc<()>,
    // The preview is inserted above the form. A new render starts at the
    // top even if the operator had scrolled down to the last parameter.
    pub(super) scroll: gpui::ScrollHandle,
    ready: Option<Result<Take, &'static str>>,
    player: Option<AudioPlayer>,
    device_error: bool,
    mastered: bool,
    #[cfg(debug_assertions)]
    painted: lab::Probe,
}
#[derive(Clone, Copy)]
enum Action {
    Pick(u32),
    Compare(bool),
    Play,
    Stop,
    Pin,
}

impl Form {
    pub(super) fn begin_sound(&mut self, data: &str, cx: &mut Context<StudioApp>) {
        if self.scope.tool != "sfx_generate" {
            return;
        }
        self.sound = Some(Preview {
            plan: Plan::parse(data),
            index: 0,
            ticket: Arc::new(()),
            scroll: gpui::ScrollHandle::new(),
            ready: None,
            player: None,
            device_error: false,
            mastered: false,
            #[cfg(debug_assertions)]
            painted: None,
        });
        self.request_take(0, cx);
    }

    fn request_take(&mut self, index: u32, cx: &mut Context<StudioApp>) {
        let Some(state) = self.sound.as_mut() else {
            return;
        };
        let Ok(plan) = state.plan.clone() else { return };
        if index >= plan.options.variations {
            return;
        }
        state.player = None;
        state.ready = None;
        state.index = index;
        state.device_error = false;
        state.ticket = Arc::new(());
        #[cfg(debug_assertions)]
        {
            state.painted = lab::probe();
        }
        let ticket = Arc::downgrade(&state.ticket);
        let key = Arc::downgrade(&self.key);
        cx.spawn(async move |this, cx| {
            let pending = ticket.clone();
            let result = cx
                .background_executor()
                .spawn(async move {
                    if pending.strong_count() == 0 {
                        return None;
                    }
                    Some(plan.render(index))
                })
                .await;
            let Some(result) = result else { return };
            let _ = this.update(cx, |app, cx| {
                let Some(form) = app
                    .editor
                    .tool_form
                    .as_mut()
                    .filter(|f| key.ptr_eq(&Arc::downgrade(&f.key)))
                else {
                    return;
                };
                // An inactive panel can keep its own draft. It cannot publish
                // another take, open the device or alter any other owner.
                if form.shown.is_none() || form.payload(cx).ok() != form.shown {
                    return;
                }
                if let Some(state) = form
                    .sound
                    .as_mut()
                    .filter(|s| ticket.ptr_eq(&Arc::downgrade(&s.ticket)) && s.index == index)
                {
                    state.mastered &= result.as_ref().is_ok_and(|take| take.mastered.is_some());
                    state.ready = Some(result);
                    cx.notify();
                }
            });
        })
        .detach();
    }

    fn sound_action(
        &self,
        id: &'static str,
        title: &'static str,
        action: Action,
        cx: &mut Context<StudioApp>,
    ) -> impl IntoElement {
        let key = Arc::downgrade(&self.key);
        let stamp = Arc::downgrade(&self.sound.as_ref().unwrap().ticket);
        let active = matches!(action, Action::Play | Action::Stop);
        let control = button(id, title, if active { ACCENT } else { MUTED });
        #[cfg(debug_assertions)]
        let control = favorite_check::sound::target(id, control, cx);
        control.on_click(cx.listener(
            move |app, _, w, cx| {
                let Some(form) = Self::current(app, &key) else {
                    return;
                };
                if !app.editor_unobstructed()
                    || !w.is_window_active()
                    || w.pending_input().is_some()
                    || form.shown.is_none()
                    || form.payload(cx).ok() != form.shown
                    || !form
                        .sound
                        .as_ref()
                        .is_some_and(|s| stamp.ptr_eq(&Arc::downgrade(&s.ticket)))
                {
                    return;
                }
                let Some(form) = app.editor.tool_form.as_mut() else {
                    return;
                };
                let Some(preview) = form.sound.as_mut() else {
                    return;
                };
                match action {
                    Action::Pick(n) => form.request_take(n, cx),
                    Action::Compare(mastered) => {
                        let Some(Ok(take)) = &preview.ready else {
                            return;
                        };
                        if preview.mastered == mastered || (mastered && take.mastered.is_none()) {
                            return;
                        }
                        // A previous Play watcher and any pending clicks belong
                        // to the previous signal even when the take is identical.
                        preview.ticket = Arc::new(());
                        preview.player = None;
                        preview.device_error = false;
                        preview.mastered = mastered;
                        #[cfg(debug_assertions)]
                        {
                            preview.painted = lab::probe();
                        }
                    }
                    Action::Pin => {
                        let Ok(plan) = &preview.plan else { return };
                        if plan.pinned {
                            return;
                        }
                        let Some(entry) = form.fields.iter().find(|f| f.name == "seed") else {
                            return;
                        };
                        let seed = plan.options.seed;
                        if !entry.input.read(cx).text.trim().is_empty() {
                            return;
                        }
                        entry.input.update(cx, |input, cx| {
                            input.take();
                            input.text = seed.to_string();
                            cx.notify()
                        });
                        if let Ok(updated) = form.payload(cx) {
                            form.shown = Some(updated);
                            if let Some(sound) = form.sound.as_mut() {
                                if let Ok(plan) = &mut sound.plan {
                                    plan.pinned = true;
                                }
                            }
                            form.note = "Seed added to these inputs";
                        }
                    }
                    Action::Stop => {
                        preview.player = None;
                    }
                    Action::Play => {
                        #[cfg(debug_assertions)]
                        if favorite_check::sound::enabled() {
                            eprintln!("MAGS_SOUND_ABORT unexpected Play");
                            return;
                        }
                        let Some(Ok(take)) = &preview.ready else {
                            return;
                        };
                        if preview.player.is_some() {
                            return;
                        }
                        let (clip, other) = take.pair(preview.mastered);
                        let (_, stream) = clip.stream(clip.level(other), false);
                        let play = || -> anyhow::Result<AudioPlayer> {
                            let mut p = AudioPlayer::new()?;
                            p.play_preview(stream)?;
                            Ok(p)
                        };
                        preview.player = play().ok();
                        preview.device_error = preview.player.is_none();
                        if preview.player.is_some() {
                            let window = w.window_handle();
                            let ticket = stamp.clone();
                            let owner = Arc::downgrade(&form.key);
                            cx.spawn(async move |this, cx| loop {
                                cx.background_executor()
                                    .timer(Duration::from_millis(55))
                                    .await;
                                let foreground = cx
                                    .update_window(window, |_, w, cx| {
                                        w.is_window_active() && cx.active_window() == Some(window)
                                    })
                                    .unwrap_or(false);
                                if !this
                                    .update(cx, |app, cx| {
                                        let current = foreground
                                            && app.editor_unobstructed()
                                            && Self::current(app, &owner).is_some_and(|f| {
                                                f.shown.is_some() && f.payload(cx).ok() == f.shown
                                            });
                                        let Some(s) = app
                                            .editor
                                            .tool_form
                                            .as_mut()
                                            .and_then(|f| f.sound.as_mut())
                                            .filter(|s| ticket.ptr_eq(&Arc::downgrade(&s.ticket)))
                                        else {
                                            return false;
                                        };
                                        if s.player.is_none() {
                                            return false;
                                        }
                                        let keep = current
                                            && s.player.as_ref().is_some_and(|p| p.is_playing());
                                        if !keep {
                                            s.player = None
                                        }
                                        cx.notify();
                                        keep
                                    })
                                    .unwrap_or(false)
                                {
                                    break;
                                }
                            })
                            .detach();
                        }
                    }
                }
                w.focus(&app.pane_focus(w), cx);
                cx.notify()
            },
        ))
    }

    pub(super) fn sound_panel(&self, cx: &mut Context<StudioApp>) -> Option<Div> {
        let state = self.sound.as_ref()?;
        let mut panel = col()
            .flex_none()
            .p_2()
            .gap_1()
            .rounded_md()
            .bg(rgb(0x1a2536))
            .child(label("Sound effect · Local preview"));
        let plan = match &state.plan {
            Ok(p) => p,
            Err(e) => return Some(panel.child(label(*e).text_color(rgb(WARN)))),
        };
        let n = plan.options.variations;
        let at = state.index;
        let mut nav = row()
            .flex_wrap()
            .gap_1()
            .child(label(format!("{} · {}/{}", plan.options.preset.name(), at + 1, n)).flex_1());
        if at > 0 {
            nav = nav.child(self.sound_action("fx-prev", "‹ Prev", Action::Pick(at - 1), cx));
        }
        if at + 1 < n {
            nav = nav.child(self.sound_action("fx-next", "Next ›", Action::Pick(at + 1), cx));
        }
        panel = panel.child(nav);
        match &state.ready {
            Some(Ok(take)) => {
                let (clip, other) = take.pair(state.mastered);
                let stats = &clip.stats;
                if let Some((_, gain)) = &take.mastered {
                    let mut stages = row().flex_wrap().gap_1();
                    for (is_master, id, name) in
                        [(false, "fx-raw", "Raw"), (true, "fx-master", "Mastered")]
                    {
                        stages = if is_master == state.mastered {
                            stages.child(label(name).text_color(rgb(ACCENT)))
                        } else {
                            stages.child(self.sound_action(
                                id,
                                name,
                                Action::Compare(is_master),
                                cx,
                            ))
                        };
                    }
                    panel = panel.child(stages.child(label(format!("{gain:+.1} dB"))));
                } else if plan.master {
                    panel =
                        panel.child(label("Master unavailable · Raw only").text_color(rgb(WARN)));
                }
                let cursor = state
                    .player
                    .as_ref()
                    .map(|p| (p.position_s() / stats.duration_s).clamp(0., 1.) as f32);
                let peak = stats
                    .sample_peak_dbfs
                    .filter(|v| v.is_finite())
                    .map(|v| format!("{v:.1} dBFS"))
                    .unwrap_or_else(|| "Silent".into());
                let action = if state.player.is_some() {
                    self.sound_action("fx-stop", "Stop", Action::Stop, cx)
                } else {
                    self.sound_action("fx-play", "Play", Action::Play, cx)
                };
                panel = panel
                    .child(waveform(
                        clip.envelope.clone(),
                        cursor,
                        #[cfg(debug_assertions)]
                        state.painted.clone(),
                    ))
                    .child(
                        row()
                            .gap_1()
                            .child(action)
                            .child(label(format!("{:.3} s · {peak}", stats.duration_s))),
                    )
                    .child(label(format!("{:?} · Mono · 44.1 kHz", take.wave)));
                if other.is_some() && clip.level(other).is_some() {
                    panel = panel.child(label("Playback matched · Levels shown as rendered"));
                }
                if state.device_error {
                    panel = panel.child(label("Audio output unavailable").text_color(rgb(WARN)));
                }
            }
            Some(Err(e)) => panel = panel.child(label(*e).text_color(rgb(WARN))),
            None => panel = panel.child(label("Rendering waveform…")),
        }
        let seed = plan.options.seed;
        if plan.pinned {
            panel = panel.child(label(format!("Seed {seed} · pinned")));
        } else {
            panel = panel
                .child(
                    row()
                        .flex_wrap()
                        .child(label(format!("Seed {seed}")).flex_1())
                        .child(self.sound_action("fx-pin", "Pin seed", Action::Pin, cx)),
                )
                .child(label("Pin to use this sound in another workflow."));
        }
        Some(panel.child(label("Preview only · Nothing staged")))
    }
}

fn waveform(
    samples: Vec<(f32, f32)>,
    cursor: Option<f32>,
    #[cfg(debug_assertions)] probe: lab::Probe,
) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| {},
        move |bounds: Bounds<Pixels>, _, window, _| {
            use gpui::{fill, point, size};
            window.paint_quad(fill(bounds, rgb(0x0d1522)));
            let mid = bounds.origin.y + bounds.size.height / 2.;
            let half = bounds.size.height * 0.47;
            let step = bounds.size.width / (samples.len().max(1) as f32);
            for (i, (low, high)) in samples.iter().enumerate() {
                let x = bounds.origin.x + step * i as f32;
                let top = mid - half * high.clamp(0., 1.);
                let bottom = mid - half * low.clamp(-1., 0.);
                window.paint_quad(fill(
                    Bounds::new(
                        point(x, top),
                        size(step.max(px(1.)), (bottom - top).max(px(1.))),
                    ),
                    rgb(0x54dabb),
                ));
            }
            #[cfg(debug_assertions)]
            if let Some(probe) = &probe {
                lab::record(probe, bounds, window.content_mask().bounds, &samples);
            }
            if let Some(f) = cursor {
                let x = bounds.origin.x + bounds.size.width * f;
                window.paint_quad(fill(
                    Bounds::new(point(x, bounds.origin.y), size(px(1.), bounds.size.height)),
                    rgb(0xffffff),
                ));
            }
        },
    )
    .w_full()
    .h(px(56.))
}
