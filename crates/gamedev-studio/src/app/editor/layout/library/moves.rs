//! Window-scoped navigation inside Manage layouts. Each entry describes its
//! destination, so a stale event can never toggle a panel a second time.
use super::*;
mod assets;
mod tool_assets;
use gpui::FocusHandle;
use tool_dock::tabs::TabGroup;
use tool_dock::splits::{Edge, Pane, Topology};

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Move {
    Window(Group, bool),
    Rails(bool),
    Tool(bool),
    LeadingTool(bool),
    KeepTab(Tab, bool),
    TabPosition(Tab, usize),
    TransferTab(Tab, TabGroup),
    SplitTab(Tab, Pane, Edge),
    SplitPane(Pane, Pane, Edge),
    AutomaticSplits,
    Stack(bool),
    WideAssets(bool),
    ToolAssets(bool),
    ToolColumn(bool),
    DockAll,
    Undo,
}
impl Move {
    fn choices(layouts: Layouts, tab: Tab, undo: bool) -> Vec<Self> {
        let i = layouts.active as usize;
        let panes = layouts.windows[i];
        let mut moves: Vec<_> = [Group::Hierarchy, Group::Inspector, Group::Assets]
            .into_iter()
            .map(|g| Self::Window(g, panes[g as usize].is_none()))
            .collect();
        if tab == Tab::Home
            && layouts.active != Mode::Playtest
            && panes[0].is_none()
            && panes[1].is_none()
        {
            moves.push(Self::Rails(!layouts.swapped[i]));
        }
        let current = layouts.tools[i];
        if current.topology.is_none() {
            moves.push(if current.leading {
                Self::LeadingTool(!current.below)
            } else {
                Self::Tool(!current.below)
            });
        }
        if layouts.active != Mode::Playtest && tab != Tab::Review && panes[0].is_none() {
            moves.push(Self::Stack(!layouts.stacked[i]));
        }
        if panes.iter().any(Option::is_some) || !empty_previews(&layouts.previews[i])
            || layouts.tools[i].floating_tools.iter().any(Option::is_some)
        {
            moves.push(Self::DockAll);
        }
        if current.topology.is_none() {
            if current.leading {
                moves.extend([Self::Tool(false), Self::Tool(true)]);
            } else {
                moves.extend([Self::LeadingTool(false), Self::LeadingTool(true)]);
            }
        }
        if layouts.can_offer_tool_row(tab) {
            if layouts.tool_assets {
                moves.push(Self::ToolColumn(!layouts.project_under_tool));
            }
            moves.push(Self::ToolAssets(!layouts.tool_assets));
        }
        if current.has_tab(tab) || current.can_keep_tab(tab) {
            moves.push(Self::KeepTab(tab, !current.has_tab(tab)));
        }
        if current.has_tab(tab) {
            let group = current.tab_group(tab);
            moves.extend(current.tab_list(group).iter().enumerate()
                .filter_map(|(i, other)| (other != tab).then_some(Self::TabPosition(tab, i))));
            moves.extend(TabGroup::ALL.into_iter()
                .filter(|&destination| destination != group
                    && (destination != TabGroup::Lower || layouts.tool_assets && layouts.can_offer_tool_row(tab))
                    && current.place_tab(tab, destination, None).is_some())
                .map(|destination| Self::TransferTab(tab, destination)));
        }
        if layouts.can_span_assets(tab) {
            moves.push(Self::WideAssets(!layouts.wide_assets));
        }
        if !matches!(tab, Tab::Home | Tab::Review) {
            let lower = layouts.tool_assets && layouts.can_offer_tool_row(tab);
            let source: Pane = current.tab_group(tab).into();
            let source = if source == Pane::Lower && !lower { Pane::Tool } else { source };
            if !matches!(tab, Tab::Lane(_)) {
                for edge in [Edge::Right, Edge::Below] {
                    let choice = Self::SplitTab(tab, source, edge);
                    if choice.preview(layouts, None) != layouts {
                        moves.push(choice);
                    }
                }
            }
            for anchor in Pane::ALL.into_iter().filter(|&pane| {
                pane != source && (pane != Pane::Lower || lower) && pane.present(&current)
            }) {
                moves.extend(Edge::ALL.into_iter().map(|edge| Self::SplitPane(source, anchor, edge)));
            }
            if current.topology.is_some() && current.extra_groups() == 0 {
                moves.push(Self::AutomaticSplits);
            }
        }
        for (index, group) in Group::TOOLS.into_iter().enumerate() {
            if !current.tab_list(TabGroup::EXTRA[index]).is_empty() {
                moves.push(Self::Window(group, layouts.placement(layouts.active, group).is_none()));
            }
        }
        for group in [Group::ScenePreview, Group::GamePreview] {
            moves.push(Self::Window(
                group,
                layouts.placement(layouts.active, group).is_none(),
            ));
        }
        if undo {
            moves.push(Self::Undo);
        }
        moves
    }
    fn title(self) -> (&'static str, &'static str) {
        match self {
            Self::TabPosition(tab, index) => (
                routes::title(tab),
                match index {
                    0 => "Move tab to position 1",
                    1 => "Move tab to position 2",
                    2 => "Move tab to position 3",
                    3 => "Move tab to position 4",
                    4 => "Move tab to position 5",
                    _ => "Move tab to position 6",
                },
            ),
            Self::TransferTab(tab, group) => (
                routes::title(tab),
                match group {
                    TabGroup::Tool => "Move tab to Tool dock",
                    TabGroup::Context => "Move tab to Context dock",
                    TabGroup::Lower => "Move tab to Lower dock",
                    TabGroup::Group1 => "Move tab to Dock 1",
                    TabGroup::Group2 => "Move tab to Dock 2",
                    TabGroup::Group3 => "Move tab to Dock 3",
                    TabGroup::Group4 => "Move tab to Dock 4",
                },
            ),
            Self::SplitTab(tab, _, edge) => (
                routes::title(tab),
                if edge == Edge::Below { "Split tab below" } else { "Split tab right" },
            ),
            Self::SplitPane(source, _, edge) => (source.title(), edge.title()),
            Self::AutomaticSplits => ("Automatic pane layout", "Restore the standard splits"),
            Self::KeepTab(tab, keep) => (
                routes::title(tab),
                if keep {
                    "Keep as tab"
                } else {
                    "Remove saved tab"
                },
            ),
            Self::Window(Group::ScenePreview, show) => (
                "Scene preview",
                if show {
                    "Open preview window"
                } else {
                    "Close preview window"
                },
            ),
            Self::Window(Group::GamePreview, show) => (
                "Game preview",
                if show {
                    "Open preview window"
                } else {
                    "Close preview window"
                },
            ),
            Self::Window(g, out) => (
                match g {
                    Group::Hierarchy => "Hierarchy",
                    Group::Inspector => "Inspector",
                    Group::Assets => "Project and Console",
                    Group::Tool1 => "Dock 1",
                    Group::Tool2 => "Dock 2",
                    Group::Tool3 => "Dock 3",
                    Group::Tool4 => "Dock 4",
                    Group::ScenePreview | Group::GamePreview => unreachable!(),
                },
                if out {
                    "Separate window"
                } else {
                    "Return to dock"
                },
            ),
            Self::Rails(true) => ("Swap sides", "Inspector left · Hierarchy right"),
            Self::Rails(false) => ("Swap sides", "Hierarchy left · Inspector right"),
            Self::LeadingTool(above) => (
                "Tool panel",
                if above {
                    "Above Scene"
                } else {
                    "Left of Scene"
                },
            ),
            Self::Tool(below) => (
                "Tool panel",
                if below {
                    "Below Scene"
                } else {
                    "Right of Scene"
                },
            ),
            Self::Stack(true) => ("Hierarchy + Tools", "Show both · 580 px or taller"),
            Self::Stack(false) => ("Hierarchy + Tools", "Use tabs"),
            Self::ToolColumn(true) => ("Project + Console", "Under a side tool · 580 px wide"),
            Self::ToolColumn(false) => ("Project + Console", "Span whole window"),
            Self::ToolAssets(true) => ("Project + Console", "Below tools · 680 px or taller"),
            Self::ToolAssets(false) => ("Project + Console", "Hide below tools"),
            Self::WideAssets(true) => ("Project and Console", "Full width below all panels"),
            Self::WideAssets(false) => ("Project and Console", "Below Scene only"),
            Self::DockAll => ("Dock all windows", "Main window"),
            Self::Undo => ("Undo layout change", "Previous arrangement"),
        }
    }
    fn preview(self, prefs: Layouts, prior: Option<&Snapshot>) -> Layouts {
        let mut next = prefs;
        let i = next.active as usize;
        match self {
            Self::Window(g, on) => {
                next.place(next.active, g, on.then(floating::Placement::centered))
            }
            Self::KeepTab(tab, keep) => {
                let placement = &mut next.tools[i];
                if keep && placement.can_keep_tab(tab) {
                    placement.tabs.set(tab, true);
                } else if !keep {
                    placement.forget_tab(tab);
                }
            }
            Self::TabPosition(tab, index) => {
                let placement = next.tools[i];
                if let Some(updated) = placement.place_tab(tab, placement.tab_group(tab), Some(index)) {
                    next.tools[i] = updated;
                }
            }
            Self::TransferTab(tab, destination) => {
                if let Some(updated) = next.tools[i].place_tab(tab, destination, None) {
                    next.tools[i] = updated;
                }
            }
            Self::SplitTab(tab, anchor, edge) => {
                if let Some(updated) =
                    next.tools[i].split_tab(tab, anchor, edge, prefs.current().bottom, prefs.project_under_tool)
                {
                    next.tools[i] = updated;
                }
            }
            Self::Rails(swapped) => next.swapped[i] = swapped,
            Self::SplitPane(source, anchor, edge) => {
                let placement = &mut next.tools[i];
                let tree = placement.topology.unwrap_or_else(|| {
                    Topology::automatic(*placement, prefs.current().bottom, prefs.project_under_tool)
                });
                if let Some(updated) = tree.move_pane(source, anchor, edge) {
                    placement.topology = Some(updated);
                }
            }
            Self::AutomaticSplits => next.tools[i].topology = None,
            Self::Tool(below) | Self::LeadingTool(below) => {
                next.tools[i].topology = None;
                next.tools[i].below = below;
                next.tools[i].leading = matches!(self, Self::LeadingTool(_));
            }
            Self::Stack(on) => next.stacked[i] = on,
            Self::ToolColumn(on) => {
                if next.active == Mode::Studio && next.tool_assets
                    && next.placement(Mode::Studio, Group::Assets).is_none()
                {
                    next.project_under_tool = on;
                }
            }
            Self::ToolAssets(on) => {
                if next.active == Mode::Studio && next.placement(Mode::Studio, Group::Assets).is_none() {
                    next.tool_assets = on;
                }
            }
            Self::WideAssets(on) => {
                if prefs.can_span_assets(Tab::Home) {
                    next.wide_assets = on;
                }
            }
            Self::DockAll => {
                next.windows[i] = Default::default();
                next.previews[i] = Default::default();
                next.tools[i].floating_tools = Default::default();
                next.tools[i].forget_closed_floating_tab();
            }
            Self::Undo => {
                if let Some(previous) = prior {
                    previous.apply(&mut next);
                }
            }
        }
        next
    }
}

// Arrow keys only select a preview inside this modal. Enter (or a click)
// commits through the same checked Move path as the pane destinations.
fn tab_destination(
    entries: &[Move],
    selected: usize,
    tabs: tool_dock::tabs::Tabs,
    active: Tab,
    right: bool,
) -> Option<usize> {
    let count = tabs.iter().count();
    let original = tabs.iter().position(|t| t == active)?;
    let from = match entries.get(selected)? {
        Move::TabPosition(tab, i) if *tab == active && *i < count => *i,
        _ => original,
    };
    (1..count).find_map(|offset| {
        let to = (from + if right { offset } else { count - offset }) % count;
        if to == original {
            return None;
        }
        entries
            .iter()
            .position(|v| *v == Move::TabPosition(active, to))
    })
}

pub(super) struct Menu {
    focus: FocusHandle,
    token: Arc<()>,
    visit: Arc<()>,
    origin: Snapshot,
    prior: Option<Snapshot>,
    tab: Tab,
    scroll: gpui::ScrollHandle,
    pub(super) entries: Vec<Move>,
    pub(super) selected: usize,
}

impl Menu {
    #[cfg(debug_assertions)]
    pub(super) fn replay_focused(&self, editor: &Editor, tab: Tab, w: &Window) -> bool {
        self.current(editor, tab) && self.focus.is_focused(w)
    }

    fn current(&self, e: &Editor, tab: Tab) -> bool {
        self.tab == tab
            && Arc::ptr_eq(&self.visit, &e.dock.visit_token)
            && self.origin == Snapshot::new(String::new(), e.layouts)
            && self.prior == e.library.previous
            && self.origin.mode == e.mode
    }
    fn diagram(&self, e: &Editor, w: &Window) -> gpui::Div {
        let prefs = e.layouts;
        let target = self.entries[self.selected];
        let after = target.preview(prefs, self.prior.as_ref());
        let slot = after.active as usize;
        let hidden = after.windows[slot];
        let tile = |name: &'static str, accent: bool| {
            div()
                .min_w_0()
                .flex_1()
                .rounded_sm()
                .bg(rgb(if accent { 0x28549b } else { 0x303b4d }))
                .flex()
                .items_center()
                .justify_center()
                .text_xs()
                .child(name)
        };
        let mut diagram = shell::row()
            .items_stretch()
            .h(px(68.))
            .flex_none()
            .p_1()
            .bg(rgb(0x151920))
            .rounded_md();
        if matches!(target, Move::SplitPane(..) | Move::SplitTab(..)) {
            if let Some(root) = after.tools[slot].topology.and_then(|tree| tree.view(after.tool_assets)) {
                return root.diagram();
            }
        }
        if let Move::TransferTab(active, _) = target {
            let placement = &after.tools[slot];
            let show_lower = after.tool_assets || !placement.lower_tabs.is_empty()
                || !e.layouts.tools[slot].lower_tabs.is_empty();
            let previous = e.layouts.tools[slot];
            let groups = TabGroup::ALL.into_iter().filter(|&group| {
                (show_lower || group != TabGroup::Lower)
                    && (!group.extra() || !placement.tab_list(group).is_empty() || !previous.tab_list(group).is_empty())
            });
            return diagram.flex_col().h(px(20. + 32. * groups.clone().count() as f32)).gap_1().children(
                groups.map(|group| {
                    let tabs = placement.tab_list(group);
                    shell::row().flex_1().items_stretch().gap_1().child(tile(group.label(), false))
                        .when(tabs.is_empty(), |row| row.child(tile("Empty", false)))
                        .children(tabs.iter().map(|tab| tile(routes::title(tab), tab == active)))
                }),
            );
        }
        if let Move::TabPosition(active, _) | Move::KeepTab(active, _) = target {
            let placement = &after.tools[slot];
            let group = if placement.has_tab(active) {
                placement.tab_group(active)
            } else {
                e.layouts.tools[slot].tab_group(active)
            };
            let tabs = placement.tab_list(group).iter().collect::<Vec<_>>();
            if tabs.is_empty() {
                return diagram.child(tile("No saved tool tabs", false));
            }
            diagram = diagram.flex_col().gap_1();
            for (row, items) in tabs.chunks(3).enumerate() {
                let mut line = shell::row().flex_1().gap_1().min_w_0();
                for (col, &tab) in items.iter().enumerate() {
                    line = line.child(
                        div()
                            .min_w_0()
                            .flex_1()
                            .rounded_sm()
                            .px_1()
                            .py(px(2.))
                            .text_xs()
                            .truncate()
                            .bg(rgb(if tab == active { 0x28549b } else { 0x303b4d }))
                            .child(format!("{}  {}", row * 3 + col + 1, routes::title(tab))),
                    );
                }
                diagram = diagram.child(line);
            }
            return diagram;
        }
        if matches!(target, Move::Tool(_) | Move::LeadingTool(_) | Move::ToolAssets(_) | Move::ToolColumn(_)) {
            let width = f32::from(w.viewport_size().width);
            let height = f32::from(w.viewport_size().height);
            let geometry = target.projected_tool(&after, width, height, e.dock.expanded);
            let show = after.tool_assets && after.can_offer_tool_row(self.tab)
                && tool_assets::height_for(width, height, e.bottom).is_some();
            let column = show && after.column_for(self.tab, &geometry);
            let tool = if column {
                div().flex().flex_col().flex_1().gap_1()
                    .child(tile("Tool", false)).child(tile("Project + Console", true))
            } else {
                tile("Tool", true)
            };
            let mut group = div().flex().gap_1().flex_1();
            if geometry.below {
                group = group.flex_col();
            }
            let group = if after.tools[slot].leading {
                group.child(tool).child(tile("Scene", false))
            } else {
                group.child(tile("Scene", false)).child(tool)
            };
            return diagram.flex_col().gap_1().child(group).when(
                show && !column,
                |d| d.child(tile(if after.project_under_tool { "Full row until the tool fits" } else { "Project + Console" }, true)),
            );
        }
        if after.active == Mode::Playtest {
            return diagram.child(tile("Playtest", false)).child(tile(
                if hidden.iter().any(Option::is_some) {
                    "Floating panels"
                } else {
                    "All docked"
                },
                true,
            ));
        }
        let swapped = after.swapped[slot];
        let mut panels = vec![];
        let mut center = tile("Scene", false);
        let wide = after.active == Mode::Studio
            && after.wide_assets
            && hidden[Group::Assets as usize].is_none();
        if hidden[Group::Assets as usize].is_none() && !wide {
            center = div()
                .flex_1()
                .flex()
                .flex_col()
                .gap_1()
                .child(center)
                .child(tile(
                    "Project",
                    matches!(
                        target,
                        Move::Window(Group::Assets, false) | Move::WideAssets(false)
                    ),
                ));
        }
        if hidden[0].is_none() {
            let mut left = tile("Hierarchy", true);
            if after.stacked[slot] {
                left = div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(left)
                    .child(tile("Tools", true));
            }
            panels.push(left);
        }
        panels.push(center);
        if hidden[1].is_none() {
            panels.push(tile("Inspector", true));
        }
        if swapped {
            panels.reverse();
        }
        diagram = if wide {
            diagram.child(
                div()
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .flex_1()
                    .gap_1()
                    .child(shell::row().flex_1().items_stretch().children(panels))
                    .child(tile("Project and Console", true)),
            )
        } else {
            diagram.children(panels)
        };
        let floating = hidden
            .iter()
            .chain(after.previews[slot].iter())
            .chain(after.tools[slot].floating_tools.iter())
            .flatten()
            .count();
        if floating > 0 {
            diagram = diagram.child(
                div()
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(ACCENT))
                    .text_xs()
                    .child(format!("{floating} floating")),
            );
        }
        diagram
    }
}

impl StudioApp {
    #[cfg(debug_assertions)]
    pub(in crate::app::editor) fn tab_lab_destination(
        &self,
        step: &str,
        w: &Window,
    ) -> Option<Value> {
        let e = &self.editor;
        let menu = e.library.form.as_ref()?.moves.as_ref()?;
        if self.tab != Tab::Lighting || !menu.replay_focused(e, self.tab, w) {
            return None;
        }
        let choice = *menu.entries.get(menu.selected)?;
        let expected = match step {
            "right" | "left" | "end" => Move::Window(Group::Hierarchy, true),
            "cancel-tab" | "move-tab" => Move::TabPosition(Tab::Lighting, 1),
            "undo-tab" => Move::Undo,
            _ => return None,
        };
        let before = e.layouts.tools[0].tabs;
        let after = choice.preview(e.layouts, menu.prior.as_ref()).tools[0].tabs;
        let reversed = matches!(step, "end" | "undo-tab");
        let order = [Tab::Lighting, Tab::Materials];
        let swapped = [Tab::Materials, Tab::Lighting];
        if choice != expected
            || !before.iter().eq(if reversed { swapped } else { order })
            || !after
                .iter()
                .eq(if matches!(step, "cancel-tab" | "move-tab" | "end") {
                    swapped
                } else {
                    order
                })
        {
            return None;
        }
        Some(json!({"step":step,"before":before,"after":after}))
    }

    #[cfg(debug_assertions)]
    pub(in crate::app::editor) fn split_lab_preview(&self, new_group: bool, w: &Window) -> Option<(bool, Value)> {
        let e = &self.editor;
        let menu = e.library.form.as_ref()?.moves.as_ref()?;
        if self.tab != Tab::Lighting || !menu.replay_focused(e, self.tab, w) {
            return None;
        }
        let choice = if new_group {
            Move::SplitTab(self.tab, Pane::Tool, Edge::Right)
        } else {
            Move::SplitPane(Pane::Tool, Pane::Context, Edge::Above)
        };
        if !menu.entries.contains(&choice) {
            return None;
        }
        let preview = choice.preview(e.layouts, menu.prior.as_ref());
        Some((menu.entries[menu.selected] == choice, json!(preview.tools[0].topology)))
    }

    #[cfg(debug_assertions)]
    pub(in crate::app::editor) fn tab_lab_cross_preview(&self, w: &Window) -> Option<(bool, Value)> {
        let e = &self.editor;
        let menu = e.library.form.as_ref()?.moves.as_ref()?;
        if self.tab != Tab::Lighting || !menu.replay_focused(e, self.tab, w) {
            return None;
        }
        let choice = Move::TransferTab(self.tab, TabGroup::Context);
        if !menu.entries.contains(&choice) {
            return None;
        }
        let after = choice.preview(e.layouts, menu.prior.as_ref());
        let persisted_shape = |placement: tool_dock::Placement| {
            serde_json::from_str::<Value>(&serde_json::to_string(&placement).ok()?).ok()
        };
        Some((menu.entries[menu.selected] == choice, json!({
            "before": persisted_shape(e.layouts.tools[0])?,
            "after": persisted_shape(after.tools[0])?,
        })))
    }

    fn move_window(&self, w: &Window) -> bool {
        let e = &self.editor;
        self.editor_visible()
            && e.windows.main == Some(w.window_handle())
            && w.is_window_active()
            && !e.capture
            && e.drag.is_none()
            && e.camera_drag.is_none()
            && e.resizing.is_none()
            && !self.palette_open
            && !e.components.field_open()
            && e.keyboard.is_none()
            && e.rename.is_none()
            && e.delete_review.is_none()
    }

    pub(super) fn layout_input_key(
        &mut self,
        ev: &KeyDownEvent,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !matches!(profile::resolve(&ev.keystroke), Some(Command::Traverse(_))) {
            return;
        }
        let Some(f) = &self.editor.library.form else {
            return;
        };
        if !f.input.read(cx).focus_handle().is_focused(w) || f.input.read(cx).composition_pending()
        {
            return;
        }
        w.prevent_default();
        cx.stop_propagation();
        if !ev.is_held && !ev.prefer_character_input {
            self.open_panel_moves(w, cx);
        }
    }

    pub(super) fn open_panel_moves(&mut self, w: &mut Window, cx: &mut Context<Self>) {
        if !self.move_window(w) {
            return;
        }
        let e = &mut self.editor;
        let f = match &mut e.library.form {
            Some(f) if f.rename.is_none() && f.remove.is_none() && f.moves.is_none() => f,
            _ => return,
        };
        if f.input.read(cx).composition_pending() {
            return;
        }
        let focus = cx.focus_handle();
        w.focus(&focus, cx);
        f.moves = Some(Menu {
            focus,
            token: Arc::new(()),
            visit: e.dock.visit_token.clone(),
            origin: Snapshot::new(String::new(), e.layouts),
            prior: e.library.previous.clone(),
            tab: self.tab,
            scroll: gpui::ScrollHandle::new(),
            entries: Move::choices(e.layouts, self.tab, e.library.previous.is_some()),
            selected: 0,
        });
        cx.notify();
    }

    fn move_choice(
        &mut self,
        token: &Arc<()>,
        choice: Option<Move>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.move_window(w) {
            return;
        }
        let e = &mut self.editor;
        let Some(menu) = e
            .library
            .form
            .as_ref()
            .and_then(|f| f.moves.as_ref())
            .filter(|m| Arc::ptr_eq(token, &m.token) && m.focus.is_focused(w))
        else {
            return;
        };
        let valid = menu.current(e, self.tab)
            && cx.active_window() == Some(w.window_handle())
            && choice.is_none_or(|v| menu.entries.contains(&v));
        let f = e.library.form.as_mut().unwrap();
        f.moves = None;
        f.focus = true;
        cx.notify();
        if !valid {
            f.error = Some("The layout changed. Reopen Move panel to review it.".into());
            return;
        }
        let Some(choice) = choice else { return };
        if choice == Move::Undo {
            self.layout_action(Action::Revert, cx);
            return;
        }
        let keep_name = !f.input.read(cx).text.trim().is_empty();
        let old = e.layouts;
        e.layouts = choice.preview(old, None);
        e.maximized = false;
        if choice.restores_rail() {
            e.dock.expanded = false;
        }
        e.windows.retire_pending_bounds();
        e.save_layout();
        e.library.remember(old, e.layouts);
        if !keep_name {
            self.layout_action(Action::Cancel, cx);
        }
    }

    pub(super) fn move_panel_overlay(
        &self,
        w: &Window,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Div> {
        let menu = self.editor.library.form.as_ref()?.moves.as_ref()?;
        let mut list = div()
            .id("move-panel-list")
            .flex()
            .flex_col()
            .gap_1()
            .min_h_0()
            .overflow_y_scroll()
            .track_scroll(&menu.scroll);
        for (i, &entry) in menu.entries.iter().enumerate() {
            let (title, destination) = entry.title();
            let destination = match entry {
                Move::SplitPane(_, anchor, _) => format!("{destination} {}", anchor.title()),
                _ => destination.to_owned(),
            };
            let token = menu.token.clone();
            list = list.child(
                shell::row()
                    .id(("move-panel-target", i))
                    .px_2()
                    .py_2()
                    .flex_none()
                    .rounded_md()
                    .cursor_pointer()
                    .when(i == menu.selected, |d| d.bg(rgb(0x244778)))
                    .hover(|d| d.bg(rgb(0x354868)))
                    .child(div().min_w_0().flex_1().child(title))
                    .child(div().text_xs().text_color(rgb(0xbed4f7)).child(destination))
                    .on_click(
                        cx.listener(move |s, _, w, cx| s.move_choice(&token, Some(entry), w, cx)),
                    ),
            );
        }
        let token = menu.token.clone();
        let cancel = token.clone();
        let header = shell::row()
            .child(
                div()
                    .flex_1()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Move panel"),
            )
            .child(
                button("back-to-layouts", "Back to layouts", MUTED)
                    .on_click(cx.listener(move |s, _, w, cx| s.move_choice(&cancel, None, w, cx))),
            );
        let body = div()
            .id("move-panel-menu")
            .track_focus(&menu.focus)
            .flex()
            .flex_col()
            .gap_2()
            .p_3()
            .w(px(466.))
            .max_w_full()
            .max_h(px((f32::from(w.viewport_size().height) - 58.).max(130.)))
            .bg(rgb(0x20242c))
            .border_1()
            .border_color(rgb(0x465269))
            .rounded_lg()
            .shadow_lg()
            .text_sm()
            .child(header)
            .child(menu.diagram(&self.editor, w))
            .child(list)
            .child(
                shell::label(
                    if menu
                        .entries
                        .iter()
                        .any(|entry| matches!(entry, Move::TabPosition(..)))
                    {
                        "↑ ↓ panels · ← → tab position · Enter moves · Esc back"
                    } else {
                        "↑ ↓ choose · Enter moves · Esc returns to layouts"
                    },
                )
                .text_xs(),
            )
            .on_key_down(cx.listener(move |s, ev: &KeyDownEvent, w, cx| {
                if !s.move_window(w) || ev.prefer_character_input {
                    return;
                }
                let Some(menu) = s
                    .editor
                    .library
                    .form
                    .as_mut()
                    .and_then(|f| f.moves.as_mut())
                    .filter(|m| Arc::ptr_eq(&token, &m.token) && m.focus.is_focused(w))
                else {
                    return;
                };
                let n = menu.entries.len();
                let key = &ev.keystroke;
                let back = matches!(profile::resolve(key), Some(Command::Traverse(_)));
                if !back && key.modifiers != Default::default() {
                    return;
                }
                w.prevent_default();
                cx.stop_propagation();
                if ev.is_held {
                    return;
                }
                let choice = match key.key.as_str() {
                    _ if back => None,
                    "escape" => None,
                    "enter" | "space" => Some(menu.entries[menu.selected]),
                    "left" | "right" => {
                        if let Some(i) = tab_destination(
                            &menu.entries,
                            menu.selected,
                            menu.origin.tool.tab_list(menu.origin.tool.tab_group(menu.tab)),
                            menu.tab,
                            key.key == "right",
                        ) {
                            menu.selected = i;
                            menu.scroll.scroll_to_item(i);
                            cx.notify();
                        }
                        return;
                    }
                    "up" | "down" | "home" | "end" => {
                        menu.selected = match key.key.as_str() {
                            "up" => (menu.selected + n - 1) % n,
                            "down" => (menu.selected + 1) % n,
                            "home" => 0,
                            _ => n - 1,
                        };
                        menu.scroll.scroll_to_item(menu.selected);
                        cx.notify();
                        return;
                    }
                    _ => return,
                };
                s.move_choice(&token, choice, w, cx);
            }));
        Some(
            div()
                .absolute()
                .inset_0()
                .occlude()
                .pt(px(40.))
                .pr_2()
                .flex()
                .justify_end()
                .items_start()
                .child(body),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn named_layout_keeps_three_groups_and_the_lower_tool_across_a_fold() {
        let mut prefs = Layouts::default();
        prefs.tools[0].tabs.set(Tab::Lighting, true);
        prefs.tools[0].tabs.set(Tab::Cutscenes, true);
        prefs.tools[0].context_tabs.set(Tab::Materials, true);
        let to = Move::TransferTab(Tab::Lighting, TabGroup::Lower);
        assert!(!Move::choices(prefs, Tab::Lighting, false).contains(&to));

        prefs.tool_assets = true;
        let targets = Move::choices(prefs, Tab::Lighting, false);
        assert!(targets.contains(&to));
        assert!(targets.contains(&Move::TransferTab(Tab::Lighting, TabGroup::Context)));
        let placed = to.preview(prefs, None);
        assert_eq!(placed.current(), prefs.current());

        let named = Snapshot::new("Three docks".into(), placed).with_active_tool(Tab::Lighting);
        let bytes = serde_json::to_vec(&named).unwrap();
        let reopened: Snapshot = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(reopened.active_tool(), Some(Tab::Lighting));
        let mut restored = Layouts::default();
        reopened.apply(&mut restored);
        assert_eq!(restored, placed);

        let folded = Move::ToolAssets(false).preview(restored, None);
        assert_eq!(folded.tools, restored.tools);
        let return_to_tool = Move::TransferTab(Tab::Lighting, TabGroup::Tool);
        assert!(Move::choices(folded, Tab::Lighting, false).contains(&return_to_tool));
        assert!(return_to_tool.preview(folded, None).tools[0].lower_tabs.is_empty());
    }

    #[test]
    fn cross_dock_choice_previews_both_groups_and_undoes_the_transfer() {
        let mut original = Layouts::default();
        original.tools[0].tabs.set(Tab::Lighting, true);
        original.tools[0].context_tabs.set(Tab::Materials, true);
        let to = Move::TransferTab(Tab::Lighting, TabGroup::Context);
        assert!(Move::choices(original, Tab::Lighting, false).contains(&to));
        let next = to.preview(original, None);
        assert!(next.tools[0].tabs.is_empty());
        assert!(next.tools[0].context_tabs.iter().eq([Tab::Materials, Tab::Lighting]));
        assert_eq!(original.tools[1..], next.tools[1..]);
        let from = Move::TransferTab(Tab::Lighting, TabGroup::Tool);
        assert!(Move::choices(next, Tab::Lighting, false).contains(&from));
        assert_eq!(from.preview(next, None), original);
        let snapshot = Snapshot::new(String::new(), original);
        assert_eq!(Move::Undo.preview(next, Some(&snapshot)), original);
    }

    #[test]
    fn tab_preview_chooses_each_other_destination_without_writing_or_changing_scene_layout() {
        use Tab::{Lighting, Materials, Tools};
        let mut initial = Layouts::default();
        initial.tools[0].below = true;
        initial.tools[0].lower_fraction = 0.42;
        initial.place(
            Mode::Studio,
            Group::GamePreview,
            Some(floating::Placement::centered()),
        );
        for tab in [Lighting, Materials, Tools] {
            initial.tools[0].tabs.set(tab, true);
        }
        let tabs = initial.tools[0].tabs;
        let entries = Move::choices(initial, Materials, true);
        assert_eq!(
            entries
                .iter()
                .filter(|e| matches!(e, Move::TabPosition(..)))
                .count(),
            2
        );
        assert!(!entries.contains(&Move::TabPosition(Materials, 1)));
        let left = tab_destination(&entries, 0, tabs, Materials, false).unwrap();
        let right = tab_destination(&entries, 0, tabs, Materials, true).unwrap();
        assert_eq!(entries[left], Move::TabPosition(Materials, 0));
        assert_eq!(entries[right], Move::TabPosition(Materials, 2));
        assert_eq!(
            tab_destination(&entries, left, tabs, Materials, true),
            Some(right)
        );
        assert_eq!(
            tab_destination(&entries, right, tabs, Materials, false),
            Some(left)
        );
        assert_eq!(entries[entries.len() - 1], Move::Undo);
        assert_eq!(
            entries[entries.len() - 2],
            Move::Window(Group::GamePreview, false)
        );
        assert_eq!(
            entries[entries.len() - 3],
            Move::Window(Group::ScenePreview, true)
        );

        let before = Snapshot::new("Original".into(), initial);
        let moved = entries[left].preview(initial, None);
        assert!(initial.tools[0]
            .tabs
            .iter()
            .eq([Lighting, Materials, Tools]));
        assert!(moved.tools[0].tabs.iter().eq([Materials, Lighting, Tools]));
        let mut unchanged = moved;
        unchanged.tools[0].tabs = tabs;
        assert_eq!(unchanged, initial);
        assert_eq!(Move::Undo.preview(moved, Some(&before)), initial);
        let named = Snapshot::new("Reordered".into(), moved);
        let stored = serde_json::to_vec(&named).unwrap();
        let mut restored = initial;
        serde_json::from_slice::<Snapshot>(&stored)
            .unwrap()
            .apply(&mut restored);
        assert_eq!(restored, moved);
    }

    #[test]
    fn tab_movement_never_adds_an_unpinned_tool_or_moves_a_single_tab() {
        let mut initial = Layouts::default();
        initial.tools[0].tabs.set(Tab::Lighting, true);
        for tab in [Tab::Home, Tab::Lighting, Tab::Materials] {
            let entries = Move::choices(initial, tab, false);
            assert!(!entries.iter().any(|e| matches!(e, Move::TabPosition(..))));
            assert_eq!(
                tab_destination(&entries, 0, initial.tools[0].tabs, tab, true),
                None
            );
        }
        assert_eq!(
            Move::TabPosition(Tab::Lighting, 1).preview(initial, None),
            initial
        );
        assert_eq!(
            Move::TabPosition(Tab::Materials, 0).preview(initial, None),
            initial
        );
    }

    #[test]
    fn swap_keeps_each_width_and_mirrors_only_the_home_splitters() {
        let initial = Layouts::default();
        let moved = Move::Rails(true).preview(initial, None);
        assert_eq!(initial.current(), moved.current());
        assert!(moved.reversed(Tab::Home));
        assert!(!moved.reversed(Tab::Tools));
        assert_eq!(moved.rail_x(Tab::Home, 750., 1000.), 250.);
        assert_eq!(moved.rail_x(Tab::Tools, 750., 1000.), 750.);
        let saved = Snapshot::new("Modeling".into(), moved);
        let mut reloaded = Layouts::default();
        saved.apply(&mut reloaded);
        assert_eq!(moved, reloaded);
        reloaded.active = Mode::Playtest;
        assert!(!reloaded.reversed(Tab::Home));
        assert!(!Move::choices(reloaded, Tab::Home, false).contains(&Move::Rails(true)));
        assert_eq!(Move::Rails(false).preview(moved, None), initial);
    }
    #[test]
    fn simultaneous_rail_is_optional_per_preset_and_snapshot() {
        let before = Layouts::default();
        assert!(!before.stacked[0]);
        let on = Move::Stack(true);
        assert!(Move::choices(before, Tab::Home, false).contains(&on));
        let after = on.preview(before, None);
        assert_eq!(after.stacked, [true, false, false]);
        assert!(Move::choices(after, Tab::Lighting, false).contains(&Move::Stack(false)));
        let snapshot = Snapshot::new("Lighting".into(), after);
        let mut restored = before;
        snapshot.apply(&mut restored);
        assert_eq!(restored, after);
        let mut prior = serde_json::to_value(snapshot).unwrap();
        prior.as_object_mut().unwrap().remove("stacked");
        serde_json::from_value::<Snapshot>(prior)
            .unwrap()
            .apply(&mut restored);
        assert_eq!(restored, before);
        let detached = Move::Window(Group::Hierarchy, true).preview(before, None);
        assert!(!Move::choices(detached, Tab::Home, false).contains(&on));
        assert!(!Move::choices(before, Tab::Review, false).contains(&on));
        let playtest = Layouts {
            active: Mode::Playtest,
            ..before
        };
        assert!(!Move::choices(playtest, Tab::Home, false).contains(&on));
    }
    #[test]
    fn custom_dock_window_preserves_tabs_and_geometry_in_named_layouts() {
        let mut prefs = Layouts::default();
        let place = prefs.placement(Mode::Studio, Group::Tool1);
        assert_eq!(place, None);
        prefs.place(Mode::Studio, Group::Tool1, Some(floating::Placement::centered()));
        assert_eq!(prefs.placement(Mode::Studio, Group::Tool1), None);
        prefs.tools[0] = prefs.tools[0].split_tab(Tab::Lighting, Pane::Scene, Edge::Left, 0.25, false).unwrap();
        let base = prefs;
        let option = Move::Window(Group::Tool1, true);
        assert!(Move::choices(prefs, Tab::Lighting, false).contains(&option));
        let mut detached = option.preview(prefs, None);
        assert!(detached.tools[0].remember_floating_tab(Tab::Lighting));
        let saved = Snapshot::new("Lighting desk".to_owned(), detached).with_active_tool(Tab::Lighting);
        let serialized = serde_json::to_vec(&saved).unwrap();
        let restored: Snapshot = serde_json::from_slice(&serialized).unwrap();
        restored.apply(&mut prefs);
        assert_eq!(prefs, detached);
        assert_eq!(restored.active_tool(), Some(Tab::Lighting));
        assert_eq!(prefs.tools[0].restored_floating_tab(), Some(Tab::Lighting));
        assert_eq!(Move::DockAll.preview(detached, None), base);
        prefs.tools[0].forget_tab(Tab::Lighting);
        assert_eq!(prefs.placement(Mode::Studio, Group::Tool1), None);
        assert!(prefs.tools[0].valid());
    }

    #[test]
    fn choose_destinations_without_inverting_already_moved_panels() {
        let initial = Layouts::default();
        let mut next = initial;
        for group in Group::ALL.into_iter().filter(|group| group.tool_index().is_none()) {
            let to_window = Move::Window(group, true);
            assert!(Move::choices(next, Tab::Home, false).contains(&to_window));
            next = to_window.preview(next, None);
            assert_eq!(to_window.preview(next, None), next);
            assert!(Move::choices(next, Tab::Home, false).contains(&Move::Window(group, false)));
            assert!(Move::choices(next, Tab::Home, false).contains(&Move::DockAll));
        }
        assert_eq!(Move::DockAll.preview(next, None), initial);
        let saved = Snapshot::new(String::new(), next);
        let below = Move::Tool(true).preview(next, None);
        assert!(below.tools[0].below);
        assert_eq!(Move::Undo.preview(below, Some(&saved)), next);
    }
}

#[test]
fn scene_and_game_monitors_round_trip_without_resizing_the_legacy_three_pane_payload() {
    let original = Layouts::default();
    let old = serde_json::to_value(original).unwrap();
    assert!(old.get("previews").is_none());
    let mut prefs: Layouts = serde_json::from_value(old.clone()).unwrap();
    for g in [Group::ScenePreview, Group::GamePreview] {
        let open = Move::Window(g, true);
        assert!(Move::choices(prefs, Tab::Home, false).contains(&open));
        prefs = open.preview(prefs, None);
        assert_eq!(open.preview(prefs, None), prefs);
        assert!(prefs.placement(Mode::Studio, g).is_some());
        assert!(prefs.placement(Mode::Playtest, g).is_none());
        assert!(prefs.placement(Mode::Review, g).is_none());
    }
    assert_eq!(
        serde_json::to_value(prefs).unwrap()["windows"],
        old["windows"]
    );
    let saved = Snapshot::new("Live reference".into(), prefs);
    let copy: Snapshot = serde_json::from_slice(&serde_json::to_vec(&saved).unwrap()).unwrap();
    assert!(copy.description().contains("Scene preview, Game preview"));
    let closed = Move::Window(Group::ScenePreview, false).preview(prefs, None);
    assert!(closed
        .placement(Mode::Studio, Group::ScenePreview)
        .is_none());
    assert!(closed.placement(Mode::Studio, Group::GamePreview).is_some());
    assert_eq!(Move::Undo.preview(closed, Some(&copy)), prefs);
    assert_eq!(
        serde_json::to_value(Move::DockAll.preview(prefs, None)).unwrap(),
        old
    );
}
