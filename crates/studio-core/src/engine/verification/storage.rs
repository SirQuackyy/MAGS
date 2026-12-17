//! Choose scratch for a new pinned export. Never move an existing checkout.
use anyhow::{bail, Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
};

const GIB: u64 = 1024 * 1024 * 1024;

pub(super) fn required_space(input_bytes: u64, files: usize) -> u64 {
    // Budget for allocation overhead and give Package Manager/imported assets
    // room to grow. Keep this a conservative estimate rather than a quota.
    let input = input_bytes.saturating_add((files as u64).saturating_mul(4096));
    (4 * GIB).max(input.saturating_mul(3).saturating_add(2 * GIB))
}

pub(super) fn select_scratch(required: u64) -> Result<tempfile::TempDir> {
    let default = std::env::temp_dir();
    let preferred = std::env::var_os("MAGS_VERIFICATION_SCRATCH")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    select(preferred.into_iter().chain([default]), required, available)
}

fn select(
    candidates: impl IntoIterator<Item = PathBuf>,
    required: u64,
    probe: impl Fn(&Path) -> Result<u64>,
) -> Result<tempfile::TempDir> {
    let mut largest = None;
    for path in candidates {
        let Ok(root) = fs::canonicalize(path) else {
            continue;
        };
        if !root.is_dir() {
            continue;
        }
        let Ok(free) = probe(&root) else { continue };
        largest = Some(largest.unwrap_or(0).max(free));
        if free >= required {
            // Create the actual export directory, then recheck capacity on
            // that filesystem. The mount or free space may have changed.
            let Ok(dir) = tempfile::Builder::new()
                .prefix("mags-check-")
                .tempdir_in(&root)
            else {
                continue;
            };
            if probe(dir.path()).is_ok_and(|after| after >= required) {
                return Ok(dir);
            }
        }
    }
    if let Some(free) = largest.filter(|free| *free < required) {
        bail!("MAGS verification storage: need about {} GiB and have {:.1} GiB available. Free storage or configure a writable scratch volume before rechecking.",
            required.div_ceil(GIB), free as f64 / GIB as f64);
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

    #[test]
    fn low_storage_pauses_with_clear_estimates() -> Result<()> {
        let scratch = tempfile::tempdir()?;
        let result = select([scratch.path().to_path_buf()], 4 * GIB, |_| Ok(2 * GIB));
        let error = result.unwrap_err().to_string();
        assert!(error.contains("need about 4 GiB and have 2.0 GiB"));
        assert_eq!(fs::read_dir(scratch.path())?.count(), 0);
        assert_eq!(required_space(0, 0), 4 * GIB);
        assert_eq!(required_space(u64::MAX, usize::MAX), u64::MAX);
        Ok(())
    }
}
