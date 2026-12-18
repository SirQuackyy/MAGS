//! Settings → Updates: the (at most daily) startup check, "Check now", and "Install update"
//! (download, verify and install, then hand off to the restart watchdog).
//! See `toolchain_manager::update`.
//!
//! State lives in a process-wide static so the UI can render it without new `Backend` fields;
//! every change also emits a log event, which re-renders the window.

use super::Backend;
use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use studio_core::events::Level;
use toolchain_manager::update::{self as up, AvailableUpdate, CheckOutcome, PendingStartup, UpdateState, UpdateTarget, Version};

#[derive(Clone, Default)]
pub struct UpdateUi {
    pub checking: bool,
    /// Download / install in progress (label shown in Settings).
    pub installing: Option<String>,
    pub outcome: Option<CheckOutcome>,
    /// Repository the last check used (installs come from the same one).
    pub checked_repo: String,
    pub error: Option<String>,
    pub last_check_ms: u64,
    /// "Install update" was clicked while agents run: waiting for "Install anyway" / "Cancel".
    pub confirm_running: Option<usize>,
}

static UI: OnceLock<Mutex<UpdateUi>> = OnceLock::new();
// The watchdog waits for this writer to close on process exit.
static RESTART_HANDOFF: OnceLock<std::process::ChildStdin> = OnceLock::new();

pub fn startup_plan() -> Option<PendingStartup> {
    UpdateState::load(&updates_dir().ok()?).pending_startup
}

fn ui() -> std::sync::MutexGuard<'static, UpdateUi> {
    UI.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

pub fn state() -> UpdateUi {
    ui().clone()
}

pub fn set_confirm(running: Option<usize>) {
    ui().confirm_running = running;
}

/// This build's version (the workspace version every crate shares).
pub fn current_version() -> Version {
    Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Version { major: 0, minor: 0, patch: 0, pre: vec![] })
}

fn updates_dir() -> Result<PathBuf> {
    studio_core::config::studio_data_dir().map(|d| d.join("updates")).context("the studio data folder is unknown")
}

fn target() -> Result<UpdateTarget> {
    UpdateTarget::current().context("no published build for this platform; build from source instead")
}

async fn verify_update_projects(executable: &Path, projects: &BTreeMap<PathBuf, bool>) -> Result<()> {
    for (root, require_adapter) in projects {
        let result = tokio::time::timeout(
            Duration::from_secs(60),
            studio_proc::tokio_command(executable).arg("--mags-preflight").arg(root)
                .kill_on_drop(true).output(),
        ).await??;
        if !result.status.success() || !crate::worker::accepts_probe(&result.stdout, root, *require_adapter) {
            bail!("Updated desktop could not verify the local project and Companion connection.")
        }
    }
    Ok(())
}

async fn pending_executable(pending: &PendingStartup) -> Result<PathBuf> {
    let executable = std::env::current_exe().context("locating the running executable")?;
    let verify_path = executable.clone();
    let hash = tokio::task::spawn_blocking(move || toolchain_manager::sha256_file(&verify_path)).await??;
    anyhow::ensure!(hash == pending.executable_sha256, "a different desktop executable opened");
    Ok(executable)
}

async fn verify_started_update(backend: &Backend, dir: &Path, pending: PendingStartup) -> Result<Option<PendingStartup>> {
    let executable = pending_executable(&pending).await?;
    let mut retry = Duration::from_secs(15);
    loop {
        if UpdateState::load_checked(dir)?.pending_startup.as_ref() != Some(&pending) {
            return Ok(None);
        }
        match verify_update_projects(&executable, &pending.projects).await {
            Ok(()) => return Ok(Some(pending)),
            Err(error) => {
                backend.log(Level::Warn, "updates", format!(
                    "The desktop opened. Previous version retained while Companion verification retries: {error:#}"
                ));
                tokio::time::sleep(retry).await;
                retry = (retry * 2).min(Duration::from_secs(120));
            }
        }
    }
}

fn describe(o: &CheckOutcome) -> (Level, String) {
    match o {
        CheckOutcome::UpToDate { latest } => (Level::Info, format!("up to date (latest release {latest})")),
        CheckOutcome::Available(u) => (Level::Info, format!("version {} is available — Settings → Updates → Install update", u.version)),
        CheckOutcome::NotInstallable { version, reason, .. } => (Level::Warn, format!("release {version} can't be installed automatically: {reason}")),
        CheckOutcome::NoRelease => (Level::Info, "no published release yet".into()),
        CheckOutcome::RateLimited { .. } => (Level::Warn, "GitHub's anonymous API limit is used up on this network; try again later".into()),
    }
}

impl Backend {
    /// Agent turns running right now in the open project.
    pub fn agents_running(&self) -> usize {
        self.studio().map(|s| s.running_count()).unwrap_or(0)
    }

    /// Called after the main window opens. Keep rollback files until startup checks pass.
    pub fn updates_on_startup(self: &Arc<Self>, pending: Option<PendingStartup>) {
        let this = self.clone();
        self.rt.spawn(async move {
            // let the previous (just exiting) process release its files first
            tokio::time::sleep(Duration::from_secs(10)).await;
            let Ok(dir) = updates_dir() else { return };
            let verified = if let Some(pending) = pending {
                match verify_started_update(&this, &dir, pending).await {
                    Ok(verified) => verified,
                    Err(error) => {
                        this.log(Level::Warn, "updates",
                            format!("Previous desktop kept for recovery. Startup verification could not complete: {error:#}"));
                        None
                    }
                }
            } else {
                None
            };
            let state = tokio::task::spawn_blocking(move || -> Result<UpdateState> {
                let _guard = up::recovery::state_lock(&dir)?;
                let mut st = UpdateState::load_checked(&dir)?;
                let confirmed = verified.as_ref().is_some_and(|pending| st.acknowledge_startup(pending));
                if confirmed {
                    // Make the acknowledgement durable before destroying its rollback files.
                    st.save(&dir)?;
                }
                if st.pending_startup.is_none() && !st.pending_cleanup.is_empty() {
                    let n = up::cleanup_previous(&mut st);
                    up::prune_downloads(&dir, None);
                    st.save(&dir)?;
                    tracing::info!("update cleanup: removed {n} previous file(s)");
                }
                Ok(st)
            })
            .await;
            let Ok(Ok(st)) = state else { return };
            ui().last_check_ms = st.last_check_ms;
            if let Some(message) = &st.last_recovery {
                ui().error = Some(message.clone());
                this.log(Level::Warn, "updates", message.clone());
            }
            let cfg = this.config().updates;
            if cfg.check_on_startup && st.check_due(up::now_ms()) {
                this.check_updates(cfg.repo);
            }
        });
    }

    fn update_projects(&self, require_companion: bool) -> BTreeMap<PathBuf, bool> {
        let mut projects = BTreeMap::new();
        let mut include = |root: PathBuf| {
            let bound = require_companion && crate::app::SessionHost::bound(&root);
            projects.insert(root, bound);
        };
        for (root, _, _, _) in self.engines.loaded() {
            include(root);
        }
        for project in self.config().projects {
            if crate::worker::pulse(&project.path).is_some() || crate::worker::background_enabled(&project.path) {
                include(studio_core::config::ProjectPaths::new(&project.path).root);
            }
        }
        projects
    }

    /// Ask GitHub for the latest stable release of `repo` (no-op while a check/install runs).
    pub fn check_updates(self: &Arc<Self>, repo: String) {
        {
            let mut u = ui();
            if u.checking || u.installing.is_some() {
                return;
            }
            u.checking = true;
            u.error = None;
        }
        let this = self.clone();
        self.rt.spawn(async move {
            let r = repo.clone();
            let res = tokio::task::spawn_blocking(move || -> Result<CheckOutcome> {
                up::validate_repo(&r)?;
                let dir = updates_dir()?;
                let out = up::fetch_latest(&r, &current_version(), target()?, &dir)?;
                let _guard = up::recovery::state_lock(&dir)?;
                let mut st = UpdateState::load_checked(&dir)?;
                st.last_check_ms = up::now_ms();
                st.latest_seen = match &out {
                    CheckOutcome::Available(a) => Some(a.version.clone()),
                    CheckOutcome::UpToDate { latest } => Some(latest.clone()),
                    _ => st.latest_seen,
                };
                st.save(&dir)?;
                Ok(out)
            })
            .await
            .map_err(anyhow::Error::from)
            .and_then(|r| r);
            let msg = {
                let mut u = ui();
                u.checking = false;
                u.checked_repo = repo;
                u.last_check_ms = up::now_ms();
                match res {
                    Ok(o) => {
                        let m = describe(&o);
                        u.outcome = Some(o);
                        m
                    }
                    Err(e) => {
                        u.error = Some(format!("{e:#}"));
                        (Level::Warn, format!("update check failed: {e:#}"))
                    }
                }
            };
            this.log(msg.0, "updates", msg.1);
        });
    }

    /// Download + verify + stage `update`, swap it in and start the relaunch step. The returned
    /// A verified candidate may take over only at a drained checkpoint.

    pub fn install_update(self: &Arc<Self>, update: AvailableUpdate, force: bool) -> tokio::sync::oneshot::Receiver<bool> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        {
            let mut u = ui();
            if u.installing.is_some() || u.checking {
                let _ = tx.send(false);
                return rx;
            }
            u.installing = Some(format!("Downloading {}…", update.version));
            u.error = None;
            u.confirm_running = None;
        }
        let repo = { ui().checked_repo.clone() };
        let this = self.clone();
        self.rt.spawn(async move {
            let res = this.install_inner(repo, update, force).await;
            let ok = res.is_ok();
            {
                let mut u = ui();
                u.installing = None;
                if let Err(e) = &res {
                    u.error = Some(format!("{e:#}"));
                }
            }
            match res {
                Ok(v) => this.log(Level::Info, "updates", format!("installed {v}; restarting")),
                Err(e) => this.log(Level::Error, "updates", format!("update failed: {e:#}")),
            }
            let _ = tx.send(ok);
        });
        rx
    }

    async fn install_inner(self: &Arc<Self>, repo: String, update: AvailableUpdate, force: bool) -> Result<String> {
        let t = target()?;
        let exe = std::env::current_exe().context("locating the running executable")?;
        let layout = up::install_layout(&exe, t)?;
        let u2 = update.clone();
        let payload = tokio::task::spawn_blocking(move || -> Result<PathBuf> {
            let dir = updates_dir()?;
            let archive = up::download_update(&repo, &u2, &dir)?;
            ui().installing = Some(format!("Verified {} — unpacking…", u2.asset.name));
            up::stage_update(&archive, t, &up::staging_dir(&dir, &u2.tag))
        })
        .await??;
        // The candidate performs a read-only service handshake. A failed or
        // incompatible candidate must never displace the existing owner.
        let mut candidate=payload.join(t.main_entry());
        #[cfg(target_os="macos")]
        if let up::InstallLayout::MacBundle(installed) = &layout {
            check_update_identity(installed, &candidate)?;
        }
        if candidate.is_dir(){candidate=candidate.join("Contents/MacOS/gamedev-studio")}
        let adapter_installed=crate::worker::companion_paths(&exe).is_ok();
        let projects = self.update_projects(adapter_installed);
        verify_update_projects(&candidate, &projects).await?;
        ui().installing = Some("Checking the updated desktop window…".into());
        up::probe_update_window(&candidate).await?;
        let hash_path = candidate.clone();
        let executable_sha256 = tokio::task::spawn_blocking(move || toolchain_manager::sha256_file(&hash_path)).await??;
        let _=force;
        ui().installing=Some("Waiting for workers, planning and validation to checkpoint…".into());
        let drain=crate::worker::Drain::wait(self).await?;
        ui().installing = Some("Rechecking the updated desktop before handing over…".into());
        verify_update_projects(&candidate, &projects).await?;
        anyhow::ensure!(drain.still_drained(self) && self.update_projects(adapter_installed) == projects,
            "Open projects or Companion connections changed during update. The desktop is resuming.");
        ui().installing = Some(format!("Installing {}…", update.version));
        let version = update.version.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let dir = updates_dir()?;
            let _guard = up::recovery::state_lock(&dir)?;
            anyhow::ensure!(toolchain_manager::sha256_file(&candidate)? == executable_sha256,
                "The staged executable changed after verification. The desktop is resuming.");
            let stamp = up::now_ms().to_string();
            let startup = PendingStartup { generation: stamp.clone(), executable_sha256, projects };
            let previous = UpdateState::load_checked(&dir)?;
            anyhow::ensure!(previous.pending_startup.is_none() && RESTART_HANDOFF.get().is_none(),
                "A desktop update is already awaiting startup confirmation");
            let original_sha256 = toolchain_manager::sha256_file(&exe)?;
            let watchdog = up::recovery::start(&exe, &dir)?;
            let applied = up::apply_update(&payload, &layout, t, &stamp)?;
            let restart = (|| -> Result<()> {
                let mut st = previous.clone();
                st.pending_cleanup.extend(applied.moved_aside.iter().cloned());
                st.pending_startup = Some(startup.clone());
                st.last_recovery = None;
                st.save(&dir)?;
                let plan = up::recovery::LaunchPlan {
                    applied: applied.clone(), layout: layout.clone(), startup, original_sha256,
                };
                let handoff = up::recovery::arm(watchdog, &plan)?;
                RESTART_HANDOFF.set(handoff)
                    .map_err(|_| anyhow::anyhow!("A desktop restart is already pending"))?;
                Ok(())
            })();
            if let Err(error)=restart {
                up::restore_update(&applied,&layout,&stamp)?;
                previous.save(&dir).context("Original app restored. Could not reset the update record")?;
                return Err(error.context("Could not launch update. Original installation restored."))
            }
            Ok(())
        })
        .await??;
        drain.commit();
        Ok(version)
    }
}

/// Match the current application's Keychain identity before executing the
/// staged program or asking any live workflow to drain.
#[cfg(target_os="macos")]
fn check_update_identity(installed: &std::path::Path, candidate: &std::path::Path) -> Result<()> {
    let shown = std::process::Command::new("/usr/bin/codesign")
        .args(["--display", "-r-"]).arg(installed).output()?;
    anyhow::ensure!(shown.status.success(), "Cannot identify the installed Mac signature");
    let details = String::from_utf8(shown.stdout)?;
    let errors = String::from_utf8(shown.stderr)?;
    let requirement = details.lines().chain(errors.lines())
        .find_map(|line| line.strip_prefix("designated => "))
        .filter(|r| !r.is_empty())
        .context("No Mac signing requirement found")?;
    let result = std::process::Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict", "--deep", "-R", &format!("={requirement}")])
        .arg(candidate).output()?;
    anyhow::ensure!(result.status.success(),
        "The update does not match this Mac's signing identity. The current app and session were kept.");
    Ok(())
}
