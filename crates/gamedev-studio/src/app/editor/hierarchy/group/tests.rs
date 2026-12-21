use super::*;

fn tree() -> Hierarchy {
    let mut t = Hierarchy::default();
    t.rebuild(
        &[
            json!({"name":"Pier","scene":"Pier","id":"pier","depth":0}),
            json!({"name":"Pier Lantern","scene":"Pier","id":"first","depth":1}),
            json!({"name":"Cap","scene":"Pier","id":"cap","depth":2}),
            json!({"name":"Pier Lantern","scene":"Pier","id":"second","depth":1}),
            json!({"name":"Pier Lantern","scene":"Other","id":"third","depth":0}),
        ],
        false,
    );
    t
}

fn state() -> Value {
    json!({"epoch":"session","revision":7,"treeRevision":11,"groupSelection":1,
        "playing":false,"selection":{"id":"first"}})
}

fn group() -> Value {
    let mut s = state();
    s["selection"] = Value::Null;
    s["selectionGroup"] = json!({"primary":"second","count":2,"members":[
        {"id":"second","position":[1.5,2.0,3.0],"light":3.0,"prefab":true},
        {"id":"first","position":[-1.5,2.0,3.0],"light":3.0,"prefab":true}
    ]});
    s
}

#[test]
fn shift_uses_only_visible_filtered_rows_and_never_guesses_a_hidden_anchor() {
    let mut t = tree();
    let s = state();
    let range = |t: &Hierarchy, q: &str| {
        let ticket = Ticket::new(&s, q, &t.visible(q));
        ticket.request(&s, t, "second", false, true)
    };
    assert_eq!(
        range(&t, "").unwrap()["ids"],
        json!(["first", "cap", "second"])
    );
    let filtered = range(&t, "lantern").unwrap();
    assert_eq!(
        filtered,
        json!({"ids":["first","second"],"expected":["first"],"expectedEpoch":"session","treeRevision":11})
    );
    t.toggle("first");
    assert_eq!(range(&t, "").unwrap(), filtered);
    t.toggle("pier");
    assert!(range(&t, "").is_err());
    assert_eq!(range(&t, "lantern").unwrap(), filtered);
    assert!(range(&t, "·  2").is_err());
}

#[test]
fn toggling_primary_and_reverse_range_preserve_unambiguous_ids() {
    let t = tree();
    let s = group();
    let ticket = Ticket::new(&s, "", &t.visible(""));
    assert_eq!(primary(&s), "second");
    assert!(contains(&s, "first"));
    assert!(!contains(&s, "cap"));
    let select =
        |id, shift, toggle| ticket.request(&s, &t, id, toggle, shift).unwrap()["ids"].clone();
    assert_eq!(select("second", false, true), json!(["first"]));
    assert_eq!(select("first", false, true), json!(["second"]));
    assert_eq!(
        select("third", false, true),
        json!(["second", "first", "third"])
    );
    assert_eq!(
        select("first", true, false),
        json!(["second", "cap", "first"])
    );
    assert_eq!(
        select("third", true, true),
        json!(["second", "first", "third"])
    );
    let one = state();
    let solo = Ticket::new(&one, "", &t.visible(""));
    assert_eq!(
        solo.request(&one, &t, "first", true, false).unwrap()["ids"],
        json!([])
    );
}

#[test]
fn stale_session_response_order_visibility_and_filter_cannot_dispatch() {
    let mut t = tree();
    let s = group();
    let ticket = Ticket::new(&s, "", &t.visible(""));
    assert!(ticket.valid(&s, &json!(11), &t, ""));
    for (key, value) in [
        ("treeRevision", json!(12)),
        ("epoch", json!("other")),
        ("revision", json!(8)),
    ] {
        let mut changed = s.clone();
        changed[key] = value;
        assert!(!ticket.valid(&changed, &json!(11), &t, ""));
    }
    assert!(!ticket.valid(&s, &json!(12), &t, ""));
    let mut changed = s.clone();
    changed["selectionGroup"]["members"][1]["id"] = json!("third");
    assert!(!ticket.valid(&changed, &json!(11), &t, ""));
    assert!(!ticket.valid(&s, &json!(11), &t, "lantern"));
    t.toggle("first");
    assert!(!ticket.valid(&s, &json!(11), &t, ""));
}

#[test]
fn malformed_groups_unsupported_peers_and_ambiguous_rows_keep_single_target_disabled() {
    let mut t = tree();
    let s = group();
    let request = |t: &Hierarchy, s: &Value| {
        Ticket::new(s, "", &t.visible("")).request(s, t, "third", true, false)
    };
    let mut old = state();
    old.as_object_mut().unwrap().remove("groupSelection");
    assert_eq!(request(&t, &old).unwrap_err(), UNAVAILABLE);
    for (k, v) in [
        ("count", json!(3)),
        ("reason", json!("mixed")),
        ("primary", json!("first")),
    ] {
        let mut broken = s.clone();
        broken["selectionGroup"][k] = v;
        assert!(request(&t, &broken).is_err());
    }
    let mut ambiguous = s.clone();
    ambiguous["selection"] = json!({"id":"first"});
    assert!(request(&t, &ambiguous).is_err());
    let mut playing = s.clone();
    playing["playing"] = json!(true);
    assert!(request(&t, &playing).is_err());
    t.limited = true;
    assert!(request(&t, &s).is_err());
    t.limited = false;
    t.nodes[2].id = "first".into();
    assert!(request(&t, &s).is_err());
}

#[test]
fn limit_is_inclusive_without_silently_truncating_a_range() {
    let mut t = Hierarchy::default();
    let rows = (0..17)
        .map(|i| json!({"name":"Row","id":i.to_string(),"scene":"Pier","depth":0}))
        .collect::<Vec<_>>();
    t.rebuild(&rows, false);
    let mut s = state();
    s["selection"]["id"] = json!("0");
    let ticket = Ticket::new(&s, "", &t.visible(""));
    assert_eq!(
        ticket.request(&s, &t, "15", false, true).unwrap()["ids"]
            .as_array()
            .unwrap()
            .len(),
        16
    );
    assert_eq!(
        ticket.request(&s, &t, "16", false, true).unwrap_err(),
        TOO_MANY
    );
}

#[test]
fn mixed_values_are_per_axis_and_missing_lights_never_look_equal() {
    let mut s = group();
    assert_eq!(number(members(&s), "position", Some(0)), "Mixed");
    assert_eq!(number(members(&s), "position", Some(1)), "2");
    assert_eq!(number(members(&s), "light", None), "3");
    assert_eq!(same(members(&s), "prefab", None), Some(&Value::Bool(true)));
    s["selectionGroup"]["members"][1]["light"] = Value::Null;
    assert_eq!(number(members(&s), "light", None), "Mixed");
}

#[test]
fn scene_qualifier_cannot_promote_a_matched_ancestor_into_a_child_hit() {
    let mut t = Hierarchy::default();
    let objects = [
        ("Pier", "pier", 0),
        ("Pier Lantern", "first", 1),
        ("Cap", "cap", 2),
        ("Frame", "frame", 2),
        ("Post", "post", 1),
        ("Pier Lantern", "second", 1),
        ("Cap", "cap-two", 2),
    ];
    let rows = objects.into_iter().map(|(name,id,depth)|
        json!({"name":name,"id":id,"depth":depth,"scene":"Assets/North Pier.unity"})
    ).collect::<Vec<_>>();
    t.rebuild(&rows, false);
    for query in ["Pier Lantern", "Lantern PIER", "North Lantern"] {
        let visible = t.visible(query);
        assert_eq!(visible, vec![1, 5]);
        let mut s = state();
        s["selection"]["id"] = json!("second");
        let request = Ticket::new(&s, query, &visible)
            .request(&s, &t, "first", false, true)
            .unwrap();
        assert_eq!(request["ids"], json!(["second", "first"]));
    }
    assert_eq!(t.visible("North Pier"), (0..7).collect::<Vec<_>>());
    assert_eq!(t.visible("Pier Lantern Cap"), vec![2, 6]);
    assert_eq!(t.visible("North Lantern Frame"), vec![3]);
}
