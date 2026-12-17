use super::*;

fn sample() -> Value {
    let ticket = "a".repeat(32);
    json!({
        "scene":"Assets/Levels/Pier.unity","settings":format!("Assets/Levels/MAGS-{ticket}.lighting"),
        "output":"Assets/Levels/Pier","ticket":ticket,"epoch":"b".repeat(32),
        "guid":"c".repeat(32),"scope":"d".repeat(32),"file":"e".repeat(64),
        "dependency":"f".repeat(32),"giStatic":48,"lightsChanged":2,"copiesSettings":true,
        "blocker":"","plan":lighting::bake_settings(BakeMode::Mixed,BakeQuality::Draft)
    })
}

fn parse(v: Value) -> Result<Review> {
    Review::parse(v, &"b".repeat(32), BakeMode::Mixed, BakeQuality::Draft)
}

#[test]
fn require_exact_owner_profile_clean_output_and_bounded_review() {
    let r = parse(sample()).unwrap();
    assert!(r.copy);
    assert_eq!((r.changed, r.meshes), (2, 48));
    assert!(r.ready(BakeMode::Mixed, BakeQuality::Draft, &r.ticket));
    assert!(!r.ready(BakeMode::Baked, BakeQuality::Draft, &r.ticket));
    assert!(!r.ready(BakeMode::Mixed, BakeQuality::High, &r.ticket));
    assert!(!r.ready(BakeMode::Mixed, BakeQuality::Draft, &"b".repeat(32)));
    for (field, bad) in [
        ("epoch", json!("a".repeat(32))),
        ("ticket", json!("b".repeat(32))),
        ("scene", json!("Assets/../Pier.unity")),
        ("output", json!("Assets/Levels/Pier-2")),
        ("settings", json!("Assets/Levels/Artist.lighting")),
        ("file", json!("! ".repeat(32))),
        ("scope", Value::Null),
        ("dependency", json!("")),
        ("giStatic", json!(0)),
        ("lightsChanged", json!(-1)),
        ("copiesSettings", json!(0)),
        ("blocker", json!("line\nbreak")),
        (
            "plan",
            lighting::bake_settings(BakeMode::Baked, BakeQuality::Draft),
        ),
    ] {
        let mut v = sample();
        v[field] = bad;
        assert!(parse(v).is_err(), "{field}");
    }
    let mut v = sample();
    v["plan"] = lighting::bake_settings(BakeMode::Realtime, BakeQuality::Draft);
    assert!(Review::parse(v, &"b".repeat(32), BakeMode::Realtime, BakeQuality::Draft).is_err());
}

#[test]
fn no_gi_or_artist_output_is_an_inspectable_blocker_never_a_start() {
    for (count, why) in [(0, "No GI meshes."), (13, "Existing maps.")] {
        let mut v = sample();
        v["giStatic"] = json!(count);
        v["blocker"] = json!(why);
        let r = parse(v).unwrap();
        assert_eq!(r.blocker, why);
        assert!(!r.ready(BakeMode::Mixed, BakeQuality::Draft, &r.ticket));
        let mut v = outcome();
        v["review"] = r.raw.clone();
        assert!(r.outcome(v).is_err());
    }
}

#[test]
fn progress_is_only_for_the_current_ticket_and_active_editor() {
    let r = parse(sample()).unwrap();
    let status = json!({"running":true,"ticket":r.ticket,"epoch":r.raw["epoch"],"progress":0.64});
    assert_eq!(r.progress(&status), Some(0.64));
    for (field, bad) in [
        ("running", json!(false)),
        ("epoch", json!("another")),
        ("ticket", json!("wrong")),
        ("progress", json!(-0.1)),
        ("progress", json!(1.1)),
        ("progress", Value::Null),
    ] {
        let mut v = status.clone();
        v[field] = bad;
        assert_eq!(r.progress(&v), None, "{field}");
    }
}

fn outcome() -> Value {
    json!({"review":sample(),"completed":true,"dirty":false,"setupSaved":true,"lightmaps":2,
        "seconds":8.25,"data":"Assets/Levels/Pier/LightingData.asset"})
}

#[test]
fn a_stop_cancel_wrong_scene_or_unverified_output_is_not_a_completed_bake() {
    let r = parse(sample()).unwrap();
    assert!(r.outcome(outcome()).unwrap().contains("Scene clean"));
    let mut v = outcome();
    v["dirty"] = json!(true);
    assert!(r.outcome(v).unwrap().contains("unsaved"));
    for (field, bad) in [
        ("setupSaved", json!(false)),
        ("completed", json!(false)),
        ("dirty", Value::Null),
        ("lightmaps", json!(0)),
        ("seconds", json!(-2)),
        ("data", json!("Assets/Levels/Pier-old/LightingData.asset")),
        ("data", json!("Assets/Levels/Pier/../LightingData.asset")),
    ] {
        let mut v = outcome();
        v[field] = bad;
        assert!(r.outcome(v).is_err(), "{field}");
    }
    for field in [
        "scope",
        "file",
        "ticket",
        "guid",
        "epoch",
        "scene",
        "dependency",
        "settings",
        "plan",
        "lightsChanged",
    ] {
        let mut v = outcome();
        v["review"][field] = Value::Null;
        assert!(r.outcome(v).is_err(), "{field}");
    }
}

#[test]
fn reviewed_impact_uses_the_actual_counts_and_scene() {
    let mut value = sample();
    let review = parse(value.clone()).unwrap();
    assert_eq!(
        review.impact(),
        format!("{} · 48 GI meshes · 2 light mode changes", review.scene)
    );
    value["giStatic"] = json!(1);
    value["lightsChanged"] = json!(1);
    let single = parse(value).unwrap();
    assert_eq!(
        single.impact(),
        format!("{} · 1 GI mesh · 1 light mode change", single.scene)
    );
    let mut reply = outcome();
    reply["lightmaps"] = json!(1);
    assert!(review.outcome(reply).unwrap().contains("1 lightmap in "));
}
