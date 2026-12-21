use super::*;
use std::fs;
use tempfile::TempDir;
pub(super) const BODY: &str = r#"# Preserve spacing and retained metadata
name="dawn"
[[shot]]
id="first"
duration=3.0
subject="Tower"
signals=[{name="Flash",at=0.117},{name="Later",at=0.120}]
dialogue=[{line="Tone",at=0.117,audio="Assets/sample.ogg",text="é at=0.117"}]
animations=[{target="Tower", clip="Assets/Tower.fbx#Wave", at=0.9, duration=1.3}]
triggers=[{target="Tower",trigger="Wave",at=0.117}]
[[shot]]
id="last"
duration=2.0
subject="Plaza"
dialogue=[{line="Tone",at=0.117,audio="Assets/Other.wav"}]
"#;

pub(super) fn timeline(source: &str, lane: Lane) -> (TempDir, PathBuf, Transport) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let path = root.join("Design/cutscenes/dawn.md");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, source).unwrap();
    let e = cutscene::list(&root).remove(0);
    assert!(e.problems.is_empty(), "{:?}", e.problems);
    let mut t = Transport::default();
    t.load(&root, Some(&e));
    let index = t.tracks.events.iter().position(|m| m.lane == lane).unwrap();
    t.select(index);
    (dir, path, t)
}

#[test]
fn subframe_voice_and_line_move_together_without_rewriting_markdown_or_unknown_clips() {
    let md = format!(
        "# Intro é\r\n```toml\r\n{}\r\n```\r\nEnd\r\n",
        BODY.replace('\n', "\r\n")
    );
    let (dir, path, mut t) = timeline(&md, Lane::Voice);
    assert!(t.arm(Some("unsaved draft")).is_err());
    t.arm(Some(&md)).unwrap();
    t.adjust(Command::Branch(true)).unwrap();
    assert_eq!(t.position(), 0.150);
    let plan = &t.source.as_ref().unwrap().2;
    assert_eq!(plan.audio[0].time, 0.150);
    assert_eq!(plan.audio[1].time, 3.117);
    assert!(plan
        .signals
        .iter()
        .any(|s| s.name == "Line.Tone" && s.time == 0.150));
    t.adjust(Command::Undo).unwrap();
    assert_eq!(t.position(), 0.117);
    t.adjust(Command::Redo).unwrap();
    assert_eq!(fs::read_to_string(&path).unwrap(), md);
    t.commit(dir.path(), Some(&md)).unwrap();
    let after = fs::read_to_string(&path).unwrap();
    assert_eq!(
        after,
        md.replacen("Tone\",at=0.117", "Tone\",at=0.150333333", 1)
    );
    assert_eq!(
        cutscene::parse(&after).unwrap().shots[0].animations[0].clip,
        "Assets/Tower.fbx#Wave"
    );
}

#[test]
fn signal_follows_its_id_across_reordering_and_clamps_by_rejecting_out_of_range_edits() {
    let (_dir, _path, mut t) = timeline(BODY, Lane::Signal);
    let i = t
        .tracks
        .events
        .iter()
        .position(|m| m.title(&t.source.as_ref().unwrap().2) == "Flash")
        .unwrap();
    t.select(i);
    t.arm(None).unwrap();
    t.adjust(Command::Branch(true)).unwrap();
    assert_ne!(t.selected, Some(i));
    assert_eq!(
        t.selected_event()
            .unwrap()
            .title(&t.source.as_ref().unwrap().2),
        "Flash"
    );
    for _ in 0..4 {
        t.adjust(Command::Branch(false)).unwrap();
    }
    assert_eq!(t.position(), 0.017);
    assert!(t.adjust(Command::Branch(false)).is_err());
    assert_eq!(t.position(), 0.017);
    t.adjust(Command::Undo).unwrap();
    t.adjust(Command::Branch(true)).unwrap();
    assert!(t.draft.as_ref().unwrap().timing().unwrap().redo.is_empty());
}

#[test]
fn animation_start_and_explicit_length_retain_the_clip_reference_and_the_original_order() {
    let (dir, path, mut t) = timeline(BODY, Lane::Animation);
    t.arm(None).unwrap();
    t.adjust(Command::Branch(true)).unwrap();
    let Edit::Timing(d) = &mut t.draft.as_mut().unwrap().edit else {
        panic!()
    };
    d.length = true;
    t.adjust(Command::Branch(false)).unwrap();
    t.commit(dir.path(), None).unwrap();
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        BODY.replace(
            "at=0.9, duration=1.3",
            "at=0.933333333, duration=1.266666667"
        )
    );
    let (_dir, _path, mut t) = timeline(&BODY.replace(", duration=1.3", ""), Lane::Animation);
    t.arm(None).unwrap();
    assert!(t
        .draft
        .as_ref()
        .unwrap()
        .timing()
        .unwrap()
        .source
        .render([0, -1])
        .is_err());
}

#[test]
fn changed_deleted_locked_and_wrong_project_sources_never_receive_a_timing_patch() {
    let (dir, path, mut t) = timeline(BODY, Lane::Dialogue);
    t.arm(None).unwrap();
    t.adjust(Command::Branch(true)).unwrap();
    let other = tempfile::tempdir().unwrap();
    assert!(t.commit(other.path(), None).is_err());
    assert!(t.commit(dir.path(), Some("changed editor")).is_err());
    let lock = fs::File::open(&path).unwrap();
    lock.try_lock().unwrap();
    assert!(t.commit(dir.path(), None).is_err());
    drop(lock);
    let changed = BODY.replace("retained", "external");
    fs::write(&path, &changed).unwrap();
    assert!(t.commit(dir.path(), None).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), changed);
    let entry = cutscene::list(dir.path()).remove(0);
    t.load(dir.path(), Some(&entry));
    assert!(t.draft.as_ref().unwrap().stale);
    assert_eq!(t.position(), 0.150);
    fs::remove_file(&path).unwrap();
    assert!(t.commit(dir.path(), None).is_err());
    assert!(!path.exists());
}

#[test]
fn ambiguous_or_implicit_cues_are_read_only() {
    for s in [
        BODY.replace("Later", "Flash"),
        BODY.replace("Flash\",at=0.117", "Flash\""),
    ] {
        let (_dir, path, mut t) = timeline(&s, Lane::Signal);
        let i = t
            .tracks
            .events
            .iter()
            .position(|m| m.title(&t.source.as_ref().unwrap().2) == "Flash")
            .unwrap();
        t.select(i);
        assert!(t.arm(None).is_err());
        assert_eq!(fs::read_to_string(path).unwrap(), s);
    }
}

#[cfg(unix)]
#[test]
fn replacement_link_cannot_redirect_a_save() {
    let (dir, path, mut t) = timeline(BODY, Lane::Voice);
    t.arm(None).unwrap();
    t.adjust(Command::Branch(true)).unwrap();
    let target = dir.path().join("target.md");
    fs::rename(&path, &target).unwrap();
    std::os::unix::fs::symlink(&target, &path).unwrap();
    assert!(t.commit(dir.path(), None).is_err());
    assert_eq!(fs::read_to_string(target).unwrap(), BODY);
}

#[test]
fn parked_timing_draft_keeps_history_and_rechecks_external_edits_on_return() {
    let (dir, path, mut transport) = timeline(BODY, Lane::Dialogue);
    transport.arm(None).unwrap();
    transport.adjust(Command::Branch(true)).unwrap();
    let mut paused = transport.park_trim().unwrap();
    assert!(!transport.trim_active());
    assert_eq!(paused.position(), 0.150);
    assert_eq!(
        paused.draft.as_ref().unwrap().timing().unwrap().undo.len(),
        1
    );
    let changed = BODY.replace("retained", "external");
    fs::write(&path, &changed).unwrap();
    let entry = cutscene::list(dir.path()).remove(0);
    paused.load(dir.path(), Some(&entry));
    assert!(paused.draft.as_ref().unwrap().stale);
    assert!(paused.commit(dir.path(), None).is_err());
    assert_eq!(fs::read_to_string(&path).unwrap(), changed);
}

#[test]
fn retiming_a_trigger_onto_the_next_shots_trigger_preserves_selection_and_history() {
    let source = BODY.replace("trigger=\"Wave\",at=0.117", "trigger=\"Wave\",at=2.9666")
        + "triggers=[{target=\"Tower\",trigger=\"Wave\",at=0.0}]\n";
    let (_dir, path, mut t) = timeline(&source, Lane::Signal);
    let original = t.source.as_ref().unwrap().2.clone();
    let index = t
        .tracks
        .events
        .iter()
        .position(|m| m.trigger(&original).is_some())
        .unwrap();
    t.select(index);
    t.arm(None).unwrap();
    assert!(t
        .adjust(Command::Branch(true))
        .unwrap_err()
        .to_string()
        .contains("already fires at 3.000 s"));
    assert_eq!(t.selected, Some(index));
    assert_eq!(t.position(), 2.967);
    assert!(Arc::ptr_eq(&t.source.as_ref().unwrap().2, &original));
    assert!(t.draft.as_ref().unwrap().timing().unwrap().undo.is_empty());
    t.adjust(Command::Branch(false)).unwrap();
    assert_eq!(t.position(), 2.933);
    t.adjust(Command::Undo).unwrap();
    assert_eq!(t.position(), 2.967);
    assert!(t.adjust(Command::Branch(true)).is_err());
    t.adjust(Command::Redo).unwrap();
    assert_eq!(t.position(), 2.933);
    assert_eq!(fs::read_to_string(path).unwrap(), source);
}
