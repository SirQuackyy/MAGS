//! One isolated source channel at a time. No transformation, scene write,
//! import, approval or silent substitution of a missing channel.
use super::*;
use studio_mesh::topology::materials::{Channel, Choice, Maps};

#[derive(Default)]
pub(super) struct Surface {
    pending: Option<Choice>,
    last: Option<(Choice, Result<Frame, &'static str>)>,
}

struct Frame {
    original: (u32, u32),
    image: Arc<RenderImage>,
}

impl Surface {
    pub(super) fn release(&mut self, cx: &mut Context<AssetPreview>) {
        if let Some((_, Ok(frame))) = self.last.take() {
            cx.drop_image(frame.image, None);
        }
    }

    pub(super) fn accepts(&self, maps: &Maps, target: Choice) -> bool {
        maps.items()
            .get(target.slot)
            .is_some_and(|m| m.binding(target.channel).is_some())
            && self.pending.is_none_or(|loading| loading == target)
    }

    pub(super) fn current(&self, maps: &Maps) -> Option<Choice> {
        self.pending
            .or_else(|| self.last.as_ref().map(|(choice, _)| *choice))
            .or_else(|| maps.choose(0, Channel::Normal))
    }
}

impl Panel {
    pub(super) fn load_material(&mut self, choice: Choice, cx: &mut Context<AssetPreview>) {
        let Some(source) = self.source.clone() else {
            return;
        };
        if self.surface.pending.is_some()
            || self
                .surface
                .last
                .as_ref()
                .is_some_and(|(last, _)| *last == choice)
        {
            return;
        }
        self.surface.pending = Some(choice);
        let owner = Arc::downgrade(&source);
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let preview = source
                        .materials()
                        .ok_or("Material unavailable.")?
                        .preview(choice)?;
                    Ok::<_, &'static str>(Frame {
                        original: preview.original,
                        image: to_render_image(preview.image),
                    })
                })
                .await;
            let _ = this.update(cx, |app, cx| {
                let Content::Mesh(m) = &mut app.content else {
                    return;
                };
                if m.uv.surface.pending != Some(choice)
                    || !m
                        .uv
                        .source
                        .as_ref()
                        .is_some_and(|s| owner.ptr_eq(&Arc::downgrade(s)))
                {
                    return;
                }
                m.uv.surface.release(cx);
                m.uv.surface.pending = None;
                m.uv.surface.last = Some((choice, result));
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn material_panel(
        &self,
        choice: Choice,
        generation: u64,
        cx: &mut Context<AssetPreview>,
    ) -> gpui::Div {
        let frame = div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .w_full()
            .max_w(px(512.))
            .text_xs()
            .text_color(rgb(TEXT));
        let Some(maps) = self.source.as_ref().and_then(|s| s.materials()) else {
            return frame.child("Material unavailable.");
        };
        let Some(material) = maps.items().get(choice.slot) else {
            return frame.child("Material unavailable.");
        };
        let Some((id, factor)) = material.binding(choice.channel) else {
            return frame.child("Map unavailable.");
        };
        let mut selector = div().flex().items_center().gap_1().min_w_0().flex_none();
        let title = if material.name.is_empty() {
            format!("Material #{}", material.index)
        } else {
            format!("#{}  ·  {}", material.index, material.name)
        };
        let page = |slot: Option<usize>| slot.and_then(|s| maps.choose(s, choice.channel));
        if let Some(previous) = page(choice.slot.checked_sub(1)) {
            selector = selector.child(self.tab(
                "material-prev",
                "‹".into(),
                View::material(previous),
                generation,
                cx,
            ));
        }
        selector = selector
            .child(div().flex_1().min_w_0().truncate().child(title))
            .child(div().flex_none().text_color(rgb(MUTED)).child(format!(
                "{} / {}",
                choice.slot + 1,
                maps.items().len()
            )));
        if let Some(next) = page(choice.slot.checked_add(1)) {
            selector = selector.child(self.tab(
                "material-next",
                "›".into(),
                View::material(next),
                generation,
                cx,
            ));
        }
        let mut controls = div().flex().items_center().flex_wrap().gap_1().flex_none();
        for (tag, title, channel) in [
            ("map-normal", "Normal", Channel::Normal),
            ("map-metallic", "Metallic", Channel::Metallic),
            ("map-roughness", "Roughness", Channel::Roughness),
            ("map-occlusion", "Occlusion", Channel::Occlusion),
        ] {
            let target = View::material(Choice { channel, ..choice });
            controls = if material.binding(channel).is_some() {
                controls.child(self.tab(tag, title.into(), target, generation, cx))
            } else {
                controls.child(div().text_color(rgb(MUTED)).child(format!("{title} —")))
            };
        }
        let mut surface = div()
            .flex()
            .flex_none()
            .w_full()
            .aspect_ratio(512. / 342.)
            .bg(rgb(BG))
            .rounded_md()
            .items_center()
            .justify_center()
            .overflow_hidden();
        let mut source = format!("Image #{id}");
        if let Some(set) = material.tex_coord(choice.channel) {
            source.push_str(&format!("  ·  UV {set}"));
        }
        if let Some((_, result)) = self.surface.last.as_ref().filter(|(key, _)| *key == choice) {
            match result {
                Ok(f) => {
                    let (w, h) = f.original;
                    source.push_str(&format!("  ·  {w} × {h}"));
                    if w.max(h) > 512 {
                        source.push_str("  ·  Sampled");
                    }
                    surface = surface.child(
                        img(f.image.clone())
                            .size_full()
                            .object_fit(gpui::ObjectFit::Contain),
                    );
                }
                Err(reason) => {
                    surface = surface.child(div().p_3().text_color(rgb(WARN)).child(*reason))
                }
            }
        } else {
            surface = surface.child("Reading embedded map…");
        }
        #[cfg(debug_assertions)]
        let surface = surface.relative().children(self.measure("material-image"));
        let explanation = match choice.channel {
            Channel::Occlusion => format!("Occlusion R  ·  Strength {factor}"),
            Channel::Normal => format!("Tangent normal RGB  ·  Scale {factor}"),
            Channel::Metallic => format!("Metallic B  ·  Factor {factor}"),
            Channel::Roughness => format!("Roughness G  ·  Factor {factor}"),
        };
        frame
            .child(selector)
            .child(controls)
            .child(surface)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .justify_between()
                    .gap_x_2()
                    .child(source)
                    .child(div().text_color(rgb(0x9ec4ff)).child(explanation)),
            )
            .child(
                div()
                    .text_color(rgb(MUTED))
                    .child("Raw source texels before factors and UV transforms."),
            )
            .when(maps.partial(), |d| {
                d.child(
                    div()
                        .text_color(rgb(WARN))
                        .child("Partial view · 16 materials or 16 MiB of embedded data."),
                )
            })
    }
}

#[cfg(debug_assertions)]
impl Panel {
    pub(super) fn material_sample(&self, choice: Choice) -> Option<(String, Value)> {
        let maps = self.source.as_ref()?.materials()?;
        let material = maps.items().get(choice.slot)?;
        let (id, factor) = material.binding(choice.channel)?;
        let (key, result) = self.surface.last.as_ref()?;
        if *key != choice
            || self.surface.pending.is_some()
            || !self.hits.borrow().contains_key("material-image")
        {
            return None;
        }
        let frame = result.as_ref().ok()?;
        let pixels = frame.image.as_bytes(0)?;
        let channel = match choice.channel {
            Channel::Occlusion => "occlusion",
            Channel::Normal => "normal",
            Channel::Metallic => "metallic",
            Channel::Roughness => "roughness",
        };
        Some((
            format!("{channel}{}", material.index),
            serde_json::json!({
                "material":material.index,"name":material.name,"source":id,"factor":factor,"uv":material.tex_coord(choice.channel),
                "original":frame.original,"bgra":studio_core::golden::sha256_hex(pixels),"partial":maps.partial()
            }),
        ))
    }
}
