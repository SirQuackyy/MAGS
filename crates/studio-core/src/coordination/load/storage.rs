//! Per-project admission only. Never guess the volume from a cached list of
//! mount points: APFS data volumes, NTFS mount folders, junctions and linked
//! checkouts can all differ from the apparent drive of the project root.
use crate::config::ProjectPaths;
use parking_lot::RwLock;
use std::{
    path::Path,
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::sync::Semaphore;

const GIB: u64 = 1024 * 1024 * 1024;
pub(crate) const RESERVE: u64 = 2 * GIB;
const VALID_FOR: Duration = Duration::from_secs(15);
pub(crate) const TIMEOUT: Duration = Duration::from_secs(3);
pub(crate) const INTERVAL: Duration = Duration::from_secs(5);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Checking,
    Ready,
    Low(&'static str, u64),
    Unavailable(&'static str),
    Slow,
}
impl State {
    // Fixed, path-free messages are also allowlisted by the sync and phone clients.
    pub(crate) fn reason(self) -> Option<&'static str> {
        Some(match self {
            Self::Ready => return None,
            Self::Checking => "Checking disk space for checkpoints · automatic retry",
            Self::Low(..) => "Low disk space · free at least 2 GiB for checkpoints",
            Self::Unavailable(_) => {
                "Cannot read free disk space · check the project drive and permissions · automatic retry"
            }
            Self::Slow => "Disk check timed out · reconnect the project drive · automatic retry",
        })
    }

    pub(crate) fn detail(self) -> Option<String> {
        Some(match self {
            Self::Ready => return None,
            Self::Checking => "Checking disk space before starting new tasks…".into(),
            Self::Low(place, bytes) => format!(
                "New tasks are queued. The {place} drive has {} MiB available. MAGS will retry automatically at 2 GiB free.",
                bytes / (1024 * 1024)
            ),
            Self::Unavailable(place) => format!(
                "New tasks are queued. MAGS can’t read free space on the {place} drive. Check the drive and folder permissions. Retrying automatically."
            ),
            Self::Slow => "New tasks are queued. The disk check expired. Check the project drive. Retrying automatically.".into(),
        })
    }
}

// Sample age starts before asking the OS. Suspend can stop the monotonic
// clock on some hosts. Clock rollback must not make an old reading valid.
#[derive(Clone, Copy)]
struct Stamp(Instant, i64);
impl Stamp {
    fn now() -> Self {
        Self(Instant::now(), crate::db::now_ms())
    }
    fn valid(self, now: Self, bound: Duration) -> bool {
        now.0
            .checked_duration_since(self.0)
            .is_some_and(|elapsed| elapsed < bound)
            && (0..bound.as_millis() as i64).contains(&now.1.saturating_sub(self.1))
    }
}

#[derive(Clone, Copy)]
struct Observation {
    state: State,
    checked: Option<Stamp>,
}
impl Observation {
    fn at(self, now: Stamp) -> State {
        if self.checked.is_some_and(|t| !t.valid(now, VALID_FOR)) {
            State::Slow
        } else {
            self.state
        }
    }
}

pub(crate) struct Storage {
    last: RwLock<Observation>,
    // A stalled removable volume cannot monopolize the blocking pool. Allow
    // one fresh probe to recover while a timed-out OS call is still unwinding.
    slots: Arc<Semaphore>,
}
impl Default for Storage {
    fn default() -> Self {
        Self {
            last: RwLock::new(Observation {
                state: State::Checking,
                checked: None,
            }),
            slots: Arc::new(Semaphore::new(2)),
        }
    }
}
impl Storage {
    pub(crate) fn state(&self) -> State {
        self.last.read().at(Stamp::now())
    }
    pub(crate) fn blocked(&self) -> bool {
        self.state() != State::Ready
    }

    fn publish(&self, state: State, at: Stamp) -> bool {
        let mut last = self.last.write();
        // A healthy sample must also wake work parked by expiry on resume.
        let changed =
            last.state.reason() != state.reason() || last.at(at).reason() != state.reason();
        *last = Observation {
            state,
            checked: Some(at),
        };
        changed
    }

    #[cfg(test)]
    pub(crate) fn fixture(&self, state: State) {
        // Studio tests use deterministic space instead of the test host's
        // capacity. Tests of the actual poller below use timestamped samples.
        *self.last.write() = Observation {
            state,
            checked: None,
        };
    }

    pub(crate) async fn refresh(&self, paths: ProjectPaths) -> bool {
        self.read_with(move || inspect(&paths, available), TIMEOUT)
            .await
    }

    async fn read_with(
        &self,
        probe: impl FnOnce() -> State + Send + 'static,
        timeout: Duration,
    ) -> bool {
        let start = Stamp::now();
        let Ok(slot) = self.slots.clone().try_acquire_owned() else {
            return self.publish(State::Slow, start);
        };
        let job = tokio::task::spawn_blocking(move || {
            let _slot = slot;
            probe()
        });
        // Only this async owner may publish. A late result is never allowed
        // to overwrite a more recent low-space or recovery observation.
        let result = tokio::time::timeout(timeout, job).await;
        let now = Stamp::now();
        let state = match result {
            Ok(Ok(value)) if start.valid(now, timeout) => value,
            Ok(Err(_)) => State::Unavailable("project"),
            _ => State::Slow,
        };
        self.publish(state, now)
    }
}

fn inspect(paths: &ProjectPaths, read: impl FnMut(&Path) -> Option<u64>) -> State {
    match minimum(paths, true, read) {
        Ok((area, free)) if free < RESERVE => State::Low(area, free),
        Ok(_) => State::Ready,
        Err(area) => State::Unavailable(area),
    }
}

/// Doctor can run before Studio has created its first database.
pub(crate) fn diagnostic(root: &Path) -> Result<(&'static str, u64), &'static str> {
    minimum(&ProjectPaths::new(root), false, available)
}

fn minimum(
    paths: &ProjectPaths,
    require_database: bool,
    mut read: impl FnMut(&Path) -> Option<u64>,
) -> Result<(&'static str, u64), &'static str> {
    let root = &paths.root;
    let mut least: Option<(&'static str, u64)> = None;
    let mut unavailable = None;
    let mut visit = |area: &'static str, path: &Path| match read(path) {
        Some(free) if least.is_none_or(|(_, previous)| free < previous) => {
            least = Some((area, free));
        }
        None if unavailable.is_none() => unavailable = Some(area),
        _ => {}
    };
    visit("project", root);
    let db = paths.studio_dir();
    if require_database || !missing(&db) {
        visit("workflow database", &db);
    }
    let worktrees = root.join(crate::worktree::WORKTREES_DIR);
    // Absent lazy directories share the sampled parent until first creation.
    // An inaccessible directory or dangling link is not an absent directory.
    if !missing(&worktrees) {
        visit("task checkout", &worktrees);
    }
    let git = root.join(".git");
    if !missing(&git) {
        if git.is_dir() {
            visit("Git checkpoint", &git);
        } else if let Ok(repo) = git2::Repository::open(root) {
            visit("Git checkpoint", repo.commondir());
            visit("Git index", repo.path());
        } else {
            unavailable = Some("Git checkpoint");
        }
    }
    match (least, unavailable) {
        (Some(low), _) if low.1 < RESERVE => Ok(low),
        (_, Some(area)) => Err(area),
        (known, None) => known.ok_or("project"),
    }
}

fn missing(path: &Path) -> bool {
    matches!(path.symlink_metadata(), Err(e) if e.kind() == std::io::ErrorKind::NotFound)
}

#[cfg(unix)]
pub(crate) fn available(path: &Path) -> Option<u64> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    if !path.is_dir() {
        return None;
    }
    let name = CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut out = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: name is a live NUL-terminated path and statvfs initializes
    // the caller-owned buffer on success. Use unprivileged available blocks.
    let stat = unsafe {
        if libc::statvfs(name.as_ptr(), out.as_mut_ptr()) != 0 {
            return None;
        }
        out.assume_init()
    };
    if stat.f_flag & libc::ST_RDONLY != 0
        || stat.f_frsize == 0
        || stat.f_blocks == 0
        || stat.f_bavail > stat.f_blocks
    {
        return None;
    }
    (stat.f_bavail as u64).checked_mul(stat.f_frsize as u64)
}

#[cfg(windows)]
pub(crate) fn available(path: &Path) -> Option<u64> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDiskFreeSpaceExW(
            directory: *const u16,
            available: *mut u64,
            total: *mut u64,
            free: *mut u64,
        ) -> i32;
    }
    // Canonicalization supplies extended-length drive or UNC syntax. Include
    // the trailing separator required by Windows for a share root.
    let mut name: Vec<u16> = path
        .canonicalize()
        .ok()?
        .as_os_str()
        .encode_wide()
        .collect();
    if name.contains(&0) {
        return None;
    }
    if !name.ends_with(&[b'\\' as u16]) {
        name.push(b'\\' as u16);
    }
    name.push(0);
    let (mut bytes, mut total) = (0u64, 0u64);
    // SAFETY: buffers are valid for the call and the final output is optional.
    let ok =
        unsafe { GetDiskFreeSpaceExW(name.as_ptr(), &mut bytes, &mut total, std::ptr::null_mut()) };
    (ok != 0 && total > 0 && bytes <= total).then_some(bytes)
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn available(_: &Path) -> Option<u64> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn native_probe_reads_the_selected_directory_and_rejects_missing_paths() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ProjectPaths::new(dir.path());
        assert!(available(&paths.root).is_some());
        assert_eq!(available(&paths.studio_dir()), None);
        assert_eq!(diagnostic(&paths.root).unwrap().0, "project");
        assert_eq!(
            minimum(&paths, true, |p| (p == paths.root).then_some(RESERVE)),
            Err("workflow database")
        );
        assert_eq!(inspect(&paths, |_| None), State::Unavailable("project"));
        assert_eq!(
            inspect(&paths, |p| (p == paths.root).then_some(RESERVE)),
            State::Unavailable("workflow database")
        );
        assert!(!paths.studio_dir().exists());
    }

    #[test]
    fn low_space_wins_over_unknown_and_optional_checkouts_are_not_created() {
        let dir = tempfile::tempdir().unwrap();
        let paths = ProjectPaths::new(dir.path());
        let checkouts = paths.root.join(crate::worktree::WORKTREES_DIR);
        let git = paths.root.join(".git");
        fs::create_dir(&git).unwrap();
        let exact = inspect(&paths, |p| {
            assert_ne!(p, checkouts);
            Some(RESERVE)
        });
        assert_eq!(exact, State::Ready);
        assert!(!checkouts.exists());
        fs::create_dir(&checkouts).unwrap();
        assert_eq!(
            minimum(&paths, true, |p| Some(if p == checkouts {
                4 * GIB
            } else {
                21 * GIB
            })),
            Ok(("task checkout", 4 * GIB))
        );
        assert_eq!(
            inspect(&paths, |p| {
                if p == paths.root {
                    None
                } else if p == checkouts {
                    Some(RESERVE - 1)
                } else if p == git {
                    Some(0)
                } else {
                    Some(RESERVE)
                }
            }),
            State::Low("Git checkpoint", 0)
        );
        assert_eq!(
            inspect(&paths, |p| Some(if p == checkouts {
                RESERVE - 1
            } else {
                RESERVE
            })),
            State::Low("task checkout", RESERVE - 1)
        );
        assert_eq!(
            inspect(&paths, |p| (p != git).then_some(RESERVE)),
            State::Unavailable("Git checkpoint")
        );
        assert_eq!(inspect(&paths, |_| Some(RESERVE)), State::Ready);
    }

    #[test]
    fn stale_or_rolled_back_readings_park_new_admissions_until_a_fresh_success() {
        let monitor = Storage::default();
        assert_eq!(monitor.state(), State::Checking);
        assert!(monitor.blocked());
        let at = Stamp::now();
        assert!(monitor.publish(State::Ready, at));
        let latest = *monitor.last.read();
        assert_eq!(latest.at(at), State::Ready);
        let expired = at.1 + VALID_FOR.as_millis() as i64;
        for now in [
            Stamp(at.0, expired),
            Stamp(at.0 + VALID_FOR, at.1),
            Stamp(at.0, at.1 - 1),
        ] {
            assert_eq!(latest.at(now), State::Slow);
            assert!(monitor.publish(State::Ready, now));
            monitor.publish(State::Ready, at);
        }
        assert!(!monitor.publish(State::Ready, at));
        assert!(monitor.publish(State::Low("project", 1), at));
        assert!(
            !monitor.publish(State::Low("project", 2), at),
            "no repetitive toasts"
        );
        assert!(monitor.state().detail().unwrap().contains("2 GiB"));
        assert!(monitor.publish(State::Ready, at));
        assert!(!monitor.blocked());
    }

    #[tokio::test]
    async fn slow_refresh_cannot_overwrite_recovery_or_consume_unbounded_threads() {
        let monitor = Storage::default();
        let (tx, rx) = std::sync::mpsc::channel::<()>();
        assert!(
            monitor
                .read_with(
                    move || {
                        let _ = rx.recv_timeout(Duration::from_secs(5));
                        State::Ready
                    },
                    Duration::from_millis(25)
                )
                .await
        );
        assert_eq!(monitor.state(), State::Slow);
        assert!(
            monitor
                .read_with(|| State::Low("project", 0), TIMEOUT)
                .await
        );
        drop(tx);
        let both = tokio::time::timeout(TIMEOUT, monitor.slots.acquire_many(2))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(monitor.state(), State::Low("project", 0));
        assert!(
            monitor
                .read_with(|| panic!("saturated probe must not start"), TIMEOUT)
                .await
        );
        assert_eq!(monitor.state(), State::Slow);
        drop(both);
        assert!(monitor.read_with(|| State::Ready, TIMEOUT).await);
        assert!(!monitor.blocked());
        assert!(
            monitor
                .read_with(|| State::Unavailable("project"), TIMEOUT)
                .await
        );
        assert!(monitor.blocked());
        assert!(monitor.read_with(|| State::Ready, TIMEOUT).await);
        assert!(!monitor.blocked());
    }
}
