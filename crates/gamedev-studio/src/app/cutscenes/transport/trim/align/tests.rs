use super::super::tests::{timeline, BODY};
use super::*;
use std::fs;

fn keyed() -> String {
    BODY.replace(
        "subject=\"Tower\"",
        r#"subject="Tower"
camera_keys=[{t=0.117,offset=[1,2,3]},{t=0.5837,offset=[2,3,4]},{t=1.1,offset=[3,4,5]},{t=1.753,offset=[4,5,6]},{t=2.5,offset=[5,6,7]}]"#,
    )
}

fn timing(t: &mut Transport) -> &mut Timing {
    let Edit::Timing(d) = &mut t.draft.as_mut().unwrap().edit else {
        panic!()
    };
    d
}

#[test]
fn align_voice_or_dialogue_and_keep_a_single_precise_origin_through_history() {
    for lane in [Lane::Voice, Lane::Dialogue] {
        let body = keyed().replace("Tone\",at=0.117", "Tone\",at=0.11700001");
        let (dir, path, mut t) = timeline(&body, lane);
        t.arm(None).unwrap();
        t.align_cue(None).unwrap();
        let ticket = timing(&mut t).revision.clone();
        t.align_cue(Some(true)).unwrap();
        assert!(!Arc::ptr_eq(&ticket, &timing(&mut t).revision));
        assert_eq!(timing(&mut t).undo.len(), 1);
        assert_eq!(timing(&mut t).times(), (0.5837, None));
        let plan = &t.source.as_ref().unwrap().2;
        assert_eq!(plan.audio[0].time, 0.584);
        assert!(plan
            .signals
            .iter()
            .any(|s| s.name == "Line.Tone" && s.time == 0.584));
        assert_eq!(t.selected_event().unwrap().lane, lane);
        t.adjust(Command::Branch(true)).unwrap();
        assert_eq!(t.position(), 0.617);
        t.adjust(Command::Undo).unwrap();
        assert_eq!(t.position(), 0.584);
        t.align_cue(Some(false)).unwrap();
        assert!(!timing(&mut t).modified());
        assert_eq!(timing(&mut t).times().0, 0.11700001);
        assert!(timing(&mut t).redo.is_empty());
        t.adjust(Command::Undo).unwrap();
        t.adjust(Command::Redo).unwrap();
        t.adjust(Command::Undo).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), body);
        t.commit(dir.path(), None).unwrap();
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            body.replacen("Tone\",at=0.11700001", "Tone\",at=0.5837", 1)
        );
    }
}

#[test]
fn fractional_cut_shared_events_and_blend_holds_use_only_owning_shot_keys() {
    let text = r#"name="dawn"
default_blend=0.5
[[shot]]
id="before"
duration=2.0006
subject="Gate"
[[shot]]
id="after"
duration=3.5006
subject="Gate"
camera_keys=[{t=0.1166,offset=[1,2,3]},{t=1.25,offset=[2,3,4]}]
signals=[{name="Gate",at=0.0}]
triggers=[{target="Gate",trigger="Gate",at=0.0}]
"#;
    for kind in ["trigger", "signal"] {
        let (_dir, path, mut t) = timeline(text, Lane::Signal);
        let p = t.source.as_ref().unwrap().2.clone();
        t.select(
            t.tracks
                .events
                .iter()
                .position(|m| m.lane == Lane::Signal && p.signals[m.index].kind == kind)
                .unwrap(),
        );
        t.arm(None).unwrap();
        t.align_cue(None).unwrap();
        assert!(t.align_cue(Some(false)).is_err());
        t.align_cue(Some(true)).unwrap();
        assert_eq!(t.position(), 2.118);
        assert_eq!(timing(&mut t).times(), (0.1174, None));
        let p = &t.source.as_ref().unwrap().2;
        assert_eq!(p.signals[t.selected_event().unwrap().index].kind, kind);
        assert!(p.signals.iter().any(|s| s.kind != kind && s.time == 2.001));
        t.align_cue(Some(true)).unwrap();
        assert_eq!(t.position(), 3.251);
        assert!(t.align_cue(Some(true)).is_err());
        assert_eq!(timing(&mut t).undo.len(), 2);
        assert_eq!(fs::read_to_string(path).unwrap(), text);
    }
}

#[test]
fn aligning_motion_limit_uses_the_projected_start_and_retains_artist_clip() {
    let text = keyed().replace("at=0.9,", "at=0.90000001,");
    let (dir, path, mut t) = timeline(&text, Lane::Animation);
    t.arm(None).unwrap();
    t.align_cue(None).unwrap();
    timing(&mut t).length = true;
    t.align_cue(Some(false)).unwrap();
    let p = &t.source.as_ref().unwrap().2;
    assert_eq!(p.animations[0].time, 0.9);
    assert_eq!(p.animations[0].duration, Some(0.853));
    assert_eq!(timing(&mut t).undo.len(), 1);
    timing(&mut t).length = false;
    t.align_cue(Some(true)).unwrap();
    assert_eq!(t.position(), 1.1);
    t.adjust(Command::Undo).unwrap();
    assert_eq!(t.position(), 0.9);
    t.commit(dir.path(), None).unwrap();
    assert_eq!(
        fs::read_to_string(path).unwrap(),
        text.replace("duration=1.3", "duration=0.853")
    );
}

#[test]
fn implicit_or_overlapping_motion_and_later_out_of_range_nudge_are_blocked() {
    let neighbor = keyed().replace(
        "duration=1.3}]",
        r#"duration=1.3},{target="Tower",clip="Assets/Other.anim",at=2.4,duration=0.3}]"#,
    );
    for text in [keyed().replace(", duration=1.3", ""), neighbor.clone()] {
        let (_dir, path, mut t) = timeline(&text, Lane::Animation);
        t.arm(None).unwrap();
        t.align_cue(None).unwrap();
        if text == neighbor {
            timing(&mut t).length = true;
            assert!(t.align_cue(Some(true)).is_err());
            timing(&mut t).length = false;
            t.align_cue(Some(true)).unwrap();
            assert_eq!(t.position(), 1.1); // exactly touches the next clip
            assert!(t.adjust(Command::Branch(true)).is_err());
            assert_eq!(timing(&mut t).undo.len(), 1);
        } else {
            assert!(t.align_cue(Some(true)).is_err());
            assert!(timing(&mut t).undo.is_empty());
        }
        assert_eq!(fs::read_to_string(path).unwrap(), text);
    }
}

#[test]
fn tracking_changed_source_and_mismatched_selection_cannot_move_the_draft() {
    let text = BODY.replace(
        "subject=\"Tower\"",
        "subject=\"Tower\"\ncamera=\"tracking\"",
    );
    let (_dir, _path, mut t) = timeline(&text, Lane::Voice);
    t.arm(None).unwrap();
    t.align_cue(None).unwrap();
    assert!(t.align_cue(Some(true)).is_err());
    let text = keyed();
    let (_dir, path, mut t) = timeline(&text, Lane::Voice);
    t.arm(None).unwrap();
    t.align_cue(None).unwrap();
    let selected = t.selected;
    t.selected = Some(0);
    assert!(t.align_cue(Some(true)).is_err());
    t.selected = selected;
    let external = text.replace("retained", "external");
    fs::write(&path, &external).unwrap();
    assert!(t.align_cue(Some(true)).is_err());
    assert!(timing(&mut t).undo.is_empty());
    assert_eq!(fs::read_to_string(path).unwrap(), external);
}
