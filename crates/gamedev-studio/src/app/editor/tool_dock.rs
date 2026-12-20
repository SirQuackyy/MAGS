//! One workspace, two independently sized surfaces. Only the split and its
//! orientation are saved. Reopening a project never restores a tool operation.
use super::*;
pub(super) mod edges;
pub(super) mod panel;
pub(super) mod splits;
pub(super) mod tabs;
use serde::{Deserialize, Serialize};
use super::dock_id::{self, DockId};

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Placement {
    #[serde(default, skip_serializing_if = "tabs::Tabs::is_empty")]
    pub tabs: tabs::Tabs,
    #[serde(default, rename = "contextTabs", skip_serializing_if = "tabs::Tabs::is_empty")]
    pub context_tabs: tabs::Tabs,
    #[serde(default, rename = "lowerTabs", skip_serializing_if = "tabs::Tabs::is_empty")]
    pub lower_tabs: tabs::Tabs,
    #[serde(default, rename = "extraTabs", skip_serializing_if = "tabs::ExtraTabs::is_empty")]
    extra_tabs: tabs::ExtraTabs,
    #[serde(default = "empty_floating_tools", rename = "floatingTools", skip_serializing_if = "no_floating_tools",
        serialize_with = "serialize_floating_tools", deserialize_with = "deserialize_floating_tools")]
    pub(super) floating_tools: [Option<floating::Placement>; DockId::CAPACITY],
    #[serde(default, rename = "activeFloatingTool", skip_serializing_if = "Option::is_none",
        serialize_with = "tabs::serialize_optional_tab", deserialize_with = "tabs::deserialize_optional_tab")]
    active_floating_tool: Option<Tab>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub topology: Option<splits::Topology>,
    pub below: bool,
    /// Left for a side-by-side panel or above for a vertical stack. Omitting
    /// the default preserves the serialized bytes of older named layouts.
    #[serde(default, skip_serializing_if = "is_trailing")]
    pub leading: bool,
    pub side_fraction: f32,
    pub lower_fraction: f32,
}
fn empty_floating_tools() -> [Option<floating::Placement>; DockId::CAPACITY] {
    [None; DockId::CAPACITY]
}

fn serialize_floating_tools<S: serde::Serializer>(
    places: &[Option<floating::Placement>; DockId::CAPACITY], serializer: S,
) -> Result<S::Ok, S::Error> {
    let length = places.iter().rposition(Option::is_some).map_or(0, |i| i + 1)
        .max(DockId::LEGACY_COUNT);
    places[..length].serialize(serializer)
}

fn deserialize_floating_tools<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<[Option<floating::Placement>; DockId::CAPACITY], D::Error> {
    dock_id::read_slots(deserializer, DockId::LEGACY_COUNT)
}

fn no_floating_tools(places: &[Option<floating::Placement>; DockId::CAPACITY]) -> bool {
    places.iter().all(Option::is_none)
}
fn is_trailing(v: &bool) -> bool {
    !*v
}
impl Default for Placement {
    fn default() -> Self {
        Self {
            tabs: Default::default(),
            context_tabs: Default::default(),
            lower_tabs: Default::default(),
            extra_tabs: Default::default(),
            floating_tools: empty_floating_tools(),
            active_floating_tool: None,
            topology: None,
            below: false,
            leading: false,
            side_fraction: 0.50,
            lower_fraction: 0.48,
        }
    }
}
impl Placement {
    const SIDE: std::ops::RangeInclusive<f32> = 0.30..=0.72;
    const LOWER: std::ops::RangeInclusive<f32> = 0.28..=0.68;

    pub(super) fn valid(self) -> bool {
        Self::SIDE.contains(&self.side_fraction)
            && Self::LOWER.contains(&self.lower_fraction)
            && self.valid_tab_groups()
            && self.floating_tools.iter().enumerate().all(|(index, place)| {
                place.is_none() || !self.extra_tabs.tabs(index).is_empty()
            })
            && self.active_floating_tool.is_none_or(|tab| self.floating_tab(tab))
            && self.topology.map_or(self.extra_groups() == 0, |tree| tree.valid(self.extra_groups()))
    }
    // Old presets allowed splitter sizes outside today's range. A bad
    // fraction does not invalidate tab order, direction or the other axis.
    pub(super) fn recover_legacy_splitters(&mut self) {
        let defaults = Self::default();
        if !Self::SIDE.contains(&self.side_fraction) {
            self.side_fraction = defaults.side_fraction;
        }
        if !Self::LOWER.contains(&self.lower_fraction) {
            self.lower_fraction = defaults.lower_fraction;
        }
    }
    pub(super) fn resize(&mut self, vertical: bool, pos: f32, total: f32, start: f32) {
        if !pos.is_finite() || !total.is_finite() || total < 1. || !start.is_finite() {
            return;
        }
        let size = if self.leading {
            pos - start
        } else if vertical {
            total - pos - 25.
        } else {
            total - pos
        };
        if vertical {
            self.lower_fraction = (size / total).clamp(0.28, 0.68);
        } else {
            self.side_fraction = (size / total).clamp(0.30, 0.72);
        }
    }
    pub(super) fn measure(self, width: f32, height: f32, rail: f32) -> Geometry {
        let space = (width - rail - 5.).max(1.);
        let below = self.below || space < 725.;
        let context = if below && space < 830. {
            0.
        } else if below {
            (width * 0.23).clamp(240., 380.)
        } else {
            0.
        };
        let tool_width = if below {
            space - context
        } else {
            (width * self.side_fraction).clamp(420., (space - 300.).max(420.))
        };
        Geometry {
            below,
            context,
            tool_width,
            scene_width: (space - if below { context } else { tool_width }).max(1.),
            tool_height: (height * self.lower_fraction).clamp(190., (height - 285.).max(190.)),
        }
    }
}

pub(super) struct Geometry {
    pub below: bool,
    pub context: f32,
    pub tool_width: f32,
    pub scene_width: f32,
    pub tool_height: f32,
}
impl Geometry {
    pub(super) fn inline_context_width(&self) -> f32 {
        (self.scene_width * 0.4).clamp(212., 285.)
    }
    pub(super) fn camera_width(&self) -> f32 {
        if self.below && self.context == 0. {
            self.scene_width - self.inline_context_width() - 5.
        } else {
            self.scene_width
        }
    }
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
pub(super) enum ContextTab {
    #[default]
    Inputs,
    Preview(Tab),
    Inspector,
    Agent,
}

pub(super) struct Dock {
    pub history: Vec<Tab>,
    pages: [[Option<Tab>; tabs::TabGroup::ALL.len()]; 3],
    pub visit_token: std::sync::Arc<()>,
    pub tab_scroll: gpui::ScrollHandle,
    pub context_tab_scroll: gpui::ScrollHandle,
    pub lower_tab_scroll: gpui::ScrollHandle,
    pub extra_tab_scroll: [std::cell::OnceCell<gpui::ScrollHandle>; DockId::CAPACITY],
    pub moving: Option<std::sync::Arc<()>>,
    pub moving_tab: Option<tabs::MovingTab>,
    #[cfg(target_os = "macos")]
    pub tab_drop_strips: tabs::cross_window::Strips,
    pub context: ContextTab,
    pub tree: bool,
    pub scene_focus: bool,
    pub expanded: bool,
    pub split_resize: Option<splits::Resize>,
    // Owned only by the primary window. A tool page must never send lower
    // panel keys to hidden or detached Project/Console content.
    pub asset_row: Option<Tab>,
    pub asset_focus: bool,
    pub asset_column: bool,
    pub asset_visit: std::sync::Arc<()>,
    pub(super) snap: Option<shell::snap::Pin>,
}
impl Default for Dock {
    fn default() -> Self {
        Self {
            history: Default::default(),
            pages: [[None; tabs::TabGroup::ALL.len()]; 3],
            visit_token: Default::default(),
            tab_scroll: Default::default(),
            context_tab_scroll: Default::default(),
            lower_tab_scroll: Default::default(),
            extra_tab_scroll: std::array::from_fn(|_| Default::default()),
            moving: Default::default(),
            moving_tab: Default::default(),
            #[cfg(target_os = "macos")]
            tab_drop_strips: Default::default(),
            context: Default::default(),
            tree: Default::default(),
            scene_focus: Default::default(),
            expanded: Default::default(),
            split_resize: Default::default(),
            asset_row: Default::default(),
            asset_focus: Default::default(),
            asset_column: Default::default(),
            asset_visit: Default::default(),
            snap: Default::default(),
        }
    }
}
impl Dock {
    // Focus callbacks can both run between two paints. A later activation
    // must never make the original drag eligible for a layout write again.
    pub(super) fn cancel_tool_drag(&mut self) -> bool {
        let panel = self.moving.take();
        let tab = self.moving_tab.take();
        panel.is_some() || tab.is_some()
    }

    pub(super) fn cancel_tab_drag_from(&mut self, window: gpui::AnyWindowHandle) -> bool {
        if self.moving_tab.as_ref().is_none_or(|drag| drag.window != window) {
            return false;
        }
        self.moving_tab = None;
        true
    }

    pub(super) fn cancel_main_drag_from(&mut self, window: gpui::AnyWindowHandle) -> bool {
        let canceled_panel = self.moving.take().is_some();
        self.cancel_tab_drag_from(window) || canceled_panel
    }

    #[cfg(test)]
    pub(super) fn show_asset_row(&mut self, tab: Option<Tab>) {
        self.show_asset_placement(tab, false);
    }

    pub(super) fn show_asset_placement(&mut self, tab: Option<Tab>, column: bool) {
        let column = column && tab.is_some();
        if self.asset_row != tab || self.asset_column != column {
            self.asset_column = column;
            // Resizing keeps keyboard ownership on the same visible panel,
            // but a click or lookup painted at the old position must expire.
            self.asset_focus &= tab.is_some() && self.asset_row == tab;
            self.asset_row = tab;
            self.asset_visit = std::sync::Arc::new(());
        }
    }

    pub(super) fn leave_asset_row(&mut self) {
        if self.asset_focus {
            self.asset_focus = false;
            self.asset_visit = std::sync::Arc::new(());
        }
    }

    pub(super) fn remember_page(&mut self, mode: Mode, placement: Placement, tab: Tab) {
        if placement.has_tab(tab) {
            self.pages[mode as usize][placement.tab_group(tab).index()] = Some(tab);
        }
    }

    pub(super) fn remember_visible_pages(&mut self, mode: Mode, placement: Placement) {
        let pages = tabs::TabGroup::ALL.map(|group| self.page(mode, placement, group));
        self.pages[mode as usize] = pages;
    }

    pub(super) fn remembered_pages(
        &self,
        mode: Mode,
        placement: Placement,
    ) -> [Option<Tab>; tabs::TabGroup::ALL.len()] {
        tabs::TabGroup::ALL.map(|group| {
            self.pages[mode as usize][group.index()]
                .filter(|&tab| placement.tab_list(group).has(tab))
        })
    }

    pub(super) fn restore_pages(
        &mut self,
        mode: Mode,
        placement: Placement,
        pages: [Option<Tab>; tabs::TabGroup::ALL.len()],
    ) {
        self.pages[mode as usize] = tabs::TabGroup::ALL.map(|group| {
            pages[group.index()].filter(|&tab| placement.tab_list(group).has(tab))
        });
        self.visit_token = std::sync::Arc::new(());
    }

    pub(super) fn recover_front_tabs(&mut self, previous: &Self, placements: [Placement; 3]) {
        for mode in [Mode::Studio, Mode::Playtest, Mode::Review] {
            let placement = placements[mode as usize];
            self.restore_pages(mode, placement, previous.remembered_pages(mode, placement));
        }
    }

    fn page(&self, mode: Mode, placement: Placement, group: tabs::TabGroup) -> Option<Tab> {
        let tabs = placement.tab_list(group);
        self.pages[mode as usize][group.index()].filter(|&tab| tabs.has(tab))
            .or_else(|| tabs.iter().next())
    }

    // The Inputs / Inspector / Codex stack swaps sides when the active
    // tool moves. Preview only the front page of that particular stack.
    pub(super) fn paired_page(
        &self, mode: Mode, placement: Placement, current: Tab,
    ) -> Option<(tabs::TabGroup, Tab)> {
        use tabs::TabGroup;
        let paired = if placement.tab_group(current) == TabGroup::Context {
            TabGroup::Tool
        } else {
            TabGroup::Context
        };
        let tab = self.page(mode, placement, paired)?;
        (tab != current).then_some((paired, tab))
    }

    pub(super) fn visit(&mut self, tab: Tab) {
        if self.history.first() == Some(&tab) {
            return;
        }
        self.visit_token = std::sync::Arc::new(());
        self.leave_asset_row();
        self.cancel_tool_drag();
        self.history.retain(|old| *old != tab);
        self.history.insert(0, tab);
        self.history.truncate(5);
        self.context = ContextTab::Inputs;
        self.scene_focus = false;
    }
    pub(super) fn select_scene(&mut self) {
        self.scene_focus = true;
        self.leave_asset_row();
        self.context = ContextTab::Inspector;
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paired_preview_follows_the_other_pane_and_never_the_active_page() {
        use tabs::TabGroup;
        let mut placement = Placement::default();
        let mut dock = Dock::default();
        assert_eq!(dock.paired_page(Mode::Studio, placement, Tab::Lighting), None);
        placement.tabs.set(Tab::Materials, true);
        placement.tabs.set(Tab::Music, true);
        placement.context_tabs.set(Tab::Lighting, true);
        let left = Some((TabGroup::Tool, Tab::Materials));
        assert_eq!(dock.paired_page(Mode::Studio, placement, Tab::Lighting), left);
        dock.remember_page(Mode::Studio, placement, Tab::Music);
        assert_eq!(dock.paired_page(Mode::Studio, placement, Tab::Lighting), Some((TabGroup::Tool, Tab::Music)));
        assert_eq!(dock.paired_page(Mode::Review, placement, Tab::Lighting), left);
        assert_eq!(dock.paired_page(Mode::Studio, placement, Tab::Music), Some((TabGroup::Context, Tab::Lighting)));
        placement.forget_tab(Tab::Music);
        assert_eq!(dock.paired_page(Mode::Studio, placement, Tab::Lighting), left);
    }

    #[test]
    fn reconnect_keeps_front_tabs_by_mode_and_group_but_expires_input() {
        use tabs::TabGroup;

        let mut placements = [Placement::default(); 3];
        placements[0].tabs.set(Tab::Lighting, true);
        placements[0].tabs.set(Tab::Materials, true);
        placements[0].context_tabs.set(Tab::Vfx, true);
        placements[1].tabs.set(Tab::Lighting, true);
        let mut previous = Dock::default();
        previous.remember_page(Mode::Studio, placements[0], Tab::Materials);
        previous.remember_page(Mode::Studio, placements[0], Tab::Vfx);
        previous.remember_page(Mode::Playtest, placements[1], Tab::Lighting);
        previous.select_scene();
        placements[0].context_tabs.set(Tab::Vfx, false);

        let mut reconnected = Dock::default();
        reconnected.recover_front_tabs(&previous, placements);
        assert_eq!(
            reconnected.remembered_pages(Mode::Studio, placements[0])[TabGroup::Tool.index()],
            Some(Tab::Materials)
        );
        assert_eq!(
            reconnected.remembered_pages(Mode::Studio, placements[0])[TabGroup::Context.index()],
            None
        );
        assert_eq!(
            reconnected.remembered_pages(Mode::Playtest, placements[1])[TabGroup::Tool.index()],
            Some(Tab::Lighting)
        );
        assert!(!reconnected.scene_focus);
        assert!(!std::sync::Arc::ptr_eq(&previous.visit_token, &reconnected.visit_token));
    }

    #[test]
    fn each_mode_remembers_pinned_pages_and_falls_back_after_a_transfer() {
        use tabs::TabGroup;
        let placement = Placement::default()
            .split_tab(Tab::Lighting, splits::Pane::Scene, splits::Edge::Left, 0.25, false).unwrap()
            .split_tab(Tab::Materials, splits::Pane::Scene, splits::Edge::Right, 0.25, false).unwrap();
        let placement = placement.place_tab(Tab::Materials, TabGroup::EXTRA[0], None).unwrap();
        let mut dock = Dock::default();
        dock.remember_page(Mode::Studio, placement, Tab::Materials);
        assert_eq!(dock.page(Mode::Studio, placement, TabGroup::EXTRA[0]), Some(Tab::Materials));
        assert_eq!(dock.page(Mode::Playtest, placement, TabGroup::EXTRA[0]), Some(Tab::Lighting));

        let moved = placement.place_tab(Tab::Materials, TabGroup::Tool, None).unwrap();
        assert_eq!(dock.page(Mode::Studio, moved, TabGroup::EXTRA[0]), Some(Tab::Lighting));
        assert_eq!(dock.page(Mode::Studio, moved, TabGroup::Tool), Some(Tab::Materials));
    }

    #[test]
    fn tool_row_visit_expires_on_focus_change_close_and_same_tool_reopen() {
        use std::sync::Arc;
        let mut dock = Dock::default();
        dock.show_asset_row(Some(Tab::Lighting));
        dock.asset_focus = true;
        let first = Arc::downgrade(&dock.asset_visit);
        dock.show_asset_row(Some(Tab::Lighting));
        assert!(dock.asset_focus && first.ptr_eq(&Arc::downgrade(&dock.asset_visit)));
        dock.select_scene();
        assert!(!dock.asset_focus && first.upgrade().is_none());
        dock.asset_focus = true;
        let second = Arc::downgrade(&dock.asset_visit);
        dock.show_asset_row(None);
        dock.show_asset_row(Some(Tab::Lighting));
        assert!(!dock.asset_focus && second.upgrade().is_none());
        let third = Arc::downgrade(&dock.asset_visit);
        dock.show_asset_row(Some(Tab::Materials));
        assert!(third.upgrade().is_none());
    }

    #[test]
    fn tool_column_reflow_preserves_focus_but_expires_the_earlier_surface() {
        use std::sync::Arc;
        let mut dock = Dock::default();
        let tab = Some(Tab::Materials);
        dock.show_asset_placement(tab, true);
        dock.asset_focus = true;
        for column in [false, true] {
            let previous = Arc::downgrade(&dock.asset_visit);
            dock.show_asset_placement(tab, column);
            assert!(dock.asset_focus && previous.upgrade().is_none());
            let stable = Arc::downgrade(&dock.asset_visit);
            dock.show_asset_placement(tab, column);
            assert!(stable.ptr_eq(&Arc::downgrade(&dock.asset_visit)));
        }
        dock.show_asset_placement(None, true);
        assert!(!dock.asset_focus && !dock.asset_column);
    }

    #[test]
    fn dock_preserves_scene_and_tool_at_compact_and_wide_sizes() {
        for width in [820., 960., 1180., 1360., 1920., 2560.] {
            for below in [false, true] {
                for side_fraction in [0.3, 0.5, 0.72] {
                    let p = Placement {
                        below,
                        side_fraction,
                        ..Default::default()
                    };
                    let rail = width * 0.19 + 5.;
                    let g = p.measure(width, 740., rail);
                    assert!(g.camera_width() >= 300. && g.tool_width >= 420.);
                    let used =
                        g.scene_width + rail + 5. + if g.below { g.context } else { g.tool_width };
                    assert!((used - width).abs() < 0.01);
                    if width < 900. {
                        assert!(g.below);
                    }
                    assert!(g.tool_height <= 455.);
                }
            }
        }
    }
    #[test]
    fn tabs_are_recent_unique_and_never_transfer_scene_focus_to_another_tool() {
        let mut d = Dock::default();
        d.visit(Tab::Lighting);
        d.select_scene();
        d.visit(Tab::Lighting);
        assert!(d.scene_focus);
        d.visit(Tab::Materials);
        assert!(!d.scene_focus);
        d.visit(Tab::Lighting);
        assert_eq!(d.history, vec![Tab::Lighting, Tab::Materials]);
    }
}

#[cfg(test)]
mod direction_tests {
    use super::*;

    #[test]
    fn old_named_placements_stay_byte_compatible_and_new_ones_roundtrip() {
        let raw = r#"{"below":false,"side_fraction":0.5,"lower_fraction":0.48}"#;
        let mut p: Placement = serde_json::from_str(raw).unwrap();
        assert_eq!(p, Placement::default());
        assert_eq!(serde_json::to_string(&p).unwrap(), raw);
        p.leading = true;
        for vertical in [false, true] {
            p.below = vertical;
            assert_eq!(
                serde_json::from_str::<Placement>(&serde_json::to_string(&p).unwrap()).unwrap(),
                p
            );
        }
    }

    #[test]
    fn leading_and_trailing_resizes_use_the_same_tool_size() {
        for vertical in [false, true] {
            let mut left = Placement {
                leading: true,
                ..Default::default()
            };
            let mut right = Placement::default();
            let start = if vertical { 67. } else { 240. };
            left.resize(vertical, 430. + start, 1000., start);
            right.resize(vertical, if vertical { 545. } else { 570. }, 1000., start);
            assert_eq!(left.side_fraction, right.side_fraction);
            assert_eq!(left.lower_fraction, right.lower_fraction);
            let before = left;
            left.resize(vertical, f32::NAN, 1000., start);
            assert_eq!(left, before);
        }
    }

    #[test]
    fn focus_round_trip_invalidates_a_held_drop_without_closing_the_tab() {
        let mut d = Dock::default();
        d.visit(Tab::Materials);
        let visit = d.visit_token.clone();
        let old = std::sync::Arc::new(());
        d.moving = Some(old.clone());
        assert!(d.cancel_tool_drag());
        assert!(!d.cancel_tool_drag());
        assert!(std::sync::Arc::ptr_eq(&visit, &d.visit_token));
        assert_eq!(d.history.first(), Some(&Tab::Materials));
        d.moving = Some(std::sync::Arc::new(()));
        assert!(!d.moving.as_ref().is_some_and(|live| std::sync::Arc::ptr_eq(live, &old)));
    }

    #[test]
    fn navigation_retires_a_tool_drag_even_on_return_to_the_same_tab() {
        let mut d = Dock::default();
        d.visit(Tab::Materials);
        let visit = d.visit_token.clone();
        d.moving = Some(std::sync::Arc::new(()));
        d.visit(Tab::Lighting);
        d.visit(Tab::Materials);
        assert!(d.moving.is_none() && !std::sync::Arc::ptr_eq(&visit, &d.visit_token));
    }
}
