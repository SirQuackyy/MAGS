use super::*;

const SOURCE: &str = r#"# Preserve camera notes.
name="dawn"
[[shot]]
id="a"
duration=2.0
subject="Pier"
camera="dolly-in"
[[shot]]
id="b"
duration=3.0
blend=0.4
subject="Skiff"
camera_interpolation="linear"
camera_keys=[{t=0.25,offset=[-1,2,0]},{t=0.750123,offset=[4,-2,5]},{t=2.25,offset=[6,5,4]}]
triggers=[{target="Skiff",trigger="Wave",at=0.117}]
animations=[{target="Skiff",clip="Assets/Waves.fbx#Roll",at=0.4,duration=1.1}]
"#;

fn open(text: &str, index: usize) -> Session {
    let script = cutscene::parse(text).unwrap();
    let plan = Arc::new(cutscene::plan(&script, "dawn").unwrap());
    let tracks = Tracks::from_plan(&plan);
    Session::open(text.into(), plan, index, 0., &tracks, None).unwrap()
}

#[test]
fn compressing_one_path_preserves_precise_values_cue_identity_and_other_tracks_in_one_undo() {
    for mode in ["linear", "hold", "auto"] {
        let text = SOURCE.replace("linear", mode);
        let mut c = open(&text, 1);
        c.apply(Action::Select(1)).unwrap();
        c.apply(Action::Cue(0)).unwrap();
        let t = Timing::capture(&c);
        let preview = t.preview(&c, 0.750123, 1.750123).unwrap();
        assert!(t.summary(&preview).contains("2.000×"));
        let expected = preview.frame.keys.clone();
        assert_eq!(expected[0].t.to_bits(), 0.750123_f64.to_bits());
        assert_eq!(expected[2].t.to_bits(), 1.750123_f64.to_bits());
        assert!((expected[1].t - 1.0001845).abs() < 1e-12);
        assert_eq!(preview.frame.interpolation, t.source.interpolation);
        assert_eq!((preview.frame.selected, preview.frame.cursor), (1, 0.117));
        for (a, b) in expected.iter().zip(&t.source.keys) {
            assert_eq!(a.offset.map(f64::to_bits), b.offset.map(f64::to_bits));
        }
        let clip = preview.projected.clone().unwrap();
        assert_eq!(
            clip.iter().map(|k| k.t).collect::<Vec<_>>(),
            [0., 1.15, 1.4, 2.15, 3.4]
        );
        assert!(!c.modified(&c.frame) && c.undo.is_empty());
        let plan = c.apply_path_preview(preview).unwrap().unwrap();
        assert_eq!(plan.shots[1].camera.keys, clip);
        assert_eq!(plan.shots[0], c.original.shots[0]);
        assert_eq!(plan.signals, c.original.signals);
        assert_eq!(plan.animations, c.original.animations);
        let (out, _) = c.changes().unwrap();
        assert!(out.starts_with("# Preserve camera notes."));
        assert!(out.ends_with(text.split_once("triggers=").unwrap().1));
        assert_eq!(
            cutscene::parse(&out).unwrap().shots[1].camera_keys,
            expected
        );
        assert_eq!(
            (c.undo.len(), c.redo.len(), c.current_cue()),
            (1, 0, Some(0))
        );
        assert!(t.preview(&c, 0., 1.).is_err());
        assert_eq!(
            c.apply(Action::Command(Command::Undo)).unwrap().unwrap(),
            c.original
        );
        assert_eq!(c.frame.keys, t.source.keys);
        assert_eq!(
            (c.undo.len(), c.redo.len(), c.current_cue()),
            (0, 1, Some(0))
        );
        assert_eq!(
            c.apply(Action::Command(Command::Redo)).unwrap().unwrap(),
            plan
        );
        assert_eq!(c.frame.keys, expected);
        assert_eq!(c.current_cue(), Some(0));
    }
}

#[test]
fn cancelled_preview_and_unchanged_bounds_preserve_preset_and_redo() {
    let mut c = open(SOURCE, 0);
    c.apply(Action::Select(1)).unwrap();
    let t = Timing::capture(&c);
    assert!(c.frame.eased());
    let preview = t.preview(&c, 0.25, 1.25).unwrap();
    assert_eq!(preview.frame.cursor, 1.25);
    assert!(!preview.frame.eased());
    assert_eq!(preview.projected.as_ref().unwrap().len(), 4);
    c.apply_path_preview(preview).unwrap();
    c.apply(Action::Command(Command::Undo)).unwrap();
    let fresh = Timing::capture(&c);
    drop(fresh.preview(&c, 0.2, 1.75).unwrap());
    assert!(c
        .apply_path_preview(fresh.preview(&c, 0., 2.).unwrap())
        .unwrap()
        .is_none());
    assert!(!c.frame.custom && c.frame.eased());
    assert_eq!(c.frame.keys, t.source.keys);
    assert_eq!((c.undo.len(), c.redo.len()), (0, 1));
    assert!(c.changes().is_err());
}

#[test]
fn retime_rejects_invalid_bounds_crowded_keys_and_rounded_clip_collision_without_partial_change() {
    let mut c = open(SOURCE, 1);
    let t = Timing::capture(&c);
    for (a, b) in [
        (f64::NAN, 1.),
        (0., f64::INFINITY),
        (-0.1, 1.),
        (0., 3.000001),
        (0., 0.),
        (1., 0.),
        (0.1, 0.103),
    ] {
        assert!(t.preview(&c, a, b).is_err());
    }
    assert_eq!(c.frame.keys, t.source.keys);
    assert!(c.undo.is_empty() && c.redo.is_empty());
    c.frame.keys.truncate(1);
    assert!(Timing::capture(&c).preview(&c, 0., 1.).is_err());

    let short = r#"name="dawn"
default_blend=0.05
[[shot]]
id="a"
duration=0.1006
subject="Pier"
[[shot]]
id="b"
duration=0.1006
subject="Skiff"
camera_keys=[{t=0.0,offset=[0,0,1]},{t=0.1006,offset=[0,1,2]}]
"#;
    let c = open(short, 1);
    let t = Timing::capture(&c);
    let e = t.preview(&c, 0.0996, 0.1006).err().unwrap();
    assert!(e.to_string().contains("millisecond clock"), "{e}");
    assert!(t.preview(&c, 0.0986, 0.1006).is_ok());
    assert!(!c.modified(&c.frame) && c.undo.is_empty());
}

#[test]
fn unreviewed_blend_replacement_and_stale_neighbor_selection_and_receipt_are_refused() {
    let preset = SOURCE
        .split_once("camera_interpolation=")
        .unwrap()
        .0
        .to_owned()
        + "camera=\"orbit\"\n";
    let blended = open(&preset, 1);
    let err = Timing::capture(&blended)
        .preview(&blended, 0.2, 2.)
        .err()
        .unwrap();
    assert!(err.to_string().contains("blend timing"), "{err}");
    let mut c = open(SOURCE, 1);
    let original = Timing::capture(&c);
    c.frame.keys[2].offset[1] += 1.;
    assert!(original.preview(&c, 0., 2.).is_err());
    c.frame = original.source.clone();
    c.apply(Action::Select(1)).unwrap();
    assert!(original.preview(&c, 0., 2.).is_err());
    c.frame = original.source.clone();
    let receipt = Arc::new(cutscene::CameraValues {
        epoch: "editor".into(),
        revision: "a".repeat(64),
        plan_sha256: cutscene::plan_digest(&c.original).unwrap(),
        shot: "b".into(),
        scene_path: "Assets/Pier.unity".into(),
        position_curve: cutscene::CameraCurveRead::Linear,
        keys: c.frame.keys.clone(),
    });
    c.frame.imported = Some(receipt.clone());
    assert!(original.preview(&c, 0., 2.).is_err());
    let t = Timing::capture(&c);
    let p = t.preview(&c, 0., 3.).unwrap();
    assert!(Arc::ptr_eq(p.frame.imported.as_ref().unwrap(), &receipt));
    c.apply_path_preview(p).unwrap();
    assert!(Arc::ptr_eq(c.frame.imported.as_ref().unwrap(), &receipt));
    assert_eq!(receipt.keys, original.source.keys);
    assert_eq!(c.frame.cursor, 0.);
    assert_eq!(c.undo.len(), 1);
}

#[test]
fn expanded_clip_end_cannot_mask_a_collision_in_authored_milliseconds() {
    let text = r#"name="dawn"
default_blend=0.0
[[shot]]
id="a"
duration=0.1004
subject="Pier"
[[shot]]
id="b"
duration=0.1004999999999
subject="Skiff"
camera_keys=[{t=0.0,offset=[0,0,1]},{t=0.1004999999999,offset=[0,1,2]}]
"#;
    let c = open(text, 1);
    let mut projected = c.frame.keys.clone();
    projected[0].t = 0.0995;
    assert!(c.original.shots[1]
        .project_camera_keys(&projected, c.duration)
        .is_ok());
    let err = Timing::capture(&c)
        .preview(&c, 0.0995, c.duration)
        .err()
        .unwrap();
    assert!(err.to_string().contains(NEIGHBOR), "{err}");
    assert!(!c.modified(&c.frame) && c.undo.is_empty());
}

fn corner() -> String {
    SOURCE
        .replace("[-1,2,0]", "[0,0,0]")
        .replace("[4,-2,5]", "[3,4,0]")
        .replace("[6,5,4]", "[3,4,15]")
}

fn by_distance(c: &Session) -> Timing {
    let mut t = Timing::capture(c);
    t.by_distance = true;
    t
}

#[test]
fn distance_retimes_a_three_dimensional_turn_without_moving_endpoints_or_other_tracks() {
    let mut c = open(&corner(), 1);
    c.apply(Action::Select(1)).unwrap();
    let timing = by_distance(&c);
    let p = timing.preview(&c, 0.25, 2.25).unwrap();
    // 5 units then 15, not the straight-line distance between the ends.
    assert_eq!(
        p.frame.keys.iter().map(|k| k.t).collect::<Vec<_>>(),
        [0.25, 0.75, 2.25]
    );
    assert_eq!(p.frame.cursor, 0.75);
    for (was, now) in timing.source.keys.iter().zip(&p.frame.keys) {
        assert_eq!(was.offset.map(f64::to_bits), now.offset.map(f64::to_bits));
    }
    assert_eq!(
        timing.summary(&p),
        "Projected 10.000 local u/s  ·  Draft only"
    );
    let projected = p.projected.clone().unwrap();
    assert_eq!(
        projected.iter().map(|k| k.t).collect::<Vec<_>>(),
        [0., 0.65, 1.15, 2.65, 3.4]
    );
    assert_eq!(c.frame.keys, timing.source.keys);
    let plan = c.apply_path_preview(p).unwrap().unwrap();
    assert_eq!(plan.shots[1].camera.keys, projected);
    assert_eq!(plan.shots[0], c.original.shots[0]);
    assert_eq!(plan.signals, c.original.signals);
    assert_eq!(plan.animations, c.original.animations);
    let (out, _) = c.changes().unwrap();
    assert_eq!(
        out.split_once("triggers=").unwrap().1,
        corner().split_once("triggers=").unwrap().1
    );
    let unchanged = by_distance(&c).preview(&c, 0.25, 2.25).unwrap();
    assert!(c.apply_path_preview(unchanged).unwrap().is_none());
    assert_eq!(c.undo.len(), 1);
    c.apply(Action::Command(Command::Undo)).unwrap();
    assert_eq!(c.frame.keys, timing.source.keys);
    drop(by_distance(&c).preview(&c, 0.25, 2.25).unwrap());
    assert_eq!((c.undo.len(), c.redo.len()), (0, 1));
    assert_eq!(
        c.apply(Action::Command(Command::Redo)).unwrap().unwrap(),
        plan
    );
}

#[test]
fn distance_reports_measured_clip_clock_spread_and_leaves_cue_alone() {
    let mut c = open(&corner(), 1);
    c.apply(Action::Cue(0)).unwrap();
    let timing = by_distance(&c);
    let p = timing.preview(&c, 0.21, 1.211).unwrap();
    assert_eq!(p.frame.cursor, 0.117);
    assert_eq!(p.frame.cue, c.frame.cue);
    assert!((p.frame.keys[1].t - 0.46025).abs() < 1e-12);
    let projected = p.projected.as_ref().unwrap();
    let (slow, fast) = rates(projected);
    assert!((fast - 5. / 0.25).abs() < 1e-5);
    assert!((slow - 15. / 0.751).abs() < 1e-5);
    assert!(timing.summary(&p).contains("19.973–20.000"));
    assert!(timing
        .preview(&c, 0.25, 0.253)
        .err()
        .unwrap()
        .to_string()
        .contains(NEIGHBOR));
    assert!(c.undo.is_empty() && c.redo.is_empty());
}

#[test]
fn distance_requires_linear_motion_and_preserves_deliberate_or_float_collapsed_holds() {
    for mode in ["auto", "hold"] {
        let c = open(&corner().replace("linear", mode), 1);
        assert!(by_distance(&c).preview(&c, 0.25, 2.25).is_err());
        assert!(Timing::capture(&c).preview(&c, 0.1, 2.1).is_ok());
    }
    let mut c = open(&corner(), 1);
    for position in [[3., 4., 0.], [3., 4.0000001, 0.]] {
        c.frame.keys[2].offset = position;
        let e = by_distance(&c).preview(&c, 0., 2.).err().unwrap();
        assert!(e.to_string().contains("2 and 3 hold position"), "{e}");
    }
    c.frame.keys.truncate(2);
    assert!(by_distance(&c).preview(&c, 0., 2.).is_err());
    assert!(c.undo.is_empty() && c.redo.is_empty());
}

#[test]
fn distance_requires_a_fresh_supported_unity_curve_and_retains_its_save_guard() {
    use cutscene::CameraCurveRead::*;
    let mut c = open(&corner(), 1);
    let mut receipt = cutscene::CameraValues {
        epoch: "editor".into(),
        revision: "b".repeat(64),
        plan_sha256: cutscene::plan_digest(&c.original).unwrap(),
        shot: "b".into(),
        scene_path: "Assets/Pier.unity".into(),
        position_curve: Linear,
        keys: c.frame.keys.clone(),
    };
    for curve in [Hold, Auto, Custom, Unavailable] {
        receipt.position_curve = curve;
        c.frame.imported = Some(Arc::new(receipt.clone()));
        assert!(by_distance(&c).preview(&c, 0., 2.).is_err());
    }
    receipt.position_curve = Linear;
    c.frame.imported = Some(Arc::new(receipt.clone()));
    let before = by_distance(&c);
    let proof = Arc::new(receipt);
    c.frame.imported = Some(proof.clone());
    assert!(before.preview(&c, 0., 2.).is_err());
    let fresh = by_distance(&c);
    let preview = fresh.preview(&c, 0., 2.).unwrap();
    c.apply_path_preview(preview).unwrap();
    assert!(Arc::ptr_eq(c.frame.imported.as_ref().unwrap(), &proof));
    assert!(fresh.preview(&c, 0., 2.).is_err());
}
