//! Hex addresses the stored channels directly. The GPUI preview can clamp or
//! round for display, but neither its pixels nor its label is an edit source.
use super::*;
mod preview;
pub(super) use preview::{chip, comparison};

#[cfg(debug_assertions)]
pub(super) type Paint =
    std::rc::Rc<std::cell::Cell<[Option<(gpui::Bounds<gpui::Pixels>, u32, bool)>; 2]>>;

fn channels(value: &Value) -> Option<[f32; 4]> {
    let mut result = [0.; 4];
    let raw = value.as_array()?;
    if raw.len() != 4 {
        return None;
    }
    for (component, data) in result.iter_mut().zip(raw) {
        let n = data.as_f64()?;
        *component = n as f32;
        if !component.is_finite() || (n != 0. && *component == 0.) {
            return None;
        }
    }
    Some(result)
}

#[derive(Clone, Copy)]
pub(super) struct Swatch {
    pub(super) packed: u32,
    alpha: f32,
    clipped: bool,
}

pub(super) fn display(value: &Value) -> Option<Swatch> {
    let values = channels(value)?;
    Some(Swatch {
        packed: u32::from_be_bytes(values.map(|n| (n.clamp(0., 1.) * 255.).round() as u8)),
        alpha: values[3],
        clipped: values.iter().any(|n| !(0.0..=1.0).contains(n)),
    })
}

fn candidate(before: &Value, text: &str) -> Result<Value> {
    ensure!(channels(before).is_some(), "Refresh the original color.");
    let Some(digits) = text.trim().strip_prefix('#') else {
        return field::parse("color", text);
    };
    ensure!(
        matches!(digits.len(), 6 | 8) && digits.bytes().all(|b| b.is_ascii_hexdigit()),
        "Use #RRGGBB or #RRGGBBAA."
    );
    let mut result = before.clone();
    for i in 0..digits.len() / 2 {
        let byte = u8::from_str_radix(&digits[i * 2..i * 2 + 2], 16)?;
        result[i] = json!(f32::from(byte) / 255.);
    }
    Ok(result)
}

pub(super) fn valid_set(row: &Value, request: &Value) -> bool {
    row["editable"] == true
        && row["kind"] == "color"
        && request["kind"] == "color"
        && row["unityDrawer"] != true
        && row["path"] == request["path"]
        && request["previousColor"] == row["value"]
        && request.get("previousMask").is_none()
        && request.get("layerTable").is_none()
        && channels(&row["value"])
            .zip(channels(&request["value"]))
            .is_some_and(|(a, b)| a != b)
}

pub(super) fn finish(data: &Value, command: &Value, text: &str) -> Result<Value> {
    let detail = &data["detail"];
    let stale = || anyhow::anyhow!("Color changed. Cancel and reopen this field.");
    let key = command["key"]
        .as_str()
        .filter(|k| !k.is_empty())
        .ok_or_else(stale)?;
    let path = command["path"]
        .as_str()
        .filter(|p| !p.is_empty())
        .ok_or_else(stale)?;
    if command["op"] != "edit"
        || command["kind"] != "color"
        || detail["key"] != key
        || !detail["nested"].is_null()
        || !data["page"].is_u64()
        || !detail["page"].is_u64()
    {
        return Err(stale());
    }
    let mut rows = detail["properties"]
        .as_array()
        .ok_or_else(stale)?
        .iter()
        .filter(|p| p["path"] == path);
    let row = rows.next().ok_or_else(stale)?;
    if rows.next().is_some() || row["value"] != command["value"] {
        return Err(stale());
    }
    let value = candidate(&command["value"], text)?;
    ensure!(
        channels(&value) != channels(&command["value"]),
        "Enter a new color or cancel."
    );
    let set = json!({"op":"set","kind":"color","key":key,"path":path,"previousColor":command["value"],"value":value});
    if !valid_set(row, &set) {
        return Err(stale());
    }
    Ok(set)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> (Value, Value) {
        let raw = json!([1.375, -0.125, 0.125, 0.313456789]);
        (
            json!({"page":1,"detail":{"key":"twin.2","page":3,"properties":[
            {"kind":"color","editable":true,"path":"tint","value":raw}]}}),
            json!({"op":"edit","kind":"color","key":"twin.2","path":"tint","value":raw}),
        )
    }
    #[test]
    fn rgb_preserves_unrounded_alpha_and_rgba_edits_it_explicitly() {
        let (panel, cmd) = fixture();
        let q = finish(&panel, &cmd, "  #80Ff00  ").unwrap();
        assert_eq!(q["previousColor"], cmd["value"]);
        assert_eq!(q["value"][3], cmd["value"][3]);
        assert_eq!(channels(&q["value"]).unwrap()[0], 128. / 255.);
        assert_eq!(q["value"][1], 1.0);
        assert_eq!(q["value"][2], 0.0);
        for byte in 0..=255 {
            let raw = format!("#AF01fe{byte:02x}");
            let color = finish(&panel, &cmd, &raw).unwrap();
            assert_eq!(display(&color["value"]).unwrap().packed, 0xaf01fe00 | byte);
        }
    }
    #[test]
    fn clipped_preview_does_not_quantize_the_draft_or_hide_alpha() {
        let (panel, cmd) = fixture();
        let value = finish(&panel, &cmd, "2, -1, 0.5, 0.125").unwrap()["value"].clone();
        let swatch = display(&value).unwrap();
        assert!(swatch.clipped);
        assert_eq!(swatch.alpha, 0.125);
        assert_eq!(swatch.packed, 0xff008020);
        assert_eq!(value, json!([2.0, -1.0, 0.5, 0.125]));
        let transparent = display(&candidate(&value, "#FFFFFF00").unwrap()).unwrap();
        assert_eq!(transparent.packed, 0xffffff00);
        assert!(!transparent.clipped);
        assert_eq!(candidate(&value, "#123456").unwrap()[3], 0.125);
    }
    #[test]
    fn bad_input_or_replaced_owner_never_retargets_a_color() {
        let (panel, cmd) = fixture();
        for text in [
            "#123",
            "#AAAAA",
            "#1234567",
            "#123456fg",
            "#１２３",
            "#abc def",
            "0,0,0,NaN",
            "1,1,2,1e-70",
            "1,0,0",
            "1.375,-.125,.125,.313456789",
        ] {
            assert!(finish(&panel, &cmd, text).is_err(), "{text}");
        }
        for (at, value) in [
            ("/detail/key", json!("twin.1")),
            ("/detail/page", Value::Null),
            ("/detail/properties/0/path", json!("other")),
            ("/detail/properties/0/editable", json!(false)),
            ("/detail/properties/0/value/3", json!(0.25)),
            ("/detail/properties/0/kind", json!("vector4")),
        ] {
            let mut changed = panel.clone();
            *changed.pointer_mut(at).unwrap() = value;
            assert!(finish(&changed, &cmd, "#001122").is_err(), "{at}");
        }
        let mut invalid = panel.clone();
        invalid["detail"]["properties"][0]["unityDrawer"] = json!(true);
        assert!(finish(&invalid, &cmd, "#000000").is_err());
        invalid = panel.clone();
        invalid["detail"]["nested"] = json!({"index":1});
        assert!(finish(&invalid, &cmd, "#000000").is_err());
        invalid = panel.clone();
        invalid["detail"]["properties"]
            .as_array_mut()
            .unwrap()
            .push(panel["detail"]["properties"][0].clone());
        assert!(finish(&invalid, &cmd, "#000000").is_err());
        for data in [
            json!([1, 0, 1]),
            json!([0, 1, 0, 1e-70]),
            json!([0, 1, null, 0]),
            json!([0, 1, 0, "1"]),
        ] {
            assert!(display(&data).is_none());
            assert!(candidate(&data, "#00112233").is_err());
        }
    }
}
