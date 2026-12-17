use super::super::tracks::Lane;
use super::*;

const SCRIPT: &str = r#"name="pier"
[[shot]]
id="before"
duration=2.0006
subject="Gate"
camera_keys=[{t=0.5837,offset=[1,2,3]},{t=2.0006,offset=[1,2,3]}]
[[shot]]
id="after"
duration=3.5006
subject="Gate"
blend=0.5
camera_keys=[{t=0.0,offset=[4,5,6]},{t=0.1166,offset=[1,2,3]}]
signals=[{name="Gate",at=0.1174}]
[[shot]]
id="free"
duration=1.0
subject="Gate"
camera="tracking"
"#;

fn transport() -> Transport {
    let p = cutscene::plan(&cutscene::parse(SCRIPT).unwrap(), "pier").unwrap();
    let mut t = Transport {
        saved: Some(SCRIPT.into()),
        tracks: Arc::new(Tracks::from_plan(&p)),
        source: Some((".".into(), "pier.toml".into(), Arc::new(p))),
        ..Default::default()
    };
    t.key_lane
        .refresh(t.saved.as_ref(), &t.source.as_ref().unwrap().2);
    t
}

#[test]
fn generated_holds_blend_lead_tracking_and_presets_are_not_authored_targets() {
    let mut t = transport();
    assert_eq!(
        t.key_lane
            .marks
            .iter()
            .map(|m| (m.shot, m.index, m.local, m.time))
            .collect::<Vec<_>>(),
        [
            (0, 0, 0.5837, 0.584),
            (0, 1, 2.0006, 2.001),
            (1, 0, 0., 2.001),
            (1, 1, 0.1166, 2.118)
        ]
    );
    assert_eq!(t.key_lane.hit(14., 1.501, 0.02), None);
    assert_eq!(t.key_lane.hit(14., 5.501, 0.02), None);
    assert_eq!(t.key_lane.hit(6., 2.001, 0.01), None);
    assert_eq!(t.key_lane.hit(14., 2.001000002, 0.01), Some(1));
    assert_eq!(t.key_lane.hit(14., 2.000999998, 0.01), Some(1));
    assert!(t.select_key(1));
    assert_eq!((t.position(), t.shot(), t.camera_owner()), (2.001, 1, 0));
    assert!(t.select_key(2));
    assert_eq!((t.position(), t.shot(), t.camera_owner()), (2.001, 1, 1));
    assert!(!t.select_key(4));
    assert_eq!(t.key_lane.selected, Some(2));
}

#[test]
fn picking_a_key_does_not_steal_simultaneous_cues_or_ordinary_frame_controls() {
    let mut t = transport();
    assert_eq!(t.tracks.events.len(), 4);
    assert!(t.select_key(3));
    assert_eq!(t.position(), 2.118);
    assert!(t.selected_event().is_none());
    t.step_event(false);
    assert_eq!(t.selected_event().unwrap().lane, Lane::Signal);
    assert_eq!(t.position(), 2.118);
    assert_eq!(t.key_lane.current(), None);
    assert!(t.select_key(3));
    t.drive(Command::Branch(true), Instant::now());
    assert_eq!(t.frame, 64);
    assert_eq!(t.key_lane.current(), None);
    assert!(t.select_key(3));
    let now = Instant::now();
    t.drive(Command::PreviewPlayback, now);
    t.tick(now + std::time::Duration::from_millis(45));
    assert_eq!(t.key_lane.current(), None);
    t.mix.open = true;
    assert!(!t.select_key(1));
}

#[test]
fn reading_new_script_bytes_invalidates_selection_even_when_the_camera_plan_is_identical() {
    let mut t = transport();
    assert!(t.select_key(3));
    let plan = &t.source.as_ref().unwrap().2;
    let same = t.key_lane.marks.clone();
    t.key_lane.refresh(Some(&Arc::from(SCRIPT)), plan);
    assert_eq!(t.key_lane.selected, Some(3));
    assert!(Arc::ptr_eq(&same, &t.key_lane.marks));
    let updated: Arc<str> = SCRIPT.replace("0.1166", "0.1167").into();
    t.key_lane.refresh(Some(&updated), plan);
    assert_eq!(t.key_lane.selected, None);
    assert!(!Arc::ptr_eq(&same, &t.key_lane.marks));
    assert_eq!(t.key_lane.marks[3].local, 0.1167);
    let mismatch: Arc<str> = SCRIPT.replace("0.1166", "0.2166").into();
    t.key_lane.refresh(Some(&mismatch), plan);
    assert!(!t.key_lane.visible());
    t.key_lane.refresh(None, plan);
    assert!(!t.key_lane.visible());
}

#[test]
fn densely_authored_hits_are_individually_addressable_but_paint_cost_is_bounded_by_width() {
    let mut t = transport();
    let first = t.key_lane.marks[0];
    t.key_lane.marks = (0..=255)
        .map(|index| Mark {
            time: index as f64 * 0.001,
            index,
            ..first
        })
        .collect::<Vec<_>>()
        .into();
    assert_eq!(t.key_lane.hit(14., 0.0774, 0.01), Some(77));
    assert_eq!(t.key_lane.hit(14., 0.0776, 0.01), Some(78));
    assert!(t.select_key(255));
    for width in [2., 7., 11., 67.] {
        let mut count = 0;
        t.key_lane.paint(width, 0.255, |x, y, w, h, _| {
            assert!(x >= 0. && x + w <= width + 1e-5 && y >= 10. && y + h <= 18.);
            count += 1;
        });
        assert!(count >= 3 && count <= 3 + width as usize / 3);
    }
    assert_eq!(t.key_lane.hit(12., f64::NAN, 0.01), None);
    assert_eq!(t.key_lane.hit(12., 0., -1.), None);
}

#[test]
fn only_the_camera_key_band_seeks_exactly_on_a_real_scrub() {
    let mut t = transport();
    t.ruler.set(Some(Bounds::new(
        point(px(20.), px(10.)),
        size(px(700.), px(t.tracks.height())),
    )));
    let x =
        |t: &Transport, at: f64| 20. + 700. * (at / t.source.as_ref().unwrap().2.duration) as f32;
    let y = 10. + t.tracks.row(Lane::Camera);
    t.drive(Command::PreviewPlayback, Instant::now());
    t.scrub(x(&t, 2.118), y + 14.);
    assert!(t.started.is_none() && t.dragging);
    assert_eq!(t.key_lane.selected, Some(3));
    assert_eq!(t.position(), 2.118);
    t.scrub(x(&t, 2.001), y + 6.);
    assert_eq!(t.selected_event().unwrap().lane, Lane::Camera);
    assert_eq!(t.key_lane.current(), None);
    t.scrub(x(&t, 2.118), y + 14.);
    t.scrub(x(&t, 2.118), 15.);
    assert_eq!(t.key_lane.current(), None);
    assert_eq!(t.frame, 63);
}
