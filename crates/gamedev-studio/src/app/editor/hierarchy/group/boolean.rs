//! Confirm one built-in Boolean property on the exact selected scene instances.
use super::*;

#[cfg(debug_assertions)]
mod replay;

pub(in crate::app::editor) const OP: &str = "editGroupBoolean";
const STALE_REVIEW: &str = "Component review changed or expired. Review again.";

pub(in crate::app::editor::hierarchy) struct Review {
    owner: Arc<AtomicU8>,
    window: gpui::AnyWindowHandle,
    request: Value,
    targets: Value,
    token: String,
    snapshot: u64,
    expires: Instant,
}

fn field_for(type_name: &str) -> Option<(&'static str, &'static str)> {
    match type_name {
        "UnityEngine.BoxCollider"
        | "UnityEngine.SphereCollider"
        | "UnityEngine.CapsuleCollider" => Some(("isTrigger", "Is Trigger")),
        "UnityEngine.Rigidbody" => Some(("useGravity", "Use Gravity")),
        _ => None,
    }
}

fn request(e: &Editor, type_name: &str, value: bool) -> Option<Value> {
    let (field, _) = field_for(type_name)?;
    let s = &e.state;
    let group = &s["selectionGroup"];
    let rows = members(s);
    if !e.connected
        || !e.modern
        || e.tree.limited
        || s["editGroupBoolean"] != 1
        || s["playing"] != false
        || !s["selection"].is_null()
        || !group["reason"].is_null()
        || s["epoch"].as_str().is_none_or(str::is_empty)
        || !s["revision"].is_u64()
        || !e.tree_revision.is_u64()
        || e.tree_revision != s["treeRevision"]
        || !(2..=LIMIT).contains(&rows.len())
        || group["count"].as_u64() != Some(rows.len() as u64)
        || group["primary"] != rows[0]["id"]
        || !s["activeScene"].is_string()
    {
        return None;
    }
    let comparison = &group["componentComparison"];
    let n = rows.len() as u64;
    if comparison["limited"] != false || comparison["missingSlots"] != 0 {
        return None;
    }
    let mut matching = comparison["types"]
        .as_array()?
        .iter()
        .filter(|r| r["type"] == type_name);
    let component = matching.next()?;
    if matching.next().is_some()
        || component["min"] != 1
        || component["max"] != 1
        || component["objects"].as_u64() != Some(n)
        || component["total"].as_u64() != Some(n)
    {
        return None;
    }
    let mut seen = HashSet::new();
    let mut expected = Vec::with_capacity(rows.len());
    for row in rows {
        let id = key(row);
        if id.is_empty()
            || !seen.insert(id)
            || row["scene"] != s["activeScene"]
            || e.tree.nodes.iter().filter(|node| node.id == id).count() != 1
        {
            return None;
        }
        expected.push(id);
    }
    Some(json!({
        "action":OP,"stage":"review","id":null,"expectedEpoch":s["epoch"],"revision":s["revision"],
        "treeRevision":e.tree_revision,"type":type_name,"field":field,"value":value,"expected":expected
    }))
}

fn target_count(args: &Value, targets: &Value) -> Option<usize> {
    let target = args["value"].as_bool()?;
    let expected = args["expected"].as_array()?;
    let rows = targets.as_array()?;
    if rows.len() != expected.len() || !(2..=LIMIT).contains(&rows.len()) {
        return None;
    }
    let mut keys = HashSet::new();
    let mut count = 0;
    for (row, id) in rows.iter().zip(expected) {
        let component = row["key"].as_str().filter(|s| !s.is_empty())?;
        let slot = row["slot"].as_u64()?;
        if &row["id"] != id || !keys.insert(component) || !(1..=64).contains(&slot) {
            return None;
        }
        count += usize::from(row["before"].as_bool()? != target);
    }
    (count > 0).then_some(count)
}

impl Review {
    pub(super) fn valid(&self, e: &Editor) -> bool {
        Arc::ptr_eq(&self.owner, &e.keys)
            && self.snapshot == e.tree.snapshot
            && Instant::now() < self.expires
            && self.request["type"]
                .as_str()
                .zip(self.request["value"].as_bool())
                .and_then(|(name, value)| request(e, name, value))
                .as_ref()
                == Some(&self.request)
    }
    fn current(&self, e: &Editor, window: gpui::AnyWindowHandle) -> bool {
        self.window == window && self.valid(e)
    }
}

impl Editor {
    pub(in crate::app::editor) fn group_boolean_receipt(&mut self, args: &Value) {
        let initiating_window = self.group_boolean_window.take();
        self.tree.boolean_review = None;
        let reply = &self.state["groupBooleanResult"];
        let review = || -> Option<Review> {
            let token = reply["token"].as_str()?.to_owned();
            if token.len() != 32
                || !token.bytes().all(|b| b.is_ascii_hexdigit())
                || reply["field"] != args["field"]
                || reply["value"] != args["value"]
                || request(self, args["type"].as_str()?, args["value"].as_bool()?)?.ne(args)
            {
                return None;
            }
            target_count(args, &reply["targets"])?;
            Some(Review {
                owner: self.keys.clone(),
                window: initiating_window?,
                request: args.clone(),
                targets: reply["targets"].clone(),
                token,
                snapshot: self.tree.snapshot,
                expires: Instant::now() + Duration::from_secs(55),
            })
        };
        self.message = match args["stage"].as_str() {
            Some("review") => match review() {
                Some(confirmed) => {
                    self.tree.boolean_review = Some(Arc::new(confirmed));
                    "Review the selected component values in Inspector.".into()
                }
                None => STALE_REVIEW.into(),
            },
            Some("cancel") if reply["cancelled"] == true => "Component change cancelled.".into(),
            Some("apply") if applied(args, &self.state) => {
                "Component values updated · One Unity Undo".into()
            }
            _ => "Component change unconfirmed. Check Unity before acting again.".into(),
        };
    }
}

fn applied(args: &Value, state: &Value) -> bool {
    let reply = &state["groupBooleanResult"];
    let expected = args["expected"]
        .as_array()
        .map(Vec::as_slice)
        .unwrap_or_default();
    let rows = members(state);
    reply["applied"] == true
        && reply["field"] == args["field"]
        && reply["value"] == args["value"]
        && reply["targets"] == args["targets"]
        && target_count(args, &args["targets"])
            .is_some_and(|count| reply["changed"].as_u64() == Some(count as u64))
        && state["epoch"] == args["expectedEpoch"]
        && state["treeRevision"] == args["treeRevision"]
        && state["dirty"] == true
        && state["selection"].is_null()
        && rows.len() == expected.len()
        && rows
            .iter()
            .zip(expected)
            .all(|(row, exp)| &row["id"] == exp)
        && state["revision"]
            .as_u64()
            .zip(args["revision"].as_u64())
            .is_some_and(|(a, b)| a > b)
}

fn action(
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
    let disabled = e.busy || e.capture || e.drag.is_some() || e.tree.pending_select.is_some();
    let d = row()
        .id(tag)
        .rounded_sm()
        .px_2()
        .h(px(23.))
        .justify_center()
        .bg(rgb(if stage == "apply" { 0x2858c9 } else { 0x293547 }))
        .child(title);
    measured(e, tag, d).when(!disabled, |d| {
        d.cursor_pointer()
            .hover(|d| d.bg(rgb(0x385789)))
            .on_click(cx.listener(move |s, _, w, cx| {
                if !s.editor_visible()
                    || !s.editor_unobstructed()
                    || !w.is_window_active()
                    || s.active_inspector_window(cx) != Some(w.window_handle())
                    || !Arc::ptr_eq(&s.editor.keys, &owner)
                    || s.editor.tree.snapshot != snapshot
                {
                    return;
                }
                let e = &mut s.editor;
                if e.busy
                    || e.capture
                    || e.drag.is_some()
                    || e.tree.pending_select.is_some()
                    || shown["type"]
                        .as_str()
                        .zip(shown["value"].as_bool())
                        .and_then(|(name, value)| request(e, name, value))
                        .as_ref()
                        != Some(&shown)
                {
                    return;
                }
                let mut args = shown.clone();
                if let Some(review) = &review {
                    if !review.current(e, w.window_handle())
                        || e.tree
                            .boolean_review
                            .as_ref()
                            .is_none_or(|active| !Arc::ptr_eq(active, review))
                    {
                        return;
                    }
                    args["targets"] = review.targets.clone();
                    args["token"] = json!(review.token);
                    args["stage"] = json!(stage);
                } else if e
                    .tree
                    .boolean_review
                    .as_ref()
                    .is_some_and(|r| r.current(e, w.window_handle()))
                    || e.tree.light_review.as_ref().is_some_and(|r| r.current(e))
                {
                    return;
                }
                e.tree.boolean_review = None;
                e.group_boolean_window = Some(w.window_handle());
                w.focus(&s.pane_focus(w), cx);
                if stage == "apply" {
                    s.watch_document_focus(w, cx);
                }
                s.editor.object(OP, args);
                cx.notify();
            }))
    })
}

fn visible_review<'a>(app: &'a StudioApp, cx: &gpui::App) -> Option<&'a Arc<Review>> {
    let review = app.editor.tree.boolean_review.as_ref()?;
    review
        .current(&app.editor, app.active_inspector_window(cx)?)
        .then_some(review)
}

pub(super) fn review_panel(app: &StudioApp, cx: &mut Context<StudioApp>) -> Option<Div> {
    let e = &app.editor;
    let review = visible_review(app, cx)?;
    let (_, label_text) = field_for(review.request["type"].as_str()?)?;
    let count = target_count(&review.request, &review.targets)?;
    let answer = if review.request["value"] == true {
        "On"
    } else {
        "Off"
    };
    let mut body = div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .rounded_md()
        .p_2()
        .bg(rgb(0x1b2432))
        .child(label(format!(
            "Set {label_text} to {answer} · {count} to change"
        )))
        .child(label("Scene instances · One Unity Undo"))
        .child(
            row()
                .child(action(
                    e,
                    "group-boolean-cancel",
                    "Cancel",
                    "cancel",
                    review.request.clone(),
                    Some(review.clone()),
                    cx,
                ))
                .child(action(
                    e,
                    "group-boolean-apply",
                    "Apply",
                    "apply",
                    review.request.clone(),
                    Some(review.clone()),
                    cx,
                )),
        );
    for (index, target) in review.targets.as_array()?.iter().enumerate() {
        let path = e.tree.selected_path(target["id"].as_str())?;
        // Every reviewed object belongs to this scene. Keep its name and
        // sibling suffix visible while retaining the full path on hover.
        let scene_path = e.state["activeScene"]
            .as_str()?
            .trim_start_matches("Assets/");
        let local_path = path
            .strip_prefix(scene_path)
            .and_then(|rest| rest.strip_prefix("  /  "))
            .unwrap_or(&path)
            .to_owned();
        let slot = target["slot"].as_u64()?;
        let before = target["before"].as_bool()?;
        let from = if before { "On" } else { "Off" };
        let transition = if from == answer {
            format!("#{slot} · {from} · Unchanged")
        } else {
            format!("#{slot} · {from} → {answer}")
        };
        body = body.child(
            row()
                .id(("group-boolean-target", index))
                .min_w_0()
                .tooltip(crate::app::perf::tip(path))
                .child(div().min_w_0().flex_1().truncate().child(local_path))
                .child(label(transition)),
        );
    }
    Some(body)
}

pub(super) fn panel(app: &StudioApp, type_name: &str, cx: &mut Context<StudioApp>) -> Option<Div> {
    if visible_review(app, cx).is_some() {
        return None;
    }
    let e = &app.editor;
    let (_, label_text) = field_for(type_name)?;
    let yes = request(e, type_name, true)?;
    let no = request(e, type_name, false)?;
    Some(
        div()
            .flex()
            .flex_col()
            .gap_1()
            .min_w_0()
            .child(label(label_text))
            .child(
                row()
                    .child(action(
                        e,
                        "group-boolean-off",
                        "Review off",
                        "review",
                        no,
                        None,
                        cx,
                    ))
                    .child(action(
                        e,
                        "group-boolean-on",
                        "Review on",
                        "review",
                        yes,
                        None,
                        cx,
                    )),
            ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn review_counts_only_changed_slots_and_refuses_substituted_members() {
        let args = json!({"expected":["first","second"],"value":true});
        let good = json!([
            {"id":"first","key":"component-a","slot":3,"before":false},
            {"id":"second","key":"component-b","slot":2,"before":true}
        ]);
        assert_eq!(target_count(&args, &good), Some(1));
        let mut wrong = good.clone();
        wrong[1]["id"] = json!("first");
        assert!(target_count(&args, &wrong).is_none());
        wrong = good;
        wrong[1]["slot"] = json!(0);
        assert!(target_count(&args, &wrong).is_none());
    }
}
