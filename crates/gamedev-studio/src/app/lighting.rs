//! Lighting tab: mood presets (built-in + `Design/lighting/*.toml`) shown as colour cards,
//! sliders for the key values, "Apply to scene" with before/after renders, an exposure verdict and
//! a change heat-map, light probes, a bake with live progress, and a realtime-light audit.
//! The fixed-camera material study runs locally. Every Unity change requires an explicit click.

mod rig;
mod trial;
mod study;
mod review;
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
use studio_core::unity::{CallOptions, UnityBridge};
use studio_media::exposure::Exposure;

/// Cells per slider bar.
const CELLS: usize = 24;

pub struct Shot {
    pub path: PathBuf,
    pub view: String,
    pub exposure: Option<Exposure>,
}

pub struct ApplyOutcome {
    pub before: Vec<Shot>,
    pub after: Vec<Shot>,
    pub heat: Option<image::RgbaImage>,
    pub changed_pct: Option<f32>,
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
    pub heat: Option<Arc<RenderImage>>,
    pub probe_spacing: f32,
    pub bake_mode: BakeMode,
    pub bake_quality: BakeQuality,
    pub baking: bool,
    pub bake_progress: f32,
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
            heat: None,
            probe_spacing: 4.0,
            bake_mode: BakeMode::Mixed,
            bake_quality: BakeQuality::Draft,
            baking: false,
            bake_progress: 0.0,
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

fn opts(secs: u64) -> CallOptions {
    CallOptions { timeout: Duration::from_secs(secs), role: "studio".into(), allow_batch: false }
}

fn bridge(root: &Path, editor: Option<PathBuf>) -> Result<UnityBridge> {
    let b = UnityBridge::new(root, editor);
    if !b.is_online() {
        bail!("Unity is not connected — open the project in the Editor (Agent Bridge installed), then try again");
    }
    Ok(b)
}

fn shots(r: &Value) -> Vec<Shot> {
    r["shots"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|s| {
                    let path = PathBuf::from(s["path"].as_str()?);
                    let exposure = studio_media::exposure::analyze_path(&path).ok();
                    Some(Shot { path, view: s["view"].as_str().unwrap_or("view").to_string(), exposure })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn audit(r: &Value) -> Option<LightAudit> {
    let lights: Vec<LightInfo> = serde_json::from_value(r.get("lights")?.clone()).ok()?;
    Some(lighting::audit_lights(&lights, &LightBudget::default()))
}

/// Snapshot → apply → snapshot, with exposure, heat-map and light audit (explicit click only).
async fn apply_with_compare(root: PathBuf, project: std::sync::Weak<studio_core::engine::Studio>, preset: LightingPreset) -> Result<ApplyOutcome> {
    let review::Output { before, after, result: r, restore } = review::apply(&root, preset.plan(None)).await?;
    let before_shots = before.as_ref().map(shots).unwrap_or_default();
    let after_shots = after.as_ref().map(shots).unwrap_or_default();
    let (heat, changed_pct) = match (before_shots.first(), after_shots.first()) {
        (Some(x), Some(y)) => match (image::open(&x.path), image::open(&y.path)) {
            (Ok(a), Ok(c)) => {
                let d = studio_media::image_diff::compare(&a.to_rgba8(), &c.to_rgba8(), 8);
                let pct = d.stats.changed_pct();
                (Some(d.heatmap), Some(pct))
            }
            _ => (None, None),
        },
        _ => (None, None),
    };
    let mut warnings: Vec<String> = r["warnings"].as_array().map(|a| a.iter().filter_map(|w| w.as_str().map(String::from)).collect()).unwrap_or_default();
    if before.is_none() || after.is_none() {
        warnings.push("A matching camera pair was unavailable. Check the saved scene in Unity.".into());
    }
    if restore.is_none() {
        warnings.push("This bridge cannot verify a restore. Review the saved settings in Unity.".into());
    }
    let volume = if r["volume"]["skipped"].is_string() { "no post volume (built-in pipeline)".to_string() } else { format!("volume {}", r["volume"]["profile"].as_str().unwrap_or("")) };
    Ok(ApplyOutcome {
        before: before_shots,
        after: after_shots,
        heat,
        changed_pct,
        audit: after.as_ref().and_then(audit),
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
        if root.is_none() || root != ui.loaded_for {
            ui.outcome = None;
            if let Some(old) = ui.heat.take() {
                cx.defer(move |cx| cx.drop_image(old, None));
            }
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
                    app.lighting.heat = o.heat.clone().map(to_render_image);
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

    fn lighting_probes(&mut self, clear: bool, cx: &mut Context<Self>) {
        let Some(root) = self.lighting_root() else { return };
        let editor = self.backend.config().unity.editor_path.clone();
        if !self.owns_lighting(&self.lighting.owner) || self.lighting.busy.is_some() || self.lighting.baking || self.lighting.study.is_some() { return; }
        let owner = self.lighting.owner.clone();
        let spacing = self.lighting.probe_spacing;
        self.lighting.busy = Some(if clear { "Removing probes…".into() } else { format!("Placing probes every {spacing} m…") });
        self.env_bg(
            async move {
                let b = bridge(&root, editor)?;
                if clear {
                    let r = b.call("lighting_probes", json!({"action": "clear", "save": true}), &opts(120)).await?.into_result()?;
                    return Ok(format!("removed {} probe object(s)", r["removed"]));
                }
                let r = lighting::place_probes(&b, &opts(300), json!({"save": true}), spacing, &[1.0, 3.0], 3000, 30.0).await?;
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

    fn lighting_bake(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.lighting_root() else { return };
        if !self.owns_lighting(&self.lighting.owner) || self.lighting.busy.is_some() || self.lighting.baking || self.lighting.study.is_some() { return; }
        let owner = self.lighting.owner.clone();
        let poll_owner = owner.clone();
        let editor = self.backend.config().unity.editor_path.clone();
        let mut args = lighting::bake_settings(self.lighting.bake_mode, self.lighting.bake_quality);
        args["save"] = json!(true);
        self.lighting.baking = true;
        self.lighting.bake_progress = 0.0;
        self.lighting.bake_started = Some(std::time::Instant::now());
        let (root2, editor2) = (root.clone(), editor.clone());
        self.env_bg(
            async move {
                let b = bridge(&root, editor)?;
                b.call("lighting_bake", args, &opts(3600)).await?.into_result()
            },
            cx,
            move |app, r, cx| {
                if !app.finish_lighting(&owner, cx) { return; }
                app.lighting.status = Some(match r {
                    Ok(v) => (true, format!("baked in {} s — {} lightmap(s){}", v["seconds"], v["lightmaps"], v["warnings"].as_array().filter(|w| !w.is_empty()).map(|w| format!(" — {}", w.iter().filter_map(|x| x.as_str()).collect::<Vec<_>>().join("; "))).unwrap_or_default())),
                    Err(e) => (false, format!("bake failed: {e:#}")),
                });
            },
        );
        // poll progress while the bake runs
        let backend = self.backend.clone();
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            let running = this.update(cx, |app, _| app.owns_lighting(&poll_owner) && app.lighting.baking).unwrap_or(false);
            if !running {
                break;
            }
            let (r, e) = (root2.clone(), editor2.clone());
            let h = backend.rt.spawn(async move { UnityBridge::new(&r, e).call("lighting_bake_status", json!({}), &opts(10)).await.ok()?.into_result().ok() });
            let progress = h.await.ok().flatten();
            let _ = this.update(cx, |app, cx| {
                if !app.owns_lighting(&poll_owner) || !app.lighting.baking { return; }
                if let Some(p) = progress.and_then(|v| v["progress"].as_f64()) {
                    app.lighting.bake_progress = p as f32;
                    cx.notify();
                }
            });
        })
        .detach();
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
            self.lighting = LightingUi::new(cx);
        }
        if self.lighting.outcome.as_ref().is_some_and(|o| !self.sun_current(&o.project)) {
            self.lighting.outcome = None;
            self.lighting.status = None;
            if let Some(old) = self.lighting.heat.take() { cx.defer(move |cx| cx.drop_image(old, None)); }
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
            probe_row = probe_row
                .child(primary("lt-probes", "Place probes", ACCENT).on_click(cx.listener(|this, _, _, cx| this.lighting_probes(false, cx))))
                .child(button("lt-probes-x", "Remove probes", MUTED).on_click(cx.listener(|this, _, _, cx| this.lighting_probes(true, cx))));
        }
        let mut bake_row = div().flex().flex_wrap().gap_1().items_center();
        for (m, label) in [(BakeMode::Realtime, "Realtime"), (BakeMode::Mixed, "Mixed"), (BakeMode::Baked, "Fully baked")] {
            bake_row = bake_row.child(button(SharedString::from(format!("lt-bm-{label}")), label, if ui.bake_mode == m { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.lighting.bake_mode = m;
                cx.notify();
            })));
        }
        bake_row = bake_row.child(div().w(px(10.)));
        for (q, label) in [(BakeQuality::Draft, "Draft"), (BakeQuality::Medium, "Medium"), (BakeQuality::High, "High")] {
            bake_row = bake_row.child(button(SharedString::from(format!("lt-bq-{label}")), label, if ui.bake_quality == q { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.lighting.bake_quality = q;
                cx.notify();
            })));
        }
        if ui.baking {
            let secs = ui.bake_started.map(|t| t.elapsed().as_secs()).unwrap_or(0);
            let pct = (ui.bake_progress * 100.0).clamp(0.0, 100.0);
            bake_row = bake_row.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().w(px(200.)).h(px(10.)).rounded_sm().bg(rgb(BORDER)).child(div().h_full().w(px(2.0 * pct)).rounded_sm().bg(rgb(OK))))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!("Baking… {pct:.0}% · {secs} s"))),
            );
        } else if can {
            bake_row = bake_row.child(primary("lt-bake", "Bake lighting", WARN).on_click(cx.listener(|this, _, _, cx| this.lighting_bake(cx))));
        }

        // ---- results
        let mut results = div().flex().flex_col().gap_1();
        if let Some(o) = &ui.outcome {
            let pic = |label: String, p: &Path| div().flex().flex_col().gap_0p5().child(div().text_xs().text_color(rgb(MUTED)).child(label)).child(div().rounded_md().bg(rgb(BG)).p_0p5().child(img(p.to_path_buf()).w(px(300.)).h(px(169.))));
            let mut row = div().flex().flex_wrap().gap_2();
            if let Some(b) = o.before.first() {
                row = row.child(pic(format!("Before — {}", b.view), &b.path));
            }
            if let Some(a) = o.after.first() {
                row = row.child(pic(format!("After — {}", a.view), &a.path));
            }
            if let Some(h) = &ui.heat {
                row = row.child(div().flex().flex_col().gap_0p5().child(div().text_xs().text_color(rgb(MUTED)).child(format!("What changed{}", o.changed_pct.map(|p| format!(" ({p:.0}% of pixels)")).unwrap_or_default()))).child(div().rounded_md().bg(rgb(BG)).p_0p5().child(img(h.clone()).w(px(300.)).h(px(169.)))));
            }
            results = results.child(row);
            for (label, shots) in [("Before", &o.before), ("After", &o.after)] {
                if let Some(ex) = shots.first().and_then(|s| s.exposure.as_ref()) {
                    let good = ex.verdict == "balanced";
                    results = results.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .items_center()
                            .child(div().w(px(52.)).text_xs().text_color(rgb(MUTED)).child(label))
                            .child(chip(ex.verdict.clone(), if good { OK } else { WARN }))
                            .child(div().text_xs().text_color(rgb(TEXT)).child(format!("brightness {:.0}/255 · blown-out {:.1}% · crushed blacks {:.1}%", ex.mean, ex.over_pct, ex.under_pct)))
                            .when(!good, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("→ {}", ex.advice)))),
                    );
                }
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
                .child(if ui.outcome.is_some() { results.into_any_element() } else { div().text_xs().text_color(rgb(MUTED)).child("Apply a mood to see before/after renders here.").into_any_element() }),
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
