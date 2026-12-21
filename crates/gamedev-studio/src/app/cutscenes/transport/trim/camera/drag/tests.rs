use super::*;

const SCRIPT: &str = r#"# Artist annotations stay in the source.
name="crossing"
[[shot]]
id="harbor"
duration=1.5
subject="Pier"
[[shot]]
id="launch"
duration=3.017
subject="Hull"
blend=0.4
camera_interpolation="hold"
camera_keys=[{t=0.0,offset=[1,2,3]},{t=1.000123,offset=[4,5,6]},{t=2.0,offset=[10,11,12]}]
triggers=[{target="Hull",trigger="Open",at=0.117}]
animations=[{target="Hull", clip="Assets/Waves.fbx#Roll", at=0.4, duration=1.1}]
"#;

fn shot() -> Session {
    let script = cutscene::parse(SCRIPT).unwrap();
    let plan = Arc::new(cutscene::plan(&script, "crossing").unwrap());
    let tracks = Tracks::from_plan(&plan);
    let mut c = Session::open(SCRIPT.into(), plan, 1, 1.5, &tracks, None).unwrap();
    c.apply(Action::Select(1)).unwrap();
    c
}

#[test]
fn small_motion_selects_only_and_the_first_deliberate_direction_wins() {
    assert_eq!(Direction::lock(0, 3.99, -3.), None);
    assert_eq!(Direction::lock(0, 5., 4.), Some(Direction::Time));
    assert_eq!(Direction::lock(2, 5., -8.), Some(Direction::Axis(2)));
    assert_eq!(Direction::lock(0, -5., 5.), Some(Direction::Time));
    assert_eq!(Direction::lock(3, 4., -7.), None);
    assert_eq!(Direction::lock(0, f32::NAN, 8.), None);
    let c = shot();
    // Do not round a selected subframe value when the mouse comes back.
    assert!(c
        .drag_preview(Direction::Time, 0., 12., 300.)
        .unwrap()
        .is_none());
    assert!(c
        .drag_preview(Direction::Axis(0), 12., 2., 300.)
        .unwrap()
        .is_none());
}

#[test]
fn time_drag_previews_a_shot_relative_pose_and_only_release_consumes_history() {
    let mut c = shot();
    let original = c.frame.keys.clone();
    let mut previous = None;
    for dx in [5., 17., 28., 49.7] {
        let preview = c
            .drag_preview(Direction::Time, dx, -80., 300.)
            .unwrap()
            .unwrap();
        assert_eq!(preview.frame.keys[1].offset, [4., 5., 6.]);
        assert_eq!(preview.frame.interpolation, CameraInterpolation::Hold);
        assert_eq!(preview.frame.cursor, preview.frame.keys[1].t);
        assert_eq!(c.frame.keys, original);
        assert!(c.undo.is_empty() && c.redo.is_empty());
        previous = Some(preview);
    }
    let preview = previous.unwrap();
    let key = &preview.frame.keys[1];
    assert_eq!(key.t, 1.5);
    let planned = preview.projected.unwrap();
    assert_eq!(planned[2].t, 1.9); // shot time plus blend pre-roll
    let after = c.apply(Action::Exact(key.t, key.offset)).unwrap().unwrap();
    assert_eq!(after.shots[1].camera.keys, planned);
    assert_eq!(after.signals, c.original.signals);
    assert_eq!(after.animations, c.original.animations);
    assert_eq!(after.shots[0], c.original.shots[0]);
    let (text, _) = c.changes().unwrap();
    assert!(text.starts_with("# Artist annotations"));
    assert!(text.ends_with(SCRIPT.split_once("triggers=").unwrap().1));
    assert_eq!(c.undo.len(), 1);
    c.apply(Action::Command(Command::Undo)).unwrap();
    assert_eq!(c.frame.keys, original);
    assert_eq!(c.frame.cursor, 1.000123);
    // Collision and a cancelled second preview leave Redo available.
    assert!(c.drag_preview(Direction::Time, 99.4, 0., 300.).is_err());
    let _ = c.drag_preview(Direction::Axis(1), 40., 8., 300.).unwrap();
    assert_eq!(c.redo.len(), 1);
    c.apply(Action::Command(Command::Redo)).unwrap();
    assert_eq!(c.frame.keys, preview.frame.keys);
}

#[test]
fn vertical_drag_is_bound_to_the_picked_channel_step_and_original_time() {
    let mut c = shot();
    for axis in 0..3 {
        let base = c.frame.keys.clone();
        let expected = [0.1, 1., 0.01][c.step] * 2.;
        let moved = c
            .drag_preview(Direction::Axis(axis), 100., -16., 300.)
            .unwrap()
            .unwrap();
        let mut keys = base.clone();
        keys[1].offset[axis] += expected;
        assert_eq!(moved.frame.keys, keys);
        assert_eq!(c.frame.keys, base);
        c.apply(Action::Step).unwrap();
    }
    c.frame.keys[1].offset = [999.9, 0., 0.];
    assert!(c.drag_preview(Direction::Axis(0), 0., -16., 300.).is_err());
    assert!(c.drag_preview(Direction::Axis(3), 0., -16., 300.).is_err());
    assert!(c.undo.is_empty());
}

#[test]
fn retiming_refuses_crossing_and_invalid_geometry_and_keeps_the_exact_endpoint() {
    let mut c = shot();
    for dx in [-180., 120., f32::INFINITY, f32::NAN] {
        assert!(c.drag_preview(Direction::Time, dx, 0., 300.).is_err());
    }
    for width in [0., -1., f32::NAN, f32::INFINITY] {
        assert!(c.drag_preview(Direction::Time, 5., 0., width).is_err());
    }
    c.apply(Action::Select(2)).unwrap();
    let end = c
        .drag_preview(Direction::Time, 102., 0., 300.)
        .unwrap()
        .unwrap();
    assert_eq!(end.frame.keys[2].t, 3.017);
    assert!(!c.modified(&c.frame));
    assert!(c.undo.is_empty());
}
