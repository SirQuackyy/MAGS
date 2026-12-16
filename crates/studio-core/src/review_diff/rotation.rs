//! Explain only complete, unit, single-axis prefab rotations. Keep the exact
//! component diff even when no unambiguous angle is available.
use super::*;

fn components(obj: &UnityObject, prefix: &str) -> Option<[f64; 4]> {
    let mut result = [0.; 4];
    for (i, axis) in ['x', 'y', 'z', 'w'].into_iter().enumerate() {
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

pub(super) fn describe(
    old: &UnityObject,
    new: &UnityObject,
    name: &str,
    summary: &mut YamlSummary,
) {
    if old.class != "PrefabInstance" || new.class != "PrefabInstance" {
        return;
    }
    for key in new.props.keys() {
        let Some(prefix) = key.strip_suffix("w].value").filter(|s| {
            s.starts_with("m_Modification.m_Modifications[") && s.ends_with(":m_LocalRotation.")
        }) else {
            continue;
        };
        let (Some(a), Some(b)) = (components(old, prefix), components(new, prefix)) else {
            continue;
        };
        let axes: Vec<_> = (0..3)
            .filter(|&i| a[i].abs() > 1e-7 || b[i].abs() > 1e-7)
            .collect();
        let [axis] = axes.as_slice() else { continue };
        let (from, to) = (angle(a, *axis), angle(b, *axis));
        if from != to && summary.rotations.len() < MAX_YAML_CHANGES {
            summary.rotations.push(YamlChange {
                object: name.to_string(),
                property: format!("Local {} rotation", ["X", "Y", "Z"][*axis]),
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
                        "m_Modification.m_Modifications[42@abcdef12:m_LocalRotation.{c}].value"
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
        for q in [
            [0.5, 0.5, 0.5, 0.5],
            [0., 0., 0., 0.],
            [0., 0., 0., -1.],
            [f64::NAN, 0., 0., 1.],
        ] {
            describe(&before, &fixture("10", q), "Lamp", &mut s);
        }
        assert_eq!(s.rotations.len(), 1);
    }
}
