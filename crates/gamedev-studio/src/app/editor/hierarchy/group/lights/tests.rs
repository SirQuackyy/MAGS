use super::*;

fn setup() -> Editor {
    let mut e = Editor::default();
    e.connected = true;
    e.modern = true;
    e.tree_revision = json!(41);
    let members = vec![
        json!({"id":"one","scene":"P","name":"Lamp","lightKey":"A","lightEnabled":true,"lightStamp":"01"}),
        json!({"id":"two","scene":"P","name":"Lamp","lightKey":"B","lightEnabled":false,"lightStamp":"02"}),
    ];
    e.tree.rebuild(&members, false);
    e.state = json!({"epoch":"editor","treeRevision":41,"revision":38,"playing":false,"selection":null,
        "editGroupLights":1,"activeScene":"P","selectionGroup":{"primary":"one","count":2,"members":members}});
    e
}

fn review(e: &mut Editor) -> Arc<Review> {
    let args = request(e, false).unwrap();
    e.state["groupLightResult"] =
        json!({"value":false,"changed":1,"token":"0123456789abcdef0123456789abcdef"});
    e.group_light_receipt(&args);
    e.tree.light_review.clone().unwrap()
}

#[test]
fn mixed_lights_review_exact_ids_and_consume_before_apply_or_cancel() {
    for stage in ["apply", "cancel"] {
        let mut e = setup();
        let shown = request(&e, false).unwrap();
        assert_eq!(changed(&shown), 1);
        assert_eq!(
            shown["expected"],
            json!([{"id":"one","key":"A","enabled":true},{"id":"two","key":"B","enabled":false}])
        );
        assert!(e.light_action(&shown, None, stage).is_none());
        let receipt = review(&mut e);
        assert!(e.light_action(&shown, None, "review").is_none());
        let action = e.light_action(&shown, Some(&receipt), stage).unwrap();
        assert_eq!(action["token"], receipt.token);
        assert_eq!(action["stage"], stage);
        assert!(e.light_action(&shown, Some(&receipt), stage).is_none());
        assert!(e.tree.light_review.is_none());
    }
}

#[test]
fn stale_control_never_uses_replacement_review_or_later_selection() {
    let mut e = setup();
    let old = review(&mut e);
    let current = review(&mut e);
    assert!(e.light_action(&old.request, Some(&old), "apply").is_none());
    assert!(Arc::ptr_eq(e.tree.light_review.as_ref().unwrap(), &current));
    for (k, v) in [
        ("revision", json!(39)),
        ("epoch", json!("other")),
        ("activeScene", json!("T")),
        ("playing", json!(true)),
        ("treeRevision", json!(42)),
        ("selection", json!({"id":"one"})),
    ] {
        let mut e = setup();
        let shown = review(&mut e);
        e.state[k] = v;
        assert!(
            e.light_action(&shown.request, Some(&shown), "apply")
                .is_none(),
            "{k}"
        );
    }
    for (k, v) in [
        ("lightEnabled", json!(true)),
        ("lightKey", json!("C")),
        ("lightStamp", json!("03")),
        ("id", json!("one")),
        ("lightIssue", json!("locked")),
        ("scene", json!("Q")),
    ] {
        let mut e = setup();
        let shown = review(&mut e);
        e.state["selectionGroup"]["members"][1][k] = v;
        assert!(
            e.light_action(&shown.request, Some(&shown), "apply")
                .is_none(),
            "{k}"
        );
    }
}

#[test]
fn only_the_current_owner_and_visible_review_can_dispatch() {
    for step in [
        "disconnected",
        "owner",
        "history",
        "busy",
        "capture",
        "limited",
        "expired",
    ] {
        let mut e = setup();
        let _ = review(&mut e);
        match step {
            "disconnected" => e.connected = false,
            "owner" => e.keys = Arc::new(AtomicU8::new(0)),
            "history" => e.tree.snapshot += 1,
            "busy" => e.busy = true,
            "capture" => e.capture = true,
            "limited" => e.tree.limited = true,
            _ => {
                Arc::get_mut(e.tree.light_review.as_mut().unwrap())
                    .unwrap()
                    .expires = Instant::now()
            }
        }
        let shown = e.tree.light_review.as_ref().unwrap().clone();
        assert!(
            e.light_action(&shown.request, Some(&shown), "apply")
                .is_none(),
            "{step}"
        );
    }
}

#[test]
fn unsupported_noop_partial_ack_or_missing_token_never_offers_a_change() {
    let mut e = setup();
    e.state["selectionGroup"]["members"][1]["lightEnabled"] = json!(true);
    assert!(request(&e, true).is_none());
    assert!(request(&e, false).is_some());
    e.state["editGroupLights"] = json!(0);
    assert!(request(&e, false).is_none());
    for invalid in [
        json!({"changed":1,"value":false}),
        json!({"changed":1,"value":false,"token":"tiny"}),
        json!({"changed":2,"value":false,"token":"a".repeat(32)}),
        json!({"changed":1,"value":true,"token":"a".repeat(32)}),
    ] {
        let mut e = setup();
        let args = request(&e, false).unwrap();
        e.state["groupLightResult"] = invalid;
        e.group_light_receipt(&args);
        assert!(e.tree.light_review.is_none());
    }
}

#[test]
fn confirmation_checks_all_member_results_and_dirty_revision() {
    let mut e = setup();
    let review = review(&mut e);
    let args = e
        .light_action(&review.request, Some(&review), "apply")
        .unwrap();
    e.state["groupLightResult"] = json!({"applied":true,"value":false,"changed":1});
    e.state["revision"] = json!(39);
    e.state["dirty"] = json!(true);
    assert!(!confirmed(&args, &e.state));
    e.state["selectionGroup"]["members"][0]["lightEnabled"] = json!(false);
    assert!(confirmed(&args, &e.state));
    e.state["selectionGroup"]["members"][0]["lightKey"] = json!("B");
    assert!(!confirmed(&args, &e.state));
}

#[test]
fn lab_refusals_classify_only_known_reasons_and_never_echo_logs_or_paths() {
    assert_eq!(
        refusal("unity bridge error: Unity has not refreshed the Light review. Review again after the Inspector updates.\nlogs:\nprivate detail"),
        "refresh-pending"
    );
    assert_eq!(
        refusal("Window focus changed. Review the Lights again."),
        "window-focus"
    );
    assert_eq!(
        refusal("unity bridge error: The Light selection changed. Review the Lights again."),
        "selection-event"
    );
    assert_eq!(
        refusal("unrecognized /path/to/project?token=private"),
        "unclassified"
    );
}
