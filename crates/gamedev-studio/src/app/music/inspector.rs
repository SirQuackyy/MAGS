//! Inspector (right column): the selected item's settings with plain labels, units, inline
//! validation messages and tooltips — plus the small controls the Music tab shares
//! (steppers, 0–1 cell sliders, choice chips).

use super::{Confirm, Sel, TextTarget};
use crate::app::perf::tip;
use crate::app::StudioApp;
use crate::widgets::{button, chip, section, theme::*};
use gpui::{div, prelude::*, px, rgb, App, ClickEvent, Context, Div, SharedString, Window};
use studio_core::music::{self, view, Curve, Issue, Level, Sync, Target, ANY, INTENSITY};

/// Click handler that runs `f` and redraws.
pub fn on<F>(cx: &mut Context<StudioApp>, f: F) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static + use<F>
where
    F: Fn(&mut StudioApp, &mut Window, &mut Context<StudioApp>) + 'static,
{
    let weak = cx.entity().downgrade();
    move |_: &ClickEvent, w: &mut Window, app: &mut App| {
        let _ = weak.update(app, |this, cx| {
            f(this, w, cx);
            cx.notify();
        });
    }
}

pub fn sid(parts: &[&str]) -> SharedString {
    SharedString::from(parts.join("-"))
}

pub fn level_color(l: Level) -> u32 {
    match l {
        Level::Error => ERR,
        Level::Warning => WARN,
        Level::Info => ACCENT,
    }
}

/// One labelled row: label (with tooltip) on the left, control on the right.
pub fn row(id: &str, label: &str, help: &str, control: impl IntoElement) -> Div {
    div()
        .flex()
        .items_center()
        .gap_2()
        .py(px(3.))
        .child(div().id(SharedString::from(format!("lbl-{id}"))).w(px(104.)).text_xs().text_color(rgb(MUTED)).child(label.to_owned()).tooltip(tip(help.to_owned())))
        .child(div().flex_1().flex().items_center().gap_1().flex_wrap().child(control))
}

/// `−  value  +` with a tooltip; `minus`/`plus` get the app.
pub fn stepper(id: &str, value: String, help: &str, cx: &mut Context<StudioApp>, minus: impl Fn(&mut StudioApp) + 'static, plus: impl Fn(&mut StudioApp) + 'static) -> Div {
    div()
        .flex()
        .items_center()
        .gap_1()
        .child(button(sid(&[id, "minus"]), "−", MUTED).tooltip(tip(format!("{help} — decrease"))).on_click(on(cx, move |a, _, _| minus(a))))
        .child(div().min_w(px(64.)).text_sm().text_color(rgb(TEXT)).child(value))
        .child(button(sid(&[id, "plus"]), "+", MUTED).tooltip(tip(format!("{help} — increase"))).on_click(on(cx, move |a, _, _| plus(a))))
}

/// Clickable 0–1 slider made of `n` cells; cells inside `[lo, hi]` are highlighted.
#[allow(clippy::too_many_arguments)]
pub fn cells(id: &str, n: usize, value: f32, lo_hi: Option<(f32, f32)>, color: u32, help: &str, cx: &mut Context<StudioApp>, set: impl Fn(&mut StudioApp, f32) + Clone + 'static) -> Div {
    let cur = view::value_cell(value, n);
    let mut d = div().flex().items_center().gap(px(1.)).h(px(16.));
    for i in 0..n {
        let v = view::cell_value(i, n);
        let inside = lo_hi.is_some_and(|(lo, hi)| v >= lo - 1e-4 && v <= hi + 1e-4);
        let bg = if i == cur { color } else if inside { 0x3b4a6b } else if i < cur && lo_hi.is_none() { 0x2f3a52 } else { PANEL2 };
        let set = set.clone();
        d = d.child(
            div()
                .id(SharedString::from(format!("{id}-c{i}")))
                .w(px(9.))
                .h(px(if i == cur { 16. } else { 12. }))
                .rounded_xs()
                .bg(rgb(bg))
                .cursor_pointer()
                .hover(|s| s.bg(rgb(color)).opacity(0.7))
                .tooltip(tip(format!("{help}: {v:.2}")))
                .on_click(on(cx, move |a, _, _| set(a, v))),
        );
    }
    d.child(div().pl_1().text_xs().text_color(rgb(TEXT)).child(format!("{value:.2}")))
}

/// Choice chips; the selected one is filled.
pub fn choices<T: Clone + PartialEq + 'static>(id: &str, options: Vec<(T, String, String)>, current: &T, cx: &mut Context<StudioApp>, set: impl Fn(&mut StudioApp, T) + Clone + 'static) -> Div {
    let mut d = div().flex().flex_wrap().gap_1();
    for (i, (v, label, help)) in options.into_iter().enumerate() {
        let on_it = &v == current;
        let set = set.clone();
        let el = div()
            .id(SharedString::from(format!("{id}-o{i}")))
            .px_2()
            .py(px(1.))
            .rounded_md()
            .border_1()
            .border_color(rgb(if on_it { ACCENT } else { BORDER }))
            .bg(rgb(if on_it { 0x2a3550 } else { PANEL }))
            .text_xs()
            .text_color(rgb(if on_it { TEXT } else { MUTED }))
            .cursor_pointer()
            .hover(|s| s.border_color(rgb(ACCENT)))
            .child(label)
            .when(!help.is_empty(), |e| e.tooltip(tip(help)))
            .on_click(on(cx, move |a, _, _| set(a, v.clone())));
        d = d.child(el);
    }
    d
}

pub fn issue_list(issues: &[&Issue]) -> Div {
    div().flex().flex_col().gap_1().children(issues.iter().map(|i| {
        div()
            .flex()
            .flex_col()
            .px_2()
            .py_1()
            .rounded_md()
            .border_l_2()
            .border_color(rgb(level_color(i.level)))
            .bg(rgb(PANEL))
            .child(div().text_xs().text_color(rgb(level_color(i.level))).child(i.message.clone()))
            .child(div().text_xs().text_color(rgb(MUTED)).child(i.hint.clone()))
    }))
}

fn text_field(id: &str, label: &str, value: &str, help: &str, target: TextTarget, cx: &mut Context<StudioApp>) -> Div {
    let shown = if value.is_empty() { "—".to_owned() } else { value.to_owned() };
    let v2 = value.to_owned();
    row(
        id,
        label,
        help,
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().flex_1().text_sm().text_color(rgb(if value.is_empty() { MUTED } else { TEXT })).child(shown))
            .child(button(sid(&[id, "edit"]), "Edit", MUTED).tooltip(tip(format!("Change {}", label.to_lowercase()))).on_click(on(cx, move |a, w, cx| a.music_begin_text(target.clone(), &v2, w, cx)))),
    )
}

fn header(title: String, subtitle: String) -> Div {
    div().flex().flex_col().pb_1().child(div().text_sm().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child(title)).child(div().text_xs().text_color(rgb(MUTED)).child(subtitle))
}

fn danger(id: &str, label: &str, sel: Sel, cx: &mut Context<StudioApp>) -> Div {
    div().pt_2().child(button(sid(&[id, "del"]), label.to_owned(), ERR).on_click(on(cx, move |a, _, _| a.music_ui.confirm = Some(Confirm::Delete(sel.clone())))))
}

fn rename(id: &str, sel: Sel, current: &str, cx: &mut Context<StudioApp>) -> gpui::Stateful<Div> {
    let cur = current.to_owned();
    button(sid(&[id, "rename"]), "Rename", MUTED).tooltip(tip("Rename — references in states, transitions and layers update too")).on_click(on(cx, move |a, w, cx| a.music_begin_text(TextTarget::Rename(sel.clone()), &cur, w, cx)))
}

impl StudioApp {
    pub(super) fn music_inspector(&mut self, cx: &mut Context<Self>) -> Div {
        let Some(p) = self.music_ui.project.clone() else {
            return div().text_xs().text_color(rgb(MUTED)).child("Open or create a music project to edit it here.");
        };
        let issues = self.music_ui.issues.clone();
        let mut d = div().flex().flex_col().gap_1();
        match self.music_ui.sel.clone() {
            Sel::Project => {
                d = d.child(header(format!("Project “{}”", p.name), format!("{}/{}.toml · {} cue(s), {} state(s)", music::MUSIC_DIR, p.name, p.cues.len(), p.states.len())));
                let states: Vec<(String, String, String)> = p.states.iter().map(|s| (s.id.clone(), s.id.clone(), format!("plays {}", s.cue))).collect();
                if !states.is_empty() {
                    d = d.child(row("pj-start", "Starts in", "The state the music plays when the game starts (MusicDirector → Play On Start).", choices("pj-start", states, &p.default_state, cx, |a, v| a.music_edit(|p| p.default_state = v))));
                }
                let sm = p.smoothing_s;
                d = d.child(row(
                    "pj-smooth",
                    "Smoothing",
                    "How long SetIntensity takes to settle (seconds). Short = snappy, long = cinematic.",
                    stepper("pj-smooth", format!("{} s", music::fmt_num(sm)), "Intensity smoothing", cx, |a| a.music_edit(|p| p.smoothing_s = (p.smoothing_s - 0.25).max(0.0)), |a| a.music_edit(|p| p.smoothing_s = (p.smoothing_s + 0.25).min(20.0))),
                ));
                let proj_issues: Vec<&Issue> = issues.iter().filter(|i| i.target == Target::Project).collect();
                d = d.child(issue_list(&proj_issues));
                d = d.child(section("HOW IT FITS TOGETHER")).child(div().text_xs().text_color(rgb(MUTED)).child(
                    "Cues are loops made of stem layers. Each layer plays over an intensity range, so raising intensity adds instruments. States (explore, combat…) choose a cue; transitions decide when the switch lands (beat, bar, phrase) and how it blends. Stingers are one-shot accents on the beat.",
                ));
            }
            Sel::Cue(id) => {
                let Some(c) = p.cue(&id).cloned() else { return d };
                d = d.child(div().flex().items_center().justify_between().child(header(c.display().to_owned(), view::cue_subtitle(&c))).child(rename("cue", Sel::Cue(id.clone()), &id, cx)));
                d = d.child(text_field("cue-title", "Title", &c.title, "Display name (the id stays the same).", TextTarget::CueTitle(id.clone()), cx));
                let (i1, i2, i3, i4, i5, i6) = (id.clone(), id.clone(), id.clone(), id.clone(), id.clone(), id.clone());
                d = d.child(row(
                    "cue-bpm",
                    "Tempo",
                    "Beats per minute. Analyze detects it from the stems; every stem of the cue must share it.",
                    stepper("cue-bpm", format!("{} BPM", music::fmt_num(c.bpm)), "Tempo", cx, move |a| a.music_edit(|p| if let Some(c) = p.cue_mut(&i1) { c.bpm = (c.bpm - 1.0).max(20.0) }), move |a| a.music_edit(|p| if let Some(c) = p.cue_mut(&i2) { c.bpm = (c.bpm + 1.0).min(400.0) })),
                ));
                d = d.child(row(
                    "cue-meter",
                    "Beats per bar",
                    "4 for 4/4, 3 for waltz time. Bars are what transitions snap to.",
                    stepper("cue-meter", format!("{}/4", c.beats_per_bar), "Beats per bar", cx, move |a| a.music_edit(|p| if let Some(c) = p.cue_mut(&i3) { c.beats_per_bar = c.beats_per_bar.saturating_sub(1).max(1) }), move |a| a.music_edit(|p| if let Some(c) = p.cue_mut(&i4) { c.beats_per_bar = (c.beats_per_bar + 1).min(16) })),
                ));
                d = d.child(row(
                    "cue-bars",
                    "Length",
                    "Bars in one loop. Stems should be exactly this long — Analyze → Fit length fixes stems that aren't.",
                    stepper("cue-bars", format!("{} bars · {}", c.bars, view::fmt_duration(c.length_s())), "Length in bars", cx, move |a| a.music_edit(|p| if let Some(c) = p.cue_mut(&i5) { c.bars = c.bars.saturating_sub(1).max(1) }), move |a| a.music_edit(|p| if let Some(c) = p.cue_mut(&i6) { c.bars = (c.bars + 1).min(512) })),
                ));
                let i7 = id.clone();
                d = d.child(row(
                    "cue-loop",
                    "Plays",
                    "Loop = background music. Once = a jingle or a transition segment.",
                    choices("cue-loop", vec![(true, "Loops".into(), "Repeats until the state changes".into()), (false, "Once".into(), "Victory jingles, transition segments".into())], &c.looped, cx, move |a, v| {
                        let i = i7.clone();
                        a.music_edit(|p| if let Some(c) = p.cue_mut(&i) { c.looped = v })
                    }),
                ));
                d = d.child(text_field("cue-key", "Key", &c.key, "Musical key used in AI prompts so the layers fit together (e.g. D minor).", TextTarget::CueKey(id.clone()), cx));
                d = d.child(text_field("cue-mood", "Mood", &c.mood, "Words for the generator: genre, instruments, feeling.", TextTarget::CueMood(id.clone()), cx));
                let mine: Vec<&Issue> = view::cue_issues(&issues, &id).into_iter().filter(|i| matches!(i.target, Target::Cue(_))).collect();
                d = d.child(issue_list(&mine));
                d = d.child(danger("cue", "Delete cue", Sel::Cue(id), cx));
            }
            Sel::Layer(cue, lid) => {
                let Some(c) = p.cue(&cue).cloned() else { return d };
                let Some(l) = c.layers.iter().find(|l| l.id == lid).cloned() else { return d };
                d = d.child(div().flex().items_center().justify_between().child(header(format!("Layer {}", l.id), format!("{} · {}", c.display(), view::layer_range_text(&l)))).child(rename("ly", Sel::Layer(cue.clone(), lid.clone()), &lid, cx)));
                let roles: Vec<(String, String, String)> = music::ROLES.iter().map(|r| (r.to_string(), r.to_string(), String::new())).collect();
                let (c1, l1) = (cue.clone(), lid.clone());
                d = d.child(row("ly-role", "Instrument", "Used for the lane colour and the AI prompt.", choices("ly-role", roles, &l.role, cx, move |a, v| {
                    let (c, l) = (c1.clone(), l1.clone());
                    a.music_edit(|p| if let Some(x) = layer_mut(p, &c, &l) { x.role = v })
                })));
                let color = view::role_color(&l.role);
                let (c2, l2, c3, l3, c4, l4) = (cue.clone(), lid.clone(), cue.clone(), lid.clone(), cue.clone(), lid.clone());
                d = d.child(row("ly-min", "Comes in at", "Intensity where this layer is fully audible (it fades in just below).", cells("ly-min", 21, l.min, None, color, "Comes in at", cx, move |a, v| {
                    let (c, l) = (c2.clone(), l2.clone());
                    a.music_edit(|p| if let Some(x) = layer_mut(p, &c, &l) { x.min = v.min(x.max) })
                })));
                d = d.child(row("ly-max", "Drops out after", "Intensity where it starts fading out (1.00 = never drops out).", cells("ly-max", 21, l.max, None, color, "Drops out after", cx, move |a, v| {
                    let (c, l) = (c3.clone(), l3.clone());
                    a.music_edit(|p| if let Some(x) = layer_mut(p, &c, &l) { x.max = v.max(x.min) })
                })));
                let (c4b, l4b) = (c4.clone(), l4.clone());
                d = d.child(row("ly-fade", "Fade width", "How gradually it blends in/out, in intensity units (0 = switches instantly, 0.1 = soft).", stepper("ly-fade", format!("{:.2}", l.fade), "Fade width", cx, move |a| {
                    let (c, l) = (c4.clone(), l4.clone());
                    a.music_edit(|p| if let Some(x) = layer_mut(p, &c, &l) { x.fade = ((x.fade - 0.05).max(0.0) * 100.0).round() / 100.0 })
                }, move |a| {
                    let (c, l) = (c4b.clone(), l4b.clone());
                    a.music_edit(|p| if let Some(x) = layer_mut(p, &c, &l) { x.fade = ((x.fade + 0.05).min(1.0) * 100.0).round() / 100.0 })
                })));
                let curves: Vec<(Curve, String, String)> = vec![
                    (Curve::Smooth, "Smooth".into(), "Gentle start and end (recommended)".into()),
                    (Curve::EqualPower, "Equal power".into(), "Keeps loudness steady while layers trade places".into()),
                    (Curve::Linear, "Linear".into(), "Straight ramp".into()),
                ];
                let (c5, l5) = (cue.clone(), lid.clone());
                d = d.child(row("ly-curve", "Fade shape", "The shape of the fade.", choices("ly-curve", curves, &l.curve, cx, move |a, v| {
                    let (c, l) = (c5.clone(), l5.clone());
                    a.music_edit(|p| if let Some(x) = layer_mut(p, &c, &l) { x.curve = v })
                })));
                let params: Vec<(String, String, String)> = p.parameter_ids().into_iter().map(|x| (x.clone(), x.clone(), String::new())).collect();
                if params.len() > 1 {
                    let (c6, l6) = (cue.clone(), lid.clone());
                    d = d.child(row("ly-param", "Follows", "Which control moves this layer: intensity or a custom parameter.", choices("ly-param", params, &l.param, cx, move |a, v| {
                        let (c, l) = (c6.clone(), l6.clone());
                        a.music_edit(|p| if let Some(x) = layer_mut(p, &c, &l) { x.param = v })
                    })));
                }
                let (c7, l7, c8, l8) = (cue.clone(), lid.clone(), cue.clone(), lid.clone());
                d = d.child(row("ly-vol", "Volume", "Layer volume in decibels (0 dB = as recorded).", stepper("ly-vol", format!("{:+.0} dB", l.volume_db), "Volume", cx, move |a| {
                    let (c, l) = (c7.clone(), l7.clone());
                    a.music_edit(|p| if let Some(x) = layer_mut(p, &c, &l) { x.volume_db = (x.volume_db - 1.0).max(-60.0) })
                }, move |a| {
                    let (c, l) = (c8.clone(), l8.clone());
                    a.music_edit(|p| if let Some(x) = layer_mut(p, &c, &l) { x.volume_db = (x.volume_db + 1.0).min(12.0) })
                })));
                d = d.child(row("ly-file", "Audio file", "Where the stem lives in the Unity project.", div().text_xs().text_color(rgb(if l.file.is_empty() { WARN } else { TEXT })).child(if l.file.is_empty() { "none yet".to_owned() } else { l.file.clone() })));
                d = d.child(text_field("ly-prompt", "AI notes", &l.prompt, "Extra words added to the generated prompt (e.g. “use brushed snare”).", TextTarget::LayerPrompt(cue.clone(), lid.clone()), cx));
                d = d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("Prompt: {}", music::layer_prompt(&c, &l, &l.prompt))));
                let (c9, l9) = (cue.clone(), lid.clone());
                d = d.child(div().flex().gap_1().pt_1().child(button("ly-gen", if l.file.is_empty() { "Generate with AI" } else { "Regenerate with AI" }, ACCENT).tooltip(tip("ElevenLabs music (uses ELEVENLABS_API_KEY credits) — fitted to exactly this cue's length")).on_click(on(cx, move |a, _, _| a.music_ui.confirm = Some(Confirm::GenerateLayer(c9.clone(), l9.clone()))))));
                let mine: Vec<&Issue> = view::issues_for(&issues, &Target::Layer(cue.clone(), lid.clone()));
                d = d.child(issue_list(&mine));
                d = d.child(danger("ly", "Delete layer", Sel::Layer(cue, lid), cx));
            }
            Sel::State(id) => {
                let Some(s) = p.state(&id).cloned() else { return d };
                d = d.child(div().flex().items_center().justify_between().child(header(format!("State {}", s.id), if p.default_state == s.id { "the music starts here".into() } else { "call SetState(\"…\") to switch here".into() })).child(rename("st", Sel::State(id.clone()), &id, cx)));
                d = d.child(div().text_xs().text_color(rgb(MUTED)).font_family(MONO).child(format!("MusicDirector.Instance.SetState(\"{}\");", s.id)));
                let cues: Vec<(String, String, String)> = p.cues.iter().map(|c| (c.id.clone(), c.display().to_owned(), view::cue_subtitle(c))).collect();
                let i1 = id.clone();
                d = d.child(row("st-cue", "Plays", "The cue this state plays (two states may share a cue with different intensity ranges).", choices("st-cue", cues, &s.cue, cx, move |a, v| {
                    let i = i1.clone();
                    a.music_edit(|p| if let Some(s) = p.states.iter_mut().find(|s| s.id == i) { s.cue = v })
                })));
                let (i2, i3) = (id.clone(), id.clone());
                d = d.child(row("st-min", "Lowest intensity", "SetIntensity values are clamped into this state's range.", cells("st-min", 21, s.min, None, ACCENT, "Lowest", cx, move |a, v| {
                    let i = i2.clone();
                    a.music_edit(|p| if let Some(s) = p.states.iter_mut().find(|s| s.id == i) { s.min = v.min(s.max) })
                })));
                d = d.child(row("st-max", "Highest intensity", "Upper end of the range.", cells("st-max", 21, s.max, None, ACCENT, "Highest", cx, move |a, v| {
                    let i = i3.clone();
                    a.music_edit(|p| if let Some(s) = p.states.iter_mut().find(|s| s.id == i) { s.max = v.max(s.min) })
                })));
                let has = s.intensity.is_some();
                let i4 = id.clone();
                d = d.child(row("st-start", "On enter", "Jump to a set intensity when the state starts, or keep the current one.", choices("st-start", vec![(false, "Keep current".into(), String::new()), (true, "Set intensity".into(), String::new())], &has, cx, move |a, v| {
                    let i = i4.clone();
                    a.music_edit(|p| if let Some(s) = p.states.iter_mut().find(|s| s.id == i) { s.intensity = if v { Some(s.intensity.unwrap_or((s.min + s.max) / 2.0)) } else { None } })
                })));
                if let Some(x) = s.intensity {
                    let i5 = id.clone();
                    d = d.child(row("st-int", "Start at", "Intensity applied when entering.", cells("st-int", 21, x, Some((s.min, s.max)), ACCENT, "Start at", cx, move |a, v| {
                        let i = i5.clone();
                        a.music_edit(|p| if let Some(s) = p.states.iter_mut().find(|s| s.id == i) { s.intensity = Some(v) })
                    })));
                }
                let i6 = id.clone();
                d = d.child(div().pt_1().child(button("st-addtr", "+ Transition into this state", MUTED).tooltip(tip("Choose how the music gets here from any state")).on_click(on(cx, move |a, _, _| {
                    let to = i6.clone();
                    a.music_edit(|p| p.transitions.push(music::Transition::new(ANY, &to, Sync::NextBar, 1.0)));
                    let n = a.music_ui.project.as_ref().map(|p| p.transitions.len()).unwrap_or(1);
                    a.music_ui.sel = Sel::Transition(n - 1);
                }))));
                let mine = view::issues_for(&issues, &Target::State(id.clone()));
                d = d.child(issue_list(&mine));
                d = d.child(danger("st", "Delete state", Sel::State(id), cx));
            }
            Sel::Transition(i) => {
                let Some(t) = p.transitions.get(i).cloned() else { return d };
                d = d.child(header(format!("{} → {}", nice(&t.from), nice(&t.to)), studio_core::music::timing::describe(&t)));
                let mut states: Vec<(String, String, String)> = vec![(ANY.into(), "any state".into(), "Matches every state".into())];
                states.extend(p.states.iter().map(|s| (s.id.clone(), s.id.clone(), String::new())));
                let states2 = states.clone();
                d = d.child(row("tr-from", "From", "Which state this rule leaves (any state = a fallback).", choices("tr-from", states, &t.from, cx, move |a, v| a.music_edit(|p| if let Some(t) = p.transitions.get_mut(i) { t.from = v }))));
                d = d.child(row("tr-to", "To", "The state it goes to.", choices("tr-to", states2, &t.to, cx, move |a, v| a.music_edit(|p| if let Some(t) = p.transitions.get_mut(i) { t.to = v }))));
                let syncs: Vec<(Sync, String, String)> = vec![
                    (Sync::Immediate, "Immediately".into(), "Right away, only crossfaded".into()),
                    (Sync::NextBeat, "Next beat".into(), "Quick and still on the beat".into()),
                    (Sync::NextBar, "Next bar".into(), "On the next downbeat (most musical)".into()),
                    (Sync::EndOfPhrase, "End of phrase".into(), "Waits for the phrase to finish (smoothest, slowest)".into()),
                ];
                d = d.child(row("tr-sync", "Switch on", "When the change lands on the music's grid.", choices("tr-sync", syncs, &t.sync, cx, move |a, v| a.music_edit(|p| if let Some(t) = p.transitions.get_mut(i) { t.sync = v }))));
                if t.sync == Sync::EndOfPhrase {
                    d = d.child(row("tr-phrase", "Phrase", "Phrase length in bars.", stepper("tr-phrase", format!("{} bars", t.phrase_bars), "Phrase length", cx, move |a| a.music_edit(|p| if let Some(t) = p.transitions.get_mut(i) { t.phrase_bars = t.phrase_bars.saturating_sub(1).max(1) }), move |a| a.music_edit(|p| if let Some(t) = p.transitions.get_mut(i) { t.phrase_bars = (t.phrase_bars + 1).min(64) }))));
                }
                d = d.child(row("tr-fade", "Crossfade", "Seconds the old and new music overlap (0 = hard cut).", stepper("tr-fade", format!("{} s", music::fmt_num(t.crossfade_s)), "Crossfade", cx, move |a| a.music_edit(|p| if let Some(t) = p.transitions.get_mut(i) { t.crossfade_s = (t.crossfade_s - 0.25).max(0.0) }), move |a| a.music_edit(|p| if let Some(t) = p.transitions.get_mut(i) { t.crossfade_s = (t.crossfade_s + 0.25).min(30.0) }))));
                let mut stingers: Vec<(Option<String>, String, String)> = vec![(None, "none".into(), String::new())];
                stingers.extend(p.stingers.iter().map(|s| (Some(s.id.clone()), s.id.clone(), "Plays on the switch point".into())));
                d = d.child(row("tr-sting", "Stinger", "A one-shot accent that covers the switch.", choices("tr-sting", stingers, &t.via_stinger, cx, move |a, v| a.music_edit(|p| if let Some(t) = p.transitions.get_mut(i) { t.via_stinger = v }))));
                let mut segs: Vec<(Option<String>, String, String)> = vec![(None, "none".into(), String::new())];
                segs.extend(p.cues.iter().filter(|c| !c.looped).map(|c| (Some(c.id.clone()), c.display().to_owned(), "Plays once, then the new cue starts".into())));
                if segs.len() > 1 || t.via_segment.is_some() {
                    d = d.child(row("tr-seg", "Bridge segment", "A one-shot cue played between the two (cues set to “Once”).", choices("tr-seg", segs, &t.via_segment, cx, move |a, v| a.music_edit(|p| if let Some(t) = p.transitions.get_mut(i) { t.via_segment = v }))));
                }
                let mine = view::issues_for(&issues, &Target::Transition(i));
                d = d.child(issue_list(&mine));
                d = d.child(danger("tr", "Delete transition", Sel::Transition(i), cx));
            }
            Sel::Stinger(id) => {
                let Some(s) = p.stinger(&id).cloned() else { return d };
                d = d.child(div().flex().items_center().justify_between().child(header(format!("Stinger {}", s.id), "one-shot accent, synced to the beat".into())).child(rename("sg", Sel::Stinger(id.clone()), &id, cx)));
                d = d.child(div().text_xs().text_color(rgb(MUTED)).font_family(MONO).child(format!("MusicDirector.Instance.TriggerStinger(\"{}\");", s.id)));
                let syncs: Vec<(Sync, String, String)> = vec![(Sync::Immediate, "Immediately".into(), String::new()), (Sync::NextBeat, "Next beat".into(), String::new()), (Sync::NextBar, "Next bar".into(), String::new())];
                let i1 = id.clone();
                d = d.child(row("sg-sync", "Plays on", "Where TriggerStinger lands on the music's grid.", choices("sg-sync", syncs, &s.sync, cx, move |a, v| {
                    let i = i1.clone();
                    a.music_edit(|p| if let Some(s) = p.stingers.iter_mut().find(|s| s.id == i) { s.sync = v })
                })));
                let (i2, i3) = (id.clone(), id.clone());
                d = d.child(row("sg-vol", "Volume", "Stinger volume in decibels.", stepper("sg-vol", format!("{:+.0} dB", s.volume_db), "Volume", cx, move |a| {
                    let i = i2.clone();
                    a.music_edit(|p| if let Some(s) = p.stingers.iter_mut().find(|s| s.id == i) { s.volume_db = (s.volume_db - 1.0).max(-60.0) })
                }, move |a| {
                    let i = i3.clone();
                    a.music_edit(|p| if let Some(s) = p.stingers.iter_mut().find(|s| s.id == i) { s.volume_db = (s.volume_db + 1.0).min(12.0) })
                })));
                d = d.child(row("sg-file", "Audio file", "Where the stinger lives in the Unity project.", div().text_xs().text_color(rgb(if s.file.is_empty() { WARN } else { TEXT })).child(if s.file.is_empty() { "none yet".to_owned() } else { s.file.clone() })));
                d = d.child(text_field("sg-prompt", "AI prompt", &s.prompt, "What the stinger should sound like.", TextTarget::StingerPrompt(id.clone()), cx));
                let i4 = id.clone();
                d = d.child(div().pt_1().child(button("sg-gen", if s.file.is_empty() { "Generate with AI" } else { "Regenerate with AI" }, ACCENT).tooltip(tip("ElevenLabs sound effects (uses ELEVENLABS_API_KEY credits)")).on_click(on(cx, move |a, _, _| a.music_ui.confirm = Some(Confirm::GenerateStinger(i4.clone()))))));
                let mine = view::issues_for(&issues, &Target::Stinger(id.clone()));
                d = d.child(issue_list(&mine));
                d = d.child(danger("sg", "Delete stinger", Sel::Stinger(id), cx));
            }
            Sel::Parameter(id) => {
                let Some(q) = p.parameters.iter().find(|q| q.id == id).cloned() else { return d };
                d = d.child(div().flex().items_center().justify_between().child(header(format!("Parameter {}", q.id), "a custom 0–1 control layers can follow".into())).child(rename("pm", Sel::Parameter(id.clone()), &id, cx)));
                d = d.child(div().text_xs().text_color(rgb(MUTED)).font_family(MONO).child(format!("MusicDirector.Instance.SetParameter(\"{}\", value);", q.id)));
                let i1 = id.clone();
                d = d.child(row("pm-def", "Starts at", "Value when the game starts.", cells("pm-def", 21, q.default, None, ACCENT, "Starts at", cx, move |a, v| {
                    let i = i1.clone();
                    a.music_edit(|p| if let Some(q) = p.parameters.iter_mut().find(|q| q.id == i) { q.default = v })
                })));
                let (i2, i3) = (id.clone(), id.clone());
                d = d.child(row("pm-sm", "Smoothing", "Seconds a change takes to settle.", stepper("pm-sm", format!("{} s", music::fmt_num(q.smoothing_s)), "Smoothing", cx, move |a| {
                    let i = i2.clone();
                    a.music_edit(|p| if let Some(q) = p.parameters.iter_mut().find(|q| q.id == i) { q.smoothing_s = (q.smoothing_s - 0.25).max(0.0) })
                }, move |a| {
                    let i = i3.clone();
                    a.music_edit(|p| if let Some(q) = p.parameters.iter_mut().find(|q| q.id == i) { q.smoothing_s = (q.smoothing_s + 0.25).min(20.0) })
                })));
                let users: Vec<String> = p.cues.iter().flat_map(|c| c.layers.iter().filter(|l| l.param == id).map(move |l| format!("{}/{}", c.id, l.id))).collect();
                d = d.child(div().text_xs().text_color(rgb(MUTED)).child(if users.is_empty() { "No layer follows it yet — pick it under a layer's “Follows”.".to_owned() } else { format!("Drives: {}", users.join(", ")) }));
                let mine = view::issues_for(&issues, &Target::Parameter(id.clone()));
                d = d.child(issue_list(&mine));
                d = d.child(danger("pm", "Delete parameter", Sel::Parameter(id), cx));
            }
        }
        let _ = INTENSITY;
        d.child(chip_hint())
    }
}

fn chip_hint() -> Div {
    div().pt_2().flex().gap_1().flex_wrap().child(chip("hover any label for help", MUTED)).child(chip("changes save automatically", MUTED))
}

fn nice(id: &str) -> String {
    if id == ANY {
        "any state".into()
    } else {
        id.to_owned()
    }
}

pub fn layer_mut<'a>(p: &'a mut music::MusicProject, cue: &str, layer: &str) -> Option<&'a mut music::Layer> {
    p.cue_mut(cue).and_then(|c| c.layers.iter_mut().find(|l| l.id == layer))
}
