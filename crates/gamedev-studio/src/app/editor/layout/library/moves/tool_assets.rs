//! Project and Console stay in their existing group. An opted-in Studio
//! layout can keep the same group visible while opening a docked tool.
use super::*;

const MIN_HEIGHT: f32 = 680.;
const MIN_WIDTH: f32 = 800.;
const MIN_UPPER: f32 = 510.;

pub(super) fn height_for(width: f32, height: f32, ratio: f32) -> Option<f32> {
    (width.is_finite()
        && height.is_finite()
        && ratio.is_finite()
        && width >= MIN_WIDTH
        && height >= MIN_HEIGHT)
        .then(|| (height * ratio).clamp(146., height - MIN_UPPER - 5.))
}

impl Layouts {
    pub(super) fn can_offer_tool_row(&self, tab: Tab) -> bool {
        self.active == Mode::Studio
            && !matches!(tab, Tab::Home | Tab::Review | Tab::Lane(_))
            && self.placement(Mode::Studio, Group::Assets).is_none()
    }

    pub(in crate::app::editor) fn column_for(
        &self,
        tab: Tab,
        geometry: &tool_dock::Geometry,
    ) -> bool {
        self.tool_assets
            && self.project_under_tool
            && self.can_offer_tool_row(tab)
            && !geometry.below
            && geometry.tool_width.is_finite()
            && geometry.tool_width >= 580.
    }

    fn fresh_tool_row(&self, painted: &Self, tab: Tab) -> Option<Move> {
        (self == painted && self.can_offer_tool_row(tab))
            .then_some(Move::ToolAssets(!painted.tool_assets))
    }
}

impl Move {
    pub(super) fn restores_rail(self) -> bool {
        matches!(
            self,
            Move::Tool(_)
                | Move::LeadingTool(_)
                | Move::Stack(_)
                | Move::TabPosition(..)
                | Move::KeepTab(_, true)
        )
    }

    // Preview the result of Enter, including the rail restored by a side
    // change. A temporarily expanded Scene must not promise space we lose.
    pub(super) fn projected_tool(
        self,
        after: &Layouts,
        width: f32,
        height: f32,
        expanded: bool,
    ) -> tool_dock::Geometry {
        let rail = if (expanded && !self.restores_rail())
            || after.placement(after.active, Group::Hierarchy).is_some()
        {
            0.
        } else {
            (width * after.current().left).clamp(155., 390.) + 5.
        };
        after.tools[after.active as usize].measure(width, height, rail)
    }
}

impl Editor {
    fn has_tool_row_owner(&self, tab: Tab) -> bool {
        self.enabled
            && !self.legacy
            && !self.maximized
            && self.mode == Mode::Studio
            && self.layouts.can_offer_tool_row(tab)
            && !self.detached(Group::Assets)
    }

    pub(in crate::app::editor) fn tool_row_height(
        &self,
        tab: Tab,
        width: f32,
        height: f32,
    ) -> Option<f32> {
        if !self.layouts.tool_assets || !self.has_tool_row_owner(tab) {
            return None;
        }
        height_for(width, height, self.bottom)
    }

    pub(in crate::app::editor) fn tool_rail_inset(&self, tab: Tab, height: f32) -> f32 {
        if self.tool_row_visible(tab) && !self.dock.asset_column {
            // The row is present only after the main viewport passed the width check.
            height_for(MIN_WIDTH, height, self.bottom).map_or(0., |h| h + 5.)
        } else {
            0.
        }
    }

    pub(in crate::app::editor) fn tool_row_split(
        &self,
        tab: Tab,
        width: f32,
        height: f32,
        ratio: f32,
    ) -> f32 {
        if !self.tool_row_visible(tab) {
            return ratio;
        }
        height_for(width, height, ratio).map_or(self.bottom, |h| (h / height).clamp(0.14, 0.55))
    }

    pub(in crate::app::editor) fn tool_row_visible(&self, tab: Tab) -> bool {
        self.dock.asset_row == Some(tab)
            && self.dock.history.first() == Some(&tab)
            && self.has_tool_row_owner(tab)
            && self.layouts.tool_assets
    }

    pub(in crate::app::editor) fn focus_tool_row(&mut self, tab: Tab) -> bool {
        if !self.tool_row_visible(tab)
            || self.capture
            || self.drag.is_some()
            || self.camera_drag.is_some()
        {
            return false;
        }
        self.dock.asset_focus = true;
        self.dock.scene_focus = false;
        self.panel = self.lower;
        true
    }

    pub(in crate::app::editor) fn tool_row_focused(&self, tab: Tab) -> bool {
        self.dock.asset_focus
            && self.tool_row_visible(tab)
            && !self.dock.scene_focus
            && self.panel == self.lower
            && !self.capture
            && self.drag.is_none()
            && self.camera_drag.is_none()
            && self.resizing.is_none()
    }

    pub(in crate::app::editor) fn tool_row_command(&self, tab: Tab, cmd: Command) -> bool {
        self.tool_row_focused(tab)
            && matches!(
                cmd,
                Command::Find
                    | Command::Cancel
                    | Command::Row(_)
                    | Command::Branch(_)
                    | Command::PreviewPlayback
                    | Command::OpenAsset
                    | Command::SelectAllAssets
                    | Command::Undo
                    | Command::Redo
                    | Command::Save
                    | Command::SaveAs
                    | Command::WorkspaceSection(_)
                    | Command::ReviewLfs
                    | Command::FetchLfs
                    | Command::VerifyLocalLfs
                    | Command::CompareConflict
            )
    }

    pub(in crate::app::editor) fn tool_column_control(
        &self,
        tab: Tab,
        cx: &mut Context<StudioApp>,
    ) -> gpui::Stateful<gpui::Div> {
        let owner = Arc::downgrade(&self.keys);
        let visit = Arc::downgrade(&self.dock.visit_token);
        let surface = Arc::downgrade(&self.dock.asset_visit);
        let painted = self.layouts;
        let (label, tip) = if self.dock.asset_column {
            (
                "Full row",
                "Move Project and Console below the whole window.",
            )
        } else if painted.project_under_tool {
            ("Auto row", "Under-tool placement resumes when a side tool is at least 580 px wide. Click to keep the full row.")
        } else {
            (
                "Under tool",
                "Move Project and Console under the side tool when it is at least 580 px wide.",
            )
        };
        let button = div()
            .id("tool-column-toggle")
            .px_1()
            .h(px(24.))
            .rounded_sm()
            .flex_none()
            .flex()
            .items_center()
            .cursor_pointer()
            .child(label)
            .when(painted.project_under_tool, |d| d.bg(rgb(0x2858c9)))
            .hover(|d| d.bg(rgb(0x404858)))
            .tooltip(crate::app::perf::tip(format!(
                "{tip}\n{}",
                shortcuts::label(Command::ToolRowPlacement)
            )))
            .on_click(cx.listener(move |s, _, w, cx| {
                if !s.move_window(w)
                    || !s.editor_unobstructed()
                    || cx.active_window() != Some(w.window_handle())
                    || s.tab != tab
                    || !s.tool_column_ready()
                    || !owner.ptr_eq(&Arc::downgrade(&s.editor.keys))
                    || !visit.ptr_eq(&Arc::downgrade(&s.editor.dock.visit_token))
                    || !surface.ptr_eq(&Arc::downgrade(&s.editor.dock.asset_visit))
                    || painted != s.editor.layouts
                {
                    return;
                }
                w.focus(&s.pane_focus(w), cx);
                s.editor_command(Command::ToolRowPlacement, cx);
            }));
        #[cfg(debug_assertions)]
        let button = button
            .relative()
            .children(self.asset_row_mark("tool-column-toggle"));
        button
    }

    pub(in crate::app::editor) fn tool_row_toggle(
        &self,
        tab: Tab,
        width: f32,
        height: f32,
        cx: &mut Context<StudioApp>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        if !self.has_tool_row_owner(tab) {
            return None;
        }
        let visit = Arc::downgrade(&self.dock.visit_token);
        let owner = Arc::downgrade(&self.keys);
        let painted = self.layouts;
        let on = painted.tool_assets;
        let fits = height_for(width, height, self.bottom).is_some();
        let (label, tip) = match (on, fits) {
            (true, false) => (
                "Row paused",
                "Project and Console return at 800 × 680. Click to turn off.",
            ),
            (false, false) => (
                "+ Project",
                "Keep Project and Console under tools when the window reaches 800 × 680",
            ),
            (true, true) => (
                "− Project",
                "Hide the Project and Console row below Studio tools",
            ),
            (false, true) => (
                "+ Project",
                "Keep Project and Console below Scene and tools in this Studio layout",
            ),
        };
        let button = div()
            .id("tool-assets-toggle")
            .px_2()
            .h(px(24.))
            .rounded_sm()
            .flex_none()
            .flex()
            .items_center()
            .cursor_pointer()
            .child(label)
            .when(on, |d| d.bg(rgb(0x2858c9)))
            .hover(|d| d.bg(rgb(0x404858)))
            .tooltip(crate::app::perf::tip(tip))
            .on_click(cx.listener(move |s, _, w, cx| {
                if !s.move_window(w)
                    || !s.editor_unobstructed()
                    || cx.active_window() != Some(w.window_handle())
                    || s.tab != tab
                    || !s.editor.has_tool_row_owner(tab)
                    || !visit.ptr_eq(&Arc::downgrade(&s.editor.dock.visit_token))
                    || !owner.ptr_eq(&Arc::downgrade(&s.editor.keys))
                    || s.editor.dock.moving.is_some()
                {
                    return;
                }
                let Some(choice) = s.editor.layouts.fresh_tool_row(&painted, tab) else {
                    return;
                };
                w.focus(&s.pane_focus(w), cx);
                let e = &mut s.editor;
                e.dock.leave_asset_row();
                e.layouts = choice.preview(painted, None);
                e.save_layout();
                e.library.remember(painted, e.layouts);
                cx.notify();
            }));
        #[cfg(debug_assertions)]
        let button = button
            .relative()
            .children(self.asset_row_mark("tool-assets-toggle"));
        Some(button)
    }
}

impl StudioApp {
    pub(in crate::app) fn tool_column_ready(&self) -> bool {
        let e = &self.editor;
        self.editor_visible()
            && e.tool_row_visible(self.tab)
            && self.diff_review.is_none()
            && !self.build_picker_open()
            && !e.dock.scene_focus
            && !e.capture
            && e.drag.is_none()
            && e.camera_drag.is_none()
            && e.resizing.is_none()
            && e.dock.moving.is_none()
            && e.delete_review.is_none()
            && !e.components.field_open()
    }

    pub(in crate::app::editor) fn tool_column_focused(&self, w: &Window) -> bool {
        self.move_window(w)
            && self.focus.is_focused(w)
            && self.editor_unobstructed()
            && self.tool_column_ready()
    }

    pub(in crate::app::editor) fn apply_tool_column(&mut self, cx: &mut Context<Self>) {
        if !self.editor_unobstructed()
            || self.editor.windows.main.is_none()
            || self.editor.windows.main != cx.active_window()
            || !self.tool_column_ready()
        {
            return;
        }
        let e = &mut self.editor;
        let old = e.layouts;
        e.layouts = Move::ToolColumn(!old.project_under_tool).preview(old, None);
        e.save_layout();
        e.library.remember(old, e.layouts);
        cx.notify();
    }

    // No new write routes. Mutating asset commands, their identity checks and
    // confirmation UI remain on the full Project page.
    pub(in crate::app::editor) fn tool_row_input(&mut self, cmd: Command, cx: &mut Context<Self>) {
        let e = &mut self.editor;
        let project = e.lower == Panel::Project;
        match cmd {
            Command::Find => e.find_below(cx),
            Command::Cancel if e.search.field.is_some() => e.search.clear(),
            Command::Cancel if project => e.project.close_preview(cx),
            Command::Row(_) | Command::Branch(_) | Command::SelectAllAssets if project => {
                e.navigate_asset(cmd, cx)
            }
            Command::PreviewPlayback if project && e.project.has_transport() => e.project.play(cx),
            Command::OpenAsset if project => {
                if e.project.has_pointer() {
                    self.open_project_pointer(cx);
                } else if let Some(path) = e.project.selected().map(|p| p.to_owned()) {
                    e.search.to_review = true;
                    self.show_outputs(Some(path), cx);
                }
            }
            Command::Undo | Command::Redo | Command::Save | Command::SaveAs => {
                e.message = "Focus Scene or the tool to edit its history or save.".into()
            }
            Command::WorkspaceSection(_)
            | Command::ReviewLfs
            | Command::FetchLfs
            | Command::VerifyLocalLfs
            | Command::CompareConflict => {
                e.message = "Focus Workspace to review this operation.".into()
            }
            _ => {}
        }
        cx.notify();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn tool_row_only_owns_commands_for_the_selected_visible_group() {
        let mut e = Editor::default();
        e.enabled = true;
        e.lower = Panel::Project;
        e.bottom = 0.3;
        e.layouts.tool_assets = true;
        e.dock.visit(Tab::Workspace);
        assert!(!e.focus_tool_row(Tab::Workspace));
        e.dock.show_asset_row(Some(Tab::Workspace));
        assert!(!e.project_move_available());
        assert!(e.focus_tool_row(Tab::Workspace));
        for cmd in [
            Command::Find,
            Command::Save,
            Command::Undo,
            Command::ReviewLfs,
            Command::CompareConflict,
        ] {
            assert!(e.tool_row_command(Tab::Workspace, cmd));
            assert!(!e.tool_row_command(Tab::Materials, cmd));
        }
        assert!(!e.tool_row_command(Tab::Workspace, Command::Console));
        assert_eq!(e.rail_height(Tab::Workspace, 860.), 597.);
        e.dock.show_asset_placement(Some(Tab::Workspace), true);
        assert_eq!(e.rail_height(Tab::Workspace, 860.), 860.);
        assert!(e.tool_row_focused(Tab::Workspace));
        e.dock.show_asset_placement(Some(Tab::Workspace), false);
        assert!(e.tool_row_focused(Tab::Workspace));
        e.capture = true;
        assert!(!e.tool_row_focused(Tab::Workspace));
        e.capture = false;
        e.dock.select_scene();
        assert!(!e.tool_row_focused(Tab::Workspace));
        assert!(e.focus_tool_row(Tab::Workspace));
        e.dock.show_asset_row(None);
        assert!(!e.tool_row_focused(Tab::Workspace));
        assert_eq!(e.rail_height(Tab::Workspace, 860.), 860.);
        assert!(e.project_move_available());
    }

    #[test]
    fn tool_row_geometry_preserves_scene_and_tool_with_all_splitters() {
        for width in [800., 960., 1280., 1920.] {
            for height in [680., 720., 860., 1080., 1440.] {
                for ratio in [0.14, 0.3, 0.55] {
                    let lower = height_for(width, height, ratio).unwrap();
                    let upper = height - lower - 5.;
                    assert!(upper >= MIN_UPPER && lower >= 146.);
                    for below in [false, true] {
                        for fraction in [0.28, 0.68] {
                            let p = tool_dock::Placement {
                                below,
                                lower_fraction: fraction,
                                ..Default::default()
                            };
                            let g = p.measure(width, upper, width * 0.2 + 5.);
                            assert!(g.camera_width() >= 240.);
                            if g.below {
                                assert!(upper - g.tool_height >= 284.99);
                                assert!(g.tool_height >= 190.);
                            }
                        }
                    }
                }
            }
        }
        assert!(height_for(799., 900., 0.3).is_none());
        assert!(height_for(900., 679., 0.3).is_none());
        assert!(height_for(900., f32::NAN, 0.3).is_none());
        assert_eq!(height_for(1310., 860., 0.3), Some(258.));
    }

    #[test]
    fn tool_row_saved_preview_preserves_asset_detach_and_other_presets() {
        let old = Layouts::default();
        let on = Move::ToolAssets(true);
        assert!(Move::choices(old, Tab::Lighting, false).contains(&on));
        for tab in [Tab::Review, Tab::Home] {
            assert!(!Move::choices(old, tab, false).contains(&on));
        }
        let next = on.preview(old, None);
        assert!(next.tool_assets && !old.tool_assets && !next.wide_assets);
        assert!(next.fresh_tool_row(&old, Tab::Lighting).is_none());
        assert_eq!(old.fresh_tool_row(&old, Tab::Lighting), Some(on));
        let out = Move::Window(Group::Assets, true).preview(next, None);
        assert!(!out.can_offer_tool_row(Tab::Lighting));
        assert!(out.tool_assets);
        assert!(!Move::choices(out, Tab::Lighting, false).contains(&Move::ToolAssets(false)));
        let returned = Move::Window(Group::Assets, false).preview(out, None);
        assert_eq!(returned, next);
        let mut other = old;
        other.active = Mode::Playtest;
        assert_eq!(on.preview(other, None), other);
        assert!(!Move::choices(other, Tab::Materials, false).contains(&on));
        let prior = Snapshot::new("Before".into(), old);
        assert_eq!(Move::Undo.preview(next, Some(&prior)), old);
    }

    #[test]
    fn tool_column_reflow_keeps_both_sides_named_layout_and_disk_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layouts.json");
        let names = dir.path().join("named.json");
        let mut layouts = Move::ToolAssets(true).preview(Layouts::default(), None);
        layouts.tools[0].tabs.set(Tab::Materials, true);
        assert!(serde_json::to_value(layouts)
            .unwrap()
            .get("projectUnderTool")
            .is_none());
        let earlier = Snapshot::new("Prior".into(), layouts);
        assert!(serde_json::to_value(&earlier)
            .unwrap()
            .get("projectUnderTool")
            .is_none());
        let mut saved = Move::ToolColumn(true).preview(layouts, None);
        let pick = Move::choices(saved, Tab::Materials, false);
        assert!(pick.contains(&Move::ToolColumn(false)));
        assert!(!pick.contains(&Move::ToolColumn(true)));
        assert_eq!(Move::Undo.preview(saved, Some(&earlier)), layouts);
        saved.write(&path, false).unwrap();
        let shelf = Shelf {
            rows: vec![Snapshot::new("Material artist".into(), saved)],
            ..Default::default()
        };
        Shelf::default().commit(&names, &shelf).unwrap();
        let active_bytes = std::fs::read(&path).unwrap();
        let named_bytes = std::fs::read(&names).unwrap();
        let named = Shelf::load(&names).unwrap();
        let mut restored = Layouts::default();
        named.rows[0].apply(&mut restored);
        // A named snapshot restores preferences, never the ownership token
        // for another file. Compare every serialized field independently.
        assert_eq!(restored.source, Source::New);
        assert_eq!(
            serde_json::to_vec(&restored).unwrap(),
            serde_json::to_vec(&saved).unwrap()
        );
        assert_eq!(Layouts::load(&path), saved);
        for mut view in [restored, Layouts::load(&path)] {
            for leading in [true, false] {
                view.tools[0].leading = leading;
                let stable = view;
                for (width, expected) in [
                    (1310., true),
                    (1160., true),
                    (1159., false),
                    (1080., false),
                    (830., false),
                    (1310., true),
                ] {
                    let geometry = view.tools[0].measure(width, 860., width * 0.19 + 5.);
                    assert_eq!(view.column_for(Tab::Materials, &geometry), expected);
                    assert!(geometry.camera_width() >= 240.);
                    assert_eq!(view, stable);
                }
                view.tools[0].below = true;
                let stacked = view.tools[0].measure(1310., 860., 0.);
                assert!(!view.column_for(Tab::Materials, &stacked));
                view.tools[0].below = false;
                assert_eq!(view, stable);
            }
        }
        assert_eq!(std::fs::read(&path).unwrap(), active_bytes);
        assert_eq!(std::fs::read(&names).unwrap(), named_bytes);
    }

    #[test]
    fn tool_column_preview_accounts_for_restoring_the_rail_and_disconnected_displays() {
        let mut initial = Layouts::default();
        initial.tool_assets = true;
        initial.tools[0].side_fraction = 0.65;
        let column = Move::ToolColumn(true);
        let right = column.preview(initial, None);
        let side = Move::LeadingTool(false);
        let left = side.preview(right, None);
        let fits = |action: Move, layout: &Layouts| {
            layout.column_for(
                Tab::Materials,
                &action.projected_tool(layout, 1040., 860., true),
            )
        };
        assert!(fits(column, &right));
        assert!(!fits(side, &left)); // Enter also brings back the Hierarchy.
        let floating = Move::Window(Group::Hierarchy, true).preview(left, None);
        assert!(fits(side, &floating));
        assert_eq!(Move::DockAll.preview(floating, None), left);
        let mut on_another_screen = left;
        let offscreen: floating::Placement =
            serde_json::from_value(json!([-2400., 350., 550., 380.])).unwrap();
        on_another_screen.place(Mode::Studio, Group::Assets, Some(offscreen));
        assert!(!fits(column, &on_another_screen));
        let mut recovered = Layouts::default();
        Snapshot::new("Second display".into(), on_another_screen).apply(&mut recovered);
        assert_eq!(recovered, on_another_screen);
        assert_eq!(Move::DockAll.preview(recovered, None), left);
        assert!(left.column_for(
            Tab::Lighting,
            &side.projected_tool(&left, 1440., 860., false)
        ));
    }

    #[test]
    fn tool_column_never_steals_detached_groups_or_another_presets_preferences() {
        let default = Layouts::default();
        let column = Move::ToolColumn(true);
        let tab = Tab::Lighting;
        assert_eq!(column.preview(default, None), default);
        assert!(!Move::choices(default, tab, false).contains(&column));
        let on = column.preview(Move::ToolAssets(true).preview(default, None), None);
        let g = on.tools[0].measure(1440., 900., 200.);
        assert!(on.column_for(tab, &g));
        assert!(!on.column_for(Tab::Home, &g));
        assert!(!on.column_for(Tab::Review, &g));
        let floating = Move::Window(Group::Assets, true).preview(on, None);
        assert!(!floating.column_for(tab, &g));
        assert!(!Move::choices(floating, tab, true).contains(&Move::ToolColumn(false)));
        assert_eq!(Move::ToolColumn(false).preview(floating, None), floating);
        assert_eq!(
            Move::Window(Group::Assets, false).preview(floating, None),
            on
        );
        let hidden = Move::ToolAssets(false).preview(on, None);
        assert!(!hidden.column_for(tab, &g));
        assert_eq!(Move::ToolAssets(true).preview(hidden, None), on);
        for active in [Mode::Review, Mode::Playtest] {
            let mut other = Layouts { active, ..on };
            let named = Snapshot::new("Other".into(), other);
            assert!(!named.project_under_tool);
            named.apply(&mut other);
            assert!(!other.column_for(tab, &g));
            assert!(other.project_under_tool);
            assert_eq!(Move::ToolColumn(false).preview(other, None), other);
            let invalid = Shelf {
                rows: vec![Snapshot {
                    project_under_tool: true,
                    ..named
                }],
                ..Default::default()
            };
            assert!(invalid.validate().is_err());
        }
        let mut unsupported = g;
        unsupported.tool_width = f32::INFINITY;
        assert!(!on.column_for(tab, &unsupported));
    }

    #[test]
    fn tool_row_round_trip_preserves_saved_order_undo_and_old_wire_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("layouts.json");
        let names = dir.path().join("named.json");
        let mut old = Layouts::default();
        for t in [Tab::Materials, Tab::Lighting, Tab::Vfx] {
            assert!(old.tools[0].tabs.set(t, true));
        }
        assert!(serde_json::to_value(old)
            .unwrap()
            .get("toolAssets")
            .is_none());
        let mut next = Move::ToolAssets(true).preview(old, None);
        next.write(&path, false).unwrap();
        let saved = Layouts::load(&path);
        assert_eq!(saved, next);
        let shelf = Shelf {
            rows: vec![Snapshot::new("Artist".into(), saved)],
            ..Default::default()
        };
        Shelf::default().commit(&names, &shelf).unwrap();
        let read = Shelf::load(&names).unwrap();
        let mut restored = Layouts::default();
        read.rows[0].apply(&mut restored);
        assert!(restored.tool_assets && !restored.wide_assets);
        assert!(restored.tools[0]
            .tabs
            .iter()
            .eq([Tab::Materials, Tab::Lighting, Tab::Vfx]));
        assert!(restored.can_offer_tool_row(Tab::Lighting));
        let mut invalid = shelf.clone();
        invalid.rows[0].mode = Mode::Review;
        assert!(invalid.validate().is_err());
        let mut active = saved;
        active.active = Mode::Playtest;
        let secondary = Snapshot::new("Test".into(), active);
        assert!(!secondary.tool_assets);
        secondary.apply(&mut restored);
        assert!(restored.tool_assets);
        assert!(!restored.can_offer_tool_row(Tab::Lighting));
    }
}
