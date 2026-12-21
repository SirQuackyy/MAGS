//! Client for the `com.studio.agentbridge` Editor mailbox
//! (`docs/agentbridge-protocol.md`), with a batch-mode fallback and the
//! one-click Windows player build.

use anyhow::{anyhow, bail, ensure, Context, Result};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod timeline;
use crate::editor_session::diagnostics::{self,receipt};

pub const PROTOCOL: u32 = 1;
pub const HEARTBEAT_FRESH_MS: i64 = 5_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Heartbeat {
    #[serde(default)]
    pub protocol: u32,
    #[serde(default)]
    pub unity_version: String,
    #[serde(default)]
    pub project_path: String,
    #[serde(default)]
    pub pid: u32,
    #[serde(default)]
    pub is_playing: bool,
    #[serde(default)]
    pub is_compiling: bool,
    #[serde(default)]
    pub is_updating: bool,
    #[serde(default)]
    pub busy_job_id: Option<String>,
    /// `com.studio.agentbridge` version running in the Editor (0.2.0+).
    #[serde(default)]
    pub bridge_version: Option<String>,
    /// Version of the opt-in Timeline camera position curve contract.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub camera_interpolation: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cutscene_provenance: Option<u32>,
    pub utc_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct BridgeResponse {
    #[serde(default)]
    pub protocol: u32,
    pub id: String,
    pub ok: bool,
    #[serde(default)]
    pub result: Value,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub logs: Vec<String>,
    #[serde(default)]
    pub duration_ms: u64,
}

impl BridgeResponse {
    pub fn into_result(self) -> Result<Value> {
        if self.ok {
            Ok(self.result)
        } else {
            Err(anyhow!(
                "unity bridge error: {}{}",
                self.error.unwrap_or_else(|| "unknown".into()),
                if self.logs.is_empty() { String::new() } else { format!("\nlogs:\n{}", self.logs.join("\n")) }
            ))
        }
    }
}

#[derive(Debug, Clone)]
pub struct CallOptions {
    pub timeout: Duration,
    pub role: String,
    /// Launch `Unity.exe -batchmode` if no Editor heartbeat is fresh.
    pub allow_batch: bool,
}

impl Default for CallOptions {
    fn default() -> Self {
        Self { timeout: Duration::from_secs(60), role: "studio".into(), allow_batch: true }
    }
}

#[derive(Debug, Clone)]
pub struct UnityBridge {
    pub project: PathBuf,
    pub unity_exe: Option<PathBuf>,
    /// Optional external eval CLI template, e.g. `["unity", "command", "eval", "{code}"]`.
    pub eval_cli: Option<Vec<String>>,
}

fn now_ms() -> i64 {
    crate::db::now_ms()
}

pub(crate) fn atomic_write(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)?;
    Ok(())
}

/// On a case-insensitive Mac, a PATH lookup for Unity may select the
/// unrelated Homebrew unity CLI. Resolve the Editor bundle for this project.
#[cfg(any(target_os = "macos", test))]
fn mac_editor(project: &Path, configured: Option<PathBuf>, hubs: &[PathBuf], validate: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    let mut checked = Vec::new();
    let mut usable = |exe: &Path| {
        if checked.iter().any(|seen: &PathBuf| seen == exe) { return false; }
        checked.push(exe.to_owned());
        exe.is_file() && exe.ancestors().nth(2).is_some_and(|c| c.join("Info.plist").is_file()) && validate(exe)
    };
    // An explicit non-bundle command may be a custom launcher. Do not
    // reinterpret it as a Hub install or silently replace a pinned upgrade.
    let mut roots = hubs.to_vec();
    if let Some(p) = configured {
        let exe = if p.extension().is_some_and(|x| x == "app") { p.join("Contents/MacOS/Unity") } else { p };
        if !exe.ends_with("Contents/MacOS/Unity") { return Some(exe); }
        if usable(&exe) { return Some(exe); }
        if crate::upgrade::editor_override(project).is_some() { return None; }
        if let Some(root) = exe.ancestors().nth(5).filter(|r| r.ends_with("Hub/Editor")) {
            roots.insert(0, root.to_owned());
        }
    }
    let text = std::fs::read_to_string(project.join("ProjectSettings/ProjectVersion.txt")).ok()?;
    let version = text.lines().find_map(|l| l.strip_prefix("m_EditorVersion:").map(str::trim))?;
    if !version.starts_with(|c: char| c.is_ascii_digit()) || !version.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'.') {
        return None;
    }
    let suffix = if cfg!(target_arch = "aarch64") { "-arm64" } else { "-x86_64" };
    for hub in roots {
        for name in [format!("{version}{suffix}"), version.to_owned()] {
            let exe = hub.join(name).join("Unity.app/Contents/MacOS/Unity");
            if usable(&exe) { return Some(exe); }
        }
    }
    None
}

#[cfg(target_os = "macos")]
fn mac_hubs() -> Vec<PathBuf> {
    let mut hubs = vec![PathBuf::from("/Applications/Unity/Hub/Editor")];
    if let Some(home) = std::env::var_os("HOME") { hubs.push(PathBuf::from(home).join("Applications/Unity/Hub/Editor")); }
    hubs
}

// Several review and scheduler paths can verify the same large Editor at
// once. Share only an in-flight operation. No completed signature is cached.
#[cfg(any(target_os = "macos",test))]
fn pending_editor_check(exe: &Path) -> std::sync::Arc<std::sync::OnceLock<bool>> {
    use std::sync::{Arc,LazyLock,OnceLock,Weak};
    use std::collections::HashMap;
    type Checks=HashMap<PathBuf,Weak<OnceLock<bool>>>;
    static CHECKS:LazyLock<parking_lot::Mutex<Checks>>=LazyLock::new(Default::default);
    let mut checks=CHECKS.lock();
    if let Some(check)=checks.get(exe).and_then(Weak::upgrade) {
        if check.get().is_none() { return check; }
    }
    checks.retain(|_,v|v.strong_count()!=0);
    let check=Arc::new(OnceLock::new());
    checks.insert(exe.to_owned(),Arc::downgrade(&check));
    check
}

#[cfg(target_os = "macos")]
fn signed_editor(exe: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let Some(app) = exe.ancestors().nth(3) else { return false };
    if !app.is_absolute() || !exe.metadata().is_ok_and(|m| m.permissions().mode() & 0o111 != 0) { return false; }
    use std::os::unix::fs::MetadataExt;
    let identity = || exe.metadata().ok().map(|m| (m.dev(), m.ino(), m.len(), m.ctime(), m.ctime_nsec()));
    let Some(before)=identity() else {return false};
    let check=pending_editor_check(exe);
    let valid = *check.get_or_init(|| std::process::Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict"]).arg(app).output().is_ok_and(|o| o.status.success())
        && identity()==Some(before)) && identity()==Some(before);
    if !valid { tracing::warn!("Skipping Unity bundle that failed code signature verification: {}", app.display()); }
    valid
}

// Independent worktrees have separate project locks but compete for the same
// physical memory. Share a kernel lock across the Studio and its MCP processes.
#[derive(Debug)]
pub(crate) struct BatchSlot(std::fs::File);
impl Drop for BatchSlot {
    fn drop(&mut self) {
        // A descriptor duplicated during a concurrent fork can outlive this
        // scope. Release the lock when the owning verification finishes.
        if let Err(error) = self.0.unlock() {
            tracing::warn!("Could not release the Unity batch slot: {error}");
        }
    }
}

mod batch_queue;
pub use batch_queue::observe_batch_wait;
pub(crate) use batch_queue::wait_budget as batch_wait_budget;
async fn batch_slot(path: &Path, wait: Duration) -> Result<BatchSlot> {
    batch_queue::slot(path, wait).await
}

pub(crate) async fn verification_slot() -> Result<BatchSlot> {
    let dir=crate::config::studio_data_dir().unwrap_or_else(std::env::temp_dir);
    std::fs::create_dir_all(&dir)?;
    batch_slot(&dir.join("unity-batch.lock"),Duration::MAX).await
}
pub(crate) fn batch_available() -> Result<bool> {
    let dir=crate::config::studio_data_dir().unwrap_or_else(std::env::temp_dir);
    std::fs::create_dir_all(&dir)?;
    batch_queue::available(&dir.join("unity-batch.lock"))
}

mod shutdown;
mod verification;
mod workers;
pub(crate) mod prewarm;

struct PendingRequest(PathBuf);
impl Drop for PendingRequest {
    fn drop(&mut self) { let _ = std::fs::remove_file(&self.0); }
}

fn killed(status: std::process::ExitStatus) -> bool {
    #[cfg(unix)]
    { use std::os::unix::process::ExitStatusExt; status.signal() == Some(9) }
    #[cfg(not(unix))]
    { let _ = status; false }
}

impl UnityBridge {
    pub fn new(project: impl Into<PathBuf>, unity_exe: Option<PathBuf>) -> Self {
        let project = project.into();
        // A Unity-upgrade worktree pins its target Editor (`upgrade::EDITOR_OVERRIDE_FILE`).
        let unity_exe = crate::upgrade::editor_override(&project).or(unity_exe);
        #[cfg(target_os = "macos")]
        let unity_exe = mac_editor(&project, unity_exe, &mac_hubs(), |_| true);
        Self { project, unity_exe, eval_cli: None }
    }

    // Defer codesign until launch. Heartbeat polling and mailbox-only calls
    // must never spawn an external validation process every frame.
    pub(crate) fn launch_executable(&self) -> Result<PathBuf> {
        #[cfg(target_os = "macos")]
        {
            let configured = crate::upgrade::editor_override(&self.project).or_else(|| self.unity_exe.clone());
            let exe = mac_editor(&self.project, configured, &mac_hubs(), signed_editor)
                .context("No valid Unity Editor bundle for this project. Check Contents/Info.plist and the app signature. Select the intact matching Editor in Settings or repair it with Unity Hub.")?;
            if self.unity_exe.as_ref() != Some(&exe) {
                tracing::warn!("Using a verified Unity Editor instead of an invalid installation: {}", exe.display());
            }
            Ok(exe)
        }
        #[cfg(not(target_os = "macos"))]
        self.unity_exe.clone().or_else(|| studio_proc::Tool::Unity.resolve(None)).context("Unity Editor not configured. Set the Unity path in Settings.")
    }

    pub fn mailbox(&self) -> PathBuf {
        self.project.join("Library").join("AgentBridge")
    }

    pub fn heartbeat(&self) -> Option<Heartbeat> {
        let s = std::fs::read_to_string(self.mailbox().join("heartbeat.json")).ok()?;
        serde_json::from_str(&s).ok()
    }

    pub(crate) fn require_camera_interpolation(&self) -> Result<()> {
        let h = self.heartbeat().context("Open this project in Unity to build Linear or Hold camera keys.")?;
        if h.camera_interpolation != Some(1) {
            bail!("Linear and Hold need an updated AgentBridge with Timeline in Unity. Your saved keys are unchanged.");
        }
        self.require_ready_timeline(&h)
    }

    fn require_ready_timeline(&self, h: &Heartbeat) -> Result<()> {
        if h.protocol != PROTOCOL || h.pid == 0 || !Path::new(&h.project_path).is_absolute()
            || !(0..HEARTBEAT_FRESH_MS).contains(&now_ms().saturating_sub(h.utc_ms))
            || h.is_compiling || h.is_updating || h.is_playing || h.busy_job_id.is_some()
            || !self.project.canonicalize().is_ok_and(|expected|
                Path::new(&h.project_path).canonicalize().is_ok_and(|actual| actual == expected))
        {
            bail!("Wait for this project's attached Unity Editor to be ready in Edit Mode before using this Timeline.");
        }
        Ok(())
    }

    fn custom_camera_curves(command: &str, args: &Value) -> bool {
        command == "cutscene_build_curves" || (command == "cutscene_build"
            && args.pointer("/plan/shots").and_then(Value::as_array).is_some_and(|shots| {
                shots.iter().any(|s| s.get("cameraInterpolation").is_some_and(|mode| mode != "auto"))
            }))
    }

    pub fn is_online(&self) -> bool {
        self.heartbeat().is_some_and(|h| (-1_000..HEARTBEAT_FRESH_MS).contains(&now_ms().saturating_sub(h.utc_ms)))
    }

    /// Heartbeat older than "fresh" but younger than 2 minutes, or an exclusive job running.
    pub fn is_busy(&self) -> bool {
        self.heartbeat()
            .map(|h| {
                let age = now_ms().saturating_sub(h.utc_ms);
                age >= HEARTBEAT_FRESH_MS && (age < 120_000 || h.busy_job_id.is_some() && age < 3_600_000)
            })
            .unwrap_or(false)
    }

    pub fn package_installed(&self) -> bool {
        self.project.join("Packages/com.studio.agentbridge/package.json").is_file()
    }

    pub(crate) fn request_json(id: &str, command: &str, args: &Value, opts: &CallOptions) -> Value {
        json!({
            "protocol": PROTOCOL,
            "id": id,
            "command": command,
            "args": args,
            "timeoutMs": opts.timeout.as_millis() as u64,
            "role": opts.role,
            "createdUtcMs": now_ms(),
        })
    }

    /// Execute a `[CliCommand]` in the live Editor, falling back to batch mode.
    pub async fn call(&self, command: &str, args: Value, opts: &CallOptions) -> Result<BridgeResponse> {
        if Self::custom_camera_curves(command, &args) {
            self.require_camera_interpolation()?;
            return self.call_live(command, args, opts).await;
        }
        if command == "screenshot" && args.get("captures").is_some() {
            if !opts.allow_batch || args["view"] != "camera" || !args["scenePath"].as_str().is_some_and(|p| !p.trim().is_empty())
                || self.is_online() || self.is_busy() || prewarm::starting(&self.project)
                || self.project.join("Temp/UnityLockfile").exists() {
                bail!("Capture sequences require a saved camera scene in an idle, batch-enabled worktree.");
            }
            return self.call_batch_graphics(command, args, opts).await;
        }
        if self.is_online() {
            return self.call_live(command, args, opts).await;
        }
        // A recent-but-stale heartbeat means the Editor is alive but busy (domain
        // reload, build, play-mode entry): the project is locked, so batch mode
        // would fail. Wait for the Editor to come back instead.
        if self.is_busy() {
            let deadline = Instant::now() + Duration::from_secs(120).min(opts.timeout.max(Duration::from_secs(30)));
            while Instant::now() < deadline {
                if self.is_online() {
                    return self.call_live(command, args, opts).await;
                }
                // A stopped Editor will never refresh its heartbeat. Re-evaluate
                // instead of unconditionally returning "busy" at the deadline.
                if !self.is_busy() { break; }
                tokio::time::sleep(Duration::from_millis(250)).await;
            }
            if self.is_online() { return self.call_live(command, args, opts).await; }
            if self.is_busy() || self.project.join("Temp/UnityLockfile").exists() {
                bail!("Unity Editor is busy or the worktree is locked. Wait for this Editor to finish importing.");
            }
        }
        if prewarm::starting(&self.project){
            bail!("The licensed Unity worker is starting for this checkout. Wait for AgentBridge to connect.");
        }
        if opts.allow_batch {
            if command == "screenshot" {
                if args["view"] == "scene" {
                    bail!("The Scene view needs an open Unity Editor. Use view=camera with scenePath to capture a saved scene.");
                }
                if !args["scenePath"].as_str().is_some_and(|p| !p.trim().is_empty()) {
                    bail!("No live Unity Editor. Supply scenePath (Assets/...unity) and optionally cameraPath for a batch screenshot.");
                }
                // The launch budget already includes an extra ten minutes for import.
                return self.call_batch_graphics(command, args, opts).await;
            }
            return self.call_batch(command, args, opts).await;
        }
        bail!(
            "Unity Editor is not running for {} (no fresh Library/AgentBridge/heartbeat.json) and batch mode is disabled",
            self.project.display()
        )
    }

    pub async fn call_live(&self, command: &str, args: Value, opts: &CallOptions) -> Result<BridgeResponse> {
        self.call_live_checked(command, args, opts, || Ok(())).await
    }

    /// Run the final source check after any lease wait and before publication.
    pub(crate) async fn call_live_checked<F: FnOnce() -> Result<()> + Send>(&self,
        command: &str, args: Value, opts: &CallOptions, check: F) -> Result<BridgeResponse> {
        self.send_live(command, args, opts, check, false).await
    }

    /// Send a desktop action to the attached Editor without a batch fallback.
    /// Writes use the same receipt barrier across all desktop panels, even
    /// when the caller has no connection-history subscriber.
    pub async fn call_interactive(&self, command: &str, args: Value, opts: &CallOptions) -> Result<BridgeResponse> {
        self.send_live(command, args, opts, || Ok(()), true).await
    }

    async fn send_live<F: FnOnce() -> Result<()> + Send>(&self,
        command: &str, args: Value, opts: &CallOptions, check: F, interactive: bool) -> Result<BridgeResponse> {
        let lease=workers::WarmLease::reserve(self,command,opts.timeout).await?;
        let mb = self.mailbox();
        let inbox = mb.join("inbox");
        let outbox = mb.join("outbox");
        std::fs::create_dir_all(&inbox)?;
        std::fs::create_dir_all(&outbox)?;
        let id = uuid::Uuid::now_v7().to_string();
        // Recheck after any lease wait. A downgraded Editor consuming a queued
        // request cannot silently rebuild these keys as automatic tangents.
        let command = if Self::custom_camera_curves(command, &args) {
            self.require_camera_interpolation()?;
            "cutscene_build_curves"
        } else {
            command
        };
        let command = timeline::command(command, &args)?;
        if timeline::verified(command) {
            self.require_timeline_proof()?;
        }
        let bytes = serde_json::to_vec(&Self::request_json(&id, command, &args, opts))?;
        check()?;
        let ticket = if interactive {
            receipt::Ticket::begin(&mb, command, &args, &id)?
        } else {
            None
        };
        let pending=inbox.join(format!("{id}.json"));
        if let Err(error)=atomic_write(&pending, &bytes) {
            if let Some(ticket)=ticket { ticket.finish()?; }
            return Err(error);
        }
        diagnostics::published(&id);
        let mut claimed=false;
        let taken=inbox.join(format!("{id}.json.taken"));
        let out = outbox.join(format!("{id}.json"));
        let start = Instant::now();
        let mut delay = Duration::from_millis(2);
        loop {
            if out.is_file() {
                let result = (|| {
                    let s = std::fs::read_to_string(&out)?;
                    let response: BridgeResponse = serde_json::from_str(&s).context("bad live bridge response")?;
                    ensure!(response.id == id && response.protocol == PROTOCOL,
                        "Unity live response does not match this request or bridge protocol");
                    if let Some(lease) = &lease {
                        lease.validate_reply(self)?;
                    }
                    timeline::verify_reply(&self.project, command, &args, &response)?;
                    Ok::<_, anyhow::Error>(response)
                })();
                let response = if ticket.is_some() {
                    result.context(receipt::Unconfirmed::waiting())?
                } else {
                    result?
                };
                if let Some(ticket)=ticket {
                    if receipt::interrupted(&response) {
                        return Err(receipt::Unconfirmed(
                            "Unity was interrupted. Check the original receipt before editing again.",
                        ).into());
                    }
                    ticket.confirm(&response).map_err(|error| {
                        let issue = if error.to_string() == receipt::CONFLICT {
                            receipt::Unconfirmed(receipt::CONFLICT)
                        } else {
                            receipt::Unconfirmed::waiting()
                        };
                        error.context(issue)
                    })?;
                }
                diagnostics::reply(response.duration_ms,response.ok);
                let _ = std::fs::remove_file(&out);
                return Ok(response);
            }
            if !claimed && diagnostics::active() && taken.is_file() {
                diagnostics::note("Claimed by Unity");
                claimed=true;
            }
            if start.elapsed() > opts.timeout {
                // Unity takes a request by atomic rename. Only a successful
                // withdrawal proves it could not have been executed.
                if std::fs::remove_file(&pending).is_ok() {
                    diagnostics::note("Withdrawn before pickup");
                    if let Some(ticket)=ticket { ticket.finish()?; }
                } else if ticket.is_some() {
                    return Err(receipt::Unconfirmed(
                        "Unity timed out. Check the original receipt before editing again.",
                    ).into());
                }
                bail!("unity bridge `{command}` timed out after {:?}", opts.timeout);
            }
            tokio::time::sleep(delay).await;
            delay = (delay * 2).min(Duration::from_millis(40));
        }
    }

    // A recovery Editor must belong to this exact worktree, speak our
    // protocol and have completed its initial import. Do not consume a copied,
    // future-dated or pre-launch heartbeat from a different Editor.
    #[cfg(any(target_os = "macos", test))]
    fn rescue_ready(&self, launched: i64, version: &str) -> bool {
        self.heartbeat().is_some_and(|h| {
            h.utc_ms >= launched
                && (0..HEARTBEAT_FRESH_MS).contains(&now_ms().saturating_sub(h.utc_ms))
                && h.protocol == PROTOCOL && h.pid != 0 && h.unity_version == version
                && !h.is_compiling && !h.is_updating && !h.is_playing && h.busy_job_id.is_none()
                && !h.project_path.is_empty()
                && self.project.canonicalize().is_ok_and(|expected|
                    Path::new(&h.project_path).canonicalize().is_ok_and(|actual| actual == expected))
        })
    }

    // Only a killed read check may switch to the ordinary desktop Editor.
    // The global launch slot stays held. A successful open consumes the retry,
    // even when import fails. Never close a user's Editor on timeout.
    #[cfg(target_os = "macos")]
    async fn recover_editor(&self, exe: &Path, log: &Path) -> Result<bool> {
        if !self.package_installed() || self.is_online() || self.is_busy()
            || !exe.ends_with("Unity.app/Contents/MacOS/Unity") { return Ok(false); }
        let Some(app) = exe.ancestors().nth(3) else { return Ok(false) };
        let Some(hub) = app.parent().and_then(Path::parent) else { return Ok(false) };
        if mac_editor(&self.project, None, &[hub.to_owned()], signed_editor).as_deref() != Some(exe) {
            return Ok(false);
        }
        let settings = std::fs::read_to_string(self.project.join("ProjectSettings/ProjectVersion.txt"))?;
        let Some(version) = settings.lines().find_map(|s| s.strip_prefix("m_EditorVersion:").map(str::trim))
            else { return Ok(false) };
        let project = self.project.canonicalize()?;
        let launched = now_ms();
        let result = tokio::time::timeout(Duration::from_secs(15),
            studio_proc::tokio_command("/usr/bin/open").args(["-n", "-g", "-a"]).arg(app)
                .args(["--args", "-projectPath"]).arg(&project)
                .args(["-job-worker-count", "1", "-desiredWorkerCount", "1", "-logFile"])
                .arg(log).status()).await
                .context("macOS did not confirm Editor launch. Check the worktree before retrying")??;
        if !result.success() { return Ok(false); }
        let deadline = Instant::now() + Duration::from_secs(570);
        while Instant::now() < deadline {
            if self.rescue_ready(launched, version) { return Ok(true); }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        bail!("Unity received SIGKILL. The recovery Editor did not report a ready bridge for {}. Check {} and the Editor for a license, import or package error.", project.display(), log.display())
    }

    pub async fn call_batch(&self, command: &str, args: Value, opts: &CallOptions) -> Result<BridgeResponse> {
        self.call_batch_env(command, args, opts, &[], &[]).await
    }

    /// [`Self::call_batch`] with environment variables for that Unity process only (e.g. signing
    /// passwords — never written to the request file) and extra command-line args (`-buildTarget`).
    pub async fn call_batch_env(&self, command: &str, args: Value, opts: &CallOptions, env: &[(String, String)], extra_args: &[&str]) -> Result<BridgeResponse> {
        self.call_batch_impl(command, args, opts, env, extra_args, true).await
    }

    /// Batch mode **with** a graphics device (no `-nographics`) — for commands that render
    /// (golden-image captures). Needs a desktop session / GPU on the machine.
    pub async fn call_batch_graphics(&self, command: &str, args: Value, opts: &CallOptions) -> Result<BridgeResponse> {
        self.call_batch_graphics_env(command, args, opts, &[], &[]).await
    }

    /// Graphics batch with process-local environment and arguments for an isolated project.
    pub async fn call_batch_graphics_env(&self, command: &str, args: Value, opts: &CallOptions, env: &[(String, String)], extra_args: &[&str]) -> Result<BridgeResponse> {
        self.call_batch_impl(command, args, opts, env, extra_args, false).await
    }

    async fn call_batch_impl(&self, command: &str, args: Value, opts: &CallOptions, env: &[(String, String)], extra_args: &[&str], nographics: bool) -> Result<BridgeResponse> {
        if Self::custom_camera_curves(command, &args) {
            bail!("Linear and Hold camera keys require the attached Unity Editor.");
        }
        let command = timeline::command(command, &args)?;
        if timeline::verified(command) {
            bail!("Reviewed Timeline requests require the attached Unity Editor.");
        }
        let exe = self.launch_executable()?;
        let dir = self.project.join(".gamedev-studio").join("batch");
        std::fs::create_dir_all(&dir)?;
        let lock_dir = crate::config::studio_data_dir().unwrap_or_else(std::env::temp_dir);
        std::fs::create_dir_all(&lock_dir)?;
        let plain_batch = nographics && env.is_empty() && extra_args.is_empty();
        let read_check = matches!(command, "compile" | "console") && plain_batch;
        let play_check = batch_queue::play_check(command, plain_batch);
        let screenshot = command == "screenshot" && !nographics && env.is_empty() && extra_args.is_empty();
        let wait = if read_check || play_check || screenshot || batch_queue::scene_check(command, plain_batch)
            || (command == "run_tests" && env.is_empty() && extra_args.is_empty()) {
            batch_queue::wait_budget(opts.timeout)
        } else {
            Duration::from_secs(300)
        };
        let _slot = batch_slot(&lock_dir.join("unity-batch.lock"), wait).await?;
        let budget = opts.timeout + Duration::from_secs(600);
        let mut first_kill = None;
        let mut recovered_reload = false;
        loop {
            // The Editor may have started while waiting. Only redirect safe
            // checks, and only to this exact worktree's own live mailbox.
            if screenshot && (self.is_online() || self.is_busy() || prewarm::starting(&self.project)
                || self.project.join("Temp/UnityLockfile").exists()) {
                bail!("Unity became active while the screenshot was queued. No second Editor was started.");
            }
            if batch_queue::scene_check(command, plain_batch) && (self.is_online() || self.is_busy()) {
                bail!("Unity became active while the scene request was queued. No second Editor was started. Check the worktree before requesting another edit.");
            }
            if read_check && (self.is_online() || self.is_busy()) {
                if self.is_online() { drop(_slot);return self.call_live(command, args, opts).await; }
                bail!("Unity became busy while waiting for a batch slot. Wait for this worktree's Editor to finish importing.");
            }
            let id = uuid::Uuid::now_v7().to_string();
            let req_path = dir.join(format!("{id}.request.json"));
            let resp_path = dir.join(format!("{id}.response.json"));
            let log_path = dir.join(format!("{id}.log"));
            let _request = PendingRequest(req_path.clone());
            std::fs::write(&req_path, Self::request_json(&id, command, &args, opts).to_string())?;
            let mut cmd = studio_proc::tokio_command(&exe);
            cmd.arg("-batchmode");
            if nographics { cmd.arg("-nographics"); }
            if read_check || command == "run_tests" {
                let count = if first_kill.is_some() || recovered_reload { "1" } else { "2" };
                cmd.args(["-job-worker-count", count, "-desiredWorkerCount", "1"]);
            }
            cmd.arg("-projectPath").arg(&self.project).args(extra_args)
                .args(["-executeMethod", "Studio.AgentBridge.BatchEntry.Run", "-agentbridgeRequest"])
                .arg(&req_path).arg("-agentbridgeResponse").arg(&resp_path).arg("-logFile").arg(&log_path)
                .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
                .stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null());
            let started = Instant::now();
            let mut child = cmd.spawn().with_context(|| format!("cannot start Unity at {}", exe.display()))?;
            let pid = child.id().unwrap_or(0);
            let verification = (read_check || command == "run_tests") && env.is_empty() && extra_args.is_empty();
            let status = if verification {
                match verification::wait(&mut child, &log_path, &resp_path, &id, verification::Check::Verification).await? {
                    Some(status) => status,
                    None if !recovered_reload && !resp_path.exists() => {
                        recovered_reload=true;
                        tracing::warn!(pid,%command,"MAGS stalled Unity reload, restarting isolated verification with one worker");
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        continue;
                    }
                    None => bail!("MAGS stalled Unity reload. Verification incomplete. See {}",log_path.display()),
                }
            } else {
                // These checks run at most once, even on a failed shutdown.
                let wait = async {
                    if play_check {
                        let check = verification::Check::Capture { project: &self.project, command };
                        verification::wait(&mut child, &log_path, &resp_path, &id, check)
                            .await?.with_context(|| format!("Unity {command} interrupted"))
                    } else {
                        Ok(child.wait().await?)
                    }
                };
                match tokio::time::timeout(budget, wait).await {
                    Ok(r)=>r?,
                    Err(_)=>{
                        let _=child.kill().await;
                        bail!("MAGS stopped Unity {command} (pid {pid}) after its {budget:?} timeout. See {}", log_path.display());
                    }
                }
            };
            let elapsed = started.elapsed().as_secs();
            // Never turn a killed process, a stale file, or a wrong request ID
            // into a passed validation. A written response suppresses replay.
            if killed(status) && !resp_path.exists() && read_check && first_kill.is_none() {
                tracing::warn!(pid, elapsed, %command, log = %log_path.display(), "Unity SIGKILL. Retrying one verification with fewer workers");
                #[cfg(target_os = "macos")]
                if self.recover_editor(&exe, &dir.join(format!("{id}.editor.log"))).await? {
                    return self.call_live(command, args, opts).await;
                }
                first_kill = Some(log_path);
                tokio::time::sleep(Duration::from_secs(2)).await;
                continue;
            }
            let earlier = first_kill.as_ref().map(|p| format!(" First SIGKILL log: {}.", p.display())).unwrap_or_default();
            if killed(status) {
                bail!("Unity {command} received SIGKILL (signal 9, pid {pid}, {elapsed}s). Verification incomplete. Check the Editor installation, OS termination report for this PID and {}.{earlier}", log_path.display());
            }
            let raw = std::fs::read_to_string(&resp_path).with_context(|| format!(
                "Unity {command} exited with {status} without a readable response (pid {pid}, {elapsed}s). See {}.{earlier}", log_path.display()))?;
            let _ = std::fs::remove_file(&resp_path);
            let resp: BridgeResponse = serde_json::from_str(&raw).with_context(|| format!("invalid Unity response. See {}", log_path.display()))?;
            if resp.ok && (!status.success() || resp.id != id || resp.protocol != PROTOCOL) {
                bail!("Unity {command} verification incomplete ({status} or mismatched response). See {}", log_path.display());
            }
            timeline::verify_reply(&self.project, command, &args, &resp)?;
            return Ok(resp);
        }
    }

    /// `unity_live_eval`: external eval CLI when configured, otherwise the bridge `eval` command.
    pub async fn eval(&self, code: &str, opts: &CallOptions) -> Result<Value> {
        if let Some(tpl) = &self.eval_cli {
            if let Some((prog, rest)) = tpl.split_first() {
                if studio_proc::Tool::Unity.resolve(Some(Path::new(prog))).is_some() || which_exists(prog) {
                    let args: Vec<String> = rest.iter().map(|a| a.replace("{code}", code)).collect();
                    let out = tokio::time::timeout(
                        opts.timeout,
                        studio_proc::tokio_command(prog).args(&args).current_dir(&self.project).output(),
                    )
                    .await
                    .map_err(|_| anyhow!("eval CLI timed out"))??;
                    let stdout = String::from_utf8_lossy(&out.stdout).trim().to_owned();
                    if !out.status.success() {
                        bail!("eval CLI failed: {}", String::from_utf8_lossy(&out.stderr).trim());
                    }
                    return Ok(serde_json::from_str(&stdout).unwrap_or(Value::String(stdout)));
                }
            }
        }
        self.call("eval", json!({ "code": code }), opts).await?.into_result()
    }

    /// One-click playable build. Development builds go through the bridge
    /// (`build_player`, `BuildOptions.Development`); release desktop builds without an
    /// open Editor use Unity's own `-buildWindows64Player` / `-buildOSXUniversalPlayer` /
    /// `-buildLinux64Player`. `target`: a [`crate::build_targets::BuildTarget`] id.
    pub async fn build_player(&self, target: &str, output_exe: &Path, development: bool, timeout: Duration) -> Result<Value> {
        self.build_player_with(target, output_exe, development, json!({}), &[], timeout).await
    }

    /// [`Self::build_player`] with target options merged into the request (`{"android":
    /// {"appBundle", "keystore", "keyAlias"}}`) and `env` for signing passwords. Signed builds
    /// (non-empty `env`) always run in a batch-mode Editor so the passwords reach only that
    /// process — never the mailbox files under `Library/AgentBridge`.
    pub async fn build_player_with(&self, target: &str, output_exe: &Path, development: bool, extra: Value, env: &[(String, String)], timeout: Duration) -> Result<Value> {
        let mut args = json!({ "outputPath": output_exe, "development": development, "target": target });
        if let (Some(a), Value::Object(e)) = (args.as_object_mut(), extra) {
            a.extend(e);
        }
        let opts = CallOptions { timeout, role: "studio".into(), allow_batch: true };
        if !env.is_empty() {
            if self.is_online() || self.is_busy() {
                bail!("close the Unity Editor first: signed builds run headless so the keystore passwords are passed only to that Unity process (never through Library/AgentBridge)");
            }
            let flag = crate::build_targets::BuildTarget::parse(target).map(|t| t.unity_build_target()).unwrap_or("Win64");
            return self.call_batch_env("build_player", args, &opts, env, &["-buildTarget", flag]).await?.into_result();
        }
        let desktop_flag = match target {
            "windows64" => Some("-buildWindows64Player"),
            "macos" => Some("-buildOSXUniversalPlayer"),
            "linux64" => Some("-buildLinux64Player"),
            _ => None,
        };
        let Some(flag) = desktop_flag.filter(|_| !self.is_online() && !development) else {
            return self.call("build_player", args, &opts).await?.into_result();
        };
        let exe = self.launch_executable()?;
        let log = self.project.join(".gamedev-studio").join("build.log");
        std::fs::create_dir_all(log.parent().unwrap())?;
        let status = tokio::time::timeout(
            timeout,
            studio_proc::tokio_command(&exe)
                .args(["-batchmode", "-quit", "-projectPath"])
                .arg(&self.project)
                .arg(flag)
                .arg(output_exe)
                .arg("-logFile")
                .arg(&log)
                .status(),
        )
        .await
        .map_err(|_| anyhow!("build timed out"))??;
        if !status.success() {
            bail!("Unity build failed ({status}); see {}", log.display());
        }
        Ok(json!({ "result": "Succeeded", "outputPath": output_exe, "log": log }))
    }
}

fn which_exists(prog: &str) -> bool {
    std::env::var_os("PATH")
        .map(|p| std::env::split_paths(&p).any(|d| d.join(prog).is_file() || d.join(format!("{prog}.exe")).is_file()))
        .unwrap_or(false)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    #[tokio::test]
    async fn picked_up_terrain_build_holds_other_edits_until_original_receipt() -> Result<()> {
        picked_up_write_holds_other_edits(
            "terrain_build_new",
            json!({"name":"Meadow"}),
        )
        .await
    }

    #[tokio::test]
    async fn picked_up_level_build_holds_other_edits_until_original_receipt() -> Result<()> {
        picked_up_write_holds_other_edits("level_build_new", json!({ "stem": "NorthPier" })).await
    }

    #[tokio::test]
    async fn picked_up_import_fix_holds_other_edits_until_original_receipt() -> Result<()> {
        picked_up_write_holds_other_edits(
            "import_fix",
            json!({"platform":"Android","fixes":[{"path":"Assets/Beacon.png","kind":"texture","settings":{"maxSize":1024}}]}),
        )
        .await
    }

    async fn picked_up_write_holds_other_edits(picked_up: &str, args: Value) -> Result<()> {
        let project = tempfile::tempdir()?;
        let bridge = UnityBridge::new(project.path().canonicalize()?, None);
        let mailbox = bridge.mailbox();
        let inbox = mailbox.join("inbox");
        let opts = CallOptions {
            timeout: Duration::from_secs(1),
            allow_batch: false,
            role: "studio".into(),
        };
        let claim = async {
            loop {
                if let Some(entry) = std::fs::read_dir(&inbox)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .find(|entry| entry.path().extension().is_some_and(|ext| ext == "json"))
                {
                    let pending = entry.path();
                    let request: Value = serde_json::from_slice(&std::fs::read(&pending)?)?;
                    assert_eq!(request["command"], picked_up);
                    let id = request["id"].as_str().context("Missing request ID")?.to_owned();
                    std::fs::rename(&pending, pending.with_extension("json.taken"))?;
                    return Ok::<_, anyhow::Error>(id);
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        };
        let (result, id) = tokio::join!(
            bridge.call_interactive(picked_up, args, &opts),
            tokio::time::timeout(Duration::from_secs(2), claim),
        );
        let id = id??;
        let timeout = result.unwrap_err();
        assert!(timeout.to_string().contains("timed out"));
        assert!(crate::editor_session::EditorSession::write_outcome_unconfirmed(&timeout));
        let status = mailbox.join("studio-receipts").join(format!("{id}.json"));
        let marker = status.with_extension("pending");
        assert!(marker.is_file());
        for (command, args) in [
            ("terrain_build_new", json!({"name":"Other"})),
            ("level_build_new", json!({"stem":"Other"})),
            ("import_fix", json!({"platform":"Android","fixes":[{"path":"Assets/Beacon.png","kind":"texture","settings":{"maxSize":1024}}]})),
            ("editor_objects", json!({"action":"commit"})),
        ] {
            let error = bridge.call_interactive(command, args, &opts).await.unwrap_err();
            assert!(error.to_string().contains("original Unity receipt"));
            assert!(crate::editor_session::EditorSession::write_outcome_unconfirmed(&error));
        }
        assert_eq!(std::fs::read_dir(&inbox)?.count(), 1);
        assert!(receipt::reconcile(&mailbox).is_err());
        let original = json!({"id":id,"protocol":PROTOCOL,"ok":true});
        atomic_write(&status, original.to_string().as_bytes())?;
        receipt::reconcile(&mailbox)?;
        assert!(!marker.exists() && !status.exists());
        assert_eq!(std::fs::read_dir(inbox)?.count(), 1);
        Ok(())
    }

    #[tokio::test]
    async fn offline_screenshot_requires_a_saved_scene_before_launch() {
        let dir = tempfile::tempdir().unwrap();
        let bridge = UnityBridge::new(dir.path(), None);
        for args in [json!({}), json!({"scenePath":" "}), json!({"view":"scene","scenePath":"Assets/A.unity"})] {
            let err = bridge.call("screenshot", args, &CallOptions::default()).await.unwrap_err();
            assert!(err.to_string().contains("scenePath"), "{err}");
        }
        assert!(!dir.path().join(".gamedev-studio/batch").exists());
    }

    #[tokio::test]
    async fn capture_sequence_never_touches_a_busy_or_batch_disabled_checkout() {
        let dir = tempfile::tempdir().unwrap();
        let bridge = UnityBridge::new(dir.path(), None);
        let args = json!({"view":"camera","scenePath":"Assets/A.unity","captures":[{"id":"overview"}]});
        for allow_batch in [false, true] {
            if allow_batch {
                std::fs::create_dir(dir.path().join("Temp")).unwrap();
                std::fs::write(dir.path().join("Temp/UnityLockfile"), "busy").unwrap();
            }
            let options = CallOptions {allow_batch, ..Default::default()};
            let err = bridge.call("screenshot", args.clone(), &options).await.unwrap_err();
            assert!(err.to_string().contains("idle, batch-enabled"), "{err}");
        }
        assert!(!dir.path().join(".gamedev-studio/batch").exists());
    }

    #[test]
    fn concurrent_signature_reads_never_cache_a_finished_verdict() {
        let dir=tempfile::tempdir().unwrap();
        let a=dir.path().join("A");
        let b=dir.path().join("B");
        let first=pending_editor_check(&a);
        let concurrent=pending_editor_check(&a);
        assert!(std::sync::Arc::ptr_eq(&first,&concurrent));
        assert!(!std::sync::Arc::ptr_eq(&first,&pending_editor_check(&b)));
        first.set(true).unwrap();
        let next=pending_editor_check(&a);
        assert!(next.get().is_none());
        next.set(false).unwrap();
        assert!(pending_editor_check(&a).get().is_none());
    }

    #[test]
    fn mac_matches_project_editor_and_respects_explicit_bundles() {
        let d = tempfile::tempdir().unwrap();
        let hub = d.path().join("Hub/Editor");
        let app = hub.join("6000.5.10f1/Unity.app");
        let exe = app.join("Contents/MacOS/Unity");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"").unwrap();
        std::fs::create_dir(d.path().join("ProjectSettings")).unwrap();
        let ver = d.path().join("ProjectSettings/ProjectVersion.txt");
        std::fs::write(&ver, "m_EditorVersion: 6000.5.10f1").unwrap();
        assert!(mac_editor(d.path(), Some(app.clone()), &[hub.clone()], |_| true).is_none());
        std::fs::write(app.join("Contents/Info.plist"), "fixture").unwrap();
        assert_eq!(mac_editor(d.path(), None, &[hub.clone()], |_| true), Some(exe.clone()));
        assert_eq!(mac_editor(d.path(), Some(app), &[], |_| true), Some(exe));
        std::fs::write(&ver, "m_EditorVersion: ../anything").unwrap();
        assert!(mac_editor(d.path(), None, &[hub], |_| true).is_none());
    }

    #[test]
    fn incomplete_or_rejected_mac_bundle_never_wins_over_signed_native_sibling() {
        let d = tempfile::tempdir().unwrap();
        let hub = d.path().join("Hub/Editor");
        std::fs::create_dir(d.path().join("ProjectSettings")).unwrap();
        let ver = d.path().join("ProjectSettings/ProjectVersion.txt");
        std::fs::write(&ver, "m_EditorVersion: 6000.5.10f1").unwrap();
        let suffix = if cfg!(target_arch = "aarch64") { "arm64" } else { "x86_64" };
        let bad = hub.join("6000.5.10f1/Unity.app/Contents/MacOS/Unity");
        let good = hub.join(format!("6000.5.10f1-{suffix}/Unity.app/Contents/MacOS/Unity"));
        for exe in [&bad, &good] {
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(exe, "fixture").unwrap();
        }
        std::fs::write(good.ancestors().nth(2).unwrap().join("Info.plist"), "fixture").unwrap();
        let resolve = |configured, accept: &dyn Fn(&Path) -> bool| mac_editor(d.path(), configured, &[hub.clone()], accept);
        assert_eq!(resolve(Some(bad.clone()), &|p| { assert_ne!(p, bad); true }), Some(good.clone()));
        std::fs::write(bad.ancestors().nth(2).unwrap().join("Info.plist"), "fixture").unwrap();
        assert_eq!(resolve(None, &|_| true), Some(good.clone()));
        assert_eq!(resolve(Some(bad.clone()), &|p| p == good), Some(good.clone()));
        assert_eq!(resolve(Some(bad.clone()), &|_| true), Some(bad.clone()));
        assert_eq!(resolve(Some(bad.clone()), &|_| false), None);
        crate::upgrade::write_editor_override(d.path(), &bad, "6000.5.10f1").unwrap();
        assert_eq!(resolve(Some(bad), &|p| p == good), None);
    }

    #[tokio::test]
    async fn timeline_curve_build_requires_current_worktree_and_version_and_never_starts_batch() {
        let temp = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let b = UnityBridge::new(temp.path(), None);
        let mailbox = b.mailbox();
        std::fs::create_dir_all(&mailbox).unwrap();
        let opts = CallOptions { allow_batch: true, timeout: Duration::from_secs(2), role: "studio".into() };
        let args = json!({"plan":{"shots":[{},{"cameraInterpolation":"hold"}]}});
        let auto = json!({"plan":{"shots":[{},{"cameraInterpolation":"auto"}]}});
        assert!(!UnityBridge::custom_camera_curves("cutscene_build", &auto));
        assert!(!UnityBridge::custom_camera_curves("other", &args));
        assert!(b.call("cutscene_build", args.clone(), &opts).await.is_err());
        assert!(b.call_batch("cutscene_build", args.clone(), &opts).await.unwrap_err().to_string().contains("attached"));
        assert!(!temp.path().join(".gamedev-studio").exists());
        let h = json!({"protocol":1,"pid":9,"projectPath":temp.path(),"utcMs":now_ms(),"cameraInterpolation":1});
        for (key, value) in [
            ("cameraInterpolation", Value::Null), ("cameraInterpolation", json!(2)), ("projectPath", json!(other.path())),
            ("pid", json!(0)), ("utcMs", json!(now_ms()-HEARTBEAT_FRESH_MS)), ("protocol", json!(2)),
            ("isPlaying", json!(true)), ("isUpdating", json!(true)), ("isCompiling", json!(true)),
            ("busyJobId", json!("build")), ("utcMs", json!(now_ms()+10_000)),
        ] {
            let mut invalid = h.clone();
            invalid[key] = value;
            atomic_write(&mailbox.join("heartbeat.json"), invalid.to_string().as_bytes()).unwrap();
            assert!(b.call("cutscene_build", args.clone(), &opts).await.is_err(), "{key}");
            assert!(!mailbox.join("inbox").exists());
        }
        atomic_write(&mailbox.join("heartbeat.json"), h.to_string().as_bytes()).unwrap();
        let reply = async {
            for _ in 0..100 {
                if let Some(file) = std::fs::read_dir(mailbox.join("inbox")).into_iter().flatten().flatten()
                    .find(|file| file.path().extension().is_some_and(|e| e=="json")) {
                    let req: Value = serde_json::from_slice(&std::fs::read(file.path()).unwrap()).unwrap();
                    assert_eq!(req["command"], "cutscene_build_curves");
                    assert_eq!(req["args"], args);
                    assert_eq!(req["role"], "studio");
                    let response = json!({"id":req["id"],"protocol":1,"ok":true});
                    atomic_write(&mailbox.join("outbox").join(file.file_name()), response.to_string().as_bytes()).unwrap();
                    return;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            panic!("guarded Timeline job missing");
        };
        let (result, ()) = tokio::join!(b.call("cutscene_build", args.clone(), &opts), reply);
        assert!(result.unwrap().ok);
    }

    /// A fake Editor: writes heartbeats and answers `ping`/`eval`.
    pub fn spawn_fake_editor(project: &Path) -> tokio::task::JoinHandle<()> {
        let mb = project.join("Library/AgentBridge");
        std::fs::create_dir_all(mb.join("inbox")).unwrap();
        std::fs::create_dir_all(mb.join("outbox")).unwrap();
        tokio::spawn(async move {
            loop {
                let hb = json!({"protocol":1,"unityVersion":"6000.0.32f1","projectPath":"x","pid":1,"isPlaying":false,"isCompiling":false,"utcMs": now_ms()});
                atomic_write(&mb.join("heartbeat.json"), hb.to_string().as_bytes()).unwrap();
                for e in std::fs::read_dir(mb.join("inbox")).unwrap().flatten() {
                    let p = e.path();
                    if p.extension().and_then(|x| x.to_str()) != Some("json") {
                        continue;
                    }
                    let req: Value = serde_json::from_str(&std::fs::read_to_string(&p).unwrap()).unwrap();
                    std::fs::remove_file(&p).unwrap();
                    let id = req["id"].as_str().unwrap().to_owned();
                    let resp = match req["command"].as_str().unwrap() {
                        "ping" => json!({"protocol":1,"id":id,"ok":true,"result":{"unityVersion":"6000.0.32f1"},"logs":[],"durationMs":1}),
                        "eval" => json!({"protocol":1,"id":id,"ok":true,"result":{"value": req["args"]["code"], "valueType":"System.String","compiler":"fake"},"logs":[],"durationMs":3}),
                        other => json!({"protocol":1,"id":id,"ok":false,"result":null,"error":format!("unknown command {other}"),"logs":[],"durationMs":0}),
                    };
                    atomic_write(&mb.join("outbox").join(format!("{id}.json")), resp.to_string().as_bytes()).unwrap();
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
    }

    #[tokio::test]
    async fn live_mailbox_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let bridge = UnityBridge::new(dir.path(), None);
        assert!(!bridge.is_online());
        let h = spawn_fake_editor(dir.path());
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(bridge.is_online());
        let opts = CallOptions { allow_batch: false, ..Default::default() };
        let r = bridge.call("ping", json!({}), &opts).await.unwrap();
        assert!(r.ok);
        let v = bridge.eval("1+1", &opts).await.unwrap();
        assert_eq!(v["value"], "1+1");
        let err = bridge.call("nope", json!({}), &opts).await.unwrap().into_result().unwrap_err();
        assert!(err.to_string().contains("unknown command"));
        h.abort();
    }

    #[tokio::test]
    async fn offline_without_batch_fails_fast() {
        let dir = tempfile::tempdir().unwrap();
        let bridge = UnityBridge::new(dir.path(), None);
        let opts = CallOptions { allow_batch: false, ..Default::default() };
        assert!(bridge.call("ping", json!({}), &opts).await.is_err());
    }
}

#[cfg(test)]
mod batch_recovery_tests {
    use super::*;

    #[test]
    fn recovery_requires_a_fresh_idle_matching_worktree() {
        let tmp = tempfile::tempdir().unwrap();
        let b = UnityBridge::new(tmp.path(), None);
        std::fs::create_dir_all(b.mailbox()).unwrap();
        let now = now_ms();
        let msg = json!({"pid":1,"projectPath":tmp.path(),"protocol":1,"utcMs":now,"unityVersion":"6000.3.30f1"});
        let ready = |v: Value| {
            atomic_write(&b.mailbox().join("heartbeat.json"), v.to_string().as_bytes()).unwrap();
            b.rescue_ready(now, "6000.3.30f1")
        };
        assert!(ready(msg.clone()));
        for (key, val) in [
            ("pid", json!(0)), ("protocol", json!(2)), ("unityVersion", json!("2022.3.62f3")),
            ("utcMs", json!(now-1)), ("utcMs", json!(i64::MAX)), ("projectPath", json!(b.mailbox())),
            ("isCompiling", json!(true)), ("isPlaying", json!(true)), ("isUpdating", json!(true)),
            ("busyJobId", json!("busy")),
        ] {
            let mut bad = msg.clone();
            bad[key] = val;
            assert!(!ready(bad), "{key}");
        }
    }

    #[tokio::test]
    async fn expired_busy_heartbeat_does_not_strand_the_call() {
        let tmp = tempfile::tempdir().unwrap();
        let b = UnityBridge::new(tmp.path(), None);
        std::fs::create_dir_all(b.mailbox()).unwrap();
        let hb = b.mailbox().join("heartbeat.json");
        atomic_write(&hb, json!({"utcMs":now_ms()-10_000}).to_string().as_bytes()).unwrap();
        assert!(b.is_busy());
        let opts = CallOptions { allow_batch: false, ..Default::default() };
        let finished = async {
            tokio::time::sleep(Duration::from_millis(30)).await;
            atomic_write(&hb, json!({"utcMs":now_ms()-125_000}).to_string().as_bytes()).unwrap();
        };
        let check = b.call("compile", json!({}), &opts);
        let result = tokio::time::timeout(Duration::from_secs(3), async { tokio::join!(check, finished) }).await.unwrap();
        assert!(result.0.unwrap_err().to_string().contains("batch mode is disabled"));
    }

    #[tokio::test]
    async fn other_worktrees_wait_and_release_on_drop() {
        let temp = tempfile::tempdir().unwrap();
        let lock = temp.path().join("shared.lock");
        let owner = batch_slot(&lock, Duration::ZERO).await.unwrap();
        #[cfg(unix)]
        let sibling = owner.0.try_clone().unwrap();
        assert!(batch_slot(&lock, Duration::ZERO).await.is_err());
        drop(owner);
        let next = batch_slot(&lock, Duration::ZERO).await.unwrap();
        #[cfg(unix)]
        drop(sibling);
        assert!(batch_slot(&lock, Duration::ZERO).await.is_err());
        drop(next);
        assert!(batch_slot(&lock, Duration::ZERO).await.is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn killed_check_recovers_once_and_never_replays_tests_or_writes() {
        use std::os::unix::fs::PermissionsExt;
        let tmp = tempfile::tempdir().unwrap();
        let script = tmp.path().join("Unity");
        std::fs::write(&script, r#"#!/bin/sh
set -eu
workers=unset
while [ "$#" -gt 0 ]; do
  case "$1" in
    -job-worker-count) workers="$2" ;;
    -agentbridgeResponse) response="$2" ;;
    -projectPath) dir="$2" ;;
  esac
  shift
done
echo "$workers" >> "$dir/tries"
if [ "$workers" != 1 ] || [ -f "$dir/fail" ]; then kill -9 "$$"; fi
id=$(basename "$response" .response.json)
printf '{"id":"%s","protocol":1,"ok":true,"result":{}}' "$id" > "$response"
"#).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let bridge = UnityBridge::new(tmp.path(), Some(script));
        let opts = CallOptions::default();
        assert!(bridge.call_batch("compile", json!({}), &opts).await.unwrap().ok);
        std::fs::write(tmp.path().join("fail"), "").unwrap();
        for cmd in ["console", "run_tests", "create_asset"] {
            let err = bridge.call_batch(cmd, json!({}), &opts).await.unwrap_err().to_string();
            assert!(err.contains("SIGKILL") && err.contains(".log"), "{err}");
            assert_eq!(err.contains("First SIGKILL"), cmd == "console");
        }
        assert_eq!(std::fs::read_to_string(tmp.path().join("tries")).unwrap(), "2\n1\n2\n1\n2\nunset\n");
        assert_eq!(std::fs::read_dir(tmp.path().join(".gamedev-studio/batch")).unwrap().count(), 0);
    }
}
