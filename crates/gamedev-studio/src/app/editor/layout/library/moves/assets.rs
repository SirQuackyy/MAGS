//! The Studio bottom row moves as one group. The Project selection,
//! Console history, divider ratio and floating-window geometry stay owned
//! by their original panels.
use super::*;

fn row_height(height: f32, ratio: f32) -> f32 {
    // Keep room for scene controls, Inspector and the prompt even when
    // opening a tall custom layout on a small laptop.
    (height * ratio).clamp(100., (height - 385.).max(100.))
}

impl Layouts {
    pub(super) fn can_span_assets(&self, tab: Tab) -> bool {
        let slot = Mode::Studio as usize;
        self.active == Mode::Studio
            && tab == Tab::Home
            && self.windows[slot][Group::Assets as usize].is_none()
            && [Group::Hierarchy, Group::Inspector]
                .iter()
                .any(|g| self.windows[slot][*g as usize].is_none())
    }

    fn span_target(&self, tab: Tab, painted: &Self) -> Option<Move> {
        (self == painted && self.can_span_assets(tab))
            .then_some(Move::WideAssets(!painted.wide_assets))
    }
}

impl Editor {
    pub(in crate::app::editor) fn asset_row_height(&self, tab: Tab, height: f32) -> Option<f32> {
        (self.layouts.wide_assets
            && self.mode == Mode::Studio
            && !self.maximized
            && self.layouts.can_span_assets(tab)
            && !self.detached(Group::Assets))
        .then(|| row_height(height, self.bottom))
    }

    pub(in crate::app::editor) fn rail_height(&self, tab: Tab, height: f32) -> f32 {
        height
            - self.asset_row_height(tab, height).map_or(0., |h| h + 5.)
            - self.tool_rail_inset(tab, height)
    }

    pub(in crate::app::editor) fn asset_span_control(
        &self,
        tab: Tab,
        cx: &mut Context<StudioApp>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        if self.mode != Mode::Studio
            || self.maximized
            || self.detached(Group::Assets)
            || !self.layouts.can_span_assets(tab)
        {
            return None;
        }
        let painted = self.layouts;
        let owner = Arc::downgrade(&self.keys);
        let (title, hint) = if painted.wide_assets {
            ("Center", "Move Project and Console back below Scene only")
        } else {
            ("Full width","Move Project and Console below all panels. Also available in Manage layouts → Move panel.")
        };
        let button = div()
            .id("asset-row-span")
            .px_2()
            .h(px(24.))
            .rounded_sm()
            .flex_none()
            .flex()
            .items_center()
            .cursor_pointer()
            .child(title)
            .hover(|d| d.bg(rgb(0x404858)))
            .tooltip(crate::app::perf::tip(hint))
            .on_click(cx.listener(move |s, _, w, cx| {
                if !s.move_window(w)
                    || !s.editor_unobstructed()
                    || cx.active_window() != Some(w.window_handle())
                {
                    return;
                }
                let e = &mut s.editor;
                if !owner.ptr_eq(&Arc::downgrade(&e.keys))
                    || e.mode != Mode::Studio
                    || e.maximized
                    || e.detached(Group::Assets)
                {
                    return;
                }
                let Some(choice) = e.layouts.span_target(s.tab, &painted) else {
                    return;
                };
                e.layouts = choice.preview(painted, None);
                e.save_layout();
                e.library.remember(painted, e.layouts, &e.dock);
                cx.notify();
            }));
        #[cfg(debug_assertions)]
        let button = button
            .relative()
            .children(self.asset_row_mark("asset-row-span"));
        Some(button)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn asset_span_keeps_selection_independent_and_refuses_stale_actions() {
        let initial = Layouts::default();
        let action = Move::WideAssets(true);
        assert!(Move::choices(initial, Tab::Home, false).contains(&action));
        assert_eq!(initial.span_target(Tab::Home, &initial), Some(action));
        let wide = action.preview(initial, None);
        assert!(wide.wide_assets);
        assert_eq!(wide.tools, initial.tools);
        assert_eq!(wide.ratios, initial.ratios);
        assert_eq!(wide.span_target(Tab::Home, &initial), None);
        assert_eq!(wide.span_target(Tab::Lighting, &wide), None);
        assert_eq!(
            wide.span_target(Tab::Home, &wide),
            Some(Move::WideAssets(false))
        );
        let changed = Move::Rails(true).preview(initial, None);
        assert_eq!(changed.span_target(Tab::Home, &initial), None);
        for mode in [Mode::Playtest, Mode::Review] {
            let other = Layouts {
                active: mode,
                ..initial
            };
            assert!(!Move::choices(other, Tab::Home, false).contains(&action));
            assert_eq!(action.preview(other, None), other);
        }
        let out = Move::Window(Group::Assets, true).preview(wide, None);
        assert!(!out.can_span_assets(Tab::Home));
        assert!(out.wide_assets);
        assert_eq!(Move::Window(Group::Assets, false).preview(out, None), wide);
        let solo = Move::Window(Group::Hierarchy, true).preview(wide, None);
        assert!(solo.can_span_assets(Tab::Home));
        let both = Move::Window(Group::Inspector, true).preview(solo, None);
        assert!(!both.can_span_assets(Tab::Home));
    }

    #[test]
    fn asset_span_named_and_active_snapshots_preserve_other_presets_and_legacy_bytes() {
        let base = Layouts::default();
        let wide = Move::WideAssets(true).preview(base, None);
        let old = serde_json::to_value(base).unwrap();
        assert!(old.get("wideAssets").is_none());
        assert_eq!(serde_json::from_value::<Layouts>(old).unwrap(), base);
        let old_snapshot = Snapshot::new("Original".into(), base);
        assert!(serde_json::to_value(&old_snapshot)
            .unwrap()
            .get("wideAssets")
            .is_none());
        let named = Snapshot::new("Art overview".into(), wide);
        assert!(named
            .description()
            .contains("Full-width Project and Console"));
        let mut layouts = Layouts::default();
        let other = Snapshot::new(
            "Test".into(),
            Layouts {
                active: Mode::Playtest,
                ..base
            },
        );
        named.apply(&mut layouts);
        assert_eq!(layouts, wide);
        other.apply(&mut layouts);
        assert!(layouts.wide_assets);
        assert!(!Snapshot::new("Other".into(), layouts).wide_assets);
        assert_eq!(Move::Undo.preview(wide, Some(&old_snapshot)), base);
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("editor-layouts.json");
        let mut fresh = wide;
        fresh.write(&path, false).unwrap();
        let reopened = Layouts::load(&path);
        assert_eq!(fresh, reopened);
        let shelf = Shelf {
            rows: vec![named.clone(), other],
            ..Default::default()
        };
        let path = dir.path().join("editor-named-layouts.json");
        Shelf::default().commit(&path, &shelf).unwrap();
        let reopened = Shelf::load(&path).unwrap();
        assert_eq!(reopened.rows[0], named);
        assert!(!reopened.rows[1].wide_assets);
    }

    #[test]
    fn asset_span_leaves_space_for_the_scene_and_agents_on_short_screens() {
        for height in [485., 530., 600., 760., 900., 1080., 1600.] {
            for ratio in [0.14, 0.30, 0.55] {
                let lower = row_height(height, ratio);
                assert!(lower >= 100. && height - lower >= 385.);
            }
        }
        assert_eq!(row_height(860., 0.3), 258.);
        assert_eq!(row_height(600., 0.55), 215.);
    }
}
