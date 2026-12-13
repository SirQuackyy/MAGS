//! Difficulty tab: dynamic difficulty profiles (`Design/difficulty/<name>.toml`) — target
//! experience presets, director settings, level-driven parameter curves, Monte Carlo simulation
//! on the recorded playtests, fitting, and "Apply to Unity" (writes the `difficulty` starter kit's
//! DifficultyProfile asset in the open Editor). Agents have the same actions as MCP tools
//! (`difficulty_profile`, `difficulty_simulate`, `difficulty_fit`).

use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*};
use gpui::{div, prelude::*, px, relative, rgb, Context, SharedString};
use std::sync::Arc;
use studio_core::difficulty::{self, DifficultyProfile, FitResult, SimOptions, SimReport};
use studio_core::events::Level;

#[derive(Default)]
pub(super) struct DifficultyUi {
    profiles: Vec<String>,
    profile: Option<DifficultyProfile>,
    dirty: bool,
    sim: Option<Arc<SimReport>>,
    fit: Option<Arc<FitResult>>,
    busy: Option<&'static str>,
    error: Option<String>,
    loaded: bool,
}

/// Editable numbers (so one stepper widget serves them all).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Field {
    Deaths,
    Band,
    Damage,
    Initial,
    Min,
    Max,
    Gain,
    Hysteresis,
    MaxStep,
    Interval,
    Window,
    Assist,
    Elasticity,
}

/// (field, label, step, min, max, tooltip-ish hint)
pub(super) const FIELDS: &[(Field, &str, f64, f64, f64, &str)] = &[
    (Field::Deaths, "Target deaths / 10 min", 0.5, 0.0, 60.0, "how often players should die when it feels right"),
    (Field::Band, "± band", 0.5, 0.0, 30.0, "no adjustment while the death rate is inside target ± band"),
    (Field::Damage, "Target damage / min (0 = off)", 5.0, 0.0, 1000.0, "optional second signal, in Health units"),
    (Field::Initial, "Initial level", 0.05, 0.0, 1.0, "difficulty a new player starts at (0 = easiest)"),
    (Field::Min, "Min level", 0.05, 0.0, 1.0, "never easier than this"),
    (Field::Max, "Max level", 0.05, 0.0, 1.0, "never harder than this"),
    (Field::Gain, "Gain", 0.05, 0.0, 2.0, "how strongly the director reacts"),
    (Field::Hysteresis, "Hysteresis", 0.05, 0.0, 0.85, "dead zone that stops the level from wobbling"),
    (Field::MaxStep, "Max step", 0.05, 0.05, 1.0, "largest change per update"),
    (Field::Interval, "Update every (s)", 5.0, 5.0, 600.0, "how often the level may change"),
    (Field::Window, "Signal window (s)", 30.0, 30.0, 3600.0, "how far back the director looks"),
    (Field::Assist, "Assist mode cap", 0.05, 0.0, 1.0, "max level when the player turns on assist mode"),
    (Field::Elasticity, "Simulation: deaths ×, level 0 → 1", 0.5, 1.0, 50.0, "model assumption: how strongly difficulty changes the death rate"),
];

pub(super) fn get(p: &DifficultyProfile, f: Field) -> f64 {
    match f {
        Field::Deaths => p.target.deaths_per_10min,
        Field::Band => p.target.band,
        Field::Damage => p.target.damage_per_min,
        Field::Initial => p.director.initial,
        Field::Min => p.director.min,
        Field::Max => p.director.max,
        Field::Gain => p.director.gain,
        Field::Hysteresis => p.director.hysteresis,
        Field::MaxStep => p.director.max_step,
        Field::Interval => p.director.update_interval_s,
        Field::Window => p.director.window_s,
        Field::Assist => p.assist_level,
        Field::Elasticity => p.elasticity,
    }
}

/// Step a field by `dir` steps within its bounds (rounded to the step to avoid float drift).
pub(super) fn nudge(p: &mut DifficultyProfile, f: Field, dir: f64) {
    let (_, _, step, lo, hi, _) = *FIELDS.iter().find(|x| x.0 == f).expect("field");
    let v = ((get(p, f) + dir * step) / step).round() * step;
    let v = (v.clamp(lo, hi) * 1000.0).round() / 1000.0;
    let slot = match f {
        Field::Deaths => &mut p.target.deaths_per_10min,
        Field::Band => &mut p.target.band,
        Field::Damage => &mut p.target.damage_per_min,
        Field::Initial => &mut p.director.initial,
        Field::Min => &mut p.director.min,
        Field::Max => &mut p.director.max,
        Field::Gain => &mut p.director.gain,
        Field::Hysteresis => &mut p.director.hysteresis,
        Field::MaxStep => &mut p.director.max_step,
        Field::Interval => &mut p.director.update_interval_s,
        Field::Window => &mut p.director.window_s,
        Field::Assist => &mut p.assist_level,
        Field::Elasticity => &mut p.elasticity,
    };
    *slot = v;
}

/// A parameter curve sampled at 5 levels for the mini chart (value, fraction of the max).
pub(super) fn curve_samples(points: &[[f64; 2]]) -> Vec<(f64, f64, f32)> {
    let levels = [0.0, 0.25, 0.5, 0.75, 1.0];
    let vals: Vec<f64> = levels.iter().map(|l| difficulty::eval_points(points, *l)).collect();
    let max = vals.iter().cloned().fold(0.0_f64, f64::max).max(1e-9);
    levels.iter().zip(vals).map(|(l, v)| (*l, v, (v / max).clamp(0.0, 1.0) as f32)).collect()
}

/// Next unused profile name (`default`, `profile-2`, …).
pub(super) fn next_name(existing: &[String]) -> String {
    if !existing.iter().any(|n| n == "default") {
        return "default".into();
    }
    (2..).map(|i| format!("profile-{i}")).find(|n| !existing.contains(n)).unwrap()
}

impl StudioApp {
    fn dd_reload(&mut self) {
        let Some(s) = self.backend.studio() else { return };
        self.difficulty_ui.profiles = difficulty::list_profiles(&s.paths.root);
        if self.difficulty_ui.profile.is_none() {
            if let Some(first) = self.difficulty_ui.profiles.first() {
                self.difficulty_ui.profile = difficulty::load_profile(&s.paths.root, first).ok();
            }
        }
    }

    fn dd_open(&mut self, name: &str) {
        let Some(s) = self.backend.studio() else { return };
        match difficulty::load_profile(&s.paths.root, name) {
            Ok(p) => {
                self.difficulty_ui.profile = Some(p);
                self.difficulty_ui.dirty = false;
                self.difficulty_ui.sim = None;
                self.difficulty_ui.fit = None;
                self.difficulty_ui.error = None;
            }
            Err(e) => self.difficulty_ui.error = Some(format!("{e:#}")),
        }
    }

    fn dd_save(&mut self) {
        let Some(s) = self.backend.studio() else { return };
        let Some(p) = self.difficulty_ui.profile.clone() else { return };
        match difficulty::save_profile(&s.paths.root, &p) {
            Ok(path) => {
                self.difficulty_ui.dirty = false;
                self.difficulty_ui.error = None;
                self.backend.log(Level::Info, "difficulty", format!("saved {}", path.display()));
                self.difficulty_ui.profiles = difficulty::list_profiles(&s.paths.root);
            }
            Err(e) => self.difficulty_ui.error = Some(format!("{e:#}")),
        }
    }

    fn dd_run<T: Send + 'static>(&mut self, busy: &'static str, f: impl FnOnce() -> anyhow::Result<T> + Send + 'static, done: impl FnOnce(&mut StudioApp, T) + 'static, cx: &mut Context<Self>) {
        if self.difficulty_ui.busy.is_some() {
            return;
        }
        self.difficulty_ui.busy = Some(busy);
        self.difficulty_ui.error = None;
        let h = self.backend.rt.spawn_blocking(f);
        cx.spawn(async move |this, cx| {
            let r = h.await.map_err(|e| anyhow::anyhow!("worker failed: {e}")).and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                app.difficulty_ui.busy = None;
                match r {
                    Ok(v) => done(app, v),
                    Err(e) => app.difficulty_ui.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn dd_simulate(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let Some(p) = self.difficulty_ui.profile.clone() else { return };
        let root = s.paths.root.clone();
        self.dd_run("Simulating on recorded playtests…", move || {
            let sessions = difficulty::load_sessions(&root, None);
            difficulty::simulate(&p, &sessions, &SimOptions::default())
        }, |app, r| app.difficulty_ui.sim = Some(Arc::new(r)), cx);
    }

    fn dd_fit(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let Some(p) = self.difficulty_ui.profile.clone() else { return };
        let root = s.paths.root.clone();
        self.dd_run("Fitting the director (grid search)…", move || {
            let sessions = difficulty::load_sessions(&root, None);
            difficulty::fit(&p, &sessions, &SimOptions { runs: 20, ..Default::default() })
        }, |app, r| app.difficulty_ui.fit = Some(Arc::new(r)), cx);
    }

    fn dd_apply_unity(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let Some(p) = self.difficulty_ui.profile.clone() else { return };
        if self.difficulty_ui.busy.is_some() {
            return;
        }
        self.difficulty_ui.busy = Some("Writing the DifficultyProfile asset…");
        let h = self.backend.rt.spawn(async move { s.difficulty_apply(&p).await });
        cx.spawn(async move |this, cx| {
            let r = h.await.map_err(|e| anyhow::anyhow!("worker failed: {e}")).and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                app.difficulty_ui.busy = None;
                if let Err(e) = r {
                    app.difficulty_ui.error = Some(format!("{e:#}"));
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn dd_install_kit(&mut self) {
        let Some(s) = self.backend.studio() else { return };
        match studio_core::unity_requests::install_starter_kit(&s.paths.root, "difficulty") {
            Ok(r) => self.backend.log(Level::Info, "difficulty", format!("installed {} — {} file(s) written, {} kept as edited; Unity compiles it on focus", r.kits.join(" + "), r.written.len(), r.skipped_modified.len())),
            Err(e) => self.difficulty_ui.error = Some(format!("{e:#}")),
        }
    }

    fn dd_stepper(&self, i: usize, f: Field, label: &str, hint: &str, p: &DifficultyProfile, cx: &mut Context<Self>) -> gpui::Div {
        let v = get(p, f);
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().w(px(190.)).text_xs().text_color(rgb(TEXT)).child(label.to_owned()))
            .child(button(SharedString::from(format!("dd-m{i}")), "−", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(p) = this.difficulty_ui.profile.as_mut() {
                    nudge(p, f, -1.0);
                    this.difficulty_ui.dirty = true;
                }
                cx.notify();
            })))
            .child(div().w(px(56.)).text_xs().font_family(MONO).text_color(rgb(ACCENT)).child(format!("{v:.2}")))
            .child(button(SharedString::from(format!("dd-p{i}")), "+", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(p) = this.difficulty_ui.profile.as_mut() {
                    nudge(p, f, 1.0);
                    this.difficulty_ui.dirty = true;
                }
                cx.notify();
            })))
            .child(div().flex_1().text_xs().text_color(rgb(MUTED)).truncate().child(hint.to_owned()))
    }

    pub(super) fn difficulty_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        if self.backend.studio().is_none() {
            return div().text_xs().text_color(rgb(MUTED)).child("Open a project to tune its dynamic difficulty.");
        }
        if !self.difficulty_ui.loaded {
            self.difficulty_ui.loaded = true;
            self.dd_reload();
        }
        let ui = &self.difficulty_ui;
        let mut col = div().flex().flex_col().gap_1();
        col = col.child(div().text_xs().text_color(rgb(MUTED)).child(
            "Dynamic difficulty keeps players in the flow band: the game's DifficultyDirector watches deaths, damage, checkpoint time and accuracy and nudges a 0–1 level that scales enemy health, damage, spawn rate, aim assist… Tune the target here, simulate it on your recorded playtests, fit it, then Apply to Unity.",
        ));

        // ---- profiles
        let mut bar = div().flex().flex_wrap().items_center().gap_1();
        let current = ui.profile.as_ref().map(|p| p.name.clone());
        for (i, n) in ui.profiles.iter().enumerate() {
            let (n2, on) = (n.clone(), current.as_deref() == Some(n.as_str()));
            bar = bar.child(button(SharedString::from(format!("dd-pr{i}")), n.clone(), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.dd_open(&n2);
                cx.notify();
            })));
        }
        let new_name = next_name(&ui.profiles);
        bar = bar.child(button("dd-new", format!("+ New “{new_name}”"), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
            this.difficulty_ui.profile = Some(DifficultyProfile { name: new_name.clone(), ..Default::default() });
            this.difficulty_ui.dirty = true;
            this.difficulty_ui.sim = None;
            this.difficulty_ui.fit = None;
            cx.notify();
        })));
        bar = bar.child(button("dd-kit", "Install difficulty kit", MUTED).on_click(cx.listener(|this, _, _, cx| {
            this.dd_install_kit();
            cx.notify();
        })));
        col = col.child(desk.heading("Profiles", "Profiles")).child(bar);
        if let Some(b) = ui.busy {
            col = col.child(div().text_xs().text_color(rgb(WARN)).child(b));
        }
        if let Some(e) = &ui.error {
            col = col.child(div().text_xs().text_color(rgb(ERR)).child(e.clone()));
        }
        let Some(p) = ui.profile.clone() else {
            return col.child(div().text_xs().text_color(rgb(MUTED)).child("No difficulty profile yet — press + New, pick a target experience, Save, then Apply to Unity (after installing the kit)."));
        };
        let problems = p.problems();

        // ---- actions
        let mut acts = div().flex().flex_wrap().items_center().gap_1().child(chip(if ui.dirty { "unsaved" } else { "saved" }, if ui.dirty { WARN } else { OK }));
        acts = acts
            .child(primary("dd-save", "Save", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                this.dd_save();
                cx.notify();
            })))
            .child(button("dd-sim", "Simulate", ACCENT).on_click(cx.listener(|this, _, _, cx| this.dd_simulate(cx))))
            .child(button("dd-fit", "Fit to playtests", ACCENT).on_click(cx.listener(|this, _, _, cx| this.dd_fit(cx))))
            .child(button("dd-apply", "Apply to Unity", OK).on_click(cx.listener(|this, _, _, cx| this.dd_apply_unity(cx))));
        col = col.child(acts);
        for pr in &problems {
            col = col.child(div().text_xs().text_color(rgb(ERR)).child(format!("• {pr}")));
        }

        // ---- target experience
        col = col.child(desk.heading("Target", "Target"));
        let mut presets = div().flex().gap_1();
        for (i, (name, deaths, band)) in difficulty::EXPERIENCES.iter().enumerate() {
            let on = (p.target.deaths_per_10min - deaths).abs() < 1e-9 && (p.target.band - band).abs() < 1e-9;
            let (d, b) = (*deaths, *band);
            presets = presets.child(button(SharedString::from(format!("dd-x{i}")), format!("{name} ({d:.0} ±{b:.0} deaths/10 min)"), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(p) = this.difficulty_ui.profile.as_mut() {
                    p.target.deaths_per_10min = d;
                    p.target.band = b;
                    this.difficulty_ui.dirty = true;
                }
                cx.notify();
            })));
        }
        col = col.child(presets);
        let adaptive = p.enabled;
        col = col.child(
            div().flex().gap_1().child(button("dd-on", if adaptive { "● Adaptive" } else { "○ Adaptive" }, if adaptive { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                if let Some(p) = this.difficulty_ui.profile.as_mut() {
                    p.enabled = true;
                    this.difficulty_ui.dirty = true;
                }
                cx.notify();
            }))).child(button("dd-off", if adaptive { "○ Fixed (no DDA)" } else { "● Fixed (no DDA)" }, if adaptive { MUTED } else { ACCENT }).on_click(cx.listener(|this, _, _, cx| {
                if let Some(p) = this.difficulty_ui.profile.as_mut() {
                    p.enabled = false;
                    this.difficulty_ui.dirty = true;
                }
                cx.notify();
            }))),
        );
        for (i, (f, label, _, _, _, hint)) in FIELDS.iter().enumerate() {
            if i == 3 {
                col = col.child(desk.heading("Director", "Director"));
            }
            col = col.child(self.dd_stepper(i, *f, label, hint, &p, cx));
        }

        // ---- parameter curves
        col = col.child(desk.heading("Parameters", "PARAMETERS DRIVEN BY THE LEVEL (value at level 0 · 0.25 · 0.5 · 0.75 · 1)"));
        for (pi, par) in p.parameters.iter().enumerate() {
            let mut bars = div().flex().items_end().gap_1().h(px(28.));
            for (k, (_, v, frac)) in curve_samples(&par.points).into_iter().enumerate() {
                bars = bars.child(div().id(SharedString::from(format!("dd-c{pi}-{k}"))).w(px(14.)).h(relative(frac.max(0.05))).bg(rgb(ACCENT)).rounded_sm().tooltip(super::perf::tip(format!("{v:.2}"))));
            }
            let mut pts = div().flex().gap_1();
            for (k, q) in par.points.iter().enumerate() {
                let (pi2, k2) = (pi, k);
                pts = pts
                    .child(div().text_xs().font_family(MONO).text_color(rgb(MUTED)).child(format!("L{:.2}:", q[0])))
                    .child(button(SharedString::from(format!("dd-q{pi}-{k}m")), "−", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = this.difficulty_ui.profile.as_mut() {
                            let v = &mut p.parameters[pi2].points[k2][1];
                            *v = ((*v - 0.05) * 100.0).round() / 100.0;
                            this.difficulty_ui.dirty = true;
                        }
                        cx.notify();
                    })))
                    .child(div().text_xs().font_family(MONO).text_color(rgb(ACCENT)).child(format!("{:.2}", q[1])))
                    .child(button(SharedString::from(format!("dd-q{pi}-{k}p")), "+", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(p) = this.difficulty_ui.profile.as_mut() {
                            let v = &mut p.parameters[pi2].points[k2][1];
                            *v = ((*v + 0.05) * 100.0).round() / 100.0;
                            this.difficulty_ui.dirty = true;
                        }
                        cx.notify();
                    })));
            }
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(170.)).text_xs().text_color(rgb(TEXT)).child(format!("{} ({})", par.label, par.name)))
                    .child(bars)
                    .child(pts),
            );
        }
        col = col.child(div().text_xs().text_color(rgb(MUTED)).child("In game code: `float hp = baseHp * DifficultyDirector.Get(\"enemy_health\");` — put PlayerHealthSignals on the player so deaths and damage count in every build."));

        // ---- simulation
        if let Some(r) = ui.sim.clone() {
            col = col.child(desk.heading("Simulation", "Simulation")).child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                "{} session(s): {:.0}% of time in the flow band · {:.1} deaths/10 min · {:.1} level changes of direction per session",
                r.sessions.len(),
                r.mean_time_in_band * 100.0,
                r.mean_deaths_per_10min,
                r.mean_oscillations
            )));
            for n in &r.notes {
                col = col.child(div().text_xs().text_color(rgb(WARN)).child(n.clone()));
            }
            for (si, s) in r.sessions.iter().enumerate().take(12) {
                let step = s.level.len().div_ceil(48).max(1);
                let mut spark = div().flex().items_end().gap_px().h(px(24.)).w(px(260.));
                for (k, x) in s.level.iter().enumerate().filter(|(k, _)| k % step == 0) {
                    spark = spark.child(div().id(SharedString::from(format!("dd-s{si}-{k}"))).flex_1().h(relative((x[1] as f32).clamp(0.04, 1.0))).bg(rgb(if s.time_in_band >= 0.6 { OK } else { WARN })).tooltip(super::perf::tip(format!("{:.0}s: level {:.2} (p10 {:.2} · p90 {:.2})", x[0], x[1], x[2], x[3]))));
                }
                col = col.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().w(px(160.)).truncate().text_xs().text_color(rgb(TEXT)).child(s.name.clone()))
                        .child(spark)
                        .child(div().flex_1().text_xs().text_color(rgb(MUTED)).child(format!(
                            "{:.0} min · base {:.1} deaths/10 min at level 0 · {:.0}% in band · ends at {:.2}",
                            s.duration_s / 60.0,
                            s.base_deaths_per_10min,
                            s.time_in_band * 100.0,
                            s.final_level
                        ))),
                );
            }
        }

        // ---- fit
        if let Some(f) = ui.fit.clone() {
            let fitted = f.fitted.clone();
            col = col
                .child(desk.heading("Fit", "FIT"))
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "Time in band {:.0}% → {:.0}% · deaths/10 min {:.1} → {:.1} · with gain {:.2}, hysteresis {:.2}, initial level {:.2}",
                    f.before.mean_time_in_band * 100.0,
                    f.after.mean_time_in_band * 100.0,
                    f.before.mean_deaths_per_10min,
                    f.after.mean_deaths_per_10min,
                    f.fitted.director.gain,
                    f.fitted.director.hysteresis,
                    f.fitted.director.initial
                )))
                .child(primary("dd-use", "Use fitted settings", OK).on_click(cx.listener(move |this, _, _, cx| {
                    this.difficulty_ui.profile = Some(fitted.clone());
                    this.difficulty_ui.dirty = true;
                    this.difficulty_ui.fit = None;
                    cx.notify();
                })));
        }
        col
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nudge_steps_and_clamps() {
        let mut p = DifficultyProfile::default();
        nudge(&mut p, Field::Gain, 1.0);
        assert!((p.director.gain - 0.25).abs() < 1e-9);
        for _ in 0..100 {
            nudge(&mut p, Field::Gain, 1.0);
        }
        assert_eq!(p.director.gain, 2.0);
        for _ in 0..100 {
            nudge(&mut p, Field::Hysteresis, 1.0);
        }
        assert_eq!(p.director.hysteresis, 0.85, "clamped below the validator's 0.9 limit");
        assert!(p.problems().is_empty(), "{:?}", p.problems());
        nudge(&mut p, Field::Window, -100.0);
        assert_eq!(p.director.window_s, 30.0);
        assert_eq!(FIELDS.len(), 13);
        for (f, ..) in FIELDS {
            let before = get(&p, *f);
            nudge(&mut p, *f, 0.0);
            assert!((get(&p, *f) - before).abs() < 0.051, "{f:?}");
        }
    }

    #[test]
    fn curves_and_names() {
        let s = curve_samples(&[[0.0, 0.5], [1.0, 1.0]]);
        assert_eq!(s.len(), 5);
        assert_eq!(s[4].2, 1.0);
        assert!((s[0].1 - 0.5).abs() < 1e-9 && (s[0].2 - 0.5).abs() < 1e-6);
        assert_eq!(next_name(&[]), "default");
        assert_eq!(next_name(&["default".into(), "profile-2".into()]), "profile-3");
    }
}
