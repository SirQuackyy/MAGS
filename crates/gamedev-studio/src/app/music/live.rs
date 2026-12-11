//! Live panel: when the Unity Editor is in Play Mode, the MusicDirector's state, intensity and a
//! beat pulse — with buttons to force a state, fire a stinger or send the studio's intensity.

use super::inspector::on;
use crate::app::perf::tip;
use crate::app::StudioApp;
use crate::widgets::{button, chip, section, theme::*};
use gpui::{div, prelude::*, px, rgb, Context, Div, SharedString};
use serde_json::json;

impl StudioApp {
    pub(super) fn music_live_panel(&mut self, cx: &mut Context<Self>) -> Div {
        let mut d = div().flex().flex_col().gap_1().p_2().rounded_md().bg(rgb(PANEL)).border_1().border_color(rgb(BORDER)).child(section("LIVE IN UNITY"));
        let live = self.music_ui.live.clone();
        let Some(st) = live else {
            let msg = match &self.music_ui.live_error {
                Some(e) if e.contains("open the project in Unity") => "Open the project in Unity to steer the music while you play.".to_owned(),
                Some(e) => format!("Unity not reachable — {e}"),
                None => "connecting…".into(),
            };
            return d.child(div().text_xs().text_color(rgb(MUTED)).child(msg));
        };
        if !st.playing || !st.director {
            let hint = if st.hint.is_empty() { "Enter Play Mode to hear and steer the music." } else { st.hint.as_str() };
            return d.child(div().text_xs().text_color(rgb(MUTED)).child(hint.to_owned()));
        }
        let bpb = self.music_ui.project.as_ref().and_then(|p| p.cue(&st.cue)).map(|c| c.beats_per_bar).unwrap_or(4).max(1);
        let mut pulse = div().flex().gap(px(3.));
        for b in 0..bpb as i32 {
            let on_beat = b == st.beat;
            pulse = pulse.child(div().size(px(if b == 0 { 12. } else { 9. })).rounded_full().bg(rgb(if on_beat { if b == 0 { ACCENT } else { OK } } else { PANEL2 })));
        }
        d = d.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().size(px(8.)).rounded_full().bg(rgb(OK)))
                .child(div().text_sm().text_color(rgb(TEXT)).child(format!("{} · {}", if st.state.is_empty() { "—" } else { st.state.as_str() }, if st.cue.is_empty() { "silent".to_owned() } else { st.cue.clone() })))
                .child(pulse)
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("bar {} · {} BPM", st.bar + 1, studio_core::music::fmt_num(st.bpm)))),
        );
        if !st.pending_state.is_empty() {
            d = d.child(div().text_xs().text_color(rgb(WARN)).child(format!("switching to {} in {:.1} s", st.pending_state, st.switch_in)));
        }
        d = d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("intensity {:.2} → {:.2}", st.intensity, st.target_intensity)));
        if !st.layers.is_empty() {
            d = d.child(div().flex().flex_wrap().gap_1().children(st.layers.iter().map(|l| chip(format!("{} {:.0}%", l.id, l.volume * 100.0), if l.volume > 0.01 { OK } else { MUTED }))));
        }
        if let Some(p) = self.music_ui.project.clone() {
            let mut states = div().flex().flex_wrap().gap_1();
            for s in &p.states {
                let id = s.id.clone();
                states = states.child(button(SharedString::from(format!("mu-live-st-{}", s.id)), s.id.clone(), if s.id == st.state { ACCENT } else { MUTED }).tooltip(tip(format!("SetState(\"{}\") in the running game", s.id))).on_click(on(cx, move |a, _, cx| a.music_live_send("set_state", json!({"state": id}), cx))));
            }
            d = d.child(div().text_xs().text_color(rgb(MUTED)).child("Force a state")).child(states);
            if !p.stingers.is_empty() {
                let mut sg = div().flex().flex_wrap().gap_1();
                for s in &p.stingers {
                    let id = s.id.clone();
                    sg = sg.child(button(SharedString::from(format!("mu-live-sg-{}", s.id)), format!("♪ {}", s.id), MUTED).tooltip(tip("TriggerStinger in the running game")).on_click(on(cx, move |a, _, cx| a.music_live_send("stinger", json!({"id": id}), cx))));
                }
                d = d.child(sg);
            }
        }
        let x = self.music_ui.intensity;
        d.child(button("mu-live-int", format!("Send intensity {x:.2} to the game"), ACCENT).tooltip(tip("SetIntensity with the studio slider's value")).on_click(on(cx, move |a, _, cx| {
            let v = a.music_ui.intensity;
            a.music_live_send("set_intensity", json!({"value": v}), cx);
        })))
    }
}
