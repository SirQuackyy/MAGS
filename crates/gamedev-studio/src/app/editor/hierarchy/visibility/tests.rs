use super::*;

const EPOCH: &str = "ad448c894564406bba6e9b7a4f60bc75";
const SCENE: &str = "Assets/Pier.unity";
const ID: &str = "GlobalObjectId_V1-2-94f4b94b4a93e66373ce9263d38f27b4-111-0";

fn app() -> Editor {
    let one = json!({"name":"Lamp","scene":SCENE,"depth":0,"id":ID});
    let twin = json!({"name":"Lamp","scene":SCENE,"depth":0,"id":format!("{ID}-twin")});
    let mut e = Editor {
        connected: true,
        modern: true,
        tree_revision: json!(9),
        state: json!({"epoch":EPOCH,"revision":7,"selection":one,"playing":false,"paused":false,
            "activeScene":SCENE,"treeRevision":9,"sceneSet":"aa23f5624a864cafbf17418c1aa1bc5c",
            "hierarchyView":{"version":1,"generation":11,"id":ID,"objectKey":format!("{EPOCH}.17"),
                "parent":"","hidden":false,"pickingDisabled":false,"reason":""}}),
        rows: vec![one, twin],
        ..Default::default()
    };
    e.tree.rebuild(&e.rows, false);
    e
}

fn reply(e: &Editor, field: &str) -> Value {
    let mut v = e.state.clone();
    v[OP][field] = json!(!v[OP][field].as_bool().unwrap());
    v[OP]["generation"] = json!(v[OP]["generation"].as_u64().unwrap() + 1);
    v["revision"] = json!(v["revision"].as_u64().unwrap() + 1);
    v["hierarchyViewChanged"] = json!(true);
    v
}

#[test]
fn native_flags_are_independent_and_reversible_with_exact_readback() {
    let mut e = app();
    for field in ["hidden", "pickingDisabled", "hidden", "pickingDisabled"] {
        let args = request(&e, field).unwrap();
        let answer = reply(&e, field);
        assert_eq!(args["id"], ID);
        assert_eq!(args["value"], answer[OP][field]);
        assert!(confirmation(&args, &answer).is_some());
        assert!(confirmation(&args, &e.state).is_none());
        e.state = answer;
        assert_ne!(request(&e, field).unwrap(), args);
    }
    assert_eq!(e.state[OP]["hidden"], false);
    assert_eq!(e.state[OP]["pickingDisabled"], false);
    assert!(request(&e, "activeSelf").is_none());
}

#[test]
fn stale_duplicate_foreign_and_read_only_selections_have_no_action() {
    for (pointer, value) in [
        ("/epoch", json!("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa")),
        ("/selection/id", json!("temporary")),
        ("/treeRevision", json!(10)),
        ("/hierarchyView/objectKey", json!("other.17")),
        ("/hierarchyView/id", json!(format!("{ID}-twin"))),
        ("/sceneSet", json!("")),
        ("/activeScene", json!("Assets/Elsewhere.unity")),
        ("/selection/scene", json!("")),
        ("/playing", json!(true)),
        ("/paused", json!(true)),
        ("/hierarchyView/generation", json!(0)),
        ("/hierarchyView/version", json!(2)),
        (
            "/hierarchyView/reason",
            json!("Show the hidden parent in Unity first."),
        ),
        ("/hierarchyView/pickingDisabled", Value::Null),
        ("/hierarchyView", Value::Null),
    ] {
        let mut e = app();
        *e.state.pointer_mut(pointer).unwrap() = value;
        assert!(request(&e, "hidden").is_none(), "{pointer}");
        assert!(request(&e, "pickingDisabled").is_none(), "{pointer}");
    }
    let mut e = app();
    e.state["selectionGroup"] = json!({"primary":ID});
    assert!(request(&e, "hidden").is_none());
    let mut e = app();
    e.rows[1]["id"] = json!(ID);
    e.tree.rebuild(&e.rows, false);
    assert!(request(&e, "hidden").is_none());
}

#[test]
fn changed_tree_focus_or_pending_input_cannot_retarget_a_painted_button() {
    let mut e = app();
    let shown = request(&e, "hidden").unwrap();
    e.busy = true;
    assert!(request(&e, "hidden").is_none());
    e.busy = false;
    e.capture = true;
    assert!(request(&e, "hidden").is_none());
    e.capture = false;
    e.tree.pending_select = Some(ID.to_owned());
    assert!(request(&e, "hidden").is_none());
    e.tree.clear_requests();
    e.tree.toggle_scene(0);
    assert!(request(&e, "hidden").is_none());
    e.tree.toggle_scene(0);
    assert!(request(&e, "hidden").is_none());
    e.tree.scene_cursor = None;
    e.state[OP]["generation"] = json!(12);
    assert_ne!(request(&e, "hidden").unwrap(), shown);
    e.tree.rebuild(&e.rows, true);
    assert!(request(&e, "hidden").is_none());
}

#[test]
fn missing_or_mismatched_receipt_cannot_claim_success() {
    let e = app();
    let args = request(&e, "hidden").unwrap();
    for (pointer, value) in [
        ("/hierarchyViewChanged", json!(false)),
        ("/revision", json!(7)),
        ("/epoch", json!("another")),
        ("/sceneSet", json!("elsewhere")),
        ("/selection/id", json!(format!("{ID}-twin"))),
        ("/hierarchyView/parent", json!("other")),
        ("/hierarchyView/objectKey", json!("other")),
        ("/hierarchyView/hidden", json!(false)),
        ("/hierarchyView/pickingDisabled", json!(true)),
        ("/hierarchyView/generation", json!(11)),
        ("/hierarchyView/reason", json!("Unavailable")),
    ] {
        let mut answer = reply(&e, "hidden");
        *answer.pointer_mut(pointer).unwrap() = value;
        assert!(confirmation(&args, &answer).is_none(), "{pointer}");
    }
}
