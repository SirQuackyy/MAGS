//! Persist the exact attempt before Unity can launch. An expired lease alone
//! does not prove the Editor stopped.
use super::*;
use ring::hmac;
use std::io::Write;
use uuid::Uuid;

#[derive(Clone, Serialize, Deserialize)]
enum Boot {
    Session(Uuid),
    Uptime(u64),
}

impl Boot {
    fn observe() -> Option<Self> {
        #[cfg(target_os = "macos")]
        let id = {
            let result = std::process::Command::new("/usr/sbin/sysctl")
                .args(["-n", "kern.bootsessionuuid"]).output().ok()?;
            result.status.success().then(|| String::from_utf8_lossy(&result.stdout).into_owned())?
        };
        #[cfg(target_os = "linux")]
        let id = fs::read_to_string("/proc/sys/kernel/random/boot_id").ok()?;
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        return id.trim().parse::<Uuid>().ok().filter(|id| !id.is_nil()).map(Self::Session);
        #[cfg(windows)]
        return Some(Self::Uptime(sysinfo::System::uptime()));
        #[cfg(not(any(target_os = "macos", target_os = "linux", windows)))]
        None
    }

    fn proves_reboot(&self, current: &Self) -> bool {
        match (self, current) {
            (Self::Session(old), Self::Session(now)) => old != now,
            (Self::Uptime(old), Self::Uptime(now)) => now < old,
            _ => false,
        }
    }
}

pub(super) fn directory(account: Uuid, project: Uuid) -> Result<PathBuf> {
    Ok(crate::config::studio_data_dir().context("Verification recovery storage unavailable")?
        .join("hosted-recovery-v1").join(account.to_string()).join(project.to_string()))
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Record {
    pub request: Uuid,
    pub worker: Uuid,
    pub job: String,
    pub generation: u64,
    pub lease_digest: String,
    boot: Option<Boot>,
    reaped: bool,
}

/// The guardian receives only a sealed terminal record. It never receives the
/// enrollment key or the ability to sign a verification receipt.
#[derive(Serialize, Deserialize)]
pub(super) struct StopWitness {
    pub account: Uuid,
    pub project: Uuid,
    request: Uuid,
    initial: [u8; 32],
    terminal: Vec<u8>,
}

#[derive(Serialize, Deserialize)]
struct Sealed {
    record: Record,
    tag: [u8; 32],
}

fn record_key(key: &[u8; 32]) -> hmac::Key {
    let parent = hmac::Key::new(hmac::HMAC_SHA256, key);
    hmac::Key::new(hmac::HMAC_SHA256, hmac::sign(&parent, b"unity-recovery-journal-v1").as_ref())
}

impl Record {
    pub(super) fn begin(request: Uuid, worker: Uuid, job: String, lease: &CandidateLease) -> Result<Self> {
        ensure!(!job.is_empty() && job.len() <= 96
            && job.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b)), "Invalid hosted job");
        Ok(Self { request, worker, job, generation: lease.generation,
            lease_digest: planning::digest(&lease.fence)?, boot: Boot::observe(), reaped: false })
    }

    pub(super) fn write(&self, root: &Path, key: &[u8; 32], replacing: bool) -> Result<()> {
        fs::create_dir_all(root)?;
        let _lock = journal_lock(root)?;
        persist(root, self.request, &self.seal(key)?, replacing)
    }

    fn seal(&self, key: &[u8; 32]) -> Result<Vec<u8>> {
        let tag: [u8; 32] = hmac::sign(&record_key(key), &serde_json::to_vec(self)?)
            .as_ref().try_into()?;
        Ok(serde_json::to_vec(&serde_json::json!({"record":self,"tag":tag}))?)
    }

    pub(super) fn witness(&self, account: Uuid, project: Uuid, key: &[u8; 32]) -> Result<StopWitness> {
        ensure!(!self.reaped, "Hosted Editor is already recorded as stopped");
        let mut reaped = self.clone();
        reaped.reaped = true;
        Ok(StopWitness {
            account, project, request: self.request,
            initial: ring::digest::digest(&ring::digest::SHA256, &self.seal(key)?).as_ref().try_into()?,
            terminal: reaped.seal(key)?,
        })
    }

    #[cfg(test)]
    pub(super) fn mark_reaped(&mut self, root: &Path, key: &[u8; 32]) -> Result<()> {
        self.reaped = true;
        self.write(root, key, true)
    }

    fn stopped(&self, boot: Option<&Boot>) -> bool {
        self.reaped || self.boot.as_ref().zip(boot).is_some_and(|(old, now)| old.proves_reboot(now))
    }
}

impl StopWitness {
    pub(super) fn publish(&self, root: &Path) -> Result<()> {
        let _lock = journal_lock(root)?;
        let path = root.join(format!("{}.json", self.request));
        let Some(initial) = journal_bytes(&path) else { return Ok(()) };
        if ring::digest::digest(&ring::digest::SHA256, &initial).as_ref() != self.initial {
            return Ok(());
        }
        let terminal: Sealed = serde_json::from_slice(&self.terminal)?;
        ensure!(self.terminal.len() <= 2048 && terminal.record.request == self.request
            && terminal.record.reaped, "Invalid hosted stop witness");
        persist(root, self.request, &self.terminal, true)
    }
}

fn journal_lock(root: &Path) -> Result<fs::File> {
    let file = fs::OpenOptions::new().create(true).truncate(false).read(true).write(true)
        .open(root.join(".publish.lock"))?;
    file.lock()?;
    Ok(file)
}

fn persist(root: &Path, request: Uuid, content: &[u8], replacing: bool) -> Result<()> {
    let mut temporary = tempfile::NamedTempFile::new_in(root)?;
    temporary.write_all(content)?;
    temporary.as_file().sync_all()?;
    let target = root.join(format!("{request}.json"));
    if replacing {
        temporary.persist(target)?;
    } else {
        temporary.persist_noclobber(target)?;
    }
    #[cfg(unix)]
    fs::File::open(root)?.sync_all()?;
    Ok(())
}

fn journal_bytes(path: &Path) -> Option<Vec<u8>> {
    let stat = fs::symlink_metadata(path).ok()?;
    if !stat.is_file() || stat.len() > 2048 {
        return None;
    }
    fs::read(path).ok()
}

pub(super) fn stopped_records(root: &Path, read_key: impl Fn(Uuid) -> Option<VerifierKey>) -> Vec<(Record, VerifierKey)> {
    let Ok(entries) = fs::read_dir(root) else { return Vec::new() };
    let boot = std::cell::OnceCell::new();
    entries.filter_map(|entry| entry.ok()).filter_map(|item| {
        let path = item.path();
        if path.extension().and_then(|x| x.to_str()) != Some("json") {
            return None;
        }
        let Sealed {record,tag} = serde_json::from_slice(&journal_bytes(&path)?).ok()?;
        if path.file_stem()?.to_str()?.parse::<Uuid>().ok()? != record.request {
            return None;
        }
        let key = read_key(record.worker)?;
        hmac::verify(&record_key(&key.secret), &serde_json::to_vec(&record).ok()?, &tag).ok()?;
        let stopped = record.reaped || record.stopped(boot.get_or_init(Boot::observe).as_ref());
        stopped.then_some((record,key))
    }).take(4).collect()
}

pub(super) fn forget(root: &Path, request: Uuid) {
    if let Ok(_lock) = journal_lock(root) {
        let _ = fs::remove_file(root.join(format!("{request}.json")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn incomplete_attempt_requires_a_confirmed_reboot() -> Result<()> {
        let boot = Uuid::new_v4();
        let mut record = Record { request: Uuid::new_v4(), worker: Uuid::new_v4(), job: "fixture".into(),
            generation: 1, lease_digest: "a".repeat(64), boot: Some(Boot::Session(boot)), reaped: false };
        let folder = tempfile::tempdir()?;
        let signing = [6u8; 32];
        let key = |_: Uuid| VerifierKey::from_record(&[1u64.to_be_bytes().as_slice(), &signing].concat()).ok();
        record.write(folder.path(), &signing, false)?;
        assert!(record.write(folder.path(), &signing, false).is_err());
        assert!(!record.stopped(None));
        assert!(!record.stopped(Some(&Boot::Session(boot))));
        assert!(record.stopped(Some(&Boot::Session(Uuid::new_v4()))));
        record.boot = Some(Boot::Uptime(300));
        assert!(!record.stopped(Some(&Boot::Uptime(301))));
        assert!(record.stopped(Some(&Boot::Uptime(20))));
        record.mark_reaped(folder.path(), &signing)?;
        assert_eq!(stopped_records(folder.path(), key).len(), 1);
        let wrong = |_: Uuid| VerifierKey::from_record(&[1u64.to_be_bytes().as_slice(), &[7u8; 32]].concat()).ok();
        assert!(stopped_records(folder.path(), wrong).is_empty());
        forget(folder.path(), record.request);
        assert!(stopped_records(folder.path(), key).is_empty());
        Ok(())
    }

    #[test]
    fn restart_signature_matches_the_service_protocol() -> Result<()> {
        let scope = VerifierScope { account: "b0000000-0000-0000-0000-000000000001".parse()?,
            project: "b0000000-0000-0000-0000-000000000002".parse()?,
            worker: "b0000000-0000-0000-0000-000000000003".parse()?, job: "original", key_revision: 1 };
        let record = Record { request: Uuid::new_v4(), worker: scope.worker, job: scope.job.into(),
            generation: 2, lease_digest: "a".repeat(64), boot: None, reaped: true };
        let proof = attestation::recovery_proof(&scope, &record, &[0xcd; 32])?;
        assert_eq!(proof["signature"], "d18b23e647c938584527dc9894b24722532fccaba5448c246f4613921299c6ea");
        Ok(())
    }
}
