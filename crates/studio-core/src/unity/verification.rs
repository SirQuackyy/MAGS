//! Managed headless checks and input replay. A long import, compilation or test run
//! does not by itself indicate failure. Recover a known assembly reload
//! hang only when its exact last message and file timestamps stay fixed.
use super::*;
use std::io::{Read, Seek, SeekFrom};
use std::process::ExitStatus;
use std::time::SystemTime;

fn reload_tail(path: &Path) -> bool {
    let Ok(mut f) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(n) = f.metadata().map(|m| m.len()) else {
        return false;
    };
    let mut tail = Vec::new();
    if f.seek(SeekFrom::Start(n.saturating_sub(4096))).is_err()
        || f.by_ref().take(4096).read_to_end(&mut tail).is_err()
    {
        return false;
    }
    let text = String::from_utf8_lossy(&tail);
    text.trim_end()
        .ends_with("Begin MonoManager ReloadAssembly")
        && text.contains("Reloading assemblies after forced synchronous recompile.")
}
#[derive(Default)]
struct Observation {
    last: Option<(u64, SystemTime)>,
    changed: Option<Instant>,
}
impl Observation {
    fn stuck(&mut self, log: &Path, now: Instant) -> bool {
        let Ok(snapshot) = log
            .metadata()
            .and_then(|m| m.modified().map(|t| (m.len(), t)))
        else {
            *self = Self::default();
            return false;
        };
        if self.last != Some(snapshot) {
            self.last = Some(snapshot);
            self.changed = Some(now);
            return false;
        }
        self.changed
            .is_some_and(|t| now.duration_since(t) >= Duration::from_secs(600))
            && reload_tail(log)
    }
}

pub(super) async fn wait(
    child: &mut tokio::process::Child,
    log: &Path,
    response: &Path,
    id: &str,
    allow_reload: bool,
) -> Result<Option<ExitStatus>> {
    let mut observed = Observation::default();
    let mut shutdown = shutdown::Shutdown::default();
    loop {
        tokio::select! {
            status=child.wait()=>return Ok(Some(status?)),
            _=tokio::time::sleep(Duration::from_secs(15))=>{
                if shutdown.stalled(log, response, id, Instant::now()) {
                    if let Some(status) = child.try_wait()? {return Ok(Some(status))}
                    if !shutdown.stalled(log, response, id, Instant::now()) {continue}
                    let pid = child.id().unwrap_or_default();
                    child.kill().await?;
                    bail!("Unity stalled in Mono shutdown after writing a reply (pid {pid}). Verification incomplete. No replay. See {} and {}", log.display(), response.display());
                }
                if !allow_reload || !observed.stuck(log,Instant::now()) || response.try_exists()? {continue}
                if let Some(status)=child.try_wait()? {return Ok(Some(status))}
                // Recheck the same process handle, receipt and log before recovery.
                if !observed.stuck(log,Instant::now()) || response.try_exists()? {continue}
                child.kill().await?;
                return Ok(None)
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_specific_stall_and_continuous_lack_of_progress() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("verify.log");
        let mut obs = Observation::default();
        let start = Instant::now();
        let t = |s| start + Duration::from_secs(s);
        std::fs::write(&path, "Running tests\n").unwrap();
        assert!(!obs.stuck(&path, start));
        assert!(!obs.stuck(&path, t(7200)));
        std::fs::write(&path,"Reloading assemblies after forced synchronous recompile.\nBegin MonoManager ReloadAssembly\n").unwrap();
        assert!(!obs.stuck(&path, t(7201)));
        assert!(!obs.stuck(&path, t(7800)));
        assert!(obs.stuck(&path, t(7801)));
        std::fs::write(&path, "Running tests again\n").unwrap();
        assert!(!obs.stuck(&path, t(7802)));
    }
}
