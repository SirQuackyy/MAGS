//! Collider layer overrides use the physics layer table. The two masks can
//! have identical values, so each review includes its exact side and peer.
use super::*;

const INCLUDE: &str = "m_IncludeLayers";
const EXCLUDE: &str = "m_ExcludeLayers";
const PRIORITY: &str = "m_LayerOverridePriority";

#[derive(Clone, Copy, Eq, PartialEq)]
pub(super) struct Pair {
    pub(super) include: i32,
    pub(super) exclude: i32,
    pub(super) priority: i32,
    pub(super) editing_include: bool,
}

impl Pair {
    pub(super) fn other(self) -> u32 {
        (if self.editing_include {
            self.exclude
        } else {
            self.include
        }) as u32
    }

    pub(super) fn side(self, editing: bool) -> &'static str {
        if self.editing_include == editing {
            "Include"
        } else {
            "Exclude"
        }
    }

    pub(super) fn overlap(self, draft: u32) -> u32 {
        self.other() & draft
    }
}

pub(super) fn read(item: &Value, previous: i32) -> Option<Pair> {
    let review = &item["physicsOverride"];
    if review.as_object()?.len() != 5 || review["version"] != 1 || review["path"] != item["path"] {
        return None;
    }
    let pair = Pair {
        include: signed(&review["include"])?,
        exclude: signed(&review["exclude"])?,
        priority: signed(&review["priority"])?,
        editing_include: match item["path"].as_str()? {
            INCLUDE => true,
            EXCLUDE => false,
            _ => return None,
        },
    };
    let active = if pair.editing_include {
        pair.include
    } else {
        pair.exclude
    };
    (active == previous).then_some(pair)
}

// An old script may have a coincidentally identical field name. Require a
// stronger grant only for actual BoxCollider rows or a declared override.
pub(in crate::app::editor::components) fn matches(panel: &Value, row: &Value) -> bool {
    let announced = row.get("physicsOverride").is_some() || row["layerMaskEdit"] == 2;
    if !matches!(row["path"].as_str(), Some(INCLUDE | EXCLUDE)) {
        return !announced;
    }
    let detail = &panel["detail"];
    let mut members = panel["components"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|r| r["key"] == detail["key"]);
    let owner = members.next();
    if !announced {
        return !owner.is_some_and(|r| r["type"] == "UnityEngine.BoxCollider");
    }
    let Some(owner) = owner else {
        return false;
    };
    if members.next().is_some()
        || owner["type"] != "UnityEngine.BoxCollider"
        || owner["missing"] != false
        || owner["hidden"] != false
        || !detail["nested"].is_null()
        || !panel["page"].is_u64()
        || !detail["page"].is_u64()
    {
        return false;
    }
    let Some(value) = current(row) else {
        return false;
    };
    let Some(pair) = read(row, value) else {
        return false;
    };
    let Some(rows) = detail["properties"].as_array() else {
        return false;
    };
    let single = |path: &str| {
        let mut found = rows.iter().filter(|p| p["path"] == path);
        let only = found.next()?;
        found.next().is_none().then_some(only)
    };
    let Some(priority) = single(PRIORITY) else {
        return false;
    };
    if priority["depth"] != 0
        || priority["kind"] != "int"
        || signed(&priority["value"]) != Some(pair.priority)
    {
        return false;
    }
    [
        (INCLUDE, pair.include, true),
        (EXCLUDE, pair.exclude, false),
    ]
    .into_iter()
    .all(|(path, mask, editing_include)| {
        single(path).is_some_and(|p| {
            current(p) == Some(mask)
                && p["layerTable"] == row["layerTable"]
                && read(p, mask)
                    == Some(Pair {
                        editing_include,
                        ..pair
                    })
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(include: i32, exclude: i32) -> Value {
        let mut names = vec![""; 32];
        names[0] = "Default";
        names[5] = "UI";
        let row = |path: &str, bits: i32| {
            json!({"path":path,"kind":"summary","depth":0,"editable":false,
            "value":KIND,"layerMaskEdit":2,"displayValues":[bits], "layerTable":names,
            "layerNames":(0..32).filter(|bit|bits&(1<<bit)!=0).map(|i|names[i]).collect::<Vec<_>>(),
            "physicsOverride":{"version":1,"path":path,"include":include,"exclude":exclude,"priority":-4}})
        };
        json!({"page":0,"components":[{"key":"box","type":"UnityEngine.BoxCollider","hidden":false,"missing":false}],
            "detail":{"key":"box","page":0,"properties":[row(INCLUDE,include),row(EXCLUDE,exclude),
            {"path":PRIORITY,"kind":"int","depth":0,"value":-4}]}})
    }

    #[test]
    fn physics_overrides_keep_the_other_mask_and_mark_overlap_on_the_correct_side() {
        for i in 0..=1 {
            let panel = page(i32::MIN | 1, i32::MIN | 1);
            let fields = &panel["detail"]["properties"];
            let field = &fields[i];
            let d = draft("box", field).unwrap();
            let review = read(&d, i32::MIN | 1).unwrap();
            assert_eq!(
                review.side(true),
                if i == 0 { "Include" } else { "Exclude" }
            );
            assert_eq!(review.overlap(0x80000020), 0x80000000);
            assert_eq!(review.overlap(32), 0);
            let request = finish(&panel, &d, "5, 31").unwrap();
            assert_eq!(request["value"], i32::MIN | 32);
            assert!(valid_set(field, &request));
            assert_eq!(request["physicsOverride"], field["physicsOverride"]);
            let mut switched = request.clone();
            switched["path"] = fields[1 - i]["path"].clone();
            assert!(!valid_set(&fields[1 - i], &switched));
            let mut late = d.clone();
            late["path"] = fields[1 - i]["path"].clone();
            assert!(finish(&panel, &late, "5").is_err());
            for key in ["include", "exclude", "priority", "path", "version"] {
                let mut invalid = request.clone();
                invalid["physicsOverride"][key] = json!(77);
                assert!(!valid_set(field, &invalid));
            }
        }
    }

    #[test]
    fn stale_peer_priority_owner_or_page_refuses_both_physics_masks() {
        let panel = page(0, 0);
        let d = draft("box", &panel["detail"]["properties"][0]).unwrap();
        assert!(finish(&panel, &d, "All").is_ok());
        for (pointer, value) in [
            ("/components/0/type", json!("UnityEngine.Camera")),
            ("/components/0/hidden", json!(true)),
            ("/components/0/key", json!("second")),
            ("/detail/properties/1/displayValues/0", json!(1)),
            ("/detail/properties/1/layerTable/5", json!("changed")),
            ("/detail/properties/1/physicsOverride/priority", json!(1)),
            ("/detail/properties/2/value", json!(0)),
            ("/detail/properties/2/path", json!(INCLUDE)),
            ("/detail/page", Value::Null),
        ] {
            let mut wrong = panel.clone();
            *wrong.pointer_mut(pointer).unwrap() = value;
            assert!(finish(&wrong, &d, "5").is_err(), "{pointer}");
        }
        let mut old = panel.clone();
        let field = &mut old["detail"]["properties"][0];
        field.as_object_mut().unwrap().remove("physicsOverride");
        assert!(current(field).is_none());
        field["layerMaskEdit"] = json!(1);
        assert!(!matches(&old, &old["detail"]["properties"][0]));
        old["components"][0]["type"] = json!("Fixture.Script");
        assert!(matches(&old, &old["detail"]["properties"][0]));
    }
}
