//! One explicit, expiring review for one Unity Light field. No draft can
//! rebind to a later selection, Undo history, window owner or replacement offer.
use super::*;

const OP: &str = "editGroupLights";
const EXPIRED: &str = "The Light review changed or expired. Review again.";

pub(in crate::app::editor::hierarchy) struct Review {
    owner: Arc<AtomicU8>,
    request: Value,
    group: Value,
    token: String,
    snapshot: u64,
    expires: Instant,
}

fn request(e: &Editor, value: bool) -> Option<Value> {
    let state = &e.state;
    let group = &state["selectionGroup"];
    let rows = members(state);
    if !e.modern
        || !e.connected
        || e.tree.limited
        || state["editGroupLights"] != 1
        || state["playing"] != false
        || !state["selection"].is_null()
        || state["epoch"].as_str().is_none_or(str::is_empty)
        || !state["activeScene"].is_string()
        || !state["revision"].is_u64()
        || !e.tree_revision.is_u64()
        || e.tree_revision != state["treeRevision"]
        || !(2..=LIMIT).contains(&rows.len())
        || group["count"].as_u64() != Some(rows.len() as u64)
        || group["primary"] != rows[0]["id"]
        || !group["reason"].is_null()
    {
        return None;
    }
    let mut ids = HashSet::new();
    let mut keys = HashSet::new();
    let mut expected = Vec::new();
    for m in rows {
        let id = key(m);
        let light = m["lightKey"].as_str()?;
        let enabled = m["lightEnabled"].as_bool()?;
        if id.is_empty()
            || light.is_empty()
            || !ids.insert(id)
            || !keys.insert(light)
            || m["scene"] != state["activeScene"]
            || !m["lightIssue"].is_null()
            || m["lightStamp"].as_str().is_none_or(str::is_empty)
            || e.tree.nodes.iter().filter(|n| n.id == id).count() != 1
        {
            return None;
        }
        expected.push(json!({"id":id,"key":light,"enabled":enabled}));
    }
    if expected.iter().all(|r| r["enabled"] == value) {
        return None;
    }
    Some(
        json!({"action":OP,"stage":"review","id":null,"expectedEpoch":state["epoch"],
        "revision":state["revision"],"treeRevision":e.tree_revision,"expected":expected,"value":value}),
    )
}

fn changed(args: &Value) -> usize {
    args["expected"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|m| m["enabled"] != args["value"])
        .count()
}

impl Review {
    fn receive(e: &Editor, args: &Value, reply: &Value) -> Option<Self> {
        let value = args["value"].as_bool()?;
        let token = reply["token"].as_str()?;
        if token.len() != 32
            || !token.bytes().all(|n| n.is_ascii_hexdigit())
            || reply["changed"].as_u64() != Some(changed(args) as u64)
            || reply["value"] != value
            || request(e, value)?.ne(args)
        {
            return None;
        }
        Some(Self {
            owner: e.keys.clone(),
            request: args.clone(),
            group: e.state["selectionGroup"].clone(),
            token: token.to_owned(),
            snapshot: e.tree.snapshot,
            expires: Instant::now() + Duration::from_secs(55),
        })
    }

    pub(super) fn current(&self, e: &Editor) -> bool {
        Arc::ptr_eq(&self.owner, &e.keys)
            && self.snapshot == e.tree.snapshot
            && Instant::now() < self.expires
            && e.state["selectionGroup"] == self.group
            && request(e, self.request["value"] == true).as_ref() == Some(&self.request)
    }
}

// Never emit a raw Unity exception, log line, path, request or review token.
// This trace is consumed by the marker-gated, disposable GPUI replay only.
#[cfg(any(test, debug_assertions))]
fn refusal(error: &str) -> &'static str {
    let line = error.lines().next().unwrap_or_default();
    match line.strip_prefix("unity bridge error: ").unwrap_or(line) {
        "Window focus changed. Review the Lights again." => "window-focus",
        "Editor changed or busy" => "editor-busy",
        "Editor session changed. Refresh before continuing." => "editor-session",
        "Group selection and editing require the attached desktop." => "desktop-role",
        "Stale revision. Refresh selection." => "editor-revision",
        "An edit is in progress" => "pending-gesture",
        "The reviewed lights changed or expired. Refresh the selection before editing." => {
            "stale-review"
        }
        "The Light selection changed. Review the Lights again." => "selection-event",
        "The hierarchy changed. Review the Lights again." => "hierarchy-event",
        "Undo or Redo changed the scene. Review the Lights again." => "undo-event",
        "This Light review expired. Review the Lights again." => "expired",
        "This Light review is no longer active." => "inactive",
        "The Light review token changed. Review the Lights again." => "ticket",
        "Unity has not refreshed the Light review. Review again after the Inspector updates."
        | "Unity has not confirmed a stable Light selection yet. Review the Lights again." => {
            "refresh-pending"
        }
        "The Light selection or scene revision changed. Review the Lights again." => {
            "scene-revision"
        }
        "The reviewed Light components changed. Review the Lights again." => "component-identity",
        "The reviewed Light properties changed. Review the Lights again." => "signature",
        "Open this Light in Unity." => "field-access",
        "Unity rejected this Light change." => "write-rejected",
        "Unity did not confirm the selected Light states." => "readback",
        other if other.starts_with("Unity opened another Undo group.") => "foreign-undo",
        other if other.contains("timed out") => "timeout",
        _ => "unclassified",
    }
}

impl Editor {
    #[cfg(debug_assertions)]
    pub(in crate::app::editor) fn report_group_failure(args: &Value, result: &Result<Value>) {
        if std::env::var("MAGS_CHECK_INPUT").as_deref() != Ok("hierarchy-selection") {
            return;
        }
        let Err(error) = result else { return };
        let stage = match (args["action"].as_str(), args["stage"].as_str()) {
            (Some("selectGroup"), _) => "select",
            (Some(OP), Some("review")) => "review",
            (Some(OP), Some("cancel")) => "cancel",
            (Some(OP), Some("apply")) => "apply",
            _ => return,
        };
        println!(
            "MAGS_GROUP_REFUSED stage={stage} cause={}",
            refusal(&error.to_string())
        );
    }

    pub(in crate::app::editor) fn group_light_receipt(&mut self, args: &Value) {
        self.tree.light_review = None;
        let reply = &self.state["groupLightResult"];
        self.message = match args["stage"].as_str() {
            Some("review") => match Review::receive(self, args, reply) {
                Some(review) => {
                    self.tree.light_review = Some(Arc::new(review));
                    "Review the selected Lights in Inspector.".into()
                }
                None => EXPIRED.into(),
            },
            Some("cancel") if reply["cancelled"] == true => "Light change cancelled.".into(),
            Some("apply") if confirmed(args, &self.state) => format!(
                "{} Light components updated · Undo in Unity or MAGS",
                changed(args)
            ),
            _ => "Light change unconfirmed. Check Unity before acting again.".into(),
        };
    }

    fn light_action(
        &mut self,
        shown: &Value,
        review: Option<&Arc<Review>>,
        stage: &str,
    ) -> Option<Value> {
        if self.busy
            || self.drag.is_some()
            || self.capture
            || self.tree.pending_select.is_some()
            || request(self, shown["value"].as_bool()?).as_ref() != Some(shown)
        {
            return None;
        }
        let mut args = shown.clone();
        if stage == "review" {
            if self
                .tree
                .light_review
                .as_ref()
                .is_some_and(|r| r.current(self))
                || self.tree.boolean_review.as_ref().is_some_and(|r| r.valid(self))
            {
                return None;
            }
            self.tree.light_review = None;
        } else {
            let r = review?;
            if !matches!(stage, "apply" | "cancel")
                || r.request != *shown
                || !r.current(self)
                || !self
                    .tree
                    .light_review
                    .as_ref()
                    .is_some_and(|live| Arc::ptr_eq(live, r))
            {
                return None;
            }
            // Consume locally before queueing, including a lost acknowledgement.
            self.tree.light_review = None;
            args["token"] = json!(r.token);
            args["stage"] = json!(stage);
        }
        Some(args)
    }
}

fn confirmed(args: &Value, state: &Value) -> bool {
    let reply = &state["groupLightResult"];
    let Some(expected) = args["expected"].as_array() else {
        return false;
    };
    let rows = members(state);
    reply["applied"] == true
        && args["value"].is_boolean()
        && reply["value"] == args["value"]
        && changed(args) > 0
        && reply["changed"].as_u64() == Some(changed(args) as u64)
        && state["epoch"] == args["expectedEpoch"]
        && state["selection"].is_null()
        && state["treeRevision"] == args["treeRevision"]
        && state["dirty"] == true
        && state["revision"]
            .as_u64()
            .zip(args["revision"].as_u64())
            .is_some_and(|(a, b)| a > b)
        && rows.len() == expected.len()
        && rows.iter().zip(expected).all(|(m, r)| {
            m["id"] == r["id"] && m["lightKey"] == r["key"] && m["lightEnabled"] == args["value"]
        })
}

fn button(
    e: &Editor,
    tag: &'static str,
    title: &'static str,
    stage: &'static str,
    shown: Value,
    review: Option<Arc<Review>>,
    cx: &mut Context<StudioApp>,
) -> gpui::Stateful<Div> {
    let owner = e.keys.clone();
    let snapshot = e.tree.snapshot;
    let d = row()
        .id(tag)
        .rounded_sm()
        .px_2()
        .h(px(23.))
        .justify_center()
        .bg(rgb(if stage == "apply" { 0x2858c9 } else { 0x293547 }))
        .child(title);
    measured(e, tag, d).when(!e.busy && e.drag.is_none() && !e.capture, |d| {
        d.cursor_pointer()
            .hover(|d| d.bg(rgb(0x385789)))
            .on_click(cx.listener(move |s, _, w, cx| {
                if !s.editor_visible()
                    || !s.editor_unobstructed()
                    || !w.is_window_active()
                    || !Arc::ptr_eq(&s.editor.keys, &owner)
                    || s.editor.tree.snapshot != snapshot
                {
                    return;
                }
                let Some(args) = s.editor.light_action(&shown, review.as_ref(), stage) else {
                    return;
                };
                w.focus(&s.pane_focus(w), cx);
                if stage == "apply" {
                    s.watch_document_focus(w, cx);
                }
                s.editor.dock.select_scene();
                s.editor.panel = Panel::Inspector;
                s.editor.object(OP, args);
                cx.notify();
            }))
    })
}

pub(super) fn panel(e: &Editor, cx: &mut Context<StudioApp>) -> Div {
    let body = div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .bg(rgb(0x1a222e))
        .rounded_sm()
        .p_1();
    let rows = members(&e.state);
    if e.state[OP] != 1 {
        return body.child(label("Light controls require a newer AgentBridge."));
    }
    let reason = rows.iter().find_map(|m| m["lightIssue"].as_str());
    if let Some(reason) = reason {
        return body.child(label(reason.to_owned()));
    }
    let off = request(e, false);
    let on = request(e, true);
    if off.is_none() && on.is_none() {
        return body.child(label(
            "Select editable Lights together in the active scene.",
        ));
    }
    let enabled = rows.iter().filter(|m| m["lightEnabled"] == true).count();
    let total = rows.len();
    let title = format!("Light  ·  {enabled} of {total} enabled");
    let mut body = body.child(title);
    if let Some(review) = e.tree.light_review.as_ref().filter(|r| r.current(e)) {
        let value = review.request["value"] == true;
        let action = if value { "Enable" } else { "Disable" };
        let count = changed(&review.request);
        body = body.child(format!("{action} {count} of {total} Lights?"));
        for (i, m) in rows
            .iter()
            .filter(|m| m["lightEnabled"] != value)
            .enumerate()
        {
            let path = e.tree.selected_path(Some(key(m))).unwrap_or_default();
            body = body.child(
                row()
                    .id(("group-light-review", i))
                    .min_w_0()
                    .tooltip(crate::app::perf::tip(path.clone()))
                    .child(div().min_w_0().truncate().child(path)),
            );
        }
        body = body
            .child(label("Scene instances only  ·  One Unity Undo"))
            .child(
                row()
                    .child(button(
                        e,
                        "group-lights-cancel",
                        "Cancel",
                        "cancel",
                        review.request.clone(),
                        Some(review.clone()),
                        cx,
                    ))
                    .child(button(
                        e,
                        "group-lights-apply",
                        action,
                        "apply",
                        review.request.clone(),
                        Some(review.clone()),
                        cx,
                    )),
            );
    } else {
        let mut actions = row();
        if let Some(args) = off {
            actions = actions.child(button(
                e,
                "group-lights-off",
                "Review off",
                "review",
                args,
                None,
                cx,
            ));
        }
        if let Some(args) = on {
            actions = actions.child(button(
                e,
                "group-lights-on",
                "Review on",
                "review",
                args,
                None,
                cx,
            ));
        }
        body = body.child(actions);
    }
    body
}

#[cfg(test)]
mod tests;
