use super::*;

const SCRIPT: &str = r#"name = "pier"
default_blend = 0.5
[[shot]]
id = "intro"
duration = 2.0006
subject = "Actor"
[[shot]]
id = "gate"
duration = 3.5006
subject = "Gate"
description = "artist note" # preserve me
"#;
fn script(extra: &str) -> CutsceneScript {
    cutscene::parse(&format!("{SCRIPT}{extra}\n")).unwrap()
}

#[test]
fn animator_timing_places_cue_on_exact_key_through_a_fractional_cut_and_blend() {
    let text=format!("{SCRIPT}camera_keys = [{{t=0.1166, offset=[1.0,2.0,3.0]}},{{t=1.25, offset=[1.0,2.0,3.0]}}]\n");
    let source = cutscene::parse(&text).unwrap();
    let guide = Guide::new(&source, "pier", 1).unwrap();
    let plan = cutscene::plan(&source, "pier").unwrap();
    assert_eq!(
        plan.shots[1].camera.keys.len(),
        4,
        "includes two synthetic holds"
    );
    assert_eq!(guide.keys.len(), 2);
    assert_eq!(guide.keys[0].tick, 2118);
    assert_eq!(tick(cutscene::cue_time(&source, 1, 0.1166).unwrap()), 2117);
    let at = guide
        .adjusted(guide.position(&source, 1, "0").unwrap(), Change::Key(true))
        .unwrap();
    assert_eq!(at, 0.1174);
    let preview = guide.position(&source, 1, &at.to_string()).unwrap();
    assert_eq!(preview.1, 2118);
    assert!(guide.label(preview.1).contains("Camera key 1/2"));
    assert!(guide.label(preview.1).contains("XYZ 1.00, 2.00, 3.00"));
    assert_eq!(guide.adjusted(preview, Change::Key(false)), None);
    assert_eq!(guide.adjusted(preview, Change::Key(true)), Some(1.25));
    let review = prepare(
        &text,
        "pier",
        1,
        "gate",
        Edit::Add,
        ["Gate", "Open", &at.to_string()],
    )
    .unwrap();
    let edited = cutscene::parse(&review.text).unwrap();
    assert_eq!(edited.shots[1].camera_keys, source.shots[1].camera_keys);
    assert!(review.text.contains("# preserve me"));
    let edited_plan = cutscene::plan(&edited, "pier").unwrap();
    assert_eq!(plan.shots, edited_plan.shots);
    assert_eq!(edited_plan.signals[0].time, 2.118);
    assert_eq!(edited_plan.signals[0].kind, "trigger");
    assert!(review.after.unwrap().contains("Timeline 2.118 s"));
}

#[test]
fn animator_timing_preserves_source_endpoint_and_rejects_out_of_range_steps() {
    let s = script("camera_keys = [{t=0.0,offset=[1.0,2.0,3.0]},{t=3.5006,offset=[1.0,2.0,3.0]}]");
    let g = Guide::new(&s, "pier", 1).unwrap();
    assert_eq!(
        g.keys.iter().map(|k| k.tick).collect::<Vec<_>>(),
        [2001, 5501]
    );
    let start = g.position(&s, 1, "0").unwrap();
    let end = g.position(&s, 1, "3.5006").unwrap();
    assert_eq!(g.adjusted(start, Change::Key(true)), Some(3.5006));
    assert_eq!(g.adjusted(end, Change::Key(false)), Some(0.));
    for action in [Change::Key(false), Change::Frame(false)] {
        assert_eq!(g.adjusted(start, action), None)
    }
    for action in [Change::Key(true), Change::Frame(true)] {
        assert_eq!(g.adjusted(end, action), None)
    }
    for raw in ["3.500601", "NaN", "inf", "-1", "", "bogus"] {
        assert!(g.position(&s, 1, raw).is_none())
    }
}

#[test]
fn animator_timing_uses_actual_preset_clock_and_excludes_pre_roll() {
    let s = script("camera = \"orbit\"\norbit_degrees = 120.0");
    let g = Guide::new(&s, "pier", 1).unwrap();
    let plan = cutscene::plan(&s, "pier").unwrap();
    let shot = &plan.shots[1];
    assert_eq!(shot.camera.keys.len(), 5);
    for point in &g.keys {
        assert!(point.tick >= tick(shot.start) && point.tick <= tick(shot.end));
        assert_eq!(
            point.tick,
            tick(cutscene::cue_time(&s, 1, point.local).unwrap())
        );
        assert!(shot
            .camera
            .keys
            .iter()
            .any(|k| tick(shot.clip_start) + tick(k.t) == point.tick));
    }
    assert_eq!(
        g.keys[0].tick,
        tick(shot.clip_start) + tick(shot.camera.keys[1].t)
    );
    assert!(g.label(g.keys[0].tick).contains("Preset key 1/"));
}

#[test]
fn animator_timing_allows_frame_steps_without_fabricating_tracking_keys() {
    let s = script("camera = \"tracking\"");
    let g = Guide::new(&s, "pier", 1).unwrap();
    let current = g.position(&s, 1, "0.625").unwrap();
    assert!(g.keys.is_empty());
    assert!(g.label(current.1).contains("Tracking"));
    assert_eq!(g.adjusted(current, Change::Key(false)), None);
    assert_eq!(g.adjusted(current, Change::Key(true)), None);
    let moved = g.adjusted(current, Change::Frame(true)).unwrap();
    assert_eq!(moved, 19.75 / 30.);
    let from = g.position(&s, 1, &moved.to_string()).unwrap();
    assert_eq!(g.adjusted(from, Change::Frame(false)), Some(0.625));
    assert!(Guide::new(&s, "pier", 2).is_err());
}

#[test]
fn animator_timing_consecutive_frame_nudges_keep_the_subframe_and_reach_the_cut() {
    let s = script("");
    let g = Guide::new(&s, "pier", 1).unwrap();
    let step = |offset: f64, later| {
        let pos = g.position(&s, 1, &offset.to_string()).unwrap();
        g.adjusted(pos, Change::Frame(later)).unwrap()
    };
    for start in [0.0, 0.625, 0.1166] {
        let mut at = start;
        for _ in 0..60 {
            at = step(at, true);
        }
        assert_eq!(at, start + 2.);
        for _ in 0..60 {
            at = step(at, false);
        }
        assert_eq!(at, start);
    }
}
