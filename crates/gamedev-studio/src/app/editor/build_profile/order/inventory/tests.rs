use super::*;

fn data(states: &[bool], stamp: char) -> Value {
    let mut enabled = Vec::new();
    let mut slots = Vec::new();
    for (i, on) in states.iter().enumerate() {
        // Deliberately identical basenames. Neither paths nor displayed labels
        // are substitutes for the slot and stable Unity identity.
        let path = format!("Assets/Area{i}/Entry.unity");
        if *on {
            enabled.push(json!({"index":enabled.len(),"path":path,"found":true,"dirty":false}));
        }
        slots.push(json!({"slot":i,"enabled":on,"path":path,"guid":format!("{:032x}",i+1),"found":true,"dirty":false}));
    }
    json!({"schema":1,"epoch":"first","target":"webgl","module":true,"host":true,
        "disabled":states.len()-enabled.len(),"scenes":enabled,
        "orderStamp": if enabled.len()>1 {Some(stamp.to_string().repeat(64))}else{None},
        "sceneInventory":{"schema":1,"stamp":stamp.to_string().repeat(64),"blocked":null,"slots":slots}})
}

fn profile(data: &Value) -> Profile {
    let scope = preflight::test_scope();
    Profile {
        report: preflight::parse(data, &scope),
        scope: Some(scope),
        all_slots: true,
        detail: Detail::Scenes,
        ..Default::default()
    }
}

fn plan(p: &Profile, slot: usize) -> Option<Order> {
    Order::inclusion(p.scope.as_ref()?, p.report.as_ref()?, slot, &p.visit)
}

#[test]
fn shared_inclusion_projects_entry_and_renumbering_without_swapping_slots() {
    let current = profile(&data(&[true, false, true], 'a'));
    let request = plan(&current, 1).unwrap();
    assert!(request.current(&current));
    assert_eq!(
        request.args(),
        json!({"op":"setEnabled","target":"webgl","stamp":"a".repeat(64),
        "slot":1,"guid":format!("{:032x}",2),"enabled":true})
    );
    let Change::Inclusion(ref view) = request.change else {
        panic!()
    };
    assert_eq!(
        view.impact(),
        ("Include at #1 · 1 scene moves later".to_owned(), None)
    );
    let success = data(&[true, true, true], 'b');
    assert!(request.verify(&success).is_some());
    let restored = plan(&profile(&success), 1).unwrap();
    assert_eq!(restored.args()["enabled"], false);
    assert!(restored.verify(&data(&[true, false, true], 'a')).is_some());

    let first = plan(&current, 0).unwrap();
    let Change::Inclusion(ref view) = first.change else {
        panic!()
    };
    assert_eq!(
        view.impact(),
        (
            "Exclude at #0 · 1 scene moves earlier".to_owned(),
            Some("Assets/Area2/Entry.unity")
        )
    );
    assert!(first.verify(&data(&[false, false, true], 'c')).is_some());
    let last = profile(&data(&[false, false, true], 'c'));
    assert!(plan(&last, 2).is_none());
    let insert = plan(&last, 1).unwrap();
    let Change::Inclusion(ref view) = insert.change else {
        panic!()
    };
    assert_eq!(view.impact().1, Some("Assets/Area1/Entry.unity"));
    assert!(insert.verify(&data(&[false, true, true], 'd')).is_some());
    let empty = profile(&data(&[false, false, false], 'a'));
    assert!(plan(&empty, 0)
        .unwrap()
        .verify(&data(&[true, false, false], 'b'))
        .is_some());
    assert!(plan(&empty, 3).is_none());
}

#[test]
fn shared_inclusion_rejects_stale_receipts_and_unrelated_disabled_changes() {
    let start = data(&[true, false, true, false], 'a');
    let wanted = data(&[true, true, true, false], 'b');
    let reviewed = plan(&profile(&start), 1).unwrap();
    for bad in [
        start.clone(),
        data(&[true, true, true, false], 'a'),
        data(&[true, false, true, true], 'd'),
        data(&[true, true, false, false], 'd'),
        data(&[true, true, true], 'd'),
    ] {
        assert!(reviewed.verify(&bad).is_none());
    }
    for (key, value) in [
        ("epoch", json!("restarted")),
        ("target", json!("macos")),
        ("sceneInventory", Value::Null),
    ] {
        let mut bad = wanted.clone();
        bad[key] = value;
        assert!(reviewed.verify(&bad).is_none());
    }
    for (key, value) in [
        ("path", json!("Assets/Moved.unity")),
        ("guid", json!("e".repeat(32))),
        ("dirty", json!(true)),
    ] {
        let mut bad = wanted.clone();
        bad["sceneInventory"]["slots"][3][key] = value;
        assert!(reviewed.verify(&bad).is_none());
    }
}

#[test]
fn shared_inclusion_is_read_only_on_missing_capability_or_ambiguous_settings() {
    let source = data(&[true, false, true], 'a');
    let mut old = source.clone();
    old.as_object_mut().unwrap().remove("sceneInventory");
    let old = profile(&old);
    assert!(old.report.is_some() && plan(&old, 1).is_none());
    for reason in ["profile", "busy", "dirty", "ambiguous", "unresolved"] {
        let mut read = source.clone();
        read["sceneInventory"]["blocked"] = json!(reason);
        read["sceneInventory"]["stamp"] = Value::Null;
        let p = profile(&read);
        assert!(plan(&p, 1).is_none());
        let r = p.report.as_ref().unwrap();
        assert!(r.inventory.as_ref().unwrap().reason.is_some());
        assert!(Order::new(p.scope.as_ref().unwrap(), r, 0, 1, &p.visit).is_none());
    }
    for (field, bad) in [
        ("slot", json!(0)),
        ("path", json!("Assets/Area0/Entry.unity")),
        ("path", json!("Assets/AREA0/ENTRY.unity")),
        ("path", json!("../Settings.unity")),
        ("guid", json!(format!("{:032x}", 1))),
        ("guid", json!("0".repeat(32))),
        ("enabled", json!("false")),
        ("dirty", json!(true)),
        ("found", json!(false)),
    ] {
        let mut altered = source.clone();
        altered["sceneInventory"]["slots"][1][field] = bad;
        assert!(profile(&altered).report.is_none(), "{field}");
    }
    let mut bad = source.clone();
    bad["sceneInventory"]["slots"][0]["path"] = json!("Assets/Other.unity");
    assert!(profile(&bad).report.is_none());
    bad = source;
    bad["sceneInventory"]["blocked"] = json!("dirty");
    assert!(profile(&bad).report.is_none());
    assert!(profile(&data(&[false; 257], 'a')).report.is_none());
}

#[test]
fn shared_inclusion_proof_expires_across_page_navigation_or_reopened_review() {
    let data = data(&[true, false, true, false, false, true], 'a');
    let mut p = profile(&data);
    let action = plan(&p, 4).unwrap();
    assert!(!action.current(&p));
    p.page = 1;
    assert!(action.current(&p));
    p.request = Some(Arc::new(()));
    assert!(!action.current(&p));
    p.request = None;
    p.review = Some(action.clone());
    p.show_detail(Detail::Scenes, 1);
    assert!(p.review.is_none() && !p.all_slots && !action.current(&p));
    p.all_slots = true;
    assert!(!action.current(&p));
    assert!(plan(&p, 4).unwrap().current(&p));
    let replacement = profile(&data);
    assert!(!action.current(&replacement));
    p.scope.as_mut().unwrap().epoch = "different".into();
    assert!(!action.current(&p));
}

#[test]
fn adjacent_swap_receipt_also_proves_all_disabled_slots_when_supported() {
    let source = data(&[true, false, true, false], 'a');
    let p = profile(&source);
    let request = Order::new(
        p.scope.as_ref().unwrap(),
        p.report.as_ref().unwrap(),
        0,
        1,
        &p.visit,
    )
    .unwrap();
    assert_eq!(
        request.args(),
        json!({"from":0,"to":1,"target":"webgl","stamp":"a".repeat(64)})
    );
    let mut after = data(&[true, false, true, false], 'b');
    for (slot, other, index) in [(0, 2, 0), (2, 0, 1)] {
        for key in ["path", "guid"] {
            after["sceneInventory"]["slots"][slot][key] =
                source["sceneInventory"]["slots"][other][key].clone();
        }
        after["scenes"][index]["path"] = source["sceneInventory"]["slots"][other]["path"].clone();
    }
    assert!(request.verify(&after).is_some());
    after["sceneInventory"]["slots"][1]["guid"] = json!("5".repeat(32));
    assert!(request.verify(&after).is_none());
}
