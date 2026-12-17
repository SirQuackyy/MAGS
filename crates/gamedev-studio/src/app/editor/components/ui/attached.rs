//! Read-only index of slots on one selected object, independent of Add Component.
//! Only the original, freshly read component card can expose mutation controls.
use super::*;

impl Components {
    pub(in crate::app::editor::components) fn browse_attached(
        &self,
        filter: &str,
        query: &str,
        page: u64,
    ) -> Result<Value> {
        ensure!(
            matches!(filter, "all" | "missing" | "disabled")
                && query.encode_utf16().count() <= 96
                && !query.contains(['\r', '\n', '\0']),
            "Search with one line of up to 96 characters."
        );
        ensure!(
            self.data["slotSummary"].is_object() && self.data["page"].is_u64(),
            "Refresh attached components in Unity."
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
        let mut bar = row().min_w_0().child(
            self.control(
                "attached-search",
                0,
                title.to_owned(),
                "Find an attached component by name, type or #slot",
                json!({"op":"findAttached"}),
                cx,
            )
            .min_w_0()
            .flex_1()
            .justify_start()
            .bg(rgb(BG)),
        );
        for (index, (filter, label, help)) in [
            ("missing", "Missing", "Show missing scripts on this object"),
            ("disabled", "Off", "Show disabled components on this object"),
        ]
        .into_iter()
        .enumerate()
        {
            let count = c.data["slotSummary"][filter].as_u64().unwrap_or(0);
            if count == 0 {
                continue;
            }
            bar = bar.child(
                self.control(
                    "attached-filter",
                    index,
                    format!("{label} {count}"),
                    help,
                    c.browse_attached(filter, "", 0).unwrap_or_default(),
                    cx,
                )
                .flex_none()
                .when(filter == "missing", |d| d.text_color(rgb(WARN)))
                .when(c.data["browse"]["filter"] == filter, |d| {
                    d.bg(rgb(SELECTED))
                }),
            );
        }
        bar
    }

    pub(super) fn attached_matches(&self, cx: &mut Context<StudioApp>) -> Div {
        let c = &self.app.editor.components;
        let data = &c.data;
        let view = &data["browse"];
        let filter = text(view, "filter");
        let query = text(view, "query");
        let heading = match filter {
            "missing" => "Missing scripts",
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
                format!("Show slot #{slot}  ·  {}", type_hint(text(entry, "type")))
            };
            list = list.child(
                row()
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
                    ),
            );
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
