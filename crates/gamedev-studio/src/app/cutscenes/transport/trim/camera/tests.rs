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
