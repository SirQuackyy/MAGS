//! A RectTransform owns a different object. This offer can create only one
//! empty UI child. Any later component add needs a new, child-owned review.
use super::*;

pub(super) const OP: &str = "createUiChild";
const RECT: &str = "UnityEngine.RectTransform";

pub(super) fn clean(v: &Value, max: usize) -> Option<&str> {
    v.as_str().filter(|s| {
        !s.trim().is_empty() && s.encode_utf16().count() <= max && !s.chars().any(char::is_control)
    })
}

pub(super) fn hash(v: &Value, size: usize) -> bool {
    v.as_str().is_some_and(|s| {
        s.len() == size
            && s.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn purpose(ty: &Value) -> Option<&str> {
    let (class, assembly) = clean(ty, 1024)?.split_once(',')?;
    (!class.is_empty() && class.encode_utf16().count() <= 96 && !assembly.trim().is_empty())
        .then_some(class)
}

pub(super) fn request(catalog: &Value, item: &Value) -> Option<Value> {
    let ty = &item["type"];
    let class = purpose(ty)?;
    let offer = &item["uiChild"];
    let name = clean(&offer["name"], 96)?;
    let scene = clean(&offer["scene"], 768)?;
    let query = catalog["query"].as_str()?;
    let page = catalog["page"].as_u64()?;
    let rows = catalog["items"].as_array()?;
    if offer.as_object()?.len() != 9
        || offer["version"] != 1
        || offer["forType"] != *ty
        || clean(&offer["parent"], 256).is_none()
        || clean(&offer["parentName"], 256).is_none()
        || !scene.starts_with("Assets/")
        || !scene.ends_with(".unity")
        || !name.starts_with("UI Element")
        || offer["layer"].as_u64()? >= 32
        || offer["count"].as_u64()? >= 2048
        || !hash(&offer["transform"], 64)
        || item.get("prerequisite").is_some()
        || item.get("urpPair").is_some()
        || item.get("audioPair").is_some()
        || item.get("particlePair").is_some()
        || clean(&item["name"], 256).is_none()
        || clean(&item["reason"], 512).is_none()
        || query.encode_utf16().count() > 96
        || query.chars().any(char::is_control)
        || page >= catalog["pages"].as_u64()?
        || !hash(&catalog["signature"], 64)
        || !hash(&catalog["sceneSet"], 32)
        || catalog["treeRevision"].as_u64()? == 0
        || rows.len() > 8
        || rows.iter().filter(|r| r["type"] == *ty).count() != 1
        || !rows.contains(item)
        || class == "UnityEngine.Transform"
    {
        return None;
    }
    Some(
        json!({"op":OP, "label":item["name"], "type":ty, "uiChild":offer,
        "query":query, "page":page, "signature":catalog["signature"],
        "treeRevision":catalog["treeRevision"], "sceneSet":catalog["sceneSet"]}),
    )
}

pub(super) fn reviewed(catalog: &Value, q: &Value) -> bool {
    catalog["items"].as_array().is_some_and(|rows| {
        rows.iter()
            .any(|item| item["type"] == q["type"] && request(catalog, item).as_ref() == Some(q))
    })
}

pub(super) fn owner(state: &Value, q: &Value) -> bool {
    let parent = &state["selection"];
    let source = &q["uiChild"];
    state["playing"] == false
        && state["selectionGroup"].is_null()
        && parent["prefab"] == false
        && parent["hierarchyIssue"].is_null()
        && parent["id"] == source["parent"]
        && parent["name"] == source["parentName"]
        && parent["scene"] == source["scene"]
        && state["activeScene"] == source["scene"]
        && state["treeRevision"] == q["treeRevision"]
        && state["sceneSet"] == q["sceneSet"]
}

pub(super) fn receipt(before: &Value, args: &Value, state: &Value) -> bool {
    let selection = &state["selection"];
    let child = &state["uiChildCreated"];
    let page = &state["inspector"];
    let items = &page["components"];
    let next = &state["catalog"];
    let Some(class) = purpose(&args["type"]) else {
        return false;
    };
    let allowed = if class == RECT {
        next.is_null()
    } else {
        next["page"] == 0
            && next["signature"] == page["signature"]
            && next["query"] == class
            && next["items"][0]["type"] == args["type"]
            && next["items"][0]["name"] == args["label"]
            && next["items"].as_array().is_some_and(|rows| {
                rows.len() <= 8 && rows.iter().filter(|r| r["type"] == args["type"]).count() == 1
            })
    };
    let advanced = |key: &str| {
        state[key]
            .as_u64()
            .zip(before[key].as_u64())
            .is_some_and(|(a, b)| a > b)
    };
    allowed
        && owner(before, args)
        && args["revision"] == before["revision"]
        && before["epoch"] == state["epoch"]
        && state["activeScene"] == before["activeScene"]
        && advanced("revision")
        && advanced("treeRevision")
        && state["componentEdited"] == true
        && state["componentInspector"] == 1
        && state["playing"] == false
        && state["dirty"] == true
        && state["selectionGroup"].is_null()
        && state["inspectorError"].is_null()
        && clean(&state["inspectorStamp"], 128).is_some()
        && child["parent"] == args["id"]
        && args["id"] == args["uiChild"]["parent"]
        && child["child"] == selection["id"]
        && selection["id"] != args["id"]
        && clean(&selection["id"], 256).is_some()
        && selection["name"] == args["uiChild"]["name"]
        && selection["parent"] == args["id"]
        && selection["scene"] == args["uiChild"]["scene"]
        && selection["prefab"] == false
        && selection["dirty"] == true
        && selection["hierarchyIssue"].is_null()
        && child["type"] == args["type"]
        && child["key"] == items[0]["key"]
        && clean(&child["key"], 1024).is_some()
        && hash(&page["signature"], 64)
        && page["signature"] != args["signature"]
        && page["page"] == 0
        && page["pages"] == 1
        && page["count"] == 1
        && page["detail"].is_null()
        && page["browse"].is_null()
        && items.as_array().is_some_and(|rows| rows.len() == 1)
        && items[0]["type"] == RECT
        && items[0]["hidden"] == false
        && items[0]["missing"] == false
        && items[0]["removable"] == false
        && items[0]["toggleable"] == false
}

#[cfg(test)]
mod tests {
    use super::*;
    const CANVAS: &str = "UnityEngine.Canvas, UnityEngine.UIModule";
    const SCENE: &str = "Assets/Board.unity";

    fn origin() -> Value {
        json!({"epoch":"unity", "revision":12, "treeRevision":20, "playing":false,
            "activeScene":SCENE, "sceneSet":"b".repeat(32), "componentInspector":1,
            "selection":{"id":"parent","name":"Board","scene":SCENE,"prefab":false}})
    }
    fn catalog() -> Value {
        json!({"page":1,"pages":3,"query":"can","signature":"a".repeat(64),
            "treeRevision":20,"sceneSet":"b".repeat(32),
            "items":[{"type":CANVAS,"name":"Canvas","reason":"Needs RectTransform.",
                "uiChild":{"version":1,"parent":"parent","parentName":"Board","scene":SCENE,
                    "name":"UI Element (1)","layer":5,"count":1,"transform":"c".repeat(64),"forType":CANVAS}}]})
    }
    fn response() -> Value {
        json!({"epoch":"unity","revision":14,"activeScene":SCENE,"treeRevision":21,
            "componentInspector":1,"componentEdited":true,"playing":false,"dirty":true,
            "selection":{"id":"child","parent":"parent","name":"UI Element (1)","scene":SCENE,
                "dirty":true, "prefab":false},
            "uiChildCreated":{"parent":"parent","child":"child","type":CANVAS,"key":"rect"},
            "inspectorStamp":"new",
            "inspector":{"page":0,"pages":1,"count":1,"signature":"d".repeat(64),"components":[
                {"key":"rect","type":RECT,"hidden":false,"missing":false,"toggleable":false,"removable":false}]},
            "catalog":{"page":0,"pages":1,"query":"UnityEngine.Canvas","signature":"d".repeat(64),
                "items":[{"name":"Canvas","type":CANVAS,"reason":""}]}})
    }

    #[test]
    fn stale_catalog_dependencies_never_become_parent_add_or_redirects() {
        let page = catalog();
        let q = request(&page, &page["items"][0]).unwrap();
        assert_eq!(q["op"], OP);
        assert!(reviewed(&page, &q));
        for (path, v) in [
            ("/items/0/uiChild", Value::Null),
            ("/items/0/uiChild/version", json!(2)),
            ("/items/0/uiChild/parent", json!("twin")),
            ("/items/0/uiChild/forType", json!("Other.Type, Sample")),
            ("/items/0/uiChild/name", json!("UI Element (2)")),
            ("/items/0/uiChild/transform", json!("e".repeat(64))),
            ("/items/0/uiChild/layer", json!(32)),
            ("/items/0/reason", json!("")),
            ("/signature", json!("f".repeat(64))),
            ("/sceneSet", json!("a".repeat(32))),
            ("/treeRevision", json!(21)),
            ("/page", json!(0)),
            ("/query", json!("Canvas")),
        ] {
            let mut changed = page.clone();
            *changed.pointer_mut(path).unwrap() = v;
            assert!(!reviewed(&changed, &q), "{path}");
        }
        let mut other = page.clone();
        other["items"][0]["prerequisite"] = json!("UnityEngine.Rigidbody, Assembly");
        assert!(request(&other, &other["items"][0]).is_none());
        other["items"] = json!([page["items"][0], page["items"][0]]);
        assert!(!reviewed(&other, &q));
        let mut injected = q.clone();
        injected["id"] = json!("twin");
        assert!(!reviewed(&page, &injected));
    }

    #[test]
    fn child_approval_expires_on_parent_scene_or_visibility_change() {
        let page = catalog();
        let q = request(&page, &page["items"][0]).unwrap();
        assert!(owner(&origin(), &q));
        for (path, v) in [
            ("/selection/id", json!("other")),
            ("/selection/name", json!("Renamed")),
            ("/selection/scene", json!("Assets/Other.unity")),
            ("/selection/prefab", json!(true)),
            ("/activeScene", json!("Assets/Other.unity")),
            ("/playing", json!(true)),
            ("/treeRevision", json!(21)),
            ("/sceneSet", json!("e".repeat(32))),
        ] {
            let mut state = origin();
            *state.pointer_mut(path).unwrap() = v;
            assert!(!owner(&state, &q), "{path}");
        }
        let mut state = origin();
        state["selection"]["hierarchyIssue"] = json!("locked");
        assert!(!owner(&state, &q));
    }

    #[test]
    fn only_the_acknowledged_empty_child_can_receive_the_separate_component_search() {
        let page = catalog();
        let mut q = request(&page, &page["items"][0]).unwrap();
        q["revision"] = json!(12);
        q["id"] = json!("parent");
        assert!(receipt(&origin(), &q, &response()));
        for (path, v) in [
            ("/epoch", json!("replacement")),
            ("/revision", json!(12)),
            ("/treeRevision", json!(20)),
            ("/componentEdited", json!(false)),
            ("/dirty", json!(false)),
            ("/selection/id", json!("twin")),
            ("/selection/parent", json!("other")),
            ("/selection/name", json!("UI Element")),
            ("/uiChildCreated/key", json!("changed")),
            ("/uiChildCreated/type", json!("other")),
            ("/inspector/count", json!(2)),
            (
                "/inspector/components/0/type",
                json!("UnityEngine.Transform"),
            ),
            ("/inspector/components/0/hidden", json!(true)),
            ("/catalog/query", json!("Canvas")),
            ("/catalog/items/0/type", json!("UnityEngine.Canvas, Other")),
            ("/catalog/signature", json!("a".repeat(64))),
        ] {
            let mut state = response();
            *state.pointer_mut(path).unwrap() = v;
            assert!(!receipt(&origin(), &q, &state), "{path}");
        }
        q["type"] = json!("UnityEngine.RectTransform, UnityEngine.CoreModule");
        q["uiChild"]["forType"] = q["type"].clone();
        let mut state = response();
        state["uiChildCreated"]["type"] = q["type"].clone();
        assert!(!receipt(&origin(), &q, &state));
        state["catalog"] = Value::Null;
        assert!(receipt(&origin(), &q, &state));
    }
}
