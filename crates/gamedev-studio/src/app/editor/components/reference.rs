//! A link is valid only on the component page that supplied the target ID.
//! Select through the existing project-scoped queue. Unity re-reads this
//! exact source field and checks the target before changing Selection.
use super::*;

impl Editor {
    pub(super) fn component_reference(&self, index: usize) -> Result<Value> {
        let c = &self.components;
        ensure!(
            self.connected
                && self.modern
                && !self.busy
                && !self.save_unconfirmed
                && !self.capture
                && self.drag.is_none()
                && self.camera_drag.is_none()
                && self.resizing.is_none()
                && c.token.is_some()
                && self.state["playing"] == false
                && !c.pending
                && c.field.is_none()
                && c.confirm.is_none()
                && c.catalog.is_null()
                && !c.origin.is_null()
                && c.origin == identity(&self.state)
                && !c.stamp.is_null()
                && c.stamp == self.state["inspectorStamp"]
                && self.state["revision"].is_u64(),
            "Refresh the selected component in Edit Mode."
        );
        ensure!(
            self.tree.search.is_none(),
            "Close Hierarchy search before following a reference."
        );
        ensure!(
            self.tree_revision.is_u64() && self.tree_revision == self.state["treeRevision"],
            "Wait for the Hierarchy to refresh."
        );

        let detail = &c.data["detail"];
        let field = &detail["properties"][index];
        let source = &self.state["selection"];
        let target = field["targetId"].as_str().unwrap_or_default();
        ensure!(
            detail["nested"].is_null()
                && index < 12
                && field["kind"] == "reference"
                && field["referenceStatus"] == "scene"
                && field["editable"] == false
                && target.starts_with("GlobalObjectId_")
                && source["id"] != target
                && source["scene"].as_str().is_some_and(|s| !s.is_empty())
                && detail["key"].as_str().is_some_and(|k| !k.is_empty())
                && detail["page"].is_u64()
                && c.data["signature"].as_str().is_some_and(|s| !s.is_empty()),
            "Refresh this reference in Unity."
        );
        let mut matches = self.rows.iter().filter(|r| r["id"] == target);
        ensure!(
            matches
                .next()
                .is_some_and(|r| r["scene"] == source["scene"])
                && matches.next().is_none(),
            "This target is outside the current Hierarchy snapshot. Open it in Unity."
        );
        Ok(json!({
            "op":"findReference", "id":target, "treeRevision":self.tree_revision,
            "revision":self.state["revision"],
            "fromInspector":{
                "source":source["id"], "signature":c.data["signature"],
                "key":detail["key"], "propertyPage":detail["page"], "index":index
            }
        }))
    }

    pub(super) fn find_component_reference(&mut self, mut request: Value) {
        // The component ticket is checked by component_action. Also bind the
        // button to the snapshot/revision that was actually painted.
        let current = request["fromInspector"]["index"]
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .and_then(|i| self.component_reference(i).ok());
        if current.as_ref() != Some(&request) {
            self.components.notice = "Reference changed. Refresh the component.".into();
            return;
        }
        let Some(fields) = request.as_object_mut() else {
            return;
        };
        fields.remove("op");
        self.components.renew();
        self.release();
        self.object("select", request);
        if self.busy {
            self.maximized = false;
            self.dock.tree = true;
            self.panel = Panel::Hierarchy;
        } else {
            self.components.notice = "Unity unavailable. Refresh the component.".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> Editor {
        let mut editor = Editor {
            connected: true,
            modern: true,
            tree_revision: json!(6),
            state: json!({
                "epoch":"editor", "treeRevision":6, "revision":9, "playing":false,
                "componentInspector":1, "inspectorStamp":"stamp",
                "selection":{"id":"source","scene":"A"},
                "inspector":{"signature":"read","components":[],
                    "detail":{"key":"joint","page":2,"properties":[
                        {"kind":"reference","referenceStatus":"scene","editable":false,
                         "targetId":"GlobalObjectId_second","value":"Twin (Rigidbody)"}
                    ]}}
            }),
            rows: vec![
                json!({"id":"GlobalObjectId_first", "scene":"A", "name":"Twin"}),
                json!({"id":"GlobalObjectId_second","scene":"A", "name":"Twin"}),
            ],
            ..Default::default()
        };
        editor.components.update(&editor.state, true);
        editor
    }

    #[test]
    fn component_reference_dispatches_once_and_uses_the_target_id_not_the_label() {
        let mut editor = fixture();
        let (send, requests) = async_channel::bounded(2);
        editor.link = Some(Connection {
            root: Default::default(),
            send,
            updates: async_channel::bounded(1).1,
            frames: async_channel::bounded(1).1,
            game: async_channel::bounded(1).1,
        });
        let action = editor.component_reference(0).unwrap();
        let ticket = editor.components.token.clone();
        let mut stale = action.clone();
        stale["treeRevision"] = json!(5);
        editor.find_component_reference(stale);
        assert!(requests.is_empty());
        editor.find_component_reference(action.clone());
        editor.find_component_reference(action);
        let (Operation::Objects(args), _) = requests.try_recv().unwrap() else {
            panic!("Expected one selection");
        };
        assert_eq!(args["action"], "select");
        assert_eq!(args["id"], "GlobalObjectId_second");
        assert_eq!(args["fromInspector"]["source"], "source");
        assert_eq!(args["fromInspector"]["signature"], "read");
        assert_eq!(args["fromInspector"]["propertyPage"], 2);
        assert_eq!(args["revision"], 9);
        assert_eq!(args["treeRevision"], 6);
        assert!(!args.to_string().contains("Twin"));
        assert!(requests.is_empty() && !editor.components.accepts(&ticket));
        assert!(editor.dock.tree && editor.panel == Panel::Hierarchy);
        assert_eq!(editor.state["selection"]["id"], "source");
    }

    #[test]
    fn component_reference_rejects_stale_external_ambiguous_and_unverified_targets() {
        for scenario in [
            "signature",
            "stamp",
            "epoch",
            "owner",
            "scene",
            "tree",
            "missing",
            "duplicate",
            "capture",
            "old-bridge",
            "unsaved",
            "play",
            "busy",
            "disconnect",
            "unsupported",
            "save",
        ] {
            let mut editor = fixture();
            match scenario {
                "signature" => editor.components.data["signature"] = Value::Null,
                "stamp" => editor.state["inspectorStamp"] = json!("changed"),
                "epoch" => editor.state["epoch"] = json!("new"),
                "owner" => editor.state["selection"]["id"] = json!("other"),
                "scene" => editor.rows[1]["scene"] = json!("B"),
                "tree" => editor.tree_revision = json!(7),
                "missing" => editor.rows.truncate(1),
                "duplicate" => editor.rows.push(editor.rows[1].clone()),
                "capture" => editor.capture = true,
                "old-bridge" => editor.modern = false,
                "unsaved" => {
                    editor.components.data["detail"]["properties"][0]["targetId"] = json!("temp");
                    editor.rows[1]["id"] = json!("temp");
                }
                "play" => editor.state["playing"] = json!(true),
                "busy" => editor.busy = true,
                "disconnect" => editor.connected = false,
                "unsupported" => {
                    editor.components.data["detail"]["properties"][0]["referenceStatus"] =
                        json!("asset");
                }
                _ => editor.save_unconfirmed = true,
            }
            assert!(editor.component_reference(0).is_err(), "{scenario}");
        }
        assert!(fixture().component_reference(12).is_err());
    }
}
