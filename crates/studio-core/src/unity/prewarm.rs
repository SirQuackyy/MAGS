//! Machine-local opt-in. Only prewarm exact, independently licensed checkouts.
//! A warm Editor serves its own mailbox. Final QA still uses clean exports.
use super::*;
use anyhow::ensure;
use std::collections::BTreeSet;
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Pool {
    seats: usize,
    workers: Vec<Worker>,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Worker {
    owner: PathBuf,
    project: PathBuf,
    editor: PathBuf,
    version: String,
    editor_sha256: String,
    head: String,
    seat: usize,
}
impl Pool {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.seats > 0 && self.seats <= 8 && self.workers.len() <= self.seats,
            "Invalid licensed worker capacity"
        );
        let mut seats = BTreeSet::new();
        let mut paths = BTreeSet::new();
        for w in &self.workers {
            ensure!(
                w.seat < self.seats
                    && seats.insert(w.seat)
                    && paths.insert(&w.project)
                    && w.project.is_absolute()
                    && w.owner.is_absolute()
                    && w.editor.is_absolute()
                    && !w.version.is_empty()
                    && w.head.len() == 40
                    && w.head.bytes().all(|c| c.is_ascii_hexdigit())
                    && w.editor_sha256.len() == 64
                    && w.editor_sha256.bytes().all(|c| c.is_ascii_hexdigit()),
                "Ambiguous Unity seat or checkout"
            );
        }
        Ok(())
    }
}
fn exclusive(path: &Path) -> Result<std::fs::File> {
    let f = std::fs::OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(path)?;
    f.try_lock().context("Prewarm slot already reserved")?;
    Ok(f)
}
fn key(path: &Path) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(path.as_os_str().as_encoded_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}
fn launch(w: &Worker, dir: &Path) -> Result<()> {
    let seat = exclusive(&dir.join(format!("editor-seat-{}.lock", w.seat)))?;
    let boot = exclusive(&dir.join(format!("boot-{}.lock", key(&w.project))))?;
    ensure!(
        w.project.canonicalize()? == w.project && w.editor.canonicalize()? == w.editor,
        "Use canonical paths for the Unity pool"
    );
    let b = UnityBridge::new(&w.project, Some(w.editor.clone()));
    ensure!(
        b.package_installed() && workers::version_at(&w.project)? == w.version,
        "Missing bridge or incompatible version"
    );
    ensure!(
        b.launch_executable()?.canonicalize()? == w.editor
            && crate::review::sha256_file(&w.editor)? == w.editor_sha256,
        "Editor identity changed"
    );
    let repo = git2::Repository::open(&w.project)?;
    ensure!(
        repo.workdir()
            .is_some_and(|p| p.canonicalize().ok().as_ref() == Some(&w.project))
            && repo.head()?.peel_to_commit()?.id().to_string() == w.head
            && repo.state() == git2::RepositoryState::Clean
            && repo.statuses(None)?.is_empty(),
        "Only prewarm a clean pinned checkout"
    );
    if b.is_online() || b.is_busy() || b.project.join("Temp/UnityLockfile").exists() {
        return Ok(());
    }
    let mut child = studio_proc::std_command(&w.editor)
        .arg("-projectPath")
        .arg(&w.project)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()?;
    let pid = child.id();
    std::thread::spawn(move || {
        let _seat = seat;
        let mut boot = Some(boot);
        loop {
            match child.try_wait() {
                Ok(Some(_)) | Err(_) => break,
                Ok(None) => {}
            }
            if boot.is_some() && b.is_online() && b.heartbeat().is_some_and(|h| h.pid == pid) {
                boot.take();
            }
            std::thread::sleep(Duration::from_secs(2));
        }
    });
    Ok(())
}
pub(crate) fn start(owner: &Path) -> Result<()> {
    let Some(dir) = crate::config::studio_data_dir() else {
        return Ok(());
    };
    let path = dir.join("unity-prewarm.json");
    if !path.exists() {
        return Ok(());
    }
    ensure!(
        path.symlink_metadata()?.is_file() && path.metadata()?.len() < 65536,
        "Invalid Unity pool file"
    );
    let pool: Pool = serde_json::from_slice(&std::fs::read(path)?)?;
    pool.validate()?;
    let root = owner.canonicalize()?;
    let dir = dir.join("unity-workers");
    std::fs::create_dir_all(&dir)?;
    for w in pool.workers.into_iter().filter(|w| w.owner == root) {
        if let Err(e) = launch(&w, &dir) {
            tracing::warn!("Unity prewarm skipped for seat {}: {e}", w.seat)
        }
    }
    Ok(())
}
pub(super) fn starting(root: &Path) -> bool {
    let (Some(dir), Ok(p)) = (crate::config::studio_data_dir(), root.canonicalize()) else {
        return false;
    };
    let path = dir
        .join("unity-workers")
        .join(format!("boot-{}.lock", key(&p)));
    path.exists() && exclusive(&path).is_err()
}
#[test]
fn licenses_are_distinct_and_launch_locks_release() {
    let d = tempfile::tempdir().unwrap();
    let path = d.path().join("lease");
    let lock = exclusive(&path).unwrap();
    assert!(exclusive(&path).is_err());
    drop(lock);
    assert!(exclusive(&path).is_ok());
    let row = |seat, project| Worker {
        seat,
        project,
        owner: d.path().into(),
        editor: d.path().join("editor"),
        version: "v1".into(),
        editor_sha256: "a".repeat(64),
        head: "b".repeat(40),
    };
    let mut pool = Pool {
        seats: 2,
        workers: vec![row(0, d.path().join("a")), row(1, d.path().join("b"))],
    };
    assert!(pool.validate().is_ok());
    pool.workers[1].seat = 0;
    assert!(pool.validate().is_err());
    pool.workers[1].seat = 1;
    pool.workers[1].project = d.path().join("a");
    assert!(pool.validate().is_err());
}
