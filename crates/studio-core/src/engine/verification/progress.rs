//! A quiet editor is still a live process. Preserve a separate timestamp for
//! forward progress instead of terminating a valid run after a wall-clock cap.
use super::*;
use std::process::ExitStatus;
use std::time::{Duration, Instant};

impl Studio {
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
