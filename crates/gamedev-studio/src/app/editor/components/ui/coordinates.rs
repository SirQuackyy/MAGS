//! A newer bridge can supplement a read-only summary with native coordinates.
//! An edit requires a separate per-field grant from Unity. Older peers,
//! malformed rows and read-only child pages only expose their previews.
use super::*;

pub(super) struct Preview(Vec<(String, String)>);

impl Preview {
    pub(super) fn copy_text(&self) -> String {
        self.0
            .iter()
            .map(|(label, value)| format!("{label}  {value}"))
            .collect::<Vec<_>>()
            .join("\n")
    }

    pub(super) fn paint(&self) -> Div {
        let mut body = div()
            .flex()
            .flex_col()
            .flex_none()
            .gap_0()
            .px_1()
            .bg(rgb(BG))
            .rounded_sm();
        for (axis, value) in &self.0 {
            body = body.child(
                row()
                    .flex_none()
                    .gap_1()
                    .whitespace_nowrap()
                    .child(label(axis.clone()).w(px(52.)).flex_none())
                    .child(div().flex_none().text_color(rgb(TEXT)).child(value.clone())),
            );
        }
        body
    }
}

fn layers(p: &Value, values: &[Value]) -> Option<Preview> {
    let [raw] = values else { return None };
    let bits = i32::try_from(raw.as_i64()?).ok()? as u32;
    let mut rows = vec![("Mask".into(), format!("0x{bits:08X}"))];
    if bits == 0 || bits == u32::MAX {
        rows.push((
            "Layers".into(),
            if bits == 0 { "Nothing" } else { "Everything" }.to_owned(),
        ));
    } else {
        let names = p["layerNames"].as_array()?;
        if names.len() != bits.count_ones() as usize {
            return None;
        }
        let set = (0..32).filter(|bit| bits & (1u32 << bit) != 0);
        for (bit, name) in set.zip(names) {
            let name = name.as_str()?;
            if name.encode_utf16().count() > 49 || name.chars().any(char::is_control) {
                return None;
            }
            let name = if name.is_empty() { "Unnamed" } else { name };
            rows.push((format!("#{bit}"), name.to_owned()));
        }
    }
    Some(Preview(rows))
}

pub(super) fn edit_kind(p: &Value) -> Option<&str> {
    let kind = p["coordinateEdit"].as_str()?;
    if kind == rotation::KIND {
        return rotation::offered(p).then_some(kind);
    }
    if !matches!(
        kind,
        "Vector2Int" | "Vector3Int" | "Rect" | "RectInt" | "Bounds" | "BoundsInt"
    ) || p["value"] != kind
        || p["depth"] != 0
        || p["browseChildren"] == true
        || text(p, "path").is_empty()
        || text(p, "path").contains('.')
    {
        return None;
    }
    read(p)?;
    Some(kind)
}

pub(super) fn read(p: &Value) -> Option<Preview> {
    if p["kind"] != "summary" || p["editable"] != false {
        return None;
    }
    let v = p["displayValues"].as_array()?;
    let ty = p["value"].as_str()?;
    let count = match ty {
        "Vector2Int" => 2,
        "Vector3Int" => 3,
        "Rect" | "RectInt" | "Quaternion" => 4,
        "Bounds" | "BoundsInt" => 6,
        "LayerMask" => return layers(p, v),
        _ => return None,
    };
    if v.len() != count {
        return None;
    }
    if ty.ends_with("Int") {
        if !v
            .iter()
            .all(|n| n.as_i64().is_some_and(|x| i32::try_from(x).is_ok()))
        {
            return None;
        }
    } else if !v.iter().all(|n| {
        n.as_f64()
            .is_some_and(|x| (x as f32).is_finite() && (x == 0.0 || x as f32 != 0.0))
    }) {
        return None;
    }
    let part = |name: &str, axes: &str, offset: usize| {
        let values = axes
            .chars()
            .enumerate()
            .map(|(i, axis)| format!("{axis} {}", v[offset + i]))
            .collect::<Vec<_>>()
            .join("   ");
        (name.to_owned(), values)
    };
    let rows = match ty {
        "Vector2Int" => vec![part("Integer", "XY", 0)],
        "Vector3Int" => vec![part("Integer", "XYZ", 0)],
        "Quaternion" => vec![part("Rotation", "XYZW", 0)],
        "Rect" | "RectInt" => vec![part("Origin", "XY", 0), part("Size", "WH", 2)],
        "Bounds" => vec![part("Center", "XYZ", 0), part("Size", "XYZ", 3)],
        "BoundsInt" => vec![part("Position", "XYZ", 0), part("Size", "XYZ", 3)],
        _ => return None,
    };
    Some(Preview(rows))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn property(ty: &str, values: Value) -> Value {
        json!({"kind":"summary","value":ty,"editable":false,"displayValues":values})
    }

    #[test]
    fn distinguishes_origin_center_integer_position_and_raw_quaternion() {
        for (ty, values, expected) in [
            (
                "Vector2Int",
                json!([-2147483648_i64, 2147483647]),
                "Integer  X -2147483648   Y 2147483647",
            ),
            ("Vector3Int", json!([1, 2, 3]), "Integer  X 1   Y 2   Z 3"),
            (
                "Quaternion",
                json!([-0.5, 0.5, -0.5, 0.5]),
                "Rotation  X -0.5   Y 0.5   Z -0.5   W 0.5",
            ),
            (
                "Rect",
                json!([-0.5, 0, 1, 1]),
                "Origin  X -0.5   Y 0\nSize  W 1   H 1",
            ),
            (
                "RectInt",
                json!([-5, 6, 7, 8]),
                "Origin  X -5   Y 6\nSize  W 7   H 8",
            ),
            (
                "Bounds",
                json!([1, 2, 3, 4, 5, 6]),
                "Center  X 1   Y 2   Z 3\nSize  X 4   Y 5   Z 6",
            ),
            (
                "BoundsInt",
                json!([-1, -2, -3, 4, 5, 6]),
                "Position  X -1   Y -2   Z -3\nSize  X 4   Y 5   Z 6",
            ),
        ] {
            assert_eq!(read(&property(ty, values)).unwrap().copy_text(), expected);
        }
    }

    #[test]
    fn keeps_layer_indices_and_nonstandard_names_including_the_high_bit() {
        let mut mask = property("LayerMask", json!([-2147483647]));
        mask["layerNames"] = json!(["Default", ""]);
        assert_eq!(
            read(&mask).unwrap().copy_text(),
            "Mask  0x80000001\n#0  Default\n#31  Unnamed"
        );
        mask["layerNames"] = json!(["Missing"]);
        assert!(read(&mask).is_none());
        mask["layerNames"] = json!(["Default", "Foo\nBar"]);
        assert!(read(&mask).is_none());
        assert_eq!(
            read(&property("LayerMask", json!([-1])))
                .unwrap()
                .copy_text(),
            "Mask  0xFFFFFFFF\nLayers  Everything"
        );
        assert_eq!(
            read(&property("LayerMask", json!([0])))
                .unwrap()
                .copy_text(),
            "Mask  0x00000000\nLayers  Nothing"
        );
    }

    #[test]
    fn unsupported_malformed_or_legacy_summaries_never_invent_values() {
        for invalid in [
            property("Vector2Int", json!([1, 2, 3])),
            property("Rect", json!([1, 2, 3])),
            property("BoundsInt", json!([1, 2, 3, 4, 5, 0.25])),
            property("Quaternion", json!([1, 0, 0, 1e66])),
            property("RectInt", json!([1, 2, 3, 4294967295_i64])),
            property("LayerMask", json!([1])),
            property("Custom", json!([1, 2])),
            property("Rect", Value::Null),
            json!({"kind":"summary","value":"Bounds","editable":false}),
            json!({"kind":"summary","value":"RectInt","editable":true,"displayValues":[1,2,3,4]}),
        ] {
            assert!(read(&invalid).is_none(), "{invalid}");
        }
    }
}
