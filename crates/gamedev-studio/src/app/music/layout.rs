//! The Music tab's frame: action bar, status line, confirmations, the text box, and the three
//! columns (sidebar · editor + state graph · inspector + live panel). Audio files dropped on the
//! window while the tab is open are imported into the selected cue ([`StudioApp::music_drop`]).

use super::inspector::{choices, level_color, on};
use super::{Confirm, Sel};
use crate::app::perf::tip;
use crate::app::StudioApp;
use crate::widgets::{button, primary, theme::*};
use gpui::{div, prelude::*, px, rgb, Context, Div};
use studio_core::music::{self, view, Level, Template};

impl StudioApp {
    /// Files dropped on the window while the Music tab is open (hooked from the root drop handler).
    pub(crate) fn music_drop(&mut self, paths: &[std::path::PathBuf], cx: &mut Context<Self>) -> bool {
        let files: Vec<std::path::PathBuf> = paths.iter().filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(music::is_audio)).cloned().collect();
        if files.is_empty() {
            return false;
        }
        self.music_import(files, cx);
        true
    }

    fn music_actions(&mut self, cx: &mut Context<Self>) -> Div {
        let has_cue = self.music_ui.cue.is_some();
        let errors = music::errors(&self.music_ui.issues);
        let missing: Vec<String> = self.music_ui.project.as_ref().and_then(|p| self.music_ui.cue.as_ref().and_then(|c| p.cue(c))).map(|c| c.layers.iter().filter(|l| l.file.is_empty()).map(|l| l.id.clone()).collect()).unwrap_or_default();
        let cue = self.music_ui.cue.clone().unwrap_or_default();
        let mut d = div().flex().flex_wrap().items_center().gap_1();
        if has_cue {
            d = d
                .child(button("mu-analyze", "Analyze", ACCENT).tooltip(tip("Detect tempo, check every stem is exactly the cue length, loudness and loop points — with fix buttons")).on_click(on(cx, |a, _, cx| a.music_analyze(cx))))
                .when(!missing.is_empty(), |d| {
                    let (c, n) = (cue.clone(), missing.len());
                    d.child(button("mu-genmissing", format!("Generate {n} missing layer{}", if n == 1 { "" } else { "s" }), ACCENT).tooltip(tip("One ElevenLabs music prompt per layer, with this cue's tempo, key and exact length (uses credits)")).on_click(on(cx, move |a, _, _| a.music_ui.confirm = Some(Confirm::GenerateMissing(c.clone())))))
                })
                .child(button("mu-import-top", "Import files…", MUTED).tooltip(tip("Add stems you already have as new layers of this cue")).on_click(on(cx, |a, _, cx| a.music_pick_files(cx))))
                .child(button("mu-master", "Master all", MUTED).tooltip(tip("Normalise this cue's WAV stems so the full mix lands near −14 LUFS (lengths stay bar-exact)")).on_click(on(cx, |a, _, cx| a.music_master(cx))));
        }
        d.child(button("mu-relink", "Relink", MUTED).tooltip(tip("Find stems that moved (e.g. after Accept & Import in the Review queue) by file name")).on_click(on(cx, |a, _, _| a.music_relink())))
            .child(button("mu-hooks", "Copy gameplay hooks", MUTED).tooltip(tip("C# for SetState / SetIntensity / TriggerStinger / OnBeat with this project's real names")).on_click(on(cx, |a, _, cx| a.music_copy_hooks(cx))))
            .child(div().flex_1())
            .child(
                primary("mu-build", "Build into Unity", if errors > 0 { MUTED } else { OK })
                    .tooltip(tip(if errors > 0 { "Fix the problems marked in red first" } else { "Create/update the MusicSet + MusicCue assets in the open Editor (needs the Adaptive music starter kit)" }))
                    .on_click(on(cx, |a, _, cx| a.music_build(false, cx))),
            )
    }

    fn music_confirm_card(&mut self, c: Confirm, cx: &mut Context<Self>) -> Div {
        let (title, body, ok_label): (String, String, &str) = match &c {
            Confirm::GenerateLayer(cue, l) => (
                format!("Generate “{l}” with AI?"),
                format!("Sends a music prompt to ElevenLabs (uses your ELEVENLABS_API_KEY credits; music is billed by length) and saves a WAV fitted to {}. Existing audio for this layer is replaced.", self.music_ui.project.as_ref().and_then(|p| p.cue(cue)).map(|c| view::fmt_duration(c.length_s())).unwrap_or_default()),
                "Generate",
            ),
            Confirm::GenerateMissing(cue) => {
                let n = self.music_ui.project.as_ref().and_then(|p| p.cue(cue)).map(|c| c.layers.iter().filter(|l| l.file.is_empty()).count()).unwrap_or(0);
                (format!("Generate {n} layer(s) with AI?"), "One ElevenLabs music request per layer (uses credits; about a minute each). Each stem is fitted to the cue's exact length so they stay in sync.".into(), "Generate")
            }
            Confirm::GenerateStinger(id) => (format!("Generate stinger “{id}”?"), "One short ElevenLabs sound-effect request (uses credits).".into(), "Generate"),
            Confirm::ForceBuild(paths) => ("Overwrite assets edited in Unity?".into(), format!("These were changed in Unity after the last build: {}. Building replaces those edits with the Music tab's settings. To keep one, untick “Managed By Studio” on it in Unity.", paths.join(", ")), "Overwrite"),
            Confirm::Delete(sel) => (
                match sel {
                    Sel::Cue(c) => format!("Delete cue “{c}”?"),
                    Sel::Layer(_, l) => format!("Delete layer “{l}”?"),
                    Sel::State(s) => format!("Delete state “{s}” and its transitions?"),
                    Sel::Transition(_) => "Delete this transition?".into(),
                    Sel::Stinger(s) => format!("Delete stinger “{s}”?"),
                    Sel::Parameter(q) => format!("Delete parameter “{q}”?"),
                    Sel::Project => "Delete?".into(),
                },
                "The audio files stay on disk; only the project entry is removed.".into(),
                "Delete",
            ),
        };
        let ok_color = if matches!(c, Confirm::Delete(_) | Confirm::ForceBuild(_)) { ERR } else { ACCENT };
        let c2 = c.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_3()
            .rounded_md()
            .border_1()
            .border_color(rgb(ok_color))
            .bg(rgb(PANEL2))
            .child(div().text_sm().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child(title))
            .child(div().text_xs().text_color(rgb(MUTED)).child(body))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .pt_1()
                    .child(primary("mu-confirm-ok", ok_label, ok_color).on_click(on(cx, move |a, _, cx| {
                        a.music_ui.confirm = None;
                        match c2.clone() {
                            Confirm::GenerateLayer(cue, l) => a.music_generate_layers(cue, vec![l], cx),
                            Confirm::GenerateMissing(cue) => {
                                let ls: Vec<String> = a.music_ui.project.as_ref().and_then(|p| p.cue(&cue)).map(|c| c.layers.iter().filter(|l| l.file.is_empty()).map(|l| l.id.clone()).collect()).unwrap_or_default();
                                a.music_generate_layers(cue, ls, cx);
                            }
                            Confirm::GenerateStinger(id) => a.music_generate_stinger(id, cx),
                            Confirm::ForceBuild(_) => a.music_build(true, cx),
                            Confirm::Delete(sel) => a.music_delete(sel),
                        }
                    })))
                    .child(button("mu-confirm-cancel", "Cancel", MUTED).on_click(on(cx, |a, _, _| a.music_ui.confirm = None))),
            )
    }

    pub(super) fn music_view(&mut self, projects: Vec<String>, cx: &mut Context<Self>) -> impl IntoElement {
        if self.backend.studio().is_none() {
            #[cfg(debug_assertions)]
            if self.music_navigation_lab_window().is_some() && self.music_ui.project.is_some() {
                return div().flex().flex_col().gap_2()
                    .child("Keyboard check · Silent preview, no audio device")
                    .when(self.music_ui.editing.is_some(), |d| d.child(self.music_ui.text.clone()))
                    .child(self.music_editor(cx)).into_any_element();
            }
            #[cfg(debug_assertions)]
            if self.editor_visible() && matches!(std::env::var("MAGS_CHECK_INPUT").as_deref(),Ok("music" | "music-sources")) && self.music_ui.project.is_some() {
                return div().flex().flex_col().gap_2().child("Local preview · Inspect a layer to listen to its original audio.").child(self.music_editor(cx)).into_any_element();
            }
            return div().p_4().text_sm().text_color(rgb(MUTED)).child("Open a game project to compose its adaptive music.").into_any_element();
        }
        let mut top = div().flex().flex_col().gap_2();
        if self.music_ui.project.is_some() {
            top = top.child(self.music_actions(cx));
        }
        // status line: busy → message → project headline
        let headline = view::headline(&self.music_ui.issues);
        let (msg, color) = if let Some(b) = &self.music_ui.busy {
            (format!("⏳ {b}"), ACCENT)
        } else if let Some((m, c)) = &self.music_ui.status {
            (m.clone(), *c)
        } else if self.music_ui.project.is_some() {
            (headline.0.clone(), if headline.1 == Level::Info { OK } else { level_color(headline.1) })
        } else {
            (String::new(), MUTED)
        };
        let saved = self.music_ui.saved_at.is_some_and(|t| t.elapsed().as_secs() < 3);
        top = top.child(div().flex().items_center().gap_2().child(div().flex_1().text_xs().text_color(rgb(color)).child(msg)).when(saved, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("saved ✓"))));
        if let Some(c) = self.music_ui.confirm.clone() {
            top = top.child(self.music_confirm_card(c, cx));
        }
        if let Some(t) = self.music_ui.editing.clone() {
            let text = self.music_ui.text.clone();
            let owner = text.entity_id();
            let mut bx = div().flex().flex_col().gap_1().p_2().rounded_md().bg(rgb(PANEL2)).child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_xs().text_color(rgb(ACCENT)).child(t.label()))
                    .child(div().flex_1().child(text))
                    .child(button("mu-text-cancel", "Cancel", MUTED).on_click(on(cx, move |a, w, cx| {
                        if a.music_ui.text.entity_id() == owner {
                            a.music_close_text(None, w, cx);
                        }
                    }))),
            );
            if let super::TextTarget::NewProject(kind) = t {
                let opts: Vec<(Template, String, String)> = Template::ALL.iter().map(|t| (*t, t.label().to_owned(), String::new())).collect();
                bx = bx.child(div().flex().items_center().gap_2().child(div().text_xs().text_color(rgb(MUTED)).child("Template")).child(choices("mu-newtpl", opts, &kind, cx, |a, k| a.music_ui.editing = Some(super::TextTarget::NewProject(k)))));
            }
            top = top.child(bx);
        }

        let body = if self.music_ui.project.is_none() && projects.is_empty() {
            div().flex().gap_3().child(self.music_empty_state(cx))
        } else {
            let sections = self.nav.sections.clone();
            let sidebar = self.music_sidebar(&projects, cx);
            let editor = self.music_editor(cx);
            let states = self.music_states(cx);
            let live = self.music_live_panel(cx);
            let inspector = self.music_inspector(cx);
            let wide = self.nav.window_width >= 1360.;
            div().flex().gap_3().when(!wide, |d| d.flex_col()).items_start()
                .child(div().flex().flex_col().gap_2().when(!wide, |d| d.w_full())
                    .child(sections.heading("Library", "Library")).child(sidebar))
                .child(div().min_w_0().flex().flex_col().gap_3().when(wide, |d| d.flex_1()).when(!wide, |d| d.w_full())
                    .child(sections.heading("Mix", "Cue mix")).child(editor)
                    .child(sections.heading("States", "Transitions")).child(states))
                .child(div().flex_none().flex().flex_col().gap_3()
                    .when(wide, |d| d.w(px(340.))).when(!wide, |d| d.w_full())
                    .child(sections.heading("Live", "Unity playback")).child(live)
                    .child(sections.panel("Inspector").child(inspector)))
        };
        div()
            .id("music-tab")
            .flex()
            .flex_col()
            .gap_3()
            .child(top)
            .child(body)
            .into_any_element()
    }
}
