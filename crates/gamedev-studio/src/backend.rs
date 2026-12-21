//! Bridges the gpui foreground thread and the tokio runtime that hosts the
//! studio engine. UI code never blocks: commands are spawned on tokio and
//! results come back as `StudioEvent`s.

pub mod caps;
pub(crate) mod editor_polls;
pub mod preferences;
pub mod doctor;
pub mod usage;
pub mod update;
pub mod l10n;
pub mod voice;
pub mod deps;
pub mod narrative;
pub mod film;
mod footage;
mod worker_limits;
pub mod music;
pub mod voice_dub;
pub mod systems;
pub mod workspace;
pub(crate) mod reconnect;

use anyhow::{bail, Context, Result};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use studio_core::codex::protocol::{method, AccountState, ModelInfo, WindowsSandboxReadiness, WindowsSandboxSetupMode};
use studio_core::codex::{CodexAppServer, ServerEvent, SpawnOptions};
use studio_core::config::StudioConfig;
use studio_core::engine::Studio;
use studio_core::events::{EventTx, Level, StudioEvent};
use studio_core::unity::{CallOptions, UnityBridge};

#[derive(Clone, Default)]
pub struct CodexStatus {
    pub account: Option<AccountState>,
    pub sandbox: Option<WindowsSandboxReadiness>,
    pub models: Vec<ModelInfo>,
    pub error: Option<String>,
    pub signing_in: bool,
}

pub struct Backend {
    pub rt: tokio::runtime::Runtime,
    pub(crate) editor_polls: editor_polls::EditorPolls,
    pub tx: EventTx,
    pub rx: studio_core::workspace::DesktopEvents,
    pub studio: Mutex<Option<Arc<Studio>>>,
    pub config_path: Option<PathBuf>,
    pub config: Mutex<StudioConfig>,
    pub toolchain_cfg: Mutex<toolchain_manager::ToolchainConfig>,
    pub vault: Arc<toolchain_manager::SecretsVault>,
    pub codex: Mutex<CodexStatus>,
    admin: tokio::sync::Mutex<Option<Arc<CodexAppServer>>>,
    /// One engine per open project (multi-project workspace); `studio` mirrors the active one.
    pub engines: studio_core::workspace::Engines,
    pub(crate) sessions: crate::app::SessionPool,
    /// The workspace daily cap paused every project (so it is announced once).
    pub workspace_capped: std::sync::atomic::AtomicBool,
    open_generation: std::sync::atomic::AtomicU64,
    restore_cancelled: std::sync::atomic::AtomicBool,
    switch_publish: tokio::sync::Mutex<()>,
}

impl Backend {
    pub fn new() -> Result<Arc<Self>> {
        let rt = tokio::runtime::Builder::new_multi_thread().enable_all().thread_name("studio-rt").build()?;
        let (engines, tx, rx) = studio_core::workspace::Engines::for_desktop();
        let config_path = StudioConfig::default_path();
        let config = config_path.as_deref().map(StudioConfig::load).transpose()?.unwrap_or_default();
        let tc_path = toolchain_manager::ToolchainConfig::default_path();
        let toolchain_cfg = tc_path.as_deref().and_then(|p| toolchain_manager::ToolchainConfig::load(p).ok()).unwrap_or_default();
        let backend = Arc::new(Self {
            rt,
            editor_polls: Default::default(),
            engines,
            sessions: Default::default(),
            workspace_capped: Default::default(),
            open_generation: Default::default(),
            restore_cancelled: Default::default(),
            switch_publish: Default::default(),
            tx,
            rx,
            studio: Mutex::new(None),
            config_path,
            config: Mutex::new(config),
            toolchain_cfg: Mutex::new(toolchain_cfg),
            vault: Arc::new(toolchain_manager::SecretsVault::new(vec![])),
            // last model/list answer, so Settings → Models works before Codex is reachable
            codex: Mutex::new(CodexStatus { models: studio_core::models::load_catalog().into_iter().filter(|m| !m.hidden).collect(), ..Default::default() }),
            admin: Default::default(),
        });
        backend.start_workspace_monitor();
        crate::app::SessionPool::start(&backend);
        Ok(backend)
    }

    pub fn studio(&self) -> Option<Arc<Studio>> {
        self.studio.lock().unwrap().clone()
    }

    /// Changes when a project selection starts, including a return to a loaded project.
    pub(crate) fn project_generation(&self) -> u64 {
        self.open_generation.load(std::sync::atomic::Ordering::Acquire)
    }

    pub fn config(&self) -> StudioConfig {
        self.config.lock().unwrap().clone()
    }

    fn persist_locked(&self, current: &mut StudioConfig, cfg: StudioConfig) -> anyhow::Result<()> {
        if let Some(p) = &self.config_path { cfg.save(p)?; }
        for (_, s, _, _) in self.engines.loaded() {
            s.set_config(cfg.clone());
        }
        *current=cfg;
        Ok(())
    }
    pub fn save_config(&self, cfg: StudioConfig) {
        if let Err(e)=self.persist_locked(&mut self.config.lock().unwrap(),cfg){
            self.log(Level::Error,"config",format!("saving config: {e:#}"));
        }
    }

    pub fn save_settings(&self, cfg:StudioConfig, base:&preferences::Values) -> anyhow::Result<()> {
        let mut current=self.config.lock().unwrap();
        anyhow::ensure!(preferences::values(&current)==*base,"Settings changed in Companion. Check the refreshed values and save again.");
        self.persist_locked(&mut current,cfg)
    }

    pub fn log(&self, level: Level, source: &str, msg: impl Into<String>) {
        let _ = self.tx.try_send(StudioEvent::log(level, source, msg));
    }

    /// Run a fallible future on tokio; errors surface in the event log.
    pub fn spawn<F>(self: &Arc<Self>, what: &'static str, fut: F)
    where
        F: Future<Output = Result<()>> + Send + 'static,
    {
        let tx = self.tx.clone();
        self.rt.spawn(async move {
            if let Err(e) = fut.await {
                let _ = tx.send(StudioEvent::log(Level::Error, what, format!("{e:#}"))).await;
            }
        });
    }

    // ------------------------------------------------------------ toolchain

    pub fn scan(&self, project: Option<&Path>) -> toolchain_manager::ToolchainStatus {
        let cfg = self.toolchain_cfg.lock().unwrap().clone();
        toolchain_manager::scan(project, &cfg)
    }

    /// Fill in tool paths the user would otherwise have to type: the Unity
    /// Editor matching the project's `ProjectVersion.txt` (else the newest).
    pub fn auto_configure(&self, status: &toolchain_manager::ToolchainStatus, project: Option<&Path>) {
        let mut cfg = self.config();
        let mut changed = false;
        let wanted = project
            .and_then(|p| std::fs::read_to_string(p.join("ProjectSettings/ProjectVersion.txt")).ok())
            .and_then(|s| s.lines().find_map(|l| l.strip_prefix("m_EditorVersion:").map(|v| v.trim().to_owned())));
        let pick = wanted
            .as_ref()
            .and_then(|w| status.unity_editors.iter().find(|e| &e.version == w))
            .or_else(|| status.unity_editors.first());
        if let Some(e) = pick {
            let current_ok = cfg.unity.editor_path.as_ref().is_some_and(|p| p.is_file());
            let mismatch = wanted.as_ref().is_some_and(|w| &e.version == w && cfg.unity.editor_path.as_ref() != Some(&e.path));
            if !current_ok || mismatch {
                cfg.unity.editor_path = Some(e.path.clone());
                cfg.unity.version = e.version.clone();
                changed = true;
                self.log(Level::Info, "setup", format!("using Unity {} at {}", e.version, e.path.display()));
            }
        }
        if let Some(w) = &wanted {
            if !status.unity_editors.iter().any(|e| &e.version == w) {
                self.log(Level::Warn, "setup", format!("this project was made with Unity {w}, which is not installed — Setup → Unity Editor can install it"));
            }
        }
        if cfg.sculta_path.is_none() {
            if let Some(p) = status.path_of("sculta") {
                cfg.sculta_path = Some(p.to_path_buf());
                changed = true;
            }
        }
        if changed {
            self.save_config(cfg);
        }
    }

    /// Run an install recipe the user confirmed, then rescan.
    pub fn run_install(self: &Arc<Self>, recipe: toolchain_manager::InstallRecipe) {
        let tx = self.tx.clone();
        self.spawn("install", async move {
            let tx2 = tx.clone();
            let sink = toolchain_manager::ProgressSink::new(move |p| {
                let msg = match &p {
                    toolchain_manager::InstallProgress::StepStarted { step, total, description } => format!("[{}/{total}] {description}", step + 1),
                    toolchain_manager::InstallProgress::Output { line, .. } => line.clone(),
                    toolchain_manager::InstallProgress::StepFinished { step, success, message } => {
                        format!("step {} {}{}", step + 1, if *success { "done" } else { "FAILED" }, message.as_ref().map(|m| format!(": {m}")).unwrap_or_default())
                    }
                };
                let _ = tx2.try_send(StudioEvent::log(Level::Info, "install", msg));
            });
            let r = toolchain_manager::install(&recipe, &sink).await;
            let _ = tx.try_send(StudioEvent::SetupChanged);
            match r {
                Ok(_) => {
                    let _ = tx.try_send(StudioEvent::log(Level::Info, "install", format!("{} finished", recipe.title)));
                    let _ = tx.try_send(StudioEvent::Toast { title: "Install finished".into(), body: recipe.title.clone() });
                    Ok(())
                }
                Err(e) => bail!("{} failed: {e:#}", recipe.title),
            }
        });
    }

    // ---------------------------------------------------------------- codex

    /// A project-independent app-server used for sign-in, sandbox setup and the model list.
    async fn admin(&self) -> Result<Arc<CodexAppServer>> {
        let mut g = self.admin.lock().await;
        if let Some(s) = g.as_ref() {
            if s.is_alive() {
                return Ok(s.clone());
            }
        }
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_else(|| PathBuf::from("."));
        let mut opts = SpawnOptions::new(home);
        opts.codex_path = self.config().codex.path.clone();
        // Sign-in, sandbox setup and model discovery do not use asset-provider
        // credentials. Do not hold the admin mutex across a native vault prompt.
        opts.request_timeout = Duration::from_secs(60);
        let s = CodexAppServer::spawn(opts).await.context("starting codex app-server — install the Codex CLI in Setup first")?;
        *g = Some(s.clone());
        Ok(s)
    }

    pub fn refresh_codex(self: &Arc<Self>) {
        let this = self.clone();
        self.rt.spawn(async move {
            let r: Result<()> = async {
                let s = this.admin().await?;
                let account = s.account_state().await?;
                let sandbox = if cfg!(windows) { s.windows_sandbox_readiness().await.ok() } else { None };
                let models = s.models().await.unwrap_or_default();
                if let Err(e) = studio_core::models::save_catalog(&models) {
                    this.log(Level::Debug, "models", format!("model list cache: {e:#}"));
                }
                let mut st = this.codex.lock().unwrap();
                st.account = Some(account);
                st.sandbox = sandbox;
                if !models.is_empty() {
                    st.models = models.into_iter().filter(|m| !m.hidden).collect();
                }
                st.error = None;
                Ok(())
            }
            .await;
            if let Err(e) = r {
                this.codex.lock().unwrap().error = Some(format!("{e:#}"));
            }
            let _ = this.tx.try_send(StudioEvent::SetupChanged);
        });
    }

    /// In-app "Sign in with ChatGPT": opens the browser, waits for completion.
    pub fn codex_sign_in(self: &Arc<Self>) {
        let this = self.clone();
        self.codex.lock().unwrap().signing_in = true;
        self.spawn("sign-in", async move {
            let s = this.admin().await?;
            let mut events = s.subscribe_all();
            let login = s.login_chatgpt().await?;
            let _ = this.tx.try_send(StudioEvent::OpenUrl { url: login.auth_url.clone() });
            this.log(Level::Info, "codex", "browser opened for ChatGPT sign-in — finish it there (waiting up to 10 min)");
            let done = tokio::time::timeout(Duration::from_secs(600), async {
                while let Some(ev) = events.recv().await {
                    if let ServerEvent::Notification { method: m, params } = ev {
                        if m == method::ACCOUNT_LOGIN_COMPLETED {
                            return Some((params["success"].as_bool().unwrap_or(false), params["error"].as_str().map(str::to_owned)));
                        }
                    }
                }
                None
            })
            .await;
            this.codex.lock().unwrap().signing_in = false;
            match done {
                Ok(Some((true, _))) => {
                    this.log(Level::Info, "codex", "signed in with ChatGPT — agents use your subscription");
                    let _ = this.tx.try_send(StudioEvent::Toast { title: "Codex".into(), body: "Signed in with ChatGPT".into() });
                }
                Ok(Some((false, e))) => this.log(Level::Error, "codex", format!("sign-in failed: {}", e.unwrap_or_default())),
                _ => {
                    let _ = s.login_cancel(&login.login_id).await;
                    this.log(Level::Warn, "codex", "sign-in timed out or was cancelled");
                }
            }
            this.refresh_codex();
            Ok(())
        });
    }

    /// One-time Windows sandbox setup Codex needs for workspace-write agents.
    pub fn codex_setup_sandbox(self: &Arc<Self>, elevated: bool) {
        let this = self.clone();
        self.spawn("sandbox", async move {
            let s = this.admin().await?;
            let mut events = s.subscribe_all();
            let mode = if elevated { WindowsSandboxSetupMode::Elevated } else { WindowsSandboxSetupMode::Unelevated };
            s.windows_sandbox_setup(mode, None).await?;
            this.log(Level::Info, "codex", format!("Windows sandbox setup started ({mode:?}) — accept the Windows prompt if one appears"));
            let r = tokio::time::timeout(Duration::from_secs(600), async {
                while let Some(ev) = events.recv().await {
                    if let ServerEvent::Notification { method: m, params } = ev {
                        if m == method::WINDOWS_SANDBOX_SETUP_COMPLETED {
                            return Some((params["success"].as_bool().unwrap_or(false), params["error"].as_str().map(str::to_owned)));
                        }
                    }
                }
                None
            })
            .await;
            match r {
                Ok(Some((true, _))) => this.log(Level::Info, "codex", "Windows sandbox ready"),
                Ok(Some((false, e))) => this.log(Level::Error, "codex", format!("sandbox setup failed: {}", e.unwrap_or_default())),
                _ => this.log(Level::Warn, "codex", "sandbox setup did not report completion"),
            }
            this.refresh_codex();
            Ok(())
        });
    }

    // -------------------------------------------------------------- project

    /// Only the remembered, bound foreground project can retry at launch.
    pub(crate) fn restore_project(self: &Arc<Self>, root: &Path) {
        if !crate::app::SessionHost::bound(root) {
            self.open_project(root);
            return;
        }
        let Some(binding) = crate::app::SessionHost::identity(root) else {
            self.log(Level::Warn, "project", "The saved folder connection is unavailable. Verify the account and folder in Projects.");
            return;
        };
        self.begin_open(root, Some(reconnect::SavedProject { binding, epoch: crate::app::account_epoch() }));
    }

    pub(crate) fn cancel_restore(&self) {
        self.restore_cancelled.store(true, std::sync::atomic::Ordering::Release);
    }

    /// Open (and remember) a project; starts the engine for it.
    pub fn open_project(self: &Arc<Self>, root: &Path) {
        self.cancel_restore();
        self.begin_open(root, None);
    }

    fn begin_open(self: &Arc<Self>, root: &Path, restore: Option<reconnect::SavedProject>) {
        use std::sync::atomic::Ordering;
        let this = self.clone();
        let root = studio_core::config::ProjectPaths::new(root).root;
        let generation = self.open_generation.fetch_add(1, Ordering::AcqRel).wrapping_add(1);
        self.spawn("project", async move {
            if !root.is_dir() {
                bail!("{} does not exist", root.display());
            }
            // Wait outside Engines::activate so opening a different project can supersede
            // this request without closing or pausing the current workspace.
            let mut announced = false;
            let unattended=std::env::args_os().any(|s|s=="--mags-worker");
            let pinned=restore.as_ref().map(|pin| pin.binding.clone())
                .or_else(||crate::app::SessionHost::identity(&root));
            let requested = || this.open_generation.load(Ordering::Acquire) == generation
                && restore.as_ref().is_none_or(|pin| pin.requested(
                    this.restore_cancelled.load(Ordering::Acquire), crate::app::account_epoch()
                ));
            let current = || requested() && restore.as_ref().is_none_or(|pin| pin.matches(
                &root, crate::app::SessionHost::identity(&root), studio_core::config::account_migration_held(&root)
            ));
            let mut takeover=None;
            let mut owner_wait = crate::worker::OwnerWait::default();
            let lease = loop {
                if !current() {
                    if requested() {
                        this.log(Level::Warn, "project", "The saved folder is unavailable or its connection changed. Verify it in Projects.");
                    }
                    return Ok(());
                }
                if restore.is_some() {
                    let Some(lease) = reconnect::acquire(&root, current, || {
                        let path = root.clone();
                        async move {
                            tokio::task::spawn_blocking(move || crate::app::verify_saved_project(&path)).await?
                        }
                    }, |backoff, seconds| {
                        this.log(Level::Warn, "project", format!("Saved project is offline. Retrying in {seconds}s."));
                        async move {
                            while requested() && !backoff.due(std::time::SystemTime::now()) {
                                tokio::time::sleep(Duration::from_secs(1)).await;
                            }
                        }
                    }).await? else {
                        if current() {
                            this.log(Level::Info, "project", "Another session owns the saved project. Follow it from Workspace.");
                        }
                        return Ok(());
                    };
                    break Some(lease);
                }
                if this.engines.get(&root).is_some() { break None; }
                if let Some(lease) = studio_core::engine::ProjectLease::try_acquire(&root)? {
                    break Some(lease);
                }
                if !announced {
                    this.log(Level::Info,"project","Another session owns this project. Verifying this window before requesting a checkpoint.");
                    announced = true;
                    if !unattended {
                        let path=root.clone();
                        tokio::time::timeout(Duration::from_secs(45),tokio::task::spawn_blocking(move||{
                            crate::worker::verify_store(&path)?;
                            crate::app::SessionHost::preflight(&path)
                        })).await???;
                        crate::worker::probe_companion(&root).await?;
                        if this.open_generation.load(Ordering::Acquire)!=generation {return Ok(())}
                        anyhow::ensure!(crate::app::SessionHost::identity(&root)==pinned,"Project binding changed. The current host remains in control.");
                    }
                }
                // A freshly acquired owner can take a moment to publish its
                // identity. Wait for that marker instead of losing a request.
                if !unattended && takeover.is_none() {
                    anyhow::ensure!(crate::app::SessionHost::identity(&root)==pinned,"Project binding changed during transfer.");
                    takeover=crate::worker::request_verified_return(&root)?;
                }
                if !unattended {
                    // A second foreground window and older clients may have
                    // no transfer endpoint. Stop waiting, never break a lease.
                    let acknowledged = takeover.is_some()
                        && crate::worker::pulse(&root).is_some_and(|host| host.draining || host.checkpoint_pending);
                    if !owner_wait.observe(acknowledged, std::time::SystemTime::now()) {
                        bail!("Another MAGS session holds this project. This window stopped waiting. Use the other window or retry from Workspace after it finishes. You can open another project now.");
                    }
                }
                tokio::time::sleep(std::time::Duration::from_secs(1)).await;
                if let Some(request)=takeover.as_ref() {
                    if !request.renew(std::time::SystemTime::now())? {
                        // The previous owner changed or this process slept.
                        // Drop the stale intent before rechecking any new owner.
                        takeover=None;
                        announced=false;
                    }
                }
            };
            if restore.is_none() && crate::app::SessionHost::bound(&root) {
                let path=root.clone();
                tokio::task::spawn_blocking(move||crate::app::SessionHost::preflight(&path)).await?
                    .map_err(|_|anyhow::anyhow!("Sign in with the account connected to this folder, then open it from Projects."))?;
                if this.open_generation.load(Ordering::Acquire)!=generation{return Ok(())}
            }
            drop(takeover);
            anyhow::ensure!(crate::app::SessionHost::identity(&root)==pinned,"Project changed while waiting for control.");
            let status = this.scan(Some(&root));
            // Do not interleave leaving one slot, opening another and publishing
            // the active Studio. Keep lease waits and credential lookup outside.
            let publication = this.switch_publish.lock().await;
            if !current() {return Ok(())}
            // A background worker must not rewrite the UI's selected project,
            // recent folders, or the settings another process just saved.
            if !unattended { this.auto_configure(&status, Some(&root)); }
            let mut cfg = this.config();
            if !unattended {
                cfg.add_project(&root);
                this.save_config(cfg.clone());
            }
            // The workspace keeps one engine per open project; the project being left gets the
            // background policy (keep running / pause / close).
            let mut ws = cfg.workspace.clone();
            if this.engines.active_root().as_deref().is_some_and(crate::app::SessionHost::bound) {
                // Selecting a different view is not a scheduling decision.
                ws.background = studio_core::workspace::BackgroundPolicy::KeepRunning;
            }
            let (open_root, open_cfg) = (root.clone(), cfg.clone());
            if !current() {return Ok(())}
            let (studio, sw) = this.engines.activate(&root, ws.background, ws.max_background, move |tx| async move {
                match lease {
                    Some(lease) => Studio::open_owned(lease, open_cfg, tx).await,
                    None => Studio::open(&open_root, open_cfg, tx).await,
                }
            }).await?;
            // A provider Keychain prompt may stay open indefinitely. Publish the
            // engine before looking up tool secrets so paired sync can start.
            if !sw.reused && pinned.is_some() {studio.set_session_ready(false);}
            *this.studio.lock().unwrap() = Some(studio.clone());
            let _ = this.tx.try_send(StudioEvent::SetupChanged);
            drop(publication);
            let resumed = if sw.reused {
                0
            } else {
                film::interrupt(&studio);
                let vault = this.vault.clone();
                let owner = Arc::downgrade(&studio);
                let ready = warm_providers(Duration::from_secs(2), move || {
                    let names: Vec<_> = toolchain_manager::KNOWN_SECRETS.iter().map(|(n, _)| *n).collect();
                    let env = toolchain_manager::secret_env(&vault, &names);
                    if let Some(owner) = owner.upgrade() {
                        owner.set_secret_env(env.iter().map(|(k,v)| (k.to_owned(), v.to_owned())).collect());
                    }
                }).await;
                if !this.engines.get(&root).is_some_and(|s| Arc::ptr_eq(&s, &studio)) { return Ok(()); }
                if !ready {
                    this.log(Level::Warn, "project", "Optional tool credentials are still locked. Resuming workflows. Tools that need those credentials may require a new session.");
                }
                studio.resume_incomplete()?
            };
            this.log_switch(&sw);
            this.log(Level::Info, "project", if sw.reused { format!("switched to {}", root.display()) } else { format!("opened {} ({resumed} feature(s) resumed)", root.display()) });
            if !root.join(".gamedev-agent/GLOBAL_RULES.md").is_file() {
                this.log(Level::Warn, "project", "this folder is not initialized yet — click Initialize Game Project");
            } else if !studio_core::bootstrap::bundle_committed(&root) {
                this.log(Level::Warn, "project", "studio bundle not committed — click Commit studio bundle so agent worktrees can see it");
            }
            let _ = this.tx.try_send(StudioEvent::SetupChanged);
            // capabilities: skills/rules/packages always; machine installs only with consent
            if let Err(e) = this.bootstrap_capabilities(&root).await {
                this.log(Level::Warn, "capabilities", format!("{e:#}"));
            }
            this.deps_check_if_due(); // weekly dependency check (reads only; Upgrades tab)
            Ok(())
        });
    }

    async fn initialize_inner(self: &Arc<Self>, root: &Path, use_lfs: bool) -> Result<()> {
        let cfg = self.config();
        let r = tokio::task::spawn_blocking({
            let root = root.to_path_buf();
            let cfg = cfg.clone();
            move || studio_core::bootstrap::initialize(&root, &cfg, studio_core::bootstrap::OverwritePolicy::SkipExisting)
        })
        .await??;
        let status = self.scan(Some(root));
        let tc = self.toolchain_cfg.lock().unwrap().clone();
        let ctx = toolchain_manager::ConfigContext::from_status(root, cfg.studio_mcp_exe(), &status, &tc);
        let written = toolchain_manager::write_project_config(root, &ctx)?;
        if use_lfs {
            match studio_core::bootstrap::enable_lfs(root) {
                Ok(n) => self.log(Level::Info, "git", format!("Git LFS enabled for {n} binary pattern(s)")),
                Err(e) => self.log(Level::Warn, "git", format!("Git LFS not enabled: {e:#}")),
            }
        }
        if r.kept_existing_bridge {
            self.log(Level::Warn, "init", "Kept the existing Unity AgentBridge package. Its bundled files differ from this MAGS version.");
        }
        match studio_core::bootstrap::commit_initialized_bundle(root, &r) {
            Ok(Some(c)) => self.log(Level::Info, "git", format!("committed the studio bundle ({}) so agent worktrees include it", &c[..8.min(c.len())])),
            Ok(None) => {}
            Err(e) => self.log(Level::Warn, "git", format!("could not commit the bundle: {e:#}")),
        }
        self.log(
            Level::Info,
            "init",
            format!("initialized: {} written, {} kept, {} merged; codex config at {}", r.written.len(), r.skipped.len(), r.merged.len(), written.display()),
        );
        Ok(())
    }

    /// "Initialize Game Project" on an existing Unity project.
    pub fn initialize_project(self: &Arc<Self>, root: &Path, use_lfs: bool) {
        let this = self.clone();
        let root = root.to_path_buf();
        self.spawn("init", async move {
            this.initialize_inner(&root, use_lfs).await?;
            // New projects start with the recommended capabilities (creating the project is the consent).
            if !studio_core::capabilities::ProjectCapabilities::path(&root).exists() {
                let rec = studio_core::capabilities::ProjectCapabilities::recommended_for_new_project();
                rec.save(&root)?;
                let mut cfg = this.config();
                cfg.capability_consent.extend(rec.enabled().iter().map(|c| c.id.to_owned()));
                this.save_config(cfg);
            }
            this.open_project(&root);
            Ok(())
        });
    }

    /// "New Game Project": create a Unity project in batch mode, add the
    /// recommended packages, install the studio bundle, open the Editor and
    /// run the bridge's `setup_project` (render pipeline, Input System,
    /// folders, Main scene) once it connects. Fully automatic.
    pub fn create_new_project(self: &Arc<Self>, root: PathBuf, pipeline: String, use_lfs: bool, starter: Option<(String, String)>) {
        let this = self.clone();
        self.spawn("new-project", async move {
            let cfg = this.config();
            let unity = cfg.unity.editor_path.clone().filter(|p| p.is_file()).context("install a Unity Editor first (Setup → Unity Editor)")?;
            if root.join("Assets").is_dir() {
                bail!("{} already contains a Unity project — use Initialize instead", root.display());
            }
            std::fs::create_dir_all(&root)?;
            this.log(Level::Info, "new-project", format!("creating Unity project at {} (takes a few minutes)…", root.display()));
            let recipe = toolchain_manager::create_unity_project_recipe(&unity, &root);
            let sink = toolchain_manager::ProgressSink::new({
                let tx = this.tx.clone();
                move |p| {
                    let _ = tx.try_send(StudioEvent::log(Level::Info, "new-project", format!("{p:?}")));
                }
            });
            toolchain_manager::install(&recipe, &sink).await.context("Unity -createProject failed")?;
            let manifest = root.join("Packages/manifest.json");
            if let Ok(text) = std::fs::read_to_string(&manifest) {
                // Versions bundled with this exact Editor win (Unity 6000.7 ships Input System 6.x,
                // Localization 2.x, URP 17.x); registry pins are only a fallback.
                match toolchain_manager::recommended_packages_patch_for_editor(&text, &pipeline, &unity) {
                    Ok(patched) => std::fs::write(&manifest, patched)?,
                    Err(e) => this.log(Level::Warn, "new-project", format!("packages not added: {e:#}")),
                }
            }
            if studio_core::worktree::git(&root, &["rev-parse", "--git-dir"]).is_err() {
                studio_core::worktree::git(&root, &["init", "-q"])?;
            }
            this.initialize_inner(&root, use_lfs).await?;
            this.open_project(&root);
            studio_core::unity_meta::launch_editor(&unity, &root)?;
            this.log(Level::Info, "new-project", "Unity is opening the project; the studio will configure it as soon as the bridge connects");
            let bridge = UnityBridge::new(&root, Some(unity.clone()));
            let deadline = std::time::Instant::now() + Duration::from_secs(1800);
            while !bridge.is_online() {
                if std::time::Instant::now() > deadline {
                    bail!("Unity did not connect within 30 min — open the project manually, then use Setup → Configure Unity project");
                }
                tokio::time::sleep(Duration::from_secs(3)).await;
            }
            this.configure_unity_project(&root, &pipeline).await?;
            let _ = studio_core::bootstrap::commit_bundle(&root);
            if let Some((kit, scene)) = &starter {
                this.install_starter(&root, kit, Some(scene)).await?;
            }
            Ok(())
        });
    }

    /// Run the bridge's `setup_project` against a live Editor.
    /// Copy a deterministic starter kit into `Assets/_Project/Scripts/Starter/` (never overwriting
    /// edited files) and, when `scene` is given and the Editor is connected, wait for the
    /// recompile and build its playable scene through the bridge.
    pub async fn install_starter(&self, root: &Path, kit: &str, scene: Option<&str>) -> Result<()> {
        let rep = studio_core::unity_requests::install_starter_kit(root, kit)?;
        self.log(
            Level::Info,
            "starter",
            format!(
                "{}: {} written, {} unchanged{}",
                rep.kits.join(" + "),
                rep.written.len(),
                rep.unchanged.len(),
                if rep.skipped_modified.is_empty() { String::new() } else { format!(", {} kept (you edited them)", rep.skipped_modified.len()) }
            ),
        );
        if rep.kits.iter().any(|k| k == "multiplayer") {
            // The kit compiles only with Netcode for GameObjects: turn on the capability (skill +
            // Editor-matched packages) so the packages get added before the scene step.
            let mut pc = studio_core::capabilities::ProjectCapabilities::load(root)?;
            if !pc.is_enabled("netcode") {
                pc.set_enabled("netcode", true);
                pc.save(root)?;
                self.log(Level::Info, "starter", "enabled the Multiplayer (netcode) capability for this project");
            }
            self.capability_packages(root, &pc).await?;
        }
        let Some(scene) = scene else { return Ok(()) };
        let bridge = UnityBridge::new(root, self.config().unity.editor_path.clone());
        if !bridge.is_online() {
            self.log(Level::Warn, "starter", "open the project in Unity, then click the scene button again to build the playable scene");
            return Ok(());
        }
        let opts = CallOptions { timeout: Duration::from_secs(600), role: "studio".into(), allow_batch: false };
        let c = bridge.call("compile", serde_json::json!({}), &opts).await?.into_result()?;
        let failed = c.get("succeeded").and_then(|v| v.as_bool()) == Some(false) || c.get("errors").and_then(|v| v.as_array()).is_some_and(|a| !a.is_empty());
        if failed {
            bail!("the project has compile errors after installing the kit — fix them (or ask an agent via Unity → Window → Studio → Fix console errors), then build the scene again: {c}");
        }
        let r = bridge.call("starter_scene", serde_json::json!({ "kit": scene }), &opts).await?.into_result()?;
        self.log(Level::Info, "starter", format!("playable scene ready: {} — press Play in Unity", r.get("scene").and_then(|v| v.as_str()).unwrap_or("?")));
        let _ = self.tx.try_send(StudioEvent::Toast { title: "Starter scene ready".into(), body: "Press Play in Unity to try it.".into() });
        Ok(())
    }

    pub async fn configure_unity_project(&self, root: &Path, pipeline: &str) -> Result<()> {
        let bridge = UnityBridge::new(root, self.config().unity.editor_path.clone());
        let opts = CallOptions { timeout: Duration::from_secs(600), role: "studio".into(), allow_batch: true };
        let r = bridge
            .call("setup_project", serde_json::json!({ "pipeline": pipeline, "inputSystem": true, "createFolders": true, "createMainScene": true }), &opts)
            .await?
            .into_result()?;
        self.log(Level::Info, "unity", format!("project configured: {r}"));
        if r.get("needsRestart").and_then(|v| v.as_bool()).unwrap_or(false) {
            let _ = self.tx.try_send(StudioEvent::Toast { title: "Restart Unity".into(), body: "Input System was enabled — restart the Editor once.".into() });
        }
        if let Some(m) = r.get("missingPackages").and_then(|v| v.as_array()).filter(|a| !a.is_empty()) {
            self.log(Level::Warn, "unity", format!("missing packages (added on next Editor focus via the manifest): {m:?}"));
        }
        Ok(())
    }

    pub fn shutdown(&self) {
        self.open_generation.fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        // Some platforms return from the event loop, even if their native
        // quit callback did not finish. Share its deadline and never restart a poll.
        let closing = self.editor_polls.retire();
        self.rt.block_on(async move {
            let timeout = tokio::time::sleep(closing.remaining());
            closing.finish(timeout).await;
        });
        self.rt.block_on(self.engines.shutdown_all());
        if let Some(a) = self.rt.block_on(self.admin.lock()).take() {
            self.rt.block_on(a.shutdown());
        }
    }
}

// A native credential dialog may never return. The detached reader holds only
// the vault and a weak project handle, so it cannot prevent shutdown or recovery.
async fn warm_providers(wait: Duration, read: impl FnOnce() + Send + 'static) -> bool {
    let (done, ready) = tokio::sync::oneshot::channel();
    if std::thread::Builder::new().name("provider-vault".into()).spawn(move || {
        read();
        let _ = done.send(());
    }).is_err() {
        return false;
    }
    matches!(tokio::time::timeout(wait, ready).await, Ok(Ok(())))
}

#[cfg(test)]
mod provider_startup_tests {
    use super::*;

    #[tokio::test]
    async fn a_locked_vault_cannot_hold_workflow_recovery() {
        let (release, wait) = std::sync::mpsc::channel();
        let (finished, late) = tokio::sync::oneshot::channel();
        let slow = warm_providers(Duration::from_millis(25), move || {
            wait.recv_timeout(Duration::from_secs(5)).unwrap();
            let _ = finished.send(());
        });
        assert!(!tokio::time::timeout(Duration::from_secs(2), slow).await.unwrap());
        release.send(()).unwrap();
        tokio::time::timeout(Duration::from_secs(2), late).await.unwrap().unwrap();
        assert!(warm_providers(Duration::from_secs(2), || {}).await);
    }
}
