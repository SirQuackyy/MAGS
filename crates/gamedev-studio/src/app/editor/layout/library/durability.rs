//! Exercise the named-layout shelf with the same real writer interruption
//! fixture used for preset storage. The child touches a fresh temp directory.
use super::*;
use crate::app::editor::layout::storage::durability::{
    STAGES, arm_termination, child_path, groups, terminate_writer,
};
use std::{env, fs};

const CHILD: &str = "MAGS_NAMED_LAYOUT_DURABILITY_CHILD";
const PRIMARY: &str = "editor-named-layouts.json";
const BACKUP: &str = "editor-named-layouts.json.bak";
const DAMAGED: &str = "editor-named-layouts.json.damaged";

fn snapshot(mode: Mode) -> Snapshot {
    let (name, tab) = match mode {
        Mode::Studio => ("Lighting desk", Tab::Lighting),
        Mode::Playtest => ("Playtest desk", Tab::Lighting),
        Mode::Review => ("Effect review", Tab::Vfx),
    };
    let mut prefs = Layouts::default();
    prefs.active = mode;
    prefs.tools[mode as usize] = groups(mode);
    Snapshot::new(name.into(), prefs).with_active_tool(tab)
}

fn rows(modes: &[Mode]) -> Vec<Snapshot> {
    modes.iter().copied().map(snapshot).collect()
}

fn files(scenario: &str) -> [&'static str; 2] {
    match scenario {
        "first" => [PRIMARY, BACKUP],
        "update" => [BACKUP, PRIMARY],
        "repair" => [DAMAGED, PRIMARY],
        _ => panic!("Unknown shelf scenario"),
    }
}

fn stop_during(spec: &str) {
    let parts: Vec<_> = spec.split('/').collect();
    let [scenario, file, stage] = parts.as_slice() else { panic!("Missing shelf phase") };
    assert!(files(scenario).contains(file) && STAGES.contains(stage));
    let path = child_path(PRIMARY);
    let mut next = Shelf::default();
    if *scenario != "first" {
        next.rows = rows(&[Mode::Studio]);
        Shelf::default().commit(&path, &next).unwrap();
        let prior = Shelf::load(&path).unwrap();
        next.rows = rows(&[Mode::Studio, Mode::Playtest]);
        prior.commit(&path, &next).unwrap();
    }
    if *scenario == "repair" {
        fs::write(&path, b"{").unwrap();
    }
    let prior = Shelf::load(&path).unwrap();
    let repair = *scenario == "repair";
    assert_eq!(prior.source.repairable(), repair);
    next.rows = if repair { prior.rows.clone() } else { rows(&[Mode::Review, Mode::Playtest]) };
    arm_termination(file, stage);
    storage::commit(&path, prior.source, &next, repair).unwrap();
    panic!("Missed expected shelf process exit")
}

#[test]
fn named_layout_publication_process_exit_and_restart() {
    if let Ok(spec) = env::var(CHILD) {
        return stop_during(&spec);
    }
    let module = module_path!().split_once("::").unwrap().1;
    let test = format!("{module}::named_layout_publication_process_exit_and_restart");
    let original = rows(&[Mode::Studio]);
    let before = rows(&[Mode::Studio, Mode::Playtest]);
    let next = rows(&[Mode::Review, Mode::Playtest]);
    for scenario in ["first", "update", "repair"] {
        for file in files(scenario) {
            for stage in STAGES {
                let spec = format!("{scenario}/{file}/{stage}");
                let dir = terminate_writer(&test, CHILD, &spec, stage);
                let path = dir.path().join("preferences").join(PRIMARY);
                let installed = matches!(stage, "installed" | "durable");
                let bytes = fs::read(&path).ok();
                let damaged = fs::read(path.with_extension("json.damaged")).ok();
                let loaded = Shelf::load(&path).unwrap();
                assert_eq!(fs::read(&path).ok(), bytes, "Reopen wrote the primary at {spec}");
                let backup = storage::read_verified_backup::<Shelf>(&path).unwrap();
                let (expected_rows, expected_backup, repair) = match scenario {
                    "first" => {
                        let has_primary = file == BACKUP || installed;
                        assert_eq!(loaded.source == Source::New, !has_primary, "{spec}");
                        assert_eq!(bytes.is_some(), has_primary, "{spec}");
                        (if has_primary { next.as_slice() } else { &[] }, (file == BACKUP && installed).then_some(&next), false)
                    }
                    "update" => (
                        if file == PRIMARY && installed { next.as_slice() } else { &before },
                        Some(if file == BACKUP && !installed { &original } else { &before }),
                        false,
                    ),
                    "repair" => {
                        let needs_repair = file == DAMAGED || !installed;
                        assert_eq!(damaged, (file == PRIMARY || installed).then(|| b"{".to_vec()), "{spec}");
                        assert_eq!(bytes.as_deref() == Some(b"{".as_slice()), needs_repair, "{spec}");
                        (original.as_slice(), Some(&original), needs_repair)
                    }
                    _ => unreachable!(),
                };
                assert_eq!(loaded.rows, expected_rows, "Mixed primary shelf at {spec}");
                assert_eq!(backup.as_ref().map(|s| &s.rows), expected_backup, "Mixed backup shelf at {spec}");
                assert_eq!(loaded.source.repairable(), repair, "{spec}");
                if repair {
                    assert!(loaded.commit(&path, &loaded).is_err(), "{spec}");
                    assert_eq!(fs::read(&path).unwrap(), b"{", "{spec}");
                }
                storage::commit(&path, loaded.source, &loaded, repair).unwrap();
                let reopened = Shelf::load(&path).unwrap();
                assert_eq!(reopened.rows, loaded.rows, "{spec}");
                assert!(!reopened.source.repairable(), "{spec}");
                assert!(storage::read_verified_backup::<Shelf>(&path).unwrap().is_some(), "{spec}");
                if !repair {
                    if let Some(bytes) = bytes {
                        assert_eq!(fs::read(&path).unwrap(), bytes, "{spec}");
                    }
                }
            }
        }
    }
}
