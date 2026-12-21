//! Unity owns override classification. A plain false in a legacy response
//! does not tell us whether a value is inherited or belongs to a scene object.
use super::*;

pub(super) struct Badge {
    pub title: &'static str,
    pub help: &'static str,
    pub color: u32,
}

fn badge(title: &'static str, help: &'static str, color: u32) -> Option<Badge> {
    Some(Badge { title, help, color })
}

pub(super) fn component(item: &Value) -> Option<Badge> {
    match text(item, "prefabOrigin") {
        "addedComponent" => badge(
            "Added",
            "This component was added to the prefab instance.",
            ACCENT,
        ),
        "addedObject" => badge(
            "Added",
            "This object was added to the prefab instance.",
            ACCENT,
        ),
        "unresolved" => badge(
            "Unknown",
            "Unity could not resolve the prefab source.",
            WARN,
        ),
        "source" if item["override"] == true => badge(
            "Override",
            "Prefab component with changes on this instance.",
            ACCENT,
        ),
        "source" => badge("Prefab", "This component comes from the prefab.", MUTED),
        _ if item["override"] == true => {
            badge("Override", "Prefab override reported by Unity.", ACCENT)
        }
        _ => None,
    }
}

pub(super) fn property(field: &Value) -> Option<Badge> {
    match text(field, "prefabOrigin") {
        "instance" => badge(
            "Instance only",
            "This value belongs to an instance addition.",
            ACCENT,
        ),
        "unresolved" => badge(
            "Source unknown",
            "Unity could not resolve the prefab source.",
            WARN,
        ),
        "default" => badge(
            "Default override",
            "Unity treats this as a default prefab override.",
            MUTED,
        ),
        "override" => badge(
            "Override",
            "This value is overridden on this instance.",
            ACCENT,
        ),
        "inherited" => badge("Inherited", "This value comes from the prefab.", MUTED),
        "group" => badge(
            "Prefab group",
            "Check individual fields for overrides.",
            MUTED,
        ),
        _ if field["defaultOverride"] == true => {
            badge("Default override", "Default prefab override.", MUTED)
        }
        _ if field["override"] == true => {
            badge("Override", "Prefab override reported by Unity.", ACCENT)
        }
        _ => None,
    }
}

pub(super) fn restrictions(item: &Value) -> Vec<String> {
    let remove = if item["removable"] == false {
        text(item, "removeReason")
    } else {
        ""
    };
    let toggle = if item["toggleable"] == false && item["enabled"].is_boolean() {
        text(item, "toggleReason")
    } else {
        ""
    };
    let mut notes = Vec::new();
    if !remove.is_empty() && toggle == remove {
        notes.push(format!("Toggle and remove unavailable · {remove}"));
    } else {
        if !toggle.is_empty() {
            notes.push(format!("Toggle unavailable · {toggle}"));
        }
        if !remove.is_empty() {
            notes.push(format!("Remove unavailable · {remove}"));
        }
    }
    if notes.is_empty()
        && !text(item, "reason").is_empty()
        && (item["removable"] != true || item["toggleable"] != true)
    {
        notes.push(text(item, "reason").to_owned());
    }
    notes
}

impl Cards<'_> {
    // Attach the probe to the actual caption at paint time. No extra clickable
    // surface is created, and the explicitly named prefab replay is the only
    // session that records these bounds.
    pub(super) fn probe_prefab_label(&self, _subject: &str, _caption: &str, element: Div) -> Div {
        #[cfg(debug_assertions)]
        if self.app.editor.lab.is_some()
            && std::env::var("MAGS_COMPONENT_PREFAB").as_deref() == Ok("pier-lantern-v1")
        {
            let target = match (_subject, _caption) {
                ("UnityEngine.Transform", "Prefab") => "prefab-transform-card",
                ("m_LocalPosition", "Default override") => "prefab-position-origin",
                ("m_LocalPosition", "Use the Transform controls.") => "prefab-position-disabled",
                ("UnityEngine.Light", "Prefab") => "prefab-light-card",
                (
                    "UnityEngine.Light",
                    "Remove unavailable · Remove inherited prefab components in Unity.",
                ) => "prefab-light-remove",
                ("m_Intensity", "Inherited") => "prefab-intensity-origin",
                _ => return element,
            };
            let hits = self.app.editor.lab_targets.clone();
            return element.relative().child(
                canvas(
                    |_, _, _| {},
                    move |bounds, _, _, _| {
                        hits.borrow_mut().insert(target, bounds);
                    },
                )
                .absolute()
                .inset_0(),
            );
        }
        element
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguish_default_added_legacy_and_inherited_overrides() {
        assert_eq!(
            component(&json!({"prefabOrigin":"addedComponent","override":true}))
                .unwrap()
                .title,
            "Added"
        );
        assert_eq!(
            component(&json!({"prefabOrigin":"source","override":true}))
                .unwrap()
                .title,
            "Override"
        );
        assert_eq!(
            component(&json!({"prefabOrigin":"source"})).unwrap().title,
            "Prefab"
        );
        assert_eq!(
            property(&json!({"prefabOrigin":"default","override":true}))
                .unwrap()
                .color,
            MUTED
        );
        assert_eq!(
            property(&json!({"prefabOrigin":"instance","override":false}))
                .unwrap()
                .title,
            "Instance only"
        );
        assert_eq!(
            property(&json!({"prefabOrigin":"inherited","override":false}))
                .unwrap()
                .title,
            "Inherited"
        );
        assert_eq!(
            property(&json!({"prefabOrigin":"group"})).unwrap().title,
            "Prefab group"
        );
        assert_eq!(
            property(&json!({"prefabOrigin":"unresolved"}))
                .unwrap()
                .color,
            WARN
        );
        assert_eq!(property(&json!({"override":true})).unwrap().color, ACCENT);
        assert!(property(&json!({"override":false})).is_none());
        assert!(component(&json!({})).is_none());
    }

    #[test]
    fn a_disabled_remove_does_not_disguise_an_available_toggle() {
        let mut item = json!({"removable":false,"toggleable":true,"enabled":false,
            "removeReason":"Inherited component.","toggleReason":"","reason":"Legacy reason."});
        assert_eq!(
            restrictions(&item),
            ["Remove unavailable · Inherited component."]
        );
        item["toggleable"] = json!(false);
        item["toggleReason"] = item["removeReason"].clone();
        assert_eq!(
            restrictions(&item),
            ["Toggle and remove unavailable · Inherited component."]
        );
        item["toggleReason"] = json!("This switch is locked.");
        assert_eq!(restrictions(&item).len(), 2);
        assert_eq!(
            restrictions(&json!({"reason":"Old bridge."})),
            ["Old bridge."]
        );
    }
}
