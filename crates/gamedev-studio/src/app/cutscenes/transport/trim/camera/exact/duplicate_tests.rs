use super::*;

const SCRIPT: &str = r#"# Keep source comments
name="harbour"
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
camera_keys=[{t=0.0,offset=[1,2,3]},{t=1.000123,offset=[4,5,6]},{t=3.0,offset=[10,11,12]}]
triggers=[{target="Hull",trigger="Open",at=0.117}]
animations=[{target="Hull", clip="Assets/Waves.fbx#Roll", at=0.4, duration=1.1}]
"#;

fn shot() -> Session {
    let script = cutscene::parse(SCRIPT).unwrap();
    let plan = Arc::new(cutscene::plan(&script, "harbour").unwrap());
    let tracks = Tracks::from_plan(&plan);
    Session::open(SCRIPT.into(), plan, 1, 1.5, &tracks, None).unwrap()
}

#[test]
fn copy_at_an_earlier_trigger_previews_the_selected_pose_then_undo_restores_the_source() {
    let mut c = shot();
    c.apply(Action::Select(1)).unwrap();
    c.apply(Action::Cue(0)).unwrap();
    let t = c.duplicate_time();
    let pose = c.frame.keys[c.frame.selected].offset;
    assert_eq!(t, 0.117);
    assert_ne!(c.frame.sample(t), pose);
    let original = c.frame.keys.clone();
    let preview = c.preview_duplicate(t, pose).unwrap();
    assert_eq!(preview.frame.selected, 1);
    assert_eq!(preview.frame.keys[1], CameraKey { t, offset: pose });
    assert_eq!(preview.frame.keys[2], original[1]);
    assert_eq!(preview.frame.keys.len(), 4);
    assert_eq!(preview.frame.interpolation, CameraInterpolation::Linear);
    assert_eq!(c.frame.keys, original);
    assert!(c.undo.is_empty() && c.redo.is_empty());
    let planned = preview.projected.unwrap();
    assert_eq!(planned.len(), 5); // blend hold + four authored keys
    assert_eq!(planned[2].t, 0.517);
    let result = c.install(preview.frame, None).unwrap().unwrap();
    assert_eq!(result.shots[1].camera.keys, planned);
    assert_eq!(result.shots[0], c.original.shots[0]);
    assert_eq!(result.signals, c.original.signals);
    assert_eq!(result.animations, c.original.animations);
    let (text, _) = c.changes().unwrap();
    assert!(text.starts_with("# Keep source comments"));
    assert!(text.ends_with(SCRIPT.split_once("triggers=").unwrap().1));
    assert_eq!(
        cutscene::parse(&text).unwrap().shots[1].camera_keys,
        c.frame.keys
    );
    assert_eq!(c.undo.len(), 1);
    c.apply(Action::Command(Command::Undo)).unwrap();
    assert_eq!(c.frame.keys, original);
    assert_eq!((c.frame.selected, c.frame.cursor), (1, 0.117));
    assert_eq!(c.redo.len(), 1);
    // Preview another candidate, then cancel. Redo is still intact.
    let candidate = c.preview_duplicate(2.75, [-9., 2., 5.]).unwrap();
    assert_eq!(candidate.frame.selected, 2);
    assert_eq!(c.frame.keys, original);
    c.apply(Action::Command(Command::Redo)).unwrap();
    assert_eq!(c.frame.keys.len(), 4);
    assert_eq!(c.frame.keys[1].offset, pose);
}

#[test]
fn a_time_on_another_key_must_be_corrected_explicitly() {
    let mut c = shot();
    assert_eq!(c.duplicate_time(), 1. / RATE);
    c.apply(Action::Select(2)).unwrap();
    assert_eq!(c.duplicate_time(), 89. / RATE);
    c.apply(Action::Seek(1.000123)).unwrap();
    assert_eq!(c.duplicate_time(), 1.000123);
    let old = c.frame.keys.clone();
    for t in [
        f64::NAN,
        f64::INFINITY,
        -0.1,
        0.,
        0.0001,
        1.000123,
        1.0009,
        2.9999,
        3.,
        3.1,
    ] {
        assert!(c.preview_duplicate(t, [1.; 3]).is_err(), "{t}");
    }
    for invalid in [f64::INFINITY, f64::NAN, 1001.] {
        assert!(c.preview_duplicate(1.2, [invalid, 0., 0.]).is_err());
    }
    assert_eq!(c.frame.keys, old);
    assert!(c.undo.is_empty() && c.redo.is_empty());
    c.frame.keys = (0..MAX_CAMERA_KEYS)
        .map(|i| CameraKey {
            t: i as f64 * 0.01,
            offset: [1.; 3],
        })
        .collect();
    assert!(c.preview_duplicate(2.99, [1.; 3]).is_err());
}

#[test]
fn copied_camera_data_keeps_its_recheck_receipt_and_adjusts_only_the_new_key() {
    let mut c = shot();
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
    c.apply(Action::Select(1)).unwrap();
    let old = c.frame.keys.clone();
    let preview = c.preview_duplicate(1.625125, [1.5, 2., 3.]).unwrap();
    assert_eq!(preview.frame.keys[2].t, 1.625125);
    assert_eq!(preview.frame.keys[2].offset, [1.5, 2., 3.]);
    assert_eq!(preview.frame.keys[1], old[1]);
    c.install(preview.frame, None).unwrap();
    for command in [Command::Undo, Command::Redo] {
        assert!(Arc::ptr_eq(c.frame.imported.as_ref().unwrap(), &receipt));
        c.apply(Action::Command(command)).unwrap();
    }
    assert!(Arc::ptr_eq(c.frame.imported.as_ref().unwrap(), &receipt));
    assert_eq!(receipt.keys, old);
}
