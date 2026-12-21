//! Optional neighboring storyboard stills and silent shot repeat.
//! A shot starts at its cut, including fractional-frame cuts. An incoming
//! blend can start earlier and must not advance the board or start the loop.
use super::*;
use crate::app::{editor::PreviewScope, perf::tip};

#[cfg(debug_assertions)]
pub(super) mod check;
#[cfg(test)]
mod tests;

#[derive(Clone, Copy)]
pub(super) struct Playback {
    pub since: Instant,
    pub from: f64,
    repeat: Option<Loop>,
}

#[derive(Clone, Copy)]
struct Loop {
    start_ms: u64,
    span_ms: u64,
    marker: usize,
}

impl Playback {
    pub(super) fn whole(since: Instant, from: f64) -> Self {
        Self {
            since,
            from,
            repeat: None,
        }
    }

    pub(super) fn loop_position(self, now: Instant) -> Option<(u64, Option<usize>)> {
        let range = self.repeat?;
        // Project from a fixed epoch. Delayed UI ticks skip whole iterations
        // instead of lengthening the shot or briefly showing the next one.
        let elapsed = now.saturating_duration_since(self.since).as_nanos();
        let phase = elapsed % (u128::from(range.span_ms) * 1_000_000);
        let first = u128::from(range.start_ms) * 1_000_000;
        let frame = |ns| (ns * RATE as u128 / 1_000_000_000) as u64;
        let next = frame(first + phase);
        // Keep the exact camera marker until the first complete grid step.
        // The containing frame can begin in the previous shot.
        Some((next, (next == frame(first)).then_some(range.marker)))
    }
}

fn neighbors(current: usize, count: usize) -> std::ops::Range<usize> {
    let len = count.min(3);
    let first = current.saturating_sub(1).min(count - len);
    first..first + len
}

#[derive(Clone, Copy)]
enum Action {
    Toggle,
    Jump(usize),
    Repeat { shot: usize, playing: bool },
}

impl StudioApp {
    pub(in crate::app) fn cutscene_dock_preview(
        &self,
        scope: &PreviewScope,
        cx: &Context<Self>,
    ) -> Div {
        let ui = &self.cutscene_ui;
        let transport = &ui.transport;
        let message = |text: &'static str| div().text_xs().text_color(rgb(MUTED)).child(text);
        if ui.busy.is_some() || transport.trim_active() || transport.mix.open {
            return message("Open controls to continue the current Cutscenes session.");
        }
        let same_project =
            ui.loaded_root == self.output_root() && ui.same_engine(self.backend.studio().as_ref());
        let ready = transport
            .source
            .as_ref()
            .zip(ui.revision.as_ref())
            .filter(|((_, path, _), revision)| same_project && path == &revision.rel);
        let Some(((_, _, plan), revision)) = ready else {
            let scope = scope.clone();
            return message("Load the saved storyboard to browse its shots.").child(
                div().mt_2().child(
                    button("story-dock-load", "Load storyboard", ACCENT).on_click(cx.listener(
                        move |app, _, w, cx| {
                            let ui = &app.cutscene_ui;
                            if scope.current(app, w, cx)
                                && ui.busy.is_none()
                                && !ui.transport.trim_active()
                                && !ui.transport.mix.open
                            {
                                app.refresh_cutscenes(true, cx);
                                cx.notify();
                            }
                        },
                    )),
                ),
            );
        };
        let current = transport.shot();
        let Some(shot) = plan.shots.get(current) else {
            return message("This storyboard has no valid shots.");
        };
        let mut controls = div().flex().items_center().flex_wrap().gap_1();
        for (id, label, index) in [
            ("story-dock-previous", "Previous", current.checked_sub(1)),
            (
                "story-dock-next",
                "Next",
                (current + 1 < plan.shots.len()).then_some(current + 1),
            ),
        ] {
            let Some(index) = index else { continue };
            let scope = scope.clone();
            let revision = Arc::downgrade(revision);
            let plan = Arc::downgrade(plan);
            controls = controls.child(button(id, label, ACCENT).on_click(cx.listener(
                move |app, _, w, cx| {
                    let (Some(revision), Some(plan)) = (revision.upgrade(), plan.upgrade()) else {
                        return;
                    };
                    let ui = &app.cutscene_ui;
                    if !scope.current(app, w, cx)
                        || !ui.current(&revision)
                        || !ui.same_engine(app.backend.studio().as_ref())
                        || ui.loaded_root != app.output_root()
                        || ui.busy.is_some()
                    {
                        return;
                    }
                    if !revision.matches_disk() {
                        app.refresh_cutscenes(true, cx);
                        cx.notify();
                        return;
                    }
                    let transport = &mut app.cutscene_ui.transport;
                    if transport.draft.is_none()
                        && !transport.mix.open
                        && !transport.dragging
                        && transport
                            .source
                            .as_ref()
                            .is_some_and(|(_, _, active)| Arc::ptr_eq(active, &plan))
                        && transport.shot() == current
                        && transport.select_exact_cut(&plan, index)
                    {
                        cx.notify();
                    }
                },
            )));
        }
        let cues: Vec<_> = transport
            .tracks
            .events
            .iter()
            .enumerate()
            .filter(|(_, mark)| {
                mark.lane == tracks::Lane::Voice && plan.audio[mark.index].shot == shot.id
            })
            .collect();
        let focused = cues
            .iter()
            .position(|(event, _)| transport.selected == Some(*event));
        let audio = focused.map(|index| &plan.audio[cues[index].1.index]);
        let cue_label = audio.map(|cue| {
            let name = Path::new(&cue.path)
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            let status = transport.waves.status(&cue.path).map_or_else(
                |reason| reason.to_owned(),
                |peaks| format!("{:.2} s recording", peaks.duration),
            );
            format!("{name} · Cue at {:.3} s · {status}", cue.time)
        });
        let waveform = audio.and_then(|cue| {
            let peaks = transport.waves.status(&cue.path).ok()?;
            let interval = peaks.envelope.len().div_ceil(48);
            Some(div().h(px(28.)).flex().items_center().gap(px(1.)).children(
                peaks.envelope.chunks(interval).map(|samples| {
                    let peak = samples.iter().copied().fold(0.0, f32::max);
                    div().flex_1().h(px(2. + 26. * peak)).bg(rgb(0x57dfaf))
                }),
            ))
        });
        if !cues.is_empty() {
            let mut cue_controls = div().flex().flex_wrap().gap_1();
            for (id, label, index) in [
                (
                    "story-dock-cue-previous",
                    "Previous cue",
                    focused.and_then(|i| i.checked_sub(1)),
                ),
                (
                    "story-dock-cue-next",
                    if focused.is_some() {
                        "Next cue"
                    } else {
                        "Select audio cue"
                    },
                    Some(focused.map_or(0, |i| i + 1)).filter(|&i| i < cues.len()),
                ),
            ] {
                if let Some(index) = index {
                    cue_controls = cue_controls.child(button(id, label, ACCENT).on_click(
                        self.dock_cue_action(
                            scope,
                            revision,
                            DockCueAction::Select(cues[index].0),
                            cx,
                        ),
                    ));
                }
            }
            if let Some(asset) = transport.selected_voice_source() {
                cue_controls = cue_controls.child(
                    button("story-dock-inspect-cue", "Inspect source clip", ACCENT).on_click(
                        self.dock_cue_action(scope, revision, DockCueAction::Inspect(asset), cx),
                    ),
                );
            } else if focused.is_some() {
                cue_controls = cue_controls.child(
                    button("story-dock-refresh-cue", "Refresh source", MUTED).on_click(
                        self.dock_cue_action(scope, revision, DockCueAction::Refresh, cx),
                    ),
                );
            }
            controls = controls.child(
                div()
                    .w_full()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(cue_label.map(|label| {
                        div()
                            .truncate()
                            .text_color(rgb(MUTED))
                            .id("story-dock-cue-status")
                            .tooltip(tip(label.clone()))
                            .child(label)
                    }))
                    .children(waveform)
                    .child(cue_controls),
            );
        }
        let still = div()
            .w_full()
            .h(px(156.))
            .min_w_0()
            .rounded_sm()
            .overflow_hidden()
            .bg(rgb(0x101318))
            .flex()
            .items_center()
            .justify_center()
            .text_xs()
            .text_color(rgb(MUTED));
        let still = match transport.boards.get(current).and_then(Option::as_ref) {
            Some(path) => still.child(
                img(path.clone())
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .with_loading(|| div().child("Loading still").into_any_element())
                    .with_fallback(|| div().child("Still unreadable").into_any_element()),
            ),
            None => still.child("No storyboard still for this shot"),
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .text_xs()
            .child(
                div()
                    .truncate()
                    .text_color(rgb(MUTED))
                    .child(format!("{} · Saved storyboard", plan.title)),
            )
            .child(div().truncate().text_color(rgb(TEXT)).child(format!(
                "{} of {} · {} · Cut at {:.3} s",
                current + 1,
                plan.shots.len(),
                shot.id,
                shot.start,
            )))
            .child(controls)
            .child(still)
    }
    fn dock_cue_action(
        &self,
        scope: &PreviewScope,
        revision: &Arc<Revision>,
        action: DockCueAction,
        cx: &Context<Self>,
    ) -> impl Fn(&gpui::ClickEvent, &mut gpui::Window, &mut gpui::App) + 'static + use<> {
        let scope = scope.clone();
        let revision = Arc::downgrade(revision);
        let transport = &self.cutscene_ui.transport;
        let plan = transport
            .source
            .as_ref()
            .map(|(_, _, plan)| Arc::downgrade(plan));
        let shot = transport.shot();
        let selection = transport.selected;
        let view = cx.entity().downgrade();
        move |_, w, app| {
            let _ = view.update(app, |app, cx| {
                let Some(revision) = revision.upgrade() else {
                    return;
                };
                let ui = &app.cutscene_ui;
                let t = &ui.transport;
                if !scope.current(app, w, cx)
                    || !ui.current(&revision)
                    || !ui.same_engine(app.backend.studio().as_ref())
                    || ui.loaded_root != app.output_root()
                    || ui.busy.is_some()
                    || t.trim_active()
                    || t.mix.open
                    || t.dragging
                    || t.shot() != shot
                    || t.selected != selection
                    || !t.source.as_ref().is_some_and(|(_, _, current)| {
                        plan.as_ref()
                            .is_some_and(|old| old.ptr_eq(&Arc::downgrade(current)))
                    })
                {
                    return;
                }
                if !revision.matches_disk() {
                    app.refresh_cutscenes(true, cx);
                    cx.notify();
                    return;
                }
                let t = &mut app.cutscene_ui.transport;
                if let DockCueAction::Inspect(asset) = &action {
                    if t.selected_voice_source().as_ref() == Some(asset) {
                        t.started = None;
                        app.inspect_saved_capture(vec![asset.clone()], "Cutscene audio cue", cx);
                    }
                    return;
                }
                if let DockCueAction::Select(event) = action {
                    t.select(event);
                }
                if let Some((root, _, plan)) = &t.source {
                    t.waves.refresh = true;
                    t.waves.update(root, plan, cx);
                }
                cx.notify();
            });
        }
    }
}

enum DockCueAction {
    Select(usize),
    Inspect(studio_core::tool_preview::Asset),
    Refresh,
}

impl Transport {
    pub(super) fn repeating(&self) -> bool {
        self.started.is_some_and(|play| play.repeat.is_some())
    }

    fn exact_cut_marker(&self, plan: &CutscenePlan, index: usize) -> Option<usize> {
        let cut = plan.shots.get(index)?.start;
        self.tracks.events.iter().position(|marker| {
            marker.lane == tracks::Lane::Camera && marker.index == index && marker.time == cut
        })
    }

    fn select_exact_cut(&mut self, plan: &CutscenePlan, index: usize) -> bool {
        let Some(marker) = self.exact_cut_marker(plan, index) else {
            return false;
        };
        self.select(marker);
        true
    }

    fn film_action(
        &mut self,
        expected: &Arc<CutscenePlan>,
        expanded: bool,
        action: Action,
        now: Instant,
    ) -> bool {
        if self.draft.is_some()
            || self.mix.open
            || self.dragging
            || self.filmstrip != expanded
            || !self
                .source
                .as_ref()
                .is_some_and(|(_, _, p)| Arc::ptr_eq(p, expected))
        {
            return false;
        }
        let i = match action {
            Action::Toggle => {
                if self.repeating() {
                    self.started = None;
                }
                self.filmstrip = !expanded;
                return true;
            }
            Action::Repeat { shot, playing } => {
                if !expanded || self.shot() != shot || self.repeating() != playing {
                    return false;
                }
                if playing {
                    self.started = None;
                    return true;
                }
                shot
            }
            Action::Jump(i) => i,
        };
        let Some(shot) = expected.shots.get(i) else {
            return false;
        };
        if !expanded {
            // Names mode retains its original first-complete-frame jump.
            self.seek((shot.start * RATE - 1e-8).ceil() as u64);
            return true;
        }
        if !neighbors(self.shot(), expected.shots.len()).contains(&i) {
            return false;
        }
        let Some(marker) = self.exact_cut_marker(expected, i) else {
            return false;
        };
        let start_ms = (shot.start * 1000.).round() as u64;
        let end_ms = (shot.end * 1000.).round() as u64;
        if end_ms <= start_ms {
            return false;
        }
        self.select(marker);
        if matches!(action, Action::Repeat { .. }) {
            self.started = Some(Playback {
                since: now,
                from: shot.start,
                repeat: Some(Loop {
                    start_ms,
                    span_ms: end_ms - start_ms,
                    marker,
                }),
            });
        }
        true
    }
}

impl Transport {
    pub(super) fn shot_strip(
        &self,
        plan: &Arc<CutscenePlan>,
        trigger: Option<usize>,
        epoch: Arc<()>,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let index = self.shot();
        let expanded = self.filmstrip && self.draft.is_none();
        let listener = |action| {
            let plan = plan.clone();
            let epoch = epoch.clone();
            cx.listener(move |app, _: &gpui::ClickEvent, w, cx| {
                if w.is_window_active()
                    && app.editor_visible()
                    && app.cutscene_panel(&epoch)
                    && app.cutscene_ui.transport.film_action(
                        &plan,
                        expanded,
                        action,
                        Instant::now(),
                    )
                {
                    w.focus(&app.focus, cx);
                    cx.notify();
                }
            })
        };
        let mut gutter = div()
            .w(px(tracks::GUTTER))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .text_xs();
        if self.draft.is_some() {
            gutter = gutter.text_color(rgb(TEXT)).child("Shots");
        } else {
            gutter = gutter.child(
                button(
                    "story-filmstrip",
                    if expanded { "Names" } else { "Stills" },
                    ACCENT,
                )
                .px_1()
                .py_1()
                .overflow_hidden()
                .tooltip(tip(if expanded {
                    "Show all shot names"
                } else {
                    "Show neighboring storyboard stills and loop a shot"
                }))
                .when(cfg!(debug_assertions), |b| {
                    b.relative().child(self.target(23))
                })
                .on_click(listener(Action::Toggle)),
            );
        }
        let row = div().flex().items_center().gap_1();
        if expanded {
            let playing = self.repeating();
            let shot = &plan.shots[index];
            gutter = gutter.child(
                button(
                    "story-repeat",
                    if playing { "Pause" } else { "Loop" },
                    if playing { OK } else { ACCENT },
                )
                .px_1()
                .py_1()
                .tooltip(tip(if playing {
                    "Pause and leave the shot loop".to_string()
                } else {
                    format!(
                        "Repeat shot {:02} silently from {:.3} to {:.3} s. Pause or seek to exit.",
                        index + 1,
                        shot.start,
                        shot.end
                    )
                }))
                .when(cfg!(debug_assertions), |b| {
                    b.relative().child(self.target(24))
                })
                .on_click(listener(Action::Repeat {
                    shot: index,
                    playing,
                })),
            );
            let mut stills = div().flex().flex_1().min_w_0().gap_1();
            for (column, i) in neighbors(index, plan.shots.len()).enumerate() {
                let shot = &plan.shots[i];
                let active = i == index;
                let image = div()
                    .w_full()
                    .h(px(43.))
                    .min_w_0()
                    .rounded_sm()
                    .overflow_hidden()
                    .flex()
                    .items_center()
                    .justify_center()
                    .bg(rgb(0x101318))
                    .text_color(rgb(MUTED));
                let source = self.boards.get(i).and_then(Option::as_ref);
                let image = match source {
                    Some(path) => image.child(
                        img(path.clone())
                            .size_full()
                            .object_fit(ObjectFit::Contain)
                            .with_loading(|| div().child("Loading").into_any_element())
                            .with_fallback(|| div().child("Unreadable").into_any_element()),
                    ),
                    None => image.child("No still"),
                };
                let title = format!(
                    "{}{:02}  {}",
                    if trigger == Some(i) { "◆ " } else { "" },
                    i + 1,
                    shot.id
                );
                stills = stills.child(
                    div()
                        .id(("story-still", i))
                        .flex_1()
                        .min_w_0()
                        .overflow_hidden()
                        .flex()
                        .flex_col()
                        .p(px(2.))
                        .rounded_sm()
                        .text_xs()
                        .text_color(rgb(TEXT))
                        .bg(rgb(if active { 0x2759ca } else { 0x30394b }))
                        .cursor_pointer()
                        .hover(|d| d.bg(rgb(0x396ac6)))
                        .tooltip(tip(format!(
                            "{} · Cut {:.3} s · Ends {:.3} s · {}",
                            title,
                            shot.start,
                            shot.end,
                            if source.is_some() {
                                "Storyboard still"
                            } else {
                                "No saved still"
                            }
                        )))
                        .when(cfg!(debug_assertions), |b| {
                            b.relative().child(self.target(25 + column))
                        })
                        .child(image)
                        .child(div().px_1().min_w_0().truncate().child(title))
                        .on_click(listener(Action::Jump(i))),
                );
            }
            return row.child(gutter).child(stills);
        }
        let mut strip = div()
            .flex()
            .gap_1()
            .id("storyboard-shots")
            .flex_1()
            .min_w_0()
            .overflow_x_scroll();
        for (i, shot) in plan.shots.iter().enumerate() {
            let width = ((shot.end - shot.start) / plan.duration) as f32;
            strip = strip.child(
                div()
                    .id(("jump-shot", i))
                    .min_w(px(64.))
                    .w(relative(width))
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .truncate()
                    .cursor_pointer()
                    .text_xs()
                    .bg(rgb(if i == index { 0x2759ca } else { 0x30394b }))
                    .text_color(rgb(TEXT))
                    .hover(|d| d.bg(rgb(0x396ac6)))
                    .child(format!(
                        "{}{:02}    {}",
                        if trigger == Some(i) { "◆ " } else { "" },
                        i + 1,
                        shot.id
                    ))
                    .on_click(listener(Action::Jump(i))),
            );
        }
        row.child(gutter).child(strip)
    }
}
