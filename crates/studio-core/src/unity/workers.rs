//! Warm workers are already running Editors, scoped to one exact project.
//! A kernel-owned lease works across Studio, MCP and desktop helper processes.
//! Never transport a command or reuse a prior result across project boundaries.
use super::*;
use anyhow::ensure;
use sha2::{Digest, Sha256};

pub(super) struct WarmLease {
    lock: Option<std::fs::File>,
    root: PathBuf,
    pid: u32,
    version: String,
    bridge_version: Option<String>,
}

impl Drop for WarmLease {
    fn drop(&mut self) {
        // A concurrent fork can retain the open file description until exec.
        // Release our reservation now, even if that descriptor is still open.
        let Some(lock) = &self.lock else { return };
        if let Err(error) = lock.unlock() {
            tracing::warn!("Could not release the Unity worker lease: {error}");
        }
    }
}

pub(super) fn version_at(project: &Path) -> Result<String> {
    let settings = std::fs::read_to_string(project.join("ProjectSettings/ProjectVersion.txt"))?;
    settings
        .lines()
        .find_map(|s| s.strip_prefix("m_EditorVersion:").map(str::trim))
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .context("Unity project revision is missing")
}
impl WarmLease {
    fn verify(&self, h: &Heartbeat) -> Result<()> {
        ensure!(
            self.pid != 0
                && h.pid == self.pid
                && h.protocol == PROTOCOL
                && h.bridge_version == self.bridge_version
                && self.version == h.unity_version
                && Path::new(&h.project_path)
                    .canonicalize()
                    .is_ok_and(|p| p == self.root),
            "Unity worker changed or belongs to another project. Refresh the Editor connection."
        );
        Ok(())
    }

    pub(super) async fn reserve(
        bridge: &UnityBridge,
        command: &str,
        wait: Duration,
    ) -> Result<Option<Self>> {
        if !matches!(command, "compile" | "console") {
            return Ok(None);
        }
        let root = bridge.project.canonicalize()?;
        let h = bridge
            .heartbeat()
            .context("Unity worker offline before reservation")?;
        let version = version_at(&root)?;
        let key = Sha256::digest(root.as_os_str().as_encoded_bytes())
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>();
        let dir = crate::config::studio_data_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join("unity-workers");
        std::fs::create_dir_all(&dir)?;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(dir.join(format!("{key}.lock")))?;
        let mut lease = Self {
            lock: None,
            root,
            pid: h.pid,
            version,
            bridge_version: h.bridge_version.clone(),
        };
        lease.verify(&h)?;
        let start = Instant::now();
        loop {
            let current = bridge
                .heartbeat()
                .context("Unity worker went offline in the queue")?;
            lease.verify(&current)?;
            ensure!(
                (-1000..HEARTBEAT_FRESH_MS).contains(&now_ms().saturating_sub(current.utc_ms)),
                "Unity worker lost its heartbeat while waiting. No request sent."
            );
            if (command == "console" || !current.is_playing)
                && !current.is_compiling
                && !current.is_updating
                && current.busy_job_id.is_none()
            {
                match lock.try_lock() {
                    Ok(()) => {
                        // Arm the guard before any fallible post-lock checks.
                        lease.lock = Some(lock);
                        let latest = bridge
                            .heartbeat()
                            .context("Unity worker disconnected after reservation")?;
                        lease.verify(&latest)?;
                        ensure!(
                            !latest.is_compiling
                                && (command == "console" || !latest.is_playing)
                                && !latest.is_updating
                                && latest.busy_job_id.is_none()
                                && (-1000..HEARTBEAT_FRESH_MS)
                                    .contains(&now_ms().saturating_sub(latest.utc_ms))
                                && version_at(&lease.root)? == lease.version,
                            "Unity worker became busy or changed revision. No request sent."
                        );
                        return Ok(Some(lease));
                    }
                    Err(std::fs::TryLockError::WouldBlock) => {}
                    Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
                }
            }
            ensure!(
                start.elapsed() < wait,
                "Unity worker is busy. No second Editor was started."
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }
    pub(super) fn validate_reply(&self, bridge: &UnityBridge) -> Result<()> {
        self.verify(
            &bridge
                .heartbeat()
                .context("Unity worker disconnected before verification")?,
        )?;
        ensure!(
            version_at(&self.root)? == self.version,
            "Unity project version changed during verification"
        );
        Ok(())
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn editor() -> (tempfile::TempDir, UnityBridge, Heartbeat) {
        let root = tempfile::tempdir().unwrap();
        let b = UnityBridge::new(root.path(), None);
        std::fs::create_dir_all(b.mailbox()).unwrap();
        std::fs::create_dir_all(root.path().join("ProjectSettings")).unwrap();
        std::fs::write(
            root.path().join("ProjectSettings/ProjectVersion.txt"),
            "m_EditorVersion: 6000.5.10f1\n",
        )
        .unwrap();
        let h:Heartbeat=serde_json::from_value(json!({"protocol":1,"pid":42,"projectPath":root.path(),"unityVersion":"6000.5.10f1","utcMs":now_ms()})).unwrap();
        save(&b, &h);
        (root, b, h)
    }
    fn save(b: &UnityBridge, h: &Heartbeat) {
        atomic_write(
            &b.mailbox().join("heartbeat.json"),
            &serde_json::to_vec(h).unwrap(),
        )
        .unwrap();
    }
    #[tokio::test]
    async fn independent_workers_and_exclusive_checks() {
        let (_da, a, _) = editor();
        let (_db, b, _) = editor();
        let reserve = |x| WarmLease::reserve(x, "compile", Duration::ZERO);
        let first = reserve(&a).await.unwrap().unwrap();
        // Model an inherited descriptor without forking the async runtime.
        #[cfg(unix)]
        let inherited = first.lock.as_ref().unwrap().try_clone().unwrap();
        assert!(reserve(&a).await.is_err());
        assert!(reserve(&b).await.unwrap().is_some());
        drop(first);
        let next = reserve(&a).await.unwrap().unwrap();
        #[cfg(unix)]
        drop(inherited);
        assert!(
            reserve(&a).await.is_err(),
            "a stale close must not free the new lease"
        );
        drop(next);
        assert!(reserve(&a).await.unwrap().is_some());
    }
    #[tokio::test]
    async fn replaced_busy_copied_and_stale_workers_cannot_verify() {
        let (_d, b, mut h) = editor();
        let lease = WarmLease::reserve(&b, "console", Duration::ZERO)
            .await
            .unwrap()
            .unwrap();
        h.pid += 1;
        save(&b, &h);
        assert!(lease.validate_reply(&b).is_err());
        drop(lease);
        let bad = || WarmLease::reserve(&b, "compile", Duration::ZERO);
        h.is_playing = true;
        save(&b, &h);
        assert!(bad().await.is_err());
        assert!(WarmLease::reserve(&b, "console", Duration::ZERO)
            .await
            .unwrap()
            .is_some());
        h.is_playing = false;
        h.utc_ms -= 6000;
        save(&b, &h);
        assert!(bad().await.is_err());
        h.utc_ms = now_ms();
        h.project_path = "wrong".into();
        save(&b, &h);
        assert!(bad().await.is_err());
    }
}
