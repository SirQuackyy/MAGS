//! A successful Add is not evidence that a same-named card is the new one.
//! Only reveal the exact component returned by the Editor during that edit.
use super::ui::slot_number;
use serde_json::Value;

pub(super) fn matches(before: &Value, args: &Value, state: &Value) -> bool {
    state["inspector"]["added"]["companion"].is_null() && matches_delta(before, args, state, 1)
}

pub(super) fn matches_delta(before: &Value, args: &Value, state: &Value, delta: u64) -> bool {
    let page = &state["inspector"];
    let proof = &page["added"];
    let detail = &page["detail"];
    if state["componentEdited"] != true
        || state["playing"] != false
        || !state["selectionGroup"].is_null()
        || !state["catalog"].is_null()
        || state["selection"]["id"] != args["id"]
        || !args["revision"]
            .as_u64()
            .zip(state["revision"].as_u64())
            .is_some_and(|(old, new)| old > 0 && new > old)
    {
        return false;
    }
    // A committed change can lack a readback. Preserve Unity's own explanation.
    if state["inspectorError"].is_string() {
        return page.is_null();
    }
    let Some(rows) = page["components"].as_array() else {
        return false;
    };
    if before["count"].as_u64().and_then(|n| n.checked_add(delta)) != page["count"].as_u64()
        || rows.is_empty()
        || slot_number(page, 0).is_none()
        || page["signature"].as_str().is_none_or(str::is_empty)
        || page["signature"] == args["signature"]
        || state["inspectorStamp"].as_str().is_none_or(str::is_empty)
        || !page["browse"].is_null()
    {
        return false;
    }
    if proof.is_null() {
        // Legacy Add replies contain only a page, never an inferred card.
        return detail.is_null() && page["focusSlot"].is_null() && page["page"] == args["page"];
    }
    let (Some(key), Some(epoch), Some(ty), Some(slot)) = (
        proof["key"].as_str(),
        state["epoch"].as_str(),
        args["type"].as_str(),
        proof["slot"].as_u64(),
    ) else {
        return false;
    };
    if epoch.is_empty()
        || !key
            .strip_prefix(epoch)
            .and_then(|v| v.strip_prefix('.'))
            .is_some_and(|suffix| !suffix.is_empty())
        || page["focusSlot"] != slot
        || proof["type"] != ty
        || before["components"]
            .as_array()
            .is_none_or(|items| items.iter().any(|r| r["key"] == key))
    {
        return false;
    }
    let mut hits = rows.iter().enumerate().filter(|(_, r)| r["key"] == key);
    let Some((index, row)) = hits.next() else {
        return false;
    };
    let Some(full_name) = row["type"].as_str().filter(|s| !s.is_empty()) else {
        return false;
    };
    hits.next().is_none()
        && slot_number(page, index) == Some(slot)
        && ty
            .strip_prefix(full_name)
            .is_some_and(|v| v.starts_with(", "))
        && row["missing"] == false
        && ((row["hidden"] == true && detail.is_null())
            || (row["hidden"] == false
                && detail["key"] == key
                && detail["page"] == 0
                && detail["pages"].as_u64().is_some_and(|n| n > 0)
                && detail["properties"].is_array()
                && detail["nested"].is_null()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn added() -> (Value, Value, Value) {
        let ty = "UnityEngine.BoxCollider, UnityEngine.PhysicsModule";
        let before =
            json!({"count":8,"components":[{"key":"u.1","type":"UnityEngine.BoxCollider"}]});
        let args = json!({"id":"Bell","type":ty,"page":0,"revision":12,"signature":"old"});
        let state = json!({"selection":{"id":"Bell"},"epoch":"u","revision":13,"componentEdited":true,
            "playing":false,"inspectorStamp":"now","inspector":{
                "count":9,"pages":2,"page":1,"focusSlot":9,"signature":"new",
                "added":{"slot":9,"key":"u.9","type":ty},
                "components":[{"type":"UnityEngine.BoxCollider","key":"u.9","missing":false,"hidden":false}],
                "detail":{"key":"u.9","page":0,"pages":1,"properties":[]}}});
        (before, args, state)
    }

    #[test]
    fn exact_ninth_duplicate_is_revealed_only_in_its_own_session_and_page() {
        let (before, args, state) = added();
        assert!(matches(&before, &args, &state));
        for (path, value) in [
            ("/selection/id", json!("other")),
            ("/epoch", json!("v")),
            ("/revision", json!(12)),
            ("/inspector/page", json!(0)),
            ("/inspector/count", json!(10)),
            ("/inspector/focusSlot", json!(8)),
            ("/inspector/added/key", json!("u.1")),
            ("/inspector/added/type", json!("Other")),
            (
                "/inspector/components/0/type",
                json!("UnityEngine.Collider"),
            ),
            ("/inspector/components/0/missing", json!(true)),
            ("/inspector/detail/key", json!("u.1")),
            ("/inspector/detail/page", json!(1)),
            ("/inspector/signature", json!("old")),
        ] {
            let mut wrong = state.clone();
            *wrong.pointer_mut(path).unwrap() = value;
            assert!(!matches(&before, &args, &wrong), "{path}");
        }
        let mut old = before;
        old["components"][0]["key"] = json!("u.9");
        assert!(!matches(&old, &args, &state));
    }

    #[test]
    fn hidden_legacy_and_failed_readbacks_do_not_select_an_inferred_component() {
        let (before, mut args, mut state) = added();
        state["inspector"]["components"][0]["hidden"] = json!(true);
        assert!(!matches(&before, &args, &state));
        state["inspector"]["detail"] = Value::Null;
        assert!(matches(&before, &args, &state));
        state["inspector"]["added"] = Value::Null;
        assert!(!matches(&before, &args, &state));
        args["page"] = json!(1);
        state["inspector"]["focusSlot"] = Value::Null;
        assert!(matches(&before, &args, &state));
        state["inspectorError"] = json!("Applied. Refresh to verify.");
        assert!(!matches(&before, &args, &state));
        state["inspector"] = Value::Null;
        assert!(matches(&before, &args, &state));
    }
}
