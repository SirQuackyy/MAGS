use super::*;
#[test]
fn delete_review_respects_the_platform_key_and_the_profile() {
    let raw = REGISTRY.iter().find(|e| e.0 == Command::ReviewDelete).unwrap().2;
    let mut key = Keystroke::parse("backspace").unwrap();
    assert_ne!(command_chord(&key).as_deref(), Some(raw));
    if cfg!(target_os = "macos") {
        key.modifiers.platform = true;
    } else {
        key.key = "delete".to_owned();
    }
    let chord = command_chord(&key).unwrap();
    assert_eq!(chord, raw);
    assert_eq!(owner(&Remaps::new(), &chord), Some(raw));
    let map = Remaps::from([(raw.to_owned(), "alt-f10".to_owned())]);
    assert!(valid(&map));
    assert_eq!(owner(&map, &chord), None);
    assert_eq!(owner(&map, "alt-f10"), Some(raw));
}

#[test]
fn reject_ambiguous_or_unsafe_profile() {
    assert!(parse(br#"{"w":"e","e":"w"}"#).is_some());
    for data in [
        r#"{"w":"e"}"#,
        r#"{"w":"ctrl-y"}"#,
        r#"{"ctrl-z":"i"}"#,
        r#"{"f":"enter"}"#,
        r#"{"arbitrary":"g"}"#,
        r#"{"f":"cmd-k"}"#,
        r#"{"w":"escape"}"#,
    ] {
        assert!(parse(data.as_bytes()).is_none(), "{data}");
    }
}

#[test]
fn select_all_respects_previous_chord_owners_and_explicit_remaps() {
    let mut map = parse(br#"{"w":"ctrl-a","e":"i"}"#).unwrap();
    assert_eq!(owner(&map, "ctrl-a"), Some("w"));
    assert_eq!(binding(&map, "ctrl-a"), "");
    assert_eq!(binding(&map, "e"), "i");
    map.remove("w");
    assert_eq!(owner(&map, "ctrl-a"), Some("ctrl-a"));
    let remapped = parse(br#"{"w":"ctrl-a","ctrl-a":"w"}"#).unwrap();
    assert_eq!(owner(&remapped, "w"), Some("ctrl-a"));
    assert!(parse(br#"{"w":"ctrl-a","e":"ctrl-a"}"#).is_none());
    assert!(parse(br#"{"w":"ctrl-a","ctrl-a":"ctrl-a"}"#).is_none());
}

#[test]
fn vertex_defaults_preserve_older_remaps_and_can_be_rebound() {
    let defaults = Remaps::new();
    assert_eq!(owner(&defaults, "v"), Some("v"));
    assert_eq!(owner(&defaults, "shift-v"), Some("shift-v"));

    let inherited = parse(br#"{"w":"v","e":"shift-v"}"#).unwrap();
    assert_eq!(binding(&inherited, "v"), "");
    assert_eq!(binding(&inherited, "shift-v"), "");
    assert_eq!(owner(&inherited, "v"), Some("w"));
    assert_eq!(owner(&inherited, "shift-v"), Some("e"));

    let rebound = parse(br#"{"v":"i","shift-v":"shift-i"}"#).unwrap();
    assert_eq!(owner(&rebound, "i"), Some("v"));
    assert_eq!(owner(&rebound, "shift-i"), Some("shift-v"));
    assert_eq!(owner(&rebound, "v"), None);
    assert_eq!(owner(&rebound, "shift-v"), None);
}

#[test]
fn follow_preserves_earlier_assignments_in_local_and_inherited_profiles() {
    let mut map = parse(br#"{"w":"ctrl-a","e":"shift-f"}"#).unwrap();
    assert_eq!(binding(&map, "ctrl-a"), "");
    assert_eq!(binding(&map, "shift-f"), "");
    assert_eq!(owner(&map, "shift-f"), Some("e"));
    map.remove("e");
    assert_eq!(owner(&map, "shift-f"), Some("shift-f"));
    let inherited = input(vec![entry("Tools/Rotate", 102, 4)]);
    assert_eq!(import::apply(&inherited, &mut map, true, "").unwrap().accepted.len(), 1);
    assert_eq!(owner(&map, "shift-f"), Some("e"));
    assert!(valid(&map));
    assert!(parse(br#"{"e":"shift-f","w":"shift-f"}"#).is_none());
    assert!(parse(br#"{"e":"shift-f","shift-f":"shift-f"}"#).is_none());
    assert!(parse(br#"{"e":"shift-f","shift-f":"e"}"#).is_some());
}

use serde_json::{json, Value};
fn entry(path: &str, code: u32, modifiers: u32) -> Value {
    json!({"identifier":{"path":path},"combinations":[{"m_KeyCode":code,"m_Modifiers":modifiers}]})
}
fn input(entries: Vec<Value>) -> Vec<u8> {
    serde_json::to_vec(&json!({"m_Entries":entries})).unwrap()
}

#[test]
fn startup_unity_ctrl_a_can_only_replace_the_new_implicit_default() {
    let bytes = input(vec![entry("Tools/Move", 97, 2)]);
    let mut inherited = Remaps::new();
    let report = import::apply(&bytes, &mut inherited, true, "").unwrap();
    assert_eq!(report.accepted.len(), 1);
    assert_eq!(owner(&inherited, "ctrl-a"), Some("w"));
    assert_eq!(binding(&inherited, "ctrl-a"), "");
    assert!(valid(&inherited));

    for (mut draft, startup) in [
        (Remaps::new(), false),
        (Remaps::from([("ctrl-a".into(), "ctrl-a".into())]), true),
        (Remaps::from([("e".into(), "ctrl-a".into())]), true),
        (Remaps::from([("w".into(), "i".into())]), true),
    ] {
        let before = draft.clone();
        let report = import::apply(&bytes, &mut draft, startup, "").unwrap();
        assert!(report.accepted.is_empty());
        assert_eq!(report.skipped.len(), 1);
        assert_eq!(draft, before);
    }
}

#[test]
fn unity_import_is_partial_and_preserves_required_commands() {
    let mut draft = Remaps::new();
    let report = import::apply(
        &input(vec![
            entry("Tools/Move", 105, 0),
            entry("Tools/Rotate", 106, 6),
            entry("Tools/Scale", 105, 8),
            entry("Custom/Run", 122, 2),
            json!({"identifier":{"path":"Tools/Rect"},"combinations":[]}),
        ]),
        &mut draft,
        false,
        "",
    )
    .unwrap();
    assert_eq!(
        draft,
        Remaps::from([
            ("w".into(), "i".into()),
            ("e".into(), "ctrl-shift-j".into())
        ])
    );
    assert_eq!(report.accepted.len(), 2);
    assert_eq!(report.skipped.len(), 3);
    assert!(report
        .skipped
        .iter()
        .any(|s| s.contains("Physical Control")));
    for (key, mask) in [(122, 2), (121, 2), (101, 0), (107, 2), (112, 6)] {
        let mut draft = Remaps::new();
        let report = import::apply(
            &input(vec![entry("Tools/Move", key, mask)]),
            &mut draft,
            false,
            "",
        )
        .unwrap();
        assert!(draft.is_empty());
        assert_eq!(report.skipped.len(), 1)
    }
}

#[test]
fn import_skips_only_ambiguous_or_blocked_chains_and_keeps_complete_swaps() {
    let mut draft = Remaps::new();
    let report = import::apply(
        &input(vec![
            entry("Tools/Move", 101, 0),
            entry("Tools/Rotate", 119, 0),
            entry("Tools/Scale", 116, 0),
            entry("Tools/Rect", 121, 0),
            entry("Tools/Transform", 122, 2),
            entry("Window/General/Scene", 105, 0),
            entry("Window/General/Game", 105, 0),
            entry("Window/General/Hierarchy", 110, 0),
            entry("Main Menu/Window/General/Hierarchy", 111, 0),
            entry("Window/General/Inspector", 282, 0),
        ]),
        &mut draft,
        false,
        "",
    )
    .unwrap();
    assert_eq!(
        draft,
        Remaps::from([
            ("w".into(), "e".into()),
            ("e".into(), "w".into()),
            ("ctrl-3".into(), "f1".into())
        ])
    );
    assert_eq!(report.accepted.len(), 3);
    assert_eq!(report.skipped.len(), 7);
    assert!(report
        .skipped
        .iter()
        .any(|s| s.contains("Already used by Rect")));
    assert!(report.skipped.iter().any(|s| s.contains("Duplicate")));
    assert!(valid(&draft));
}

#[test]
fn startup_import_respects_local_bindings_and_voice() {
    let mut draft = Remaps::from([("w".into(), "i".into())]);
    let report = import::apply(
        &input(vec![
            entry("Tools/Move", 106, 0),
            entry("Tools/Rotate", 105, 0),
            entry("Tools/Rect", 106, 6),
            entry("Tools/Scale", 110, 0),
        ]),
        &mut draft,
        true,
        "ctrl-shift-j",
    )
    .unwrap();
    assert_eq!(report.accepted.len(), 1);
    assert_eq!(report.skipped.len(), 3);
    assert_eq!(
        draft,
        Remaps::from([("w".into(), "i".into()), ("r".into(), "n".into())])
    );
    assert!(check_target("ctrl-shift-space", "").is_err());
    #[cfg(target_os = "macos")]
    assert!(check_target("ctrl-shift-j", "cmd-shift-j").is_err());
}

#[test]
fn invalid_or_oversized_source_never_mutates_a_draft() {
    let mut draft = Remaps::from([("w".into(), "i".into())]);
    let original = draft.clone();
    for bytes in [
        b"{}".to_vec(),
        vec![0; 512 * 1024 + 1],
        input(vec![Value::Null; 4097]),
    ] {
        assert!(import::apply(&bytes, &mut draft, false, "").is_err());
        assert_eq!(draft, original);
    }
    for raw in [
        "ctrl-",
        "bogus",
        "ctrl-ctrl-i",
        "f13",
        "cmd-k",
        "fn-i",
        "ctrl-tab",
        "tab",
        "ctrl-shift-s",
        "alt-f4",
        "ctrl-s>z",
    ] {
        assert!(check_target(raw, "").is_err(), "{raw}");
    }
}

#[test]
fn persisted_draft_rejects_changed_files_and_competing_editors() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("editor-shortcuts.json");
    let original = Profile::default();
    let map = Remaps::from([("w".into(), "i".into())]);
    let bytes = original.persist(&path, &map).unwrap();
    assert_eq!(parse(&bytes).unwrap(), map);
    assert!(original.persist(&path, &Remaps::new()).is_err());
    let loaded = Profile {
        raw: Some(bytes.clone()),
        ..Default::default()
    };
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .open(dir.path().join("editor-shortcuts.lock"))
        .unwrap();
    lock.lock().unwrap();
    assert_eq!(
        loaded.persist(&path, &Remaps::new()),
        Err("Another editor is saving shortcuts. Try again.")
    );
    assert_eq!(fs::read(&path).unwrap(), bytes);
    lock.unlock().unwrap();
    drop(lock);
    fs::write(&path, b"{corrupt").unwrap();
    assert_eq!(
        loaded.persist(&path, &Remaps::new()),
        Err("Shortcuts changed in another editor. Restart MAGS before saving.")
    );
    assert_eq!(fs::read(&path).unwrap(), b"{corrupt");
    assert!(original
        .persist(&path, &Remaps::from([("w".into(), "e".into())]))
        .is_err());
}

#[test]
fn unity_file_is_read_only_and_links_are_rejected() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("Unity.shortcut");
    let bytes = input(vec![entry("Tools/Rotate", 106, 6)]);
    fs::write(&path, &bytes).unwrap();
    let mut draft = Remaps::new();
    import::apply(&import::read(&path).unwrap(), &mut draft, false, "").unwrap();
    assert_eq!(fs::read(&path).unwrap(), bytes);
    assert!(import::read(Path::new("Unity.shortcut")).is_err());
    #[cfg(unix)]
    {
        let alias = dir.path().join("Forward.shortcut");
        std::os::unix::fs::symlink(&path, &alias).unwrap();
        assert!(import::read(&alias).is_err());
    }
}

#[test]
fn existing_z_and_x_assignments_win_over_new_handle_defaults() {
    let map = parse(br#"{"w":"z","e":"x"}"#).unwrap();
    for (chord, source) in [("z", "w"), ("x", "e")] {
        assert_eq!(binding(&map, chord), "");
        assert_eq!(owner(&map, chord), Some(source));
    }
    assert!(parse(br#"{"w":"z","z":"w","x":"e","e":"x"}"#).is_some());
    assert!(parse(br#"{"w":"z","e":"z"}"#).is_none());
    assert!(parse(br#"{"e":"x","x":"x"}"#).is_none());
}

#[test]
fn align_preserves_a_preexisting_binding_without_masking_follow_or_frame() {
    let inherited = parse(br#"{"w":"ctrl-shift-f"}"#).unwrap();
    assert_eq!(binding(&inherited, "ctrl-shift-f"), "");
    assert_eq!(owner(&inherited, "ctrl-shift-f"), Some("w"));
    for chord in ["shift-f", "f"] {
        assert_eq!(owner(&inherited, chord), Some(chord));
    }
    assert!(parse(br#"{"w":"ctrl-shift-f","ctrl-shift-f":"w"}"#).is_some());
    assert!(parse(br#"{"w":"ctrl-shift-f","e":"ctrl-shift-f"}"#).is_none());
}

#[test]
fn scene_documents_yield_to_prior_custom_bindings_and_support_imported_swaps() {
    let existing = parse(br#"{"w":"ctrl-o","e":"ctrl-n"}"#).unwrap();
    assert_eq!(owner(&existing, "ctrl-o"), Some("w"));
    assert_eq!(owner(&existing, "ctrl-n"), Some("e"));
    assert_eq!(binding(&existing, "ctrl-n"), "");
    assert_eq!(binding(&existing, "ctrl-o"), "");
    let mut map = Remaps::new();
    let bytes = input(vec![
        entry("Main Menu/File/New Scene", 111, 2),
        entry("File/Open Scene...", 110, 2),
    ]);
    let report = import::apply(&bytes, &mut map, false, "").unwrap();
    assert_eq!(report.accepted.len(), 2);
    assert_eq!(owner(&map, "ctrl-o"), Some("ctrl-n"));
    assert_eq!(owner(&map, "ctrl-n"), Some("ctrl-o"));
    assert!(valid(&map));
}

#[test]
fn music_layer_keys_respect_older_profiles_and_explicit_swaps() {
    let mut map = parse(br#"{"w":"shift-down","e":"shift-up"}"#).unwrap();
    assert_eq!(owner(&map, "shift-down"), Some("w"));
    assert_eq!(owner(&map, "shift-up"), Some("e"));
    assert_eq!(binding(&map, "shift-up"), "");
    map.remove("e");
    assert_eq!(owner(&map, "shift-up"), Some("shift-up"));
    assert!(parse(br#"{"w":"shift-down","shift-down":"w"}"#).is_some());
    assert!(parse(br#"{"w":"shift-down","shift-down":"shift-down"}"#).is_none());
}

#[test]
fn tab_key_chords_have_one_owner_and_preserve_older_profile_assignments() {
    for (right, raw, fallback) in [
        (false, "ctrl-shift-alt-left", "ctrl-alt-left"),
        (true, "ctrl-shift-alt-right", "ctrl-alt-right"),
    ] {
        let cmd = Command::MoveToolTab(right);
        assert_eq!(REGISTRY.iter().filter(|r| r.0 == cmd || r.2 == raw).count(), 1);
        assert!(REGISTRY.iter().any(|r| r.0 == cmd && r.2 == raw));
        let mut key = Keystroke::parse(raw).unwrap();
        assert_eq!(command_chord(&key).as_deref(), Some(raw));
        key.modifiers.shift = false;
        assert_eq!(command_chord(&key).as_deref(), Some(fallback));
        if cfg!(target_os = "macos") {
            key.modifiers.control = false;
            key.modifiers.platform = true;
            key.modifiers.shift = true;
            assert_eq!(command_chord(&key).as_deref(), Some(raw));
        }
        let mut previous = Remaps::from([("w".into(), raw.to_owned())]);
        assert!(valid(&previous));
        assert_eq!(owner(&previous, raw), Some("w"));
        assert_eq!(binding(&previous, raw), "");
        previous.insert(raw.into(), "alt-f10".into());
        assert!(valid(&previous));
        assert_eq!(owner(&previous, "alt-f10"), Some(raw));
        previous.insert(raw.into(), fallback.into());
        assert!(!valid(&previous));
    }
}

#[test]
fn tool_column_key_has_one_owner_and_yields_to_existing_custom_bindings() {
    let raw = "ctrl-shift-alt-j";
    let command = Command::ToolRowPlacement;
    assert_eq!(REGISTRY.iter().filter(|r| r.0 == command || r.2 == raw).count(), 1);
    assert!(REGISTRY.iter().any(|r| r.0 == command && r.2 == raw));
    let mut key = Keystroke::parse(raw).unwrap();
    assert_eq!(command_chord(&key).as_deref(), Some(raw));
    assert!(check_target(raw, "").is_ok());
    key.modifiers.platform = true;
    assert_eq!(command_chord(&key), None);
    key.modifiers.control = false;
    assert_eq!(command_chord(&key).as_deref(), cfg!(target_os = "macos").then_some(raw));
    key.modifiers.function = true;
    assert_eq!(command_chord(&key), None);
    let mut map = Remaps::from([("w".into(), raw.into())]);
    assert!(valid(&map));
    assert_eq!(binding(&map, raw), "");
    assert_eq!(owner(&map, raw), Some("w"));
    map.insert(raw.into(), "alt-f9".into());
    assert!(valid(&map));
    assert_eq!(owner(&map, "alt-f9"), Some(raw));
    for reserved in ["ctrl-tab", "ctrl-shift-tab", "ctrl-alt-left", "ctrl-alt-right"] {
        map.insert(raw.into(), reserved.into());
        assert!(!valid(&map), "{reserved}");
    }
    // A remapped column binding owns a newer default, even after reloading
    // the profile. Two explicit assignments to one chord must still fail.
    for inherited in ["ctrl-shift-alt-left", "ctrl-shift-alt-right", "ctrl-pageup", "ctrl-pagedown"] {
        map.insert(raw.into(), inherited.into());
        let restored = parse(&serde_json::to_vec(&map).unwrap()).unwrap();
        assert_eq!(owner(&restored, inherited), Some(raw));
        assert_eq!(binding(&restored, inherited), "");
        assert_eq!(owner(&restored, raw), Some("w"));
        let mut colliding = restored;
        colliding.insert("e".into(), inherited.into());
        assert!(parse(&serde_json::to_vec(&colliding).unwrap()).is_none());
    }
}

#[test]
fn tab_key_cycle_respects_custom_bindings_modifiers_and_fixed_panel_switching() {
    for (next, raw, alias) in [
        (false, "ctrl-pageup", "alt-f8"),
        (true, "ctrl-pagedown", "alt-f9"),
    ] {
        let command = Command::SwitchToolTab(next);
        assert_eq!(REGISTRY.iter().filter(|r| r.0 == command || r.2 == raw).count(), 1);
        assert!(REGISTRY.iter().any(|r| r.0 == command && r.2 == raw));
        let mut stroke = Keystroke::parse(raw).unwrap();
        assert_eq!(command_chord(&stroke).as_deref(), Some(raw));
        assert!(check_target(raw, "").is_ok());
        assert!(check_target(&stroke.key, "").is_err());
        stroke.modifiers.platform = true;
        assert_eq!(command_chord(&stroke), None);
        stroke.modifiers.control = false;
        assert_eq!(command_chord(&stroke).as_deref(), cfg!(target_os = "macos").then_some(raw));
        stroke.modifiers.function = true;
        assert_eq!(command_chord(&stroke), None);
        let mut map = Remaps::from([("w".into(), raw.into())]);
        assert!(valid(&map));
        assert_eq!(binding(&map, raw), "");
        assert_eq!(owner(&map, raw), Some("w"));
        map.insert(raw.into(), alias.into());
        assert!(valid(&map));
        assert_eq!(owner(&map, alias), Some(raw));
        for reserved in ["ctrl-tab", "ctrl-shift-tab", "ctrl-alt-left", "ctrl-alt-right"] {
            map.insert(raw.into(), reserved.into());
            assert!(!valid(&map), "{reserved}");
        }
        // The newer Move Tab defaults yield to an older explicit assignment.
        // A second explicit owner must still fail, even after a profile reload.
        for move_key in ["ctrl-shift-alt-left", "ctrl-shift-alt-right"] {
            map.insert(raw.into(), move_key.into());
            let loaded = parse(&serde_json::to_vec(&map).unwrap()).unwrap();
            assert_eq!(owner(&loaded, move_key), Some(raw));
            assert_eq!(binding(&loaded, move_key), "");
            assert_eq!(owner(&loaded, raw), Some("w"));
            let mut duplicate = loaded;
            duplicate.insert("e".into(), move_key.into());
            assert!(parse(&serde_json::to_vec(&duplicate).unwrap()).is_none());
        }
    }
}

#[test]
fn camera_shot_defaults_yield_to_existing_profiles_and_have_one_owner() {
    for (command, chord) in [
        (Command::CameraFrame(false), "shift-left"),
        (Command::CameraFrame(true), "shift-right"),
        (Command::CameraCue(false), "alt-left"),
        (Command::CameraCue(true), "alt-right"),
        (Command::InsertCameraKey, "k"),
        (Command::MoveCameraKey, "shift-k"),
    ] {
        assert!(command.camera_timeline());
        assert_eq!(REGISTRY.iter().filter(|r| r.0 == command || r.2 == chord).count(), 1);
        assert!(REGISTRY.iter().any(|r| r.0 == command && r.2 == chord));
        assert_eq!(command_chord(&Keystroke::parse(chord).unwrap()).as_deref(), Some(chord));
        let mut old = Remaps::from([("w".into(), chord.to_owned())]);
        assert!(valid(&old));
        assert_eq!(owner(&old, chord), Some("w"));
        assert_eq!(binding(&old, chord), "");
        old.insert(chord.into(), "alt-f8".into());
        assert!(valid(&old));
        assert_eq!(owner(&old, "alt-f8"), Some(chord));
        old.insert(chord.into(), "ctrl-k".into());
        assert!(!valid(&old));
    }
    for (mask, chord) in [(0, "k"), (4, "shift-k")] {
        let mut map = Remaps::new();
        let profile = input(vec![entry("Tools/Rotate", 107, mask)]);
        let result = import::apply(&profile, &mut map, true, "").unwrap();
        assert_eq!(result.accepted.len(), 1);
        assert_eq!(owner(&map, chord), Some("e"));
        assert_eq!(binding(&map, chord), "");
        assert_eq!(import::apply(&profile, &mut Remaps::new(), false, "").unwrap().skipped.len(), 1);
    }
}
