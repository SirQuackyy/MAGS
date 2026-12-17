//! Per-installation control files, never part of a project checkout. A heartbeat
//! is a display hint. Only ProjectLease may grant execution rights.
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File, OpenOptions, TryLockError},
    io::{Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};
use uuid::Uuid;

fn read_small(path: &Path) -> Result<Vec<u8>> {
    let meta = path.symlink_metadata()?;
    ensure!(meta.is_file() && meta.len() <= 2048, "Invalid host record");
    let mut bytes = Vec::new();
    File::open(path)?.take(2049).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= 2048, "Oversized host record");
    Ok(bytes)
}

pub(super) fn replace(path: &Path, data: &[u8]) -> Result<()> {
    let staging = path.with_extension(Uuid::new_v4().to_string());
    let mut opts = OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts.open(&staging)?;
    let commit = (|| -> std::io::Result<()> {
        file.write_all(data)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&staging, path)?;
        #[cfg(unix)]
        if let Some(parent) = path.parent() {
            let parent=if parent.as_os_str().is_empty(){Path::new(".")}else{parent};
            File::open(parent)?.sync_all()?;
        }
        Ok(())
    })();
    if commit.is_err() {
        let _ = fs::remove_file(&staging);
    }
    Ok(commit?)
}

pub(super) fn exclusive(path: &Path) -> Result<Option<File>> {
    match path.symlink_metadata() {
        Ok(meta) => ensure!(meta.is_file(), "Invalid runner lock"),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(path)?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(TryLockError::WouldBlock) => Ok(None),
        Err(TryLockError::Error(e)) => Err(e.into()),
    }
}

#[derive(Serialize, Deserialize)]
struct Preference {
    schema: u8,
    binding: String,
    enabled: bool,
}

pub(super) fn set_policy(path: &Path, binding: String, enabled: bool) -> Result<()> {
    replace(
        &path.with_extension("background"),
        &serde_json::to_vec(&Preference {
            schema: 1,
            binding,
            enabled,
        })?,
    )
}

pub(super) fn allowed(path: &Path, binding: &str, inherited: bool) -> bool {
    let pref = path.with_extension("background");
    if pref
        .symlink_metadata()
        .is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
    {
        return inherited;
    }
    read_small(&pref)
        .ok()
        .and_then(|bytes| serde_json::from_slice::<Preference>(&bytes).ok())
        .is_some_and(|v| v.schema == 1 && v.enabled && v.binding == binding)
}

#[derive(Deserialize, Serialize, Debug, Clone, PartialEq)]
pub struct Pulse {
    schema: u8,
    token: String,
    binding: String,
    at: u64,
    pub active: usize,
    pub connected: bool,
    pub draining: bool,
}

fn seconds(clock: SystemTime) -> Option<u64> {
    clock
        .duration_since(SystemTime::UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

pub(super) fn write_pulse(
    path: &Path,
    token: &str,
    binding: &str,
    active: usize,
    connected: bool,
    draining: bool,
    clock: SystemTime,
) -> Result<()> {
    let pulse = Pulse {
        schema: 1,
        token: token.into(),
        binding: binding.into(),
        at: seconds(clock).context("Clock unavailable")?,
        active,
        connected,
        draining,
    };
    replace(&path.with_extension("pulse"), &serde_json::to_vec(&pulse)?)
}

pub(super) fn current(path: &Path, binding: &str, clock: SystemTime) -> Option<Pulse> {
    let record: Pulse =
        serde_json::from_slice(&read_small(&path.with_extension("pulse")).ok()?).ok()?;
    (record.schema == 1
        && record.binding == binding
        && record.token.as_bytes() == read_small(path).ok()?
        && seconds(clock)?.checked_sub(record.at)? <= 20)
        .then_some(record)
}

// This lock belongs exclusively to a verified UI. A cancelled or killed process
// cannot leave a valid transfer request, even if its files survive.
pub(crate) struct Takeover {
    _guard: File,
    request: PathBuf,
}
impl Takeover {
    pub(super) fn acquire(path: &Path) -> Result<Self> {
        let guard = exclusive(&path.with_extension("switch"))?
            .context("Another window is taking control")?;
        let token = read_small(path)?;
        ensure!(
            token.len() == 64 && token.iter().all(|b| b.is_ascii_hexdigit()),
            "Invalid host identity"
        );
        let request = path.with_extension("transfer");
        replace(&request, &token)?;
        Ok(Self {
            _guard: guard,
            request,
        })
    }
}
impl Drop for Takeover {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.request);
    }
}

pub(super) fn takeover_pending(path: &Path, token: &str) -> bool {
    if read_small(&path.with_extension("transfer")).ok().as_deref() != Some(token.as_bytes()) {
        return false;
    }
    matches!(exclusive(&path.with_extension("switch")), Ok(None))
}

pub(super) fn reopening(path: &Path) -> bool {
    let lock = path.with_extension("switch");
    lock.exists() && !matches!(exclusive(&lock), Ok(Some(_)))
}

pub(crate) fn needs_recheck(last: SystemTime, now: SystemTime) -> bool {
    !now.duration_since(last)
        .is_ok_and(|d| d <= Duration::from_secs(20))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn host() -> (tempfile::TempDir, PathBuf, String) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("project");
        let token = "a".repeat(64);
        replace(&path, token.as_bytes()).unwrap();
        (dir, path, token)
    }
    #[test]
    fn stale_caller_cannot_revoke_a_successor_or_leave_a_deadlock() {
        let (_dir, path, token) = host();
        let first = Takeover::acquire(&path).unwrap();
        assert!(reopening(&path));
        assert!(takeover_pending(&path, &token));
        assert!(!takeover_pending(&path, &"b".repeat(64)));
        assert!(Takeover::acquire(&path).is_err());
        drop(first);
        replace(&path.with_extension("transfer"), token.as_bytes()).unwrap();
        assert!(!takeover_pending(&path, &token));
        assert!(!reopening(&path));
    }
    #[test]
    fn preferences_cannot_cross_accounts_or_reenable_corrupt_state() {
        let (_dir, path, _) = host();
        assert!(!allowed(&path, "user1", false));
        assert!(allowed(&path, "user1", true));
        set_policy(&path, "user1".into(), true).unwrap();
        assert!(allowed(&path, "user1", false));
        assert!(!allowed(&path, "user2", true));
        set_policy(&path, "user1".into(), false).unwrap();
        assert!(!allowed(&path, "user1", true));
        replace(&path.with_extension("background"), b"{bad").unwrap();
        assert!(!allowed(&path, "user1", true));
    }
    #[test]
    fn stale_clock_wrong_account_and_worker_restart_hide_old_pulse() {
        let (_dir, path, token) = host();
        let now = SystemTime::now();
        write_pulse(&path, &token, "user", 7, true, false, now).unwrap();
        assert_eq!(current(&path, "user", now).unwrap().active, 7);
        assert!(current(&path, "another", now).is_none());
        assert!(current(&path, "user", now + Duration::from_secs(24)).is_none());
        assert!(current(&path, "user", now - Duration::from_secs(24)).is_none());
        replace(&path, "b".repeat(64).as_bytes()).unwrap();
        assert!(current(&path, "user", now).is_none());
        assert!(needs_recheck(now, now + Duration::from_secs(21)));
        assert!(needs_recheck(now, now - Duration::from_secs(1)));
        assert!(!needs_recheck(now, now + Duration::from_secs(1)));
    }
}

#[cfg(test)]
mod crash_tests {
    use super::*;
    // Spawn only this test in a disposable fixture directory. Exiting without
    // destructors exercises kernel lock release and surviving transfer files.
    #[test]
    fn takeover_child() {
        if std::env::var_os("MAGS_TEST_TAKEOVER_CHILD").is_none() {
            return;
        }
        let path = Path::new("owner-fixture");
        let _guard = Takeover::acquire(path).unwrap();
        std::fs::write("fixture-ready", "ok").unwrap();
        let mut line = String::new();
        std::io::stdin().read_line(&mut line).unwrap();
        std::process::exit(0);
    }

    #[test]
    fn lost_ui_process_releases_authority_with_pending_transfer_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("owner-fixture");
        let token = "e".repeat(64);
        replace(&path, token.as_bytes()).unwrap();
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["crash_tests::takeover_child", "--test-threads=1"])
            .env("MAGS_TEST_TAKEOVER_CHILD", "1")
            .current_dir(dir.path())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::inherit())
            .spawn()
            .unwrap();
        let started = std::time::Instant::now();
        while !dir.path().join("fixture-ready").is_file() {
            assert!(
                child.try_wait().unwrap().is_none() && started.elapsed() < Duration::from_secs(15)
            );
            std::thread::sleep(Duration::from_millis(20));
        }
        assert!(takeover_pending(&path, &token));
        assert!(Takeover::acquire(&path).is_err());
        drop(child.stdin.take());
        assert!(child.wait().unwrap().success());
        assert!(path.with_extension("transfer").is_file());
        assert!(!takeover_pending(&path, &token));
        assert!(Takeover::acquire(&path).is_ok());
    }
}
