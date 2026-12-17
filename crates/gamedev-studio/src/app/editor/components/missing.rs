//! A missing reference has no navigable target. Its only handoff is the
//! already attached Unity project. Never guess a replacement by name.
use super::*;

impl Editor {
    pub(super) fn missing_handoff(&self, kind: &str, index: usize) -> Option<Value> {
        let panel = &self.components;
        let data = &panel.data;
        let state = &self.state;
        if !self.connected
            || !self.modern
            || self.busy
            || self.capture
            || self.drag.is_some()
            || self.camera_drag.is_some()
            || panel.pending
            || panel.field.is_some()
            || panel.confirm.is_some()
            || !panel.catalog.is_null()
            || panel.token.is_none()
            || panel.origin.is_null()
            || panel.origin != identity(state)
            || panel.stamp.as_str().is_none_or(str::is_empty)
            || panel.stamp != state["inspectorStamp"]
            || state["epoch"].as_str().is_none_or(str::is_empty)
            || !state["revision"].is_u64()
            || data["signature"].as_str().is_none_or(str::is_empty)
            || !data["browse"].is_null()
        {
            return None;
        }
        let detail = &data["detail"];
        let (slot, path) = match kind {
            "script" => {
                let slot = ui::slot_number(data, index)?;
                let row = &data["components"][index];
                if row["missing"] != true
                    || row["key"] != format!("missing.{}", slot - 1)
                    || !row["enabled"].is_null()
                    || row["removable"] != false
                    || row["toggleable"] != false
                {
                    return None;
                }
                (slot, None)
            }
            "reference" => {
                let key = detail["key"].as_str().filter(|k| !k.is_empty())?;
                let mut owners =
                    data["components"]
                        .as_array()?
                        .iter()
                        .enumerate()
                        .filter(|(_, c)| {
                            c["key"] == key && c["missing"] == false && c["hidden"] == false
                        });
                let slot = ui::slot_number(data, owners.next()?.0)?;
                let fields = detail["properties"].as_array()?;
                let field = fields.get(index)?;
                let path = field["path"].as_str().filter(|s| !s.is_empty())?;
                if owners.next().is_some()
                    || index >= 12
                    || field["kind"] != "reference"
                    || field["referenceStatus"] != "missing"
                    || field["editable"] != false
                    || !field["targetId"].is_null()
                    || fields.iter().filter(|f| f["path"] == path).count() != 1
                {
                    return None;
                }
                (slot, Some(path))
            }
            _ => return None,
        };
        // Local control data only. No selection command, file path, asset
        // lookup, object reference or mutation is sent to Unity.
        Some(
            json!({"op":"unity","missing":kind,"index":index,"slot":slot,"path":path,
            "key":detail["key"],"signature":data["signature"],"revision":state["revision"]}),
        )
    }

    pub(super) fn accepts_missing(&self, ticket: &Option<Arc<()>>, shown: &Value) -> bool {
        self.components.accepts(ticket)
            && shown["missing"]
                .as_str()
                .zip(shown["index"].as_u64())
                .and_then(|(kind, i)| self.missing_handoff(kind, usize::try_from(i).ok()?))
                .as_ref()
                == Some(shown)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Editor {
        let mut e = Editor::default();
        e.modern = true;
        e.connected = true;
        e.state = json!({"componentInspector":1,"playing":false,"epoch":"A","revision":6,
            "selection":{"scene":"P","id":"second"},"inspectorStamp":"verified",
            "inspector":{"page":1,"pages":2,"count":10,"signature":"origin","components":[
                {"missing":true,"hidden":false,"key":"missing.8","enabled":null,"toggleable":false,"removable":false},
                {"missing":false,"hidden":false,"key":"renderer"}],
                "detail":{"key":"renderer","page":2,"nested":{"sourcePage":1},"properties":[
                    {"path":"anchors.Array.data[12]","kind":"reference","referenceStatus":"missing","editable":false},
                    {"path":"anchors.Array.data[13]","kind":"reference","referenceStatus":"empty","editable":false}]}}});
        e.components.update(&e.state, true);
        e
    }

    #[test]
    fn missing_script_handoff_never_targets_a_new_slot_or_another_selection() {
        let mut e = fixture();
        let ticket = e.components.token.clone();
        let action = e.missing_handoff("script", 0).unwrap();
        assert_eq!(action["slot"], 9);
        assert!(e.accepts_missing(&ticket, &action));
        assert!(e.missing_handoff("script", 1).is_none());
        e.state["selection"]["id"] = json!("first");
        assert!(!e.accepts_missing(&ticket, &action));
        e.state["selection"]["id"] = json!("second");
        e.components.data["components"][0]["missing"] = json!(false);
        assert!(!e.accepts_missing(&ticket, &action));
        e.components.data["components"][0]["missing"] = json!(true);
        e.components.renew();
        assert!(!e.accepts_missing(&ticket, &action));
    }

    #[test]
    fn broken_nested_reference_is_distinct_from_an_empty_or_resolved_link() {
        let mut e = fixture();
        let ticket = e.components.token.clone();
        let action = e.missing_handoff("reference", 0).unwrap();
        assert!(e.accepts_missing(&ticket, &action));
        assert_eq!(action["slot"], 10);
        assert!(action.get("id").is_none() && action.get("targetId").is_none());
        assert!(e.missing_handoff("reference", 1).is_none());
        assert!(e.component_reference(0).is_err());
        e.state["revision"] = json!(7);
        assert!(!e.accepts_missing(&ticket, &action));
        e.state["revision"] = json!(6);
        let field = &mut e.components.data["detail"]["properties"][0];
        field["referenceStatus"] = json!("scene");
        field["targetId"] = json!("GlobalObjectId_new");
        assert!(!e.accepts_missing(&ticket, &action));
    }
}
