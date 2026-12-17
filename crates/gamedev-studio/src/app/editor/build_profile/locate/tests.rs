use super::*;

fn details(include: bool) -> Profile {
    let scope = preflight::test_scope();
    let mut enabled = vec![];
    let mut slots = vec![];
    for (i, on) in [true, false, true, false, false, include, true]
        .into_iter()
        .enumerate()
    {
        let path = if i == 5 {
            "Assets/A.unity".to_owned()
        } else {
            format!("Assets/Alternate{i}/A.unity")
        };
        if on {
            enabled.push(json!({"index":enabled.len(),"path":path,"found":true,"dirty":false}));
        }
        slots.push(json!({"slot":i,"enabled":on,"path":path,"guid":format!("{:032x}",i+1),"found":true,"dirty":false}));
    }
    let data = json!({"schema":1,"epoch":"first","target":"webgl","host":true,"module":true,
        "disabled":slots.len()-enabled.len(),"scenes":enabled,"orderStamp":"c".repeat(64),
        "sceneInventory":{"schema":1,"stamp":"d".repeat(64),"blocked":null,"slots":slots}});
    Profile {
        scope: Some(scope.clone()),
        report: Some(preflight::parse(&data, &scope).unwrap()),
        ..Default::default()
    }
}

const ACTIVE: Option<&str> = Some("Assets/A.unity");

#[test]
fn excluded_and_enabled_use_physical_and_build_pages_respectively() {
    for include in [false, true] {
        let mut p = details(include);
        let scope = p.scope.clone().unwrap();
        let visit = p.visit.clone();
        let link = Location::find(p.report.as_ref(), ACTIVE);
        let expected = if include {
            Location::Enabled {
                index: 2,
                slot: Some(5),
            }
        } else {
            Location::Excluded(5)
        };
        assert_eq!(link, expected);
        assert_eq!(link.destination(true), include.then_some((false, 0)));
        assert!(link.jump(&mut p, &scope, &visit, ACTIVE, false));
        assert_eq!(p.detail, Detail::Scenes);
        assert_eq!(p.page, usize::from(!include));
        assert_eq!(p.all_slots, !include);
        assert!(p.review.is_none() && p.request.is_none());
        assert_eq!(Location::find(p.report.as_ref(), ACTIVE), link);
        assert_ne!(p.visit, visit);
        assert!(!link.jump(&mut p, &scope, &visit, ACTIVE, false));
        assert_eq!(corresponding_page(link, 0, false), usize::from(include));
        assert_eq!(corresponding_page(link, 1, true), 0);
        assert_eq!(corresponding_page(link, 3, false), 0);
    }
    assert_eq!(Location::Excluded(5).caption(3), "Excluded · Slot 6");
}

#[test]
fn navigation_cannot_consume_stale_paint_or_an_intervening_review() {
    let mut p = details(false);
    let mut scope = p.scope.clone().unwrap();
    let link = Location::find(p.report.as_ref(), ACTIVE);
    let visit = p.visit.clone();
    assert!(!link.jump(
        &mut p,
        &scope,
        &visit,
        Some("Assets/Alternate2/A.unity"),
        false
    ));
    p.request = Some(Arc::new(()));
    assert!(!link.jump(&mut p, &scope, &visit, ACTIVE, false));
    p.request = None;
    p.show_detail(Detail::Summary, 0);
    assert!(!link.jump(&mut p, &scope, &visit, ACTIVE, false));
    let visit = p.visit.clone();
    let mut foreign = scope.clone();
    foreign.root = "another-project".into();
    assert!(!link.jump(&mut p, &foreign, &visit, ACTIVE, false));
    foreign = scope.clone();
    foreign.head = Some("2".repeat(40));
    assert!(!link.jump(&mut p, &foreign, &visit, ACTIVE, false));
    scope.epoch = "replacement".into();
    assert!(!link.jump(&mut p, &scope, &visit, ACTIVE, false));
    assert_eq!(p.detail, Detail::Summary);
}

#[test]
fn no_guess_for_duplicates_missing_rows_or_legacy_disabled_scenes() {
    let mut p = details(true);
    let r = p.report.as_mut().unwrap();
    assert_eq!(Location::find(Some(r), None), Location::Unchecked);
    assert_eq!(
        Location::find(Some(r), Some("Assets/a.unity")),
        Location::Ambiguous
    );
    let data = r.inventory.as_mut().unwrap();
    data.slots[0].guid = data.slots[5].guid.clone();
    assert_eq!(Location::find(Some(r), ACTIVE), Location::Ambiguous);
    r.inventory = None;
    assert_eq!(
        Location::find(Some(r), ACTIVE),
        Location::Enabled {
            index: 2,
            slot: None
        }
    );
    r.scenes[2].found = false;
    assert_eq!(Location::find(Some(r), ACTIVE), Location::Missing);
    r.scenes[0].path = "Assets/A.unity".into();
    assert_eq!(Location::find(Some(r), ACTIVE), Location::Ambiguous);
    assert_eq!(
        Location::find(Some(r), Some("Assets/Unknown.unity")),
        Location::Outside
    );
    for location in [
        Location::Outside,
        Location::Ambiguous,
        Location::Missing,
        Location::Unchecked,
    ] {
        assert_eq!(location.destination(false), None);
    }
}
