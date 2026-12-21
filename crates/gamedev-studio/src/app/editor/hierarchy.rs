//! Projection of the bounded Editor snapshot. All commands still target an
//! Editor ID and revision. Labels and indices are only for presentation.
pub(super) mod group;
pub(super) mod moves;
mod visibility;
use super::shell::{col, control, label, row, strip};
use super::*;
use crate::widgets::{InputEvent, TextInput};
use gpui::{Div, ScrollHandle};
use std::collections::{HashMap, HashSet};

#[derive(Default)]
struct Node {
    id: String,
    row_id: SharedString,
    parent: Option<usize>,
    branch: bool,
    depth: usize,
    label: String,
    group: usize,
    path: String,
    search: String,
    direct: String,
}

struct Scene {
    path: String,
    search: String,
    count: usize,
    ambiguous: bool,
}

impl Scene {
    fn title(&self) -> &str {
        if self.path.is_empty() {
            return "Unsaved objects";
        }
        if self.ambiguous {
            return self
                .path
                .trim_start_matches("Assets/")
                .trim_end_matches(".unity");
        }
        self.path
            .rsplit('/')
            .next()
            .unwrap_or(&self.path)
            .trim_end_matches(".unity")
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Scene(usize),
    Object(usize),
}

#[derive(Default)]
pub(super) struct Hierarchy {
    nodes: Vec<Node>,
    scenes: Vec<Scene>,
    folded: HashSet<String>,
    closed: HashSet<String>,
    scene_cursor: Option<usize>,
    last_selection: String,
    scroll: ScrollHandle,
    pub(super) search: Option<Entity<TextInput>>,
    cursor: Option<usize>,
    last_query: String,
    focus_search: Option<bool>,
    frame_after_select: Option<u64>,
    pending_select: Option<String>,
    limited: bool,
    snapshot: u64,
    light_review: Option<Arc<group::Review>>,
    boolean_review: Option<Arc<group::boolean::Review>>,
    field_comparison: Option<group::boolean::fields::Comparison>,
    move_review: Option<moves::Review>,
}

fn key(v: &Value) -> &str {
    v["id"].as_str().unwrap_or_default()
}

impl Hierarchy {
    pub(super) fn rebuild(&mut self, rows: &[Value], limited: bool) {
        self.snapshot = self.snapshot.wrapping_add(1);
        self.light_review = None;
        self.boolean_review = None;
        self.field_comparison = None;
        self.move_review = None;
        // Capture the highlighted ID from the previous snapshot. A reordered
        // result list must never turn Enter into selecting a different object.
        let highlighted = self
            .cursor
            .and_then(|c| self.visible(&self.last_query).get(c).copied())
            .map(|i| self.nodes[i].id.clone());
        self.nodes.clear();
        self.scenes.clear();
        self.scene_cursor = None;
        self.limited = limited;
        let mut ancestors = Vec::<usize>::new();
        let mut siblings = HashMap::new();
        let mut present = HashSet::new();
        let mut scenes = HashSet::new();
        for (i, r) in rows.iter().enumerate() {
            let scene = r["scene"].as_str().unwrap_or_default();
            let name = r["name"].as_str().unwrap_or("Object");
            if self.scenes.last().is_none_or(|s| s.path != scene) {
                ancestors.clear();
                self.scenes.push(Scene {
                    path: scene.into(),
                    search: scene.to_lowercase(),
                    count: 0,
                    ambiguous: false,
                });
                scenes.insert(scene);
            }
            let group = self.scenes.len() - 1;
            self.scenes[group].count += 1;
            ancestors.truncate(r["depth"].as_u64().unwrap_or(0).min(64) as usize);
            let parent = ancestors.last().copied();
            if let Some(p) = parent {
                self.nodes[p].branch = true
            }
            let peers = siblings.entry((group, parent, name)).or_insert(0usize);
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
                id: key(r).to_owned(),
                // Keep pointer-down and pointer-up on the same entity across
                // snapshot reorders. Legacy rows have no interactive IDs.
                row_id: if key(r).is_empty() {
                    format!("legacy-object-{i}").into()
                } else {
                    format!("object-{}", key(r)).into()
                },
                parent,
                depth: ancestors.len(),
                search: path.to_lowercase(),
                direct: label.to_lowercase(),
                path,
                label,
                group,
                ..Default::default()
            });
            ancestors.push(i);
            present.insert(key(r));
        }
        if self.scenes.len() > 1 {
            let mut labels = HashMap::new();
            for scene in &self.scenes {
                *labels.entry(scene.title().to_owned()).or_insert(0usize) += 1;
            }
            for scene in &mut self.scenes {
                scene.ambiguous = labels[scene.title()] > 1;
            }
        }
        self.folded.retain(|id| present.contains(id.as_str()));
        self.closed.retain(|path| scenes.contains(path.as_str()));
        self.cursor = highlighted.and_then(|id| {
            let visible = self.visible(&self.last_query);
            let pos = visible
                .iter()
                .position(|&i| self.nodes[i].id == id && !id.is_empty())?;
            self.scroll_object(&visible, pos, !self.last_query.trim().is_empty());
            Some(pos)
        });
    }

    fn visible(&self, query: &str) -> Vec<usize> {
        let query = query.trim().to_lowercase();
        let words = query.split_whitespace().collect::<Vec<_>>();
        let mut below = None;
        let mut list = Vec::with_capacity(self.nodes.len());
        for (i, node) in self.nodes.iter().enumerate() {
            if !words.is_empty() {
                // A scene qualifier does not make an ancestor match a direct
                // object hit. In North Pier, "Pier Lantern" must not include
                // every Cap and Frame under the lanterns. A scene-only query
                // still lists all of that scene's rows.
                let scene = &self.scenes[node.group].search;
                if words.iter().all(|word| scene.contains(word))
                    || (words.iter().any(|word| node.direct.contains(word))
                        && words.iter().all(|word| node.search.contains(word) || scene.contains(word)))
                {
                    list.push(i)
                }
                continue;
            }
            if self.closed.contains(&self.scenes[node.group].path) {
                continue;
            }
            if below.is_some_and(|d| node.depth > d) {
                continue;
            }
            below = None;
            list.push(i);
            if node.branch && self.folded.contains(&node.id) {
                below = Some(node.depth)
            }
        }
        list
    }

    // A single scene uses the existing toolbar as its heading. In a multi-
    // scene tree each heading occupies one scroll row, even when collapsed.
    fn items(&self, visible: &[usize], filtering: bool) -> Vec<Item> {
        let mut items = Vec::with_capacity(self.scenes.len() + visible.len());
        let mut rows = visible.iter().copied().peekable();
        for group in 0..self.scenes.len() {
            if filtering && !rows.peek().is_some_and(|&i| self.nodes[i].group == group) {
                continue;
            }
            items.push(Item::Scene(group));
            while rows.peek().is_some_and(|&i| self.nodes[i].group == group) {
                items.push(Item::Object(rows.next().unwrap()));
            }
        }
        items
    }
    fn scroll_item(&self, pos: usize, filtering: bool) {
        let fixed = usize::from(self.scenes.len() == 1 && !filtering);
        self.scroll.scroll_to_item(pos.saturating_sub(fixed));
    }
    fn scroll_object(&self, visible: &[usize], cursor: usize, filtering: bool) {
        let Some(&i) = visible.get(cursor) else {
            return;
        };
        if let Some(pos) = self
            .items(visible, filtering)
            .iter()
            .position(|&it| it == Item::Object(i))
        {
            self.scroll_item(pos, filtering);
        }
    }
    fn reveal(&mut self, i: usize) {
        self.scene_cursor = None;
        self.closed.remove(&self.scenes[self.nodes[i].group].path);
        let mut parent = self.nodes[i].parent;
        while let Some(p) = parent {
            self.folded.remove(&self.nodes[p].id);
            parent = self.nodes[p].parent;
        }
        let visible = self.visible("");
        if let Some(pos) = visible.iter().position(|&n| n == i) {
            self.scroll_object(&visible, pos, false);
        }
    }
    fn toggle(&mut self, id: &str) {
        self.scene_cursor = None;
        if !self.folded.remove(id) {
            self.folded.insert(id.to_owned());
        }
    }
    fn toggle_scene(&mut self, group: usize) {
        let path = &self.scenes[group].path;
        if !self.closed.remove(path) {
            self.closed.insert(path.clone());
        }
        self.scene_cursor = Some(group);
    }
    fn index(&self, id: &str) -> Option<usize> {
        if id.is_empty() {
            return None;
        }
        self.nodes.iter().position(|n| n.id == id)
    }
    pub(super) fn clear_requests(&mut self) {
        self.pending_select = None;
        self.frame_after_select = None;
        self.cancel_move_review();
    }
    pub(super) fn delete_candidate(&self, id: &str) -> bool {
        if self.pending_select.is_some() || self.scene_cursor.is_some() || self.search.is_some()
            || self.limited || id.is_empty()
        {
            return false;
        }
        // The button is painted every frame. Walk this leaf's ancestry without
        // allocating another visible list. Reject an ambiguous snapshot ID.
        let mut candidates = self.nodes.iter().filter(|n| n.id == id);
        let Some(leaf) = candidates.next() else { return false };
        if leaf.branch || candidates.next().is_some() || self.closed.contains(&self.scenes[leaf.group].path) {
            return false;
        }
        let mut parent = leaf.parent;
        while let Some(i) = parent {
            if self.folded.contains(&self.nodes[i].id) {
                return false;
            }
            parent = self.nodes[i].parent;
        }
        true
    }
    pub(super) fn selected_path(&self, id: Option<&str>) -> Option<String> {
        self.index(id?).map(|i| self.nodes[i].path.clone())
    }
    #[cfg(debug_assertions)]
    pub(super) fn trace_groups(&self, step: &str, active: &Value) {
        let rows = self.visible(&self.last_query);
        println!(
            "MAGS_SCENE_GROUP {}",
            json!({
                "step":step,"cursor":self.scene_cursor,"active":self.index(key(active)),
                "closed":self.scenes.iter().enumerate().filter_map(|(i,s)| self.closed.contains(&s.path).then_some(i)).collect::<Vec<_>>(),
                "rows":rows,"search":self.search.is_some(),"match":self.cursor.and_then(|c|rows.get(c))
            })
        );
    }
    fn navigate(&mut self, cmd: Command, active: &str) -> Option<usize> {
        let visible = self.visible("");
        let items = self.items(&visible, false);
        if items.is_empty() {
            return None;
        }
        let current = self
            .scene_cursor
            .map(Item::Scene)
            .or_else(|| self.index(active).map(Item::Object));
        let position = current.and_then(|it| items.iter().position(|&item| item == it));
        let target = match (position, cmd) {
            (None, Command::Row(_)) => items
                .iter()
                .position(|it| matches!(it, Item::Object(_)))
                .unwrap_or(0),
            (None, Command::Branch(true)) => {
                if let Some(i) = self.index(active) {
                    self.reveal(i);
                    return None;
                }
                0
            }
            (Some(n), Command::Row(true)) => n.saturating_sub(1),
            (Some(n), Command::Row(false)) => (n + 1).min(items.len() - 1),
            (Some(n), Command::Branch(expand)) => match items[n] {
                Item::Scene(group) => {
                    if self.closed.contains(&self.scenes[group].path) == expand {
                        self.toggle_scene(group);
                        return None;
                    }
                    if expand {
                        n + 1
                    } else {
                        return None;
                    }
                }
                Item::Object(i) => {
                    let node = &self.nodes[i];
                    if node.branch && self.folded.contains(&node.id) == expand {
                        self.toggle(active);
                        return None;
                    } else if expand && node.branch {
                        n + 1
                    } else if !expand {
                        let ancestor = node
                            .parent
                            .map(Item::Object)
                            .unwrap_or(Item::Scene(node.group));
                        items.iter().position(|&it| it == ancestor)?
                    } else {
                        return None;
                    }
                }
            },
            _ => return None,
        };
        let item = *items.get(target)?;
        self.scroll_item(target, false);
        self.scene_cursor = None;
        match item {
            Item::Scene(group) => {
                self.scene_cursor = Some(group);
                None
            }
            Item::Object(i) => Some(i),
        }
    }
}
impl Editor {
    fn choose_row(&mut self, id: &str, frame: bool) {
        if !self.modern
            || id.is_empty()
            || !self.connected
            || self.drag.is_some()
            || self.tree_revision != self.state["treeRevision"]
        {
            return;
        }
        if self.busy {
            if frame && self.tree.pending_select.as_deref() == Some(id) {
                self.tree.frame_after_select = self.picture.as_ref().map(|p| p.stream);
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
            self.tree.frame_after_select = self.picture.as_ref().filter(|_| frame).map(|p| p.stream);
        }
    }
    pub(super) fn selection_receipt(&mut self, args: &Value) {
        let id = key(args);
        // A double-click can span a hierarchy rebuild or camera reconnect.
        // Selection still belongs to Unity. Never promote a late reply into
        // an unsolicited frame of a new camera or an unrelated pane.
        let frame = self.tree.pending_select.as_deref() == Some(id)
            && key(&self.state["selection"]) == id
            && self.panel == Panel::Hierarchy
            && self.tree_revision == self.state["treeRevision"]
            && self.tree.frame_after_select.is_some_and(|stream| {
                self.picture.as_ref().is_some_and(|p| p.stream == stream)
            });
        self.tree.clear_requests();
        if frame && self.state["playing"] == false {
            self.still = None;
            self.object("frame", json!({}));
        }
    }
    pub(super) fn tree_nav(&mut self, cmd: Command, _cx: &mut Context<StudioApp>) {
        if self.move_review_keys(cmd) {
            return;
        }
        if self.busy
            || self.drag.is_some()
            || !self.modern
            || !self.connected
            || self.tree.search.is_some()
        {
            return;
        }
        let active = group::primary(&self.state);
        if let Some(i) = self.tree.navigate(cmd, active) {
            let id = self.tree.nodes[i].id.clone();
            self.choose_row(&id, false);
        }
    }

    fn focus_hierarchy(&mut self) {
        self.release();
        self.dock.select_scene();
        self.panel = Panel::Hierarchy;
    }

    // The parent link comes from the selected object and must agree with
    // the current hierarchy before we offer it as a selection target.
    fn parent_index(&self) -> Option<usize> {
        if self.busy
            || !self.connected
            || self.drag.is_some()
            || !self.modern
            || self.tree_revision != self.state["treeRevision"]
        {
            return None;
        }
        let selected = &self.state["selection"];
        let i = self.tree.index(key(selected))?;
        let parent = self.tree.nodes[i].parent?;
        let id = &self.tree.nodes[parent].id;
        (!id.is_empty() && selected["parent"].as_str() == Some(id)).then_some(parent)
    }

    pub(super) fn find_object(&mut self, cx: &mut Context<StudioApp>) {
        self.focus_hierarchy();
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
                    tree.cursor = Some(0);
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
            let visible = t.visible(&field.read(cx).text);
            match ev {
                InputEvent::Nav(step) if !visible.is_empty() => {
                    let cursor = t.cursor.map_or_else(
                        || if *step < 0 { visible.len() - 1 } else { 0 },
                        |cur| (cur as i64 + *step as i64).rem_euclid(visible.len() as i64) as usize,
                    );
                    t.cursor = Some(cursor);
                    t.scroll_object(&visible, cursor, !field.read(cx).text.trim().is_empty());
                }
                InputEvent::Submit(_)
                    if editor.modern
                        && editor.connected
                        && !editor.busy
                        && editor.drag.is_none() =>
                {
                    if let Some(&i) = t.cursor.and_then(|cur| visible.get(cur)) {
                        t.reveal(i);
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
        self.tree.scene_cursor = None;
        self.tree.cursor = Some(0);
        self.tree.search = Some(input);
    }
}

impl Hierarchy {
    pub(super) fn close_search(&mut self) {
        self.search = None;
        self.last_query.clear();
        self.cursor = None;
        self.focus_search = Some(false);
    }
}

// Search is transient. It shows matching objects in folded scenes without
// modifying the saved folds until a result is explicitly chosen.
fn heading(
    e: &Editor,
    group: usize,
    matches: Option<usize>,
    cx: &mut Context<StudioApp>,
) -> impl IntoElement {
    let tree = &e.tree;
    let section = &tree.scenes[group];
    let scene = section.path.clone();
    let closed = matches.is_none() && tree.closed.contains(&scene);
    let selected = e.state["selection"]["scene"].as_str() == Some(&scene);
    let active = e.state["activeScene"].as_str() == Some(&scene) && !scene.is_empty();
    let label_text = if scene.is_empty() {
        "Unsaved objects"
    } else {
        &scene
    };
    let info = if let Some(n) = matches {
        format!("{label_text}  ·  {n} matches")
    } else {
        format!(
            "{label_text}  ·  {} objects  ·  {} scene",
            section.count,
            if closed { "Expand" } else { "Collapse" }
        )
    };
    let button = row()
        .id(("scene-group", group))
        .flex_1()
        .h(px(24.))
        .px_1()
        .rounded_sm()
        .when(active, |d| d.text_color(rgb(0xbad2ff)))
        .when(
            tree.scene_cursor == Some(group)
                && e.panel == Panel::Hierarchy
                && tree.search.is_none(),
            |d| d.border_1().border_color(rgb(0x98baff)),
        )
        .tooltip(crate::app::perf::tip(info))
        .when(matches.is_none(), |d| {
            d.cursor_pointer()
                .hover(|d| d.bg(rgb(0x394963)))
                .child(if closed { "›" } else { "⌄" })
                .on_click(cx.listener(move |s, _, w, cx| {
                    if s.editor.drag.is_some()
                        || s.editor.tree.search.is_some()
                        || s.editor
                            .tree
                            .scenes
                            .get(group)
                            .is_none_or(|sc| sc.path != scene)
                    {
                        return;
                    }
                    w.focus(&s.pane_focus(w), cx);
                    s.editor.focus_hierarchy();
                    s.editor.tree.toggle_scene(group);
                    cx.stop_propagation();
                    cx.notify();
                }))
        })
        .when(closed && selected, |d| d.child("●"))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(section.title().to_owned()),
        )
        .child(label(matches.unwrap_or(section.count).to_string()).flex_none());
    measured(
        e,
        if group == 0 {
            "group-one"
        } else {
            "group-next"
        },
        button,
    )
}

pub(super) fn measured(_e: &Editor, _name: &'static str, button: gpui::Stateful<Div>) -> gpui::Stateful<Div> {
    #[cfg(debug_assertions)]
    if _e.lab.is_some() && matches!(std::env::var("MAGS_CHECK_INPUT").as_deref(), Ok("hierarchy-groups" | "hierarchy-delete" | "hierarchy-selection" | "hierarchy-view" | "group-components" | "group-boolean" | "sweep")) {
        let hits = _e.lab_targets.clone();
        return button.relative().child(
            gpui::canvas(
                |_, _, _| {},
                move |bounds, _, _, _| {
                    hits.borrow_mut().insert(_name, bounds);
                },
            )
            .absolute()
            .left_0()
            .top_0()
            .size_full(),
        );
    }
    button
}

fn tree_toolbar(e: &Editor, count: usize, cx: &mut Context<StudioApp>) -> Div {
    let tree = &e.tree;
    if let Some(input) = tree.search.clone() {
        return strip()
            .child(div().min_w_0().flex_1().child(input))
            .child(label(count.to_string()).flex_none())
            .child(control(cx, "end-find", "×", Command::Cancel, false));
    }
    let mut bar = strip();
    if tree.scenes.len() == 1 && e.modern {
        bar = bar.child(heading(e, 0, None, cx));
    } else {
        let title = if tree.scenes.len() > 1 {
            format!("{} scenes", tree.scenes.len())
        } else {
            e.state["activeScene"]
                .as_str()
                .unwrap_or("Loaded scenes")
                .trim_start_matches("Assets/")
                .to_owned()
        };
        bar = bar.child(label(title).truncate().flex_1());
    }
    let active = key(&e.state["selection"]);
    if let Some(index) = tree.index(active) {
        for (id, caption, dest) in [
            ("locate", "◎", Some(index)),
            ("parent", "↑", e.parent_index()),
        ] {
            let Some(i) = dest else { continue };
            let current = active.to_owned();
            let expected = tree.nodes[i].id.clone();
            let tip = format!(
                "{}  ·  {}",
                if id == "locate" {
                    "Reveal selection"
                } else {
                    "Select parent"
                },
                tree.nodes[i].path
            );
            let button = row()
                .id(id)
                .justify_center()
                .w(px(19.))
                .h(px(23.))
                .rounded_sm()
                .flex_none()
                .cursor_pointer()
                .tooltip(crate::app::perf::tip(tip))
                .hover(|d| d.bg(rgb(0x404858)))
                .child(caption)
                .on_click(cx.listener(move |s, _, w, cx| {
                    if s.editor.drag.is_some() || key(&s.editor.state["selection"]) != current {
                        return;
                    }
                    let Some(index) = s.editor.tree.index(&expected) else {
                        return;
                    };
                    if id == "parent" && s.editor.parent_index() != Some(index) {
                        return;
                    }
                    w.focus(&s.pane_focus(w), cx);
                    let e = &mut s.editor;
                    e.focus_hierarchy();
                    e.tree.reveal(index);
                    if id == "parent" {
                        e.choose_row(&expected, false);
                    }
                    cx.notify();
                }));
            bar = bar.child(measured(e, id, button));
        }
    }
    if e.state["objectRename"]==true && tree.index(active).is_some() && e.state["playing"]==false {
        let current=active.to_owned();
        bar=bar.child(row().id("rename-selection").justify_center().w(px(22.)).h(px(23.)).rounded_sm()
            .flex_none().cursor_pointer().hover(|d|d.bg(rgb(0x404858)))
            .tooltip(crate::app::perf::tip(format!("Rename GameObject · {}",shortcuts::key(Command::Rename))))
            .child("✎")
            .on_click(cx.listener(move |s,_,w,cx|{
                if key(&s.editor.state["selection"])!=current{return}
                s.editor.focus_hierarchy();
                w.focus(&s.pane_focus(w),cx);
                s.editor_action(&shortcuts::EditorAction(Command::Rename),w,cx);
            })));
    }
    if e.state["objectDeleteReview"] == 1 && !e.detached(Group::Hierarchy) && tree.delete_candidate(active)
        && e.state["playing"] == false && e.state["selection"]["prefab"] == false {
        let current = active.to_owned();
        let review = row().id("review-delete").justify_center().w(px(22.)).h(px(23.)).rounded_sm()
            .flex_none().cursor_pointer().hover(|d| d.bg(rgb(0x573a37)))
            .tooltip(crate::app::perf::tip(shortcuts::label(Command::ReviewDelete)))
            .child("−")
            .on_click(cx.listener(move |s, _, w, cx| {
                if key(&s.editor.state["selection"]) != current { return; }
                s.editor.focus_hierarchy();
                w.focus(&s.pane_focus(w), cx);
                s.editor_action(&shortcuts::EditorAction(Command::ReviewDelete), w, cx);
            }));
        bar = bar.child(measured(e, "review-delete", review));
    }
    let find = row()
        .id("find-object")
        .justify_center()
        .w(px(21.))
        .h(px(23.))
        .rounded_sm()
        .flex_none()
        .cursor_pointer()
        .tooltip(crate::app::perf::tip(shortcuts::label(Command::Find)))
        .hover(|d| d.bg(rgb(0x404858)))
        .child("⌕")
        .on_click(cx.listener(move |s, _, w, cx| {
            if s.editor.drag.is_some() {
                return;
            }
            w.focus(&s.pane_focus(w), cx);
            s.editor.focus_hierarchy();
            s.editor_command(Command::Find, cx);
        }));
    bar.child(measured(e, "search-tree", find)).child(control(
        cx,
        "refresh",
        "↻",
        Command::Refresh,
        false,
    ))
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
        let active = group::primary(&e.state);
        if active != tree.last_selection {
            tree.last_selection = active.to_owned();
            tree.scene_cursor = None;
            if tree.search.is_none() {
                if let Some(i) = tree.index(active) {
                    tree.reveal(i);
                }
            }
        }
        let tree = &e.tree;
        let query = tree
            .search
            .as_ref()
            .map(|input| input.read(cx).text.as_str())
            .unwrap_or_default();
        let filtering = !query.trim().is_empty();
        let visible = tree.visible(query);
        let snapshot = tree.snapshot;
        let group_ticket = Arc::new(group::Ticket::new(&e.state, query, &visible));
        let toolbar = tree_toolbar(e, visible.len(), cx);
        let mut list = div()
            .id("scene-tree")
            .track_scroll(&tree.scroll)
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p_1();
        let mut counts = vec![0; tree.scenes.len()];
        if filtering {
            for &i in &visible {
                counts[tree.nodes[i].group] += 1;
            }
        }
        let highlight = tree.cursor.and_then(|n| visible.get(n)).copied();
        for item in tree.items(&visible, filtering) {
            let i = match item {
                Item::Scene(group) => {
                    if e.modern && (filtering || tree.scenes.len() > 1) {
                        list = list.child(row().bg(rgb(0x171a20)).child(heading(
                            e,
                            group,
                            filtering.then_some(counts[group]),
                            cx,
                        )));
                    }
                    continue;
                }
                Item::Object(i) => i,
            };
            let node = &tree.nodes[i];
            let object = &e.rows[i];
            let id = key(object).to_owned();
            let second = id.clone();
            let ticket = group_ticket.clone();
            let indent = if filtering { 0 } else { node.depth.min(12) };
            let branch = node.branch && !filtering && !id.is_empty();
            let folded = tree.folded.contains(&id);
            let cursor = tree.search.is_some() && Some(i) == highlight;
            let line =
                row()
                    .id(node.row_id.clone())
                    .rounded_sm()
                    .pl(px(2. + indent as f32 * 10.))
                    .pr_1()
                    .h(px(23.))
                    .when(group::contains(&e.state, &id), |d| d.bg(rgb(0x203e6d)))
                    .when(!id.is_empty() && active == id, |d| d.bg(rgb(0x2858c9)))
                    .when(tree.proposed_parent(&id), |d| d.bg(rgb(0x2c5068)))
                    .when(cursor, |d| d.border_1().border_color(rgb(0x98baff)))
                    .hover(|d| d.bg(rgb(0x394963)))
                    .child(div().id("fold").w(px(14.)).flex_none().text_center().when(
                        branch,
                        |d| {
                            d.cursor_pointer()
                                .hover(|d| d.bg(rgb(0x556284)))
                                .child(if folded { "›" } else { "⌄" })
                                .on_click(cx.listener(move |s, _, w, cx| {
                                    w.focus(&s.pane_focus(w), cx);
                                    s.editor.focus_hierarchy();
                                    s.editor.tree.toggle(&second);
                                    cx.stop_propagation();
                                    cx.notify();
                                }))
                        },
                    ))
                    .child(
                        row()
                            .id("select-object")
                            .map(|button| group::measured_member(e, &id, false, button))
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .when(!id.is_empty(), |d| d.cursor_pointer())
                            .tooltip(crate::app::perf::tip(if e.state["groupSelection"] == 1 {
                                format!("{}  ·  Ctrl/Cmd to toggle  ·  Shift for range", node.path)
                            } else { node.path.clone() }))
                            .child(if object["prefab"] == true {
                                "◇"
                            } else {
                                "▫"
                            })
                            .child(div().min_w_0().truncate().child(node.label.clone()))
                            .when(filtering, |d| {
                                d.when_some(node.parent, |d, p| {
                                    d.child(label(tree.nodes[p].label.clone()).min_w_0().truncate())
                                })
                            })
                            .on_click(cx.listener(move |s, ev: &gpui::ClickEvent, w, cx| {
                                if s.choose_hierarchy_parent(&id, snapshot, ev, w, cx) {
                                    return;
                                }
                                w.focus(&s.pane_focus(w), cx);
                                let e = &mut s.editor;
                                if e.drag.is_some() || e.tree.index(&id).is_none() {
                                    return;
                                }
                                e.focus_hierarchy();
                                e.tree.scene_cursor = None;
                                let keys = ev.modifiers();
                                if keys.shift || keys.platform || keys.control {
                                    if snapshot != e.tree.snapshot { return; }
                                    e.group_click(&ticket, &id, keys, cx);
                                    cx.notify();
                                    return;
                                }
                                if e.tree.search.is_some() {
                                    e.tree.close_search();
                                    if let Some(index) = e.rows.iter().position(|r| key(r) == id) {
                                        e.tree.reveal(index)
                                    }
                                }
                                e.choose_row(&id, ev.click_count() == 2);
                                cx.notify()
                            })),
                    );
            list = list.child(line);
        }
        if visible.is_empty() && (filtering || tree.scenes.is_empty() || tree.scenes.len() == 1) {
            list = list.child(
                label(if filtering {
                    "No matching objects"
                } else if !tree.scenes.is_empty() {
                    "Scene collapsed"
                } else if e.connected {
                    "No loaded objects"
                } else {
                    "Waiting for Unity…"
                })
                .p_2(),
            )
        }
        col()
            .flex_1()
            .child(toolbar)
            .child(list)
            .children(visibility::bar(e, &visible, cx))
            .children(moves::bar(e, &visible, cx))
            .when(tree.limited, |d| {
                d.child(label("First 2,048 objects · Open Unity for all").px_2())
            })
    }
}

#[cfg(test)]
mod tests;
