//! Selection lives in Unity. A modified click is a conditional replacement of
//! an exact set of IDs, never an optimistic edit of the active member.
use super::*;
use gpui::InteractiveElement;

pub(in crate::app::editor) mod boolean;
mod component_comparison;
mod light_values;
mod lights;
pub(super) use lights::Review;
#[cfg(debug_assertions)]
mod replay;

pub(super) fn measured_member(
    _editor: &Editor,
    _id: &str,
    _inspector: bool,
    button: gpui::Stateful<Div>,
) -> gpui::Stateful<Div> {
    #[cfg(debug_assertions)]
    if !_inspector
        && _editor.lab.is_some()
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("sweep")
        && _editor.rows.get(3).is_some_and(|row| {
            row["name"] == "Pier Lantern"
                && row["scene"] == "Assets/North Pier.unity"
                && row["id"] == _id
        })
    {
        return measured(_editor, "sweep-lantern", button);
    }
    #[cfg(debug_assertions)]
    if _editor.lab.is_some()
        && std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("hierarchy-selection")
    {
        let first = std::env::var("MAGS_GROUP_FIRST").as_deref() == Ok(_id);
        let second = std::env::var("MAGS_GROUP_SECOND").as_deref() == Ok(_id);
        if first || second {
            let name = match (_inspector, first) {
                (true, true) => "inspector-first",
                (true, false) => "inspector-second",
                (false, true) => "tree-first",
                (false, false) => "tree-second",
            };
            return measured(_editor, name, button);
        }
    }
    button
}

const LIMIT: usize = 16;
const STALE: &str = "Selection or Hierarchy changed. Refresh and select again.";
const UNAVAILABLE: &str = "Update AgentBridge to compare scene objects.";
const TOO_MANY: &str = "Compare up to 16 scene objects at a time.";

pub(super) fn primary(state: &Value) -> &str {
    state["selectionGroup"]["primary"]
        .as_str()
        .unwrap_or_else(|| key(&state["selection"]))
}

fn members(state: &Value) -> &[Value] {
    state["selectionGroup"]["members"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default()
}

pub(super) fn contains(state: &Value, id: &str) -> bool {
    !id.is_empty() && members(state).iter().take(LIMIT).any(|m| key(m) == id)
}

#[derive(PartialEq, Eq)]
pub(super) struct Ticket {
    epoch: Option<String>,
    revision: Option<u64>,
    tree: Option<u64>,
    selection: Vec<String>,
    query: String,
    visible: Vec<usize>,
}

impl Ticket {
    pub(super) fn new(state: &Value, query: &str, visible: &[usize]) -> Self {
        let selection = if state["selectionGroup"].is_object() {
            members(state)
                .iter()
                .take(LIMIT)
                .map(|m| key(m).to_owned())
                .collect()
        } else {
            state["selection"]["id"]
                .as_str()
                .map(str::to_owned)
                .into_iter()
                .collect()
        };
        Self {
            epoch: state["epoch"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_owned),
            revision: state["revision"].as_u64(),
            tree: state["treeRevision"].as_u64(),
            selection,
            query: query.to_owned(),
            visible: visible.to_vec(),
        }
    }

    fn valid(&self, state: &Value, tree_revision: &Value, tree: &Hierarchy, query: &str) -> bool {
        self.epoch.is_some()
            && self.revision.is_some()
            && self.tree.is_some()
            && self.tree == tree_revision.as_u64()
            && *self == Self::new(state, query, &tree.visible(query))
    }

    fn request(
        &self,
        state: &Value,
        tree: &Hierarchy,
        id: &str,
        toggle: bool,
        extend: bool,
    ) -> Result<Value, &'static str> {
        if state["groupSelection"] != 1 {
            return Err(UNAVAILABLE);
        }
        if state["playing"] != false {
            return Err("Compare scene objects in Edit Mode.");
        }
        if tree.limited {
            return Err("The Hierarchy is incomplete. Compare this selection in Unity.");
        }
        let group = &state["selectionGroup"];
        if !group.is_null()
            && (!state["selection"].is_null()
                || group["reason"].is_string()
                || !(2..=LIMIT).contains(&members(state).len())
                || group["count"].as_u64() != Some(self.selection.len() as u64)
                || self.selection.first().map(String::as_str) != group["primary"].as_str())
        {
            return Err("Choose one scene object to start a new comparison.");
        }
        if !state["selection"].is_null() && self.selection.len() != 1 {
            return Err(STALE);
        }
        let unique = |name: &str| {
            !name.is_empty() && tree.nodes.iter().filter(|n| n.id == name).count() == 1
        };
        if self.selection.iter().collect::<HashSet<_>>().len() != self.selection.len()
            || self.selection.iter().any(|item| !unique(item))
            || !unique(id)
        {
            return Err(STALE);
        }
        let position = |name: &str| {
            self.visible
                .iter()
                .position(|&n| tree.nodes.get(n).is_some_and(|n| n.id == name))
        };
        let to = position(id).ok_or(STALE)?;
        let mut ids = if toggle {
            self.selection.clone()
        } else {
            Vec::new()
        };
        if extend {
            let from = self
                .selection
                .first()
                .and_then(|item| position(item))
                .ok_or("Reveal the active object before selecting a range.")?;
            if from.abs_diff(to) >= LIMIT {
                return Err(TOO_MANY);
            }
            for step in 0..=from.abs_diff(to) {
                let at = if from > to { from - step } else { from + step };
                let item = &tree.nodes.get(self.visible[at]).ok_or(STALE)?.id;
                if !unique(item) {
                    return Err(STALE);
                }
                if !ids.contains(item) {
                    ids.push(item.clone());
                }
            }
        } else if let Some(i) = ids.iter().position(|a| a == id) {
            ids.remove(i);
        } else {
            ids.push(id.to_owned());
        }
        if ids.len() > LIMIT {
            return Err(TOO_MANY);
        }
        Ok(
            json!({"expectedEpoch":self.epoch,"treeRevision":self.tree,"expected":self.selection,"ids":ids}),
        )
    }
}

impl Editor {
    pub(super) fn group_click(
        &mut self,
        ticket: &Ticket,
        id: &str,
        keys: gpui::Modifiers,
        cx: &Context<StudioApp>,
    ) {
        let query = self
            .tree
            .search
            .as_ref()
            .map(|field| field.read(cx).text.as_str())
            .unwrap_or_default();
        if keys.alt || !self.modern || self.state["groupSelection"] != 1 {
            self.message = if keys.alt {
                "Use Shift or Ctrl/Cmd to compare objects."
            } else {
                UNAVAILABLE
            }
            .into();
            return;
        }
        if !self.connected
            || self.busy
            || self.drag.is_some()
            || self.capture
            || self.tree.pending_select.is_some()
            || !ticket.valid(&self.state, &self.tree_revision, &self.tree, query)
        {
            self.message = STALE.into();
            return;
        }
        match ticket.request(
            &self.state,
            &self.tree,
            id,
            keys.platform || keys.control,
            keys.shift,
        ) {
            Err(message) => self.message = message.into(),
            Ok(request) => self.object("selectGroup", request),
        }
    }
}

fn same<'a>(rows: &'a [Value], field: &str, axis: Option<usize>) -> Option<&'a Value> {
    let value = |row: &'a Value| axis.map_or(&row[field], |n| &row[field][n]);
    let first = value(rows.first()?);
    (!first.is_null() && rows.iter().all(|r| value(r) == first)).then_some(first)
}

fn number(rows: &[Value], field: &str, axis: Option<usize>) -> String {
    same(rows, field, axis)
        .and_then(Value::as_f64)
        .filter(|n| n.is_finite())
        .map(|v| v.to_string())
        .unwrap_or_else(|| "Mixed".into())
}

impl StudioApp {
    pub(in crate::app::editor) fn group_inspector(&self, cx: &mut Context<Self>) -> Div {
        let e = &self.editor;
        let state = &e.state;
        let group = &state["selectionGroup"];
        let rows = members(state);
        let mut body = div().flex().flex_col().min_w_0().gap_2().text_xs();
        if let Some(reason) = group["reason"].as_str() {
            return body
                .child(label(reason.to_owned()))
                .child(label("Choose one Hierarchy row to edit."));
        }
        if !(2..=LIMIT).contains(&rows.len())
            || group["count"].as_u64() != Some(rows.len() as u64)
            || !state["selection"].is_null()
        {
            return body.child(label(STALE));
        }
        body = body
            .child(label("Selection comparison  ·  Select one for field details."))
            .children(boolean::review_panel(self, cx))
            .child(
                row()
                    .id("comparison-title")
                    .map(|button| measured(e, "group-summary", button))
                    .child("Local Transform")
                    .child(div().flex_1())
                    .child(label("X   /   Y   /   Z")),
            );
        for (key, title) in [
            ("position", "Position"),
            ("rotation", "Rotation"),
            ("scale", "Scale"),
        ] {
            let mut line = row().child(label(title).w(px(56.)).flex_none());
            for (i, axis) in ["X", "Y", "Z"].iter().enumerate() {
                let text = number(rows, key, Some(i));
                let mixed = text == "Mixed";
                line = line.child(
                    row().flex_1().min_w_0().child(label(*axis)).child(
                        div()
                            .min_w_0()
                            .truncate()
                            .when(mixed, |d| d.text_color(rgb(0xaacaff)))
                            .child(text),
                    ),
                );
            }
            body = body.child(line);
        }
        let comparison = light_values::read(rows);
        let count = rows.iter().filter(|r| r["light"].is_number()).count();
        if count > 0 {
            if count < rows.len() {
                body = body.child(label(format!("Light on {count} of {} objects", rows.len())));
            } else {
                body = body.child(
                    row()
                        .child(label("Stored intensity"))
                        .child(number(rows, "light", None)),
                );
                if let Some(values) = &comparison {
                    body = body.child(values.panel(e));
                } else if rows.iter().all(|m| m["lightIssue"].is_null()) {
                    body = body.child(label("Refresh or update AgentBridge to compare Light details."));
                }
            }
            body = body.child(lights::panel(e, cx));
        }
        for (field, name, yes, no) in [
            ("activeSelf", "Active", "Yes", "No"),
            ("prefab", "Prefab", "Instance", "Scene object"),
            ("overrides", "Overrides", "Present", "None"),
        ] {
            let value = match same(rows, field, None).and_then(Value::as_bool) {
                Some(true) => yes,
                Some(false) => no,
                None => "Mixed",
            };
            body = body.child(row().child(label(name)).child(div().flex_1()).child(value));
        }
        if let Some(components) = component_comparison::panel(self, group, rows.len(), cx) {
            body = body.child(components);
        }
        body = body.child(label(
            "Selection  ·  Ctrl/Cmd to toggle  ·  Shift for range",
        ));
        let epoch = state["epoch"].clone();
        let revision = state["revision"].clone();
        for (i, m) in rows.iter().enumerate() {
            let id = key(m).to_owned();
            let epoch = epoch.clone();
            let revision = revision.clone();
            let label_text = e
                .tree
                .selected_path(Some(&id))
                .unwrap_or_else(|| m["name"].as_str().unwrap_or("Object").to_owned());
            let enabled = e.connected
                && e.modern
                && !e.busy
                && e.drag.is_none()
                && !id.is_empty()
                && e.tree_revision == e.state["treeRevision"]
                && e.tree.index(&id).is_some();
            let sample = comparison.as_ref().map(|v| &v.samples[i]);
            let hint = match sample {
                Some(value) => format!("{}  ·  {}", label_text, value.help()),
                None => label_text.clone(),
            };
            let item = row()
                .id(("group-member", i))
                .map(|button| measured_member(e, &id, true, button))
                .h(px(23.))
                .px_1()
                .rounded_sm()
                .bg(rgb(0x202831))
                .tooltip(crate::app::perf::tip(hint))
                .child(if primary(state) == id { "◆" } else { "◇" })
                .child(div().flex_1().min_w_0().truncate().child(label_text))
                .when_some(sample, |d, value| d.child(value.badge()))
                .when(count > 0 && count < rows.len(), |d| {
                    d.child(label(if m["light"].is_number() { "Light" } else { "No Light" }))
                })
                .when(enabled, |d| {
                    d.cursor_pointer()
                        .hover(|d| d.bg(rgb(0x354d74)))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            let e = &mut s.editor;
                            if !e.connected
                                || e.busy
                                || e.drag.is_some()
                                || e.state["epoch"] != epoch
                                || e.state["revision"] != revision
                                || !contains(&e.state, &id)
                                || e.tree.index(&id).is_none()
                                || e.tree_revision != e.state["treeRevision"]
                            {
                                return;
                            }
                            e.focus_hierarchy();
                            e.choose_row(&id, false);
                            w.focus(&s.pane_focus(w), cx);
                            cx.notify();
                        }))
                });
            body = body.child(item);
        }
        body
    }
}

#[cfg(test)]
mod tests;
