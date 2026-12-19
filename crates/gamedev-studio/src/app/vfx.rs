//! VFX tab: a preset gallery (offline sketch thumbnails), effects in `Design/vfx/*.toml` with
//! sliders for the main knobs (amount, size, lifetime, speed, gravity, noise), tint / texture /
//! blend / loop choices, a live sketch, a per-platform budget meter, "Build in Unity"
//! (Shuriken prefab) and "Preview Built Prefab" (selectable Unity frames, optional GIF).

use super::{editor::{OutputScope, PreviewScope}, StudioApp, Tab};
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, img, prelude::*, px, rgb, Context, Div, Entity, ObjectFit, SharedString, Task};
use serde_json::Value;
use std::{path::{Path, PathBuf}, sync::{Arc, Weak}, time::Instant};
use studio_core::events::Level;
use studio_core::vfx::{self, Platform, Status, VfxPlan, VfxSpec};
use studio_media::vfx_textures::{self, SketchSprite};

mod preset;
pub(super) mod preview;
#[cfg(debug_assertions)]
mod replay;

#[derive(Default)]
pub struct VfxUi {
    list: Vec<vfx::SpecEntry>,
    selected: Option<String>,
    /// The selected effect being edited (saved with "Save").
    spec: Option<VfxSpec>,
    dirty: bool,
    sketch: Option<PathBuf>,
    preview: Option<Arc<preview::Preview>>,
    preview_sample: usize,
    player: preview::Player,
    playback: Option<Task<()>>,
    draft_revision: Arc<()>,
    thumbs_ready: bool,
    preset_preview: preset::State,
    desk_view: Option<DeskView>,
    loaded_ms: i64,
    busy: Option<&'static str>,
    last_build: Option<Value>,
    show_editor: bool,
    editor: Option<Entity<TextInput>>,
    editor_for: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DeskView {
    Presets,
    Effects,
}

impl DeskView {
    fn restored(explicit: Option<Self>, effects: usize) -> Self {
        explicit.unwrap_or(if effects == 0 { Self::Presets } else { Self::Effects })
    }
}

#[derive(Clone, Copy)]
enum CaptureAction {
    Select(usize),
    Toggle,
    Rate(f64),
}

#[derive(Clone)]
struct CaptureScope {
    output: OutputScope,
    dock: Option<PreviewScope>,
    capture: Weak<preview::Preview>,
}

impl CaptureScope {
    fn visible(&self, app: &StudioApp) -> bool {
        self.output.current(app)
            && app.vfx_ui.preview.as_ref().is_some_and(|current| self.capture.ptr_eq(&Arc::downgrade(current)))
            && self.dock.as_ref().map_or(app.tab == Tab::Vfx, |dock| dock.visible(app))
    }
}

impl VfxUi {
    fn replace_capture(&mut self, capture: Option<Arc<preview::Preview>>) {
        self.playback = None;
        self.player = preview::Player::default();
        self.preview_sample = 0;
        self.preview = capture;
    }
}

const TINTS: &[(&str, &str, &str)] = &[
    ("Fire", "#ffd27a", "#ff5a1f"),
    ("Ice", "#e6f8ff", "#7cc8ff"),
    ("Toxic", "#d4ff7a", "#4fd13a"),
    ("Arcane", "#d1a8ff", "#6b7bff"),
    ("Blood", "#ff7a7a", "#8a0f0f"),
    ("Gold", "#fff3b0", "#e0a030"),
    ("Mono", "#ffffff", "#c8c8c8"),
];

fn vfx_sample_image(capture: &preview::Preview, sample: usize) -> gpui::Div {
    let frame = sample.checked_sub(1).and_then(|index| capture.frames.get(index));
    let image = frame.map_or_else(|| capture.sheet.clone(), |frame| frame.path.clone());
    let label = frame.map_or_else(
        || format!("{} · Contact sheet", capture.source),
        |frame| format!("{} · Sample {sample} of {} · {:.3} s · {} particles",
            capture.source, capture.frames.len(), frame.seconds, frame.particles.unwrap_or_default()),
    );
    div().flex().flex_col().gap_1()
        .child(div().text_xs().text_color(rgb(MUTED)).child(label))
        .child(img(image).w_full().h(px(192.)).object_fit(ObjectFit::Contain))
}

fn vfx_framing_size([x, y, z]: [f64; 3]) -> gpui::Div {
    div().text_xs().text_color(rgb(MUTED)).child(format!(
        "Camera framing at last sample · X {x:.2} · Y {y:.2} · Z {z:.2} units"
    ))
}

fn studio_dir(root: &Path) -> PathBuf {
    root.join(".gamedev-studio").join("vfx")
}

fn to_media(sprites: &[vfx::SketchSprite]) -> Vec<SketchSprite> {
    sprites.iter().map(|s| SketchSprite { x: s.x as f32, y: s.y as f32, r: s.r as f32, rgba: s.rgba.map(|v| v as f32), stretch: s.stretch as f32, angle: s.angle as f32 }).collect()
}

/// Render the offline sketch of `plan` to `out`.
fn render_sketch(plan: &VfxPlan, size: u32, out: &Path) -> anyhow::Result<PathBuf> {
    let t = vfx::thumbnail_time(plan);
    let sprites = vfx::sketch(plan, t, 7);
    let b = vfx::sketch_bounds(&sprites);
    vfx_textures::render_sketch(&to_media(&sprites), b.map(|v| v as f32), plan.renderer.blend == vfx::BlendMode::Additive, size, out)
}

fn base_plan(spec: &VfxSpec) -> Option<VfxPlan> {
    vfx::plan(&vfx::spec_from_preset(&spec.name, spec.preset.as_deref().unwrap_or("custom"))).ok().or_else(|| vfx::plan(&VfxSpec { name: spec.name.clone(), ..Default::default() }).ok())
}

fn avg(r: [f64; 2]) -> f64 {
    (r[0] + r[1]) / 2.0
}

fn arr(v: [f64; 2]) -> toml::Value {
    toml::Value::Array(vec![toml::Value::Float(round3(v[0])), toml::Value::Float(round3(v[1]))])
}

fn round3(v: f64) -> f64 {
    (v * 1000.0).round() / 1000.0
}

/// Total emitted per second-ish (for the "amount" slider): rate + bursts.
fn amount(p: &VfxPlan) -> f64 {
    p.emission.rate + p.emission.rate_over_distance + p.emission.bursts.iter().map(|b| b.count[1] as f64).sum::<f64>()
}

#[derive(Clone, Copy)]
enum Knob {
    Amount,
    Size,
    Lifetime,
    Speed,
    Gravity,
    Noise,
}

impl Knob {
    fn label(self) -> &'static str {
        match self {
            Knob::Amount => "Amount",
            Knob::Size => "Size",
            Knob::Lifetime => "Lifetime",
            Knob::Speed => "Speed",
            Knob::Gravity => "Gravity",
            Knob::Noise => "Turbulence",
        }
    }
    /// Slider range: multipliers of the preset for the relative knobs, absolute otherwise.
    fn range(self) -> (f64, f64) {
        match self {
            Knob::Gravity => (-1.0, 2.0),
            Knob::Noise => (0.0, 2.0),
            _ => (0.25, 3.0),
        }
    }
    fn relative(self) -> bool {
        !matches!(self, Knob::Gravity | Knob::Noise)
    }
    /// The knob's current value for `cur` relative to `base`.
    fn value(self, cur: &VfxPlan, base: &VfxPlan) -> f64 {
        let ratio = |a: f64, b: f64| if b.abs() < 1e-9 { 1.0 } else { a / b };
        match self {
            Knob::Amount => ratio(amount(cur), amount(base)),
            Knob::Size => ratio(avg(cur.main.size), avg(base.main.size)),
            Knob::Lifetime => ratio(avg(cur.main.lifetime), avg(base.main.lifetime)),
            Knob::Speed => ratio(avg(cur.main.speed), avg(base.main.speed)),
            Knob::Gravity => cur.main.gravity,
            Knob::Noise => cur.noise.strength,
        }
    }
    /// Write the overrides that put the knob at `v`.
    fn apply(self, spec: &mut VfxSpec, base: &VfxPlan, v: f64) {
        let k = v;
        match self {
            Knob::Amount => {
                vfx::set_override(spec, "emission.rate", toml::Value::Float(round3(base.emission.rate * k)));
                vfx::set_override(spec, "emission.rate_over_distance", toml::Value::Float(round3(base.emission.rate_over_distance * k)));
                let bursts: Vec<toml::Value> = base
                    .emission
                    .bursts
                    .iter()
                    .map(|b| {
                        let mut t = toml::Table::new();
                        t.insert("time".into(), toml::Value::Float(b.time));
                        let c = |n: u32| toml::Value::Integer(((n as f64 * k).round() as i64).max(1));
                        t.insert("count".into(), toml::Value::Array(vec![c(b.count[0]), c(b.count[1])]));
                        t.insert("cycles".into(), toml::Value::Integer(b.cycles as i64));
                        t.insert("interval".into(), toml::Value::Float(b.interval));
                        toml::Value::Table(t)
                    })
                    .collect();
                vfx::set_override(spec, "emission.bursts", toml::Value::Array(bursts));
                vfx::set_override(spec, "main.max_particles", toml::Value::Integer(((base.main.max_particles as f64 * k).ceil() as i64).clamp(1, 100_000)));
            }
            Knob::Size => vfx::set_override(spec, "main.size", arr([base.main.size[0] * k, base.main.size[1] * k])),
            Knob::Lifetime => vfx::set_override(spec, "main.lifetime", arr([base.main.lifetime[0] * k, base.main.lifetime[1] * k])),
            Knob::Speed => vfx::set_override(spec, "main.speed", arr([base.main.speed[0] * k, base.main.speed[1] * k])),
            Knob::Gravity => vfx::set_override(spec, "main.gravity", toml::Value::Float(round3(v))),
            Knob::Noise => {
                vfx::set_override(spec, "noise.strength", toml::Value::Float(round3(v)));
                if base.noise.frequency <= 0.0 {
                    vfx::set_override(spec, "noise.frequency", toml::Value::Float(0.8));
                }
            }
        }
    }
}

const KNOBS: &[Knob] = &[Knob::Amount, Knob::Size, Knob::Lifetime, Knob::Speed, Knob::Gravity, Knob::Noise];
const CELLS: usize = 24;

fn status_color(s: Status) -> u32 {
    match s {
        Status::Ok => OK,
        Status::Warn => WARN,
        Status::Over => ERR,
    }
}

impl VfxUi {
    pub(super) fn preview_files(&self) -> impl Iterator<Item = PathBuf> + '_ {
        self.preview.iter().flat_map(|preview| preview.files())
    }
}

impl StudioApp {
    fn refresh_vfx(&mut self, force: bool) {
        let now = studio_core::db::now_ms();
        if !force && now - self.vfx_ui.loaded_ms < 3000 {
            return;
        }
        self.vfx_ui.loaded_ms = now;
        let Some(s) = self.backend.studio() else { return };
        self.vfx_ui.list = s.vfx_specs();
        if !self.vfx_ui.thumbs_ready {
            // one sketch per preset (cheap; regenerated when missing)
            let dir = studio_dir(&s.paths.root).join("thumbs");
            for (k, _) in vfx::PRESETS {
                let out = dir.join(format!("{k}.png"));
                if out.is_file() {
                    continue;
                }
                if let Ok(p) = vfx::plan(&vfx::spec_from_preset("Thumb", k)) {
                    if let Err(e) = render_sketch(&p, 112, &out) {
                        self.backend.log(Level::Warn, "vfx", format!("thumbnail {k}: {e:#}"));
                    }
                }
            }
            self.vfx_ui.thumbs_ready = true;
        }
        if self.vfx_ui.selected.is_none() {
            if let Some(first) = self.vfx_ui.list.first().map(|e| e.name.clone()) {
                self.select_vfx(first);
            }
        }
    }

    fn select_vfx(&mut self, name: String) {
        let spec = self.vfx_ui.list.iter().find(|e| e.name == name).and_then(|e| e.spec.clone());
        self.vfx_ui.selected = Some(name);
        self.vfx_ui.spec = spec;
        self.vfx_ui.dirty = false;
        self.vfx_ui.editor_for = None;
        self.update_vfx_sketch();
    }

    fn update_vfx_sketch(&mut self) {
        self.vfx_ui.draft_revision = Arc::new(());
        self.vfx_ui.replace_capture(None);
        self.vfx_ui.last_build = None;
        if let Some(old) = self.vfx_ui.sketch.take() {
            let _ = std::fs::remove_file(old);
        }
        let Some(s) = self.backend.studio() else { return };
        let Some(plan) = self.vfx_ui.spec.as_ref().and_then(|sp| vfx::plan(sp).ok()) else { return };
        // a new file per render: images are cached by path
        let out = studio_dir(&s.paths.root).join(format!("sketch-{}-{}.png", plan.name, studio_core::db::now_ms()));
        match render_sketch(&plan, 280, &out) {
            Ok(p) => self.vfx_ui.sketch = Some(p),
            Err(e) => self.backend.log(Level::Warn, "vfx", format!("sketch: {e:#}")),
        }
    }

    fn save_vfx(&mut self) -> bool {
        let (Some(s), Some(spec)) = (self.backend.studio(), self.vfx_ui.spec.clone()) else { return false };
        match vfx::save(&s.paths.root, &spec) {
            Ok(rel) => {
                self.backend.log(Level::Info, "vfx", format!("saved {rel}"));
                self.vfx_ui.dirty = false;
                self.vfx_ui.editor_for = None;
                self.refresh_vfx(true);
                true
            }
            Err(e) => {
                self.backend.log(Level::Error, "vfx", format!("{e:#}"));
                false
            }
        }
    }

    fn vfx_editor(&mut self, cx: &mut Context<Self>) -> Option<Entity<TextInput>> {
        let spec = self.vfx_ui.spec.as_ref()?;
        let key = format!("{}:{}", spec.name, self.vfx_ui.dirty);
        if self.vfx_ui.editor_for.as_deref() != Some(key.as_str()) || self.vfx_ui.editor.is_none() {
            let text = vfx::to_toml(spec).unwrap_or_default();
            self.vfx_ui.editor = Some(cx.new(|cx| {
                let mut t = TextInput::new(cx, "TOML effect spec (Shift+Enter for a new line)", true);
                t.text = text;
                t
            }));
            self.vfx_ui.editor_for = Some(key);
        }
        self.vfx_ui.editor.clone()
    }

    fn apply_vfx_toml(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.vfx_ui.editor.as_ref().map(|e| e.read(cx).text.clone()) else { return };
        match vfx::parse(&text).and_then(|sp| vfx::plan(&sp).map(|_| sp)) {
            Ok(sp) => {
                self.vfx_ui.spec = Some(sp);
                self.vfx_ui.dirty = true;
                self.update_vfx_sketch();
            }
            Err(e) => self.backend.log(Level::Error, "vfx", format!("{e:#}")),
        }
    }

    fn edit_vfx(&mut self, f: impl FnOnce(&mut VfxSpec, &VfxPlan)) {
        let Some(spec) = self.vfx_ui.spec.as_mut() else { return };
        let Some(base) = base_plan(spec) else { return };
        f(spec, &base);
        self.vfx_ui.dirty = true;
        self.update_vfx_sketch();
    }

    fn run_vfx_job<T: Send + 'static>(
        &mut self,
        busy: &'static str,
        fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut StudioApp, T) + 'static,
    ) {
        let Some(studio) = self.backend.studio() else { return };
        if self.vfx_ui.busy.is_some() {
            return;
        }
        let owner = Arc::downgrade(&studio);
        let revision = Arc::downgrade(&self.vfx_ui.draft_revision);
        self.vfx_ui.busy = Some(busy);
        self.run_bg("vfx", async move { Ok(fut.await) }, cx, move |app, r: anyhow::Result<T>| {
            if !app.backend.studio().is_some_and(|studio| owner.ptr_eq(&Arc::downgrade(&studio))) {
                return;
            }
            app.vfx_ui.busy = None;
            if !revision.ptr_eq(&Arc::downgrade(&app.vfx_ui.draft_revision)) {
                return;
            }
            match r {
                Ok(v) => done(app, v),
                Err(e) => app.backend.log(Level::Error, "vfx", format!("{e:#}")),
            }
        });
    }

    fn build_vfx(&mut self, cx: &mut Context<Self>) {
        if self.vfx_ui.dirty && !self.save_vfx() {
            return;
        }
        let (Some(s), Some(spec)) = (self.backend.studio(), self.vfx_ui.spec.clone()) else { return };
        let plan = match vfx::plan(&spec) {
            Ok(p) => p,
            Err(e) => return self.backend.log(Level::Error, "vfx", format!("{e:#}")),
        };
        let root = s.paths.root.clone();
        self.vfx_ui.replace_capture(None);
        self.vfx_ui.last_build = None;
        self.run_vfx_job(
            "building…",
            async move {
                let tex = vfx::procedural_textures(&plan);
                tokio::task::spawn_blocking(move || vfx_textures::ensure(&root, &tex)).await??;
                s.vfx_build(&plan).await
            },
            cx,
            |app, v: Value| app.vfx_ui.last_build = Some(v),
        );
    }

    fn preview_vfx(&mut self, gif: bool, cx: &mut Context<Self>) {
        let (Some(s), Some(spec)) = (self.backend.studio(), self.vfx_ui.spec.clone()) else { return };
        let Ok(plan) = vfx::plan(&spec) else { return };
        let root = s.paths.root.clone();
        self.run_vfx_job(
            "rendering in Unity…",
            async move {
                let reply = s.vfx_preview(&plan, preview::SAMPLES, preview::SIZE).await?;
                let times = vfx::preview_times(&plan, preview::SAMPLES);
                tokio::task::spawn_blocking(move || {
                    preview::Preview::compose(&root, plan.prefab_path, &times, reply, gif)
                }).await?
            },
            cx,
            |app, capture| {
                app.vfx_ui.replace_capture(Some(Arc::new(capture)));
            },
        );
    }

    fn inspect_vfx_frame(
        &self,
        capture: &Arc<preview::Preview>,
        index: usize,
    ) -> impl Fn(&mut Self, &gpui::ClickEvent, &mut gpui::Window, &mut Context<Self>) + use<> {
        let capture = Arc::downgrade(capture);
        let scope = super::editor::OutputScope::capture(self);
        move |app, _, _, cx| {
            if scope.as_ref().is_some_and(|scope| scope.current(app)) {
                if let Some(current) = app.vfx_ui.preview.clone().filter(|current| {
                    capture.ptr_eq(&Arc::downgrade(current))
                }) {
                    app.apply_capture_sample(index, current.timeline.as_ref());
                    app.inspect_tool_files_at(current.files().collect(), Some(index), current.source, cx);
                }
            }
        }
    }

    fn apply_capture_sample(&mut self, sample: usize, timeline: Option<&preview::Timeline>) {
        self.vfx_ui.playback = None;
        self.vfx_ui.preview_sample = sample;
        self.vfx_ui.player.seek(timeline.map_or(0., |timing| timing.start(sample)));
    }

    fn capture_action(
        &mut self, scope: &CaptureScope, action: CaptureAction, cx: &mut Context<Self>,
    ) {
        let Some(capture) = scope.capture.upgrade() else { return };
        let timing = capture.timeline.as_ref();
        if let CaptureAction::Select(sample) = action {
            self.apply_capture_sample(sample, timing);
            cx.notify();
            return;
        }
        let Some(timing) = timing else { return };
        let player = &mut self.vfx_ui.player;
        let now = Instant::now();
        match action {
            CaptureAction::Toggle if player.playing() => player.pause(now),
            CaptureAction::Toggle => player.start(now),
            CaptureAction::Rate(rate) => player.set_rate(rate, now),
            CaptureAction::Select(_) => return,
        }
        self.vfx_ui.playback = None;
        if let Some((sample, delay)) = player.tick(timing, now) {
            self.vfx_ui.preview_sample = sample;
            let scope = scope.clone();
            self.vfx_ui.playback = Some(cx.spawn(async move |app, cx| {
                let mut delay = delay;
                loop {
                    cx.background_executor().timer(delay).await;
                    let result = app.update(cx, |app, cx| {
                        let timing = capture.timeline.as_ref()?;
                        let visible = scope.visible(app);
                        let ui = &mut app.vfx_ui;
                        if !visible {
                            ui.player.seek(timing.start(ui.preview_sample));
                            cx.notify();
                            return None;
                        }
                        let (sample, next) = ui.player.tick(timing, Instant::now())?;
                        if ui.preview_sample != sample {
                            ui.preview_sample = sample;
                            cx.notify();
                        }
                        Some(next)
                    });
                    let Ok(Some(next)) = result else { break };
                    delay = next;
                }
            }));
        }
        cx.notify();
    }

    fn vfx_transport(
        &self, capture: &Arc<preview::Preview>, dock: Option<&PreviewScope>, cx: &mut Context<Self>,
    ) -> gpui::Div {
        let Some(output) = OutputScope::capture(self) else { return div() };
        let scope = CaptureScope { output, dock: dock.cloned(), capture: Arc::downgrade(capture) };
        let control = |name, label: String, color, action, cx: &mut Context<Self>| {
            let scope = scope.clone();
            let row = button(name, label, color).on_click(cx.listener(move |app, _, w, cx| {
                if w.is_window_active() && cx.active_window() == Some(w.window_handle())
                    && scope.visible(app)
                    && scope.dock.as_ref().is_none_or(|dock| dock.current(app, w, cx))
                {
                    app.capture_action(&scope, action, cx);
                }
            }));
            super::editor::routes::measure_tool(name, true, row, cx)
        };
        let playing = self.vfx_ui.player.playing();
        let mut transport = div().flex().items_center().flex_wrap().gap_1();
        if capture.timeline.is_some() {
            transport = transport.child(control(
                "vfx-playback", if playing { "Pause" } else { "Play samples" }.to_owned(),
                ACCENT, CaptureAction::Toggle, cx,
            ));
            for (name, rate, label) in [
                ("vfx-half-speed", 0.5, "0.5×"), ("vfx-normal-speed", 1., "1×"),
                ("vfx-double-speed", 2., "2×"),
            ] {
                let color = if self.vfx_ui.player.rate() == rate { ACCENT } else { MUTED };
                transport = transport.child(control(name, label.to_owned(), color, CaptureAction::Rate(rate), cx));
            }
        }
        let mut samples = div().flex().flex_wrap().gap_1();
        for sample in 0..=capture.frames.len() {
            let scope = scope.clone();
            let label = if sample == 0 { "Sheet".to_owned() } else { sample.to_string() };
            let color = if sample == self.vfx_ui.preview_sample { ACCENT } else { MUTED };
            let row = button(("vfx-sample", sample), label, color)
                .on_click(cx.listener(move |app, _, w, cx| {
                    if w.is_window_active() && cx.active_window() == Some(w.window_handle())
                        && scope.visible(app)
                        && scope.dock.as_ref().is_none_or(|dock| dock.current(app, w, cx))
                    {
                        app.capture_action(&scope, CaptureAction::Select(sample), cx);
                    }
                }));
            samples = samples.child(super::editor::routes::measure_tool("vfx-sample", sample == 3, row, cx));
        }
        div().flex().flex_col().gap_1().child(transport).child(samples)
    }

    pub(in crate::app) fn vfx_dock_preview(
        &self, scope: &PreviewScope, cx: &mut Context<Self>,
    ) -> gpui::Div {
        let root = self.output_root();
        if let Some(preset) = self.vfx_preset_panel(Some(scope), cx) {
            return preset;
        }
        let Some(capture) = self.vfx_ui.preview.as_ref().filter(|capture| root.as_ref() == Some(&capture.root)) else {
            if let Some(sketch) = self.vfx_ui.sketch.as_ref().filter(|path| {
                root.as_ref().is_some_and(|root| path.starts_with(studio_dir(root)))
            }) {
                return div().flex().flex_col().gap_1()
                    .child(div().text_xs().text_color(rgb(MUTED)).child("Draft sketch"))
                    .child(img(sketch.clone()).w_full().h(px(192.)).object_fit(ObjectFit::Contain));
            }
            return div().text_xs().text_color(rgb(MUTED)).child("Open VFX to preview a built effect.");
        };
        div().flex().flex_col().gap_1()
            .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(capture.prefab.clone()))
            .when_some(capture.framing_size, |panel, size| panel.child(vfx_framing_size(size)))
            .child(self.vfx_transport(capture, Some(scope), cx))
            .child(vfx_sample_image(capture, self.vfx_ui.preview_sample))
    }

    fn vfx_capture_panel(&self, capture: &Arc<preview::Preview>, cx: &mut Context<Self>) -> gpui::Div {
        let mut panel = self.nav.sections.panel("Built prefab preview");
        panel = panel
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{} · {} samples", capture.prefab, capture.frames.len()
            )))
            .when_some(capture.framing_size, |panel, size| panel.child(vfx_framing_size(size)))
            .child(self.vfx_transport(capture, None, cx))
            .when(self.editor_visible(), |panel| {
                let overview = button("inspect-vfx", "Inspect all frames", ACCENT)
                    .on_click(cx.listener(self.inspect_vfx_frame(capture, 0)));
                let samples = capture.frames.iter().enumerate().map(|(index, frame)| {
                    let sample = button(("inspect-vfx-frame", index as u64), format!(
                        "{:.3} s · {} particles", frame.seconds, frame.particles.unwrap_or_default()
                    ), MUTED).on_click(cx.listener(self.inspect_vfx_frame(capture, index + 1)));
                    super::editor::routes::measure_tool("vfx-frame", index == 2, sample, cx)
                });
                panel.child(overview).child(div().flex().flex_wrap().gap_1().children(samples))
            })
            .child(if self.vfx_ui.preview_sample == 0 {
                div().child(img(capture.sheet.clone()).w_full().max_w(px(600.)))
            } else {
                vfx_sample_image(capture, self.vfx_ui.preview_sample.min(capture.frames.len()))
            })
            .when_some(capture.gif_error.as_ref(), |panel, error| {
                panel.child(div().text_xs().text_color(rgb(WARN)).child(format!("GIF unavailable · {error}")))
            });
        panel
    }

    fn knob_row(&self, ix: usize, knob: Knob, cur: &VfxPlan, base: &VfxPlan, cx: &mut Context<Self>) -> impl IntoElement {
        let (lo, hi) = knob.range();
        let v = knob.value(cur, base);
        let frac = ((v - lo) / (hi - lo)).clamp(0.0, 1.0);
        let mut bar = div().flex().flex_1().h(px(12.)).gap(px(1.));
        for c in 0..CELLS {
            let at = c as f64 / (CELLS - 1) as f64;
            let target = lo + (hi - lo) * at;
            bar = bar.child(
                div()
                    .id(SharedString::from(format!("vfx-k{ix}-{c}")))
                    .flex_1()
                    .h_full()
                    .rounded_xs()
                    .bg(rgb(if at <= frac + 1e-9 { ACCENT } else { BORDER }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.edit_vfx(|spec, base| knob.apply(spec, base, target));
                        cx.notify();
                    })),
            );
        }
        let shown = if knob.relative() { format!("×{v:.2}") } else { format!("{v:.2}") };
        div()
            .flex()
            .gap_2()
            .items_center()
            .child(div().w(px(80.)).text_xs().text_color(rgb(TEXT)).child(knob.label()))
            .child(bar)
            .child(div().w(px(52.)).text_xs().text_color(rgb(MUTED)).child(shown))
            .child(button(SharedString::from(format!("vfx-k{ix}-reset")), "↺", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                this.edit_vfx(|spec, base| {
                    let def = match knob {
                        Knob::Gravity => base.main.gravity,
                        Knob::Noise => base.noise.strength,
                        _ => 1.0,
                    };
                    knob.apply(spec, base, def)
                });
                cx.notify();
            })))
    }

    fn budget_view(&self, plan: &VfxPlan, tex: Option<u32>) -> impl IntoElement {
        let mut col = div().flex().flex_col().gap_1();
        for pl in [Platform::Mobile, Platform::Desktop] {
            let b = vfx::budget(plan, pl, tex);
            let mut rows = div().flex().flex_col().gap(px(2.));
            for l in &b.lines {
                let frac = if l.limit > 0.0 { (l.value / l.limit).min(1.25) / 1.25 } else { 0.0 };
                rows = rows.child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(div().w(px(82.)).text_xs().text_color(rgb(MUTED)).child(l.metric))
                        .child(
                            div()
                                .w(px(150.))
                                .h(px(8.))
                                .rounded_xs()
                                .bg(rgb(BORDER))
                                .child(div().h_full().w(px((150.0 * frac) as f32)).rounded_xs().bg(rgb(status_color(l.status)))),
                        )
                        .child(div().text_xs().text_color(rgb(status_color(l.status))).child(format!("{} / {}", trim(l.value), trim(l.limit)))),
                );
            }
            col = col
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(div().text_xs().text_color(rgb(TEXT)).child(match pl {
                            Platform::Mobile => "Mobile",
                            Platform::Desktop => "Desktop",
                        }))
                        .child(chip(
                            match b.status {
                                Status::Ok => "within budget",
                                Status::Warn => "close to the limit",
                                Status::Over => "over budget",
                            },
                            status_color(b.status),
                        )),
                )
                .child(rows);
        }
        col
    }

    fn show_vfx_desk_view(&mut self, view: DeskView) {
        self.vfx_ui.desk_view = Some(view);
        self.nav.sections.scroll.set_offset(Default::default());
    }

    pub(super) fn vfx_desk_switcher(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.tab != Tab::Vfx || !self.editor_visible() {
            return None;
        }
        let scope = OutputScope::capture(self)?;
        let n = self.vfx_ui.list.len();
        let view = DeskView::restored(self.vfx_ui.desk_view, n);
        let mut switcher = div().flex().flex_wrap().flex_none().gap_2();
        for (id, label, target) in [
            ("vfx-desk-presets", "Presets".into(), DeskView::Presets),
            ("vfx-desk-effects", format!("Saved effects ({n})"), DeskView::Effects),
        ] {
            let scope = scope.clone();
            switcher = switcher.child(
                button(id, label, if view == target { ACCENT } else { MUTED })
                    .tab_index(0)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if app.tab == Tab::Vfx && app.editor_visible() && scope.current(app) {
                            app.show_vfx_desk_view(target);
                            cx.notify();
                        }
                    })),
            );
        }
        Some(switcher)
    }

    pub(super) fn vfx_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let docked = self.editor_visible();
        let wide = !docked && self.nav.window_width >= 1200.;
        self.refresh_vfx(false);
        let n = self.vfx_ui.list.len();
        let view = DeskView::restored(self.vfx_ui.desk_view, n);
        let show_presets = !docked || view == DeskView::Presets;
        let show_effects = !docked || view == DeskView::Effects;
        let editor = if show_effects && self.vfx_ui.show_editor { self.vfx_editor(cx) } else { None };
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        let busy = self.vfx_ui.busy;

        // preset gallery
        let mut gallery = div().flex().flex_wrap().gap_2();
        for (ix, (k, d)) in vfx::PRESETS.iter().enumerate() {
            let thumb = root.as_ref().map(|r| studio_dir(r).join("thumbs").join(format!("{k}.png"))).filter(|p| p.is_file());
            let key = *k;
            gallery = gallery.child(
                div()
                    .id(("vfx-preset", ix as u64))
                    .w(px(124.))
                    .p_1()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .border_1()
                    .border_color(rgb(BORDER))
                    .cursor_pointer()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(match thumb {
                        Some(t) => div().w(px(112.)).h(px(112.)).rounded_sm().overflow_hidden().child(img(t).w(px(112.)).h(px(112.))),
                        None => div().w(px(112.)).h(px(112.)).rounded_sm().bg(rgb(BG)),
                    })
                    .child(div().text_xs().text_color(rgb(TEXT)).child(k.replace('_', " ")))
                    .child(div().text_xs().text_color(rgb(MUTED)).line_clamp(2).child(*d))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.preview_vfx_preset(key, cx);
                    })),
            );
        }

        let selection_locked = self.vfx_ui.dirty || busy.is_some();
        let mut list = div().flex().flex_wrap().gap_1();
        for (ix, e) in self.vfx_ui.list.iter().enumerate() {
            let sel = self.vfx_ui.selected.as_deref() == Some(e.name.as_str());
            let n = e.name.clone();
            let label = if e.problems.is_empty() {
                e.name.clone()
            } else {
                format!("{} ({} problem(s))", e.name, e.problems.len())
            };
            let color = if sel { ACCENT } else if e.problems.is_empty() { MUTED } else { ERR };
            let scope = OutputScope::capture(self);
            list = list.child(
                button(("vfx-row", ix as u64), label, color)
                    .when(sel || selection_locked, |row| row.cursor_default())
                    .when(!sel && selection_locked, |row| row.opacity(0.6))
                    .when(!sel && !selection_locked, |row| {
                        row.on_click(cx.listener(move |app, _, _, cx| {
                            if !scope.as_ref().is_some_and(|scope| scope.current(app))
                                || app.tab != Tab::Vfx
                                || app.vfx_ui.dirty
                                || app.vfx_ui.busy.is_some()
                                || app.vfx_ui.selected.as_ref() == Some(&n)
                                || !app.vfx_ui.list.iter().any(|entry| entry.name == n)
                            {
                                return;
                            }
                            app.vfx_ui.preset_preview.clear();
                            app.select_vfx(n.clone());
                            cx.notify();
                        }))
                    }),
            );
        }

        let mut detail = div().flex().flex_col().gap_1();
        if let Some(spec) = self.vfx_ui.spec.clone().filter(|_| show_effects) {
            match vfx::plan(&spec) {
                Ok(plan) => {
                    let base = base_plan(&spec).unwrap_or_else(|| plan.clone());
                    let mut knobs = div().flex().flex_col().gap_1();
                    for (ix, k) in KNOBS.iter().enumerate() {
                        knobs = knobs.child(self.knob_row(ix, *k, &plan, &base, cx));
                    }
                    // tint / texture / blend / loop
                    let mut tints = div().flex().flex_wrap().gap_1().child(button("vfx-tint-preset", "Preset colours", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.edit_vfx(|spec, _| {
                            if let Some(m) = spec.overrides.get_mut("main").and_then(|m| m.as_table_mut()) {
                                m.remove("color");
                            }
                        });
                        cx.notify();
                    })));
                    for (ix, (n, a, b)) in TINTS.iter().enumerate() {
                        let (a, b) = (a.to_string(), b.to_string());
                        let on = plan.main.color[0].eq_ignore_ascii_case(&a) && plan.main.color[1].eq_ignore_ascii_case(&b);
                        tints = tints.child(
                            div()
                                .id(("vfx-tint", ix as u64))
                                .flex()
                                .gap_1()
                                .items_center()
                                .px_1()
                                .rounded_sm()
                                .border_1()
                                .border_color(rgb(if on { ACCENT } else { BORDER }))
                                .cursor_pointer()
                                .child(div().w(px(10.)).h(px(10.)).rounded_xs().bg(rgb(u32::from_str_radix(&a[1..], 16).unwrap_or(0xffffff))))
                                .child(div().w(px(10.)).h(px(10.)).rounded_xs().bg(rgb(u32::from_str_radix(&b[1..], 16).unwrap_or(0xffffff))))
                                .child(div().text_xs().text_color(rgb(TEXT)).child(*n))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    let v = toml::Value::Array(vec![toml::Value::String(a.clone()), toml::Value::String(b.clone())]);
                                    this.edit_vfx(|spec, _| vfx::set_override(spec, "main.color", v));
                                    cx.notify();
                                })),
                        );
                    }
                    let mut textures = div().flex().flex_wrap().gap_1();
                    for (ix, (t, _)) in vfx::PROCEDURAL_TEXTURES.iter().enumerate() {
                        let on = plan.renderer.texture == *t;
                        let tv = t.to_string();
                        textures = textures.child(
                            button(("vfx-tex", ix as u64), t.replace('_', " "), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                                let v = toml::Value::String(tv.clone());
                                this.edit_vfx(|spec, _| vfx::set_override(spec, "renderer.texture", v));
                                cx.notify();
                            })),
                        );
                    }
                    let additive = plan.renderer.blend == vfx::BlendMode::Additive;
                    let looping = plan.main.looping;
                    let toggles = div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .child(button("vfx-blend", if additive { "Blend: additive (glow)" } else { "Blend: alpha (smoke, dust)" }, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                            let v = toml::Value::String(if additive { "alpha" } else { "additive" }.into());
                            this.edit_vfx(|spec, _| vfx::set_override(spec, "renderer.blend", v));
                            cx.notify();
                        })))
                        .child(button("vfx-loop", if looping { "Looping" } else { "One-shot" }, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                            this.edit_vfx(|spec, _| vfx::set_override(spec, "main.looping", toml::Value::Boolean(!looping)));
                            cx.notify();
                        })));

                    let sketch = self.vfx_ui.sketch.clone().filter(|p| p.is_file());
                    let tex_px: Option<u32> = None;
                    let sketch_size = px(if docked { 156. } else { 280. });
                    let dirty = self.vfx_ui.dirty;
                    detail = detail
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .child(primary("vfx-build", if busy == Some("building…") { "Building…" } else { "▶ Build in Unity" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
                                    if this.vfx_ui.busy.is_none() {
                                        this.build_vfx(cx);
                                    }
                                    cx.notify();
                                })))
                                .child(button("vfx-preview", if busy == Some("rendering in Unity…") { "Rendering…" } else { "Preview Built Prefab" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
                                    if this.vfx_ui.busy.is_none() {
                                        this.preview_vfx(false, cx);
                                    }
                                    cx.notify();
                                })))
                                .child(button("vfx-gif", "Preview + GIF", MUTED).on_click(cx.listener(|this, _, _, cx| {
                                    if this.vfx_ui.busy.is_none() {
                                        this.preview_vfx(true, cx);
                                    }
                                    cx.notify();
                                })))
                                .child(button("vfx-save", if dirty { "Save changes" } else { "Saved" }, if dirty { OK } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                                    this.save_vfx();
                                    cx.notify();
                                })))
                                .when(dirty, |d| {
                                    d.child(button("vfx-revert", "Revert", WARN).on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(n) = this.vfx_ui.selected.clone() {
                                            this.refresh_vfx(true);
                                            this.select_vfx(n);
                                        }
                                        cx.notify();
                                    })))
                                })
                                .child(button("vfx-toml", if self.vfx_ui.show_editor { "Hide TOML" } else { "Edit TOML" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
                                    this.vfx_ui.show_editor = !this.vfx_ui.show_editor;
                                    cx.notify();
                                }))),
                        )
                        .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                            "{} · {} → {} · {} system(s) · {}{}",
                            spec.name,
                            plan.kind.replace('_', " "),
                            plan.prefab_path,
                            1 + plan.sub_emitters.len(),
                            if plan.main.looping { "looping" } else { "one-shot" },
                            if dirty { " · unsaved changes" } else { "" }
                        )))
                        .child(
                            div()
                                .flex()
                                .when(docked, |row| row.flex_wrap())
                                .gap_3()
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .w(sketch_size)
                                        .max_w_full()
                                        .gap_1()
                                        .child(match sketch {
                                            Some(p) => div().w_full().h(sketch_size).rounded_md().overflow_hidden()
                                                .child(img(p).size_full().object_fit(ObjectFit::Contain)),
                                            None => div().w_full().h(sketch_size).rounded_md().bg(rgb(BG)),
                                        })
                                        .child(div().text_xs().text_color(rgb(MUTED)).child("Offline sketch")),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .when(docked, |controls| controls.w(px(232.)).min_w_0().flex_grow_1())
                                        .when(!docked, |controls| controls.min_w_0().flex_1())
                                        .max_w_full()
                                        .gap_1()
                                        .child(section("SHAPE OF THE EFFECT"))
                                        .child(knobs)
                                        .child(section("COLOUR"))
                                        .child(tints)
                                        .child(section("TEXTURE"))
                                        .child(textures)
                                        .child(div().text_xs().text_color(rgb(MUTED)).child(vfx::PROCEDURAL_TEXTURES.iter().find(|(n, _)| *n == plan.renderer.texture).map(|(_, u)| u.to_string()).unwrap_or_else(|| format!("custom texture {}", plan.renderer.texture))))
                                        .child(toggles)
                                        .child(section("BUDGET (peak particles · overdraw at 8 m · texture · sub-emitters)"))
                                        .child(self.budget_view(&plan, tex_px)),
                                ),
                        );
                }
                Err(e) => {
                    detail = detail.child(div().text_xs().text_color(rgb(ERR)).child(format!("{e:#}")));
                }
            }
            if let Some(b) = &self.vfx_ui.last_build {
                detail = detail.child(div().text_xs().text_color(rgb(OK)).child(format!(
                    "built {} ({} system(s), {} pipeline){}",
                    b["prefab"].as_str().unwrap_or("?"),
                    b["systems"],
                    b["pipeline"].as_str().unwrap_or("?"),
                    if b["replaced"].as_bool() == Some(true) { " — updated the existing prefab" } else { "" }
                )));
                for w in b["warnings"].as_array().into_iter().flatten() {
                    detail = detail.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {}", w.as_str().unwrap_or(""))));
                }
            }
            if let Some(ed) = editor {
                detail = detail
                    .child(section(SharedString::from(format!("SPEC ({})", vfx::spec_rel(&spec.name)))))
                    .child(div().min_h(px(200.)).child(ed))
                    .child(button("vfx-apply", "Apply TOML", OK).on_click(cx.listener(|this, _, _, cx| {
                        this.apply_vfx_toml(cx);
                        cx.notify();
                    })));
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(self.vfx_ui.preview.as_ref().filter(|capture| show_effects && self.output_root().as_ref() == Some(&capture.root)), |pane, capture| {
                pane.child(self.vfx_capture_panel(capture, cx))
            })
            .when(show_presets, |pane| pane.child(sections.panel("Effect presets")
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Preview a particle preset, then create an effect to edit its settings and build a Unity prefab.",
            ))
                .child(
                div().flex().gap_2().child(section("START FROM A PRESET")).child(button("vfx-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.refresh_vfx(true);
                    cx.notify();
                }))).when_some(busy, |d, b| d.child(div().text_xs().text_color(rgb(WARN)).child(b))),
            )
                .children(self.vfx_preset_panel(None, cx))
                .child(gallery)))
            .when(show_effects, |pane| pane.child(crate::app::desk::pair(wide,
                sections.panel("Effects")
                .child(section(SharedString::from(format!("EFFECTS ({n})"))))
                .when(n == 0, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No effects saved yet.")))
                .child(list)
                .when(self.vfx_ui.dirty && n > 1, |d| d.child(div().text_xs().text_color(rgb(WARN))
                    .child("Save or revert your changes before opening another effect."))),
                sections.panel("Effect inspector")
                .child(detail))))
    }
}

fn trim(v: f64) -> String {
    if v.fract() == 0.0 {
        format!("{}", v as i64)
    } else {
        format!("{v:.2}")
    }
}
