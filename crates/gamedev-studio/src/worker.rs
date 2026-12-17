//! Explicit, per-project background operation. A child cannot touch a live
//! engine until its predecessor releases the canonical project lock.
use crate::{app::SessionHost, backend::Backend};
use anyhow::{ensure, Context, Result};
use sha2::{Digest, Sha256};
use std::{
    io::{BufRead, Write},
    path::{Path, PathBuf},
    process::Stdio,
    sync::Arc,
    time::Duration,
};
use studio_core::{config::ProjectPaths, engine::Studio, events::Level};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt};
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
fn marker(root: &Path) -> Result<PathBuf> {
    let dir = studio_core::config::studio_config_dir()
        .context("Missing configuration")?
        .join("execution");
    std::fs::create_dir_all(&dir)?;
    ensure!(dir.symlink_metadata()?.is_dir(), "Invalid state folder");
    let key = Sha256::digest(root.as_os_str().as_encoded_bytes());
    Ok(dir.join(hex(&key)))
}
pub fn request_return(root: &Path) -> Result<()> {
    let f = marker(root)?;
    let Ok(bytes) = std::fs::read(&f) else { return Ok(()) };
    ensure!(
        bytes.len() == 64 && bytes.iter().all(|c| c.is_ascii_hexdigit()),
        "Invalid service identity"
    );
    let flag = f.with_extension("drain");
    if flag.exists() {
        std::fs::remove_file(&flag)?;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(flag)?
        .write_all(&bytes)?;
    Ok(())
}
pub struct Drain(Vec<Arc<Studio>>, bool);
impl Drop for Drain {
    fn drop(&mut self) {
        if !self.1 {
            for s in &self.0 {
                s.abort_drain()
            }
        }
    }
}
impl Drain {
    pub fn commit(mut self) {
        self.1 = true;
    }
    pub async fn wait(b: &Backend) -> Result<Self> {
        let mut guard = Self(vec![], false);
        for (_, s, _, _) in b.engines.loaded() {
            s.start_drain()?;
            guard.0.push(s);
        }
        let mut quiet = 0;
        while quiet < 3 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            ensure!(
                b.engines.loaded().len() == guard.0.len()
                    && guard
                        .0
                        .iter()
                        .all(|s| b.engines.get(&s.paths.root).is_some_and(|t| Arc::ptr_eq(s, &t))),
                "Open projects changed during transfer"
            );
            if guard.0.iter().all(|s| s.drained()) {
                quiet += 1
            } else {
                quiet = 0
            }
        }
        Ok(guard)
    }
}
async fn preflight(b: &Backend, root: &Path) -> Result<()> {
    ensure!(
        b.config()
            .projects
            .iter()
            .any(|p| ProjectPaths::new(&p.path).root == root),
        "Only a registered local project can run unattended"
    );
    ensure!(
        ProjectPaths::new(root).db_path().symlink_metadata()?.is_file(),
        "Missing project database"
    );
    if root.join(".mags-workspace.json").exists() {
        let dir = studio_core::config::studio_config_dir().context("No adapter directory")?;
        let mut installed = std::fs::read_dir(&dir)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| crate::app::trusted_adapter(p, &dir));
        let adapter = b
            .config()
            .harness
            .studio_mcp_exe
            .filter(|p| crate::app::trusted_adapter(p, &dir))
            .or_else(|| {
                let a = installed.next()?;
                installed.next().is_none().then_some(a)
            })
            .context("No verified adapter")?;
        let out = tokio::time::timeout(
            Duration::from_secs(40),
            studio_proc::tokio_command(&adapter)
                .args(["--mags-session", "standby"])
                .arg(root)
                .arg(std::process::id().to_string())
                .stdin(Stdio::null())
                .kill_on_drop(true)
                .output(),
        )
        .await??;
        ensure!(
            out.status.success()
                && String::from_utf8_lossy(&out.stdout).lines().any(|line| line
                    .strip_prefix("MAGS_STANDBY ")
                    .is_some_and(|n| n.parse::<u64>().is_ok_and(|v| v > 0))),
            "Service standby did not verify"
        );
    }
    Ok(())
}
pub fn command() -> Result<bool> {
    let mut args = std::env::args_os().skip(1);
    let Some(action) = args.next() else { return Ok(false) };
    if action != "--mags-import-decision"
        && action != "--mags-worker"
        && action != "--mags-worker-drain"
        && action != "--mags-preflight"
    {
        return Ok(false);
    }
    let root = ProjectPaths::new(&PathBuf::from(args.next().context("Project required")?)).root;
    if action == "--mags-worker-drain" {
        request_return(&root)?;
        return Ok(true);
    }
    let b = Backend::new()?;
    if action == "--mags-import-decision" {
        ensure!(
            b.config()
                .projects
                .iter()
                .any(|p| ProjectPaths::new(&p.path).root == root),
            "Unknown project"
        );
        let fields = args
            .map(|a| a.into_string().map_err(|_| anyhow::anyhow!("Invalid decision field")))
            .collect::<Result<Vec<_>>>()?;
        let [idea, task, revision, reference, relative, digest] = fields.as_slice() else {
            anyhow::bail!("Expected workflow, task, card hash, reference, evidence path and evidence hash")
        };
        let path = Path::new(relative);
        ensure!(
            path.components().all(|c| matches!(c, std::path::Component::Normal(_)))
                && path.extension().is_some_and(|e| e == "md"),
            "Provide a relative Markdown decision record"
        );
        let doc = root.join(path);
        ensure!(
            doc.canonicalize()? == doc && doc.symlink_metadata()?.is_file() && doc.metadata()?.len() <= 1_048_576,
            "Invalid owner document"
        );
        let bytes = std::fs::read(&doc)?;
        ensure!(
            hex(&Sha256::digest(&bytes)) == *digest && std::str::from_utf8(&bytes)?.contains(reference),
            "Owner document or scope changed"
        );
        let _lease = studio_core::engine::ProjectLease::try_acquire(&root)?
            .context("Project is active. Import only after a safe handoff.")?;
        let dbpath = ProjectPaths::new(&root).db_path();
        ensure!(dbpath.symlink_metadata()?.is_file(), "Project database unavailable");
        studio_core::db::Db::open(&dbpath)?.record_document(idea, task, revision, reference, relative, digest)?;
        return Ok(true);
    }
    b.rt.block_on(preflight(&b, &root))?;
    if action == "--mags-preflight" {
        return Ok(true);
    }
    if args.next().is_some_and(|a| a == "--standby") {
        println!("MAGS_WORKER_READY");
        std::io::stdout().flush()?;
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        ensure!(line.trim() == "TRANSFER", "Uncommitted transfer");
    }
    let f = marker(&root)?;
    let token = hex(&Sha256::digest(format!(
        "{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
    )));
    b.open_project(&root);
    let host = SessionHost::new(b.clone());
    b.rt.block_on(async {
        let mut announced = false;
        loop {
            while b.rx.try_recv().is_ok() {}
            if let Some(s) = b.studio() {
                if !announced {
                    if f.exists() {
                        std::fs::remove_file(&f)?
                    }
                    std::fs::OpenOptions::new()
                        .write(true)
                        .create_new(true)
                        .open(&f)?
                        .write_all(token.as_bytes())?;
                    announced = true;
                }
                if std::fs::read(f.with_extension("drain")).ok().as_deref() == Some(token.as_bytes()) {
                    let drain = Drain::wait(&b).await?;
                    drain.commit();
                    break;
                }
                if !s.draining() {
                    host.tick(&root)
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Ok::<_, anyhow::Error>(())
    })?;
    if std::fs::read(&f).ok().as_deref() == Some(token.as_bytes()) {
        let _ = std::fs::remove_file(&f);
        let _ = std::fs::remove_file(f.with_extension("drain"));
    }
    b.shutdown();
    Ok(true)
}
pub fn handoff(backend: Arc<Backend>) -> tokio::sync::oneshot::Receiver<bool> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let b = backend.clone();
    backend.spawn("background", async move {
        let s = b.studio().context("Open a project first")?;
        ensure!(b.engines.loaded().len() == 1, "Close other projects first");
        let mut cmd = studio_proc::tokio_command(std::env::current_exe()?);
        cmd.arg("--mags-worker")
            .arg(&s.paths.root)
            .arg("--standby")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(false);
        let mut child = cmd.spawn()?;
        let mut lines = tokio::io::BufReader::new(child.stdout.take().unwrap()).lines();
        let ready = tokio::time::timeout(Duration::from_secs(60), lines.next_line()).await??;
        ensure!(
            ready.as_deref() == Some("MAGS_WORKER_READY"),
            "Worker could not verify this project. The desktop remains in control."
        );
        b.log(
            Level::Info,
            "background",
            "Worker verified. Finishing active operations before handing over.",
        );
        let gate = Drain::wait(&b).await?;
        ensure!(
            b.studio().is_some_and(|o| Arc::ptr_eq(&o, &s)) && child.try_wait()?.is_none(),
            "Worker or open project changed"
        );
        child.stdin.take().unwrap().write_all(b"TRANSFER\n").await?;
        gate.commit();
        let _ = tx.send(true);
        Ok(())
    });
    rx
}
