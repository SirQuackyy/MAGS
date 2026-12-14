//! Side-effect-free detection. [`scan`] never runs an installer; the only
//! process it starts is `codex login status` (hidden window, short timeout).

use std::ffi::OsString;
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, TcpStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::Serialize;

use crate::config::ToolchainConfig;
use crate::install::{recipe_for_env, InstallRecipe};
use crate::platform::{Platform, HOMEBREW_INSTALL_COMMAND};

/// A heartbeat older than this means the Unity Editor is not running the bridge.
pub const HEARTBEAT_FRESH_MS: u64 = 5_000;

/// Readiness of one toolchain item.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum ToolStatus {
    Ready,
    Missing,
    NeedsManualStep(String),
    Unknown,
}

/// One row of the setup wizard.
#[derive(Debug, Clone, Serialize)]
pub struct ToolItem {
    pub id: String,
    pub display: String,
    pub status: ToolStatus,
    pub path: Option<PathBuf>,
    pub version: Option<String>,
    /// Offered installer (data only; run with [`crate::install`] after the
    /// user confirms).
    pub install: Option<InstallRecipe>,
    pub manual_steps: Vec<String>,
    pub docs_url: Option<String>,
}

impl ToolItem {
    fn new(id: &str, display: &str) -> Self {
        Self {
            id: id.into(),
            display: display.into(),
            status: ToolStatus::Unknown,
            path: None,
            version: None,
            install: None,
            manual_steps: Vec::new(),
            docs_url: None,
        }
    }

    fn docs(mut self, url: &str) -> Self {
        self.docs_url = Some(url.into());
        self
    }

    pub fn is_ready(&self) -> bool {
        self.status == ToolStatus::Ready
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct UnityEditor {
    pub version: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct BlenderInstall {
    pub version: Option<String>,
    pub path: PathBuf,
}

/// Parsed `codex login status` result (the raw output is never stored: it
/// can contain a masked API-key prefix).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "state", content = "detail", rename_all = "snake_case")]
pub enum CodexLoginState {
    /// Subscription login (`codex login`) — what the studio expects.
    ChatGpt,
    /// API-key auth: works, but bills the API instead of the subscription.
    ApiKey,
    /// Some other auth mode (access token, Bedrock, …).
    OtherAuth(String),
    NotLoggedIn,
    Unknown,
}

/// Result of a full [`scan`].
#[derive(Debug, Clone, Serialize)]
pub struct ToolchainStatus {
    pub items: Vec<ToolItem>,
    /// Newest first.
    pub unity_editors: Vec<UnityEditor>,
    /// Newest first.
    pub blender_installs: Vec<BlenderInstall>,
    /// Blender user add-on dirs (`…\<ver>\scripts\addons`), newest first.
    pub blender_addon_dirs: Vec<PathBuf>,
    pub codex_login: CodexLoginState,
    pub scanned_at_ms: u64,
}

impl ToolchainStatus {
    pub fn get(&self, id: &str) -> Option<&ToolItem> {
        self.items.iter().find(|i| i.id == id)
    }

    /// Resolved path of a Ready tool.
    pub fn path_of(&self, id: &str) -> Option<&Path> {
        self.get(id).filter(|i| i.is_ready()).and_then(|i| i.path.as_deref())
    }

    /// Codex, its login, and the Python launcher are required for any agent
    /// work; everything else is feature-specific.
    pub fn core_ready(&self) -> bool {
        ["codex", "codex-login", "py"]
            .iter()
            .all(|id| self.get(id).is_some_and(ToolItem::is_ready))
    }
}

/// Cheap status for the 2-second poll.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct LiveStatus {
    /// Blender MCP add-on accepting connections on 127.0.0.1:<port>.
    pub blender_socket: bool,
    /// Unity Editor bridge heartbeat fresher than [`HEARTBEAT_FRESH_MS`].
    pub unity_bridge_online: bool,
    pub unity_version: Option<String>,
    pub unity_is_playing: Option<bool>,
    pub unity_is_compiling: Option<bool>,
}

/// Where to look. [`ScanEnv::from_process`] reads the real environment; tests
/// construct their own.
#[derive(Debug, Clone)]
pub struct ScanEnv {
    /// `PATH`.
    pub path_var: Option<OsString>,
    /// Extra directories searched before `PATH` (studio bin dir, WinGet links).
    pub extra_dirs: Vec<PathBuf>,
    pub studio_home: Option<PathBuf>,
    /// `%APPDATA%` (Blender add-ons, Unity Hub secondary install path).
    pub app_data: Option<PathBuf>,
    /// `C:\Program Files` (+ `ProgramW6432`).
    pub program_files: Vec<PathBuf>,
    /// `%LOCALAPPDATA%` (Unity Editor.log, WinGet links).
    pub local_app_data: Option<PathBuf>,
    /// `%USERPROFILE%` / `$HOME` (redacted to a placeholder in diagnostics).
    pub user_profile: Option<PathBuf>,
    /// Codex home: `%CODEX_HOME%`, else `%USERPROFILE%\.codex`.
    pub codex_home: Option<PathBuf>,
    /// Studio config dir: `%APPDATA%\gamedev-studio` / `~/Library/Application Support/gamedev-studio`.
    pub config_dir: Option<PathBuf>,
    /// Which install layouts to scan (`Unity.exe` under Program Files, or
    /// `.app` bundles under [`ScanEnv::applications`] on macOS).
    pub platform: Platform,
    /// macOS application folders (`/Applications`, `~/Applications`).
    pub applications: Vec<PathBuf>,
    pub cwd: PathBuf,
    pub codex_login_timeout: Duration,
    pub socket_timeout: Duration,
}

impl ScanEnv {
    pub fn from_process() -> Self {
        Self::for_platform(Platform::current())
    }

    /// The real process environment interpreted for `platform` (normally [`Platform::current`]).
    pub fn for_platform(platform: Platform) -> Self {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let home = var("HOME");
        let studio_home = match platform {
            Platform::Windows => var("LOCALAPPDATA").map(|d| d.join("gamedev-studio")),
            Platform::MacOS => home.as_ref().map(|h| crate::mac_app_support(h).join("gamedev-studio")),
            Platform::Linux => var("XDG_DATA_HOME")
                .or_else(|| home.as_ref().map(|h| h.join(".local").join("share")))
                .map(|d| d.join("gamedev-studio")),
        };
        let mut extra_dirs = Vec::new();
        if let Some(h) = &studio_home {
            extra_dirs.push(h.join("bin"));
        }
        let mut program_files = Vec::new();
        let mut applications = Vec::new();
        match platform {
            Platform::Windows => {
                if let Some(l) = var("LOCALAPPDATA") {
                    // winget "portable" packages (ffmpeg, oxipng, uv) are linked here;
                    // the studio's own PATH may predate the install.
                    extra_dirs.push(l.join("Microsoft").join("WinGet").join("Links"));
                    // Per-user Python launcher (Python.Python.3.x installs it here).
                    extra_dirs.push(l.join("Programs").join("Python").join("Launcher"));
                }
                for k in ["ProgramFiles", "ProgramW6432"] {
                    if let Some(p) = var(k) {
                        if !program_files.contains(&p) {
                            program_files.push(p);
                        }
                    }
                }
                if program_files.is_empty() {
                    program_files.push(PathBuf::from(r"C:\Program Files"));
                }
                // Fresh Git for Windows installs are not on the studio's stale PATH.
                for pf in &program_files {
                    extra_dirs.push(pf.join("Git").join("cmd"));
                    extra_dirs.push(pf.join("nodejs"));
                }
            }
            Platform::MacOS => {
                // GUI apps start with launchd's minimal PATH: add Homebrew (arm64 + Intel)
                // and the per-user tool dirs explicitly.
                extra_dirs.extend(crate::platform::homebrew_bin_dirs());
                if let Some(h) = &home {
                    extra_dirs.push(h.join(".cargo").join("bin"));
                    extra_dirs.push(h.join(".local").join("bin"));
                }
                applications.push(PathBuf::from("/Applications"));
                if let Some(h) = &home {
                    applications.push(h.join("Applications"));
                }
            }
            Platform::Linux => {
                if let Some(h) = &home {
                    extra_dirs.push(h.join(".cargo").join("bin"));
                    extra_dirs.push(h.join(".local").join("bin"));
                    // AppImages (Unity Hub, Blender, Aseprite…) conventionally live here.
                    applications.push(h.join("Applications"));
                }
            }
        }
        let user_profile = if platform.is_windows() { var("USERPROFILE") } else { home.clone() };
        let codex_home = var("CODEX_HOME").or_else(|| user_profile.as_ref().map(|h| h.join(".codex")));
        Self {
            path_var: std::env::var_os("PATH"),
            extra_dirs,
            studio_home,
            app_data: match platform {
                Platform::Windows => var("APPDATA"),
                Platform::MacOS => home.as_ref().map(|h| crate::mac_app_support(h)),
                // ~/.config: UnityHub/secondaryInstallPath.json, blender/<version>/…
                Platform::Linux => var("XDG_CONFIG_HOME").or_else(|| home.as_ref().map(|h| h.join(".config"))),
            },
            local_app_data: if platform.is_windows() { var("LOCALAPPDATA") } else { None },
            config_dir: crate::studio_config_dir(),
            user_profile,
            codex_home,
            program_files,
            platform,
            applications,
            cwd,
            codex_login_timeout: Duration::from_secs(4),
            socket_timeout: Duration::from_millis(250),
        }
    }

    /// Windows install layouts (`Unity.exe`, `blender.exe` under Program Files).
    pub fn windows_layout(&self) -> bool {
        self.platform.is_windows()
    }

    fn search_path(&self) -> Option<OsString> {
        let mut dirs: Vec<PathBuf> = self.extra_dirs.clone();
        if let Some(p) = &self.path_var {
            dirs.extend(std::env::split_paths(p));
        }
        std::env::join_paths(dirs).ok()
    }

    pub(crate) fn which(&self, names: &[&str]) -> Option<PathBuf> {
        let paths = self.search_path()?;
        names
            .iter()
            .find_map(|n| which::which_in(n, Some(&paths), &self.cwd).ok())
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

/// Full detection with the real process environment.
pub fn scan(project_root: Option<&Path>, cfg: &ToolchainConfig) -> ToolchainStatus {
    scan_with(project_root, cfg, &ScanEnv::from_process())
}

/// Full detection with an explicit environment.
pub fn scan_with(project_root: Option<&Path>, cfg: &ToolchainConfig, env: &ScanEnv) -> ToolchainStatus {
    let mut items = Vec::new();

    let unity_editors = find_unity_editors(cfg, env);
    let blender_installs = find_blender_installs(cfg, env);
    let blender_addon_dirs = blender_addon_dirs(env);

    // --- PATH tools -------------------------------------------------------
    let codex = path_tool(cfg, env, "codex", "OpenAI Codex CLI", &["codex"])
        .docs("https://github.com/openai/codex");
    let codex_path = codex.path.clone().filter(|_| codex.is_ready());
    items.push(with_recipe(codex, cfg, env));

    let mac_names = crate::install::mac_python_names(cfg);
    let mac_refs: Vec<&str> = mac_names.iter().map(String::as_str).collect();
    let (py_names, py_display, py_docs): (&[&str], &str, &str) = match env.platform {
        Platform::Windows => (&["py"], "Python launcher (py)", "https://www.python.org/downloads/windows/"),
        Platform::MacOS => (&mac_refs, "Python 3 (python3)", "https://www.python.org/downloads/macos/"),
        Platform::Linux => (&["python3", "python"], "Python 3", "https://www.python.org/downloads/"),
    };
    let mut py = path_tool(cfg, env, "py", py_display, py_names).docs(py_docs);
    if env.platform.is_macos()
        && cfg.path_override("py").is_none()
        && py.path.as_deref() == Some(Path::new(crate::install::MAC_SYSTEM_PYTHON))
    {
        // Apple's CLT Python is 3.9 (or an install shim); mcp-for-blender needs ≥ 3.10.
        py.status = ToolStatus::Missing;
        py.path = None;
        py.manual_steps.push("Only Apple's /usr/bin/python3 (3.9) was found; the Blender MCP package needs Python 3.10 or newer (Homebrew `python@3.13`).".into());
    }
    py.manual_steps.push(if env.platform.is_windows() {
        "The studio always runs Python as `py -m …` (never uvx/pip.exe shims, which Smart App Control can block with os error 4551).".into()
    } else {
        if env.platform.is_macos() {
            "The studio installs MCP packages into its own Python environment (gamedev-studio/venv; Homebrew's Python is externally managed) and runs them as `python3 -m …` from there.".into()
        } else {
            "The studio runs Python as `python3 -m …`.".into()
        }
    });
    items.push(with_recipe(py, cfg, env));

    let uv = path_tool(cfg, env, "uv", "uv / uvx", &["uv"]).docs("https://docs.astral.sh/uv/");
    let mut uv = with_recipe(uv, cfg, env);
    if uv.is_ready() {
        uv.version = env.which(&["uvx"]).map(|_| "uvx present".into());
    }
    items.push(uv);

    for (id, display, names, docs) in [
        ("ffmpeg", "FFmpeg", &["ffmpeg"][..], "https://ffmpeg.org/"),
        ("oxipng", "oxipng", &["oxipng"][..], "https://github.com/shssoichiro/oxipng"),
        ("git", "Git", &["git"][..], "https://git-scm.com/"),
        ("gh", "GitHub CLI (gh)", &["gh"][..], "https://cli.github.com/"),
        ("glab", "GitLab CLI (glab)", &["glab"][..], "https://gitlab.com/gitlab-org/cli"),
    ] {
        let item = path_tool(cfg, env, id, display, names).docs(docs);
        items.push(with_recipe(item, cfg, env));
    }

    let lfs = path_tool(cfg, env, "git-lfs", "Git LFS", &["git-lfs"]).docs("https://git-lfs.com/");
    items.push(with_recipe(lfs, cfg, env));

    let gh_ready = items.iter().find(|i| i.id == "gh").filter(|i| i.is_ready()).and_then(|i| i.path.clone());
    let mut gh_auth = ToolItem::new("gh-auth", "GitHub CLI sign-in").docs("https://cli.github.com/");
    gh_auth.status = match &gh_ready {
        Some(gh) => match run_with_timeout(gh, &["auth", "status"], env.codex_login_timeout) {
            Some((true, _)) => ToolStatus::Ready,
            Some((false, _)) => ToolStatus::NeedsManualStep("Run `gh auth login --web`.".into()),
            None => ToolStatus::Unknown,
        },
        None => ToolStatus::Missing,
    };
    items.push(gh_auth);

    let mut node = ToolItem::new("node", "Node.js");
    node.path = env.which(&["node"]);
    node.status = if node.path.is_some() { ToolStatus::Ready } else { ToolStatus::Missing };
    let mut sculta = path_tool(cfg, env, "sculta", "Sculta (headless parametric modeling)", &["sculta"])
        .docs(crate::sculta::SOURCE);
    if cfg.sculta_source.is_none() && cfg.path_override("sculta").is_none() && cfg.sculta_mcp_args == ["mcp"] {
        if node.is_ready() {
            if let Some(cli) = crate::sculta::managed_cli(env) {
                sculta.path = Some(cli);
                sculta.status = ToolStatus::Ready;
            }
        }
        // A prior macOS installation can remain active until upgraded.
        if !sculta.is_ready() && env.platform.is_macos() && node.is_ready() {
            if let Some(bin) = env.studio_home.as_ref().map(|h| h.join("tools/sculta/node_modules/.bin")) {
                if bin.join("sculta").is_file() && bin.join("sculta-mcp").is_file() {
                    sculta.path = Some(bin.join("sculta"));
                    sculta.status = ToolStatus::Ready;
                }
            }
        }
        if !sculta.is_ready() {
            sculta.manual_steps.push("Use Setup with Node.js 18+ to install the verified Sculta CLI and MCP pair.".into());
        }
    }
    items.push(node);
    items.push(with_recipe(sculta, cfg, env));

    let unity_cli_name = cfg.unity_cli.program.as_str();
    let mut unity_cli = path_tool(cfg, env, "unity-cli", "Unity CLI (optional)", &[unity_cli_name]);
    unity_cli.docs_url = Some("https://docs.unity.com/en-us/unity-cli/use-unity-cli".into());
    if !unity_cli.is_ready() {
        unity_cli.manual_steps.push(format!(
            "Unity's official CLI (replaces the Hub CLI, which Unity Hub 4.0+ no longer runs). Installs with `{}`.",
            env.platform.unity_cli_hint()
        ));
    }
    items.push(with_recipe(unity_cli, cfg, env));

    // --- Homebrew (macOS installers) ------------------------------------------
    if env.platform.is_macos() {
        let mut brew = ToolItem::new("homebrew", "Homebrew (macOS package manager)").docs("https://brew.sh");
        match env.which(&["brew"]) {
            Some(p) => {
                brew.status = ToolStatus::Ready;
                brew.path = Some(p);
            }
            None => {
                brew.status = ToolStatus::NeedsManualStep(format!("Install Homebrew in Terminal: {HOMEBREW_INSTALL_COMMAND}"));
                brew.manual_steps.push("The installer asks for your macOS password; the studio never runs it for you.".into());
            }
        }
        items.push(brew);
    }

    // --- Unity Hub ----------------------------------------------------------
    let mut hub = ToolItem::new("unity-hub", "Unity Hub").docs("https://unity.com/download");
    match find_unity_hub(cfg, env) {
        Some(p) => {
            hub.status = ToolStatus::Ready;
            hub.path = Some(p);
        }
        None => hub.status = ToolStatus::Missing,
    }
    hub.manual_steps.push(
        "Sign in with your Unity ID (https://id.unity.com) and activate a Personal license: Hub → Preferences → Licenses → Add.".into(),
    );
    items.push(with_recipe(hub, cfg, env));

    // --- Unity editors ----------------------------------------------------
    let mut unity = ToolItem::new("unity-editor", "Unity Editor").docs("https://unity.com/download");
    if let Some(newest) = unity_editors.first() {
        unity.status = ToolStatus::Ready;
        unity.path = Some(newest.path.clone());
        unity.version = Some(newest.version.clone());
    } else {
        unity.status = ToolStatus::Missing;
        unity.manual_steps.push(
            "Install Unity Hub, then install the project's editor version from the Hub (Installs → Install Editor).".into(),
        );
    }
    items.push(with_recipe(unity, cfg, env));

    // --- Blender ----------------------------------------------------------
    let mut blender = ToolItem::new("blender", "Blender").docs("https://www.blender.org/download/");
    if let Some(b) = blender_installs.first() {
        blender.status = ToolStatus::Ready;
        blender.path = Some(b.path.clone());
        blender.version = b.version.clone();
    } else {
        blender.status = ToolStatus::Missing;
    }
    items.push(with_recipe(blender, cfg, env));

    let mut addon = ToolItem::new("blender-mcp-addon", "Blender MCP add-on")
        .docs("https://github.com/ahujasid/blender-mcp");
    match find_blender_mcp_addon(&blender_addon_dirs) {
        Some(p) => {
            addon.status = ToolStatus::Ready;
            addon.path = Some(p);
        }
        None => {
            addon.status = ToolStatus::Missing;
        }
    }
    addon.manual_steps.push(
        "In Blender: Edit > Preferences > Add-ons > enable \"MCP for Blender\", then press Connect in the N-panel (port 9876).".into(),
    );
    items.push(with_recipe(addon, cfg, env));

    let mut socket = ToolItem::new("blender-socket", "Blender MCP socket (127.0.0.1)");
    socket.status = if probe_blender_socket(cfg.blender_port, env.socket_timeout) {
        ToolStatus::Ready
    } else {
        ToolStatus::NeedsManualStep(format!(
            "Open Blender and click Connect in the MCP N-panel (port {}).",
            cfg.blender_port
        ))
    };
    items.push(socket);

    // --- Project-level ----------------------------------------------------
    if let Some(root) = project_root {
        let mut pkg = ToolItem::new("agentbridge-package", "Unity package com.studio.agentbridge");
        let pkg_json = root.join("Packages").join("com.studio.agentbridge").join("package.json");
        if pkg_json.is_file() {
            pkg.status = ToolStatus::Ready;
            pkg.path = pkg_json.parent().map(Path::to_path_buf);
            pkg.version = read_package_version(&pkg_json);
        } else {
            pkg.status = ToolStatus::NeedsManualStep(
                "Run \"Initialize Game Project\" to install the bridge package.".into(),
            );
        }
        items.push(pkg);

        let mut hb = ToolItem::new("agentbridge-heartbeat", "Unity Editor bridge (live)");
        let live = read_heartbeat(root);
        if live.unity_bridge_online {
            hb.status = ToolStatus::Ready;
            hb.version = live.unity_version;
        } else {
            hb.status = ToolStatus::NeedsManualStep(
                "Open the project in the Unity Editor (batch mode is used as a fallback).".into(),
            );
        }
        hb.path = Some(heartbeat_path(root));
        items.push(hb);
    }

    // --- Codex login --------------------------------------------------------
    let codex_login = match &codex_path {
        Some(p) => codex_login_status(p, env.codex_login_timeout),
        None => CodexLoginState::Unknown,
    };
    let mut login = ToolItem::new("codex-login", "Codex subscription login");
    login.status = match &codex_login {
        CodexLoginState::ChatGpt => ToolStatus::Ready,
        CodexLoginState::ApiKey => {
            login.manual_steps.push(
                "Codex is using an API key; run `codex login` to use your ChatGPT subscription instead.".into(),
            );
            ToolStatus::Ready
        }
        CodexLoginState::OtherAuth(mode) => {
            login.version = Some(mode.clone());
            ToolStatus::Ready
        }
        CodexLoginState::NotLoggedIn => {
            ToolStatus::NeedsManualStep("Run `codex login` in a terminal and sign in with ChatGPT.".into())
        }
        CodexLoginState::Unknown => ToolStatus::Unknown,
    };
    items.push(login);

    // --- Bezi (informational) ---------------------------------------------
    let mut bezi = ToolItem::new("bezi", "Bezi (Unity AI assistant, optional)").docs("https://www.bezi.com/");
    bezi.status = ToolStatus::NeedsManualStep("Install Bezi's Unity package and sign in inside Unity.".into());
    bezi.manual_steps = vec![
        "Download/install the Bezi Unity package from bezi.com (no automated installer is offered).".into(),
        "Open the project in Unity and sign in to Bezi from its editor window.".into(),
    ];
    items.push(bezi);

    ToolchainStatus {
        items,
        unity_editors,
        blender_installs,
        blender_addon_dirs,
        codex_login,
        scanned_at_ms: now_ms(),
    }
}

fn with_recipe(mut item: ToolItem, cfg: &ToolchainConfig, env: &ScanEnv) -> ToolItem {
    if !item.is_ready() {
        item.install = recipe_for_env(&item.id, cfg, env);
    }
    item
}

fn path_tool(cfg: &ToolchainConfig, env: &ScanEnv, id: &str, display: &str, names: &[&str]) -> ToolItem {
    let mut item = ToolItem::new(id, display);
    if let Some(over) = cfg.path_override(id) {
        if over.is_file() {
            item.status = ToolStatus::Ready;
            item.path = Some(over.to_path_buf());
        } else {
            item.status = ToolStatus::Missing;
            item.manual_steps.push(format!(
                "Configured path `{}` (paths.{id}) does not exist.",
                over.display()
            ));
        }
        return item;
    }
    match env.which(names) {
        Some(p) => {
            item.status = ToolStatus::Ready;
            item.path = Some(p);
        }
        None => item.status = ToolStatus::Missing,
    }
    item
}

/// Client-side TCP connect to `127.0.0.1:<port>` with a timeout. The host is
/// fixed to loopback; nothing listens.
pub fn probe_blender_socket(port: u16, timeout: Duration) -> bool {
    let addr = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::LOCALHOST, port));
    TcpStream::connect_timeout(&addr, timeout).is_ok()
}

/// Cheap poll: Blender socket + Unity bridge heartbeat.
pub fn probe_live(project_root: Option<&Path>, cfg: &ToolchainConfig) -> LiveStatus {
    let mut live = project_root.map(read_heartbeat).unwrap_or(LiveStatus {
        blender_socket: false,
        unity_bridge_online: false,
        unity_version: None,
        unity_is_playing: None,
        unity_is_compiling: None,
    });
    live.blender_socket = probe_blender_socket(cfg.blender_port, Duration::from_millis(250));
    live
}

fn heartbeat_path(root: &Path) -> PathBuf {
    root.join("Library").join("AgentBridge").join("heartbeat.json")
}

fn read_heartbeat(root: &Path) -> LiveStatus {
    let mut live = LiveStatus {
        blender_socket: false,
        unity_bridge_online: false,
        unity_version: None,
        unity_is_playing: None,
        unity_is_compiling: None,
    };
    let path = heartbeat_path(root);
    let Ok(text) = std::fs::read_to_string(&path) else {
        return live;
    };
    let now = now_ms();
    let parsed: Option<serde_json::Value> = serde_json::from_str(&text).ok();
    let stamp = parsed
        .as_ref()
        .and_then(|v| v.get("utcMs"))
        .and_then(serde_json::Value::as_u64)
        .or_else(|| {
            std::fs::metadata(&path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_millis() as u64)
        });
    live.unity_bridge_online = stamp.is_some_and(|s| now.saturating_sub(s) < HEARTBEAT_FRESH_MS);
    if let Some(v) = parsed {
        live.unity_version = v.get("unityVersion").and_then(|x| x.as_str()).map(String::from);
        live.unity_is_playing = v.get("isPlaying").and_then(serde_json::Value::as_bool);
        live.unity_is_compiling = v.get("isCompiling").and_then(serde_json::Value::as_bool);
    }
    live
}

fn read_package_version(pkg_json: &Path) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(pkg_json).ok()?).ok()?;
    v.get("version")?.as_str().map(String::from)
}

/// Natural version ordering key: "6000.0.32f1" → [6000, 0, 32, 1].
fn version_key(v: &str) -> Vec<u64> {
    v.split(|c: char| !c.is_ascii_digit())
        .filter(|s| !s.is_empty())
        .filter_map(|s| s.parse().ok())
        .collect()
}

fn find_unity_hub(cfg: &ToolchainConfig, env: &ScanEnv) -> Option<PathBuf> {
    if let Some(over) = cfg.path_override("unity-hub") {
        return over.is_file().then(|| over.to_path_buf());
    }
    match env.platform {
        Platform::Windows => env.program_files.iter().map(|pf| pf.join("Unity Hub").join("Unity Hub.exe")).find(|p| p.is_file()),
        Platform::MacOS => env.applications.iter().map(|a| mac_unity_hub_exe(a)).find(|p| p.is_file()),
        Platform::Linux => linux_unity_hub_candidates(&env.applications).into_iter().find(|p| p.is_file()),
    }
}

/// Unity Hub on Linux: the AppImage (`~/Applications/Unity Hub.AppImage`) or the deb/rpm
/// install (`/opt/unityhub/unityhub`, linked as `/usr/bin/unityhub`).
pub(crate) fn linux_unity_hub_candidates(applications: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = applications.iter().flat_map(|a| [a.join("Unity Hub.AppImage"), a.join("UnityHub.AppImage")]).collect();
    out.push(PathBuf::from("/opt/unityhub/unityhub"));
    out.push(PathBuf::from("/usr/bin/unityhub"));
    out
}

/// `<Applications>/Unity Hub.app/Contents/MacOS/Unity Hub`.
pub(crate) fn mac_unity_hub_exe(applications: &Path) -> PathBuf {
    applications.join("Unity Hub.app").join("Contents").join("MacOS").join("Unity Hub")
}

/// `<root>/<version>/Unity.app/Contents/MacOS/Unity` (Hub layout on macOS).
pub(crate) fn mac_editor_exe(version_dir: &Path) -> PathBuf {
    version_dir.join("Unity.app").join("Contents").join("MacOS").join("Unity")
}

fn find_unity_editors(cfg: &ToolchainConfig, env: &ScanEnv) -> Vec<UnityEditor> {
    let mut out = Vec::new();
    // A partial Hub installation can leave a Mach-O binary without
    // Info.plist. Do not advertise it as Ready or persist it back to Studio.
    let usable = |p: &Path| p.is_file() && (env.platform != Platform::MacOS
        || !p.ends_with("Contents/MacOS/Unity")
        || p.ancestors().nth(2).is_some_and(|c| c.join("Info.plist").is_file()));
    if let Some(over) = cfg.path_override("unity-editor") {
        if usable(over) {
            let version = crate::setup::editor_version_from_path(over)
                .or_else(|| over.parent().and_then(Path::parent).and_then(Path::file_name).map(|s| s.to_string_lossy().into_owned()))
                .unwrap_or_else(|| "custom".into());
            out.push(UnityEditor { version, path: over.to_path_buf() });
            return out;
        }
        if env.platform != Platform::MacOS { return out; }
    }
    let mut roots: Vec<PathBuf> = match env.platform {
        Platform::Windows => env.program_files.iter().map(|pf| pf.join("Unity").join("Hub").join("Editor")).collect(),
        Platform::MacOS => env.applications.iter().map(|a| a.join("Unity").join("Hub").join("Editor")).collect(),
        // Hub default on Linux: ~/Unity/Hub/Editor/<version>/Editor/Unity
        Platform::Linux => env.user_profile.iter().map(|h| h.join("Unity").join("Hub").join("Editor")).collect(),
    };
    if let Some(app_data) = &env.app_data {
        let secondary = app_data.join("UnityHub").join("secondaryInstallPath.json");
        if let Ok(text) = std::fs::read_to_string(secondary) {
            // The file holds a single JSON string (may be "").
            if let Ok(serde_json::Value::String(p)) = serde_json::from_str::<serde_json::Value>(&text) {
                if !p.trim().is_empty() {
                    roots.push(PathBuf::from(p.trim()));
                }
            }
        }
    }
    for root in roots {
        let Ok(rd) = std::fs::read_dir(&root) else { continue };
        for entry in rd.flatten() {
            let exe = match env.platform {
                Platform::MacOS => mac_editor_exe(&entry.path()),
                Platform::Linux => entry.path().join("Editor").join("Unity"),
                Platform::Windows => entry.path().join("Editor").join("Unity.exe"),
            };
            if usable(&exe) {
                let mut version = entry.file_name().to_string_lossy().into_owned();
                if env.platform == Platform::MacOS {
                    version = version.trim_end_matches("-arm64").trim_end_matches("-x86_64").to_owned();
                }
                if !out.iter().any(|e: &UnityEditor| e.path == exe) {
                    out.push(UnityEditor { version, path: exe });
                }
            }
        }
    }
    out.sort_by_key(|e| std::cmp::Reverse(version_key(&e.version)));
    out
}

fn find_blender_installs(cfg: &ToolchainConfig, env: &ScanEnv) -> Vec<BlenderInstall> {
    let mut out: Vec<BlenderInstall> = Vec::new();
    if let Some(over) = cfg.path_override("blender") {
        if over.is_file() {
            out.push(BlenderInstall { version: None, path: over.to_path_buf() });
        }
        return out;
    }
    if env.platform.is_macos() {
        for a in &env.applications {
            let exe = a.join("Blender.app").join("Contents").join("MacOS").join("Blender");
            if exe.is_file() && !out.iter().any(|b| b.path == exe) {
                let version = std::fs::read_to_string(a.join("Blender.app").join("Contents").join("Info.plist"))
                    .ok()
                    .and_then(|plist| plist_string(&plist, "CFBundleShortVersionString"));
                out.push(BlenderInstall { version, path: exe });
            }
        }
    }
    if env.platform.is_windows() {
        for pf in &env.program_files {
            let base = pf.join("Blender Foundation");
            let Ok(rd) = std::fs::read_dir(&base) else { continue };
            for entry in rd.flatten() {
                let exe = entry.path().join("blender.exe");
                if exe.is_file() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    let version = name
                        .strip_prefix("Blender")
                        .map(str::trim)
                        .filter(|v| !v.is_empty())
                        .map(String::from);
                    out.push(BlenderInstall { version, path: exe });
                }
            }
        }
    }
    if let Some(p) = env.which(&["blender"]) {
        if !out.iter().any(|b| b.path == p) {
            out.push(BlenderInstall { version: None, path: p });
        }
    }
    out.sort_by(|a, b| {
        let ka = a.version.as_deref().map(version_key).unwrap_or_default();
        let kb = b.version.as_deref().map(version_key).unwrap_or_default();
        kb.cmp(&ka)
    });
    out
}

/// `%APPDATA%\Blender Foundation\Blender\<ver>\scripts\addons` on Windows,
/// `~/Library/Application Support/Blender/<ver>/scripts/addons` on macOS (and the
/// 4.2+ `extensions/user_default` dir), newest version first. Only existing version
/// dirs are listed; `scripts/addons` is returned even if not yet created.
pub(crate) fn blender_addon_dirs(env: &ScanEnv) -> Vec<PathBuf> {
    let Some(base) = blender_user_config_base(env) else { return Vec::new() };
    let Ok(rd) = std::fs::read_dir(&base) else { return Vec::new() };
    let mut versions: Vec<(Vec<u64>, PathBuf)> = rd
        .flatten()
        .filter(|e| e.path().is_dir())
        .map(|e| (version_key(&e.file_name().to_string_lossy()), e.path()))
        .filter(|(k, _)| !k.is_empty())
        .collect();
    versions.sort_by(|a, b| b.0.cmp(&a.0));
    let mut out = Vec::new();
    for (_, v) in versions {
        out.push(v.join("scripts").join("addons"));
        let ext = v.join("extensions").join("user_default");
        if ext.is_dir() {
            out.push(ext);
        }
    }
    out
}

/// Blender's per-user config root (holds one folder per Blender version).
pub(crate) fn blender_user_config_base(env: &ScanEnv) -> Option<PathBuf> {
    let app_data = env.app_data.as_ref()?;
    Some(match env.platform {
        Platform::MacOS => app_data.join("Blender"),
        Platform::Linux => app_data.join("blender"),
        Platform::Windows => app_data.join("Blender Foundation").join("Blender"),
    })
}

/// `<key>K</key><string>V</string>` from an XML property list.
fn plist_string(plist: &str, key: &str) -> Option<String> {
    let at = plist.find(&format!("<key>{key}</key>"))?;
    let rest = &plist[at..];
    let start = rest.find("<string>")? + "<string>".len();
    let end = rest[start..].find("</string>")?;
    Some(rest[start..start + end].trim().to_string()).filter(|v| !v.is_empty())
}

const ADDON_MARKERS: [&str; 3] = ["\"name\": \"MCP for Blender\"", "\"name\": \"Blender MCP\"", "BlenderMCP"];

fn looks_like_blender_mcp(file: &Path) -> bool {
    let mut buf = Vec::with_capacity(8192);
    let Ok(f) = std::fs::File::open(file) else { return false };
    if f.take(16 * 1024).read_to_end(&mut buf).is_err() {
        return false;
    }
    let text = String::from_utf8_lossy(&buf);
    text.contains("bl_info") && ADDON_MARKERS.iter().any(|m| text.contains(m))
}

/// The installed add-on: `blender_mcp*.py` / `addon.py` files or package dirs
/// whose `bl_info` names the Blender MCP add-on.
fn find_blender_mcp_addon(dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in dirs {
        let Ok(rd) = std::fs::read_dir(dir) else { continue };
        for entry in rd.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if path.is_file()
                && name.ends_with(".py")
                && (name.starts_with("blender_mcp") || name == "addon.py")
                && looks_like_blender_mcp(&path)
            {
                return Some(path);
            }
            if path.is_dir() && (name.contains("blender_mcp") || name.contains("blender-mcp")) {
                let init = path.join("__init__.py");
                if init.is_file() && looks_like_blender_mcp(&init) {
                    return Some(path);
                }
            }
        }
    }
    None
}

/// Run a short command (hidden window) with a timeout. Returns
/// `(exit success, combined stdout+stderr)`, or `None` on spawn failure/timeout.
pub(crate) fn run_with_timeout(program: &Path, args: &[&str], timeout: Duration) -> Option<(bool, String)> {
    use std::process::Stdio;
    let mut child = studio_proc::std_command(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .ok()?;
    // Drain pipes on threads so a chatty child cannot block on a full pipe.
    let mut out = child.stdout.take()?;
    let mut err = child.stderr.take()?;
    let t_out = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let t_err = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = err.read_to_string(&mut s);
        s
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(st)) => break st,
            Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    };
    let mut text = t_out.join().unwrap_or_default();
    text.push_str(&t_err.join().unwrap_or_default());
    Some((status.success(), text))
}

/// Run `codex login status` (hidden window) with a timeout and parse it.
fn codex_login_status(codex: &Path, timeout: Duration) -> CodexLoginState {
    match run_with_timeout(codex, &["login", "status"], timeout) {
        Some((_, text)) => parse_login_status(&text),
        None => CodexLoginState::Unknown,
    }
}

pub(crate) fn parse_login_status(text: &str) -> CodexLoginState {
    for line in text.lines().map(str::trim) {
        if line.starts_with("Logged in using ChatGPT") {
            return CodexLoginState::ChatGpt;
        }
        if line.starts_with("API key configured") || line.starts_with("Logged in using an API key") {
            return CodexLoginState::ApiKey;
        }
        if line.starts_with("Not logged in") {
            return CodexLoginState::NotLoggedIn;
        }
        if let Some(mode) = line.strip_prefix("Logged in using ") {
            return CodexLoginState::OtherAuth(mode.trim_end_matches('.').to_string());
        }
    }
    CodexLoginState::Unknown
}

/// A synthetic macOS environment rooted at `root` (home `root/Users/dev`,
/// applications `root/Applications`); nothing on PATH.
#[cfg(test)]
pub(crate) fn mac_test_env(root: &Path) -> ScanEnv {
    let home = root.join("Users/dev");
    let support = crate::mac_app_support(&home);
    ScanEnv {
        path_var: None,
        extra_dirs: vec![],
        studio_home: Some(support.join("gamedev-studio")),
        app_data: Some(support.clone()),
        local_app_data: None,
        user_profile: Some(home.clone()),
        codex_home: Some(home.join(".codex")),
        config_dir: Some(support.join("gamedev-studio")),
        program_files: vec![],
        platform: Platform::MacOS,
        applications: vec![root.join("Applications")],
        cwd: root.to_path_buf(),
        codex_login_timeout: Duration::from_secs(1),
        socket_timeout: Duration::from_millis(50),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_login_lines() {
        assert_eq!(parse_login_status("Logged in using ChatGPT\n"), CodexLoginState::ChatGpt);
        assert_eq!(parse_login_status("API key configured - sk-…abcd\nnotice"), CodexLoginState::ApiKey);
        assert_eq!(parse_login_status("Not logged in"), CodexLoginState::NotLoggedIn);
        assert_eq!(
            parse_login_status("Logged in using access token"),
            CodexLoginState::OtherAuth("access token".into())
        );
        assert_eq!(parse_login_status("weird"), CodexLoginState::Unknown);
    }

    #[test]
    fn version_ordering() {
        let mut v = vec!["2022.3.10f1", "6000.0.32f1", "6000.0.9f1"];
        v.sort_by_key(|a| std::cmp::Reverse(version_key(a)));
        assert_eq!(v, vec!["6000.0.32f1", "6000.0.9f1", "2022.3.10f1"]);
    }

    #[test]
    fn linux_unity_hub_and_editors() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home/dev");
        let mut env = mac_test_env(tmp.path());
        env.platform = Platform::Linux;
        env.user_profile = Some(home.clone());
        env.app_data = Some(home.join(".config"));
        env.applications = vec![home.join("Applications")];
        let cfg = ToolchainConfig::default();
        let hub = home.join("Applications").join("Unity Hub.AppImage");
        std::fs::create_dir_all(hub.parent().unwrap()).unwrap();
        std::fs::write(&hub, b"").unwrap();
        assert_eq!(find_unity_hub(&cfg, &env), Some(hub));
        for v in ["2022.3.40f1", "6000.0.32f1"] {
            let exe = home.join("Unity/Hub/Editor").join(v).join("Editor/Unity");
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(&exe, b"").unwrap();
        }
        std::fs::create_dir_all(home.join("Unity/Hub/Editor/empty/Editor")).unwrap();
        let eds = find_unity_editors(&cfg, &env);
        assert_eq!(eds.iter().map(|e| e.version.as_str()).collect::<Vec<_>>(), ["6000.0.32f1", "2022.3.40f1"]);
        assert!(eds[0].path.ends_with("6000.0.32f1/Editor/Unity"));
        assert_eq!(blender_user_config_base(&env), Some(home.join(".config/blender")));
        assert!(linux_unity_hub_candidates(&[]).contains(&PathBuf::from("/opt/unityhub/unityhub")));
    }
}
