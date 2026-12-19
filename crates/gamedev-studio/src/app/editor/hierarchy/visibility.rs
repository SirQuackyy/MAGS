//! Editor-local Unity Scene controls. No GameObject activation or scene file edits.
use super::*;
use gpui::InteractiveElement;

const OP: &str = "hierarchyView";
const STALE: &str = "Refresh the Hierarchy and select the object again.";
const UNCONFIRMED: &str = "Scene flag unconfirmed. Check the eye and picking state in Unity.";

fn hex32(v: &Value) -> bool {
    v.as_str()
        .is_some_and(|s| s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

pub(super) fn flags(e: &Editor) -> Result<&Value, &'static str> {
    let state = &e.state;
    let selection = &state["selection"];
    let id = key(selection);
    let view = &state[OP];
    if !e.modern || !e.connected {
        return Err("Reconnect to Unity.");
    }
    if state["playing"] != false || state["paused"] != false {
        return Err("Return to Edit Mode.");
    }
    if view.is_null() || view["version"] != 1 {
        return Err("Update AgentBridge for Scene flags.");
    }
    let i = e.tree.index(id).ok_or(STALE)?;
    if e.tree.limited
        || e.tree.pending_select.is_some()
        || e.tree_revision != state["treeRevision"]
        || !e.tree_revision.is_u64()
        || !state["revision"].is_u64()
        || !hex32(&state["epoch"])
        || !state["selectionGroup"].is_null()
        || e.tree.nodes.iter().filter(|n| n.id == id).count() != 1
        || e.rows
            .get(i)
            .is_none_or(|r| key(r) != id || r["scene"] != selection["scene"])
    {
        return Err(STALE);
    }
    if !id.starts_with("GlobalObjectId_V1-2-")
        || selection["scene"].as_str().is_none_or(str::is_empty)
    {
        return Err("Save the scene to use Scene flags.");
    }
    if selection["scene"] != state["activeScene"] {
        return Err("Use the active scene in Unity.");
    }
    if !hex32(&state["sceneSet"])
        || view["id"] != id
        || !view["hidden"].is_boolean()
        || !view["pickingDisabled"].is_boolean()
        || !view["parent"].is_string()
        || !view["generation"].as_u64().is_some_and(|g| g > 0)
        || view["reason"] != ""
        || view["objectKey"].as_str().is_none_or(|k| {
            k.strip_prefix(state["epoch"].as_str().unwrap_or_default())
                .is_none_or(|part| !part.starts_with('.') || part.len() < 2)
        })
    {
        return Err(STALE);
    }
    Ok(view)
}

fn request(e: &Editor, field: &'static str) -> Option<Value> {
    if !matches!(field, "hidden" | "pickingDisabled")
        || e.busy
        || e.drag.is_some()
        || e.capture
        || e.camera_drag.is_some()
        || e.tree.search.is_some()
        || e.tree.scene_cursor.is_some()
        || e.showing_reference()
    {
        return None;
    }
    let current = flags(e).ok()?;
    let state = &e.state;
    let id = key(&state["selection"]);
    let node = &e.tree.nodes[e.tree.index(id)?];
    if e.tree.closed.contains(&e.tree.scenes[node.group].path) {
        return None;
    }
    let mut parent = node.parent;
    while let Some(i) = parent {
        let ancestor = &e.tree.nodes[i];
        if e.tree.folded.contains(&ancestor.id) {
            return None;
        }
        parent = ancestor.parent;
    }
    Some(
        json!({"expectedEpoch":state["epoch"],"revision":state["revision"],"sceneSet":state["sceneSet"],
        "scene":state["selection"]["scene"],"id":id,"treeRevision":state["treeRevision"],
        "expected":current,"field":field,"value":!current[field].as_bool()?}),
    )
}

fn confirmation(args: &Value, state: &Value) -> Option<&'static str> {
    let after = &state[OP];
    let prior = &args["expected"];
    let (field, other) = match args["field"].as_str()? {
        "hidden" => ("hidden", "pickingDisabled"),
        "pickingDisabled" => ("pickingDisabled", "hidden"),
        _ => return None,
    };
    let wanted = args["value"].as_bool()?;
    if state["hierarchyViewChanged"] != true
        || state["epoch"] != args["expectedEpoch"]
        || state["sceneSet"] != args["sceneSet"]
        || state["activeScene"] != args["scene"]
        || state["selection"]["scene"] != args["scene"]
        || state["selection"]["id"] != args["id"]
        || state["revision"].as_u64()? <= args["revision"].as_u64()?
        || state["playing"] != false
        || !state["selectionGroup"].is_null()
        || after["reason"] != ""
        || after["id"] != args["id"]
        || after["version"] != 1
        || after["generation"].as_u64()? <= prior["generation"].as_u64()?
        || after["objectKey"] != prior["objectKey"]
        || after["parent"] != prior["parent"]
        || after[other].as_bool()? != prior[other].as_bool()?
        || prior[field].as_bool()? == wanted
        || after[field].as_bool()? != wanted
    {
        return None;
    }
    Some(match (field, wanted) {
        ("hidden", true) => "Hidden in Unity Scene · Use Show to restore",
        ("hidden", false) => "Shown in Unity Scene",
        (_, true) => "Scene picking disabled · Use Allow picks to restore",
        (_, false) => "Scene picking enabled",
    })
}

impl Editor {
    pub(in crate::app::editor) fn hierarchy_view_receipt(&mut self, args: &Value) {
        self.message = self.with_save_notice(
            confirmation(args, &self.state)
                .unwrap_or(UNCONFIRMED)
                .into(),
        );
    }
}

#[derive(Clone)]
struct Action {
    owner: Arc<AtomicU8>,
    snapshot: u64,
    field: &'static str,
    shown: Value,
}

impl Action {
    fn activate(&self, app: &mut StudioApp, w: &mut Window, cx: &mut Context<StudioApp>) {
        if !w.is_window_active()
            || !app.editor_visible()
            || !app.editor_unobstructed()
            || !Arc::ptr_eq(&self.owner, &app.editor.keys)
        {
            return;
        }
        let e = &mut app.editor;
        if e.tree.snapshot != self.snapshot || request(e, self.field).as_ref() != Some(&self.shown)
        {
            e.message = e.with_save_notice(STALE.into());
            cx.notify();
            return;
        }
        let mut args = self.shown.clone();
        w.focus(&app.pane_focus(w), cx);
        app.watch_document_focus(w, cx);
        app.editor.focus_hierarchy();
        args["issuedMs"] = json!(now());
        app.editor.object(OP, args);
        cx.notify();
    }
}

fn button(
    e: &Editor,
    current: &Value,
    field: &'static str,
    cx: &mut Context<StudioApp>,
) -> gpui::Stateful<Div> {
    let on = current[field] == true;
    let (caption, detail) = match (field, on) {
        ("hidden", false) => (
            "Hide",
            "Hide only this object in Unity’s Scene view. Game and camera previews can still show it.",
        ),
        ("hidden", true) => ("Show", "Restore the Unity Scene eye for this object only."),
        (_, false) => (
            "Block picks",
            "Disable Scene picking for this object only. It stays selectable in Hierarchy.",
        ),
        (_, true) => ("Allow picks", "Restore Scene picking for this object only."),
    };
    let id: SharedString = format!(
        "scene-flag-{field}-{}-{}",
        key(current),
        current["generation"]
    )
    .into();
    let tip = format!(
        "{} · {detail} Does not change GameObject activation or its children.",
        e.state["selection"]["name"].as_str().unwrap_or("Selection")
    );
    let button = row()
        .id(id)
        .justify_center()
        .rounded_sm()
        .px_1()
        .h(px(23.))
        .flex_none()
        .bg(rgb(if on { 0x254677 } else { 0x293344 }))
        .tooltip(crate::app::perf::tip(tip))
        .child(caption);
    let Some(shown) = request(e, field) else {
        return button.opacity(0.6);
    };
    let action = Action {
        owner: e.keys.clone(),
        snapshot: e.tree.snapshot,
        field,
        shown,
    };
    let key_action = action.clone();
    measured(e, field, button)
        .tab_index(0)
        .cursor_pointer()
        .focus(|d| d.border_1().border_color(rgb(0x83b2ff)))
        .hover(|d| d.bg(rgb(0x385789)))
        .on_key_down(cx.listener(move |app, ev: &KeyDownEvent, w, cx| {
            if matches!(ev.keystroke.key.as_str(), "enter" | "space")
                && ev.keystroke.modifiers == Default::default()
            {
                cx.stop_propagation();
                if !ev.is_held && !ev.prefer_character_input {
                    key_action.activate(app, w, cx);
                }
            }
        }))
        .on_click(cx.listener(move |app, _, w, cx| {
            cx.stop_propagation();
            action.activate(app, w, cx);
        }))
}

pub(super) fn bar(e: &Editor, visible: &[usize], cx: &mut Context<StudioApp>) -> Option<Div> {
    let id = key(&e.state["selection"]);
    if !e.modern
        || e.tree.search.is_some()
        || e.tree.scene_cursor.is_some()
        || !visible.contains(&e.tree.index(id)?)
    {
        return None;
    }
    let row = strip().gap_1().min_w_0().overflow_hidden();
    Some(match flags(e) {
        Err(issue) => {
            let reason = if issue == STALE && e.connected {
                e.state[OP]["reason"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(issue)
            } else {
                issue
            };
            row.child(
                div()
                    .id("scene-flags-unavailable")
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .tooltip(crate::app::perf::tip(reason.to_owned()))
                    .child(label(reason.to_owned())),
            )
        }
        Ok(current) => row
            .child(label("Unity Scene").flex_1().min_w_0().truncate())
            .child(button(e, current, "hidden", cx))
            .child(button(e, current, "pickingDisabled", cx)),
    })
}

#[cfg(debug_assertions)]
mod replay;
#[cfg(test)]
mod tests;
