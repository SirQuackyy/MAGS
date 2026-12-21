//! Local, bounded observations. A key event is not a Unity acknowledgement.
//! These records have no command payload and cannot be replayed.
use super::*;
use shell::{col, label, row};
use std::collections::VecDeque;
pub(super) mod evidence;
mod ownership;
use ownership::{HistoryToken, JournalOwner};
use studio_core::engine::Studio;
pub(super) mod qa;
use evidence::Frames;

const HISTORY: usize = 64;

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Event {
    Sent,
    Qa(Box<qa::Report>),
    Reply(&'static str, bool, u128),
    Capture(bool),
    Input(u8, bool),
}

impl Event {
    fn description(&self) -> (&'static str, String, String) {
        match self {
            Self::Qa(report) => report.description(),
            Self::Sent => ("MAGS", "Play requested".into(), "Sent to Unity".into()),
            Self::Reply(action, ok, ms) => (
                if *ok { "Unity" } else { "Check" },
                match *action {
                    "enter" => "Enter Play",
                    "exit" => "Stop",
                    "pause" => "Pause",
                    "step" => "Step",
                    "resume" => "Resume",
                    _ => "Play control",
                }
                .into(),
                if *ok {
                    format!("Reply in {ms} ms")
                } else {
                    format!("Unconfirmed · {ms} ms")
                },
            ),
            Self::Capture(on) => (
                "Local",
                if *on {
                    "Input captured"
                } else {
                    "Input released"
                }
                .into(),
                if *on { "WASD" } else { "All keys up" }.into(),
            ),
            Self::Input(bit, pressed) => (
                "Local",
                match *bit {
                    1 => "W",
                    2 => "A",
                    4 => "S",
                    8 => "D",
                    _ => "Key",
                }
                .into(),
                if *pressed { "Pressed" } else { "Released" }.into(),
            ),
        }
    }
}

#[derive(Default)]
pub(super) struct Journal {
    project: Option<JournalOwner<Studio>>,
    identity: HistoryToken,
    start: Option<Instant>,
    entries: VecDeque<(u64, Duration, Event, Frames)>,
    frames: evidence::Work,
    qa: qa::ContextLink,
    enlarged: Option<usize>,
    next: u64,
    selected: Option<u64>,
    pub(super) browsing: bool,
    #[cfg(debug_assertions)]
    pub(super) track: std::rc::Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
}

impl Journal {
    pub(super) fn bind_project(&mut self, root: &std::path::Path, owner: Option<&Arc<Studio>>) {
        self.project = Some(JournalOwner::new(root, owner));
    }

    pub(super) fn belongs_to(&self, lab: Option<&std::path::Path>, owner: Option<&Arc<Studio>>) -> bool {
        // The lab path, when present, is the sole source of this editor link.
        let project = owner.filter(|_| lab.is_none()).map(|s| (s.paths.root.as_path(), s));
        self.project.as_ref().map_or_else(|| self.entries.is_empty(), |scope| {
            scope.matches(lab, project)
        })
    }

    // Unlike an empty journal waiting for its first bind, an unbound
    // monitor must not publish pixels from an earlier project visit.
    pub(super) fn can_paint_monitor(
        &self,
        link: Option<&std::path::Path>,
        lab: Option<&std::path::Path>,
        published: Option<&Arc<Studio>>,
        active: Option<&Arc<Studio>>,
    ) -> bool {
        let current = published.map(|s| (s.paths.root.as_path(), s));
        self.project.as_ref().is_some_and(|owner| {
            owner.can_paint_monitor(link, lab, current, active)
        })
    }

    fn owns_event(&self, history: &HistoryToken, id: u64) -> bool {
        self.identity.matches(history) && self.entries.iter().any(|r| r.0 == id)
    }

    #[cfg(debug_assertions)]
    pub(super) fn has_detail(&self) -> bool {
        self.selected.is_some()
    }
    #[cfg(debug_assertions)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
    pub(super) fn clear_context(&mut self) {
        self.qa = qa::ContextLink::default();
    }
    fn push(&mut self, event: Event, frames: Frames) {
        if event == Event::Sent {
            self.clear_context();
            for (_, _, _, old) in self.entries.drain(..) {
                self.frames.retire(old);
            }
            self.selected = None;
            self.enlarged = None;
            self.start = Some(Instant::now());
        }
        if self.entries.len() == HISTORY {
            if let Some((id, _, _, old)) = self.entries.pop_back() {
                self.frames.retire(old);
                if self.selected == Some(id) {
                    self.selected = None;
                    self.enlarged = None;
                }
            }
        }
        let elapsed = self.start.get_or_insert_with(Instant::now).elapsed();
        self.next += 1;
        self.entries.push_front((self.next, elapsed, event, frames));
    }

    // Draw only retained observations. A selection never contains a command,
    // and remains tied to its original ID as newer replies arrive.
    fn markers(&self) -> Vec<(u64, f32)> {
        let Some((_, first, _, _)) = self.entries.back() else {
            return vec![];
        };
        let last = self.entries.front().unwrap().1;
        let span = (last - *first).as_secs_f64();
        self.entries
            .iter()
            .map(|(id, t, _, _)| {
                let fraction = if span > 0. {
                    ((*t - *first).as_secs_f64() / span) as f32
                } else {
                    0.
                };
                (*id, fraction)
            })
            .collect()
    }

    fn closest(marks: &[(u64, f32)], fraction: f32) -> Option<u64> {
        if !fraction.is_finite() {
            return None;
        }
        // Ties prefer the newest entry. Arrows also reach coincident events.
        marks
            .iter()
            .min_by(|a, b| (a.1 - fraction).abs().total_cmp(&(b.1 - fraction).abs()))
            .map(|m| m.0)
    }

    pub(super) fn selected_id(&self) -> Option<u64> {
        self.selected
    }

    pub(super) fn advance(&mut self, later: bool) {
        let Some(i) = self.entries.iter().position(|r| Some(r.0) == self.selected) else {
            return;
        };
        let next = if later {
            i.saturating_sub(1)
        } else {
            (i + 1).min(self.entries.len() - 1)
        };
        if next != i {
            self.enlarged = None;
        }
        self.selected = Some(self.entries[next].0);
    }

    fn ruler(&self, cx: &mut Context<StudioApp>) -> gpui::Div {
        let marks = self.markers();
        let location = std::rc::Rc::new(std::cell::Cell::new(None::<gpui::Bounds<gpui::Pixels>>));
        let hit = location.clone();
        #[cfg(debug_assertions)]
        let debug_track = self.track.clone();
        let mut track = div()
            .id("playtest-ruler")
            .relative()
            .flex_1()
            .min_w_0()
            .h(px(22.))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(0x2b303a)))
            .rounded_sm()
            .tooltip(crate::app::perf::tip(
                "Inspect the nearest event. Use Left and Right to step through events.".to_string(),
            ))
            .child(
                div()
                    .absolute()
                    .top(px(11.))
                    .h(px(1.))
                    .w_full()
                    .bg(rgb(0x566175)),
            )
            .child(
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds, _, _, _| {
                        location.set(Some(bounds));
                        #[cfg(debug_assertions)]
                        debug_track.set(Some(bounds));
                    },
                )
                .absolute()
                .size_full(),
            );
        let mut alerts = 0;
        let mut latest = None;
        let mut selected = None;
        // Paint unconfirmed replies last so overlapping input cannot hide them.
        let mut warnings = Vec::new();
        for ((id, _, event, _), (_, x)) in self.entries.iter().zip(&marks) {
            let (color, height) = match event {
                Event::Qa(report) if report.alert() => {
                    alerts += 1;
                    latest.get_or_insert(*id);
                    warnings.push(*x);
                    (WARN, 18.)
                }
                Event::Qa(_) => (0x9dbaff, 16.),
                Event::Reply(_, false, _) => {
                    alerts += 1;
                    latest.get_or_insert(*id);
                    warnings.push(*x);
                    (WARN, 18.)
                }
                Event::Reply(..) => (OK, 14.),
                Event::Sent => (0xa4aec1, 12.),
                Event::Input(..) | Event::Capture(_) => (0x799eff, 8.),
            };
            if Some(*id) == self.selected {
                selected = Some(*x);
            }
            track = track.child(
                div()
                    .absolute()
                    .top(px(11. - height / 2.))
                    .left(gpui::relative(*x))
                    .w(px(3.))
                    .h(px(height))
                    .bg(rgb(color))
                    .rounded_sm(),
            );
        }
        for x in warnings {
            track = track.child(
                div()
                    .absolute()
                    .top(px(2.))
                    .left(gpui::relative(x))
                    .w(px(4.))
                    .h(px(18.))
                    .bg(rgb(WARN)),
            );
        }
        if let Some(x) = selected {
            track = track.child(
                div()
                    .absolute()
                    .top_0()
                    .left(gpui::relative(x))
                    .w(px(2.))
                    .h_full()
                    .bg(rgb(0xffffff)),
            );
        }
        let history = self.identity.clone();
        let track = track.on_mouse_down(
            MouseButton::Left,
            cx.listener(move |app, ev: &gpui::MouseDownEvent, w, cx| {
                let Some(b) = hit.get() else { return };
                let width = f32::from(b.size.width);
                if width <= 0. {
                    return;
                }
                let fraction = f32::from(ev.position.x - b.origin.x) / width;
                if let Some(id) = Self::closest(&marks, fraction) {
                    app.inspect_play_event(&history, id, false, w, cx);
                    cx.stop_propagation();
                }
            }),
        );
        let stamp = |d: Duration| format!("{:02}:{:02}", d.as_secs() / 60, d.as_secs() % 60);
        row()
            .px_3()
            .gap_3()
            .h(px(28.))
            .flex_none()
            .child(label(stamp(self.entries.back().unwrap().1)))
            .child(track)
            .child(label(stamp(self.entries.front().unwrap().1)))
            .when_some(latest, |d, id| {
                let history = self.identity.clone();
                d.child(
                    div()
                        .id("playtest-unconfirmed")
                        .text_color(rgb(WARN))
                        .cursor_pointer()
                        .child(format!("Check {alerts}"))
                        .on_click(cx.listener(move |app, _, w, cx| {
                            app.inspect_play_event(&history, id, false, w, cx);
                        })),
                )
            })
    }

    pub(super) fn panel(&self, editor: &Editor, cx: &mut Context<StudioApp>) -> gpui::Div {
        let mut list = col().id("playtest-log").overflow_y_scroll().flex_1().p_1();
        for (id, elapsed, event, _) in &self.entries {
            let key = *id;
            let history = self.identity.clone();
            let selected = self.selected == Some(key);
            let (source, action, detail) = event.description();
            let t = elapsed.as_secs();
            let stamp = format!("{:02}:{:02}.{:03}", t / 60, t % 60, elapsed.subsec_millis());
            let color = match source {
                "Unity" => OK,
                "Check" => WARN,
                "QA" if matches!(event, Event::Qa(report) if report.alert()) => WARN,
                _ => 0x9dbaff,
            };
            let item = row()
                .id(("playtest-event", key as usize))
                .flex_none()
                .px_2()
                .h(px(25.))
                .rounded_sm()
                .cursor_pointer()
                .when(selected, |d| d.bg(rgb(0x234489)))
                .hover(|d| d.bg(rgb(0x374154)))
                .child(label(stamp).w(px(82.)))
                .child(div().w(px(52.)).text_color(rgb(color)).child(source))
                .child(div().flex_1().min_w_0().truncate().child(action))
                .when(self.selected.is_none(), |d| {
                    d.child(label(detail).truncate())
                })
                .on_click(cx.listener(move |app, _, w, cx| {
                    app.inspect_play_event(&history, key, true, w, cx);
                }));
            #[cfg(debug_assertions)]
            let item = match key {
                5 => qa::replay::measure("qa-linked", item, cx),
                6 => qa::replay::measure("qa-stale", item, cx),
                _ => item,
            };
            list = list.child(item);
        }
        let mut panel = col().flex_1();
        if self.entries.is_empty() {
            return panel.p_3().gap_2().child("No Play events yet").child(label(
                "Enter Play to see Unity replies and local Game controls here.",
            ));
        }
        let selected = self.entries.iter().find(|e| Some(e.0) == self.selected);
        let info = selected
            .map(|(id, elapsed, event, frames)| {
                let (source, action, detail) = event.description();
                let hint = match event {
                    Event::Reply(_, false, _) => "Check Unity before retrying",
                    Event::Capture(_) | Event::Input(..) => "Observed locally",
                    _ => source,
                };
                let source = match event {
                    Event::Qa(_) => "Recorded QA",
                    _ => frames.label(editor),
                };
                format!(
                    "{source} · #{id}   {}.{:03}s   {action} · {detail}   ·   {hint}",
                    elapsed.as_secs(),
                    elapsed.subsec_millis()
                )
            })
            .unwrap_or_else(|| "Select an event   ·   ← → to inspect   ·   Newest first".into());
        panel = panel.child(self.ruler(cx)).child(
            row()
                .px_3()
                .h(px(29.))
                .flex_none()
                .child(label(info).flex_1().min_w_0().truncate())
                .when_some(selected.and_then(|r| self.play_candidate(r.0)), |row, head| {
                    row.child(div().id("playtest-qa-head").flex_none().px_1()
                        .tooltip(crate::app::perf::tip(format!(
                            "Git HEAD {head} was clean at Play and Stop. Run EditMode with this event selected to compare the checkout and link results."
                        ))).child(label(format!("Git {}", head.chars().take(10).collect::<String>()))))
                })
                .when_some(selected.and_then(|r| self.counterpart(r.0).map(|other| (r.0, other))), |row, (from, (to, title))| {
                    let history = self.identity.clone();
                    let link = div().id("playtest-qa-link").flex_none().px_2().cursor_pointer()
                        .text_color(rgb(0x9dbaff)).hover(|d| d.bg(rgb(0x374154))).child(title)
                        .tooltip(crate::app::perf::tip("Same Git revision at Play, Stop and both EditMode checks. The selected event provides context. No replay or cause is inferred.".to_owned()))
                        .on_click(cx.listener(move |app, _, w, cx| {
                            let j = &app.editor.journal;
                            if j.selected == Some(from) && j.counterpart(from).is_some_and(|r| r.0 == to) {
                                app.inspect_play_event(&history, to, false, w, cx);
                            }
                        }));
                    #[cfg(debug_assertions)]
                    let link = qa::replay::measure("qa-link", link, cx);
                    row.child(link)
                }),
        );
        panel.child(
            row()
                .flex_1()
                .min_h_0()
                .items_stretch()
                .child(list)
                .when_some(selected, |d, (id, _, event, frames)| match event {
                    Event::Qa(report) => d.child(report.panel()),
                    _ => d.child(frames.panel(&self.identity, *id, self.enlarged, cx)),
                }),
        )
    }
}

impl StudioApp {
    fn inspect_play_event(
        &mut self,
        history: &HistoryToken,
        id: u64,
        toggle: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) -> bool {
        let e = &self.editor;
        if !e.journal.owns_event(history, id)
            || !e.journal.belongs_to(e.lab.as_deref(), self.backend.studio().as_ref())
            || !self.editor_visible() || !self.editor_unobstructed()
            || e.mode != Mode::Playtest || e.journal.browsing || e.maximized
        {
            return false;
        }
        self.editor.release();
        let j = &mut self.editor.journal;
        // Releasing captured keys can append a row and evict the oldest event.
        if !j.owns_event(history, id) {
            return false;
        }
        j.selected = (!(toggle && j.selected == Some(id))).then_some(id);
        j.enlarged = None;
        self.editor.panel = Panel::Game;
        w.focus(&self.pane_focus(w), cx);
        cx.notify();
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_events_keep_selection_stable_until_eviction() {
        let mut j = Journal::default();
        j.push(Event::Sent, Frames::default());
        j.selected = Some(1);
        for _ in 0..63 {
            j.push(Event::Input(1, true), Frames::default());
        }
        assert_eq!(j.selected, Some(1));
        j.push(Event::Capture(false), Frames::default());
        assert_eq!(j.entries.len(), 64);
        assert!(j.selected.is_none());
        j.push(Event::Sent, Frames::default());
        assert_eq!(j.entries.len(), 1);
        assert!(j.entries[0].0 > 64);
    }
    #[test]
    fn ruler_handles_collisions_and_keeps_selection_after_a_new_receipt() {
        let mut j = Journal::default();
        assert_eq!(Journal::closest(&j.markers(), 0.), None);
        j.push(Event::Sent, Frames::default());
        j.push(Event::Input(1, true), Frames::default());
        j.push(Event::Reply("pause", false, 123), Frames::default());
        for entry in &mut j.entries {
            entry.1 = Duration::from_secs(7);
        }
        assert_eq!(Journal::closest(&j.markers(), 0.), Some(3));
        assert_eq!(Journal::closest(&j.markers(), f32::NAN), None);
        j.entries[0].1 = Duration::from_secs(17);
        assert_eq!(Journal::closest(&j.markers(), 0.2), Some(2));
        j.selected = Journal::closest(&j.markers(), 0.9);
        assert_eq!(j.selected, Some(3));
        j.advance(false);
        assert_eq!(j.selected, Some(2));
        j.advance(false);
        j.advance(false);
        assert_eq!(j.selected, Some(1));
        j.advance(true);
        j.advance(true);
        j.advance(true);
        assert_eq!(j.selected, Some(3));
        j.push(Event::Reply("exit", true, 10), Frames::default());
        assert_eq!(j.selected, Some(3));
        assert_eq!(j.entries.len(), 4);
        j.push(Event::Sent, Frames::default());
        assert!(j.selected.is_none());
    }
    #[test]
    fn receipt_and_input_sources_are_distinct() {
        let mut j = Journal::default();
        j.push(Event::Sent, Frames::default());
        j.push(Event::Reply("enter", true, 201), Frames::default());
        j.push(Event::Input(2, false), Frames::default());
        j.push(Event::Reply("exit", false, 5), Frames::default());
        let labels = j
            .entries
            .iter()
            .map(|r| r.2.description().0)
            .collect::<Vec<_>>();
        assert_eq!(labels, ["Check", "Local", "Unity", "MAGS"]);
    }
}
