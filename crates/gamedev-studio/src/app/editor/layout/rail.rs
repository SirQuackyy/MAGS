//! Keep the real hierarchy and the existing tool navigator mounted together.
//! Only the arrangement is persisted. Focus, keyboard cursor, scroll and
//! selection are scoped to the running editor.
use super::*;
use gpui::{Div, FocusHandle, ScrollHandle};

const MIN_HEIGHT: f32 = 580.;

fn stack_height(height: f32) -> Option<f32> {
    (height.is_finite() && height >= MIN_HEIGHT).then(|| (height * 0.30).clamp(170., 310.))
}

#[derive(Default)]
pub(super) struct Rail {
    focus: Option<Arc<FocusHandle>>,
    #[cfg(debug_assertions)]
    focused: std::cell::Cell<bool>,
    #[cfg(debug_assertions)]
    page_requests: usize,
    scroll: ScrollHandle,
    selected: Option<Entry>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::app::editor) enum Entry {
    Family(&'static str, bool),
    Page(Tab),
    Tool(Tab, &'static str),
}

// Record actual scroll child indices including noninteractive section headers.
// A remembered destination that disappeared must not become another page.
#[derive(Default)]
pub(in crate::app::editor) struct Rows {
    entries: Vec<(usize, Entry)>,
    count: usize,
    focused: bool,
    selected: Option<Entry>,
    pub(in crate::app::editor) scroll: ScrollHandle,
}
impl Rows {
    pub(in crate::app::editor) fn heading(&mut self) {
        self.count += 1;
    }
    pub(in crate::app::editor) fn push(&mut self, entry: Entry) -> bool {
        let highlight = self.focused
            && self
                .selected
                .map_or(self.entries.is_empty(), |e| e == entry);
        self.entries.push((self.count, entry));
        self.count += 1;
        highlight
    }
    fn current(&self, selected: Option<Entry>) -> Option<usize> {
        match selected {
            None if !self.entries.is_empty() => Some(0),
            Some(value) => self.entries.iter().position(|(_, row)| *row == value),
            _ => None,
        }
    }
    fn navigate(&self, selected: Option<Entry>, key: &str) -> Option<(usize, Entry)> {
        let len = self.entries.len();
        if len == 0 {
            return None;
        }
        let pos = self.current(selected);
        let next = match key {
            "home" => 0,
            "end" => len - 1,
            "up" => (pos.unwrap_or(0) + len - 1) % len,
            "down" => pos.map_or(0, |i| (i + 1) % len),
            _ => return None,
        };
        Some(self.entries[next])
    }
}

impl Editor {
    pub(in crate::app::editor) fn rail_setup(
        &mut self,
        available: bool,
        tab: Tab,
        w: &mut Window,
        owner: &FocusHandle,
        cx: &mut Context<StudioApp>,
    ) -> Option<f32> {
        let height = stack_height(self.rail_height(tab, w.viewport_size().height.into()));
        let stacked = available && self.layouts.stacked[self.mode as usize] && height.is_some();
        let rail = &mut self.library.rail;
        if stacked {
            rail.focus
                .get_or_insert_with(|| Arc::new(cx.focus_handle().tab_stop(true)));
            height
        } else {
            if rail.focus.take().is_some_and(|focus| focus.is_focused(w)) {
                w.focus(owner, cx);
            }
            None
        }
    }

    pub(in crate::app::editor) fn rail_header(
        &self,
        tab: Tab,
        width: f32,
        stacked: bool,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let compact = width < 218.;
        let mode = self.mode;
        let chip = |id: &'static str, name: &'static str, active: bool, hint: &'static str| {
            div()
                .id(id)
                .h(px(23.))
                .flex_none()
                .flex()
                .items_center()
                .px_1()
                .when(compact, |d| d.text_xs())
                .rounded_sm()
                .cursor_pointer()
                .tooltip(crate::app::perf::tip(hint))
                .when(active, |d| d.bg(rgb(0x2858c9)))
                .hover(|d| d.bg(rgb(0x404858)))
                .child(name)
        };
        let both = chip(
            "hierarchy-tools",
            if stacked { "Tabs" } else { "Both" },
            false,
            if stacked {
                "Switch back to separate Hierarchy and Tools tabs"
            } else {
                "Show Hierarchy and Tools together above Workspace"
            },
        );
        let both = both.on_click(cx.listener(move |s, _, w, cx| {
            if !s.can_use_rail(tab, w)
                || s.editor.mode != mode
                || s.editor.layouts.stacked[mode as usize] != stacked
            {
                return;
            }
            w.focus(&s.pane_focus(w), cx);
            let e = &mut s.editor;
            e.layouts.stacked[mode as usize] = !stacked;
            e.save_layout();
            cx.notify();
        }));
        let both = self.rail_measure("rail-toggle", div().flex_none().child(both));
        shell::strip()
            .child(
                chip(
                    "rail-tree",
                    if compact { "Tree" } else { "Hierarchy" },
                    self.panel == Panel::Hierarchy && (tab == Tab::Home || self.dock.scene_focus)
                        || (!stacked && tab != Tab::Home && self.dock.tree),
                    "Focus Hierarchy",
                )
                .on_click(cx.listener(move |s, _, w, cx| {
                    if !s.can_use_rail(tab, w) {
                        return;
                    }
                    w.focus(&s.pane_focus(w), cx);
                    s.editor.dock.tree = true;
                    s.editor.dock.select_scene();
                    s.editor.panel = Panel::Hierarchy;
                    cx.notify();
                })),
            )
            .when(!stacked, |d| {
                d.child(
                    chip(
                        "rail-tools",
                        "Tools",
                        tab != Tab::Home && !self.dock.tree,
                        "Browse tools",
                    )
                    .on_click(cx.listener(move |s, _, w, cx| {
                        if !s.can_use_rail(tab, w) {
                            return;
                        }
                        w.focus(&s.pane_focus(w), cx);
                        if tab == Tab::Home {
                            s.editor_command(Command::Page(Tab::Tools), cx);
                        } else {
                            s.editor.dock.tree = false;
                            s.editor.dock.scene_focus = false;
                            cx.notify();
                        }
                    })),
                )
            })
            .child(div().flex_1())
            .child(both)
    }

    pub(in crate::app::editor) fn both_available(&self, tab: Tab, height: f32) -> bool {
        self.mode != Mode::Playtest
            && !self.detached(Group::Hierarchy)
            && !self.maximized
            && tab != Tab::Review
            && (tab == Tab::Home || !self.dock.expanded)
            && stack_height(self.rail_height(tab, height)).is_some()
    }

    pub(in crate::app::editor) fn rail_measure(&self, _name: &'static str, panel: Div) -> Div {
        #[cfg(debug_assertions)]
        if self.lab.is_some() && std::env::var("MAGS_LAYOUT_PHASE").as_deref() == Ok("rail") {
            let hit = self.lab_targets.clone();
            return panel.relative().child(
                gpui::canvas(
                    |_, _, _| {},
                    move |bounds, _, _, _| {
                        hit.borrow_mut().insert(_name, bounds);
                    },
                )
                .absolute()
                .inset_0()
                .size_full(),
            );
        }
        panel
    }

    #[cfg(debug_assertions)]
    pub(super) fn rail_has_focus(&self, w: &Window) -> bool {
        self.library
            .rail
            .focus
            .as_ref()
            .is_some_and(|f| f.is_focused(w))
    }

    #[cfg(debug_assertions)]
    pub(super) fn rail_trace(&self, tab: Tab) -> Value {
        let state = &self.library.rail;
        let bounds = self.lab_targets.borrow();
        let block = |id: &'static str| {
            bounds.get(id).map(|b| {
                [
                    f32::from(b.origin.y),
                    f32::from(b.size.height),
                    f32::from(b.size.width),
                ]
            })
        };
        json!({
            "tab":format!("{tab:?}"),
            "on":self.layouts.stacked[self.mode as usize],
            "mounted":state.focus.is_some(),
            "focused":state.focus.is_some() && state.focused.get(),
            "row":state.selected.map(|row|format!("{row:?}")),
            "requests":state.page_requests,
            "scroll":f32::from(state.scroll.offset().y),
            "sceneFocus":self.dock.scene_focus,
            "treeFocus":self.dock.tree && self.panel == Panel::Hierarchy,
            "tree":block("rail-hierarchy"), "tools":block("rail-list"),
            "workspace":block("rail-workspace"),
        })
    }

    pub(in crate::app::editor) fn stacked_tools(
        &self,
        tab: Tab,
        height: f32,
        w: &Window,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let rail = &self.library.rail;
        let focus = rail.focus.as_ref().expect("stacked rail initialized");
        let focused = focus.is_focused(w);
        #[cfg(debug_assertions)]
        rail.focused.set(focused);
        let mut rows = Rows {
            scroll: rail.scroll.clone(),
            focused,
            selected: rail.selected,
            ..Default::default()
        };
        let tools = routes::rail(tab, self.open_family, &self.tool_list, Some(&mut rows), cx);
        let open = self.open_family;
        let target = focus.clone();
        let header = shell::strip()
            .id("focus-tools")
            .cursor_pointer()
            .hover(|d| d.bg(rgb(0x364767)))
            .when(focused, |d| d.bg(rgb(0x284e9c)))
            .tooltip(crate::app::perf::tip(
                "Browse tools · ↑ ↓ to move · Enter to open · Escape returns to Hierarchy",
            ))
            .child(div().px_1().child("Tools"))
            .child(div().flex_1())
            .child(div().text_xs().px_1().child(if focused {
                "↑↓  Enter"
            } else {
                "Browse  ↑↓"
            }))
            .on_click(cx.listener(move |s, _, w, cx| {
                if !s.can_use_rail(tab, w)
                    || !s
                        .editor
                        .library
                        .rail
                        .focus
                        .as_ref()
                        .is_some_and(|f| Arc::ptr_eq(f, &target))
                {
                    return;
                }
                s.editor.dock.scene_focus = false;
                s.editor.dock.tree = false;
                w.focus(&target, cx);
                cx.notify();
            }));
        let header = self.rail_measure("rail-browse", div().flex_none().child(header));
        let target = focus.clone();
        let body = shell::col()
            .id("stacked-tools")
            .flex_none()
            .h(px(height))
            .track_focus(focus)
            .border_t_1()
            .border_color(rgb(0x111318))
            .child(header)
            .child(tools)
            .on_key_down(cx.listener(move |s, ev: &KeyDownEvent, w, cx| {
                #[cfg(debug_assertions)]
                if ev.keystroke.key == "enter" && s.editor.lab.is_some()
                    && std::env::var("MAGS_LAYOUT_PHASE").as_deref() == Ok("rail")
                {
                    println!("MAGS_RAIL_ENTER active={} focused={} allowed={} matching={} selected={} held={} ime={}",
                        w.is_window_active(), target.is_focused(w), s.can_use_rail(tab,w),
                        s.editor.open_family == open,
                        rows.current(s.editor.library.rail.selected).is_some(),
                        ev.is_held, ev.prefer_character_input);
                }
                if !s.can_use_rail(tab, w)
                    || s.editor.open_family != open
                    || !s
                        .editor
                        .library
                        .rail
                        .focus
                        .as_ref()
                        .is_some_and(|f| Arc::ptr_eq(f, &target))
                    || !target.is_focused(w)
                    || ev.prefer_character_input
                {
                    return;
                }
                let key = &ev.keystroke;
                let palette = matches!(profile::resolve(key), Some(Command::Palette));
                if !palette
                    && (key.modifiers != Default::default()
                        || !matches!(
                            key.key.as_str(),
                            "up" | "down"
                                | "home"
                                | "end"
                                | "left"
                                | "right"
                                | "escape"
                                | "space"
                                | "enter"
                        ))
                {
                    return;
                }
                w.prevent_default();
                cx.stop_propagation();
                if palette {
                    if !ev.is_held {
                        s.open_palette(w, cx);
                    }
                    return;
                }
                let key = key.key.as_str();
                let rail = &mut s.editor.library.rail;
                if let Some((idx, row)) = rows.navigate(rail.selected, key) {
                    rail.selected = Some(row);
                    rail.scroll.scroll_to_item(idx);
                    cx.notify();
                    return;
                }
                if ev.is_held {
                    return;
                }
                if key == "escape" {
                    w.focus(&s.pane_focus(w), cx);
                    s.editor.dock.tree = true;
                    s.editor.dock.select_scene();
                    s.editor.panel = Panel::Hierarchy;
                    cx.notify();
                    return;
                }
                let Some(i) = rows.current(rail.selected) else {
                    return;
                };
                let (idx, row) = rows.entries[i];
                match row {
                    Entry::Family(name, expanded) => {
                        if (key == "left" && !expanded) || (key == "right" && expanded) {
                            return;
                        }
                        rail.selected = Some(Entry::Family(name, !expanded));
                        rail.scroll.scroll_to_item(idx);
                        s.editor.open_family = Some((tab, if expanded { "" } else { name }));
                        cx.notify();
                    }
                    _ if key == "left" || key == "right" => (),
                    Entry::Page(page) => {
                        #[cfg(debug_assertions)]
                        {
                            rail.page_requests += 1;
                        }
                        w.focus(&s.pane_focus(w), cx);
                        s.editor.open_family = None;
                        s.editor_command(Command::Page(page), cx);
                    }
                    Entry::Tool(page, id) => {
                        if !s.editor.tool_list.pinned(id)
                            && !s.editor.tool_list.recent.iter().any(|t| t == id)
                        {
                            return;
                        }
                        w.focus(&s.pane_focus(w), cx);
                        s.editor_command(Command::Locate(page, id), cx);
                    }
                }
            }));
        self.rail_measure(
            "rail-list",
            shell::col().flex_none().h(px(height)).child(body),
        )
    }
}

impl StudioApp {
    fn can_use_rail(&self, tab: Tab, w: &Window) -> bool {
        let e = &self.editor;
        self.tab == tab
            && self.editor_visible()
            && self.editor_unobstructed()
            && e.windows.main == Some(w.window_handle())
            && w.is_window_active()
            && e.both_available(tab, w.viewport_size().height.into())
            && !e.capture
            && e.camera_drag.is_none()
            && e.drag.is_none()
            && e.resizing.is_none()
            && !e.components.field_open()
            && e.delete_review.is_none()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn scrolling_tracks_painted_children_and_preserves_identity() {
        let mut rows = Rows::default();
        let first = Entry::Tool(Tab::Lighting, "lighting_bake");
        let last = Entry::Page(Tab::Lighting);
        rows.heading();
        rows.push(first);
        rows.heading();
        rows.push(last);
        assert_eq!(rows.navigate(None, "up"), Some((3, last)));
        assert_eq!(rows.navigate(Some(last), "down"), Some((1, first)));
        assert_eq!(rows.navigate(None, "end"), Some((3, last)));
        assert_eq!(rows.current(Some(Entry::Page(Tab::Home))), None);
        assert_eq!(
            rows.navigate(Some(Entry::Page(Tab::Home)), "down"),
            Some((1, first))
        );
        assert_eq!(Rows::default().navigate(None, "down"), None);
    }
    #[test]
    fn short_windows_keep_the_tabs_and_do_not_squeeze_out_the_tree() {
        assert_eq!(stack_height(579.), None);
        for h in [580., 680., 768., 1024., 1440.] {
            let tools = stack_height(h).unwrap();
            assert!((170.0..=310.0).contains(&tools));
            // Toolbar, rail header, workspace summary, dividers and status bar.
            assert!(h - tools - 270. >= 130.);
        }
    }
}
