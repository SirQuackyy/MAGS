//! The read-only comparison is a projection of one current selection snapshot.
//! No per-object requests, cached row indices, or changes to editor selection.
use super::*;

pub(super) struct Sample<'a> {
    kind: &'a str,
    range: Option<f32>,
    rgba: &'a Value,
    intensity: f32,
}

pub(super) struct Comparison<'a> {
    pub(super) samples: Vec<Sample<'a>>,
    kind: &'a str,
    range: String,
    color: Option<&'a Value>,
}

fn channel(value: &Value) -> Option<f32> {
    let raw = value.as_f64()?;
    let number = raw as f32;
    (number.is_finite() && (number != 0. || raw == 0.)).then_some(number)
}

fn distance(value: Option<f32>) -> String {
    value.map_or_else(|| "N/A".into(), |v| v.to_string())
}

pub(super) fn read(rows: &[Value]) -> Option<Comparison<'_>> {
    if !(2..=LIMIT).contains(&rows.len()) {
        return None;
    }
    let mut samples = Vec::with_capacity(rows.len());
    let mut ids = HashSet::new();
    let mut keys = HashSet::new();
    for row in rows {
        let id = row["id"].as_str()?;
        let key = row["lightKey"].as_str()?;
        let info = &row["lightInfo"];
        if id.is_empty()
            || key.is_empty()
            || !ids.insert(id)
            || !keys.insert(key)
            || info["version"] != 1
            || info["key"] != key
            || row["lightStamp"].as_str()?.is_empty()
            || !row["lightIssue"].is_null()
        {
            return None;
        }
        let kind = info["type"].as_str()?;
        let range = match kind {
            "Directional" if info.get("range")?.is_null() => None,
            "Spot" | "Point" | "Box" | "Pyramid" | "Rectangle" | "Area" | "Disc" | "Tube" => {
                Some(channel(&info["range"]).filter(|v| *v >= 0.)?)
            }
            _ => return None,
        };
        let rgba = &info["rgba"];
        let channels = rgba.as_array()?;
        if channels.len() != 4 || channels.iter().any(|n| channel(n).is_none()) {
            return None;
        }
        samples.push(Sample {
            kind,
            range,
            rgba,
            intensity: channel(&row["light"])?,
        });
    }
    let first = &samples[0];
    Some(Comparison {
        kind: if samples.iter().all(|s| s.kind == first.kind) {
            first.kind
        } else {
            "Mixed"
        },
        range: if samples.iter().all(|s| s.range == first.range) {
            distance(first.range)
        } else {
            "Mixed".into()
        },
        // Never compare 8-bit swatches. Distinct stored colors may look alike.
        color: samples
            .iter()
            .all(|s| s.rgba == first.rgba)
            .then_some(first.rgba),
        samples,
    })
}

impl Comparison<'_> {
    #[cfg(debug_assertions)]
    pub(super) fn observation(&self, painted: bool) -> Value {
        json!({"kind": self.kind, "range": self.range, "color": self.color, "painted": painted})
    }
    pub(super) fn panel(&self, editor: &Editor) -> gpui::Stateful<Div> {
        let chip = self.color.and_then(|v| components::color_sample(v, 14.));
        let hint = chip.as_ref().map_or(
            "Mixed stored colors. Hover a member for RGBA.".to_owned(),
            |(_, s)| s.clone(),
        );
        row()
            .id("group-light-comparison")
            .map(|d| measured(editor, "group-light-comparison", d))
            .h(px(20.))
            .flex_none()
            .tooltip(crate::app::perf::tip(hint))
            .child(self.kind.to_owned())
            .child(div().flex_1())
            .child(label("Range"))
            .child(self.range.clone())
            .child(div().flex_1())
            .child(label("Color"))
            .child(match chip {
                Some((tile, _)) => tile,
                None => div().child("Mixed"),
            })
    }
}

impl Sample<'_> {
    pub(super) fn badge(&self) -> Div {
        row()
            .flex_none()
            .child(label(format!(
                "I {}  R {}",
                self.intensity,
                distance(self.range)
            )))
            .when_some(components::color_sample(self.rgba, 12.), |d, (tile, _)| {
                d.child(tile)
            })
    }
    pub(super) fn help(&self) -> String {
        let label = components::color_sample(self.rgba, 12.)
            .map(|(_, hint)| hint)
            .unwrap_or_default();
        format!(
            "{}  ·  Stored intensity {}  ·  Range {}  ·  RGBA {}  ·  {}",
            self.kind,
            self.intensity,
            distance(self.range),
            self.rgba,
            label
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn twins() -> Vec<Value> {
        ["left", "right"]
            .map(|id| {
                json!({"name":"Pier Lantern", "id":id,
           "light":3.0, "lightKey":id, "lightStamp":"checked",
           "lightInfo":{"key":id,"version":1,"type":"Point","range":10.0,"rgba":[1.,0.6,0.2,1.]}})
            })
            .to_vec()
    }
    #[test]
    fn identical_prefab_names_are_compared_by_exact_key_and_full_precision() {
        let mut pair = twins();
        let same = read(&pair).unwrap();
        assert_eq!(same.kind, "Point");
        assert_eq!(same.range, "10");
        assert_eq!(same.color, Some(&pair[0]["lightInfo"]["rgba"]));
        pair[1]["lightInfo"]["rgba"][1] = json!(0.6001);
        pair[1]["lightInfo"]["range"] = json!(12.5);
        pair[1]["light"] = json!(2.25);
        let mixed = read(&pair).unwrap();
        assert_eq!(mixed.color, None);
        assert_eq!(mixed.range, "Mixed");
        assert_eq!(mixed.samples[1].range, Some(12.5));
        assert_eq!(mixed.samples[0].intensity, 3.);
        assert_eq!(mixed.samples[1].intensity, 2.25);
    }
    #[test]
    fn directional_lights_have_no_invented_distance() {
        let mut pair = twins();
        for i in [0, 1] {
            pair[i]["lightInfo"]["type"] = json!("Directional");
            assert!(read(&pair).is_none());
            pair[i]["lightInfo"]["range"] = Value::Null;
            let result = read(&pair).unwrap();
            assert_eq!(result.range, if i == 0 { "Mixed" } else { "N/A" });
            assert_eq!(result.kind, if i == 0 { "Mixed" } else { "Directional" });
        }
    }
    #[test]
    fn unsupported_missing_and_duplicate_lights_never_inherit_a_neighbors_preview() {
        for (field, value) in [
            ("id", json!("left")),
            ("lightKey", json!("left")),
            ("lightKey", json!("new")),
            ("lightStamp", Value::Null),
            ("light", Value::Null),
            ("lightIssue", json!("protected")),
            ("lightInfo", Value::Null),
        ] {
            let mut pair = twins();
            pair[1][field] = value;
            assert!(read(&pair).is_none(), "{field}");
        }
        for (field, value) in [
            ("type", json!("invalid")),
            ("version", json!(2)),
            ("range", json!(-1.)),
            ("rgba", json!([0, 0, 1])),
            ("rgba", json!([1e90, 1., 1., 1.])),
            ("range", Value::Null),
        ] {
            let mut pair = twins();
            pair[1]["lightInfo"][field] = value;
            assert!(read(&pair).is_none(), "{field}");
        }
    }
}
