//! Native asset previews for the Tier-2 review queue: interactive mesh
//! turntable / wireframe / skeleton / per-clip scrubber (studio-mesh, wgpu with
//! CPU fallback), audio waveform + loop playback + loudness (studio-media,
//! rodio on Windows), sprite inspector and the UXML multi-aspect matrix.

use crate::widgets::{button, chip, section, theme::*};
use gpui::{
    canvas, div, fill, img, point, prelude::*, px, rgb, Bounds, Context, MouseButton, MouseDownEvent, MouseMoveEvent,
    Pixels, RenderImage, ScrollEvent, Window,
};
use serde_json::Value;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Instant;
use studio_core::blueprint::AssetKind;
use studio_mesh::render::{Previewer, RenderParams};
use studio_mesh::scene::Scene;

pub struct MeshState {
    scene: Arc<Scene>,
    previewer: Previewer,
    params: RenderParams,
    image: Option<Arc<RenderImage>>,
    stale: Vec<Arc<RenderImage>>,
    dirty: bool,
    playing: bool,
    last_tick: Option<Instant>,
    drag_from: Option<gpui::Point<Pixels>>,
    render_ms: f32,
    rest_size_m: Option<[f32;3]>,
}

/// The Project dock and Review can share a decoded, immutable model. GPU
/// resources and playback clocks remain private to each viewport.
pub(crate) struct ModelView {
    scene: Arc<Scene>,
    rest_size_m: Option<[f32; 3]>,
    params: RenderParams,
}

pub struct AudioState {
    stats: Value,
    waveform: Vec<(f32, f32)>,
    duration: f32,
    looped: bool,
    player: Option<studio_media::player::AudioPlayer>,
    player_err: Option<String>,
}

impl AudioState {
    // Open the current output on demand. A disconnected device at preview
    // load time must not leave a perfectly good waveform with a dead Play button.
    fn toggle(&mut self, path: &std::path::Path, connect: impl FnOnce() -> anyhow::Result<studio_media::player::AudioPlayer>) {
        if let Some(player) = self.player.as_ref() {
            if player.is_paused() || player.is_playing() {
                player.set_paused(!player.is_paused());
                return;
            }
        }
        // A fresh play also picks up changes to the OS default after Stop.
        self.player = None;
        let result = connect().and_then(|mut player| {
            player.play(path, self.looped)?;
            Ok(player)
        });
        match result {
            Ok(player) => {
                self.player = Some(player);
                self.player_err = None;
            }
            Err(e) => {
                #[cfg(debug_assertions)]
                if std::env::var_os("MAGS_EDITOR_LAB").is_some() {
                    eprintln!("MAGS_AUDIO unavailable · {}", e.root_cause());
                }
                self.player_err = Some(format!("{e:#}"));
            }
        }
    }
}

#[cfg(test)]
mod audio_recovery_tests {
    use super::*;
    #[test]
    fn output_failure_keeps_the_waveform_and_retries_only_on_explicit_input() {
        let mut audio = AudioState {
            stats: Value::Null, waveform: vec![(-0.2, 0.1)], duration: 1.0, looped: true,
            player: None, player_err: None,
        };
        let mut tries = 0;
        for expected in 1..=2 {
            audio.toggle(std::path::Path::new("unopened.wav"), || {
                tries += 1;
                anyhow::bail!("output unavailable {tries}");
            });
            assert_eq!(tries, expected);
            assert_eq!(audio.player_err, Some(format!("output unavailable {expected}")));
            assert!(audio.player.is_none() && audio.looped);
            assert_eq!(audio.waveform, [(-0.2, 0.1)]);
        }
    }
}

pub enum Content {
    Empty,
    Loading,
    Error(String),
    Mesh(Box<MeshState>),
    Audio(Box<AudioState>),
    Image { path: PathBuf, report: Value },
    Ui { pngs: Vec<PathBuf>, report: Value },
}

pub struct AssetPreview {
    pub path: Option<PathBuf>,
    pub kind: Option<AssetKind>,
    pub previews: Vec<PathBuf>,
    pub report: Value,
    content: Content,
    generation: u64,
    review_view: Option<RenderParams>,
    compact: bool,
    review_panel: bool,
}

fn to_render_image(img: image::RgbaImage) -> Arc<RenderImage> {
    let mut img = img;
    for p in img.pixels_mut() {
        p.0.swap(0, 2); // gpui expects BGRA
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(img)]))
}

impl AssetPreview {
    pub fn new() -> Self {
        Self { path: None, kind: None, previews: vec![], report: Value::Null, content: Content::Empty, generation: 0, review_view: None, compact: false, review_panel: false }
    }

    fn model_content(&self, scene: Arc<Scene>, rest_size_m: Option<[f32; 3]>) -> Content {
        let mut params = if self.compact {
            let (width, height) = Self::variant_size(false);
            RenderParams { width, height, show_grid: false, ..Default::default() }
        } else {
            RenderParams { width: 512, height: 400, ..Default::default() }
        };
        if let Some(view) = &self.review_view {
            if self.compact {
                params.width = view.width;
                params.height = view.height;
            }
            params.yaw_deg = view.yaw_deg;
            params.pitch_deg = view.pitch_deg;
            params.zoom = view.zoom;
            params.wireframe = view.wireframe;
            params.show_skeleton = view.show_skeleton;
            params.show_grid = view.show_grid;
            params.hide_maps = view.hide_maps;
        }
        if !scene.clips.is_empty() {
            params.clip = Some(0);
        }
        Content::Mesh(Box::new(MeshState {
            scene,
            previewer: Previewer::new(true),
            params,
            image: None,
            stale: vec![],
            dirty: true,
            playing: false,
            last_tick: None,
            drag_from: None,
            render_ms: 0.0,
            rest_size_m,
        }))
    }

    pub(crate) fn model_view(&self) -> Option<ModelView> {
        let Content::Mesh(m) = &self.content else { return None };
        Some(ModelView {
            scene: m.scene.clone(),
            rest_size_m: m.rest_size_m,
            params: m.params.clone(),
        })
    }

    pub(crate) fn open_model(&mut self, path: PathBuf, view: ModelView, cx: &mut Context<Self>) {
        self.clear(cx);
        self.path = Some(path);
        self.kind = Some(AssetKind::Model);
        self.content = self.model_content(view.scene.clone(), view.rest_size_m);
        self.restore_orbit(&view, cx);
    }

    pub(crate) fn restore_orbit(&mut self, view: &ModelView, cx: &mut Context<Self>) {
        let Content::Mesh(m) = &mut self.content else { return };
        if !Arc::ptr_eq(&m.scene, &view.scene) {
            return;
        }
        m.params.yaw_deg = view.params.yaw_deg;
        m.params.pitch_deg = view.params.pitch_deg;
        m.params.zoom = view.params.zoom;
        m.dirty = true;
        m.drag_from = None;
        cx.notify();
    }

    pub(crate) fn in_review() -> Self {
        Self { review_panel: true, ..Self::new() }
    }

    pub(crate) fn wireframe(&self) -> bool {
        matches!(&self.content, Content::Mesh(m) if m.params.wireframe)
    }

    pub(crate) fn variant_ready(&self, path: &std::path::Path) -> bool {
        self.path.as_deref() == Some(path) && match &self.content {
            Content::Mesh(m) => m.image.is_some(),
            Content::Audio(a) => !a.waveform.is_empty() && a.duration > 0.0,
            _ => false,
        }
    }

    pub(crate) fn variant_maps(&self) -> bool {
        matches!(&self.content, Content::Mesh(m) if m.scene.preview_maps().0 != 0 && !m.params.hide_maps && !m.params.wireframe)
    }

    pub(crate) fn toggle_variant_maps(&mut self, cx: &mut Context<Self>) {
        if let Content::Mesh(m) = &mut self.content {
            if m.scene.preview_maps().0 == 0 || m.params.wireframe { return; }
            m.params.hide_maps = !m.params.hide_maps;
            m.dirty = true;
            cx.notify();
        }
    }

    pub(crate) fn variant_grid(&self) -> bool {
        matches!(&self.content, Content::Mesh(m) if m.params.show_grid)
    }

    pub(crate) fn toggle_variant_grid(&mut self, cx: &mut Context<Self>) {
        if let Content::Mesh(m) = &mut self.content {
            m.params.show_grid = !m.params.show_grid;
            m.dirty = true;
            cx.notify();
        }
    }

    pub(crate) fn toggle_variant_wire(&mut self, cx: &mut Context<Self>) {
        if let Content::Mesh(m) = &mut self.content {
            m.params.wireframe = !m.params.wireframe;
            m.dirty = true;
            cx.notify();
        }
    }

    /// Increase the render target as well as the dock area. Keep the aspect
    /// ratio, camera and display options fixed across every compared take.
    pub(crate) fn enlarge_variant(&mut self, enlarged: bool, cx: &mut Context<Self>) {
        if !self.compact { return; }
        if let Content::Mesh(m) = &mut self.content {
            (m.params.width, m.params.height) = Self::variant_size(enlarged);
            m.dirty = true;
            cx.notify();
        }
    }

    fn variant_size(enlarged: bool) -> (u32, u32) {
        if enlarged { (672, 436) } else { (336, 218) }
    }

    #[cfg(debug_assertions)]
    pub(crate) fn variant_pixels(&self) -> Option<(u32, u32)> {
        match &self.content {
            Content::Mesh(m) if m.image.is_some() && !m.dirty => Some((m.params.width, m.params.height)),
            _ => None,
        }
    }

    pub(crate) fn compact() -> Self {
        Self { compact: true, ..Self::new() }
    }

    pub(crate) fn suspend(&mut self, cx: &mut Context<Self>) {
        if let Content::Mesh(m) = &mut self.content {
            m.playing = false;
            m.last_tick = None;
            m.drag_from = None;
        }
        if let Content::Audio(a) = &mut self.content {
            if let Some(player) = a.player.as_mut().filter(|p| p.is_playing()) {
                player.set_paused(true);
                cx.notify();
            }
        }
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.generation = self.generation.wrapping_add(1);
        self.review_view = None;
        self.stop_audio();
        if let Content::Mesh(mesh)=&mut self.content {
            if let Some(image)=mesh.image.take(){cx.drop_image(image,None);}
            for old in mesh.stale.drain(..){cx.drop_image(old,None);}
        }
        self.path = None;
        self.content = Content::Empty;
        cx.notify();
    }

    fn stop_audio(&mut self) {
        if let Content::Audio(a) = &mut self.content {
            if let Some(p) = &mut a.player {
                p.stop();
            }
        }
    }

    /// Carry only camera and display settings between compared versions.
    /// Animation tracks, time, playback and decoder state belong to one file.
    pub(crate) fn switch_version(&mut self, path: PathBuf, kind: AssetKind, cx: &mut Context<Self>) {
        let view = match &self.content {
            Content::Mesh(m) => Some(m.params.clone()),
            _ => self.review_view.clone(),
        };
        self.load(path, kind, vec![], Value::Null, cx);
        self.review_view = view;
    }

    #[cfg(debug_assertions)]
    pub(crate) fn review_size(&self) -> Option<[f32;3]> {
        if let Content::Mesh(m) = &self.content { m.rest_size_m } else { None }
    }

    #[cfg(debug_assertions)]
    pub(crate) fn review_sample(&self) -> (&'static str, f32, f32) {
        match &self.content {
            Content::Mesh(m) if m.image.is_some() => ("mesh", m.params.yaw_deg, m.params.zoom),
            Content::Audio(a) => ("audio", a.duration, a.player.as_ref().map_or(0., |p| {
                if p.is_paused() { 2. } else if p.is_playing() { 1. } else { 0. }
            })),
            Content::Error(_) => ("error", 0., 0.),
            _ => ("waiting", 0., 0.),
        }
    }

    #[cfg(debug_assertions)]
    pub(crate) fn review_playhead(&self) -> f64 {
        match &self.content {
            Content::Audio(a) => a.player.as_ref().map_or(0., |p| p.position_s()),
            _ => 0.,
        }
    }

    /// The toolbar and focused Review shortcut share one transport.
    pub(crate) fn toggle_playback(&mut self, cx: &mut Context<Self>) {
        match &mut self.content {
            Content::Mesh(m) if m.params.clip.is_some() => {
                m.playing = !m.playing;
                m.last_tick = None;
            }
            Content::Audio(a) => {
                let Some(path) = self.path.as_deref() else { return };
                a.toggle(path, studio_media::player::AudioPlayer::new);
            }
            _ => return,
        }
        cx.notify();
    }

    pub fn load(&mut self, path: PathBuf, kind: AssetKind, previews: Vec<PathBuf>, report: Value, cx: &mut Context<Self>) {
        if self.path.as_ref() == Some(&path) {
            return;
        }
        self.clear(cx);
        let generation = self.generation;
        self.path = Some(path.clone());
        self.kind = Some(kind);
        self.previews = previews.clone();
        self.report = report.clone();
        match kind {
            AssetKind::Model | AssetKind::Animation => {
                self.content = Content::Loading;
                cx.spawn(async move |this, cx| {
                    let p = path.clone();
                    let loaded = cx.background_executor().spawn(async move {
                        let scene = studio_mesh::scene::load_scene(&p)?;
                        // GLB uses metres. Do not infer Unity import settings or
                        // report the renderer's fallback box as real geometry.
                        let size = if p.extension().is_some_and(|v|v.eq_ignore_ascii_case("glb")) {
                            studio_mesh::anim::pose_bounds(&scene, &studio_mesh::anim::rest_pose(&scene))
                                .map(|(lo,hi)| (hi-lo).to_array())
                                .filter(|v| v.iter().all(|n| n.is_finite() && *n >= 0.0))
                        } else { None };
                        anyhow::Ok((scene, size))
                    }).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.generation != generation || this.path.as_ref() != Some(&path) {
                            return;
                        }
                        this.content = match loaded {
                            Ok((scene, rest_size_m)) => {
                                this.model_content(Arc::new(scene), rest_size_m)
                            }
                            Err(e) => Content::Error(format!("{e:#}")),
                        };
                        cx.notify();
                    });
                })
                .detach();
            }
            AssetKind::Audio => {
                self.content = Content::Loading;
                cx.spawn(async move |this, cx| {
                    let p = path.clone();
                    let data = cx
                        .background_executor()
                        .spawn(async move {
                            let stats = studio_media::audio::analyze(&p)?;
                            let wf = studio_media::audio::waveform(&p, 480)?;
                            anyhow::Ok((serde_json::to_value(&stats)?, stats.duration_s as f32, wf))
                        })
                        .await;
                    let _ = this.update(cx, |this, cx| {
                        if this.generation != generation || this.path.as_ref() != Some(&path) {
                            return;
                        }
                        this.content = match data {
                            Ok((stats, duration, waveform)) => {
                                let player_err = (!cfg!(any(windows, target_os = "macos")))
                                    .then(|| "Audio output is unavailable on this platform".to_owned());
                                Content::Audio(Box::new(AudioState { stats, waveform, duration, looped: false, player: None, player_err }))
                            }
                            Err(e) => Content::Error(format!("{e:#}")),
                        };
                        cx.notify();
                    });
                })
                .detach();
            }
            AssetKind::Sprite => self.content = Content::Image { path, report },
            AssetKind::Vfx => {
                // the review filmstrip (or the texture itself) rendered by the gate
                let shown = previews.first().cloned().unwrap_or(path);
                self.content = Content::Image { path: shown, report };
            }
            AssetKind::Ui => {
                let pngs = previews.into_iter().filter(|p| p.extension().and_then(|e| e.to_str()) == Some("png")).collect();
                self.content = Content::Ui { pngs, report };
            }
        }
        cx.notify();
    }

    fn toggle(cx: &mut Context<Self>, id: &'static str, label: &'static str, on: bool, f: fn(&mut RenderParams)) -> gpui::Stateful<gpui::Div> {
        button(id, format!("{}{label}", if on { "● " } else { "○ " }), if on { ACCENT } else { MUTED }).on_click(cx.listener(
            move |this, _, _, cx| {
                if let Content::Mesh(m) = &mut this.content {
                    f(&mut m.params);
                    m.dirty = true;
                    cx.notify();
                }
            },
        ))
    }

    fn mesh_controls(m: &MeshState, cx: &mut Context<Self>) -> impl IntoElement {
        let p = m.params.clone();
        let clips: Vec<(usize, String, f32)> = m.scene.clips.iter().enumerate().map(|(i, c)| (i, c.name.clone(), c.duration_s)).collect();
        let dur = p.clip.and_then(|c| m.scene.clips.get(c)).map(|c| c.duration_s).unwrap_or(0.0);
        let mut toggles = vec![
            Self::toggle(cx, "wire", "Wireframe", p.wireframe, |p| p.wireframe = !p.wireframe),
            Self::toggle(cx, "grid", "1 m grid", p.show_grid, |p| p.show_grid = !p.show_grid),
        ];
        if m.scene.preview_maps().0 != 0 && !p.wireframe {
            toggles.push(Self::toggle(cx, "base-maps", "Textures", !p.hide_maps, |p| p.hide_maps = !p.hide_maps));
        }
        if m.scene.nodes.iter().any(|n| n.is_joint) {
            toggles.push(Self::toggle(cx, "skel", "Skeleton", p.show_skeleton, |p| {
                p.show_skeleton = !p.show_skeleton
            }));
        }
        if p.clip.and_then(|i| m.scene.root_motion_node(i)).is_some() {
            toggles.push(Self::toggle(cx, "rootm", "Root motion", p.root_motion, |p| {
                p.root_motion = !p.root_motion
            }));
        }
        toggles.push(button("front", "Front", MUTED).on_click(cx.listener(|this, _, _, cx| {
            if let Content::Mesh(m) = &mut this.content {
                m.params.yaw_deg = 0.0;
                m.params.pitch_deg = 10.0;
                m.params.zoom=1.0;
                m.dirty = true;
                cx.notify();
            }
        })));
        let mut clip_buttons = vec![];
        for (i, name, len) in clips.iter().cloned() {
            let selected = p.clip == Some(i);
            clip_buttons.push(button(("clip", i as u64), format!("{name} {len:.2}s"), if selected { WARN } else { MUTED }).on_click(cx.listener(
                move |this, _, _, cx| {
                    if let Content::Mesh(m) = &mut this.content {
                        m.params.clip = Some(i);
                        m.params.time_s = 0.0;
                        m.dirty = true;
                        cx.notify();
                    }
                },
            )));
        }
        let mut transport = vec![button("play", if m.playing { "❚❚ Pause" } else { "▶ Play" }, OK).on_click(cx.listener(|this, _, _, cx| {
            this.toggle_playback(cx);
        }))];
        for (i, f) in [0.0f32, 0.25, 0.5, 0.75, 1.0].into_iter().enumerate() {
            transport.push(button(("key", i as u64), format!("{:.0}%", f * 100.0), MUTED).on_click(cx.listener(move |this, _, _, cx| {
                if let Content::Mesh(m) = &mut this.content {
                    m.params.time_s = dur * f;
                    m.playing = false;
                    m.dirty = true;
                    cx.notify();
                }
            })));
        }
        let scrub = Self::scrubber(p.time_s, dur, cx);
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().flex_wrap().gap_1().children(toggles))
            .when(!clips.is_empty(), |d| {
                d.child(div().flex().flex_wrap().gap_1().children(clip_buttons))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_wrap()
                            .gap_1()
                            .children(transport)
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("t = {:.3}s / {dur:.2}s", p.time_s))),
                    )
                    .child(scrub)
            })
            .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                "Triangles {}   ·   Meshes {}   ·   Materials {}",
                m.scene.triangle_count(), m.scene.meshes.len(), m.scene.materials.len()
            )))
            .when(!m.scene.textures.is_empty(), |d| {
                let largest = m.scene.textures.iter()
                    .max_by_key(|t| u64::from(t.width) * u64::from(t.height))
                    .filter(|t| t.width > 0 && t.height > 0)
                    .map(|t| format!("   ·   Largest known {} × {}", t.width, t.height))
                    .unwrap_or_default();
                d.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "Source textures {}{largest}   ·   {}", m.scene.textures.len(), if p.wireframe {"Wireframe"} else if p.hide_maps {"Textures hidden"} else {m.scene.preview_materials()}
                )))
            })
            .when_some(m.rest_size_m, |d,[x,y,z]| d.child(
                div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "Source size  ·  X {x:.3} m    Y {y:.3} m    Z {z:.3} m  ·  Rest pose"
                ))
            ))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{} · {:.1} ms per render",
                m.previewer.backend_name(),
                m.render_ms
            )))
    }

    /// Click/drag-to-seek timeline drawn on a canvas.
    fn scrubber(t: f32, dur: f32, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _cx| {
                window.paint_quad(fill(bounds, rgb(PANEL2)));
                if dur > 0.0 {
                    let x = bounds.origin.x + bounds.size.width * (t / dur).clamp(0.0, 1.0);
                    window.paint_quad(fill(Bounds::new(point(x - px(1.), bounds.origin.y), gpui::size(px(2.), bounds.size.height)), rgb(WARN)));
                }
                let seek = move |pos: gpui::Point<Pixels>, cx: &mut gpui::App| {
                    if !bounds.contains(&pos) || dur <= 0.0 {
                        return;
                    }
                    let f = ((pos.x - bounds.origin.x) / bounds.size.width).clamp(0.0, 1.0);
                    let _ = entity.update(cx, |this: &mut AssetPreview, cx| {
                        if let Content::Mesh(m) = &mut this.content {
                            m.params.time_s = f * dur;
                            m.playing = false;
                            m.dirty = true;
                            cx.notify();
                        }
                    });
                };
                let seek2 = seek.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, _w, cx| {
                    if phase.bubble() && ev.button == MouseButton::Left {
                        seek(ev.position, cx);
                    }
                });
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _w, cx| {
                    if phase.bubble() && ev.pressed_button == Some(MouseButton::Left) {
                        seek2(ev.position, cx);
                    }
                });
            },
        )
        .w_full()
        .h(px(14.))
    }

    fn waveform(a: &AudioState, progress: f32, compact: bool) -> impl IntoElement {
        let wf = a.waveform.clone();
        canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                window.paint_quad(fill(bounds, rgb(BG)));
                let n = wf.len().max(1) as f32;
                let mid = bounds.origin.y + bounds.size.height / 2.0;
                let half = bounds.size.height / 2.0;
                let w = bounds.size.width / n;
                for (i, (lo, hi)) in wf.iter().enumerate() {
                    let x = bounds.origin.x + w * i as f32;
                    let top = mid - half * hi.clamp(0.0, 1.0);
                    let bottom = mid - half * lo.clamp(-1.0, 0.0);
                    let played = (i as f32 / n) < progress;
                    window.paint_quad(fill(
                        Bounds::new(point(x, top), gpui::size((w - px(0.5)).max(px(1.)), (bottom - top).max(px(1.)))),
                        rgb(if played { WARN } else { OK }),
                    ));
                }
            },
        )
        .w_full()
        .when(compact, |d| d.flex_1().min_h(px(18.)))
        .when(!compact, |d| d.h(px(120.)))
    }
}

impl Render for AssetPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = self.compact;
        let header = self.path.as_ref().filter(|_| !compact && !(self.review_panel && self.kind == Some(AssetKind::Model))).map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
        let body = match &mut self.content {
            Content::Empty => div().text_xs().text_color(rgb(MUTED)).child("Select an item in the review queue."),
            Content::Loading => div().text_xs().text_color(rgb(MUTED)).child("Loading…"),
            Content::Error(e) => div().text_xs().text_color(rgb(ERR)).child(e.clone()),
            Content::Mesh(m) => {
                if m.playing {
                    let now = Instant::now();
                    if let Some(prev) = m.last_tick {
                        let dur = m.params.clip.and_then(|c| m.scene.clips.get(c)).map(|c| c.duration_s).unwrap_or(0.0);
                        if dur > 0.0 {
                            m.params.time_s = (m.params.time_s + (now - prev).as_secs_f32()) % dur;
                            m.dirty = true;
                        }
                    }
                    m.last_tick = Some(now);
                    window.request_animation_frame();
                }
                if m.dirty {
                    let t0 = Instant::now();
                    match m.previewer.render(&m.scene, &m.params) {
                        Ok(img) => {
                            if let Some(old) = m.image.replace(to_render_image(img)) {
                                m.stale.push(old);
                            } else if compact {
                                // The parent can now offer actions for the first visible frame.
                                cx.notify();
                            }
                        }
                        Err(e) => tracing::warn!("preview render failed: {e:#}"),
                    }
                    m.render_ms = t0.elapsed().as_secs_f32() * 1000.0;
                    m.dirty = false;
                }
                for old in m.stale.drain(..) {
                    let _ = window.drop_image(old);
                }
                let image = m.image.clone();
                let controls = (!compact).then(|| Self::mesh_controls(m, cx));
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(
                        div()
                            .id("viewport")
                            .when(compact, |d| d.relative().flex_1().min_h_0().w_full())
                            .when(!compact, |d| d.relative().w_full().max_w(px(512.)).aspect_ratio(512. / 400.).flex_none())
                            .rounded_md()
                            .overflow_hidden()
                            .bg(rgb(BG))
                            .cursor_grab()
                            .when_some(image, |d, im| d.child(img(im).absolute().inset_0().size_full().object_fit(gpui::ObjectFit::Contain)))
                            .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, _, _| {
                                if let Content::Mesh(m) = &mut this.content {
                                    m.drag_from = Some(ev.position);
                                }
                            }))
                            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| {
                                if let Content::Mesh(m) = &mut this.content {
                                    m.drag_from = None;
                                }
                            }))
                            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, _| {
                                if let Content::Mesh(m) = &mut this.content {
                                    m.drag_from = None;
                                }
                            }))
                            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _, cx| {
                                if let Content::Mesh(m) = &mut this.content {
                                    if let (Some(from), Some(MouseButton::Left)) = (m.drag_from, ev.pressed_button) {
                                        let d = ev.position - from;
                                        m.params.yaw_deg += f32::from(d.x) * 0.5;
                                        m.params.pitch_deg = (m.params.pitch_deg + f32::from(d.y) * 0.3).clamp(-80.0, 80.0);
                                        m.drag_from = Some(ev.position);
                                        m.dirty = true;
                                        cx.notify();
                                    }
                                }
                            }))
                            .on_scroll(cx.listener(|this, ev: &ScrollEvent, _, cx| {
                                if let Content::Mesh(m) = &mut this.content {
                                    let dy = f32::from(ev.delta.pixel_delta(px(20.)).y);
                                    m.params.zoom = (m.params.zoom * (1.0 + dy * 0.002)).clamp(0.2, 8.0);
                                    m.dirty = true;
                                    cx.notify();
                                }
                            })),
                    )
                    .when(compact, |d| d.size_full().min_h_0())
                    .when_some(controls, |d, controls| d.child(controls))
            }
            Content::Audio(a) => {
                let playing = a.player.as_ref().is_some_and(|p| p.is_playing());
                let paused = a.player.as_ref().is_some_and(|p| p.is_paused());
                if playing { window.request_animation_frame(); }
                let progress = if (playing || paused) && a.duration > 0. {
                    let seconds = a.player.as_ref().map_or(0., |p| p.position_s()) as f32;
                    let fraction = seconds / a.duration;
                    if a.looped { fraction.fract() } else { fraction.min(1.) }
                } else { 0. };
                if compact {
                    div().flex().flex_col().size_full().min_h_0().gap_1()
                        .child(Self::waveform(a, progress, true))
                        .child(div().flex().items_center().justify_between().gap_1().flex_none()
                            .child(button("project-listen", if playing { "Ⅱ  Pause" } else if paused { "▶ Resume" } else if a.player_err.is_some() { "Retry audio" } else { "▶ Play" }, ACCENT)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_playback(cx))))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{:.1} / {:.1} s", progress*a.duration, a.duration))))
                        .when_some(a.player_err.clone(), |d, error| d.child(
                            div().id("audio-unavailable").text_xs().text_color(rgb(WARN))
                                .tooltip(crate::app::tooltip(error))
                                .child("Playback unavailable · check file and output")))
                } else {
                    let lufs = a.stats.get("integratedLufs").and_then(Value::as_f64);
                    let tp = a.stats.get("truePeakDbtp").and_then(Value::as_f64);
                    let seam = a.stats.get("loopSeamDb").and_then(Value::as_f64);
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(Self::waveform(a, progress, false))
                        .child(div().flex().justify_between().text_xs().text_color(rgb(MUTED))
                            .child(format!("{:.2} s",progress*a.duration)).child(format!("{:.2} s",a.duration)))
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .child(button("aplay", if playing { "❚❚ Pause" } else if paused { "▶ Resume" } else if a.player_err.is_some() { "Retry audio" } else { "▶ Play" }, OK)
                                    .on_click(cx.listener(|this, _, _, cx| this.toggle_playback(cx))))
                                .child(button("astop", "■ Stop", MUTED).on_click(cx.listener(|this, _, _, cx| {
                                    if let Content::Audio(a) = &mut this.content {
                                        if let Some(pl) = &mut a.player {
                                            pl.stop();
                                        }
                                        cx.notify();
                                    }
                                })))
                                .child(button("aloop", if a.looped { "● Loop test" } else { "○ Loop test" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
                                    if let Content::Audio(a) = &mut this.content {
                                        a.looped = !a.looped;
                                        cx.notify();
                                    }
                                }))),
                        )
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .child(chip(format!("{} LUFS", lufs.map(|v| format!("{v:.1}")).unwrap_or("—".into())), ACCENT))
                                .child(chip(format!("TP {} dBTP", tp.map(|v| format!("{v:.2}")).unwrap_or("—".into())), if tp.unwrap_or(-9.0) > -1.0 { ERR } else { OK }))
                                .child(chip(format!("{:.2}s", a.duration), MUTED))
                                .child(chip(format!("seam {} dB", seam.map(|v| format!("{v:.1}")).unwrap_or("—".into())), MUTED)),
                        )
                        .when_some(a.player_err.clone(), |d, e| d.child(div().text_xs().text_color(rgb(WARN)).child(e)))
                }
            }
            Content::Image { path, report } => {
                let sprite = report.get("sprite").cloned().unwrap_or(Value::Null);
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().bg(rgb(0x3a3f4b)).rounded_md().p_2().child(img(path.clone()).max_w(px(480.)).max_h(px(360.))))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .child(chip(format!("{}×{}", sprite["width"], sprite["height"]), MUTED))
                            .child(chip(if sprite["powerOfTwo"] == true { "POT" } else { "non-POT" }, if sprite["powerOfTwo"] == true { OK } else { WARN }))
                            .child(chip(format!("alpha {}", sprite["alphaCoverage"]), MUTED))
                            .child(chip(format!("mips {}", sprite["mipLevels"]), MUTED))
                            .when(!sprite["suggestedNineSlice"].is_null(), |d| d.child(chip(format!("9-slice {}", sprite["suggestedNineSlice"]), ACCENT))),
                    )
            }
            Content::Ui { pngs, report } => {
                let pass = report.pointer("/uiMatrix/pass").and_then(Value::as_bool);
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(chip(match pass { Some(true) => "matrix PASS", Some(false) => "matrix FAIL", None => "stylesheet" }, if pass == Some(false) { ERR } else { OK }))
                    .children(pngs.iter().map(|p| {
                        div()
                            .flex()
                            .flex_col()
                            .child(div().text_xs().text_color(rgb(MUTED)).child(p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()))
                            .child(img(p.clone()).max_w(px(480.)))
                    }))
            }
        };
        let previews: Vec<PathBuf> = if matches!(self.kind, Some(AssetKind::Animation)) { self.previews.clone() } else { vec![] };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .when(compact, |d|d.size_full().min_h_0().overflow_hidden())
            .when_some(header, |d, h| d.child(div().text_sm().text_color(rgb(TEXT)).child(h)))
            .child(body)
            .when(!previews.is_empty(), |d| {
                d.child(section("KEYFRAME CONTACT SHEETS"))
                    .children(previews.into_iter().map(|p| img(p).max_w(px(512.))))
            })
    }
}
