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

mod uv_review;
mod clip_grid;
#[cfg(debug_assertions)]
mod clip_probe;
mod levels;
pub(crate) use uv_review::ModelViewChanged;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct ModelGeometry {
    pub meshes: usize,
    pub triangles: usize,
    pub vertices: usize,
    pub material_slots: usize,
    /// Zero means no source textures. Unknown dimensions make the maximum unknown.
    pub largest_texture_side: Option<u32>,
}

pub struct MeshState {
    #[cfg(debug_assertions)]
    probe: clip_probe::Probe,
    levels: Option<studio_mesh::render::NamedLevels>,
    level: Option<usize>,
    uv: uv_review::Panel,
    scene: Arc<Scene>,
    previewer: Previewer,
    params: RenderParams,
    image: Option<Arc<RenderImage>>,
    stale: Vec<Arc<RenderImage>>,
    dirty: bool,
    playing: bool,
    last_tick: Option<Instant>,
    drag_from: Option<gpui::Point<Pixels>>,
    scrubbing: bool,
    render_ms: f32,
    rest_size_m: Option<[f32;3]>,
}

/// The Project dock and Review can share a decoded, immutable model. GPU
/// resources and playback clocks remain private to each viewport.
pub(crate) struct ModelView {
    level: Option<usize>,
    uv: Option<Arc<studio_mesh::topology::UvSource>>,
    scene: Arc<Scene>,
    rest_size_m: Option<[f32; 3]>,
    params: RenderParams,
}

mod audition;
pub use audition::AudioState;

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
    audio_session: Option<audition::Session>,
}

fn to_render_image(img: image::RgbaImage) -> Arc<RenderImage> {
    let mut img = img;
    for p in img.pixels_mut() {
        p.0.swap(0, 2); // gpui expects BGRA
    }
    Arc::new(RenderImage::new(vec![image::Frame::new(img)]))
}

impl AssetPreview {
    pub(crate) fn model_geometry(&self) -> Option<ModelGeometry> {
        let Content::Mesh(mesh) = &self.content else { return None };
        Some(ModelGeometry {
            meshes: mesh.scene.meshes.len(),
            triangles: mesh.scene.triangle_count(),
            vertices: mesh.scene.meshes.iter().map(|mesh| mesh.source_vertex_count).sum(),
            material_slots: mesh.scene.material_slot_names().len(),
            largest_texture_side: mesh.scene.textures.iter().try_fold(0, |largest, texture| {
                (texture.width > 0 && texture.height > 0).then_some(largest.max(texture.width.max(texture.height)))
            }),
        })
    }

    pub fn new() -> Self {
        Self { path: None, kind: None, previews: vec![], report: Value::Null, content: Content::Empty, generation: 0, review_view: None, compact: false, review_panel: false, audio_session: None }
    }

    fn model_content(
        &self,
        scene: Arc<Scene>,
        rest_size_m: Option<[f32; 3]>,
        uv: Option<Arc<studio_mesh::topology::UvSource>>,
    ) -> Content {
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
            #[cfg(debug_assertions)]
            probe: Default::default(),
            levels: studio_mesh::render::NamedLevels::detect(&scene),
            level: None,
            uv: uv_review::Panel::new(uv),
            scene,
            previewer: Previewer::new(true),
            params,
            image: None,
            stale: vec![],
            dirty: true,
            playing: false,
            last_tick: None,
            drag_from: None,
            scrubbing: false,
            render_ms: 0.0,
            rest_size_m,
        }))
    }

    pub(crate) fn model_view(&self) -> Option<ModelView> {
        let Content::Mesh(m) = &self.content else { return None };
        Some(ModelView {
            level: m.level,
            uv: m.uv.source.clone(),
            scene: m.scene.clone(),
            rest_size_m: m.rest_size_m,
            params: m.params.clone(),
        })
    }

    pub(crate) fn open_model(&mut self, path: PathBuf, view: ModelView, cx: &mut Context<Self>) {
        self.clear(cx);
        self.path = Some(path);
        self.kind = Some(AssetKind::Model);
        self.content = self.model_content(view.scene.clone(), view.rest_size_m, view.uv.clone());
        self.restore_orbit(&view, cx);
    }

    pub(crate) fn restore_orbit(&mut self, view: &ModelView, cx: &mut Context<Self>) {
        let Content::Mesh(m) = &mut self.content else { return };
        if !Arc::ptr_eq(&m.scene, &view.scene) {
            return;
        }
        m.level = view.level;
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
            Content::Audio(a) => !a.clip.envelope.is_empty() && a.duration() > 0.0,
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

    // Project hands off the decoded mesh to full Review. The compact Forge
    // viewer already owns a separate set of per-variant diagnostics.
    pub(crate) fn project_preview() -> Self {
        Self { compact: true, review_panel: true, ..Self::new() }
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
        self.audio_session = None;
        if let Content::Mesh(mesh)=&mut self.content {
            mesh.uv.release(cx);
            if let Some(image)=mesh.image.take(){cx.drop_image(image,None);}
            for old in mesh.stale.drain(..){cx.drop_image(old,None);}
        }
        self.path = None;
        self.content = Content::Empty;
        cx.notify();
    }

    fn stop_audio(&mut self) {
        if let Content::Audio(a) = &mut self.content {
            a.stop();
        }
    }

    /// Preserve the review camera or audio cue while changing the previewed version.
    pub(crate) fn switch_version(&mut self, path: PathBuf, kind: AssetKind, linked_maps: bool, cx: &mut Context<Self>) {
        if self.path.as_ref() == Some(&path) {
            return;
        }
        let cue = if kind == AssetKind::Audio {
            if self.switch_audio(&path, cx) {
                return;
            }
            match &self.content {
                Content::Audio(audio) => audio.comparison_cue(),
                Content::Loading => self.audio_session.as_ref().map_or(0., |s| s.initial_cue_s),
                _ => 0.,
            }
        } else {
            0.
        };
        let view = match &self.content {
            Content::Mesh(m) => Some(m.params.clone()),
            _ => self.review_view.clone(),
        };
        self.load_with_reference(path, kind, vec![], Value::Null, None, linked_maps, cx);
        if let Some(session) = &mut self.audio_session {
            session.initial_cue_s = cue;
        }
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
            Content::Audio(a) => ("audio", a.duration(), a.player.as_ref().map_or(0., |p| {
                if p.is_paused() { 2. } else if p.is_playing() { 1. } else { 0. }
            })),
            Content::Error(_) => ("error", 0., 0.),
            _ => ("waiting", 0., 0.),
        }
    }

    #[cfg(debug_assertions)]
    pub(crate) fn review_playhead(&self) -> f64 {
        match &self.content {
            Content::Audio(a) => a.position_s(),
            _ => 0.,
        }
    }

    /// The toolbar and focused Review shortcut share one transport.
    pub(crate) fn toggle_playback(&mut self, cx: &mut Context<Self>) {
        match &mut self.content {
            Content::Mesh(m) if m.params.clip.is_some() && !m.uv.showing_map() => {
                m.playing = !m.playing;
                m.last_tick = None;
            }
            Content::Audio(a) => {
                #[cfg(debug_assertions)]
                if std::env::var("MAGS_CHECK_AUDIO_LEVELS").as_deref() == Ok("1")
                    && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("outputs")
                {
                    a.player_err = Some("The level test does not open a device.".into());
                    cx.notify();
                    return;
                }
                a.toggle(studio_media::player::AudioPlayer::new);
            }
            _ => return,
        }
        cx.notify();
    }

    pub fn load(&mut self, path: PathBuf, kind: AssetKind, previews: Vec<PathBuf>, report: Value, cx: &mut Context<Self>) {
        self.load_with_reference(path, kind, previews, report, None, false, cx);
    }

    pub(crate) fn load_with_reference(&mut self, path: PathBuf, kind: AssetKind, previews: Vec<PathBuf>, report: Value, peer: Option<PathBuf>, linked_maps: bool, cx: &mut Context<Self>) {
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
                let inspect_uv = self.review_panel && path.extension().is_some_and(|v| v.eq_ignore_ascii_case("glb"));
                cx.spawn(async move |this, cx| {
                    let p = path.clone();
                    let loaded = cx.background_executor().spawn(async move {
                        let (scene, uv) = if inspect_uv {
                            let (scene, source) = if linked_maps {
                                studio_mesh::topology::load_reviewed_for_inspection(&p)?
                            } else {
                                studio_mesh::topology::load_for_inspection(&p)?
                            };
                            (scene, Some(Arc::new(source)))
                        } else if linked_maps {
                            (Arc::new(studio_mesh::scene::load_reviewed_scene(&p)?), None)
                        } else {
                            (Arc::new(studio_mesh::scene::load_scene(&p)?), None)
                        };
                        // GLB uses metres. Do not infer Unity import settings or
                        // report the renderer's fallback box as real geometry.
                        let size = if p.extension().is_some_and(|v|v.eq_ignore_ascii_case("glb")) {
                            studio_mesh::anim::pose_bounds(&scene, &studio_mesh::anim::rest_pose(&scene))
                                .map(|(lo,hi)| (hi-lo).to_array())
                                .filter(|v| v.iter().all(|n| n.is_finite() && *n >= 0.0))
                        } else { None };
                        anyhow::Ok((scene, size, uv))
                    }).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.generation != generation || this.path.as_ref() != Some(&path) {
                            return;
                        }
                        this.content = match loaded {
                            Ok((scene, rest_size_m, uv)) => {
                                this.model_content(scene, rest_size_m, uv)
                            }
                            Err(e) => Content::Error(format!("{e:#}")),
                        };
                        if this.review_panel {
                            cx.emit(ModelViewChanged);
                        }
                        cx.notify();
                    });
                })
                .detach();
            }
            AssetKind::Audio => self.prepare_audio(path, peer, cx),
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

    fn mesh_controls(m: &MeshState, generation: u64, cx: &mut Context<Self>) -> impl IntoElement {
        let p = m.params.clone();
        let clips: Vec<(usize, String, f32)> = m.scene.clips.iter().enumerate().map(|(i, c)| (i, c.name.clone(), c.duration_s)).collect();
        let dur = p.clip.and_then(|c| m.scene.clips.get(c)).map(|c| c.duration_s).unwrap_or(0.0);
        let mut toggles = vec![
            Self::toggle(cx, "wire", "Wireframe", p.wireframe, |p| p.wireframe = !p.wireframe),
            Self::toggle(cx, "grid", "1 m grid", p.show_grid, |p| p.show_grid = !p.show_grid),
        ];
        if m.scene.preview_maps().0 != 0 && !p.wireframe {
            let sampling = m.scene.preview_sampling();
            toggles.push(Self::toggle(cx, "base-maps", "Textures", !p.hide_maps, |p| p.hide_maps = !p.hide_maps)
                .tooltip(crate::app::tooltip(format!("{sampling} · Toggle base color maps"))));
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
        let grid = p.clip.and_then(|i| m.scene.clips.get(i))
            .and_then(|clip| clip_grid::Grid::new(clip.duration_s, clip.fps));
        let selected_clip = p.clip;
        let mut clip_buttons = vec![];
        for (i, name, len) in clips.iter().cloned() {
            let selected = p.clip == Some(i);
            clip_buttons.push(button(("clip", i as u64), format!("{name} {len:.2}s"), if selected { WARN } else { MUTED }).on_click(cx.listener(
                move |this, _, _, cx| {
                    if this.generation != generation { return; }
                    if let Content::Mesh(m) = &mut this.content {
                        if m.uv.showing_map() || i >= m.scene.clips.len() { return; }
                        m.last_tick = None;
                        m.playing = false;
                        m.scrubbing = false;
                        m.params.clip = Some(i);
                        m.params.time_s = 0.0;
                        m.dirty = true;
                        cx.notify();
                    }
                },
            )));
        }
        let mut transport = vec![button("play", if m.playing { "❚❚ Pause" } else { "▶ Play" }, OK).on_click(cx.listener(move |this, _, _, cx| {
            if this.generation == generation && matches!(&this.content, Content::Mesh(m) if m.params.clip == selected_clip) {
                this.toggle_playback(cx);
            }
        }))];
        if let Some(grid) = grid {
            for (id, label, forward) in [("clip-previous", "‹ Step", false), ("clip-next", "Step ›", true)] {
                let enabled = grid.step(p.time_s, forward).is_some();
                transport.push(button(id, label, MUTED)
                    .when(!enabled, |d| d.opacity(0.45).cursor_default())
                    .when(enabled, |d| d.on_click(cx.listener(move |this, _, _, cx| {
                        if this.generation != generation {
                            #[cfg(debug_assertions)]
                            if let Content::Mesh(m) = &mut this.content { m.probe.stale_source += 1; }
                            return;
                        }
                        let Content::Mesh(m) = &mut this.content else { return; };
                        if m.params.clip != selected_clip || m.uv.showing_map() {
                            #[cfg(debug_assertions)]
                            { m.probe.stale_clip += 1; }
                            return;
                        }
                        if let Some(t) = grid.step(m.params.time_s, forward) {
                            m.params.time_s = t;
                            m.playing = false;
                            m.last_tick = None;
                            m.dirty = true;
                            cx.notify();
                        }
                    }))));
            }
        }
        for (i, f) in [0.0f32, 0.25, 0.5, 0.75, 1.0].into_iter().enumerate() {
            transport.push(button(("key", i as u64), format!("{:.0}%", f * 100.0), MUTED).on_click(cx.listener(move |this, _, _, cx| {
                if this.generation != generation { return; }
                if let Content::Mesh(m) = &mut this.content {
                    if m.params.clip != selected_clip || m.uv.showing_map() { return; }
                    m.last_tick = None;
                    m.params.time_s = dur * f;
                    m.playing = false;
                    m.dirty = true;
                    cx.notify();
                }
            })));
        }
        #[cfg(debug_assertions)]
        let (clip_buttons, transport) = m.probe.targets(clip_buttons, transport);
        let scrub = Self::scrubber(p.time_s, dur, selected_clip, generation, grid, cx);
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
                            .children(transport),
                    )
                    .child(scrub)
                    .child(div().flex().items_center().flex_wrap().gap_1().text_xs()
                        .child(div().text_color(rgb(TEXT)).child(format!("{:.3}s / {dur:.3}s", p.time_s)))
                        .child(div().flex_1())
                        .when_some(grid, |d, grid| d.child(div().text_color(rgb(MUTED)).child(grid.label(p.time_s)))))
            })
            .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                "Triangles {}  ·  Meshes {}  ·  Materials {}",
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
    fn scrubber(t: f32, dur: f32, clip: Option<usize>, generation: u64, grid: Option<clip_grid::Grid>, cx: &mut Context<Self>) -> impl IntoElement {
        let entity = cx.entity().downgrade();
        canvas(
            |bounds, window, _| window.insert_hitbox(bounds, gpui::HitboxBehavior::Normal),
            move |bounds: Bounds<Pixels>, hit, window, _cx| {
                #[cfg(debug_assertions)]
                if let Some(owner) = entity.upgrade() {
                    owner.read(_cx).scrub_hit(bounds, window);
                }
                window.paint_quad(fill(bounds, rgb(PANEL2)));
                if let Some(grid) = grid {
                    for mark in grid.marks(f32::from(bounds.size.width)) {
                        let x = bounds.origin.x + bounds.size.width * mark;
                        window.paint_quad(fill(Bounds::new(point(x, bounds.origin.y + px(4.)),
                            gpui::size(px(1.), px(6.))), rgb(MUTED)));
                    }
                }
                if dur > 0.0 {
                    let x = bounds.origin.x + bounds.size.width * (t / dur).clamp(0.0, 1.0);
                    window.paint_quad(fill(Bounds::new(point(x - px(1.), bounds.origin.y), gpui::size(px(2.), bounds.size.height)), rgb(WARN)));
                }
                let seek = move |pos: Option<gpui::Point<Pixels>>, start: bool, cx: &mut gpui::App| {
                    let _ = entity.update(cx, |this: &mut AssetPreview, cx| {
                        if this.generation != generation { return; }
                        let Content::Mesh(m) = &mut this.content else { return };
                        if start || pos.is_none() { m.scrubbing = false; }
                        let Some(pos) = pos else { return };
                        if (!start && !m.scrubbing) || m.params.clip != clip || m.uv.showing_map()
                            || m.drag_from.is_some() || !dur.is_finite() || dur <= 0.0 || bounds.size.width <= px(0.) { return; }
                        m.scrubbing = true;
                        let f = ((pos.x - bounds.origin.x) / bounds.size.width).clamp(0.0, 1.0);
                        m.last_tick = None;
                        m.params.time_s = f * dur;
                        m.playing = false;
                        m.dirty = true;
                        cx.notify();
                    });
                };
                let drag = seek.clone();
                let release = seek.clone();
                window.on_mouse_event(move |ev: &MouseDownEvent, phase, w, cx| {
                    if phase.bubble() && ev.button == MouseButton::Left {
                        let inside = w.is_window_active() && hit.is_hovered(w) && bounds.contains(&ev.position);
                        seek(inside.then_some(ev.position), true, cx);
                    }
                });
                window.on_mouse_event(move |ev: &MouseMoveEvent, phase, w, cx| {
                    if phase.bubble() {
                        let held = w.is_window_active() && ev.pressed_button == Some(MouseButton::Left);
                        drag(held.then_some(ev.position), false, cx);
                    }
                });
                window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, _, cx| {
                    if phase.capture() && ev.button == MouseButton::Left { release(None, false, cx); }
                });
            },
        )
        .w_full()
        .h(px(14.))
    }

    fn waveform(a: &AudioState, progress: f32, compact: bool, generation: u64,
        cx: &mut Context<Self>) -> impl IntoElement {
        let seam = a.seam_view();
        let wf = seam.map_or(&a.clip.envelope, |s| &s.envelope).clone();
        let boundary = seam.is_some();
        #[cfg(debug_assertions)]
        let measure = (std::env::var("MAGS_CHECK_AUDIO_SEAM").as_deref() == Ok("1")
            || std::env::var("MAGS_CHECK_AUDIO_CUE").as_deref() == Ok("1"))
            .then(|| a.wave_measure());
        let hit = std::rc::Rc::new(std::cell::Cell::new(None));
        let measure_hit = hit.clone();
        let visual = canvas(
            |_, _, _| {},
            move |bounds: Bounds<Pixels>, _, window, _| {
                measure_hit.set(Some(bounds));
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
                if boundary {
                    let x = bounds.center().x;
                    let bar = |left, width, color| fill(
                        Bounds::new(point(x - px(left), bounds.origin.y), gpui::size(px(width), bounds.size.height)),
                        rgb(color),
                    );
                    window.paint_quad(bar(1.5, 3., BG));
                    window.paint_quad(bar(0.5, 1., WARN));
                } else if progress > 0. {
                    let x = bounds.origin.x + (bounds.size.width * progress - px(1.)).max(px(0.));
                    window.paint_quad(fill(
                        Bounds::new(point(x, bounds.origin.y), gpui::size(px(1.), bounds.size.height)),
                        rgb(0xaacaff),
                    ));
                }
                #[cfg(debug_assertions)]
                if let Some(measure) = &measure { measure(bounds, window); }
            },
        ).size_full();
        div().id("audio-waveform").w_full()
            .when(compact, |d| d.flex_1().min_h(px(18.)))
            .when(!compact, |d| d.h(px(120.)))
            .child(visual)
            .when(!boundary, |d| d.cursor_pointer()
                .tooltip(crate::app::tooltip("Click the waveform to set where playback starts"))
                .on_click(cx.listener(move |view, event, w, cx| {
                    if view.generation != generation || !w.is_window_active() {
                        return;
                    }
                    let (gpui::ClickEvent::Mouse(click), Some(bounds)) = (event, hit.get()) else {
                        return;
                    };
                    if bounds.size.width <= px(0.) || !bounds.contains(&click.up.position) {
                        return;
                    }
                    if let Content::Audio(audio) = &mut view.content {
                        let ratio = (click.up.position.x - bounds.origin.x) / bounds.size.width;
                        if audio.seek(f64::from(ratio) * audio.clip.stats.duration_s) {
                            cx.notify();
                        }
                    }
                })))
    }
}

impl Render for AssetPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let compact = self.compact;
        let generation = self.generation;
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
                    match m.previewer.render_level(&m.scene, &m.params, m.level) {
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
                let tabs = if compact { None } else { m.uv.tabs(generation, cx) };
                let mut body = div().flex().flex_col().gap_1().min_w_0()
                    .children(tabs)
                    .when(compact, |d| d.size_full().min_h_0());
                if m.uv.showing_map() {
                    body = body.child(m.uv.panel(generation, cx));
                } else {
                    let viewport = div()
                        .id("viewport")
                        .when(compact, |d| d.relative().flex_1().min_h_0().w_full())
                        .when(!compact, |d| {
                            let height = if m.scene.clips.is_empty() { 400. } else { 284. };
                            d.relative().w_full().max_w(px(512.)).aspect_ratio(512. / height).flex_none()
                        })
                        .rounded_md()
                        .overflow_hidden()
                        .bg(rgb(BG))
                        .cursor_grab()
                        .when_some(m.image.clone(), |d, im| d.child(img(im).absolute().inset_0().size_full().object_fit(gpui::ObjectFit::Contain)))
                        .on_mouse_down(MouseButton::Left, cx.listener(|this, ev: &MouseDownEvent, _, _| {
                            if let Content::Mesh(m) = &mut this.content {
                                m.scrubbing = false;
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
                                if dy == 0.0 || !dy.is_finite() { return; }
                                // A zoom gesture belongs to the canvas, not the dock's scroll area.
                                cx.stop_propagation();
                                m.params.zoom = (m.params.zoom * (1.0 + dy * 0.002)).clamp(0.2, 8.0);
                                m.dirty = true;
                                cx.notify();
                            }
                        }));
                    #[cfg(debug_assertions)]
                    let viewport = viewport.children(m.uv.measure("canvas"));
                    body = body.child(viewport).children(m.detail_bar(generation, compact, cx));
                    if !compact {
                        body = body.child(Self::mesh_controls(m, generation, cx));
                    }
                }
                body
            }
            Content::Audio(a) => {
                a.watch(window, cx, generation);
                let playing = a.player.as_ref().is_some_and(|p| p.is_playing());
                let paused = a.player.as_ref().is_some_and(|p| p.is_paused());
                if playing { window.request_animation_frame(); }
                let position = a.position_s();
                let progress = if a.seam { a.progress(position) } else {
                    (position / a.clip.stats.duration_s).clamp(0., 1.) as f32
                };
                if compact {
                    div().flex().flex_col().size_full().min_h_0().gap_1()
                        .child(Self::waveform(a, progress, true, generation, cx))
                        .child(div().flex().items_center().justify_between().gap_1().flex_none()
                            .child(button("project-listen", if playing { "Ⅱ  Pause" } else if paused { "▶ Resume" } else if a.player_err.is_some() { "Retry audio" } else { "▶ Play" }, ACCENT)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if this.generation == generation { this.toggle_playback(cx); }
                                })))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{:.1} / {:.1} s", progress*a.duration(), a.duration()))))
                        .when_some(a.player_err.clone(), |d, error| d.child(
                            div().id("audio-unavailable").text_xs().text_color(rgb(WARN))
                                .tooltip(crate::app::tooltip(error))
                                .child("Playback unavailable · check file and output")))
                } else {
                    let lufs = a.clip.stats.integrated_lufs;
                    let tp = a.clip.stats.true_peak_dbtp;
                    let seam = a.clip.stats.loop_seam_db;
                    let excerpt = a.seam;
                    div()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .child(Self::waveform(a, progress, false, generation, cx))
                        .child(a.time_bar(progress))
                        .child(
                            div()
                                .flex()
                                .gap_1()
                                .flex_wrap()
                                .child(button("aplay", if playing { "❚❚ Pause" } else if paused { "▶ Resume" } else if a.player_err.is_some() { "Retry audio" } else if excerpt { "▶ Play seam" } else { "▶ Play" }, OK)
                                    .on_click(cx.listener(move |this, _, w, cx| {
                                    if this.generation == generation && w.is_window_active()
                                        && matches!(&this.content, Content::Audio(audio) if audio.seam == excerpt) {
                                        this.toggle_playback(cx);
                                    }
                                })))
                                .child(button("astop", "■ Stop", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                    if this.generation == generation { this.stop_audio(); cx.notify(); }
                                })))
                                .when(!excerpt, |d| d.child(button("aloop", if a.looped { "● Loop test" } else { "○ Loop test" }, ACCENT)
                                    .on_click(cx.listener(move |this, _, _, cx| this.toggle_loop(generation, cx)))))
                                .child(a.seam_button(generation, cx))
                                .when(excerpt, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("One pass · No fade"))),
                        )
                        .child(a.controls(generation, cx))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .items_center()
                                .gap_2()
                                .child(div().text_xs().text_color(rgb(MUTED)).child("Source"))
                                .child(chip(format!("{} LUFS", lufs.map(|v| format!("{v:.1}")).unwrap_or("—".into())), ACCENT))
                                .child(chip(format!("TP {} dBTP", tp.map(|v| format!("{v:.2}")).unwrap_or("—".into())), if tp.unwrap_or(-9.0) > -1.0 { ERR } else { OK }))
                                .child(chip(format!("{:.2}s", a.duration()), MUTED))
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
