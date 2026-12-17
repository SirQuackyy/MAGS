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

// A prefab comparison is its own grant. Never derive the source mask from
// the instance's layerNames list or replace an unrecognized slot by zero.
pub(super) fn prefab_values(row: &Value) -> Option<(String, String)> {
    let before = current(row)?;
    let names = table(row)?;
    let preview = &row["revert"];
    let [value] = preview["value"].as_array()?.as_slice() else {
        return None;
    };
    let after = signed(value)?;
    let review = &preview["layerReview"];
    if row["layerMaskEdit"] != 1
        || review.as_object()?.len() != 4
        || review["version"] != 1
        || signed(&review["previousMask"])? != before
        || signed(&review["sourceMask"])? != after
        || review["layerTable"] != row["layerTable"]
    {
        return None;
    }
    let describe = |mask: i32| {
        let bits = mask as u32;
        let labels = match mask {
            -1 | 0 => input(mask),
            _ => slot_labels(names, bits),
        };
        format!("0x{bits:08X} · {labels}")
    };
    Some((describe(before), describe(after)))
}

fn slot_labels(names: &[Value], bits: u32) -> String {
    names
        .iter()
        .enumerate()
        .filter(|(bit, _)| bits & (1u32 << bit) != 0)
        .map(|(bit, name)| {
            let label = name.as_str().filter(|s| !s.is_empty()).unwrap_or("Unnamed");
            format!("{bit} {label}")
        })
        .collect::<Vec<_>>()
        .join(", ")
}

// Show exactly which slots will change without requiring an artist to compare
// two long, sometimes almost identical lists. Never resolve names to indices.
pub(super) fn change_lines(review: &Value) -> Option<[Option<String>; 2]> {
    let names = table(review)?;
    let before = signed(&review["previousMask"])? as u32;
    let after = signed(&review["sourceMask"])? as u32;
    let line = |label: &str, bits: u32| {
        (bits != 0).then(|| {
            format!(
                "{label} {}  ·  {}",
                bits.count_ones(),
                slot_labels(names, bits)
            )
        })
    };
    Some([
        line("Enable", after & !before),
        line("Disable", before & !after),
    ])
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
    Group(usize, u32),
}

pub(super) fn stage(typed: &str, pick: Pick) -> Option<String> {
    let mask = match pick {
        Pick::None => 0,
        Pick::All => -1,
        Pick::Bit(bit) if bit < 32 => parse(typed).ok()? ^ (1u32 << bit) as i32,
        Pick::Bit(_) | Pick::Group(..) => return None,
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

    fn comparison(source: i32) -> Value {
        let mut row = field();
        row["revert"] = json!({"value":[source],"layerReview":{"version":1,
            "layerTable":row["layerTable"],"previousMask":i32::MIN | 1,"sourceMask":source}});
        row
    }

    #[test]
    fn prefab_masks_show_distinct_named_unnamed_and_high_bits_on_each_side() {
        let mut sample = comparison(33);
        let (before, after) = prefab_values(&sample).unwrap();
        assert_eq!(before, "0x80000001 · 0 Default, 31 Unnamed");
        assert_eq!(after, "0x00000021 · 0 Default, 5 UI");
        sample["layerTable"][5] = json!("Default");
        sample["revert"]["layerReview"]["layerTable"][5] = json!("Default");
        assert_eq!(
            prefab_values(&sample).unwrap().1,
            "0x00000021 · 0 Default, 5 Default"
        );
        for (value, label) in [(0, "0x00000000 · None"), (-1, "0xFFFFFFFF · All")] {
            assert_eq!(prefab_values(&comparison(value)).unwrap().1, label);
        }
    }

    #[test]
    fn prefab_review_highlights_just_the_changed_slots_in_the_direction_of_revert() {
        let row = comparison(33);
        assert_eq!(
            change_lines(&row["revert"]["layerReview"]),
            Some([
                Some("Enable 1  ·  5 UI".into()),
                Some("Disable 1  ·  31 Unnamed".into())
            ])
        );
        let row = comparison(1);
        assert_eq!(
            change_lines(&row["revert"]["layerReview"]),
            Some([None, Some("Disable 1  ·  31 Unnamed".into())])
        );
        assert_eq!(change_lines(&Value::Null), None);
    }

    #[test]
    fn prefab_layer_comparison_refuses_legacy_changed_and_cross_kind_data() {
        for (path, replacement) in [
            ("/layerTable/12", json!("Water")),
            ("/layerNames/1", json!("Other")),
            ("/displayValues/0", json!(0)),
            ("/layerMaskEdit", json!(2)),
            ("/revert/layerReview", Value::Null),
            ("/revert/layerReview/version", json!(2)),
            ("/revert/layerReview/sourceMask", json!(-1)),
            ("/revert/layerReview/previousMask", json!(true)),
            ("/revert/layerReview/layerTable/3", json!("Changed")),
            ("/revert/value", json!([0, 1])),
            ("/revert/value", json!(0)),
            ("/revert/value/0", json!(2147483648_u64)),
        ] {
            let mut row = comparison(0);
            *row.pointer_mut(path).unwrap() = replacement;
            assert!(prefab_values(&row).is_none(), "{path}");
        }
        let mut row = comparison(0);
        row["physicsOverride"] = json!({"version":1,"include":1,"exclude":0});
        assert!(prefab_values(&row).is_none());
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
