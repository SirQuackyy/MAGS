//! A quiet editor is still a live process. Preserve a separate timestamp for
//! forward progress instead of terminating a valid run after a wall-clock cap.
use super::*;
use std::process::ExitStatus;
use std::time::{Duration, Instant};

impl Studio {
    pub(super) fn check_verification_request(&self, id: &str, task: Option<&str>) -> Result<()> {
        ensure!(
            !self.shutting_down.load(std::sync::atomic::Ordering::Acquire)
                && !self.db.manually_paused(id, task)?
                && self.db.meta_get(&format!("mags-cancelled:{id}"))?.is_none(),
            Interrupted::Paused
        );
        Ok(())
    }

    pub(super) async fn await_verification_slot(
        &self,
        id: &str,
        task: Option<&str>,
    ) -> Result<crate::unity::BatchSlot> {
        self.check_verification_request(id, task)?;
        // Pin one request for the whole wait. Rejoining on a timer would
        // repeatedly send a long-running merge to the back of the queue.
        let pending = crate::unity::verification_slot();
        tokio::pin!(pending);
        let started = Instant::now();
        let mut report_at = Duration::ZERO;
        loop {
            tokio::select! {
                slot = &mut pending => {
                    let slot = slot?;
                    self.check_verification_request(id, task)?;
                    return Ok(slot);
                }
                _ = tokio::time::sleep(Duration::from_secs(2)) => {
                    self.check_verification_request(id, task)?;
                    let elapsed = started.elapsed();
                    if elapsed >= report_at {
                        let owner = task.map_or_else(|| id.to_owned(), |t| format!("{id}/{t}"));
                        self.log(Level::Info, "verification", format!(
                            "{owner} · Waiting for the shared Unity batch slot · {}s elapsed",
                            elapsed.as_secs()
                        ));
                        report_at = elapsed + Duration::from_secs(60);
                    }
                }
            }
        }
    }

    pub(in crate::engine) async fn await_unity_stage(
        &self,
        child: &mut tokio::process::Child,
        log: &Path,
        owner: &str,
        stage: &str,
    ) -> Result<ExitStatus> {
        let mut last_change = Instant::now();
        let mut output_at = None::<i64>;
        let mut size = 0u64;
        let mut warned = false;
        let pid = child.id();
        let started = crate::db::now_ms();
        let checkpoint = log
            .parent()
            .and_then(Path::file_name)
            .and_then(|n| n.to_str())
            .map(crate::phone_assets::digest);
        let key = format!("qa-process-v1:{owner}");
        loop {
            if let Ok(meta) = log.metadata() {
                if size != meta.len() {
                    size = meta.len();
                    last_change = Instant::now();
                    output_at = Some(crate::db::now_ms());
                    warned = false;
                }
            }
            let quiet = last_change.elapsed() >= Duration::from_secs(300);
            let save = |state: &str, exit: Option<i32>| {
                let body = json!({"version":1,"stage":stage,"process":pid,"started":started,"seen":crate::db::now_ms(),
                    "state":state,"lastOutput":output_at,"bytes":size,"checkpoint":checkpoint,"exit":exit});
                if self.db.meta_set(&key, &body.to_string()).is_err() {
                    self.log(Level::Warn,"verification",format!("{owner} · Could not persist {stage} process health. The editor is still monitored."));
                }
            };
            if quiet && !warned {
                self.log(Level::Warn,"verification",format!("{owner} · {stage} process is alive, with no new log bytes for five minutes. Check the Unity log, disk and licensing. MAGS is still waiting."));
                warned = true;
            }
            save(if quiet { "quiet" } else { "running" }, None);
            tokio::select! {
                result=child.wait()=>{
                    match result {
                        Ok(status)=>{save("exited",status.code());return Ok(status)}
                        Err(e)=>{save("unknown",None);return Err(e.into())}
                    }
                }
                _=tokio::time::sleep(Duration::from_secs(30))=>{
                    if !quiet {
                        self.log(Level::Info,"verification",format!("{owner} · Unity {stage} in progress · {size} log bytes"));
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn pause_releases_queued_verification_before_editor_becomes_available() -> Result<()> {
        let dir = crate::worktree::tests::init_repo();
        let (tx, _) = crate::events::channel();
        let s = Studio::open(dir.path(), StudioConfig::default(), tx).await?;
        let id = s.db.create_idea("test", "test", "feature", None)?;
        let held = crate::unity::verification_slot().await?;
        let mut pending = Box::pin(s.await_verification_slot(&id, Some("verify")));
        assert!(tokio::time::timeout(Duration::from_millis(100), &mut pending).await.is_err());
        s.db.meta_set(&format!("mags-pause:{id}/verify"), "1")?;
        let err = tokio::time::timeout(Duration::from_secs(6), pending).await?.unwrap_err();
        assert!(err.to_string().contains("paused or cancelled"));
        drop(held);
        s.db.meta_set(&format!("mags-cancelled:{id}"), "1")?;
        assert!(s.await_verification_slot(&id, None).await.is_err());
        s.shutdown().await;
        Ok(())
    }
}
