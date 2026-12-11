//! Remote runners: hand builds, Unity test runs and agent work to a more powerful machine
//! over the user's own OpenSSH client.
//!
//! Security model (see `docs/runners.md`):
//! * Only the system `ssh` / `scp` binaries are used, with the user's own keys, agent and
//!   `~/.ssh/config`. The studio never stores passwords or private keys.
//! * Host keys are always verified (`StrictHostKeyChecking=yes`, `BatchMode=yes`). An unknown
//!   host is shown with its fingerprint and only trusted after an explicit click
//!   ([`known_hosts_entries`]) — or the user runs `ssh <host>` once in a terminal.
//! * No port forwarding of any kind (`ClearAllForwardings=yes`, no agent / X11 forwarding)
//!   and no listener on either side: logs stream back over the ssh session's stdout and
//!   `codex app-server` speaks JSON-RPC over that session's stdin/stdout.
//! * Every remote command comes from the fixed [`RemoteOp`] allowlist. Every value that ends
//!   up in a remote command is validated ([`safe_component`], [`safe_ref`], [`safe_remote_path`])
//!   **and** quoted ([`sh_quote`] / [`ps_quote`]); Windows scripts are sent as
//!   `-EncodedCommand` (base64 UTF-16LE) so cmd.exe never parses them.
//! * Runners are added explicitly in Settings → Runners and do nothing until enabled.

use crate::roles::Role;
use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// `[runners]` in the machine config (runner hosts are machine-specific, never in project.toml).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunnersConfig {
    pub runners: Vec<Runner>,
    pub policy: RunnerPolicy,
    /// OpenSSH client programs (tests point these at fakes). Default `ssh` / `scp` from PATH.
    pub ssh_program: Option<PathBuf>,
    pub scp_program: Option<PathBuf>,
}

/// Where work runs by default. Per-task "Run on" choices override `agents`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RunnerPolicy {
    /// Runner that does every player build ("builds always remote"); `None` = this machine.
    pub builds: Option<String>,
    /// Runner for Unity test runs started from Settings → Runners / the QA panel.
    pub tests: Option<String>,
    /// Role → runner for agent tasks (only roles with their own worktree can run remotely).
    pub agents: BTreeMap<Role, String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RemoteOs {
    #[default]
    Unknown,
    Linux,
    Macos,
    Windows,
}

impl RemoteOs {
    pub fn is_windows(self) -> bool {
        self == RemoteOs::Windows
    }
    pub fn label(self) -> &'static str {
        match self {
            RemoteOs::Unknown => "unknown OS",
            RemoteOs::Linux => "Linux",
            RemoteOs::Macos => "macOS",
            RemoteOs::Windows => "Windows",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct RemoteEditor {
    pub version: String,
    pub path: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Runner {
    /// Short name shown in the UI and stored in policies (`buildbox`).
    pub name: String,
    /// ssh destination: `user@host`, `host`, or a `Host` alias from `~/.ssh/config`.
    pub target: String,
    pub port: Option<u16>,
    /// Absolute folder on the runner that holds the mirrors and worktrees (`/home/me/studio-runner`).
    pub workdir: String,
    /// Nothing ever runs on a runner that is not enabled.
    pub enabled: bool,
    // ---- filled by Probe ----
    pub os: RemoteOs,
    pub arch: String,
    pub unity_editors: Vec<RemoteEditor>,
    pub codex: Option<String>,
    pub studio_mcp: Option<String>,
    pub git: Option<String>,
    pub gpu: Option<String>,
    pub probed_ms: Option<i64>,
}

impl RunnersConfig {
    pub fn get(&self, name: &str) -> Option<&Runner> {
        self.runners.iter().find(|r| r.name == name)
    }

    pub fn get_mut(&mut self, name: &str) -> Option<&mut Runner> {
        self.runners.iter_mut().find(|r| r.name == name)
    }

    /// An enabled runner by name (errors explain why it can't be used).
    pub fn enabled(&self, name: &str) -> Result<&Runner> {
        let r = self.get(name).with_context(|| format!("no runner named `{name}` (Settings → Runners)"))?;
        if !r.enabled {
            bail!("runner `{name}` is disabled — enable it in Settings → Runners first");
        }
        Ok(r)
    }

    pub fn ssh(&self) -> PathBuf {
        self.ssh_program.clone().unwrap_or_else(|| "ssh".into())
    }

    pub fn scp(&self) -> PathBuf {
        self.scp_program.clone().unwrap_or_else(|| "scp".into())
    }

    pub fn validate(&self) -> Result<()> {
        let mut seen = std::collections::BTreeSet::new();
        for r in &self.runners {
            r.validate()?;
            if !seen.insert(r.name.as_str()) {
                bail!("two runners are named `{}`", r.name);
            }
        }
        let known = |n: &str| self.runners.iter().any(|r| r.name == n);
        for n in self.policy.builds.iter().chain(self.policy.tests.iter()).chain(self.policy.agents.values()) {
            if !known(n) {
                bail!("runner policy refers to unknown runner `{n}`");
            }
        }
        for role in self.policy.agents.keys() {
            if !role.needs_worktree() {
                bail!("{} works in your project folder (no worktree), so it can't run on a remote runner", role.display_name());
            }
        }
        Ok(())
    }
}

impl Runner {
    pub fn validate(&self) -> Result<()> {
        if !safe_component(&self.name) {
            bail!("runner name `{}` may only use letters, digits, `-`, `_` and `.`", self.name);
        }
        if !safe_target(&self.target) {
            bail!("runner `{}`: ssh destination `{}` must look like `user@host`, `host` or an ~/.ssh/config alias", self.name, self.target);
        }
        if !safe_remote_path(&self.workdir) {
            bail!(
                "runner `{}`: working folder `{}` must be an absolute path (`/home/me/studio-runner` or `C:/studio-runner`) without spaces, quotes or shell characters",
                self.name,
                self.workdir
            );
        }
        if self.port == Some(0) {
            bail!("runner `{}`: port 0 is not valid", self.name);
        }
        Ok(())
    }

    /// The editor matching `version` exactly, else the newest one the probe found.
    pub fn editor_for(&self, version: Option<&str>) -> Option<&RemoteEditor> {
        if let Some(v) = version {
            if let Some(e) = self.unity_editors.iter().find(|e| e.version == v) {
                return Some(e);
            }
        }
        self.unity_editors.iter().max_by(|a, b| version_key(&a.version).cmp(&version_key(&b.version)))
    }

    /// `<workdir>/<project slug>` — every project gets its own mirror on a shared runner.
    pub fn project_root(&self, project_slug: &str) -> String {
        rjoin(&self.workdir, project_slug)
    }

    /// `ssh://` URL of the project's bare mirror, used by `git push` / `git fetch`.
    pub fn git_url(&self, project_slug: &str) -> String {
        let mut path = rjoin(&self.project_root(project_slug), "repo.git");
        if !path.starts_with('/') {
            path.insert(0, '/'); // ssh://host/C:/x
        }
        match self.port {
            Some(p) => format!("ssh://{}:{p}{path}", self.target),
            None => format!("ssh://{}{path}", self.target),
        }
    }

    pub fn summary(&self) -> String {
        if self.probed_ms.is_none() {
            return "not probed yet".into();
        }
        let editors = if self.unity_editors.is_empty() { "no Unity Editor".to_owned() } else { self.unity_editors.iter().map(|e| e.version.as_str()).collect::<Vec<_>>().join(", ") };
        format!(
            "{} {} · Unity {editors} · codex {} · studio MCP {} · GPU {}",
            self.os.label(),
            self.arch,
            if self.codex.is_some() { "✓" } else { "✗" },
            if self.studio_mcp.is_some() { "✓" } else { "✗" },
            self.gpu.as_deref().unwrap_or("?")
        )
    }
}

fn version_key(v: &str) -> Vec<u64> {
    v.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).map(|s| s.parse().unwrap_or(0)).collect()
}

// ------------------------------------------------------------------ validation

/// A single path component / name: `[A-Za-z0-9._-]+`, not `.`/`..`, not starting with `-`.
pub fn safe_component(s: &str) -> bool {
    !s.is_empty() && s.len() <= 128 && s != "." && s != ".." && !s.starts_with('-') && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
}

/// ssh destination: `[user@]host` or an alias; no leading `-` (could be read as an option).
pub fn safe_target(s: &str) -> bool {
    let ok_part = |p: &str| !p.is_empty() && !p.starts_with('-') && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b));
    let parts_ok = match s.split_once('@') {
        Some((u, h)) => ok_part(u) && ok_part(h),
        None => ok_part(s),
    };
    parts_ok && s.len() <= 255
}

/// Git ref/branch name we are willing to send: `[A-Za-z0-9._/-]`, no `..`, `//`, leading
/// `-`/`/`, trailing `/` or `.lock`.
pub fn safe_ref(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 200
        && !s.starts_with('-')
        && !s.starts_with('/')
        && !s.ends_with('/')
        && !s.ends_with(".lock")
        && !s.contains("..")
        && !s.contains("//")
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
}

/// Absolute remote path made of safe characters only (`/a/b`, `C:/a/b`, `C:\a\b`).
pub fn safe_remote_path(s: &str) -> bool {
    let b = s.as_bytes();
    let abs = s.starts_with('/') || (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\'));
    abs && s.len() <= 400
        && !s.split(['/', '\\']).any(|c| c == "..")
        && s.bytes().all(|c| c.is_ascii_alphanumeric() || b"._-/\\:".contains(&c))
        && s.get(2..).is_none_or(|t| !t.contains(':'))
}

/// Join remote path parts with `/` (Windows accepts forward slashes too).
pub fn rjoin(base: &str, part: &str) -> String {
    let base = base.trim_end_matches(['/', '\\']);
    format!("{base}/{}", part.trim_start_matches(['/', '\\']))
}

/// `<dir name>-<8 hex of the full path>` — stable per project, safe as a path component.
pub fn project_slug(root: &Path) -> String {
    use sha2::{Digest, Sha256};
    let name: String = root
        .file_name()
        .map(|n| n.to_string_lossy().chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' }).collect())
        .unwrap_or_else(|| "project".into());
    let name = name.trim_matches('-').chars().take(40).collect::<String>();
    let h = Sha256::digest(root.to_string_lossy().as_bytes());
    let hex: String = h.iter().take(4).map(|b| format!("{b:02x}")).collect();
    format!("{}-{hex}", if name.is_empty() { "project" } else { &name })
}

// ------------------------------------------------------------------ quoting

/// POSIX single-quoted literal: safe for any byte except NUL.
pub fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// PowerShell single-quoted (verbatim) literal: only `'` is special and is doubled.
pub fn ps_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''").replace(['\u{2018}', '\u{2019}', '\u{201A}', '\u{201B}'], "''"))
}

/// `powershell -EncodedCommand` payload: base64 of the UTF-16LE script.
pub fn ps_encode(script: &str) -> String {
    use base64::Engine as _;
    let bytes: Vec<u8> = script.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

// ------------------------------------------------------------------ operations

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TestPlatform {
    EditMode,
    PlayMode,
}

impl TestPlatform {
    pub fn id(self) -> &'static str {
        match self {
            TestPlatform::EditMode => "EditMode",
            TestPlatform::PlayMode => "PlayMode",
        }
    }
}

/// The fixed set of things the studio may run on a runner.
#[derive(Debug, Clone, PartialEq)]
pub enum RemoteOp {
    /// OS, CPU, Unity Editors, codex, gamedev-studio-mcp, git, GPU.
    Probe,
    /// Create `<root>` and the bare mirror `<root>/repo.git` (idempotent).
    PrepareRepo { project: String },
    /// Make `<root>/wt/<dir>` a clean checkout of `branch` on the runner's own `runner/<branch>`.
    Checkout { project: String, dir: String, branch: String },
    /// Commit everything in `<root>/wt/<dir>` (if anything changed); prints `GDS_HEAD <sha>`.
    CommitAll { project: String, dir: String, message: String },
    /// Unity batch mode with the bridge's `BatchEntry` (same as the local headless path),
    /// `-logFile -` so the Editor log streams back. Prints `GDS_PID <pid>` first.
    UnityBatch { project: String, dir: String, unity: String, build_target: String, id: String, request_json: String },
    /// `-runTests` in batch mode; results XML at `<root>/batch/<id>.tests.xml`.
    UnityTests { project: String, dir: String, unity: String, platform: TestPlatform, id: String },
    /// Print a file below `<root>/batch/` (bridge responses, test results).
    ReadBatchFile { project: String, file: String },
    /// `codex app-server` over this ssh session's stdio (JSON-RPC), started in `<root>`.
    CodexAppServer { project: String, codex: Option<String>, overrides: Vec<(String, String)> },
    /// Stop a process this studio started (from its `GDS_PID` line).
    Kill { pid: u32 },
}

impl RemoteOp {
    pub fn name(&self) -> &'static str {
        match self {
            RemoteOp::Probe => "probe",
            RemoteOp::PrepareRepo { .. } => "prepare",
            RemoteOp::Checkout { .. } => "checkout",
            RemoteOp::CommitAll { .. } => "commit",
            RemoteOp::UnityBatch { .. } => "unity-batch",
            RemoteOp::UnityTests { .. } => "unity-tests",
            RemoteOp::ReadBatchFile { .. } => "read",
            RemoteOp::CodexAppServer { .. } => "codex",
            RemoteOp::Kill { .. } => "kill",
        }
    }

    fn validate(&self) -> Result<()> {
        let comp = |what: &str, v: &str| -> Result<()> {
            if !safe_component(v) {
                bail!("refusing to send {what} `{v}` to a runner (only letters, digits, `-`, `_`, `.`)");
            }
            Ok(())
        };
        match self {
            RemoteOp::Probe | RemoteOp::Kill { .. } => {}
            RemoteOp::PrepareRepo { project } => comp("project", project)?,
            RemoteOp::Checkout { project, dir, branch } => {
                comp("project", project)?;
                comp("folder", dir)?;
                if !safe_ref(branch) {
                    bail!("refusing to send branch `{branch}` to a runner");
                }
            }
            RemoteOp::CommitAll { project, dir, message } => {
                comp("project", project)?;
                comp("folder", dir)?;
                if message.contains('\0') {
                    bail!("commit message contains NUL");
                }
            }
            RemoteOp::UnityBatch { project, dir, unity, build_target, id, request_json } => {
                comp("project", project)?;
                comp("folder", dir)?;
                comp("request id", id)?;
                comp("build target", build_target)?;
                if !safe_remote_path(unity) && !safe_remote_path_with_spaces(unity) {
                    bail!("runner Unity path `{unity}` is not a plain absolute path");
                }
                if request_json.contains('\0') {
                    bail!("request contains NUL");
                }
            }
            RemoteOp::UnityTests { project, dir, unity, id, .. } => {
                comp("project", project)?;
                comp("folder", dir)?;
                comp("request id", id)?;
                if !safe_remote_path(unity) && !safe_remote_path_with_spaces(unity) {
                    bail!("runner Unity path `{unity}` is not a plain absolute path");
                }
            }
            RemoteOp::ReadBatchFile { project, file } => {
                comp("project", project)?;
                comp("file", file)?;
            }
            RemoteOp::CodexAppServer { project, codex, overrides } => {
                comp("project", project)?;
                if let Some(c) = codex {
                    if !safe_remote_path(c) && !safe_remote_path_with_spaces(c) {
                        bail!("runner codex path `{c}` is not a plain absolute path");
                    }
                }
                for (k, v) in overrides {
                    if !k.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) || v.contains('\0') || v.contains('\n') {
                        bail!("refusing codex override `{k}`");
                    }
                }
            }
        }
        Ok(())
    }
}

/// Editor paths found by the probe may contain spaces (`/Applications/Unity/Hub/Editor/6000.0.1f1/Unity.app/…`,
/// `C:/Program Files/Unity/…`). They are always quoted, never interpolated unquoted.
fn safe_remote_path_with_spaces(s: &str) -> bool {
    safe_remote_path(&s.replace(' ', "_").replace(['(', ')'], "_"))
}

/// Script text for `op` on a runner with `os` rooted at `workdir`. POSIX sh for Linux/macOS
/// (and the first probe), PowerShell for Windows.
pub fn script(op: &RemoteOp, os: RemoteOs, workdir: &str) -> Result<String> {
    op.validate()?;
    if !safe_remote_path(workdir) {
        bail!("runner working folder `{workdir}` is not a plain absolute path");
    }
    Ok(if os.is_windows() { ps_script(op, workdir) } else { sh_script(op, workdir) })
}

const GIT_ID: &str = "-c user.name=Studio-Runner -c user.email=runner@gamedev-studio.invalid";
const RUNNER_BRANCH_PREFIX: &str = "runner/";

/// The runner's own branch for `branch` (results come back from here via `git fetch`).
pub fn runner_branch(branch: &str) -> String {
    format!("{RUNNER_BRANCH_PREFIX}{branch}")
}

fn sh_script(op: &RemoteOp, workdir: &str) -> String {
    let q = sh_quote;
    let root = |p: &str| rjoin(workdir, p);
    match op {
        RemoteOp::Probe => [
            r#"echo "GDS_OS=$(uname -s)""#,
            r#"echo "GDS_ARCH=$(uname -m)""#,
            r#"command -v git >/dev/null 2>&1 && echo "GDS_GIT=$(git --version)""#,
            r#"command -v codex >/dev/null 2>&1 && echo "GDS_CODEX=$(command -v codex)""#,
            r#"command -v gamedev-studio-mcp >/dev/null 2>&1 && echo "GDS_MCP=$(command -v gamedev-studio-mcp)""#,
            r#"for d in "$HOME"/Unity/Hub/Editor/*/Editor/Unity /opt/unity/Editor/Unity /Applications/Unity/Hub/Editor/*/Unity.app/Contents/MacOS/Unity; do [ -x "$d" ] && echo "GDS_UNITY=$d"; done"#,
            r#"if command -v nvidia-smi >/dev/null 2>&1; then echo "GDS_GPU=$(nvidia-smi --query-gpu=name --format=csv,noheader 2>/dev/null | head -n 1)"; elif [ "$(uname -s)" = Darwin ]; then echo "GDS_GPU=$(system_profiler SPDisplaysDataType 2>/dev/null | awk -F': ' '/Chipset Model/{print $2; exit}')"; elif command -v lspci >/dev/null 2>&1; then echo "GDS_GPU=$(lspci 2>/dev/null | grep -iE 'vga|3d' | head -n 1 | cut -d: -f3-)"; fi"#,
            r#"echo GDS_DONE"#,
        ]
        .join("\n"),
        RemoteOp::PrepareRepo { project } => {
            let r = root(project);
            format!(
                "set -e\nmkdir -p {wt} {batch}\n[ -d {bare} ] || git init -q --bare {bare}\necho GDS_OK",
                wt = q(&rjoin(&r, "wt")),
                batch = q(&rjoin(&r, "batch")),
                bare = q(&rjoin(&r, "repo.git"))
            )
        }
        RemoteOp::Checkout { project, dir, branch } => {
            let r = root(project);
            let bare = rjoin(&r, "repo.git");
            let wt = rjoin(&rjoin(&r, "wt"), dir);
            format!(
                "set -e\nif [ ! -d {wt}/.git ] && [ ! -f {wt}/.git ]; then git -C {bare} worktree prune; git -C {bare} worktree add -q -f -B {rb} {wt} {b}; fi\ncd {wt}\ngit reset -q --hard\ngit clean -fdq -e Library -e Temp -e Logs -e obj -e UserSettings\ngit checkout -q -B {rb} {b}\necho \"GDS_HEAD $(git rev-parse HEAD)\"",
                wt = q(&wt),
                bare = q(&bare),
                rb = q(&runner_branch(branch)),
                b = q(&format!("refs/heads/{branch}"))
            )
        }
        RemoteOp::CommitAll { project, dir, message } => {
            let wt = rjoin(&rjoin(&root(project), "wt"), dir);
            format!(
                "set -e\ncd {wt}\ngit add -A\nif ! git diff --cached --quiet; then git {GIT_ID} commit -q -m {m}; fi\necho \"GDS_HEAD $(git rev-parse HEAD)\"",
                wt = q(&wt),
                m = q(message)
            )
        }
        RemoteOp::UnityBatch { project, dir, unity, build_target, id, request_json } => {
            let r = root(project);
            let wt = rjoin(&rjoin(&r, "wt"), dir);
            let batch = rjoin(&r, "batch");
            let req = rjoin(&batch, &format!("{id}.request.json"));
            let resp = rjoin(&batch, &format!("{id}.response.json"));
            format!(
                "set -e\nmkdir -p {batch}\nrm -f {resp}\nprintf '%s' {json} > {req}\necho \"GDS_PID $$\"\nexec {unity} -batchmode -nographics -projectPath {wt} -buildTarget {bt} -executeMethod Studio.AgentBridge.BatchEntry.Run -agentbridgeRequest {req} -agentbridgeResponse {resp} -logFile -",
                batch = q(&batch),
                resp = q(&resp),
                json = q(request_json),
                req = q(&req),
                unity = q(unity),
                wt = q(&wt),
                bt = q(build_target)
            )
        }
        RemoteOp::UnityTests { project, dir, unity, platform, id } => {
            let r = root(project);
            let wt = rjoin(&rjoin(&r, "wt"), dir);
            let batch = rjoin(&r, "batch");
            let xml = rjoin(&batch, &format!("{id}.tests.xml"));
            format!(
                "set -e\nmkdir -p {batch}\nrm -f {xml}\necho \"GDS_PID $$\"\nexec {unity} -batchmode -nographics -projectPath {wt} -runTests -testPlatform {p} -testResults {xml} -logFile -",
                batch = q(&batch),
                xml = q(&xml),
                unity = q(unity),
                wt = q(&wt),
                p = platform.id()
            )
        }
        RemoteOp::ReadBatchFile { project, file } => format!("cat {}", q(&rjoin(&rjoin(&root(project), "batch"), file))),
        RemoteOp::CodexAppServer { project, codex, overrides } => {
            let mut cmd = format!("exec {} app-server", codex.as_deref().map(q).unwrap_or_else(|| "codex".into()));
            for (k, v) in overrides {
                cmd.push_str(&format!(" -c {}", q(&format!("{k}={v}"))));
            }
            format!("set -e\nmkdir -p {r}\ncd {r}\n{cmd}", r = q(&root(project)))
        }
        RemoteOp::Kill { pid } => format!("kill -TERM {pid} 2>/dev/null || true\nsleep 3\nkill -KILL {pid} 2>/dev/null || true\necho GDS_OK"),
    }
}

fn ps_script(op: &RemoteOp, workdir: &str) -> String {
    let q = ps_quote;
    let root = |p: &str| rjoin(workdir, p);
    let pre = "$ErrorActionPreference = 'Stop'\n$ProgressPreference = 'SilentlyContinue'\n";
    let body = match op {
        RemoteOp::Probe => [
            "\"GDS_OS=Windows\"",
            "\"GDS_ARCH=$env:PROCESSOR_ARCHITECTURE\"",
            "if (Get-Command git -ErrorAction SilentlyContinue) { \"GDS_GIT=$(git --version)\" }",
            "$c = Get-Command codex -ErrorAction SilentlyContinue; if ($c) { \"GDS_CODEX=$($c.Source)\" }",
            "$m = Get-Command gamedev-studio-mcp -ErrorAction SilentlyContinue; if ($m) { \"GDS_MCP=$($m.Source)\" }",
            "Get-ChildItem -Path 'C:/Program Files/Unity/Hub/Editor/*/Editor/Unity.exe' -ErrorAction SilentlyContinue | ForEach-Object { \"GDS_UNITY=$($_.FullName)\" }",
            "$g = Get-CimInstance Win32_VideoController -ErrorAction SilentlyContinue | Select-Object -First 1; if ($g) { \"GDS_GPU=$($g.Name)\" }",
            "\"GDS_DONE\"",
        ]
        .join("\n"),
        RemoteOp::PrepareRepo { project } => {
            let r = root(project);
            format!(
                "New-Item -ItemType Directory -Force -Path {wt}, {batch} | Out-Null\nif (-not (Test-Path {bare})) {{ git init -q --bare {bare} }}\n\"GDS_OK\"",
                wt = q(&rjoin(&r, "wt")),
                batch = q(&rjoin(&r, "batch")),
                bare = q(&rjoin(&r, "repo.git"))
            )
        }
        RemoteOp::Checkout { project, dir, branch } => {
            let r = root(project);
            let bare = rjoin(&r, "repo.git");
            let wt = rjoin(&rjoin(&r, "wt"), dir);
            format!(
                "if (-not (Test-Path (Join-Path {wt} '.git'))) {{ git -C {bare} worktree prune; git -C {bare} worktree add -q -f -B {rb} {wt} {b} }}\nSet-Location -LiteralPath {wt}\ngit reset -q --hard\ngit clean -fdq -e Library -e Temp -e Logs -e obj -e UserSettings\ngit checkout -q -B {rb} {b}\n\"GDS_HEAD $(git rev-parse HEAD)\"",
                wt = q(&wt),
                bare = q(&bare),
                rb = q(&runner_branch(branch)),
                b = q(&format!("refs/heads/{branch}"))
            )
        }
        RemoteOp::CommitAll { project, dir, message } => {
            let wt = rjoin(&rjoin(&root(project), "wt"), dir);
            format!(
                "Set-Location -LiteralPath {wt}\ngit add -A\ngit diff --cached --quiet\nif ($LASTEXITCODE -ne 0) {{ git {GIT_ID} commit -q -m {m} }}\n\"GDS_HEAD $(git rev-parse HEAD)\"",
                wt = q(&wt),
                m = q(message)
            )
        }
        RemoteOp::UnityBatch { project, dir, unity, build_target, id, request_json } => {
            let r = root(project);
            let wt = rjoin(&rjoin(&r, "wt"), dir);
            let batch = rjoin(&r, "batch");
            let req = rjoin(&batch, &format!("{id}.request.json"));
            let resp = rjoin(&batch, &format!("{id}.response.json"));
            format!(
                "New-Item -ItemType Directory -Force -Path {batch} | Out-Null\nRemove-Item -LiteralPath {resp} -ErrorAction SilentlyContinue\n[IO.File]::WriteAllText({req}, {json})\n$p = Start-Process -FilePath {unity} -NoNewWindow -PassThru -ArgumentList @('-batchmode','-nographics','-projectPath',('\"' + {wt} + '\"'),'-buildTarget',{bt},'-executeMethod','Studio.AgentBridge.BatchEntry.Run','-agentbridgeRequest',('\"' + {req} + '\"'),'-agentbridgeResponse',('\"' + {resp} + '\"'),'-logFile','-')\n\"GDS_PID $($p.Id)\"\n$p.WaitForExit()\nexit $p.ExitCode",
                batch = q(&batch),
                resp = q(&resp),
                req = q(&req),
                json = q(request_json),
                unity = q(unity),
                wt = q(&wt),
                bt = q(build_target)
            )
        }
        RemoteOp::UnityTests { project, dir, unity, platform, id } => {
            let r = root(project);
            let wt = rjoin(&rjoin(&r, "wt"), dir);
            let batch = rjoin(&r, "batch");
            let xml = rjoin(&batch, &format!("{id}.tests.xml"));
            format!(
                "New-Item -ItemType Directory -Force -Path {batch} | Out-Null\nRemove-Item -LiteralPath {xml} -ErrorAction SilentlyContinue\n$p = Start-Process -FilePath {unity} -NoNewWindow -PassThru -ArgumentList @('-batchmode','-nographics','-projectPath',('\"' + {wt} + '\"'),'-runTests','-testPlatform','{p}','-testResults',('\"' + {xml} + '\"'),'-logFile','-')\n\"GDS_PID $($p.Id)\"\n$p.WaitForExit()\nexit $p.ExitCode",
                batch = q(&batch),
                xml = q(&xml),
                unity = q(unity),
                wt = q(&wt),
                p = platform.id()
            )
        }
        RemoteOp::ReadBatchFile { project, file } => format!("Get-Content -Raw -LiteralPath {}", q(&rjoin(&rjoin(&root(project), "batch"), file))),
        RemoteOp::CodexAppServer { project, codex, overrides } => {
            let mut args = vec!["'app-server'".to_owned()];
            for (k, v) in overrides {
                args.push("'-c'".into());
                args.push(q(&format!("{k}={v}")));
            }
            format!(
                "New-Item -ItemType Directory -Force -Path {r} | Out-Null\nSet-Location -LiteralPath {r}\n& {exe} {args}\nexit $LASTEXITCODE",
                r = q(&root(project)),
                exe = codex.as_deref().map(q).unwrap_or_else(|| "'codex'".into()),
                args = args.join(" ")
            )
        }
        RemoteOp::Kill { pid } => format!("Stop-Process -Id {pid} -Force -ErrorAction SilentlyContinue\n\"GDS_OK\""),
    };
    format!("{pre}{body}")
}

/// Hardening options for every ssh/scp/git-over-ssh connection.
pub const SSH_OPTIONS: &[&str] = &[
    "-o",
    "BatchMode=yes",
    "-o",
    "StrictHostKeyChecking=yes",
    "-o",
    "ClearAllForwardings=yes",
    "-o",
    "ForwardAgent=no",
    "-o",
    "ForwardX11=no",
    "-o",
    "ConnectTimeout=15",
    "-o",
    "ServerAliveInterval=30",
];

/// Full argv (without the program) for running `op` on `runner`.
pub fn ssh_args(runner: &Runner, op: &RemoteOp) -> Result<Vec<String>> {
    runner.validate()?;
    // The first probe does not know the OS yet: try POSIX sh; a Windows runner answers with
    // a cmd.exe error and is probed again with PowerShell (`probe_os = Windows`).
    let os = runner.os;
    let body = script(op, os, &runner.workdir)?;
    let mut a: Vec<String> = vec!["-T".into()];
    a.extend(SSH_OPTIONS.iter().map(|s| s.to_string()));
    if let Some(p) = runner.port {
        a.push("-p".into());
        a.push(p.to_string());
    }
    a.push("--".into());
    a.push(runner.target.clone());
    a.push(if os.is_windows() { format!("powershell -NoProfile -NonInteractive -EncodedCommand {}", ps_encode(&body)) } else { format!("sh -c {}", sh_quote(&body)) });
    Ok(a)
}

/// `GIT_SSH_COMMAND` for `git push` / `git fetch` to a runner (same hardening as [`ssh_args`]).
pub fn git_ssh_command(ssh_program: &Path) -> String {
    let prog = ssh_program.to_string_lossy();
    // git runs this through a shell: quote the program, the options are constants.
    let prog = if prog.bytes().all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b)) { prog.into_owned() } else { sh_quote(&prog) };
    format!("{prog} {}", SSH_OPTIONS.join(" "))
}

/// `scp` argv (without the program) copying a remote folder/file to `local_dir`.
pub fn scp_args(runner: &Runner, remote_path: &str, local_dir: &Path) -> Result<Vec<String>> {
    runner.validate()?;
    if !safe_remote_path(remote_path) {
        bail!("refusing to copy `{remote_path}` from a runner");
    }
    let mut a: Vec<String> = vec!["-r".into(), "-p".into()];
    a.extend(SSH_OPTIONS.iter().map(|s| s.to_string()));
    if let Some(p) = runner.port {
        a.push("-P".into());
        a.push(p.to_string());
    }
    a.push("--".into());
    a.push(format!("{}:{remote_path}", runner.target));
    a.push(local_dir.display().to_string());
    Ok(a)
}

// ------------------------------------------------------------------ parsing

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProbeResult {
    pub os: RemoteOs,
    pub arch: String,
    pub git: Option<String>,
    pub codex: Option<String>,
    pub studio_mcp: Option<String>,
    pub editors: Vec<RemoteEditor>,
    pub gpu: Option<String>,
    pub complete: bool,
}

pub fn parse_probe(out: &str) -> ProbeResult {
    let mut p = ProbeResult::default();
    for line in out.lines() {
        let line = line.trim_end_matches('\r');
        let Some((k, v)) = line.split_once('=') else {
            if line.trim() == "GDS_DONE" {
                p.complete = true;
            }
            continue;
        };
        let v = v.trim();
        let some = |v: &str| (!v.is_empty()).then(|| v.to_owned());
        match k.trim() {
            "GDS_OS" => {
                p.os = match v.to_ascii_lowercase().as_str() {
                    "linux" => RemoteOs::Linux,
                    "darwin" => RemoteOs::Macos,
                    s if s.starts_with("windows") || s.starts_with("mingw") || s.starts_with("msys") || s.starts_with("cygwin") => RemoteOs::Windows,
                    _ => RemoteOs::Unknown,
                }
            }
            "GDS_ARCH" => p.arch = v.to_owned(),
            "GDS_GIT" => p.git = some(v),
            "GDS_CODEX" => p.codex = some(v),
            "GDS_MCP" => p.studio_mcp = some(v),
            "GDS_GPU" => p.gpu = some(v),
            "GDS_UNITY" => {
                let path = v.replace('\\', "/");
                if let Some(version) = editor_version_from_path(&path) {
                    if !p.editors.iter().any(|e| e.path == path) {
                        p.editors.push(RemoteEditor { version, path });
                    }
                }
            }
            _ => {}
        }
    }
    p
}

/// `…/Hub/Editor/6000.0.32f1/Editor/Unity` → `6000.0.32f1` (Linux / Windows / macOS Hub layouts).
pub fn editor_version_from_path(path: &str) -> Option<String> {
    let parts: Vec<&str> = path.split('/').collect();
    parts.windows(2).find(|w| w[0].eq_ignore_ascii_case("Editor") && w[1].chars().next().is_some_and(|c| c.is_ascii_digit()) && w[1].contains('.')).map(|w| w[1].to_owned())
}

/// The `GDS_PID <n>` line a long-running op prints first.
pub fn parse_pid(line: &str) -> Option<u32> {
    line.trim().strip_prefix("GDS_PID ").and_then(|p| p.trim().parse().ok()).filter(|p| *p > 1)
}

pub fn parse_head(out: &str) -> Option<String> {
    out.lines().rev().find_map(|l| l.trim().strip_prefix("GDS_HEAD ")).map(|s| s.trim().to_owned()).filter(|s| s.len() >= 7 && s.bytes().all(|b| b.is_ascii_hexdigit()))
}

/// Why an ssh call failed, in words the user can act on.
pub fn explain_ssh_failure(stderr: &str) -> Option<&'static str> {
    let s = stderr.to_ascii_lowercase();
    if s.contains("host key verification failed") || s.contains("no matching host key") || s.contains("host key for") && s.contains("has changed") {
        Some("the runner's host key is unknown or changed — check its fingerprint in Settings → Runners (\"Check host key\") or run `ssh <host>` once in a terminal")
    } else if s.contains("permission denied") {
        Some("ssh login failed — add your key to the runner (`ssh-copy-id`) and make sure your ssh agent has it; the studio never asks for or stores passwords")
    } else if s.contains("could not resolve hostname") || s.contains("name or service not known") {
        Some("the runner's host name does not resolve — check the ssh destination or your ~/.ssh/config alias")
    } else if s.contains("connection refused") || s.contains("timed out") || s.contains("no route to host") {
        Some("the runner is not reachable over ssh (is it on and is its ssh server running?)")
    } else {
        None
    }
}

/// NUnit 3 `<test-run … total= passed= failed= skipped=>` counts from Unity's results XML.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct TestCounts {
    pub total: u32,
    pub passed: u32,
    pub failed: u32,
    pub skipped: u32,
}

pub fn parse_test_results(xml: &str) -> Option<TestCounts> {
    let start = xml.find("<test-run")?;
    let tag = &xml[start..start + xml[start..].find('>')?];
    let attr = |name: &str| -> u32 {
        let pat = format!(" {name}=\"");
        tag.find(&pat).and_then(|i| tag[i + pat.len()..].split('"').next()).and_then(|v| v.parse().ok()).unwrap_or(0)
    };
    Some(TestCounts { total: attr("total"), passed: attr("passed"), failed: attr("failed"), skipped: attr("skipped") })
}

// ------------------------------------------------------------------ host keys

/// Hostname/port/user an ssh destination resolves to (`ssh -G <target>` output).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ResolvedHost {
    pub hostname: String,
    pub port: u16,
    pub user: String,
    pub known_hosts_file: Option<String>,
}

pub fn parse_ssh_g(out: &str) -> ResolvedHost {
    let mut r = ResolvedHost { port: 22, ..Default::default() };
    for l in out.lines() {
        let mut it = l.splitn(2, ' ');
        let (Some(k), Some(v)) = (it.next(), it.next()) else { continue };
        match k {
            "hostname" => r.hostname = v.trim().to_owned(),
            "port" => r.port = v.trim().parse().unwrap_or(22),
            "user" => r.user = v.trim().to_owned(),
            "userknownhostsfile" => r.known_hosts_file = v.split_whitespace().next().map(str::to_owned),
            _ => {}
        }
    }
    r
}

/// Keep only well-formed `ssh-keyscan` lines for `host` (no comments, known key types).
pub fn known_hosts_entries(keyscan: &str, hostname: &str, port: u16) -> Vec<String> {
    let host_field = if port == 22 { hostname.to_owned() } else { format!("[{hostname}]:{port}") };
    keyscan
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .filter(|l| {
            let f: Vec<&str> = l.split_whitespace().collect();
            f.len() == 3
                && f[0] == host_field
                && (f[1].starts_with("ssh-") || f[1].starts_with("ecdsa-") || f[1].starts_with("sk-"))
                && f[2].bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b))
        })
        .map(str::to_owned)
        .collect()
}

/// Expand a leading `~` in a known_hosts path from `ssh -G`.
pub fn expand_home(p: &str) -> PathBuf {
    match p.strip_prefix("~/") {
        Some(rest) => dirs_home().map(|h| h.join(rest)).unwrap_or_else(|| PathBuf::from(p)),
        None => PathBuf::from(p),
    }
}

fn dirs_home() -> Option<PathBuf> {
    std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE")).map(PathBuf::from)
}

// ------------------------------------------------------------------ run-on choice

/// Meta key for a task's "Run on" choice (`local` or a runner name).
pub fn run_on_key(idea: &str, task: &str) -> String {
    format!("run-on:{idea}/{task}")
}

/// Where an agent task runs: the task's own choice, else the role policy, else this machine.
/// Roles without their own worktree always run locally.
pub fn resolve_run_on(cfg: &RunnersConfig, role: Role, task_choice: Option<&str>) -> Option<String> {
    if !role.needs_worktree() {
        return None;
    }
    let pick = match task_choice {
        Some("local") => return None,
        Some(name) => Some(name.to_owned()),
        None => cfg.policy.agents.get(&role).cloned(),
    }?;
    cfg.get(&pick).filter(|r| r.enabled).map(|r| r.name.clone())
}

/// Remote folder name for an idea/role worktree.
pub fn worktree_dir(idea: &str, role: Role) -> String {
    let s: String = format!("{idea}-{}", role.dir()).chars().map(|c| if c.is_ascii_alphanumeric() || "-_.".contains(c) { c } else { '-' }).collect();
    s.chars().take(120).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runner() -> Runner {
        Runner { name: "buildbox".into(), target: "me@build-1.lan".into(), port: Some(2222), workdir: "/home/me/studio-runner".into(), enabled: true, os: RemoteOs::Linux, ..Default::default() }
    }

    #[test]
    fn validation_rejects_hostile_values() {
        assert!(safe_component("idea-0001-jump"));
        for bad in ["", ".", "..", "-rf", "a b", "a;b", "a/b", "a$(x)", "a'b", "a\nb"] {
            assert!(!safe_component(bad), "{bad:?}");
        }
        assert!(safe_ref("studio/idea-0001-jump/unity-systems"));
        for bad in ["-x", "/abs", "a/../b", "a//b", "x.lock", "a b", "a;rm -rf ~", "$(id)", "a`id`", "a'b", "ends/"] {
            assert!(!safe_ref(bad), "{bad:?}");
        }
        assert!(safe_target("me@host-1.lan") && safe_target("buildbox"));
        for bad in ["-oProxyCommand=x", "me@-x", "a b", "me@host;id", "", "a@b@c"] {
            assert!(!safe_target(bad), "{bad:?}");
        }
        assert!(safe_remote_path("/home/me/studio") && safe_remote_path("C:/studio-runner") && safe_remote_path(r"D:\runner"));
        for bad in ["relative/path", "/a/../b", "/a b", "/a;b", "/a$(x)", "C:", "/a:b"] {
            assert!(!safe_remote_path(bad), "{bad:?}");
        }
        let mut r = runner();
        r.validate().unwrap();
        r.target = "-oProxyCommand=touch /tmp/pwn".into();
        assert!(r.validate().is_err());
    }

    #[test]
    fn quoting_round_trips_through_a_real_shell() {
        #[cfg(unix)]
        for s in ["plain", "it's", "a b", "$(id)", "`id`", "a\"b", "back\\slash", "new\nline", "'''", ";rm -rf /"] {
            let out = std::process::Command::new("sh").arg("-c").arg(format!("printf '%s' {}", sh_quote(s))).output().unwrap();
            assert_eq!(String::from_utf8(out.stdout).unwrap(), s);
        }
        assert_eq!(ps_quote("it's"), "'it''s'");
        assert_eq!(ps_quote("$(evil)"), "'$(evil)'");
        // UTF-16LE base64: "a" → 61 00
        assert_eq!(ps_encode("a"), "YQA=");
    }

    #[test]
    fn ssh_argv_is_hardened_and_ends_with_one_quoted_command() {
        let r = runner();
        let a = ssh_args(&r, &RemoteOp::PrepareRepo { project: "game-1a2b3c4d".into() }).unwrap();
        for need in ["BatchMode=yes", "StrictHostKeyChecking=yes", "ClearAllForwardings=yes", "ForwardAgent=no", "ForwardX11=no"] {
            assert!(a.iter().any(|x| x == need), "{need}");
        }
        for bad in ["-L", "-R", "-D", "-A", "-X", "StrictHostKeyChecking=no", "UserKnownHostsFile=/dev/null"] {
            assert!(!a.iter().any(|x| x == bad), "{bad}");
        }
        let dd = a.iter().position(|x| x == "--").unwrap();
        assert_eq!(a[dd + 1], "me@build-1.lan");
        assert_eq!(a.len(), dd + 3, "destination then exactly one command string");
        assert!(a[dd + 2].starts_with("sh -c '"));
        assert!(a.windows(2).any(|w| w[0] == "-p" && w[1] == "2222"));
    }

    #[test]
    fn hostile_branch_or_message_cannot_escape_the_script() {
        let r = runner();
        assert!(ssh_args(&r, &RemoteOp::Checkout { project: "p".into(), dir: "d".into(), branch: "x';touch /tmp/pwn;'".into() }).is_err());
        assert!(ssh_args(&r, &RemoteOp::Checkout { project: "p;id".into(), dir: "d".into(), branch: "main".into() }).is_err());
        // a commit message may be anything: it is only ever a quoted literal
        let msg = "fix: it's $(rm -rf ~) `id` \"q\"";
        let s = script(&RemoteOp::CommitAll { project: "p".into(), dir: "d".into(), message: msg.into() }, RemoteOs::Linux, "/w").unwrap();
        assert!(s.contains(&sh_quote(msg)));
        #[cfg(unix)]
        {
            // run the message part through sh: it prints verbatim, nothing executes
            let out = std::process::Command::new("sh").arg("-c").arg(format!("printf '%s' {}", sh_quote(msg))).output().unwrap();
            assert_eq!(String::from_utf8(out.stdout).unwrap(), msg);
        }
        let ps = script(&RemoteOp::CommitAll { project: "p".into(), dir: "d".into(), message: msg.into() }, RemoteOs::Windows, "C:/w").unwrap();
        assert!(ps.contains("'fix: it''s $(rm -rf ~) `id` \"q\"'"));
        assert!(script(&RemoteOp::Probe, RemoteOs::Linux, "relative").is_err());
    }

    #[test]
    fn windows_runner_gets_an_encoded_powershell_command() {
        let mut r = runner();
        r.os = RemoteOs::Windows;
        r.workdir = "C:/studio-runner".into();
        let a = ssh_args(&r, &RemoteOp::Kill { pid: 4242 }).unwrap();
        let cmd = a.last().unwrap();
        assert!(cmd.starts_with("powershell -NoProfile -NonInteractive -EncodedCommand "));
        let b64 = cmd.rsplit(' ').next().unwrap();
        assert!(b64.bytes().all(|b| b.is_ascii_alphanumeric() || b"+/=".contains(&b)), "only base64 reaches cmd.exe");
        use base64::Engine as _;
        let raw = base64::engine::general_purpose::STANDARD.decode(b64).unwrap();
        let text = String::from_utf16(&raw.chunks(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).unwrap();
        assert!(text.contains("Stop-Process -Id 4242"));
    }

    #[test]
    fn scripts_reference_only_runner_paths() {
        let s = script(
            &RemoteOp::UnityBatch {
                project: "game-1".into(),
                dir: "build".into(),
                unity: "/home/me/Unity/Hub/Editor/6000.0.32f1/Editor/Unity".into(),
                build_target: "Win64".into(),
                id: "abc".into(),
                request_json: r#"{"command":"build_player","args":{"outputPath":"/x/it's.exe"}}"#.into(),
            },
            RemoteOs::Linux,
            "/home/me/studio-runner",
        )
        .unwrap();
        assert!(s.contains("echo \"GDS_PID $$\""));
        assert!(s.contains("exec '/home/me/Unity/Hub/Editor/6000.0.32f1/Editor/Unity' -batchmode -nographics -projectPath '/home/me/studio-runner/game-1/wt/build'"));
        assert!(s.contains("-buildTarget 'Win64' -executeMethod Studio.AgentBridge.BatchEntry.Run"));
        assert!(s.contains("-logFile -"));
        assert!(s.contains(r#"'{"command":"build_player","args":{"outputPath":"/x/it'\''s.exe"}}'"#));
        let c = script(&RemoteOp::Checkout { project: "game-1".into(), dir: "build".into(), branch: "studio/idea-0001-x/integration".into() }, RemoteOs::Linux, "/w").unwrap();
        assert!(c.contains("git checkout -q -B 'runner/studio/idea-0001-x/integration' 'refs/heads/studio/idea-0001-x/integration'"));
        let codex = script(&RemoteOp::CodexAppServer { project: "game-1".into(), codex: Some("/usr/local/bin/codex".into()), overrides: vec![("model".into(), "gpt-5".into())] }, RemoteOs::Macos, "/w").unwrap();
        assert!(codex.ends_with("exec '/usr/local/bin/codex' app-server -c 'model=gpt-5'"));
    }

    #[test]
    fn probe_output_parses() {
        let out = "GDS_OS=Linux\nGDS_ARCH=x86_64\nGDS_GIT=git version 2.43.0\nGDS_CODEX=/usr/local/bin/codex\nGDS_UNITY=/home/me/Unity/Hub/Editor/6000.0.32f1/Editor/Unity\nGDS_UNITY=/home/me/Unity/Hub/Editor/2022.3.62f1/Editor/Unity\nGDS_GPU=NVIDIA GeForce RTX 4090\nGDS_DONE\n";
        let p = parse_probe(out);
        assert_eq!(p.os, RemoteOs::Linux);
        assert!(p.complete);
        assert_eq!(p.editors.len(), 2);
        assert_eq!(p.editors[0].version, "6000.0.32f1");
        assert_eq!(p.codex.as_deref(), Some("/usr/local/bin/codex"));
        assert_eq!(p.studio_mcp, None);
        assert_eq!(p.gpu.as_deref(), Some("NVIDIA GeForce RTX 4090"));
        let w = parse_probe("GDS_OS=Windows\r\nGDS_UNITY=C:\\Program Files\\Unity\\Hub\\Editor\\6000.3.1f1\\Editor\\Unity.exe\r\nGDS_DONE\r\n");
        assert_eq!(w.os, RemoteOs::Windows);
        assert_eq!(w.editors[0].version, "6000.3.1f1");
        assert_eq!(editor_version_from_path("/Applications/Unity/Hub/Editor/6000.0.1f1/Unity.app/Contents/MacOS/Unity").as_deref(), Some("6000.0.1f1"));
        let mut r = runner();
        r.unity_editors = p.editors.clone();
        assert_eq!(r.editor_for(Some("2022.3.62f1")).unwrap().version, "2022.3.62f1");
        assert_eq!(r.editor_for(Some("9999.1")).unwrap().version, "6000.0.32f1", "newest when no exact match");
    }

    #[test]
    fn config_parses_and_validates() {
        let toml_text = r#"
            [[runners]]
            name = "buildbox"
            target = "me@build-1.lan"
            workdir = "/home/me/studio-runner"
            enabled = true

            [policy]
            builds = "buildbox"
            [policy.agents]
            unity-systems = "buildbox"
        "#;
        let c: RunnersConfig = toml::from_str(toml_text).unwrap();
        c.validate().unwrap();
        assert_eq!(c.policy.agents.get(&Role::UnitySystems).map(String::as_str), Some("buildbox"));
        assert_eq!(resolve_run_on(&c, Role::UnitySystems, None).as_deref(), Some("buildbox"));
        assert_eq!(resolve_run_on(&c, Role::UnitySystems, Some("local")), None);
        assert_eq!(resolve_run_on(&c, Role::QaTelemetry, None), None);
        assert_eq!(resolve_run_on(&c, Role::QaTelemetry, Some("buildbox")).as_deref(), Some("buildbox"));
        assert_eq!(resolve_run_on(&c, Role::QaTelemetry, Some("ghost")), None, "unknown runner falls back to local");
        let mut bad = c.clone();
        bad.policy.builds = Some("ghost".into());
        assert!(bad.validate().is_err());
        let mut dup = c.clone();
        dup.runners.push(dup.runners[0].clone());
        assert!(dup.validate().is_err());
        let mut off = c.clone();
        off.runners[0].enabled = false;
        assert!(off.enabled("buildbox").is_err());
        assert_eq!(resolve_run_on(&off, Role::UnitySystems, None), None, "disabled runner = local");
    }

    #[test]
    fn urls_slugs_and_helpers() {
        let r = runner();
        assert_eq!(r.git_url("game-1a2b"), "ssh://me@build-1.lan:2222/home/me/studio-runner/game-1a2b/repo.git");
        let mut w = runner();
        w.port = None;
        w.workdir = "C:/runner".into();
        assert_eq!(w.git_url("g"), "ssh://me@build-1.lan/C:/runner/g/repo.git");
        let slug = project_slug(Path::new("/games/Sky Fall!"));
        assert!(slug.starts_with("Sky-Fall-") && safe_component(&slug), "{slug}");
        assert_ne!(project_slug(Path::new("/a/Sky")), project_slug(Path::new("/b/Sky")));
        assert_eq!(parse_pid("GDS_PID 4242\n"), Some(4242));
        assert_eq!(parse_pid("GDS_PID 1"), None);
        assert_eq!(parse_head("x\nGDS_HEAD 0123456789abcdef\n").as_deref(), Some("0123456789abcdef"));
        assert_eq!(parse_head("GDS_HEAD $(id)"), None);
        assert_eq!(worktree_dir("idea-0001-jump", Role::UnitySystems), "idea-0001-jump-unity-systems");
        assert!(explain_ssh_failure("Host key verification failed.").unwrap().contains("fingerprint"));
        assert!(explain_ssh_failure("me@h: Permission denied (publickey).").unwrap().contains("never asks"));
        let sc = scp_args(&r, "/home/me/studio-runner/g/wt/build/Builds/Windows", Path::new("/tmp/x")).unwrap();
        assert!(sc.windows(2).any(|w| w[0] == "-P" && w[1] == "2222"));
        assert_eq!(sc[sc.len() - 2], "me@build-1.lan:/home/me/studio-runner/g/wt/build/Builds/Windows");
        assert!(scp_args(&r, "/x;rm -rf ~", Path::new("/tmp")).is_err());
        assert!(git_ssh_command(Path::new("ssh")).starts_with("ssh -o BatchMode=yes"));
    }

    #[test]
    fn test_results_and_host_keys() {
        let xml = r#"<?xml version="1.0"?><test-run id="2" testcasecount="12" result="Failed(Child)" total="12" passed="10" failed="1" inconclusive="0" skipped="1" asserts="0">"#;
        assert_eq!(parse_test_results(xml), Some(TestCounts { total: 12, passed: 10, failed: 1, skipped: 1 }));
        assert_eq!(parse_test_results("<nope/>"), None);
        let g = parse_ssh_g("user me\nhostname 10.0.0.5\nport 2222\nuserknownhostsfile ~/.ssh/known_hosts ~/.ssh/known_hosts2\n");
        assert_eq!(g, ResolvedHost { hostname: "10.0.0.5".into(), port: 2222, user: "me".into(), known_hosts_file: Some("~/.ssh/known_hosts".into()) });
        let scan = "# 10.0.0.5:2222 SSH-2.0-OpenSSH_9.6\n[10.0.0.5]:2222 ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIOMq\n[10.0.0.5]:2222 ecdsa-sha2-nistp256 AAAAE2VjZHNh\nevil.example ssh-ed25519 AAAA\n[10.0.0.5]:2222 ssh-ed25519 AAAA;rm\n";
        let e = known_hosts_entries(scan, "10.0.0.5", 2222);
        assert_eq!(e.len(), 2);
        assert!(e.iter().all(|l| l.starts_with("[10.0.0.5]:2222 ")));
    }
}
