//! Inspector cards project the attached Editor's snapshot. Opening a card
//! requests that component's serialized properties and signature. A list row
//! alone never authorizes a component mutation.
use super::*;
use crate::app::editor::shell::{label, row};
use crate::app::perf::tip;
use crate::widgets::theme::{ACCENT, BG, BORDER, ERR, MUTED, PANEL, PANEL2, SELECTED, TEXT, WARN};
use gpui::{Div, FontWeight, Stateful};
pub(super) mod attached;
pub(super) mod catalog;
mod coordinates;
mod curve;
mod gradient;
mod prefab;
mod properties;
mod rendering;

pub(super) fn renderer_bits(p: &Value) -> Option<u32> {
    rendering::read(p).map(|preview| preview.bits)
}

pub(super) fn summary_edit(p: &Value) -> Option<&str> {
    if p.get("renderingMaskPreview").is_some() || p.get("renderingMaskEdit").is_some() {
        render_mask::current(p).map(|_| render_mask::KIND)
    } else if p.get("flagEdit").is_some() {
        flags::current(p).map(|_| flags::KIND)
    } else if p["value"] == layers::KIND {
        layers::current(p).map(|_| layers::KIND)
    } else if !p["numberEdit"].is_null() {
        field::number_edit(p)
    } else {
        coordinates::edit_kind(p)
    }
}

pub(super) fn revert_request(data: &Value, path: &str) -> Option<Value> {
    properties::revert_request(data, path)
}

fn stack() -> Div {
    div().flex().flex_col().min_w_0().flex_none().gap_1()
}

fn line(s: impl Into<SharedString>) -> Div {
    div().min_w_0().flex_1().truncate().child(s.into())
}

fn text<'a>(v: &'a Value, field: &str) -> &'a str {
    v[field].as_str().unwrap_or_default()
}

fn available(e: &Editor) -> Option<&'static str> {
    if !e.connected {
        Some("Connect Unity to inspect components.")
    } else if !e.modern || e.state["componentInspector"] != 1 {
        Some("Update AgentBridge in Unity to inspect components.")
    } else if e.save_unconfirmed {
        Some("Save outcome unknown. Check the scene in Unity and reconnect.")
    } else if e.state["selection"]["id"]
        .as_str()
        .is_none_or(str::is_empty)
    {
        Some("Select a scene object to inspect its components.")
    } else if !e.state["playing"].is_boolean() {
        Some("Waiting for Unity to confirm the Editor mode…")
    } else if e.components.pending || e.busy {
        Some("Waiting for Unity…")
    } else if e.capture || e.drag.is_some() || e.camera_drag.is_some() || e.resizing.is_some() {
        Some("Finish the current gesture first.")
    } else if e.state["playing"] == true {
        Some("Play Mode · Read-only snapshot. Use ↻ to refresh.")
    } else {
        None
    }
}

fn can_expand(item: &Value) -> bool {
    !text(item, "key").is_empty() && item["missing"] == false && item["hidden"] == false
}

fn has_detail(item: &Value, detail: &Value) -> bool {
    can_expand(item) && text(detail, "key") == text(item, "key") && detail["properties"].is_array()
}

// Inspector protocol 1 sends eight ordered slots per page. Count hidden
// components and missing scripts too. This ordinal is display-only. Every
// read and write continues to use Unity's opaque component key.
pub(super) fn slot_number(data: &Value, index: usize) -> Option<u64> {
    const SIZE: u64 = 8;
    let rows = data["components"].as_array()?;
    rows.get(index)?;
    let page = data["page"].as_u64()?;
    let count = data["count"].as_u64()?;
    let offset = page.checked_mul(SIZE)?;
    if count.div_ceil(SIZE).max(1) != data["pages"].as_u64()?
        || count.checked_sub(offset)?.min(SIZE) != rows.len() as u64
    {
        return None;
    }
    offset.checked_add(index as u64 + 1)
}

// Keep the first and final namespace segments visible in narrow panes.
// The original name is preserved in the action and in the full type line.
fn compact_name(value: &str) -> String {
    let n = value.chars().count();
    if n <= 34 {
        return value.to_owned();
    }
    let mut out = value.chars().take(14).collect::<String>();
    out.push('…');
    out.extend(value.chars().skip(n - 19));
    out
}

fn type_hint(value: &str) -> String {
    // GPUI cannot wrap an unbroken identifier at whitespace. Insert visual
    // line breaks in the tooltip only. Do not split UTF-8 code units.
    let mut out = String::new();
    for (i, c) in value.chars().enumerate() {
        if i > 0 && i % 44 == 0 {
            out.push('\n');
        }
        out.push(c);
    }
    out
}

fn type_line(tag: &'static str, ty: &str) -> Stateful<Div> {
    explained_line(tag, ty, ty)
}

fn explained_line(tag: &'static str, ty: &str, help: &str) -> Stateful<Div> {
    row()
        .id(tag)
        .min_w_0()
        .overflow_x_scroll()
        .text_color(rgb(MUTED))
        .tooltip(tip(type_hint(help)))
        .child(div().flex_none().whitespace_nowrap().child(ty.to_owned()))
}

// A layer mask is reviewed as a signed value and a list of named slots.
// Keep both readable at narrow dock widths. The full wire descriptions stay
// unchanged for the tooltip, the review comparison and the Unity request.
fn mask_description(source: &str, value: &str) -> String {
    match value.split_once(" · ") {
        Some((bits, slots)) => format!("{source}  ·  {bits}\n{slots}"),
        None => format!("{source}  ·  {value}"),
    }
}

fn mask_line(tag: &'static str, display: String, full: &str) -> Stateful<Div> {
    div()
        .id(tag)
        .w_full()
        .min_w_0()
        .flex_none()
        .whitespace_normal()
        .text_color(rgb(MUTED))
        .tooltip(tip(type_hint(full)))
        .child(display)
}

pub(super) fn exact_path(e: &Editor) -> Option<String> {
    let selection = &e.state["selection"];
    let id = text(selection, "id");
    if id.is_empty() || !e.tree_revision.is_u64() || e.tree_revision != e.state["treeRevision"] {
        return None;
    }
    let mut rows = e.rows.iter().filter(|r| r["id"] == id);
    let row = rows.next()?;
    if rows.next().is_some()
        || row["name"] != selection["name"]
        || row["scene"] != selection["scene"]
    {
        return None;
    }
    e.tree.selected_path(Some(id))
}

// Use the same sibling suffix as Hierarchy, but never resolve a target by
// name. A late tree, ambiguous ID or renamed row cannot supply a label.
fn confirmation_object(e: &Editor) -> (String, String) {
    let selection = &e.state["selection"];
    let name = text(selection, "name");
    let fallback = || {
        (
            format!("On {name}"),
            format!("{name}  ·  {}", text(selection, "scene")),
        )
    };
    let Some(path) = exact_path(e) else {
        return fallback();
    };
    // Object names may themselves contain the path separators or numbers.
    let title = match path.rsplit_once("  ·  ") {
        Some((prefix, number))
            if number.parse::<usize>().is_ok_and(|n| n > 1)
                && (prefix == name || prefix.ends_with(&format!("  /  {name}"))) =>
        {
            format!("On {name}  ·  {number}")
        }
        _ => format!("On {name}"),
    };
    (title, path)
}

// Unity returns assembly-qualified catalog identifiers and ordinary full
// type names on attached cards. Show the assembly before a long namespace
// for scripts with the same name. Never edit or shorten the identifier sent.
fn catalog_identity(ty: &str) -> String {
    let mut parts = ty.split(',').map(str::trim);
    let class = parts.next().unwrap_or_default();
    match parts.next() {
        Some(assembly) if !assembly.is_empty() => {
            format!("{}  ·  {}", compact_name(assembly), compact_name(class))
        }
        _ => compact_name(class),
    }
}

// Display only. Add uses the original full identifier for both tooltips
// and dispatch. Keep escaped / generic names intact if splitting is ambiguous.
fn review_identity(ty: &str) -> (&str, Option<&str>) {
    if ty.contains(['[', ']', '\\', '"']) {
        return (ty, None);
    }
    let mut parts = ty.split(',').map(str::trim);
    match (parts.next(), parts.next()) {
        (Some(class), Some(assembly))
            if !class.is_empty() && !assembly.is_empty() && !assembly.contains('=') =>
        {
            (class, Some(assembly))
        }
        _ => (ty, None),
    }
}

// Resolve confirmation text from the reviewed, exact identity. Do not fall
// back to a same-named neighbor if a page is absent or ambiguous.
pub(super) fn review_target<'a>(
    action: &Value,
    data: &'a Value,
    catalog: &'a Value,
) -> Option<(Option<u64>, &'a str)> {
    let remove = action["op"] == "remove";
    let revert = action["op"] == "revert";
    let (source, rows, id) = if remove || revert {
        (data, "components", "key")
    } else if action["op"] == "add" || scoped_offer(action) {
        (catalog, "items", "type")
    } else {
        return None;
    };
    if text(action, id).is_empty()
        || text(action, "signature").is_empty()
        || action["signature"] != source["signature"]
    {
        return None;
    }
    let mut matches = source[rows]
        .as_array()?
        .iter()
        .enumerate()
        .filter(|(_, item)| item[id] == action[id]);
    let (index, item) = matches.next()?;
    if matches.next().is_some() || item["name"] != action["label"] || text(item, "type").is_empty()
    {
        return None;
    }
    let slot = if remove || revert {
        if action["page"] != data["page"]
            || (remove && item["removable"] != true)
            || (revert && revert_request(data, text(action, "path")).as_ref() != Some(action))
            || !has_detail(item, &data["detail"])
        {
            return None;
        }
        Some(slot_number(data, index)?)
    } else {
        if scoped_offer(action) {
            if offered(catalog, item).as_ref() != Some(action) {
                return None;
            }
        } else if !pair::ordinary(item) {
            return None;
        }
        None
    };
    Some((slot, text(item, "type")))
}

struct Cards<'a> {
    app: &'a StudioApp,
    blocked: Option<&'static str>,
    #[cfg(debug_assertions)]
    marked: std::cell::RefCell<std::collections::HashSet<&'static str>>,
}

impl StudioApp {
    pub(in crate::app::editor) fn inspector_components(&self, cx: &mut Context<Self>) -> Div {
        let e = &self.editor;
        let panel = &e.components;
        let cards = Cards {
            app: self,
            blocked: available(e),
            #[cfg(debug_assertions)]
            marked: Default::default(),
        };
        let mut body = stack()
            .text_xs()
            .pt_1()
            .border_t_1()
            .border_color(rgb(BORDER));
        let mut title = row().h(px(26.)).child(
            line(match panel.data["count"].as_u64() {
                Some(count) => format!("Components  ·  {count}"),
                None => "Components".into(),
            })
            .font_weight(FontWeight::SEMIBOLD),
        );
        let offline = !e.connected || !e.modern || e.state["componentInspector"] != 1;
        if offline {
            title = title.child(cards.control(
                "component-unity",
                0,
                "Open in Unity",
                "Open the project in Unity",
                json!({"op":"unity"}),
                cx,
            ));
        } else if e.save_unconfirmed {
            title = title.child(cards.control(
                "component-unity",
                0,
                "Open in Unity",
                "Verify the last save in Unity",
                json!({"op":"unity"}),
                cx,
            ));
        } else if panel.data["browse"].is_object() && panel.catalog.is_null() {
            title = title.child(cards.control(
                "attached-close",
                0,
                "Close",
                "Return to the component list",
                json!({"op":"read","page":panel.data["page"]}),
                cx,
            ));
        } else if panel.confirm.is_none() && panel.catalog.is_null() && panel.token.is_some() {
            let page = panel.data["page"].as_u64().unwrap_or_default();
            let mut request = json!({"op":"read","page":page});
            if let Some(key) = panel.data["detail"]["key"]
                .as_str()
                .filter(|s| !s.is_empty())
            {
                request["key"] = json!(key);
                let detail = &panel.data["detail"];
                request["propertyPage"] = json!(detail["nested"]["sourcePage"]
                    .as_u64()
                    .or_else(|| detail["page"].as_u64())
                    .unwrap_or(0));
            }
            title = title.child(cards.control(
                "component-refresh",
                0,
                "↻",
                "Refresh this component page from Unity",
                request,
                cx,
            ));
            title = if e.state["playing"] == true {
                title.child(label("Runtime").flex_none())
            } else if let Some(issue) = e.state["selection"]["hierarchyIssue"].as_str() {
                title.child(cards.control(
                    "component-unity",
                    0,
                    "Open in Unity",
                    issue.to_owned(),
                    json!({"op":"unity"}),
                    cx,
                ))
            } else {
                title.child(cards.control(
                    "component-search",
                    0,
                    "+ Add",
                    "Find a component to add",
                    json!({"op":"search"}),
                    cx,
                ))
            };
        }
        body = body.child(title);
        if !panel.notice.is_empty() {
            body = body.child(div().text_color(rgb(WARN)).child(e.inspector_notice()));
        }
        if let Some(reason) = cards.blocked {
            body = body.child(label(reason));
        }
        if let Some(action) = &panel.confirm {
            return body.child(cards.confirm(action, cx));
        }
        if !panel.catalog.is_null() {
            return body.child(cards.catalog(&panel.catalog, cx));
        }
        if offline {
            return body;
        }
        let data = &panel.data;
        let Some(rows) = data["components"].as_array() else {
            return body;
        };
        if data["slotSummary"].is_object() {
            body = body.child(cards.attached_tools(cx));
            if data["browse"].is_object() {
                return body.child(cards.attached_matches(cx));
            }
        }
        let page = data["page"].as_u64().unwrap_or(0);
        if let Some(pager) = cards.pages(
            data,
            ("inspector-prev", "inspector-next"),
            |page| json!({"op":"read","page":page}),
            cx,
        ) {
            body = body.child(pager);
        }
        for (index, entry) in rows.iter().enumerate() {
            body = body.child(cards.card(entry, index, page, &data["detail"], cx));
        }
        if rows.is_empty() {
            body = body.child(label("No components on this page."));
        }
        body
    }
}

impl Cards<'_> {
    fn handoff_controls(
        &self,
        kind: &'static str,
        index: usize,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let (open_tag, copy_tag, help) = match kind {
            "script" => (
                "missing-script-unity",
                "missing-script-path",
                "Open this project in Unity to restore the missing script",
            ),
            "reference" => (
                "missing-reference-unity",
                "missing-reference-path",
                "Open this project in Unity to repair the missing reference",
            ),
            "field" => (
                "property-preview-unity",
                "property-preview-path",
                "Switch to the attached Unity project. Copy path identifies the component slot and field.",
            ),
            _ => (
                "property-drawer-unity",
                "property-drawer-path",
                "Open this project in Unity to use the field’s custom drawer",
            ),
        };
        let e = &self.app.editor;
        let shown = e.field_handoff(kind, index);
        let mut controls = row().flex_none().gap_1();
        let copy_enabled = e.lab.is_none();
        #[cfg(debug_assertions)]
        let copy_enabled = copy_enabled || check::handoff_input::marked(e);
        if copy_enabled {
            let copy = shown
                .as_ref()
                .filter(|_| e.tree_revision.is_u64() && e.tree_revision == e.state["treeRevision"])
                .map(|target| json!({"op":"copyLocation","handoff":target}))
                .unwrap_or_default();
            controls = controls.child(self.control(copy_tag, index, "Copy path",
                "Copy the Hierarchy path, component slot and field with the current mode and revision. Omits values.",
                copy, cx));
        }
        let open = shown
            .map(|target| json!({"op":"unity","handoff":target}))
            .unwrap_or_default();
        controls.child(self.control(open_tag, index, "Unity ↗", help, open, cx))
    }

    // One action path for docked and floating Inspectors. Check eligibility
    // again on click and leave final scope/signature validation to the owner.
    fn control(
        &self,
        tag: &'static str,
        index: usize,
        title: impl Into<SharedString>,
        help: impl Into<SharedString>,
        action: Value,
        cx: &mut Context<StudioApp>,
    ) -> Stateful<Div> {
        let local = matches!(
            text(&action, "op"),
            "cancel" | "closeCatalog" | "unity" | "copyLocation"
        );
        let blocked = self.blocked.filter(|_| {
            !local
                && !self
                    .app
                    .editor
                    .runtime_inspector_browse(text(&action, "op"))
        });
        let enabled = !action.is_null() && blocked.is_none();
        let help = blocked
            .map(SharedString::from)
            .unwrap_or_else(|| help.into());
        let button = row()
            .id((tag, index))
            .px_1()
            .h(px(23.))
            .rounded_sm()
            .bg(rgb(PANEL2))
            .text_color(rgb(if enabled { TEXT } else { MUTED }))
            .justify_center()
            .tooltip(tip(help))
            .child(div().min_w_0().truncate().child(title.into()));
        if !enabled {
            return button;
        }
        let token = self.app.editor.components.token.clone();
        // A project may be reopened at the same path before a click. Bind
        // both the offer and its confirmation to the displayed owner.
        let offer_action = scoped_offer(&action)
            || (action["op"] == "confirm"
                && self.app.editor.components.confirm.as_ref().is_some_and(scoped_offer));
        let offer_owner = offer_action.then(|| self.app.backend.studio().map(|s| Arc::downgrade(&s)));
        let handoff = action.get("handoff").map(|_| {
            (
                self.app.editor.keys.clone(),
                self.app.backend.studio().map(|s| Arc::downgrade(&s)),
            )
        });
        let button = self.measured(tag, &action, button);
        let button = if tag == "component-search" {
            self.picker_control(button, catalog::Spot::Search, cx)
        } else {
            button
        };
        button
            .cursor_pointer()
            .hover(|d| d.bg(rgb(0x385789)))
            .on_click(cx.listener(move |s, ev: &gpui::ClickEvent, w, cx| {
                if tag == "component-search" && matches!(ev, gpui::ClickEvent::Keyboard(_)) {
                    return;
                }
                if matches!(tag, "component-add" | "component-required" | "component-ui-child" | "component-urp" | "component-audio-pair" | "component-particles") {
                    cx.stop_propagation();
                }
                if let Some(owner) = &offer_owner {
                    let current = s.backend.studio();
                    let Some(link) = s.editor.link.as_ref() else { return };
                    if !w.is_window_active()
                        || w.pending_input().is_some()
                        || matches!(ev, gpui::ClickEvent::Keyboard(_))
                        || s.active_inspector_window(cx) != Some(w.window_handle())
                        || !scene_dispatch::same_project(
                            &link.root,
                            s.editor.lab.as_deref(),
                            owner.as_ref(),
                            current.as_ref().map(|studio| (studio.paths.root.as_path(), studio)),
                        )
                    {
                        return;
                    }
                }
                if !s.editor_visible()
                    || !s.editor_unobstructed()
                    || (!local
                        && available(&s.editor).is_some()
                        && !s.editor.runtime_inspector_browse(text(&action, "op")))
                {
                    return;
                }
                if let Some((session, owner)) = &handoff {
                    let current = s.backend.studio();
                    let Some(link) = s.editor.link.as_ref() else {
                        return;
                    };
                    let shown = &action["handoff"];
                    let refused = !w.is_window_active()
                        || w.pending_input().is_some()
                        || s.active_inspector_window(cx) != Some(w.window_handle())
                        || !scene_dispatch::same_project(
                            &link.root,
                            s.editor.lab.as_deref(),
                            owner.as_ref(),
                            current
                                .as_ref()
                                .map(|studio| (studio.paths.root.as_path(), studio)),
                        )
                        || !s.editor.accepts_handoff(session, &token, shown);
                    let location = if !refused && action["op"] == "copyLocation" {
                        s.editor.handoff_location(shown)
                    } else {
                        None
                    };
                    #[cfg(debug_assertions)]
                    if check::handoff_input::observe(
                        &s.editor,
                        &action,
                        refused,
                        location.as_deref(),
                    ) {
                        return;
                    }
                    if refused {
                        return;
                    }
                    if action["op"] == "copyLocation" && s.editor.lab.is_none() {
                        if let Some(text) = location {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                            s.editor.message = "Copied Inspector path and revision".into();
                        } else {
                            s.editor.message = "Path unavailable. Refresh the Hierarchy.".into();
                        }
                        cx.notify();
                    } else if action["op"] == "unity" {
                        let ticket = token.clone();
                        let session = session.clone();
                        let shown = shown.clone();
                        let (layout, context, tab) = (s.editor.mode, s.editor.dock.context, s.tab);
                        let focus = handoff::HandoffFocus::new(w.window_handle());
                        let watcher = focus.clone();
                        let subscription =
                            cx.observe_window_activation(w, move |_, _, _| watcher.retire());
                        s.open_editor_project_checked(cx, move |app, cx, window| {
                            // Retain the subscription until attachment finishes.
                            let _keep_alive = &subscription;
                            app.editor_visible()
                                && app.editor_unobstructed()
                                && app.editor.mode == layout
                                && app.editor.dock.context == context
                                && app.tab == tab
                                && focus.owns(app.active_inspector_window(cx))
                                && cx.active_window() == Some(window)
                                && app.editor.accepts_handoff(&session, &ticket, &shown)
                        });
                    }
                    return;
                }
                w.focus(&s.pane_focus(w), cx);
                s.editor.dock.select_scene();
                s.editor.panel = Panel::Inspector;
                s.component_action(&token, action.clone(), cx);
            }))
    }

    fn pages(
        &self,
        data: &Value,
        tags: (&'static str, &'static str),
        request: impl Fn(u64) -> Value,
        cx: &mut Context<StudioApp>,
    ) -> Option<Div> {
        let (page, pages) = (data["page"].as_u64()?, data["pages"].as_u64()?);
        if pages < 2 || page >= pages {
            return None;
        }
        let previous = page.checked_sub(1).map(&request).unwrap_or_default();
        let next = (page + 1 < pages)
            .then(|| request(page + 1))
            .unwrap_or_default();
        Some(
            row()
                .child(
                    self.control(tags.0, 0, "‹", "Previous page", previous, cx)
                        .w(px(28.)),
                )
                .child(
                    div()
                        .flex_1()
                        .text_center()
                        .text_color(rgb(MUTED))
                        .child(format!("{} / {pages}", page + 1)),
                )
                .child(
                    self.control(tags.1, 0, "›", "Next page", next, cx)
                        .w(px(28.)),
                ),
        )
    }

    fn card(
        &self,
        item: &Value,
        index: usize,
        page: u64,
        detail: &Value,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let key = text(item, "key");
        let slot = slot_number(&self.app.editor.components.data, index);
        let missing = item["missing"] == true;
        let focused =
            slot.is_some() && slot == self.app.editor.components.data["focusSlot"].as_u64();
        let passive = !can_expand(item);
        let expanded = has_detail(item, detail);
        let name = match text(item, "name") {
            "" if missing => "Missing script",
            "" => "Unknown component",
            name => name,
        };
        let reason = text(item, "reason");
        let mut card = stack()
            .gap_0()
            .bg(rgb(PANEL))
            .rounded_md()
            .border_1()
            .border_color(rgb(if focused {
                ACCENT
            } else if expanded {
                0x476797
            } else {
                BORDER
            }));
        let mut head = row()
            .px_1()
            .h(px(29.))
            .bg(rgb(if expanded { SELECTED } else { PANEL2 }));
        if let Some(slot) = slot {
            head = head.child(
                label(format!("#{slot}"))
                    .id(("component-slot", index))
                    .flex_none()
                    .tooltip(tip(format!("Component slot {slot} on this object"))),
            );
        }
        if passive {
            head = head.child(line(compact_name(name)).text_color(rgb(if missing {
                WARN
            } else {
                MUTED
            })));
            if missing {
                head = head.child(self.handoff_controls("script", index, cx));
            }
        } else {
            let request = if expanded {
                json!({"op":"read","page":page})
            } else {
                json!({"op":"read","page":page,"key":key,"propertyPage":0})
            };
            let tag = if expanded {
                "component-fold"
            } else if text(item, "type") == "UnityEngine.Transform" || name == "Transform" {
                "component-transform"
            } else {
                "component-read"
            };
            let arrow = if expanded { "▾" } else { "▸" };
            let help = type_hint(&attached::identity_label(item));
            head = head.child(
                self.control(
                    tag,
                    index,
                    format!("{arrow}  {}", compact_name(name)),
                    help,
                    request,
                    cx,
                )
                .flex_1()
                .justify_start()
                .bg(gpui::transparent_black())
                .font_weight(FontWeight::SEMIBOLD),
            );
        }
        if let Some(badge) = prefab::component(item) {
            head = head.child(
                self.probe_prefab_label(
                    if expanded { text(item, "type") } else { "" },
                    badge.title,
                    label(badge.title),
                )
                .id(("component-override", index))
                .flex_none()
                .text_color(rgb(badge.color))
                .tooltip(tip(badge.help)),
            );
        }
        if let Some(enabled) = item["enabled"].as_bool().filter(|_| !passive) {
            let caption = if enabled { "On" } else { "Off" };
            if expanded && detail["nested"].is_null() && item["toggleable"] == true {
                head = head.child(
                    self.control(
                        "component-toggle",
                        index,
                        caption,
                        format!("{} {name}", if enabled { "Disable" } else { "Enable" }),
                        json!({"op":"toggle","key":key,"value":!enabled}),
                        cx,
                    )
                    .flex_none()
                    .w(px(35.))
                    .when(enabled, |d| d.bg(rgb(0x2858c9))),
                );
            } else {
                let hint = if expanded && !detail["nested"].is_null() {
                    "Return to the component to change it."
                } else if item["toggleable"] == true {
                    "Expand this component to review its enable control."
                } else if !text(item, "toggleReason").is_empty() {
                    text(item, "toggleReason")
                } else {
                    "This component cannot be toggled from MAGS."
                };
                head = head.child(
                    label(caption)
                        .id(("component-state", index))
                        .px_1()
                        .tooltip(tip(hint.to_owned())),
                );
            }
        }
        if expanded && detail["nested"].is_null() && item["removable"] == true && slot.is_some() {
            head = head.child(
                self.control(
                    "component-remove",
                    index,
                    "Remove…",
                    format!("Review removing {}", compact_name(name)),
                    json!({"op":"remove","key":key,"label":name}),
                    cx,
                )
                .flex_none()
                .text_color(rgb(ERR)),
            );
        }
        if let Some(slot) = slot.filter(|_| focused || expanded) {
            head = self.reveal_attached(head, slot, cx);
        }
        card = card.child(head);
        if passive {
            return card.child(
                label(
                    if !reason.is_empty() {
                        reason
                    } else if missing {
                        "Missing script. Inspect this slot in Unity."
                    } else {
                        "Hidden in Unity"
                    }
                    .to_owned(),
                )
                .px_2()
                .py_1(),
            );
        }
        if !expanded {
            return card;
        }
        card = card.child(
            type_line("expanded-component-type", &attached::identity_label(item))
                .mx_1()
                .pt_1(),
        );
        if detail["nested"].is_null() {
            for note in prefab::restrictions(item) {
                card = card.child(self.probe_prefab_label(
                    text(item, "type"),
                    &note,
                    label(note.clone()).px_1(),
                ));
            }
        }
        card.child(self.properties(detail, page, slot, cx))
    }

    fn catalog(&self, data: &Value, cx: &mut Context<StudioApp>) -> Div {
        let query = text(data, "query");
        let caption = if query.is_empty() {
            "Search components…"
        } else {
            query
        };
        let mut out = stack().child(
            row()
                .child(
                    self.control(
                        "component-search",
                        0,
                        caption.to_owned(),
                        "Search the component catalog",
                        json!({"op":"search"}),
                        cx,
                    )
                    .flex_1()
                    .justify_start()
                    .bg(rgb(BG)),
                )
                .child(self.control(
                    "component-close",
                    0,
                    "Close",
                    "Return to the component list",
                    json!({"op":"closeCatalog"}),
                    cx,
                )),
        );
        if let Some(back) = self.app.editor.components.previous_catalog() {
            let title = match text(&back, "query") {
                "" => "All components",
                query => query,
            };
            out = out.child(
                self.control(
                    "component-required-back",
                    0,
                    format!(
                        "‹  {title}  ·  Page {}",
                        back["page"].as_u64().unwrap_or(0) + 1
                    ),
                    "Backspace · Return to the previous component search",
                    back,
                    cx,
                )
                .justify_start(),
            );
        }
        if let Some(pager) = self.pages(
            data,
            ("catalog-prev", "catalog-next"),
            |page| json!({"op":"catalog","query":query,"page":page}),
            cx,
        ) {
            out = out.child(pager);
        }
        if let Some(count) = data["count"].as_u64() {
            out = out.child(label(match count {
                0 => "No matches. Try another name.".into(),
                1 => "1 match".into(),
                _ => format!("{count} matches"),
            }));
        }
        out = out.child(label(
            if catalog::rows(data)
                .iter()
                .any(|item| catalog::find_required(item).is_some())
            {
                "↑ ↓ select  ·  Enter finds or reviews  ·  / search"
            } else {
                "↑ ↓ select  ·  Enter reviews  ·  / search  ·  Esc closes"
            },
        ));
        for (index, item) in catalog::rows(data).iter().enumerate() {
            let name = text(item, "name");
            let ty = text(item, "type");
            let menu = text(item, "menu");
            let reason = if pair::particle_name(&item["type"]).is_some() && text(item, "reason").is_empty() {
                "Update AgentBridge or add both in Unity."
            } else if pair::audio_base(&item["type"]) {
                "Choose Audio Source or Audio Listener."
            } else if pair::audio_base(&item["prerequisite"]) {
                "Add Audio Source first or update AgentBridge."
            } else { text(item,"reason") };
            let allowed = !ty.is_empty() && !name.is_empty() && pair::ordinary(item);
            let offer = offered(data, item).filter(|q| owns_offer(&self.app.editor.state, q));
            let audio = offer.as_ref().is_some_and(|q| q["op"] == pair::AUDIO);
            let urp = offer.as_ref().is_some_and(|q| q["op"] == pair::URP);
            let particles = offer.as_ref().is_some_and(|q| q["op"] == pair::PARTICLES);
            let subtitle = if particles {
                "Emitter + renderer".to_owned()
            } else if audio {
                "Needs an Audio Source".to_owned()
            } else if urp {
                "Requires URP data".to_owned()
            } else if offer.is_some() {
                "Needs a RectTransform".to_owned()
            } else if !reason.is_empty() {
                reason.to_owned()
            } else if ty.starts_with("UnityEngine.") && !menu.is_empty() && menu != name {
                compact_name(menu)
            } else {
                catalog_identity(ty)
            };
            let mut entry = row().p_1().rounded_sm().bg(rgb(PANEL)).child(
                stack()
                    .flex_1()
                    .gap_0()
                    .child(div().min_w_0().truncate().child(compact_name(name)))
                    .child(
                        label(subtitle)
                            .min_w_0()
                            .truncate()
                            .when(!reason.is_empty(), |d| d.text_color(rgb(WARN))),
                    ),
            );
            if allowed {
                entry = entry.child(
                    self.control(
                        "component-add",
                        index,
                        "Add…",
                        type_hint(ty),
                        json!({"op":"add","type":ty,"label":name}),
                        cx,
                    )
                    .flex_none()
                    .text_color(rgb(ACCENT)),
                );
            } else if let Some(request) = offer {
                let (tag, title, hint) = if particles {
                    ("component-particles", "Add pair…", "Review a one-shot Particle System and its renderer.")
                } else if audio {
                    ("component-audio-pair", "Add pair…", "Review the Audio Source and filter on this object.")
                } else if urp {
                    ("component-urp", "Add pair…", "Review the component and its required Universal Render Pipeline data.")
                } else {
                    ("component-ui-child", "UI child…", "Review a new child with only a RectTransform. The parent stays unchanged.")
                };
                entry = entry.child(self.control(tag, index, title, hint, request, cx)
                    .flex_none().text_color(rgb(ACCENT)));
            } else if let Some(request) = catalog::find_required(item) {
                let hint = format!(
                    "Find {} · This opens its catalog entry without adding it.",
                    text(&request, "query")
                );
                entry = entry.child(
                    self.control("component-required", index, "Find ›", hint, request, cx)
                        .flex_none()
                        .text_color(rgb(ACCENT)),
                );
            }
            let entry = entry
                .id(("catalog-item", index))
                .tooltip(tip(type_hint(&format!(
                    "{}\n{ty}",
                    if urp || audio || particles { "Review both components before adding." }
                    else if reason.is_empty() { menu } else { reason }
                ))));
            out = out.child(self.picker_control(entry, catalog::Spot::Row(index), cx));
        }
        out
    }

    fn comparison_value(
        &self,
        action: &Value,
        tag: &'static str,
        source: &str,
        value: &str,
    ) -> Stateful<Div> {
        let full = format!("{source}  ·  {value}");
        if action["layerReview"].is_object() {
            self.measured(
                tag,
                action,
                mask_line(tag, mask_description(source, value), &full),
            )
        } else {
            type_line(tag, &full)
        }
    }

    fn confirm(&self, action: &Value, cx: &mut Context<StudioApp>) -> Stateful<Div> {
        let remove = action["op"] == "remove";
        let revert = action["op"] == "revert";
        let child = action["op"] == ui_child::OP;
        let urp = action["op"] == pair::URP;
        let audio = action["op"] == pair::AUDIO;
        let particles = action["op"] == pair::PARTICLES;
        let verb = if urp || audio || particles {
            "Add both"
        } else if child {
            "Create child"
        } else if remove {
            "Remove"
        } else if revert {
            "Revert"
        } else {
            "Add"
        };
        let name = text(action, "label");
        let e = &self.app.editor;
        let (target, full_path) = confirmation_object(e);
        let reviewed = review_target(action, &e.components.data, &e.components.catalog)
            .filter(|_| !scoped_offer(action) || owns_offer(&e.state, action));
        let heading = match reviewed {
            Some((Some(slot), _)) if revert => format!("Revert field on component #{slot}?"),
            Some((Some(slot), _)) => format!("Remove component #{slot}?"),
            Some((None, _)) if particles => "Add particle pair?".to_owned(),
            Some((None, _)) if urp => format!("Add {name} with URP data?"),
            Some((None, _)) if audio => "Add source and filter?".to_owned(),
            Some((None, _)) if child => "Create empty UI child?".to_owned(),
            Some((None, _)) => "Add component?".to_owned(),
            None => "Component changed".to_owned(),
        };
        let panel = stack()
            .id("component-confirmation")
            .p_2()
            .rounded_md()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(heading))
            .when_some(reviewed, |d, (_, ty)| {
                let (class, assembly) = if remove || revert {
                    (ty, None)
                } else {
                    review_identity(ty)
                };
                if particles {
                    let extra = text(&action["particlePair"], "extra");
                    let (system, renderer) = if name == "Particle System" { (ty, extra) } else { (extra, ty) };
                    let measured = |tag, line| self.measured(tag, action, line);
                    return d
                        .child(measured("confirm-component-object", explained_line("confirm-component-object", &target, &full_path)))
                        .child(measured("confirm-particle-system", explained_line("confirm-particle-system", "1  Particle System", system)))
                        .child(measured("confirm-particle-renderer", explained_line("confirm-particle-renderer", "2  Particle System Renderer", renderer)))
                        .child(measured("confirm-particle-defaults", label("Play On Awake off · Looping off").id("confirm-particle-defaults")))
                        .child(measured("confirm-particle-focus", type_line("confirm-particle-focus", &format!("Open {name}")).text_color(rgb(ACCENT))))
                        .child(label("Unity renderer defaults · One Undo"));
                }
                if audio {
                    let source = text(&action["audioPair"], "extra");
                    let measured = |tag, line| self.measured(tag, action, line);
                    return d
                        .child(measured("confirm-component-object", explained_line("confirm-component-object", &target, &full_path)))
                        .child(measured("confirm-audio-source", explained_line("confirm-audio-source", "1  Audio Source", source)))
                        .child(measured("confirm-audio-defaults", label("No clip · Play On Awake off").id("confirm-audio-defaults")))
                        .child(measured("confirm-audio-filter", explained_line("confirm-audio-filter", &format!("2  {name}"), ty).text_color(rgb(ACCENT))))
                        .child(label("No listener added · One Undo"));
                }
                if urp {
                    let grant = &action["urpPair"];
                    let extra = text(grant, "extra");
                    let measured = |tag, line| self.measured(tag, action, line);
                    return d
                        .child(measured("confirm-component-object", explained_line("confirm-component-object", &target, &full_path)))
                        .child(measured("confirm-component-type", explained_line("confirm-component-type", name, ty).text_color(rgb(ACCENT))))
                        .child(measured("confirm-urp-extra", explained_line("confirm-urp-extra", &format!("Universal Additional {name} Data"), extra)))
                        .child(measured("confirm-urp-pipeline", type_line("confirm-urp-pipeline", &format!("Pipeline · {}", text(grant, "pipelineName")))))
                        .child(label("Two components · One Undo in Unity"));
                }
                if child {
                    let offer = &action["uiChild"];
                    let new_name = text(offer, "name");
                    let mut body = d.child(type_line("confirm-ui-child", new_name).text_color(rgb(ACCENT)))
                        .child(explained_line("confirm-component-object", &format!("Parent · {}", target.strip_prefix("On ").unwrap_or(&target)), &full_path))
                        .child(label(format!("100 × 100 · Center · Layer {}", offer["layer"])))
                        .child(label("Creates and selects a RectTransform."))
                        .child(label("The parent keeps its Transform."));
                    if class != "UnityEngine.RectTransform" {
                        body = body.child(explained_line("confirm-component-type",
                            &format!("Review next · {}", compact_name(name)), ty))
                            .child(label("No other components are added."));
                    }
                    return body.child(label("Undo in Unity"));
                }
                d.child(div().min_w_0().truncate().child(compact_name(name)))
                    .child(explained_line("confirm-component-type", class, ty))
                    .when_some(assembly, |d, assembly| {
                        d.child(explained_line(
                            "confirm-component-assembly",
                            &format!("From  ·  {assembly}"),
                            ty,
                        ))
                    })
                    .child(explained_line(
                        "confirm-component-object",
                        &target,
                        &full_path,
                    ))
                    .when(!remove && !revert && pair::audio_filter(&action["type"]).is_some(), |d| {
                        d.child(div().whitespace_normal().text_color(rgb(WARN))
                            .child("Uses the existing audio component. A listener filter affects the entire mix."))
                    })
                    .when(revert, |d| {
                        d.child(
                            type_line(
                                "confirm-override-field",
                                &format!("{}  ·  {}", text(action, "field"), text(action, "path")),
                            )
                            .text_color(rgb(TEXT)),
                        )
                        .child(self.comparison_value(
                            action,
                            "confirm-override-before",
                            "Instance",
                            text(action, "before"),
                        ))
                        .child(
                            self.comparison_value(
                                action,
                                "confirm-override-after",
                                text(action, "source"),
                                text(action, "after"),
                            )
                            .text_color(rgb(ACCENT)),
                        )
                        .when_some(
                            layers::change_lines(&action["layerReview"]),
                            |d, [on, off]| {
                                d.when_some(on, |d, line| {
                                    d.child(
                                        self.measured(
                                            "confirm-layers-on",
                                            action,
                                            mask_line("confirm-layers-on", line.clone(), &line)
                                                .text_color(rgb(TEXT)),
                                        ),
                                    )
                                })
                                .when_some(off, |d, line| {
                                    d.child(
                                        self.measured(
                                            "confirm-layers-off",
                                            action,
                                            mask_line("confirm-layers-off", line.clone(), &line)
                                                .text_color(rgb(WARN)),
                                        ),
                                    )
                                })
                            },
                        )
                        .child(label("Only this instance changes."))
                    })
                    .child(label("Undo in Unity"))
            })
            .when(reviewed.is_none(), |d| {
                d.child(label("Cancel and reopen this component.").text_color(rgb(WARN)))
            })
            .child(
                row()
                    .justify_end()
                    .child(self.control(
                        "component-cancel",
                        0,
                        "Cancel",
                        "Return without changes",
                        json!({"op":"cancel"}),
                        cx,
                    ))
                    .when(reviewed.is_some(), |d| {
                        d.child(
                            self.control(
                                "component-confirm",
                                0,
                                verb,
                                if particles {
                                    format!("Add a one-shot system and renderer, then open {name}")
                                } else if audio {
                                    format!("Add a silent Audio Source and {name}")
                                } else if urp {
                                    format!("Add {name} and its required URP data")
                                } else if child {
                                    format!("Create {} with only a RectTransform", text(&action["uiChild"], "name"))
                                } else {
                                    format!("{verb} {}", compact_name(name))
                                },
                                json!({"op":"confirm"}),
                                cx,
                            )
                            .text_color(rgb(if remove {
                                ERR
                            } else {
                                ACCENT
                            })),
                        )
                    }),
            );
        if remove || revert {
            panel
        } else {
            self.picker_control(panel, catalog::Spot::Review, cx)
        }
    }
}

impl Cards<'_> {
    // Capture the actual painted buttons in an opt-in disposable test window.
    // A hidden or disabled control never registers a new replay target.
    fn measured(
        &self,
        _tag: &'static str,
        _action: &Value,
        button: Stateful<Div>,
    ) -> Stateful<Div> {
        #[cfg(debug_assertions)]
        if self.app.editor.lab.is_some() && std::env::var_os("MAGS_CHECK_INPUT").is_some() {
            let e = &self.app.editor;
            let label = if _tag == "component-read" {
                e.components.data["components"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .find(|c| c["key"] == _action["key"])
                    .map(|c| text(c, "name"))
                    .unwrap_or("")
            } else {
                text(_action, "label")
            };
            let exact = match (_tag, label) {
                ("attached-show", _) if _action["focusSlot"] == 18 => Some("attached-slot-18"),
                ("attached-filter", _) => {
                    let filter = &_action["browse"]["filter"];
                    let active = &e.components.data["browse"]["filter"];
                    match if filter == "all" { active } else { filter }.as_str() {
                        Some("disabled") => Some("attached-off"),
                        Some("missing") => Some("attached-missing"),
                        Some("scripts") => Some("attached-scripts"),
                        _ => None,
                    }
                }
                ("component-read", "Movement") if _action["key"] == "enum-fixture.route" => {
                    Some("component-read-handoff")
                }
                ("component-read", "Mixer") if _action["key"] == "enum-offline.mixer-b" => {
                    Some("component-read-mixer-b")
                }
                ("property-edit", _) if _action["elementIndex"] == 13 => Some("property-edit-item-13"),
                ("component-read", "Particle System") => Some("component-read-emitter"),
                ("component-read", "Audio Source") => Some("component-read-source"),
                ("component-read", "Camera") => Some("component-read-camera"),
                ("component-read", "Light") => Some("component-read-light"),
                ("component-read", "Mesh Renderer" | "MeshRenderer") => {
                    Some("component-read-renderer")
                }
                ("property-browse", _)
                    if _action["nested"]["index"].as_u64().is_some_and(|index| {
                        index < 12
                            && e.components.data["detail"]["properties"][index as usize]["path"]
                                == "m_Materials"
                    }) =>
                {
                    Some("property-browse-materials")
                }
                ("component-read", "Universal Additional Camera Data") => {
                    Some("component-read-camera-data")
                }
                ("component-read", "Box Collider" | "BoxCollider") => Some("component-read-box"),
                ("component-read", "Rigidbody" | "Rigid Body") => Some("component-read-rigidbody"),
                ("component-required", _) if _action["query"] == "UnityEngine.Rigidbody" => {
                    Some("component-required-rigidbody")
                }
                ("component-add", "Light") => Some("component-add-light"),
                ("component-add", "Box Collider" | "BoxCollider") => Some("component-add-box"),
                ("component-add", "Rigidbody" | "Rigid Body") => Some("component-add-rigidbody"),
                ("property-edit", _)
                    if _action["path"] == "m_Color" && _action["kind"] == "color" =>
                {
                    Some("property-edit-color")
                }
                ("property-edit", _) if _action["path"] == "facing" && _action["kind"] == rotation::KIND => {
                    Some("property-edit-rotation")
                }
                ("property-edit", _) if _action["path"] == "m_Intensity" => {
                    Some("property-intensity")
                }
                ("property-revert", _) if _action["path"] == "m_Intensity" => {
                    Some("property-revert-intensity")
                }
                ("property-toggle", _) if _action["path"] == "m_IsTrigger" => {
                    Some("property-is-trigger")
                }
                _ => None,
            };
            let names = [Some(_tag), exact]
                .into_iter()
                .flatten()
                .filter(|tag| self.marked.borrow_mut().insert(*tag))
                .collect::<Vec<_>>();
            if !names.is_empty() {
                let hits = e.lab_targets.clone();
                return button.relative().child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let mut hits = hits.borrow_mut();
                            hits.insert("component-viewport", window.content_mask().bounds);
                            for name in &names {
                                hits.insert(*name, bounds);
                            }
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full(),
                );
            }
        }
        button
    }
}

#[cfg(test)]
mod confirmation_tests {
    use super::*;

    #[test]
    fn full_mask_disclosure_keeps_every_slot_and_unnamed_bit_below_its_own_header() {
        for (name, mask, entries) in [
            ("Instance", "0x80000001", "0 Default, 31 Unnamed"),
            ("Signal.prefab", "0x00000021", "0 Default, 5 Overlay"),
            ("Dock · 朝.prefab", "0x00000000", "Nothing"),
            ("Dock", "0xFFFFFFFF", "Everything"),
            (
                "プレハブ",
                "0x00000020",
                "5 砂浜 · LongNameWithoutBreaksInTheMiddleOfTheSlotLabel",
            ),
        ] {
            let original = format!("{mask} · {entries}");
            let shown = mask_description(name, &original);
            assert_eq!(shown, format!("{name}  ·  {mask}\n{entries}"));
            let restored = shown
                .strip_prefix(&format!("{name}  ·  "))
                .unwrap()
                .replacen('\n', " · ", 1);
            assert_eq!(restored, original);
        }
        assert_eq!(mask_description("Source", "mask"), "Source  ·  mask");
    }

    #[test]
    fn add_review_separates_the_type_and_assembly_without_repeating_wire_metadata() {
        let input = "UnityEngine.Rigidbody, UnityEngine.PhysicsModule, Version=0.0.0.0, Culture=neutral, PublicKeyToken=null";
        assert_eq!(
            review_identity(input),
            ("UnityEngine.Rigidbody", Some("UnityEngine.PhysicsModule"))
        );
        for assembly in ["Pier.Runtime", "Ship.Runtime", "港.Runtime"] {
            let full = format!("FX.Bell, {assembly}, Version=1.0.0.0");
            assert_eq!(review_identity(&full), ("FX.Bell", Some(assembly)));
        }
        for raw in [
            "FX.Bell",
            "FX.Bell, ",
            "FX.Bell, Version=1",
            "FX.Bell[[Type, A]], B",
            r"FX.Bell\,A, B",
        ] {
            assert_eq!(review_identity(raw), (raw, None));
        }
    }

    #[test]
    fn component_review_disambiguates_the_exact_saved_twin_only_on_a_matching_tree() {
        let mut e = Editor::default();
        e.rows = vec![
            json!({"id":"pier","scene":"Assets/Pier.unity","name":"Pier","depth":0}),
            json!({"id":"a","scene":"Assets/Pier.unity","name":"Lantern","depth":1}),
            json!({"id":"b","scene":"Assets/Pier.unity","name":"Lantern","depth":1}),
            json!({"id":"c","scene":"Assets/Pier.unity","name":"Side  /  Lamp  ·  5","depth":1}),
        ];
        e.tree.rebuild(&e.rows, false);
        e.tree_revision = json!(42);
        e.state = json!({"treeRevision":42,"selection":e.rows[2]});
        assert_eq!(
            confirmation_object(&e),
            (
                "On Lantern  ·  2".to_owned(),
                "Pier.unity  /  Pier  /  Lantern  ·  2".to_owned()
            )
        );
        e.state["selection"] = e.rows[3].clone();
        assert_eq!(confirmation_object(&e).0, "On Side  /  Lamp  ·  5");
        e.state["selection"] = e.rows[2].clone();
        e.state["treeRevision"] = json!(43);
        assert_eq!(confirmation_object(&e).0, "On Lantern");
        e.state["treeRevision"] = json!(42);
        e.rows.push(e.rows[2].clone());
        assert_eq!(confirmation_object(&e).0, "On Lantern");
    }
}
