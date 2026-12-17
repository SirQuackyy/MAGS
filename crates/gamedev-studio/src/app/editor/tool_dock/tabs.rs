//! A saved tool tab carries only a stable router ID. Restoring the layout
//! never opens a project, resumes an operation or restores a transcript.
use super::*;
use crate::app::nav;
use serde::{Deserializer, Serializer};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(in crate::app::editor) struct Tabs([Option<Tab>; 6]);

impl Tabs {
    pub(in crate::app::editor) fn iter(&self) -> impl Iterator<Item = Tab> + '_ {
        self.0.iter().copied().flatten()
    }
    pub(in crate::app::editor) fn is_empty(&self) -> bool {
        self.0[0].is_none()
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

impl Dock {
    fn adjacent_tool(&self, tabs: Tabs, tab: Tab, right: bool) -> Option<usize> {
        // The visible side pane (Hierarchy, Inputs or Codex) is independent
        // of focus. Text-field focus is checked against the actual GPUI window.
        if self.history.first() != Some(&tab) || self.moving.is_some() || self.scene_focus {
            return None;
        }
        tabs.adjacent(tab, right)
    }
}

impl StudioApp {
    // The palette queries eligibility while its own text field has focus. All
    // dispatch paths separately require a foreground main window and no modal.
    pub(in crate::app) fn tool_tab_destination(&self, right: bool) -> Option<usize> {
        let e = &self.editor;
        if !self.editor_visible()
            || e.mode != e.layouts.active
            || self.tab == Tab::Home
            || (self.tab == Tab::Review && !e.review_with_scene())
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
            .adjacent_tool(e.layouts.tools[e.mode as usize].tabs, self.tab, right)
    }

    pub(in crate::app::editor) fn tool_tab_move_focused(&self, w: &Window, right: bool) -> bool {
        w.is_window_active()
            && self.editor.windows.main == Some(w.window_handle())
            && self.focus.is_focused(w)
            && self.editor_unobstructed()
            && self.tool_tab_destination(right).is_some()
    }

    pub(in crate::app::editor) fn move_tool_tab(&mut self, right: bool, cx: &mut Context<Self>) {
        if !self.editor_unobstructed()
            || self.editor.windows.main.is_none()
            || self.editor.windows.main != cx.active_window()
        {
            return;
        }
        let Some(to) = self.tool_tab_destination(right) else {
            return;
        };
        let e = &mut self.editor;
        if e.layouts.tools[e.mode as usize].tabs.move_to(self.tab, to) {
            e.dock.tab_scroll.scroll_to_item(to);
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
    cx: &Context<StudioApp>,
) -> Option<gpui::AnyElement> {
    let mode = e.mode;
    let tabs = e.layouts.tools[mode as usize].tabs;
    if tabs.is_empty() {
        return None;
    }
    let mut strip = shell::strip()
        .id("layout-tool-tabs")
        .track_scroll(&e.dock.tab_scroll)
        .overflow_x_scroll();
    for tab in tabs.iter() {
        let measure = |button: gpui::Stateful<gpui::Div>, _remove: bool| {
            #[cfg(debug_assertions)]
            if let Some(key) = match (tab, _remove) {
                (Tab::Lighting, false) => Some("layout-open-lighting"),
                (Tab::Lighting, true) => Some("layout-forget-lighting"),
                (Tab::Materials, false) => Some("layout-open-materials"),
                (Tab::Materials, true) => Some("layout-forget-materials"),
                _ => None,
            } {
                return button.relative().children(super::edges::mark(e, key));
            }
            button
        };
        let visit = Arc::downgrade(&e.dock.visit_token);
        let remove = visit.clone();
        let id = nav::meta(tab).id;
        strip = strip.child(
            shell::row()
                .flex_none()
                .gap_0()
                .rounded_md()
                .when(current == tab, |d| d.bg(rgb(0x274573)))
                .child(
                    div()
                        .id(SharedString::from(format!("layout-open-{id}")))
                        .map(|button| measure(button, false))
                        .px_2()
                        .py_1()
                        .cursor_pointer()
                        .child(routes::title(tab))
                        .when(current == tab, |button| {
                            let labels = [false, true]
                                .into_iter()
                                .filter(|right| tabs.adjacent(tab, *right).is_some())
                                .map(|right| shortcuts::label(Command::MoveToolTab(right)))
                                .collect::<Vec<_>>();
                            button.when(!labels.is_empty(), |b| {
                                b.tooltip(crate::app::perf::tip(labels.join("\n")))
                            })
                        })
                        .hover(|d| d.bg(rgb(0x37527a)))
                        .on_click(cx.listener(move |app, _, w, cx| {
                            if !valid(app, w, cx, mode, tabs, &visit) {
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
                            if !valid(app, w, cx, mode, tabs, &remove) {
                                return;
                            }
                            let e = &mut app.editor;
                            if e.layouts.tools[mode as usize].tabs.set(tab, false) {
                                e.save_layout();
                                cx.notify();
                            }
                        })),
                ),
        );
    }
    Some(strip.into_any_element())
}

fn valid(
    app: &StudioApp,
    w: &Window,
    cx: &gpui::App,
    mode: Mode,
    tabs: Tabs,
    visit: &std::sync::Weak<()>,
) -> bool {
    let e = &app.editor;
    w.is_window_active()
        && cx.active_window() == Some(w.window_handle())
        && e.windows.main == Some(w.window_handle())
        && app.editor_unobstructed()
        && e.mode == mode
        && e.layouts.tools[mode as usize].tabs == tabs
        && e.dock.moving.is_none()
        && visit.ptr_eq(&Arc::downgrade(&e.dock.visit_token))
}

#[cfg(test)]
mod tests {
    use super::*;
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
    fn saved_tool_tabs_are_bounded_stable_and_never_evict_another_tool() {
        let mut tabs = Tabs::default();
        assert!(!tabs.set(Tab::Home, true));
        let pages: Vec<_> = nav::ALL
            .iter()
            .copied()
            .filter(|t| *t != Tab::Home)
            .take(7)
            .collect();
        for &t in &pages[..6] {
            assert!(tabs.set(t, true));
            assert!(!tabs.set(t, true));
        }
        assert!(!tabs.set(pages[6], true));
        assert!(tabs.set(pages[2], false));
        assert!(!tabs.set(pages[2], false));
        assert!(tabs.set(pages[6], true));
        assert_eq!(
            tabs.iter().collect::<Vec<_>>(),
            pages
                .into_iter()
                .enumerate()
                .filter_map(|(i, t)| (i != 2).then_some(t))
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
