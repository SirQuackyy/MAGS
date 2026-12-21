//! Read-only index of slots on one selected object, independent of Add Component.
//! Only the original, freshly read component card can expose mutation controls.
use super::*;

// Keep a single return address, never a cached component card or edit.
// A new read must prove the exact membership and ordered results again.
pub(in crate::app::editor::components) struct Back {
    request: Value,
    results: Value,
    slot: u64,
}

// This is display and search metadata only. Resolving a hit always requires
// the same slot, opaque component key and membership signature as before.
pub(super) fn identity_label(row: &Value) -> String {
    let ty = text(row, "type");
    match text(row, "scriptAssembly") {
        "" => ty.to_owned(),
        assembly => format!("{ty}, {assembly}"),
    }
}

fn script_count(data: &Value) -> Option<u64> {
    let count = data["slotSummary"]["scripts"].as_u64()?;
    (count <= data["count"].as_u64()?).then_some(count)
}

fn script_page(data: &Value) -> Option<()> {
    let summary = script_count(data)?;
    let view = &data["browse"];
    let count = view["count"].as_u64()?;
    let page = view["page"].as_u64()?;
    let pages = count.div_ceil(8).max(1);
    let items = view["items"].as_array()?;
    if count > summary
        || (view["query"] == "" && count != summary)
        || page >= pages
        || view["pages"] != pages
        || count.checked_sub(page.checked_mul(8)?)?.min(8) != items.len() as u64
    {
        return None;
    }
    let mut last = 0;
    for (index, row) in items.iter().enumerate() {
        let slot = row["slot"].as_u64()?;
        let key = row["key"].as_str()?;
        if slot <= last
            || slot > data["count"].as_u64()?
            || row["missing"] != false
            || row["hidden"].as_bool()? != key.is_empty()
            || (!key.is_empty() && items[..index].iter().any(|other| other["key"] == key))
            || ["type", "scriptAssembly"].iter().any(|k| {
                let value = text(row, k);
                value.trim().is_empty() || value.chars().any(char::is_control)
            })
        {
            return None;
        }
        last = slot;
    }
    Some(())
}

impl Components {
    pub(in crate::app::editor::components) fn search_attached(&self, query: &str) -> Result<Value> {
        let filter = self.data["browse"]["filter"].as_str().unwrap_or("all");
        self.browse_attached(filter, query, 0)
    }

    fn toggle_attached_filter(&self, target: &str) -> Result<Value> {
        let view = &self.data["browse"];
        let next = if view["filter"] == target {
            "all"
        } else {
            target
        };
        self.browse_attached(next, text(view, "query"), 0)
    }

    fn back_from_hit(&self, args: &Value, state: &Value) -> Option<Back> {
        let view = &self.data["browse"];
        let slot = args["focusSlot"].as_u64()?;
        let items = view["items"].as_array()?;
        let index = items.iter().position(|item| item["slot"] == slot)?;
        let hit = reveal(&self.data, index)?;
        let panel = &state["inspector"];
        let row = &panel["components"][((slot - 1) % 8) as usize];
        let page = view["page"].as_u64()?;
        let count = view["count"].as_u64()?;
        if self.stamp != state["inspectorStamp"]
            || view["pages"] != count.div_ceil(8)
            || count.checked_sub(page.checked_mul(8)?)?.min(8) != items.len() as u64
            || panel["count"] != self.data["count"]
            || panel["focusSlot"] != slot
            || ["key", "page", "expectedSlots"]
                .iter()
                .any(|k| hit[*k] != args[*k])
            || panel["slotSummary"]["scripts"] != self.data["slotSummary"]["scripts"]
            || ["missing", "hidden", "type", "enabled", "scriptAssembly"]
                .iter()
                .any(|k| items[index][*k] != row[*k])
            || (hit["key"].is_null() && panel["signature"] != hit["expectedSlots"])
        {
            return None;
        }
        let request = self
            .browse_attached(view["filter"].as_str()?, view["query"].as_str()?, page)
            .ok()?;
        Some(Back {
            request,
            results: view.clone(),
            slot,
        })
    }

    pub(in crate::app::editor::components) fn matches_attached_read(
        &self,
        args: &Value,
        state: &Value,
    ) -> bool {
        if args["focusSlot"].is_u64() {
            return self.back_from_hit(args, state).is_some();
        }
        let panel = &state["inspector"];
        if args["browse"]["filter"] == "scripts" && script_page(panel).is_none() {
            return false;
        }
        // A nested or ordinary read of an existing script must still refer to
        // its original slot, even when another assembly exports the same class.
        if args["key"].is_string() {
            if let Some((i, old)) = self.data["components"].as_array().and_then(|rows| {
                rows.iter()
                    .enumerate()
                    .find(|(_, row)| row["key"] == args["key"])
            }) {
                let new = &panel["components"][i];
                if (!old["scriptAssembly"].is_null() || !new["scriptAssembly"].is_null())
                    && (panel["page"] != self.data["page"]
                        || ["key", "type", "scriptAssembly"]
                            .iter()
                            .any(|k| old[*k] != new[*k]))
                {
                    return false;
                }
            }
        }
        // Normal searches may replace the prior query. A Back read must
        // return exactly the same page, including passive and duplicate rows.
        if args["expectedSlots"].is_null() || args["browse"].is_null() {
            return true;
        }
        if state["inspectorStamp"] != self.stamp
            || panel["slotSummary"]["scripts"] != self.data["slotSummary"]["scripts"]
            || panel["count"] != self.data["count"]
            || panel["pages"] != self.data["pages"]
        {
            return false;
        }
        if let Some(back) = &self.attached_back {
            return args["browse"] == back.request["browse"]
                && args["page"] == back.request["page"]
                && args["expectedSlots"] == back.request["expectedSlots"]
                && panel["browse"] == back.results;
        }
        // Only an existing result list can request a different page with a
        // membership signature. An expired Back is never a new search.
        self.data["browse"].is_object()
            && self.data["signature"] == args["expectedSlots"]
            && self.data["page"] == args["page"]
    }

    pub(in crate::app::editor::components) fn after_attached_read(
        &self,
        args: &Value,
        state: &Value,
        previous: Option<Back>,
    ) -> Option<Back> {
        if args["op"] != "read" || self.stamp != state["inspectorStamp"] {
            return None;
        }
        if args["focusSlot"].is_u64() {
            return self.back_from_hit(args, state);
        }
        // Paging through the same component (including nested fields) is
        // safe. A new component, a mutation or leaving the card ends the path.
        previous.filter(|back| {
            let panel = &state["inspector"];
            let index = ((back.slot - 1) % 8) as usize;
            args["key"].is_string()
                && self.data["detail"]["key"] == args["key"]
                && panel["detail"]["key"] == args["key"]
                && panel["components"][index]["key"] == args["key"]
                && slot_number(panel, index) == Some(back.slot)
        })
    }

    pub(in crate::app::editor::components) fn browse_attached(
        &self,
        filter: &str,
        query: &str,
        page: u64,
    ) -> Result<Value> {
        ensure!(
            matches!(filter, "all" | "missing" | "disabled" | "scripts")
                && query.encode_utf16().count() <= 96
                && !query.contains(['\r', '\n', '\0']),
            "Search with one line of up to 96 characters."
        );
        ensure!(
            self.data["slotSummary"].is_object() && self.data["page"].is_u64(),
            "Refresh attached components in Unity."
        );
        ensure!(
            filter != "scripts" || script_count(&self.data).is_some(),
            "Update the Unity bridge to filter attached scripts."
        );
        let mut request = json!({"op":"read","page":self.data["page"],
            "browse":{"query":query,"filter":filter,"page":page}});
        if self.data["browse"].is_object() {
            ensure!(
                !text(&self.data, "signature").is_empty(),
                "Refresh changed components."
            );
            request["expectedSlots"] = self.data["signature"].clone();
        }
        Ok(request)
    }
}

fn reveal(data: &Value, index: usize) -> Option<Value> {
    if data["browse"]["filter"] == "scripts" {
        script_page(data)?;
    }
    let items = data["browse"]["items"].as_array()?;
    let entry = items.get(index)?;
    let slot = entry["slot"].as_u64()?;
    let passive = entry["missing"].as_bool()? || entry["hidden"].as_bool()?;
    let key = entry["key"].as_str()?;
    if slot == 0
        || slot > data["count"].as_u64()?
        || passive != key.is_empty()
        || text(data, "signature").is_empty()
        || items.iter().filter(|r| r["slot"] == slot).count() != 1
    {
        return None;
    }
    let mut read = json!({"op":"read","page":(slot - 1) / 8,"focusSlot":slot,
        "expectedSlots":data["signature"]});
    if !passive {
        read["key"] = json!(key);
    }
    Some(read)
}

impl Cards<'_> {
    pub(super) fn attached_tools(&self, cx: &mut Context<StudioApp>) -> Div {
        let c = &self.app.editor.components;
        let query = text(&c.data["browse"], "query");
        let title = if query.is_empty() {
            "Find here…"
        } else {
            query
        };
        let scripts = script_count(&c.data);
        let search = row().min_w_0().child(
            self.control(
                "attached-search",
                0,
                title.to_owned(),
                if scripts.is_some() {
                    "Find an attached component by name, type, script assembly or #slot"
                } else {
                    "Find an attached component by name, type or #slot"
                },
                json!({"op":"findAttached","filter":c.data["browse"]["filter"]}),
                cx,
            )
            .min_w_0()
            .flex_1()
            .justify_start()
            .bg(rgb(BG)),
        );
        let separate = scripts.is_some_and(|n| n > 0)
            && ["missing", "disabled"]
                .iter()
                .any(|k| c.data["slotSummary"][*k].as_u64().unwrap_or(0) > 0);
        let mut chips = row().min_w_0().flex_wrap();
        for (index, (filter, label, help)) in [
            ("missing", "Missing", "Show missing scripts on this object"),
            ("disabled", "Off", "Show disabled components on this object"),
            (
                "scripts",
                "Scripts",
                "Show attached MonoBehaviour scripts, including packages",
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let count = c.data["slotSummary"][filter].as_u64().unwrap_or(0);
            if count == 0 || (filter == "scripts" && scripts.is_none()) {
                continue;
            }
            let active = c.data["browse"]["filter"] == filter;
            chips = chips.child(
                self.control(
                    "attached-filter",
                    index,
                    format!("{label} {count}"),
                    if active {
                        "Clear this filter and keep the search text"
                    } else {
                        help
                    },
                    c.toggle_attached_filter(filter).unwrap_or_default(),
                    cx,
                )
                .flex_none()
                .when(filter == "missing", |d| d.text_color(rgb(WARN)))
                .when(active, |d| d.bg(rgb(SELECTED))),
            );
        }
        let bar = if separate {
            stack().child(search).child(chips)
        } else {
            search.child(chips)
        };
        let Some(back) = &c.attached_back else {
            return bar;
        };
        let view = &back.results;
        let page = view["page"].as_u64().unwrap_or_default() + 1;
        let pages = view["pages"].as_u64().unwrap_or_default();
        let title = match text(view, "filter") {
            "disabled" => "Disabled",
            "missing" => "Missing",
            "scripts" => "Scripts",
            _ => "Results",
        };
        let query = text(view, "query");
        let suffix = if query.is_empty() {
            String::new()
        } else {
            format!(" · {query}")
        };
        stack()
            .child(
                self.control(
                    "attached-back",
                    0,
                    format!("← {title}  ·  {page}/{pages}{suffix}"),
                    format!(
                        "Return to {title} page {page} of {pages} from slot #{}{suffix}",
                        back.slot
                    ),
                    back.request.clone(),
                    cx,
                )
                .justify_start()
                .w_full(),
            )
            .child(bar)
    }

    pub(super) fn attached_matches(&self, cx: &mut Context<StudioApp>) -> Div {
        let c = &self.app.editor.components;
        let data = &c.data;
        let view = &data["browse"];
        let filter = text(view, "filter");
        let query = text(view, "query");
        let heading = match filter {
            "missing" => "Missing scripts",
            "scripts" => "Attached scripts",
            "disabled" => "Disabled components",
            _ if query.is_empty() => "All attached components",
            _ => "Matching components",
        };
        let count = view["count"].as_u64().unwrap_or(0);
        let mut list = stack().child(label(format!("{heading}  ·  {count}")));
        if let Some(pager) = self.pages(
            view,
            ("attached-prev", "attached-next"),
            |page| c.browse_attached(filter, query, page).unwrap_or_default(),
            cx,
        ) {
            list = list.child(pager);
        }
        if count == 0 {
            return list.child(label(
                "No matches on this object. Try another name or #slot.",
            ));
        }
        let Some(items) = view["items"].as_array() else {
            return list.child(label("Refresh this object in Unity."));
        };
        for (index, entry) in items.iter().take(8).enumerate() {
            let Some(slot) = entry["slot"].as_u64() else {
                continue;
            };
            let name = compact_name(text(entry, "name"));
            let missing = entry["missing"] == true;
            let state = if missing {
                "Missing"
            } else if entry["hidden"] == true {
                "Hidden"
            } else if entry["enabled"] == false {
                "Off"
            } else {
                "›"
            };
            let tooltip = if missing {
                format!("Show missing script slot #{slot}. Restore the script in Unity.")
            } else {
                format!(
                    "Show slot #{slot}  ·  {}",
                    type_hint(&identity_label(entry))
                )
            };
            let assembly = text(entry, "scriptAssembly");
            let hit = row()
                .min_w_0()
                .child(
                    self.control(
                        "attached-show",
                        index,
                        format!("#{slot}  {name}"),
                        tooltip,
                        reveal(data, index).unwrap_or_default(),
                        cx,
                    )
                    .min_w_0()
                    .flex_1()
                    .justify_start(),
                )
                .child(
                    label(state)
                        .flex_none()
                        .when(missing, |d| d.text_color(rgb(WARN))),
                );
            list = if assembly.is_empty() {
                list.child(hit)
            } else {
                list.child(
                    stack().gap_0().child(hit).child(
                        label(compact_name(assembly))
                            .id(("attached-script", index))
                            .min_w_0()
                            .truncate()
                            .px_2()
                            .tooltip(tip(type_hint(&identity_label(entry)))),
                    ),
                )
            };
        }
        list
    }

    // Place the specific result header in view once, including a passive
    // missing-script row. Do not override later scrolling or a changed card.
    pub(super) fn reveal_attached(&self, head: Div, slot: u64, cx: &mut Context<StudioApp>) -> Div {
        let c = &self.app.editor.components;
        let reveal = c.reveal_slot.clone();
        let scroll = c.scroll.clone();
        let ticket = c.token.clone();
        let owner = cx.weak_entity();
        head.relative().child(
            canvas(
                move |bounds, w, _| {
                    if reveal.get() != Some(slot) {
                        return;
                    }
                    reveal.set(None);
                    let offset = scroll.offset();
                    let dy = scroll.bounds().top() - bounds.top();
                    w.on_next_frame(move |w, cx| {
                        let Some(app) = owner.upgrade() else { return };
                        let app = app.read(cx);
                        if w.is_window_active()
                            && scroll.offset() == offset
                            && app.active_inspector_window(cx) == Some(w.window_handle())
                            && app.editor.components.accepts(&ticket)
                        {
                            scroll.set_offset(point(offset.x, offset.y + dy));
                            w.refresh();
                        }
                    });
                },
                |_, _, _, _| {},
            )
            .absolute()
            .inset_0(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data() -> Value {
        json!({
            "signature":"snapshot","count":19,"page":0,"slotSummary":{"missing":1,"disabled":1},
            "browse":{"items":[
                {"slot":2, "missing":false,"hidden":false,"key":"first","enabled":true},
                {"slot":9, "missing":true,"hidden":false,"key":"","enabled":null},
                {"slot":16,"missing":false,"hidden":true,"key":"","enabled":null},
                {"slot":19,"missing":false,"hidden":false,"key":"last","enabled":false}
            ]}
        })
    }

    fn matches(playing: bool) -> Editor {
        let result = |slot| {
            json!({"slot":slot, "name":"Light", "type":"UnityEngine.Light",
            "missing":false,"hidden":false,"enabled":false,"key":format!("object.{slot}")})
        };
        let e = json!({"epoch":"session","selection":{"id":"object","scene":"Pier"},"playing":playing,
            "componentInspector":1,"revision":7,"inspectorStamp":"stamp",
            "inspector":{"page":0,"pages":3,"count":18,"signature":"membership",
                "components":(1..=8).map(result).collect::<Vec<_>>(),
                "slotSummary":{"missing":0,"disabled":10},
                "browse":{"query":"Light","filter":"disabled","page":1,"pages":2,"count":10,
                    "items":[result(17),result(18)]}}});
        let mut editor = Editor {
            state: e,
            connected: true,
            modern: true,
            ..Default::default()
        };
        editor.components.update(&editor.state, true);
        editor
    }

    fn open(editor: &Editor) -> (Value, Value) {
        let query = reveal(&editor.components.data, 1).unwrap();
        let mut response = editor.state.clone();
        let panel = &mut response["inspector"];
        panel["page"] = json!(2);
        panel["focusSlot"] = json!(18);
        panel["components"] = panel["browse"]["items"].clone();
        panel["browse"] = Value::Null;
        panel["signature"] = json!("field signature");
        panel["detail"] = json!({"key":"object.18","page":0,"properties":[]});
        (query, response)
    }

    fn respond(editor: &mut Editor, mut request: Value, state: Value) {
        request["id"] = editor.state["selection"]["id"].clone();
        request["action"] = json!("inspect");
        request["revision"] = editor.state["revision"].clone();
        editor.components.pending = true;
        editor.busy = true;
        editor.received(Reply::Result(
            Operation::Objects(request),
            Ok(state),
            Instant::now(),
        ));
        editor.components.update(&editor.state, editor.connected);
        assert!(!editor.busy && !editor.components.pending);
    }

    fn scripts(playing: bool) -> Editor {
        let mut editor = matches(playing);
        let panel = &mut editor.state["inspector"];
        panel["slotSummary"]["scripts"] = json!(10);
        panel["browse"]["filter"] = json!("scripts");
        panel["browse"]["query"] = json!("Twin.Signal");
        for (i, assembly) in ["First.Runtime", "Second.Runtime"].iter().enumerate() {
            let row = &mut panel["browse"]["items"][i];
            row["name"] = json!("Signal");
            row["type"] = json!("Twin.Signal");
            row["scriptAssembly"] = json!(assembly);
        }
        editor.components.data = panel.clone();
        editor
    }

    #[test]
    fn scripts_filter_is_opt_in_and_follows_the_exact_duplicate_across_back() {
        let legacy = matches(false);
        assert!(legacy.components.toggle_attached_filter("scripts").is_err());
        assert_eq!(
            identity_label(&legacy.components.data["components"][0]),
            "UnityEngine.Light"
        );
        for playing in [false, true] {
            let mut e = scripts(playing);
            let initial = e.state.clone();
            let query = e.components.search_attached("Second.Runtime").unwrap();
            assert_eq!(
                query["browse"],
                json!({"filter":"scripts","query":"Second.Runtime","page":0})
            );
            assert_eq!(
                e.components.toggle_attached_filter("scripts").unwrap()["browse"]["filter"],
                "all"
            );
            let (request, response) = open(&e);
            assert_eq!(
                request,
                json!({"op":"read","page":2,"focusSlot":18,"expectedSlots":"membership","key":"object.18"})
            );
            respond(&mut e, request, response);
            assert_eq!(
                identity_label(&e.components.data["components"][1]),
                "Twin.Signal, Second.Runtime"
            );
            let back = e.components.attached_back.as_ref().unwrap().request.clone();
            assert_eq!(
                back["browse"],
                json!({"filter":"scripts","page":1,"query":"Twin.Signal"})
            );
            respond(&mut e, back, initial.clone());
            assert_eq!(e.components.data, initial["inspector"]);
        }
    }

    #[test]
    fn script_identity_cannot_change_on_reveal_or_followup_or_back() {
        for step in ["reveal", "card", "back", "revision", "selection", "absent"] {
            let mut e = scripts(false);
            let original = e.state.clone();
            let (mut request, mut response) = open(&e);
            if step == "card" || step == "back" {
                respond(&mut e, request.clone(), response.clone());
                assert!(e.components.attached_back.is_some());
            }
            match step {
                "card" => {
                    request = json!({"op":"read","key":"object.18","page":2,"propertyPage":1});
                    response["inspector"]["focusSlot"] = Value::Null;
                    response["inspector"]["detail"]["page"] = json!(1);
                    response["inspector"]["components"][1]["scriptAssembly"] =
                        json!("First.Runtime");
                }
                "back" => {
                    request = e.components.attached_back.as_ref().unwrap().request.clone();
                    response = original;
                    response["inspector"]["browse"]["items"][1]["scriptAssembly"] =
                        json!("First.Runtime");
                }
                "revision" => response["revision"] = json!(8),
                "selection" => response["selection"]["id"] = json!("another"),
                "absent" => response["inspector"]["components"][1]["scriptAssembly"] = Value::Null,
                _ => {
                    response["inspector"]["components"][1]["scriptAssembly"] =
                        json!("First.Runtime")
                }
            }
            respond(&mut e, request, response);
            assert!(
                e.components.attached_back.is_none() && e.components.data.is_null(),
                "{step}"
            );
            assert_eq!(e.components.notice, reply::CHANGED);
        }
    }

    #[test]
    fn scripts_reject_missing_or_ambiguous_rows_but_keep_hidden_scripts_passive() {
        let e = scripts(false);
        for (field, value) in [
            ("scriptAssembly", json!("")),
            ("type", Value::Null),
            ("key", json!("object.17")),
            ("slot", json!(16)),
            ("missing", json!(true)),
        ] {
            let mut data = e.components.data.clone();
            data["browse"]["items"][1][field] = value;
            assert!(reveal(&data, 1).is_none(), "{field}");
            assert!(!e.components.matches_attached_read(
                &json!({"op":"read","page":0,"browse":{"filter":"scripts"}}),
                &json!({"inspector":data})
            ));
        }
        let mut hidden = e.components.data.clone();
        hidden["browse"]["items"][1]["hidden"] = json!(true);
        hidden["browse"]["items"][1]["key"] = json!("");
        assert!(reveal(&hidden, 1).unwrap().get("key").is_none());
        hidden["slotSummary"]["scripts"] = json!(19);
        assert!(reveal(&hidden, 1).is_none());
    }

    #[test]
    fn search_and_filters_compose_and_start_at_the_first_result_page() {
        let editor = matches(false);
        let c = &editor.components;
        let typed = c.search_attached("#18").unwrap();
        assert_eq!(
            typed["browse"],
            json!({"query":"#18","filter":"disabled","page":0})
        );
        assert_eq!(typed["expectedSlots"], "membership");
        let missing = c.toggle_attached_filter("missing").unwrap();
        assert_eq!(
            missing["browse"],
            json!({"query":"Light","filter":"missing","page":0})
        );
        let clear = c.toggle_attached_filter("disabled").unwrap();
        assert_eq!(
            clear["browse"],
            json!({"query":"Light","filter":"all","page":0})
        );
        assert_eq!(
            c.search_attached("").unwrap()["browse"]["filter"],
            "disabled"
        );
        assert!(c.toggle_attached_filter("remove").is_err());
    }

    #[test]
    fn duplicate_on_second_result_page_returns_after_paging_the_same_component() {
        for playing in [false, true] {
            let mut e = matches(playing);
            let initial = e.state.clone();
            let (hit, response) = open(&e);
            let original = e.components.token.clone();
            respond(&mut e, hit, response);
            assert!(!e.components.accepts(&original));
            let mut detail = e.state.clone();
            detail["inspector"]["focusSlot"] = Value::Null;
            detail["inspector"]["detail"]["page"] = json!(3);
            respond(
                &mut e,
                json!({"op":"read","page":2,"key":"object.18","propertyPage":3}),
                detail,
            );
            let saved = e.components.attached_back.as_ref().unwrap();
            assert_eq!(saved.slot, 18);
            let back = saved.request.clone();
            assert_eq!(
                back,
                json!({"op":"read","page":0,"expectedSlots":"membership",
                "browse":{"query":"Light","filter":"disabled","page":1}})
            );
            let old = e.components.token.clone();
            respond(&mut e, back, initial.clone());
            assert_eq!(e.components.data, initial["inspector"]);
            assert!(!e.components.accepts(&old));
            assert!(e.components.attached_back.is_none());
        }
    }

    #[test]
    fn back_after_a_passive_hit_never_sends_a_component_edit_key() {
        for missing in [true, false] {
            let mut e = matches(false);
            let item = &mut e.state["inspector"]["browse"]["items"][1];
            item["key"] = json!("");
            item["missing"] = json!(missing);
            item["hidden"] = json!(!missing);
            if missing {
                item["enabled"] = Value::Null;
                item["type"] = json!("");
                item["name"] = json!("Missing script");
            }
            let panel = &mut e.state["inspector"];
            panel["browse"]["filter"] = json!("all");
            panel["browse"]["query"] = json!("");
            panel["browse"]["page"] = json!(2);
            panel["browse"]["pages"] = json!(3);
            panel["browse"]["count"] = json!(18);
            panel["slotSummary"]["missing"] = json!(u8::from(missing));
            e.components.data = e.state["inspector"].clone();
            let (hit, mut response) = open(&e);
            assert!(hit["key"].is_null());
            response["inspector"]["components"][1]["key"] =
                json!(if missing { "missing.17" } else { "hidden" });
            response["inspector"]["signature"] = json!("membership");
            response["inspector"]["detail"] = Value::Null;
            respond(&mut e, hit, response);
            let back = &e.components.attached_back.as_ref().unwrap().request;
            assert!(back["key"].is_null() && back["op"] == "read");
        }
    }

    #[test]
    fn a_changed_membership_or_reordered_return_page_never_rehydrates_old_cards() {
        for race in [
            "reorder",
            "stamp",
            "signature",
            "slot",
            "field",
            "epoch",
            "count",
            "expired",
        ] {
            let mut e = matches(false);
            let mut original = e.state.clone();
            let (hit, response) = open(&e);
            respond(&mut e, hit, response);
            let back = e.components.attached_back.as_ref().unwrap().request.clone();
            let page = &mut original["inspector"];
            match race {
                "reorder" => page["browse"]["items"].as_array_mut().unwrap().reverse(),
                "stamp" => original["inspectorStamp"] = json!("new"),
                "signature" => page["signature"] = json!("changed"),
                "slot" => page["browse"]["items"][1]["slot"] = json!(15),
                "field" => page["browse"]["items"][1]["key"] = json!("same-name"),
                "epoch" => original["epoch"] = json!("another"),
                "count" => page["count"] = json!(19),
                "expired" => e.components.attached_back = None,
                _ => unreachable!(),
            }
            respond(&mut e, back, original);
            assert!(
                e.components.attached_back.is_none() && e.components.data.is_null(),
                "{race}"
            );
            assert_eq!(e.components.notice, reply::CHANGED);
        }
    }

    #[test]
    fn paging_from_results_still_accepts_a_different_page_on_the_same_object() {
        let mut e = matches(false);
        let request = e
            .components
            .browse_attached("disabled", "Light", 0)
            .unwrap();
        let mut response = e.state.clone();
        let panel = &mut response["inspector"];
        panel["browse"]["items"] = panel["components"].clone();
        panel["browse"]["page"] = json!(0);
        respond(&mut e, request, response.clone());
        assert_eq!(e.components.data, response["inspector"]);
        assert!(e.components.attached_back.is_none());
    }

    #[test]
    fn a_mutation_revision_change_or_new_slot_drops_the_return_address() {
        for race in ["mutation", "revision", "new slot", "disconnect"] {
            let mut e = matches(false);
            let (hit, response) = open(&e);
            respond(&mut e, hit, response);
            assert!(e.components.attached_back.is_some());
            let mut state = e.state.clone();
            match race {
                "mutation" => {
                    state["componentEdited"] = json!(true);
                    state["revision"] = json!(8);
                    respond(&mut e, json!({"op":"toggle","key":"object.18"}), state);
                }
                "new slot" => {
                    state["inspector"]["focusSlot"] = Value::Null;
                    state["inspector"]["detail"]["key"] = json!("object.17");
                    respond(
                        &mut e,
                        json!({"op":"read","page":2,"key":"object.17"}),
                        state,
                    );
                }
                "revision" => {
                    state["revision"] = json!(8);
                    e.components.update(&state, true);
                }
                "disconnect" => e.components.update(&state, false),
                _ => unreachable!(),
            }
            assert!(e.components.attached_back.is_none(), "{race}");
        }
    }

    #[test]
    fn attached_results_are_reads_of_the_original_slots_only() {
        let data = data();
        for (index, slot, key) in [
            (0, 2, Some("first")),
            (1, 9, None),
            (2, 16, None),
            (3, 19, Some("last")),
        ] {
            let q = reveal(&data, index).unwrap();
            assert_eq!(q["op"], "read");
            assert_eq!(q["page"], (slot - 1) / 8);
            assert_eq!(q["focusSlot"], slot);
            assert_eq!(q["expectedSlots"], "snapshot");
            assert_eq!(q["key"].as_str(), key);
            assert!(q.get("value").is_none());
        }
        assert!(reveal(&data, 4).is_none());
    }

    #[test]
    fn attached_results_reject_ambiguous_ordinals_and_passive_edit_keys() {
        for (index, field, value) in [
            (0, "slot", json!(0)),
            (0, "slot", json!(9)),
            (3, "slot", json!(20)),
            (1, "key", json!("missing.8")),
            (2, "key", json!("secret")),
            (3, "key", json!("")),
        ] {
            let mut invalid = data();
            invalid["browse"]["items"][index][field] = value;
            assert!(reveal(&invalid, index).is_none());
        }
        let mut invalid = data();
        invalid["signature"] = Value::Null;
        assert!(reveal(&invalid, 0).is_none());
    }

    #[test]
    fn attached_search_requires_support_and_never_reuses_a_property_fingerprint() {
        let mut c = Components::default();
        assert!(c.browse_attached("all", "", 0).is_err());
        c.data = data();
        let request = c.browse_attached("disabled", "", 1).unwrap();
        assert_eq!(request["op"], "read");
        assert_eq!(request["expectedSlots"], "snapshot");
        assert_eq!(request["browse"]["page"], 1);
        assert!(c.browse_attached("remove", "", 0).is_err());
        assert!(c.browse_attached("all", "two\nlines", 0).is_err());
        assert!(c.browse_attached("all", &"🍎".repeat(49), 0).is_err());
        c.data["browse"] = Value::Null;
        c.data["detail"] = json!({"key":"other"});
        let search = c.browse_attached("all", "#19", 0).unwrap();
        assert_eq!(search["browse"]["query"], "#19");
        assert!(search.get("expectedSlots").is_none());
        assert!(search.get("key").is_none());
    }
}
