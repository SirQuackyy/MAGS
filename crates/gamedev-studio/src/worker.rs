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
    let path=root.to_owned();
    tokio::time::timeout(Duration::from_secs(45),tokio::task::spawn_blocking(move||SessionHost::preflight(&path))).await???;
    Ok(())
}
pub fn command() -> Result<bool> {
    let mut args = std::env::args_os().skip(1);
    let Some(action) = args.next() else { return Ok(false) };
    #[cfg(target_os="macos")]
    if matches!(action.to_str(), Some("--mags-runner" | "--mags-worker" | "--mags-preflight")) {
        crate::keychain::unattended()?;
    }
    #[cfg(target_os="macos")]
    if action=="--mags-runner" {
        ensure!(args.next().is_none());
        return supervise();
    }
    #[cfg(target_os="macos")]
    if action=="--mags-store-verifier-key" {
        use std::io::{IsTerminal, Read};
        let root=PathBuf::from(args.next().context("Project required")?).canonicalize()?;
        let account=args.next().context("Account required")?;
        let project=args.next().context("Project ID required")?;
        let feed=args.next().context("Desktop feed required")?;
        ensure!(args.next().is_none() && !std::io::stdin().is_terminal(),"Use the enrollment pipe");
        let mut record=zeroize::Zeroizing::new(Vec::new());
        std::io::stdin().lock().take(41).read_to_end(&mut record)?;
        SessionHost::install_verifier_key(&root,
            account.to_str().context("Invalid account")?.parse()?,
            project.to_str().context("Invalid project")?.parse()?,
            feed.to_str().context("Invalid desktop feed")?.parse()?,&record)?;
        return Ok(true);
    }
    #[cfg(target_os="macos")]
    if action=="--mags-account-connect" {
        let root=PathBuf::from(args.next().context("Project required")?).canonicalize()?;
        let expected=args.next().context("Account required")?;
        let project=args.next().context("Project ID required")?;
        ensure!(args.next().is_none());
        let cfg=studio_core::config::StudioConfig::load(&studio_core::config::StudioConfig::default_path().context("Config unavailable")?)?;
        ensure!(cfg.projects.iter().any(|p|ProjectPaths::new(&p.path).root==root));
        SessionHost::connect(&root,expected.to_str().context("Invalid account")?,project.to_str().context("Invalid project")?)
            .map_err(|_|anyhow::anyhow!("Could not verify account, GitHub, session or project. No scheduler was started."))?;
        return Ok(true);
    }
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
    let pinned = SessionHost::identity(&root);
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
    ensure!(SessionHost::identity(&root) == pinned, "Project binding changed during handoff");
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
        let started = std::time::Instant::now();
        let mut verified = started;
        let mut next_check = started + Duration::from_secs(40);
        loop {
            // An abandoned handoff or failed engine open must not leave a
            // sleeping process preventing the supervisor from retrying.
            if !announced && started.elapsed() > Duration::from_secs(120) { break; }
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
                let permanent = || SessionHost::identity(&root) != pinned
                    || studio_core::config::account_migration_held(&root)
                    || std::fs::read(f.with_extension("drain")).ok().as_deref()==Some(token.as_bytes());
                if pinned.is_some() && !permanent() && std::time::Instant::now() >= next_check {
                    next_check=std::time::Instant::now()+Duration::from_secs(40);
                    if preflight(&b,&root).await.is_ok() {verified=std::time::Instant::now();}
                }
                if permanent() {
                    let drain=Drain::wait(&b).await?;
                    drain.commit();
                    break;
                }
                if pinned.is_some() && verified.elapsed()>=Duration::from_secs(120) {
                    // Sleep, congestion or a service outage can outlast the
                    // heartbeat deadline while an Editor is still working.
                    // Keep the admission barrier and the project lease, but
                    // keep probing this same verified account during the wait.
                    let mut guard=Drain(vec![],false);
                    s.start_drain()?;
                    guard.0.push(s.clone());
                    loop {
                        if permanent() || s.drained() {
                            while !s.drained() { tokio::time::sleep(Duration::from_secs(1)).await; }
                            guard.commit();
                            return Ok(());
                        }
                        tokio::time::sleep(Duration::from_secs(12)).await;
                        if !permanent() && preflight(&b,&root).await.is_ok() && !permanent() {
                            verified=std::time::Instant::now();
                            next_check=verified+Duration::from_secs(40);
                            // Dropping an uncommitted drain restores only the
                            // original scheduler. Live turns stay attached.
                            drop(guard);
                            break;
                        }
                    }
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

/// One process per registered, verified checkout. The OS scheduler lease
/// remains authoritative through GUI handoffs, retries and supervisor restarts.
#[cfg(target_os="macos")]
fn supervise() -> Result<bool> {
    use std::collections::HashMap;
    use studio_core::config::StudioConfig;
    let config=StudioConfig::default_path().context("configuration unavailable")?;
    let exe=std::env::current_exe()?;
    let mut children=HashMap::<PathBuf,std::process::Child>::new();
    let mut waiting = false;
    loop {
        children.retain(|_,child|matches!(child.try_wait(),Ok(None)));
        if let Ok(cfg)=StudioConfig::load(&config) {
            let roots:Vec<_>=cfg.projects.iter().filter_map(|p|p.path.canonicalize().ok()).collect();
            let inventory=SessionHost::inventory(&roots);
            if waiting != inventory.is_err() {
                waiting = inventory.is_err();
                if waiting {
                    tracing::warn!("Runner account unavailable. Retrying silently. Sign in to MAGS on this Mac if the session has expired.");
                } else {
                    tracing::info!("Runner account access restored");
                }
            }
            if let Ok(eligible)=inventory {
                for root in children.keys().filter(|r| !eligible.contains(r)) {
                    let _ = request_return(root);
                }
                for root in eligible {
                    if children.contains_key(&root) {continue}
                    match studio_core::engine::ProjectLease::try_acquire(&root) {
                        Ok(Some(lease))=>drop(lease),
                        _=>continue,
                    }
                    if let Ok(child)=std::process::Command::new(&exe).arg("--mags-worker")
                        .arg(&root).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn(){
                        children.insert(root,child);
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_secs(18));
    }
}
