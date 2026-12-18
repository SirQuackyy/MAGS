//! Linux account credentials stay in the user's Secret Service. No plaintext
//! fallback, shell, inherited secret environment or credential-bearing argv.
use anyhow::{Context, Result, bail, ensure};
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const MAX_SECRET: usize = 64 * 1024;

pub struct Entry<'a> {
    service: &'a str,
    slot: &'a str,
}

impl<'a> Entry<'a> {
    pub fn new(service: &'a str, slot: &'a str) -> Result<Self> {
        ensure!(service == "studio.mags.cloud.v2" && matches!(slot, "refresh" | "access-lease"));
        Ok(Self { service, slot })
    }

    fn run(&self, action: &str, input: Option<&str>) -> Result<String> {
        self.invoke(
            Path::new("/usr/bin/secret-tool"),
            action,
            input,
            Duration::from_secs(20),
        )
    }

    fn invoke(
        &self,
        helper: &Path,
        action: &str,
        input: Option<&str>,
        timeout: Duration,
    ) -> Result<String> {
        ensure!(input.is_none_or(|v| !v.is_empty() && v.len() <= MAX_SECRET && !v.contains('\0')));
        let mut cmd = Command::new(helper);
        cmd.env_clear().env("PATH", "/usr/bin:/bin");
        for key in [
            "DBUS_SESSION_BUS_ADDRESS",
            "XDG_RUNTIME_DIR",
            "HOME",
            "LANG",
            "DISPLAY",
            "WAYLAND_DISPLAY",
        ] {
            if let Some(value) = std::env::var_os(key) {
                cmd.env(key, value);
            }
        }
        cmd.arg(action);
        if action == "store" {
            cmd.arg("--label=MAGS account");
        }
        let mut child = cmd
            .args(["service", self.service, "account", self.slot])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .context("Install libsecret-tools and unlock the desktop keyring for MAGS")?;
        let mut pipe = child.stdin.take().context("Missing credential input")?;
        let output = child.stdout.take().context("Missing credential output")?;
        let payload = input.unwrap_or_default().as_bytes().to_owned();
        let writer = std::thread::spawn(move || pipe.write_all(&payload));
        let reader = std::thread::spawn(move || {
            let mut data = Vec::new();
            output
                .take((MAX_SECRET + 1) as u64)
                .read_to_end(&mut data)?;
            Ok::<_, std::io::Error>(data)
        });
        let start = Instant::now();
        let status = loop {
            if let Some(status) = child.try_wait()? {
                break status;
            }
            if start.elapsed() >= timeout {
                let _ = child.kill();
                let _ = child.wait();
                bail!("Unlock the desktop keyring and retry the MAGS connection");
            }
            std::thread::sleep(Duration::from_millis(20));
        };
        writer
            .join()
            .map_err(|_| anyhow::anyhow!("Credential input failed"))??;
        let data = reader
            .join()
            .map_err(|_| anyhow::anyhow!("Credential output failed"))??;
        ensure!(
            status.success() && data.len() <= MAX_SECRET,
            "Desktop keyring is unavailable, locked or missing this account"
        );
        let value =
            String::from_utf8(data).map_err(|_| anyhow::anyhow!("Invalid credential response"))?;
        ensure!(
            action != "lookup" || !value.is_empty(),
            "No saved MAGS account"
        );
        Ok(value)
    }

    pub fn get_password(&self) -> Result<String> {
        self.run("lookup", None)
    }

    pub fn set_password(&self, value: &str) -> Result<()> {
        self.run("store", Some(value)).map(drop)
    }

    pub fn delete_credential(&self) -> Result<()> {
        self.run("clear", None).map(drop)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn secret_is_piped_and_only_approved_slots_can_be_accessed() {
        assert!(Entry::new("other", "refresh").is_err());
        assert!(Entry::new("studio.mags.cloud.v2", "other").is_err());
        let entry = Entry::new("studio.mags.cloud.v2", "refresh").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let helper = dir.path().join("stub");
        std::fs::write(
            &helper,
            r#"#!/bin/sh
case "$*" in *"test-only"*) exit 8;; esac
case "$1" in
store) [ "$2" = "--label=MAGS account" ] && cat ;;
lookup) printf test-only ;;
clear) exit 0 ;;
hang) exec sleep 3 ;;
*) exit 1 ;;
esac
"#,
        )
        .unwrap();
        std::fs::set_permissions(&helper, std::fs::Permissions::from_mode(0o700)).unwrap();
        let timeout = Duration::from_secs(2);
        assert_eq!(
            entry
                .invoke(&helper, "store", Some("test-only"), timeout)
                .unwrap(),
            "test-only"
        );
        assert_eq!(
            entry.invoke(&helper, "lookup", None, timeout).unwrap(),
            "test-only"
        );
        assert!(entry.invoke(&helper, "clear", None, timeout).is_ok());
        assert!(
            entry
                .invoke(&helper, "hang", None, Duration::from_millis(50))
                .is_err()
        );
        assert!(
            entry
                .invoke(&helper, "store", Some(&"x".repeat(MAX_SECRET + 1)), timeout)
                .is_err()
        );
        assert!(entry.invoke(&helper, "failure", None, timeout).is_err());
    }
}
