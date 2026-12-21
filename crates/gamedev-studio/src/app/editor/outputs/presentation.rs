//! Reflow the existing Review browser in place. The transient choice is
//! independent of named layouts, the Scene rail, and the media selection.
use super::*;
#[cfg(debug_assertions)]
mod input;

#[derive(Default)]
pub(super) struct Presentation {
    with_scene: Option<bool>,
    lifetime: Arc<()>,
}

impl Presentation {
    fn resolved(&self, available: bool) -> bool {
        self.with_scene.unwrap_or(available)
    }
}

impl Browser {
    pub(in crate::app::editor) fn restore_presentation(&mut self) {
        self.presentation = Presentation::default();
    }

    pub(super) fn present(&mut self, with_scene: bool) {
        self.presentation = Presentation {
            with_scene: Some(with_scene),
            ..Default::default()
        };
        // Hover and pan starts belong to the previous viewport. The zoom,
        // offset, wipe, pinned colors and any pending decode stay with the file.
        self.drag = None;
        self.atlas.press = None;
        self.probe = None;
    }
}

impl Editor {
    pub(in crate::app::editor) fn review_with_scene(&self) -> bool {
        self.outputs.presentation.resolved(
            self.outputs.tool_set
                || self.connected
                || self.picture.is_some()
                || self.still.is_some()
                || self.cached.is_some(),
        )
    }

    fn can_resize_review(&self) -> bool {
        !self.capture
            && self.camera_drag.is_none()
            && self.drag.is_none()
            && self.resizing.is_none()
            && self.delete_review.is_none()
            && !self.outputs.confirm
            && self.outputs.pending.is_none()
            && self.outputs.drag.is_none()
    }

    pub(in crate::app::editor) fn review_size_control(
        &self,
        docked: bool,
        cx: &mut Context<StudioApp>,
    ) -> gpui::Stateful<Div> {
        let (id, text) = if docked {
            ("review-full", "Full review")
        } else {
            ("review-dock", "With Scene")
        };
        if self.outputs.confirm || self.outputs.pending.is_some() {
            return label(text)
                .id(id)
                .px_2()
                .flex_none()
                .tooltip(crate::app::perf::tip(
                    "Finish the review decision before changing views",
                ));
        }
        let owner = Arc::downgrade(&self.outputs.presentation.lifetime);
        let button = tool(id, text, false)
            .flex_none()
            .whitespace_nowrap()
            .tab_index(0)
            .focus(|d| d.border_1().border_color(rgb(0x95bbff)))
            .tooltip(crate::app::perf::tip(shortcuts::label(Command::Maximize)))
            .on_click(cx.listener(move |s, _, w, cx| {
                if s.tab != Tab::Review
                    || s.editor.windows.main != Some(w.window_handle())
                    || !s.editor_visible()
                    || !s.editor_unobstructed()
                    || !s.editor.can_resize_review()
                    || !owner.ptr_eq(&Arc::downgrade(&s.editor.outputs.presentation.lifetime))
                    || s.editor.review_with_scene() != docked
                {
                    return;
                }
                w.focus(&s.focus, cx);
                s.editor.dock.scene_focus = false;
                s.editor_command(Command::Maximize, cx);
            }));
        repeat::measure(id, button, cx)
    }
}

impl StudioApp {
    pub(in crate::app::editor) fn resize_review(&mut self, cx: &mut Context<Self>) {
        if !self.editor_unobstructed()
            || !self.editor.can_resize_review()
            || self.editor.outputs.root != self.output_root()
        {
            return;
        }
        let e = &mut self.editor;
        let show = !e.review_with_scene();
        e.outputs.present(show);
        e.dock.scene_focus = false;
        e.release();
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn explicit_review_surface_survives_connection_changes_until_a_layout_is_restored() {
        let mut b = Browser::default();
        assert!(!b.presentation.resolved(false) && b.presentation.resolved(true));
        let initial = Arc::downgrade(&b.presentation.lifetime);
        b.present(false);
        assert!(initial.upgrade().is_none());
        assert!(!b.presentation.resolved(true) && !b.presentation.resolved(false));
        b.present(true);
        assert!(b.presentation.resolved(false) && b.presentation.resolved(true));
        b.restore_presentation();
        assert!(!b.presentation.resolved(false) && b.presentation.resolved(true));
    }

    #[test]
    fn reflow_maintains_current_source_and_request_without_a_second_open() {
        let mut b = Browser::default();
        b.chosen = Some(Item {
            source: "Project",
            root: "demo".into(),
            rel: "Assets/Pier.png".into(),
            review: None,
            expected_sha: None,
        });
        let ticket = Arc::new(());
        b.request = Some(ticket.clone());
        b.previous = Some(Tab::Forge);
        b.show_details = true;
        b.offset = (31., -2.);
        b.zoom = 3.;
        b.split = 0.23;
        b.probe = Some((21., 42.));
        for scene in [true, false, true] {
            b.present(scene);
            assert_eq!(b.chosen.as_ref().unwrap().rel, Path::new("Assets/Pier.png"));
            assert!(Arc::ptr_eq(b.request.as_ref().unwrap(), &ticket));
            assert_eq!(b.previous, Some(Tab::Forge));
            assert_eq!((b.zoom, b.split, b.offset), (3., 0.23, (31., -2.)));
            assert!(b.show_details && b.probe.is_none());
        }
    }
}
