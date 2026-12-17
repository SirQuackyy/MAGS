use super::*;

const SOURCE: &str = r#"# Keep this note and all other lanes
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
camera_keys=[{t=0.0,offset=[1,2,3]},{t=1.000123,offset=[4,5,6]},{t=2.0,offset=[7,8,9]},{t=3.0,offset=[10,11,12]}]
triggers=[{target="Hull",trigger="Start",at=0.5}]
animations=[{target="Hull", clip="Assets/Waves.fbx#Roll", at=0.4, duration=1.1}]
"#;

fn session() -> (Session, CameraValues) {
    let script = cutscene::parse(SOURCE).unwrap();
    let plan = Arc::new(cutscene::plan(&script, "harbour").unwrap());
    let tracks = Tracks::from_plan(&plan);
    let c = Session::open(SOURCE.into(), plan, 1, 1.5, &tracks, None).unwrap();
    let source = CameraValues {
        epoch: "editor".into(),
        revision: "a".repeat(64),
        plan_sha256: cutscene::plan_digest(&c.original).unwrap(),
        shot: "boat".into(),
        scene_path: "Assets/Harbour.unity".into(),
        position_curve: CameraCurveRead::Custom,
        keys: c.frame.keys.clone(),
    };
    (c, source)
}

#[test]
fn only_selected_key_retains_other_times_and_full_receipt_through_undo_redo() {
    let (mut c, mut source) = session();
    let original = c.frame.keys.clone();
    for key in &mut source.keys {
        key.offset[0] += 1.;
    }
    source.keys[1].t = 1.25;
    source.keys[2].t = 2.25;
    c.compare(source.clone()).unwrap();
    for _ in 0..2 {
        c.review_command(Act::Command(Command::Row(false)));
    }
    let prior = c.revision.clone();
    c.choose_keys(KeyPick::Only).unwrap();
    assert!(!Arc::ptr_eq(&prior, &c.revision));
    let mut expected = original.clone();
    expected[2] = source.keys[2].clone();
    let r = c.review.as_ref().unwrap();
    assert!(r.partial());
    assert_eq!((r.at, r.frame.selected, r.frame.cursor), (2, 2, 2.25));
    assert_eq!(r.changes, [0, 1, 2, 3]);
    assert_eq!(r.frame.keys, expected);
    assert_eq!(r.projected.len(), 5);
    assert_eq!(r.projected[0].offset, original[0].offset);
    assert_eq!(r.projected[2].t, 1.4);
    assert_eq!(r.projected[3].t, 2.65);
    assert_eq!(r.frame.interpolation, CameraInterpolation::Auto);
    assert!(c.choose_keys(KeyPick::Toggle).is_err()); // no remaining edit
    assert!(c.undo.is_empty() && c.redo.is_empty());
    let mut changed = source.clone();
    changed.keys[0].offset[0] += 1.; // excluded, but still part of this review
    assert!(c.accept(&changed).is_err());
    assert_eq!(c.frame.keys, original);
    assert!(c.review.is_some() && c.undo.is_empty());
    let accepted = c.accept(&source).unwrap();
    assert_eq!(accepted.shots[0], c.original.shots[0]);
    assert_eq!(accepted.signals, c.original.signals);
    assert_eq!(accepted.animations, c.original.animations);
    assert_eq!(c.undo.len(), 1);
    assert_eq!(c.frame.keys, expected);
    c.apply(Action::Command(Command::Undo)).unwrap();
    assert_eq!(c.frame.keys, original);
    assert!(c.imported().is_none());
    c.apply(Action::Command(Command::Redo)).unwrap();
    assert_eq!(c.imported(), Some(&source));
    let (text, plan) = c.changes().unwrap();
    assert_eq!(plan, *accepted);
    assert_eq!(
        cutscene::parse(&text).unwrap().shots[1].camera_keys,
        expected
    );
    assert!(
        text.starts_with("# Keep this note")
            && text.ends_with(SOURCE.split_once("triggers=").unwrap().1)
    );
}

#[test]
fn skipping_a_key_survives_channel_filters_and_paging_until_restored() {
    let (mut c, mut source) = session();
    source.keys[0].offset[0] = 10.;
    source.keys[1].offset[1] = 20.;
    source.keys[2].offset[2] = 30.;
    source.position_curve = CameraCurveRead::Hold;
    c.compare(source.clone()).unwrap();
    c.choose_keys(KeyPick::Toggle).unwrap();
    let r = c.review.as_ref().unwrap();
    assert_eq!(r.frame.keys[0], c.frame.keys[0]);
    assert_eq!(r.frame.interpolation, CameraInterpolation::Hold);
    assert_eq!(r.frame.sample(0.7), c.frame.keys[0].offset);
    assert_eq!(r.changes, [0, 1, 2]);
    c.choose_channels(Some(0)).unwrap();
    assert_eq!(c.review.as_ref().unwrap().changes, [1, 2]);
    c.choose_channels(None).unwrap();
    c.review_command(Act::Command(Command::Row(true)));
    let r = c.review.as_ref().unwrap();
    assert_eq!((r.at, r.frame.selected), (0, 0));
    assert_eq!(r.frame.keys[0], c.frame.keys[0]);
    assert!(r.skipping_keys());
    c.choose_keys(KeyPick::Toggle).unwrap();
    assert_eq!(c.review.as_ref().unwrap().frame.keys, source.keys);
    c.choose_keys(KeyPick::Only).unwrap();
    c.choose_keys(KeyPick::Toggle).unwrap(); // shot curve alone
    let r = c.review.as_ref().unwrap();
    assert_eq!(r.frame.keys, c.frame.keys);
    assert_eq!(r.frame.interpolation, CameraInterpolation::Hold);
    assert!(c.choose_channels(Some(4)).is_err());
    c.choose_keys(KeyPick::All).unwrap();
    let r = c.review.as_ref().unwrap();
    assert!(!r.partial());
    assert_eq!(r.frame.keys, source.keys);
    c.review_command(Act::Command(Command::Cancel));
    assert!(c.undo.is_empty() && c.redo.is_empty() && c.review.is_none());
    assert_eq!(c.frame.keys, c.initial.keys);
}

#[test]
fn mixed_retimes_must_not_cross_an_omitted_neighbor_or_erase_the_old_preview() {
    let (mut c, mut source) = session();
    source.keys[1].t = 2.;
    source.keys[2].t = 2.5;
    c.compare(source.clone()).unwrap();
    let old = c.revision.clone();
    let projected = c.review.as_ref().unwrap().projected.clone();
    assert!(c.choose_keys(KeyPick::Only).is_err());
    assert!(!Arc::ptr_eq(&old, &c.revision));
    let r = c.review.as_ref().unwrap();
    assert_eq!(r.projected, projected);
    assert_eq!(r.frame.keys, source.keys);
    assert!(!r.partial() && c.undo.is_empty());
    c.review_command(Act::Command(Command::Row(false)));
    c.choose_keys(KeyPick::Only).unwrap();
    let r = c.review.as_ref().unwrap();
    assert_eq!(r.frame.keys[1].t, 1.000123);
    assert_eq!(r.frame.keys[2].t, 2.5);
    assert_eq!(r.frame.cursor, 2.5);
}
