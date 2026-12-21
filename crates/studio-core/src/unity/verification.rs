//! Managed headless checks and QA captures. A long import, compilation or test run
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

// An interactive capture is never a retryable validation. Only reclaim its slot
// after the bridge deadline, while its own batch job is still entering Play Mode.
pub(super) enum Check<'a> {
    Verification,
    Capture { project: &'a Path, command: &'a str },
}

impl Check<'_> {
    fn can_stop_reload(&self, id: &str, pid: u32, response: &Path, now: SystemTime) -> bool {
        let Self::Capture { project, command } = self else {
            return true;
        };
        if !matches!(*command, "input_replay" | "profiler_capture") || pid == 0 {
            return false;
        }
        let job = project
            .join("Library/AgentBridge/jobs")
            .join(format!("{id}.json"));
        let Ok(meta) = job.symlink_metadata() else {
            return false;
        };
        if !meta.is_file() || meta.len() > 1024 * 1024 {
            return false;
        }
        let Some(job) = std::fs::File::open(job).ok().and_then(|file| {
            serde_json::from_reader::<_, serde_json::Value>(file.take(1024 * 1024)).ok()
        }) else {
            return false;
        };
        let Some(deadline) = job["deadlineUtcMs"].as_u64() else {
            return false;
        };
        job["id"] == id
            && job["command"] == *command
            && job["protocol"] == PROTOCOL
            && job["ownerPid"] == pid
            && job["exitOnComplete"] == true
            && job["state"]["phase"] == "entering"
            && response.to_str().is_some_and(|p| job["responsePath"] == p)
            && job["createdUtcMs"]
                .as_u64()
                .is_some_and(|start| start > 0 && start < deadline)
            && now
                .duration_since(SystemTime::UNIX_EPOCH)
                .is_ok_and(|t| t.as_millis() >= deadline as u128)
    }
}

pub(super) async fn wait(
    child: &mut tokio::process::Child,
    log: &Path,
    response: &Path,
    id: &str,
    check: Check<'_>,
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
                let Some(pid) = child.id() else {continue};
                if !observed.stuck(log,Instant::now()) || response.try_exists()?
                    || !check.can_stop_reload(id,pid,response,SystemTime::now()) {continue}
                if let Some(status)=child.try_wait()? {return Ok(Some(status))}
                // Recheck the same process handle, receipt and log before recovery.
                if !check.can_stop_reload(id,pid,response,SystemTime::now())
                    || !observed.stuck(log,Instant::now()) || response.try_exists()? {continue}
                child.kill().await?;
                if let Check::Capture { command, .. } = check {
                    bail!("Unity {command} stalled entering Play Mode past its deadline (pid {pid}). Capture incomplete. No replay. See {}", log.display());
                }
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

    #[test]
    fn expired_capture_requires_the_same_batch_owner_request_phase_and_output() -> anyhow::Result<()>
    {
        let dir = tempfile::tempdir()?;
        let project = dir.path();
        let jobs = project.join("Library/AgentBridge/jobs");
        std::fs::create_dir_all(&jobs)?;
        let job = jobs.join("id.json");
        let response = project.join("id.response.json");
        let at = |ms| SystemTime::UNIX_EPOCH + Duration::from_millis(ms);
        for command in ["profiler_capture", "input_replay"] {
            let check = Check::Capture { project, command };
            let data = serde_json::json!({
                "id":"id", "command":command, "protocol":PROTOCOL, "ownerPid":123, "exitOnComplete":true,
                "state":{"phase":"entering"}, "responsePath":response, "createdUtcMs":1, "deadlineUtcMs":600001
            });
            let can_stop = |ms| check.can_stop_reload("id", 123, &response, at(ms));
            std::fs::write(&job, data.to_string())?;
            assert!(!can_stop(600000));
            assert!(can_stop(600001));
            assert!(!check.can_stop_reload("id", 321, &response, at(720000)));
            for (key, value) in [
                ("id", serde_json::json!("other")),
                ("command", serde_json::json!("run_tests")),
                ("protocol", serde_json::json!(2)),
                ("state", serde_json::json!({"phase":"capturing"})),
                ("responsePath", serde_json::json!("another.json")),
                ("exitOnComplete", serde_json::json!(false)),
                ("deadlineUtcMs", serde_json::json!(0)),
                ("createdUtcMs", serde_json::Value::Null),
            ] {
                let mut changed = data.clone();
                changed[key] = value;
                std::fs::write(&job, changed.to_string())?;
                assert!(!can_stop(720000), "{key}");
            }
            std::fs::write(&job, "{")?;
            assert!(!can_stop(720000));
            std::fs::remove_file(&job)?;
            assert!(!can_stop(720000));
        }
        Ok(())
    }
}
