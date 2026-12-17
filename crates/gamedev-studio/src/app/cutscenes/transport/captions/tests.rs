use super::*;
use std::fs;

const SCRIPT: &str = r#"
name="dawn"
[[shot]]
id="first"
duration=2.4
subject="Tower"
dialogue=[{line="end",at=2.4,speaker="Ada",text="Wait."}]
[[shot]]
id="next"
duration=4.0
blend=0.4
subject="Tower"
dialogue=[
 {line="lamp",at=0.117,audio="Assets/voice.ogg",speaker="Mara",text="Light the pier."},
 {line="empty",at=1.2,audio="Assets/missing.wav"},
 {line="left",at=2.0,text="Port"},
 {line="right",at=2.0,text="Starboard"},
]
signals=[{name="Line.lamp",at=0.119}]
animations=[{target="Tower",clip="Assets/Artist.fbx#Take",at=0.2,duration=0.9}]
"#;
const CSV: &str = "\u{feff}Key,en,French(fr),ja\r\nlamp,Light the pier.,\"Éclairez, puis\nattendez.\",桟橋を照らす\r\nempty,Wait,,待て\r\n";
fn lab() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    fs::create_dir_all(root.join("Docs/Localization")).unwrap();
    fs::write(root.join("Docs/Localization/Dialog.csv"), CSV).unwrap();
    (dir, root)
}
fn catalog(root: &Path) -> Catalog {
    Catalog::read(root, cutscene::parse(SCRIPT).unwrap())
}

#[test]
fn selected_line_at_the_cut_and_simultaneous_and_ordinary_signals_stay_separate() {
    let plan = cutscene::plan(&cutscene::parse(SCRIPT).unwrap(), "dawn").unwrap();
    assert_eq!(plan.shots[1].clip_start, 2.);
    let tracks = Tracks::from_plan(&plan);
    let at = |lane, time| {
        tracks
            .events
            .iter()
            .find(|m| m.lane == lane && m.time == time)
            .unwrap()
    };
    use tracks::Lane::*;
    assert_eq!(
        spoken(&plan, Some(at(Dialogue, 2.4)), 1, 2.4),
        Ok(("first", "end", 2.4))
    );
    assert!(spoken(&plan, None, 1, 2.4).is_err());
    assert!(spoken(&plan, None, 1, 2.516).is_err());
    for lane in [Dialogue, Voice] {
        assert_eq!(
            spoken(&plan, Some(at(lane, 2.517)), 1, 2.517),
            Ok(("next", "lamp", 2.517))
        );
    }
    assert_eq!(
        spoken(&plan, Some(at(Signal, 2.519)), 1, 2.519),
        Ok(("next", "lamp", 2.517))
    );
    assert!(spoken(&plan, None, 1, 4.4).is_err());
    let pair = tracks
        .events
        .iter()
        .filter(|m| m.lane == Dialogue && m.time == 4.4)
        .map(|m| spoken(&plan, Some(m), 1, m.time).unwrap().1)
        .collect::<Vec<_>>();
    assert_eq!(pair, vec!["left", "right"]);
}

#[test]
fn preserve_wrapped_utf8_missing_cells_and_script_fallback_across_language_changes() {
    let (_dir, root) = lab();
    let db = catalog(&root);
    assert_eq!(db.locales(), ["en", "fr", "ja"]);
    let fr = db.preview("next", "lamp", 2.517, Some("fr"));
    assert_eq!(fr.heading, "Mara · lamp · 2.517 s");
    assert_eq!(fr.text, "Éclairez, puis\nattendez.");
    assert!(!fr.warning && fr.source.contains("Dialog.csv"));
    assert_eq!(
        db.preview("next", "lamp", 2.517, Some("ja")).text,
        "桟橋を照らす"
    );
    assert_eq!(
        db.preview("next", "lamp", 2.517, None).text,
        "Light the pier."
    );
    let empty = db.preview("next", "empty", 3.6, Some("fr"));
    assert!(empty.warning && empty.source.contains("No fallback"));
    let fallback = db.preview("next", "left", 4.4, Some("fr"));
    assert_eq!(fallback.text, "Port");
    assert!(fallback.warning && fallback.source.contains("Using script"));
    assert_eq!(
        fs::read_to_string(root.join("Docs/Localization/Dialog.csv")).unwrap(),
        CSV
    );
}

#[test]
fn switching_is_read_only_and_preserves_subframe_selection_and_artist_lane() {
    let (_dir, root) = lab();
    let script = cutscene::parse(SCRIPT).unwrap();
    let plan = Arc::new(cutscene::plan(&script, "dawn").unwrap());
    let original = plan.as_ref().clone();
    let mut t = Transport {
        tracks: Arc::new(Tracks::from_plan(&plan)),
        source: Some((
            root.clone(),
            "Design/cutscenes/dawn.toml".into(),
            plan.clone(),
        )),
        saved: Some(SCRIPT.into()),
        ..Default::default()
    };
    let index = t
        .tracks
        .events
        .iter()
        .position(|e| e.lane == tracks::Lane::Voice)
        .unwrap();
    t.select(index);
    let at = (t.position(), t.frame, t.selected);
    assert_eq!(at, (2.517, 75, Some(index)));
    let token = t.captions.begin();
    assert!(t.captions.receive(&token, Ok(catalog(&root))));
    for (prev, expected) in [
        (true, "桟橋を照らす"),
        (true, "Éclairez, puis\nattendez."),
        (false, "桟橋を照らす"),
        (false, "Light the pier."),
    ] {
        t.captions.step(prev);
        assert_eq!(t.active_caption(&plan).unwrap().text, expected);
        assert_eq!((t.position(), t.frame, t.selected), at);
        assert_eq!(*t.source.as_ref().unwrap().2, original);
        assert_eq!(t.saved.as_deref(), Some(SCRIPT));
        assert!(t.draft.is_none() && t.started.is_none());
    }
    assert_eq!(original.animations[0].clip, "Assets/Artist.fbx#Take");
}

#[test]
fn late_replies_and_reordered_columns_never_switch_to_the_wrong_language() {
    let (_dir, root) = lab();
    let mut state = State::default();
    let first = state.begin();
    let second = state.begin();
    assert!(!state.receive(&first, Ok(catalog(&root))));
    assert!(state.receive(&second, Ok(catalog(&root))));
    assert!(!state.receive(&second, Ok(catalog(&root))));
    state.step(true);
    assert_eq!(state.locale.as_deref(), Some("ja"));
    let refresh = state.begin();
    fs::write(
        root.join("Docs/Localization/Dialog.csv"),
        "Key,ja,en\nlamp,新,New",
    )
    .unwrap();
    assert!(state.receive(&refresh, Ok(catalog(&root))));
    let db = state.catalog.as_ref().unwrap().as_ref().unwrap();
    assert_eq!(
        db.preview("next", "lamp", 2.517, state.locale.as_deref())
            .text,
        "新"
    );
    let old = state.begin();
    state = State::default();
    assert!(!state.receive(&old, Ok(catalog(&root))));
}

#[test]
fn duplicate_matches_never_guess_between_sheets_rows_or_ambiguous_script_ids() {
    let (_dir, root) = lab();
    let extra = root.join("Docs/Localization/More.csv");
    fs::write(&extra, "Key,fr\nlamp,Autre").unwrap();
    let ambiguous = |db: Catalog| {
        let result = db.preview("next", "lamp", 2.517, Some("fr"));
        assert_eq!(result.text, "Light the pier.");
        assert!(result.warning && result.source.contains("Duplicate"));
    };
    ambiguous(catalog(&root));
    fs::remove_file(extra).unwrap();
    fs::write(
        root.join("Docs/Localization/Dialog.csv"),
        format!("{CSV}lamp,Two,Trois,二\n"),
    )
    .unwrap();
    ambiguous(catalog(&root));
    let script = cutscene::parse(&SCRIPT.replace("line=\"empty\"", "line=\"lamp\"")).unwrap();
    let db = Catalog::read(&root, script);
    assert!(db
        .preview("next", "lamp", 2.517, None)
        .text
        .contains("ambiguous"));
}

#[test]
fn reject_malformed_or_oversized_sheets_before_attribution() {
    let (_dir, root) = lab();
    let csv = root.join("Docs/Localization/Dialog.csv");
    for text in [
        "Key,fr\nlamp,\"incomplete",
        "Key,fr,FR\nlamp,wrong,ambiguous",
        "Key,Key,fr\nlamp,light,no",
        "Key,fr\nlamp,ok,extra",
        "Key,en,fr\nlamp,no",
        "Key,fr\nlamp,\"value\"foo",
    ] {
        fs::write(&csv, text).unwrap();
        let db = catalog(&root);
        assert!(db.locales().is_empty(), "{text:?}");
        assert!(db.preview("next", "lamp", 2.517, None).warning);
    }
    fs::write(&csv, "x".repeat(512 * 1024 + 1)).unwrap();
    assert!(catalog(&root).locales().is_empty());
}

#[cfg(unix)]
#[test]
fn linked_export_and_linked_folder_never_supply_out_of_project_text() {
    use std::os::unix::fs::symlink;
    let (_dir, root) = lab();
    let foreign = tempfile::tempdir().unwrap();
    let outside = foreign.path().join("outside.csv");
    fs::write(&outside, CSV).unwrap();
    let folder = root.join("Docs/Localization");
    let path = folder.join("Dialog.csv");
    fs::remove_file(&path).unwrap();
    symlink(&outside, &path).unwrap();
    assert!(catalog(&root).locales().is_empty());
    fs::remove_file(&path).unwrap();
    fs::remove_dir(&folder).unwrap();
    symlink(foreign.path(), &folder).unwrap();
    assert!(catalog(&root).locales().is_empty());
    assert_eq!(fs::read_to_string(outside).unwrap(), CSV);
}
