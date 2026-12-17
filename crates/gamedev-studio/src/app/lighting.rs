//! Lighting tab: mood presets (built-in + `Design/lighting/*.toml`) shown as colour cards,
//! sliders for the key values, "Apply to scene" with before/after renders, an exposure verdict and
//! a change heat-map, light probes, a bake with live progress, and a realtime-light audit.
//! The fixed-camera material study runs locally. Every Unity change requires an explicit click.

mod rig;
mod trial;
mod study;
mod review;
mod comparison;
mod bake;
use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use anyhow::{bail, Result};
use gpui::{div, img, prelude::*, px, rgb, Context, Entity, RenderImage, SharedString};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use studio_core::events::Level;
use studio_core::lighting::{self, AmbientMode, BakeMode, BakeQuality, LightAudit, LightBudget, LightInfo, LightingPreset};

/// Cells per slider bar.
const CELLS: usize = 24;

pub struct ApplyOutcome {
    comparison: Option<comparison::Comparison>,
    pub audit: Option<LightAudit>,
    pub warnings: Vec<String>,
    restore: Option<review::Review>,
    project: std::sync::Weak<studio_core::engine::Studio>,
    pub summary: String,
}

pub struct LightingUi {
    trial: trial::Trial,
    sun_wipe: trial::Trial,
    study: Option<study::Study>,
    study_notice: Option<(bool, String)>,
    owner: Arc<()>,
    pub presets: Vec<(LightingPreset, Option<PathBuf>)>,
    pub errors: Vec<String>,
    pub loaded_for: Option<PathBuf>,
    pub selected: usize,
    /// Working copy of the selected preset (sliders edit this).
    pub edit: LightingPreset,
    pub save_name: Entity<TextInput>,
    pub busy: Option<String>,
    pub outcome: Option<ApplyOutcome>,
    result_wipe: trial::Trial,
    #[cfg(debug_assertions)]
    comparison_sample: Option<comparison::Comparison>,
    pub probe_spacing: f32,
    pub bake_mode: BakeMode,
    pub bake_quality: BakeQuality,
    pub baking: bool,
    #[cfg(debug_assertions)]
    bake_hits: bake::Hits,
    bake_proposal: Option<bake::Proposal>,
    bake_notice: Option<(bool, String)>,
    bake_project: Option<std::sync::Weak<studio_core::engine::Studio>>,
    pub bake_progress: Option<f32>,
    pub bake_started: Option<std::time::Instant>,
    pub status: Option<(bool, String)>,
}

// Complete the originating operation even when another project is now in
// front. A late result cannot release a newer bake or a replacement panel.
fn release_operation(
    current: &mut Arc<()>, finished: &Arc<()>, busy: &mut Option<String>, baking: &mut bool,
) -> bool {
    if !Arc::ptr_eq(current, finished) {
        return false;
    }
    *busy = None;
    *baking = false;
    *current = Arc::new(());
    true
}

impl LightingUi {
    fn clear_comparison(&mut self, cx: &mut Context<StudioApp>) {
        self.result_wipe.discard(cx);
        #[cfg(debug_assertions)]
        if let Some(sample) = self.comparison_sample.take() {
            sample.discard(cx);
        }
        if let Some(previous) = self.outcome.take().and_then(|o| o.comparison) {
            previous.discard(cx);
        }
    }

    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            trial: trial::Trial::default(),
            sun_wipe: trial::Trial::default(),
            study: None,
            study_notice: None,
            owner: Arc::new(()),
            presets: vec![],
            errors: vec![],
            loaded_for: None,
            selected: 0,
            edit: LightingPreset::default(),
            save_name: cx.new(|cx| TextInput::new(cx, "Preset name (e.g. Boss Arena)", false)),
            busy: None,
            outcome: None,
            result_wipe: trial::Trial::default(),
            #[cfg(debug_assertions)]
            comparison_sample: None,
            probe_spacing: 4.0,
            bake_mode: BakeMode::Mixed,
            bake_quality: BakeQuality::Draft,
            baking: false,
            #[cfg(debug_assertions)]
            bake_hits: Default::default(),
            bake_proposal: None,
            bake_notice: None,
            bake_project: None,
            bake_progress: None,
            bake_started: None,
            status: None,
        }
    }
}

pub(super) fn to_render_image(mut img: image::RgbaImage) -> Arc<RenderImage> {
    for p in img.pixels_mut() {
        p.0.swap(0, 2); // gpui expects BGRA
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(img)]))
}

pub(super) fn hex_u32(c: &str) -> u32 {
    u32::from_str_radix(c.trim().trim_start_matches('#'), 16).unwrap_or(0x808080) & 0xFF_FFFF
}

/// Slider position of a value (0..1).
pub fn fraction(v: f32, lo: f32, hi: f32) -> f32 {
    if hi <= lo {
        return 0.0;
    }
    ((v - lo) / (hi - lo)).clamp(0.0, 1.0)
}

/// Value at the centre of slider cell `i` of `cells`, snapped to `step`.
pub fn cell_value(i: usize, cells: usize, lo: f32, hi: f32, step: f32) -> f32 {
    let t = (i as f32 + 0.5) / cells as f32;
    let v = lo + (hi - lo) * t;
    if step > 0.0 {
        (lo + ((v - lo) / step).round() * step).clamp(lo, hi)
    } else {
        v
    }
}

fn audit(r: &Value) -> Option<LightAudit> {
    let lights: Vec<LightInfo> = serde_json::from_value(r.get("lights")?.clone()).ok()?;
    Some(lighting::audit_lights(&lights, &LightBudget::default()))
}

/// Snapshot → apply → snapshot, with exposure, heat-map and light audit (explicit click only).
async fn apply_with_compare(root: PathBuf, project: std::sync::Weak<studio_core::engine::Studio>, preset: LightingPreset) -> Result<ApplyOutcome> {
    let review::Output { frames, matched, after, result: r, restore } = review::apply(&root, preset.plan(None)).await?;
    let comparison = frames.map(|pair| comparison::Comparison::new(pair, matched));
    let mut warnings: Vec<String> = r["warnings"].as_array().map(|a| a.iter().filter_map(|w| w.as_str().map(String::from)).collect()).unwrap_or_default();
    if comparison.is_none() {
        warnings.push("The camera pair could not be verified. Check the saved scene in Unity.".into());
    }
    if restore.is_none() {
        warnings.push("This bridge cannot verify a restore. Review the saved settings in Unity.".into());
    }
    let volume = if r["volume"]["skipped"].is_string() { "no post volume (built-in pipeline)".to_string() } else { format!("volume {}", r["volume"]["profile"].as_str().unwrap_or("")) };
    Ok(ApplyOutcome {
        comparison,
        audit: audit(&r).or_else(|| after.as_ref().and_then(audit)),
        warnings,
        restore, project,
        summary: format!("{} applied to {} — {volume}", preset.name, r["scene"].as_str().filter(|s| !s.is_empty()).unwrap_or("the open scene")),
    })
}

impl StudioApp {
    /// Run `fut` on the backend runtime and hand the result to `done` on the UI thread.
    pub(super) fn env_bg<T: Send + 'static>(
        &mut self,
        fut: impl std::future::Future<Output = Result<T>> + Send + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut StudioApp, Result<T>, &mut Context<StudioApp>) + 'static,
    ) {
        let handle = self.backend.rt.spawn(fut);
        cx.spawn(async move |this, cx| {
            let r = handle.await.unwrap_or_else(|e| Err(anyhow::anyhow!("background task failed: {e}")));
            let _ = this.update(cx, |app, cx| {
                done(app, r, cx);
                cx.notify();
            });
        })
        .detach();
    }

    fn lighting_root(&self) -> Option<PathBuf> {
        self.backend.studio().map(|s| s.paths.root.clone())
    }

    fn lighting_reload(&mut self, cx: &mut Context<Self>) {
        let root = self.output_root();
        let (presets, errors) = root.as_deref().map(lighting::load_presets).unwrap_or_else(|| {
            (lighting::builtin_presets().into_iter().map(|preset| (preset, None)).collect(), vec![])
        });
        let keep = self.lighting.presets.get(self.lighting.selected).map(|(p, _)| p.stem());
        self.lighting.presets = presets;
        self.lighting.errors = errors;
        self.lighting.loaded_for = root;
        self.lighting.trial.discard(cx);
        self.lighting.selected = keep.and_then(|k| self.lighting.presets.iter().position(|(p, _)| p.stem() == k)).unwrap_or(0);
        if let Some((p, _)) = self.lighting.presets.get(self.lighting.selected) {
            self.lighting.edit = p.clone();
        }
    }

    fn lighting_select(&mut self, i: usize) {
        if let Some((p, _)) = self.lighting.presets.get(i) {
            self.lighting.selected = i;
            self.lighting.trial.reset_input();
            self.lighting.edit = p.clone();
        }
    }

    fn owns_lighting(&self, owner: &Arc<()>) -> bool {
        Arc::ptr_eq(&self.lighting.owner, owner)
            && self.lighting.loaded_for.is_some()
            && self.lighting.loaded_for == self.lighting_root()
    }

    fn finish_lighting(&mut self, owner: &Arc<()>, cx: &mut Context<Self>) -> bool {
        let root = self.lighting_root();
        let ui = &mut self.lighting;
        if !release_operation(&mut ui.owner, owner, &mut ui.busy, &mut ui.baking) {
            return false;
        }
        ui.bake_started = None;
        ui.bake_proposal = None;
        ui.bake_notice = None;
        if root.is_none() || root != ui.loaded_for {
            ui.clear_comparison(cx);
            ui.status = Some((false, "Project changed during this operation. Check Unity before retrying.".into()));
            return false;
        }
        true
    }

    fn lighting_apply(&mut self, expected: &Arc<()>, shown: &LightingPreset, cx: &mut Context<Self>) {
        if !self.owns_lighting(expected) || &self.lighting.edit != shown { return; }
        let Some(root) = self.lighting_root() else {
            self.lighting.status = Some((false, "open a project first".into()));
            return;
        };
        if !self.owns_lighting(&self.lighting.owner) || self.lighting.busy.is_some() || self.lighting.baking || self.lighting.study.is_some() { return; }
        if self.lighting.trial.invalid { return; }
        if let Err(e) = self.lighting.edit.validate() {
            self.lighting.status = Some((false, format!("{e:#}")));
            return;
        }
        let Some(studio) = self.backend.studio().filter(|s| s.paths.root == root) else { return };
        let project = Arc::downgrade(&studio);
        let preset = self.lighting.edit.clone();
        if let Some(previous) = &mut self.lighting.outcome { previous.restore = None; }
        self.lighting.busy = Some(format!("Applying {}…", preset.name));
        let owner = self.lighting.owner.clone();
        self.env_bg(apply_with_compare(root, project.clone(), preset), cx, move |app, r, cx| {
            if !app.finish_lighting(&owner, cx) || !app.sun_current(&project) { return; }
            match r {
                Ok(o) => {
                    app.backend.log(Level::Info, "lighting", o.summary.clone());
                    app.lighting.status = Some((true, o.summary.clone()));
                    app.lighting.clear_comparison(cx);
                    app.lighting.outcome = Some(o);
                }
                Err(e) => app.lighting.status = Some((false, format!("{e:#}"))),
            }
        });
    }

    fn lighting_restore(&mut self, expected: &Arc<()>, cx: &mut Context<Self>) {
        let Some(root) = self.lighting_root() else { return };
        if !self.owns_lighting(expected) || self.lighting.busy.is_some() || self.lighting.baking || self.lighting.study.is_some() { return; }
        let Some(project) = self.lighting.outcome.as_ref().map(|o| o.project.clone()) else { return };
        if !self.sun_current(&project) { return; }
        let Some(ticket) = self.lighting.outcome.as_mut().and_then(|o| o.restore.take()) else { return };
        let owner = expected.clone();
        self.lighting.busy = Some("Restoring the previous render settings…".into());
        self.env_bg(ticket.restore(root), cx, move |app, r, cx| {
            if !app.finish_lighting(&owner, cx) || !app.sun_current(&project) { return; }
            app.lighting.status = Some(match r {
                Ok(()) => (true, "Ambient, fog and reflections restored without saving. Review the sun and Volume separately in Unity.".into()),
                Err(e) => (false, format!("Restore unconfirmed · {e} Check Unity before continuing. No automatic retry.")),
            });
        });
        cx.notify();
    }

    fn lighting_save(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.lighting_root() else { return };
        if !self.owns_lighting(&self.lighting.owner) || self.lighting.trial.invalid { return; }
        let name = self.lighting.save_name.read(cx).text.trim().to_string();
        let mut p = self.lighting.edit.clone();
        if !name.is_empty() {
            p.name = name;
        }
        let r = p.validate().and_then(|_| {
            let path = root.join(p.path());
            if let Some(d) = path.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::write(&path, p.to_toml()?)?;
            Ok(p.path())
        });
        match r {
            Ok(rel) => {
                self.lighting.status = Some((true, format!("saved {rel}")));
                let stem = p.stem();
                self.lighting_reload(cx);
                if let Some(i) = self.lighting.presets.iter().position(|(q, _)| q.stem() == stem) {
                    self.lighting_select(i);
                }
            }
            Err(e) => self.lighting.status = Some((false, format!("{e:#}"))),
        }
    }

    fn lighting_probes(&mut self, expected: &Arc<()>, clear: bool, cx: &mut Context<Self>) {
        let Some(root) = self.lighting_root() else { return };
        if !self.owns_lighting(expected) || self.lighting.busy.is_some() || self.lighting.baking || self.lighting.study.is_some() { return; }
        let owner = self.lighting.owner.clone();
        let spacing = self.lighting.probe_spacing;
        self.lighting.busy = Some(if clear { "Removing probes…".into() } else { format!("Placing probes every {spacing} m…") });
        self.env_bg(
            async move {
                let r = lighting::edit_attached_probes(&root, (!clear).then_some(spacing)).await?;
                if clear {
                    return Ok(format!("removed {} generated probe object(s) and saved", r["removed"]));
                }
                let warn: Vec<String> = r["warnings"].as_array().map(|a| a.iter().filter_map(|w| w.as_str().map(String::from)).collect()).unwrap_or_default();
                Ok(format!("{} light probes on up to {} floor(s), {} reflection probes (spacing {} m){}", r["lightProbes"], r["maxFloors"], r["reflectionProbes"], r["spacing"], if warn.is_empty() { String::new() } else { format!(" — {}", warn.join("; ")) }))
            },
            cx,
            move |app, r, cx| {
                if !app.finish_lighting(&owner, cx) { return; }
                app.lighting.status = Some(match r {
                    Ok(s) => (true, s),
                    Err(e) => (false, format!("{e:#}")),
                });
            },
        );
    }

    pub(super) fn lighting_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let wide = self.nav.window_width >= 1200.;
        let root = self.lighting_root();
        if self.lighting.loaded_for != self.output_root() {
            // A previous project's rendered shots and restore payload may never
            // be offered against a different scene or another worktree.
            self.lighting.trial.discard(cx);
            self.clear_sun_study(cx);
            self.lighting.clear_comparison(cx);
            self.lighting = LightingUi::new(cx);
        }
        if self.lighting.outcome.as_ref().is_some_and(|o| !self.sun_current(&o.project)) {
            self.lighting.clear_comparison(cx);
            self.lighting.status = None;
        }
        if self.lighting.bake_project.as_ref().is_some_and(|project| !self.sun_current(project)) {
            self.lighting.bake_progress = None;
            self.lighting.bake_project = None;
            self.lighting.bake_proposal = None;
            self.lighting.bake_notice = None;
        }
        if self.lighting.presets.is_empty() { self.lighting_reload(cx); }
        let trial = self.editor_visible().then(|| self.lighting_trial(cx));
        let study = ((self.editor_visible() || self.lighting.study.is_some()) && root.is_some()).then(|| self.sun_study_panel(cx));
        let ui = &self.lighting;
        // ---- preset cards
        let mut cards = div().flex().flex_wrap().gap_2();
        for (i, (p, path)) in ui.presets.iter().enumerate() {
            let sel = i == ui.selected;
            let (sky, mid, ground) = match p.ambient.mode {
                AmbientMode::Color => (hex_u32(&p.ambient.color), hex_u32(&p.ambient.color), hex_u32(&p.ambient.color)),
                _ => (hex_u32(&p.ambient.sky), hex_u32(&p.ambient.equator), hex_u32(&p.ambient.ground)),
            };
            let sun = hex_u32(&p.sun.color);
            // the sun disc sits higher for a higher sun
            let top = (40.0 - (p.sun.pitch.clamp(0.0, 90.0) / 90.0) * 32.0).max(4.0);
            let thumb = div()
                .relative()
                .w(px(132.))
                .h(px(60.))
                .rounded_md()
                .overflow_hidden()
                .child(div().h(px(26.)).bg(rgb(sky)))
                .child(div().h(px(14.)).bg(rgb(mid)))
                .child(div().h(px(20.)).bg(rgb(ground)))
                .child(div().absolute().left(px(92.)).top(px(top)).w(px(14.)).h(px(14.)).rounded_full().bg(rgb(sun)))
                .when(p.fog.enabled, |d| d.child(div().absolute().left_0().top(px(30.)).w(px(132.)).h(px(12.)).bg(rgb(hex_u32(&p.fog.color))).opacity(0.55)));
            let card = div()
                .id(SharedString::from(format!("lt-card-{i}")))
                .w(px(144.))
                .p_1p5()
                .rounded_lg()
                .border_1()
                .border_color(rgb(if sel { ACCENT } else { BORDER }))
                .bg(rgb(if sel { PANEL2 } else { PANEL }))
                .cursor_pointer()
                .flex()
                .flex_col()
                .gap_1()
                .child(thumb)
                .child(div().text_sm().text_color(rgb(TEXT)).child(p.name.clone()))
                .child(div().text_xs().text_color(rgb(MUTED)).child(if path.is_some() { "project preset" } else { "built-in" }))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.lighting_select(i);
                    cx.notify();
                }));
            cards = cards.child(card);
        }

        // ---- sliders
        let mut sliders = div().flex().flex_col().gap_1();
        for (key, label, lo, hi, step) in lighting::SLIDERS.iter().copied() {
            let v = ui.edit.get(key).unwrap_or(lo);
            let frac = fraction(v, lo, hi);
            let mut bar = div().flex().flex_1().h(px(14.)).gap(px(1.));
            for c in 0..CELLS {
                let lit = (c as f32 + 0.5) / CELLS as f32 <= frac + 1e-6;
                let target = cell_value(c, CELLS, lo, hi, step);
                bar = bar.child(
                    div()
                        .id(SharedString::from(format!("lt-s-{key}-{c}")))
                        .flex_1()
                        .h_full()
                        .rounded_xs()
                        .bg(rgb(if lit { ACCENT } else { BORDER }))
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if key == "sun.pitch" { this.lighting.trial.reset_input(); }
                            let _ = this.lighting.edit.set(key, target);
                            cx.notify();
                        })),
                );
            }
            let nudge = |id: &str, d: f32| {
                button(SharedString::from(format!("lt-{id}-{key}")), if d < 0.0 { "−" } else { "+" }, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    let cur = this.lighting.edit.get(key).unwrap_or(0.0);
                    if key == "sun.pitch" { this.lighting.trial.reset_input(); }
                    let _ = this.lighting.edit.set(key, cur + d);
                    cx.notify();
                }))
            };
            let shown = if step >= 1.0 { format!("{v:.0}") } else if step >= 0.01 { format!("{v:.2}") } else { format!("{v:.3}") };
            sliders = sliders.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(130.)).text_xs().text_color(rgb(TEXT)).child(label))
                    .child(div().w(px(52.)).text_xs().text_color(rgb(ACCENT)).child(shown))
                    .child(nudge("dec", -step))
                    .child(bar)
                    .child(nudge("inc", step)),
            );
        }
        let e = &ui.edit;
        let toggles = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(button("lt-fog", if e.fog.enabled { "● Fog on" } else { "○ Fog off" }, if e.fog.enabled { OK } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                this.lighting.edit.fog.enabled = !this.lighting.edit.fog.enabled;
                cx.notify();
            })))
            .child(button("lt-post", if e.post.enabled { "● Post-processing on" } else { "○ Post-processing off" }, if e.post.enabled { OK } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                this.lighting.edit.post.enabled = !this.lighting.edit.post.enabled;
                cx.notify();
            })))
            .child(button("lt-reset", "Reset to preset", MUTED).on_click(cx.listener(|this, _, _, cx| {
                let i = this.lighting.selected;
                this.lighting_select(i);
                cx.notify();
            })));

        let busy = ui.busy.clone();
        let can = busy.is_none() && ui.study.is_none() && root.is_some() && !ui.baking && self.owns_lighting(&ui.owner);
        let actions = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .when(can && !ui.trial.invalid, |d| {
                let expected = ui.owner.clone();
                let shown = e.clone();
                d.child(primary("lt-apply", format!("Apply & save full preset \"{}\"", e.name), OK).on_click(cx.listener(move |this, _, _, cx| this.lighting_apply(&expected, &shown, cx))))
            })
            .when(can && ui.outcome.as_ref().is_some_and(|o| o.restore.is_some() && self.sun_current(&o.project)), |d| {
                let expected = ui.owner.clone();
                d.child(button("lt-restore", "Restore ambient, fog & reflections", WARN).on_click(cx.listener(move |this, _, _, cx| this.lighting_restore(&expected, cx))))
            });
        let save_row = div()
            .flex()
            .gap_1()
            .items_center()
            .child(div().w(px(240.)).child(ui.save_name.clone()))
            .child(button("lt-save", "Save as preset", ACCENT).on_click(cx.listener(|this, _, _, cx| this.lighting_save(cx))));

        // ---- probes + bake
        let mut probe_row = div().flex().flex_wrap().gap_1().items_center().child(div().text_xs().text_color(rgb(MUTED)).child("Probe spacing:"));
        for sp in [2.0f32, 4.0, 8.0] {
            probe_row = probe_row.child(button(SharedString::from(format!("lt-sp-{sp}")), format!("{sp} m"), if (ui.probe_spacing - sp).abs() < 0.01 { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.lighting.probe_spacing = sp;
                cx.notify();
            })));
        }
        if can {
            let place = ui.owner.clone();
            let clear = ui.owner.clone();
            probe_row = probe_row
                .child(primary("lt-probes", "Place probes & save", ACCENT).on_click(cx.listener(move |this, _, _, cx| this.lighting_probes(&place, false, cx))))
                .child(button("lt-probes-x", "Remove Studio probes & save", MUTED).on_click(cx.listener(move |this, _, _, cx| this.lighting_probes(&clear, true, cx))));
        }
        let bake_row = self.bake_controls(can, cx);

        // ---- results
        let mut results = div().flex().flex_col().gap_1();
        let has_results = ui.outcome.is_some();
        #[cfg(debug_assertions)]
        let has_results = if let Some(sample) = &ui.comparison_sample {
            results = results.child(self.preset_comparison(sample, "North Pier · Offline capture replay", cx));
            true
        } else { has_results };
        if let Some(o) = &ui.outcome {
            if let Some(pair) = &o.comparison {
                results = results.child(self.preset_comparison(pair, &o.summary, cx));
            }
            if let Some(a) = &o.audit {
                results = results.child(div().text_xs().text_color(rgb(if a.ok { OK } else { WARN })).child(format!(
                    "Lights: {} total · {} realtime · {} mixed · {} baked · {} casting shadows",
                    a.total, a.realtime, a.mixed, a.baked, a.shadow_casters
                )));
                for i in &a.issues {
                    results = results.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {i}")));
                }
            }
            for w in &o.warnings {
                results = results.child(div().text_xs().text_color(rgb(MUTED)).child(format!("· {w}")));
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(trial, |d, panel| d.child(panel))
            .when_some(study, |d, panel| d.child(panel))
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                if root.is_none() { "Preview only. Open a project to save a preset or apply it in Unity." }
                else { "Applying a full preset below saves the open Unity scene. Baking is separate." },
            ))
            .child(sections.panel("Presets")
                .child(cards)
                .children(ui.errors.iter().map(|e| div().text_xs().text_color(rgb(ERR)).child(e.clone()))))
            .child(sections.panel("Adjustments")
                .child(section(format!("TUNE \"{}\"", e.name)))
                .child(div().text_xs().text_color(rgb(MUTED)).child(e.description.clone()))
                .child(sliders)
                .child(toggles)
                .child(actions)
                .when(root.is_some() && !ui.trial.invalid, |d| d.child(save_row))
                .when_some(busy, |d, b| d.child(div().text_xs().text_color(rgb(ACCENT)).child(b)))
                .when_some(ui.status.clone(), |d, (ok, s)| d.child(div().text_xs().text_color(rgb(if ok { OK } else { ERR })).child(s))))
            .child(crate::app::desk::pair(wide,
                sections.panel("Before and after")
                .child(if has_results { results.into_any_element() } else { div().text_xs().text_color(rgb(MUTED)).child("Choose a URP base camera in Unity or use Main Camera. Applying and saving captures both the preset result and a 0 EV comparison when supported.").into_any_element() }),
                sections.panel("Probes and baking")
                .child(div().text_xs().text_color(rgb(MUTED)).child("Light probes light moving objects; reflection probes give shiny surfaces their surroundings. Baking stores lighting in lightmaps: Mixed bakes bounce light and keeps the sun realtime. Mark level geometry Static first."))
                .child(probe_row)
                .child(bake_row)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hidden_completions_release_busy_once_and_old_pollers_cannot_finish_the_next_bake() {
        let mut current = Arc::new(());
        let first = current.clone();
        let mut busy = Some("Applying".to_string());
        let mut baking = false;
        assert!(release_operation(&mut current, &first, &mut busy, &mut baking));
        assert!(busy.is_none() && !baking);
        let second = current.clone();
        baking = true;
        assert!(!release_operation(&mut current, &first, &mut busy, &mut baking));
        assert!(baking);
        assert!(release_operation(&mut current, &second, &mut busy, &mut baking));
        assert!(!baking);
        let mut other_panel = Arc::new(());
        busy = Some("Probes".to_string());
        assert!(!release_operation(&mut other_panel, &second, &mut busy, &mut baking));
        assert_eq!(busy.as_deref(), Some("Probes"));
    }

    #[test]
    fn slider_math() {
        assert_eq!(fraction(5.0, 0.0, 10.0), 0.5);
        assert_eq!(fraction(-1.0, 0.0, 10.0), 0.0);
        assert_eq!(fraction(1.0, 1.0, 1.0), 0.0);
        // cells snap to the step and stay in range
        assert_eq!(cell_value(0, 10, 0.0, 10.0, 1.0), 1.0);
        assert_eq!(cell_value(9, 10, 0.0, 10.0, 1.0), 10.0);
        let v = cell_value(3, 24, -3.0, 3.0, 0.05);
        assert!(((v / 0.05).round() * 0.05 - v).abs() < 1e-4 && (-3.0..=3.0).contains(&v));
        assert_eq!(hex_u32("#FFB46B"), 0xFFB46B);
        assert_eq!(hex_u32("nope"), 0x808080);
        // every preset slider value maps back inside its own bar
        for p in lighting::builtin_presets() {
            for (k, _, lo, hi, _) in lighting::SLIDERS {
                let f = fraction(p.get(k).unwrap(), *lo, *hi);
                assert!((0.0..=1.0).contains(&f));
            }
        }
    }
}
