//! A paged collection is normally read-only. Only a fresh offer on its own
//! script card can edit a value. The source row, typed slot and full array
//! digest stay pinned through the draft, dispatch and resulting page.
use super::ui_child::{clean, hash};
use super::*;
pub(super) const OP: &str = "setElement";
const SIZE: u64 = 12;

fn scalar(value: &Value) -> Option<f32> {
    let n = value.as_f64()?;
    let stored = n as f32;
    (stored.is_finite() && (stored != 0. || n == 0.)).then_some(stored)
}

fn supported(kind: &str, value: &Value) -> bool {
    match kind {
        "bool" => value.is_boolean(),
        "int" => value.as_i64().is_some_and(|n| i32::try_from(n).is_ok()),
        "float" => scalar(value).is_some(),
        "vector2" | "vector3" | "vector4" => value.as_array().is_some_and(|v| {
            v.len()
                == match kind {
                    "vector2" => 2,
                    "vector3" => 3,
                    _ => 4,
                }
                && v.iter().all(|n| scalar(n).is_some())
        }),
        _ => false,
    }
}

fn same(kind: &str, a: &Value, b: &Value) -> bool {
    match kind {
        "float" => scalar(a) == scalar(b),
        "vector2" | "vector3" | "vector4" => {
            a.as_array().zip(b.as_array()).is_some_and(|(a, b)| {
                a.len() == b.len() && a.iter().zip(b).all(|(x, y)| scalar(x) == scalar(y))
            })
        }
        _ => a == b,
    }
}

pub(super) fn request(data: &Value, index: usize) -> Option<Value> {
    let d = &data["detail"];
    let rows = d["properties"].as_array()?;
    let row = rows.get(index)?;
    let route = &d["nested"];
    let offer = &d["elementEdit"];
    let parent = clean(&offer["parent"], 480)?;
    let key = clean(&d["key"], 1024)?;
    let count = d["elementCount"].as_u64()?;
    let page = d["page"].as_u64()?;
    let start = page.checked_mul(SIZE)?;
    let absolute = start.checked_add(index as u64)?;
    let kind = offer["kind"].as_str()?;
    let mut cards = data["components"]
        .as_array()?
        .iter()
        .enumerate()
        .filter(|(_, c)| c["key"] == key);
    let (offset, card) = cards.next()?;
    let slot = ui::slot_number(data, offset)?;
    if cards.next().is_some()
        || card["missing"] != false
        || card["hidden"] != false
        || clean(&card["scriptAssembly"], 256).is_none()
        || card["prefabOrigin"] == "unresolved"
        || !data["browse"].is_null()
        || !d["fieldFind"].is_null()
        || d["truncated"] != false
        || !hash(&data["signature"], 64)
        || route["signature"] != data["signature"]
        || route.as_object()?.len() != 4
        || !route["trail"].as_array()?.is_empty()
        || route["sourcePage"].as_u64()? >= 80
        || route["index"].as_u64()? >= SIZE
        || offer.as_object()?.len() != 7
        || offer["version"] != 1
        || offer["key"] != key
        || offer["slot"] != slot
        || offer["count"] != count
        || !hash(&offer["digest"], 64)
        || parent.contains(['.', '[', ']'])
        || d["parentPath"] != parent
        || !(1..=256).contains(&count)
        || d["pages"] != count.div_ceil(SIZE)
        || absolute >= count
        || rows.len() as u64 != (count - start).min(SIZE)
        || row["elementIndex"] != absolute
        || row["path"] != format!("{parent}.Array.data[{absolute}]")
        || row["editable"] != false
        || row["kind"] != kind
        || row["browseChildren"] == true
        || row["unityDrawer"] == true
        || row["prefabOrigin"] == "unresolved"
        || !supported(kind, &row["value"])
        || rows
            .iter()
            .filter(|r| r["path"] == row["path"] || r["elementIndex"] == absolute)
            .count()
            != 1
    {
        return None;
    }
    let mut command = json!({"op":OP,"key":key,"kind":kind,"path":row["path"],"value":row["value"],
        "signature":data["signature"],"page":data["page"],"propertyPage":page,"nested":route,
        "elementIndex":absolute,"elementEdit":offer});
    if let Some(old) = row["value"].as_bool() {
        command["value"] = json!(!old);
    } else {
        command["op"] = json!("edit");
        command["label"] = json!(format!("#{slot} · [{absolute}] · {parent}"));
    }
    Some(command)
}

fn offset(q: &Value) -> Option<usize> {
    Some((q["elementIndex"].as_u64()? % SIZE) as usize)
}

// Reconstruct an allowlisted command from the current card. Only the new
// typed value is supplied by the draft. No stale page may be substituted.
pub(super) fn valid(data: &Value, q: &Value) -> bool {
    let Some(mut current) = offset(q).and_then(|i| request(data, i)) else {
        return false;
    };
    if current["op"] == "edit" {
        let kind = current["kind"].as_str().unwrap_or_default();
        if !supported(kind, &q["value"]) || same(kind, &current["value"], &q["value"]) {
            return false;
        }
        current["op"] = json!(OP);
        current.as_object_mut().unwrap().remove("label");
        current["value"] = q["value"].clone();
    }
    current == *q
}

pub(super) fn matches(before: &Value, args: &Value, state: &Value) -> bool {
    let Some(index) = offset(args) else {
        return false;
    };
    let mut command = args.clone();
    let Some(map) = command.as_object_mut() else {
        return false;
    };
    for k in ["action", "revision", "editorEpoch", "id"] {
        map.remove(k);
    }
    let after = &state["inspector"];
    if !valid(before, &command)
        || state["componentEdited"] != true
        || state["playing"] != false
        || state["dirty"] != true
        || state["selection"]["dirty"] != true
        || state["selection"]["id"] != args["id"]
        || !state["selectionGroup"].is_null()
        || !state["inspectorError"].is_null()
        || !state["catalog"].is_null()
        || clean(&state["inspectorStamp"], 1024).is_none()
        || state["revision"]
            .as_u64()
            .zip(args["revision"].as_u64())
            .is_none_or(|(new, old)| new <= old)
        || after["signature"] == before["signature"]
        || after["count"] != before["count"]
        || !after["focusSlot"].is_null()
        || !after["added"].is_null()
    {
        return false;
    }
    let Some(mut next) = request(after, index) else {
        return false;
    };
    let kind = args["kind"].as_str().unwrap_or_default();
    if next["elementEdit"]["digest"] == args["elementEdit"]["digest"]
        || !same(
            kind,
            &after["detail"]["properties"][index]["value"],
            &args["value"],
        )
    {
        return false;
    }
    // The revision and the collection digest advance. Every other part of
    // the reviewed location and every visible sibling must remain identical.
    next.as_object_mut().unwrap().remove("label");
    next["op"] = json!(OP);
    next["value"] = args["value"].clone();
    next["elementEdit"]["digest"] = args["elementEdit"]["digest"].clone();
    next["signature"] = args["signature"].clone();
    next["nested"]["signature"] = args["signature"].clone();
    next == command
        && before["detail"]["properties"]
            .as_array()
            .is_some_and(|rows| {
                rows.iter()
                    .enumerate()
                    .all(|(i, v)| i == index || *v == after["detail"]["properties"][i])
            })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(kind: &str, value: Value) -> Value {
        let key = "E.19";
        json!({"page":1, "count":10, "pages":2, "signature":"a".repeat(64),
            "components":[
              {"key":"E.18","name":"Waypoints","type":"Waypoints","hidden":false,"missing":false,"scriptAssembly":"Game"},
              {"key":key,"name":"Waypoints","type":"Waypoints","hidden":false,"missing":false,"scriptAssembly":"Game"}],
            "detail":{"key":key,"page":1,"pages":2,"truncated":false,"parentPath":"points","elementCount":14,
             "nested":{"signature":"a".repeat(64),"index":2,"sourcePage":3,"trail":[]},
             "elementEdit":{"version":1,"parent":"points","slot":10,"count":14,"kind":kind,"digest":"b".repeat(64),"key":key},
             "properties":[
                {"path":"points.Array.data[12]","elementIndex":12,"editable":false,"kind":kind,"value":value},
                {"path":"points.Array.data[13]","elementIndex":13,"editable":false,"kind":kind,"value":value}]}})
    }

    fn command(data: &Value, value: Value) -> Value {
        let mut q = request(data, 1).unwrap();
        if q["op"] == "edit" {
            q["value"] = value;
            q["op"] = json!(OP);
            q.as_object_mut().unwrap().remove("label");
        }
        q
    }

    fn reply(data: &Value, q: &Value) -> Value {
        let mut after = data.clone();
        after["signature"] = json!("c".repeat(64));
        after["detail"]["nested"]["signature"] = after["signature"].clone();
        after["detail"]["elementEdit"]["digest"] = json!("d".repeat(64));
        after["detail"]["properties"][1]["value"] = q["value"].clone();
        json!({"playing":false,"revision":42,"dirty":true,"selection":{"id":"S","dirty":true},
               "inspectorStamp":"new","componentEdited":true,"inspector":after})
    }

    #[test]
    fn editor_types_stay_on_the_second_twin_and_second_page() {
        for (kind, before, after) in [
            ("int", json!(-9), json!(i32::MAX)),
            ("bool", json!(true), json!(false)),
            ("float", json!(0.1), json!(0.375)),
            ("vector2", json!([0, 2]), json!([-1, 0])),
            ("vector3", json!([0, 1, 2]), json!([-1, 2, 5])),
            ("vector4", json!([0, 1, 2, 3]), json!([1, 2, 3, 4])),
        ] {
            let data = page(kind, before);
            let mut q = command(&data, after);
            assert!(valid(&data, &q), "{kind}");
            assert_eq!(q["elementEdit"]["slot"], 10);
            assert_eq!(q["elementIndex"], 13);
            assert_eq!(q["key"], "E.19");
            assert_eq!(q["nested"]["sourcePage"], 3);
            q["revision"] = json!(41);
            q["id"] = json!("S");
            assert!(matches(&data, &q, &reply(&data, &q)), "{kind}");
        }
    }

    #[test]
    fn unknown_peers_malformed_arrays_and_drawers_remain_read_only() {
        let data = page("int", json!(9));
        for (at, value) in [
            ("/detail/elementEdit", Value::Null),
            ("/detail/elementEdit/version", json!(2)),
            ("/detail/elementEdit/key", json!("E.18")),
            ("/detail/elementEdit/slot", json!(9)),
            ("/detail/elementEdit/count", json!(13)),
            ("/detail/elementEdit/digest", json!("oops")),
            ("/detail/parentPath", json!("nested.points")),
            ("/detail/nested/trail", json!([0])),
            ("/detail/nested/index", json!(12)),
            ("/detail/nested/signature", json!("c".repeat(64))),
            ("/detail/page", json!(0)),
            ("/detail/properties/0/elementIndex", json!(13)),
            ("/detail/properties/1/path", json!("points.Array.data[12]")),
            ("/components/1/missing", json!(true)),
            ("/components/0/key", json!("E.19")),
            ("/components/1/scriptAssembly", Value::Null),
            ("/page", json!(0)),
        ] {
            let mut bad = data.clone();
            *bad.pointer_mut(at).unwrap() = value;
            assert!(request(&bad, 1).is_none(), "{at}");
        }
        let mut drawer = data.clone();
        drawer["detail"]["properties"][1]["unityDrawer"] = json!(true);
        assert!(request(&drawer, 1).is_none());
        for kind in [
            "enum",
            "color",
            "reference",
            "string",
            "gradient",
            "summary",
            "NativeInt",
        ] {
            assert!(request(&page(kind, json!(9)), 1).is_none());
        }
    }

    #[test]
    fn canonical_draft_rejects_redirected_fields_and_a_reordered_array() {
        let data = page("int", json!(7));
        let q = command(&data, json!(8));
        for (key, value) in [
            ("key", json!("E.18")),
            ("op", json!("set")),
            ("action", json!("inspect")),
            ("path", json!("points.Array.data[12]")),
            ("value", json!(7)),
            ("value", json!(1.25)),
            ("value", json!(u32::MAX)),
            ("kind", json!("float")),
            ("elementIndex", json!(12)),
            ("propertyPage", json!(2)),
            ("page", json!(0)),
            ("signature", json!("f".repeat(64))),
            ("id", json!("other")),
            ("fieldFind", json!({})),
            ("editorEpoch", json!("other")),
        ] {
            let mut bad = q.clone();
            bad[key] = value;
            assert!(!valid(&data, &bad), "{key}");
        }
        let mut stale = data.clone();
        stale["detail"]["elementEdit"]["digest"] = json!("c".repeat(64));
        assert!(!valid(&stale, &q));
        let v = page("vector3", json!([1, 2, 3]));
        for n in [
            json!([1, 2]),
            json!([1, 2, 3, 4]),
            json!([1, 2, 1e80]),
            json!([1, 2, 1e-90]),
        ] {
            assert!(!valid(&v, &command(&v, n)));
        }
    }

    #[test]
    fn fresh_receipt_is_bound_to_value_slot_siblings_and_both_revisions() {
        let data = page("float", json!(2.0));
        let mut q = command(&data, json!(0.1_f32));
        q["revision"] = json!(41);
        q["id"] = json!("S");
        let mut state = reply(&data, &q);
        state["inspector"]["detail"]["properties"][1]["value"] = json!(0.1);
        assert!(matches(&data, &q, &state));
        for (at, value) in [
            ("/selection/id", json!("twin")),
            ("/revision", json!(41)),
            ("/playing", json!(true)),
            ("/componentEdited", json!(false)),
            ("/selection/dirty", json!(false)),
            ("/inspector/page", json!(0)),
            (
                "/inspector/detail/elementEdit/digest",
                json!("b".repeat(64)),
            ),
            ("/inspector/detail/elementEdit/key", json!("E.18")),
            ("/inspector/detail/nested/index", json!(3)),
            ("/inspector/detail/properties/0/value", json!(3)),
            ("/inspector/detail/properties/1/value", json!(0.1001)),
        ] {
            let mut bad = state.clone();
            *bad.pointer_mut(at).unwrap() = value;
            assert!(!matches(&data, &q, &bad), "{at}");
        }
    }
}
