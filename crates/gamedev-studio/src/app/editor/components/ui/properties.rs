//! Controls reflect the value kind and editability supplied by Unity. Never
//! synthesize a valid-looking zero, checkbox or enum member for an unknown value.
use super::*;

fn number(v: &Value) -> bool {
    v.as_f64().is_some_and(|n| (n as f32).is_finite())
}

fn vector(v: &Value, n: usize) -> bool {
    v.as_array()
        .is_some_and(|a| a.len() == n && a.iter().all(number))
}

fn can_edit(key: &str, p: &Value) -> bool {
    if p["unityDrawer"] == true || key.is_empty() || text(p, "path").is_empty() {
        return false;
    }
    if p.get("flagEdit").is_some() {
        return flags::current(p).is_some();
    }
    if p["kind"] == "summary" {
        return summary_edit(p).is_some();
    }
    if p["editable"] != true {
        return false;
    }
    let value = &p["value"];
    match text(p, "kind") {
        "bool" => value.is_boolean(),
        "int" => value.as_i64().is_some_and(|n| i32::try_from(n).is_ok()),
        "float" => number(value),
        "string" => value
            .as_str()
            .is_some_and(|s| s.encode_utf16().count() <= 256),
        "hash128" => value.as_str().is_some_and(field::valid_hash),
        "vector2" => vector(value, 2),
        "vector3" => vector(value, 3),
        "color" => swatch(p).is_some(),
        "vector4" => vector(value, 4),
        "enum" => choices::writable(p),
        _ => false,
    }
}

// Only explicit neighboring choices can dispatch a write. Do not wrap an
// endpoint or replace an obsolete enum value by the first available option.
fn request(key: &str, p: &Value, forward: bool) -> Option<Value> {
    if !can_edit(key, p) {
        return None;
    }
    let path = text(p, "path");
    if let Some(kind) = summary_edit(p) {
        if kind == render_mask::KIND {
            return render_mask::draft(key, p);
        }
        if kind == flags::KIND {
            return flags::draft(key, p);
        }
        if kind == layers::KIND {
            return layers::draft(key, p);
        }
        let value = if p["coordinateEdit"].is_string() {
            &p["displayValues"]
        } else {
            &p["value"]
        };
        return Some(json!({"op":"edit","key":key,"path":path,"kind":kind,
            "label":p["label"],"value":value}));
    }
    let kind = text(p, "kind");
    let value = match kind {
        "bool" => json!(!p["value"].as_bool()?),
        "enum" => {
            let (index, options) = choices::listed(p)?;
            let next = if forward {
                index.checked_add(1)?
            } else {
                index.checked_sub(1)?
            };
            options.get(next)?;
            json!(next)
        }
        _ => {
            return Some(json!({"op":"edit","key":key,"path":path,"kind":kind,
            "label":p["label"],"value":p["value"]}));
        }
    };
    Some(json!({"op":"set","key":key,"path":path,"value":value}))
}

fn formatted(p: &Value) -> String {
    let v = &p["value"];
    match text(p, "kind") {
        "enum" => {
            if let Some((index, options)) = choices::listed(p) {
                return options[index].as_str().unwrap_or_default().to_owned();
            }
        }
        "bool" if v.is_boolean() => return if v == true { "On" } else { "Off" }.into(),
        _ => {}
    }
    match v {
        Value::Array(a) => a
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("  "),
        Value::String(s) => s.clone(),
        Value::Null => "Unavailable".to_owned(),
        _ => v.to_string(),
    }
}

// A badge from an older bridge is informational. The source value and
// comparison proof must both come from this exact visible component page.
pub(super) fn revert_request(data: &Value, path: &str) -> Option<Value> {
    let detail = &data["detail"];
    let key = text(detail, "key");
    if path.is_empty() || !detail["nested"].is_null() || text(data, "signature").is_empty() {
        return None;
    }
    let mut rows = data["components"]
        .as_array()?
        .iter()
        .enumerate()
        .filter(|(_, c)| c["key"] == key);
    let (index, item) = rows.next()?;
    let slot = slot_number(data, index)?;
    if rows.next().is_some()
        || !has_detail(item, detail)
        || item["prefabOrigin"] != "source"
        || item["override"] != true
        || text(item, "name").is_empty()
        || text(item, "type").is_empty()
    {
        return None;
    }
    let mut fields = detail["properties"]
        .as_array()?
        .iter()
        .filter(|p| p["path"] == path);
    let p = fields.next()?;
    let preview = &p["revert"];
    let proof = text(preview, "proof");
    let source = text(preview, "source");
    if fields.next().is_some()
        || !can_edit(key, p)
        || p["depth"] != 0
        || p["prefabOrigin"] != "override"
        || p["override"] != true
        || p["defaultOverride"] == true
        || proof.len() != 64
        || !proof
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        || !source.ends_with(".prefab")
        || source.contains(['/', '\\'])
        || source.chars().any(char::is_control)
    {
        return None;
    }
    let special = summary_edit(p);
    let (before, after) = if special == Some(layers::KIND) {
        layers::prefab_values(p)?
    } else {
        if preview.get("layerReview").is_some()
            || matches!(special, Some(flags::KIND | render_mask::KIND))
        {
            return None;
        }
        let mut saved = p.clone();
        saved[if p["coordinateEdit"].is_string() {
            "displayValues"
        } else {
            "value"
        }] = preview["value"].clone();
        if !can_edit(key, &saved) {
            return None;
        }
        // Quote strings so empty, multiline and padded text stays distinguishable.
        let display = |field: &Value| {
            if let Some(preview) = coordinates::read(field) {
                preview.copy_text().replace('\n', "  ·  ")
            } else if field["kind"] == "string" {
                field["value"].to_string()
            } else {
                formatted(field)
            }
        };
        (display(p), display(&saved))
    };
    let mut review = json!({"op":"revert","key":key,"path":path,"label":item["name"],"field":p["label"],
        "slot":slot,"type":item["type"],"kind":special.unwrap_or_else(|| text(p,"kind")),"source":source,"proof":proof,
        "before":before,"after":after,"signature":data["signature"],
        "page":data["page"].as_u64()?,"propertyPage":detail["page"].as_u64()?});
    if special == Some(layers::KIND) {
        review["layerReview"] = preview["layerReview"].clone();
    }
    Some(review)
}

fn swatch(p: &Value) -> Option<color::Swatch> {
    if p["kind"] != "color" {
        return None;
    }
    color::display(&p["value"])
}

impl Cards<'_> {
    pub(super) fn properties(
        &self,
        detail: &Value,
        page: u64,
        slot: Option<u64>,
        cx: &mut Context<StudioApp>,
    ) -> Div {
        let key = text(detail, "key");
        let mut rows = stack().p_1();
        let components = &self.app.editor.components;
        let nested = !detail["nested"].is_null();
        if nested {
            let count = detail["elementCount"].as_u64().unwrap_or_default();
            let pages = detail["pages"].as_u64().unwrap_or_default();
            let current = detail["page"].as_u64().unwrap_or_default();
            let first = current.saturating_mul(12);
            let last = first.saturating_add(11).min(count.saturating_sub(1));
            let mut nav = row()
                .child(
                    self.control(
                        "property-back",
                        0,
                        "‹ Back",
                        "Return to the parent page",
                        components.browse_parent().unwrap_or_default(),
                        cx,
                    )
                    .flex_none(),
                )
                .child(line(format!("[{first}–{last}]  ·  {count}")).text_color(rgb(MUTED)));
            if pages > 1 {
                nav = nav.child(self.control("property-jump", 0, "Go to…",
                    "Go to the page containing an item by index",
                    json!({"op":"jumpToChild","label":format!("Go to index 0–{}",count.saturating_sub(1)),"value":first}), cx).flex_none());
            }
            rows = rows
                .child(nav)
                .child(type_line(
                    "property-parent-path",
                    text(detail, "parentPath"),
                ))
                .child(label(if element::request(&components.data, 0).is_some() {
                    "Edit values here · Resize in Unity"
                } else {
                    "Read only  ·  Edit nested values in Unity"
                }));
        }
        let found = &detail["fieldFind"];
        let filtering = found.is_object();
        let find = |caption: String, cx: &mut Context<StudioApp>| {
            self.control(
                "field-find-open",
                0,
                caption,
                "Find a visible field by label or serialized path",
                json!({"op":"findField"}),
                cx,
            )
        };
        if filtering {
            let query = text(&found["request"], "query");
            let count = found["count"].as_u64().unwrap_or(0);
            let position = found["request"]["hit"].as_u64().unwrap_or(0);
            let page = detail["page"].as_u64().unwrap_or(0) + 1;
            rows = rows.child(
                row()
                    .child(
                        find(query.to_string(), cx)
                            .min_w_0()
                            .flex_1()
                            .justify_start()
                            .bg(rgb(BG)),
                    )
                    .child(
                        self.control(
                            "property-find-clear",
                            0,
                            format!("Page {page}  ×"),
                            "Clear this search and show the whole page",
                            components.field_query("", 0).unwrap_or_default(),
                            cx,
                        )
                        .flex_none(),
                    ),
            );
            if count > 0 {
                let previous = position
                    .checked_sub(1)
                    .and_then(|i| components.field_query(query, i).ok());
                let next = (position + 1 < count)
                    .then(|| components.field_query(query, position + 1).ok())
                    .flatten();
                rows = rows.child(
                    row()
                        .child(
                            self.control(
                                "property-find-prev",
                                0,
                                "‹",
                                "Previous field match",
                                previous.unwrap_or_default(),
                                cx,
                            )
                            .w(px(28.)),
                        )
                        .child(
                            div()
                                .flex_1()
                                .text_center()
                                .text_color(rgb(ACCENT))
                                .child(format!("Match {} of {count}", position + 1)),
                        )
                        .child(
                            self.control(
                                "property-find-next",
                                0,
                                "›",
                                "Next field match",
                                next.unwrap_or_default(),
                                cx,
                            )
                            .w(px(28.)),
                        ),
                );
            } else {
                rows = rows.child(label("No matching visible fields."));
            }
        } else if let Some(pager) = self.pages(
            detail,
            ("property-prev", "property-next"),
            |property_page| {
                if nested {
                    components.property_read(property_page).unwrap_or_default()
                } else {
                    json!({"op":"read","key":key,"page":page,"propertyPage":property_page})
                }
            },
            cx,
        ) {
            let pages = detail["pages"].as_u64().unwrap_or_default();
            if nested && pages > 2 {
                let edge = |first: bool, cx: &mut Context<StudioApp>| {
                    let (tag, symbol, hint, target) = if first {
                        ("property-first", "«", "First page", 0)
                    } else {
                        ("property-last", "»", "Last page", pages - 1)
                    };
                    let action = (detail["page"] != target)
                        .then(|| components.property_read(target))
                        .flatten()
                        .unwrap_or_default();
                    self.control(tag, 0, symbol, hint, action, cx)
                        .w(px(25.))
                        .flex_none()
                };
                rows = rows.child(
                    row()
                        .child(edge(true, cx))
                        .child(pager.flex_1())
                        .child(edge(false, cx)),
                );
            } else if components.can_find_field() {
                rows = rows.child(
                    row()
                        .child(pager.flex_1())
                        .child(find("Find field…".to_string(), cx).flex_none()),
                );
            } else {
                rows = rows.child(pager);
            }
        }
        if detail["truncated"] == true || !text(detail, "reason").is_empty() {
            let why = match text(detail, "reason") {
                "" => "Some properties were omitted. Inspect the rest in Unity.",
                reason => reason,
            };
            rows = rows.child(label(why.to_owned()).text_color(rgb(WARN)));
        }
        let props = detail["properties"]
            .as_array()
            .map(Vec::as_slice)
            .unwrap_or_default();
        if props.is_empty() {
            return rows.child(label("No visible properties."));
        }
        for (index, p) in props.iter().enumerate() {
            if filtering && found["index"] != index as u64 {
                continue;
            }
            if filtering {
                rows = rows.child(type_line("property-find-path", text(p, "path")));
            }
            let title = text(p, "label");
            let path = text(p, "path");
            let name = if title.is_empty() { path } else { title };
            let kind = summary_edit(p).unwrap_or_else(|| text(p, "kind"));
            let incomplete = kind == layers::KIND && !layers::matching_pair(&components.data,p);
            let reason =
                if incomplete {
                    "Refresh to compare both masks on this physics component."
                } else if kind == "enum" && p["editable"] == true && p["enumChoice"].as_u64() != Some(1) {
                    "Update AgentBridge to edit choices."
                } else {
                    text(p, "reason")
                };
            let preview = coordinates::read(p);
            let ramp = gradient::read(p);
            let curve = curve::read(p);
            let mask = rendering::read(p);
            let value = if let Some(mask) = &mask {
                mask.copy_text()
            } else if let Some(curve) = &curve {
                curve.copy_text()
            } else if let Some(ramp) = &ramp {
                ramp.copy_text()
            } else {
                preview
                    .as_ref()
                    .map_or_else(|| formatted(p), coordinates::Preview::copy_text)
            };
            let caption = if value.is_empty() {
                "(empty)".into()
            } else {
                value.clone()
            };
            let missing = kind == "reference" && p["referenceStatus"] == "missing";
            let item = nested.then(|| element::request(&components.data, index)).flatten();
            let editable = item.is_some() || (!nested && !incomplete && can_edit(key, p));
            let browse = components.browse_child(index);
            let badge = prefab::property(p);
            let overridden = badge.as_ref().is_some_and(|b| b.color == ACCENT);
            let status = if editable {
                kind
            } else if reason.is_empty() {
                "Read only"
            } else {
                reason
            };
            let mut hint = format!("{name}  ·  {path}  ·  {status}");
            if let Some(badge) = &badge {
                hint.push_str(&format!("  ·  {}", badge.help));
            }
            let wide = kind == flags::KIND
                || preview.is_some()
                || curve.is_some()
                || mask.is_some()
                || browse.is_some()
                || matches!(kind, "vector3" | "vector4" | "color" | "reference")
                || value.chars().count() > 18
                || value.contains('\n');
            let depth = p["depth"].as_u64().unwrap_or(0).min(3);
            let name_tag = row()
                .id(("property-name", index))
                .pl(px(depth as f32 * 5.))
                .min_w_0()
                .when(!wide, |d| d.w(gpui::relative(0.41)).flex_none())
                .when(overridden, |d| d.border_l_2().border_color(rgb(ACCENT)))
                .text_color(rgb(if overridden { ACCENT } else { MUTED }))
                .tooltip(tip(hint.clone()))
                .child(line(name.to_owned()));
            let mut field = row().min_w_0().when(!wide, |d| d.flex_1());
            if let Some(sample) = swatch(p) {
                field = field.child(
                    color::chip(sample, 16.)
                        .id(("property-color", index))
                        .tooltip(tip(sample.help())),
                );
            }
            if !editable || preview.is_some() || mask.is_some() {
                let read = div()
                    .id(("property-text", index))
                    .flex_1()
                    .min_w_0()
                    .max_h(px(75.))
                    .overflow_scroll()
                    .py_1()
                    .text_color(rgb(if missing { WARN } else { MUTED }))
                    .child(match (&curve, &ramp, &preview, &mask) {
                        (_, _, _, Some(mask)) => mask.paint(index, &self.app.editor),
                        (Some(curve), _, _, _) => curve.paint(index, &self.app.editor),
                        (_, Some(gradient), _, _) => gradient.paint(index, &self.app.editor),
                        (_, _, Some(display), _) => display.paint(),
                        _ => div().whitespace_nowrap().child(caption),
                    });
                field = field.child(read);
                if editable {
                    if let Some(mut action) = request(key, p, true) {
                        if let Some(slot) = slot {
                            action["label"] = json!(format!("#{slot}  ·  {}", compact_name(name)));
                        }
                        field = field.child(
                            self.control(
                                "property-edit",
                                index,
                                "Edit…",
                                format!("Edit {name}  ·  {kind}"),
                                action,
                                cx,
                            )
                            .flex_none(),
                        );
                    }
                }
                if let Some(action) = browse {
                    field = field.child(
                        self.control(
                            "property-browse",
                            index,
                            "Browse",
                            format!("Browse {name} without changing the component"),
                            action,
                            cx,
                        )
                        .flex_none(),
                    );
                }
                if !nested && kind == "reference" && p["referenceStatus"] == "scene" {
                    let (action, help) = match self.app.editor.component_reference(index) {
                        Ok(q) => (
                            q,
                            format!("Select {value} in Unity and reveal it in the Hierarchy"),
                        ),
                        Err(why) => (Value::Null, why.to_string()),
                    };
                    field = field.child(
                        self.control("property-find", index, "Find", help, action, cx)
                            .flex_none(),
                    );
                }
                if !missing
                    && p["browseChildren"] != true
                    && !p["value"].is_null()
                    && !value.is_empty()
                    && self.app.editor.lab.is_none()
                {
                    let token = self.app.editor.components.token.clone();
                    field = field.child(
                        row()
                            .id(("property-copy", index))
                            .flex_none()
                            .h(px(22.))
                            .px_1()
                            .rounded_sm()
                            .cursor_pointer()
                            .text_color(rgb(ACCENT))
                            .hover(|d| d.bg(rgb(SELECTED)))
                            .tooltip(tip(format!("Copy {name}")))
                            .child("Copy")
                            .on_click(cx.listener(move |s, _, _, cx| {
                                if s.editor.lab.is_none()
                                    && token
                                        .as_ref()
                                        .zip(s.editor.components.token.as_ref())
                                        .is_some_and(|(a, b)| Arc::ptr_eq(a, b))
                                {
                                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(
                                        value.clone(),
                                    ));
                                    s.editor.message = "Copied property value".into();
                                    cx.notify();
                                }
                            })),
                    );
                }
            } else if kind == "enum" {
                let step = |next: bool, cx: &mut Context<StudioApp>| {
                    let action = request(key, p, next).unwrap_or_default();
                    let title = action["value"]
                        .as_u64()
                        .and_then(|i| p["options"][i as usize].as_str())
                        .map(|next| format!("Set {name} to {next}"))
                        .unwrap_or_else(|| "End of list".into());
                    let (tag, arrow) = if next {
                        ("property-enum-next", "›")
                    } else {
                        ("property-enum-prev", "‹")
                    };
                    self.control(tag, index, arrow, title, action, cx)
                        .flex_none()
                        .w(px(21.))
                };
                let mut choice = choices::draft(key, p).unwrap_or_default();
                if let Some(slot) = slot.filter(|_| choice["op"] == "edit") {
                    choice["label"] = json!(format!("#{slot}  ·  {}", compact_name(name)));
                }
                field = field
                    .child(step(false, cx))
                    .child(
                        self.control(
                            "property-enum",
                            index,
                            format!("{caption}  ▾"),
                            format!("Choose {name}  ·  {caption}"),
                            choice,
                            cx,
                        )
                        .flex_1()
                        .min_w_0(),
                    )
                    .child(step(true, cx));
            } else {
                let toggle = kind == "bool";
                let tag = if toggle {
                    "property-toggle"
                } else {
                    "property-edit"
                };
                let help = if toggle {
                    format!("Toggle {name}")
                } else {
                    format!("Edit {name}  ·  {caption}")
                };
                let mut action = item.or_else(|| request(key, p, true)).unwrap_or_default();
                if let Some(slot) = slot.filter(|_| !nested && action["op"] == "edit") {
                    // Retain the visible slot when a modal covers the component list.
                    action["label"] = json!(format!("#{slot}  ·  {}", compact_name(name)));
                }
                field = field.child(
                    self.control(tag, index, caption, help, action, cx)
                        .flex_1()
                        .bg(rgb(if toggle && p["value"] == true {
                            0x2858c9
                        } else {
                            BG
                        }))
                        .when(!toggle, |d| d.justify_start()),
                );
            }
            let layout = if wide { stack().gap_0() } else { row() };
            let mut entry = stack()
                .gap_0()
                .when(filtering, |d| {
                    d.border_l_2().border_color(rgb(ACCENT)).pl_1()
                })
                .child(layout.child(name_tag).child(field));
            if badge.is_some() || !editable {
                let mut note = row()
                    .id(("property-info", index))
                    .min_w_0()
                    .pl(px(depth as f32 * 5.))
                    .tooltip(tip(hint))
                    .text_xs()
                    .text_color(rgb(MUTED));
                if let Some(badge) = badge {
                    note = note.child(self.probe_prefab_label(
                        path,
                        badge.title,
                        label(badge.title).flex_none().text_color(rgb(badge.color)),
                    ));
                }
                if !editable {
                    note =
                        note.child(self.probe_prefab_label(path, status, line(status.to_owned())));
                }
                if missing {
                    note = note.child(self.handoff_controls("reference", index, cx));
                } else if p["unityDrawer"] == true {
                    note = note.child(self.handoff_controls("drawer", index, cx));
                } else if !editable && handoff::preview_field(p) {
                    note = note.child(self.handoff_controls("field", index, cx));
                } else if !nested && p["override"] == true && p["defaultOverride"] != true {
                    if let Some(action) = revert_request(&components.data, path) {
                        note = note.justify_between().child(
                            self.control(
                                "property-revert",
                                index,
                                "Revert…",
                                format!("Compare {name} with {}", text(&action, "source")),
                                action,
                                cx,
                            )
                            .flex_none()
                            .text_color(rgb(ACCENT)),
                        );
                    } else {
                        note = note.justify_between().child(
                            self.control("property-override-unity", index, "Unity ↗",
                                "No verified prefab comparison for this field. Open Unity to review or revert it.",
                                json!({"op":"unity"}), cx).flex_none());
                    }
                }
                entry = entry.child(note);
            }
            rows = rows.child(entry);
        }
        rows
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_drawer_owns_ordinary_and_typed_values_even_with_conflicting_edit_flags() {
        for mut field in [
            json!({"path":"binding","kind":"string","value":"<Mouse>/leftButton","editable":true}),
            json!({"path":"id","kind":"summary","value":"7","numberEdit":"UInt64","editable":false,"depth":0}),
        ] {
            assert!(request("component", &field, true).is_some());
            let mut panel = Components::default();
            panel.data =
                json!({"signature":"verified","detail":{"key":"component","properties":[field]}});
            let edit = json!({"op":"set","key":"component","path":field["path"],
                "kind":field["numberEdit"],"value":"123"});
            assert!(panel.prepare(edit.clone()).is_ok());
            field["unityDrawer"] = json!(true);
            panel.data["detail"]["properties"][0] = field.clone();
            assert!(request("component", &field, true).is_none());
            assert!(panel.prepare(edit).is_err());
        }
    }

    #[test]
    fn component_cards_require_the_selected_slots_serialized_details() {
        let detail = json!({"key":"component.4","properties":[]});
        let mut item = json!({"key":"component.4","name":"Light","hidden":false,"missing":false});
        assert!(has_detail(&item, &detail));
        assert!(!has_detail(&item, &Value::Null));
        assert!(!has_detail(&item, &json!({"key":"component.4"})));
        item["key"] = json!("component.7");
        assert!(!has_detail(&item, &detail));
        item["key"] = json!("component.4");
        for blocked in ["missing", "hidden"] {
            item[blocked] = json!(true);
            assert!(!can_expand(&item) && !has_detail(&item, &detail));
            item[blocked] = json!(false);
        }
    }

    #[test]
    fn script_number_controls_require_typed_and_unambiguous_text_from_unity() {
        let row = json!({"path":"id","label":"ID","value":"18446744073709551615","depth":0,
            "kind":"summary","numberEdit":"UInt64","editable":false});
        let edit = request("component", &row, true).unwrap();
        assert_eq!(edit["op"], "edit");
        assert_eq!(edit["kind"], "UInt64");
        assert_eq!(edit["value"], "18446744073709551615");
        for (key, changed) in [
            ("depth", json!(1)),
            ("numberEdit", Value::Null),
            ("numberEdit", json!("Int64")),
            ("path", json!("id.Array.data[0]")),
            ("value", json!(u64::MAX)),
            ("value", json!("18446744073709551616")),
            ("value", json!("01")),
            ("value", json!("-1")),
            ("coordinateEdit", json!("Rect")),
            ("displayValues", json!([1, 2])),
        ] {
            let mut bad = row.clone();
            bad[key] = changed;
            assert!(request("component", &bad, true).is_none(), "{key}");
        }
    }

    #[test]
    fn rendering_layer_preview_never_offers_a_culling_mask_edit() {
        let mut p = json!({"path":"lights","depth":0,"kind":"summary","value":"RenderingLayerMask",
            "editable":false,"renderingMaskPreview":{"version":1,"mask":0x80000001_u32,"slots":vec!["";32]}});
        assert!(rendering::read(&p).is_some());
        assert!(request("component", &p, true).is_none());
        p["layerMaskEdit"] = json!(1);
        assert!(rendering::read(&p).is_none());
        assert!(request("component", &p, true).is_none());
    }

    #[test]
    fn rendering_edit_keeps_the_unsigned_table_separate_from_game_object_layers() {
        let mut slots = vec![""; 32];
        slots[0] = "Default";
        slots[5] = "Glow";
        let p = json!({"path":"m_RenderingLayerMask","depth":0,"kind":"summary","value":"2147483649",
            "label":"Rendering Layer Mask","editable":false,"renderingMaskEdit":1,
            "renderingMaskPreview":{"version":1,"mask":0x80000001u32,"slots":slots}});
        let q = request("renderer", &p, false).unwrap();
        assert_eq!(q["kind"], "RenderingLayerMask");
        assert_eq!(q["value"], "0");
        assert_eq!(q["renderingReview"]["mask"], 0x80000001u32);
        assert!(q.get("layerTable").is_none() && q.get("previousMask").is_none());
        assert!(!handoff::preview_field(&p));
        let mut blocked = p.clone();
        blocked["layerTable"] = json!(slots);
        assert!(request("renderer", &blocked, true).is_none());
        blocked = p.clone();
        blocked.as_object_mut().unwrap().remove("renderingMaskEdit");
        assert!(handoff::preview_field(&blocked));
        assert!(request("renderer", &blocked, true).is_none());
    }

    #[test]
    fn coordinate_edits_require_a_complete_grant_on_the_correct_visible_field() {
        for (kind, coords) in [
            ("Vector2Int", json!([i32::MIN, i32::MAX])),
            ("Vector3Int", json!([-2, 0, 4])),
            ("Rect", json!([-0.25, 0.5, 0.75, 1])),
            ("RectInt", json!([-5, 0, 8, 2])),
            ("Bounds", json!([-0.5, 2, 3, 4, 6, 8])),
            ("BoundsInt", json!([-4, 2, 3, 0, 1, 2])),
        ] {
            let row = json!({"path":"area","depth":0,"kind":"summary","label":"Area","value":kind,
                "coordinateEdit":kind,"editable":false,"displayValues":coords});
            assert_eq!(
                request("anchor", &row, true).unwrap(),
                json!({"op":"edit","key":"anchor",
                "path":"area","kind":kind,"value":coords,"label":"Area"})
            );
            for (key, changed) in [
                ("depth", json!(1)),
                ("path", json!("list.Array.data[0]")),
                ("editable", json!(true)),
                ("coordinateEdit", Value::Null),
                ("coordinateEdit", json!("Quaternion")),
                ("displayValues", json!([1])),
                ("value", json!("LayerMask")),
            ] {
                let mut malformed = row.clone();
                malformed[key] = changed;
                assert!(
                    request("anchor", &malformed, true).is_none(),
                    "{kind} {key}"
                );
            }
        }
    }

    #[test]
    fn component_cards_preserve_typed_raw_values_and_reject_malformed_edits() {
        for (kind, value) in [
            ("vector2", json!([1, -1])),
            ("color", json!([-1, 0.5, 4, 1])),
            ("float", json!(0.02)),
            ("string", json!(" — 日本語 ")),
            ("int", json!(-4)),
        ] {
            let p =
                json!({"editable":true,"kind":kind,"path":"m_Size","label":"Size","value":value});
            let action = request("k", &p, true).unwrap();
            assert_eq!(
                action,
                json!({"op":"edit","key":"k","path":"m_Size","label":"Size","kind":kind,"value":value})
            );
            assert!(request("", &p, true).is_none());
            if kind == "color" {
                assert_eq!(swatch(&p).unwrap().packed, 0x0080ffff);
            }
        }
        for (kind, value) in [
            ("bool", json!(1)),
            ("int", json!(2147483648u64)),
            ("float", json!(1e80)),
            ("vector3", json!([1, 2])),
            ("color", json!([1, 2, null, 1])),
            ("reference", json!("Script")),
            ("string", json!("🎨".repeat(129))),
        ] {
            let p = json!({"editable":true,"path":"m_Foo","kind":kind,"value":value});
            assert!(request("k", &p, true).is_none());
        }
        let mut checkbox =
            json!({"editable":true,"path":"m_IsTrigger","kind":"bool","value":false});
        assert_eq!(
            request("k", &checkbox, true).unwrap(),
            json!({"op":"set","key":"k","path":"m_IsTrigger","value":true})
        );
        checkbox["editable"] = json!(false);
        assert!(request("k", &checkbox, true).is_none());
    }

    #[test]
    fn legacy_named_flag_rows_are_readable_but_cannot_open_step_or_revert() {
        let mut data = json!({"page":0,"pages":1,"count":1,"signature":"stamp",
            "components":[{"key":"lamp","type":"Script","name":"Script","missing":false,
                "hidden":false,"prefabOrigin":"source","override":true}],
            "detail":{"key":"lamp","page":0,"properties":[{"editable":true,"kind":"enum",
                "path":"audience","depth":0,"value":1,"options":["None","Local","Remote"],
                "prefabOrigin":"override","override":true,"label":"Audience",
                "revert":{"proof":"a".repeat(64),"source":"Lamp.prefab","value":0}}]}});
        let legacy = &data["detail"]["properties"][0];
        assert_eq!(formatted(legacy), "Local");
        assert!(request("lamp", legacy, false).is_none());
        assert!(request("lamp", legacy, true).is_none());
        assert!(choices::draft("lamp", legacy).is_none());
        assert!(revert_request(&data, "audience").is_none());
        let mut panel = Components {
            data: data.clone(),
            ..Default::default()
        };
        let set = json!({"op":"set","key":"lamp","path":"audience","value":2});
        assert!(panel.prepare(set.clone()).is_err());
        data["detail"]["properties"][0]["enumChoice"] = json!(1);
        let draft = choices::draft("lamp", &data["detail"]["properties"][0]).unwrap();
        assert!(choices::finish(&panel.data, &draft, "Remote").is_err());
        let revert = revert_request(&data, "audience").unwrap();
        assert!(panel.confirmed(revert.clone()).is_err());
        panel.data = data;
        assert!(panel.prepare(set).is_ok() && panel.confirmed(revert).is_ok());
    }

    #[test]
    fn component_cards_never_wrap_or_guess_an_enum_index() {
        let mut p = json!({"editable":true,"kind":"enum","enumChoice":1,"path":"m_Mode","value":0,"options":["Soft","Hard"]});
        assert_eq!(formatted(&p), "Soft");
        assert!(request("k", &p, false).is_none());
        assert_eq!(request("k", &p, true).unwrap()["value"], 1);
        p["value"] = json!(1);
        assert!(request("k", &p, true).is_none());
        assert_eq!(request("k", &p, false).unwrap()["value"], 0);
        for wrong in [json!(-1), json!(2), json!(0.8), Value::Null] {
            p["value"] = wrong;
            assert!(request("k", &p, true).is_none() && request("k", &p, false).is_none());
        }
        p["value"] = json!(0);
        p["options"] = json!(["Soft", null]);
        assert!(request("k", &p, true).is_none());
    }
}

#[cfg(test)]
mod identity_tests {
    use super::*;

    #[test]
    fn component_cards_identify_exact_duplicate_slot_across_pages() {
        let collider = |key: &str| {
            json!({"name":"Box Collider","type":"UnityEngine.BoxCollider",
                "key":key,"missing":false,"hidden":false,"removable":true})
        };
        let mut data = json!({"page":1,"pages":2,"count":11,"signature":"read",
            "components":[collider("a"),{"missing":true},collider("b")],
            "detail":{"key":"b","properties":[]}});
        let remove =
            json!({"op":"remove","key":"b","page":1,"label":"Box Collider","signature":"read"});
        assert_eq!(slot_number(&data, 0), Some(9));
        assert_eq!(slot_number(&data, 1), Some(10));
        assert_eq!(slot_number(&data, 3), None);
        assert_eq!(
            review_target(&remove, &data, &Value::Null),
            Some((Some(11), "UnityEngine.BoxCollider"))
        );
        for (path, invalid) in [
            ("signature", json!("stale")),
            ("page", json!(0)),
            ("key", json!("a")),
            ("label", json!("Audio Source")),
        ] {
            let mut changed = remove.clone();
            changed[path] = invalid;
            assert!(review_target(&changed, &data, &Value::Null).is_none());
        }
        data["components"][0]["key"] = json!("b");
        assert!(review_target(&remove, &data, &Value::Null).is_none());
        data["components"][0]["key"] = json!("a");
        data["count"] = json!(12);
        assert!(review_target(&remove, &data, &Value::Null).is_none());
        data["page"] = json!(u64::MAX);
        assert!(slot_number(&data, 0).is_none());
    }

    #[test]
    fn component_cards_confirm_the_reviewed_assembly_even_when_names_match() {
        let first = "FX.Bell, Pier.Runtime, Version=0.0.0.0";
        let second = "FX.Bell, Ship.Runtime, Version=0.0.0.0";
        let item = |ty: &str| json!({"type":ty,"name":"Bell","reason":""});
        let mut catalog = json!({"signature":"inventory","items":[item(first),item(second)]});
        let add = json!({"op":"add","label":"Bell","type":second,"signature":"inventory"});
        assert_ne!(catalog_identity(first), catalog_identity(second));
        assert_eq!(
            review_target(&add, &Value::Null, &catalog),
            Some((None, second))
        );
        catalog["items"][1]["reason"] = json!("Already attached");
        assert!(review_target(&add, &Value::Null, &catalog).is_none());
        catalog["items"] = json!([item(first)]);
        assert!(review_target(&add, &Value::Null, &catalog).is_none());
        catalog["items"] = json!([item(second), item(second)]);
        assert!(review_target(&add, &Value::Null, &catalog).is_none());
    }

    #[test]
    fn component_cards_preserve_full_unicode_names_outside_compact_labels() {
        let ty = format!("ゲーム.{}.PierLight", "長い名前".repeat(33));
        let compact = compact_name(&ty);
        assert_eq!(compact.chars().count(), 34);
        assert!(compact.starts_with("ゲーム.") && compact.ends_with(".PierLight"));
        assert_eq!(compact_name("Light"), "Light");
        let hint = type_hint(&ty);
        assert!(hint.lines().all(|line| line.chars().count() <= 44));
        assert_eq!(hint.replace('\n', ""), ty);
    }
}
