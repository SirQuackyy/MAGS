//! Project layer masks are signed int32 on Unity's wire. Keep every bit,
//! including unnamed slots. A visible name is never an identity or a write.
use super::*;
mod collision;
mod picker;
pub(super) use collision::matches as matching_pair;
pub(super) use picker::picker;

pub(super) const KIND: &str = "LayerMask";

fn signed(value: &Value) -> Option<i32> {
    value.as_i64()?.try_into().ok()
}

fn table(row: &Value) -> Option<&[Value]> {
    let names = row["layerTable"].as_array()?;
    if names.len() != 32
        || !names.iter().all(|v| {
            v.as_str().is_some_and(|name| {
                name.trim() == name
                    && name.encode_utf16().count() <= 48
                    && !name.chars().any(char::is_control)
            })
        })
    {
        return None;
    }
    Some(names)
}

pub(super) fn current(row: &Value) -> Option<i32> {
    let path = row["path"].as_str()?;
    if !matches!(row["layerMaskEdit"].as_u64(), Some(1 | 2))
        || row["kind"] != "summary"
        || row["value"] != KIND
        || row["editable"] != false
        || row["depth"].as_u64() != Some(0)
        || row["unityDrawer"] == true
        || !row["numberEdit"].is_null()
        || !row["coordinateEdit"].is_null()
        || row["browseChildren"] == true
        || path.is_empty()
        || path.contains('.')
    {
        return None;
    }
    let [value] = row["displayValues"].as_array()?.as_slice() else {
        return None;
    };
    let mask = signed(value)?;
    match row["layerMaskEdit"].as_u64()? {
        1 if row.get("physicsOverride").is_none() => (),
        2 if collision::read(row, mask).is_some() => (),
        _ => return None,
    }
    let names = table(row)?;
    if !matches!(mask, 0 | -1) {
        // The old-peer preview and the new edit table must describe the same
        // bits, even when two project layers have identical display names.
        let visible = row["layerNames"].as_array()?;
        if !names
            .iter()
            .enumerate()
            .filter_map(|(bit, name)| ((mask as u32) & (1u32 << bit) != 0).then_some(name))
            .eq(visible.iter())
        {
            return None;
        }
    }
    Some(mask)
}

pub(super) fn input(value: i32) -> String {
    match value {
        0 => "None".to_owned(),
        -1 => "All".to_owned(),
        mask => (0..32)
            .filter(|bit| mask as u32 & (1u32 << bit) != 0)
            .map(|bit| bit.to_string())
            .collect::<Vec<_>>()
            .join(", "),
    }
}

pub(super) fn parse(raw: &str) -> Result<i32> {
    let text = raw.trim();
    ensure!(
        text.len() <= 160,
        "Enter layer numbers from 0 to 31, All or None."
    );
    if text.eq_ignore_ascii_case("none") {
        return Ok(0);
    }
    if text.eq_ignore_ascii_case("all") {
        return Ok(-1);
    }
    let mut result = 0u32;
    for part in text.split(',') {
        let token = part.trim();
        let bit = token
            .parse::<u32>()
            .ok()
            .filter(|bit| *bit < 32 && bit.to_string() == token)
            .ok_or_else(|| {
                anyhow::anyhow!("Use comma-separated layer numbers 0–31, All or None.")
            })?;
        ensure!(result & (1u32 << bit) == 0, "Layer {bit} is listed twice.");
        result |= 1u32 << bit;
    }
    Ok(result as i32)
}

#[derive(Clone, Copy)]
pub(super) enum Pick {
    None,
    All,
    Bit(usize),
}

pub(super) fn stage(typed: &str, pick: Pick) -> Option<String> {
    let mask = match pick {
        Pick::None => 0,
        Pick::All => -1,
        Pick::Bit(bit) if bit < 32 => parse(typed).ok()? ^ (1u32 << bit) as i32,
        Pick::Bit(_) => return None,
    };
    Some(input(mask))
}

pub(super) fn draft(key: &str, row: &Value) -> Option<Value> {
    let mask = current(row)?;
    if key.is_empty()
        || (row["physicsOverride"]["version"] == 2 && row["physicsOverride"]["key"] != key)
    {
        return None;
    }
    let mut d = json!({"key":key,"op":"edit","kind":KIND,"label":row["label"],"path":row["path"],
        "value":input(mask),"previousMask":mask,"layerTable":row["layerTable"]});
    if let Some(review) = row.get("physicsOverride") {
        d["physicsOverride"] = review.clone();
    }
    Some(d)
}

pub(super) fn valid_set(row: &Value, q: &Value) -> bool {
    current(row).is_some_and(|before| {
        q["kind"] == KIND
            && q["path"] == row["path"]
            && q["layerTable"] == row["layerTable"]
            && q.get("physicsOverride") == row.get("physicsOverride")
            && (row["physicsOverride"]["version"] != 2 || row["physicsOverride"]["key"] == q["key"])
            && (row.get("physicsOverride").is_none()
                || (q["op"] == "set" && q.as_object().is_some_and(|o| o.len() == 8)))
            && signed(&q["previousMask"]) == Some(before)
            && signed(&q["value"]).is_some_and(|after| after != before)
    })
}

pub(super) fn finish(panel: &Value, command: &Value, text: &str) -> Result<Value> {
    let stale =
        || anyhow::anyhow!("Layer list or mask changed. Cancel and refresh this component.");
    let detail = &panel["detail"];
    let key = command["key"].as_str().ok_or_else(stale)?;
    ensure!(
        detail["key"] == key && detail["nested"].is_null(),
        "Reopen the component."
    );
    let mut rows = detail["properties"]
        .as_array()
        .ok_or_else(stale)?
        .iter()
        .filter(|r| r["path"] == command["path"]);
    let row = rows.next().ok_or_else(stale)?;
    let original = draft(key, row).ok_or_else(stale)?;
    if rows.next().is_some()
        || !matching_pair(panel, row)
        || command.get("physicsOverride") != original.get("physicsOverride")
        || ["op", "kind", "value", "previousMask", "layerTable"]
            .iter()
            .any(|k| command[*k] != original[*k])
    {
        return Err(stale());
    }
    let value = parse(text)?;
    ensure!(
        command["previousMask"] != value,
        "Choose a different layer mask or cancel."
    );
    let mut result = json!({"op":"set","kind":KIND,"key":key,"path":row["path"],"value":value,
        "previousMask":row["displayValues"][0],"layerTable":row["layerTable"]});
    if let Some(review) = row.get("physicsOverride") {
        result["physicsOverride"] = review.clone();
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn field() -> Value {
        let mut names = vec![""; 32];
        names[0] = "Default";
        names[5] = "UI";
        json!({"kind":"summary","value":"LayerMask","depth":0,"editable":false,
            "path":"m_CullingMask","layerMaskEdit":1,"displayValues":[-2147483647],
            "layerNames":["Default",""],"layerTable":names})
    }

    #[test]
    fn every_project_slot_and_sign_bit_round_trips_as_an_ordinal() {
        for bit in 0..32 {
            for mask in [1u32 << bit, !(1u32 << bit), 0, u32::MAX] {
                assert_eq!(parse(&input(mask as i32)).unwrap() as u32, mask);
            }
        }
        assert_eq!(parse("0, 5, 31").unwrap(), i32::MIN | 33);
        assert_eq!(parse(" ALL ").unwrap(), -1);
        assert_eq!(stage("0, 31", Pick::Bit(5)).as_deref(), Some("0, 5, 31"));
        assert_eq!(stage("31", Pick::Bit(31)).as_deref(), Some("None"));
        assert_eq!(stage("2", Pick::None).as_deref(), Some("None"));
        assert_eq!(stage("None", Pick::All).as_deref(), Some("All"));
        assert!(stage("UI", Pick::Bit(3)).is_none());
        assert!(stage("0", Pick::Bit(32)).is_none());
        for invalid in [
            "Default", "", "UI, 7", "0, 00", "0, 0", "-1", "31,", "+7", "32", "1-2", "1.0",
        ] {
            assert!(parse(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn layer_edit_needs_an_explicit_grant_consistent_slot_names_and_a_top_level_field() {
        assert_eq!(current(&field()), Some(i32::MIN | 1));
        for (key, bad) in [
            ("path", json!("nested.mask")),
            ("depth", json!(1)),
            ("unityDrawer", json!(true)),
            ("displayValues", json!([2147483648_u64])),
            ("displayValues", json!([true])),
            ("layerMaskEdit", Value::Null),
            ("layerMaskEdit", json!(2)),
            ("layerTable", json!(vec![""; 31])),
            ("layerNames", json!(["Default", "Old"])),
            ("coordinateEdit", json!(KIND)),
            ("editable", json!(true)),
        ] {
            let mut row = field();
            row[key] = bad;
            assert!(draft("k", &row).is_none(), "{key}");
        }
        let mut row = field();
        row["layerTable"][4] = json!("New\nName");
        assert!(current(&row).is_none());
    }

    #[test]
    fn layer_review_preserves_unnamed_slots_and_rejects_late_remaps_or_replays() {
        let row = field();
        let panel = json!({"detail":{"key":"camera","properties":[row]}});
        let mut modal = draft("camera", &row).unwrap();
        assert_eq!(modal["value"], "0, 31");
        modal["label"] = json!("#2 · Culling Mask");
        let set = finish(&panel, &modal, "0, 5, 31").unwrap();
        assert!(valid_set(&row, &set));
        assert_eq!(set["value"], i32::MIN | 33);
        assert!(finish(&panel, &modal, "0,31").is_err());
        let mut renamed = panel.clone();
        renamed["detail"]["properties"][0]["layerTable"][5] = json!("World");
        assert!(finish(&renamed, &modal, "0,5,31").is_err());
        assert!(!valid_set(&renamed["detail"]["properties"][0], &set));
        let mut malformed = set.clone();
        malformed["value"] = json!(true);
        assert!(!valid_set(&row, &malformed));
        assert!(finish(
            &json!({"detail":{"key":"camera","properties":[row,row]}}),
            &modal,
            "None"
        )
        .is_err());
        assert!(finish(
            &json!({"detail":{"key":"camera","nested":{},"properties":[row]}}),
            &modal,
            "None"
        )
        .is_err());
    }
}
