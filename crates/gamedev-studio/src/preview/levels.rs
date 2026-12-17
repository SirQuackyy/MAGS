//! A per-asset filter, independent of the orbit, animation clock and UV overlays.
use super::*;
impl MeshState {
    pub(super) fn detail_bar(
        &self,
        generation: u64,
        compact: bool,
        cx: &mut Context<AssetPreview>,
    ) -> Option<gpui::Div> {
        let set = self.levels.as_ref()?;
        let current = self.level;
        let n = set.triangles.len();
        let total = current.map_or_else(|| self.scene.triangle_count(), |i| set.triangles[i]);
        let detail = match current {
            None => "All".to_string(),
            Some(i) => format!("LOD {i}"),
        };
        let hint = format!("{} named groups · {} common triangles · {} triangles in view. Source names only. Check runtime distances in Unity.",set.groups,set.common,total);
        let step = |id: &'static str,
                    label: &'static str,
                    next: Option<usize>,
                    cx: &mut Context<AssetPreview>| {
            let control = button(id, label, ACCENT)
                .tooltip(crate::app::tooltip(if next.is_some() {
                    "Show another named level without moving the camera"
                } else {
                    "Show all source meshes"
                }))
                .on_click(cx.listener(move |this, event: &gpui::ClickEvent, w, cx| {
                    if this.generation != generation
                        || !w.is_window_active()
                        || event.click_count() > 1
                    {
                        return;
                    }
                    let Content::Mesh(m) = &mut this.content else {
                        return;
                    };
                    if m.level != current
                        || m.uv.showing_map()
                        || !m.levels.as_ref().is_some_and(|l| l.triangles.len() == n)
                    {
                        return;
                    }
                    m.level = next;
                    m.dirty = true;
                    cx.emit(ModelViewChanged);
                    cx.notify();
                }));
            #[cfg(debug_assertions)]
            let control = control.relative().children(self.uv.measure(id));
            control
        };
        let prev = current.map_or(Some(n - 1), |i| i.checked_sub(1));
        let next = current.map_or(Some(0), |i| (i + 1 < n).then_some(i + 1));
        let note = if compact {
            format!("{detail} · {total} tri")
        } else {
            format!("Named detail · {detail} · {total} triangles")
        };
        Some(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .gap_1()
                .flex_none()
                .items_center()
                .child(step("lod-prev", "‹", prev, cx))
                .child(
                    div()
                        .id("lod-status")
                        .min_w_0()
                        .text_xs()
                        .text_color(rgb(TEXT))
                        .flex_1()
                        .truncate()
                        .tooltip(crate::app::tooltip(hint))
                        .child(note),
                )
                .child(step("lod-next", "›", next, cx)),
        )
    }
}
