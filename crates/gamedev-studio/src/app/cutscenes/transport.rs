//! Timing preview of saved shot plans. No bridge, generation or audio calls.
use super::*;
use crate::app::editor::shortcuts::{key, Command};
use gpui::{
    fill, point, relative, size, Bounds, Div, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, ObjectFit, Pixels,
};
use std::time::Instant;
use std::{cell::Cell, rc::Rc};
use studio_core::cutscene::CutscenePlan;

const RATE: f64 = 30.0;

#[derive(Default)]
pub(super) struct Transport {
    source: Option<(PathBuf, String, CutscenePlan)>,
    boards: Vec<Option<PathBuf>>,
    frame: u64,
    dragging: bool,
    activation: Option<gpui::Subscription>,
    ruler: Rc<Cell<Option<Bounds<Pixels>>>>,
    started: Option<(Instant, u64)>,
}

fn local_board(root: &Path, p: PathBuf) -> Option<PathBuf> {
    let path = p.canonicalize().ok()?;
    (path == p && path.starts_with(root) && path.is_file()).then_some(path)
}

impl Transport {
    pub(super) fn load(&mut self, root: &Path, entry: Option<&ScriptEntry>) {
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
            Some(((root, e.path.clone(), plan), boards))
        });
        let Some((id, boards)) = source else {
            *self = Self::default();
            return;
        };
        if self.source.as_ref() != Some(&id) {
            self.frame = 0;
            self.dragging = false;
            self.ruler.set(None);
            self.started = None;
            self.source = Some(id);
        }
        self.boards = boards;
    }

    fn last(&self) -> u64 {
        self.source.as_ref().map_or(0, |(_, _, p)| {
            ((p.duration * RATE).ceil() as u64).saturating_sub(1)
        })
    }

    fn position(&self) -> f64 {
        self.frame as f64 / RATE
    }

    fn shot(&self) -> usize {
        self.source.as_ref().map_or(0, |(_, _, p)| {
            p.shots
                .partition_point(|s| s.start <= self.position())
                .saturating_sub(1)
        })
    }

    fn seek(&mut self, frame: u64) {
        self.started = None;
        self.dragging = false;
        self.frame = frame.min(self.last());
    }

    fn scrub(&mut self, x: f32) {
        let Some(bounds) = self.ruler.get() else {
            return;
        };
        let Some((_, _, plan)) = &self.source else {
            return;
        };
        let width = f32::from(bounds.size.width);
        if width <= 0. || !width.is_finite() || !x.is_finite() {
            return;
        }
        let ratio = f64::from(((x - f32::from(bounds.origin.x)) / width).clamp(0., 1.));
        // GPUI reports f32 positions. Undo sub-pixel roundoff at an exact
        // boundary without snapping the rest of a frame to the next shot.
        let frame = ratio * plan.duration * RATE;
        let tolerance = (4. * f64::from(f32::EPSILON) * plan.duration * RATE).min(0.001);
        self.seek((frame + tolerance).floor() as u64);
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
        let cues: Vec<_> = plan.audio.iter().map(|a| ratio(a.time)).collect();
        let pos = ratio(self.position());
        let seconds = end.ceil() as u32;
        div()
            .id("storyboard-ruler")
            .relative()
            .w_full()
            .h(px(26.))
            .flex_none()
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
                        w.paint_quad(bar(0., 0., width, 26., 0x131922));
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
                        for &at in &cues {
                            w.paint_quad(bar(at * width, 21., 3., 4., 0x57dfaf));
                        }
                        let x = (width * pos).min(width - 2.);
                        w.paint_quad(bar(x, 1., 2., 24., 0xe5efff));
                        w.paint_quad(bar((x - 3.).max(0.), 0., 8., 5., 0xe5efff));
                    },
                )
                .absolute()
                .size_full(),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|s, ev: &MouseDownEvent, w, cx| {
                    if s.palette_open || s.tab != crate::app::Tab::Cutscenes {
                        return;
                    }
                    w.focus(&s.focus, cx);
                    s.cutscene_ui.transport.activation =
                        Some(cx.observe_window_activation(w, |s, w, _| {
                            if !w.is_window_active() {
                                s.cancel_storyboard_drag();
                            }
                        }));
                    s.cutscene_ui.transport.scrub(ev.position.x.into());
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
                t.scrub(ev.position.x.into());
                cx.notify();
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|s, ev: &MouseUpEvent, _, cx| {
                    s.finish_scrub(ev.position.x.into(), cx);
                }),
            )
            .on_mouse_up_out(
                MouseButton::Left,
                cx.listener(|s, ev: &MouseUpEvent, _, cx| {
                    s.finish_scrub(ev.position.x.into(), cx);
                }),
            )
    }

    fn drive(&mut self, action: Command, now: Instant) {
        if self.source.is_none() {
            return;
        }
        self.dragging = false;
        match action {
            Command::PreviewPlayback => {
                if self.started.take().is_none() {
                    if self.frame >= self.last() {
                        self.frame = 0;
                    }
                    self.started = Some((now, self.frame));
                }
            }
            Command::Branch(next) => self.seek(if next {
                self.frame.saturating_add(1)
            } else {
                self.frame.saturating_sub(1)
            }),
            _ => {}
        }
    }

    fn tick(&mut self, now: Instant) -> bool {
        let Some((start, frame)) = self.started else {
            return false;
        };
        let next = frame.saturating_add(
            (now.saturating_duration_since(start).as_secs_f64() * RATE).floor() as u64,
        );
        if next > self.last() {
            self.started = None;
        }
        let before = self.frame;
        self.frame = next.min(self.last());
        self.started.is_none() || before != self.frame
    }
}

impl StudioApp {
    fn finish_scrub(&mut self, x: f32, cx: &mut Context<Self>) {
        let t = &mut self.cutscene_ui.transport;
        if t.dragging {
            if !self.palette_open && self.tab == crate::app::Tab::Cutscenes {
                t.scrub(x);
            }
            t.dragging = false;
            cx.notify();
        }
    }
    pub(in crate::app) fn cancel_storyboard_drag(&mut self) {
        self.cutscene_ui.transport.dragging = false;
    }
    #[cfg(debug_assertions)]
    pub(in crate::app) fn storyboard_ruler(&self) -> (Option<Bounds<Pixels>>, bool, bool) {
        let t = &self.cutscene_ui.transport;
        (t.ruler.get(), t.dragging, t.overlap().is_some())
    }
    pub(in crate::app) fn storyboard_command(&mut self, command: Command) {
        self.cutscene_ui.transport.drive(command, Instant::now());
    }
    pub(in crate::app) fn tick_storyboard(&mut self, active: bool, cx: &mut Context<Self>) {
        let state = &mut self.cutscene_ui.transport;
        if !active {
            state.dragging = false;
            if state.started.take().is_some() {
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

    pub(super) fn storyboard_transport(&self, cx: &mut Context<Self>) -> Div {
        let t = &self.cutscene_ui.transport;
        let Some((_, _, plan)) = &t.source else {
            return div();
        };
        let index = t.shot();
        let shot = &plan.shots[index];
        let running = t.started.is_some();
        let mut details = div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .flex_1()
            .child(div().text_color(rgb(ACCENT)).text_xs().child(format!(
                "SHOT {:02} / {:02}    ·    {}",
                index + 1,
                plan.shots.len(),
                shot.camera.preset.name()
            )))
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
            .child(
                div()
                    .text_xs()
                    .text_color(rgb(TEXT))
                    .child(shot.description.clone()),
            );
        if let Some(line) = plan
            .audio
            .iter()
            .filter(|a| a.shot == shot.id && a.time <= t.position())
            .max_by(|a, b| a.time.total_cmp(&b.time))
        {
            details = details.child(chip(format!("Voice cue   {}", line.line), OK));
        }
        let board = div()
            .w(relative(0.52))
            .min_w_0()
            .h(px(168.))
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
        let mut strip = div()
            .flex()
            .gap_1()
            .id("storyboard-shots")
            .overflow_x_scroll();
        for (i, shot) in plan.shots.iter().enumerate() {
            let start = (shot.start * RATE - 1e-8).ceil() as u64;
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
                    .child(format!("{:02}    {}", i + 1, shot.id))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        w.focus(&s.focus, cx);
                        s.cutscene_ui.transport.seek(start);
                        cx.notify()
                    })),
            );
        }
        let mut controls = div().flex().flex_wrap().items_center().gap_2();
        for (id, cmd, name) in [
            ("prev-story-frame", Command::Branch(false), "Previous"),
            (
                "play-story",
                Command::PreviewPlayback,
                if running { "Pause" } else { "Play" },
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
                .on_click(cx.listener(move |s, _, w, cx| {
                    w.focus(&s.focus, cx);
                    s.editor_command(cmd, cx);
                    cx.notify()
                })),
            );
        }
        controls =
            controls
                .child(div().flex_1())
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "{:.2} / {:.2} s    ·    Frame {}",
                    t.position(),
                    plan.duration,
                    t.frame + 1
                )));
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
                    .items_center()
                    .gap_2()
                    .child(section("STORYBOARD TIMELINE"))
                    .child(chip("Saved script   ·   30 fps   ·   Silent", MUTED)),
            )
            .child(
                div()
                    .flex()
                    .gap_3()
                    .items_center()
                    .child(board)
                    .child(details),
            )
            .child(strip)
            .child(t.seek_bar(cx))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child("Drag to scrub")
                    .when(plan.shots.iter().any(|s| s.blend_in > 0.), |d| {
                        d.child(div().text_color(rgb(0xf0b869)).child("Blend"))
                    })
                    .when(!plan.audio.is_empty(), |d| {
                        d.child(div().text_color(rgb(0x57dfaf)).child("Voice cue"))
                    })
                    .child(div().flex_1())
                    .when_some(t.overlap(), |d, (next, remaining)| {
                        d.child(div().text_color(rgb(0xf0b869)).child(format!(
                            "Into shot {:02} · {:.2} s to cut",
                            next + 1,
                            remaining
                        )))
                    }),
            )
            .child(controls)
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
            source: Some((".".into(), "test.toml".into(), plan)),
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
        t.scrub(370.);
        assert_eq!((t.frame, t.shot(), t.overlap()), (105, 0, Some((1, 0.5))));
        assert!(t.started.is_none() && t.dragging);
        t.scrub(419.99);
        assert_eq!((t.frame, t.shot()), (119, 0));
        t.scrub(420.);
        assert_eq!((t.frame, t.shot(), t.overlap()), (120, 1, None));
        t.scrub(920.);
        assert_eq!(t.frame, 209);
        t.scrub(-40.);
        assert_eq!(t.frame, 0);
        t.scrub(f32::NAN);
        t.ruler.set(None);
        t.scrub(500.);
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
