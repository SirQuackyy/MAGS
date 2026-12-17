//! Settings → Updates: the (at most daily) startup check, "Check now", and "Install update"
//! (download + `SHA256SUMS` verification + rename-aside swap, then a detached step relaunches
//! the new build once this process has exited). See `toolchain_manager::update`.
//!
//! State lives in a process-wide static so the UI can render it without new `Backend` fields;
//! every change also emits a log event, which re-renders the window.

use super::Backend;
use anyhow::{bail, Context, Result};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use studio_core::events::Level;
use toolchain_manager::update::{self as up, AvailableUpdate, CheckOutcome, UpdateState, UpdateTarget, Version};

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

    /// Startup: delete what the previous update moved aside, then check if enabled and due.
    pub fn updates_on_startup(self: &Arc<Self>) {
        let this = self.clone();
        self.rt.spawn(async move {
            // let the previous (just exiting) process release its files first
            tokio::time::sleep(Duration::from_secs(10)).await;
            let state = tokio::task::spawn_blocking(|| -> Result<UpdateState> {
                let dir = updates_dir()?;
                let mut st = UpdateState::load(&dir);
                if !st.pending_cleanup.is_empty() {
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
            let cfg = this.config().updates;
            if cfg.check_on_startup && st.check_due(up::now_ms()) {
                this.check_updates(cfg.repo);
            }
        });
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
                let mut st = UpdateState::load(&dir);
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
        let mut roots:std::collections::BTreeSet<_>=self.engines.loaded().into_iter().map(|(r,_,_,_)|r).collect();
        for project in self.config().projects {
            if crate::worker::pulse(&project.path).is_some() || crate::worker::background_enabled(&project.path) {
                roots.insert(studio_core::config::ProjectPaths::new(&project.path).root);
            }
        }
        for root in roots{
            let result=tokio::time::timeout(Duration::from_secs(60),studio_proc::tokio_command(&candidate)
              .arg("--mags-preflight").arg(&root).kill_on_drop(true).output()).await??;
            let require_adapter=adapter_installed && crate::app::SessionHost::bound(&root);
            if !result.status.success() || !crate::worker::accepts_probe(&result.stdout,&root,require_adapter) {
                bail!("Updated desktop failed its project, credential, or Companion checks. Current sessions are unchanged.")
            }
        }
        let _=force;
        ui().installing=Some("Waiting for workers, planning and validation to checkpoint…".into());
        let drain=crate::worker::Drain::wait(self).await?;
        ui().installing = Some(format!("Installing {}…", update.version));
        let version = update.version.clone();
        tokio::task::spawn_blocking(move || -> Result<()> {
            let dir = updates_dir()?;
            let stamp = up::now_ms().to_string();
            let applied = up::apply_update(&payload, &layout, t, &stamp)?;
            let restart=(|| -> Result<()> {
                let mut st=UpdateState::load(&dir);
                st.pending_cleanup.extend(applied.moved_aside.iter().cloned());
                st.save(&dir)?;
                up::relaunch(&applied)
            })();
            if let Err(error)=restart {
                up::restore_update(&applied,&layout,&stamp)?;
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
