//! Exercise the real writer using only new temporary files. A child running
//! this exact Rust test waits for the parent to terminate it while it owns the writer lock.
//! No crash hooks or environment switches exist in a desktop build.
use super::*;
use std::{
    cell::RefCell, env, path::PathBuf,
    process::{Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const CHILD: &str = "MAGS_LAYOUT_DURABILITY_CHILD";
const READY: &str = "crash-ready";
const PREFIX: &str = "mags-layout-durability-";
pub(in crate::app::editor::layout) const STAGES: [&str; 4] = ["written", "synced", "installed", "durable"];
const PRIMARY: &str = "layouts.json";
const BACKUP: &str = "layouts.json.bak";
const DAMAGED: &str = "layouts.json.damaged";

enum Fault {
    PauseForTermination,
    Replace(PathBuf, Vec<u8>),
}
thread_local! {
    static TEST: RefCell<Option<(String,String,Fault)>> = const {RefCell::new(None)};
}

fn arm(file: &str, stage: &str, fault: Fault) {
    TEST.with(|active| {
        assert!(active
            .replace(Some((file.to_owned(), stage.to_owned(), fault)))
            .is_none())
    });
}

pub(super) fn point(path: &Path, stage: &str) {
    TEST.with(|active| {
        let mut armed = active.borrow_mut();
        if !armed.as_ref().is_some_and(|(name, at, _)| {
            path.file_name().and_then(|s| s.to_str()) == Some(name.as_str()) && at == stage
        }) {
            return;
        }
        match armed.take().unwrap().2 {
            Fault::PauseForTermination => {
                let marker = path.parent().unwrap().parent().unwrap().join(READY);
                fs::write(marker, stage).unwrap();
                loop {
                    thread::park();
                }
            }
            Fault::Replace(target, bytes) => fs::write(target, bytes).unwrap(),
        }
    });
}

pub(in crate::app::editor::layout) fn groups(mode: Mode) -> tool_dock::Placement {
    let mut tool = tool_dock::Placement::default();
    tool.tabs.set(Tab::Materials, true);
    match mode {
        Mode::Studio => { tool.tabs.set(Tab::Lighting, true); }
        Mode::Playtest => { tool.context_tabs.set(Tab::Lighting, true); }
        Mode::Review => {
            tool.tabs.set(Tab::Lighting, true);
            tool.context_tabs.set(Tab::Vfx, true);
        }
    }
    let tab = if mode == Mode::Review { Tab::Vfx } else { Tab::Lighting };
    let edge = if mode == Mode::Playtest { tool_dock::splits::Edge::Below } else { tool_dock::splits::Edge::Left };
    let mut tool = tool.split_tab(tab, tool_dock::splits::Pane::Scene, edge, 0.3, false).unwrap();
    if mode != Mode::Studio {
        tool.floating_tools[0] = Some(serde_json::from_value(serde_json::json!([84, 60, 520, 390])).unwrap());
        assert!(tool.remember_floating_tab(tab));
    }
    tool
}

fn seed(path: &Path) -> Layouts {
    let mut value = Layouts::default();
    value.tools[0] = groups(Mode::Studio);
    value.write(path, false).unwrap();
    value.active = Mode::Playtest;
    value.tools[0] = groups(Mode::Playtest);
    value.write(path, false).unwrap();
    value
}

fn children(scenario: &str) -> [&'static str; 2] {
    match scenario {
        "first" => [PRIMARY, BACKUP],
        "update" => [BACKUP, PRIMARY],
        "repair" => [DAMAGED, PRIMARY],
        _ => panic!("Unknown publication"),
    }
}

pub(in crate::app::editor::layout) fn child_path(name: &str) -> PathBuf {
    let dir = env::current_dir().unwrap().canonicalize().unwrap();
    assert_eq!(
        dir.parent().unwrap(),
        env::temp_dir().canonicalize().unwrap()
    );
    assert!(dir
        .file_name()
        .unwrap()
        .to_str()
        .unwrap()
        .starts_with(PREFIX));
    assert_eq!(dir.read_dir().unwrap().count(), 0);
    let folder = dir.join("preferences");
    fs::create_dir(&folder).unwrap();
    folder.join(name)
}

pub(in crate::app::editor::layout) fn arm_termination(file: &str, stage: &str) {
    arm(file, stage, Fault::PauseForTermination);
}

fn stop_during(spec: &str) {
    let parts: Vec<_> = spec.split('/').collect();
    let [scenario, file, stage] = parts.as_slice() else {
        panic!("Missing phase")
    };
    assert!(children(scenario).contains(file) && STAGES.contains(stage));
    let path = child_path(PRIMARY);
    let mut value = if *scenario == "first" {
        Layouts::default()
    } else {
        seed(&path)
    };
    if *scenario == "repair" {
        fs::write(&path, b"{").unwrap();
        value = Layouts::load(&path);
        assert!(value.source.repairable());
    } else {
        value.active = Mode::Review;
        value.tools[0] = groups(Mode::Review);
    }
    arm_termination(file, stage);
    value.write(&path, *scenario == "repair").unwrap();
    panic!("Missed expected process exit")
}

pub(in crate::app::editor::layout) fn terminate_writer(
    test: &str, variable: &str, spec: &str, stage: &str,
) -> tempfile::TempDir {
    let dir = tempfile::Builder::new().prefix(PREFIX).tempdir().unwrap();
    let mut child = Command::new(env::current_exe().unwrap())
        .current_dir(dir.path())
        .args(["--exact", test, "--test-threads=1"])
        .env(variable, spec)
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let marker = dir.path().join(READY);
    let reached = loop {
        if fs::read_to_string(&marker).is_ok_and(|s| s == stage) {
            break true;
        }
        if child.try_wait().unwrap().is_some() || Instant::now() >= deadline {
            break false;
        }
        thread::sleep(Duration::from_millis(10));
    };
    let killed = child.kill();
    let status = child.wait().unwrap();
    assert!(reached && killed.is_ok() && !status.success(), "Did not terminate at {spec}");
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt;
        assert_eq!(status.signal(), Some(9), "{spec}");
    }
    dir
}

#[test]
fn layout_publication_process_exit_and_restart() {
    if let Ok(spec) = env::var(CHILD) {
        return stop_during(&spec);
    }
    let module = module_path!().split_once("::").unwrap().1;
    let test = format!("{module}::layout_publication_process_exit_and_restart");
    for scenario in ["first", "update", "repair"] {
        for file in children(scenario) {
            for stage in STAGES {
                let spec = format!("{scenario}/{file}/{stage}");
                let dir = terminate_writer(&test, CHILD, &spec, stage);
                let path = dir.path().join("preferences").join(PRIMARY);
                let installed = matches!(stage, "installed" | "durable");
                let mut value = Layouts::load(&path);
                let copy = backup::<Layouts>(&path).unwrap().map(|(v, _)| {
                    assert_eq!(v.tools[0], groups(v.active), "mixed backup tab groups at {spec}");
                    v.active
                });
                let primary = fs::read(&path).ok();
                let damage = fs::read(path.with_extension("json.damaged")).ok();
                match scenario {
                    "first" => {
                        let has_primary = file == BACKUP || installed;
                        assert_eq!(primary.is_some(), has_primary, "{spec}");
                        assert_eq!(
                            copy,
                            (file == BACKUP && installed).then_some(Mode::Review),
                            "{spec}"
                        );
                        assert_eq!(
                            value.active,
                            if has_primary {
                                Mode::Review
                            } else {
                                Mode::Studio
                            },
                            "{spec}"
                        );
                        assert_eq!(value.source == Source::New, !has_primary, "{spec}");
                    }
                    "update" => {
                        assert_eq!(
                            copy,
                            Some(if file == BACKUP && !installed {
                                Mode::Studio
                            } else {
                                Mode::Playtest
                            }),
                            "{spec}"
                        );
                        assert_eq!(
                            value.active,
                            if file == PRIMARY && installed {
                                Mode::Review
                            } else {
                                Mode::Playtest
                            },
                            "{spec}"
                        );
                    }
                    _ => {
                        assert_eq!(value.active, Mode::Studio, "{spec}");
                        assert_eq!(copy, Some(Mode::Studio), "{spec}");
                        assert_eq!(
                            damage,
                            (file == PRIMARY || installed).then(|| b"{".to_vec()),
                            "{spec}"
                        );
                        let needs_repair = file == DAMAGED || !installed;
                        assert_eq!(
                            primary.as_deref() == Some(b"{".as_slice()),
                            needs_repair,
                            "{spec}"
                        );
                        assert_eq!(value.source.repairable(), needs_repair, "{spec}");
                    }
                }
                let expected_groups = if value.source == Source::New {
                    tool_dock::Placement::default()
                } else {
                    groups(value.active)
                };
                assert_eq!(value.tools[0], expected_groups, "mixed primary tab groups at {spec}");
                // Restart is read-only. The fixture explicitly elects repair
                // or save only after independently checking both generations.
                if value.source.repairable() {
                    assert!(value.write(&path, false).is_err(), "{spec}");
                    assert_eq!(fs::read(&path).unwrap(), b"{");
                    value.write(&path, true).unwrap();
                } else {
                    value.write(&path, false).unwrap();
                    if let Some(old) = primary {
                        assert_eq!(fs::read(&path).unwrap(), old, "{spec}");
                    }
                }
                assert_eq!(Layouts::load(&path), value, "{spec}");
                assert!(backup::<Layouts>(&path).unwrap().is_some(), "{spec}");
                assert!(!value.source.repairable());
                assert_ne!(value.source, Source::Blocked);
            }
        }
    }
}

#[test]
fn stale_backup_is_refused_on_load_and_again_after_temp_sync() {
    for phase in ["before", BACKUP, PRIMARY] {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join(PRIMARY);
        let mut value = seed(&path);
        let old = fs::read(&path).unwrap();
        let backup = d.path().join(BACKUP);
        let replacement = [fs::read(&backup).unwrap(), vec![b'\n']].concat();
        if phase == "before" {
            fs::write(&backup, &replacement).unwrap();
        } else {
            arm(
                phase,
                "synced",
                Fault::Replace(backup.clone(), replacement.clone()),
            );
        }
        value.active = Mode::Review;
        assert!(value.write(&path, false).is_err(), "{phase}");
        assert_eq!(fs::read(&path).unwrap(), old);
        assert_eq!(fs::read(&backup).unwrap(), replacement);
        let mut current = Layouts::load(&path);
        assert_eq!(current.active, Mode::Playtest);
        current.active = Mode::Review;
        current.write(&path, false).unwrap();
        assert_eq!(Layouts::load(&path), current);
    }
}

#[test]
fn externally_changed_primary_during_staging_is_preserved_even_after_rotation() {
    for target in [PRIMARY, BACKUP] {
        let d = tempfile::tempdir().unwrap();
        let path = d.path().join(PRIMARY);
        let mut value = seed(&path);
        let replacement = [fs::read(&path).unwrap(), vec![b'\n']].concat();
        arm(
            target,
            "synced",
            Fault::Replace(path.clone(), replacement.clone()),
        );
        value.active = Mode::Review;
        assert!(value.write(&path, false).is_err());
        assert_eq!(fs::read(&path).unwrap(), replacement);
    }
}

#[test]
fn broken_backup_keeps_valid_primary_visible_and_requires_explicit_recovery() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join(PRIMARY);
    seed(&path);
    let existing = fs::read(&path).unwrap();
    fs::write(d.path().join(BACKUP), b"unknown").unwrap();
    let mut value = Layouts::load(&path);
    assert_eq!(value.active, Mode::Playtest);
    assert_eq!(value.source, Source::BackupBlocked);
    value.active = Mode::Review;
    assert!(value.write(&path, false).is_err());
    assert!(value.write(&path, true).is_err());
    assert_eq!(fs::read(&path).unwrap(), existing);
    assert_eq!(fs::read(d.path().join(BACKUP)).unwrap(), b"unknown");
}
