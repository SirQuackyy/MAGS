//! Engine side of remote runners ([`crate::remote`]): sync over git-over-ssh, remote builds and
//! Unity test runs with live logs, remote agent sessions (`codex app-server` over the ssh
//! session's stdio), cancel, and the host-key trust flow.
//!
//! Nothing here opens a listener or a forwarded port, and nothing runs on a runner the user
//! did not add and enable. Secrets from the local vault are never sent to a runner: the remote
//! `codex` uses its own `codex login`.

use super::*;
use crate::build_targets::BuildTarget;
use crate::remote::{self, ProbeResult, RemoteOp, RemoteOs, Runner, RunnersConfig, TestCounts, TestPlatform};
use serde::Serialize;
use std::sync::atomic::{AtomicU64, Ordering};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

/// Live remote operations + cached remote app-servers / sessions.
#[derive(Default)]
pub struct RemoteState {
    servers: tokio::sync::Mutex<HashMap<String, Arc<CodexAppServer>>>,
    sessions: tokio::sync::Mutex<HashMap<(String, Role, String), SharedSession>>,
    active: Mutex<HashMap<u64, ActiveOp>>,
    next: AtomicU64,
}

struct ActiveOp {
    view: ActiveView,
    cancel: watch::Sender<bool>,
}

/// A remote operation in flight (Settings → Runners shows these with a Cancel button).
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ActiveView {
    pub id: u64,
    pub runner: String,
    pub what: String,
    pub started_ms: i64,
    pub pid: Option<u32>,
}

impl RemoteState {
    pub fn active(&self) -> Vec<ActiveView> {
        let mut v: Vec<ActiveView> = self.active.lock().values().map(|a| a.view.clone()).collect();
        v.sort_by_key(|a| a.id);
        v
    }

    /// Cancel = close the ssh session (kills the local ssh child) and `kill` the remote pid.
    pub fn cancel(&self, id: u64) -> bool {
        self.active.lock().get(&id).map(|a| a.cancel.send(true).is_ok()).unwrap_or(false)
    }

    pub fn cancel_all(&self) {
        for a in self.active.lock().values() {
            let _ = a.cancel.send(true);
        }
    }
}

/// Result of one remote op.
#[derive(Debug, Clone, Default)]
pub struct OpOutput {
    pub stdout: String,
    pub stderr: String,
    pub ok: bool,
    pub cancelled: bool,
    pub pid: Option<u32>,
}

type LogFn = Arc<dyn Fn(Level, String) + Send + Sync>;

/// Talks to one runner for one project. Independent of [`Studio`] so tests can drive it with
/// a fake `ssh` / `scp`.
#[derive(Clone)]
pub struct RunnerClient {
    pub cfg: RunnersConfig,
    pub runner: Runner,
    /// The project's folder name on the runner (`remote::project_slug`).
    pub slug: String,
    log: LogFn,
    state: Arc<RemoteState>,
}

const MAX_CAPTURE: usize = 4 * 1024 * 1024;

fn push_capped(buf: &mut String, line: &str) {
    if buf.len() < MAX_CAPTURE {
        buf.push_str(line);
        buf.push('\n');
    }
}

fn tail_lines(s: &str, n: usize) -> String {
    let v: Vec<&str> = s.lines().collect();
    v[v.len().saturating_sub(n)..].join("\n")
}

impl RunnerClient {
    pub fn new(cfg: RunnersConfig, runner: Runner, slug: String, log: LogFn, state: Arc<RemoteState>) -> Self {
        Self { cfg, runner, slug, log, state }
    }

    fn say(&self, level: Level, msg: impl Into<String>) {
        (self.log)(level, msg.into());
    }

    /// Run one allowlisted op. `stream`: forward stdout lines to the log as they arrive.
    pub async fn op(&self, op: RemoteOp, stream: bool, what: &str, timeout: Duration) -> Result<OpOutput> {
        let args = remote::ssh_args(&self.runner, &op)?;
        let mut cmd = studio_proc::tokio_command(self.cfg.ssh());
        cmd.args(&args).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        let mut child = cmd.spawn().with_context(|| format!("starting {} (OpenSSH client) — is it installed and on PATH?", self.cfg.ssh().display()))?;
        let id = self.state.next.fetch_add(1, Ordering::Relaxed) + 1;
        let (cancel_tx, mut cancel_rx) = watch::channel(false);
        self.state.active.lock().insert(
            id,
            ActiveOp { view: ActiveView { id, runner: self.runner.name.clone(), what: what.to_owned(), started_ms: crate::db::now_ms(), pid: None }, cancel: cancel_tx },
        );
        let stdout = child.stdout.take().context("ssh stdout")?;
        let mut stderr = child.stderr.take().context("ssh stderr")?;
        let err_task = tokio::spawn(async move {
            let mut s = String::new();
            let mut buf = vec![0u8; 8192];
            while let Ok(n) = stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                if s.len() < 64 * 1024 {
                    s.push_str(&String::from_utf8_lossy(&buf[..n]));
                }
            }
            s
        });
        let mut lines = BufReader::new(stdout).lines();
        let mut out = OpOutput::default();
        let deadline = tokio::time::sleep(timeout);
        tokio::pin!(deadline);
        let mut stopped = false;
        loop {
            tokio::select! {
                l = lines.next_line() => match l {
                    Ok(Some(line)) => {
                        if out.pid.is_none() {
                            if let Some(p) = remote::parse_pid(&line) {
                                out.pid = Some(p);
                                if let Some(a) = self.state.active.lock().get_mut(&id) { a.view.pid = Some(p); }
                                continue;
                            }
                        }
                        if stream {
                            self.say(Level::Info, line.chars().take(600).collect::<String>());
                        }
                        push_capped(&mut out.stdout, &line);
                    }
                    _ => break,
                },
                r = cancel_rx.changed() => {
                    if r.is_ok() && *cancel_rx.borrow() { out.cancelled = true; stopped = true; break; }
                }
                _ = &mut deadline => { stopped = true; break; }
            }
        }
        if stopped {
            let _ = child.kill().await;
        }
        let status = child.wait().await.ok();
        // a remote child that outlived the session could hold stderr open: don't wait forever
        out.stderr = tokio::time::timeout(Duration::from_secs(5), err_task).await.ok().and_then(|r| r.ok()).unwrap_or_default();
        out.ok = !stopped && status.is_some_and(|s| s.success());
        self.state.active.lock().remove(&id);
        if stopped {
            if let Some(pid) = out.pid {
                // the remote process outlives a closed session when it ignores SIGHUP: stop it
                let kill = self.clone();
                let _ = Box::pin(kill.op(RemoteOp::Kill { pid }, false, "stop remote process", Duration::from_secs(30))).await;
            }
            if !out.cancelled {
                bail!("{what} on runner `{}` timed out after {timeout:?}", self.runner.name);
            }
        }
        Ok(out)
    }

    /// [`Self::op`] that must succeed (stderr + an actionable hint in the error).
    async fn must(&self, op: RemoteOp, stream: bool, what: &str, timeout: Duration) -> Result<OpOutput> {
        let o = self.op(op, stream, what, timeout).await?;
        if o.cancelled {
            bail!("{what} on runner `{}` was cancelled", self.runner.name);
        }
        if !o.ok {
            let hint = remote::explain_ssh_failure(&o.stderr).map(|h| format!(" — {h}")).unwrap_or_default();
            bail!("{what} on runner `{}` failed{hint}: {}", self.runner.name, tail_lines(&format!("{}{}", o.stdout, o.stderr), 15));
        }
        Ok(o)
    }

    fn root(&self) -> String {
        self.runner.project_root(&self.slug)
    }

    pub fn remote_worktree(&self, dir: &str) -> String {
        remote::rjoin(&remote::rjoin(&self.root(), "wt"), dir)
    }

    async fn git_local(&self, repo: &Path, args: &[&str]) -> Result<String> {
        let out = studio_proc::tokio_command("git")
            .arg("-C")
            .arg(repo)
            .args(args)
            .env("GIT_SSH_COMMAND", remote::git_ssh_command(&self.cfg.ssh()))
            .env("GIT_TERMINAL_PROMPT", "0")
            .stdin(std::process::Stdio::null())
            .output()
            .await
            .context("running git")?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let hint = remote::explain_ssh_failure(&err).map(|h| format!(" — {h}")).unwrap_or_default();
            bail!("git {} failed{hint}: {}", args.first().copied().unwrap_or(""), tail_lines(&err, 10));
        }
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_owned())
    }

    /// Create the runner's folders + bare mirror, then `git push --force <src>` to `dst_branch`.
    pub async fn push(&self, local_repo: &Path, src: &str, dst_branch: &str) -> Result<()> {
        if !remote::safe_ref(dst_branch) || !(src == "HEAD" || remote::safe_ref(src)) {
            bail!("refusing to push `{src}` → `{dst_branch}`");
        }
        self.must(RemoteOp::PrepareRepo { project: self.slug.clone() }, false, "prepare mirror", Duration::from_secs(60)).await?;
        let url = self.runner.git_url(&self.slug);
        let spec = format!("+{src}:refs/heads/{dst_branch}");
        self.say(Level::Info, format!("syncing {src} → {dst_branch}"));
        self.git_local(local_repo, &["push", "--quiet", "--no-verify", &url, &spec]).await?;
        Ok(())
    }

    /// Clean checkout of `branch` in `<root>/wt/<dir>` on the runner's own `runner/<branch>`.
    pub async fn checkout(&self, dir: &str, branch: &str) -> Result<String> {
        let o = self.must(RemoteOp::Checkout { project: self.slug.clone(), dir: dir.into(), branch: branch.into() }, false, "checkout", Duration::from_secs(600)).await?;
        remote::parse_head(&o.stdout).context("the runner did not report the checked-out commit")
    }

    /// Commit the runner worktree and bring `runner/<branch>` back into `local_wt` (fast-forward,
    /// else a merge; a conflict aborts and errors).
    pub async fn sync_down(&self, dir: &str, branch: &str, local_wt: &Path, message: &str) -> Result<Option<String>> {
        let o = self.must(RemoteOp::CommitAll { project: self.slug.clone(), dir: dir.into(), message: message.into() }, false, "commit results", Duration::from_secs(300)).await?;
        let head = remote::parse_head(&o.stdout).context("the runner did not report its commit")?;
        let before = self.git_local(local_wt, &["rev-parse", "HEAD"]).await?;
        if before == head {
            return Ok(None);
        }
        let url = self.runner.git_url(&self.slug);
        let rb = format!("refs/heads/{}", remote::runner_branch(branch));
        self.git_local(local_wt, &["fetch", "--quiet", "--no-tags", &url, &rb]).await?;
        if self.git_local(local_wt, &["merge", "--ff-only", "--quiet", "FETCH_HEAD"]).await.is_err() {
            if let Err(e) = self.git_local(local_wt, &["-c", "user.name=Studio-Runner", "-c", "user.email=runner@gamedev-studio.invalid", "merge", "--no-edit", "--quiet", "FETCH_HEAD"]).await {
                let _ = self.git_local(local_wt, &["merge", "--abort"]).await;
                bail!("the runner's result conflicts with local changes on {branch}: {e:#}");
            }
        }
        Ok(Some(head))
    }

    async fn read_batch(&self, file: &str) -> Result<String> {
        Ok(self.must(RemoteOp::ReadBatchFile { project: self.slug.clone(), file: file.into() }, false, "read result", Duration::from_secs(120)).await?.stdout)
    }

    /// Copy `remote_path` (file or folder) into `local_dir` with scp.
    pub async fn copy_back(&self, remote_path: &str, local_dir: &Path) -> Result<()> {
        let args = remote::scp_args(&self.runner, remote_path, local_dir)?;
        std::fs::create_dir_all(local_dir)?;
        let out = studio_proc::tokio_command(self.cfg.scp()).args(&args).stdin(std::process::Stdio::null()).output().await.with_context(|| format!("starting {}", self.cfg.scp().display()))?;
        if !out.status.success() {
            let err = String::from_utf8_lossy(&out.stderr);
            let hint = remote::explain_ssh_failure(&err).map(|h| format!(" — {h}")).unwrap_or_default();
            bail!("copying the build back failed{hint}: {}", tail_lines(&err, 10));
        }
        Ok(())
    }

    fn unity(&self, version: Option<&str>) -> Result<String> {
        self.runner.editor_for(version).map(|e| e.path.clone()).with_context(|| {
            format!("runner `{}` has no Unity Editor (probe it again after installing {} with Unity Hub there)", self.runner.name, version.unwrap_or("the project's Editor"))
        })
    }

    /// Build `target` on the runner from `src` (a local branch or `HEAD` of `local_repo`) and
    /// copy the result into `<local_build_root>/<target folder>`. Returns the local output path.
    #[allow(clippy::too_many_arguments)]
    pub async fn build(&self, local_repo: &Path, src: &str, dst_branch: &str, target: BuildTarget, development: bool, product: &str, unity_version: Option<&str>, local_build_root: &Path) -> Result<PathBuf> {
        if let Some(why) = target.host_restriction(self.runner.os == RemoteOs::Macos) {
            bail!("runner `{}` ({}): {why}", self.runner.name, self.runner.os.label());
        }
        let unity = self.unity(unity_version)?;
        self.push(local_repo, src, dst_branch).await?;
        let head = self.checkout("build", dst_branch).await?;
        self.say(Level::Info, format!("building {} on {} at {}", target.label(), self.runner.name, &head[..head.len().min(10)]));
        let rwt = self.remote_worktree("build");
        let remote_builds = remote::rjoin(&rwt, "Builds");
        let out_rel = target.output_path(Path::new("Builds"), product, false);
        let out_remote = remote::rjoin(&rwt, &out_rel.to_string_lossy().replace('\\', "/"));
        let id = uuid::Uuid::now_v7().simple().to_string();
        let opts = CallOptions { timeout: Duration::from_secs(3600), role: "studio".into(), allow_batch: true };
        let request = UnityBridge::request_json(&id, "build_player", &json!({ "outputPath": out_remote, "development": development, "target": target.id() }), &opts);
        let run = self
            .op(
                RemoteOp::UnityBatch { project: self.slug.clone(), dir: "build".into(), unity, build_target: target.unity_build_target().into(), id: id.clone(), request_json: request.to_string() },
                true,
                &format!("{} build", target.label()),
                Duration::from_secs(4 * 3600),
            )
            .await?;
        if run.cancelled {
            bail!("build on runner `{}` was cancelled", self.runner.name);
        }
        let resp = self.read_batch(&format!("{id}.response.json")).await.ok();
        let v: Option<Value> = resp.as_deref().and_then(|s| serde_json::from_str(s).ok());
        let ok = v.as_ref().is_some_and(|v| v["ok"].as_bool() == Some(true) && v["result"]["result"].as_str().unwrap_or("Succeeded") == "Succeeded");
        if !ok {
            let why = v
                .as_ref()
                .and_then(|v| v["error"].as_str().map(str::to_owned).or_else(|| v["result"]["errors"].as_array().map(|a| a.iter().filter_map(Value::as_str).take(5).collect::<Vec<_>>().join(" | "))))
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| tail_lines(&format!("{}{}", run.stdout, run.stderr), 15));
            bail!("{} build on runner `{}` failed: {why}", target.label(), self.runner.name);
        }
        // scp into a staging folder first, then swap it in (a failed copy never leaves half a build)
        let staging = local_build_root.join(format!(".runner-{}-incoming", self.runner.name));
        let _ = std::fs::remove_dir_all(&staging);
        std::fs::create_dir_all(&staging)?;
        self.copy_back(&remote::rjoin(&remote_builds, target.folder_name()), &staging).await?;
        let got = staging.join(target.folder_name());
        if !got.exists() {
            bail!("the runner reported success but {} was not copied back", target.folder_name());
        }
        let dest = target.folder(local_build_root);
        let _ = std::fs::remove_dir_all(&dest);
        std::fs::rename(&got, &dest).with_context(|| format!("moving the build into {}", dest.display()))?;
        let _ = std::fs::remove_dir_all(&staging);
        Ok(target.output_path(local_build_root, product, false))
    }

    /// Unity tests on the runner. Unity's `-runTests` exits 0 (all passed) or 2 (failures).
    pub async fn tests(&self, local_repo: &Path, src: &str, dst_branch: &str, platform: TestPlatform, unity_version: Option<&str>) -> Result<TestCounts> {
        let unity = self.unity(unity_version)?;
        self.push(local_repo, src, dst_branch).await?;
        self.checkout("tests", dst_branch).await?;
        let id = uuid::Uuid::now_v7().simple().to_string();
        let run = self
            .op(RemoteOp::UnityTests { project: self.slug.clone(), dir: "tests".into(), unity, platform, id: id.clone() }, true, &format!("{} tests", platform.id()), Duration::from_secs(3 * 3600))
            .await?;
        if run.cancelled {
            bail!("tests on runner `{}` were cancelled", self.runner.name);
        }
        let xml = self.read_batch(&format!("{id}.tests.xml")).await.with_context(|| format!("no test results from runner `{}`: {}", self.runner.name, tail_lines(&run.stdout, 10)))?;
        remote::parse_test_results(&xml).context("could not read the NUnit results the runner produced")
    }

    /// `ssh … codex app-server` as a JSON-RPC transport (no listener, no forwarding).
    pub fn codex_launcher(&self) -> Result<(PathBuf, Vec<String>)> {
        let op = RemoteOp::CodexAppServer { project: self.slug.clone(), codex: self.runner.codex.clone(), overrides: vec![] };
        Ok((self.cfg.ssh(), remote::ssh_args(&self.runner, &op)?))
    }
}

// ------------------------------------------------------------------ probe + host keys

/// Probe a runner (POSIX first, PowerShell if it turns out to be Windows) and return it
/// with the capabilities filled in.
pub async fn probe(cfg: &RunnersConfig, runner: &Runner) -> Result<Runner> {
    let state = Arc::new(RemoteState::default());
    let log: LogFn = Arc::new(|_, _| {});
    let mut r = runner.clone();
    r.os = RemoteOs::Unknown;
    let c = RunnerClient::new(cfg.clone(), r.clone(), String::new(), log.clone(), state.clone());
    let mut o = c.op(RemoteOp::Probe, false, "probe", Duration::from_secs(60)).await?;
    let mut p: ProbeResult = remote::parse_probe(&o.stdout);
    if !p.complete {
        if let Some(h) = remote::explain_ssh_failure(&o.stderr) {
            bail!("{h}");
        }
        // cmd.exe answers "'sh' is not recognized": try PowerShell
        r.os = RemoteOs::Windows;
        let c = RunnerClient::new(cfg.clone(), r.clone(), String::new(), log, state);
        o = c.op(RemoteOp::Probe, false, "probe", Duration::from_secs(60)).await?;
        p = remote::parse_probe(&o.stdout);
        if !p.complete {
            bail!("could not probe runner `{}`: {}", runner.name, tail_lines(&o.stderr, 8));
        }
    }
    r.os = p.os;
    r.arch = p.arch;
    r.git = p.git;
    r.codex = p.codex;
    r.studio_mcp = p.studio_mcp;
    r.unity_editors = p.editors;
    r.gpu = p.gpu;
    r.probed_ms = Some(crate::db::now_ms());
    if r.git.is_none() {
        bail!("runner `{}` has no git on PATH — install git there first", runner.name);
    }
    Ok(r)
}

/// What the user compares before trusting a runner's host key.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostKeyCheck {
    pub runner: String,
    pub hostname: String,
    pub port: u16,
    /// `ssh-keygen -lf` lines (`256 SHA256:… host (ED25519)`).
    pub fingerprints: Vec<String>,
    /// known_hosts lines that "Trust" appends.
    pub entries: Vec<String>,
    pub known_hosts: PathBuf,
    /// The host already has a key in known_hosts (nothing to do).
    pub already_known: bool,
}

/// Resolve the destination (`ssh -G`), scan its keys and fingerprint them. Nothing is trusted here.
pub async fn host_key_check(cfg: &RunnersConfig, runner: &Runner) -> Result<HostKeyCheck> {
    runner.validate()?;
    let mut g = studio_proc::tokio_command(cfg.ssh());
    g.arg("-G");
    if let Some(p) = runner.port {
        g.arg("-p").arg(p.to_string());
    }
    let out = g.arg("--").arg(&runner.target).output().await.context("ssh -G")?;
    let resolved = remote::parse_ssh_g(&String::from_utf8_lossy(&out.stdout));
    if resolved.hostname.is_empty() || !remote::safe_target(&resolved.hostname) {
        bail!("could not resolve `{}` with ssh -G", runner.target);
    }
    let known_hosts = remote::expand_home(resolved.known_hosts_file.as_deref().unwrap_or("~/.ssh/known_hosts"));
    let known = studio_proc::tokio_command("ssh-keygen")
        .arg("-F")
        .arg(if resolved.port == 22 { resolved.hostname.clone() } else { format!("[{}]:{}", resolved.hostname, resolved.port) })
        .arg("-f")
        .arg(&known_hosts)
        .output()
        .await
        .map(|o| o.status.success() && !o.stdout.is_empty())
        .unwrap_or(false);
    let scan = studio_proc::tokio_command("ssh-keyscan").args(["-T", "10", "-p", &resolved.port.to_string(), "--", &resolved.hostname]).output().await.context("ssh-keyscan")?;
    let entries = remote::known_hosts_entries(&String::from_utf8_lossy(&scan.stdout), &resolved.hostname, resolved.port);
    if entries.is_empty() && !known {
        bail!("{} did not offer any host key (is its ssh server running on port {}?)", resolved.hostname, resolved.port);
    }
    let mut fingerprints = vec![];
    for e in &entries {
        let dir = tempfile_dir()?;
        let f = dir.join("key.pub");
        std::fs::write(&f, format!("{e}\n"))?;
        let o = studio_proc::tokio_command("ssh-keygen").arg("-lf").arg(&f).output().await.context("ssh-keygen -lf")?;
        let _ = std::fs::remove_dir_all(&dir);
        fingerprints.push(String::from_utf8_lossy(&o.stdout).trim().to_owned());
    }
    Ok(HostKeyCheck { runner: runner.name.clone(), hostname: resolved.hostname, port: resolved.port, fingerprints, entries, known_hosts, already_known: known })
}

fn tempfile_dir() -> Result<PathBuf> {
    let d = std::env::temp_dir().join(format!("gds-hostkey-{}", uuid::Uuid::now_v7().simple()));
    std::fs::create_dir_all(&d)?;
    Ok(d)
}

/// Append the scanned keys to known_hosts — only after the user compared the fingerprints and
/// clicked "Trust".
pub fn trust_host_key(check: &HostKeyCheck) -> Result<usize> {
    use std::io::Write as _;
    if check.entries.is_empty() {
        return Ok(0);
    }
    if let Some(dir) = check.known_hosts.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let existing = std::fs::read_to_string(&check.known_hosts).unwrap_or_default();
    let new: Vec<&String> = check.entries.iter().filter(|e| !existing.lines().any(|l| l.trim() == e.as_str())).collect();
    let mut f = std::fs::OpenOptions::new().create(true).append(true).open(&check.known_hosts)?;
    if !existing.is_empty() && !existing.ends_with('\n') {
        writeln!(f)?;
    }
    for e in &new {
        writeln!(f, "{e}")?;
    }
    Ok(new.len())
}

// ------------------------------------------------------------------ Studio integration

impl Studio {
    pub fn runner_ops(&self) -> Vec<ActiveView> {
        self.runners.active()
    }

    pub fn cancel_runner_op(&self, id: u64) -> bool {
        self.runners.cancel(id)
    }

    fn runner_client(&self, name: &str) -> Result<RunnerClient> {
        let cfg = self.config().runners;
        let r = cfg.enabled(name)?.clone();
        if r.probed_ms.is_none() {
            bail!("probe runner `{name}` first (Settings → Runners → Probe)");
        }
        let tx = self.events.clone();
        let src = format!("runner:{name}");
        let log: LogFn = Arc::new(move |level, msg| {
            let _ = tx.try_send(StudioEvent::log(level, src.clone(), msg));
        });
        Ok(RunnerClient::new(cfg, r, remote::project_slug(&self.paths.root), log, self.runners.clone()))
    }

    fn unity_version(&self) -> Option<String> {
        std::fs::read_to_string(self.paths.root.join("ProjectSettings/ProjectVersion.txt"))
            .ok()
            .and_then(|s| s.lines().find_map(|l| l.strip_prefix("m_EditorVersion:").map(|v| v.trim().to_owned())))
    }

    /// The runner every build goes to ("builds always remote"), when set and enabled.
    pub fn build_runner(&self) -> Option<String> {
        let cfg = self.config().runners;
        cfg.policy.builds.clone().filter(|n| cfg.get(n).is_some_and(|r| r.enabled))
    }

    pub fn tests_runner(&self) -> Option<String> {
        let cfg = self.config().runners;
        cfg.policy.tests.clone().filter(|n| cfg.get(n).is_some_and(|r| r.enabled))
    }

    /// Build on a runner from an idea's integration branch (or the project's HEAD), copy the
    /// player back into the usual build folder and record it in the build history.
    pub async fn remote_build(self: Arc<Self>, runner: String, idea: Option<String>, target: BuildTarget, development: bool) -> Result<PathBuf> {
        let c = self.runner_client(&runner)?;
        let (repo, src, dst) = match &idea {
            Some(i) => {
                let info = self.worktrees.ensure_integration(i)?;
                (info.path, worktree::integration_branch(i), worktree::integration_branch(i))
            }
            None => {
                let dirty = crate::bootstrap::uncommitted_changes(&self.paths.root);
                if dirty > 0 {
                    self.log(Level::Warn, &format!("runner:{runner}"), format!("{dirty} uncommitted change(s) are not sent to the runner — it builds your last commit (use Save point first)"));
                }
                (self.paths.root.clone(), "HEAD".to_owned(), "studio-runner/head".to_owned())
            }
        };
        let name = self.paths.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Game".into());
        let build_root = self.build_root(&self.paths.root);
        self.emit(StudioEvent::Build { ok: true, message: format!("building {target} on runner {runner}…"), output: None });
        let started = std::time::Instant::now();
        let r = c.build(&repo, &src, &dst, target, development, &name, self.unity_version().as_deref(), &build_root).await;
        let _ = crate::perf::record_build(&self.db, idea.as_deref(), &format!("{}@{runner}", target.id()), r.as_ref().ok().map(PathBuf::as_path), started.elapsed().as_secs_f64(), r.is_ok());
        match r {
            Ok(out) => {
                let _ = self.db.meta_set(&format!("build-out:{}", target.id()), &out.display().to_string());
                self.emit(StudioEvent::Build { ok: true, message: format!("{target} build on {runner} succeeded"), output: Some(out.display().to_string()) });
                Ok(out)
            }
            Err(e) => {
                self.emit(StudioEvent::Build { ok: false, message: format!("{e:#}"), output: None });
                Err(e)
            }
        }
    }

    /// Unity tests on a runner (EditMode / PlayMode) for an idea's integration branch or HEAD.
    pub async fn remote_tests(self: Arc<Self>, runner: String, idea: Option<String>, platform: TestPlatform) -> Result<TestCounts> {
        let c = self.runner_client(&runner)?;
        let (repo, src, dst) = match &idea {
            Some(i) => (self.worktrees.ensure_integration(i)?.path, worktree::integration_branch(i), worktree::integration_branch(i)),
            None => (self.paths.root.clone(), "HEAD".to_owned(), "studio-runner/head".to_owned()),
        };
        let counts = c.tests(&repo, &src, &dst, platform, self.unity_version().as_deref()).await?;
        let level = if counts.failed > 0 { Level::Warn } else { Level::Info };
        self.log(level, &format!("runner:{runner}"), format!("{} tests: {} passed, {} failed, {} skipped (of {})", platform.id(), counts.passed, counts.failed, counts.skipped, counts.total));
        Ok(counts)
    }

    // ---- agent work ----

    /// "Run on" choice for one task (`None` = follow the role policy).
    pub fn task_run_on(&self, idea: &str, task: &str) -> Option<String> {
        self.db.meta_get(&remote::run_on_key(idea, task)).ok().flatten()
    }

    /// `Some("local")`, `Some(<runner>)`, or `None` to follow the policy again.
    pub fn set_task_run_on(&self, idea: &str, task: &str, choice: Option<&str>) -> Result<()> {
        let key = remote::run_on_key(idea, task);
        match choice {
            Some(c) => {
                if c != "local" && self.config().runners.get(c).is_none() {
                    bail!("no runner named `{c}`");
                }
                self.db.meta_set(&key, c)
            }
            None => self.db.meta_delete(&key),
        }
    }

    /// The runner this task's agent works on, if any (asset-producing roles stay local: their
    /// review submissions live in this machine's studio database).
    pub(crate) fn remote_runner_for_task(&self, idea: &str, task: &str, role: Role) -> Option<String> {
        if role.produces_assets() {
            return None;
        }
        let cfg = self.config().runners;
        let choice = self.task_run_on(idea, task);
        remote::resolve_run_on(&cfg, role, choice.as_deref()).filter(|n| cfg.get(n).is_some_and(|r| r.probed_ms.is_some()))
    }

    /// Push the role branch to the runner and check it out there. Returns the runner worktree.
    pub(crate) async fn remote_sync_up(&self, runner: &str, idea: &str, role: Role, wt: &Path) -> Result<String> {
        let c = self.runner_client(runner)?;
        let branch=worktree::git(wt,&["symbolic-ref","--short","HEAD"])?.trim().to_owned();
        let leaf=branch.strip_prefix(&format!("studio/{idea}/")).context("Unexpected worker branch")?;
        let dir=if leaf==role.dir(){remote::worktree_dir(idea,role)}else{
            anyhow::ensure!(leaf.starts_with(&format!("{}-task-",role.dir())) && leaf.bytes().all(|c|c.is_ascii_alphanumeric()||c==b'-'),"Unexpected task branch");
            leaf.to_owned()
        };
        c.push(wt, "HEAD", &branch).await?;
        c.checkout(&dir, &branch).await?;
        self.log(Level::Info, &format!("runner:{runner}"), format!("{idea}/{}: working on the runner", role.dir()));
        Ok(c.remote_worktree(&dir))
    }

    /// Commit on the runner and bring the result into the local role worktree.
    pub(crate) async fn remote_sync_down(&self, runner: &str, idea: &str, role: Role, wt: &Path, title: &str) -> Result<()> {
        let c = self.runner_client(runner)?;
        let branch=worktree::git(wt,&["symbolic-ref","--short","HEAD"])?.trim().to_owned();
        let leaf=branch.strip_prefix(&format!("studio/{idea}/")).context("Unexpected worker branch")?;
        let dir=if leaf==role.dir(){remote::worktree_dir(idea,role)}else{
            anyhow::ensure!(leaf.starts_with(&format!("{}-task-",role.dir())) && leaf.bytes().all(|c|c.is_ascii_alphanumeric()||c==b'-'),"Unexpected task branch");
            leaf.to_owned()
        };
        if let Some(head) = c.sync_down(&dir, &branch, wt, &format!("{role}: {title} ({idea}) [runner {runner}]")).await? {
            self.log(Level::Info, &format!("runner:{runner}"), format!("{idea}/{}: fetched {}", role.dir(), &head[..head.len().min(10)]));
        }
        Ok(())
    }

    async fn remote_server(&self, runner: &str) -> Result<Arc<CodexAppServer>> {
        let mut g = self.runners.servers.lock().await;
        if let Some(s) = g.get(runner) {
            if s.is_alive() {
                return Ok(s.clone());
            }
        }
        let c = self.runner_client(runner)?;
        if c.runner.codex.is_none() {
            bail!("runner `{runner}` has no codex — install the Codex CLI there and run `codex login` on it, then probe again");
        }
        let mut opts = SpawnOptions::new(&self.paths.root);
        opts.launcher = Some(c.codex_launcher()?);
        // no local secrets go to the runner: its codex uses its own `codex login`
        opts.env = vec![];
        let s = CodexAppServer::spawn(opts).await.with_context(|| format!("starting codex app-server on runner `{runner}` (is `codex login` done there?)"))?;
        let mut rx = s.subscribe_all();
        let tx = self.events.clone();
        let gate = self.gate.clone();
        let mut timeline = crate::timeline::Recorder::new(self.db.clone());
        let src = format!("runner:{runner}");
        tokio::spawn(async move {
            while let Some(ev) = rx.recv().await {
                timeline.on_event(&ev);
                let e = match ev {
                    ServerEvent::Notification { method, params } => {
                        if method == crate::codex::protocol::method::ACCOUNT_RATE_LIMITS_UPDATED {
                            if let Ok(n) = serde_json::from_value::<crate::codex::protocol::AccountRateLimitsUpdatedNotification>(params.clone()) {
                                gate.on_snapshot(n.rate_limits);
                            }
                        }
                        StudioEvent::Rpc { ts: crate::db::now_ms(), thread_id: params.get("threadId").and_then(Value::as_str).map(str::to_owned), method, raw: params.to_string().into() }
                    }
                    ServerEvent::Request { method, params, .. } => {
                        StudioEvent::Rpc { ts: crate::db::now_ms(), thread_id: params.get("threadId").and_then(Value::as_str).map(str::to_owned), method: format!("⇠ {method}"), raw: params.to_string().into() }
                    }
                    ServerEvent::TextProgressDropped { .. } => continue,
                    ServerEvent::Stderr(line) => StudioEvent::log(Level::Debug, src.clone(), line),
                    ServerEvent::Exited(code) => StudioEvent::log(Level::Error, src.clone(), format!("remote app-server exited ({code:?})")),
                };
                if tx.send(e).await.is_err() {
                    break;
                }
            }
        });
        g.insert(runner.to_owned(), s.clone());
        self.log(Level::Info, &format!("runner:{runner}"), "remote codex app-server started (over ssh stdio)");
        Ok(s)
    }

    pub(super) fn sweep_remote_sessions(&self){
        if let Ok(mut pool)=self.runners.sessions.try_lock(){
            let running=self.running.lock();
            pool.retain(|(key,_,_),s|Arc::strong_count(s)>1 || key.split_once('\u{1f}').is_some_and(|(id,task)|running.contains(&(id.to_owned(),task.to_owned()))));
        }
    }

    /// Agent session on the runner, working in `remote_wt`. The studio MCP server is attached only
    /// when the runner has `gamedev-studio-mcp`; project-local MCP servers are not.
    pub(crate) async fn remote_session_for(&self, runner: &str, idea: &str, role: Role, remote_wt: &str, task:&str) -> Result<SharedSession> {
        let key = (format!("{idea}\u{1f}{task}"), role, runner.to_owned());
        let cached = self.runners.sessions.lock().await.get(&key).cloned();
        if let Some(s) = cached {
            if s.lock().await.server().is_alive() { return Ok(s); }
        }
        let c = self.runner_client(runner)?;
        let server = self.remote_server(runner).await?;
        let mut spec = self.spec(role, Some(idea), Some(task), Path::new(remote_wt), SandboxMode::WorkspaceWrite, None);
        spec.extra_mcp.clear();
        spec.mcp = c.runner.studio_mcp.clone().map(|exe| McpBinding { exe: exe.into(), project_root: remote_wt.into(), persona: None });
        if spec.mcp.is_none() {
            self.log(Level::Warn, &format!("runner:{runner}"), "gamedev-studio-mcp is not installed on the runner — the agent works without the studio's Unity tools there");
        }
        let s = AgentSession::start(server, spec.clone()).await?;
        self.db.record_thread(&s.thread_id, Some(idea), Some(task), role, Path::new(remote_wt), None)?;
        (self.sink(role, Some(idea.into()), None))(AgentEvent::ThreadStarted { thread_id: s.thread_id.clone() });
        let s = Arc::new(tokio::sync::Mutex::new(s));
        self.runners.sessions.lock().await.insert(key, s.clone());
        Ok(s)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// Fake OpenSSH client: records argv, skips options, runs the remote command locally.
    const FAKE_SSH: &str = r#"#!/bin/sh
printf '%s\n' "ARGV $*" >> "$(dirname "$0")/ssh.log"
while [ $# -gt 0 ]; do
  case "$1" in
    -T|-x|-4|-6|-q|-v|-n) shift ;;
    -o|-p|-i|-l|-F|-E) shift 2 ;;
    -o*|-p*) shift ;;
    --) shift; break ;;
    -*) shift ;;
    *) break ;;
  esac
done
shift
exec sh -c "$*"
"#;

    /// Fake scp: `scp [opts] -- host:/path localdir` → `cp -R /path localdir/`.
    const FAKE_SCP: &str = r#"#!/bin/sh
printf '%s\n' "ARGV $*" >> "$(dirname "$0")/scp.log"
while [ $# -gt 2 ]; do shift; done
src="${1#*:}"
cp -R "$src" "$2/"
"#;

    /// Fake Unity: writes the bridge response and a player at the request's outputPath.
    const FAKE_UNITY: &str = r#"#!/bin/sh
echo "fake unity $*"
req=""; resp=""
while [ $# -gt 0 ]; do
  case "$1" in
    -agentbridgeRequest) req="$2"; shift 2 ;;
    -agentbridgeResponse) resp="$2"; shift 2 ;;
    *) shift ;;
  esac
done
out=$(sed -n 's/.*"outputPath":"\([^"]*\)".*/\1/p' "$req")
mkdir -p "$(dirname "$out")"
echo player > "$out"
echo "Build succeeded"
printf '%s' '{"protocol":1,"id":"x","ok":true,"result":{"result":"Succeeded"},"logs":[],"durationMs":5}' > "$resp"
"#;

    fn write_exe(p: &Path, body: &str) {
        std::fs::write(p, body).unwrap();
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn git(dir: &Path, args: &[&str]) {
        let st = std::process::Command::new("git").arg("-C").arg(dir).args(args).status().unwrap();
        assert!(st.success(), "git {args:?}");
    }

    /// Spawning a just-written script can briefly fail with ETXTBSY while another test thread
    /// forks; retry the whole call like the blender test does.
    async fn retry<T, F: std::future::Future<Output = Result<T>>>(mut f: impl FnMut() -> F) -> Result<T> {
        let mut n = 0;
        loop {
            match f().await {
                Err(e) if n < 50 && format!("{e:#}").contains("Text file busy") => {
                    n += 1;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                r => return r,
            }
        }
    }

    #[tokio::test]
    async fn build_flow_over_a_fake_ssh() {
        let t = tempfile::tempdir().unwrap();
        let bin = t.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let ssh = bin.join("ssh");
        let scp = bin.join("scp");
        let unity = bin.join("Unity");
        write_exe(&ssh, FAKE_SSH);
        write_exe(&scp, FAKE_SCP);
        write_exe(&unity, FAKE_UNITY);
        // a tiny "Unity project" repo
        let repo = t.path().join("Game");
        std::fs::create_dir_all(repo.join("Assets")).unwrap();
        std::fs::create_dir_all(repo.join("ProjectSettings")).unwrap();
        std::fs::write(repo.join("Assets/a.txt"), "hi").unwrap();
        std::fs::write(repo.join("ProjectSettings/ProjectVersion.txt"), "m_EditorVersion: 6000.0.32f1\n").unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "add", "-A"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "init"]);

        let workdir = t.path().join("runner").display().to_string();
        let runner = Runner {
            name: "box".into(),
            target: "me@box".into(),
            port: Some(2222),
            workdir,
            enabled: true,
            os: RemoteOs::Linux,
            unity_editors: vec![remote::RemoteEditor { version: "6000.0.32f1".into(), path: unity.display().to_string() }],
            git: Some("git".into()),
            probed_ms: Some(1),
            ..Default::default()
        };
        let cfg = RunnersConfig { runners: vec![runner.clone()], ssh_program: Some(ssh.clone()), scp_program: Some(scp.clone()), ..Default::default() };
        let logs = Arc::new(Mutex::new(Vec::<String>::new()));
        let l2 = logs.clone();
        let log: LogFn = Arc::new(move |_, m| l2.lock().push(m));
        let c = RunnerClient::new(cfg, runner, "Game-1234abcd".into(), log, Arc::new(RemoteState::default()));
        let build_root = repo.join("Builds");
        let out = retry(|| c.build(&repo, "HEAD", "studio-runner/head", BuildTarget::Linux64, true, "Game", Some("6000.0.32f1"), &build_root)).await.unwrap();
        assert_eq!(out, build_root.join("Linux/Game.x86_64"));
        assert_eq!(std::fs::read_to_string(&out).unwrap().trim(), "player");
        assert!(!build_root.join(".runner-box-incoming").exists(), "staging cleaned up");
        assert!(logs.lock().iter().any(|l| l.contains("Build succeeded")), "Unity log streamed back: {:?}", logs.lock());
        // the runner has the mirror and a checkout on its own branch
        let rwt = t.path().join("runner/Game-1234abcd/wt/build");
        assert!(rwt.join("Assets/a.txt").is_file());
        let head = std::process::Command::new("git").arg("-C").arg(&rwt).args(["rev-parse", "--abbrev-ref", "HEAD"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&head.stdout).trim(), "runner/studio-runner/head");
        // every ssh call was hardened and used one quoted command
        let argv = std::fs::read_to_string(bin.join("ssh.log")).unwrap();
        assert!(argv.lines().filter(|l| l.starts_with("ARGV ")).all(|l| l.contains("StrictHostKeyChecking=yes") && l.contains("BatchMode=yes")), "{argv}");
        assert!(!argv.contains("StrictHostKeyChecking=no") && !argv.contains(" -L ") && !argv.contains(" -R "));
        assert!(argv.contains("git-receive-pack"), "git push went over the same hardened ssh: {argv}");
        let scp_argv = std::fs::read_to_string(bin.join("scp.log")).unwrap();
        assert!(scp_argv.contains("-P 2222") && scp_argv.contains("me@box:"), "{scp_argv}");

        // agent-style round trip: work on the runner, bring it back
        git(&repo, &["checkout", "-q", "-b", "studio/idea-0001-x/unity-systems"]);
        retry(|| c.push(&repo, "HEAD", "studio/idea-0001-x/unity-systems")).await.unwrap();
        let dir = remote::worktree_dir("idea-0001-x", Role::UnitySystems);
        retry(|| c.checkout(&dir, "studio/idea-0001-x/unity-systems")).await.unwrap();
        let rw = PathBuf::from(c.remote_worktree(&dir));
        std::fs::write(rw.join("Assets/new.cs"), "class X {}").unwrap();
        let head = retry(|| c.sync_down(&dir, "studio/idea-0001-x/unity-systems", &repo, "unity-systems: it's done")).await.unwrap();
        assert!(head.is_some());
        assert_eq!(std::fs::read_to_string(repo.join("Assets/new.cs")).unwrap(), "class X {}");
        // nothing new → no fetch
        assert_eq!(retry(|| c.sync_down(&dir, "studio/idea-0001-x/unity-systems", &repo, "again")).await.unwrap(), None);
    }

    #[tokio::test]
    async fn failed_build_reports_the_bridge_error_and_cancel_kills() {
        let t = tempfile::tempdir().unwrap();
        let bin = t.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let ssh = bin.join("ssh");
        write_exe(&ssh, FAKE_SSH);
        let bad_unity = bin.join("BadUnity");
        write_exe(
            &bad_unity,
            "#!/bin/sh\nwhile [ $# -gt 0 ]; do [ \"$1\" = -agentbridgeResponse ] && resp=\"$2\"; shift; done\necho 'error CS1002: ; expected'\nprintf '%s' '{\"ok\":false,\"error\":\"Scripts have compiler errors\"}' > \"$resp\"\nexit 1\n",
        );
        let slow_unity = bin.join("SlowUnity");
        write_exe(&slow_unity, "#!/bin/sh\nexec sleep 30\n");
        let repo = t.path().join("G");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(repo.join("f"), "x").unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "add", "-A"]);
        git(&repo, &["-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", "init"]);
        let mut runner = Runner { name: "box".into(), target: "box".into(), workdir: t.path().join("w").display().to_string(), enabled: true, os: RemoteOs::Linux, probed_ms: Some(1), ..Default::default() };
        let cfg = RunnersConfig { runners: vec![runner.clone()], ssh_program: Some(ssh), ..Default::default() };
        let state = Arc::new(RemoteState::default());
        // no Unity on the runner → clear error before anything is sent
        let c = RunnerClient::new(cfg.clone(), runner.clone(), "g".into(), Arc::new(|_, _| {}), state.clone());
        let e = c.build(&repo, "HEAD", "x", BuildTarget::Linux64, true, "G", None, t.path()).await.unwrap_err();
        assert!(format!("{e:#}").contains("no Unity Editor"));
        // iOS needs a Mac runner
        let e = c.build(&repo, "HEAD", "x", BuildTarget::Ios, true, "G", None, t.path()).await.unwrap_err();
        assert!(format!("{e:#}").contains("Linux"), "{e:#}");
        // the bridge's error comes back
        runner.unity_editors = vec![remote::RemoteEditor { version: "6000.0.1f1".into(), path: bad_unity.display().to_string() }];
        let c = RunnerClient::new(cfg.clone(), runner.clone(), "g".into(), Arc::new(|_, _| {}), state.clone());
        let e = retry(|| c.build(&repo, "HEAD", "x", BuildTarget::Linux64, true, "G", None, t.path())).await.unwrap_err();
        assert!(format!("{e:#}").contains("Scripts have compiler errors"), "{e:#}");
        // Cancel from the UI: the session closes and the remote pid gets `kill`
        runner.unity_editors[0].path = slow_unity.display().to_string();
        let c = RunnerClient::new(cfg, runner, "g".into(), Arc::new(|_, _| {}), state.clone());
        let c2 = c.clone();
        let h = tokio::spawn(async move {
            retry(|| {
                c2.op(
                    RemoteOp::UnityTests { project: "g".into(), dir: "build".into(), unity: c2.runner.unity_editors[0].path.clone(), platform: TestPlatform::EditMode, id: "t1".into() },
                    true,
                    "tests",
                    Duration::from_secs(60),
                )
            })
            .await
        });
        let mut id = None;
        for _ in 0..250 {
            if let Some(a) = state.active().into_iter().find(|a| a.what == "tests" && a.pid.is_some()) {
                id = Some(a.id);
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let id = id.expect("the op registered with its remote pid");
        let started = std::time::Instant::now();
        assert!(state.cancel(id));
        let o = h.await.unwrap().unwrap();
        assert!(o.cancelled && !o.ok);
        assert!(started.elapsed() < Duration::from_secs(20), "cancel is prompt");
        assert!(state.active().is_empty());
        let log = std::fs::read_to_string(bin.join("ssh.log")).unwrap();
        assert!(log.contains(&format!("kill -TERM {}", o.pid.unwrap())), "remote pid killed: {log}");
    }

    #[tokio::test]
    async fn trust_appends_only_new_entries() {
        let t = tempfile::tempdir().unwrap();
        let kh = t.path().join(".ssh/known_hosts");
        let check = HostKeyCheck { entries: vec!["box ssh-ed25519 AAAA".into()], known_hosts: kh.clone(), ..Default::default() };
        assert_eq!(trust_host_key(&check).unwrap(), 1);
        assert_eq!(trust_host_key(&check).unwrap(), 0, "idempotent");
        assert_eq!(std::fs::read_to_string(&kh).unwrap(), "box ssh-ed25519 AAAA\n");
    }
}
