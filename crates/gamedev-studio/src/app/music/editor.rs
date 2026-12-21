//! Cue editor (centre): transport, the big intensity slider, custom parameter sliders, the bar
//! ruler and one lane per stem (waveform on the bar grid, mute / solo / volume, the layer's
//! intensity range drawn under it) and the analysis results with fix buttons.

use super::inspector::{cells, on, sid};
use super::keys::{adjacent, intent, Intent};
use super::{Confirm, Sel, TextTarget};
use crate::app::perf::tip;
use crate::app::StudioApp;
use crate::app::editor::shortcuts::{Command,key};
use crate::widgets::{button, chip, primary, section, theme::*};
use gpui::{div, prelude::*, px, relative, rgb, Context, Div, KeyDownEvent, MouseButton, SharedString};
use studio_core::music::{self, mix, view, Cue, Layer, INTENSITY};
use studio_media::music::Fix;

const CONTROL_W: f32 = 196.0;
const WAVE_H: f32 = 44.0;
const SLIDER_CELLS: usize = 41;

fn unique_layer(cue: &Cue, id: &str) -> Option<usize> {
    let mut matches = cue.layers.iter().enumerate().filter(|(_, layer)| layer.id == id);
    let (index, _) = matches.next()?;
    (!id.is_empty() && matches.next().is_none()).then_some(index)
}

fn selected_layer(selection: &Sel, cue: &Cue) -> Option<usize> {
    let Sel::Layer(owner, id) = selection else { return None };
    if owner != &cue.id { return None }
    unique_layer(cue, id)
}

impl StudioApp {
    fn music_key_down(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        // The flagged shell resolves these through the shared profile at the window.
        if self.editor_visible() || ev.prefer_character_input { return; }
        let m = ev.keystroke.modifiers;
        if m.control || m.platform || m.alt || m.shift || (ev.is_held && matches!(ev.keystroke.key.as_str(),"s"|"m"|"space")) {return}
        let cmd = match ev.keystroke.key.as_str() {
            "space" => Command::PreviewPlayback,
            "m" => Command::MusicMute,
            "s" => Command::MusicSolo,
            "up" | "right" => Command::Row(true),
            "down" | "left" => Command::Row(false),
            _ => return,
        };
        self.music_preview_command(cmd,cx);
        cx.stop_propagation();
        cx.notify();
    }

    pub(in crate::app) fn music_preview_command(&mut self, cmd: Command, cx: &mut Context<Self>) {
        // A key already queued as the project changes cannot control the old mix.
        self.music_sync_session(cx);
        let ui = &mut self.music_ui;
        let Some(action) = intent(
            cmd,
            ui.confirm.is_some() || ui.editing.is_some() || ui.text.read(cx).composition_pending(),
            ui.busy.is_some(),
            ui.playing.is_some() || ui.preview_request.active(),
        ) else { return };
        let cue = ui.cue.as_deref().and_then(|name| ui.project.as_ref()?.cue(name));
        match action {
            Intent::Stop => self.music_stop(),
            Intent::Start => {
                if cue.is_some() { self.music_toggle_play(cx); }
            }
            Intent::Select(next) => {
                let Some(cue) = cue else { return };
                let Some(index) = adjacent(cue.layers.len(), selected_layer(&ui.sel, cue), next) else { return };
                let layer = &cue.layers[index];
                if unique_layer(cue, &layer.id) == Some(index) {
                    ui.sel = Sel::Layer(cue.id.clone(), layer.id.clone());
                }
            }
            Intent::Mute | Intent::Solo => {
                let Some(cue) = cue else { return };
                let Some(index) = selected_layer(&ui.sel, cue) else { return };
                let lane = ui.lanes.entry(cue.layers[index].id.clone()).or_default();
                if action == Intent::Mute { lane.mute = !lane.mute; } else { lane.solo = !lane.solo; }
                self.music_push_gains();
            }
            Intent::Intensity(increase) => {
                if cue.is_none() { return; }
                let value = ui.intensity + if increase { 0.05 } else { -0.05 };
                self.music_set_intensity(value);
            }
        }
    }

    pub(super) fn music_set_intensity(&mut self, v: f32) {
        self.music_ui.intensity = (v.clamp(0.0, 1.0) * 100.0).round() / 100.0;
        self.music_push_gains();
    }

    pub(super) fn music_editor(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(p) = self.music_ui.project.clone() else { return div() };
        let Some(c) = self.music_ui.cue.as_ref().and_then(|id| p.cue(id)).cloned() else {
            return div().flex().flex_col().gap_2().p_3().child(div().text_sm().text_color(rgb(MUTED)).child("This project has no cues yet.")).child(button("mu-firstcue", "+ Add your first cue", ACCENT).on_click(on(cx, |a, w, cx| a.music_begin_text(TextTarget::AddCue, "", w, cx))));
        };
        let standalone = self.backend.studio().is_none();
        let playing = self.music_ui.playing.as_deref() == Some(c.id.as_str());
        let flagged = self.editor_visible();
        let selected = selected_layer(&self.music_ui.sel, &c);
        let layer_status = if let Some(i) = selected {
            let id = &c.layers[i].id;
            let lane = self.music_ui.lanes.get(id).copied().unwrap_or_default();
            format!("Layer {}/{}  ·  {}{}{}", i + 1, c.layers.len(), id,
                if lane.mute { "  ·  muted" } else { "" }, if lane.solo { "  ·  solo" } else { "" })
        } else if c.layers.is_empty() {
            "No layers".into()
        } else {
            "Select a layer".into()
        };
        let hint = if flagged {
            format!("{} / {} layers   ·   {}{} intensity   ·   {} / {} mute and solo",
                key(Command::MusicLayer(false)), key(Command::MusicLayer(true)),
                key(Command::Row(true)), key(Command::Row(false)), key(Command::MusicMute), key(Command::MusicSolo))
        } else { "Space play · ↑↓ intensity · M/S mute/solo".to_owned() };
        let params = mix::param_values(&p, self.music_ui.intensity, &self.music_ui.params);
        let loading = self.music_ui.preview_request.active();
        let mix=super::preview_mix::describe(&c, &params, &self.music_ui.lanes, |file| {
            self.music_ui.waves.peaks(file).is_some()
        });
        let focus = self.music_ui.focus.clone();

        let mut root = div()
            .id("mu-editor")
            .track_focus(&focus)
            .when(flagged, |d| d.focus(|s| s.border_color(rgb(ACCENT))))
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| this.music_key_down(ev, cx)))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _: &gpui::MouseDownEvent, w, cx| {
                let f = this.music_ui.focus.clone();
                w.focus(&f, cx);
            }))
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .rounded_md()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER));

        // header + transport
        let cid = c.id.clone();
        let play_key=if self.editor_visible(){key(Command::PreviewPlayback)}else{"Space".into()};
        root = root.child(
            div()
                .flex()
                .items_center()
                .gap_3()
                .when(!standalone, |row| row.child(
                    primary("mu-play", if loading { "Cancel loading" } else if playing { "■  Stop" } else { "▶  Play" }, if playing || loading { WARN } else { OK })
                        .tooltip(tip(if cfg!(any(windows, target_os = "macos")) { format!("Play this cue’s stems together ({play_key}). Adjust intensity during playback.") } else { "Preview needs the Windows or macOS build".to_owned() }))
                        .on_click(on(cx, |a, _, cx| a.music_toggle_play(cx))),
                ))
                .child(
                    div()
                        .id("mu-cuehead")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .cursor_pointer()
                        .child(div().text_base().truncate().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child(c.display().to_owned()))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(view::cue_subtitle(&c)))
                        .tooltip(tip("Cue settings (tempo, length, key, mood) in the inspector"))
                        .on_click(on(cx, move |a, _, _| a.music_ui.sel = Sel::Cue(cid.clone()))),
                )
                .when(!flagged, |row| row.child(chip(hint.clone(), MUTED)))
                .when(flagged && !standalone, |row| row.child(chip(
                    if loading || playing { format!("{play_key} / Esc stop") } else { format!("{play_key} play") }, MUTED))),
        );
        if flagged {
            root = root.child(
                div().flex().flex_wrap().items_center().gap_2()
                    .child(div().text_xs().text_color(rgb(ACCENT)).truncate().child(layer_status))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(hint))
            );
        }

        // intensity
        let x = self.music_ui.intensity;
        root = root.child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(rgb(BG))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().id("mu-int-lbl").w(px(92.)).text_sm().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child("Intensity").tooltip(tip("What MusicDirector.SetIntensity(…) will do in the game. Click to preview; layers fade in and out over their ranges.")))
                        .child(big_slider(x, cx))
                        .child(div().w(px(110.)).text_sm().text_color(rgb(ACCENT)).child(format!("{x:.2} · {}", view::intensity_word(x)))),
                )
                .child(div().text_xs().text_color(rgb(MUTED)).pl(px(100.)).child(mix.summary)),
        );
        for q in &p.parameters {
            let id = q.id.clone();
            let v = self.music_ui.params.get(&q.id).copied().unwrap_or(q.default);
            root = root.child(div().flex().items_center().gap_2().pl_2().child(div().w(px(92.)).text_xs().text_color(rgb(MUTED)).child(q.id.clone())).child(cells(&format!("mu-pm-{}", q.id), 21, v, None, ACCENT, &q.id, cx, move |a, v| {
                a.music_ui.params.insert(id.clone(), v);
                a.music_push_gains();
            })));
        }

        // ruler + lanes
        let cols = view::cols_per_bar(c.bars);
        let total_cols = cols * c.bars as usize;
        let head = self.music_position().and_then(|pos| view::playhead_col(pos, c.length_s(), total_cols));
        root = root.child(ruler(&c, head.map(|h| h / cols)));
        for (i, l) in c.layers.iter().enumerate() {
            root = root.child(self.music_lane(&c, l, mix.levels[i], &params, cols, head, cx));
        }
        if self.editor_visible() {
            let review = self.output_root().and_then(|root| self.music_ui.review_sources(&root));
            if let Some(sources) = review.filter(|s| s.focus.is_some()) {
                let file = sources.files[sources.focus.unwrap()].file_name().unwrap_or_default().to_string_lossy().into_owned();
                let inspect = crate::app::editor::routes::measure_tool("inspect-stem", true,
                    button("mu-source", "Inspect audio", ACCENT)
                        .tooltip(tip("Open the source file in Review. Escape returns to this cue."))
                        .on_click(on(cx, move |app, window, cx| {
                            app.inspect_music_source(&sources, cx);
                            // Mouse-down focused the cue. Review needs the editor's
                            // command context after its source pane is removed.
                            if app.tab == crate::app::Tab::Review {
                                window.focus(&app.focus, cx);
                            }
                        })), cx);
                root = root.child(div().flex().items_center().gap_2().child(inspect)
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(MUTED)).child(file)));
            }
        }
        let cid2 = c.id.clone();
        root = root.when(!standalone, |d| d.child(
            div()
                .flex()
                .gap_2()
                .pl(px(CONTROL_W + 8.0))
                .child(button("mu-addlayer", "+ Add layer", MUTED).tooltip(tip("A new stem lane (drums, bass, pads, melody…)")).on_click(on(cx, move |a, w, cx| a.music_begin_text(TextTarget::AddLayer(cid2.clone()), "", w, cx))))
                .child(button("mu-import", "Import files…", MUTED).tooltip(tip("Add stems you already have (WAV/OGG/MP3/FLAC) — or drop files on this tab")).on_click(on(cx, |a, _, cx| a.music_pick_files(cx)))),
        ));

        if let Some(a) = self.music_ui.analysis.as_ref().filter(|a| a.cue == c.id) {
            let (stems, notes, unreadable) = (a.stems.iter().map(|(l, s)| (l.clone(), s.clone())).collect(), a.notes.clone(), a.unreadable.clone());
            root = root.child(self.music_analysis_panel(&c, stems, notes, unreadable, cx));
        }
        div().child(root)
    }

    #[allow(clippy::too_many_arguments)]
    fn music_lane(&mut self, c: &Cue, l: &Layer, level: Option<f32>, params: &std::collections::BTreeMap<String, f32>, cols: usize, head: Option<usize>, cx: &mut Context<Self>) -> gpui::Stateful<Div> {
        let color = view::role_color(&l.role);
        let lane = self.music_ui.lanes.get(&l.id).copied().unwrap_or_default();
        let selected = self.music_ui.sel == Sel::Layer(c.id.clone(), l.id.clone());
        let gain = level.unwrap_or_default();
        let x = params.get(&l.param).copied().unwrap_or(0.0);
        let status = if lane.mute { "muted".to_owned() } else if level.is_none() { "no source ready".into() } else if gain>0. { format!("{:.0}% gain", gain*100.) } else { "silent".into() };
        let (cid, lid) = (c.id.clone(), l.id.clone());

        let (m_c, m_l) = (cid.clone(), lid.clone());
        let (s_c, s_l) = (cid.clone(), lid.clone());
        let controls = div()
            .w(px(CONTROL_W))
            .flex_none()
            .flex()
            .flex_col()
            .gap_1()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().size(px(10.)).rounded_full().bg(rgb(color)))
                    .child(div().flex_1().text_sm().text_color(rgb(if gain > 0.0 { TEXT } else { MUTED })).truncate().child(l.id.clone()))
                    .child(toggle(&format!("mu-m-{}", l.id), "M", lane.mute, ERR, &format!("Mute this lane in the preview ({})", if self.editor_visible(){key(Command::MusicMute)}else{"M".into()}), cx, move |a| {
                        let e = a.music_ui.lanes.entry(m_l.clone()).or_default();
                        e.mute = !e.mute;
                        let _ = &m_c;
                        a.music_push_gains();
                    }))
                    .child(toggle(&format!("mu-s-{}", l.id), "S", lane.solo, WARN, &format!("Solo this lane in the preview ({})", if self.editor_visible(){key(Command::MusicSolo)}else{"S".into()}), cx, move |a| {
                        let e = a.music_ui.lanes.entry(s_l.clone()).or_default();
                        e.solo = !e.solo;
                        let _ = &s_c;
                        a.music_push_gains();
                    })),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} · {:+.0} dB · {}", if l.role.is_empty() { "other" } else { l.role.as_str() }, l.volume_db, status)))
            .child(meter(gain, color));

        let wave: Div = if l.file.is_empty() {
            let (g_c, g_l) = (cid.clone(), lid.clone());
            div()
                .flex_1()
                .h(px(WAVE_H))
                .flex()
                .items_center()
                .justify_center()
                .gap_2()
                .rounded_sm()
                .border_1()
                .border_color(rgb(BORDER))
                .child(div().text_xs().text_color(rgb(MUTED)).child("No audio yet —"))
                .child(button(sid(&["mu-gen", &l.id]), "Generate with AI", ACCENT).tooltip(tip("ElevenLabs, fitted to this cue's exact length (uses credits)")).on_click(on(cx, move |a, _, _| a.music_ui.confirm = Some(Confirm::GenerateLayer(g_c.clone(), g_l.clone())))))
                .child(button(sid(&["mu-imp", &l.id]), "Import…", MUTED).on_click(on(cx, |a, _, cx| a.music_pick_files(cx))))
        } else {
            match self.music_ui.waves.peaks(&l.file) {
                Some(peaks) => waveform(peaks, c.bars as usize, cols, head, color, gain > 0.0, WAVE_H),
                None => div().flex_1().h(px(WAVE_H)).flex().items_center().pl_2().rounded_sm().bg(rgb(BG)).text_xs().text_color(rgb(MUTED)).child(self.music_ui.waves.status(&l.file)),
            }
        };

        div()
            .id(SharedString::from(format!("mu-lane-{}", l.id)))
            .flex()
            .gap_2()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(if selected { ACCENT } else { PANEL }))
            .cursor_pointer()
            .hover(|s| s.bg(rgb(PANEL2)))
            .on_click(on(cx, move |a, _, _| a.music_ui.sel = Sel::Layer(cid.clone(), lid.clone())))
            .child(controls)
            .child(div().flex_1().flex().flex_col().gap(px(3.)).child(wave).child(range_track(l, x, color)))
    }

    fn music_analysis_panel(&mut self, c: &Cue, stems: Vec<(String, studio_media::music::StemAnalysis)>, notes: Vec<studio_media::music::AlignmentNote>, unreadable: Vec<(String, String)>, cx: &mut Context<Self>) -> Div {
        let mut d = div().flex().flex_col().gap_1().p_2().rounded_md().bg(rgb(BG)).child(section("ANALYSIS"));
        for (layer, s) in &stems {
            let bpm = match s.bpm {
                Some(b) if s.bpm_confidence >= 0.35 => format!("{} BPM", music::fmt_num(b)),
                Some(b) => format!("~{} BPM (unsure)", music::fmt_num(b)),
                None => "no clear beat".into(),
            };
            let loud = s.integrated_lufs.map(|l| format!("{l:.1} LUFS")).unwrap_or_else(|| "silent".into());
            d = d.child(div().text_xs().text_color(rgb(TEXT)).child(format!("{layer}: {bpm} · {} · {loud}", view::fmt_duration(s.duration_s))));
        }
        for (layer, e) in &unreadable {
            d = d.child(div().text_xs().text_color(rgb(ERR)).child(format!("{layer}: can't read — {e}")));
        }
        if notes.is_empty() && !stems.is_empty() {
            d = d.child(div().text_xs().text_color(rgb(OK)).child(format!("All stems are {} bars at {} BPM — they will stay in sync.", c.bars, music::fmt_num(c.bpm))));
        }
        for (k, n) in notes.into_iter().enumerate() {
            let layer = stems.get(n.stem).map(|s| s.0.clone());
            let color = match n.level {
                "error" => ERR,
                "warning" => WARN,
                _ => ACCENT,
            };
            let mut r = div().flex().items_center().gap_2().child(div().flex_1().text_xs().text_color(rgb(color)).child(n.message.clone()));
            if let Some(fix) = n.fix.clone() {
                let label = match &fix {
                    Fix::FitLength { .. } => format!("Fit to {} bars", c.bars),
                    Fix::UseTempo { bpm } => format!("Use {} BPM", music::fmt_num(*bpm)),
                    Fix::UseBars { bars } => format!("Set {bars} bars"),
                    Fix::Declick => "Smooth the loop point".into(),
                };
                let help = match &fix {
                    Fix::FitLength { .. } => "Trims (with a short fade) or pads the file to exactly the cue length — writes a WAV",
                    Fix::UseTempo { .. } => "Changes the cue's tempo to what the stem sounds like",
                    Fix::UseBars { .. } => "Changes the cue's length to match the stem",
                    Fix::Declick => "Adds 8 ms fades at both ends so the loop doesn't click",
                };
                let cid = c.id.clone();
                r = r.child(button(SharedString::from(format!("mu-fix-{k}")), label, ACCENT).tooltip(tip(help)).on_click(on(cx, move |a, _, cx| a.music_apply_fix(cid.clone(), layer.clone(), fix.clone(), cx))));
            }
            d = d.child(r);
        }
        d
    }
}

fn toggle(id: &str, label: &str, on_state: bool, color: u32, help: &str, cx: &mut Context<StudioApp>, f: impl Fn(&mut StudioApp) + 'static) -> gpui::Stateful<Div> {
    div()
        .id(SharedString::from(id.to_owned()))
        .w(px(20.))
        .h(px(18.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_sm()
        .border_1()
        .border_color(rgb(if on_state { color } else { BORDER }))
        .bg(rgb(if on_state { color } else { PANEL }))
        .text_xs()
        .text_color(rgb(if on_state { BG } else { MUTED }))
        .cursor_pointer()
        .child(label.to_owned())
        .tooltip(tip(help.to_owned()))
        .on_click(on(cx, move |a, _, _| f(a)))
}

fn meter(gain: f32, color: u32) -> Div {
    div().h(px(4.)).w_full().rounded_sm().bg(rgb(BG)).child(div().h_full().rounded_sm().w(relative(gain.clamp(0.0, 1.0))).bg(rgb(color)))
}

fn big_slider(x: f32, cx: &mut Context<StudioApp>) -> Div {
    let cur = view::value_cell(x, SLIDER_CELLS);
    let mut d = div().flex_1().flex().items_center().gap(px(2.)).h(px(26.));
    for i in 0..SLIDER_CELLS {
        let v = view::cell_value(i, SLIDER_CELLS);
        let filled = i <= cur;
        d = d.child(
            div()
                .id(SharedString::from(format!("mu-int-{i}")))
                .flex_1()
                .h(px(if i == cur { 26. } else { 18. }))
                .rounded_sm()
                .bg(rgb(if i == cur { ACCENT } else if filled { 0x3b4a6b } else { PANEL2 }))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(ACCENT)).opacity(0.7))
                .tooltip(tip(format!("Intensity {v:.2} ({})", view::intensity_word(v))))
                .on_click(on(cx, move |a, _, _| a.music_set_intensity(v))),
        );
    }
    d
}

/// Bar numbers above the lanes; the playing bar is highlighted.
fn ruler(c: &Cue, playing_bar: Option<usize>) -> Div {
    let labels = view::ruler_labels(c.bars);
    div().flex().gap_2().child(div().w(px(CONTROL_W)).flex_none().text_xs().text_color(rgb(MUTED)).child("bars")).child(div().flex_1().flex().children(labels.into_iter().enumerate().map(move |(b, l)| {
        let on = playing_bar == Some(b);
        div()
            .flex_1()
            .border_l_1()
            .border_color(rgb(if b % 4 == 0 { MUTED } else { BORDER }))
            .pl(px(2.))
            .text_xs()
            .text_color(rgb(if on { ACCENT } else { MUTED }))
            .child(l.unwrap_or_default())
    })))
}

/// Waveform columns grouped per bar (bar lines between groups), playhead column highlighted.
pub(super) fn waveform(peaks: &[(f32, f32)], bars: usize, cols: usize, head: Option<usize>, color: u32, audible: bool, height: f32) -> Div {
    let heights = view::resample_peaks(peaks, bars * cols);
    let mut d = div().flex_1().h(px(height)).flex().rounded_sm().bg(rgb(BG)).overflow_hidden();
    for b in 0..bars {
        let mut bar = div().flex_1().h_full().flex().items_center().gap(px(1.)).border_l_1().border_color(rgb(if b % 4 == 0 { 0x3a4152 } else { 0x262a33 }));
        for k in 0..cols {
            let i = b * cols + k;
            let h = heights.get(i).copied().unwrap_or(0.0);
            let is_head = head == Some(i);
            bar = bar.child(div().flex_1().h(px((h * height).max(1.0))).rounded_xs().bg(rgb(if is_head { 0xffffff } else { color })).opacity(if is_head { 1.0 } else if audible { 0.9 } else { 0.3 }));
        }
        d = d.child(bar);
    }
    d
}

/// The layer's intensity range under its waveform: fade zones lighter, the current value marked.
fn range_track(l: &Layer, x: f32, color: u32) -> Div {
    let segs = view::range_segments(l);
    let mut track = div().flex().h(px(6.)).w_full().rounded_sm().overflow_hidden().bg(rgb(PANEL2));
    for (w, kind) in segs {
        track = track.child(div().h_full().w(relative(w)).bg(rgb(match kind {
            2 => color,
            1 => 0x4a5570,
            _ => PANEL2,
        })));
    }
    let follows = if l.param == INTENSITY { String::new() } else { format!(" ({})", l.param) };
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().flex_1().flex().flex_col().gap(px(1.)).child(track).child(div().flex().h(px(4.)).child(div().w(relative(x.clamp(0.0, 1.0)))).child(div().w(px(2.)).h_full().bg(rgb(ACCENT)))))
        .child(div().w(px(150.)).text_xs().text_color(rgb(MUTED)).truncate().child(format!("Range {:.2}–{:.2}{follows}", l.min, l.max)))
}

#[test]
fn selection_is_scoped_to_an_unambiguous_layer_in_the_current_cue() {
    let mut project = music::template(music::Template::Action, "Keys");
    let cue = &mut project.cues[0];
    let layer = cue.layers[0].clone();
    let selected = Sel::Layer(cue.id.clone(), layer.id.clone());
    assert_eq!(selected_layer(&selected, cue), Some(0));
    assert_eq!(selected_layer(&Sel::Cue(cue.id.clone()), cue), None);
    assert_eq!(selected_layer(&Sel::Layer("other".into(), layer.id.clone()), cue), None);
    assert_eq!(selected_layer(&Sel::Layer(cue.id.clone(), "removed".into()), cue), None);
    cue.layers.push(layer);
    assert_eq!(selected_layer(&selected, cue), None);
}
