//! Explicit, bounded snapshots of shared serialized fields.
use super::*;

const PAGE_SIZE: usize = 8;
const MAX_PAGES: usize = 16;

pub(in crate::app::editor::hierarchy) struct Comparison {
    request: Value,
    window: gpui::AnyWindowHandle,
    snapshot: u64,
    reply: Value,
}

fn request_page(e: &Editor, type_name: &str, assembly: &str, page: usize) -> Option<Value> {
    if page >= MAX_PAGES {
        return None;
    }
    let mut args = request(e, type_name, Some(assembly), "compare", false)?;
    let fields = args.as_object_mut()?;
    fields.remove("field");
    fields.remove("value");
    args["stage"] = json!("compare");
    args["page"] = json!(page);
    Some(args)
}

fn matches_request(e: &Editor, args: &Value) -> bool {
    let page = args["page"].as_u64().and_then(|n| usize::try_from(n).ok());
    page.and_then(|n| request_page(e, args["type"].as_str()?, args["assembly"].as_str()?, n))
        .as_ref()
        == Some(args)
}

fn valid_reply(args: &Value, reply: &Value) -> Option<()> {
    let page = usize::try_from(reply["page"].as_u64()?).ok()?;
    let pages = usize::try_from(reply["pages"].as_u64()?).ok()?;
    let count = args["expected"].as_array()?.len();
    let fields = reply["fields"].as_array()?;
    if reply["comparison"] != true
        || reply["page"] != args["page"]
        || reply["type"] != args["type"]
        || reply["assembly"] != args["assembly"]
        || reply["expected"] != args["expected"]
        || pages > MAX_PAGES
        || page >= pages
        || (reply["limited"].as_bool()? && pages != MAX_PAGES)
        || fields.len() > PAGE_SIZE
        || (fields.len() != PAGE_SIZE && page + 1 < pages)
        || (fields.is_empty() && pages != 1)
        || !(2..=LIMIT).contains(&count)
    {
        return None;
    }
    let mut seen = HashSet::new();
    for field in fields {
        let path = field["path"].as_str()?;
        let name = field["label"].as_str()?;
        let values = field["values"].as_array()?;
        if path.is_empty()
            || path.len() > 2048
            || !seen.insert(path)
            || name.is_empty()
            || name.len() > 512
            || values.len() != count
        {
            return None;
        }
        for cell in values {
            if cell["value"].as_str()?.chars().count() > 161 {
                return None;
            }
            cell["comparable"].as_bool()?;
            cell["override"].as_bool()?;
        }
    }
    Some(())
}

pub(super) fn receipt(e: &mut Editor, args: &Value, window: Option<gpui::AnyWindowHandle>) {
    let reply = &e.state["groupBooleanResult"];
    e.tree.field_comparison = window
        .filter(|_| matches_request(e, args) && valid_reply(args, reply).is_some())
        .map(|window| Comparison {
            request: args.clone(),
            window,
            snapshot: e.tree.snapshot,
            reply: reply.clone(),
        });
    e.message = if e.tree.field_comparison.is_some() {
        "Component field snapshot loaded.".into()
    } else {
        "Component fields changed. Compare again.".into()
    };
}

fn button(
    app: &StudioApp,
    id: usize,
    title: &'static str,
    args: Value,
    cx: &mut Context<StudioApp>,
) -> gpui::Stateful<Div> {
    let e = &app.editor;
    let owner = e.keys.clone();
    let snapshot = e.tree.snapshot;
    let disabled = e.busy
        || e.capture
        || e.drag.is_some()
        || e.tree.pending_select.is_some()
        || visible_review(app, cx).is_some()
        || e.tree.light_review.as_ref().is_some_and(|r| r.current(e));
    row()
        .id(("group-field-snapshot", id))
        .rounded_sm()
        .px_2()
        .h(px(23.))
        .bg(rgb(0x293547))
        .child(title)
        .when(disabled, |row| row.opacity(0.55))
        .when(!disabled, |row| {
            row.cursor_pointer()
                .hover(|row| row.bg(rgb(0x385789)))
                .on_click(cx.listener(move |s, _, w, cx| {
                    let e = &s.editor;
                    if !s.editor_visible()
                        || !s.editor_unobstructed()
                        || !w.is_window_active()
                        || s.active_inspector_window(cx) != Some(w.window_handle())
                        || !Arc::ptr_eq(&e.keys, &owner)
                        || e.tree.snapshot != snapshot
                        || e.busy
                        || e.capture
                        || e.drag.is_some()
                        || e.tree.pending_select.is_some()
                        || visible_review(s, cx).is_some()
                        || e.tree.light_review.as_ref().is_some_and(|r| r.current(e))
                        || !matches_request(e, &args)
                    {
                        return;
                    }
                    s.editor.tree.field_comparison = None;
                    s.editor.group_boolean_window = Some(w.window_handle());
                    w.focus(&s.pane_focus(w), cx);
                    s.editor.object(OP, args.clone());
                    cx.notify();
                }))
        })
}

fn status(values: &[Value]) -> Option<&'static str> {
    let first = values.first()?;
    if values.iter().any(|cell| cell["comparable"] != true) {
        return None;
    }
    Some(
        if values.iter().all(|cell| cell["value"] == first["value"]) {
            "Same"
        } else {
            "Mixed"
        },
    )
}

pub(in crate::app::editor::hierarchy) fn panel(
    app: &StudioApp,
    type_name: &str,
    assembly: &str,
    index: usize,
    cx: &mut Context<StudioApp>,
) -> Option<Div> {
    let e = &app.editor;
    let first = request_page(e, type_name, assembly, 0)?;
    let mut body = div().flex().flex_col().gap_1().min_w_0();
    let Some(comparison) = e.tree.field_comparison.as_ref().filter(|view| {
        view.snapshot == e.tree.snapshot
            && app.active_inspector_window(cx) == Some(view.window)
            && view.request["type"] == type_name
            && view.request["assembly"] == assembly
            && matches_request(e, &view.request)
    }) else {
        return Some(body.child(button(app, index * 3, "Compare fields", first, cx)));
    };
    let reply = &comparison.reply;
    let page = usize::try_from(reply["page"].as_u64()?).ok()?;
    let pages = usize::try_from(reply["pages"].as_u64()?).ok()?;
    let controls = row()
        .child(button(
            app,
            index * 3,
            "Refresh",
            comparison.request.clone(),
            cx,
        ))
        .children(
            page.checked_sub(1)
                .and_then(|n| request_page(e, type_name, assembly, n))
                .map(|args| button(app, index * 3 + 1, "Prev", args, cx)),
        )
        .children(
            (page + 1 < pages)
                .then_some(page + 1)
                .and_then(|n| request_page(e, type_name, assembly, n))
                .map(|args| button(app, index * 3 + 2, "Next", args, cx)),
        );
    body = body
        .child(controls)
        .child(label(format!("Field snapshot · {} of {pages}", page + 1)));
    if reply["limited"] == true {
        body = body.child(label("Open Unity for fields beyond this snapshot."));
    }
    let fields = reply["fields"].as_array()?;
    if fields.is_empty() {
        return Some(body.child(label("No visible serialized fields.")));
    }
    let ids = reply["expected"].as_array()?;
    let names: Vec<_> = ids
        .iter()
        .map(|id| e.tree.selected_path(id.as_str()))
        .collect::<Option<_>>()?;
    for (field_index, field) in fields.iter().enumerate() {
        let values = field["values"].as_array()?;
        let mut section = div().flex().flex_col().gap_0().min_w_0();
        section = section.child(
            row()
                .min_w_0()
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .truncate()
                        .child(field["label"].as_str()?.to_owned()),
                )
                .children(status(values).map(label)),
        );
        for (object_index, (object, cell)) in names.iter().zip(values).enumerate() {
            let id = object.rsplit("  /  ").next().unwrap_or(object);
            let value = cell["value"].as_str()?;
            let marker = if cell["override"] == true {
                " · Override"
            } else {
                ""
            };
            let shown = if value.is_empty() { "—" } else { value };
            section = section.child(
                row()
                    .min_w_0()
                    .id(("group-field-value", field_index * LIMIT + object_index))
                    .tooltip(crate::app::perf::tip(format!("{object} · {shown}{marker}")))
                    .child(div().min_w_0().flex_1().truncate().child(id.to_owned()))
                    .child(label(format!("{shown}{marker}")).max_w(px(130.)).truncate()),
            );
        }
        body = body.child(section);
    }
    Some(body)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_snapshot_checks_targets_page_shape_and_value_kind() {
        let args = json!({"type":"Foo","assembly":"Game","page":0,"expected":["a","b"]});
        let reply = json!({"comparison":true,"type":"Foo","assembly":"Game","page":0,"pages":1,
        "limited":false,"expected":["a","b"],"fields":[{"label":"Ready","path":"ready","values":[
            {"value":"true","override":false,"comparable":true},
            {"value":"false","override":true,"comparable":true}
        ]}]});
        assert!(valid_reply(&args, &reply).is_some());
        let mut wrong = reply.clone();
        wrong["expected"] = json!(["b", "a"]);
        assert!(valid_reply(&args, &wrong).is_none());
        let mut wrong = reply.clone();
        wrong["pages"] = json!(2);
        assert!(valid_reply(&args, &wrong).is_none());
        let mut values = reply["fields"][0]["values"].as_array().unwrap().clone();
        assert_eq!(status(&values), Some("Mixed"));
        values[1]["comparable"] = json!(false);
        assert_eq!(status(&values), None);
    }
}
