//! Broken links, custom drawers and read-only summaries stay in Unity.
//! Both the Unity handoff and the human-readable location belong
//! to the exact row painted on the current project and Editor session.
use super::*;
use std::cell::Cell;
use std::rc::Rc;

// Watching the foreground window matters while Unity answers its ping.
// Refocusing a window never re-arms an earlier handoff.
#[derive(Clone)]
pub(super) struct HandoffFocus<W>(W, Rc<Cell<bool>>);

impl<W: Copy + Eq> HandoffFocus<W> {
    pub(super) fn new(window: W) -> Self {
        Self(window, Rc::new(Cell::new(true)))
    }

    pub(super) fn retire(&self) {
        self.1.set(false);
    }

    pub(super) fn owns(&self, active_inspector: Option<W>) -> bool {
        self.1.get() && Some(self.0) == active_inspector
    }
}

// A summary with an explicit edit grant belongs to that editor, even
// when a parent view temporarily prevents input. A browsable group has its
// own navigation. Never infer the field type from its displayed value.
pub(super) fn preview_field(p: &Value) -> bool {
    p["kind"] == "summary"
        && p["editable"] == false
        && p["unityDrawer"] != true
        && p["browseChildren"] != true
        && p["referenceStatus"].is_null()
        && p["targetId"].is_null()
        && p["flagEdit"].is_null()
        && p["numberEdit"].is_null()
        && p["coordinateEdit"].is_null()
        && p["layerMaskEdit"].is_null()
        && p["renderingMaskEdit"].is_null()
        && p["revert"].is_null()
}

// Include only the integer route, never attached values or arbitrary JSON.
fn preview_route(panel: &Components, path: &str) -> Option<Value> {
    let detail = &panel.data["detail"];
    let page = detail["page"].as_u64()?;
    let pages = detail["pages"].as_u64()?;
    let fields = detail["properties"].as_array()?;
    if page >= pages || fields.len() > 12 || (page + 1 < pages && fields.len() != 12) {
        return None;
    }
    if detail["nested"].is_null() {
        return Some(Value::Null);
    }
    let read = panel.property_read(page)?;
    let route = &read["nested"];
    let parent = detail["parentPath"].as_str().filter(|p| !p.is_empty())?;
    let count = detail["elementCount"].as_u64()?;
    if !path.strip_prefix(parent)?.starts_with('.')
        || count.div_ceil(12) != pages
        || count.checked_sub(page.checked_mul(12)?)?.min(12) != fields.len() as u64
        || !route["trail"].as_array()?.iter().all(Value::is_u64)
    {
        return None;
    }
    Some(json!([route["sourcePage"], route["index"], route["trail"]]))
}

impl Editor {
    pub(super) fn field_handoff(&self, kind: &str, index: usize) -> Option<Value> {
        let panel = &self.components;
        let data = &panel.data;
        let state = &self.state;
        if !self.connected
            || !self.modern
            || self.busy
            || self.capture
            || self.save_unconfirmed
            || self.keyboard.is_some()
            || self.rename.is_some()
            || self.delete_review.is_some()
            || self.resizing.is_some()
            || self.drag.is_some()
            || self.camera_drag.is_some()
            || panel.pending
            || panel.field.is_some()
            || panel.confirm.is_some()
            || !panel.catalog.is_null()
            || panel.token.is_none()
            || panel.origin.is_null()
            || panel.origin != identity(state)
            || panel.stamp.as_str().is_none_or(str::is_empty)
            || panel.stamp != state["inspectorStamp"]
            || state["epoch"].as_str().is_none_or(str::is_empty)
            || !state["revision"].is_u64()
            || !state["playing"].is_boolean()
            || !state["selectionGroup"].is_null()
            || data["signature"].as_str().is_none_or(str::is_empty)
            || !data["browse"].is_null()
        {
            return None;
        }
        let detail = &data["detail"];
        let (slot, path, ty) = match kind {
            "script" => {
                let slot = ui::slot_number(data, index)?;
                let row = &data["components"][index];
                if row["missing"] != true
                    || row["key"] != format!("missing.{}", slot - 1)
                    || !row["enabled"].is_null()
                    || row["removable"] != false
                    || row["toggleable"] != false
                {
                    return None;
                }
                (slot, None, "")
            }
            "reference" | "drawer" | "field" => {
                let key = detail["key"].as_str().filter(|k| !k.is_empty())?;
                let mut owners = data["components"]
                    .as_array()?
                    .iter()
                    .enumerate()
                    .filter(|(_, c)| c["key"] == key);
                let (ordinal, component) = owners.next()?;
                let slot = ui::slot_number(data, ordinal)?;
                let fields = detail["properties"].as_array()?;
                let field = fields.get(index)?;
                let path = field["path"].as_str().filter(|s| !s.is_empty())?;
                if owners.next().is_some()
                    || component["missing"] != false
                    || component["hidden"] != false
                    || component["type"].as_str().is_none_or(str::is_empty)
                    || index >= 12
                    || !detail["page"].is_u64()
                    || field["editable"] != false
                    || !field["flagEdit"].is_null()
                    || !field["numberEdit"].is_null()
                    || !field["coordinateEdit"].is_null()
                    || !field["layerMaskEdit"].is_null()
                    || !field["renderingMaskEdit"].is_null()
                    || !field["revert"].is_null()
                    || fields.iter().filter(|f| f["path"] == path).count() != 1
                {
                    return None;
                }
                let missing = field["kind"] == "reference" && field["referenceStatus"] == "missing";
                if (kind == "reference" && (!missing || !field["targetId"].is_null()))
                    || (kind == "drawer" && (missing || field["unityDrawer"] != true))
                    || (kind == "field" && !preview_field(field))
                {
                    return None;
                }
                (
                    slot,
                    Some(path),
                    component["type"].as_str().unwrap_or_default(),
                )
            }
            _ => return None,
        };
        let route = if kind == "field" {
            if !self.tree_revision.is_u64()
                || self.tree_revision != state["treeRevision"]
                || (state["playing"] == false && !panel.matches_edit_revision(state))
            {
                return None;
            }
            preview_route(panel, path?)?
        } else {
            Value::Null
        };
        // Local control data only. No selection command, file path, asset
        // lookup, object reference or mutation is sent to Unity.
        Some(
            json!({"kind":kind,"index":index,"slot":slot,"path":path,"type":ty,"route":route,
                "key":detail["key"],"signature":data["signature"],"stamp":panel.stamp,
                "page":data["page"],"propertyPage":detail["page"],
                "revision":state["revision"],"treeRevision":state["treeRevision"],"playing":state["playing"]}),
        )
    }

    pub(super) fn accepts_handoff(
        &self,
        owner: &Arc<AtomicU8>,
        ticket: &Option<Arc<()>>,
        shown: &Value,
    ) -> bool {
        Arc::ptr_eq(&self.keys, owner)
            && self.components.accepts(ticket)
            && (shown["kind"] != "field" || ui::exact_path(self).is_some())
            && shown["kind"]
                .as_str()
                .zip(shown["index"].as_u64())
                .and_then(|(kind, i)| self.field_handoff(kind, usize::try_from(i).ok()?))
                .as_ref()
                == Some(shown)
    }

    // Construct only from the revalidated snapshot. Never copy a session
    // handle, opaque stamp, serialized value, absolute path or prefab proof.
    pub(super) fn handoff_location(&self, shown: &Value) -> Option<String> {
        let scene = self.state["selection"]["scene"].as_str()?;
        if !scene.is_empty()
            && (!scene.starts_with("Assets/") && !scene.starts_with("Packages/")
                || scene.contains('\\')
                || scene.split('/').any(|p| matches!(p, "" | "." | "..")))
        {
            return None;
        }
        let hierarchy = ui::exact_path(self)?;
        let source = match shown["kind"].as_str()? {
            "script" => "Missing script".to_owned(),
            kind @ ("reference" | "drawer" | "field") => {
                let issue = match kind {
                    "reference" => "Missing reference",
                    "drawer" => "Unity drawer",
                    _ => "Read-only field",
                };
                let ty = shown["type"].as_str().filter(|ty| !ty.is_empty())?;
                let path = shown["path"].as_str()?;
                format!("{ty}  /  {path}  ·  {issue}")
            }
            _ => return None,
        };
        let phase = if shown["playing"].as_bool()? {
            "Play Mode (temporary)"
        } else {
            "Edit Mode"
        };
        let kind = if scene.is_empty() {
            "Unsaved scene  /  "
        } else {
            ""
        };
        let slot = shown["slot"].as_u64()?;
        let revision = shown["revision"].as_u64()?;
        let text =
            format!("{phase}  ·  Revision {revision}\n{kind}{hierarchy}\n#{slot}  ·  {source}");
        // Names can contain controls. Keep a copied location unambiguous.
        if text.len() > 4096
            || hierarchy
                .chars()
                .chain(source.chars())
                .any(char::is_control)
        {
            return None;
        }
        Some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Editor {
        let mut e = Editor::default();
        e.modern = true;
        e.connected = true;
        e.rows = vec![
            json!({"id":"pier","name":"Pier","depth":0,"scene":"Assets/Pier.unity"}),
            json!({"id":"first","name":"Lantern","depth":1,"scene":"Assets/Pier.unity"}),
            json!({"id":"second","name":"Lantern","depth":1,"scene":"Assets/Pier.unity"}),
        ];
        e.tree.rebuild(&e.rows, false);
        e.tree_revision = json!(27);
        e.state = json!({"componentInspector":1,"playing":false,"epoch":"A","revision":6,"treeRevision":27,
            "selection":e.rows[2],"inspectorStamp":"verified",
            "inspector":{"page":1,"pages":2,"count":10,"signature":"origin","components":[
                {"missing":true,"hidden":false,"key":"missing.8","enabled":null,"toggleable":false,"removable":false},
                {"missing":false,"hidden":false,"key":"renderer","type":"Lab.Signal"}],
                "detail":{"key":"renderer","page":2,"nested":{"sourcePage":1},"properties":[
                    {"path":"anchors.Array.data[12]","kind":"reference","referenceStatus":"missing","editable":false},
                    {"path":"anchors.Array.data[13]","kind":"reference","referenceStatus":"empty","editable":false}]}}});
        e.components.update(&e.state, true);
        e
    }

    fn preview_fixture() -> Editor {
        let mut e = fixture();
        let data = &mut e.components.data;
        data["components"][0] =
            json!({"missing":false,"hidden":false,"key":"other","type":"Lab.Signal"});
        data["detail"] = json!({
            "key":"renderer","page":1,"pages":2,
            "nested":{"signature":"origin","sourcePage":3,"index":2,"trail":[7,18]},
            "parentPath":"anchors","elementCount":13,
            "properties":[{"kind":"summary","path":"anchors.Array.data[12]","value":"private contents",
                            "editable":false,"reason":"Open in Unity."}]
        });
        e
    }

    #[test]
    fn field_handoff_identifies_the_exact_component_and_never_copies_its_value() {
        let e = preview_fixture();
        let action = e.field_handoff("field", 0).unwrap();
        assert_eq!(action["slot"], 10);
        assert_eq!(action["propertyPage"], 1);
        assert_eq!(action["route"], json!([3, 2, [7, 18]]));
        assert!(e.accepts_handoff(&e.keys, &e.components.token, &action));
        assert_eq!(e.handoff_location(&action).unwrap(),
            "Edit Mode  ·  Revision 6\nPier.unity  /  Pier  /  Lantern  ·  2\n#10  ·  Lab.Signal  /  anchors.Array.data[12]  ·  Read-only field");
        assert!(!action.to_string().contains("private contents"));
        assert!(e.field_handoff("drawer", 0).is_none());
        assert!(e.field_handoff("field", 1).is_none());
    }

    #[test]
    fn field_handoff_never_survives_a_component_swap_or_interrupted_attachment() {
        for race in [
            "hidden twin",
            "duplicate",
            "other instance",
            "reordered",
            "stale path",
            "other parent",
            "other trail",
            "bad trail",
            "reordered root",
            "stale page",
            "short page",
            "invalid count",
            "hidden",
            "type",
            "component token",
            "owner",
            "mode",
            "pending",
            "stale revision",
            "tree",
            "capture",
            "selection",
        ] {
            let mut e = preview_fixture();
            let ticket = e.components.token.clone();
            let owner = e.keys.clone();
            let shown = e.field_handoff("field", 0).unwrap();
            assert!(e.accepts_handoff(&owner, &ticket, &shown));
            let data = &mut e.components.data;
            match race {
                "hidden twin" => {
                    data["components"][0]["key"] = json!("renderer");
                    data["components"][0]["hidden"] = json!(true);
                }
                "duplicate" => data["components"][0]["key"] = json!("renderer"),
                "other instance" => data["detail"]["key"] = json!("other"),
                "reordered" => data["components"].as_array_mut().unwrap().swap(0, 1),
                "stale path" => {
                    data["detail"]["properties"][0]["path"] = json!("anchors.Array.data[11]")
                }
                "other parent" => data["detail"]["parentPath"] = json!("other"),
                "other trail" => data["detail"]["nested"]["trail"][1] = json!(17),
                "bad trail" => data["detail"]["nested"]["trail"][1] = json!("invalid"),
                "reordered root" => data["detail"]["nested"]["index"] = json!(1),
                "stale page" => data["detail"]["page"] = json!(2),
                "short page" => data["detail"]["page"] = json!(0),
                "invalid count" => data["detail"]["elementCount"] = json!(14),
                "hidden" => data["components"][1]["hidden"] = json!(true),
                "type" => data["components"][1]["type"] = json!("Other.Signal"),
                "component token" => e.components.renew(),
                "owner" => e.keys = Arc::new(AtomicU8::new(0)),
                "mode" => e.state["playing"] = json!(true),
                "pending" => e.components.pending = true,
                "stale revision" => e.state["revision"] = json!(7),
                "tree" => e.tree_revision = json!(26),
                "capture" => e.capture = true,
                "selection" => e.state["selection"] = e.rows[1].clone(),
                _ => unreachable!(),
            }
            assert!(!e.accepts_handoff(&owner, &ticket, &shown), "{race}");
        }
    }

    #[test]
    fn only_plain_read_only_summaries_get_the_supported_handoff() {
        let mut e = preview_fixture();
        e.components.data["detail"] = json!({"key":"renderer","page":0,"pages":1,
            "properties":[{"path":"curve","kind":"summary","editable":false,"value":"AnimationCurve"}]});
        let shown = e.field_handoff("field", 0).unwrap();
        assert!(shown["route"].is_null());
        let owner = e.keys.clone();
        let ticket = e.components.token.clone();
        let original = e.components.data["detail"]["properties"][0].clone();
        for (key, value) in [
            ("editable", json!(true)),
            ("layerMaskEdit", json!(1)),
            ("flagEdit", json!({"version":1})),
            ("numberEdit", json!("UInt64")),
            ("coordinateEdit", json!("Bounds")),
            ("kind", json!("enum")),
            ("unityDrawer", json!(true)),
            ("revert", json!({})),
            ("browseChildren", json!(true)),
            ("targetId", json!("n")),
        ] {
            let mut field = original.clone();
            field[key] = value;
            e.components.data["detail"]["properties"][0] = field;
            assert!(!e.accepts_handoff(&owner, &ticket, &shown), "{key}");
        }
    }

    #[test]
    fn handoff_rejects_other_floating_windows_and_blur_then_reactivation() {
        let focus = HandoffFocus::new(2);
        assert!(focus.owns(Some(2)));
        assert!(!focus.owns(None));
        assert!(!focus.owns(Some(1)));
        assert!(!focus.owns(Some(3)));
        let watcher = focus.clone();
        watcher.retire();
        assert!(!focus.owns(Some(2)));
        assert!(HandoffFocus::new(2).owns(Some(2)));
    }

    #[test]
    fn missing_script_handoff_never_targets_a_new_slot_or_another_selection() {
        let mut e = fixture();
        let ticket = e.components.token.clone();
        let action = e.field_handoff("script", 0).unwrap();
        assert_eq!(action["slot"], 9);
        assert!(e.accepts_handoff(&e.keys, &ticket, &action));
        assert!(e.field_handoff("script", 1).is_none());
        e.state["selection"]["id"] = json!("first");
        assert!(!e.accepts_handoff(&e.keys, &ticket, &action));
        e.state["selection"]["id"] = json!("second");
        e.components.data["components"][0]["missing"] = json!(false);
        assert!(!e.accepts_handoff(&e.keys, &ticket, &action));
        e.components.data["components"][0]["missing"] = json!(true);
        e.components.renew();
        assert!(!e.accepts_handoff(&e.keys, &ticket, &action));
    }

    #[test]
    fn broken_nested_reference_is_distinct_from_an_empty_or_resolved_link() {
        let mut e = fixture();
        let ticket = e.components.token.clone();
        let action = e.field_handoff("reference", 0).unwrap();
        assert!(e.accepts_handoff(&e.keys, &ticket, &action));
        assert_eq!(action["slot"], 10);
        assert!(action.get("id").is_none() && action.get("targetId").is_none());
        assert!(e.field_handoff("reference", 1).is_none());
        assert!(e.component_reference(0).is_err());
        e.state["revision"] = json!(7);
        assert!(!e.accepts_handoff(&e.keys, &ticket, &action));
        e.state["revision"] = json!(6);
        let field = &mut e.components.data["detail"]["properties"][0];
        field["referenceStatus"] = json!("scene");
        field["targetId"] = json!("GlobalObjectId_new");
        assert!(!e.accepts_handoff(&e.keys, &ticket, &action));
    }

    fn drawer() -> Editor {
        let mut e = fixture();
        e.components.data["detail"]["nested"] = Value::Null;
        e.components.data["detail"]["properties"][0] = json!({
            "path":"m_ControlPath","kind":"string","editable":false,
            "value":"<Gamepad>/buttonSouth","unityDrawer":true
        });
        e
    }

    #[test]
    fn copy_path_identifies_the_second_twin_and_exact_nested_field_without_serialized_values() {
        let e = fixture();
        let script = e.field_handoff("script", 0).unwrap();
        let field = e.field_handoff("reference", 0).unwrap();
        let prefix = "Edit Mode  ·  Revision 6\nPier.unity  /  Pier  /  Lantern  ·  2\n";
        assert_eq!(
            e.handoff_location(&script).unwrap(),
            format!("{prefix}#9  ·  Missing script")
        );
        assert_eq!(
            e.handoff_location(&field).unwrap(),
            format!("{prefix}#10  ·  Lab.Signal  /  anchors.Array.data[12]  ·  Missing reference")
        );
        let e = drawer();
        let action = e.field_handoff("drawer", 0).unwrap();
        assert_eq!(
            e.handoff_location(&action).unwrap(),
            format!("{prefix}#10  ·  Lab.Signal  /  m_ControlPath  ·  Unity drawer")
        );
        assert!(!action.to_string().contains("buttonSouth"));
    }

    #[test]
    fn drawer_handoff_rechecks_each_guard_before_open_or_copy() {
        for race in [
            "owner",
            "epoch",
            "revision",
            "tree",
            "stamp",
            "signature",
            "selection",
            "group",
            "page",
            "path",
            "editable",
            "drawer",
            "coordinate",
            "proof",
            "ambiguous",
            "busy",
            "capture",
            "pending",
            "modal",
            "mode",
            "panel",
            "reconnect",
        ] {
            let mut e = drawer();
            let ticket = e.components.token.clone();
            let owner = e.keys.clone();
            let action = e.field_handoff("drawer", 0).unwrap();
            assert!(e.accepts_handoff(&owner, &ticket, &action));
            let page = &mut e.components.data;
            match race {
                "owner" => e.keys = Arc::new(AtomicU8::new(0)),
                "epoch" => e.state["epoch"] = json!("B"),
                "revision" => e.state["revision"] = json!(7),
                "tree" => e.state["treeRevision"] = json!(28),
                "stamp" => e.state["inspectorStamp"] = json!("new"),
                "signature" => page["signature"] = json!("different"),
                "selection" => e.state["selection"] = e.rows[1].clone(),
                "group" => e.state["selectionGroup"] = json!({"members":[]}),
                "page" => page["detail"]["page"] = json!(0),
                "path" => page["detail"]["properties"][0]["path"] = json!("other"),
                "editable" => page["detail"]["properties"][0]["editable"] = json!(true),
                "drawer" => page["detail"]["properties"][0]["unityDrawer"] = json!(false),
                "coordinate" => {
                    page["detail"]["properties"][0]["coordinateEdit"] = json!("RectInt")
                }
                "proof" => page["detail"]["properties"][0]["revert"] = json!({"proof":"invalid"}),
                "ambiguous" => page["detail"]["properties"][1]["path"] = json!("m_ControlPath"),
                "busy" => e.busy = true,
                "capture" => e.capture = true,
                "pending" => e.components.pending = true,
                "modal" => e.components.confirm = Some(json!({})),
                "mode" => e.state["playing"] = json!(true),
                "panel" => e.components.renew(),
                "reconnect" => e.connected = false,
                _ => unreachable!(),
            }
            assert!(!e.accepts_handoff(&owner, &ticket, &action), "{race}");
        }
    }

    #[test]
    fn play_location_cannot_survive_stop_even_with_same_named_objects_and_equal_revision() {
        let mut e = fixture();
        e.state["playing"] = json!(true);
        e.components.update(&e.state, true);
        let ticket = e.components.token.clone();
        let action = e.field_handoff("reference", 0).unwrap();
        assert!(e.accepts_handoff(&e.keys, &ticket, &action));
        assert!(e
            .handoff_location(&action)
            .unwrap()
            .starts_with("Play Mode (temporary)"));
        e.state["playing"] = json!(false);
        e.components.update(&e.state, true);
        assert!(!e.accepts_handoff(&e.keys, &ticket, &action));
        let current = e.field_handoff("reference", 0).unwrap();
        assert_ne!(action, current);
        assert!(e
            .handoff_location(&current)
            .unwrap()
            .starts_with("Edit Mode"));
    }

    #[test]
    fn location_does_not_guess_a_path_from_stale_ambiguous_or_invalid_hierarchy_data() {
        for race in [
            "late",
            "ambiguous",
            "renamed",
            "absolute",
            "traversal",
            "multiline",
        ] {
            let mut e = fixture();
            match race {
                "late" => e.tree_revision = json!(26),
                "ambiguous" => e.rows.push(e.rows[2].clone()),
                "renamed" => e.rows[2]["name"] = json!("Other"),
                "absolute" | "traversal" => {
                    e.rows[2]["scene"] = json!(if race == "absolute" {
                        "/sensitive/scene.unity"
                    } else {
                        "Assets/../hidden.unity"
                    });
                    e.state["selection"] = e.rows[2].clone();
                    e.components.update(&e.state, true);
                }
                "multiline" => e.rows[0]["name"] = json!("Pier\nOther"),
                _ => unreachable!(),
            }
            e.tree.rebuild(&e.rows, false);
            let action = e.field_handoff("reference", 0).unwrap();
            assert!(e.handoff_location(&action).is_none(), "{race}");
        }
    }
}
