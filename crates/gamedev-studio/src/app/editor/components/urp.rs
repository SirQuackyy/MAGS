//! A separate grant for a built-in Camera or Light and its required URP
//! component. A plain Add or an older peer can never authorize two slots.
use super::ui_child::{clean, hash};
use super::*;

pub(super) const OP: &str = "addUrp";

fn class(v: &Value) -> Option<(&str, &str)> {
    let mut parts = clean(v, 1024)?.split(", ");
    Some((parts.next()?, parts.next()?))
}

fn pair_type(offer: &Value) -> Option<&'static str> {
    match (class(&offer["primary"])?, class(&offer["extra"])?) {
        (
            ("UnityEngine.Camera", "UnityEngine.CoreModule"),
            (
                "UnityEngine.Rendering.Universal.UniversalAdditionalCameraData",
                "Unity.RenderPipelines.Universal.Runtime",
            ),
        ) => Some("Camera"),
        (
            ("UnityEngine.Light", "UnityEngine.CoreModule"),
            (
                "UnityEngine.Rendering.Universal.UniversalAdditionalLightData",
                "Unity.RenderPipelines.Universal.Runtime",
            ),
        ) => Some("Light"),
        _ => None,
    }
}

pub(super) fn request(catalog: &Value, item: &Value) -> Option<Value> {
    let pair = &item["urpPair"];
    let label = pair_type(pair)?;
    let scene = clean(&pair["scene"], 768)?;
    let query = catalog["query"].as_str()?;
    let rows = catalog["items"].as_array()?;
    if pair.as_object()?.len() != 9
        || pair["version"] != 1
        || item["type"] != pair["primary"]
        || item["name"] != label
        || clean(&item["reason"], 512).is_none()
        || item.get("uiChild").is_some()
        || item.get("prerequisite").is_some()
        || clean(&pair["owner"], 256).is_none()
        || clean(&pair["ownerName"], 256).is_none()
        || !scene.starts_with("Assets/")
        || !scene.ends_with(".unity")
        || clean(&pair["pipelineName"], 128).is_none()
        || !hash(&pair["pipeline"], 32)
        || !(1..=i32::MAX as u64 - 2).contains(&pair["count"].as_u64()?)
        || !hash(&catalog["sceneSet"], 32)
        || !hash(&catalog["signature"], 64)
        || catalog["treeRevision"].as_u64()? == 0
        || query.encode_utf16().count() > 96
        || query.chars().any(char::is_control)
        || catalog["page"].as_u64()? >= catalog["pages"].as_u64()?
        || rows.len() > 8
        || !rows.contains(item)
        || rows.iter().filter(|r| r["type"] == item["type"]).count() != 1
    {
        return None;
    }
    Some(
        json!({"op":OP,"label":label,"type":item["type"],"urpPair":pair,
        "query":query,"page":catalog["page"],"signature":catalog["signature"],
        "treeRevision":catalog["treeRevision"],"sceneSet":catalog["sceneSet"]}),
    )
}

pub(super) fn reviewed(catalog: &Value, q: &Value) -> bool {
    catalog["items"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|item| item["type"] == q["type"] && request(catalog, item).as_ref() == Some(q))
    })
}

fn same_object(state: &Value, pair: &Value) -> bool {
    let target = &state["selection"];
    state["playing"] == false
        && state["selectionGroup"].is_null()
        && target["prefab"] == false
        && target["hierarchyIssue"].is_null()
        && target["id"] == pair["owner"]
        && target["name"] == pair["ownerName"]
        && target["scene"] == pair["scene"]
        && state["activeScene"] == pair["scene"]
}

pub(super) fn owner(state: &Value, q: &Value) -> bool {
    same_object(state, &q["urpPair"])
        && state["sceneSet"] == q["sceneSet"]
        && state["treeRevision"] == q["treeRevision"]
}

pub(super) fn matches(before: &Value, args: &Value, state: &Value) -> bool {
    let pair = &args["urpPair"];
    let page = &state["inspector"];
    let primary = &page["added"];
    let extra = &primary["companion"];
    let (Some(count), Some(epoch), Some(extra_key), Some((extra_type, _))) = (
        before["count"].as_u64(),
        state["epoch"].as_str(),
        clean(&extra["key"], 1024),
        class(&extra["type"]),
    ) else {
        return false;
    };
    if count == 0
        || count > i32::MAX as u64 - 2
        || pair["count"] != count
        || pair_type(pair).is_none()
        || args["type"] != pair["primary"]
        || args["id"] != pair["owner"]
        || !same_object(state, pair)
        || state["dirty"] != true
        || state["selection"]["dirty"] != true
        || !state["inspectorError"].is_null()
        || !hash(&page["signature"], 64)
        || primary["slot"] != count + 1
        || extra["slot"] != count + 2
        || extra["type"] != pair["extra"]
        || extra_key == primary["key"]
        || !extra_key
            .strip_prefix(epoch)
            .and_then(|rest| rest.strip_prefix('.'))
            .is_some_and(|key| !key.is_empty())
        || before["components"]
            .as_array()
            .is_none_or(|v| v.iter().any(|r| r["key"] == extra_key))
        || !added::matches_delta(before, args, state, 2)
    {
        return false;
    }
    let Some(rows) = page["components"].as_array() else {
        return false;
    };
    let mut seen = 0;
    for (i, row) in rows.iter().enumerate() {
        if row["key"] == extra_key
            || row["type"] == extra_type
            || ui::slot_number(page, i) == Some(count + 2)
        {
            if row["key"] != extra_key
                || row["type"] != extra_type
                || row["missing"] != false
                || ui::slot_number(page, i) != Some(count + 2)
            {
                return false;
            }
            seen += 1;
        }
    }
    // On slot eight the data component is first on the following page.
    // Its key and ordinal still have to be present in the Editor receipt.
    seen == usize::from((count + 1) % 8 != 0)
}

#[cfg(test)]
mod tests {
    use super::*;
    const SCENE: &str = "Assets/Scene.unity";

    fn page(kind: &str, count: u64) -> Value {
        let primary = format!("UnityEngine.{kind}, UnityEngine.CoreModule, Version=0.0.0.0");
        let extra=format!("UnityEngine.Rendering.Universal.UniversalAdditional{kind}Data, Unity.RenderPipelines.Universal.Runtime, Version=0.0.0.0");
        json!({"query":kind, "page":0, "pages":1, "sceneSet":"c".repeat(32), "treeRevision":7, "signature":"a".repeat(64),
            "items":[{"type":primary,"name":kind,"reason":"Requires URP.",
            "urpPair":{"version":1,"primary":primary,"extra":extra,"owner":"board","ownerName":"Board","scene":SCENE,
            "pipeline":"e".repeat(32),"pipelineName":"Pier Pipeline","count":count}}]})
    }

    fn source() -> Value {
        json!({"selection":{"id":"board","scene":SCENE,"name":"Board","prefab":false,"dirty":true},
            "activeScene":SCENE,"treeRevision":7,"epoch":"u","sceneSet":"c".repeat(32),
            "playing":false,"dirty":true,"revision":12})
    }

    fn receipt(kind: &str, count: u64) -> (Value, Value, Value) {
        let catalog = page(kind, count);
        let mut q = request(&catalog, &catalog["items"][0]).unwrap();
        q["id"] = json!("board");
        q["revision"] = json!(11);
        let pair = &q["urpPair"];
        let before = json!({"count":count,"components":[{"key":"u.original"}]});
        let mut state = source();
        state["componentEdited"] = json!(true);
        state["inspectorStamp"] = json!("fresh");
        let mut rows: Vec<_> = (0..count % 8)
            .map(|i| json!({"key":format!("u.older{i}"),"type":"UnityEngine.BoxCollider"}))
            .collect();
        rows.push(json!({"type":class(&pair["primary"]).unwrap().0,"key":"u.primary","missing":false,"hidden":false}));
        if rows.len() < 8 {
            rows.push(json!({"type":class(&pair["extra"]).unwrap().0,"key":"u.data","missing":false,"hidden":true}));
        }
        state["inspector"] = json!({"count":count+2,"focusSlot":count+1,"pages":(count+2).div_ceil(8),
            "page":count/8,"signature":"b".repeat(64),"components":rows,
            "detail":{"key":"u.primary","page":0,"pages":1,"properties":[]},
            "added":{"key":"u.primary","type":pair["primary"],"slot":count+1,
                "companion":{"key":"u.data","type":pair["extra"],"slot":count+2}}});
        (before, q, state)
    }

    #[test]
    fn pair_grant_needs_two_matching_assembly_qualified_types_and_no_other_action() {
        for kind in ["Camera", "Light"] {
            let catalog = page(kind, 2);
            let q = request(&catalog, &catalog["items"][0]).unwrap();
            assert!(reviewed(&catalog, &q));
            assert!(owner(&source(), &q));
            for (path, change) in [
                (
                    "/items/0/urpPair/extra",
                    page(if kind == "Camera" { "Light" } else { "Camera" }, 2)["items"][0]
                        ["urpPair"]["extra"]
                        .clone(),
                ),
                (
                    "/items/0/urpPair/extra",
                    json!(format!(
                        "UnityEngine.Rendering.Universal.UniversalAdditional{kind}Data, ThirdParty"
                    )),
                ),
                ("/items/0/urpPair/version", json!(2)),
                ("/items/0/urpPair/count", json!(0)),
                ("/items/0/reason", json!("")),
                ("/items/0/urpPair/primary", json!("Other")),
                ("/items/0/urpPair/pipeline", json!("")),
                ("/items/0/urpPair/pipelineName", json!("bad\nname")),
            ] {
                let mut changed = catalog.clone();
                *changed.pointer_mut(path).unwrap() = change;
                assert!(request(&changed, &changed["items"][0]).is_none(), "{path}");
            }
            for field in ["prerequisite", "uiChild"] {
                let mut changed = catalog.clone();
                changed["items"][0][field] = json!({});
                assert!(!reviewed(&changed, &q));
            }
            let mut changed = catalog.clone();
            changed["items"][0]["urpPair"]["pipeline"] = json!("f".repeat(32));
            assert!(!reviewed(&changed, &q));
            let mut plain = q.clone();
            plain["op"] = json!("add");
            assert!(!reviewed(&catalog, &plain));
        }
    }

    #[test]
    fn pair_owner_expires_on_twin_selection_parent_protection_or_scene_changes() {
        let catalog = page("Camera", 2);
        let q = request(&catalog, &catalog["items"][0]).unwrap();
        for (path, value) in [
            ("/selection/id", json!("other")),
            ("/selection/prefab", json!(true)),
            ("/selection/name", json!("renamed")),
            ("/treeRevision", json!(8)),
            ("/playing", json!(true)),
            ("/activeScene", json!("Assets/Other.unity")),
            ("/sceneSet", json!("f".repeat(32))),
        ] {
            let mut changed = source();
            *changed.pointer_mut(path).unwrap() = value;
            assert!(!owner(&changed, &q), "{path}");
        }
        let mut blocked = source();
        blocked["selection"]["hierarchyIssue"] = json!("locked");
        assert!(!owner(&blocked, &q));
    }

    #[test]
    fn paired_receipts_bind_both_slots_even_at_an_eight_item_page_boundary() {
        for kind in ["Light", "Camera"] {
            for count in [1, 2, 6, 7, 8, 15, 16] {
                let (before, args, state) = receipt(kind, count);
                assert!(matches(&before, &args, &state), "{kind} {count}");
                assert!(!added::matches(&before, &args, &state));
                for (key, value) in [
                    ("/inspector/added/key", json!("u.data")),
                    ("/inspector/added/companion/key", json!("u.primary")),
                    ("/inspector/added/companion/key", json!("u.original")),
                    ("/inspector/added/companion/key", json!("other.data")),
                    ("/inspector/added/companion/slot", json!(count + 1)),
                    ("/inspector/added/companion/type", args["type"].clone()),
                    ("/inspector/count", json!(count + 3)),
                    ("/inspector/added/companion", Value::Null),
                    ("/selection/dirty", json!(false)),
                    ("/componentEdited", json!(false)),
                ] {
                    let mut changed = state.clone();
                    *changed.pointer_mut(key).unwrap() = value;
                    assert!(!matches(&before, &args, &changed), "{kind} {count}: {key}");
                }
                if (count + 1) % 8 != 0 {
                    let mut changed = state.clone();
                    changed["inspector"]["components"][(count % 8 + 1) as usize]["key"] =
                        json!("u.other");
                    assert!(!matches(&before, &args, &changed));
                }
            }
        }
    }
}
