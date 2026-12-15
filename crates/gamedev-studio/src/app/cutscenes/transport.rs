//! Timing preview of saved shot plans. No bridge, generation or audio calls.
use super::*;
use crate::app::editor::shortcuts::{key, Command};
use gpui::{relative, Div, ObjectFit};
use std::time::Instant;
use studio_core::cutscene::CutscenePlan;

const RATE: f64 = 30.0;

#[derive(Default)]
pub(super) struct Transport {
    source: Option<(PathBuf, String, CutscenePlan)>,
    boards: Vec<Option<PathBuf>>,
    frame: u64,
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
        self.frame = frame.min(self.last());
    }

    fn drive(&mut self, action: Command, now: Instant) {
        if self.source.is_none() {
            return;
        }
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
    pub(in crate::app) fn storyboard_command(&mut self, command: Command) {
        self.cutscene_ui.transport.drive(command, Instant::now());
    }
    pub(in crate::app) fn tick_storyboard(&mut self, active: bool, cx: &mut Context<Self>) {
        let state = &mut self.cutscene_ui.transport;
        if !active {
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
            .child(
                div().w_full().h(px(4.)).bg(rgb(PANEL2)).child(
                    div()
                        .h_full()
                        .bg(rgb(ACCENT))
                        .w(relative((t.frame + 1) as f32 / (t.last() as f32 + 1.))),
                ),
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
