use super::super::tests::{timeline, BODY};
use super::*;
use std::fs;

fn camera(t: &Transport) -> &Session {
    t.draft.as_ref().and_then(Draft::camera).unwrap()
}

#[test]
fn key_preview_retimes_and_reopens_without_touching_unrelated_script_data() {
    let md = format!("# Prose\n```toml\n{BODY}```\nKeep this.\n");
    let (dir, path, mut t) = timeline(&md, Lane::Camera);
    assert!(t.arm_camera(Some("uncommitted editor text")).is_err());
    let original = t.source.as_ref().unwrap().2.clone();
    t.arm_camera(Some(&md)).unwrap();
    assert!(t.arm(None).is_err());
    assert!(t.commit(dir.path(), None).is_err());
    let base = camera(&t).frame.keys[0].offset;
    t.adjust_camera(Action::Seek(1.2)).unwrap();
    t.adjust_camera(Action::Insert).unwrap();
    assert_eq!(camera(&t).frame.selected, 1);
    for (i, up) in [true, false, true].into_iter().enumerate() {
        t.adjust_camera(Action::Nudge(i, up)).unwrap();
    }
    let wanted = [base[0] + 0.1, base[1] - 0.1, base[2] + 0.1];
    t.adjust(Command::Branch(true)).unwrap();
    t.adjust(Command::Undo).unwrap();
    assert_eq!(camera(&t).frame.cursor, 1.2);
    t.adjust(Command::Redo).unwrap();
    let moved = 1.2 + 1. / RATE;
    assert!((camera(&t).frame.cursor - moved).abs() < 1e-9);
    t.adjust(Command::Row(false)).unwrap();
    assert_eq!(camera(&t).frame.selected, 2);
    t.adjust(Command::Row(true)).unwrap();
    t.adjust_camera(Action::Remove).unwrap();
    assert_eq!(camera(&t).frame.keys.len(), 2);
    t.adjust(Command::Undo).unwrap();
    assert_eq!(camera(&t).frame.keys[1].offset, wanted);
    let edited = t.source.as_ref().unwrap().2.clone();
    assert_ne!(original.shots[0].camera.keys, edited.shots[0].camera.keys);
    assert_eq!(original.shots[1], edited.shots[1]);
    assert_eq!(original.audio, edited.audio);
    assert_eq!(original.signals, edited.signals);
    assert_eq!(original.animations, edited.animations);
    assert_eq!(fs::read_to_string(&path).unwrap(), md);
    t.commit(dir.path(), Some(&md)).unwrap();
    let saved = fs::read_to_string(&path).unwrap();
    assert!(saved.starts_with("# Prose\n"));
    assert!(saved.ends_with("Keep this.\n"));
    assert!(saved.contains("Assets/Tower.fbx#Wave"));
    let script = cutscene::parse(&saved).unwrap();
    assert_eq!(script.shots[0].camera_keys.len(), 3);
    assert!(script.shots[1].camera_keys.is_empty());
    assert_eq!(cutscene::plan(&script, "dawn").unwrap(), *edited);
    t.arm_camera(Some(&saved)).unwrap();
    t.adjust_camera(Action::Reset).unwrap();
    assert!(!camera(&t).frame.custom);
    assert_eq!(*t.source.as_ref().unwrap().2, *original);
    t.cancel_draft();
    assert_eq!(*t.source.as_ref().unwrap().2, *edited);
    assert_eq!(fs::read_to_string(&path).unwrap(), saved);
    t.arm_camera(None).unwrap();
    t.adjust_camera(Action::Reset).unwrap();
    t.commit(dir.path(), None).unwrap();
    assert!(cutscene::parse(&fs::read_to_string(path).unwrap())
        .unwrap()
        .shots[0]
        .camera_keys
        .is_empty());
}

#[test]
fn guide_holds_outside_keys_and_moves_across_keys_without_crossing_shots() {
    let body = BODY.replace(
        "subject=\"Plaza\"",
        "position=[1.0,2.0,3.0]\nlook_at=\"Tower\"\nblend=0.4",
    );
    let (_dir, _path, mut t) = timeline(&body, Lane::Camera);
    t.seek(105);
    t.arm_camera(None).unwrap();
    assert_eq!(camera(&t).index, 1);
    assert_eq!(camera(&t).frame.cursor, 0.5);
    assert_eq!(camera(&t).frame.keys.last().unwrap().t, 2.);
    t.adjust_camera(Action::Insert).unwrap();
    t.adjust_camera(Action::Nudge(0, true)).unwrap();
    t.adjust_camera(Action::Select(0)).unwrap();
    t.adjust_camera(Action::Seek(1.25)).unwrap();
    t.adjust_camera(Action::Move).unwrap();
    let f = &camera(&t).frame;
    assert_eq!(f.selected, 1);
    assert_eq!(f.keys[1].t, 1.25);
    assert_eq!(f.keys[1].offset, [1., 2., 3.]);
    assert_eq!(f.keys[0].offset, [1.1, 2., 3.]);
    assert_eq!(f.sample(0.), f.keys[0].offset);
    assert!((f.sample(0.875)[0] - 1.05).abs() < 1e-10);
    t.adjust_camera(Action::Remove).unwrap();
    t.adjust_camera(Action::Remove).unwrap();
    let f = &camera(&t).frame;
    assert_eq!(f.keys.len(), 1);
    assert_eq!(f.sample(0.), f.sample(2.));
    assert!(t.adjust_camera(Action::Remove).is_err());
}

#[test]
fn rejected_overlap_out_of_bounds_and_invalid_nudge_do_not_consume_history() {
    let body = BODY.replace(
        "subject=\"Tower\"",
        "subject=\"Tower\"\noffset=[1000.0,0.0,0.0]",
    );
    let (_dir, _path, mut t) = timeline(&body, Lane::Camera);
    t.arm_camera(None).unwrap();
    assert!(t.adjust(Command::Branch(false)).is_err());
    assert!(t.adjust_camera(Action::Nudge(0, true)).is_err());
    assert!(t.adjust_camera(Action::Seek(f64::NAN)).is_err());
    t.adjust_camera(Action::Seek(0.0005)).unwrap();
    assert!(t.adjust_camera(Action::Insert).is_err());
    assert!(camera(&t).undo.is_empty());
    assert!(!camera(&t).frame.custom);
    t.adjust_camera(Action::Seek(1.)).unwrap();
    t.adjust_camera(Action::Insert).unwrap();
    t.adjust_camera(Action::Seek(3.)).unwrap();
    assert!(t.adjust_camera(Action::Move).is_err());
    assert_eq!(camera(&t).frame.keys[1].t, 1.);
    t.adjust(Command::Undo).unwrap();
    assert_eq!(camera(&t).redo.len(), 1);
    t.adjust_camera(Action::Nudge(0, false)).unwrap();
    assert!(camera(&t).redo.is_empty());
}

#[test]
fn orphaned_or_stale_drafts_cannot_save_over_a_newer_revision() {
    let (dir, path, mut t) = timeline(BODY, Lane::Camera);
    t.mix.open = true;
    assert!(t.arm_camera(None).is_err());
    t.mix.open = false;
    t.arm_camera(None).unwrap();
    t.adjust_camera(Action::Nudge(0, true)).unwrap();
    let other = tempfile::tempdir().unwrap();
    assert!(t.commit(other.path(), None).is_err());
    assert!(t.commit(dir.path(), Some("new text")).is_err());
    let mut parked = t.park_trim().unwrap();
    let external = BODY.replace("retained", "external");
    fs::write(&path, &external).unwrap();
    assert!(parked.commit(dir.path(), None).is_err());
    parked.load(dir.path(), None);
    assert!(parked.draft.as_ref().unwrap().stale);
    assert!(parked.adjust_camera(Action::Nudge(0, false)).is_err());
    assert!(parked.adjust(Command::Undo).is_err());
    parked.cancel_draft();
    assert_eq!(fs::read_to_string(path).unwrap(), external);
}

#[test]
fn ruler_distinguishes_frame_seek_from_exact_key_selection_and_locks_tracking() {
    let (_dir, _path, mut t) = timeline(BODY, Lane::Camera);
    t.arm_camera(None).unwrap();
    t.adjust_camera(Action::Seek(1.493)).unwrap();
    t.adjust_camera(Action::Insert).unwrap();
    let f = &camera(&t).frame;
    assert!(matches!(panel::hit(f,3.,106.,10.,212.),Some(Action::Seek(t)) if t == 1.5));
    assert!(matches!(
        panel::hit(f, 3., 106., 36., 212.),
        Some(Action::Select(1))
    ));
    assert!(panel::hit(f, 3., 0., 10., 10.).is_none());
    assert!(panel::hit(f, 3., f32::NAN, 10., 212.).is_none());
    let tracking = BODY.replace(
        "subject=\"Tower\"",
        "subject=\"Tower\"\ncamera=\"tracking\"",
    );
    let (_dir, _path, mut t) = timeline(&tracking, Lane::Camera);
    assert!(t.arm_camera(None).is_err());
    assert!(t.draft.is_none());
}

#[test]
fn applying_all_four_values_replans_once_and_cancel_and_history_keep_the_script_intact() {
    let (_dir, path, mut t) = timeline(BODY, Lane::Camera);
    t.arm_camera(None).unwrap();
    let preset = camera(&t).frame.keys[0].clone();
    t.adjust_camera(Action::Exact(preset.t, preset.offset))
        .unwrap();
    assert!(!camera(&t).frame.custom);
    assert!(camera(&t).undo.is_empty());
    t.adjust_camera(Action::Seek(1.2)).unwrap();
    t.adjust_camera(Action::Insert).unwrap();
    let before = t.source.as_ref().unwrap().2.clone();
    let prior = camera(&t).revision.clone();
    let wanted = CameraKey {
        t: 1.375,
        offset: [-3.125, 4.25, 8.75],
    };
    t.adjust_camera(Action::Exact(wanted.t, wanted.offset))
        .unwrap();
    assert!(!t.current_camera(&prior));
    assert_eq!(camera(&t).undo.len(), 2);
    assert_eq!(camera(&t).frame.selected, 1);
    assert_eq!(camera(&t).frame.cursor, wanted.t);
    assert_eq!(camera(&t).frame.keys[1], wanted);
    let after = t.source.as_ref().unwrap().2.clone();
    assert_eq!(after.shots[0].camera.keys[1], wanted);
    assert_eq!(before.shots[1], after.shots[1]);
    t.adjust(Command::Undo).unwrap();
    assert_eq!(camera(&t).frame.cursor, 1.2);
    assert_eq!(camera(&t).undo.len(), 1);
    assert_eq!(camera(&t).redo.len(), 1);
    assert_eq!(t.source.as_ref().unwrap().2, before);
    t.adjust(Command::Redo).unwrap();
    assert_eq!(camera(&t).undo.len(), 2);
    assert_eq!(t.source.as_ref().unwrap().2, after);
    t.cancel_draft();
    assert_eq!(fs::read_to_string(path).unwrap(), BODY);
}

#[test]
fn exact_values_cannot_cross_neighbors_or_poison_redo_with_invalid_numbers() {
    let (_dir, _path, mut t) = timeline(BODY, Lane::Camera);
    t.arm_camera(None).unwrap();
    for time in [0.75, 1.5, 2.25] {
        t.adjust_camera(Action::Seek(time)).unwrap();
        t.adjust_camera(Action::Insert).unwrap();
    }
    t.adjust_camera(Action::Select(2)).unwrap();
    t.adjust_camera(Action::Nudge(0, true)).unwrap();
    t.adjust(Command::Undo).unwrap();
    let plan = t.source.as_ref().unwrap().2.clone();
    let initial = camera(&t).frame.keys.clone();
    let ticket = camera(&t).revision.clone();
    for time in [
        -1.,
        0.,
        0.5,
        0.75,
        0.75099,
        2.2491,
        2.25,
        2.9,
        4.,
        f64::INFINITY,
        f64::NAN,
    ] {
        assert!(
            t.adjust_camera(Action::Exact(time, [0., 1., 2.])).is_err(),
            "{time}"
        );
    }
    for pos in [
        [f64::NAN, 0., 0.],
        [0., f64::INFINITY, 0.],
        [800., 800., 0.],
        [0., 0., 1000.01],
    ] {
        assert!(t.adjust_camera(Action::Exact(1.375, pos)).is_err());
    }
    assert!(t.current_camera(&ticket));
    assert!(Arc::ptr_eq(&t.source.as_ref().unwrap().2, &plan));
    assert_eq!(camera(&t).frame.keys, initial);
    assert_eq!(camera(&t).undo.len(), 3);
    assert_eq!(camera(&t).redo.len(), 1);
    t.adjust_camera(Action::Exact(0.751, [0., 0., 1000.]))
        .unwrap();
    assert_eq!(camera(&t).frame.keys[2].t, 0.751);
    assert!(camera(&t).redo.is_empty());
}

#[test]
fn single_world_key_accepts_shot_end_and_uses_world_radius() {
    let world = BODY.replace(
        "subject=\"Tower\"",
        "look_at=\"Tower\"\nposition=[1.0,2.0,3.0]",
    );
    let (_dir, _path, mut t) = timeline(&world, Lane::Camera);
    t.arm_camera(None).unwrap();
    t.adjust_camera(Action::Remove).unwrap();
    assert_eq!(camera(&t).frame.keys.len(), 1);
    t.adjust_camera(Action::Exact(3., [1_000_000., 0., 0.]))
        .unwrap();
    assert_eq!(camera(&t).frame.cursor, 3.);
    assert!(t
        .adjust_camera(Action::Exact(0., [1_000_000., 0., 1.]))
        .is_err());
    t.adjust_camera(Action::Exact(0., [-2500., 0., 10.]))
        .unwrap();
    assert_eq!(camera(&t).frame.cursor, 0.);
}

#[test]
fn exact_preview_and_applied_plan_agree_about_blend_holds_without_changing_presets() {
    let body = BODY.replace(
        "subject=\"Plaza\"",
        "subject=\"Plaza\"\ncamera=\"dolly-in\"\nblend=0.4",
    );
    let (_dir, path, mut t) = timeline(&body, Lane::Camera);
    t.seek(90);
    t.arm_camera(None).unwrap();
    let c = camera(&t);
    assert_eq!(c.index, 1);
    let mut key = c.frame.keys[0].clone();
    assert!(c.preview_exact(key.clone()).unwrap().projected.is_none());
    let original = &c.original.shots[1].camera.keys;
    assert_eq!(original.len(), 2);
    assert_eq!(panel::interpolation(original), "Unity uses ease in/out");
    key.offset[0] = 1.;
    let preview = c.preview_exact(key.clone()).unwrap();
    assert!(preview.frame.custom);
    assert_eq!(preview.frame.keys.len(), 2);
    let projected = preview.projected.unwrap();
    assert_eq!(projected.len(), 3);
    assert_eq!(projected[0].offset, projected[1].offset);
    assert_eq!(projected[1].t, 0.4);
    assert_eq!(
        panel::interpolation(&projected),
        "Unity uses clamped auto tangents"
    );
    assert!(c.undo.is_empty());
    t.adjust_camera(Action::Exact(key.t, key.offset)).unwrap();
    assert_eq!(t.source.as_ref().unwrap().2.shots[1].camera.keys, projected);
    t.adjust(Command::Undo).unwrap();
    assert_eq!(t.source.as_ref().unwrap().2.shots[1].camera.keys.len(), 2);
    assert_eq!(fs::read_to_string(path).unwrap(), body);
}

#[test]
fn interpolation_uses_unity_float_positions_including_fixed_and_fractional_world_coordinates() {
    let k = |t, x| CameraKey {
        t,
        offset: [x, 0., 0.],
    };
    assert_eq!(
        panel::interpolation(&[k(0., 1.), k(0.5, 1.), k(1., 1.)]),
        "Unity holds position"
    );
    assert_eq!(
        panel::interpolation(&[k(0., 900_000.), k(1., 900_000.01)]),
        "Unity holds position"
    );
    assert_eq!(
        panel::interpolation(&[k(0., 1.), k(1., 2.)]),
        "Unity uses ease in/out"
    );
    assert_eq!(
        panel::interpolation(&[k(0., 1.), k(0.8, 2.), k(1., 2.)]),
        "Unity uses clamped auto tangents"
    );
}

#[test]
fn position_interpolation_previews_undoes_and_round_trips_with_a_single_save() {
    use CameraInterpolation::*;
    let (dir, path, mut t) = timeline(BODY, Lane::Camera);
    let original = t.source.as_ref().unwrap().2.clone();
    t.arm_camera(None).unwrap();
    t.adjust_camera(Action::Interpolation(Auto)).unwrap();
    assert!(camera(&t).undo.is_empty());
    t.adjust_camera(Action::Seek(1.5)).unwrap();
    t.adjust_camera(Action::Insert).unwrap();
    t.adjust_camera(Action::Exact(1.5, [4., -2., 6.])).unwrap();
    let start = camera(&t).frame.keys[0].offset;
    t.adjust_camera(Action::Interpolation(Linear)).unwrap();
    let mid = camera(&t).frame.sample(0.75);
    assert!((mid[0] - (start[0] + 4.) / 2.).abs() < 1e-10);
    t.adjust_camera(Action::Interpolation(Hold)).unwrap();
    let held = camera(&t).frame.sample(1.49999);
    assert_eq!(held, start);
    assert_eq!(camera(&t).frame.sample(1.5), [4., -2., 6.]);
    assert_eq!(camera(&t).frame.sample(1.501), [4., -2., 6.]);
    assert_eq!(
        t.source.as_ref().unwrap().2.shots[0].camera_interpolation,
        Hold
    );
    t.adjust(Command::Undo).unwrap();
    assert_eq!(camera(&t).frame.interpolation, Linear);
    assert_eq!(camera(&t).frame.sample(0.75), mid);
    t.adjust(Command::Redo).unwrap();
    t.adjust_camera(Action::Seek(0.75)).unwrap();
    t.adjust_camera(Action::Insert).unwrap();
    assert_eq!(camera(&t).frame.keys[1].offset, start);
    assert_eq!(fs::read_to_string(&path).unwrap(), BODY);
    t.commit(dir.path(), None).unwrap();
    let saved = fs::read_to_string(&path).unwrap();
    let script = cutscene::parse(&saved).unwrap();
    assert_eq!(script.shots[0].camera_interpolation, Hold);
    assert_eq!(script.shots[1].camera_interpolation, Auto);
    assert_eq!(
        cutscene::plan(&script, "dawn").unwrap().signals,
        original.signals
    );
    t.arm_camera(None).unwrap();
    assert_eq!(camera(&t).frame.interpolation, Hold);
    t.adjust_camera(Action::Reset).unwrap();
    assert_eq!(camera(&t).frame.interpolation, Auto);
    assert_eq!(*t.source.as_ref().unwrap().2, *original);
    t.adjust(Command::Undo).unwrap();
    assert_eq!(camera(&t).frame.interpolation, Hold);
    t.cancel_draft();
    assert_eq!(fs::read_to_string(&path).unwrap(), saved);
}

#[test]
fn selecting_linear_on_a_preset_materializes_keys_and_undo_restores_procedural_motion() {
    let (_dir, _, mut t) = timeline(BODY, Lane::Camera);
    t.arm_camera(None).unwrap();
    t.adjust_camera(Action::Interpolation(CameraInterpolation::Linear))
        .unwrap();
    let (script, _) = camera(&t).changes().unwrap();
    let shot = &cutscene::parse(&script).unwrap().shots[0];
    assert_eq!(shot.camera_interpolation, CameraInterpolation::Linear);
    assert_eq!(shot.camera_keys, camera(&t).initial.keys);
    let depth = camera(&t).undo.len();
    t.adjust_camera(Action::Interpolation(CameraInterpolation::Linear))
        .unwrap();
    assert_eq!(camera(&t).undo.len(), depth);
    t.adjust(Command::Undo).unwrap();
    assert!(!camera(&t).frame.custom);
    assert!(camera(&t).changes().is_err());
}

#[test]
fn camera_hit_uses_the_visible_channel_when_distinct_keys_share_a_horizontal_pixel() {
    let f = Frame {
        cue: None,
        ease_span: None,
        keys: vec![
            CameraKey {
                t: 60.,
                offset: [0., 100., -5.],
            },
            CameraKey {
                t: 60.1,
                offset: [3., 0., 5.],
            },
        ],
        custom: true,
        imported: None,
        interpolation: CameraInterpolation::Linear,
        selected: 0,
        cursor: 60.,
    };
    // Both dots land at pixel 300. Each row has a different independent range.
    for (y, expected) in [(49., 0), (27., 1), (63., 0), (85., 1), (121., 0), (99., 1)] {
        assert!(
            matches!(panel::hit(&f, 120., 300., y, 600.), Some(Action::Select(i)) if i == expected)
        );
    }
    for y in [10., 38., 74., 110.] {
        assert!(matches!(panel::hit(&f, 120., 300., y, 600.), Some(Action::Seek(t)) if t == 60.));
    }
    for y in [-1., 128., f32::NAN, f32::INFINITY] {
        assert!(panel::hit(&f, 120., 300., y, 600.).is_none());
    }
}

#[test]
fn camera_cue_ticks_keep_overlapping_voice_dialogue_trigger_and_signal_distinct() {
    let (_dir, path, mut t) = timeline(BODY, Lane::Camera);
    t.arm_camera(None).unwrap();
    let c = camera(&t);
    assert_eq!(c.cues.len(), 6);
    assert!(c.current_cue().is_none());
    assert_eq!(c.adjacent_cue(true), None);
    assert_eq!(c.adjacent_cue(false), Some(0));
    // At 100 pixels per second the 117 ms and 120 ms ticks are 0.3 px apart.
    // Upper ruler remains the 30 fps control, even over a marker.
    assert!(matches!(c.ruler_action(17.7,8.,312.), Some(Action::Seek(n)) if n == 4./RATE));
    assert!(c.ruler_action(17.7, 15., 7.).is_none());
    for i in [0, 1, 2, 3, 0] {
        let a = camera(&t).ruler_action(17.7, 15., 312.).unwrap();
        assert!(matches!(a,Action::Cue(at) if at == i));
        t.adjust_camera(a).unwrap();
        let c = camera(&t);
        assert_eq!(c.frame.cursor, 0.117);
        assert_eq!(c.frame.selected, 0);
        assert_eq!(c.current_cue(), Some(i));
        assert!(c.undo.is_empty() && !c.modified(&c.frame));
    }
    let c = camera(&t);
    assert_eq!(c.cues[0].marker.lane, Lane::Dialogue);
    assert_eq!(c.cues[1].marker.lane, Lane::Voice);
    assert_eq!(c.cues[2].marker.title(&c.original), "Flash");
    assert_eq!(
        c.cues[3].marker.title(&c.original),
        "Trigger · Wave · Tower"
    );
    assert_eq!(c.cues[3].color, tracks::TRIGGER);
    for i in 1..6 {
        assert_eq!(camera(&t).adjacent_cue(false), Some(i));
        t.adjust_camera(Action::Cue(i)).unwrap();
        assert_eq!(camera(&t).adjacent_cue(true), Some(i - 1));
    }
    let c = camera(&t);
    assert_eq!(c.frame.cursor, 0.9);
    assert_eq!(c.cues[5].marker.lane, Lane::Animation);
    assert_eq!(c.adjacent_cue(false), None);
    assert_eq!(fs::read_to_string(path).unwrap(), BODY);
}

#[test]
fn camera_cue_navigation_does_not_consume_undo_or_move_a_key_until_requested() {
    let (_dir, path, mut t) = timeline(BODY, Lane::Voice);
    t.arm_camera(None).unwrap();
    let c = camera(&t);
    assert_eq!(c.current_cue(), Some(1));
    let baseline = c.frame.keys.clone();
    let previous = c.revision.clone();
    t.adjust_camera(Action::Cue(3)).unwrap();
    assert!(!t.current_camera(&previous));
    assert_eq!(camera(&t).frame.keys, baseline);
    t.adjust_camera(Action::Insert).unwrap();
    assert_eq!(camera(&t).frame.keys[1].t, 0.117);
    assert_eq!(camera(&t).undo.len(), 1);
    t.adjust(Command::Undo).unwrap();
    t.adjust_camera(Action::Cue(4)).unwrap();
    assert_eq!(camera(&t).redo.len(), 1);
    assert_eq!(camera(&t).frame.cursor, 0.12);
    assert!(t.adjust_camera(Action::Cue(usize::MAX)).is_err());
    assert_eq!(camera(&t).frame.cursor, 0.12);
    t.adjust(Command::Redo).unwrap();
    assert_eq!(camera(&t).frame.keys[1].t, 0.117);
    // Redo returns to the precise Trigger used for insertion even when
    // another cue was inspected after Undo.
    assert_eq!(camera(&t).current_cue(), Some(3));
    assert!(t.adjust_camera(Action::Insert).is_err());
    assert_eq!(camera(&t).undo.len(), 1);
    t.draft.as_mut().unwrap().stale = true;
    assert!(t.adjust_camera(Action::Cue(5)).is_err());
    assert_eq!(camera(&t).frame.cursor, 0.117);
    assert_eq!(fs::read_to_string(path).unwrap(), BODY);
}

#[test]
fn camera_cues_use_the_owning_shot_and_actual_clip_clock_across_fractional_cuts() {
    let body = BODY
        .replace("duration=3.0", "duration=3.0006")
        .replace("at=0.120", "at=3.0006")
        .replace("duration=2.0", "duration=2.0003")
        .replace(
            "subject=\"Plaza\"",
            "subject=\"Plaza\"\nblend=0.4\nsignals=[{name=\"In\",at=0.0},{name=\"Out\",at=2.0003}]",
        )
        .replace(
            "at=0.117,audio=\"Assets/Other.wav\"",
            "at=0.1176,audio=\"Assets/Other.wav\"",
        );
    let (_dir, path, mut t) = timeline(&body, Lane::Camera);
    t.arm_camera(None).unwrap();
    let c = camera(&t);
    let end = c.cues.last().unwrap();
    assert_eq!(end.marker.title(&c.original), "Later");
    assert_eq!(end.local, 3.0006);
    assert_eq!(end.marker.time, 3.001);
    t.cancel_draft();
    let second = t
        .tracks
        .events
        .iter()
        .position(|m| m.lane == Lane::Camera && m.index == 1)
        .unwrap();
    t.select(second);
    t.arm_camera(None).unwrap();
    let c = camera(&t);
    assert_eq!(c.index, 1);
    assert_eq!(c.cues.len(), 4);
    assert_eq!(c.cues[0].marker.title(&c.original), "In");
    assert_eq!(c.cues[0].local, 0.);
    assert_eq!(c.cues[1].local, 0.117);
    assert_eq!(c.cues[3].local, 2.0003);
    t.adjust_camera(Action::Cue(1)).unwrap();
    t.adjust_camera(Action::Insert).unwrap();
    let plan = &t.source.as_ref().unwrap().2;
    assert_eq!(plan.audio[1].time, 3.118);
    assert!(plan.shots[1].camera.keys.iter().any(|k| k.t == 0.517));
    assert_eq!(camera(&t).frame.keys[1].t, 0.117);
    assert_eq!(fs::read_to_string(path).unwrap(), body);
}

#[test]
fn inspecting_frames_around_a_subframe_cue_preserves_the_key_draft_and_redo() {
    let (_dir, path, mut t) = timeline(BODY, Lane::Voice);
    t.arm_camera(None).unwrap();
    t.adjust_camera(Action::Insert).unwrap();
    t.adjust(Command::Undo).unwrap();
    t.adjust_camera(Action::Cue(0)).unwrap();
    let plan = t.source.as_ref().unwrap().2.clone();
    let c = camera(&t);
    let selection = c.frame.selected;
    let keys = c.frame.keys.clone();
    let revision = c.revision.clone();
    assert_eq!(c.frame.cursor, 0.117);
    assert_eq!(panel::frame_badge(c.frame.cursor), "F 3+");
    assert_eq!(
        panel::step_time(c.frame.cursor, c.duration, false),
        Some(0.1)
    );
    let next = panel::step_time(c.frame.cursor, c.duration, true).unwrap();
    t.adjust_camera(Action::Seek(next)).unwrap();
    let c = camera(&t);
    assert_eq!(c.frame.cursor, 4. / RATE);
    assert_eq!(panel::frame_badge(c.frame.cursor), "F 4");
    assert_eq!(c.current_cue(), None);
    assert!(!t.current_camera(&revision));
    assert_eq!(c.frame.selected, selection);
    assert_eq!(c.frame.keys, keys);
    assert!(!c.modified(&c.frame));
    assert!(c.undo.is_empty());
    assert_eq!(c.redo.len(), 1);
    assert!(Arc::ptr_eq(&plan, &t.source.as_ref().unwrap().2));
    t.adjust(Command::Redo).unwrap();
    assert_eq!(camera(&t).frame.keys[1].t, 0.117);
    t.draft.as_mut().unwrap().stale = true;
    assert!(t.adjust_camera(Action::Seek(next)).is_err());
    assert_eq!(camera(&t).frame.cursor, 0.117);
    assert_eq!(fs::read_to_string(path).unwrap(), BODY);
}

#[test]
fn stepping_stays_on_shot_clock_through_a_blend_and_includes_a_fractional_end() {
    let body = BODY
        .replace("duration=3.0", "duration=3.014")
        .replace("duration=2.0", "duration=2.017\nblend=0.4");
    let (_dir, _path, mut t) = timeline(&body, Lane::Camera);
    t.seek(100);
    t.arm_camera(None).unwrap();
    let c = camera(&t);
    assert_eq!(c.index, 1);
    let next = panel::step_time(c.frame.cursor, c.duration, true).unwrap();
    assert_eq!(next, 10. / RATE);
    t.adjust_camera(Action::Seek(next)).unwrap();
    t.adjust_camera(Action::Insert).unwrap();
    assert_eq!(camera(&t).frame.keys[1].t, next);
    let shot = &t.source.as_ref().unwrap().2.shots[1];
    assert!(shot.camera.keys.iter().any(|k| k.t == 0.733));
    assert_eq!(panel::step_time(2., 2.017, true), Some(2.017));
    assert_eq!(panel::step_time(2.017, 2.017, false), Some(2.));
    assert_eq!(panel::step_time(2.017, 2.017, true), None);
    assert_eq!(panel::step_time(0., 2.017, false), None);
    assert_eq!(panel::step_time(f64::NAN, 2., true), None);
    assert_eq!(panel::step_time(0., f64::INFINITY, true), None);
}

#[test]
fn camera_ruler_grid_stays_bounded_and_matches_bidirectional_frame_steps() {
    for n in 1..=(cutscene::MAX_SHOT_S * RATE) as usize {
        let time = n as f64 / RATE;
        let before = (n - 1) as f64 / RATE;
        assert_eq!(panel::step_time(before, time, true), Some(time));
        assert_eq!(panel::step_time(time, time, false), Some(before));
        assert_eq!(panel::frame_badge(time), format!("F {n}"));
    }
    for duration in [0.1, 1.017, 3., 5., cutscene::MAX_SHOT_S] {
        for width in [13., 140., 500., 8192.] {
            let ticks: Vec<_> = panel::ruler_ticks(duration, width).collect();
            assert!((2..=66).contains(&ticks.len()));
            assert_eq!(ticks.first(), Some(&(0., true)));
            assert_eq!(ticks.last(), Some(&(duration, true)));
            for pair in ticks.windows(2) {
                assert!(pair[0].0 < pair[1].0);
                assert!(!panel::frame_badge(pair[0].0).ends_with('+'));
            }
        }
    }
}

#[test]
fn interval_probe_preserves_history_and_insert_uses_the_visible_auto_pose() {
    let body = BODY.replace(
        "subject=\"Tower\"",
        "subject=\"Tower\"\ncamera_keys=[{t=0.0,offset=[0,0,0]},{t=3.0,offset=[64,0,0]}]",
    );
    let (_dir, path, mut t) = timeline(&body, Lane::Camera);
    t.arm_camera(None).unwrap();
    let revision = camera(&t).revision.clone();
    let (_, times) = camera(&t).frame.interval().unwrap();
    t.adjust_camera(Action::Seek(times[0])).unwrap();
    assert!(!t.current_camera(&revision));
    assert!(camera(&t).undo.is_empty());
    assert_eq!(camera(&t).frame.selected, 0);
    assert_eq!(camera(&t).frame.sample(times[0]), [10., 0., 0.]);
    t.adjust_camera(Action::Insert).unwrap();
    let added = &camera(&t).frame.keys[1];
    assert_eq!((added.t, added.offset), (0.75, [10., 0., 0.]));
    assert!(!camera(&t).frame.eased());
    assert_eq!(camera(&t).undo.len(), 1);
    t.adjust(Command::Undo).unwrap();
    assert!(camera(&t).frame.eased());
    t.adjust_camera(Action::Seek(times[2])).unwrap();
    assert_eq!(camera(&t).frame.sample(times[2]), [54., 0., 0.]);
    assert_eq!(camera(&t).redo.len(), 1);
    t.adjust(Command::Redo).unwrap();
    assert_eq!(camera(&t).frame.keys[1].offset, [10., 0., 0.]);
    assert_eq!(fs::read_to_string(&path).unwrap(), body);
}

#[test]
fn artist_and_legacy_tangents_keep_the_linear_guide() {
    let (_dir, _path, mut t) = timeline(BODY, Lane::Camera);
    t.arm_camera(None).unwrap();
    let mut f = camera(&t).frame.clone();
    f.keys[0].offset = [0., 0., 0.];
    f.keys[1].offset = [64., 0., 0.];
    assert!(f.eased());
    for position_curve in [
        cutscene::CameraCurveRead::Custom,
        cutscene::CameraCurveRead::Unavailable,
    ] {
        f.imported = Some(Arc::new(cutscene::CameraValues {
            epoch: "unity".into(),
            revision: "a".repeat(64),
            scene_path: "Assets/Pier.unity".into(),
            plan_sha256: cutscene::plan_digest(&camera(&t).original).unwrap(),
            shot: "first".into(),
            keys: f.keys.clone(),
            position_curve,
        }));
        assert!(!f.eased());
        assert_eq!(f.sample(0.75), [16., 0., 0.]);
    }
}

#[test]
fn selecting_a_storyboard_key_opens_the_precise_authoring_time_even_at_a_shared_cut() {
    let text = BODY.replace("duration=3.0", "duration=3.0006\ncamera_keys=[{t=0.5837,offset=[1,2,3]},{t=3.0006,offset=[4,5,6]}]")
        .replace("duration=2.0", "duration=2.0\nblend=0.4\ncamera_keys=[{t=0.0,offset=[1,2,3]},{t=0.1166,offset=[4,5,6]}]");
    let (_dir, path, mut t) = timeline(&text, Lane::Camera);
    for (slot, owner, index, when) in [
        (0, 0, 0, 0.5837),
        (1, 0, 1, 3.0006),
        (2, 1, 0, 0.),
        (3, 1, 1, 0.1166),
    ] {
        assert!(t.select_key(slot));
        t.arm_camera(None).unwrap();
        let c = camera(&t);
        assert_eq!(
            (c.index, c.frame.selected, c.frame.cursor),
            (owner, index, when)
        );
        assert!(c.undo.is_empty() && !c.modified(&c.frame));
        assert!(!t.select_key(0));
        t.cancel_draft();
        assert_eq!(t.key_lane.selected, Some(slot));
    }
    fs::write(&path, text.replace("0.1166", "0.1167")).unwrap();
    assert!(t.arm_camera(None).is_err());
}
