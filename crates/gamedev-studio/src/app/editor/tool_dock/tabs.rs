//! A saved tool tab carries only a stable router ID. Restoring the layout
//! never opens a project, resumes an operation or restores a transcript.
use super::{splits::{Edge, Pane, Topology}, *};
use crate::app::nav;
use crate::app::editor::dock_id::{self, DockId};
use gpui::{AppContext, Div, Stateful};
use std::sync::Weak;
use studio_core::engine::Studio;
use serde::{Deserializer, Serializer};

#[cfg(target_os = "macos")]
pub(super) mod cross_window;

// Every fixed destination except Home can be pinned. Agent lanes remain
// transient and are outside the fixed router inventory.
const TAB_CAPACITY: usize = DockId::CAPACITY;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app::editor) struct Tabs([Option<Tab>; TAB_CAPACITY]);

impl Default for Tabs {
    fn default() -> Self {
        Self([None; TAB_CAPACITY])
    }
}

impl Tabs {
    pub(in crate::app::editor) fn iter(&self) -> impl Iterator<Item = Tab> + '_ {
        self.0.iter().copied().flatten()
    }
    pub(in crate::app::editor) fn is_empty(&self) -> bool {
        self.0[0].is_none()
    }
    /// Cycle only through tabs that can share the current Scene. A saved
    /// full-width Review remains directly reachable through its own button.
    fn cycle(self, tab: Tab, next: bool, review_with_scene: bool) -> Option<(Tab, usize)> {
        let from = self.iter().position(|t| t == tab)?;
        let count = self.iter().count();
        (1..count).find_map(|distance| {
            let offset = if next { distance } else { count - distance };
            let index = (from + offset) % count;
            let target = self.0[index]?;
            (target != Tab::Review || review_with_scene).then_some((target, index))
        })
    }
    fn adjacent(&self, tab: Tab, right: bool) -> Option<usize> {
        let at = self.iter().position(|v| v == tab)?;
        let to = if right {
            at.checked_add(1)?
        } else {
            at.checked_sub(1)?
        };
        self.0.get(to)?.map(|_| to)
    }
    /// Place an already saved tab at its final zero-based position. No
    /// insertion, eviction, routing or mutation on an invalid destination.
    pub(in crate::app::editor) fn move_to(&mut self, tab: Tab, destination: usize) -> bool {
        let Some(current) = self.0.iter().position(|t| *t == Some(tab)) else {
            return false;
        };
        if current == destination || !matches!(self.0.get(destination), Some(Some(_))) {
            return false;
        }
        if current < destination {
            self.0[current..=destination].rotate_left(1);
        } else {
            self.0[destination..=current].rotate_right(1);
        }
        true
    }
    pub(in crate::app::editor) fn has(&self, tab: Tab) -> bool {
        self.0.contains(&Some(tab))
    }
    pub(in crate::app::editor) fn can_add(&self, tab: Tab) -> bool {
        !matches!(tab, Tab::Home | Tab::Lane(_)) && !self.has(tab) && self.0.contains(&None)
    }
    pub(in crate::app::editor) fn set(&mut self, tab: Tab, keep: bool) -> bool {
        if keep && self.can_add(tab) {
            if let Some(slot) = self.0.iter_mut().find(|t| t.is_none()) {
                *slot = Some(tab);
                return true;
            }
        } else if !keep {
            if let Some(i) = self.0.iter().position(|v| *v == Some(tab)) {
                self.0[i..].rotate_left(1);
                *self.0.last_mut().unwrap() = None;
                return true;
            }
        }
        false
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(in crate::app::editor) enum TabGroup {
    Tool,
    Context,
    Lower,
    Extra(DockId),
}

impl TabGroup {

    pub(in crate::app::editor) const BASE: [Self; 3] = [Self::Tool, Self::Context, Self::Lower];
    pub(in crate::app::editor) const EXTRA: [Self; DockId::CAPACITY] = {
        let mut extra = [Self::Tool; DockId::CAPACITY];
        let mut i = 0;
        while i < extra.len() {
            extra[i] = Self::Extra(DockId::at(i));
            i += 1;
        }
        extra
    };
    pub(in crate::app::editor) const ALL: [Self; 3 + DockId::CAPACITY] = {
        let mut all = [Self::Tool; 3 + DockId::CAPACITY];
        all[1] = Self::Context;
        all[2] = Self::Lower;
        let mut i = 0;
        while i < Self::EXTRA.len() {
            all[3 + i] = Self::EXTRA[i];
            i += 1;
        }
        all
    };

    pub(in crate::app::editor) const fn index(self) -> usize {
        match self {
            Self::Tool => 0,
            Self::Context => 1,
            Self::Lower => 2,
            Self::Extra(id) => 3 + id.index(),
        }
    }

    pub(in crate::app::editor) fn extra(self) -> bool {
        matches!(self, Self::Extra(_))
    }

    fn extra_index(self) -> usize {
        match self {
            Self::Extra(id) => id.index(),
            _ => unreachable!("the built-in docks have separate slots"),
        }
    }

    pub(in crate::app::editor) fn label(self) -> &'static str {
        match self {
            Self::Tool => "Tool dock",
            Self::Context => "Context dock",
            Self::Lower => "Lower dock",
            Self::Extra(id) => &id.names().label,
        }
    }

    fn list(self, placement: &Placement) -> Tabs {
        match self {
            Self::Tool => placement.tabs,
            Self::Context => placement.context_tabs,
            Self::Lower => placement.lower_tabs,
            extra => placement.extra_tabs.tabs(extra.extra_index()),
        }
    }

    fn edit(self, placement: &mut Placement, modify: impl FnOnce(&mut Tabs) -> bool) -> bool {
        match self {
            Self::Tool => modify(&mut placement.tabs),
            Self::Context => modify(&mut placement.context_tabs),
            Self::Lower => modify(&mut placement.lower_tabs),
            extra => {
                let index = extra.extra_index();
                let mut tabs = placement.extra_tabs.tabs(index);
                modify(&mut tabs) && placement.extra_tabs.replace(index, tabs)
            }
        }
    }

    fn scroll(self, dock: &Dock) -> &gpui::ScrollHandle {
        match self {
            Self::Tool => &dock.tab_scroll,
            Self::Context => &dock.context_tab_scroll,
            Self::Lower => &dock.lower_tab_scroll,
            extra => dock.extra_tab_scroll[extra.extra_index()].get_or_init(Default::default),
        }
    }

    fn drop_id(self) -> &'static str {
        match self {
            Self::Tool => "dock-tabs-tool-drop",
            Self::Context => "dock-tabs-context-drop",
            Self::Lower => "dock-tabs-lower-drop",
            Self::Extra(id) => &id.names().drop_id,
        }
    }
}

/// At most one dock can own each pinnable route. Use one bounded table for
/// the extra docks so the footprint scales with routes, not routes × docks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct ExtraTabs([Option<(u8, Tab)>; TAB_CAPACITY]);

impl Default for ExtraTabs {
    fn default() -> Self {
        Self([None; TAB_CAPACITY])
    }
}

impl ExtraTabs {
    pub(super) fn is_empty(&self) -> bool {
        self.0[0].is_none()
    }

    fn entries(&self) -> impl Iterator<Item = (u8, Tab)> + '_ {
        self.0.iter().copied().take_while(Option::is_some).flatten()
    }

    pub(super) fn tabs(&self, index: usize) -> Tabs {
        let mut tabs = Tabs::default();
        for (slot, (_, tab)) in tabs.0.iter_mut().zip(self.entries().filter(|(dock, _)| usize::from(*dock) == index)) {
            *slot = Some(tab);
        }
        tabs
    }

    fn replace(&mut self, index: usize, tabs: Tabs) -> bool {
        let index = index as u8;
        let original = *self;
        let before = original.entries().filter(|(dock, _)| *dock < index);
        let after = original.entries().filter(|(dock, _)| *dock > index);
        let mut updated = Self::default();
        let mut entries = before.chain(tabs.iter().map(|tab| (index, tab))).chain(after);
        for slot in &mut updated.0 {
            *slot = entries.next();
        }
        if entries.next().is_some() {
            return false;
        }
        *self = updated;
        true
    }
}

impl Serialize for ExtraTabs {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let length = self.entries().last().map_or(0, |(id, _)| usize::from(id) + 1)
            .max(DockId::LEGACY_COUNT);
        serializer.collect_seq((0..length).map(|i| self.tabs(i)))
    }
}

impl<'de> Deserialize<'de> for ExtraTabs {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let groups: [Tabs; DockId::CAPACITY] = dock_id::read_slots(deserializer, DockId::LEGACY_COUNT)?;
        let mut extra = Self::default();
        for (index, tabs) in groups.into_iter().enumerate() {
            if !tabs.is_empty() && !extra.replace(index, tabs) {
                return Err(serde::de::Error::custom("Too many tabs in the extra docks"));
            }
        }
        Ok(extra)
    }
}

pub(super) fn serialize_optional_tab<S: Serializer>(tab: &Option<Tab>, serializer: S) -> Result<S::Ok, S::Error> {
    tab.map(|tab| nav::meta(tab).id).serialize(serializer)
}

pub(super) fn deserialize_optional_tab<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Tab>, D::Error> {
    Option::<String>::deserialize(deserializer)?.map(|id| {
        nav::parse(&id).ok_or_else(|| serde::de::Error::custom("Unknown floating tool tab"))
    }).transpose()
}

impl Placement {
    pub(super) fn floating_tab(&self, tab: Tab) -> bool {
        let group = self.tab_group(tab);
        group.extra() && self.floating_tools[group.extra_index()].is_some()
    }

    pub(in crate::app::editor) fn remember_floating_tab(&mut self, tab: Tab) -> bool {
        if self.active_floating_tool == Some(tab) || !self.floating_tab(tab) {
            return false;
        }
        self.active_floating_tool = Some(tab);
        true
    }

    pub(in crate::app::editor) fn forget_closed_floating_tab(&mut self) {
        self.active_floating_tool = self.active_floating_tool.filter(|&tab| self.floating_tab(tab));
    }

    pub(in crate::app::editor) fn restored_floating_tab(&self) -> Option<Tab> {
        self.active_floating_tool.or_else(|| {
            self.floating_tools.iter().enumerate()
                .find_map(|(index, place)| place.as_ref().and_then(|_| self.extra_tabs.tabs(index).iter().next()))
        })
    }

    pub(in crate::app::editor) fn extra_groups(&self) -> u128 {
        self.extra_tabs.entries().fold(0, |bits, (index, _)| {
            bits | Pane::Extra(DockId::at(usize::from(index))).bit()
        })
    }

    pub(super) fn valid_tab_groups(&self) -> bool {
        let mut seen = [false; nav::ALL.len()];
        let tabs = self.tabs.iter()
            .chain(self.context_tabs.iter())
            .chain(self.lower_tabs.iter())
            .chain(self.extra_tabs.entries().map(|(_, tab)| tab));
        tabs.into_iter().all(|tab| {
            nav::ALL.iter().position(|&route| route == tab)
                .is_some_and(|index| !std::mem::replace(&mut seen[index], true))
        })
    }

    pub(in crate::app::editor) fn split_tab(
        mut self, tab: Tab, anchor: Pane, edge: Edge, lower_fraction: f32, under_tool: bool,
    ) -> Option<Self> {
        let source = self.tab_group(tab);
        if source.extra() && source.list(&self).iter().count() == 1 {
            let pane = Pane::from(source);
            if pane == anchor {
                return None;
            }
            // A lone tab already owns its pane. Keep its identity and move the
            // pane, including when every custom group is occupied.
            if !self.floating_tab(tab) {
                self.topology = Some(self.topology?.move_pane(pane, anchor, edge)?);
                return self.valid().then_some(self);
            }
        }
        let occupied = self.extra_groups();
        let group = TabGroup::EXTRA.into_iter()
            .find(|&group| occupied & Pane::from(group).bit() == 0)?;
        let tree = self.topology.unwrap_or_else(|| Topology::automatic(self, lower_fraction, under_tool));
        self.topology = Some(tree.add_group(group.into(), anchor, edge)?);
        if self.has_tab(tab) {
            self = self.place_tab(tab, group, None)?;
        } else if !group.edit(&mut self, |tabs| tabs.set(tab, true)) {
            return None;
        }
        self.valid().then_some(self)
    }

    pub(super) fn prune_group(&mut self, group: TabGroup) {
        if group.extra() && group.list(self).is_empty() {
            self.topology = self.topology.and_then(|tree| tree.remove_group(group.into()));
            self.floating_tools[group.extra_index()] = None;
        }
    }

    pub(in crate::app::editor) fn tab_group(&self, tab: Tab) -> TabGroup {
        self.saved_tab_group(tab).unwrap_or(TabGroup::Tool)
    }

    fn saved_tab_group(&self, tab: Tab) -> Option<TabGroup> {
        TabGroup::BASE.into_iter().find(|group| group.list(self).has(tab))
            .or_else(|| self.extra_tabs.entries().find_map(|(index, saved)| {
                (saved == tab).then(|| TabGroup::Extra(DockId::at(usize::from(index))))
            }))
    }

    pub(in crate::app::editor) fn tab_list(&self, group: TabGroup) -> Tabs {
        group.list(self)
    }

    pub(in crate::app::editor) fn place_tab(&self, tab: Tab, group: TabGroup, index: Option<usize>) -> Option<Self> {
        DropTarget { group, index }.apply(*self, tab, self.tab_group(tab)).map(|(placement, _)| placement)
    }

    pub(in crate::app::editor) fn has_tab(&self, tab: Tab) -> bool {
        self.saved_tab_group(tab).is_some()
    }

    pub(in crate::app::editor) fn forget_tab(&mut self, tab: Tab) -> bool {
        let group = self.tab_group(tab);
        if !group.edit(self, |tabs| tabs.set(tab, false)) {
            return false;
        }
        self.prune_group(group);
        self.forget_closed_floating_tab();
        true
    }

    pub(in crate::app::editor) fn can_keep_tab(&self, tab: Tab) -> bool {
        !self.has_tab(tab) && self.tabs.can_add(tab)
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct DropTarget {
    group: TabGroup,
    index: Option<usize>,
}

impl DropTarget {
    // Calculate a complete replacement before removing anything from the source.
    fn apply(self, mut placement: Placement, tab: Tab, from: TabGroup) -> Option<(Placement, usize)> {
        if !from.list(&placement).has(tab)
            || (self.group.extra() && !Pane::from(self.group).present_in_tree(placement.topology))
        {
            return None;
        }
        let target = self.group.list(&placement);
        if from == self.group {
            let to = self.index?;
            return self.group.edit(&mut placement, |tabs| tabs.move_to(tab, to)).then_some((placement, to));
        }
        if !target.can_add(tab) {
            return None;
        }
        let end = target.iter().count();
        let to = self.index.unwrap_or(end);
        if to > end {
            return None;
        }
        if !from.edit(&mut placement, |tabs| tabs.set(tab, false))
            || !self.group.edit(&mut placement, |tabs| {
                tabs.set(tab, true) && (to == end || tabs.move_to(tab, to))
            })
        {
            return None;
        }
        placement.prune_group(from);
        placement.forget_closed_floating_tab();
        Some((placement, to))
    }
}

impl Dock {
    fn owns_tab(&self, tab: Tab) -> bool {
        // Side-pane visibility is independent of actual GPUI text focus.
        self.history.first() == Some(&tab) && self.moving.is_none() && self.moving_tab.is_none() && !self.scene_focus && !self.asset_focus
    }
    fn adjacent_tool(&self, tabs: Tabs, tab: Tab, right: bool) -> Option<usize> {
        self.owns_tab(tab)
            .then(|| tabs.adjacent(tab, right))
            .flatten()
    }
    fn target(
        &self,
        layouts: &layout::Layouts,
        mode: Mode,
        tab: Tab,
        command: Command,
        review_with_scene: bool,
    ) -> Option<(Tab, usize)> {
        if mode != layouts.active || tab == Tab::Review && !review_with_scene {
            return None;
        }
        let placement = &layouts.tools[mode as usize];
        let tabs = placement.tab_group(tab).list(placement);
        match command {
            Command::SwitchToolTab(next) if self.owns_tab(tab) => {
                tabs.cycle(tab, next, review_with_scene)
            }
            Command::MoveToolTab(right) => self.adjacent_tool(tabs, tab, right).map(|to| (tab, to)),
            _ => None,
        }
    }
}

impl StudioApp {
    // Palette eligibility is separate from dispatch, which checks the
    // current route's owning window and focus.
    pub(in crate::app) fn tool_tab_destination(&self, command: Command) -> Option<(Tab, usize)> {
        let e = &self.editor;
        if !self.editor_visible()
            || self.tab == Tab::Home
            || self.diff_review.is_some()
            || self.build_picker_open()
            || e.capture
            || e.drag.is_some()
            || e.camera_drag.is_some()
            || e.resizing.is_some()
            || e.delete_review.is_some()
            || e.components.field_open()
        {
            return None;
        }
        e.dock
            .target(&e.layouts, e.mode, self.tab, command, e.review_with_scene())
    }

    fn tool_tab_window(&self) -> Option<gpui::AnyWindowHandle> {
        let e = &self.editor;
        Group::tool(e.layouts.tools[e.mode as usize].tab_group(self.tab))
            .and_then(|group| e.windows.panes[group.index()].as_ref()
                .filter(|pane| e.owns_pane(group, pane.handle)).map(|pane| pane.handle))
            .or(e.windows.main)
    }

    pub(in crate::app::editor) fn tool_tab_focused(&self, w: &Window, command: Command) -> bool {
        w.is_window_active()
            && self.tool_tab_window() == Some(w.window_handle())
            && self.pane_focus(w).is_focused(w)
            && self.editor_unobstructed()
            && self.tool_tab_destination(command).is_some()
    }

    pub(in crate::app::editor) fn apply_tool_tab_command(
        &mut self,
        command: Command,
        cx: &mut Context<Self>,
    ) {
        if !self.editor_unobstructed()
            || !self.tool_tab_window().is_some_and(|handle| Some(handle) == cx.active_window())
        {
            return;
        }
        let Some((target, to)) = self.tool_tab_destination(command) else {
            return;
        };
        if matches!(command, Command::SwitchToolTab(_)) {
            // Reuse normal navigation, including the outgoing tool cleanup.
            // A visit must never edit the saved order or replace layout Undo.
            self.editor_command(Command::Page(target), cx);
            if self.tab == target {
                let e = &self.editor;
                e.layouts.tools[e.mode as usize].tab_group(target).scroll(&e.dock).scroll_to_item(to);
            }
            return;
        }
        let e = &mut self.editor;
        let placement = &mut e.layouts.tools[e.mode as usize];
        let group = placement.tab_group(self.tab);
        if group.edit(placement, |tabs| tabs.move_to(self.tab, to)) {
            group.scroll(&e.dock).scroll_to_item(to);
            // Layout-only Undo owns the prior order. No tool navigation,
            // window geometry, Scene focus or Unity history is changed.
            e.save_layout();
            cx.notify();
        }
    }
}

impl Serialize for Tabs {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_seq(self.iter().map(|tab| nav::meta(tab).id))
    }
}
impl<'de> Deserialize<'de> for Tabs {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let ids = Vec::<String>::deserialize(d)?;
        let mut out = Self::default();
        for id in ids {
            if !nav::parse(&id).is_some_and(|t| out.set(t, true)) {
                return Err(serde::de::Error::custom(
                    "Invalid, duplicate or excess tool tab",
                ));
            }
        }
        Ok(out)
    }
}

pub(in crate::app::editor) fn strip(
    e: &Editor,
    current: Tab,
    group: TabGroup,
    accepts_tabs: bool,
    w: &Window,
    owner: Option<Arc<Studio>>,
    cx: &Context<StudioApp>,
) -> Option<gpui::AnyElement> {
    let mode = e.mode;
    let placement = e.layouts.tools[mode as usize];
    let tabs = group.list(&placement);
    let paired = e.dock.paired_page(mode, placement, current)
        .filter(|(pane, _)| *pane == group && current != Tab::Review);
    let front = if let Some((_, tab)) = paired {
        (e.dock.context == ContextTab::Preview(tab)).then_some(tab)
    } else {
        (group == TabGroup::Tool || group.extra())
            .then(|| e.dock.page(mode, placement, group)).flatten()
    };
    let offer_move = e.dock.moving_tab.as_ref().is_some_and(|moving| {
        accepts_tabs && moving.group != group && tabs.0.contains(&None)
    });
    if tabs.is_empty() && !offer_move {
        return None;
    }
    let mut row = shell::row()
        .id(group.drop_id())
        .flex_1()
        .min_w_0()
        .track_scroll(group.scroll(&e.dock))
        .overflow_x_scroll();
    #[cfg(target_os = "macos")]
    let painted = cross_window::PaintedStrip::register(e, w, group, accepts_tabs);
    for (index, tab) in tabs.iter().enumerate() {
        let measure = |button: gpui::Stateful<gpui::Div>, _remove: bool| {
            #[cfg(debug_assertions)]
            if let Some(key) = match (tab, _remove) {
                (Tab::Lighting, false) => Some("layout-open-lighting"),
                (Tab::Lighting, true) => Some("layout-forget-lighting"),
                (Tab::Materials, false) => Some("layout-open-materials"),
                (Tab::Materials, true) => Some("layout-forget-materials"),
                (Tab::Vfx, false) => Some("layout-open-vfx"),
                (Tab::Vfx, true) => Some("layout-forget-vfx"),
                _ => None,
            } {
                return button.relative().children(super::edges::mark(e, key));
            }
            button
        };
        let visit = Arc::downgrade(&e.dock.visit_token);
        let remove = visit.clone();
        let id = nav::meta(tab).id;
        row = row.child(
            shell::row()
                .flex_none()
                .gap_0()
                .rounded_md()
                .when(current == tab, |d| d.bg(rgb(0x274573)))
                .when(current != tab && front == Some(tab), |d| d.bg(rgb(0x1e314d)))
                .child(
                    div()
                        .id(SharedString::from(format!("layout-open-{id}")))
                        .map(|button| measure(button, false))
                        .px_2()
                        .py_1()
                        .cursor_pointer()
                        .child(routes::title(tab))
                        .when(current == tab, |button| {
                            let labels = [
                                Command::SwitchToolTab(false),
                                Command::SwitchToolTab(true),
                                Command::MoveToolTab(false),
                                Command::MoveToolTab(true),
                            ]
                            .into_iter()
                            .filter(|cmd| {
                                e.dock
                                    .target(&e.layouts, mode, tab, *cmd, e.review_with_scene())
                                    .is_some()
                            })
                            .map(shortcuts::label)
                            .collect::<Vec<_>>();
                            button.when(!labels.is_empty(), |b| {
                                b.tooltip(crate::app::perf::tip(labels.join("\n")))
                            })
                        })
                        .map(|button| {
                            TabDrag {
                                tab,
                                group,
                                mode,
                                placement,
                                layouts: e.layouts,
                                window: w.window_handle(),
                                size: w.viewport_size(),
                                visit: Arc::downgrade(&e.dock.visit_token),
                                owner: owner.as_ref().map(Arc::downgrade),
                                token: Arc::new(()),
                            }
                            .bind(button, cx)
                        })
                        .map(|button| {
                            let target = DropTarget { group, index: Some(index) };
                            #[cfg(target_os = "macos")]
                            let button = painted.decorate(button, target, e);
                            drop_on(button, target, accepts_tabs, cx)
                        })
                        .hover(|d| d.bg(rgb(0x37527a)))
                        .on_click(cx.listener(move |app, _, w, cx| {
                            if app.editor.dock.moving_tab.is_some() || !valid(app, w, cx, mode, placement, &visit, group) {
                                return;
                            }
                            w.focus(&app.pane_focus(w), cx);
                            if app.tab != tab {
                                app.editor_command(Command::Page(tab), cx);
                            } else {
                                app.editor.dock.scene_focus = false;
                                cx.notify();
                            }
                        })),
                )
                .child(
                    div()
                        .id(SharedString::from(format!("layout-forget-{id}")))
                        .map(|button| measure(button, true))
                        .cursor_pointer()
                        .px_2()
                        .py_1()
                        .child("×")
                        .tooltip(crate::app::perf::tip("Remove this tab from the layout"))
                        .hover(|d| d.bg(rgb(0x4a5465)))
                        .on_click(cx.listener(move |app, _, w, cx| {
                            if app.editor.dock.moving_tab.is_some() || !valid(app, w, cx, mode, placement, &remove, group) {
                                return;
                            }
                            let e = &mut app.editor;
                            if e.layouts.tools[mode as usize].forget_tab(tab) {
                                e.save_layout();
                                cx.notify();
                            }
                        })),
                ),
        );
    }
    let mut strip = shell::strip().id(("dock-tab-strip", group.index())).child(row);
    if let Some((_, tab)) = paired.filter(|_| e.dock.moving_tab.is_none() && e.dock.moving.is_none()) {
        let visit = Arc::downgrade(&e.dock.visit_token);
        let shown = front == Some(tab);
        let button = div().id(("paired-preview", group.index())).tab_index(0)
            .flex_none().px_2().py_1().rounded_md().cursor_pointer()
            .text_color(rgb(0xacc8ff)).hover(|d| d.bg(rgb(0x354868)))
            .focus(|d| d.bg(rgb(0x2858c9)))
            .child(if shown { "Hide preview" } else { "Preview" })
            .tooltip(crate::app::perf::tip(format!(
                "Toggle {} preview while keeping {} open", routes::title(tab), routes::title(current)
            )))
            .on_click(cx.listener(move |app, _, w, cx| {
                let e = &app.editor;
                if !valid(app, w, cx, mode, placement, &visit, group)
                    || app.tab != current || e.dock.moving_tab.is_some() || e.capture
                    || e.resizing.is_some() || e.drag.is_some() || e.camera_drag.is_some()
                    || e.dock.paired_page(mode, placement, current) != Some((group, tab))
                    || (e.dock.context == ContextTab::Preview(tab)) != shown
                {
                    return;
                }
                w.focus(&app.pane_focus(w), cx);
                let dock = &mut app.editor.dock;
                dock.leave_asset_row();
                dock.scene_focus = false;
                dock.context = if shown { ContextTab::Inputs } else { ContextTab::Preview(tab) };
                cx.notify();
            }));
        #[cfg(debug_assertions)]
        let button = button.relative().children(super::edges::mark(e, "paired-preview-switch"));
        strip = strip.child(button);
    }
    if offer_move {
        let label = format!("Drop in {}", group.label());
        let target = div()
            .id(group.drop_id())
            .relative()
            .flex_none()
            .px_2()
            .py_1()
            .rounded_md()
            .bg(rgb(0x192a43))
            .text_color(rgb(0xb8d6ff))
            .child(label)
            .children(super::edges::mark(e, group.drop_id()));
        let append = DropTarget { group, index: None };
        #[cfg(target_os = "macos")]
        let target = painted.decorate(target, append, e);
        strip = strip.child(drop_on(target, append, true, cx));
    }
    #[cfg(target_os = "macos")]
    let strip = cross_window::capture(strip, group, painted, cx);
    Some(strip.into_any_element())
}

pub(in crate::app::editor) struct MovingTab {
    token: Arc<()>,
    group: TabGroup,
    tab: Tab,
    pub(super) window: gpui::AnyWindowHandle,
    #[cfg(target_os = "macos")]
    source: TabDrag,
    #[cfg(target_os = "macos")]
    cross_target: Option<cross_window::Destination>,
}

#[derive(Clone)]
struct TabDrag {
    tab: Tab,
    group: TabGroup,
    mode: Mode,
    placement: Placement,
    layouts: layout::Layouts,
    window: gpui::AnyWindowHandle,
    size: gpui::Size<gpui::Pixels>,
    visit: Weak<()>,
    owner: Option<Weak<Studio>>,
    token: Arc<()>,
}

impl TabDrag {
    fn current(&self, app: &StudioApp, w: &Window, cx: &gpui::App) -> bool {
        self.window == w.window_handle()
            && self.size == w.viewport_size()
            && self.layouts == app.editor.layouts
            && valid(app, w, cx, self.mode, self.placement, &self.visit, self.group)
            && match (&self.owner, app.backend.studio()) {
                (None, None) => true,
                (Some(old), Some(now)) => old.ptr_eq(&Arc::downgrade(&now)),
                _ => false,
            }
    }

    fn owns_drop(&self, app: &StudioApp, w: &Window, cx: &gpui::App) -> bool {
        self.captured(app, w, cx)
            && {
                #[cfg(target_os = "macos")]
                { cross_window::under_pointer(w, w.mouse_position()) }
                #[cfg(not(target_os = "macos"))]
                { true }
            }
    }

    fn captured(&self, app: &StudioApp, w: &Window, cx: &gpui::App) -> bool {
        self.current(app, w, cx) && app.pane_focus(w).is_focused(w)
            && app.editor.dock.moving_tab.as_ref().is_some_and(|moving| Arc::ptr_eq(&moving.token, &self.token))
    }

    fn bind(self, button: Stateful<Div>, cx: &Context<StudioApp>) -> Stateful<Div> {
        let app = cx.weak_entity();
        button.on_drag(self, move |source, _, w, cx| {
                let app = app.clone();
                let token = source.token.clone();
                let started = app.update(cx, |s, cx| {
                    if !source.current(s, w, cx) {
                        tracing::debug!(target: "mags_tab_drag", group = ?source.group, "Rejected stale drag start");
                        return false;
                    }
                    tracing::debug!(target: "mags_tab_drag", group = ?source.group, "Started dock tab drag");
                    let focus = s.pane_focus(w);
                    w.focus(&focus, cx);
                    if focus.is_focused(w) {
                        s.editor.release();
                        s.editor.dock.scene_focus = false;
                        s.editor.dock.leave_asset_row();
                        s.editor.dock.moving_tab = Some(MovingTab {
                            token: token.clone(), group: source.group, tab: source.tab, window: source.window,
                            #[cfg(target_os = "macos")]
                            source: source.clone(),
                            #[cfg(target_os = "macos")]
                            cross_target: None,
                        });
                        cx.notify();
                        return true;
                    }
                    false
                }).unwrap_or(false);
                #[cfg(target_os = "macos")]
                let lifted = if started {
                    cross_window::lift_destinations(&app, source, cx)
                } else {
                    Vec::new()
                };
                #[cfg(not(target_os = "macos"))]
                let _ = started;
                cx.new(move |cx| {
                    cx.on_release(move |_, cx| {
                        #[cfg(target_os = "macos")]
                        cross_window::restore_levels(lifted, cx);
                        let _ = app.update(cx, |s, cx| {
                            if s.editor.dock.moving_tab.as_ref().is_some_and(|moving| Arc::ptr_eq(&moving.token, &token)) {
                                s.editor.dock.moving_tab = None;
                                cx.notify();
                            }
                        });
                    }).detach();
                    super::edges::Preview
                })
            })
    }
}

fn drop_on(
    button: Stateful<Div>,
    target: DropTarget,
    accepts_tabs: bool,
    cx: &Context<StudioApp>,
) -> Stateful<Div> {
    button
        .drag_over::<TabDrag>(move |style, source, w, _| {
            if source.window == w.window_handle()
                && (accepts_tabs || source.group == target.group)
                && target.apply(source.placement, source.tab, source.group).is_some()
            {
                style.bg(rgb(0x2858c9)).text_color(rgb(0xffffff))
            } else {
                style
            }
        })
        .on_drop(cx.listener(move |app, source: &TabDrag, w, cx| {
            if (!accepts_tabs && source.group != target.group)
                || !source.owns_drop(app, w, cx)
            {
                return;
            }
            apply_drop(app, source, target, cx);
        }))
}

fn apply_drop(
    app: &mut StudioApp,
    source: &TabDrag,
    target: DropTarget,
    cx: &mut Context<StudioApp>,
) -> bool {
    let Some((updated, index)) = target.apply(source.placement, source.tab, source.group) else {
        return false;
    };
    commit_drop(app, source, updated, index, cx);
    true
}

fn commit_drop(
    app: &mut StudioApp,
    source: &TabDrag,
    mut updated: Placement,
    index: usize,
    cx: &mut Context<StudioApp>,
) {
    let active = app.tab == source.tab;
    if active {
        updated.remember_floating_tab(source.tab);
    }
    let e = &mut app.editor;
    // Retain each dock's visible page if it survives the move. A restored
    // layout can represent that page implicitly as the first tab.
    e.dock.remember_visible_pages(e.mode, source.placement);
    e.dock.moving_tab = None;
    e.layouts.tools[e.mode as usize] = updated;
    updated.tab_group(source.tab).scroll(&e.dock).scroll_to_item(index);
    if active {
        e.save_tab_drop(source.tab);
    } else {
        e.save_layout();
    }
    cx.notify();
}

/// Reserve edge targets away from the tab strip. Every target previews a fit
/// against the same workspace bounds used when the new tree is rendered.
pub(in crate::app::editor) fn split_targets(
    e: &Editor,
    anchor: Pane,
    lower: bool,
    floating_panes: u128,
    width: f32,
    height: f32,
    cx: &Context<StudioApp>,
) -> Option<Div> {
    let moving = e.dock.moving_tab.as_ref()?;
    let placement = e.layouts.tools[e.mode as usize];
    let targets = Edge::ALL.into_iter().filter_map(|edge| {
        let updated = placement.split_tab(moving.tab, anchor, edge, e.bottom, e.dock.asset_column)?;
        updated.topology?.view_without(lower, floating_panes)?.fit(width, height)?;
        let token = moving.token.clone();
        let (label, marker) = match edge {
            Edge::Left => ("←", "tab-split-scene-left"),
            Edge::Right => ("→", "tab-split-scene-right"),
            Edge::Above => ("Split above", "tab-split-scene-above"),
            Edge::Below => ("Split below", "tab-split-scene-below"),
        };
        let target = div().id(("dock-tab-split", (anchor.index()) * Edge::ALL.len() + edge as usize))
            .flex().absolute().items_center().justify_center()
            .border_1().border_color(rgb(0x597dbb)).rounded_md()
            .bg(gpui::rgba(0x193150a8)).text_color(rgb(0xe4eeff))
            .text_xs().child(label)
            .when(anchor == Pane::Scene, |d| d.children(super::edges::mark(e, marker)));
        let target = match edge {
            Edge::Left => target.left_1().top(px(74.)).bottom(px(42.)).w(px(32.)),
            Edge::Right => target.right_1().top(px(74.)).bottom(px(42.)).w(px(32.)),
            Edge::Above => target.left(px(42.)).right(px(42.)).top(px(36.)).h(px(26.)),
            Edge::Below => target.left(px(42.)).right(px(42.)).bottom_1().h(px(26.)),
        };
        Some(target
            .drag_over::<TabDrag>(|style, _, _, _| style.bg(rgb(0x2858c9)))
            .on_drop(cx.listener(move |app, source: &TabDrag, w, cx| {
                if !Arc::ptr_eq(&token, &source.token) || !source.owns_drop(app, w, cx) {
                    return;
                }
                commit_drop(app, source, updated, 0, cx);
            })))
    }).collect::<Vec<_>>();
    (!targets.is_empty()).then(|| div().absolute().inset_0().children(targets))
}

fn valid(
    app: &StudioApp,
    w: &Window,
    cx: &gpui::App,
    mode: Mode,
    placement: Placement,
    visit: &std::sync::Weak<()>,
    group: TabGroup,
) -> bool {
    let e = &app.editor;
    w.is_window_active()
        && cx.active_window() == Some(w.window_handle())
        && (e.windows.main == Some(w.window_handle())
            || Group::tool(group).is_some_and(|owner| e.owns_pane(owner, w.window_handle())))
        && app.editor_unobstructed()
        && e.mode == mode
        && e.layouts.tools[mode as usize] == placement
        && e.dock.moving.is_none()
        && visit.ptr_eq(&Arc::downgrade(&e.dock.visit_token))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lower_dock_moves_are_exclusive_and_survive_layout_serialization() {
        let mut start = Placement::default();
        assert!(start.tabs.set(Tab::Lighting, true));
        assert!(start.context_tabs.set(Tab::Materials, true));
        let lower = start.place_tab(Tab::Lighting, TabGroup::Lower, None).unwrap();
        assert!(lower.valid());
        assert_eq!(lower.tab_group(Tab::Lighting), TabGroup::Lower);
        assert!(!lower.can_keep_tab(Tab::Lighting));
        assert!(lower.tabs.is_empty());
        let encoded = serde_json::to_value(lower).unwrap();
        assert_eq!(encoded["lowerTabs"], serde_json::json!(["lighting"]));
        let restored: Placement = serde_json::from_value(encoded).unwrap();
        assert_eq!(restored, lower);

        let context = restored.place_tab(Tab::Lighting, TabGroup::Context, Some(0)).unwrap();
        assert!(context.lower_tabs.is_empty());
        assert!(context.context_tabs.iter().eq([Tab::Lighting, Tab::Materials]));
        assert_eq!(context.place_tab(Tab::Lighting, TabGroup::Tool, None), Some(start));

        let mut invalid = lower;
        assert!(invalid.context_tabs.set(Tab::Lighting, true));
        assert!(!invalid.valid());
        let old: Placement = serde_json::from_value(serde_json::to_value(start).unwrap()).unwrap();
        assert!(old.lower_tabs.is_empty());
    }

    #[test]
    fn cross_dock_move_preserves_tabs_in_a_populated_destination() {
        let mut original = Placement::default();
        original.tabs.set(Tab::Lighting, true);
        original.tabs.set(Tab::Materials, true);
        for tab in [Tab::Vfx, Tab::Tools, Tab::Workflows, Tab::Workspace, Tab::Review, Tab::Chat] {
            assert!(original.context_tabs.set(tab, true));
        }
        let insert = DropTarget { group: TabGroup::Context, index: Some(1) };
        let (moved, index) = insert.apply(original, Tab::Lighting, TabGroup::Tool).unwrap();
        assert_eq!(index, 1);
        assert!(moved.tabs.iter().eq([Tab::Materials]));
        assert!(moved.context_tabs.iter().eq([
            Tab::Vfx, Tab::Lighting, Tab::Tools, Tab::Workflows, Tab::Workspace, Tab::Review, Tab::Chat,
        ]));
        assert!(original.tabs.has(Tab::Lighting));
        assert!(moved.valid());
        assert!(!moved.can_keep_tab(Tab::Lighting));
        let append = DropTarget { group: TabGroup::Tool, index: None };
        let (returned, _) = append.apply(moved, Tab::Lighting, TabGroup::Context).unwrap();
        assert!(returned.tabs.iter().eq([Tab::Materials, Tab::Lighting]));
        assert!(!returned.context_tabs.has(Tab::Lighting));
    }

    #[test]
    fn tab_key_visits_only_active_preset_and_never_reorders_shared_tools() {
        use Tab::{Lighting, Materials, Review, Workspace};
        let mut dock = Dock::default();
        dock.visit(Lighting);
        let mut layouts = layout::Layouts::default();
        for (mode, pages) in [
            (Mode::Studio, [Lighting, Materials, Workspace]),
            (Mode::Playtest, [Materials, Lighting, Workspace]),
            (Mode::Review, [Workspace, Review, Lighting]),
        ] {
            for page in pages {
                assert!(layouts.tools[mode as usize].tabs.set(page, true));
            }
        }
        let next = Command::SwitchToolTab(true);
        let prev = Command::SwitchToolTab(false);
        let original = layouts;
        let target = |layouts: &layout::Layouts, mode, cmd, split| {
            dock.target(layouts, mode, Lighting, cmd, split)
        };
        for (mode, ahead, behind) in [
            (Mode::Studio, (Materials, 1), (Workspace, 2)),
            (Mode::Playtest, (Workspace, 2), (Materials, 0)),
            (Mode::Review, (Workspace, 0), (Review, 1)),
        ] {
            layouts.active = mode;
            assert_eq!(target(&layouts, mode, next, true), Some(ahead));
            assert_eq!(target(&layouts, mode, prev, true), Some(behind));
            for other in [Mode::Studio, Mode::Playtest, Mode::Review] {
                if mode != other {
                    assert_eq!(target(&layouts, other, next, true), None);
                    assert_eq!(
                        target(&layouts, other, Command::MoveToolTab(false), true),
                        None
                    );
                }
            }
            assert_eq!(layouts.tools, original.tools);
        }
        assert_eq!(
            target(&layouts, Mode::Review, prev, false),
            Some((Workspace, 0))
        );
        assert!(layouts.tools[Mode::Review as usize]
            .tabs
            .set(Workspace, false));
        assert_eq!(target(&layouts, Mode::Review, prev, false), None);
        assert_eq!(target(&layouts, Mode::Review, next, false), None);
        assert_eq!(
            target(&layouts, Mode::Review, prev, true),
            Some((Review, 0))
        );
        dock.select_scene();
        assert_eq!(
            dock.target(&layouts, Mode::Review, Lighting, next, true),
            None
        );
        dock.visit(Review);
        assert_eq!(
            dock.target(&layouts, Mode::Review, Review, next, false),
            None
        );
        assert_eq!(
            dock.target(&layouts, Mode::Review, Lighting, next, true),
            None
        );
        dock.moving = Some(Arc::new(()));
        assert_eq!(
            dock.target(&layouts, Mode::Review, Review, next, true),
            None
        );
    }

    #[test]
    fn tab_key_cycle_wraps_both_ways_without_loading_a_singleton_again() {
        let mut tabs = Tabs::default();
        assert_eq!(tabs.cycle(Tab::Lighting, false, true), None);
        for tab in nav::ALL
            .iter()
            .copied()
            .filter(|t| !matches!(t, Tab::Home | Tab::Lane(_)))
            .take(6)
        {
            assert!(tabs.set(tab, true));
            let pages = tabs.iter().collect::<Vec<_>>();
            let count = pages.len();
            for (index, active) in pages.iter().copied().enumerate() {
                for (next, distance) in [(true, 1), (false, count - 1)] {
                    let position = (index + distance) % count;
                    let expected = (count > 1).then_some((pages[position], position));
                    assert_eq!(tabs.cycle(active, next, true), expected);
                }
            }
            assert_eq!(tabs.cycle(Tab::Home, true, true), None);
        }
    }

    #[test]
    fn tab_key_disabled_for_scene_focus_drag_stale_visit_and_an_unpinned_tool() {
        let mut dock = Dock::default();
        let mut tabs = Tabs::default();
        for tab in [Tab::Lighting, Tab::Materials, Tab::Workspace] {
            assert!(tabs.set(tab, true));
        }
        assert_eq!(dock.adjacent_tool(tabs, Tab::Lighting, true), None);
        dock.visit(Tab::Lighting);
        assert_eq!(dock.adjacent_tool(tabs, Tab::Lighting, true), Some(1));
        assert_eq!(dock.adjacent_tool(tabs, Tab::Lighting, false), None);
        assert_eq!(dock.adjacent_tool(tabs, Tab::Materials, false), None);
        dock.select_scene();
        assert_eq!(dock.adjacent_tool(tabs, Tab::Lighting, true), None);
        dock.visit(Tab::Materials);
        dock.moving = Some(Arc::new(()));
        assert_eq!(dock.adjacent_tool(tabs, Tab::Materials, true), None);
        assert_eq!(dock.adjacent_tool(tabs, Tab::Materials, false), None);
        dock.moving = None;
        assert_eq!(dock.adjacent_tool(tabs, Tab::Materials, true), Some(2));
        assert_eq!(dock.adjacent_tool(tabs, Tab::Materials, false), Some(0));
        dock.visit(Tab::Workspace);
        assert_eq!(dock.adjacent_tool(tabs, Tab::Workspace, true), None);
        assert!(tabs.set(Tab::Workspace, false));
        assert_eq!(dock.adjacent_tool(tabs, Tab::Workspace, false), None);
        assert_eq!(
            tabs.iter().collect::<Vec<_>>(),
            [Tab::Lighting, Tab::Materials]
        );
    }

    #[test]
    fn tab_key_moves_exactly_one_place_without_wrapping_or_dropping_a_neighbor() {
        let mut tabs = Tabs::default();
        for tab in nav::ALL
            .iter()
            .copied()
            .filter(|t| !matches!(t, Tab::Home | Tab::Lane(_)))
            .take(6)
        {
            assert!(tabs.set(tab, true));
            let pages = tabs.iter().collect::<Vec<_>>();
            for (from, active) in pages.iter().copied().enumerate() {
                for right in [false, true] {
                    let mut moved = tabs;
                    let mut expected = pages.clone();
                    let to = if right {
                        (from + 1 < pages.len()).then_some(from + 1)
                    } else {
                        from.checked_sub(1)
                    };
                    assert_eq!(moved.adjacent(active, right), to);
                    if let Some(n) = to {
                        assert!(moved.move_to(active, n));
                        expected.swap(from, n);
                        assert_eq!(moved.iter().collect::<Vec<_>>(), expected);
                        assert_eq!(moved.adjacent(active, !right), Some(from));
                        assert!(moved.move_to(active, from));
                    }
                    assert_eq!(moved, tabs);
                }
            }
        }
    }

    #[test]
    fn move_only_an_existing_tab_preserving_every_other_saved_neighbor() {
        let pages: Vec<_> = nav::ALL
            .iter()
            .copied()
            .filter(|t| !matches!(t, Tab::Home | Tab::Lane(_)))
            .take(6)
            .collect();
        assert_eq!(pages.len(), 6);
        let mut tabs = Tabs::default();
        assert!(!tabs.move_to(pages[0], 0));
        for (end, &tool) in pages.iter().enumerate() {
            assert!(tabs.set(tool, true));
            let original = tabs;
            assert!(!tabs.move_to(tool, end + 1));
            assert!(!tabs.move_to(tool, usize::MAX));
            assert!(!tabs.move_to(Tab::Home, 0));
            assert_eq!(tabs, original);
            for (from, &tab) in pages[..=end].iter().enumerate() {
                for to in 0..=end {
                    let mut moved = original;
                    assert_eq!(moved.move_to(tab, to), from != to);
                    let mut wanted = pages[..=end].to_vec();
                    wanted.remove(from);
                    wanted.insert(to, tab);
                    assert_eq!(moved.iter().collect::<Vec<_>>(), wanted);
                    let bytes = serde_json::to_vec(&moved).unwrap();
                    assert_eq!(serde_json::from_slice::<Tabs>(&bytes).unwrap(), moved);
                    moved.move_to(tab, from);
                    assert_eq!(moved, original);
                }
            }
        }
    }

    #[test]
    fn added_groups_own_tabs_and_prune_their_split_after_the_last_transfer() {
        let mut placement = Placement::default();
        placement.tabs.set(Tab::Lighting, true);
        placement.tabs.set(Tab::Materials, true);
        assert!(placement.place_tab(Tab::Lighting, TabGroup::EXTRA[0], None).is_none());
        let split = placement.split_tab(Tab::Lighting, Pane::Tool, Edge::Right, 0.25, false).unwrap();
        assert_eq!(split.tab_group(Tab::Lighting), TabGroup::EXTRA[0]);
        assert_eq!(split.tab_list(TabGroup::Tool).iter().collect::<Vec<_>>(), [Tab::Materials]);
        let encoded = serde_json::to_value(split).unwrap();
        assert_eq!(encoded["topology"].as_array().unwrap().len(), 9);
        assert!(encoded.get("extraTabs").is_some());
        let restored: Placement = serde_json::from_value(encoded).unwrap();
        assert_eq!(restored, split);
        assert!(restored.valid());

        let both = restored.place_tab(Tab::Materials, TabGroup::EXTRA[0], Some(0)).unwrap();
        assert_eq!(both.tab_list(TabGroup::EXTRA[0]).iter().collect::<Vec<_>>(), [Tab::Materials, Tab::Lighting]);
        let mut one = both.place_tab(Tab::Lighting, TabGroup::Tool, None).unwrap();
        assert_eq!(one.topology, restored.topology);
        one.forget_tab(Tab::Materials);
        assert!(one.valid());
        assert_eq!(one.extra_groups(), 0);
        let collapsed = serde_json::to_value(one).unwrap();
        assert_eq!(collapsed["topology"].as_array().unwrap().len(), 7);
        assert!(collapsed.get("extraTabs").is_none());
    }

    #[test]
    fn compact_extra_docks_keep_the_legacy_array_and_empty_slots() {
        let original = serde_json::json!([["lighting", "materials"], [], ["music"], []]);
        let mut tabs: ExtraTabs = serde_json::from_value(original.clone()).unwrap();
        assert_eq!(serde_json::to_value(tabs).unwrap(), original);
        let mut first = tabs.tabs(0);
        assert!(first.move_to(Tab::Materials, 0));
        assert!(tabs.replace(0, first));
        assert_eq!(
            serde_json::to_value(tabs).unwrap(),
            serde_json::json!([["materials", "lighting"], [], ["music"], []])
        );
    }

    #[test]
    fn extra_dock_restore_rejects_missing_leaves_duplicate_tabs_and_overflow() {
        let mut placement = Placement::default();
        for (tab, group) in [
            (Tab::Lighting, TabGroup::EXTRA[0]),
            (Tab::Materials, TabGroup::EXTRA[1]),
            (Tab::Vfx, TabGroup::EXTRA[2]),
            (Tab::Music, TabGroup::EXTRA[3]),
        ] {
            placement = placement.split_tab(tab, Pane::Tool, Edge::Below, 0.25, false).unwrap();
            assert_eq!(placement.tab_group(tab), group);
        }
        let fifth = placement.split_tab(Tab::Review, Pane::Tool, Edge::Right, 0.25, false).unwrap();
        assert_eq!(fifth.tab_group(Tab::Review), TabGroup::EXTRA[4]);
        let restored: Placement = serde_json::from_value(serde_json::to_value(fifth).unwrap()).unwrap();
        assert_eq!(restored, fifth);
        assert!(restored.valid());
        let mut duplicate = placement;
        duplicate.tabs.set(Tab::Lighting, true);
        assert!(!duplicate.valid());
        let mut orphaned = placement;
        assert!(orphaned.extra_tabs.replace(0, Tabs::default()));
        assert!(!orphaned.valid());
        let mut missing_tree = placement;
        missing_tree.topology = None;
        assert!(!missing_tree.valid());
        let mut overflow = serde_json::to_value(placement).unwrap();
        let nodes = overflow["topology"].as_array_mut().unwrap();
        assert_eq!(nodes.len(), 15);
        nodes.resize(2 * Pane::COUNT, nodes[0].clone());
        assert!(serde_json::from_value::<Placement>(overflow).is_err());
    }

    #[test]
    fn edge_drop_moves_a_lone_dock_and_cold_restores_its_identity() {
        let mut placement = Placement::default();
        for tab in [Tab::Lighting, Tab::Materials, Tab::Vfx, Tab::Music] {
            placement = placement.split_tab(tab, Pane::Tool, Edge::Below, 0.25, false).unwrap();
        }
        assert!(placement.split_tab(Tab::Lighting, Pane::Extra(DockId::at(0)), Edge::Left, 0.25, false).is_none());
        let moved = placement.split_tab(Tab::Lighting, Pane::Scene, Edge::Left, 0.25, false).unwrap();
        assert_eq!(moved.extra_tabs, placement.extra_tabs);
        assert_eq!(moved.extra_groups(), placement.extra_groups());
        assert_ne!(moved.topology, placement.topology);

        let path = tempfile::tempdir().unwrap();
        let file = path.path().join("layout.json");
        std::fs::write(&file, serde_json::to_vec(&moved).unwrap()).unwrap();
        let restored: Placement = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        assert!(restored.valid());
        assert_eq!(restored, moved);
        let tree = restored.topology.unwrap().view(false).unwrap();
        let rects = tree.rectangles(1600., 1000.);
        let [dock_x, _, dock_width, _] = rects[Pane::Extra(DockId::at(0)).index()].unwrap();
        let [scene_x, _, _, _] = rects[Pane::Scene.index()].unwrap();
        assert_eq!(dock_x + dock_width + 5., scene_x);

        let mut restored = restored;
        assert!(restored.tabs.set(Tab::Review, true));
        let paired = restored.place_tab(Tab::Review, TabGroup::EXTRA[0], None).unwrap();
        let separated = paired.split_tab(Tab::Lighting, Pane::Scene, Edge::Above, 0.25, false).unwrap();
        assert_eq!(separated.tab_group(Tab::Lighting), TabGroup::EXTRA[4]);
        assert_eq!(separated.tab_list(TabGroup::EXTRA[0]).iter().collect::<Vec<_>>(), [Tab::Review]);
    }

    #[test]
    fn all_pinnable_routes_can_own_a_dock_and_high_slots_survive_restore() {
        let mut placement = Placement::default();
        let routes = nav::ALL.iter().copied().filter(|&tab| tab != Tab::Home);
        for (index, route) in routes.enumerate() {
            placement = placement.split_tab(route, Pane::Tool, Edge::Below, 0.25, false).unwrap();
            assert_eq!(placement.tab_group(route), TabGroup::EXTRA[index]);
        }
        let last = DockId::at(DockId::CAPACITY - 1);
        let high = Pane::Extra(last);
        assert!(high.index() >= 64);
        let route = placement.tab_list(TabGroup::Extra(last)).iter().next().unwrap();
        assert_eq!(placement.extra_groups().count_ones() as usize, DockId::CAPACITY);
        assert!(placement.extra_groups() & high.bit() != 0);
        placement.floating_tools[last.index()] = Some(floating::Placement::centered());
        assert!(placement.remember_floating_tab(route));
        let mut prefs = layout::Layouts::default();
        prefs.tools.fill(placement);

        let bytes = serde_json::to_vec(&prefs).unwrap();
        let saved: layout::Layouts = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(saved.tools, prefs.tools);
        let group = Group::tool(TabGroup::Extra(last)).unwrap();
        assert_eq!(saved.placement(saved.active, group), Some(floating::Placement::centered()));
        assert_eq!(saved.tools[0].restored_floating_tab(), Some(route));
        let tree = saved.tools[0].topology.unwrap();
        assert!(tree.view_without(true, high.bit()).unwrap().rectangles(1200., 900.)[high.index()].is_none());
        let mut removed = saved.tools[0];
        assert!(removed.forget_tab(route));
        assert!(removed.valid());
        assert!(removed.floating_tools[last.index()].is_none());
        assert!(removed.extra_groups() & high.bit() == 0);
        assert!(serde_json::from_value::<Pane>(serde_json::json!("group999")).is_err());
    }

    #[test]
    fn saved_tool_tabs_are_bounded_stable_and_never_evict_another_tool() {
        let mut tabs = Tabs::default();
        assert!(!tabs.set(Tab::Home, true));
        let pages: Vec<_> = nav::ALL
            .iter()
            .copied()
            .filter(|t| *t != Tab::Home)
            .collect();
        for &t in &pages {
            assert!(tabs.set(t, true));
            assert!(!tabs.set(t, true));
        }
        assert!(tabs.set(pages[2], false));
        assert!(!tabs.set(pages[2], false));
        assert!(tabs.set(pages[2], true));
        assert_eq!(
            tabs.iter().collect::<Vec<_>>(),
            pages
                .iter()
                .copied()
                .enumerate()
                .filter_map(|(i, t)| (i != 2).then_some(t))
                .chain([pages[2]])
                .collect::<Vec<_>>()
        );
        let old = serde_json::to_string(&Placement::default()).unwrap();
        assert!(!old.contains("tabs"));
        let updated = Placement {
            tabs,
            ..Default::default()
        };
        let json = serde_json::to_string(&updated).unwrap();
        assert_eq!(serde_json::from_str::<Placement>(&json).unwrap(), updated);
        for bad in [
            r#"["lane"]"#,
            r#"["home"]"#,
            r#"["tools","tools"]"#,
            r#"["not-a-tab"]"#,
        ] {
            assert!(serde_json::from_str::<Tabs>(bad).is_err());
        }
    }
}
