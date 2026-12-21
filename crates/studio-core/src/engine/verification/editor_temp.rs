//! Unity Bee starts local IPC below TMPDIR. On macOS even the stock per-user
//! temp root plus our export name leaves too little room for the socket.
use super::storage::Scratch;
use anyhow::{ensure, Result};
use std::{fs, path::PathBuf};

pub(super) struct EditorTemp {
    pub(super) path: PathBuf,
    // A configured long volume still gets all temporary file writes. Only
    // the private directory containing the short link lives on the boot disk.
    #[cfg(target_os = "macos")]
    _alias: Option<tempfile::TempDir>,
}

impl EditorTemp {
    pub(super) fn new(scratch: &Scratch) -> Result<Self> {
        scratch.ensure_current()?;
        let path = scratch.path().join(".mags-temp");
        match fs::create_dir(&path) {
            Ok(()) => (),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                ensure!(
                    path.symlink_metadata()?.is_dir(),
                    "Unexpected Unity temporary path"
                );
            }
            Err(e) => return Err(e.into()),
        }
        #[cfg(target_os = "macos")]
        {
            use std::os::unix::fs::{symlink, PermissionsExt};
            // Leave headroom for //xxxxxxxx.xxx/ipc_<pid>_htc_<index>, in bytes.
            if path.as_os_str().as_encoded_bytes().len() > 60 {
                let alias = tempfile::Builder::new()
                    .prefix("mags-")
                    .permissions(fs::Permissions::from_mode(0o700))
                    .tempdir_in("/private/tmp")?;
                let link = alias.path().join("t");
                symlink(&path, &link)?;
                scratch.ensure_current()?;
                return Ok(Self {
                    path: link,
                    _alias: Some(alias),
                });
            }
            Ok(Self { path, _alias: None })
        }
        #[cfg(not(target_os = "macos"))]
        Ok(Self { path })
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    use std::os::unix::{fs::PermissionsExt, net::UnixListener};

    #[test]
    fn long_volume_keeps_writes_and_accepts_real_bee_socket() -> Result<()> {
        let root = tempfile::tempdir()?;
        let volume = root.path().join("測".repeat(36));
        fs::create_dir(&volume)?;
        let scratch = Scratch::pin(tempfile::tempdir_in(volume)?, 0)?;
        let temp = EditorTemp::new(&scratch)?;
        let parent = temp.path.parent().unwrap().to_owned();
        assert_eq!(parent.metadata()?.permissions().mode() & 0o777, 0o700);
        assert_eq!(
            temp.path.canonicalize()?,
            scratch.path().canonicalize()?.join(".mags-temp")
        );
        fs::create_dir(temp.path.join("y0bkfqgd.8bk"))?;
        let listener = UnixListener::bind(temp.path.join("y0bkfqgd.8bk/ipc_2147483647_htc_0"))?;
        drop(listener);
        drop(temp);
        assert!(!parent.exists());
        assert!(scratch.path().join(".mags-temp/y0bkfqgd.8bk").is_dir());
        Ok(())
    }

    #[test]
    fn short_project_needs_no_link_and_rejects_a_replaced_directory() -> Result<()> {
        let scratch = Scratch::pin(tempfile::tempdir_in("/private/tmp")?, 0)?;
        let first = EditorTemp::new(&scratch)?;
        assert_eq!(first.path, scratch.path().join(".mags-temp"));
        assert_eq!(EditorTemp::new(&scratch)?.path, first.path);
        fs::remove_dir(&first.path)?;
        std::os::unix::fs::symlink(scratch.path(), &first.path)?;
        assert!(EditorTemp::new(&scratch).is_err());
        Ok(())
    }
}
