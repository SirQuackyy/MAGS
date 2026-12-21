//! Validate the exact expanded component before stamping a toggle request.
//! Unity checks the whole serialized signature again before creating Undo.
use super::ui::slot_number;
use serde_json::Value;

pub(super) fn valid(view: &Value, action: &Value) -> bool {
    let detail = &view["detail"];
    let Some(key) = action["key"].as_str().filter(|k| !k.is_empty()) else {
        return false;
    };
    let Some(enabled) = action["value"].as_bool() else {
        return false;
    };
    let mut matching = view["components"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, item)| item["key"] == key);
    let Some((index, item)) = matching.next() else {
        return false;
    };
    action["op"] == "toggle"
        && matching.next().is_none()
        && slot_number(view, index).is_some()
        && item["toggleable"] == true
        && item["enabled"] == !enabled
        && item["hidden"] == false
        && item["missing"] == false
        && item.get("toggleReason").is_none_or(|v| v == "")
        && detail["key"] == key
        && detail["nested"].is_null()
        && detail["properties"].is_array()
        && detail["page"]
            .as_u64()
            .zip(detail["pages"].as_u64())
            .is_some_and(|(p, n)| p < n)
        && view["signature"].as_str().is_some_and(|s| !s.is_empty())
        && action
            .get("signature")
            .is_none_or(|s| s == &view["signature"])
        && action.get("page").is_none_or(|p| p == &view["page"])
        && action
            .get("propertyPage")
            .is_none_or(|p| p == &detail["page"])
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    fn pair() -> (Value, Value) {
        let view = json!({"signature":"checked","page":1,"pages":2,"count":9,
            "components":[{"key":"slot-9","hidden":false,"missing":false,"toggleable":true,"enabled":true}],
            "detail":{"key":"slot-9","page":2,"pages":3,"properties":[]}});
        (view, json!({"op":"toggle","key":"slot-9","value":false}))
    }
    #[test]
    fn accepts_only_the_opposite_state_on_the_exact_expanded_page() {
        let (mut view, mut action) = pair();
        assert!(valid(&view, &action));
        action["value"] = json!(true);
        assert!(!valid(&view, &action));
        view["components"][0]["enabled"] = json!(false);
        assert!(valid(&view, &action));
        action["signature"] = json!("checked");
        action["page"] = json!(1);
        action["propertyPage"] = json!(2);
        assert!(valid(&view, &action));
        for (field, value) in [
            ("value", json!(1)),
            ("page", json!(0)),
            ("propertyPage", json!(1)),
            ("signature", json!("old")),
            ("key", json!("other")),
        ] {
            let mut changed = action.clone();
            changed[field] = value;
            assert!(!valid(&view, &changed), "{field}");
        }
    }
    #[test]
    fn rejects_ambiguous_missing_and_read_only_component_rows() {
        let (view, action) = pair();
        for (field, value) in [
            ("enabled", Value::Null),
            ("toggleable", json!(false)),
            ("hidden", json!(true)),
            ("missing", json!(true)),
            ("toggleReason", json!("Open Unity")),
        ] {
            let mut changed = view.clone();
            changed["components"][0][field] = value;
            assert!(!valid(&changed, &action), "{field}");
        }
        let mut duplicate = view.clone();
        duplicate["count"] = json!(10);
        duplicate["components"]
            .as_array_mut()
            .unwrap()
            .push(view["components"][0].clone());
        assert!(!valid(&duplicate, &action));
        let mut invalid = view.clone();
        invalid["detail"]["page"] = json!(3);
        assert!(!valid(&invalid, &action));
        let mut partial = view.clone();
        partial["count"] = json!(10);
        assert!(!valid(&partial, &action));
        let mut nested = view;
        nested["detail"]["nested"] = json!({"index":0});
        assert!(!valid(&nested, &action));
    }
}
