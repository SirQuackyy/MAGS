//! Plain script quaternions only. All stored values stay in XYZW order.
//! The preview projects the three local axes, never an editable Euler round trip.
use super::*;

pub(super) const KIND: &str = "Quaternion";
type Q = [f32; 4];

#[cfg(debug_assertions)]
pub(super) type Paint =
    std::rc::Rc<std::cell::Cell<[Option<(gpui::Bounds<gpui::Pixels>, [f32; 4])>; 2]>>;

fn unit(value: &Value) -> Option<Q> {
    let numbers = value.as_array()?;
    if numbers.len() != 4 {
        return None;
    }
    let mut q = [0.; 4];
    for (v, raw) in q.iter_mut().zip(numbers) {
        let x = raw.as_f64()?;
        *v = x as f32;
        if !v.is_finite() || (*v == 0. && x != 0.) {
            return None;
        }
    }
    let length_sq: f64 = q.iter().map(|v| f64::from(*v).powi(2)).sum();
    ((length_sq - 1.).abs() <= 1e-6).then_some(q)
}

pub(super) fn offered(row: &Value) -> bool {
    row["coordinateEdit"] == KIND
        && row["value"] == KIND
        && row["kind"] == "summary"
        && row["editable"] == false
        && row["depth"] == 0
        && row["unityDrawer"] != true
        && row["browseChildren"] != true
        && row["path"]
            .as_str()
            .is_some_and(|p| !p.is_empty() && !p.contains('.'))
        && ["flagEdit", "numberEdit", "layerMaskEdit"]
            .iter()
            .all(|k| row.get(*k).is_none())
        && unit(&row["displayValues"]).is_some()
}

fn candidate(text: &str) -> Result<Value> {
    ensure!(
        !text.chars().any(char::is_control) && text.len() <= 256,
        "Enter a single rotation."
    );
    let mut tokens = text.split_whitespace();
    if let (Some(axis), Some(degrees), None) = (tokens.next(), tokens.next(), tokens.next()) {
        let index = match axis {
            "X" | "x" => Some(0),
            "Y" | "y" => Some(1),
            "Z" | "z" => Some(2),
            _ => None,
        };
        if let Some(index) = index {
            let degrees = field::parse("float", degrees)?.as_f64().unwrap() as f32;
            ensure!(
                degrees.abs() <= 180.,
                "Use an absolute angle from −180 to 180 degrees."
            );
            let (s, c) = (f64::from(degrees).to_radians() * 0.5).sin_cos();
            let mut q = [0f32; 4];
            q[index] = s as f32;
            ensure!(
                degrees == 0. || q[index] != 0.,
                "This angle is too small for a Unity rotation."
            );
            q[3] = if degrees.abs() == 180. { 0. } else { c as f32 };
            return Ok(json!(q));
        }
    }
    let value = field::parse("vector4", text)?;
    ensure!(
        unit(&value).is_some(),
        "Enter a unit rotation. Values are never normalized automatically."
    );
    Ok(value)
}

pub(super) fn valid_set(row: &Value, request: &Value) -> bool {
    offered(row)
        && request["kind"] == KIND
        && request["op"] == "set"
        && request["path"] == row["path"]
        && request["previousRotation"] == row["displayValues"]
        && request
            .as_object()
            .is_some_and(|q| q.len() == 6 && request["key"].is_string())
        && unit(&request["value"]).is_some_and(|next| Some(next) != unit(&row["displayValues"]))
}

pub(super) fn finish(data: &Value, command: &Value, text: &str) -> Result<Value> {
    let detail = &data["detail"];
    let stale = || anyhow::anyhow!("Rotation changed. Cancel and reopen the script field.");
    let key = command["key"]
        .as_str()
        .filter(|k| !k.is_empty())
        .ok_or_else(stale)?;
    ensure!(
        command["op"] == "edit"
            && command["kind"] == KIND
            && detail["key"] == key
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
    ensure!(
        rows.next().is_none() && offered(row) && row["displayValues"] == command["value"],
        stale()
    );
    let value = candidate(text)?;
    ensure!(
        unit(&value) != unit(&command["value"]),
        "Enter a different rotation or cancel."
    );
    let request = json!({"op":"set","kind":KIND,"key":key,"path":command["path"],"value":value,
        "previousRotation":command["value"]});
    ensure!(valid_set(row, &request), stale());
    Ok(request)
}

fn axes([x, y, z, w]: Q) -> [[f32; 3]; 3] {
    [
        [
            1. - 2. * (y * y + z * z),
            2. * (x * y + w * z),
            2. * (x * z - w * y),
        ],
        [
            2. * (x * y - w * z),
            1. - 2. * (x * x + z * z),
            2. * (y * z + w * x),
        ],
        [
            2. * (x * z + w * y),
            2. * (y * z - w * x),
            1. - 2. * (x * x + y * y),
        ],
    ]
}

fn difference(before: Q, after: Q) -> f64 {
    let a = before.map(f64::from);
    let b = after.map(f64::from);
    let dot = |l: [f64; 4], r: [f64; 4]| l.into_iter().zip(r).map(|(x, y)| x * y).sum::<f64>();
    let cross = dot(a, b).abs() / (dot(a, a) * dot(b, b)).sqrt();
    2. * cross.clamp(0., 1.).acos().to_degrees()
}

mod preview;
pub(super) use preview::comparison;

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Value, Value) {
        let p = json!({"kind":"summary","value":KIND,"coordinateEdit":KIND,"path":"facing","depth":0,
            "displayValues":[0,0,0,1],"editable":false});
        let panel = json!({"page":1,"detail":{"key":"script","page":2,"properties":[p]}});
        (
            panel,
            json!({"op":"edit","key":"script","path":"facing","kind":KIND,"value":[0,0,0,1]}),
        )
    }

    #[test]
    fn axis_input_is_absolute_and_previews_rotated_axes() {
        let (panel, mut draft) = fixture();
        draft["value"] = json!([1, 0, 0, 0]);
        let mut panel = panel;
        panel["detail"]["properties"][0]["displayValues"] = draft["value"].clone();
        let next = finish(&panel, &draft, "y 90").unwrap();
        let q = unit(&next["value"]).unwrap();
        let [right, up, forward] = axes(q);
        assert!((right[2] + 1.).abs() < 1e-5 && (forward[0] - 1.).abs() < 1e-5);
        assert_eq!(up, [0., 1., 0.]);
        assert!((difference([0., 0., 0., 1.], q) - 90.).abs() < 1e-5);
        assert_eq!(unit(&candidate("Z -180").unwrap()), Some([0., 0., -1., 0.]));
        assert_eq!(unit(&candidate("X 180").unwrap()), Some([1., 0., 0., 0.]));
        assert_eq!(difference(q, q.map(|v| -v)), 0.);
    }

    #[test]
    fn preserves_raw_xyzw_and_never_silently_normalizes_or_truncates() {
        let (data, draft) = fixture();
        let request = finish(&data, &draft, "-.5, .5, -.5, .5").unwrap();
        assert_eq!(request["value"], json!([-0.5, 0.5, -0.5, 0.5]));
        assert_eq!(request["previousRotation"], draft["value"]);
        for text in [
            "0,0,0,1",
            "0,0,0,0",
            "0,0,1,1",
            "0,0,0,1.0001",
            "0,0,NaN,1",
            "Y 360",
            "0,0,1e-99,1",
            "1,0,0",
            "1,0,0,0,0",
            "X -181",
            "Y 4.2 5",
            "X 1e-45",
            "X\n20",
            "Q 32",
        ] {
            assert!(finish(&data, &draft, text).is_err(), "{text}");
        }
    }

    #[test]
    fn missing_capability_and_crossed_or_stale_field_are_refused() {
        let (data, draft) = fixture();
        let q = finish(&data, &draft, "Z -30").unwrap();
        let field = &data["detail"]["properties"][0];
        assert!(valid_set(field, &q));
        for (k, v) in [
            ("unityDrawer", json!(true)),
            ("coordinateEdit", Value::Null),
            ("numberEdit", json!("Double")),
            ("value", json!("Rect")),
            ("path", json!("child.facing")),
            ("depth", json!(1)),
            ("editable", json!(true)),
            ("displayValues", json!([0, 0, 0, -1])),
            ("displayValues", json!([0, 0, 0, 0])),
        ] {
            let mut old = data.clone();
            old["detail"]["properties"][0][k] = v;
            assert!(finish(&old, &draft, "Y 40").is_err(), "{k}");
            assert!(!valid_set(&old["detail"]["properties"][0], &q), "{k}");
        }
        for (k, v) in [
            ("kind", json!("vector4")),
            ("previousRotation", json!([0, 0, 0, -1])),
            ("value", json!([0, 0, 2, 0])),
            ("layerTable", json!([])),
            ("previousColor", json!(null)),
        ] {
            let mut wrong = q.clone();
            wrong[k] = v;
            assert!(!valid_set(field, &wrong), "{k}");
        }
        let mut duplicated = data.clone();
        duplicated["detail"]["properties"]
            .as_array_mut()
            .unwrap()
            .push(field.clone());
        assert!(finish(&duplicated, &draft, "Y 40").is_err());
    }
}
