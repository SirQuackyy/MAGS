//! Local, bounded observations. A key event is not a Unity acknowledgement.
//! These records have no command payload and cannot be replayed.
use super::*;
use shell::{col, label, row};
use std::collections::VecDeque;

#[derive(Debug, Clone, PartialEq)]
enum Event {
    Sent,
    Reply(&'static str, bool, u128),
    Capture(bool),
    Input(u8, bool),
}

impl Event {
    fn description(&self) -> (&'static str, String, String) {
        match self {
            Self::Sent => ("MAGS", "Play requested".into(), "Waiting for Unity".into()),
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
    start: Option<Instant>,
    entries: VecDeque<(u64, Duration, Event)>,
    next: u64,
    selected: Option<u64>,
    pub(super) browsing: bool,
}

impl Journal {
    #[cfg(debug_assertions)]
    pub(super) fn has_detail(&self) -> bool {
        self.selected.is_some()
    }
    #[cfg(debug_assertions)]
    pub(super) fn len(&self) -> usize {
        self.entries.len()
    }
    fn push(&mut self, event: Event) {
        if self.entries.len() == 64 {
            if self.entries.back().map(|r| r.0) == self.selected {
                self.selected = None;
            }
            self.entries.pop_back();
        }
        let elapsed = self.start.get_or_insert_with(Instant::now).elapsed();
        self.next += 1;
        self.entries.push_front((self.next, elapsed, event));
    }

    pub(super) fn start(&mut self) {
        self.entries.clear();
        self.selected = None;
        self.start = Some(Instant::now());
        self.push(Event::Sent);
    }

    pub(super) fn receipt(&mut self, action: &'static str, ok: bool, ms: u128) {
        self.push(Event::Reply(action, ok, ms));
    }

    pub(super) fn capture(&mut self, on: bool) {
        self.push(Event::Capture(on));
    }

    pub(super) fn input(&mut self, bit: u8, down: bool) {
        self.push(Event::Input(bit, down));
    }

    pub(super) fn panel(&self, cx: &mut Context<StudioApp>) -> gpui::Div {
        let mut list = col().id("playtest-log").overflow_y_scroll().flex_1().p_1();
        for (id, elapsed, event) in &self.entries {
            let key = *id;
            let selected = self.selected == Some(key);
            let (source, action, detail) = event.description();
            let t = elapsed.as_secs();
            let stamp = format!("{:02}:{:02}.{:03}", t / 60, t % 60, elapsed.subsec_millis());
            let color = match source {
                "Unity" => OK,
                "Check" => WARN,
                _ => 0x9dbaff,
            };
            list = list.child(
                row()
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
                    .child(label(detail).truncate())
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.editor.journal.selected = (!selected).then_some(key);
                        cx.notify();
                    })),
            );
        }
        let mut panel = col().flex_1();
        if self.entries.is_empty() {
            return panel.p_3().gap_2().child("No Play events yet").child(label(
                "Enter Play to see Unity replies and local Game controls here.",
            ));
        }
        let info = self
            .entries
            .iter()
            .find(|e| Some(e.0) == self.selected)
            .map(|(_, _, event)| match event {
                Event::Reply(_, true, _) => "Time until Unity replied. The frame can arrive later.",
                Event::Reply(_, false, _) => "Check Unity before trying again. No automatic retry.",
                Event::Capture(_) | Event::Input(..) => {
                    "Observed in MAGS. Check the Game view for the effect in Unity."
                }
                Event::Sent => "MAGS queued the Play request for the attached Editor.",
            })
            .unwrap_or("Newest first   ·   Select an event for details");
        panel = panel.child(
            row()
                .px_3()
                .h(px(29.))
                .flex_none()
                .child(label(info).truncate()),
        );
        panel.child(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded_events_keep_selection_stable_until_eviction() {
        let mut j = Journal::default();
        j.start();
        j.selected = Some(1);
        for _ in 0..63 {
            j.input(1, true);
        }
        assert_eq!(j.selected, Some(1));
        j.capture(false);
        assert_eq!(j.entries.len(), 64);
        assert!(j.selected.is_none());
        j.start();
        assert_eq!(j.entries.len(), 1);
        assert!(j.entries[0].0 > 64);
    }
    #[test]
    fn receipt_and_input_sources_are_distinct() {
        let mut j = Journal::default();
        j.start();
        j.receipt("enter", true, 201);
        j.input(2, false);
        j.receipt("exit", false, 5);
        let labels = j
            .entries
            .iter()
            .map(|r| r.2.description().0)
            .collect::<Vec<_>>();
        assert_eq!(labels, ["Check", "Local", "Unity", "MAGS"]);
    }
}
