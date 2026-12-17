//! Rendering layer membership is an unsigned sparse rendering-layer table. It must
//! stay distinct from GameObject culling layers even if the names coincide.
use super::*;

pub(super) const KIND: &str = "RenderingLayerMask";

pub(super) fn mapping(offer: &Value) -> Option<flags::Mapping<'_>> {
    let count = match offer.get("scriptField") {
        None => 3,
        Some(item) => {
            let path = item.as_str()?;
            if path.is_empty()
                || path == "m_RenderingLayerMask"
                || path.contains('.')
                || path.encode_utf16().count() > 512
                || path.chars().any(char::is_control)
            {
                return None;
            }
            4
        }
    };
    if offer.as_object()?.len() != count || offer["version"] != 1 {
        return None;
    }
    let before = u32::try_from(offer["mask"].as_u64()?).ok()?;
    let slots = offer["slots"].as_array()?;
    if slots.len() != 32 {
        return None;
    }
    let mut named = 0u32;
    for (bit, item) in slots.iter().enumerate() {
        let name = item.as_str()?;
        if name.encode_utf16().count() > 96 || name.chars().any(char::is_control) {
            return None;
        }
        if !name.trim().is_empty() {
            named |= 1u32 << bit;
        }
    }
    (named != 0).then_some(flags::Mapping {
        before,
        named,
        slots,
        groups: &[],
    })
}

pub(super) fn current(row: &Value) -> Option<flags::Mapping<'_>> {
    let offer = &row["renderingMaskPreview"];
    let owner = match offer.get("scriptField") {
        Some(path) => row["path"] == *path && row["value"] == KIND,
        None => row["path"] == "m_RenderingLayerMask",
    };
    if !owner
        || row["renderingMaskEdit"] != 1
        || row["depth"] != 0
        || row["unityDrawer"] == true
        || row["browseChildren"] == true
        || [
            "flagEdit",
            "enumChoice",
            "options",
            "revert",
            "referenceStatus",
            "targetId",
        ]
        .iter()
        .any(|k| row.get(*k).is_some())
    {
        return None;
    }
    let table = mapping(offer)?;
    (ui::renderer_bits(row) == Some(table.before)).then_some(table)
}

pub(super) fn draft(key: &str, row: &Value) -> Option<Value> {
    let table = current(row)?;
    (!key.is_empty()).then(||json!({"op":"edit","key":key,"path":row["path"],"kind":KIND,"label":row["label"],
        "value":layers::input((table.before&table.named) as i32),"renderingReview":row["renderingMaskPreview"]}))
}

pub(super) fn valid_set(row: &Value, q: &Value) -> bool {
    let Some(table) = current(row) else {
        return false;
    };
    let Some(value) = q["value"].as_u64().and_then(|v| u32::try_from(v).ok()) else {
        return false;
    };
    let changes = table.before ^ value;
    changes != 0
        && changes & !table.named == 0
        && q["op"] == "set"
        && q["kind"] == KIND
        && q["path"] == row["path"]
        && q["renderingReview"] == row["renderingMaskPreview"]
        && q.as_object()
            .is_some_and(|o| o.len() == 6 && q["key"].is_string())
}

pub(super) fn finish(data: &Value, command: &Value, raw: &str) -> Result<Value> {
    let stale = || anyhow::anyhow!("Rendering layers changed. Cancel and refresh this component.");
    let key = command["key"].as_str().ok_or_else(stale)?;
    let detail = &data["detail"];
    ensure!(
        detail["key"] == key
            && detail["nested"].is_null()
            && data["page"].is_u64()
            && detail["page"].is_u64(),
        stale()
    );
    let mut rows = detail["properties"]
        .as_array()
        .ok_or_else(stale)?
        .iter()
        .filter(|p| p["path"] == command["path"]);
    let row = rows.next().ok_or_else(stale)?;
    let original = draft(key, row).ok_or_else(stale)?;
    ensure!(
        rows.next().is_none()
            && ["op", "kind", "value", "renderingReview"]
                .iter()
                .all(|k| command[*k] == original[*k]),
        stale()
    );
    let table = current(row).ok_or_else(stale)?;
    let next = table
        .parse(raw)
        .map_err(|_| anyhow::anyhow!("Use only named rendering layer numbers, All or None."))?;
    ensure!(
        next != table.before,
        "Select a different rendering layer or cancel."
    );
    Ok(json!({"op":"set","key":key,"path":row["path"],"kind":KIND,
        "renderingReview":row["renderingMaskPreview"],"value":next}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Value {
        let mut slots = vec![""; 32];
        slots[0] = "Main";
        slots[5] = "Rim";
        slots[13] = "Rim";
        json!({"path":"m_RenderingLayerMask","depth":0,"kind":"summary","editable":false,"value":"2147483649",
            "renderingMaskPreview":{"version":1,"mask":0x80000001u32,"slots":slots},"renderingMaskEdit":1})
    }
    fn page(row: &Value) -> Value {
        json!({"page":0,"detail":{"key":"r","page":2,"properties":[row]}})
    }

    #[test]
    fn unsigned_sparse_rendering_layers_preserve_unnamed_bits_and_distinct_duplicate_names() {
        let row = fixture();
        let data = page(&row);
        let d = draft("r", &row).unwrap();
        assert_eq!(d["value"], "0");
        let table = mapping(&d["renderingReview"]).unwrap();
        assert_eq!(
            table.stage("0", layers::Pick::Bit(5)).as_deref(),
            Some("0, 5")
        );
        assert_eq!(table.stage("0", layers::Pick::Bit(31)), None);
        for (text, bits) in [
            ("None", 0x80000000u32),
            ("5", 0x80000020),
            ("13", 0x80002000),
            ("All", 0x80002021),
        ] {
            let result = finish(&data, &d, text).unwrap();
            assert_eq!(result["value"], bits);
            assert!(valid_set(&row, &result));
        }
        for text in ["0", "31", "1", "0,5,5", "Rim", "-1"] {
            assert!(finish(&data, &d, text).is_err());
        }
    }

    #[test]
    fn a_script_field_never_reuses_an_equal_mask_from_a_sibling_or_hidden_group() {
        let mut row = fixture();
        row["path"] = json!("effects");
        row["value"] = json!(KIND);
        assert!(draft("r", &row).is_none());
        row["renderingMaskPreview"]["scriptField"] = json!("effects");
        let d = draft("r", &row).unwrap();
        let q = finish(&page(&row), &d, "5").unwrap();
        assert!(valid_set(&row, &q));
        for path in [
            "",
            "m_RenderingLayerMask",
            "group.effects",
            "effects.Array.data[0]",
            "effects\n",
        ] {
            let mut other = row.clone();
            other["path"] = json!(path);
            other["renderingMaskPreview"]["scriptField"] = json!(path);
            assert!(draft("r", &other).is_none());
        }
        let mut other = row.clone();
        other["path"] = json!("lighting");
        assert!(draft("r", &other).is_none());
        other["renderingMaskPreview"]["scriptField"] = json!("lighting");
        assert!(draft("r", &other).is_some());
        assert!(!valid_set(&other, &q));
        let mut crossed = q.clone();
        crossed["path"] = json!("lighting");
        assert!(!valid_set(&other, &crossed));
        let mut switched = d.clone();
        switched["path"] = json!("lighting");
        assert!(finish(&page(&other), &switched, "5").is_err());
        other["unityDrawer"] = json!(true);
        assert!(draft("r", &other).is_none());
    }

    #[test]
    fn replaced_or_legacy_renderer_grants_cannot_authorize_unsigned_writes() {
        let row = fixture();
        let d = draft("r", &row).unwrap();
        let q = finish(&page(&row), &d, "5").unwrap();
        for (key, value) in [
            ("renderingMaskEdit", Value::Null),
            ("renderingMaskEdit", json!(2)),
            ("depth", json!(1)),
            ("editable", json!(true)),
            ("path", json!("m_CullingMask")),
            ("value", json!("1")),
            ("flagEdit", json!({})),
            ("layerMaskEdit", json!(1)),
            ("numberEdit", json!("UInt32")),
            ("unityDrawer", json!(true)),
            ("layerTable", json!([])),
        ] {
            let mut old = row.clone();
            old[key] = value;
            assert!(draft("r", &old).is_none(), "{key}");
            assert!(!valid_set(&old, &q), "{key}");
        }
        let mut changed = row.clone();
        changed["renderingMaskPreview"]["slots"][5] = json!("Fill");
        assert!(!valid_set(&changed, &q));
        assert!(finish(&page(&changed), &d, "5").is_err());
        for (key, value) in [
            ("value", json!(-1)),
            ("value", json!(1u64 << 32)),
            ("value", json!(32)),
            ("value", json!(0x80000003u32)),
            ("kind", json!("LayerMask")),
            ("previousMask", json!(-1)),
            ("layerTable", json!([])),
        ] {
            let mut wrong = q.clone();
            wrong[key] = value;
            assert!(!valid_set(&row, &wrong), "{key}");
        }
    }
}
