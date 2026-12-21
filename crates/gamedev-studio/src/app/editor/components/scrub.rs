//! Bind a scalar drag to the exact Unity object and value seen at paint.
//! A poll, project switch or second pane can otherwise change the target
//! after the listener captures the old number, but before pointer-down.
use super::*;

pub(in crate::app::editor) struct Scrub {
    owner: Arc<AtomicU8>,
    epoch: String,
    revision: u64,
    id: String,
    scene: String,
}

impl Scrub {
    pub(in crate::app::editor) fn painted(e: &Editor) -> Option<Arc<Self>> {
        let state = &e.state;
        let selected = &state["selection"];
        if !e.connected
            || !e.modern
            || state["playing"] != false
            || !state["selectionGroup"].is_null()
            || !selected["hierarchyIssue"].is_null()
        {
            return None;
        }
        Some(Arc::new(Self {
            owner: e.keys.clone(),
            epoch: state["epoch"]
                .as_str()
                .filter(|s| !s.is_empty())?
                .to_owned(),
            revision: state["revision"].as_u64().filter(|v| *v > 0)?,
            id: selected["id"]
                .as_str()
                .filter(|s| !s.is_empty())?
                .to_owned(),
            scene: selected["scene"].as_str()?.to_owned(),
        }))
    }

    pub(in crate::app::editor) fn current(
        &self,
        e: &Editor,
        field: &str,
        axis: usize,
        value: f64,
    ) -> bool {
        let state = &e.state;
        let selected = &state["selection"];
        let scalar = match field {
            "light" if axis == 0 && state["propertyEditing"] == true => selected["light"].as_f64(),
            "position" | "rotation" | "scale" if axis < 3 => selected[field][axis].as_f64(),
            _ => return false,
        };
        Arc::ptr_eq(&self.owner, &e.keys)
            && !e.busy
            && e.connected
            && e.modern
            && !e.capture
            && !e.save_unconfirmed
            && !e.components.pending
            && e.components.field.is_none()
            && e.components.confirm.is_none()
            && e.keyboard.is_none()
            && e.rename.is_none()
            && e.delete_review.is_none()
            && e.drag.is_none()
            && e.camera_drag.is_none()
            && e.resizing.is_none()
            && state["playing"] == false
            && state["selectionGroup"].is_null()
            && state["epoch"] == self.epoch
            && state["revision"] == self.revision
            && selected["hierarchyIssue"].is_null()
            && selected["id"] == self.id
            && selected["scene"] == self.scene
            && scalar == Some(value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Editor {
        let mut e = Editor::default();
        e.connected = true;
        e.modern = true;
        e.state = json!({"epoch":"A","revision":41,"playing":false,"propertyEditing":true,
            "selectionGroup":null,"selection":{"id":"lamp-A","scene":"pier","name":"Lantern","hierarchyIssue":null,
              "position":[2,3,4],"rotation":[0,0,0],"scale":[1,1,1],"light":2}});
        e
    }

    #[test]
    fn inspector_scrub_refuses_same_named_replacements_or_stale_scalar() {
        let mut e = fixture();
        let shown = Scrub::painted(&e).unwrap();
        assert!(shown.current(&e, "position", 0, 2.));
        assert!(shown.current(&e, "light", 0, 2.));
        for (path, replacement) in [
            ("/epoch", json!("B")),
            ("/revision", json!(42)),
            ("/playing", json!(true)),
            ("/selection/id", json!("lamp-B")),
            ("/selection/scene", json!("another pier")),
            ("/selection/position/0", json!(2.00000001)),
            ("/selection/hierarchyIssue", json!("Locked")),
            ("/selectionGroup", json!({"count":2})),
        ] {
            let original = e.state.clone();
            *e.state.pointer_mut(path).unwrap() = replacement;
            assert!(!shown.current(&e, "position", 0, 2.), "{path}");
            e.state = original;
        }
        e.keys = Arc::default();
        assert!(!shown.current(&e, "position", 0, 2.));
    }

    #[test]
    fn inspector_scrub_refuses_capture_modal_or_missing_capability() {
        let mut e = fixture();
        let shown = Scrub::painted(&e).unwrap();
        e.capture = true;
        assert!(!shown.current(&e, "scale", 2, 1.));
        e.capture = false;
        e.components.confirm = Some(json!({"op":"remove"}));
        assert!(!shown.current(&e, "scale", 2, 1.));
        e.components.confirm = None;
        e.state["propertyEditing"] = json!(false);
        assert!(!shown.current(&e, "light", 0, 2.));
        assert!(shown.current(&e, "scale", 2, 1.));
        e.state["selection"]["hierarchyIssue"] = json!("Show the object in Unity.");
        assert!(Scrub::painted(&e).is_none());
        assert!(!shown.current(&e, "scale", 2, 1.));
    }
}
