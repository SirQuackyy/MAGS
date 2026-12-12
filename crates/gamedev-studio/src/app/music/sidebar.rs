//! Left column: projects, cues, stingers and parameters — with a friendly empty state.

use super::inspector::{level_color, on, sid};
use super::{Sel, TextTarget};
use crate::app::perf::tip;
use crate::app::StudioApp;
use crate::widgets::{button, primary, section, theme::*};
use gpui::{div, prelude::*, px, rgb, Context, Div, SharedString};
use studio_core::music::{view, Template};

fn item(id: String, title: String, subtitle: String, selected: bool, dot: Option<u32>) -> gpui::Stateful<Div> {
    div()
        .id(SharedString::from(id))
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py_1()
        .rounded_md()
        .cursor_pointer()
        .bg(rgb(if selected { PANEL2 } else { PANEL }))
        .border_1()
        .border_color(rgb(if selected { ACCENT } else { PANEL }))
        .hover(|s| s.bg(rgb(PANEL2)))
        .child(div().size(px(8.)).rounded_full().bg(rgb(dot.unwrap_or(BORDER))))
        .child(div().flex().flex_col().flex_1().min_w(px(0.)).child(div().text_sm().text_color(rgb(TEXT)).truncate().child(title)).when(!subtitle.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).truncate().child(subtitle))))
}

impl StudioApp {
    /// Big friendly start screen when there is no music yet.
    pub(super) fn music_empty_state(&mut self, cx: &mut Context<Self>) -> Div {
        let mut templates = div().flex().flex_col().gap_1();
        for (i, t) in Template::ALL.into_iter().enumerate() {
            templates = templates.child(
                button(SharedString::from(format!("mu-tpl-{i}")), t.label(), if t == Template::Action { ACCENT } else { MUTED })
                    .tooltip(tip("Creates Design/music/<name>.toml with ready-made cues, layers, states and transitions — you then generate or import the audio"))
                    .on_click(on(cx, move |a, w, cx| a.music_begin_text(TextTarget::NewProject(t), "Main", w, cx))),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .max_w(px(640.))
            .child(div().text_lg().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child("No music yet"))
            .child(div().text_sm().text_color(rgb(MUTED)).child("Adaptive music reacts to the game: layers fade in as the action heats up, and the music switches between states (explore, combat…) on the beat."))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(step(1, "Start a project", "Pick a template below — it sets up cues, layers, states and transitions you can change later."))
                    .child(step(2, "Give each layer a sound", "Generate with AI (ElevenLabs) or Import files you already have, then Analyze to check they line up."))
                    .child(step(3, "Build into Unity", "Build creates the assets; add a MusicDirector to your first scene and paste the gameplay hooks (SetState, SetIntensity)."))
            )
            .child(section("START FROM A TEMPLATE"))
            .child(templates)
    }

    pub(super) fn music_sidebar(&mut self, projects: &[String], cx: &mut Context<Self>) -> Div {
        let mut d = div().flex().flex_col().gap_1().w(px(230.)).flex_none();
        // projects
        d = d.child(section("MUSIC PROJECTS"));
        let open = self.music_ui.project.as_ref().map(|p| p.name.clone());
        for name in projects {
            let n = name.clone();
            d = d.child(item(format!("mu-pj-{name}"), name.clone(), String::new(), open.as_deref() == Some(name.as_str()), Some(if open.as_deref() == Some(name.as_str()) { ACCENT } else { BORDER })).on_click(on(cx, move |a, _, _| {
                a.music_open(&n);
            })));
        }
        d = d.child(button("mu-newproj", "+ New project", MUTED).tooltip(tip("Start a new music project from a template")).on_click(on(cx, |a, w, cx| a.music_begin_text(TextTarget::NewProject(Template::Action), "", w, cx))));

        let Some(p) = self.music_ui.project.clone() else { return d };
        let issues = self.music_ui.issues.clone();

        // cues
        d = d.child(section("CUES (MUSIC LOOPS)"));
        for c in &p.cues {
            let worst = view::worst(&view::cue_issues(&issues, &c.id));
            let selected = self.music_ui.cue.as_deref() == Some(c.id.as_str());
            let id = c.id.clone();
            d = d.child(
                item(format!("mu-cue-{}", c.id), c.display().to_owned(), format!("{} layers · {}", c.layers.len(), view::cue_subtitle(c)), selected, Some(worst.map(level_color).unwrap_or(OK)))
                    .tooltip(tip("Open this cue in the editor"))
                    .on_click(on(cx, move |a, _, _| {
                        if a.music_ui.cue.as_deref() != Some(id.as_str()) {
                            a.music_stop();
                            a.music_ui.analysis = None;
                            a.music_ui.lanes.clear();
                        }
                        a.music_ui.cue = Some(id.clone());
                        a.music_ui.sel = Sel::Cue(id.clone());
                    })),
            );
        }
        d = d.child(button("mu-addcue", "+ Add cue", MUTED).tooltip(tip("A new loop (e.g. Boss, Night, Menu)")).on_click(on(cx, |a, w, cx| a.music_begin_text(TextTarget::AddCue, "", w, cx))));

        // stingers
        d = d.child(section("STINGERS"));
        for s in &p.stingers {
            let id = s.id.clone();
            let sel = self.music_ui.sel == Sel::Stinger(s.id.clone());
            d = d.child(item(format!("mu-sg-{}", s.id), s.id.clone(), if s.file.is_empty() { "no audio yet".into() } else { format!("on the {}", s.sync.label().to_lowercase()) }, sel, Some(if s.file.is_empty() { WARN } else { OK })).on_click(on(cx, move |a, _, _| a.music_ui.sel = Sel::Stinger(id.clone()))));
        }
        d = d.child(button("mu-addsg", "+ Add stinger", MUTED).tooltip(tip("A one-shot accent (alert, level up, secret found)")).on_click(on(cx, |a, w, cx| a.music_begin_text(TextTarget::AddStinger, "", w, cx))));

        // parameters
        d = d.child(section("PARAMETERS"));
        d = d.child(div().text_xs().text_color(rgb(MUTED)).child("intensity (built in)"));
        for q in &p.parameters {
            let id = q.id.clone();
            let sel = self.music_ui.sel == Sel::Parameter(q.id.clone());
            d = d.child(item(format!("mu-pm-{}", q.id), q.id.clone(), format!("starts at {:.2}", q.default), sel, None).on_click(on(cx, move |a, _, _| a.music_ui.sel = Sel::Parameter(id.clone()))));
        }
        d.child(button("mu-addpm", "+ Add parameter", MUTED).tooltip(tip("A custom 0–1 control (e.g. danger, underwater) layers can follow instead of intensity")).on_click(on(cx, |a, w, cx| a.music_begin_text(TextTarget::AddParameter, "", w, cx))))
            .child(div().pt_2().child(button("mu-projset", "Project settings", MUTED).on_click(on(cx, |a, _, _| a.music_ui.sel = Sel::Project))))
            .child(div().pt_1().child(primary(sid(&["mu", "guide"]), "?", PANEL2).tooltip(tip("1 · pick a cue  2 · generate or import a sound per layer  3 · drag intensity to hear layers come in  4 · set states & transitions  5 · Build into Unity"))))
    }
}

fn step(n: u32, title: &str, body: &str) -> Div {
    div()
        .flex()
        .gap_2()
        .child(div().size(px(22.)).flex().items_center().justify_center().rounded_full().bg(rgb(ACCENT)).text_color(rgb(BG)).text_xs().font_weight(gpui::FontWeight::SEMIBOLD).child(n.to_string()))
        .child(div().flex().flex_col().child(div().text_sm().text_color(rgb(TEXT)).child(title.to_owned())).child(div().text_xs().text_color(rgb(MUTED)).child(body.to_owned())))
}
