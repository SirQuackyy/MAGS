//! Explicit, per-project background operation. A child cannot touch a live
//! engine until its predecessor releases the canonical project lock.
mod adapter;
mod lifecycle;
pub(crate) mod pickup;
use crate::{app::SessionHost, backend::Backend};
pub(crate) use adapter::{companion_env, companion_paths, companion_project, verify as verify_companion};
use anyhow::{Context, Result, ensure};
pub(crate) use lifecycle::{needs_recheck, OwnerWait, Pulse as HostPulse};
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
    let marker = marker(root)?;
    let Ok(token) = std::fs::read(&marker) else {
        return Ok(());
    };
    record_return(&marker, &token, "drain")
}

fn request_checkpoint_return(root: &Path) -> Result<()> {
    let marker = marker(root)?;
    if !marker.try_exists()? {
        return Ok(());
    }
    let owner = pulse(root).context("Wait for the current desktop to report its handoff checkpoint")?;
    record_return(&marker, owner.token.as_bytes(), owner.checkpoint_request()?)
}

fn record_return(marker: &Path, token: &[u8], request: &str) -> Result<()> {
    ensure!(
        token.len() == 64 && token.iter().all(|c| c.is_ascii_hexdigit()),
        "Invalid service identity"
    );
    let target = marker.with_extension(request);
    if std::fs::read(&target).ok().as_deref() == Some(token) {
        return Ok(());
    }
    lifecycle::replace(&target, token)
}

fn binding_hash(root: &Path) -> Result<String> {
    let id = SessionHost::identity(root);
    ensure!(
        id.is_some() || !SessionHost::bound(root),
        "Invalid account binding"
    );
    Ok(hex(&Sha256::digest(serde_json::to_vec(&id)?)))
}

pub(crate) fn background_enabled(root: &Path) -> bool {
    // The account runner's inherited opt-in cannot enroll an offline project.
    if SessionHost::identity(root).is_none(){return false}
    marker(root)
        .and_then(|f| {
            Ok(lifecycle::allowed(
                &f,
                &binding_hash(root)?,
                supervisor_active()
                    && std::fs::read(supervisor_file()?.with_extension("mode"))
                        .is_ok_and(|b| b == b"registered"),
            ))
        })
        .unwrap_or(false)
}

pub(crate) fn pulse(root: &Path) -> Option<lifecycle::Pulse> {
    let paths = ProjectPaths::new(root);
    lifecycle::live_pulse(
        &marker(&paths.root).ok()?,
        &binding_hash(&paths.root).ok()?,
        &paths.studio_dir().join("scheduler.lock"),
        std::time::SystemTime::now(),
    )
}

pub(crate) fn supervisor_active() -> bool {
    supervisor_file()
        .is_ok_and(|path| path.exists() && matches!(lifecycle::exclusive(&path), Ok(None)))
}

fn supervisor_file() -> Result<PathBuf> {
    Ok(studio_core::config::studio_config_dir()
        .context("Missing configuration")?
        .join("host-supervisor.lock"))
}

pub(crate) fn start_supervisor() -> Result<()> {
    if supervisor_active() {
        return Ok(());
    }
    let mut cmd = std::process::Command::new(std::env::current_exe()?);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000200);
    }
    let mut child = cmd
        .arg("--mags-host")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    // Reap a duplicate launcher if an installed supervisor wins the race.
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

pub(crate) fn preference(backend: Arc<Backend>, root: PathBuf, enabled: bool) {
    let b = backend.clone();
    backend.spawn("background", async move {
        let before = binding_hash(&root)?;
        if enabled {
            ensure!(
                SessionHost::bound(&root),
                "Connect a project before enabling background execution."
            );
            preflight(&b, &root).await?;
            probe_companion(&root).await?;
            ensure!(
                before == binding_hash(&root)?,
                "Account changed during verification"
            );
        }
        lifecycle::set_policy(&marker(&root)?, before, enabled)?;
        if enabled {
            start_supervisor()?;
            b.log(
                Level::Info,
                "background",
                "Background execution enabled for this project.",
            );
        } else {
            b.log(
                Level::Info,
                "background",
                "Background execution disabled. The host will finish active operations.",
            );
        }
        let _ =
            b.tx.try_send(studio_core::events::StudioEvent::SetupChanged);
        Ok(())
    });
}

pub(crate) fn request_verified_return(root: &Path) -> Result<Option<lifecycle::Takeover>> {
    let f = marker(root)?;
    if !f.try_exists()? {
        return Ok(None);
    }
    if lifecycle::supports_takeover(&f) {
        return Ok(Some(lifecycle::Takeover::acquire(&f)?));
    }
    // Compatibility with an installed pre-host build.
    request_return(root)?;
    Ok(None)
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
    pub(crate) fn still_drained(&self, b: &Backend) -> bool {
        b.engines.loaded().len() == self.0.len()
            && self.0.iter().all(|s| s.drained() &&
                b.engines.get(&s.paths.root).is_some_and(|current| Arc::ptr_eq(s, &current)))
    }
    pub async fn wait(b: &Backend) -> Result<Self> {
        loop {
            if let Some(guard) = Self::checkpoint(b, || true).await? {
                return Ok(guard);
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
    }

    async fn checkpoint(b: &Backend, continue_waiting: impl Fn() -> bool) -> Result<Option<Self>> {
        let loaded = b.engines.loaded();
        if !continue_waiting() || !loaded.iter().all(|(_, studio, _, _)| studio.checkpoint_ready()) {
            return Ok(None);
        }
        let mut guard = Self(Vec::new(), false);
        for (_, studio, _, _) in loaded {
            if !studio.try_start_checkpoint_drain()? {
                return Ok(None);
            }
            guard.0.push(studio);
        }
        for _ in 0..3 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if !continue_waiting() || !guard.still_drained(b) {
                return Ok(None);
            }
        }
        Ok(Some(guard))
    }

    async fn wait_while(
        b: &Backend,
        mut continue_waiting: impl FnMut() -> bool,
    ) -> Result<Option<Self>> {
        let loaded = b.engines.loaded();
        if !continue_waiting() {
            return Ok(None);
        }
        let mut guard = Self(vec![], false);
        for (_, s, _, _) in loaded {
            s.start_drain()?;
            guard.0.push(s);
        }
        let mut quiet = 0;
        while quiet < 3 {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if !continue_waiting() {
                return Ok(None);
            }
            ensure!(
                b.engines.loaded().len() == guard.0.len()
                    && guard.0.iter().all(|s| b
                        .engines
                        .get(&s.paths.root)
                        .is_some_and(|t| Arc::ptr_eq(s, &t))),
                "Open projects changed during transfer"
            );
            if guard.0.iter().all(|s| s.drained()) {
                quiet += 1
            } else {
                quiet = 0
            }
        }
        Ok(Some(guard))
    }
}
// Keep lease pulses and checkpointing independent of a slow network probe.
// Check ownership on both sides of the await, including explicit returns.
async fn verified_reconnect<F: std::future::Future<Output = Result<()>>>(
    allowed: impl Fn() -> bool,
    probe: impl Fn() -> F,
    interval: Duration,
) {
    loop {
        tokio::time::sleep(interval).await;
        if allowed() && probe().await.is_ok() && allowed() {
            return;
        }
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
        ProjectPaths::new(root)
            .db_path()
            .symlink_metadata()?
            .is_file(),
        "Missing project database"
    );
    let path = root.to_owned();
    tokio::time::timeout(
        Duration::from_secs(45),
        tokio::task::spawn_blocking(move || {
            verify_store(&path)?;
            SessionHost::preflight(&path)
        }),
    )
    .await???;
    Ok(())
}
/// Probe the packaged adapter in an isolated mode. No grant, refresh token or
/// job is passed to it. The old host remains authoritative on every error.
pub(crate) async fn probe_companion(root:&Path)->Result<()>{
    let Some(identity)=SessionHost::identity(root) else {
        ensure!(!SessionHost::bound(root),"Missing project binding"); return Ok(())
    };
    let (node,adapter)=tokio::task::spawn_blocking(||->Result<_>{
        let (node,adapter)=companion_paths(&std::env::current_exe()?)?;
        verify_companion(&node,&adapter)?;
        Ok((node,adapter))
    }).await??;
    let mut child=studio_proc::tokio_command(node).arg(&adapter).arg("--standby").arg(companion_project(root)?)
        .current_dir(adapter.parent().context("Adapter directory")?)
        .env_clear().envs(companion_env()?)
        .env("MAGS_CONFIG_DIR",studio_core::config::studio_config_dir().context("Configuration unavailable")?)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true).spawn()?;
    let mut pipe=child.stdin.take().context("Adapter probe unavailable")?;
    pipe.write_all(&serde_json::to_vec(&identity)?).await?;
    drop(pipe);
    let reply=tokio::time::timeout(Duration::from_secs(12),child.wait_with_output()).await??;
    ensure!(reply.status.success() && reply.stdout.len()<=128 &&
        serde_json::from_slice::<serde_json::Value>(&reply.stdout)?==serde_json::json!({"bridge":2,"readOnly":true,"verified":true})
        && SessionHost::identity(root).as_ref()==Some(&identity),"Companion readiness failed");
    Ok(())
}

/// Read-only comparison through the same signed adapter and account binding
/// used for normal publication. Never acquire the scheduler or start a watcher.
#[cfg(any(target_os = "macos", target_os = "linux", windows))]
async fn verify_activity(root: &Path, identity: &(String, String)) -> Result<serde_json::Value> {
    let (node, adapter) = companion_paths(&std::env::current_exe()?)?;
    verify_companion(&node, &adapter)?;
    let path = root.to_owned();
    let owner = identity.clone();
    let grant = tokio::task::spawn_blocking(move || SessionHost::activity_grant(&path, &owner)).await??;
    let mut child = studio_proc::tokio_command(node)
        .arg(&adapter).arg("--verify-activity").arg(companion_project(root)?)
        .current_dir(adapter.parent().context("Adapter directory")?)
        .env_clear().envs(companion_env()?)
        .env("MAGS_CONFIG_DIR", studio_core::config::studio_config_dir().context("Configuration unavailable")?)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).kill_on_drop(true)
        .spawn()?;
    let mut input = child.stdin.take().context("Activity adapter unavailable")?;
    input.write_all(&serde_json::to_vec(&grant)?).await?;
    drop(input);
    let reply = child.wait_with_output().await?;
    ensure!(reply.status.success() && reply.stdout.len() <= 1024
        && SessionHost::identity(root).as_ref() == Some(identity),
        "Could not verify a stable Companion inventory for this desktop");
    let report: serde_json::Value = serde_json::from_slice(&reply.stdout)?;
    let counts = ["local", "remote", "matched", "changed", "extra", "missing", "running", "pages"];
    ensure!(report.as_object().is_some_and(|map| map.len() == counts.len() + 3)
        && counts.iter().all(|key| report[*key].is_u64())
        && report["verified"].is_boolean() && report["fresh"].is_boolean() && report["legacy"].is_boolean()
        && (report["legacy"] == false || (report["verified"] == false && report["fresh"] == false)),
        "Unexpected activity report");
    Ok(report)
}

pub(crate) fn verify_store(root: &Path) -> Result<()> {
    let path = ProjectPaths::new(root).db_path();
    ensure!(
        path.symlink_metadata()?.is_file(),
        "A verified project database is required"
    );
    let db = studio_core::db::Db::open_read_only(&path)?;
    db.with(|c| {
        // Exercise the exact columns the recovery reader needs. No writes,
        // migrations, schema creation, checkpoints or calls to resume_incomplete.
        c.prepare("SELECT idea_id,task_id,status,attempts FROM tasks LIMIT 0")?;
        c.prepare("SELECT id,gate FROM ideas LIMIT 0")?;
        c.query_row(
            "SELECT count(*) FROM meta WHERE key='service-drain-v2'",
            [],
            |r| r.get::<_, i64>(0),
        )
    })?;
    Ok(())
}

pub(crate) fn accepts_probe(report: &[u8], root: &Path, need_adapter: bool) -> bool {
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(report) else {
        return false;
    };
    let Ok(binding) = binding_hash(root) else {
        return false;
    };
    value["hostProtocol"] == 2
        && value["project"] == hex(&Sha256::digest(root.as_os_str().as_encoded_bytes()))
        && value["binding"] == binding
        && value["database"] == true
        && (!need_adapter || value["companion"] == true)
}

// The CLI argument is canonicalized for the account binding hash. Keep
// both operands in the OS representation here. ProjectPaths deliberately
// removes the verbatim prefix on Windows drive paths for engine use.
fn registered_project(registered: &Path, canonical: &Path) -> bool {
    registered.canonicalize().is_ok_and(|path| path == canonical)
}

pub fn command() -> Result<bool> {
    let mut args = std::env::args_os().skip(1);
    let Some(action) = args.next() else {
        return Ok(false);
    };
    #[cfg(target_os = "macos")]
    if matches!(action.to_str(), Some("--mags-runner" | "--mags-host" |
        "--mags-worker" | "--mags-preflight" | "--mags-account-connect" | "--mags-verify-activity" | "--mags-store-verifier-key")) {
        crate::keychain::unattended()?;
    }
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    if action == "--mags-runner" || action == "--mags-host" {
        ensure!(args.next().is_none());
        return supervise(action == "--mags-runner");
    }
    #[cfg(any(target_os="macos", windows))]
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
    #[cfg(any(windows, target_os = "macos", target_os = "linux"))]
    if action == "--mags-account-connect" {
        let root = PathBuf::from(args.next().context("Project required")?).canonicalize()?;
        let expected = args.next().context("Account required")?;
        let project = args.next().context("Project ID required")?;
        ensure!(args.next().is_none());
        let cfg = studio_core::config::StudioConfig::load(
            &studio_core::config::StudioConfig::default_path().context("Config unavailable")?,
        )?;
        ensure!(
            cfg.projects
                .iter()
                .any(|p| registered_project(&p.path, &root))
        );
        SessionHost::connect(
            &root,
            expected.to_str().context("Invalid account")?,
            project.to_str().context("Invalid project")?,
        )
        .map_err(|_| {
            anyhow::anyhow!(
                "Could not verify account, GitHub, session or project. No scheduler was started."
            )
        })?;
        return Ok(true);
    }
    if action != "--mags-import-decision"
        && action != "--mags-worker"
        && action != "--mags-worker-drain"
        && action != "--mags-preflight"
        && action != "--mags-verify-activity"
    {
        return Ok(false);
    }
    let root = ProjectPaths::new(&PathBuf::from(args.next().context("Project required")?)).root;
    if action == "--mags-worker-drain" {
        // The release CLI leaves the current Companion publisher running
        // until its worker reaches the same quiet gate as an in-app update.
        request_checkpoint_return(&root)?;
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
            .map(|a| {
                a.into_string()
                    .map_err(|_| anyhow::anyhow!("Invalid decision field"))
            })
            .collect::<Result<Vec<_>>>()?;
        let [idea, task, revision, reference, relative, digest] = fields.as_slice() else {
            anyhow::bail!(
                "Expected workflow, task, card hash, reference, evidence path and evidence hash"
            )
        };
        let text = studio_core::db::Db::read_owner_document(&root, relative)?;
        ensure!(
            hex(&Sha256::digest(text.as_bytes())) == *digest && text.contains(reference),
            "Owner document or scope changed"
        );
        let _lease = studio_core::engine::ProjectLease::try_acquire(&root)?
            .context("Project is active. Import only after a safe handoff.")?;
        let dbpath = ProjectPaths::new(&root).db_path();
        ensure!(
            dbpath.symlink_metadata()?.is_file(),
            "Project database unavailable"
        );
        studio_core::db::Db::open(&dbpath)?
            .record_document(idea, task, revision, reference, relative, digest)?;
        return Ok(true);
    }
    let pinned = SessionHost::identity(&root);
    b.rt.block_on(preflight(&b, &root))?;
    b.rt.block_on(probe_companion(&root))
        .context("Checking the Companion connection")?;
    #[cfg(any(target_os = "macos", target_os = "linux", windows))]
    if action == "--mags-verify-activity" {
        ensure!(args.next().is_none(), "Unexpected activity argument");
        let identity = pinned.context("Connect this project before checking activity")?;
        let report = b.rt.block_on(async { tokio::time::timeout(
            Duration::from_secs(90), verify_activity(&root, &identity),
        ).await })??;
        println!("{report}");
        ensure!(report["legacy"] == false,
            "The service returned a legacy preview. Visible rows were compared, but freshness and totals cannot be verified.");
        ensure!(report["verified"] == true, "Companion activity is stale or differs from this project");
        return Ok(true);
    }
    if action == "--mags-preflight" {
        ensure!(args.next().is_none() && SessionHost::identity(&root) == pinned);
        let companion = pinned.is_some();
        println!(
            "{}",
            serde_json::json!({"hostProtocol":2,"project":hex(&Sha256::digest(root.as_os_str().as_encoded_bytes())),
            "binding":binding_hash(&root)?,"database":true,"companion":companion})
        );
        return Ok(true);
    }
    let mode = args.next();
    let supervised = mode
        .as_deref()
        .is_some_and(|v| v == "--supervised" || v == "--inherited");
    ensure!(
        args.next().is_none()
            && (supervised || mode.is_none() || mode.as_deref().is_some_and(|v| v == "--standby")),
        "Invalid worker mode"
    );
    let inherited = mode.as_deref().is_some_and(|v| v == "--inherited");
    if mode.as_deref().is_some_and(|v| v == "--standby") {
        println!("MAGS_WORKER_READY");
        std::io::stdout().flush()?;
        let mut line = String::new();
        std::io::stdin().lock().read_line(&mut line)?;
        // Build 70 sent TRANSFER directly. It has already committed its drain
        // and will exit; still refresh all checks before the new worker starts.
        let legacy = line.trim()=="TRANSFER";
        ensure!(legacy || line.trim()=="RECHECK", "Uncommitted transfer");
        // The first check may now be hours old if Unity was running.
        b.rt.block_on(preflight(&b, &root))?;
        b.rt.block_on(probe_companion(&root))?;
        ensure!(SessionHost::identity(&root)==pinned,"Project changed while draining");
        if !legacy {
            println!("MAGS_WORKER_VERIFIED");
            std::io::stdout().flush()?;
            line.clear();
            std::io::stdin().lock().read_line(&mut line)?;
            ensure!(line.trim() == "TRANSFER", "Uncommitted transfer");
        }
    }
    ensure!(
        SessionHost::identity(&root) == pinned,
        "Project binding changed during handoff"
    );
    let f = marker(&root)?;
    let binding = binding_hash(&root)?;
    ensure!(
        !supervised || (pinned.is_some() && lifecycle::allowed(&f, &binding, inherited) && !lifecycle::reopening(&f)),
        "Background execution was withdrawn"
    );
    let token = hex(&Sha256::digest(format!(
        "{}-{:?}",
        std::process::id(),
        std::time::SystemTime::now()
    )));
    b.open_project(&root);
    let mut reported = None;
    let mut last_pulse = std::time::Instant::now();
    b.rt.block_on(async {
        let mut announced = false;
        let started = std::time::Instant::now();
        let mut verified = started;
        let mut limits_read = started;
        let mut publication_failed=false;
        let mut blocked=false;
        loop {
            // An abandoned handoff or failed engine open must not leave a
            // sleeping process preventing the supervisor from retrying.
            if !announced && started.elapsed() > Duration::from_secs(120) && b.studio().is_none() {
                break;
            }
            b.rx.discard_pending();
            if let Some(owner) = b.studio() {
                b.engines.desktop_events(&owner);
            }
            if limits_read.elapsed() >= Duration::from_secs(6) {
                b.refresh_worker_limits();
                limits_read = std::time::Instant::now();
            }
            if let Some(s) = b.studio() {
                let transfer = || lifecycle::takeover_pending(&f, &token);
                let planned = || transfer() || std::fs::read(f.with_extension("checkpoint-drain"))
                    .ok().as_deref() == Some(token.as_bytes());
                let status = (s.running_count(), b.sessions.connected(&root), s.draining(), planned());
                if !announced && !publication_failed {
                    // A previous process can have left a pulse. Publish the new
                    // generation before its identity becomes eligible for return.
                    let written=lifecycle::write_checkpoint_pulse(&f, &token, &binding, status, std::time::SystemTime::now())
                        .and_then(|()|lifecycle::replace(&f,token.as_bytes()));
                    if written.is_err() {
                        // Never unwind a live engine because the status volume is
                        // full. Stop admissions and allow running work to checkpoint.
                        tracing::warn!("Cannot publish host identity. Draining this project before retry.");
                        s.set_session_ready(false);
                        publication_failed=true;
                    }else{
                        reported=Some(status);
                        last_pulse=std::time::Instant::now();
                        announced = true;
                    }
                }
                if announced && (reported != Some(status) || last_pulse.elapsed() >= Duration::from_secs(6)) {
                    if lifecycle::write_checkpoint_pulse(
                        &f, &token, &binding, status, std::time::SystemTime::now(),
                    )
                    .is_ok()
                    {
                        reported = Some(status);
                        last_pulse = std::time::Instant::now();
                    }
                }
                let permanent = || publication_failed || SessionHost::identity(&root) != pinned
                    || studio_core::config::account_migration_held(&root)
                    || (supervised && !lifecycle::allowed(&f, &binding, inherited))
                    || std::fs::read(f.with_extension("drain")).ok().as_deref()
                        == Some(token.as_bytes());
                // The normal account poller pauses during drain. Only a
                // transient outage may use a separate read-only verification.
                let retiring = permanent();
                if !retiring && b.sessions.connected(&root) && s.session_ready() {
                    verified = std::time::Instant::now();
                }
                let offline = pinned.is_some() && verified.elapsed() >= Duration::from_secs(120);
                if retiring || offline {
                    let waiting = Drain::wait_while(&b, || {
                        b.rx.discard_pending();
            if let Some(owner) = b.studio() {
                b.engines.desktop_events(&owner);
            }
                        if announced && last_pulse.elapsed() >= Duration::from_secs(5) {
                            let _ = lifecycle::write_pulse(
                                &f,
                                &token,
                                &binding,
                                s.running_count(),
                                false,
                                true,
                                std::time::SystemTime::now(),
                            );
                            last_pulse = std::time::Instant::now();
                        }
                        retiring || permanent() || offline
                    });
                    let drain = if offline && !retiring {
                        let reconnect = verified_reconnect(
                            || !permanent() && !transfer(),
                            || preflight(&b, &root),
                            Duration::from_secs(12),
                        );
                        tokio::select! {
                            biased;
                            result = waiting => result,
                            () = reconnect => {
                                // Drop the uncommitted drain guard. Ordinary
                                // session checks still gate all new admissions.
                                verified = std::time::Instant::now();
                                Ok(None)
                            }
                        }
                    } else { waiting.await };
                    match drain {
                        Ok(Some(gate))=>{gate.commit();break;}
                        Ok(None)=>{blocked=false;}
                        Err(_)=>{
                            // A busy or full SQLite volume can refuse the
                            // phase marker. Never exit an active project.
                            if !blocked {
                                tracing::warn!("Host checkpoint deferred. Retaining the project lock and retrying.");
                            }
                            blocked=true;
                            if retiring {s.set_session_ready(false);}
                        }
                    }
                } else if status.3 {
                    match Drain::checkpoint(&b, planned).await {
                        Ok(Some(gate)) => { gate.commit(); break; }
                        Ok(None) => {}
                        Err(_) if !blocked => {
                            tracing::warn!("Planned handoff deferred. Retaining the active desktop publisher.");
                            blocked = true;
                        }
                        Err(_) => {}
                    }
                }
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        Ok::<_, anyhow::Error>(())
    })?;
    if std::fs::read(&f).ok().as_deref() == Some(token.as_bytes()) {
        let _ = std::fs::remove_file(&f);
        let _ = std::fs::remove_file(f.with_extension("drain"));
        let _ = std::fs::remove_file(f.with_extension("checkpoint-drain"));
        let _ = std::fs::remove_file(f.with_extension("pulse"));
    }
    b.shutdown();
    Ok(true)
}
static FOREGROUND: lifecycle::Foreground = lifecycle::Foreground::new();

/// An ordinary quit and a close during preflight must both let active work
/// checkpoint. A transfer in progress already owns its drain. Wait for that
/// decision before taking over a failed or cancelled drain.
pub(crate) fn finish_ui(backend: &Arc<Backend>) {
    let manual = FOREGROUND.begin_exit();
    if manual.is_some() {
        backend.rt.block_on(async {
            while FOREGROUND.pending() {
                backend.rx.discard_pending();
            if let Some(owner) = backend.studio() {
                backend.engines.desktop_events(&owner);
            }
                tokio::time::sleep(Duration::from_millis(100)).await;
            }
        });
    }
    let mut supervise = false;
    let selected: Vec<_> = backend
        .engines
        .loaded()
        .into_iter()
        .filter_map(|(root, s, _, _)| {
            let enabled = background_enabled(&root);
            supervise |= enabled;
            (enabled || s.draining() || manual.as_ref() == Some(&root)).then_some(s)
        })
        .collect();
    if selected.is_empty() {
        return;
    }
    if supervise {
        if let Err(e) = start_supervisor() {
            tracing::warn!("Could not start background supervisor: {e}");
        }
    }
    backend.rt.block_on(async {
        let mut quiet = 0;
        while quiet < 3 {
            backend.rx.discard_pending();
            if let Some(owner) = backend.studio() {
                backend.engines.desktop_events(&owner);
            }
            let mut ready = true;
            for s in &selected {
                if !s.draining() && s.start_drain().is_err() {
                    // Retry an unavailable SQLite phase marker without letting
                    // the engine admit more work while the window is gone.
                    s.set_session_ready(false);
                    ready = false;
                }
                ready &= s.drained();
            }
            quiet = if ready { quiet + 1 } else { 0 };
            if quiet < 3 {
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    });
}

pub fn handoff(backend: Arc<Backend>) -> tokio::sync::oneshot::Receiver<bool> {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let Some(s) = backend.studio() else {
        backend.log(Level::Warn, "background", "Open a project first.");
        let _ = tx.send(false);
        return rx;
    };
    let Some(reservation) = FOREGROUND.reserve(&s.paths.root) else {
        backend.log(Level::Info, "background", "A transfer or shutdown is already underway.");
        let _ = tx.send(false);
        return rx;
    };
    let b = backend.clone();
    backend.spawn("background", async move {
        let _reservation = reservation;
        ensure!(b.engines.loaded().len() == 1 && b.studio().is_some_and(|o| Arc::ptr_eq(&o, &s)),
                "Open project changed or another project was opened");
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
        // Do not freeze new admissions for a long Unity run if the candidate
        // died, the window abandoned the request, or another project took over.
        let gate = Drain::wait_while(&b, || {
            (!tx.is_closed() || FOREGROUND.exiting())
                && child.try_wait().is_ok_and(|status| status.is_none())
                && b.engines.loaded().len() == 1
                && b.studio().is_some_and(|o| Arc::ptr_eq(&o, &s))
        }).await?.context("Background transfer cancelled. The desktop is resuming.")?;
        ensure!(
            b.studio().is_some_and(|o| Arc::ptr_eq(&o, &s)) && child.try_wait()?.is_none(),
            "Worker or open project changed"
        );
        let mut pipe=child.stdin.take().context("Worker closed its handoff pipe")?;
        pipe.write_all(b"RECHECK\n").await?;
        let verified=tokio::time::timeout(Duration::from_secs(75),lines.next_line()).await??;
        ensure!(verified.as_deref()==Some("MAGS_WORKER_VERIFIED")
            && (!tx.is_closed() || FOREGROUND.exiting())
            && b.studio().is_some_and(|o|Arc::ptr_eq(&o,&s)) && b.engines.loaded().len()==1
            && s.drained() && child.try_wait()?.is_none(),
            "Worker could not renew its credentials. The desktop is resuming.");
        pipe.write_all(b"TRANSFER\n").await?;
        if tx.send(true).is_err() && !FOREGROUND.exiting() {
            // The initiating window disappeared while the pipe write was
            // pending. This exact standby child cannot own the project while
            // gate holds the old Studio. Revoke it before rolling the gate back.
            let _ = child.start_kill();
            anyhow::bail!("Background transfer lost its window. The desktop is resuming.");
        }
        gate.commit();
        Ok(())
    });
    rx
}

/// One process per registered, verified checkout. The OS scheduler lease
/// remains authoritative through GUI handoffs, retries and supervisor restarts.
#[cfg(any(windows, target_os = "linux", target_os = "macos"))]
fn supervise(inherited: bool) -> Result<bool> {
    use std::collections::HashMap;
    use studio_core::config::StudioConfig;
    let config = StudioConfig::default_path().context("configuration unavailable")?;
    let exe = std::env::current_exe()?;
    std::fs::create_dir_all(config.parent().context("Missing config folder")?)?;
    let Some(_supervisor) = lifecycle::exclusive(&supervisor_file()?)? else {
        return Ok(true);
    };
    lifecycle::replace(
        &supervisor_file()?.with_extension("mode"),
        if inherited {
            b"registered"
        } else {
            b"selected"
        },
    )?;
    let mut children = HashMap::<PathBuf, std::process::Child>::new();
    let mut account_error = None;
    loop {
        children.retain(|_, child| matches!(child.try_wait(), Ok(None)));
        if let Ok(cfg) = StudioConfig::load(&config) {
            let roots: Vec<_> = cfg
                .projects
                .iter()
                .filter_map(|p| p.path.canonicalize().ok())
                // Use the same normalized root as the UI for policy, pulse
                // and project locks. Windows drive paths lose the verbatim prefix.
                .map(|path| ProjectPaths::new(path).root)
                .collect();
            let roots: Vec<_> = roots
                .into_iter()
                .filter(|r| {
                    marker(r)
                        .and_then(|f| Ok(lifecycle::allowed(&f, &binding_hash(r)?, inherited)))
                        .unwrap_or(false)
                })
                .collect();
            if !inherited && roots.is_empty() && children.is_empty() {
                return Ok(true);
            }
            let inventory=SessionHost::inventory(&roots);
            let issue = inventory.as_ref().err().map(|err| {
                if SessionHost::requires_sign_in(err) {
                    "Saved sign-in rejected. Sign in to MAGS on this desktop to reconnect the runner."
                } else {
                    "Runner account unavailable. Retrying automatically."
                }
            });
            if account_error != issue {
                account_error = issue;
                match issue {
                    Some(message) => tracing::warn!("{message}"),
                    None => tracing::info!("Runner account access restored"),
                }
            }
            if let Ok(eligible)=inventory {
                for root in children.keys().filter(|r| !eligible.contains(r)) {
                    let _ = request_return(root);
                }
                for root in eligible {
                    if children.contains_key(&root)
                        || marker(&root).map_or(true, |f| lifecycle::reopening(&f))
                    {
                        continue;
                    }
                    match studio_core::engine::ProjectLease::try_acquire(&root) {
                        Ok(Some(lease)) => drop(lease),
                        _ => continue,
                    }
                    if let Ok(child) = std::process::Command::new(&exe)
                        .arg("--mags-worker")
                        .arg(&root)
                        .arg(if inherited {
                            "--inherited"
                        } else {
                            "--supervised"
                        })
                        .stdin(Stdio::null())
                        .stdout(Stdio::null())
                        .stderr(Stdio::null())
                        .spawn()
                    {
                        children.insert(root, child);
                    }
                }
            }
        }
        std::thread::sleep(Duration::from_secs(18));
    }
}

#[cfg(test)]
mod standby_tests {
    use super::*;
    #[tokio::test]
    async fn only_a_current_reconnect_can_abort_a_transient_drain() {
        use std::cell::Cell;
        let allowed = Cell::new(true);
        let probes = Cell::new(0);
        let recovery = verified_reconnect(
            || allowed.get(),
            || async {
                let n = probes.get() + 1;
                probes.set(n);
                if n == 1 { anyhow::bail!("temporary outage"); }
                if n == 2 { allowed.set(false); }
                Ok(())
            },
            Duration::from_millis(1),
        );
        tokio::pin!(recovery);
        tokio::select! {
            () = &mut recovery => panic!("transfer won while the network call was pending"),
            () = async { while allowed.get() { tokio::task::yield_now().await; } } => {}
            () = tokio::time::sleep(Duration::from_secs(2)) => panic!("reconnect probe stalled"),
        }
        assert!(tokio::time::timeout(Duration::from_millis(15), &mut recovery).await.is_err());
        assert_eq!(probes.get(), 2);
        allowed.set(true);
        tokio::time::timeout(Duration::from_secs(2), recovery).await.unwrap();
        assert_eq!(probes.get(), 3);
    }

    #[test]
    fn connect_matches_the_canonical_binding_without_confusing_projects() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let root = folder.path().join("game A");
        std::fs::create_dir(&root)?;
        let binding = root.canonicalize()?;
        let engine = ProjectPaths::new(&root).root;
        assert!(registered_project(&engine, &binding));
        assert!(registered_project(&binding, &binding));
        assert!(!registered_project(folder.path(), &binding));
        assert!(!registered_project(&root.join("missing"), &binding));
        Ok(())
    }

    #[test]
    fn failed_standby_cannot_release_owner_or_create_a_database() {
        let project = tempfile::tempdir().unwrap();
        let root = project.path().canonicalize().unwrap();
        let db = ProjectPaths::new(&root).db_path();
        assert!(verify_store(&root).is_err());
        assert!(!db.exists());
        let _owner = studio_core::engine::ProjectLease::try_acquire(&root)
            .unwrap()
            .unwrap();
        let store = studio_core::db::Db::open(&db).unwrap();
        store.meta_set("durable-receipt", "approved-id").unwrap();
        verify_store(&root).unwrap();
        let binding = binding_hash(&root).unwrap();
        let sample = serde_json::json!({"hostProtocol":2,"project":hex(&Sha256::digest(root.as_os_str().as_encoded_bytes())),
            "binding":binding,"database":true,"companion":false});
        assert!(!accepts_probe(b"{}", &root, false));
        assert!(!accepts_probe(sample.to_string().as_bytes(), &root, true));
        assert!(accepts_probe(sample.to_string().as_bytes(), &root, false));
        assert!(
            studio_core::engine::ProjectLease::try_acquire(&root)
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store.meta_get("durable-receipt").unwrap().as_deref(),
            Some("approved-id")
        );
    }
}
