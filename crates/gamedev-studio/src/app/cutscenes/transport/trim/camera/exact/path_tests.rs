use super::*;

const SOURCE: &str = r#"# Keep these notes
name="evening"
[[shot]]
id="pier"
duration=1.5
subject="Tower"
[[shot]]
id="boat"
duration=3.0
subject="Hull"
blend=0.4
camera_interpolation="linear"
camera_keys=[{t=0.1,offset=[1,2,3]},{t=1.000123,offset=[4,5,6]},{t=2.5,offset=[10,11,12]}]
triggers=[{target="Hull",trigger="Open",at=0.117}]
animations=[{target="Hull", clip="Assets/Waves.fbx#Roll", at=0.4, duration=1.1}]
"#;

fn open(text: &str, index: usize) -> Session {
    let script = cutscene::parse(text).unwrap();
    let plan = Arc::new(cutscene::plan(&script, "evening").unwrap());
    let tracks = Tracks::from_plan(&plan);
    Session::open(text.into(), plan, index, 1.5, &tracks, None).unwrap()
}

#[test]
fn whole_path_moves_exact_anchor_preserving_times_blend_holds_and_other_tracks_in_one_undo() {
    for mode in ["linear", "hold", "auto"] {
        let source = SOURCE.replace("linear", mode);
        let mut c = open(&source, 1);
        c.apply(Action::Select(1)).unwrap();
        c.apply(Action::Cue(0)).unwrap();
        let before = c.frame.clone();
        let p = c.preview_path(1.000123, [-2., 5., 7.25]).unwrap();
        let after = p.frame.clone();
        assert_eq!(after.keys[0].offset, [-5., 2., 4.25]);
        assert_eq!(after.keys[1].offset, [-2., 5., 7.25]);
        assert_eq!(after.keys[2].offset, [4., 11., 13.25]);
        assert_eq!((after.cursor, after.selected), (0.117, 1));
        assert_eq!(after.interpolation, before.interpolation);
        assert_eq!(c.frame.keys, before.keys);
        assert!(c.undo.is_empty() && c.redo.is_empty());
        for (old, new) in before.keys.iter().zip(&after.keys) {
            assert_eq!(old.t.to_bits(), new.t.to_bits());
            assert_eq!(old.offset[1].to_bits(), new.offset[1].to_bits());
        }
        let projected = p.projected.clone().unwrap();
        assert_eq!(projected.len(), 5);
        assert_eq!(projected.first().unwrap().offset, after.keys[0].offset);
        assert_eq!(projected.last().unwrap().offset, after.keys[2].offset);
        for (old, new) in c.original.shots[1].camera.keys.iter().zip(&projected) {
            assert_eq!(new.t.to_bits(), old.t.to_bits());
        }
        let changed = c.apply_path_preview(p).unwrap().unwrap();
        assert_eq!(changed.shots[1].camera.keys, projected);
        assert_eq!(changed.shots[0], c.original.shots[0]);
        assert_eq!(changed.signals, c.original.signals);
        assert_eq!(changed.animations, c.original.animations);
        let (text, plan) = c.changes().unwrap();
        assert_eq!(plan, *changed);
        assert!(text.starts_with("# Keep these notes"));
        assert!(text.ends_with(source.split_once("triggers=").unwrap().1));
        assert_eq!(
            cutscene::parse(&text).unwrap().shots[1].camera_keys,
            after.keys
        );
        assert_eq!(c.undo.len(), 1);
        assert_eq!(
            c.apply(Action::Command(Command::Undo)).unwrap().unwrap(),
            c.original
        );
        assert_eq!(c.frame.keys, before.keys);
        assert_eq!((c.undo.len(), c.redo.len()), (0, 1));
        assert_eq!(
            c.apply(Action::Command(Command::Redo)).unwrap().unwrap(),
            changed
        );
        assert_eq!((c.frame.cursor, c.frame.selected), (0.117, 1));
    }
}

#[test]
fn retime_invalid_anchor_and_out_of_bounds_neighbor_never_touch_the_draft() {
    let mut c = open(SOURCE, 1);
    c.apply(Action::Select(1)).unwrap();
    let old = c.frame.keys.clone();
    for time in [0., f64::NAN, 1.0, 1.0001230001] {
        assert!(c.preview_path(time, [1.; 3]).is_err());
    }
    for pos in [
        [f64::INFINITY, 0., 0.],
        [0., f64::NAN, 0.],
        [800., 800., 0.],
    ] {
        assert!(c.preview_path(1.000123, pos).is_err());
    }
    let e = c.preview_path(1.000123, [995., 0., 0.]).err().unwrap();
    assert!(e.to_string().starts_with("Key 3"), "{e}");
    assert_eq!(c.frame.keys, old);
    assert!(c.undo.is_empty() && c.redo.is_empty());
    c.frame.keys.truncate(1);
    c.frame.selected = 0;
    assert!(c.preview_path(0.1, [10.; 3]).is_err());
}

#[test]
fn zero_delta_preserves_procedural_motion_and_redo_and_distinct_blend_timing_is_blocked() {
    let mut c = open(SOURCE, 0);
    c.apply(Action::Select(0)).unwrap();
    let first = c.frame.keys[0].clone();
    let changed = c.preview_path(first.t, [2., 3., 4.]).unwrap();
    c.apply_path_preview(changed).unwrap();
    c.apply(Action::Command(Command::Undo)).unwrap();
    let same = c.preview_path(first.t, first.offset).unwrap();
    assert!(!same.frame.custom && same.projected.is_none());
    assert!(c.apply_path_preview(same).unwrap().is_none());
    assert!(!c.frame.custom && c.undo.is_empty() && c.redo.len() == 1);
    let preset = SOURCE
        .split_once("camera_interpolation=")
        .unwrap()
        .0
        .to_owned()
        + "camera=\"orbit\"\n";
    let blended = open(&preset, 1);
    let error = blended.preview_path(0., [5.; 3]).err().unwrap();
    assert!(error.to_string().contains("blend timing"), "{error}");
}

#[test]
fn world_keys_use_world_bounds_preserve_imported_guard_and_exact_anchor_precision() {
    let script = SOURCE.replace("subject=\"Hull\"", "position=[0,1,0]\nlook_at=\"Hull\"");
    let mut c = open(&script, 1);
    let receipt = Arc::new(cutscene::CameraValues {
        epoch: "editor".into(),
        revision: "a".repeat(64),
        plan_sha256: cutscene::plan_digest(&c.original).unwrap(),
        shot: "boat".into(),
        scene_path: "Assets/Harbour.unity".into(),
        position_curve: cutscene::CameraCurveRead::Linear,
        keys: c.frame.keys.clone(),
    });
    c.frame.imported = Some(receipt.clone());
    let goal = [1e-20, -90_000., 0.];
    let moved = c.preview_path(0.1, goal).unwrap();
    assert_eq!(moved.frame.keys[0].offset, goal);
    assert!(c.preview_path(0.1, [999_999., 0., 0.]).is_err());
    c.apply_path_preview(moved).unwrap();
    for cmd in [Command::Undo, Command::Redo] {
        assert!(Arc::ptr_eq(c.frame.imported.as_ref().unwrap(), &receipt));
        c.apply(Action::Command(cmd)).unwrap();
    }
    assert!(Arc::ptr_eq(c.frame.imported.as_ref().unwrap(), &receipt));
    assert_eq!(receipt.keys[0].offset, [1., 2., 3.]);
}

#[test]
fn maximum_authored_key_count_checks_the_final_neighbor_before_accepting_any_position() {
    let mut c = open(SOURCE, 1);
    c.frame.keys = (0..MAX_CAMERA_KEYS)
        .map(|i| CameraKey {
            t: i as f64 / 100.,
            offset: [i as f64, 0., 0.],
        })
        .collect();
    let old = c.frame.keys.clone();
    let p = c.preview_path(0., [745., 0., 0.]).unwrap();
    assert_eq!(p.frame.keys[MAX_CAMERA_KEYS - 1].offset, [1000., 0., 0.]);
    let err = c.preview_path(0., [745.001, 0., 0.]).err().unwrap();
    assert!(err.to_string().starts_with("Key 256"), "{err}");
    assert_eq!(c.frame.keys, old);
    assert!(c.undo.is_empty() && c.redo.is_empty());
}
