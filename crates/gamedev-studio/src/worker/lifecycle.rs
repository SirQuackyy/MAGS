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

/// A second desktop window can hold the project lease without running a
/// headless host. Only acknowledgement of *our* drain extends the wait.
/// Healthy Unity work may take hours. A silent owner never grants authority.
#[derive(Default)]
pub(crate) struct OwnerWait(Option<SystemTime>);

impl OwnerWait {
    pub(crate) fn observe(&mut self, acknowledged: bool, now: SystemTime) -> bool {
        if acknowledged {
            self.0 = None;
            return true;
        }
        let first = *self.0.get_or_insert(now);
        now.duration_since(first)
            .is_ok_and(|age| age < Duration::from_secs(60))
    }
}

// A manual transfer starts before the child runs its preflight. If the UI
// exits in that interval, keep the runtime (and project lease) alive until
// the transfer either commits or rolls back. A one-shot transfer never
// implies consent to enable persistent background execution.
pub(super) struct Foreground(std::sync::Mutex<Window>);
struct Window {
    exiting: bool,
    transfer: Option<PathBuf>,
}
pub(super) struct Reservation<'a>(&'a Foreground);

impl Foreground {
    pub(super) const fn new() -> Self {
        Self(std::sync::Mutex::new(Window {
            exiting: false,
            transfer: None,
        }))
    }
    fn state(&self) -> std::sync::MutexGuard<'_, Window> {
        self.0.lock().unwrap_or_else(|error| error.into_inner())
    }
    pub(super) fn reserve(&self, path: &Path) -> Option<Reservation<'_>> {
        let mut state = self.state();
        if state.exiting || state.transfer.is_some() {
            return None;
        }
        state.transfer = Some(path.to_owned());
        Some(Reservation(self))
    }
    pub(super) fn begin_exit(&self) -> Option<PathBuf> {
        let mut state = self.state();
        state.exiting = true;
        state.transfer.clone()
    }
    pub(super) fn pending(&self) -> bool {
        self.state().transfer.is_some()
    }
    pub(super) fn exiting(&self) -> bool {
        self.state().exiting
    }
}

impl Drop for Reservation<'_> {
    fn drop(&mut self) {
        self.0.state().transfer = None;
    }
}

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
            let parent = if parent.as_os_str().is_empty() {
                Path::new(".")
            } else {
                parent
            };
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
    #[serde(default)]
    renewable: bool,
    #[serde(default)]
    checkpoint_drain: bool,
    pub(super) token: String,
    binding: String,
    at: u64,
    pub active: usize,
    pub connected: bool,
    pub draining: bool,
    #[serde(default)]
    pub checkpoint_pending: bool,
}

impl Pulse {
    pub(super) fn checkpoint_request(&self) -> Result<&'static str> {
        if self.checkpoint_drain {
            return Ok("checkpoint-drain");
        }
        ensure!(self.active == 0 && !self.draining,
            "This desktop must reach an idle checkpoint before requesting a handoff");
        Ok("drain")
    }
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
    write_checkpoint_pulse(path, token, binding, (active, connected, draining, false), clock)
}

pub(super) fn write_checkpoint_pulse(
    path: &Path,
    token: &str,
    binding: &str,
    (active, connected, draining, checkpoint_pending): (usize, bool, bool, bool),
    clock: SystemTime,
) -> Result<()> {
    let pulse = Pulse {
        schema: 1,
        renewable: true,
        checkpoint_drain: true,
        token: token.into(),
        binding: binding.into(),
        at: seconds(clock).context("Clock unavailable")?,
        active,
        connected,
        draining,
        checkpoint_pending,
    };
    replace(&path.with_extension("pulse"), &serde_json::to_vec(&pulse)?)
}

pub(super) fn current(path: &Path, binding: &str, clock: SystemTime) -> Option<Pulse> {
    let record = owner_pulse(path)?;
    (record.binding == binding && seconds(clock)?.checked_sub(record.at)? <= 20).then_some(record)
}

// A crash can leave a very recent heartbeat behind. The UI would otherwise
// open as a monitor with no engine and no owner to take control from. Never
// create, truncate or remove the scheduler lock to answer a display query.
pub(super) fn live_pulse(
    path: &Path,
    binding: &str,
    lease: &Path,
    clock: SystemTime,
) -> Option<Pulse> {
    let pulse = current(path, binding, clock)?;
    if !lease.symlink_metadata().ok()?.is_file() {
        return None;
    }
    let file = File::open(lease).ok()?;
    matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock)).then_some(pulse)
}

// An older worker writes the identity file but never publishes a pulse. A
// leftover pulse from an unrelated process must not mask that older protocol.
// A suspended modern worker keeps its protocol even if its display is stale.
fn owner_pulse(path: &Path) -> Option<Pulse> {
    let record: Pulse =
        serde_json::from_slice(&read_small(&path.with_extension("pulse")).ok()?).ok()?;
    (record.schema == 1 && read_small(path).ok().as_deref() == Some(record.token.as_bytes()))
        .then_some(record)
}

pub(super) fn supports_takeover(path: &Path) -> bool {
    owner_pulse(path).is_some()
}

fn recent_request(request: &Path, now: SystemTime) -> bool {
    request
        .symlink_metadata()
        .ok()
        .filter(|m| m.is_file())
        .and_then(|meta| meta.modified().ok())
        .is_some_and(|stamp| !needs_recheck(stamp, now))
}

#[derive(Serialize, Deserialize)]
struct Intent {
    owner: String,
    caller: String,
}

impl Intent {
    fn lock(&self, path: &Path) -> Option<PathBuf> {
        let id = Uuid::parse_str(&self.caller).ok()?;
        Some(path.with_extension(format!("caller-{id}")))
    }
}

fn intent_live(path: &Path, intent: &Intent) -> bool {
    intent
        .lock(path)
        .is_some_and(|lock| lock.is_file() && matches!(exclusive(&lock), Ok(None)))
}

// Older builds held .switch and wrote a raw token. With a renewable host,
// .switch only serializes changes to .transfer. Each caller holds its own
// crash-released lock so a sleeping requester can be replaced after expiry.
pub(crate) struct Takeover {
    guard: Option<File>,
    caller: Option<PathBuf>,
    marker: PathBuf,
    token: Vec<u8>,
    payload: Vec<u8>,
}
impl Takeover {
    pub(super) fn acquire(path: &Path) -> Result<Self> {
        Self::acquire_with_wait(path, std::thread::sleep)
    }

    fn acquire_with_wait(path: &Path, mut wait: impl FnMut(Duration)) -> Result<Self> {
        // A renewal or a competing window reading the old claim can hold
        // .switch briefly. Retry just this mutex for up to 63 ms. Never
        // assume expiry grants authority, or reuse a pre-wait owner read.
        let switch = path.with_extension("switch");
        let mut mutex = exclusive(&switch)?;
        for ms in [1, 2, 4, 8, 16, 32] {
            if mutex.is_some() {
                break;
            }
            wait(Duration::from_millis(ms));
            mutex = exclusive(&switch)?;
        }
        let mutex = mutex.context("Another window is taking control")?;
        let token = read_small(path)?;
        ensure!(
            token.len() == 64 && token.iter().all(|b| b.is_ascii_hexdigit()),
            "Invalid host identity"
        );
        let request = path.with_extension("transfer");
        let pulse = owner_pulse(path)
            .filter(|pulse| pulse.token.as_bytes() == token)
            .context("The host changed during verification. Open this project again.")?;
        if !pulse.renewable {
            replace(&request, &token)?;
            return Ok(Self {
                guard: Some(mutex),
                caller: None,
                marker: path.to_owned(),
                payload: token.clone(),
                token,
            });
        }
        if let Some(previous) = read_small(&request)
            .ok()
            .and_then(|b| serde_json::from_slice::<Intent>(&b).ok())
        {
            if intent_live(path, &previous) {
                ensure!(
                    previous.owner.as_bytes() != token
                        || !recent_request(&request, SystemTime::now()),
                    "Another window is taking control"
                );
            } else if let Some(file) = previous.lock(path) {
                // IDs are generated afresh for every attempt. Never unlink the
                // shared .switch lock or a caller's active lock.
                if let Ok(Some(released)) = exclusive(&file) {
                    drop(released);
                    let _ = fs::remove_file(file);
                }
            }
        }
        let intent = Intent {
            owner: String::from_utf8(token.clone())?,
            caller: Uuid::new_v4().to_string(),
        };
        let lock = intent.lock(path).context("Invalid caller identity")?;
        let guard = exclusive(&lock)?.context("Caller lock unavailable")?;
        let payload = serde_json::to_vec(&intent)?;
        let claim = Self {
            guard: Some(guard),
            caller: Some(lock),
            marker: path.to_owned(),
            token,
            payload,
        };
        replace(&request, &claim.payload)?;
        Ok(claim)
    }

    // Do not let a suspended UI renew an obsolete transfer. The caller has
    // to recheck the current host, database and account before trying again.
    pub(crate) fn renew(&self, now: SystemTime) -> Result<bool> {
        let mutex = if self.caller.is_some() {
            exclusive(&self.marker.with_extension("switch"))?
        } else {
            None
        };
        let request = self.marker.with_extension("transfer");
        // The worker removes its marker just before dropping ProjectLease.
        // Keep the supervisor fenced through that narrow shutdown interval.
        let rotated = self.marker.try_exists()?
            && read_small(&self.marker).ok().as_ref() != Some(&self.token);
        if !recent_request(&request, now)
            || rotated
            || read_small(&request).ok().as_ref() != Some(&self.payload)
        {
            return Ok(false);
        }
        // A second window may be briefly checking this same claim. Skip one
        // write instead of cancelling a valid transfer or touching a successor.
        if self.caller.is_some() && mutex.is_none() {
            return Ok(true);
        }
        let file = OpenOptions::new().write(true).open(&request)?;
        if now
            .duration_since(file.metadata()?.modified()?)
            .is_ok_and(|age| age >= Duration::from_secs(4))
        {
            file.set_modified(now)?;
        }
        Ok(true)
    }
}
impl Drop for Takeover {
    fn drop(&mut self) {
        let request = self.marker.with_extension("transfer");
        let lock = self.caller.as_ref().and_then(|_| {
            exclusive(&self.marker.with_extension("switch"))
                .ok()
                .flatten()
        });
        if (self.caller.is_none() || lock.is_some())
            && read_small(&request).ok().as_ref() == Some(&self.payload)
        {
            let _ = fs::remove_file(request);
        }
        drop(self.guard.take());
        if let Some(caller) = &self.caller {
            let _ = fs::remove_file(caller);
        }
    }
}

fn active_intent(path: &Path, owner: Option<&str>) -> bool {
    let request = path.with_extension("transfer");
    let Ok(bytes) = read_small(&request) else {
        return false;
    };
    if let Ok(intent) = serde_json::from_slice::<Intent>(&bytes) {
        return owner.is_none_or(|token| token == intent.owner)
            && recent_request(&request, SystemTime::now())
            && intent_live(path, &intent);
    }
    // Old UI versions did not renew, so their kernel lock is the liveness
    // proof. They remain supported during a rolling upgrade.
    bytes.len() == 64
        && bytes.iter().all(u8::is_ascii_hexdigit)
        && owner.is_none_or(|token| bytes == token.as_bytes())
        && matches!(exclusive(&path.with_extension("switch")), Ok(None))
}

pub(super) fn takeover_pending(path: &Path, token: &str) -> bool {
    active_intent(path, Some(token))
}

pub(super) fn reopening(path: &Path) -> bool {
    active_intent(path, None)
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
        write_pulse(&path, &token, "user", 0, true, false, SystemTime::now()).unwrap();
        (dir, path, token)
    }
    #[test]
    fn planned_handoff_preserves_compatibility_with_an_older_worker() -> Result<()> {
        let (_folder, path, _) = host();
        let mut owner = owner_pulse(&path).context("Missing fixture pulse")?;
        owner.active = 1;
        assert_eq!(owner.checkpoint_request()?, "checkpoint-drain");
        // An older worker omits the capability. Its existing marker is safe
        // only once it reports that active work has settled.
        let mut wire = serde_json::to_value(owner)?;
        wire.as_object_mut().unwrap().remove("checkpoint_drain");
        let mut owner: Pulse = serde_json::from_value(wire)?;
        assert!(owner.checkpoint_request().is_err());
        owner.active = 0;
        assert_eq!(owner.checkpoint_request()?, "drain");
        owner.draining = true;
        assert!(owner.checkpoint_request().is_err());
        Ok(())
    }

    #[test]
    fn unacknowledged_owner_is_bounded_but_a_healthy_drain_has_no_time_limit() {
        let start = SystemTime::now();
        let at = |seconds| start + Duration::from_secs(seconds);
        let mut silent = OwnerWait::default();
        assert!(silent.observe(false, at(0)));
        assert!(silent.observe(false, at(59)));
        assert!(!silent.observe(false, at(60)));

        let mut active = OwnerWait::default();
        assert!(active.observe(false, at(0)));
        assert!(active.observe(true, at(12)));
        assert!(active.observe(true, at(86_400)));
        assert!(active.observe(false, at(86_401)));
        assert!(active.observe(false, at(86_460)));
        assert!(!active.observe(false, at(86_461)));
        assert!(!active.observe(false, at(1)));
    }
    #[test]
    fn close_during_preflight_remembers_the_project_until_the_request_settles() {
        let ui = Foreground::new();
        let root = Path::new("A");
        let first = ui.reserve(root).unwrap();
        assert!(ui.reserve(Path::new("B")).is_none());
        drop(first);
        let second = ui.reserve(root).unwrap();
        assert!(!ui.exiting());
        assert_eq!(ui.begin_exit().as_deref(), Some(root));
        assert!(ui.exiting() && ui.pending());
        drop(second);
        assert!(!ui.pending());
        assert!(ui.reserve(root).is_none());
    }
    #[test]
    fn a_fresh_pulse_cannot_suppress_reopening_after_project_lock_release() {
        let (dir, path, token) = host();
        let lease = dir.path().join("scheduler.lock");
        let now = SystemTime::now();
        write_pulse(&path, &token, "owner", 2, true, false, now).unwrap();
        assert!(live_pulse(&path, "owner", &lease, now).is_none());
        assert!(!lease.exists());
        let owner = exclusive(&lease).unwrap().unwrap();
        assert_eq!(live_pulse(&path, "owner", &lease, now).unwrap().active, 2);
        assert!(live_pulse(&path, "other", &lease, now).is_none());
        drop(owner);
        assert!(current(&path, "owner", now).is_some());
        assert!(live_pulse(&path, "owner", &lease, now).is_none());
        assert!(exclusive(&lease).unwrap().is_some());
    }
    #[test]
    fn takeover_retries_short_contention_but_never_bypasses_a_live_owner() {
        let (_dir, path, token) = host();
        let switch = path.with_extension("switch");
        let mut guard = exclusive(&switch).unwrap();
        let mut waited = Duration::ZERO;
        assert!(Takeover::acquire_with_wait(&path, |d| waited += d).is_err());
        assert_eq!(waited, Duration::from_millis(63));
        assert!(!path.with_extension("transfer").exists());

        let first = Takeover::acquire_with_wait(&path, |_| drop(guard.take())).unwrap();
        assert!(takeover_pending(&path, &token));
        let mut guard = exclusive(&switch).unwrap();
        assert!(Takeover::acquire_with_wait(&path, |_| drop(guard.take())).is_err());
        assert!(first.renew(SystemTime::now()).unwrap());
    }
    #[test]
    fn takeover_rechecks_the_current_owner_after_contention() {
        let (_dir, path, _) = host();
        let mut guard = exclusive(&path.with_extension("switch")).unwrap();
        assert!(
            Takeover::acquire_with_wait(&path, |_| {
                replace(&path, &[b'b'; 64]).unwrap();
                drop(guard.take());
            })
            .is_err()
        );
        assert!(!path.with_extension("transfer").exists());
    }
    #[test]
    fn suspended_ui_does_not_own_a_transfer_after_its_heartbeat_expires() {
        let (_dir, path, token) = host();
        let intent = Takeover::acquire(&path).unwrap();
        assert!(intent.renew(SystemTime::now()).unwrap());
        let old = SystemTime::now() - Duration::from_secs(50);
        OpenOptions::new()
            .write(true)
            .open(path.with_extension("transfer"))
            .unwrap()
            .set_modified(old)
            .unwrap();
        assert!(!takeover_pending(&path, &token));
        assert!(!reopening(&path));
        assert!(!intent.renew(SystemTime::now()).unwrap());
        let replacement = Takeover::acquire(&path).unwrap();
        assert!(!intent.renew(SystemTime::now()).unwrap());
        drop(intent);
        assert!(replacement.renew(SystemTime::now()).unwrap());
        assert!(takeover_pending(&path, &token));
        drop(replacement);
        assert!(!reopening(&path));
    }
    #[test]
    fn a_rolling_upgrade_honors_the_old_switch_protocol_in_both_directions() {
        let (_dir, path, token) = host();
        let old_pulse = serde_json::json!({"token":token,"schema":1,"binding":"account","at":1,"active":0,"connected":true,"draining":false});
        replace(
            &path.with_extension("pulse"),
            &serde_json::to_vec(&old_pulse).unwrap(),
        )
        .unwrap();
        assert!(supports_takeover(&path));
        let modern = Takeover::acquire(&path).unwrap();
        assert_eq!(
            read_small(&path.with_extension("transfer")).unwrap(),
            token.as_bytes()
        );
        assert!(exclusive(&path.with_extension("switch")).unwrap().is_none());
        drop(modern);
        write_pulse(&path, &token, "account", 0, true, false, SystemTime::now()).unwrap();
        let old = exclusive(&path.with_extension("switch")).unwrap().unwrap();
        replace(&path.with_extension("transfer"), token.as_bytes()).unwrap();
        assert!(takeover_pending(&path, &token));
        assert!(Takeover::acquire(&path).is_err());
        drop(old);
        assert!(!takeover_pending(&path, &token));
    }
    #[test]
    fn supervisor_cannot_win_the_interval_between_marker_cleanup_and_unlock() {
        let (_dir, path, _) = host();
        let request = Takeover::acquire(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(request.renew(SystemTime::now()).unwrap());
        assert!(reopening(&path));
        drop(request);
        assert!(!reopening(&path));
    }
    #[test]
    fn stale_pulse_cannot_force_old_owner_through_new_protocol() {
        let (_dir, path, token) = host();
        fs::remove_file(path.with_extension("pulse")).unwrap();
        assert!(!supports_takeover(&path));
        assert!(Takeover::acquire(&path).is_err());
        let old = SystemTime::now() - Duration::from_secs(50);
        write_pulse(&path, &token, "user", 0, true, false, old).unwrap();
        assert!(supports_takeover(&path));
        let intent = Takeover::acquire(&path).unwrap();
        replace(&path, &[b'b'; 64]).unwrap();
        assert!(!supports_takeover(&path));
        assert!(!intent.renew(SystemTime::now()).unwrap());
    }
    #[test]
    fn stale_caller_cannot_revoke_a_successor_or_leave_a_deadlock() {
        let (_dir, path, token) = host();
        let first = Takeover::acquire(&path).unwrap();
        assert!(reopening(&path));
        assert!(takeover_pending(&path, &token));
        assert!(!takeover_pending(&path, &"b".repeat(64)));
        let contender = exclusive(&path.with_extension("switch")).unwrap().unwrap();
        assert!(first.renew(SystemTime::now()).unwrap());
        drop(contender);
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
        write_pulse(&path, &token, "user", 0, true, false, SystemTime::now()).unwrap();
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
