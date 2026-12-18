//! Supervise the first GUI launch from the previous executable. EOF on the
//! inherited pipe comes from the installer exiting, so PID reuse cannot start
//! another desktop early. An unverified but living GUI may already own work.
use std::{
    fs::{self, File, OpenOptions},
    io::{Read, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Stdio},
    thread,
    time::{Duration, Instant},
};

use anyhow::{ensure, Context, Result};
use serde::{Deserialize, Serialize};

use super::{Applied, InstallLayout, PendingStartup, UpdateState};

pub const COMMAND: &str = "--mags-update-watch";

pub fn state_lock(dir: &Path) -> Result<File> {
    fs::create_dir_all(dir)?;
    let handle = OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(dir.join("state.lock"))?;
    handle.lock()?;
    Ok(handle)
}

#[derive(Serialize, Deserialize)]
pub struct LaunchPlan {
    pub applied: Applied,
    pub layout: InstallLayout,
    pub startup: PendingStartup,
    pub original_sha256: String,
}

/// Start the previous binary before its on-disk path can be swapped.
pub fn start(incumbent: &Path, dir: &Path) -> Result<Child> {
    let log = OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join("recovery.log"))?;
    studio_proc::std_command(incumbent)
        .arg(COMMAND)
        .arg(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(log)
        .spawn()
        .context("Starting the desktop restart watchdog")
}

/// Keep the returned writer alive until the installing desktop exits.
pub fn arm(mut child: Child, plan: &LaunchPlan) -> Result<ChildStdin> {
    let mut writer = child
        .stdin
        .take()
        .context("Restart watchdog has no input pipe")?;
    let bytes = serde_json::to_vec(plan)?;
    ensure!(
        bytes.len() <= MAX_PLAN_BYTES,
        "Desktop restart plan is too large"
    );
    writer
        .write_all(&bytes)
        .context("Sending the restart plan to the watchdog")?;
    Ok(writer)
}

const MAX_PLAN_BYTES: usize = 1024 * 1024;

pub fn watch(dir: &Path, input: impl Read) -> Result<()> {
    let mut bytes = Vec::new();
    input
        .take(MAX_PLAN_BYTES as u64 + 1)
        .read_to_end(&mut bytes)?;
    // An install that never armed the watcher leaves no plan.
    if bytes.is_empty() {
        return Ok(());
    }
    ensure!(
        bytes.len() <= MAX_PLAN_BYTES,
        "Desktop restart plan is too large"
    );
    let plan: LaunchPlan = serde_json::from_slice(&bytes)?;
    ensure!(
        !plan.startup.generation.is_empty()
            && plan
                .startup
                .generation
                .bytes()
                .all(|byte| byte.is_ascii_digit()),
        "Invalid desktop restart generation"
    );
    let periods = u32::try_from(plan.startup.projects.len()).unwrap_or(u32::MAX);
    let timeout = Duration::from_secs(45) + Duration::from_secs(60) * periods;
    supervise(dir, &plan, timeout)
}

fn executable(plan: &LaunchPlan) -> PathBuf {
    match &plan.layout {
        InstallLayout::MacBundle(bundle) => bundle.join("Contents/MacOS/gamedev-studio"),
        InstallLayout::Dir(_) => plan.applied.relaunch.clone(),
    }
}

fn launch(path: &Path) -> std::io::Result<Child> {
    studio_proc::std_command(path)
        .current_dir(path.parent().unwrap_or(Path::new(".")))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
}

fn supervise(dir: &Path, plan: &LaunchPlan, timeout: Duration) -> Result<()> {
    let executable = executable(plan);
    let mut candidate = {
        let _lock = state_lock(dir)?;
        if UpdateState::load_checked(dir)?.pending_startup.as_ref() != Some(&plan.startup) {
            return Ok(());
        }
        ensure!(
            crate::sha256_file(&executable)? == plan.startup.executable_sha256,
            "Installed desktop changed before restart; preserved the previous version"
        );
        launch(&executable)
    };

    let started = Instant::now();
    let mut interval = Duration::from_millis(200);
    let reason = match &mut candidate {
        Err(_) => "The updated desktop could not launch.",
        Ok(child) => loop {
            if let Some(exit) = child.try_wait()? {
                eprintln!("Update startup process exited: {exit}");
                break "The updated desktop exited before confirming startup.";
            }
            if UpdateState::load_checked(dir)?.pending_startup.as_ref() != Some(&plan.startup) {
                return Ok(());
            }
            if interval < Duration::from_secs(2) && started.elapsed() >= timeout {
                eprintln!("Updated desktop is still running without confirmation; previous version retained.");
                interval = Duration::from_secs(2);
            }
            thread::sleep(interval);
        },
    };

    let lock = state_lock(dir)?;
    let mut state = UpdateState::load_checked(dir)?;
    if state.pending_startup.as_ref() != Some(&plan.startup) {
        return Ok(());
    }
    let original = super::aside_path(&plan.applied.relaunch, &plan.startup.generation);
    let backup = match &plan.layout {
        InstallLayout::MacBundle(_) => original.join("Contents/MacOS/gamedev-studio"),
        InstallLayout::Dir(_) => original,
    };
    ensure!(
        crate::sha256_file(&executable)? == plan.startup.executable_sha256
            && crate::sha256_file(&backup)? == plan.original_sha256,
        "Desktop or its backup changed before recovery; preserved both versions"
    );
    super::restore_update(&plan.applied, &plan.layout, &plan.startup.generation)?;
    state.pending_startup = None;
    state
        .pending_cleanup
        .retain(|path| !plan.applied.moved_aside.contains(path));
    state.last_recovery = Some(format!("{reason} The previous version was restored."));
    state.save(dir)?;
    // The recovered application can read the completed transaction immediately.
    drop(lock);
    launch(&executable).context("Previous desktop was restored but could not reopen")?;
    eprintln!("{reason} The previous desktop was restored and relaunched.");
    Ok(())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::update::{apply_update, UpdateTarget};
    use std::net::Shutdown;
    use std::os::unix::{fs::PermissionsExt, net::UnixStream};

    fn scenario(candidate: &str) -> (tempfile::TempDir, LaunchPlan) {
        let fixture = tempfile::tempdir().unwrap();
        let payload = fixture.path().join("payload");
        let install = fixture.path().join("install");
        let original = install.join("gamedev-studio");
        for (dir, script) in [
            (&install, "printf previous > recovered"),
            (&payload, candidate),
        ] {
            fs::create_dir(dir).unwrap();
            let executable = dir.join("gamedev-studio");
            fs::write(&executable, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(executable, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let original_sha256 = crate::sha256_file(&original).unwrap();
        let layout = InstallLayout::Dir(install);
        let applied = apply_update(&payload, &layout, UpdateTarget::LinuxX64, "1").unwrap();
        let startup = PendingStartup {
            generation: "1".into(),
            executable_sha256: crate::sha256_file(&original).unwrap(),
            projects: Default::default(),
        };
        UpdateState {
            pending_startup: Some(startup.clone()),
            pending_cleanup: applied.moved_aside.clone(),
            ..Default::default()
        }
        .save(fixture.path())
        .unwrap();
        (
            fixture,
            LaunchPlan {
                applied,
                layout,
                startup,
                original_sha256,
            },
        )
    }

    fn wait_for_file(path: &Path) {
        let until = Instant::now() + Duration::from_secs(6);
        while !path.exists() {
            assert!(
                Instant::now() < until,
                "Timed out waiting for {}",
                path.display()
            );
            thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn restart_waits_for_pipe_eof_and_recovers_from_real_early_exit() {
        let (fixture, plan) = scenario("printf started > launched; exit 17");
        let (mut writer, reader) = UnixStream::pair().unwrap();
        let dir = fixture.path().to_owned();
        let watcher = thread::spawn(move || watch(&dir, reader).unwrap());
        serde_json::to_writer(&mut writer, &plan).unwrap();
        let live_dir = fixture.path().join("install");
        thread::sleep(Duration::from_millis(250));
        assert!(!live_dir.join("launched").exists());
        writer.shutdown(Shutdown::Write).unwrap();
        watcher.join().unwrap();
        wait_for_file(&live_dir.join("recovered"));
        assert!(live_dir.join("launched").exists());
        assert_eq!(
            crate::sha256_file(&plan.applied.relaunch).unwrap(),
            plan.original_sha256
        );
        assert!(live_dir.join("gamedev-studio.old-rejected-1").is_file());
        let state = UpdateState::load_checked(fixture.path()).unwrap();
        assert!(state.pending_startup.is_none() && state.pending_cleanup.is_empty());
        assert!(state
            .last_recovery
            .unwrap()
            .contains("exited before confirming startup"));
    }

    #[test]
    fn slow_live_candidate_keeps_backup_until_acknowledged_and_is_not_terminated() {
        let (fixture, plan) = scenario(
            "printf started > launched; i=0; while [ ! -e continue ] && [ \"$i\" -lt 80 ]; do /bin/sleep .05; i=$((i+1)); done; printf alive > finished");
        let live_dir = fixture.path().join("install");
        thread::scope(|scope| {
            let watcher = scope.spawn(|| supervise(fixture.path(), &plan, Duration::ZERO).unwrap());
            wait_for_file(&live_dir.join("launched"));
            assert!(plan.applied.moved_aside[0].is_file());
            assert!(!live_dir.join("recovered").exists());
            {
                let _lock = state_lock(fixture.path()).unwrap();
                let mut state = UpdateState::load_checked(fixture.path()).unwrap();
                assert!(state.acknowledge_startup(&plan.startup));
                state.save(fixture.path()).unwrap();
            }
            fs::write(live_dir.join("continue"), b"").unwrap();
            wait_for_file(&live_dir.join("finished"));
            watcher.join().unwrap();
        });
        assert!(!live_dir.join("recovered").exists());
        assert_eq!(
            crate::sha256_file(&plan.applied.relaunch).unwrap(),
            plan.startup.executable_sha256
        );
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn watchdog_restores_bundle_at_the_registered_mac_path() {
        use crate::update::MAC_APP_NAME;

        let fixture = tempfile::tempdir().unwrap();
        let app = fixture.path().join(MAC_APP_NAME);
        let payload = fixture.path().join("payload");
        let entry = Path::new("Contents/MacOS/gamedev-studio");
        let staged = payload.join(MAC_APP_NAME);
        for (bundle, script) in [(&app, "printf previous > reopened"), (&staged, "exit 17")] {
            let binary = bundle.join(entry);
            fs::create_dir_all(binary.parent().unwrap()).unwrap();
            fs::write(&binary, format!("#!/bin/sh\n{script}\n")).unwrap();
            fs::set_permissions(binary, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let original_sha256 = crate::sha256_file(&app.join(entry)).unwrap();
        let layout = InstallLayout::MacBundle(app.clone());
        let applied = apply_update(&payload, &layout, UpdateTarget::MacosArm64, "1").unwrap();
        let startup = PendingStartup {
            generation: "1".into(),
            executable_sha256: crate::sha256_file(&app.join(entry)).unwrap(),
            projects: Default::default(),
        };
        UpdateState {
            pending_startup: Some(startup.clone()),
            pending_cleanup: applied.moved_aside.clone(),
            ..Default::default()
        }
        .save(fixture.path())
        .unwrap();
        supervise(
            fixture.path(),
            &LaunchPlan {
                applied,
                layout,
                startup,
                original_sha256: original_sha256.clone(),
            },
            Duration::from_secs(5),
        )
        .unwrap();
        wait_for_file(&app.join("Contents/MacOS/reopened"));
        assert_eq!(
            crate::sha256_file(&app.join(entry)).unwrap(),
            original_sha256
        );
        assert!(fixture
            .path()
            .join("MAGS.app.old-rejected-1")
            .join(entry)
            .is_file());
    }

    #[test]
    fn old_watchdog_leaves_newer_startup_record_and_files_untouched() {
        let (fixture, plan) = scenario("printf started > launched; exit 17");
        let mut state = UpdateState::load_checked(fixture.path()).unwrap();
        state.pending_startup.as_mut().unwrap().generation = "2".into();
        state.save(fixture.path()).unwrap();
        let mut data = Vec::new();
        serde_json::to_writer(&mut data, &plan).unwrap();
        watch(fixture.path(), data.as_slice()).unwrap();
        assert_eq!(UpdateState::load_checked(fixture.path()).unwrap(), state);
        assert!(!fixture.path().join("install/launched").exists());
        assert!(plan.applied.moved_aside[0].is_file());
    }
}
