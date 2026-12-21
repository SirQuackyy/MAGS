use super::*;
use std::fs;
use storage::Source;

fn wire(layouts: &Layouts) -> Value {
    serde_json::to_value(layouts).unwrap()
}

#[test]
fn only_untouched_playtest_preset_is_reflowed_without_writing() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("layouts.json");
    let mut previous = Layouts::default();
    previous.ratios[1] = Ratios {
        left: 0.15,
        right: 0.21,
        bottom: 0.19,
    };
    let mut old = wire(&previous);
    old.as_object_mut().unwrap().remove("presetRevision");
    old.as_object_mut().unwrap().remove("tools");
    old.as_object_mut().unwrap().remove("windows");
    fs::write(&p, old.to_string()).unwrap();
    let before = fs::read(&p).unwrap();
    let mut migrated = Layouts::load(&p);
    assert_eq!(wire(&migrated), wire(&Layouts::default()));
    assert_eq!(before, fs::read(&p).unwrap());
    // Resize back to the old numbers deliberately. Never re-migrate them.
    migrated.ratios[1] = previous.ratios[1];
    migrated.write(&p, false).unwrap();
    assert_eq!(Layouts::load(&p), migrated);
    old["ratios"][1]["bottom"] = json!(0.26);
    fs::write(&p, old.to_string()).unwrap();
    assert_eq!(Layouts::load(&p).ratios[1].bottom, 0.26);

    old["ratios"][1]["bottom"] = json!(0.19);
    old["tools"] = wire(&previous)["tools"].clone();
    old["tools"][1]["below"] = json!(true);
    fs::write(&p, old.to_string()).unwrap();
    assert_eq!(Layouts::load(&p).ratios[1], previous.ratios[1]);
}

#[test]
fn layout_round_trip_and_corrupt_preference_recovery() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("layouts.json");
    let mut prefs = Layouts::default();
    let mut last = Layouts::default();
    for m in [Mode::Studio, Mode::Playtest, Mode::Review] {
        last = prefs;
        prefs.active = m;
        prefs.ratios[m as usize].left += 0.01;
        prefs.write(&p, false).unwrap();
        assert_eq!(Layouts::load(&p), prefs);
    }
    let mut wrong = wire(&prefs);
    wrong["ratios"][1]["bottom"] = json!(1.2);
    fs::write(&p, wrong.to_string()).unwrap();
    let fallback = Layouts::load(&p);
    assert_eq!(wire(&fallback), wire(&last));
    assert!(matches!(fallback.source, Source::Backup(Some(_), _)));
    fs::write(&p, b"{").unwrap();
    let mut recovered = Layouts::load(&p);
    assert_eq!(wire(&recovered), wire(&last));
    assert!(recovered.write(&p, false).is_err());
    assert_eq!(fs::read(&p).unwrap(), b"{");
    let backup = fs::read(p.with_extension("json.bak")).unwrap();
    recovered.write(&p, true).unwrap();
    assert_eq!(fs::read(p.with_extension("json.damaged")).unwrap(), b"{");
    assert_eq!(fs::read(p.with_extension("json.bak")).unwrap(), backup);
    assert_eq!(Layouts::load(&p), recovered);
}

#[test]
fn unsupported_or_unrecognized_settings_are_never_downgraded() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("layouts.json");
    let mut prefs = Layouts::default();
    prefs.write(&p, false).unwrap();
    prefs.active = Mode::Playtest;
    prefs.write(&p, false).unwrap();
    // A valid backup is present. It is not authority to overwrite an upgrade.
    for field in ["version", "presetRevision", "future"] {
        let mut changed = wire(&prefs);
        changed[field] = json!(9);
        fs::write(&p, changed.to_string()).unwrap();
        let mut read = Layouts::load(&p);
        assert_eq!(read.source, Source::Blocked);
        assert!(read.write(&p, false).is_err());
        assert!(read.write(&p, true).is_err());
        assert_eq!(fs::read_to_string(&p).unwrap(), changed.to_string());
    }
    let mut changed = wire(&prefs);
    changed["tools"][0]["tabGroup"] = json!("unrecognized");
    fs::write(&p, changed.to_string()).unwrap();
    assert_eq!(Layouts::load(&p).source, Source::Blocked);
    fs::write(&p, vec![b' '; <Layouts as storage::Preference>::LIMIT + 1]).unwrap();
    assert_eq!(Layouts::load(&p).source, Source::Blocked);
}

#[test]
fn stale_second_window_or_locked_preferences_cannot_overwrite() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("layouts.json");
    let mut one = Layouts::default();
    one.write(&p, false).unwrap();
    let mut stale = one;
    one.active = Mode::Review;
    one.write(&p, false).unwrap();
    let bytes = fs::read(&p).unwrap();
    let backup = fs::read(p.with_extension("json.bak")).unwrap();
    assert!(stale.write(&p, false).is_err());
    let lock = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .open(p.with_extension("lock"))
        .unwrap();
    lock.try_lock().unwrap();
    one.active = Mode::Studio;
    assert!(one.write(&p, false).is_err());
    assert_eq!(fs::read(&p).unwrap(), bytes);
    assert_eq!(fs::read(p.with_extension("json.bak")).unwrap(), backup);
    lock.unlock().unwrap();
    drop(lock);
    // An equivalent document with a different byte identity is still external.
    fs::write(&p, [bytes, vec![b'\n']].concat()).unwrap();
    assert!(one.write(&p, false).is_err());
}

#[test]
fn interrupted_rotation_lost_primary_bad_checksum_and_repair_race() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("layouts.json");
    let mut prefs = Layouts::default();
    prefs.active = Mode::Review;
    prefs.write(&p, false).unwrap();
    // Model death between durable backup publication and primary replacement.
    let old = fs::read(&p).unwrap();
    let side = p.with_extension("json.bak");
    let backup = json!({"version":1,"sha256":<sha2::Sha256 as sha2::Digest>::digest(&old).iter().map(|byte| format!("{byte:02x}")).collect::<String>(),
        "json":std::str::from_utf8(&old).unwrap()});
    fs::write(&side, format!("{backup}\n")).unwrap();
    let reread = Layouts::load(&p);
    assert_eq!(wire(&reread), wire(&prefs));
    assert_ne!(reread.source, prefs.source);
    assert!(prefs.write(&p, false).is_err());
    fs::remove_file(&p).unwrap();
    let mut recovered = Layouts::load(&p);
    assert_eq!(recovered.active, Mode::Review);
    assert!(matches!(recovered.source, Source::Backup(None, _)));
    fs::write(&p, b"new external data").unwrap();
    assert!(recovered.write(&p, true).is_err());
    assert_eq!(fs::read(&p).unwrap(), b"new external data");
    let mut tampered = backup;
    tampered["sha256"] = json!("0".repeat(64));
    fs::write(&side, tampered.to_string()).unwrap();
    assert_eq!(Layouts::load(&p).source, Source::Blocked);
    fs::write(&p, &old).unwrap();
    prefs.active = Mode::Studio;
    assert!(prefs.write(&p, false).is_err());
    assert_eq!(fs::read(&p).unwrap(), old);
}

#[test]
fn damaged_without_backup_requires_explicit_reset_and_never_overwrites_earlier_damage() {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("layouts.json");
    fs::write(&p, b"{").unwrap();
    let mut prefs = Layouts::load(&p);
    assert!(matches!(prefs.source, Source::Damaged(_)));
    assert!(prefs.write(&p, false).is_err());
    prefs.write(&p, true).unwrap();
    assert_eq!(Layouts::load(&p), prefs);
    fs::write(&p, b"[").unwrap();
    assert!(Layouts::load(&p).write(&p, true).is_err());
    assert_eq!(fs::read(&p).unwrap(), b"[");
    assert_eq!(fs::read(p.with_extension("json.damaged")).unwrap(), b"{");
}

#[cfg(unix)]
#[test]
fn symlinks_are_not_layout_files_locks_or_backup_targets() {
    for ext in ["json", "json.bak", "lock", "json.damaged"] {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("layouts.json");
        let unrelated = d.path().join("unrelated");
        fs::write(&unrelated, b"untouched").unwrap();
        let mut prefs = Layouts::default();
        if ext != "json" {
            fs::write(&p, serde_json::to_vec(&prefs).unwrap()).unwrap();
            if ext == "json.damaged" {
                fs::write(&p, b"{").unwrap();
            }
            prefs = Layouts::load(&p);
        }
        std::os::unix::fs::symlink(&unrelated, p.with_extension(ext)).unwrap();
        prefs.active = Mode::Review;
        assert!(prefs.write(&p, ext == "json.damaged").is_err());
        assert_eq!(fs::read(&unrelated).unwrap(), b"untouched");
        assert!(p.with_extension(ext).is_symlink());
    }
}
