//! Unity sends enum indices in display order. Never interpret a caption as
//! an index or an underlying C# constant. Only Apply dispatches a mutation.
use super::*;

pub(super) fn listed(field: &Value) -> Option<(usize, &[Value])> {
    let options = field["options"].as_array()?;
    let current = usize::try_from(field["value"].as_u64()?).ok()?;
    if field["kind"] != "enum" || options.len() > 64 || current >= options.len() {
        return None;
    }
    let mut names = std::collections::HashSet::new();
    for item in options {
        let name = item.as_str()?;
        if name.is_empty()
            || name.trim() != name
            || name.encode_utf16().count() > 96
            || name.chars().any(char::is_control)
            || !names.insert(name)
        {
            return None;
        }
    }
    Some((current, options))
}

// A legacy peer can supply a complete, editable list for a [Flags]
// singleton. Keep the label readable, but never infer write eligibility.
pub(super) fn writable(field: &Value) -> bool {
    field["enumChoice"].as_u64() == Some(1)
        && field["editable"] == true
        && field["unityDrawer"] != true
        && listed(field).is_some_and(|(_, options)| options.len() > 1)
}

pub(super) fn draft(key: &str, field: &Value) -> Option<Value> {
    if key.is_empty() || field["path"].as_str()?.is_empty() || !writable(field) {
        return None;
    }
    Some(
        json!({"op":"edit","kind":"enum","key":key,"path":field["path"],
        "label":field["label"],"value":field["value"],"options":field["options"],"enumChoice":1}),
    )
}

pub(super) fn current(field: &Value) -> Option<&str> {
    let (i, options) = listed(field)?;
    options[i].as_str()
}

pub(super) fn valid_set(field: &Value, request: &Value) -> bool {
    writable(field)
        && listed(field).is_some_and(|(original, options)| {
            request["value"]
                .as_u64()
                .is_some_and(|i| i < options.len() as u64 && i != original as u64)
        })
}

// Recheck the complete ordered choices and current value on the same visible
// page. Keep display text local, including for older protocol-1 packages.
pub(super) fn finish(data: &Value, command: &Value, text: &str) -> Result<Value> {
    let changed = || anyhow::anyhow!("Choices changed. Cancel and reopen this field.");
    let detail = &data["detail"];
    let key = command["key"].as_str().ok_or_else(changed)?;
    ensure!(
        detail["key"] == key && detail["nested"].is_null(),
        "Reopen the component."
    );
    let mut fields = detail["properties"]
        .as_array()
        .ok_or_else(changed)?
        .iter()
        .filter(|p| p["path"] == command["path"]);
    let field = fields.next().ok_or_else(changed)?;
    ensure!(
        fields.next().is_none()
            && draft(key, field).is_some()
            && command["enumChoice"].as_u64() == Some(1)
            && command["kind"] == "enum"
            && command["op"] == "edit"
            && command["options"] == field["options"]
            && command["value"] == field["value"],
        "Choices changed. Cancel and reopen this field."
    );
    let (original, options) = listed(field).ok_or_else(changed)?;
    let selected = options
        .iter()
        .position(|v| v == text.trim())
        .ok_or_else(|| anyhow::anyhow!("Choose a listed value or enter its exact name."))?;
    ensure!(selected != original, "Choose a different value or cancel.");
    Ok(json!({"op":"set","key":key,"path":field["path"],"value":selected}))
}

pub(super) enum Pick {
    Row(usize),
    Move(i32),
}

pub(super) fn pick<'a>(command: &'a Value, typed: &str, action: Pick) -> Option<&'a str> {
    let (_, options) = listed(command)?;
    let index = match action {
        Pick::Row(i) => i,
        Pick::Move(direction @ (-1 | 1)) => {
            let from = options.iter().position(|v| v == typed.trim())?;
            from.checked_add_signed(direction as isize)?
        }
        _ => return None,
    };
    options.get(index)?.as_str()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field() -> Value {
        json!({"kind":"enum","enumChoice":1,"value":0,"editable":true,"path":"route","label":"Route",
            "options":["Start","First","Second","Last"]})
    }

    #[test]
    fn direct_selection_dispatches_only_the_list_index_once() {
        let p = field();
        let command = draft("owner", &p).unwrap();
        let data = json!({"page":0,"signature":"exact","detail":{"key":"owner","page":2,"properties":[p]}});
        assert_eq!(current(&command), Some("Start"));
        assert_eq!(pick(&command, "Start", Pick::Row(3)), Some("Last"));
        let request = finish(&data, &command, "Last").unwrap();
        assert_eq!(
            request,
            json!({"op":"set","key":"owner","path":"route","value":3})
        );
        let c = Components {
            data,
            ..Default::default()
        };
        let prepared = c.prepare(request).unwrap();
        assert_eq!(prepared["signature"], "exact");
        assert_eq!(prepared["propertyPage"], 2);
        assert_eq!(prepared["value"], 3);
        assert!(prepared.get("options").is_none());
        for bad in ["", "Start", "Las", "last", "3", "144"] {
            assert!(finish(&c.data, &command, bad).is_err());
        }
        for wrong in [json!(-1), json!(0), json!(4), json!(1.5), json!("2")] {
            assert!(
                c.prepare(json!({"op":"set","key":"owner","path":"route","value":wrong}))
                    .is_err()
            );
        }
    }

    #[test]
    fn keyboard_and_mouse_can_stage_a_choice_without_wrapping_or_guessing() {
        let command = draft("owner", &field()).unwrap();
        assert_eq!(pick(&command, "Second", Pick::Move(-1)), Some("First"));
        assert_eq!(pick(&command, "First", Pick::Move(1)), Some("Second"));
        assert_eq!(pick(&command, "Last", Pick::Move(1)), None);
        assert_eq!(pick(&command, "Start", Pick::Move(-1)), None);
        assert_eq!(pick(&command, "Unknown", Pick::Move(1)), None);
        assert_eq!(pick(&command, "Last", Pick::Row(4)), None);
        assert_eq!(current(&command), Some("Start"));
    }

    #[test]
    fn rejects_stale_reordered_ambiguous_and_read_only_choices() {
        let command = draft("owner", &field()).unwrap();
        let mut data = json!({"detail":{"key":"owner","properties":[field()]}});
        for (key, wrong) in [
            ("path", json!("other")),
            ("value", json!(1)),
            ("editable", json!(false)),
            ("enumChoice", Value::Null),
            ("enumChoice", json!(true)),
            ("enumChoice", json!(2)),
            ("kind", json!("summary")),
            ("unityDrawer", json!(true)),
            ("options", json!(["Start", "Second", "First", "Last"])),
            ("options", json!(["Start", "Last", "Last"])),
            ("options", json!(["Start", ""])),
            ("options", json!(["Start", " A"])),
            ("options", json!(["Start", "A\nB"])),
            ("options", json!(["Start", "🎨".repeat(49)])),
            (
                "options",
                json!((0..65).map(|i| i.to_string()).collect::<Vec<_>>()),
            ),
        ] {
            let mut p = field();
            p[key] = wrong;
            data["detail"]["properties"] = json!([p]);
            assert!(finish(&data, &command, "Last").is_err(), "{key}");
        }
        data["detail"]["properties"] = json!([field(), field()]);
        assert!(finish(&data, &command, "Last").is_err());
        data["detail"]["properties"] = json!([field()]);
        data["detail"]["nested"] = json!({"index":1});
        assert!(finish(&data, &command, "Last").is_err());
        data["detail"]["nested"] = Value::Null;
        data["detail"]["key"] = json!("another");
        assert!(finish(&data, &command, "Last").is_err());
    }
}
