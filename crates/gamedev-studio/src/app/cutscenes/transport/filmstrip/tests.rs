use super::*;
use std::time::Duration;

const SHOTS: &str = r#"name="harbor"
[[shot]]
id="in"
duration=2.017
subject="Bell"
[[shot]]
id="bell"
duration=1.999
blend=0.4
subject="Bell"
signals=[{name="Light",at=0.117}]
[[shot]]
id="out"
duration=1.005
blend=0.25
subject="Pier"
[[shot]]
id="end"
duration=1.0
subject="Pier"
"#;

fn strip() -> (Transport, Arc<CutscenePlan>) {
    let p = Arc::new(cutscene::plan(&cutscene::parse(SHOTS).unwrap(), "harbor").unwrap());
    let t = Transport {
        source: Some((".".into(), "harbor.toml".into(), p.clone())),
        tracks: Arc::new(Tracks::from_plan(&p)),
        filmstrip: true,
        ..Default::default()
    };
    (t, p)
}

fn repeat(shot: usize) -> Action {
    Action::Repeat {
        shot,
        playing: false,
    }
}

#[test]
fn neighbors_remain_bounded_and_keep_both_ends_reachable() {
    assert_eq!(neighbors(0, 0), 0..0);
    assert_eq!(neighbors(0, 1), 0..1);
    assert_eq!(neighbors(1, 2), 0..2);
    assert_eq!(neighbors(0, 100), 0..3);
    assert_eq!(neighbors(50, 100), 49..52);
    assert_eq!(neighbors(99, 100), 97..100);
    let (mut t, p) = strip();
    let now = Instant::now();
    assert!(!t.film_action(&p, true, Action::Jump(3), now));
    for i in [1, 2, 3, 2, 1, 0] {
        assert!(t.film_action(&p, true, Action::Jump(i), now));
        assert_eq!((t.shot(), t.position()), (i, p.shots[i].start));
        assert_eq!(t.selected_event().unwrap().lane, tracks::Lane::Camera);
    }
    assert!(t.film_action(&p, true, Action::Toggle, now));
    assert!(t.film_action(&p, false, Action::Jump(1), now));
    assert_eq!(t.position(), 61. / 30.);
    assert!(t.selected_event().is_none());
}

#[test]
fn exact_cut_repeat_does_not_drift_or_flash_an_adjacent_board() {
    let (mut t, p) = strip();
    let now = Instant::now();
    assert_eq!(p.shots[1].clip_start, 1.617);
    assert!(t.film_action(&p, true, Action::Jump(1), now));
    assert_eq!((t.frame, t.position()), (60, 2.017));
    assert!(t.film_action(&p, true, repeat(1), now));
    for n in [0, 1, 30, 10_001] {
        let cut = now + Duration::from_millis(1999 * n);
        for (micros, frame, position) in [
            (0, 60, 2.017),
            (16_000, 60, 2.017),
            (17_000, 61, 61. / 30.),
            (1_998_999, 120, 4.),
        ] {
            t.tick(cut + Duration::from_micros(micros));
            assert_eq!((t.shot(), t.frame, t.position()), (1, frame, position));
            assert!(t.repeating());
        }
    }
    t.drive(Command::PreviewPlayback, now);
    assert!(t.started.is_none());
    t.drive(Command::PreviewPlayback, now);
    assert!(!t.repeating());
    t.tick(now + Duration::from_millis(50));
    assert_eq!(t.shot(), 2);
}

#[test]
fn repeat_pauses_on_cues_frames_collapsing_and_explicit_pause() {
    let (mut t, p) = strip();
    let now = Instant::now();
    assert!(t.film_action(&p, true, Action::Jump(1), now));
    assert!(t.film_action(&p, true, repeat(1), now));
    t.drive(Command::Row(false), now);
    assert_eq!(t.position(), 2.134);
    assert!(t.started.is_none());
    assert!(t.film_action(&p, true, repeat(1), now));
    t.drive(Command::Branch(false), now);
    assert_eq!(t.shot(), 0);
    assert!(t.started.is_none());
    assert!(t.film_action(&p, true, repeat(0), now));
    assert!(t.film_action(
        &p,
        true,
        Action::Repeat {
            shot: 0,
            playing: true
        },
        now
    ));
    assert!(t.started.is_none());
    assert!(t.film_action(&p, true, repeat(0), now));
    assert!(t.film_action(&p, true, Action::Toggle, now));
    assert!(!t.filmstrip && t.started.is_none());
}

#[test]
fn stale_buttons_source_and_repeated_press_cannot_restart_or_retarget() {
    let (mut t, p) = strip();
    let now = Instant::now();
    let equal_content = Arc::new((*p).clone());
    assert!(!t.film_action(&equal_content, true, Action::Jump(1), now));
    assert!(!t.film_action(&p, false, Action::Toggle, now));
    assert!(!t.film_action(&p, true, repeat(1), now));
    t.mix.open = true;
    assert!(!t.film_action(&p, true, repeat(0), now));
    t.mix.open = false;
    t.dragging = true;
    assert!(!t.film_action(&p, true, repeat(0), now));
    t.dragging = false;
    assert!(t.film_action(&p, true, repeat(0), now));
    assert!(!t.film_action(&p, true, repeat(0), now + Duration::from_secs(1)));
    assert_eq!(t.started.unwrap().since, now);
    t.tick(now + Duration::from_millis(2017));
    assert_eq!(t.position(), 0.);
}

#[test]
fn reload_equal_plan_with_changed_bytes_exits_repeat_and_clears_strip() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let folder = root.join("Design/cutscenes");
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("harbor.toml");
    std::fs::write(&path, SHOTS).unwrap();
    let mut t = Transport::default();
    let refresh = |t: &mut Transport| t.load(&root, Some(&cutscene::list(&root).remove(0)));
    refresh(&mut t);
    let plan = t.source.as_ref().unwrap().2.clone();
    let now = Instant::now();
    assert!(t.film_action(&plan, false, Action::Toggle, now));
    assert!(t.film_action(&plan, true, repeat(0), now));
    refresh(&mut t);
    assert!(t.repeating() && t.filmstrip);
    let new = format!("# other editor\n{SHOTS}");
    std::fs::write(&path, &new).unwrap();
    refresh(&mut t);
    assert_eq!(&t.source.as_ref().unwrap().2, &plan);
    assert!(!t.filmstrip && t.started.is_none());
    assert_eq!(std::fs::read_to_string(path).unwrap(), new);
}
