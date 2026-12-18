//! Native endpoint for the signed Companion adapter's verification messages.
use super::*;
use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use tokio::task::JoinHandle;
use uuid::Uuid;

const PROBE_INTERVAL: Duration = Duration::from_secs(30);
const MAX_LEASE: Duration = Duration::from_secs(360);

struct Ready {
    editor: PathBuf,
    environment: String,
    free: u64,
}

struct Attempt {
    id: Uuid,
    deadline: Arc<Mutex<Option<Deadline>>>,
    task: Option<JoinHandle<Result<Completed>>>,
    result: Option<Value>,
    retired: bool,
}

struct Completed {
    report: Value,
    attestation: Option<Value>,
}

type ReadKey = Arc<dyn Fn(Uuid, Uuid, Uuid) -> Option<VerifierKey> + Send + Sync>;

#[derive(Clone)]
struct Authority {
    account: Uuid,
    project: Uuid,
    read_key: ReadKey,
}

#[derive(Clone, Copy)]
struct Deadline {
    local: Instant,
    epoch: u64,
}

impl Deadline {
    fn live(self) -> bool {
        self.local > Instant::now() && SystemTime::now().duration_since(UNIX_EPOCH)
            .is_ok_and(|now| now < Duration::from_secs(self.epoch))
    }
}

impl Attempt {
    fn stop(&mut self) {
        *self.deadline.lock().unwrap() = None;
        self.retired = true;
    }
}

pub struct HostedSession {
    project: PathBuf,
    repository: Option<String>,
    authority: Option<Authority>,
    enabled: bool,
    editor_config: Option<PathBuf>,
    ready: Option<Ready>,
    probe: Option<JoinHandle<Result<Ready>>>,
    next_probe: Instant,
    attempt: Option<Attempt>,
}

impl HostedSession {
    pub fn new(project: PathBuf) -> Self {
        Self {
            project, repository: None, authority: None, enabled: false, editor_config: None, ready: None,
            probe: None, next_probe: Instant::now(), attempt: None,
        }
    }

    /// Accept the repository only from the account client's verified project record.
    pub fn authorize_repository(&mut self, repository: &str) -> Result<()> {
        transfer::github_remote(repository)?;
        if self.repository.as_deref() != Some(repository) {
            self.reset_readiness();
            self.repository = Some(repository.to_owned());
        }
        Ok(())
    }

    pub fn authorize_signer(
        &mut self, account: Uuid, project: Uuid,
        read_key: impl Fn(Uuid, Uuid, Uuid) -> Option<VerifierKey> + Send + Sync + 'static,
    ) {
        if self.authority.as_ref().is_some_and(|prior| prior.account!=account || prior.project!=project) {
            self.reset_readiness();
        }
        self.authority=Some(Authority {account,project,read_key:Arc::new(read_key)});
    }

    pub fn configure(&mut self, config: &crate::config::UnityConfig) {
        if self.enabled != config.allow_batch || self.editor_config != config.editor_path {
            self.reset_readiness();
            self.enabled = config.allow_batch;
            self.editor_config = config.editor_path.clone();
        }
    }

    fn reset_readiness(&mut self) {
        self.ready = None;
        if let Some(probe) = self.probe.take() { probe.abort(); }
        if let Some(attempt) = &mut self.attempt { attempt.stop(); }
        self.next_probe = Instant::now();
    }

    /// Keep hashing and disk probes off the Companion read loop.
    pub async fn status(&mut self) -> Option<Value> {
        self.collect_attempt().await;
        if self.repository.is_none() { return None; }
        if self.probe.as_ref().is_some_and(|probe| probe.is_finished()) {
            self.ready = self.probe.take()?.await.ok().and_then(Result::ok);
        }
        if self.enabled && self.probe.is_none() && self.next_probe <= Instant::now() {
            let project = self.project.clone();
            let editor_config = self.editor_config.clone();
            self.probe = Some(tokio::spawn(async move {
                tokio::task::spawn_blocking(move || -> Result<_> {
                    let editor = UnityBridge::new(&project, editor_config).launch_executable()?;
                    let environment = candidate_environment(&editor)?;
                    let free = storage::scratch_capacity()?;
                    Ok(Ready { editor, environment, free })
                }).await?
            }));
            self.next_probe = Instant::now() + PROBE_INTERVAL;
        }
        let recovered = if let Some(authority) = self.authority.clone() {
            tokio::task::spawn_blocking(move || {
                let Ok(dir) = recovery::directory(authority.account, authority.project) else { return Vec::new() };
                recovery::stopped_records(&dir, |worker| (authority.read_key)(authority.account, authority.project, worker))
                    .into_iter().filter_map(|(record, key)| {
                    let scope = VerifierScope { account: authority.account, project: authority.project,
                        worker: record.worker, job: &record.job, key_revision: key.revision };
                    attestation::recovery_proof(&scope, &record, &key.secret).ok()
                }).collect::<Vec<_>>()
            }).await.unwrap_or_default()
        } else { Vec::new() };
        let result = self.attempt.as_ref().and_then(|a| a.result.as_ref());
        if let Some(ready) = &self.ready {
            Some(json!({"environment":ready.environment,"free":ready.free,"attempt":result,"namedTests":true,"recovery":recovered}))
        } else if !recovered.is_empty() {
            Some(json!({"recovery":recovered}))
        } else {
            None
        }
    }

    async fn collect_attempt(&mut self) {
        let Some(attempt) = &mut self.attempt else { return };
        if attempt.task.as_ref().is_some_and(|task| task.is_finished()) {
            let task = attempt.task.take().expect("finished task present");
            attempt.result = Some(match task.await {
                Ok(Ok(completed)) => json!({"request":attempt.id,"state":"report","report":completed.report,
                                            "attestation":completed.attestation}),
                _ => json!({"request":attempt.id,"state":"stopped"}),
            });
        }
        if attempt.task.is_none() && attempt.retired {
            self.attempt = None;
        }
    }

    pub async fn handle_message(&mut self, line: &str) -> Result<bool> {
        let Some((op, json)) = line.split_once(' ') else { return Ok(false) };
        if !matches!(op, "MAGS_VERIFICATION_START" | "MAGS_VERIFICATION_RENEW" | "MAGS_VERIFICATION_STOP" | "MAGS_VERIFICATION_FORGET") {
            return Ok(false);
        }
        ensure!(json.len() <= 8192, "Invalid verification message length");
        let command: Value = serde_json::from_str(json)?;
        let id: Uuid = command["request"].as_str().context("Missing attempt ID")?.parse()?;
        if op == "MAGS_VERIFICATION_FORGET" {
            if let Some(authority) = &self.authority {
                recovery::forget(&recovery::directory(authority.account, authority.project)?, id);
            }
            return Ok(true);
        }
        self.collect_attempt().await;
        if op == "MAGS_VERIFICATION_START" {
            let raw = &command["lease"];
            ensure!(raw["state"] == "running", "Missing verification lease");
            let deadline = lease_deadline(raw)?;
            let lease: CandidateLease = serde_json::from_value(raw.clone())?;
            validate_lease_shape(&lease)?;
            let binding=command["feed"].as_str().and_then(|text| text.parse::<Uuid>().ok())
                .zip(command["job"].as_str().map(str::to_owned));
            if let Err(error) = self.start(id, lease, deadline, binding) {
                self.attempt = Some(Attempt {
                    id, deadline: Arc::new(Mutex::new(None)), task: None,
                    result: Some(json!({"request":id,"state":"stopped"})), retired: false,
                });
                return Err(error);
            }
        } else if let Some(attempt) = self.attempt.as_mut().filter(|attempt| attempt.id == id) {
            if op == "MAGS_VERIFICATION_STOP" {
                attempt.stop();
            } else if attempt.task.is_some() {
                let updated = lease_deadline(&command)?;
                let mut deadline = attempt.deadline.lock().unwrap();
                // A revoked or expired attempt cannot be revived.
                if deadline.is_some_and(|prior| prior.live() && updated.epoch > prior.epoch && updated.local > prior.local) {
                    *deadline = Some(updated);
                }
            }
        }
        Ok(true)
    }

    fn start(&mut self, id: Uuid, lease: CandidateLease, accepted: Deadline,
             binding: Option<(Uuid,String)>) -> Result<()> {
        if self.attempt.is_some() { return Ok(()); }
        ensure!(self.enabled, "Unity batch verification is disabled");
        let ready = self.ready.as_ref().context("Unity verifier is unavailable")?;
        stages(&lease, &ready.environment)?;
        let repository = self.repository.clone().context("Project repository is unavailable")?;
        let editor = ready.editor.clone();
        let project = self.project.clone();
        let signer = self.authority.clone().zip(binding);
        let deadline = Arc::new(Mutex::new(Some(accepted)));
        let lease_deadline = deadline.clone();
        let task = tokio::spawn(async move {
            let active = || lease_deadline.lock().unwrap().is_some_and(Deadline::live);
            let temp = std::env::temp_dir();
            let evidence = crate::config::studio_data_dir().context("Verification storage unavailable")?
                .join("hosted-verification");
            fs::create_dir_all(&evidence)?;
            let journal = (|| -> Result<_> {
                let Some((authority, (worker, job))) = &signer else { return Ok(None) };
                let Some(key) = (authority.read_key)(authority.account, authority.project, *worker) else { return Ok(None) };
                let dir = recovery::directory(authority.account, authority.project)?;
                let record = recovery::Record::begin(id, *worker, job.clone(), &lease)?;
                record.write(&dir, &key.secret, false)?;
                Ok(Some((dir, record, key)))
            })().unwrap_or_else(|error| {
                tracing::warn!(%error, request=%id, "Could not persist verification restart recovery");
                None
            });
            let store = fetch_hosted_candidate(&repository, &temp, &lease, active).await?;
            let result = run_hosted_candidate(store.path(), &editor, &evidence, &lease, true, Some(&project), active).await;
            let reaped = result.is_ok() || result.as_ref().err().is_some_and(|error| error.is::<EditorStopped>());
            if let Some((dir, mut record, key)) = journal.filter(|_| reaped) {
                if let Err(error) = record.mark_reaped(&dir, &key.secret) {
                    tracing::warn!(%error, request=%id, "Could not record hosted Editor termination");
                }
            }
            let result = result?;
            let report=result.report(&lease)?;
            let attestation=if let Some((authority,(worker,job)))=signer {
                tokio::task::spawn_blocking(move || {
                    if !lease_deadline.lock().unwrap().is_some_and(Deadline::live) { return None; }
                    let key=(authority.read_key)(authority.account,authority.project,worker)?;
                    let scope=VerifierScope {account:authority.account,project:authority.project,worker,
                                             job:&job,key_revision:key.revision};
                    result.attest(&lease,&scope,&key.secret).ok()
                }).await.ok().flatten()
            } else { None };
            Ok(Completed {report,attestation})
        });
        self.attempt = Some(Attempt { id, deadline, task: Some(task), result: None, retired: false });
        tracing::debug!(attempt=%id, deadline=accepted.epoch, "Accepted hosted verification lease");
        Ok(())
    }
}

impl Drop for HostedSession {
    fn drop(&mut self) { self.reset_readiness(); }
}

fn lease_deadline(data: &Value) -> Result<Deadline> {
    let epoch = data["deadline"].as_u64().context("Missing lease deadline")?;
    let now = SystemTime::now().duration_since(UNIX_EPOCH)?;
    let remaining = Duration::from_secs(epoch).checked_sub(now).context("Verification lease expired")?;
    ensure!(!remaining.is_zero() && remaining <= MAX_LEASE, "Invalid verification lease duration");
    Ok(Deadline { local: Instant::now() + remaining, epoch })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn renew_only_extends_the_current_open_attempt() -> Result<()> {
        let now = SystemTime::now().duration_since(UNIX_EPOCH)?.as_secs();
        let id = Uuid::new_v4();
        let mut session = HostedSession::new(PathBuf::new());
        let deadline = Arc::new(Mutex::new(Some(Deadline {
            local: Instant::now() + Duration::from_secs(30), epoch: now + 30,
        })));
        session.attempt = Some(Attempt {
            id, deadline: deadline.clone(), retired: false, result: None,
            task: Some(tokio::spawn(async {
                std::future::pending::<Result<Completed>>().await
            })),
        });
        let renew = |request, until| format!("MAGS_VERIFICATION_RENEW {}", json!({
            "request":request,"deadline":until,
        }));
        assert!(session.handle_message(&renew(Uuid::new_v4(),now+90)).await?);
        assert_eq!(deadline.lock().unwrap().unwrap().epoch, now+30);
        session.handle_message(&renew(id,now+90)).await?;
        assert_eq!(deadline.lock().unwrap().unwrap().epoch, now+90);
        session.handle_message(&renew(id,now+60)).await?;
        assert_eq!(deadline.lock().unwrap().unwrap().epoch, now+90);
        *deadline.lock().unwrap()=Some(Deadline {local:Instant::now()+Duration::from_secs(30),epoch:now});
        session.handle_message(&renew(id,now+100)).await?;
        assert_eq!(deadline.lock().unwrap().unwrap().epoch, now);
        let stop = format!("MAGS_VERIFICATION_STOP {}",json!({"request":id}));
        session.handle_message(&stop).await?;
        assert!(deadline.lock().unwrap().is_none());
        session.handle_message(&renew(id,now+110)).await?;
        assert!(deadline.lock().unwrap().is_none());
        session.attempt.as_mut().unwrap().task.take().unwrap().abort();
        assert!(!session.handle_message("MAGS_OTHER {}").await?);
        Ok(())
    }
}
