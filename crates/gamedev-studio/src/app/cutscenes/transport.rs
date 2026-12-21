//! Saved storyboard transport. Silent by default, with opt-in local voice playback.
mod captions;
mod filmstrip;
mod key_lane;
mod mix;
mod tracks;
pub(super) mod trim;
mod waves;
use super::*;
use crate::app::editor::shortcuts::{key, Command};
use gpui::{
    fill, point, relative, size, Bounds, Div, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, Pixels,
};
use std::sync::Arc;
use std::time::Instant;
use std::{cell::Cell, rc::Rc};
use studio_core::cutscene::CutscenePlan;
use tracks::Tracks;

pub(super) const RATE: f64 = 30.0;
const TRIGGER_JUMP: usize = 31;

#[derive(Default)]
pub(super) struct Transport {
    source: Option<(PathBuf, String, Arc<CutscenePlan>)>,
    draft: Option<trim::Draft>,
    mix: mix::Monitor,
    captions: captions::State,
    saved: Option<Arc<str>>,
    notice: Option<String>,
    #[cfg(debug_assertions)]
    targets: [Rc<Cell<Option<Bounds<Pixels>>>>; TRIGGER_JUMP + 1],
    #[cfg(debug_assertions)]
    caption_targets: [Rc<Cell<Option<Bounds<Pixels>>>>; 4],
    boards: Vec<Option<PathBuf>>,
    frame: u64,
    selected: Option<usize>,
    key_lane: key_lane::KeyLane,
    tracks: Arc<Tracks>,
    waves: waves::Waves,
    dragging: bool,
    activation: Option<gpui::Subscription>,
    ruler: Rc<Cell<Option<Bounds<Pixels>>>>,
    started: Option<filmstrip::Playback>,
    filmstrip: bool,
}

fn local_board(root: &Path, p: PathBuf) -> Option<PathBuf> {
    let path = p.canonicalize().ok()?;
    (path == p && path.starts_with(root) && path.is_file()).then_some(path)
}

impl Transport {
    pub(super) fn park_trim(&mut self) -> Option<Self> {
        self.draft.as_ref()?;
        self.cancel_key_drag("park");
        self.captions = captions::State::default();
        self.park_camera_review();
        self.park_cue_review();
        self.mix = mix::Monitor::default();
        self.waves = waves::Waves::default();
        self.activation = None;
        self.dragging = false;
        self.started = None;
        Some(std::mem::take(self))
    }

    pub(super) fn trim_active(&self) -> bool {
        self.draft.is_some()
    }
    pub(super) fn load(&mut self, root: &Path, entry: Option<&ScriptEntry>) {
        if self.editing(root) {
            return;
        }
        let source = entry.filter(|e| e.problems.is_empty()).and_then(|e| {
            let sc = e.script.as_ref()?;
            let plan = cutscene::plan(sc, &e.name).ok()?;
            if plan.shots.is_empty() || !plan.duration.is_finite() || plan.duration <= 0.0 {
                return None;
            }
            let root = root.canonicalize().ok()?;
            let boards = sc
                .shots
                .iter()
                .map(|shot| local_board(&root, storyboard_path(&root, &e.name, shot)))
                .collect();
            Some(((root, e.path.clone(), Arc::new(plan)), boards))
        });
        let Some((id, boards)) = source else {
            *self = Self::default();
            return;
        };
        if self.source.as_ref() != Some(&id) {
            self.notice = self
                .mix
                .open
                .then(|| "Script changed · Voice mix stopped".into());
            self.mix = mix::Monitor::default();
            self.draft = None;
            self.frame = 0;
            self.dragging = false;
            self.ruler.set(None);
            self.started = None;
            self.tracks = Arc::new(Tracks::from_plan(&id.2));
            self.selected = None;
            self.key_lane = Default::default();
            self.filmstrip = false;
            self.waves = waves::Waves::default();
            self.captions = captions::State::default();
            self.source = Some(id);
        }
        let previous = self.saved.clone();
        self.remember();
        if let Some((_, _, plan)) = &self.source {
            self.key_lane.refresh(self.saved.as_ref(), plan);
        }
        if previous != self.saved {
            // Even an edit which projects to the same rounded plan invalidates
            // a loop and the filmstrip controls tied to that revision.
            if self.repeating() {
                self.started = None;
            }
            self.filmstrip = false;
            self.captions = captions::State::default();
        }
        if previous != self.saved && self.mix.open {
            self.mix = mix::Monitor::default();
            self.notice = Some("Script changed · Voice mix stopped".into());
        }
        self.waves.refresh = true;
        self.boards = boards;
    }

    fn last(&self) -> u64 {
        self.source.as_ref().map_or(0, |(_, _, p)| {
            ((p.duration * RATE).ceil() as u64).saturating_sub(1)
        })
    }

    fn solo_target(&self) -> Option<usize> {
        if self.mix.open || self.trim_active() || self.saved.is_none() {
            return None;
        }
        let mark = self
            .selected_event()
            .filter(|mark| mark.lane == tracks::Lane::Voice)?;
        let (_, _, plan) = self.source.as_ref()?;
        self.waves.status(&plan.audio.get(mark.index)?.path).ok()?;
        Some(mark.index)
    }

    fn selected_voice_source(&self) -> Option<studio_core::tool_preview::Asset> {
        let index = self.solo_target()?;
        let (_, _, plan) = self.source.as_ref()?;
        self.waves.review_asset(&plan.audio.get(index)?.path)
    }

    fn position(&self) -> f64 {
        if let Some(p) = self.mix.cursor {
            return p;
        }
        if let Some(key) = self.key_lane.current() {
            return key.time;
        }
        self.selected_event()
            .map_or(self.frame as f64 / RATE, |m| m.time)
    }

    fn shot(&self) -> usize {
        self.source.as_ref().map_or(0, |(_, _, p)| {
            p.shots
                .partition_point(|s| s.start <= self.position())
                .saturating_sub(1)
        })
    }

    fn seek(&mut self, frame: u64) {
        self.mix.cue();
        self.notice = None;
        self.started = None;
        self.dragging = false;
        self.selected = None;
        self.key_lane.selected = None;
        self.frame = frame.min(self.last());
    }

    fn scrub(&mut self, x: f32, y: f32) {
        let Some(bounds) = self.ruler.get() else {
            return;
        };
        let Some((_, _, plan)) = &self.source else {
            return;
        };
        let duration = plan.duration;
        let width = f32::from(bounds.size.width);
        if width <= 0. || !width.is_finite() || !x.is_finite() {
            return;
        }
        let ratio = f64::from(((x - f32::from(bounds.origin.x)) / width).clamp(0., 1.));
        // GPUI reports f32 positions. Undo sub-pixel roundoff at an exact
        // boundary without snapping the rest of a frame to the next shot.
        let frame = ratio * duration * RATE;
        let tolerance = (4. * f64::from(f32::EPSILON) * duration * RATE).min(0.001);
        let local_y = y - f32::from(bounds.origin.y);
        if (self.tracks.height()..self.tracks.height() + mix::peaks::HEIGHT).contains(&local_y)
            && self.inspect_peak(Some(ratio), false)
        {
            self.dragging = true;
            return;
        }
        let hit_tolerance = 5. * duration / f64::from(width);
        if self.key_lane.visible() && !self.mix.open {
            let row = self.tracks.row(tracks::Lane::Camera);
            if let Some(i) = self
                .key_lane
                .hit(local_y - row, ratio * duration, hit_tolerance)
            {
                if self.select_key(i) {
                    self.dragging = true;
                    return;
                }
            }
        }
        if let Some(index) = self.tracks.near(local_y, ratio * duration, hit_tolerance) {
            self.select(index);
        } else {
            self.seek((frame + tolerance).floor() as u64);
        }
        self.dragging = true;
    }

    fn overlap(&self) -> Option<(usize, f64)> {
        let (_, _, plan) = self.source.as_ref()?;
        let index = self.shot() + 1;
        let next = plan.shots.get(index)?;
        let time = self.position();
        (next.blend_in > 0. && time >= next.clip_start && time < next.start)
            .then_some((index, next.start - time))
    }

    fn trigger_card(
        &self,
        cue: &tracks::Trigger<'_>,
        plan: &Arc<CutscenePlan>,
        epoch: Arc<()>,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        use crate::app::perf::tip;
        let line = |id: &'static str, text: String, color: u32| {
            div()
                .id(id)
                .text_xs()
                .text_color(rgb(color))
                .min_w_0()
                .truncate()
                .tooltip(tip(text.clone()))
                .child(text)
        };
        let shot = format!("Shot {:02} · {}", cue.shot_index + 1, cue.shot_id);
        let mut details = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w_0()
            .gap_1()
            .child(line(
                "trigger-name",
                format!("◆ Animator Trigger · {}", cue.parameter),
                tracks::TRIGGER,
            ))
            .child(line(
                "trigger-target",
                format!("Target · {}", cue.target),
                TEXT,
            ))
            .child(line(
                "trigger-time",
                format!("Timeline · {:.3} s", cue.time),
                TEXT,
            ))
            .child(line(
                "trigger-offset",
                format!("+{:.3} s from cut", cue.offset),
                MUTED,
            ));
        if self.shot() != cue.shot_index {
            details = details.child(line(
                "trigger-board",
                format!("Preview · Shot {:02}", self.shot() + 1),
                WARN,
            ));
        }
        let Some(event) = self.selected.filter(|_| !self.trim_active()) else {
            return details.child(line("trigger-draft-shot", shot, ACCENT));
        };
        let plan = plan.clone();
        details.child(
            div().flex().min_w_0().child(
                button("story-trigger-shot", format!("Go to {shot}"), ACCENT)
                    .max_w_full()
                    .truncate()
                    .when(cfg!(debug_assertions), |b| {
                        b.relative().child(self.target(TRIGGER_JUMP))
                    })
                    .tooltip(tip(format!("Select {shot} at its exact cut")))
                    .on_click(cx.listener(move |app, _, w, cx| {
                        if app.editor_visible()
                            && app.cutscene_panel(&epoch)
                            && app.cutscene_ui.transport.find_trigger_shot(&plan, event)
                        {
                            w.focus(&app.focus, cx);
                            cx.notify();
                        }
                    })),
            ),
        )
    }

    fn seek_bar(&self, cx: &mut Context<StudioApp>) -> impl IntoElement {
        let record = self.ruler.clone();
        let (_, _, plan) = self.source.as_ref().unwrap();
        let end = plan.duration;
        let ratio = |time: f64| (time / end).clamp(0., 1.) as f32;
        let cuts: Vec<_> = plan
            .shots
            .iter()
            .skip(1)
            .map(|s| (ratio(s.clip_start), ratio(s.start)))
            .collect();
        let tracks = self.tracks.clone();
        let waves = self.waves.snapshot();
        let selected = self.selected;
        let keys = (self.key_lane.visible() && !self.mix.open && self.draft.is_none())
            .then(|| self.key_lane.clone());
        let bins = self.mix.bins();
        let height = tracks.height()
            + if bins.is_some() {
                mix::peaks::HEIGHT
            } else {
                0.
            };
        let plan = plan.clone();
        let pos = ratio(self.position());
        let seconds = end.ceil() as u32;
        div()
            .id("storyboard-ruler")
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(height))
            .cursor_pointer()
            .child(
                gpui::canvas(
                    |_, _, _| {},
                    move |b: Bounds<Pixels>, _, w, _| {
                        record.set(Some(b));
                        let width = f32::from(b.size.width);
                        if width < 2. {
                            return;
                        }
                        let bar = |x: f32, y: f32, dx: f32, dy: f32, color| {
                            let x = x.clamp(0., width);
                            fill(
                                Bounds::new(
                                    point(b.origin.x + px(x), b.origin.y + px(y)),
                                    size(px(dx.min(width - x).max(0.)), px(dy)),
                                ),
                                rgb(color),
                            )
                        };
                        w.paint_quad(bar(0., 0., width, height, 0x131922));
                        w.paint_quad(bar(0., 9., width, 11., 0x35435b));
                        w.paint_quad(bar(0., 9., width * pos, 11., 0x3464cc));
                        let step = (end * 9.0 / f64::from(width)).ceil().max(1.) as usize;
                        for second in (0..seconds).step_by(step).take(512) {
                            let x = (f64::from(second) / end) as f32 * width;
                            let height = if second % 5 == 0 { 7. } else { 4. };
                            w.paint_quad(bar(x, 8. - height, 1., height, 0x8796ac));
                        }
                        for &(start, cut) in &cuts {
                            if start < cut {
                                w.paint_quad(bar(
                                    start * width,
                                    9.,
                                    (cut - start) * width,
                                    11.,
                                    0xc48a41,
                                ));
                            }
                            w.paint_quad(bar(cut * width, 6., 1., 16., 0xaabdda));
                        }
                        tracks.paint(&plan, &waves, selected, width, |x, y, dx, dy, color| {
                            if dx > 0. {
                                w.paint_quad(bar(x, y, dx, dy, color));
                            }
                        });
                        if let Some(keys) = &keys {
                            let y = tracks.row(tracks::Lane::Camera);
                            keys.paint(width, end, |x, oy, dx, dy, color| {
                                w.paint_quad(bar(x, y + oy, dx, dy, color));
                            });
                        }
                        if let Some(bins) = &bins {
                            let y = tracks.height() + 1.;
                            let h = mix::peaks::HEIGHT - 2.;
                            let dx = width / bins.len() as f32;
                            w.paint_quad(bar(0., y, width, h, 0x1b2736));
                            for (i, sample) in bins.iter().enumerate() {
                                let Some(sample) = sample else { continue };
                                let level = sample.magnitude();
                                let dy = (h * 0.8 * level).clamp(1., h);
                                let color = if level > 1. { 0xf57870 } else { 0x7eafff };
                                w.paint_quad(bar(
                                    i as f32 * dx,
                                    y + h - dy,
                                    dx - (dx * 0.2).min(1.),
                                    dy,
                                    color,
                                ));
                            }
                            w.paint_quad(bar(0., y + h * 0.2, width, 1., 0x627377));
                        }
                        let x = (width * pos).min(width - 2.);
                        w.paint_quad(bar(x, 1., 2., height - 1., 0xe5efff));
                        w.paint_quad(bar((x - 3.).max(0.), 0., 8., 5., 0xe5efff));
                    },
                )
                .absolute()
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, ev: &MouseDownEvent, w, cx| {
                    if s.storyboard_trim_armed()
                        || s.palette_open
                        || s.tab != crate::app::Tab::Cutscenes
                    {
                        return;
                    }
                    w.focus(&s.focus, cx);
                    s.cutscene_ui.transport.activation =
                        Some(cx.observe_window_activation(w, |s, w, _| {
                            if !w.is_window_active() {
                                s.cancel_storyboard_drag();
                            }
                        }));
                    s.cutscene_ui
                        .transport
                        .scrub(ev.position.x.into(), ev.position.y.into());
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
            .on_mouse_move(cx.listener(|s, ev: &MouseMoveEvent, _, cx| {
                let t = &mut s.cutscene_ui.transport;
                if !t.dragging {
                    return;
                }
                if s.palette_open || ev.pressed_button != Some(MouseButton::Left) {
                    t.dragging = false;
                    return;
                }
                t.scrub(ev.position.x.into(), ev.position.y.into());
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, ev: &MouseUpEvent, _, cx| {
                    s.finish_scrub(ev.position.x.into(), ev.position.y.into(), cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, ev: &MouseUpEvent, _, cx| {
                    s.finish_scrub(ev.position.x.into(), ev.position.y.into(), cx);
                }),
            )
    }

    fn drive(&mut self, action: Command, now: Instant) {
        if self.source.is_none() || self.draft.is_some() {
            return;
        }
        self.dragging = false;
        match action {
            Command::PreviewPlayback if self.mix.open => {
                if self.mix.solo.is_none()
                    && !self.mix.playing()
                    && self.mix.at_end(self.position())
                {
                    self.seek(0);
                }
                self.mix.toggle();
                self.sync_voice_frame();
            }
            Command::PreviewPlayback => {
                if self.started.take().is_none() {
                    if self.frame >= self.last() {
                        self.seek(0);
                    }
                    self.started = Some(filmstrip::Playback::whole(now, self.position()));
                }
            }
            Command::Branch(next) => self.seek(if next {
                ((self.position() * RATE + 1e-8).floor() as u64).saturating_add(1)
            } else {
                ((self.position() * RATE - 1e-8).ceil() as u64).saturating_sub(1)
            }),
            Command::Row(previous) => self.step_event(previous),
            _ => {}
        }
    }

    fn tick(&mut self, now: Instant) -> bool {
        if self.mix.playing() {
            return self.audio_tick(now);
        }
        let Some(play) = self.started else {
            return false;
        };
        if let Some((next, marker)) = play.loop_position(now) {
            let changed = self.frame != next || self.selected != marker;
            self.frame = next;
            self.selected = marker;
            return changed;
        }
        let elapsed = now.saturating_duration_since(play.since).as_secs_f64();
        let next = ((play.from + elapsed) * RATE + 1e-8).floor() as u64;
        if next > self.last() {
            self.started = None;
        }
        let before = self.frame;
        self.frame = next.min(self.last());
        if before != self.frame {
            self.selected = None;
            self.key_lane.selected = None;
        }
        self.started.is_none() || before != self.frame
    }
}

impl StudioApp {
    fn finish_scrub(&mut self, x: f32, y: f32, cx: &mut Context<Self>) {
        let t = &mut self.cutscene_ui.transport;
        if t.dragging {
            if !self.palette_open && self.tab == crate::app::Tab::Cutscenes {
                t.scrub(x, y);
            }
            t.dragging = false;
            cx.notify();
        }
    }
    pub(in crate::app) fn cancel_storyboard_drag(&mut self) {
        self.cutscene_ui.transport.cancel_key_drag("panel-exit");
        self.cutscene_ui.transport.dragging = false;
    }
    #[cfg(debug_assertions)]
    pub(in crate::app) fn storyboard_ruler(&self) -> (Option<Bounds<Pixels>>, bool, bool) {
        let t = &self.cutscene_ui.transport;
        (
            t.ruler.get().map(|mut b| {
                b.size.height = px(tracks::RULER);
                b
            }),
            t.dragging,
            t.overlap().is_some(),
        )
    }
    #[cfg(debug_assertions)]
    pub(in crate::app) fn storyboard_event(
        &self,
    ) -> (Option<&'static str>, f64, usize, Option<Pixels>) {
        let t = &self.cutscene_ui.transport;
        let ready = t.source.as_ref().map_or(0, |(_, _, p)| {
            p.audio
                .iter()
                .filter(|a| t.waves.status(&a.path).is_ok())
                .count()
        });
        let voice = t
            .tracks
            .events
            .iter()
            .find(|m| m.lane == tracks::Lane::Voice)
            .and_then(|m| Some(t.ruler.get()?.origin.y + px(t.tracks.row(m.lane) + 8.)));
        (
            t.selected_event().map(|m| m.style().0),
            t.position(),
            ready,
            voice,
        )
    }
    pub(in crate::app) fn storyboard_command(&mut self, command: Command) {
        self.cutscene_ui.transport.drive(command, Instant::now());
    }
    pub(in crate::app) fn tick_storyboard(&mut self, active: bool, cx: &mut Context<Self>) {
        let same_project = self.cutscene_ui.loaded_root == self.output_root()
            && self.cutscene_ui.same_engine(self.backend.studio().as_ref());
        let active = active && same_project;
        let state = &mut self.cutscene_ui.transport;
        if state.retain_voice_owner(same_project) {
            cx.notify();
        }
        if active {
            state.mix.tick(Instant::now(), cx);
        }
        if !active {
            state.pause_voice();
            state.dragging = false;
            let cancelled = state.cancel_key_drag("inactive");
            if state.started.take().is_some() || cancelled {
                cx.notify();
            }
        } else if state.tick(Instant::now()) {
            cx.notify();
        }
    }
    #[cfg(debug_assertions)]
    pub(in crate::app) fn storyboard_position(&self) -> (u64, usize, bool, bool) {
        let t = &self.cutscene_ui.transport;
        (
            t.frame,
            t.shot(),
            t.started.is_some(),
            t.boards.get(t.shot()).is_some_and(Option::is_some),
        )
    }

    #[cfg(debug_assertions)]
    pub(in crate::app) fn storyboard_trigger(
        &self,
    ) -> Option<(usize, String, String, String, f64, f64)> {
        let t = &self.cutscene_ui.transport;
        let cue = t.selected_event()?.trigger(&t.source.as_ref()?.2)?;
        Some((
            cue.shot_index,
            cue.shot_id.into(),
            cue.target.into(),
            cue.parameter.into(),
            cue.time,
            cue.offset,
        ))
    }

    #[cfg(debug_assertions)]
    pub(in crate::app) fn storyboard_trigger_jump(&self) -> Option<Bounds<Pixels>> {
        let t = &self.cutscene_ui.transport;
        t.selected_event()?.trigger(&t.source.as_ref()?.2)?;
        if t.trim_active() {
            return None;
        }
        t.targets[TRIGGER_JUMP].get()
    }

    pub(super) fn storyboard_transport(&mut self, cx: &mut Context<Self>) -> Div {
        #[cfg(debug_assertions)]
        {
            self.cutscene_ui.transport.targets[TRIGGER_JUMP].set(None);
            for target in &self.cutscene_ui.transport.caption_targets {
                target.set(None);
            }
        }
        let epoch = self.cutscene_ui.epoch.clone();
        let can_preview = self.editor_visible();
        let revision = self.cutscene_ui.revision.clone();
        let t = &mut self.cutscene_ui.transport;
        let Some((root, _, plan)) = &t.source else {
            return div();
        };
        if let Some(panel) = t.camera_panel(cx) {
            return panel;
        }
        t.waves.update(root, plan, cx);
        let index = t.shot();
        let shot = &plan.shots[index];
        let running = t.started.is_some() || t.mix.playing();
        let inspection = t.mix.inspection(plan);
        let trigger = t.selected_event().and_then(|m| m.trigger(plan));
        let camera_key = t.key_lane.current();
        let show_cc = can_preview
            && camera_key.is_none()
            && trigger.is_none()
            && inspection.is_none()
            && !t.mix.open
            && plan.signals.iter().any(|s| s.kind == "line");
        let mut details = if let Some(mark) = camera_key {
            t.key_card(plan, mark, cx)
        } else if let Some(cue) = &trigger {
            t.trigger_card(cue, plan, epoch.clone(), cx)
        } else {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .flex()
                        .min_w_0()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .text_color(rgb(ACCENT))
                                .text_xs()
                                .min_w_0()
                                .flex_1()
                                .truncate()
                                .child(format!(
                                    "SHOT {:02} / {:02}    ·    {}",
                                    index + 1,
                                    plan.shots.len(),
                                    shot.camera.preset.name()
                                )),
                        )
                        .when(show_cc, |d| d.child(t.subtitle_toggle(cx))),
                )
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(TEXT))
                        .truncate()
                        .child(shot.id.clone()),
                )
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "{:.2} – {:.2} s   ·   {:.0}° FOV",
                    shot.start, shot.end, shot.camera.fov
                )))
                .child(div().text_xs().text_color(rgb(TEXT)).child(
                    inspection.clone().unwrap_or_else(|| {
                        t.selected_event()
                            .map_or_else(|| shot.description.clone(), |m| m.details(plan, &t.waves))
                    }),
                ))
        };
        if let Some(line) = plan
            .audio
            .iter()
            .filter(|a| {
                inspection.is_none()
                    && camera_key.is_none()
                    && t.mix.solo.is_none()
                    && t.selected.is_none()
                    && a.shot == shot.id
                    && a.time <= t.position()
            })
            .max_by(|a, b| a.time.total_cmp(&b.time))
        {
            details = details.child(chip(format!("Voice cue   {}", line.line), OK));
        }
        if show_cc {
            if let Some(card) = t.caption_card(plan, cx) {
                details = card;
            }
        }
        if let Some(index) = t.solo_target().filter(|_| can_preview) {
            let plan = plan.clone();
            let mut cue_actions = div().flex().flex_wrap().gap_1().child(
                button("story-solo-cue", "Solo cue", ACCENT).on_click(
                    cx.listener({
                        let plan = plan.clone();
                        move |s, _, w, cx| {
                            w.focus(&s.focus, cx);
                            s.open_story_mix(Some((index, &plan)), w, cx);
                        }
                    }),
                ),
            );
            if let Some((asset, revision)) = t.selected_voice_source().zip(revision) {
                let epoch = epoch.clone();
                let selected = t.selected;
                cue_actions = cue_actions.child(
                    button("story-review-voice", "Inspect source clip", ACCENT)
                        .tooltip(crate::app::perf::tip(
                            "Review the waveform and audition the saved source beside Scene",
                        ))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            let transport = &s.cutscene_ui.transport;
                            if !w.is_window_active() || !s.editor_unobstructed()
                                || !s.cutscene_panel(&epoch)
                                || !s.cutscene_ui.current(&revision)
                                || transport.selected != selected
                                || !transport.source.as_ref().is_some_and(|(_, _, now)| {
                                    Arc::ptr_eq(now, &plan)
                                })
                                || transport.selected_voice_source().as_ref() != Some(&asset)
                            {
                                return;
                            }
                            if !revision.matches_disk() {
                                s.refresh_cutscenes(true, cx);
                                cx.notify();
                                return;
                            }
                            s.cutscene_ui.transport.started = None;
                            w.focus(&s.focus, cx);
                            s.inspect_saved_capture(vec![asset.clone()], "Cutscene audio cue", cx);
                        })),
                );
            }
            details = details.child(cue_actions);
        }
        let board = div()
            .w(relative(0.52))
            .min_w_0()
            .h(px(142.))
            .rounded_md()
            .overflow_hidden()
            .bg(rgb(0x101318))
            .flex()
            .items_center()
            .justify_center();
        let board = if let Some(path) = &t.boards[index] {
            board.child(img(path.clone()).size_full().object_fit(ObjectFit::Contain))
        } else {
            board.child(
                div()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("No storyboard for this shot"),
            )
        };
        let mut controls = div().flex().flex_wrap().items_center().gap_2();
        for (id, cmd, name) in [
            ("prev-story-frame", Command::Branch(false), "Previous"),
            (
                "play-story",
                Command::PreviewPlayback,
                if running {
                    "Pause"
                } else if t.mix.checking() {
                    "Checking"
                } else if t.mix.open {
                    t.mix.play_label()
                } else {
                    "Play"
                },
            ),
            ("next-story-frame", Command::Branch(true), "Next"),
        ] {
            controls = controls.child(
                button(
                    id,
                    format!("{name}  {}", key(cmd)),
                    if cmd == Command::PreviewPlayback {
                        ACCENT
                    } else {
                        MUTED
                    },
                )
                .when(
                    cmd == Command::PreviewPlayback && t.mix.open && !t.mix.playable(),
                    |d| d.opacity(0.45).cursor_default(),
                )
                .when(
                    cmd != Command::PreviewPlayback || !t.mix.open || t.mix.playable(),
                    |d| {
                        d.on_click(cx.listener(move |s, _, w, cx| {
                            w.focus(&s.focus, cx);
                            s.editor_command(cmd, cx);
                            cx.notify()
                        }))
                    },
                ),
            );
        }
        controls =
            controls
                .child(div().flex_1())
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "{:.3} / {:.3} s    ·    Frame {}",
                    t.position(),
                    plan.duration,
                    t.frame + 1
                )));
        let mut event_bar = div()
            .flex()
            .items_center()
            .gap_1()
            .text_xs()
            .text_color(rgb(MUTED));
        for (id, previous) in [("prev-cue", true), ("next-cue", false)] {
            let cmd = Command::Row(previous);
            let enabled = t
                .tracks
                .adjacent(t.selected, t.position(), previous)
                .is_some();
            let name = if previous { "Prev cue" } else { "Next cue" };
            event_bar = event_bar.child(
                button(
                    id,
                    format!("{name}  {}", key(cmd)),
                    if enabled { ACCENT } else { MUTED },
                )
                .when(enabled, |d| {
                    d.on_click(cx.listener(move |s, _, w, cx| {
                        w.focus(&s.focus, cx);
                        s.editor_command(cmd, cx);
                        cx.notify();
                    }))
                })
                .when(!enabled, |d| d.opacity(0.55).cursor_default()),
            );
        }
        if let Some(m) = t.selected_event() {
            let (label, color, title) = if let Some(cue) = &trigger {
                ("◆ Trigger", tracks::TRIGGER, cue.parameter.to_owned())
            } else {
                let (label, color) = m.style();
                (label, color, m.title(plan))
            };
            event_bar = event_bar
                .when(trigger.is_some(), |d| d.flex_wrap())
                .child(
                    div()
                        .text_color(rgb(color))
                        .child(format!("{label}  {:.3} s", m.time)),
                )
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_color(rgb(TEXT))
                        .child(title),
                );
        } else if camera_key.is_some() {
            event_bar = event_bar.child(
                div()
                    .min_w_0()
                    .flex_1()
                    .truncate()
                    .text_color(rgb(TEXT))
                    .child("Edit key opens this script key · Board is a still"),
            );
        } else if let Some((next, remaining)) = t.overlap() {
            event_bar = event_bar.child(div().text_color(rgb(0xf0b869)).child(format!(
                "Blend into shot {:02} · {:.2} s to cut",
                next + 1,
                remaining
            )));
        } else {
            let missing = plan
                .audio
                .iter()
                .filter(|a| t.waves.status(&a.path).is_err())
                .count();
            event_bar = event_bar.child(if t.mix.playable() {
                "Click a peak · Red exceeds 0 dBFS".to_owned()
            } else if missing > 0 {
                format!("{missing} unavailable · Select an audio cue for details")
            } else if t.key_lane.visible() && !t.mix.open {
                "Select a square in the Camera lane to inspect a key".to_owned()
            } else {
                "Drag to scrub · Select a marker for details".to_owned()
            });
        }
        let commands = if t.draft.is_some() {
            t.trim_controls(cx)
        } else {
            div()
                .flex()
                .flex_col()
                .gap_2()
                .child(if t.mix.open {
                    event_bar
                } else {
                    t.edit_cue(event_bar, cx)
                })
                .child(controls)
        };
        div()
            .flex()
            .flex_col()
            .bg(rgb(PANEL))
            .rounded_md()
            .p_2()
            .gap_2()
            .mb_2()
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(section("STORYBOARD TIMELINE"))
                    .child(if t.draft.is_some() {
                        chip("Timing draft · Local only · 30 fps", ACCENT)
                    } else if t.mix.open {
                        chip(t.mix.label(), ACCENT)
                    } else if t.repeating() {
                        chip(
                            format!("Looping shot {:02} · Saved stills · Silent", index + 1),
                            ACCENT,
                        )
                    } else {
                        chip("Saved script   ·   30 fps   ·   Silent", MUTED)
                    })
                    .when(t.draft.is_none(), |d| {
                        d.child(div().flex_1())
                            .when(!t.mix.open, |d| d.child(t.camera_button(cx)))
                            .when_some(t.mix.output_button(cx), |d, output| d.child(output))
                            .when(!plan.audio.is_empty(), |d| d.child(t.mix_button(cx)))
                    }),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(board)
                    .child(details),
            )
            .when_some(t.mix.output_options(cx), |d, options| d.child(options))
            .child(if t.mix.open {
                t.mix.status(plan, cx)
            } else {
                t.shot_strip(
                    plan,
                    trigger.as_ref().map(|t| t.shot_index),
                    self.cutscene_ui.epoch.clone(),
                    cx,
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(t.tracks.labels(plan).when(t.mix.playable(), |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .h(px(mix::peaks::HEIGHT))
                                .text_color(rgb(0x7eafff))
                                .child("Mix peak"),
                        )
                    }))
                    .child(t.seek_bar(cx)),
            )
            .child(commands)
            .when_some(t.notice.clone(), |d, text| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(rgb(if text.starts_with("Saved") { OK } else { WARN }))
                        .child(text),
                )
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;
    fn timeline() -> Transport {
        let sc = cutscene::parse(&TEMPLATE.replace("NAME", "test")).unwrap();
        let plan = cutscene::plan(&sc, "test").unwrap();
        Transport {
            source: Some((".".into(), "test.toml".into(), Arc::new(plan))),
            boards: vec![None, None],
            ..Default::default()
        }
    }
    #[test]
    fn scrubbing_pauses_clamps_and_reports_the_saved_blend_before_the_cut() {
        let mut t = timeline();
        t.ruler.set(Some(Bounds::new(
            point(px(20.), px(10.)),
            size(px(700.), px(26.)),
        )));
        t.drive(Command::PreviewPlayback, Instant::now());
        t.scrub(370., 10.);
        assert_eq!((t.frame, t.shot(), t.overlap()), (105, 0, Some((1, 0.5))));
        assert!(t.started.is_none() && t.dragging);
        t.scrub(419.99, 10.);
        assert_eq!((t.frame, t.shot()), (119, 0));
        t.scrub(420., 10.);
        assert_eq!((t.frame, t.shot(), t.overlap()), (120, 1, None));
        t.scrub(920., 10.);
        assert_eq!(t.frame, 209);
        t.scrub(-40., 10.);
        assert_eq!(t.frame, 0);
        t.scrub(f32::NAN, 10.);
        t.ruler.set(None);
        t.scrub(500., 10.);
        assert_eq!(t.frame, 0);
        t.drive(Command::Branch(true), Instant::now());
        assert_eq!((t.frame, t.dragging), (1, false));
    }
    #[test]
    fn signed_steps_clamp_and_stop_at_the_last_displayable_frame() {
        let mut t = timeline();
        let now = Instant::now();
        t.drive(Command::Branch(false), now);
        assert_eq!(t.frame, 0);
        t.drive(Command::PreviewPlayback, now);
        assert!(t.tick(now + Duration::from_millis(3980)));
        assert_eq!((t.frame, t.shot()), (119, 0));
        t.drive(Command::Branch(true), now);
        assert_eq!((t.frame, t.shot(), t.started.is_none()), (120, 1, true));
        t.drive(Command::PreviewPlayback, now);
        assert!(t.tick(now + Duration::from_secs(5)));
        assert_eq!((t.frame, t.last(), t.started.is_none()), (209, 209, true));
        t.drive(Command::PreviewPlayback, now);
        assert_eq!(t.frame, 0);
    }
    #[test]
    fn empty_and_changed_scripts_cannot_keep_a_playing_clock() {
        let mut t = timeline();
        t.drive(Command::PreviewPlayback, Instant::now());
        t.load(Path::new("."), None);
        t.drive(Command::PreviewPlayback, Instant::now());
        assert!(t.source.is_none() && t.started.is_none());
    }
}
