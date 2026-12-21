//! Choose scratch for a new pinned export. Never move an existing checkout.
use anyhow::{bail, Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
};

const GIB: u64 = 1024 * 1024 * 1024;
const WAIT_PREFIX: &str = "MAGS verification storage: need ";

#[derive(Debug)]
pub(crate) struct Hold {
    pub(crate) needed: u64,
}

impl std::fmt::Display for Hold {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{WAIT_PREFIX}{} bytes before Unity verification can resume", self.needed)
    }
}

impl std::error::Error for Hold {}

pub(crate) fn needed_from_report(text: &str) -> Option<u64> {
    let (_, message) = text.split_once(WAIT_PREFIX)?;
    let (bytes, _) = message.split_once(" bytes before Unity verification can resume")?;
    bytes.parse::<u64>().ok().filter(|needed| *needed >= GIB)
}

pub(crate) fn disk_full(error: &anyhow::Error) -> bool {
    #[cfg(unix)]
    let disk_full_code = Some(libc::ENOSPC);
    #[cfg(windows)]
    let disk_full_code = Some(112); // ERROR_DISK_FULL
    #[cfg(not(any(unix, windows)))]
    let disk_full_code = None;

    error
        .chain()
        .filter_map(|cause| cause.downcast_ref::<std::io::Error>())
        .any(|io| {
            io.kind() == std::io::ErrorKind::StorageFull
                || disk_full_code.is_some_and(|code| io.raw_os_error() == Some(code))
        })
}

pub(crate) fn classify_io(error: anyhow::Error, needed: u64) -> anyhow::Error {
    if disk_full(&error) {
        anyhow::Error::new(Hold { needed }).context(error)
    } else {
        error
    }
}

pub(crate) fn check_job_storage(project: &Path, needed: u64) -> bool {
    archive_ready(project) && scratch_capacity().is_ok_and(|bytes| bytes >= needed)
}

pub(crate) fn verification_wait(project: &Path, needed: u64, delayed: bool) -> String {
    verification_reason(needed, archive_ready(project), scratch_capacity().ok(), delayed)
}

fn verification_reason(needed: u64, archive: bool, scratch: Option<u64>, delayed: bool) -> String {
    let size = if needed % GIB == 0 {
        format!("{} GiB", needed / GIB)
    } else {
        format!("{} MiB", needed.div_ceil(1024 * 1024))
    };
    let reason = match scratch {
        None => format!("Waiting for a readable Unity scratch drive with {size} free"),
        Some(free) if free < needed => format!("Waiting for {size} free on the Unity scratch drive"),
        _ if !archive => "Waiting for 1 GiB free on the project drive to save verification".into(),
        _ if delayed => "Waiting to retry saved Unity verification".into(),
        _ => "Waiting for the Unity verification slot".into(),
    };
    format!("{reason} · automatic retry")
}

#[test]
fn saved_verification_names_the_current_constraint() {
    let reason = |scratch| verification_reason(4 * GIB, true, scratch, false);
    assert!(reason(Some(3 * GIB)).contains("4 GiB free"));
    assert!(reason(Some(4 * GIB)).contains("verification slot"));
    assert!(reason(None).contains("readable"));
    assert!(verification_reason(4 * GIB + 1, true, Some(4 * GIB), false).contains("4097 MiB"));
    assert!(verification_reason(4 * GIB, false, Some(8 * GIB), false).contains("project drive"));
    assert!(verification_reason(4 * GIB, true, Some(8 * GIB), true).contains("retry saved"));
}

pub(super) fn scratch_capacity() -> Result<u64> {
    roots()
        .filter_map(|root| fs::canonicalize(root).ok())
        .filter(|root| root.is_dir())
        .filter_map(|root| available(&root).ok())
        .max()
        .context("No verification scratch directory is available")
}

pub(super) fn archive_ready(project: &Path) -> bool {
    available(project).is_ok_and(|bytes| bytes >= GIB)
}

fn roots() -> impl Iterator<Item = PathBuf> {
    std::env::var_os("MAGS_VERIFICATION_SCRATCH")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .into_iter()
        // Keep the real path short for tools that canonicalize TMPDIR.
        // Preserve explicit scratch precedence and nonstandard system roots.
        .chain(short_system_root())
        .chain([std::env::temp_dir()])
}

fn short_system_root() -> Option<PathBuf> {
    #[cfg(target_os = "macos")]
    if std::env::temp_dir().canonicalize().is_ok_and(|p| p.starts_with("/private/var/folders")) {
        return Some("/private/tmp".into());
    }
    None
}

pub(super) fn required_space(input_bytes: u64, files: usize) -> u64 {
    // Budget for allocation overhead and give Package Manager/imported assets
    // room to grow. Keep this a conservative estimate rather than a quota.
    let input = input_bytes.saturating_add((files as u64).saturating_mul(4096));
    (4 * GIB).max(input.saturating_mul(3).saturating_add(2 * GIB))
}

pub(super) struct Scratch {
    identity: same_file::Handle,
    dir: tempfile::TempDir,
    needed: u64,
}

impl Scratch {
    pub(super) fn pin(mut dir: tempfile::TempDir, needed: u64) -> Result<Self> {
        match same_file::Handle::from_path(dir.path()) {
            Ok(identity) => Ok(Self { identity, dir, needed }),
            Err(error) => {
                dir.disable_cleanup(true);
                Err(changed_scratch(needed).context(error))
            }
        }
    }

    pub(super) fn path(&self) -> &Path {
        self.dir.path()
    }

    pub(super) fn ensure_current(&self) -> Result<()> {
        if same_file::Handle::from_path(self.path()).is_ok_and(|current| current == self.identity) {
            return Ok(());
        }
        Err(changed_scratch(self.needed))
    }

    pub(super) async fn invalidated(&self) -> anyhow::Error {
        loop {
            if let Err(error) = self.ensure_current() {
                return error;
            }
            tokio::time::sleep(std::time::Duration::from_secs(1)).await;
        }
    }
}

#[cfg(target_os = "macos")]
impl Scratch {
    // An Editor helper can still be removing temporary files when Unity
    // returns. A single failed recursive removal can strand the package cache.
    // Never scan for old exports or retry through a replacement directory.
    fn cleanup(&self, mut remove: impl FnMut(&Path) -> std::io::Result<()>) {
        for delay in [0, 100, 350] {
            if delay != 0 {
                std::thread::sleep(std::time::Duration::from_millis(delay));
            }
            if !self.path().symlink_metadata().is_ok_and(|m| m.is_dir())
                || self.ensure_current().is_err() {
                return;
            }
            match remove(self.path()) {
                Ok(()) => return,
                Err(error) if delay == 350 => {
                    eprintln!("Could not clean Unity verification export {}: {error}", self.path().display());
                }
                Err(_) => {}
            }
        }
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        #[cfg(target_os = "macos")]
        {
            self.dir.disable_cleanup(true);
            self.cleanup(|path| fs::remove_dir_all(path));
        }
        #[cfg(not(target_os = "macos"))]
        if self.ensure_current().is_err() {
            // The pathname may now designate someone else's files.
            self.dir.disable_cleanup(true);
        }
    }
}

fn changed_scratch(needed: u64) -> anyhow::Error {
    anyhow::Error::new(Hold { needed }).context("Unity verification scratch directory was disconnected or replaced")
}

pub(super) fn select_scratch(required: u64) -> Result<Scratch> {
    select(roots(), required, available)
}

fn select(
    candidates: impl IntoIterator<Item = PathBuf>,
    required: u64,
    probe: impl Fn(&Path) -> Result<u64>,
) -> Result<Scratch> {
    let mut largest = None;
    let mut replaced = false;
    for path in candidates {
        let Ok(root) = fs::canonicalize(path) else {
            continue;
        };
        if !root.is_dir() {
            continue;
        }
        let Ok(identity) = same_file::Handle::from_path(&root) else { continue };
        let still_mounted = || same_file::Handle::from_path(&root).is_ok_and(|current| current == identity);
        let Ok(free) = probe(&root) else { continue };
        if !still_mounted() {
            replaced = true;
            continue;
        }
        largest = Some(largest.unwrap_or(0).max(free));
        if free >= required {
            // Create the actual export directory, then recheck capacity on
            // that filesystem. The mount or free space may have changed.
            let mut builder = tempfile::Builder::new();
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                builder.permissions(fs::Permissions::from_mode(0o700));
            }
            let Ok(dir) = builder.prefix("mags-check-").tempdir_in(&root)
            else {
                continue;
            };
            let Ok(scratch) = Scratch::pin(dir, required) else { continue };
            let after = probe(scratch.path());
            if !still_mounted() || scratch.ensure_current().is_err() {
                replaced = true;
                continue;
            }
            if let Ok(after) = after {
                if after >= required { return Ok(scratch); }
                largest = Some(after);
            }
        }
    }
    if replaced {
        return Err(changed_scratch(required));
    }
    if largest.is_some_and(|free| free < required) {
        return Err(Hold { needed: required }.into());
    }
    bail!("MAGS verification storage unavailable: choose a writable scratch directory before rechecking.");
}

#[cfg(unix)]
fn available(path: &Path) -> Result<u64> {
    use std::{ffi::CString, mem::MaybeUninit, os::unix::ffi::OsStrExt};
    let path = CString::new(path.as_os_str().as_bytes())?;
    let mut buf = MaybeUninit::<libc::statvfs>::uninit();
    // SAFETY: Both pointers live for the call. A successful statvfs populates buf.
    if unsafe { libc::statvfs(path.as_ptr(), buf.as_mut_ptr()) } != 0 {
        return Err(std::io::Error::last_os_error()).context("Query scratch capacity");
    }
    let info = unsafe { buf.assume_init() };
    Ok((info.f_bavail as u64).saturating_mul(info.f_frsize as u64))
}

#[cfg(not(unix))]
fn available(path: &Path) -> Result<u64> {
    sysinfo::Disks::new_with_refreshed_list()
        .list()
        .iter()
        .filter_map(|disk| {
            let mount = fs::canonicalize(disk.mount_point()).ok()?;
            path.starts_with(&mount)
                .then_some((mount.components().count(), disk.available_space()))
        })
        .max_by_key(|(depth, _)| *depth)
        .map(|(_, bytes)| bytes)
        .context("Query scratch capacity")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn falls_back_to_a_writable_volume_with_room() -> Result<()> {
        let first = tempfile::tempdir()?;
        let second = tempfile::tempdir()?;
        let preferred = first.path().canonicalize()?;
        let fallback = second.path().canonicalize()?;
        let result = select(
            [preferred.clone(), fallback.clone()],
            5 * GIB,
            |candidate| Ok(if candidate == preferred { GIB } else { 6 * GIB }),
        )?;
        assert_eq!(result.path().parent(), Some(fallback.as_path()));
        Ok(())
    }

    #[test]
    fn falls_back_if_the_volume_fills_while_creating_the_directory() -> Result<()> {
        let first_dir = tempfile::tempdir()?;
        let first = first_dir.path().canonicalize()?;
        let second = tempfile::tempdir()?;
        let fallback = second.path().canonicalize()?;
        let result = select([first.clone(), fallback.clone()], 5 * GIB, |path| {
            Ok(if path.starts_with(&first) && path != first {
                GIB
            } else {
                6 * GIB
            })
        })?;
        assert_eq!(result.path().parent(), Some(fallback.as_path()));
        assert_eq!(fs::read_dir(&first)?.count(), 0);
        Ok(())
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn partial_export_cleanup_retries_only_the_original_directory() -> Result<()> {
        let parent = tempfile::tempdir()?;
        for replace in [false, true] {
            let scratch = Scratch::pin(tempfile::tempdir_in(parent.path())?, 1)?;
            let path = scratch.path().to_owned();
            fs::write(path.join("partial"), b"temporary")?;
            let mut attempts = 0;
            scratch.cleanup(|p| {
                attempts += 1;
                if attempts == 1 {
                    fs::remove_file(p.join("partial"))?;
                    if replace {
                        fs::rename(p, parent.path().join("old"))?;
                        fs::create_dir(p)?;
                    }
                    fs::write(p.join("late"), b"data")?;
                    return Err(std::io::ErrorKind::DirectoryNotEmpty.into());
                }
                fs::remove_dir_all(p)
            });
            drop(scratch);
            if replace {
                assert_eq!(attempts, 1);
                assert_eq!(fs::read(path.join("late"))?, b"data");
            } else {
                assert_eq!(attempts, 2);
                assert!(!path.exists());
            }
        }
        Ok(())
    }

    #[test]
    fn replaced_scratch_does_not_become_writable_or_get_deleted() -> Result<()> {
        let test = tempfile::tempdir()?;
        let preferred = test.path().canonicalize()?.join("mounted");
        let displaced = test.path().join("displaced");
        let fallback = test.path().canonicalize()?.join("fallback");
        fs::create_dir(&preferred)?;
        fs::create_dir(&fallback)?;
        let scratch = select([preferred.clone(), fallback.clone()], 4 * GIB, |path| {
            if path == preferred {
                fs::rename(&preferred, &displaced)?;
                fs::create_dir(&preferred)?;
            }
            Ok(5 * GIB)
        })?;
        assert_eq!(scratch.path().parent(), Some(fallback.as_path()));
        assert_eq!(fs::read_dir(&preferred)?.count(), 0);

        let original = scratch.path().to_owned();
        fs::rename(&original, test.path().join("original-export"))?;
        fs::create_dir(&original)?;
        fs::write(original.join("unrelated"), b"preserve")?;
        let error = scratch.ensure_current().expect_err("replacement must be refused");
        assert_eq!(needed_from_report(&format!("{error:#}")), Some(4 * GIB));
        drop(scratch);
        assert_eq!(fs::read(original.join("unrelated"))?, b"preserve");
        Ok(())
    }

    #[test]
    fn low_storage_pauses_with_clear_estimates() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let result = select([scratch.path().to_path_buf()], 4 * GIB, |_| Ok(2 * GIB));
        let error = result.err().expect("low storage must hold verification").to_string();
        assert_eq!(needed_from_report(&error), Some(4 * GIB));
        assert_eq!(fs::read_dir(scratch.path())?.count(), 0);
        assert_eq!(required_space(0, 0), 4 * GIB);
        assert_eq!(required_space(u64::MAX, usize::MAX), u64::MAX);
        let full = std::io::Error::from(std::io::ErrorKind::StorageFull);
        let error = classify_io(anyhow::Error::new(full).context("write scratch archive"), 4 * GIB);
        assert_eq!(error.downcast_ref::<Hold>().map(|hold| hold.needed), Some(4 * GIB));
        Ok(())
    }
}
