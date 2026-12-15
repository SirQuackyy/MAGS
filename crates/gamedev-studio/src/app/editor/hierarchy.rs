//! Projection of the bounded Editor snapshot. All commands still target an
//! Editor ID and revision. Labels and indices are only for presentation.
use super::shell::{col, label, row};
use super::*;
use crate::widgets::{InputEvent, TextInput};
use gpui::{Div, ScrollHandle};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct Node {
    parent: Option<usize>,
    branch: bool,
    depth: usize,
    label: String,
    scene: String,
    path: String,
    search: String,
}

#[derive(Default)]
pub(super) struct Hierarchy {
    nodes: Vec<Node>,
    folded: HashSet<String>,
    scroll: ScrollHandle,
    pub(super) search: Option<Entity<TextInput>>,
    cursor: usize,
    last_query: String,
    focus_search: Option<bool>,
    frame_after_select: Option<String>,
    pending_select: Option<String>,
    limited: bool,
}

fn key(v: &Value) -> &str {
    v["id"].as_str().unwrap_or_default()
}

impl Hierarchy {
    pub(super) fn rebuild(&mut self, rows: &[Value], limited: bool) {
        self.nodes.clear();
        self.limited = limited;
        self.cursor = 0;
        let mut ancestors = Vec::<usize>::new();
        let mut siblings = HashMap::new();
        let mut present = HashSet::new();
        for (i, r) in rows.iter().enumerate() {
            let scene = r["scene"].as_str().unwrap_or_default();
            let name = r["name"].as_str().unwrap_or("Object");
            if i > 0 && self.nodes[i - 1].scene != scene {
                ancestors.clear()
            }
            ancestors.truncate(r["depth"].as_u64().unwrap_or(0).min(64) as usize);
            let parent = ancestors.last().copied();
            if let Some(p) = parent {
                self.nodes[p].branch = true
            }
            let peers = siblings.entry((scene, parent, name)).or_insert(0usize);
            *peers += 1;
            let label = if *peers > 1 {
                format!("{name}  ·  {}", *peers)
            } else {
                name.to_owned()
            };
            let mut path = parent.map_or_else(
                || scene.trim_start_matches("Assets/").to_string(),
                |p| self.nodes[p].path.clone(),
            );
            if !path.is_empty() {
                path.push_str("  /  ")
            }
            path.push_str(&label);
            self.nodes.push(Node {
                parent,
                depth: ancestors.len(),
                path,
                label,
                scene: scene.into(),
                search: format!("{name} {scene}").to_lowercase(),
                ..Default::default()
            });
            ancestors.push(i);
            present.insert(key(r));
        }
        self.folded.retain(|id| present.contains(id.as_str()));
    }
    fn visible(&self, rows: &[Value], query: &str) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        let words = query.split_whitespace().collect::<Vec<_>>();
        let mut below = None;
        let mut list = Vec::with_capacity(self.nodes.len());
        for (i, node) in self.nodes.iter().enumerate() {
            if !words.is_empty() {
                if words.iter().all(|word| node.search.contains(word)) {
                    list.push(i)
                }
                continue;
            }
            if below.is_some_and(|d| node.depth > d) {
                continue;
            }
            below = None;
            list.push(i);
            if node.branch && self.folded.contains(key(&rows[i])) {
                below = Some(node.depth)
            }
        }
        list
    }
    fn reveal(&mut self, rows: &[Value], i: usize) {
        let mut parent = self.nodes[i].parent;
        while let Some(p) = parent {
            self.folded.remove(key(&rows[p]));
            parent = self.nodes[p].parent;
        }
        if let Some(pos) = self.visible(rows, "").iter().position(|&n| n == i) {
            self.scroll.scroll_to_item(pos)
        }
    }
    fn toggle(&mut self, id: &str) {
        if !self.folded.remove(id) {
            self.folded.insert(id.to_owned());
        }
    }
    pub(super) fn clear_requests(&mut self) {
        self.pending_select = None;
        self.frame_after_select = None;
    }
    pub(super) fn selected_path(&self, rows: &[Value], id: Option<&str>) -> Option<String> {
        let id = id.filter(|s| !s.is_empty())?;
        let i = rows.iter().position(|r| key(r) == id)?;
        self.nodes.get(i).map(|n| n.path.clone())
    }
}

impl Editor {
    fn choose_row(&mut self, id: &str, frame: bool) {
        if !self.modern || id.is_empty() || !self.connected || self.drag.is_some() {
            return;
        }
        if self.busy {
            if frame && self.tree.pending_select.as_deref() == Some(id) {
                self.tree.frame_after_select = Some(id.to_owned());
            }
            return;
        }
        if key(&self.state["selection"]) == id {
            if frame && self.state["playing"] == false {
                self.still = None;
                self.object("frame", json!({}));
            }
            return;
        }
        self.object("select", json!({"id":id}));
        if self.busy {
            self.tree.pending_select = Some(id.to_owned());
            self.tree.frame_after_select = frame.then(|| id.to_owned());
        }
    }
    pub(super) fn selection_receipt(&mut self, args: &Value) {
        let id = key(args);
        let frame = self.tree.frame_after_select.as_deref() == Some(id)
            && self.tree.pending_select.as_deref() == Some(id)
            && key(&self.state["selection"]) == id;
        self.tree.clear_requests();
        if frame && self.state["playing"] == false {
            self.still = None;
            self.object("frame", json!({}));
        }
    }
    pub(super) fn tree_nav(&mut self, cmd: Command, cx: &mut Context<StudioApp>) {
        if self.busy || self.drag.is_some() || !self.modern {
            return;
        }
        let query = self
            .tree
            .search
            .as_ref()
            .map(|s| s.read(cx).text.as_str())
            .unwrap_or_default();
        let visible = self.tree.visible(&self.rows, query);
        let active = key(&self.state["selection"]);
        let current = visible.iter().position(|&i| key(&self.rows[i]) == active);
        let position = match (current, cmd) {
            (None, Command::Row(_)) => 0,
            (Some(n), Command::Row(true)) => n.saturating_sub(1),
            (Some(n), Command::Row(false)) => (n + 1).min(visible.len() - 1),
            (Some(n), Command::Branch(expand)) if query.is_empty() => {
                let node = &self.tree.nodes[visible[n]];
                if node.branch && self.tree.folded.contains(active) == expand {
                    self.tree.toggle(active);
                    return;
                } else if expand && node.branch {
                    n + 1
                } else if !expand {
                    let Some(parent) = node.parent else { return };
                    let Some(index) = visible.iter().position(|&x| x == parent) else {
                        return;
                    };
                    index
                } else {
                    return;
                }
            }
            _ => return,
        };
        if let Some(&i) = visible.get(position) {
            self.tree.scroll.scroll_to_item(position);
            let id = key(&self.rows[i]).to_owned();
            self.choose_row(&id, false);
        }
    }
    pub(super) fn find_object(&mut self, cx: &mut Context<StudioApp>) {
        self.panel = Panel::Hierarchy;
        self.tree.focus_search = Some(true);
        if self.tree.search.is_some() {
            return;
        }
        let input = cx.new(|cx| TextInput::new(cx, "Find in Hierarchy", false));
        cx.observe(&input, |app, field, cx| {
            let tree = &mut app.editor.tree;
            if tree.search.as_ref() == Some(&field) {
                let text = field.read(cx).text.clone();
                if tree.last_query != text {
                    tree.last_query = text;
                    tree.cursor = 0;
                    tree.scroll.scroll_to_item(0);
                    cx.notify();
                }
            }
        })
        .detach();
        cx.subscribe(&input, |app, field, ev: &InputEvent, cx| {
            if (app.tab != Tab::Home && !app.editor.dock.tree)
                || app.editor.tree.search.as_ref() != Some(&field)
            {
                return;
            }
            let editor = &mut app.editor;
            let t = &mut editor.tree;
            let visible = t.visible(&editor.rows, &field.read(cx).text);
            match ev {
                InputEvent::Nav(step) if !visible.is_empty() => {
                    t.cursor =
                        (t.cursor as i64 + *step as i64).rem_euclid(visible.len() as i64) as usize;
                    t.scroll.scroll_to_item(t.cursor);
                }
                InputEvent::Submit(_) if editor.modern && !editor.busy => {
                    if let Some(&i) = visible.get(t.cursor) {
                        t.reveal(&editor.rows, i);
                        let id = key(&editor.rows[i]).to_owned();
                        t.close_search();
                        editor.choose_row(&id, false);
                    }
                }
                InputEvent::Cancel => t.close_search(),
                _ => (),
            }
            cx.notify()
        })
        .detach();
        self.tree.last_query.clear();
        self.tree.cursor = 0;
        self.tree.search = Some(input);
    }
}

impl Hierarchy {
    pub(super) fn close_search(&mut self) {
        self.search = None;
        self.last_query.clear();
        self.focus_search = Some(false);
    }
}

impl StudioApp {
    pub(super) fn hierarchy_tree(
        &mut self,
        w: &mut Window,
        cx: &mut Context<Self>,
        shown: bool,
    ) -> Div {
        use gpui::InteractiveElement;
        let owner = self.pane_focus(w);
        let e = &mut self.editor;
        if !shown {
            return div();
        }
        let tree = &mut e.tree;
        if let Some(search) = tree.focus_search.take() {
            if let Some(input) = tree.search.as_ref().filter(|_| search) {
                w.focus(&input.read(cx).focus_handle(), cx);
            } else {
                w.focus(&owner, cx)
            }
        }
        let query = tree
            .search
            .as_ref()
            .map(|input| input.read(cx).text.as_str())
            .unwrap_or_default();
        let visible = tree.visible(&e.rows, query);
        let mut list = div()
            .id("scene-tree")
            .track_scroll(&tree.scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_1();
        let active = key(&e.state["selection"]);
        let filtering = !query.trim().is_empty();
        let mut previous = None;
        for (n, &i) in visible.iter().enumerate() {
            let node = &tree.nodes[i];
            let object = &e.rows[i];
            let id = key(object).to_owned();
            let second = id.clone();
            let indent = if filtering { 0 } else { node.depth.min(12) };
            let section = previous.is_some_and(|scene: &str| scene != node.scene)
                || n == 0 && node.scene != e.state["activeScene"].as_str().unwrap_or_default();
            previous = Some(&node.scene);
            let branch = node.branch && !filtering && !id.is_empty();
            let folded = tree.folded.contains(&id);
            let cursor = tree.search.is_some() && n == tree.cursor;
            let line = row()
                .id(("object", i))
                .rounded_sm()
                .pl(px(2. + indent as f32 * 10.))
                .pr_1()
                .h(px(23.))
                .when(!id.is_empty() && active == id, |d| d.bg(rgb(0x2858c9)))
                .when(cursor, |d| d.border_1().border_color(rgb(0x98baff)))
                .hover(|d| d.bg(rgb(0x394963)))
                .child(
                    div()
                        .id(("fold", i))
                        .w(px(14.))
                        .flex_none()
                        .text_center()
                        .when(branch, |d| {
                            d.cursor_pointer()
                                .hover(|d| d.bg(rgb(0x556284)))
                                .child(if folded { "›" } else { "⌄" })
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    w.focus(&s.pane_focus(w), cx);
                                    s.editor.dock.select_scene();
                                    s.editor.panel = Panel::Hierarchy;
                                    s.editor.tree.toggle(&second);
                                    cx.stop_propagation();
                                    cx.notify();
                                }))
                        }),
                )
                .child(
                    row()
                        .id(("select-object", i))
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .when(!id.is_empty(), |d| d.cursor_pointer())
                        .tooltip(crate::app::perf::tip(node.path.clone()))
                        .child(if object["prefab"] == true {
                            "◇"
                        } else {
                            "▫"
                        })
                        .child(div().min_w_0().truncate().child(node.label.clone()))
                        .on_click(cx.listener(move |s, ev: &gpui::ClickEvent, w, cx| {
                            w.focus(&s.pane_focus(w), cx);
                            let e = &mut s.editor;
                            e.dock.select_scene();
                            e.panel = Panel::Hierarchy;
                            if e.tree.search.is_some() {
                                e.tree.close_search();
                                if let Some(index) = e.rows.iter().position(|r| key(r) == id) {
                                    e.tree.reveal(&e.rows, index)
                                }
                            }
                            e.choose_row(&id, ev.click_count() == 2);
                            cx.notify()
                        })),
                );
            list = list.child(
                div()
                    .when(section && !node.scene.is_empty(), |d| {
                        d.child(
                            label(node.scene.trim_start_matches("Assets/").to_owned())
                                .truncate()
                                .px_1()
                                .py_1()
                                .bg(rgb(0x171a20)),
                        )
                    })
                    .child(line),
            );
        }
        if visible.is_empty() {
            list = list.child(
                label(if filtering {
                    "No matching objects"
                } else if e.connected {
                    "No loaded objects"
                } else {
                    "Waiting for Unity…"
                })
                .p_2(),
            )
        }
        col().flex_1().child(list).when(tree.limited, |d| {
            d.child(label("First 2,048 objects · Open Unity for all").px_2())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn folded_rows_remain_searchable_and_reveal_by_id() {
        let mut tree = Hierarchy::default();
        let rows = vec![
            json!({"id":"a","scene":"A","name":"Parent","depth":0}),
            json!({"id":"b","scene":"A","name":"Pier Lantern","depth":1}),
            json!({"id":"c","scene":"A","name":"Pier Lantern","depth":1}),
            json!({"id":"d","scene":"B","name":"Pier Lantern","depth":0}),
        ];
        tree.rebuild(&rows, false);
        tree.toggle("a");
        assert_eq!(tree.visible(&rows, ""), vec![0, 3]);
        assert_eq!(tree.visible(&rows, "Lantern PIER"), vec![1, 2, 3]);
        assert_eq!(
            tree.selected_path(&rows, Some("c")).unwrap(),
            "A  /  Parent  /  Pier Lantern  ·  2"
        );
        assert_eq!(tree.nodes[3].parent, None);
        tree.reveal(&rows, 2);
        assert_eq!(tree.visible(&rows, ""), vec![0, 1, 2, 3]);
        tree.toggle("a");
        tree.rebuild(&rows[1..], false);
        assert!(tree.folded.is_empty());
    }
}
