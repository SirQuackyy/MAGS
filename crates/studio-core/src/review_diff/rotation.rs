//! Explain complete, unambiguous unit prefab rotations. Keep the exact
//! component diff even when no unambiguous angle is available.
use super::*;

fn components(obj: &UnityObject, prefix: &str) -> Option<[f64; 4]> {
    // The flattener appends #1, #2, … to repeated property paths.
    // Do not choose which of two overrides Unity intended to use.
    let mut result = [0.; 4];
    for (i, axis) in ['x', 'y', 'z', 'w'].into_iter().enumerate() {
        if obj.props.contains_key(&format!("{prefix}{axis}#1].value")) {
            return None;
        }
        result[i] = obj
            .get(&format!("{prefix}{axis}].value"))?
            .parse::<f64>()
            .ok()?;
    }
    let norm = result.iter().map(|x| x * x).sum::<f64>();
    (norm.is_finite() && (norm - 1.).abs() < 0.00001).then_some(result)
}

fn angle(q: [f64; 4], axis: usize) -> String {
    let degrees = (2. * q[axis].atan2(q[3]).to_degrees() + 180.).rem_euclid(360.) - 180.;
    let rounded = (degrees * 1000.).round() / 1000.;
    format!("{}°", if rounded == 0. { 0. } else { rounded })
}

fn rounded(x: f64) -> f64 {
    let n = (x * 1000.).round() / 1000.;
    if n == 0. {
        0.
    } else {
        n
    }
}

// Axis-angle avoids picking an Euler order or inventing an Inspector Euler hint.
// Canonicalize q and -q, including the tie at exactly 180 degrees.
fn axis_angle([x, y, z, w]: [f64; 4]) -> String {
    let length = x.hypot(y).hypot(z);
    let degrees = rounded(2. * length.atan2(w.abs()).to_degrees());
    if degrees == 0. {
        return "0°".to_owned();
    }
    let sign = [w, x, y, z]
        .into_iter()
        .find(|v| *v != 0.)
        .unwrap_or(1.)
        .signum();
    let [a, b, c] = [x, y, z].map(|v| rounded(sign * v / length));
    format!("{degrees}° around ({a}, {b}, {c})")
}

fn target(prefix: &str) -> Option<&str> {
    let value = prefix
        .strip_prefix("m_Modification.m_Modifications[")?
        .strip_suffix(":m_LocalRotation.")?;
    let (id, guid) = value.split_once('@')?;
    (id.parse::<i64>().ok()? != 0
        && guid.len() == 32
        && guid.bytes().all(|b| b.is_ascii_hexdigit())
        && !guid.bytes().all(|b| b == b'0'))
    .then_some(value)
}

pub(super) fn describe(
    old: &UnityObject,
    new: &UnityObject,
    name: &str,
    summary: &mut YamlSummary,
) {
    if old.class != "PrefabInstance" || new.class != "PrefabInstance" {
        return;
    }
    if old.file_id != new.file_id || old.stripped || new.stripped {
        return;
    }
    // A prefab instance can contain multiple rotated children. Keep their
    // target IDs in the label whenever the instance name alone is ambiguous.
    let multiple = old
        .props
        .keys()
        .chain(new.props.keys())
        .filter_map(|k| k.split_once(":m_LocalRotation.").map(|(start, _)| start))
        .collect::<std::collections::BTreeSet<_>>()
        .len()
        > 1;
    for key in new.props.keys() {
        let Some(prefix) = key.strip_suffix("w].value").filter(|s| {
            s.starts_with("m_Modification.m_Modifications[") && s.ends_with(":m_LocalRotation.")
        }) else {
            continue;
        };
        let Some(id) = target(prefix) else { continue };
        let (Some(a), Some(b)) = (components(old, prefix), components(new, prefix)) else {
            continue;
        };
        let axes: Vec<_> = (0..3)
            .filter(|&i| a[i].abs() > 1e-7 || b[i].abs() > 1e-7)
            .collect();
        let (property, from, to) = match axes.as_slice() {
            [] => continue,
            [axis] => (
                format!("Local {} rotation", ["X", "Y", "Z"][*axis]),
                angle(a, *axis),
                angle(b, *axis),
            ),
            _ => (
                "Local rotation · axis XYZ".into(),
                axis_angle(a),
                axis_angle(b),
            ),
        };
        if from != to && summary.rotations.len() < MAX_YAML_CHANGES {
            summary.rotation_pairs.push([a, b]);
            summary.rotations.push(YamlChange {
                object: if multiple {
                    format!("{name} · transform {id}")
                } else {
                    name.to_string()
                },
                property,
                old: Some(from),
                new: Some(to),
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture(id: &str, q: [f64; 4]) -> UnityObject {
        let props = ["x", "y", "z", "w"]
            .into_iter()
            .zip(q)
            .map(|(c, v)| {
                (
                    format!(
                        "m_Modification.m_Modifications[42@abcdef1234567890abcdef1234567890:m_LocalRotation.{c}].value"
                    ),
                    v.to_string(),
                )
            })
            .chain(std::iter::once((
                "m_Modification.m_Modifications[1:m_Name].value".into(),
                "Lamp".into(),
            )))
            .collect();
        UnityObject {
            class_id: 1001,
            file_id: id.to_string(),
            class: "PrefabInstance".into(),
            stripped: false,
            props,
        }
    }
    #[test]
    fn single_axis_override_has_an_angle_and_a_distinct_instance() {
        let before = fixture("10", [0., 0., 0., 1.]);
        let after = fixture("10", [0., 0.21643962, 0., 0.976296]);
        let objects = vec![after.clone(), fixture("12", [0., 0., 0., 1.])];
        let guids = GuidIndex::default();
        let labels = Labeler::new(&objects, &guids);
        assert_ne!(labels.label(&objects[0]), labels.label(&objects[1]));
        let mut s = YamlSummary::default();
        describe(&before, &after, "Lamp", &mut s);
        assert_eq!(s.rotations.len(), 1);
        assert_eq!(s.rotations[0].property, "Local Y rotation");
        assert_eq!(s.rotations[0].new.as_deref(), Some("25°"));
        for q in [[0., 0., 0., 0.], [0., 0., 0., -1.], [f64::NAN, 0., 0., 1.]] {
            describe(&before, &fixture("10", q), "Lamp", &mut s);
        }
        assert_eq!(s.rotations.len(), 1);
    }

    #[test]
    fn compound_axis_angle_is_sign_independent_even_at_half_turn() {
        let before = fixture("10", [0., 0., 0., 1.]);
        let after = fixture("10", [0.5; 4]);
        let mut s = YamlSummary::default();
        describe(&before, &after, "Lamp", &mut s);
        assert_eq!(s.rotation_pairs, vec![[[0., 0., 0., 1.], [0.5; 4]]]);
        let row = &s.rotations[0];
        assert_eq!(row.old.as_deref(), Some("0°"));
        assert_eq!(
            row.new.as_deref(),
            Some("120° around (0.577, 0.577, 0.577)")
        );
        describe(&after, &fixture("10", [-0.5; 4]), "Lamp", &mut s);
        assert_eq!(s.rotations.len(), 1);
        let n = std::f64::consts::FRAC_1_SQRT_2;
        assert_eq!(axis_angle([0., n, -n, 0.]), axis_angle([0., -n, n, -0.]));
    }
    #[test]
    fn incomplete_repeated_or_different_targets_cannot_make_a_summary() {
        let before = fixture("10", [0., 0., 0., 1.]);
        for kind in 0..5 {
            let mut after = fixture("10", [0.5; 4]);
            let key = after
                .props
                .keys()
                .find(|k| k.ends_with(".x].value"))
                .unwrap()
                .clone();
            match kind {
                0 => {
                    after.props.remove(&key);
                }
                1 => {
                    after.props.insert(key.replace("x]", "x#1]"), "0.1".into());
                }
                2 => {
                    after.file_id = "11".into();
                }
                3 => {
                    after.stripped = true;
                }
                _ => {
                    let v = after.props.remove(&key).unwrap();
                    after.props.insert(key.replace("abcde", "abcdf"), v);
                }
            }
            let mut s = YamlSummary::default();
            describe(&before, &after, "Lamp", &mut s);
            assert!(s.rotations.is_empty());
        }
    }

    #[test]
    fn sibling_transform_summaries_preserve_the_whole_target_identity() {
        let pair = |q| {
            let mut obj = fixture("10", q);
            for (k, v) in obj.props.clone() {
                if k.contains("42@") {
                    obj.props.insert(k.replace("34567890:", "34567891:"), v);
                }
            }
            obj
        };
        let mut s = YamlSummary::default();
        describe(&pair([0., 0., 0., 1.]), &pair([0.5; 4]), "Lamp", &mut s);
        assert_eq!(s.rotations.len(), 2);
        assert_ne!(s.rotations[0].object, s.rotations[1].object);
    }
}
