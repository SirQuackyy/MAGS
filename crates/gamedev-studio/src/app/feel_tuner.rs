//! Feel tuner tab: design character movement in designer terms (jump height, time to apex /
//! fall, acceleration times, coyote time, jump buffer, variable jump cut, terminal velocity, dash)
//! and see the derived physics and the jump arc — full jump, shortest hop, timing ticks every
//! 0.1 s, plus a preset overlay to compare against. Save to `Design/feel/<name>.toml`, or
//! "Apply to Unity" to create/update the core kit's `CharacterFeel` asset
//! (`feel_profile_apply`) that PlatformerController2D / ThirdPersonController read — then tune
//! it live in Play Mode from the Tweak tab (all its fields are [Tweakable]).

use std::{collections::HashSet, path::PathBuf, sync::Arc};

use studio_core::engine::Studio;

use super::{
    workspace::draft_owner::{Owner, ProjectAction},
    StudioApp,
};
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{canvas, div, point, prelude::*, px, rgb, Bounds, Context, Entity, PathBuilder, Pixels, SharedString};
use studio_core::feel_tuner::{self, Arc as JumpArc, ArcPoint, FeelDesign, FIELDS};

const CELLS: usize = 24;
const ARC_H: f32 = 230.0;
const SCRUB_STEPS: usize = 24;

enum Comparison {
    BuiltIn(FeelDesign),
    Saved(String, FeelDesign),
}

impl Comparison {
    fn design(&self) -> &FeelDesign {
        match self {
            Self::BuiltIn(design) | Self::Saved(_, design) => design,
        }
    }

    fn title(&self) -> &str {
        match self {
            Self::BuiltIn(design) => &design.name,
            Self::Saved(name, _) => name,
        }
    }
}

pub struct FeelTunerUi {
    design: FeelDesign,
    compare: Option<Comparison>,
    scrub: f64,
    saved: Vec<String>,
    owner: Owner<Studio>,
    name: Entity<TextInput>,
    status: Option<(String, u32)>,
    pending: HashSet<PathBuf>,
}

impl FeelTunerUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        let design = FeelDesign::default();
        let name = design.name.clone();
        Self {
            design,
            compare: None,
            scrub: 0.,
            saved: vec![],
            owner: Owner::default(),
            name: cx.new(|cx| {
                let mut field = TextInput::new(cx, "Profile name (e.g. Hero)", false);
                field.text = name;
                field
            }),
            status: None,
            pending: HashSet::new(),
        }
    }
}

fn sid(parts: &[&dyn std::fmt::Display]) -> SharedString {
    SharedString::from(parts.iter().map(|p| p.to_string()).collect::<Vec<_>>().join("-"))
}

fn fmt(v: f64) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

impl StudioApp {
    pub(super) fn feel_track_project(
        &mut self,
        active: Option<&Arc<Studio>>,
        cx: &mut Context<Self>,
    ) {
        if self.feel_ui.owner.owns(active) {
            return;
        }
        self.feel_ui.owner.bind(active);
        self.feel_ui.name.update(cx, |field, _| {
            field.take();
        });
        self.feel_set_design(FeelDesign::default(), cx);
        self.feel_ui.compare = None;
        self.feel_ui.scrub = 0.;
        self.feel_ui.status = None;
        self.feel_ui.saved = active.map_or_else(Vec::new, |s| feel_tuner::list(&s.paths.root));
    }

    fn feel_set_design(&mut self, d: FeelDesign, cx: &mut Context<Self>) {
        let name = d.name.clone();
        self.feel_ui.name.update(cx, |t, _| t.text = name);
        self.feel_ui.design = d;
        self.feel_ui.scrub = 0.;
    }

    fn feel_current(&self, cx: &Context<Self>) -> FeelDesign {
        let mut d = self.feel_ui.design.clone();
        let n = self.feel_ui.name.read(cx).text.trim().to_owned();
        if !n.is_empty() {
            d.name = n;
        }
        d
    }

    fn feel_apply(&mut self, target: &ProjectAction, cx: &mut Context<Self>) {
        let Some(s) = target.resolve(self) else { return };
        let root = s.paths.root.clone();
        if !self.feel_ui.pending.insert(root.clone()) {
            return;
        }
        let target = target.clone();
        let d = self.feel_current(cx);
        self.feel_ui.status = Some(("applying in Unity…".into(), MUTED));
        let handle = self.backend.rt.spawn(async move { s.feel_profile_apply(&d, None).await });
        cx.spawn(async move |this, cx| {
            let r = handle.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
            let _ = this.update(cx, |app, cx| {
                app.feel_ui.pending.remove(&root);
                if target.resolve(app).is_none() {
                    if app.backend.studio().is_some_and(|studio| target.owns(&studio)) {
                        app.feel_ui.status = Some((
                            "Unity request ended after the project selection changed. Check Unity before retrying.".into(),
                            WARN,
                        ));
                    }
                    cx.notify();
                    return;
                }
                app.feel_ui.status = Some(match r {
                    Ok(v) => (format!("{} {} — assign it to the controller's Feel field", if v["created"].as_bool() == Some(true) { "created" } else { "updated" }, v["path"].as_str().unwrap_or_default()), OK),
                    Err(e) => (format!("apply failed: {e:#}"), ERR),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn feel_tuner_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        let active = self.backend.studio();
        self.feel_track_project(active.as_ref(), cx);
        let target = active.as_ref().map(|studio| ProjectAction::capture(self, studio));
        let d = self.feel_ui.design.clone();
        let derived = feel_tuner::derive(&d);
        let has_project = active.is_some();
        let mut root = div().flex().flex_col().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child(
            "Design how the character moves in plain terms; the studio works out gravity, jump velocity and acceleration. Apply to Unity writes a CharacterFeel asset (core starter kit) that PlatformerController2D and ThirdPersonController use — then fine-tune it live from the Tweak tab while playing. Formulas: docs/feel-tuner.md.",
        ));

        // ------------------------------------------------------------ presets + saved
        let mut presets = div().flex().flex_wrap().gap_1().items_center().child(div().text_xs().text_color(rgb(MUTED)).child("Start from:"));
        for (i, p) in feel_tuner::presets().into_iter().enumerate() {
            let label = p.name.clone();
            presets = presets.child(button(sid(&[&"ft-pre", &i]), label, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                this.feel_set_design(p.clone(), cx);
                this.feel_ui.status = None;
                cx.notify();
            })));
        }
        for (i, n) in self.feel_ui.saved.clone().into_iter().enumerate() {
            let target = target.clone();
            presets = presets.child(button(sid(&[&"ft-saved", &i]), format!("📄 {n}"), MUTED).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(s) = target.as_ref().and_then(|target| target.resolve(this)) {
                    match feel_tuner::load(&s.paths.root, &n) {
                        Ok(d) => this.feel_set_design(d, cx),
                        Err(e) => this.feel_ui.status = Some((format!("{e:#}"), ERR)),
                    }
                }
                cx.notify();
            })));
        }
        root = root.child(presets);
        let save_target = target.clone();
        let mut cmp = div().flex().flex_wrap().gap_1().items_center()
            .child(div().text_xs().text_color(rgb(MUTED)).child("Compare with"));
        for (i, preset) in feel_tuner::presets().into_iter().enumerate() {
            let label = preset.name.clone();
            let chosen = matches!(&self.feel_ui.compare, Some(Comparison::BuiltIn(current)) if current.name == label);
            cmp = cmp.child(button(sid(&[&"ft-cmp", &i]), label, if chosen { WARN } else { MUTED })
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.feel_ui.compare = Some(Comparison::BuiltIn(preset.clone()));
                    cx.notify();
                })));
        }
        for (i, name) in self.feel_ui.saved.clone().into_iter().enumerate() {
            let target = target.clone();
            let chosen = matches!(&self.feel_ui.compare, Some(Comparison::Saved(current, _)) if current == &name);
            cmp = cmp.child(button(sid(&[&"ft-cmp-file", &i]), format!("Saved {name}"), if chosen { WARN } else { MUTED })
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(studio) = target.as_ref().and_then(|target| target.resolve(this)) {
                        match feel_tuner::load(&studio.paths.root, &name) {
                            Ok(design) => {
                                this.feel_ui.compare = Some(Comparison::Saved(name.clone(), design));
                                this.feel_ui.status = None;
                            }
                            Err(error) => {
                                this.feel_ui.compare = None;
                                this.feel_ui.status = Some((format!("{error:#}"), ERR));
                            }
                        }
                    }
                    cx.notify();
                })));
        }
        root = root.child(cmp.when(self.feel_ui.compare.is_some(), |row| {
            row.child(button("ft-clear-cmp", "Clear comparison", MUTED)
                .on_click(cx.listener(|this, _, _, cx| {
                    this.feel_ui.compare = None;
                    cx.notify();
                })))
        }));

        // ------------------------------------------------------------ name + actions
        let applying = active.as_ref().is_some_and(|s| self.feel_ui.pending.contains(&s.paths.root));
        root = root.child(
            div()
                .flex()
                .gap_1()
                .flex_wrap()
                .items_center()
                .child(div().w(px(240.)).max_w_full().child(self.feel_ui.name.clone()))
                .child(button("ft-save", "Save design", OK).on_click(cx.listener(move |this, _, _, cx| {
                    let d = this.feel_current(cx);
                    if let Some(s) = save_target.as_ref().and_then(|target| target.resolve(this)) {
                        this.feel_ui.status = Some(match feel_tuner::save(&s.paths.root, &d) {
                            Ok(rel) => (format!("saved {rel}"), OK),
                            Err(e) => (format!("{e:#}"), ERR),
                        });
                        this.feel_ui.design.name = d.name;
                        this.feel_ui.saved = feel_tuner::list(&s.paths.root);
                    }
                    cx.notify();
                })))
                .child(primary("ft-apply", if applying { "Applying…" } else { "Apply to Unity" }, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(target) = &target {
                        this.feel_apply(target, cx);
                    }
                    cx.notify();
                })))
                .child(div().text_xs().text_color(rgb(MUTED)).child(feel_tuner::asset_path(&self.feel_current(cx).name))),
        );
        if let Some((m, c)) = &self.feel_ui.status {
            root = root.child(div().text_xs().text_color(rgb(*c)).child(m.clone()));
        }
        if !has_project {
            root = root.child(div().text_xs().text_color(rgb(MUTED)).child("Open a project to save or apply (the preview works without one)."));
        }

        // ------------------------------------------------------------ inputs | preview
        let mut inputs = div().flex().flex_col().gap_0p5();
        let mut group = "";
        for f in FIELDS {
            if f.group != group {
                group = f.group;
                inputs = inputs.child(section(f.group.to_uppercase()));
            }
            inputs = inputs.child(self.feel_row(f.key, cx));
        }
        let arc = feel_tuner::sample_arc(&d, 0.01);
        let compare = self.feel_ui.compare.as_ref()
            .map(|comparison| feel_tuner::sample_arc(comparison.design(), 0.01));
        let duration = compare.as_ref().map_or(arc.landing.t, |other| arc.landing.t.max(other.landing.t));
        let time = self.feel_ui.scrub * duration;
        let sample = sample_at(&arc.points, time);
        let reference_sample = compare.as_ref().map(|other| sample_at(&other.points, time));
        let mut right = div().flex().flex_col().gap_1()
            .child(desk.heading("Jump arc", "JUMP ARC (full speed)"))
            .child(arc_view(&arc, compare.as_ref(), sample, reference_sample))
            .child(self.feel_scrub(duration, arc.apex.t, arc.landing.t, sample, reference_sample, cx));
        right = right.child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(div().text_xs().text_color(rgb(ACCENT)).child("━ full jump"))
                .child(div().text_xs().text_color(rgb(MUTED)).child("━ shortest hop (released at once)"))
                .when(compare.is_some(), |d| d.child(div().text_xs().text_color(rgb(WARN)).child(format!("━ {}", self.feel_ui.compare.as_ref().map_or("", Comparison::title)))))
                .child(div().text_xs().text_color(rgb(TEXT)).child("• every 0.1 s")),
        );
        // derived
        let rows: Vec<(&str, String)> = vec![
            ("Rising gravity", format!("{} m/s²  (2D gravity scale {})", fmt(derived.gravity_up), fmt(derived.gravity_scale_2d_up))),
            ("Falling gravity", format!("{} m/s²  (2D gravity scale {}, ×{} of rising)", fmt(derived.gravity_down), fmt(derived.gravity_scale_2d_down), fmt(derived.fall_multiplier))),
            ("Jump velocity", format!("{} m/s", fmt(derived.jump_velocity))),
            ("Air time", format!("{} s{}", fmt(derived.air_time), if derived.terminal_clamps { "  (terminal velocity clamps the fall)" } else { "" })),
            ("Jump distance", format!("{} m at full speed", fmt(derived.jump_distance))),
            ("Shortest hop", format!("{} m", fmt(derived.min_jump_height))),
            ("Ground accel / decel", format!("{} / {} m/s²", fmt(derived.ground_acceleration), fmt(derived.ground_deceleration))),
            ("Air acceleration", format!("{} m/s²", fmt(derived.air_acceleration))),
            ("Coyote / buffer", format!("{} s / {} s", fmt(derived.coyote_seconds), fmt(derived.jump_buffer_seconds))),
            ("Dash", if derived.dash_speed > 0.0 { format!("{} m/s for {} s (Sprint press in the 2D controller)", fmt(derived.dash_speed), fmt(d.dash_duration)) } else { "off (dash distance 0)".into() }),
        ];
        let mut table = div().flex().flex_col().gap_0p5().child(desk.heading("Physics", "Physics"));
        for (k, v) in rows {
            table = table.child(div().flex().gap_2().child(div().w(px(150.)).text_xs().text_color(rgb(MUTED)).child(k)).child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(v)));
        }
        right = right.child(table);
        let issues = feel_tuner::review(&d);
        right = right.child(desk.heading("Notes", "Notes"));
        if issues.is_empty() {
            right = right.child(chip("no warnings — feels like a typical action platformer", OK));
        }
        for i in issues {
            right = right.child(div().text_xs().text_color(rgb(WARN)).child(format!("• {}", i.message)));
        }
        root.child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_wrap()
                .gap_3()
                .items_start()
                .child(right.w(px(400.)).max_w_full().min_w_0().flex_grow(1.))
                .child(inputs.w(px(400.)).max_w_full().min_w_0().flex_grow(1.)),
        )
    }

    fn feel_scrub(
        &self, duration: f64, apex: f64, landing: f64, sample: ArcPoint,
        reference: Option<ArcPoint>, cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let seek = |fraction: f64| cx.listener(move |this: &mut StudioApp, _: &gpui::ClickEvent, _, cx| {
            this.feel_ui.scrub = fraction.clamp(0., 1.);
            cx.notify();
        });
        let mut track = div().h(px(18.)).flex().gap_px();
        for index in 0..=SCRUB_STEPS {
            let fraction = index as f64 / SCRUB_STEPS as f64;
            track = track.child(div().id(("ft-scrub", index as u64)).flex_1().h_full()
                .rounded_xs().cursor_pointer()
                .bg(rgb(if fraction <= self.feel_ui.scrub { ACCENT } else { BORDER }))
                .on_click(seek(fraction)));
        }
        let normalized = |time: f64| if duration > 0. { time / duration } else { 0. };
        let readout = |name: &str, point: ArcPoint, color: u32| {
            div().text_xs().text_color(rgb(color))
                .child(format!("{name} · {} m forward · {} m high", fmt(point.x), fmt(point.y)))
        };
        div().flex().flex_col().gap_1()
            .child(track)
            .child(div().flex().flex_wrap().gap_2().items_center()
                .child(button("ft-scrub-launch", "Launch", MUTED).on_click(seek(0.)))
                .child(button("ft-scrub-apex", "Apex", MUTED).on_click(seek(normalized(apex))))
                .child(button("ft-scrub-land", "Land", MUTED).on_click(seek(normalized(landing))))
                .child(div().text_xs().text_color(rgb(TEXT))
                    .child(format!("{} s / {} s", fmt(self.feel_ui.scrub * duration), fmt(duration)))))
            .child(readout("Draft", sample, ACCENT))
            .when_some(reference.zip(self.feel_ui.compare.as_ref()), |panel, (point, comparison)| {
                panel.child(readout(comparison.title(), point, WARN))
            })
    }

    fn feel_row(&self, key: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let spec = FIELDS.iter().find(|f| f.key == key).expect("known field");
        let v = self.feel_ui.design.get(key).unwrap_or(spec.min);
        let frac = ((v - spec.min) / (spec.max - spec.min)).clamp(0.0, 1.0);
        let set = |x: f64| {
            cx.listener(move |this: &mut StudioApp, _: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut Context<StudioApp>| {
                let _ = this.feel_ui.design.set(key, x);
                cx.notify();
            })
        };
        let mut bar = div().flex().flex_1().h(px(14.)).gap(px(1.));
        for i in 0..CELLS {
            let at = (i as f64 + 0.5) / CELLS as f64;
            let target = spec.min + (spec.max - spec.min) * at;
            bar = bar.child(div().id(sid(&[&"ft-c", &key, &i])).flex_1().h_full().rounded_xs().bg(rgb(if at <= frac + 1e-9 { ACCENT } else { BORDER })).cursor_pointer().on_click(set(target)));
        }
        div()
            .flex()
            .gap_1()
            .items_center()
            .child(div().w(px(170.)).text_xs().text_color(rgb(TEXT)).truncate().child(spec.label))
            .child(div().w(px(64.)).text_xs().text_color(rgb(ACCENT)).child(format!("{} {}", fmt(v), spec.unit)))
            .child(button(sid(&[&"ft-dec", &key]), "−", MUTED).on_click(set(v - spec.step)))
            .child(bar)
            .child(button(sid(&[&"ft-inc", &key]), "+", MUTED).on_click(set(v + spec.step)))
    }
}

fn sample_at(samples: &[ArcPoint], time: f64) -> ArcPoint {
    let next = samples.partition_point(|sample| sample.t < time);
    let last = *samples.last().expect("jump trajectories have a landing point");
    let Some(right) = samples.get(next).copied() else { return last };
    let Some(left) = next.checked_sub(1).map(|index| samples[index]) else { return right };
    let weight = (time - left.t) / (right.t - left.t);
    ArcPoint { t: time, x: left.x + weight * (right.x - left.x), y: left.y + weight * (right.y - left.y) }
}

/// Trajectory drawing: ground line, the full arc, the shortest hop, an optional comparison arc,
/// the apex marker and 0.1 s timing ticks.
fn arc_view(arc: &JumpArc, compare: Option<&JumpArc>, sample: ArcPoint, reference: Option<ArcPoint>) -> impl IntoElement {
    let max_x = [Some(arc), compare].iter().flatten().map(|a| a.landing.x).fold(1.0f64, f64::max) * 1.05;
    let max_y = [Some(arc), compare].iter().flatten().map(|a| a.apex.y).fold(0.5f64, f64::max) * 1.15;
    let pad = 24.0f32;
    // x fills the width, y the height (axes scale independently; the labels give the metres)
    let sy = (ARC_H - 2.0 * pad) as f64 / max_y;
    let to_plot = move |x: f64, y: f64| ((x / max_x) as f32, ARC_H - pad - (y * sy) as f32);
    let full: Vec<(f32, f32)> = arc.points.iter().map(|p| to_plot(p.x, p.y)).collect();
    let hop: Vec<(f32, f32)> = arc.short_hop.iter().map(|p| to_plot(p.x, p.y)).collect();
    let cmp: Vec<(f32, f32)> = compare.map(|c| c.points.iter().map(|p| to_plot(p.x, p.y)).collect()).unwrap_or_default();
    let ticks: Vec<(f32, f32)> = arc.ticks.iter().map(|p| to_plot(p.x, p.y)).collect();
    let apex = to_plot(arc.apex.x, arc.apex.y);
    let draft = to_plot(sample.x, sample.y);
    let reference = reference.map(|point| to_plot(point.x, point.y));
    let ground_y = ARC_H - pad;
    let apex_label = format!("apex {} m @ {} s", fmt(arc.apex.y), fmt(arc.apex.t));
    let land_label = format!("lands {} m @ {} s", fmt(arc.landing.x), fmt(arc.landing.t));
    div()
        .w_full()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .h(px(ARC_H))
                .w_full()
                .relative()
                .overflow_hidden()
                .bg(rgb(BG))
                .rounded_md()
                .border_1()
                .border_color(rgb(BORDER))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |b: Bounds<Pixels>, _, window, _| {
                            let width = f32::from(b.size.width);
                            let inset = pad.min(width * 0.15);
                            let x_at = |x: f32| inset + x * (width - 2.0 * inset);
                            let at = |p: (f32, f32)| point(b.origin.x + px(p.0), b.origin.y + px(p.1));
                            let mut line = |pts: &[(f32, f32)], width: f32, color: u32| {
                                if pts.len() < 2 {
                                    return;
                                }
                                let mut pb = PathBuilder::stroke(px(width));
                                pb.move_to(at(pts[0]));
                                for &(x, y) in &pts[1..] {
                                    pb.line_to(at((x, y)));
                                }
                                if let Ok(path) = pb.build() {
                                    window.paint_path(path, rgb(color));
                                }
                            };
                            line(&[(x_at(0.0), ground_y), (x_at(1.0), ground_y)], 1.0, BORDER);
                            for (samples, width, color) in [(&cmp, 1.5, WARN), (&hop, 1.2, MUTED), (&full, 2.0, ACCENT)] {
                                let path: Vec<_> = samples.iter().map(|&(x, y)| (x_at(x), y)).collect();
                                line(&path, width, color);
                            }
                            for &(x, y) in &ticks {
                                let x = x_at(x);
                                line(&[(x - 2.0, y), (x + 2.0, y)], 2.0, TEXT);
                                line(&[(x, y - 2.0), (x, y + 2.0)], 2.0, TEXT);
                            }
                            let x = x_at(apex.0);
                            line(&[(x, apex.1), (x, ground_y)], 1.0, PANEL2);
                            for ((x, y), color) in reference.map(|point| (point, WARN))
                                .into_iter().chain([(draft, ACCENT)]) {
                                let x = x_at(x);
                                line(&[(x, y), (x, ground_y)], 1.0, color);
                                line(&[(x - 4.0, y), (x + 4.0, y)], 3.0, color);
                                line(&[(x, y - 4.0), (x, y + 4.0)], 3.0, color);
                            }
                        },
                    )
                    .absolute()
                    .size_full(),
                ),
        )
        .child(
            div().flex().flex_wrap().gap_2()
                .child(div().text_xs().text_color(rgb(ACCENT)).child(apex_label))
                .child(div().text_xs().text_color(rgb(MUTED)).child(land_label)),
        )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scrub_interpolates_on_a_shared_clock_and_holds_the_landing() {
        let origin = ArcPoint { t: 0., x: 0., y: 0. };
        let peak = ArcPoint { t: 1., x: 4., y: 2. };
        let land = ArcPoint { t: 2., x: 8., y: 0. };
        let samples = [origin, peak, land];

        assert_eq!(sample_at(&samples, 0.), origin);
        assert_eq!(sample_at(&samples, 0.5), ArcPoint { t: 0.5, x: 2., y: 1. });
        assert_eq!(sample_at(&samples, 1.), peak);
        assert_eq!(sample_at(&samples, 2.), land);
        assert_eq!(sample_at(&samples, 3.), land);
        assert_eq!(sample_at(&[origin], 1.), origin);
    }
}
