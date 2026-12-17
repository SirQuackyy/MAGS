//! The Inspector and Editor share a response. Reject mismatches before
//! Editor::received installs a new state and Components::update sees it again.
use super::*;

pub(super) const CHANGED: &str = "Inspector response changed. Check the selection and refresh.";
pub(super) const RUNTIME_FAILURE: &str =
    "Runtime read not confirmed. Pause and refresh the Inspector.";

#[derive(Debug)]
pub(super) struct ChangedRead;
impl std::fmt::Display for ChangedRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(CHANGED)
    }
}
impl std::error::Error for ChangedRead {}

fn matching_page(args: &Value, state: &Value) -> bool {
    let page = &state["inspector"];
    let detail = &page["detail"];
    let Some(slots) = page["components"].as_array() else {
        return false;
    };
    if !args["page"].is_u64()
        || page["page"] != args["page"]
        || page["focusSlot"] != args["focusSlot"]
        || page["signature"].as_str().is_none_or(str::is_empty)
        || state["inspectorStamp"].as_str().is_none_or(str::is_empty)
        || !state["catalog"].is_null()
        || !state["componentEdited"].is_null()
        || !state["inspectorError"].is_null()
        || detail["nested"] != args["nested"]
    {
        return false;
    }
    if !args["nested"].is_null() && args["nested"]["signature"] != page["signature"] {
        return false;
    }
    if let Some(focus) = args["focusSlot"].as_u64() {
        let Some((_, slot)) = slots
            .iter()
            .enumerate()
            .find(|(index, _)| ui::slot_number(page, *index) == Some(focus))
        else {
            return false;
        };
        if args["key"].is_null() {
            if slot["hidden"] != true && slot["missing"] != true {
                return false;
            }
        } else if slot["key"] != args["key"] {
            return false;
        }
    }
    let browse = &args["browse"];
    if !browse.is_null() {
        return browse.is_object()
            && (args["expectedSlots"].is_null() || page["signature"] == args["expectedSlots"])
            && page["browse"]["items"].is_array()
            && ["query", "filter", "page"]
                .iter()
                .all(|k| browse[*k] == page["browse"][*k])
            && detail.is_null();
    }
    if !page["browse"].is_null() {
        return false;
    }
    let Some(key) = args["key"].as_str().filter(|s| !s.is_empty()) else {
        return detail.is_null();
    };
    let mut found = slots.iter().filter(|slot| slot["key"] == key);
    found
        .next()
        .is_some_and(|slot| slot["hidden"] == false && slot["missing"] == false)
        && found.next().is_none()
        && detail["key"] == key
        && (args["fieldFind"].is_object()
            || detail["page"] == args["propertyPage"].as_u64().unwrap_or(0))
        && detail["properties"].is_array()
}

impl Editor {
    pub(in crate::app::editor) fn checked_inspector_reply(
        &self,
        op: &Operation,
        result: Result<Value>,
    ) -> Option<Result<Value>> {
        let Operation::Objects(args) = op else {
            return Some(result);
        };
        if args["action"] != "inspect" || !matches!(args["op"].as_str(), Some("read" | "add" | ui_child::OP | pair::URP | pair::AUDIO | pair::PARTICLES | element::OP)) {
            return Some(result);
        }
        let panel = &self.components;
        // An old reply must not clear the new selection's panel or busy flag,
        // including when its message is an error or the object name matches.
        if !panel.pending
            || panel.origin.is_null()
            || !self.connected
            || panel.origin != identity(&self.state)
            || args["id"] != self.state["selection"]["id"]
        {
            return None;
        }
        if args["op"] == element::OP {
            return Some(result.and_then(|state| {
                ensure!(panel.origin == identity(&state)
                    && self.state["revision"] == args["revision"]
                    && element::matches(&panel.data, args, &state),
                    "Collection change unconfirmed. Check Unity and refresh.");
                Ok(state)
            }));
        }
        if scoped_offer(args) {
            return Some(result.and_then(|state| {
                // Strip only the transport envelope before matching the review.
                // A new selection is valid solely for an exact UI child redirect.
                let mut source = args.clone();
                if let Some(map) = source.as_object_mut() {
                    for key in ["action", "id", "revision", "editorEpoch"] {
                        map.remove(key);
                    }
                }
                if matches!(args["op"].as_str(),Some(pair::URP|pair::AUDIO|pair::PARTICLES)) {
                    ensure!(panel.origin == identity(&state) && args["revision"] == self.state["revision"]
                        && pair::owner(&self.state,args) && pair::reviewed(&panel.catalog,&source)
                        && pair::matches(&panel.data,args,&state),
                        "Component pair unconfirmed. Check Unity before trying again.");
                } else {
                    ensure!(ui_child::reviewed(&panel.catalog, &source)
                        && ui_child::receipt(&self.state, args, &state),
                        "UI child unconfirmed. Check Unity before trying again.");
                }
                Ok(state)
            }));
        }
        if args["op"] == "add" {
            return Some(result.and_then(|mut state| {
                // Even an error-shaped page should never install another
                // session or another object's selection in the shared state.
                if panel.origin != identity(&state)
                    || self.state["revision"] != args["revision"]
                    || !state["selectionGroup"].is_null()
                    || state["revision"]
                        .as_u64()
                        .zip(args["revision"].as_u64())
                        .is_none_or(|(now, before)| now <= before)
                {
                    return Err(ChangedRead.into());
                }
                if !added::matches(&panel.data, args, &state) {
                    // Do not turn an acknowledged write into an automatic
                    // retry or leave a possibly unrelated component editable.
                    if let Some(fields) = state.as_object_mut() {
                        fields.remove("inspector");
                        fields.remove("inspectorStamp");
                        fields.remove("catalog");
                        let note = if fields.get("componentEdited").is_some_and(|v| v == true) {
                            "Added in Unity. Refresh to verify which component."
                        } else {
                            "Add not confirmed. Check Unity before trying again."
                        };
                        fields.insert("inspectorError".into(), json!(note));
                    }
                }
                Ok(state)
            }));
        }
        if let Ok(state) = &result {
            if panel.origin != identity(state)
                || !state["selectionGroup"].is_null()
                || !args["revision"].is_u64()
                || self.state["revision"] != args["revision"]
                || state["revision"] != args["revision"]
                || !matching_page(args, state)
                || !panel.matches_attached_read(args, state)
                || !panel.matches_field_read(args, state)
            {
                return Some(Err(ChangedRead.into()));
            }
        }
        Some(result)
    }

    pub(super) fn inspector_notice(&self) -> String {
        let c = &self.components;
        if c.notice != RUNTIME_FAILURE {
            return c.notice.clone();
        }
        if !self.connected || self.state["playing"] != true || c.origin != identity(&self.state) {
            return CHANGED.into();
        }
        if self.capture {
            return "Press Esc to release Game input before refreshing the Inspector.".into();
        }
        if self.state["paused"] == true {
            return "Play is paused. Click ↻ and reopen the component.".into();
        }
        let pause = shortcuts::key(Command::Pause);
        format!("Runtime read failed. Pause ({pause}), click ↻ and reopen the component.")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valid_slot_filter_and_nested_reads_must_match_the_returned_navigation() {
        let mut state = json!({"inspectorStamp":"stamp","inspector":{
            "page":1,"pages":2,"count":10,"signature":"summary","components":[
                {"key":"missing.8","missing":true,"hidden":false},
                {"key":"speaker","missing":false,"hidden":false}],
            "browse":{"query":"", "filter":"missing","page":0,"items":[{"slot":9}]}
        }});
        let search =
            json!({"op":"read","page":1,"browse":{"query":"","filter":"missing","page":0}});
        assert!(matching_page(&search, &state));
        state["inspector"]["browse"]["filter"] = json!("disabled");
        assert!(!matching_page(&search, &state));
        state["inspector"]["browse"] = Value::Null;
        let mut focus = json!({"op":"read","page":1,"focusSlot":9,"expectedSlots":"summary"});
        state["inspector"]["focusSlot"] = json!(9);
        assert!(matching_page(&focus, &state));
        state["inspector"]["focusSlot"] = json!(10);
        assert!(!matching_page(&focus, &state));
        focus["focusSlot"] = json!(10);
        assert!(!matching_page(&focus, &state));
        focus["key"] = json!("speaker");
        state["inspector"]["signature"] = json!("expanded");
        state["inspector"]["detail"] = json!({"key":"speaker","page":0,"properties":[]});
        assert!(matching_page(&focus, &state));
        let nested = json!({"op":"read","page":1,"key":"speaker","propertyPage":2,
            "nested":{"sourcePage":0,"index":3,"trail":[12],"signature":"expanded"}});
        state["inspector"]["focusSlot"] = Value::Null;
        state["inspector"]["detail"]["page"] = json!(2);
        state["inspector"]["detail"]["nested"] = nested["nested"].clone();
        assert!(matching_page(&nested, &state));
        state["inspector"]["detail"]["nested"]["trail"] = json!([13]);
        assert!(!matching_page(&nested, &state));
        state["inspector"]["detail"]["nested"] = nested["nested"].clone();
        state["inspector"]["signature"] = json!("changed");
        assert!(!matching_page(&nested, &state));
    }
}
