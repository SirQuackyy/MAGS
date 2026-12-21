//! Unity can read the selected runtime object without changing it. The only
//! wire action for this workflow is inspect/read. It is an explicit snapshot,
//! with no subscription or draft to apply after Stop.
use super::*;

fn only_page_fields(request: &Value) -> bool {
    request["op"] == "read"
        && request["page"].is_u64()
        && request.as_object().is_some_and(|q| {
            q.keys().all(|k| {
                matches!(
                    k.as_str(),
                    "op" | "page"
                        | "key"
                        | "propertyPage"
                        | "browse"
                        | "fieldFind"
                        | "expectedSlots"
                        | "focusSlot"
                        | "nested"
                )
            })
        })
}

impl Editor {
    pub(super) fn runtime_inspector_browse(&self, op: &str) -> bool {
        let c = &self.components;
        matches!(op, "read" | "findAttached" | "findField" | "jumpToChild")
            && self.connected
            && self.modern
            && !self.busy
            && !self.capture
            && !self.save_unconfirmed
            && self.drag.is_none()
            && self.camera_drag.is_none()
            && self.resizing.is_none()
            && self.keyboard.is_none()
            && self.rename.is_none()
            && self.delete_review.is_none()
            && self.state["playing"] == true
            && self.state["epoch"].as_str().is_some_and(|s| !s.is_empty())
            && self.state["revision"].is_u64()
            && self.state["selectionGroup"].is_null()
            && !c.pending
            && c.field.is_none()
            && c.confirm.is_none()
            && c.catalog.is_null()
            && !c.origin.is_null()
            && c.origin == identity(&self.state)
            && c.token.is_some()
    }

    pub(super) fn send_inspector_request(&mut self, ticket: &Option<Arc<()>>, request: Value) {
        // The read-only text actions above first open a local input. Only
        // their resolved page reads may reach the Editor, bound to its own
        // current selection. Reject injected command or target overrides.
        if !self.components.accepts(ticket)
            || !self.components.valid_field_request(&request)
            || (request["op"] == element::OP && !element::valid(&self.components.data, &request))
            || (scoped_offer(&request)
                && (!matches_offer(&self.components.catalog, &request)
                    || !owns_offer(&self.state, &request)))
            || self.components.origin != identity(&self.state)
            // Editor::object fills in the current revision. Never let a
            // reviewed write acquire a different one at that boundary.
            || (request["op"] != "read" && !self.components.matches_edit_revision(&self.state))
            || (self.state["playing"] != false
                && (!self.runtime_inspector_browse("read") || !only_page_fields(&request)))
        {
            return;
        }
        self.components.notice.clear();
        self.components.renew();
        self.release();
        self.panel = Panel::Inspector;
        self.object("inspect", request);
        self.components.pending = self.busy;
        if !self.busy {
            self.components.notice = "Editor unavailable. Refresh before trying again.".into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture() -> (Editor, async_channel::Receiver<(Operation, Instant)>) {
        let (send, requests) = async_channel::bounded(2);
        let mut e = Editor {
            connected: true,
            modern: true,
            mode: Mode::Playtest,
            link: Some(Connection {
                root: Default::default(),
                send,
                updates: async_channel::bounded(1).1,
                frames: async_channel::bounded(1).1,
                game: async_channel::bounded(1).1,
            }),
            state: json!({"componentInspector":1,"playing":true,"paused":false,
                "selection":{"id":"second","scene":"Assets/Pier.unity","name":"Lantern"},
                "epoch":"only","revision":9,"inspectorStamp":"visible",
                "inspector":{"signature":"source","slotSummary":{"missing":1},"components":[],
                "page":2,"detail":{"key":"script.7","page":3,"properties":[
                    {"path":"samples","browseChildren":true,"editable":false}]}}}),
            ..Default::default()
        };
        e.components.update(&e.state, true);
        (e, requests)
    }

    #[test]
    fn play_browse_sends_one_read_of_the_exact_selected_page_and_no_selection_command() {
        for paused in [true, false] {
            for view in ["attached", "child", "slot", "jump", "back"] {
                let (mut e, requests) = fixture();
                e.state["paused"] = json!(paused);
                let token = e.components.token.clone();
                let c = &mut e.components;
                let read = match view {
                    "attached" => c.browse_attached("missing", "", 0).unwrap(),
                    "child" => c.browse_child(0).unwrap(),
                    "slot" => json!({"op":"read","page":2,"key":"script.7","propertyPage":0}),
                    "jump" | "back" => {
                        let page = c.browse_child(0).unwrap();
                        c.data["detail"]["nested"] = page["nested"].clone();
                        c.data["detail"]["elementCount"] = json!(25);
                        c.data["detail"]["pages"] = json!(3);
                        if view == "jump" {
                            c.jump_to_child("24").unwrap()
                        } else {
                            c.browse_parent().unwrap()
                        }
                    }
                    _ => unreachable!(),
                };
                assert!(e.runtime_inspector_browse("read"));
                e.send_inspector_request(&token, read.clone());
                e.send_inspector_request(&token, read.clone());
                assert!(e.busy && e.components.pending && !e.components.accepts(&token));
                let (Operation::Objects(args), _) = requests.try_recv().unwrap() else {
                    panic!("Expected a single Inspector read")
                };
                let mut expected = read;
                expected["action"] = json!("inspect");
                expected["id"] = json!("second");
                expected["revision"] = json!(9);
                assert_eq!(args, expected, "{view}");
                assert!(requests.is_empty());
            }
        }
    }

    #[test]
    fn runtime_dispatch_refuses_authoring_commands_catalog_and_target_injection() {
        let (mut e, requests) = fixture();
        let token = e.components.token.clone();
        for op in ["read", "findAttached", "findField", "jumpToChild"] {
            assert!(e.runtime_inspector_browse(op));
        }
        for op in [
            "toggle",
            "add",
            "remove",
            "set",
            "revert",
            "edit",
            "search",
            "catalog",
            "confirm",
            "findReference",
            "select",
            "save",
            "undo",
            "reset",
            "deleteObject",
            "unknown",
        ] {
            assert!(!e.runtime_inspector_browse(op), "{op}");
            e.send_inspector_request(&token, json!({"op":op,"page":0}));
        }
        for name in [
            "id",
            "action",
            "editorEpoch",
            "value",
            "type",
            "proof",
            "signature",
            "revision",
        ] {
            let mut read = json!({"op":"read","page":0});
            read[name] = json!("injected");
            e.send_inspector_request(&token, read);
        }
        assert!(requests.is_empty() && !e.busy && e.components.accepts(&token));
    }

    #[test]
    fn captured_game_pending_action_and_stale_mode_never_release_input_or_enqueue_reads() {
        for case in [
            "captured",
            "stopped",
            "reconnected",
            "unknown",
            "another",
            "group",
            "pending",
            "prior",
            "save",
        ] {
            let (mut e, requests) = fixture();
            let token = e.components.token.clone();
            e.keys.store(73, Ordering::Release);
            match case {
                "captured" => e.capture = true,
                "stopped" => e.state["playing"] = json!(false),
                "reconnected" => e.state["epoch"] = json!("another"),
                "unknown" => e.state["playing"] = Value::Null,
                "another" => e.state["selection"]["id"] = json!("first"),
                "group" => e.state["selectionGroup"] = json!({"count":2}),
                "pending" => e.components.pending = true,
                "prior" => e.components.renew(),
                "save" => e.save_unconfirmed = true,
                _ => unreachable!(),
            }
            e.send_inspector_request(&token, json!({"op":"read","page":2}));
            assert!(requests.is_empty() && !e.busy, "{case}");
            assert_eq!(e.keys.load(Ordering::Acquire), 73, "{case}");
            assert_eq!(e.capture, case == "captured");
        }
    }

    #[test]
    fn runtime_read_failure_drops_the_previous_payload_and_requires_a_new_manual_read() {
        let (mut e, requests) = fixture();
        let token = e.components.token.clone();
        e.send_inspector_request(&token, json!({"op":"read","page":2}));
        let (op, start) = requests.try_recv().unwrap();
        e.received(Reply::Result(
            op,
            Err(anyhow::anyhow!("stale revision")),
            start,
        ));
        e.components.update(&e.state, true);
        assert!(e.components.data.is_null() && !e.components.accepts(&token));
        assert!(e.components.notice.contains("Pause and refresh"));
        assert!(e
            .inspector_notice()
            .contains(&shortcuts::key(Command::Pause)));
        e.capture = true;
        assert!(e.inspector_notice().contains("Esc"));
        e.capture = false;
        e.state["paused"] = json!(true);
        let notice = e.inspector_notice();
        assert!(notice.contains("paused") && notice.contains("↻") && notice.contains("reopen"));
        e.state["selection"]["id"] = json!("first");
        assert!(!e.inspector_notice().contains("paused"));
        assert!(!e.busy && !e.components.pending);
        assert!(requests.is_empty());
    }

    #[test]
    fn stop_retires_the_runtime_card_and_its_selection_even_when_the_editor_epoch_stays_the_same() {
        let (mut e, requests) = fixture();
        let token = e.components.token.clone();
        let mut stopped = e.state.clone();
        stopped["playing"] = json!(false);
        stopped["inspector"]["detail"] = Value::Null;
        e.received(Reply::Poll(stopped));
        e.components.update(&e.state, true);
        e.send_inspector_request(&token, json!({"op":"read","page":2}));
        assert!(e.components.data["detail"].is_null() && !e.components.accepts(&token));
        assert!(!e.runtime_inspector_browse("read"));
        assert!(requests.is_empty());
    }

    fn sample() -> Value {
        json!({"op":"read","page":2,"key":"script.7","propertyPage":3})
    }

    fn readback(e: &Editor) -> Value {
        let mut reply = e.state.clone();
        reply["inspector"]["components"] = json!([
            {"key":"script.7","missing":false,"hidden":false},
        ]);
        reply["inspector"]["detail"]["properties"][0]["label"] = json!("New page");
        reply
    }

    #[test]
    fn write_cannot_rebind_during_poll_then_valid_readback_keeps_its_new_revision() {
        let (mut e, requests) = fixture();
        e.state["playing"] = json!(false);
        e.components.update(&e.state, true);
        let old = e.components.token.clone();
        let request = json!({"op":"set","key":"script.7","path":"enabled","value":true});
        for revision in [json!(10), Value::Null, json!(0), json!("9")] {
            e.state["revision"] = revision;
            e.send_inspector_request(&old, request.clone());
            assert!(requests.is_empty() && !e.busy && !e.components.pending);
        }
        e.state["revision"] = json!(10);
        e.components.update(&e.state, true);
        e.send_inspector_request(&old, request.clone());
        assert!(requests.is_empty());
        let fresh = e.components.token.clone();
        e.send_inspector_request(&fresh, request);
        let (op, start) = requests.try_recv().unwrap();
        assert!(matches!(&op, Operation::Objects(a) if a["revision"] == 10));
        let mut after = readback(&e);
        after["componentEdited"] = json!(true);
        after["revision"] = json!(12);
        e.received(Reply::Result(op, Ok(after), start));
        e.components.update(&e.state, true);
        let token = e.components.token.clone();
        let mut status = e.state.clone();
        status["inspector"]["detail"] = Value::Null;
        status["componentEdited"] = Value::Null;
        e.received(Reply::Poll(status));
        e.components.update(&e.state, true);
        assert!(e.components.accepts(&token) && e.components.matches_edit_revision(&e.state));
        assert_eq!(
            e.components.data["detail"]["properties"][0]["label"],
            "New page"
        );
        assert!(requests.is_empty() && !e.busy && !e.components.pending);
    }

    #[test]
    fn added_card_is_revealed_once_and_never_rebound_to_a_duplicate_or_another_owner() {
        let ty = "UnityEngine.BoxCollider, UnityEngine.PhysicsModule";
        for case in ["fresh", "legacy", "other", "duplicate"] {
            let (mut e, requests) = fixture();
            e.state["playing"] = json!(false);
            e.state["inspector"] = json!({"signature":"old","page":0,"pages":1,"count":1,
                "components":[{"key":"only.1","type":"UnityEngine.BoxCollider"}]});
            e.components.update(&e.state, true);
            let token = e.components.token.clone();
            e.send_inspector_request(
                &token,
                json!({"op":"add","type":ty,"page":0,"signature":"old"}),
            );
            let (op, start) = requests.try_recv().unwrap();
            let mut result = e.state.clone();
            result["revision"] = json!(10);
            result["componentEdited"] = json!(true);
            result["inspectorStamp"] = json!("new");
            let mut added = json!({"signature":"new","count":2,"page":0,"pages":1,"focusSlot":2,
                "components":[{"key":"only.1","type":"UnityEngine.BoxCollider"},
                    {"key":"only.2","type":"UnityEngine.BoxCollider","hidden":false,"missing":false}],
                "added":{"slot":2,"key":"only.2","type":ty},
                "detail":{"key":"only.2","page":0,"pages":1,"properties":[]}});
            match case {
                "duplicate" => added["detail"]["key"] = json!("only.1"),
                "other" => result["selection"]["id"] = json!("other"),
                "legacy" => {
                    for field in ["detail", "focusSlot", "added"] {
                        added[field] = Value::Null;
                    }
                }
                _ => {}
            }
            result["inspector"] = added;
            e.received(Reply::Result(op, Ok(result), start));
            e.components.update(&e.state, true);
            assert_eq!(e.state["selection"]["id"], "second");
            assert_eq!(
                e.components.reveal_slot.get(),
                (case == "fresh").then_some(2),
                "{case}"
            );
            if case == "fresh" {
                assert_eq!(e.components.data["detail"]["key"], "only.2");
                assert!(e.components.notice.contains("#2"));
            } else {
                assert!(e.components.data["detail"].is_null(), "{case}");
            }
            assert!(
                !e.components.pending && !e.busy && requests.is_empty(),
                "{case}"
            );
        }
    }

    #[test]
    fn stale_read_is_not_reinstalled_by_the_next_editor_update() {
        for playing in [true, false] {
            for race in [
                "twin",
                "epoch",
                "scene",
                "revision",
                "mode",
                "group",
                "stamp",
                "signature",
                "component",
                "slotPage",
                "propertyPage",
                "field",
                "nested",
                "browse",
                "mutation",
            ] {
                let (mut e, requests) = fixture();
                e.state["playing"] = json!(playing);
                e.components.update(&e.state, true);
                let token = e.components.token.clone();
                e.send_inspector_request(&token, sample());
                let (op, start) = requests.try_recv().unwrap();
                let before = identity(&e.state);
                let mut received = readback(&e);
                match race {
                    "twin" => received["selection"]["id"] = json!("first"),
                    "epoch" => received["epoch"] = json!("other"),
                    "scene" => received["selection"]["scene"] = json!("Assets/Other.unity"),
                    "revision" => received["revision"] = json!(10),
                    "mode" => received["playing"] = json!(!playing),
                    "group" => received["selectionGroup"] = json!({"count":2}),
                    "stamp" => received["inspectorStamp"] = Value::Null,
                    "signature" => received["inspector"]["signature"] = json!(""),
                    "component" => received["inspector"]["components"][0]["key"] = json!("other"),
                    "slotPage" => received["inspector"]["page"] = json!(0),
                    "propertyPage" => received["inspector"]["detail"]["page"] = json!(0),
                    "field" => received["inspector"]["detail"]["key"] = json!("other"),
                    "nested" => received["inspector"]["detail"]["nested"] = json!({"trail":[0]}),
                    "browse" => received["inspector"]["browse"] = json!({"items":[]}),
                    "mutation" => received["componentEdited"] = json!(true),
                    _ => unreachable!(),
                }
                e.received(Reply::Result(op, Ok(received), start));
                e.components.update(&e.state, e.connected);
                assert_eq!(identity(&e.state), before, "{race}");
                assert!(
                    e.state["inspector"].is_null() && e.components.data.is_null(),
                    "{race}"
                );
                assert_eq!(e.components.notice, reply::CHANGED, "{race}");
                assert!(
                    !e.busy && !e.components.pending && requests.is_empty(),
                    "{race}"
                );
            }
        }
    }

    #[test]
    fn matching_runtime_read_does_not_steal_game_focus_acquired_while_waiting() {
        let (mut e, requests) = fixture();
        let token = e.components.token.clone();
        e.send_inspector_request(&token, sample());
        let (op, start) = requests.try_recv().unwrap();
        let received = readback(&e);
        e.capture = true;
        e.panel = Panel::Game;
        e.keys.store(193, Ordering::Release);
        e.received(Reply::Result(op, Ok(received), start));
        e.components.update(&e.state, e.connected);
        assert!(e.capture && e.panel == Panel::Game && e.keys.load(Ordering::Acquire) == 193);
        assert_eq!(
            e.components.data["detail"]["properties"][0]["label"],
            "New page"
        );
        assert!(e.components.notice.is_empty() && !e.busy && !e.components.pending);
        assert!(requests.is_empty());
    }

    #[test]
    fn response_from_the_prior_selection_never_clears_the_current_panel_or_its_pending_read() {
        for success in [true, false] {
            let (mut e, requests) = fixture();
            let token = e.components.token.clone();
            e.send_inspector_request(&token, sample());
            let (op, start) = requests.try_recv().unwrap();
            let old = if success {
                Ok(readback(&e))
            } else {
                Err(anyhow::anyhow!("timed out"))
            };
            let (mut replacement, current) = fixture();
            replacement.state["selection"]["id"] = json!("first");
            replacement.components.update(&replacement.state, true);
            let token = replacement.components.token.clone();
            replacement.send_inspector_request(&token, sample());
            let shown = replacement.components.data.clone();
            replacement.received(Reply::Result(op, old, start));
            replacement.components.update(&replacement.state, true);
            assert_eq!(replacement.state["selection"]["id"], "first");
            assert_eq!(replacement.components.data, shown);
            assert!(replacement.connected && replacement.busy && replacement.components.pending);
            assert!(replacement.components.notice.is_empty() && current.len() == 1);
        }
    }
}
