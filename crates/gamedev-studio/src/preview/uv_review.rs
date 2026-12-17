//! Review the authored coordinates of the exact GLB already in the viewport.
//! Keep orbit, time and local diagnostics separate from Unity and review decisions.
mod materials;
use super::*;
use std::collections::BTreeMap;
use studio_mesh::topology::materials::Choice;
use studio_mesh::topology::{Inspection, Statistics, UvSource};

/// Only a viewport mode change needs to update the parent toolbar. Camera
/// motion, image decoding and each playback frame stay local to the preview.
pub(crate) struct ModelViewChanged;
impl gpui::EventEmitter<ModelViewChanged> for AssetPreview {}

impl AssetPreview {
    pub(crate) fn model_hint(&self) -> &'static str {
        match &self.content {
            Content::Mesh(m) => m.uv.view.hint(),
            Content::Loading => "Loading model…",
            _ => "Model preview",
        }
    }
}

impl View {
    fn material(choice: Choice) -> Self {
        Self {
            material: Some(choice),
            ..Self::default()
        }
    }

    fn hint(self) -> &'static str {
        if self.material.is_some() {
            return "Material maps  ·  Inspect source channels or return to 3D";
        }
        match (self.set, self.flagged) {
            (None, _) => "3D controls  ·  Drag to orbit  ·  Scroll to zoom",
            (Some(_), false) => "UV map  ·  Choose a channel or return to 3D",
            (Some(_), true) => "Flagged faces  ·  Show all to restore the map",
        }
    }
}

struct Layer {
    stats: Statistics,
    atlas: Option<Arc<RenderImage>>,
    issues: Option<Arc<RenderImage>>,
}
impl From<Inspection> for Layer {
    fn from(i: Inspection) -> Self {
        Self {
            stats: i.stats,
            atlas: i.atlas.map(to_render_image),
            issues: i.issues.map(to_render_image),
        }
    }
}

#[derive(Clone, Copy, Default, PartialEq, Debug)]
struct View {
    material: Option<Choice>,
    set: Option<u32>,
    flagged: bool,
}
#[derive(Default)]
pub(super) struct Panel {
    pub(super) source: Option<Arc<UvSource>>,
    layers: BTreeMap<u32, Layer>,
    surface: materials::Surface,
    loading: Option<u32>,
    view: View,
    #[cfg(debug_assertions)]
    hits: std::rc::Rc<std::cell::RefCell<BTreeMap<String, [f32; 4]>>>,
}
impl Panel {
    pub(super) fn new(source: Option<Arc<UvSource>>) -> Self {
        Self {
            source,
            ..Default::default()
        }
    }

    pub(super) fn release(&mut self, cx: &mut Context<AssetPreview>) {
        self.surface.release(cx);
        for layer in std::mem::take(&mut self.layers).into_values() {
            for image in layer.atlas.into_iter().chain(layer.issues) {
                cx.drop_image(image, None);
            }
        }
    }

    pub(super) fn showing_map(&self) -> bool {
        self.view.set.is_some() || self.view.material.is_some()
    }

    fn current(&self) -> Option<&Layer> {
        self.layers.get(&self.view.set?)
    }

    fn can_show(&self, next: View) -> bool {
        if let Some(choice) = next.material {
            return next.set.is_none()
                && !next.flagged
                && self
                    .source
                    .as_ref()
                    .and_then(|s| s.materials())
                    .is_some_and(|maps| self.surface.accepts(maps, choice));
        }
        if let Some(set) = next.set {
            if !self
                .source
                .as_ref()
                .is_some_and(|src| src.channels().any(|k| k == set))
            {
                return false;
            }
            if next.flagged && !self.layers.get(&set).is_some_and(|l| l.issues.is_some()) {
                return false;
            }
            self.loading.is_none() || self.loading == Some(set) || self.layers.contains_key(&set)
        } else {
            !next.flagged
        }
    }

    fn select(m: &mut MeshState, next: View, cx: &mut Context<AssetPreview>) {
        if next == m.uv.view || !m.uv.can_show(next) {
            return;
        }
        m.playing = false;
        m.last_tick = None;
        m.drag_from = None;
        m.uv.view = next;
        cx.emit(ModelViewChanged);
        cx.notify();
        if let Some(choice) = next.material {
            m.uv.load_material(choice, cx);
            return;
        }
        let Some(set) = next.set else { return };
        if m.uv.layers.contains_key(&set) || m.uv.loading.is_some() {
            return;
        }
        let Some(source) = m.uv.source.clone() else {
            return;
        };
        m.uv.loading = Some(set);
        let owner = Arc::downgrade(&source);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { source.inspect(set).map(Layer::from) })
                .await;
            let _ = this.update(cx, |this, cx| {
                let Content::Mesh(m) = &mut this.content else {
                    return;
                };
                if m.uv.loading != Some(set)
                    || !m
                        .uv
                        .source
                        .as_ref()
                        .is_some_and(|s| owner.ptr_eq(&Arc::downgrade(s)))
                {
                    return;
                }
                m.uv.loading = None;
                if let Some(layer) = result {
                    m.uv.layers.insert(set, layer);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn tab(
        &self,
        name: &'static str,
        title: String,
        target: View,
        generation: u64,
        cx: &mut Context<AssetPreview>,
    ) -> gpui::AnyElement {
        let original = self.view;
        if !self.can_show(target) {
            return div()
                .px_2()
                .text_xs()
                .text_color(rgb(MUTED))
                .child(title)
                .into_any_element();
        }
        let active = if name == "flagged" {
            original.flagged
        } else {
            target.set == original.set && target.material == original.material
        };
        let control = button(name, title, if active { ACCENT } else { MUTED });
        #[cfg(debug_assertions)]
        let control = control.relative().children(self.measure(name));
        control
            .on_click(cx.listener(move |this, _, _, cx| {
                if this.generation != generation {
                    return;
                }
                let Content::Mesh(m) = &mut this.content else {
                    return;
                };
                if m.uv.view == original {
                    Self::select(m, target, cx);
                }
            }))
            .into_any_element()
    }

    pub(super) fn tabs(
        &self,
        generation: u64,
        cx: &mut Context<AssetPreview>,
    ) -> Option<gpui::Div> {
        let src = self.source.as_ref()?;
        #[cfg(debug_assertions)]
        self.hits.borrow_mut().clear();
        let mut tabs = div()
            .flex()
            .items_center()
            .gap_1()
            .flex_wrap()
            .flex_none()
            .child(self.tab("model", "3D".into(), View::default(), generation, cx));
        for set in src.channels() {
            let Some(&key) = ["uv0", "uv1", "uv2", "uv3"].get(set as usize) else {
                continue;
            };
            tabs = tabs.child(self.tab(
                key,
                format!("UV {set}"),
                View {
                    set: Some(set),
                    ..View::default()
                },
                generation,
                cx,
            ));
        }
        if let Some(choice) = src.materials().and_then(|maps| self.surface.current(maps)) {
            tabs = tabs.child(self.tab(
                "material-maps",
                "Maps".into(),
                View::material(choice),
                generation,
                cx,
            ));
        }
        if self.current().is_some_and(|l| l.issues.is_some()) {
            let on = self.view.flagged;
            tabs = tabs.child(self.tab(
                "flagged",
                if on { "Show all" } else { "Only flagged" }.into(),
                View {
                    flagged: !on,
                    ..self.view
                },
                generation,
                cx,
            ));
        }
        Some(tabs)
    }

    pub(super) fn panel(&self, generation: u64, cx: &mut Context<AssetPreview>) -> gpui::Div {
        if let Some(choice) = self.view.material {
            return self.material_panel(choice, generation, cx);
        }
        let frame = div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .w_full()
            .max_w(px(512.))
            .text_xs()
            .text_color(rgb(TEXT));
        let Some(layer) = self.current() else {
            return frame.child(if self.loading.is_some() {
                "Checking texture coordinates…"
            } else {
                "UV check unavailable"
            });
        };
        let map = if self.view.flagged {
            &layer.issues
        } else {
            &layer.atlas
        };
        let stats = &layer.stats;
        let mut surface = div()
            .flex()
            .flex_none()
            .w_full()
            .aspect_ratio(512. / 400.)
            .bg(rgb(BG))
            .rounded_md()
            .items_center()
            .justify_center()
            .overflow_hidden();
        if let Some(im) = map {
            surface = surface.child(
                img(im.clone())
                    .size_full()
                    .object_fit(gpui::ObjectFit::Contain),
            );
        } else {
            surface = surface.child("No complete UV faces in this set");
        }
        frame
            .child(surface)
            .child(format!(
                "{} of {} triangles mapped · {} unmapped or invalid",
                stats.mapped,
                stats.faces,
                stats.faces.saturating_sub(stats.mapped)
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(div().text_color(rgb(0x6fc8ff)).child("In tile"))
                    .child(
                        div()
                            .text_color(rgb(0xfeb157))
                            .child(format!("Outside tile  {}", stats.tiled)),
                    )
                    .child(
                        div()
                            .text_color(rgb(0xff6c86))
                            .child(format!("Collapsed  {}", stats.collapsed)),
                    ),
            )
            .when(
                stats.partial || self.source.as_ref().is_some_and(|s| s.skipped()),
                |d| {
                    d.child(
                        div()
                            .text_color(rgb(WARN))
                            .child("Partial inspection · up to 100,000 faces and UV sets 0–3"),
                    )
                },
            )
            .child(
                div().text_color(rgb(MUTED)).child(
                    "Source coordinates before material transforms. Tiling may be intentional.",
                ),
            )
    }

    #[cfg(debug_assertions)]
    pub(super) fn measure(&self, name: &'static str) -> Option<impl IntoElement + use<>> {
        if std::env::var("MAGS_CHECK_INPUT").as_deref() != Ok("outputs")
            || std::env::var("MAGS_CHECK_MODEL_UV").as_deref() != Ok("1")
        {
            return None;
        }
        let hits = self.hits.clone();
        Some(
            canvas(
                |_, _, _| {},
                move |b, _, window, _| {
                    let a = window.content_mask().bounds;
                    if b.size.width > px(0.)
                        && b.size.height > px(0.)
                        && a.contains(&b.origin)
                        && a.contains(&(b.bottom_right() - point(px(0.1), px(0.1))))
                    {
                        hits.borrow_mut().insert(
                            name.to_string(),
                            [
                                b.origin.x.into(),
                                b.origin.y.into(),
                                b.size.width.into(),
                                b.size.height.into(),
                            ],
                        );
                    }
                },
            )
            .absolute()
            .inset_0()
            .size_full(),
        )
    }
}

#[cfg(debug_assertions)]
impl AssetPreview {
    pub(crate) fn uv_lab_sample(&self) -> Option<Value> {
        let Content::Mesh(m) = &self.content else {
            return None;
        };
        let panel = &m.uv;
        if m.image.is_none() || m.dirty || panel.loading.is_some() || panel.hits.borrow().is_empty()
        {
            return None;
        }
        let set = panel.view.set;
        let current = panel.current();
        let (mode, map) = if let Some(choice) = panel.view.material {
            panel.material_sample(choice)?
        } else {
            (
                set.map_or_else(|| "model".to_string(), |n| format!("uv{n}")),
                Value::Null,
            )
        };
        Some(serde_json::json!({
            "mode":mode,"map":map,"level":m.level,
            "visibleFaces":m.level.and_then(|i|m.levels.as_ref()?.triangles.get(i).copied()).unwrap_or_else(||m.scene.triangle_count()),
            "flagged":panel.view.flagged,"orbit":[m.params.yaw_deg,m.params.pitch_deg,m.params.zoom],
            "hits":&*panel.hits.borrow(),"mapped":current.map(|l|l.stats.mapped),"faces":current.map(|l|l.stats.faces),
            "tiled":current.map(|l|l.stats.tiled),"collapsed":current.map(|l|l.stats.collapsed),
            "skipped":panel.source.as_ref()?.skipped(),"partial":current.is_some_and(|l|l.stats.partial)
        }))
    }
}

#[cfg(test)]
mod hint_tests {
    use super::View;

    #[test]
    fn material_hints_never_promote_the_channel_inspection_to_a_shaded_model() {
        use studio_mesh::topology::materials::{Channel, Choice};
        for channel in [Channel::Normal, Channel::Metallic, Channel::Roughness, Channel::Occlusion] {
            let view = View::material(Choice { slot: 2, channel });
            assert!(view.set.is_none() && !view.flagged);
            assert!(view.hint().contains("source channels") && !view.hint().contains("orbit"));
        }
    }

    #[test]
    fn orbit_and_filter_instructions_follow_the_current_surface() {
        let orbit = View::default().hint();
        assert!(orbit.contains("orbit") && orbit.contains("zoom"));
        for set in 0..4 {
            let mut view = View {
                set: Some(set),
                ..View::default()
            };
            assert!(view.hint().contains("UV map") && !view.hint().contains("orbit"));
            view.flagged = true;
            assert!(view.hint().contains("Show all") && !view.hint().contains("zoom"));
        }
    }
}
