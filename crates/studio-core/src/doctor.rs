//! Doctor / self-test: one click checks everything the studio depends on and says how to fix
//! what is broken. Checks run concurrently, each under its own timeout, and stream their
//! results as they finish. The pure parts (verdicts, parsers, redaction, the report) are unit
//! tested; the MCP-server check is exercised against the real binary in
//! `studio-mcp/tests/doctor.rs`.
//!
//! Nothing here listens on a socket: the Blender probe is a loopback-only client connect
//! ([`crate::health::tcp_probe`]), the Unity probe uses the file mailbox. Secrets are only
//! reported by name; [`Redactor`] scrubs values, e-mail addresses and the home folder from
//! the copyable report.

use crate::codex::protocol::AccountState;
use crate::codex::{CodexAppServer, SpawnOptions};
use crate::health::Probe;
use crate::coordination::load::storage;
use crate::unity::{CallOptions, UnityBridge};
use anyhow::{bail, Context, Result};
use futures::stream::{FuturesUnordered, StreamExt};
use regex::Regex;
use serde::Serialize;
use serde_json::{json, Value};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::LazyLock;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum Status {
    Pass,
    Warn,
    Fail,
    /// Not applicable (e.g. no project open).
    Skip,
}

impl Status {
    pub fn label(self) -> &'static str {
        match self {
            Status::Pass => "PASS",
            Status::Warn => "WARN",
            Status::Fail => "FAIL",
            Status::Skip => "SKIP",
        }
    }
}

/// What a check found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Outcome {
    pub status: Status,
    pub detail: String,
    /// What to do about a WARN/FAIL (where to click, what to run).
    pub fix: Option<String>,
}

impl Outcome {
    pub fn pass(detail: impl Into<String>) -> Self {
        Self { status: Status::Pass, detail: detail.into(), fix: None }
    }
    pub fn warn(detail: impl Into<String>, fix: impl Into<String>) -> Self {
        Self { status: Status::Warn, detail: detail.into(), fix: Some(fix.into()) }
    }
    pub fn fail(detail: impl Into<String>, fix: impl Into<String>) -> Self {
        Self { status: Status::Fail, detail: detail.into(), fix: Some(fix.into()) }
    }
    pub fn skip(detail: impl Into<String>) -> Self {
        Self { status: Status::Skip, detail: detail.into(), fix: None }
    }
}

/// A finished check.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Check {
    pub id: &'static str,
    pub title: &'static str,
    pub status: Status,
    pub detail: String,
    pub fix: Option<String>,
    pub elapsed_ms: u64,
}

pub type CheckFuture = Pin<Box<dyn Future<Output = Outcome> + Send>>;

/// A check waiting to run.
pub struct PendingCheck {
    pub id: &'static str,
    pub title: &'static str,
    pub timeout: Duration,
    pub fut: CheckFuture,
}

pub fn pending(id: &'static str, title: &'static str, timeout: Duration, fut: impl Future<Output = Outcome> + Send + 'static) -> PendingCheck {
    PendingCheck { id, title, timeout, fut: Box::pin(fut) }
}

/// Run every check concurrently; `on_result` sees each one as soon as it finishes.
/// Returns the results in the order the checks were given.
pub async fn run_all(checks: Vec<PendingCheck>, mut on_result: impl FnMut(&Check)) -> Vec<Check> {
    let mut running: FuturesUnordered<_> = checks
        .into_iter()
        .enumerate()
        .map(|(i, c)| async move {
            let start = Instant::now();
            let out = match tokio::time::timeout(c.timeout, c.fut).await {
                Ok(o) => o,
                Err(_) => Outcome::fail(format!("no answer within {} s", c.timeout.as_secs()), "Something is hanging — run Doctor again; if it repeats, restart the tool named here."),
            };
            (i, Check { id: c.id, title: c.title, status: out.status, detail: out.detail, fix: out.fix, elapsed_ms: start.elapsed().as_millis() as u64 })
        })
        .collect();
    let mut done = vec![];
    while let Some((i, c)) = running.next().await {
        on_result(&c);
        done.push((i, c));
    }
    done.sort_by_key(|(i, _)| *i);
    done.into_iter().map(|(_, c)| c).collect()
}

/// (pass, warn, fail, skip) counts.
pub fn counts(checks: &[Check]) -> (usize, usize, usize, usize) {
    let n = |s| checks.iter().filter(|c| c.status == s).count();
    (n(Status::Pass), n(Status::Warn), n(Status::Fail), n(Status::Skip))
}

// ------------------------------------------------------------------ redaction + report

static EMAIL: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"[A-Za-z0-9._%+-]+@[A-Za-z0-9.-]+\.[A-Za-z]{2,}").unwrap());
static TOKENS: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?x)
        \bsk-[A-Za-z0-9_-]{16,}
      | \bgh[pousr]_[A-Za-z0-9]{20,}
      | \bglpat-[A-Za-z0-9_-]{16,}
      | \bxox[abpr]-[A-Za-z0-9-]{10,}
      | (?i:bearer)\s+[A-Za-z0-9._~+/-]{12,}=*
    ")
    .unwrap()
});
static KEY_VALUE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?i)\b([A-Z0-9_]*(?:api[_-]?key|token|secret|password)[A-Z0-9_]*)\s*([=:])\s*\S+").unwrap());

/// Scrubs secrets, e-mail addresses and the home folder from text that leaves the app.
#[derive(Debug, Clone, Default)]
pub struct Redactor {
    /// Home folder spellings (`\` and `/`), matched case-insensitively and only as a whole
    /// path segment (`/home/pat` does not eat `/home/patrick`).
    homes: Vec<Regex>,
    secrets: Vec<String>,
}

impl Redactor {
    /// `secrets` are the *values* to scrub (from the vault); they are never stored elsewhere.
    pub fn new(home: Option<&Path>, secrets: impl IntoIterator<Item = String>) -> Self {
        let mut spellings: Vec<String> = vec![];
        if let Some(h) = home.map(|h| h.to_string_lossy().trim_end_matches(['/', '\\']).to_owned()).filter(|h| h.len() >= 3) {
            for v in [h.clone(), h.replace('\\', "/"), h.replace('/', "\\")] {
                if !spellings.contains(&v) {
                    spellings.push(v);
                }
            }
        }
        let homes = spellings.iter().filter_map(|h| Regex::new(&format!(r"(?i){}(?P<end>[\\/]|$|[^A-Za-z0-9_.-])", regex::escape(h))).ok()).collect();
        let mut secrets: Vec<String> = secrets.into_iter().filter(|s| s.len() >= 4).collect();
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        Self { homes, secrets }
    }

    /// Home folder from the environment (`USERPROFILE` on Windows, else `HOME`).
    pub fn from_env(secrets: impl IntoIterator<Item = String>) -> Self {
        let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
        Self::new(home.as_deref(), secrets)
    }

    pub fn redact(&self, s: &str) -> String {
        let mut out = s.to_owned();
        for v in &self.secrets {
            out = out.replace(v.as_str(), "[redacted]");
        }
        for h in &self.homes {
            out = h.replace_all(&out, "~$end").into_owned();
        }
        out = TOKENS.replace_all(&out, "[redacted]").into_owned();
        out = KEY_VALUE.replace_all(&out, "$1$2[redacted]").into_owned();
        EMAIL.replace_all(&out, "[email]").into_owned()
    }
}

/// Plain-text report for "Copy report" (redacted).
pub fn report(checks: &[Check], redactor: &Redactor) -> String {
    let (p, w, f, s) = counts(checks);
    let mut out = format!(
        "MAGS — Doctor report\nstudio {} · {} {} · {}\nsummary: {p} pass, {w} warn, {f} fail{}\n\n",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        jiff::Timestamp::now().strftime("%Y-%m-%d %H:%M UTC"),
        if s > 0 { format!(", {s} skipped") } else { String::new() }
    );
    for c in checks {
        out.push_str(&format!("[{}] {} — {} ({} ms)\n", c.status.label(), c.title, c.detail, c.elapsed_ms));
        if let Some(fix) = &c.fix {
            out.push_str(&format!("       fix: {fix}\n"));
        }
    }
    redactor.redact(&out)
}

// ------------------------------------------------------------------ pure verdicts / parsers

/// `git version 2.47.1.windows.2` → `2.47.1.windows.2`.
pub fn parse_git_version(s: &str) -> Option<String> {
    s.lines().next()?.trim().strip_prefix("git version ").map(|v| v.trim().to_owned())
}

/// `git-lfs/3.6.0 (GitHub; windows amd64; go 1.23.3)` → `3.6.0`.
pub fn parse_lfs_version(s: &str) -> Option<String> {
    let rest = s.lines().next()?.trim().strip_prefix("git-lfs/")?;
    Some(rest.split_whitespace().next()?.to_owned())
}

/// Available bytes from POSIX `df -Pk <path>` output.
pub fn parse_df_available(s: &str) -> Option<u64> {
    let line = s.lines().rfind(|l| !l.trim().is_empty())?;
    let toks: Vec<&str> = line.split_whitespace().collect();
    // Filesystem 1024-blocks Used Available Capacity Mounted-on — find "NN%", take the one before.
    let cap = toks.iter().position(|t| t.len() > 1 && t.ends_with('%') && t[..t.len() - 1].chars().all(|c| c.is_ascii_digit()))?;
    let kb: u64 = toks.get(cap.checked_sub(1)?)?.parse().ok()?;
    Some(kb * 1024)
}

pub const DISK_WARN_BYTES: u64 = 20 * 1024 * 1024 * 1024;
pub const DISK_FAIL_BYTES: u64 = 5 * 1024 * 1024 * 1024;

pub fn disk_verdict(free: u64, place: &str) -> Outcome {
    // A rounded-up number can tell someone just below the reserve that
    // they already have enough space. Display complete tenths of a GiB.
    let tenths = u128::from(free) * 10 / (1024 * 1024 * 1024);
    let detail = format!("{}.{} GiB free on the drive holding {place}", tenths / 10, tenths % 10);
    if free < storage::RESERVE {
        Outcome::fail(detail, "New tasks wait below 2 GiB free. MAGS checks again automatically. Aim for 20 GiB for Unity builds.")
    } else if free < DISK_FAIL_BYTES {
        Outcome::fail(detail, "The 2 GiB checkpoint minimum is met. Free at least 5 GiB for Unity imports and builds.")
    } else if free < DISK_WARN_BYTES {
        Outcome::warn(detail, "Keep 20 GiB available for Unity builds and agent checkouts.")
    } else {
        Outcome::pass(detail)
    }
}

/// `m_EditorVersion: 6000.7.0f1` from `ProjectSettings/ProjectVersion.txt`.
pub fn project_unity_version(project: &Path) -> Option<String> {
    let s = std::fs::read_to_string(project.join("ProjectSettings/ProjectVersion.txt")).ok()?;
    s.lines().find_map(|l| l.strip_prefix("m_EditorVersion:").map(|v| v.trim().to_owned()))
}

/// Unity Editor verdict. `configured` = (editor path exists, its version); `installed` = every
/// detected Editor version.
pub fn unity_verdict(wanted: Option<&str>, configured: Option<(bool, &str)>, installed: &[String]) -> Outcome {
    match (configured, wanted) {
        (None, _) | (Some((false, _)), _) if installed.is_empty() => {
            Outcome::fail("no Unity Editor found", "Setup → Unity Editor → Install Editor (installs through Unity Hub).")
        }
        (None, _) | (Some((false, _)), _) => Outcome::fail(
            format!("{} Editor(s) installed, but none is selected for the studio", installed.len()),
            "Settings → Unity Editor path, or reopen the project so the studio picks the matching Editor.",
        ),
        (Some((true, v)), Some(w)) if v != w => {
            if installed.iter().any(|i| i == w) {
                Outcome::warn(format!("studio uses Unity {v}, project is {w} (installed)"), "Reopen the project (it switches to the matching Editor) or set it in Settings.")
            } else {
                Outcome::warn(format!("studio uses Unity {v}, project was made with {w} (not installed)"), format!("Setup → Unity Editor → Install {w}, or upgrade the project in Unity Hub."))
            }
        }
        (Some((true, v)), Some(_)) => Outcome::pass(format!("Unity {v} matches ProjectVersion.txt")),
        (Some((true, v)), None) => Outcome::pass(format!("Unity {} (no project to compare)", if v.is_empty() { "?" } else { v })),
    }
}

/// Codex app-server verdict from `account/read` and `skills/list`.
pub fn codex_verdict(account: Result<AccountState>, skills: Result<usize>) -> Outcome {
    let skills_txt = match &skills {
        Ok(n) => format!("{n} skill(s) visible"),
        Err(e) => format!("skills/list failed: {e:#}"),
    };
    match account {
        Ok(AccountState::ChatGpt { plan, .. }) => {
            let who = if plan.is_empty() { "signed in with ChatGPT".to_owned() } else { format!("signed in with ChatGPT ({plan})") };
            match skills {
                Ok(_) => Outcome::pass(format!("initialize ok · {who} · {skills_txt}")),
                Err(_) => Outcome::warn(format!("initialize ok · {who} · {skills_txt}"), "Update the Codex CLI (Setup → OpenAI Codex CLI) — this version lacks skills/list."),
            }
        }
        Ok(AccountState::ApiKey) => Outcome::warn(format!("initialize ok · using an API key · {skills_txt}"), "Setup → Codex account → Sign in with ChatGPT to use your subscription instead of API billing."),
        Ok(AccountState::SignedOut) => Outcome::fail(format!("initialize ok · not signed in · {skills_txt}"), "Setup → Codex account → Sign in with ChatGPT."),
        Ok(AccountState::Other(o)) => Outcome::warn(format!("initialize ok · signed in via {o} · {skills_txt}"), "Agents may bill elsewhere; sign in with ChatGPT to use your subscription."),
        Err(e) => Outcome::fail(format!("account/read failed: {e:#}"), "Restart the studio; if it repeats, update the Codex CLI (Setup)."),
    }
}

/// Bridge verdict from what's on disk + the heartbeat (`ping_ms` = live round-trip if online).
pub fn bridge_verdict(installed: Option<&str>, bundled: Option<&str>, online: bool, running: Option<&str>, unity: Option<&str>, ping: Option<Result<u64, String>>) -> Outcome {
    let Some(inst) = installed else {
        return Outcome::fail("com.studio.agentbridge is not installed in this project", "Setup → Initialize Game Project (installs the bridge package).");
    };
    if let Some(b) = bundled.filter(|b| *b != inst) {
        return Outcome::warn(format!("project has bridge {inst}, the studio bundles {b}"), "Command palette → Update Unity bridge package.");
    }
    if !online {
        return Outcome::warn(format!("bridge {inst} installed · Unity Editor not connected"), "Open the project in Unity (Ctrl+Shift+U); agents can still use batch mode when it's closed.");
    }
    if let (Some(r), Some(b)) = (running, bundled) {
        if r != b {
            return Outcome::warn(format!("Editor still runs bridge {r} (package is {b})"), "Let Unity finish recompiling, or restart the Editor.");
        }
    }
    let unity = unity.map(|u| format!("Unity {u} · ")).unwrap_or_default();
    match ping {
        Some(Ok(ms)) => Outcome::pass(format!("{unity}bridge {inst} online · ping {ms} ms")),
        Some(Err(e)) => Outcome::warn(format!("{unity}heartbeat fresh but ping failed: {e}"), "Unity may be busy (compiling, importing, modal dialog) — check the Editor."),
        None => Outcome::pass(format!("{unity}bridge {inst} online")),
    }
}

pub fn blender_verdict(found: Option<(&Path, Option<&str>)>, addon: bool, socket: Probe, port: u16) -> Outcome {
    let Some((_, ver)) = found else {
        return Outcome::warn("Blender not found (only the 3D modeling / animation agents need it)", "Setup → Blender → Install, if you want agent-made 3D assets.");
    };
    let ver = ver.map(|v| format!("Blender {v}")).unwrap_or_else(|| "Blender".into());
    if !addon {
        return Outcome::warn(format!("{ver} found · MCP add-on not installed"), "Setup → Blender MCP add-on → Enable add-on.");
    }
    match socket {
        Probe::Online => Outcome::pass(format!("{ver} · MCP add-on listening on 127.0.0.1:{port}")),
        _ => Outcome::warn(format!("{ver} · add-on installed · nothing on 127.0.0.1:{port}"), format!("Open Blender and press Connect in the N-panel → BlenderMCP (port {port}) — or Setup → Launch Blender + MCP.")),
    }
}

// ------------------------------------------------------------------ checks with I/O

async fn run_cmd(program: &Path, args: &[&str], env: &[(&str, &str)]) -> Result<String> {
    let out = studio_proc::tokio_command(program)
        .args(args)
        .envs(env.iter().map(|(k, v)| (*k, *v)))
        .stdin(std::process::Stdio::null())
        .output()
        .await
        .with_context(|| format!("running {}", program.display()))?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        bail!("{} exited with {}: {}", program.display(), out.status, err.lines().next().unwrap_or("").trim());
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
}

pub async fn check_codex_cli(path: Option<PathBuf>) -> Outcome {
    let Some(exe) = studio_proc::Tool::Codex.resolve(path.as_deref()) else {
        return Outcome::fail("codex not found on PATH", "Setup → OpenAI Codex CLI → Install.");
    };
    match run_cmd(&exe, &["--version"], &[]).await {
        Ok(v) => Outcome::pass(format!("{} · {}", v.lines().next().unwrap_or("?"), exe.display())),
        Err(e) => Outcome::fail(format!("{} does not run: {e:#}", exe.display()), "Reinstall the Codex CLI (Setup → OpenAI Codex CLI)."),
    }
}

/// Spawn a fresh `codex app-server` (no secrets in its env), initialize, read the account and
/// list skills, shut it down.
pub async fn check_codex_server(path: Option<PathBuf>, cwd: PathBuf) -> Outcome {
    let mut opts = SpawnOptions::new(cwd.clone());
    opts.codex_path = path;
    opts.request_timeout = Duration::from_secs(20);
    let s = match CodexAppServer::spawn(opts).await {
        Ok(s) => s,
        Err(e) => return Outcome::fail(format!("app-server did not start: {e:#}"), "Setup → OpenAI Codex CLI → Install/Update, then Rescan."),
    };
    let account = s.account_state().await;
    let skills = s.skills_list(&cwd).await.map(|v| v.len());
    s.shutdown().await;
    codex_verdict(account, skills)
}

/// Spawn `gamedev-studio-mcp` against a throw-away project, `initialize`, `tools/list` for the
/// QA role, shut down. `env` is applied to the child (tests isolate config dirs with it).
pub async fn check_mcp(exe: &Path, env: &[(String, String)]) -> Outcome {
    // a bare name ("gamedev-studio-mcp") is looked up on PATH by the spawn itself
    if exe.components().count() > 1 && !exe.is_file() {
        return Outcome::fail(format!("{} not found", exe.display()), "Reinstall the studio: gamedev-studio-mcp must sit next to the app (or set Settings → studio MCP path).");
    }
    let dir = std::env::temp_dir().join(format!("gds-doctor-{}", uuid::Uuid::new_v4().simple()));
    if let Err(e) = std::fs::create_dir_all(&dir) {
        return Outcome::fail(format!("cannot create a temp project: {e}"), "Check that the temp folder is writable.");
    }
    let r = mcp_handshake(exe, &dir, env).await;
    let _ = std::fs::remove_dir_all(&dir);
    match r {
        Ok((ver, n)) if n > 0 => Outcome::pass(format!("gamedev-studio-mcp {ver} · initialize ok · {n} QA tools")),
        Ok((ver, _)) => Outcome::fail(format!("gamedev-studio-mcp {ver} lists no tools"), "Reinstall the studio (the MCP binary does not match the app)."),
        Err(e) => Outcome::fail(format!("MCP handshake failed: {e:#}"), "Reinstall the studio; agents cannot use studio tools until this passes."),
    }
}

async fn mcp_handshake(exe: &Path, project: &Path, env: &[(String, String)]) -> Result<(String, usize)> {
    let mut child = studio_proc::tokio_command(exe)
        .arg("--project")
        .arg(project)
        .args(["--role", "qa-telemetry"])
        .envs(env.iter().cloned())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::null())
        .spawn()
        .with_context(|| format!("spawning {}", exe.display()))?;
    let mut stdin = child.stdin.take().context("stdin")?;
    let mut lines = BufReader::new(child.stdout.take().context("stdout")?).lines();
    async fn rpc(stdin: &mut tokio::process::ChildStdin, lines: &mut tokio::io::Lines<BufReader<tokio::process::ChildStdout>>, id: i64, method: &str, params: Value) -> Result<Value> {
        let msg = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        stdin.write_all(format!("{msg}\n").as_bytes()).await?;
        stdin.flush().await?;
        while let Some(line) = lines.next_line().await? {
            let Ok(v) = serde_json::from_str::<Value>(&line) else { continue };
            if v.get("id") == Some(&json!(id)) {
                if let Some(e) = v.get("error") {
                    bail!("{method}: {e}");
                }
                return Ok(v["result"].clone());
            }
        }
        bail!("server closed stdout during {method}")
    }
    let r = async {
        let init = rpc(&mut stdin, &mut lines, 1, "initialize", json!({"protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": {"name": "gamedev-studio-doctor", "version": env!("CARGO_PKG_VERSION")}})).await?;
        let ver = init.pointer("/serverInfo/version").and_then(Value::as_str).unwrap_or("?").to_owned();
        stdin.write_all(b"{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n").await?;
        let tools = rpc(&mut stdin, &mut lines, 2, "tools/list", json!({})).await?;
        Ok::<_, anyhow::Error>((ver, tools["tools"].as_array().map(Vec::len).unwrap_or(0)))
    }
    .await;
    drop(stdin); // EOF → the server exits
    if tokio::time::timeout(Duration::from_secs(3), child.wait()).await.is_err() {
        let _ = child.kill().await;
    }
    r
}

pub fn check_project(project: Option<&Path>) -> Outcome {
    let Some(root) = project else {
        return Outcome::warn("no project open", "Setup → open an existing Unity project or create a new one.");
    };
    if !root.join("Assets").is_dir() {
        return Outcome::fail(format!("{} is not a Unity project (no Assets/)", root.display()), "Open the folder that contains Assets/ and ProjectSettings/.");
    }
    if !root.join(".gamedev-agent/GLOBAL_RULES.md").is_file() {
        return Outcome::fail(format!("{} is not initialized for the studio", root.display()), "Setup → Initialize Game Project.");
    }
    if !crate::bootstrap::bundle_committed(root) {
        return Outcome::warn(format!("{} initialized · studio bundle not committed", root.display()), "Command palette → Commit studio bundle (agent worktrees only see committed files).");
    }
    Outcome::pass(format!("{} · initialized · bundle committed", root.display()))
}

pub async fn check_unity_bridge(project: Option<PathBuf>, unity_exe: Option<PathBuf>) -> Outcome {
    let Some(root) = project else { return Outcome::skip("no project open") };
    let bridge = UnityBridge::new(&root, unity_exe);
    let installed = crate::unity_meta::installed_bridge_version(&root);
    let bundled = crate::unity_meta::bundled_bridge_version();
    let online = bridge.is_online();
    let hb = bridge.heartbeat();
    let ping = if online && installed.is_some() {
        let opts = CallOptions { timeout: Duration::from_secs(10), role: "studio".into(), allow_batch: false };
        let start = Instant::now();
        Some(match bridge.call("ping", json!({}), &opts).await.and_then(|r| r.into_result()) {
            Ok(_) => Ok(start.elapsed().as_millis() as u64),
            Err(e) => Err(format!("{e:#}").lines().next().unwrap_or("").to_owned()),
        })
    } else {
        None
    };
    bridge_verdict(
        installed.as_deref(),
        bundled.as_deref(),
        online,
        hb.as_ref().and_then(|h| h.bridge_version.as_deref()),
        hb.as_ref().map(|h| h.unity_version.as_str()).filter(|v| !v.is_empty()),
        ping,
    )
}

pub async fn check_blender(found: Option<(PathBuf, Option<String>)>, addon: bool, host: String, port: u16) -> Outcome {
    let socket = if found.is_some() && addon { crate::health::tcp_probe(&host, port, Duration::from_millis(800)).await } else { Probe::Unknown };
    blender_verdict(found.as_ref().map(|(p, v)| (p.as_path(), v.as_deref())), addon, socket, port)
}

pub async fn check_git(git: Option<PathBuf>) -> Outcome {
    let Some(git) = git.or_else(|| studio_proc::Tool::Git.resolve(None)) else {
        return Outcome::fail("git not found", "Setup → Git → Install (worktrees, save points and merges need it).");
    };
    let v = match run_cmd(&git, &["--version"], &[]).await {
        Ok(s) => parse_git_version(&s).unwrap_or(s),
        Err(e) => return Outcome::fail(format!("git does not run: {e:#}"), "Reinstall Git (Setup → Git)."),
    };
    match run_cmd(&git, &["lfs", "version"], &[]).await.ok().and_then(|s| parse_lfs_version(&s)) {
        Some(l) => Outcome::pass(format!("git {v} · git-lfs {l}")),
        None => Outcome::warn(format!("git {v} · git-lfs missing"), "Setup → Git LFS → Install (keeps binary assets out of the git history)."),
    }
}

/// Keep slow filesystem calls off the UI and Tokio worker threads.
async fn disk_read<T: Send + 'static>(probe: impl FnOnce() -> T + Send + 'static) -> Result<T> {
    tokio::time::timeout(storage::TIMEOUT, tokio::task::spawn_blocking(probe))
        .await.context("Disk check timed out")?.context("Disk check interrupted")
}

/// Bytes available to this user in the specified directory.
pub async fn free_bytes(path: &Path) -> Result<u64> {
    let path = path.to_owned();
    disk_read(move || storage::available(&path)).await?.context("Cannot read the selected drive")
}

pub async fn check_disk(path: PathBuf) -> Outcome {
    let fix = "Check the drive and folder permissions. MAGS waits for a valid reading before starting new tasks.";
    match disk_read(move || storage::diagnostic(&path)).await {
        Ok(Ok((place, free))) => disk_verdict(free, &format!("the {place}")),
        Ok(Err(place)) => Outcome::warn(format!("Cannot read free space on the {place} drive"), fix),
        Err(_) => Outcome::warn("Disk check timed out or was interrupted", fix),
    }
}

/// What the core checks need (the app fills it from its toolchain scan and settings).
#[derive(Debug, Clone, Default)]
pub struct DoctorInputs {
    pub project: Option<PathBuf>,
    /// Configured `codex` path (None → PATH).
    pub codex_path: Option<PathBuf>,
    pub mcp_exe: PathBuf,
    pub unity_editor: Option<PathBuf>,
    pub unity_editor_version: String,
    /// Every detected Editor version.
    pub unity_installed: Vec<String>,
    pub blender: Option<(PathBuf, Option<String>)>,
    pub blender_addon: bool,
    pub blender_host: String,
    pub blender_port: u16,
    pub git: Option<PathBuf>,
}

/// The checks that only need studio-core. The app appends GPU, capability-tool and secret checks.
pub fn core_checks(i: &DoctorInputs) -> Vec<PendingCheck> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let cwd = i.project.clone().unwrap_or_else(|| home.clone());
    let s = Duration::from_secs;
    let unity = {
        let wanted = i.project.as_deref().and_then(project_unity_version);
        let configured = i.unity_editor.as_ref().map(|p| (p.is_file(), i.unity_editor_version.clone()));
        let installed = i.unity_installed.clone();
        async move { unity_verdict(wanted.as_deref(), configured.as_ref().map(|(ok, v)| (*ok, v.as_str())), &installed) }
    };
    let project = i.project.clone();
    vec![
        pending("codex-cli", "Codex CLI", s(15), check_codex_cli(i.codex_path.clone())),
        pending("codex-server", "Codex app-server & sign-in", s(45), check_codex_server(i.codex_path.clone(), cwd.clone())),
        pending("mcp", "Studio MCP server", s(20), {
            let exe = i.mcp_exe.clone();
            async move { check_mcp(&exe, &[]).await }
        }),
        pending("project", "Project", s(15), async move { tokio::task::spawn_blocking(move || check_project(project.as_deref())).await.unwrap_or_else(|e| Outcome::fail(e.to_string(), "Run Doctor again.")) }),
        pending("unity-editor", "Unity Editor", s(5), unity),
        pending("unity-bridge", "Unity bridge", s(20), check_unity_bridge(i.project.clone(), i.unity_editor.clone())),
        pending("blender", "Blender + MCP add-on", s(5), check_blender(i.blender.clone(), i.blender_addon, i.blender_host.clone(), i.blender_port)),
        pending("git", "Git & Git LFS", s(15), check_git(i.git.clone())),
        pending("disk", "Disk space", s(15), check_disk(cwd)),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(id: &'static str, status: Status, detail: &str, fix: Option<&str>) -> Check {
        Check { id, title: id, status, detail: detail.into(), fix: fix.map(Into::into), elapsed_ms: 1 }
    }

    #[tokio::test]
    async fn runner_streams_results_keeps_order_and_times_out() {
        let checks = vec![
            pending("slow", "Slow", Duration::from_millis(50), async {
                tokio::time::sleep(Duration::from_secs(30)).await;
                Outcome::pass("never")
            }),
            pending("late", "Late", Duration::from_secs(5), async {
                tokio::time::sleep(Duration::from_millis(20)).await;
                Outcome::warn("w", "fix it")
            }),
            pending("fast", "Fast", Duration::from_secs(5), async { Outcome::pass("ok") }),
        ];
        let mut seen = vec![];
        let start = Instant::now();
        let out = run_all(checks, |c| seen.push(c.id)).await;
        assert!(start.elapsed() < Duration::from_secs(5), "checks ran concurrently and the slow one timed out");
        assert_eq!(seen, vec!["fast", "late", "slow"], "streamed in completion order");
        assert_eq!(out.iter().map(|c| c.id).collect::<Vec<_>>(), vec!["slow", "late", "fast"], "returned in given order");
        assert_eq!(out[0].status, Status::Fail);
        assert!(out[0].detail.contains("no answer within"));
        assert!(out[0].fix.is_some());
        assert_eq!(counts(&out), (1, 1, 1, 0));
    }

    #[test]
    fn redactor_scrubs_secrets_home_emails_and_tokens() {
        let r = Redactor::new(Some(Path::new(r"C:\Users\Pat")), vec!["s3cr3t-value-123".to_string(), "ab".to_string()]);
        let text = r"key s3cr3t-value-123 at C:\Users\Pat\AppData\x and C:/Users/Pat/y, mail pat@example.com, sk-abcdefghijklmnopqrstu, ghp_abcdefghijklmnopqrstuvwxyz, Authorization: Bearer abc.def-ghi_jkl, TRIPO_API_KEY=tk_live_9, ab stays";
        let out = r.redact(text);
        assert!(!out.contains("s3cr3t"), "{out}");
        assert!(out.contains(r"~\AppData\x") && out.contains("~/y"), "{out}");
        assert!(out.contains("[email]") && !out.contains("pat@example.com"), "{out}");
        assert!(!out.contains("sk-abc") && !out.contains("ghp_") && !out.contains("abc.def"), "{out}");
        assert!(out.contains("TRIPO_API_KEY=[redacted]") && !out.contains("tk_live_9"), "{out}");
        assert!(out.contains("ab stays"), "short values are not treated as secrets: {out}");
        // unix home; a trailing slash is ignored; "/" alone is never treated as home
        let u = Redactor::new(Some(Path::new("/home/pat/")), Vec::<String>::new());
        assert_eq!(u.redact("/home/pat/proj and /home/patrick, /home/pat"), "~/proj and /home/patrick, ~");
        assert_eq!(Redactor::new(Some(Path::new("/")), Vec::<String>::new()).redact("/usr/bin"), "/usr/bin");
    }

    #[test]
    fn report_lists_every_check_with_fix_and_is_redacted() {
        let checks = vec![
            check("a", Status::Pass, "codex-cli 0.177.0 · /home/pat/.local/bin/codex", None),
            check("b", Status::Fail, "not signed in as pat@example.com", Some("Setup → Sign in")),
            check("c", Status::Skip, "no project", None),
        ];
        let rep = report(&checks, &Redactor::new(Some(Path::new("/home/pat")), Vec::<String>::new()));
        assert!(rep.contains("summary: 1 pass, 0 warn, 1 fail, 1 skipped"), "{rep}");
        assert!(rep.contains("[PASS] a — codex-cli 0.177.0 · ~/.local/bin/codex"), "{rep}");
        assert!(rep.contains("[FAIL] b — not signed in as [email]"), "{rep}");
        assert!(rep.contains("       fix: Setup → Sign in"), "{rep}");
        assert!(rep.contains("[SKIP] c"), "{rep}");
    }

    #[test]
    fn parsers() {
        assert_eq!(parse_git_version("git version 2.47.1.windows.2\n").as_deref(), Some("2.47.1.windows.2"));
        assert_eq!(parse_git_version("nope"), None);
        assert_eq!(parse_lfs_version("git-lfs/3.6.0 (GitHub; darwin arm64; go 1.23.3)").as_deref(), Some("3.6.0"));
        assert_eq!(parse_lfs_version("git: 'lfs' is not a git command"), None);
        let df = "Filesystem     1024-blocks      Used Available Capacity Mounted on\n/dev/disk3s5    971350180 500000000 412345678      55% /System/Volumes/My Data\n";
        assert_eq!(parse_df_available(df), Some(412_345_678 * 1024));
        assert_eq!(parse_df_available("garbage"), None);
    }

    #[test]
    fn disk_thresholds() {
        let g = 1024 * 1024 * 1024;
        assert_eq!(disk_verdict(100 * g, "x").status, Status::Pass);
        assert_eq!(disk_verdict(10 * g, "x").status, Status::Warn);
        assert_eq!(disk_verdict(2 * g, "x").status, Status::Fail);
        let below = disk_verdict(2 * g - 1, "x");
        assert!(below.detail.starts_with("1.9 GiB free"));
        assert!(below.fix.unwrap().contains("New tasks wait"));
        let reserve = disk_verdict(2 * g, "x");
        assert!(reserve.detail.starts_with("2.0 GiB free"));
        assert!(reserve.fix.unwrap().contains("minimum is met"));
        assert_eq!(disk_verdict(5 * g - 1, "x").status, Status::Fail);
        assert_eq!(disk_verdict(5 * g, "x").status, Status::Warn);
        assert_eq!(disk_verdict(20 * g - 1, "x").status, Status::Warn);
        assert_eq!(disk_verdict(20 * g, "x").status, Status::Pass);
    }

    #[test]
    fn unity_verdicts() {
        let inst = vec!["6000.7.0f1".to_string(), "2022.3.50f1".to_string()];
        assert_eq!(unity_verdict(Some("6000.7.0f1"), Some((true, "6000.7.0f1")), &inst).status, Status::Pass);
        let w = unity_verdict(Some("2022.3.50f1"), Some((true, "6000.7.0f1")), &inst);
        assert_eq!(w.status, Status::Warn);
        assert!(w.detail.contains("(installed)"));
        let w = unity_verdict(Some("2021.3.1f1"), Some((true, "6000.7.0f1")), &inst);
        assert!(w.fix.unwrap().contains("Install 2021.3.1f1"));
        assert_eq!(unity_verdict(None, None, &[]).status, Status::Fail);
        assert!(unity_verdict(None, Some((false, "6000.7.0f1")), &inst).detail.contains("none is selected"));
        assert_eq!(unity_verdict(None, Some((true, "6000.7.0f1")), &inst).status, Status::Pass);
    }

    #[test]
    fn unity_version_from_project_file() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("ProjectSettings")).unwrap();
        std::fs::write(dir.path().join("ProjectSettings/ProjectVersion.txt"), "m_EditorVersion: 6000.7.0f1\nm_EditorVersionWithRevision: 6000.7.0f1 (abc)\n").unwrap();
        assert_eq!(project_unity_version(dir.path()).as_deref(), Some("6000.7.0f1"));
        assert_eq!(project_unity_version(&dir.path().join("nope")), None);
    }

    #[test]
    fn codex_verdicts() {
        let ok = codex_verdict(Ok(AccountState::ChatGpt { email: Some("pat@example.com".into()), plan: "plus".into() }), Ok(3));
        assert_eq!(ok.status, Status::Pass);
        assert!(!ok.detail.contains("pat@"), "the e-mail is never shown");
        assert!(ok.detail.contains("(plus)") && ok.detail.contains("3 skill(s)"));
        assert_eq!(codex_verdict(Ok(AccountState::SignedOut), Ok(0)).status, Status::Fail);
        assert_eq!(codex_verdict(Ok(AccountState::ApiKey), Ok(0)).status, Status::Warn);
        assert_eq!(codex_verdict(Ok(AccountState::ChatGpt { email: None, plan: String::new() }), Err(anyhow::anyhow!("method not found"))).status, Status::Warn);
        assert_eq!(codex_verdict(Err(anyhow::anyhow!("boom")), Ok(1)).status, Status::Fail);
    }

    #[test]
    fn bridge_verdicts() {
        assert_eq!(bridge_verdict(None, Some("0.3.0"), false, None, None, None).status, Status::Fail);
        let w = bridge_verdict(Some("0.2.0"), Some("0.3.0"), true, Some("0.2.0"), None, None);
        assert!(w.status == Status::Warn && w.fix.unwrap().contains("Update Unity bridge"));
        assert_eq!(bridge_verdict(Some("0.3.0"), Some("0.3.0"), false, None, None, None).status, Status::Warn);
        assert!(bridge_verdict(Some("0.3.0"), Some("0.3.0"), true, Some("0.2.0"), None, None).detail.contains("still runs bridge 0.2.0"));
        let p = bridge_verdict(Some("0.3.0"), Some("0.3.0"), true, Some("0.3.0"), Some("6000.7.0f1"), Some(Ok(42)));
        assert_eq!(p.status, Status::Pass);
        assert_eq!(p.detail, "Unity 6000.7.0f1 · bridge 0.3.0 online · ping 42 ms");
        assert_eq!(bridge_verdict(Some("0.3.0"), Some("0.3.0"), true, None, None, Some(Err("busy".into()))).status, Status::Warn);
    }

    #[test]
    fn blender_verdicts() {
        let p = Path::new("/Applications/Blender.app");
        assert_eq!(blender_verdict(None, false, Probe::Unknown, 9876).status, Status::Warn);
        assert!(blender_verdict(Some((p, Some("4.5"))), false, Probe::Unknown, 9876).fix.unwrap().contains("Enable add-on"));
        assert_eq!(blender_verdict(Some((p, Some("4.5"))), true, Probe::Online, 9876).status, Status::Pass);
        let off = blender_verdict(Some((p, None)), true, Probe::Offline, 9876);
        assert_eq!(off.status, Status::Warn);
        assert!(off.fix.unwrap().contains("Connect"));
    }

    #[test]
    fn project_states() {
        assert_eq!(check_project(None).status, Status::Warn);
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(check_project(Some(dir.path())).status, Status::Fail, "no Assets/");
        std::fs::create_dir_all(dir.path().join("Assets")).unwrap();
        assert!(check_project(Some(dir.path())).fix.unwrap().contains("Initialize"));
        std::fs::create_dir_all(dir.path().join(".gamedev-agent")).unwrap();
        std::fs::write(dir.path().join(".gamedev-agent/GLOBAL_RULES.md"), "rules").unwrap();
        let w = check_project(Some(dir.path()));
        assert_eq!(w.status, Status::Warn, "not a git repo → bundle not committed");
        assert!(w.fix.unwrap().contains("Commit studio bundle"));
    }

    #[tokio::test]
    async fn missing_tools_fail_with_hints() {
        let nowhere = std::env::temp_dir().join("gds-doctor-definitely-missing-exe");
        let c = check_codex_cli(Some(nowhere.clone())).await;
        assert_eq!(c.status, Status::Fail);
        assert!(c.fix.unwrap().contains("Setup"));
        let m = check_mcp(&nowhere, &[]).await;
        assert_eq!(m.status, Status::Fail);
        assert_eq!(check_unity_bridge(None, None).await.status, Status::Skip);
    }

    #[tokio::test]
    async fn disk_space_is_readable_here() {
        let dir = tempfile::tempdir().unwrap();
        let selected = dir.path().join("private folder with spaces");
        assert!(free_bytes(&selected).await.is_err());
        let missing = check_disk(selected.clone()).await;
        assert_eq!(missing.status, Status::Warn);
        assert!(missing.detail.contains("Cannot read free space"));
        assert!(!missing.detail.contains("private folder"));
        std::fs::create_dir(&selected).unwrap();
        free_bytes(&selected).await.unwrap();
        assert!(check_disk(selected.clone()).await.detail.contains("GiB free"));
        std::fs::write(selected.join(".gamedev-studio"), "not a directory").unwrap();
        let blocked = check_disk(selected).await;
        assert!(blocked.detail.contains("workflow database") || blocked.status == Status::Fail);
    }
}
