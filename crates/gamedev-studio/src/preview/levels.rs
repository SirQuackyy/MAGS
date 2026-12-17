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

// The review dock scrolls for long clip lists. Fit common static models and their
// source information together without reducing the renderer's native resolution.
fn display_width(width: f32, height: f32, named: bool, animated: bool) -> f32 {
    let available = (width - 26.).clamp(128., 512.);
    // Padding, UV tabs, view toggles and four source lines. Allow room for a
    // wrapped line in a narrow dock. Preserve a useful pointer target if short.
    let rows = 188. + if named { 38. } else { 0. } + if animated { 96. } else { 0. };
    // Match the actual animated view's aspect ratio. Using the static camera's
    // height here also squeezed the time controls into a second row.
    let camera = if animated { 284. } else { 400. };
    let fit = ((height - rows).max(0.) * 512. / camera).floor();
    available.min(fit.max(320.))
}

impl AssetPreview {
    pub(crate) fn model_review_width(&self, w: f32, h: f32) -> f32 {
        match &self.content {
            Content::Mesh(m) if !m.uv.showing_map() => {
                display_width(w, h, m.levels.is_some(), !m.scene.clips.is_empty())
            }
            _ => (w - 26.).clamp(128., 512.),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::display_width;

    #[test]
    fn model_source_and_controls_fit_together_at_default_height() {
        let width = display_width(695., 560., true, false);
        assert!(width >= 400. && width * 400. / 512. + 226. <= 560.);
        assert!(width < display_width(695., 560., false, false));
        let animated = display_width(695., 560., true, true);
        assert!(animated >= 425. && animated * 284. / 512. + 322. <= 560.);
        assert_eq!(display_width(695., 570., false, true), 512.);
        assert_eq!(display_width(455., 570., false, true), 429.);
        assert_eq!(display_width(695., 940., true, true), 512.);
    }

    #[test]
    fn narrow_or_short_reviews_keep_a_scrollable_camera() {
        assert_eq!(display_width(230., 570., true, true), 204.);
        assert_eq!(display_width(695., 110., true, true), 320.);
        assert_eq!(display_width(128., 40., true, false), 128.);
    }
}
