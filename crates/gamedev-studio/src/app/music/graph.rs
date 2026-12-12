//! State graph: music states as nodes (the starting state first), transition rules as labelled
//! arrows ("next bar · 0.5 s crossfade · stinger alert"), plus the rules as a clickable list.

use super::inspector::on;
use super::{Sel, TextTarget};
use crate::app::graph_view::graph_view;
use crate::app::perf::tip;
use crate::app::StudioApp;
use crate::widgets::{button, section, theme::*};
use gpui::{div, prelude::*, px, rgb, Context, Div, SharedString};
use studio_core::music::{self, timing, view, Sync, ANY};

impl StudioApp {
    pub(super) fn music_states(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(p) = self.music_ui.project.clone() else { return div() };
        let g = view::state_graph(&p, &self.music_ui.issues);
        let selected = match &self.music_ui.sel {
            Sel::State(s) => Some(s.clone()),
            _ => None,
        };
        let mut d = div().flex().flex_col().gap_1().p_3().rounded_md().bg(rgb(PANEL)).border_1().border_color(rgb(BORDER));
        d = d.child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().child(section("STATES & TRANSITIONS")))
                .child(button("mu-addstate", "+ State", MUTED).tooltip(tip("A game situation the music follows (explore, combat, boss…)")).on_click(on(cx, |a, w, cx| a.music_begin_text(TextTarget::AddState, "", w, cx))))
                .child(button("mu-addtr", "+ Transition", MUTED).tooltip(tip("A rule for how the music switches between two states")).on_click(on(cx, |a, _, _| {
                    let to = a.music_ui.project.as_ref().and_then(|p| p.states.first().map(|s| s.id.clone())).unwrap_or_default();
                    a.music_edit(|p| p.transitions.push(music::Transition::new(ANY, &to, Sync::NextBar, 1.0)));
                    let n = a.music_ui.project.as_ref().map(|p| p.transitions.len()).unwrap_or(1);
                    a.music_ui.sel = Sel::Transition(n.saturating_sub(1));
                }))),
        );
        if p.states.is_empty() {
            return d.child(div().text_xs().text_color(rgb(MUTED)).child("No states yet. Add one per game situation (explore, combat, boss); each plays a cue. Then call MusicDirector.Instance.SetState(\"combat\") from gameplay."));
        }
        d = d.child(div().text_xs().text_color(rgb(MUTED)).child("Click a state to edit it. Dashed arrows come from “any state” rules; states without a rule switch on the next bar with a 1 s crossfade."));
        let height = (p.states.len().max(2) as f32 * 46.0 + 30.0).min(320.0);
        d = d.child(div().h(px(height)).child(graph_view("mu-graph", &g, height, selected.as_deref(), |a: &mut StudioApp, id: String| {
            a.music_ui.sel = if id == view::ANY_NODE { Sel::Project } else { Sel::State(id) };
        }, cx)));
        // rules list
        for (i, t) in p.transitions.iter().enumerate() {
            let sel = self.music_ui.sel == Sel::Transition(i);
            let from = if t.from == ANY { "any state".to_owned() } else { t.from.clone() };
            let to = if t.to == ANY { "any state".to_owned() } else { t.to.clone() };
            d = d.child(
                div()
                    .id(SharedString::from(format!("mu-tr-{i}")))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .bg(rgb(if sel { PANEL2 } else { BG }))
                    .border_1()
                    .border_color(rgb(if sel { ACCENT } else { BG }))
                    .hover(|s| s.bg(rgb(PANEL2)))
                    .child(div().text_sm().text_color(rgb(TEXT)).child(format!("{from} → {to}")))
                    .child(div().flex_1().text_xs().text_color(rgb(MUTED)).truncate().child(timing::describe(t)))
                    .tooltip(tip("Edit when and how this switch happens"))
                    .on_click(on(cx, move |a, _, _| a.music_ui.sel = Sel::Transition(i))),
            );
        }
        d
    }
}
