//! Guided, mostly in-app setup: an ordered plan of [`SetupStep`]s that says
//! what the user must provide, where to get it, the exact paths involved, and
//! which in-app action finishes the step.
//!
//! Everything here is pure data except [`unity_hub_releases`],
//! [`unity_cli_releases`] (short hidden-window queries) and
//! [`launch_blender_with_mcp`] (starts Blender's GUI on explicit request).
//!
//! Verified facts used below (Dec 2026):
//! * `mcp-for-blender` 2.5.2 installs the add-on as `blender_mcp.py`
//!   (module `blender_mcp`, `bl_info["name"] == "MCP for Blender"`). Its
//!   operator `bpy.ops.blendermcp.start_server()` starts the socket server;
//!   scene properties `blendermcp_port` (default 9876),
//!   `blendermcp_server_running`, `blendermcp_auto_start_server` (default
//!   True); add-on preferences `bind_address` (default `localhost`) and
//!   `allow_remote_connections` (non-loopback binds require it). The studio
//!   always forces `127.0.0.1` and `allow_remote_connections = False`.
//! * Unity Hub 4.0+ no longer runs Hub CLI (`-- --headless`) commands; the
//!   official replacement is the Unity CLI (`winget install Unity.CLI`):
//!   `unity install <version|lts> [-c <changeset>] [-m <module>...]`,
//!   `unity editors -r`, `unity auth login`, `unity mcp`.
//! * Hub 3 CLI: `"Unity Hub.exe" -- --headless editors --releases`,
//!   `install --version <v> [--changeset <c>] [--module <id>...]`; module id
//!   for Windows IL2CPP is `windows-il2cpp` (Mono builds need no module).
//! * Credential Manager target names are `<NAME>.gamedev-studio` (keyring v3
//!   `user.service` convention); on macOS the Keychain item is service
//!   `gamedev-studio`, account `<NAME>`.
//! * macOS: Unity Hub is `/Applications/Unity Hub.app`; Hub editors live at
//!   `/Applications/Unity/Hub/Editor/<version>/Unity.app/Contents/MacOS/Unity`,
//!   with the editor data under `Unity.app/Contents` (`Resources/PackageManager/
//!   {BuiltInPackages,Editor/*.tgz}`) — verified against the file list of Unity's
//!   own 6000.3.30f1 macOS arm64 installer package. Mac editor module ids:
//!   `mac-il2cpp` (IL2CPP builds) and `windows-mono` (Windows builds from a Mac);
//!   macOS Mono builds need no module. The Unity CLI installs with
//!   `brew install --cask unity-cli`.

use std::fmt::Write as _;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::Serialize;

use crate::config::ToolchainConfig;
use crate::detect::{run_with_timeout, ScanEnv, ToolStatus, ToolchainStatus};
use crate::install::{recipe_for_env, Command, InstallRecipe, InstallStep};
use crate::platform::{Platform, HOMEBREW_INSTALL_COMMAND};
use crate::secrets::{SecretInfo, KNOWN_SECRETS, SERVICE};

/// Python module name of the MCP for Blender add-on.
pub const BLENDER_MCP_MODULE: &str = "blender_mcp";
/// Port the studio expects the Blender add-on on (loopback only).
pub const BLENDER_MCP_PORT: u16 = 9876;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Link {
    pub label: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Location {
    pub label: String,
    pub path: PathBuf,
    pub exists: bool,
}

/// What the app does when the user clicks a step's button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "action", content = "detail", rename_all = "snake_case")]
pub enum SetupAction {
    /// Run the recipe (after showing its steps).
    Install(InstallRecipe),
    /// App calls Codex `account/login/start` (ChatGPT sign-in).
    CodexSignIn,
    /// App calls Codex `windowsSandbox/setupStart`.
    CodexWindowsSandbox,
    /// Hub 3 path: app resolves `version == "lts"` via [`unity_hub_releases`]
    /// + [`newest_lts`], then runs [`install_unity_editor_recipe`].
    InstallUnityEditor { hub: PathBuf, version: String, modules: Vec<String> },
    /// App asks for a folder, then runs [`create_unity_project_recipe`].
    CreateUnityProject,
    /// Enable the add-on in Blender's preferences (headless Blender run).
    EnableBlenderAddon(InstallRecipe),
    /// Start Blender's GUI with the MCP server on 127.0.0.1:9876.
    LaunchBlenderWithMcp { blender: PathBuf },
    /// App shows a masked input and stores it in the secrets vault.
    SaveSecret { name: String },
    OpenUrl(String),
    /// App runs `gh auth login --web`.
    GhAuthLogin,
}

#[derive(Debug, Clone, Serialize)]
pub struct SetupStep {
    pub id: String,
    pub title: String,
    pub required: bool,
    pub status: ToolStatus,
    pub summary: String,
    /// Things only the user can supply (accounts, keys, choices).
    pub you_provide: Vec<String>,
    pub get_it: Vec<Link>,
    pub locations: Vec<Location>,
    pub action: Option<SetupAction>,
    pub manual_steps: Vec<String>,
}

fn link(label: &str, url: &str) -> Link {
    Link { label: label.into(), url: url.into() }
}

/// A link for something whose official URL could not be verified.
fn search_link(what: &str) -> Link {
    Link {
        label: format!("search: {what}"),
        url: format!("https://www.bing.com/search?q={}", what.replace(' ', "+")),
    }
}

fn loc(label: &str, path: impl Into<PathBuf>) -> Location {
    let path = path.into();
    let exists = path.exists();
    Location { label: label.into(), path, exists }
}

fn step(id: &str, title: &str, required: bool, summary: &str) -> SetupStep {
    SetupStep {
        id: id.into(),
        title: title.into(),
        required,
        status: ToolStatus::Unknown,
        summary: summary.into(),
        you_provide: Vec::new(),
        get_it: Vec::new(),
        locations: Vec::new(),
        action: None,
        manual_steps: Vec::new(),
    }
}

fn item_status(status: &ToolchainStatus, id: &str) -> ToolStatus {
    status.get(id).map(|i| i.status.clone()).unwrap_or(ToolStatus::Unknown)
}

fn missing(status: &ToolchainStatus, id: &str) -> bool {
    status.get(id).is_some_and(|i| !i.is_ready())
}

fn install_if_missing(status: &ToolchainStatus, cfg: &ToolchainConfig, id: &str, env: &ScanEnv) -> Option<SetupAction> {
    if missing(status, id) {
        recipe_for_env(id, cfg, env).map(SetupAction::Install)
    } else {
        None
    }
}

fn found_location(status: &ToolchainStatus, id: &str, label: &str) -> Option<Location> {
    status.path_of(id).map(|p| loc(label, p))
}

fn program_files(env: &ScanEnv) -> PathBuf {
    env.program_files.first().cloned().unwrap_or_else(|| PathBuf::from(r"C:\Program Files"))
}

/// macOS: the first application folder (normally `/Applications`).
fn applications(env: &ScanEnv) -> PathBuf {
    env.applications.first().cloned().unwrap_or_else(|| PathBuf::from("/Applications"))
}

/// Homebrew's bin dir (where formulae and cask binaries are linked).
fn brew_bin_dir(env: &ScanEnv) -> PathBuf {
    let brew = env.which(&["brew"]).unwrap_or_else(|| crate::platform::brew_program_in(&crate::platform::homebrew_bin_dirs()));
    brew.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from(crate::platform::HOMEBREW_BIN_DIRS[0]))
}

/// Combine two statuses: Ready only if both are.
fn both(a: ToolStatus, b: ToolStatus) -> ToolStatus {
    match (&a, &b) {
        (ToolStatus::Ready, ToolStatus::Ready) => ToolStatus::Ready,
        (ToolStatus::Ready, _) => b,
        _ => a,
    }
}

/// The ordered setup plan.
pub fn setup_plan(status: &ToolchainStatus, cfg: &ToolchainConfig, project: Option<&Path>) -> Vec<SetupStep> {
    let env = ScanEnv::from_process();
    setup_plan_with(status, cfg, project, &env)
}

pub(crate) fn setup_plan_with(
    status: &ToolchainStatus,
    cfg: &ToolchainConfig,
    project: Option<&Path>,
    env: &ScanEnv,
) -> Vec<SetupStep> {
    let mut plan = Vec::new();
    let os = env.platform;
    let exe = |name: &str| os.exe(name);
    let pf = program_files(env);
    let winget_links = env
        .local_app_data
        .as_ref()
        .map(|l| l.join("Microsoft").join("WinGet").join("Links"));

    // 0. Homebrew (macOS only): every macOS installer below uses it.
    if os.is_macos() {
        let mut s = step("homebrew", "Homebrew", true, "The macOS package manager the studio installs tools with (`brew install …`).");
        s.status = item_status(status, "homebrew");
        s.get_it.push(link("Homebrew", "https://brew.sh"));
        s.locations.push(match status.path_of("homebrew") {
            Some(p) => loc("brew", p),
            None => loc("brew (default install)", brew_bin_dir(env).join("brew")),
        });
        if s.status != ToolStatus::Ready {
            s.manual_steps.push(format!("Open Terminal and run: {HOMEBREW_INSTALL_COMMAND}"));
            s.manual_steps.push(
                "It asks for your macOS password and may install the Xcode Command Line Tools; the studio never runs it for you. Then press Rescan.".into(),
            );
        }
        plan.push(s);
    }

    // 1. Codex CLI
    let mut s = step("codex-cli", "Codex CLI", true, "The agent runtime. The studio drives `codex app-server` with your ChatGPT subscription.");
    s.status = item_status(status, "codex");
    s.get_it.push(link("OpenAI Codex docs", "https://developers.openai.com/codex"));
    s.locations.extend(found_location(status, "codex", &exe("codex")));
    if s.locations.is_empty() {
        if let Some(l) = &winget_links {
            s.locations.push(loc("winget install location (codex.exe link)", l));
        } else if os.is_macos() {
            s.locations.push(loc("Homebrew install location (codex link)", brew_bin_dir(env).join("codex")));
        }
    }
    s.action = install_if_missing(status, cfg, "codex", env);
    plan.push(s);

    // 2. ChatGPT sign-in
    let mut s = step("codex-signin", "Sign in with ChatGPT", true, "Codex uses your ChatGPT plan; no API key is needed.");
    s.status = item_status(status, "codex-login");
    s.you_provide.push("A ChatGPT Plus, Pro, Business, Edu or Enterprise account.".into());
    s.get_it.push(link("ChatGPT plans", "https://chatgpt.com/pricing"));
    if let Some(home) = &env.codex_home {
        s.locations.push(loc("Codex sign-in (auth.json)", home.join("auth.json")));
    }
    if s.status != ToolStatus::Ready {
        s.action = Some(SetupAction::CodexSignIn);
    }
    s.manual_steps.push("Alternative: run `codex login` in a terminal.".into());
    plan.push(s);

    // 3. Codex Windows sandbox
    let on_windows = os.is_windows();
    let mut s = step(
        "codex-windows-sandbox",
        "Codex Windows sandbox",
        on_windows,
        "One-time setup so Codex can run agent commands inside the Windows sandbox.",
    );
    s.get_it.push(link("Codex on Windows", "https://developers.openai.com/codex/windows"));
    if on_windows {
        s.status = ToolStatus::Unknown;
        s.action = Some(SetupAction::CodexWindowsSandbox);
    } else {
        s.status = ToolStatus::Ready;
        s.summary = "Not needed on this OS.".into();
    }
    plan.push(s);

    // 4. Git + Git LFS
    let mut s = step("git-lfs", "Git + Git LFS", true, "Worktrees, checkpoints and the merge queue use Git; LFS keeps large binary assets out of history.");
    s.status = both(item_status(status, "git"), item_status(status, "git-lfs"));
    s.get_it.push(link(if os.is_windows() { "Git for Windows" } else { "Git" }, "https://git-scm.com/"));
    s.get_it.push(link("Git LFS", "https://git-lfs.com/"));
    s.locations.extend(found_location(status, "git", &exe("git")));
    s.locations.extend(found_location(status, "git-lfs", &exe("git-lfs")));
    if s.status != ToolStatus::Ready {
        let mut steps = Vec::new();
        let mut post = Vec::new();
        for id in ["git", "git-lfs"] {
            if missing(status, id) {
                if let Some(r) = recipe_for_env(id, cfg, env) {
                    steps.extend(r.steps);
                    post.extend(r.post_install_manual_steps);
                }
            }
        }
        if !steps.is_empty() {
            post.dedup();
            s.action = Some(SetupAction::Install(InstallRecipe {
                tool_id: "git-lfs".into(),
                title: "Git + Git LFS".into(),
                steps,
                requires_confirmation: true,
                unverified: false,
                post_install_manual_steps: post,
            }));
        }
    }
    plan.push(s);

    // 5. Unity Hub
    let mut s = step("unity-hub", "Unity Hub", true, "Manages your Unity ID sign-in, license and editor installs.");
    s.status = item_status(status, "unity-hub");
    s.you_provide.push("A Unity ID (free) and a Unity Personal license (or your organization's license).".into());
    s.get_it.push(link("Unity download", "https://unity.com/download"));
    s.get_it.push(link("Create / sign in to a Unity ID", "https://id.unity.com"));
    s.locations.push(match (status.path_of("unity-hub"), os) {
        (Some(p), Platform::MacOS) => loc("Unity Hub.app", p),
        (None, Platform::MacOS) => loc("Unity Hub.app (default install)", crate::detect::mac_unity_hub_exe(&applications(env))),
        (Some(p), Platform::Linux) => loc("Unity Hub", p),
        (None, Platform::Linux) => loc("Unity Hub (system package)", "/opt/unityhub/unityhub"),
        (Some(p), _) => loc("Unity Hub.exe", p),
        (None, _) => loc("Unity Hub.exe (default install)", pf.join("Unity Hub").join("Unity Hub.exe")),
    });
    s.action = install_if_missing(status, cfg, "unity-hub", env);
    s.manual_steps = vec![
        "Sign in with your Unity ID at https://id.unity.com (or inside Unity Hub).".into(),
        "Activate a license: Unity Hub → Preferences → Licenses → Add → Get a free personal license.".into(),
    ];
    plan.push(s);

    // 6. Unity CLI (recommended; Hub 4+ replacement for scripted installs)
    let mut s = step(
        "unity-cli",
        "Unity CLI",
        false,
        "Unity's official command-line tool; lets the studio install editors without clicking through the Hub.",
    );
    s.status = item_status(status, "unity-cli");
    s.get_it.push(link("Use the Unity CLI", "https://docs.unity.com/en-us/unity-cli/use-unity-cli"));
    s.locations.extend(found_location(status, "unity-cli", &exe("unity")));
    s.action = install_if_missing(status, cfg, "unity-cli", env);
    plan.push(s);

    // 7. Unity Editor
    let version = cfg.unity_version.clone().unwrap_or_else(|| "lts".into());
    let modules = cfg.unity_modules.clone();
    let mut s = step(
        "unity-editor",
        "Unity Editor",
        true,
        if os.is_macos() {
            "The editor the project builds with. macOS (Mono) builds need no extra modules; add `mac-il2cpp` for IL2CPP builds or `windows-mono` to build for Windows from this Mac."
        } else if os == Platform::Linux {
            "Install the matching Linux Editor and the build modules required by this project."
        } else {
            "The editor the project builds with. Windows (Mono) builds need no extra modules; add `windows-il2cpp` for IL2CPP builds."
        },
    );
    s.status = item_status(status, "unity-editor");
    s.get_it.push(link("Unity download", "https://unity.com/download"));
    if status.unity_editors.is_empty() {
        let v = if version == "lts" { "<version>".to_string() } else { version.split('@').next().unwrap_or(&version).to_string() };
        s.locations.push(if os.is_macos() {
            loc(
                "Unity.app (Hub default install path)",
                crate::detect::mac_editor_exe(&applications(env).join("Unity").join("Hub").join("Editor").join(v)),
            )
        } else if os == Platform::Linux {
            let home = env.user_profile.clone().unwrap_or_else(|| PathBuf::from("~"));
            loc("Unity (Hub default install path)", home.join("Unity/Hub/Editor").join(v).join("Editor/Unity"))
        } else {
            loc(
                "Unity.exe (Hub default install path)",
                pf.join("Unity").join("Hub").join("Editor").join(v).join("Editor").join("Unity.exe"),
            )
        });
    } else {
        for e in &status.unity_editors {
            s.locations.push(loc(&format!("Unity {}", e.version), &e.path));
        }
    }
    if s.status != ToolStatus::Ready {
        let module_refs: Vec<&str> = modules.iter().map(String::as_str).collect();
        s.action = if let Some(cli) = status.path_of("unity-cli") {
            Some(SetupAction::Install(install_unity_editor_cli_recipe(cli, &version, &module_refs)))
        } else {
            status.path_of("unity-hub").map(|hub| SetupAction::InstallUnityEditor {
                hub: hub.to_path_buf(),
                version: version.clone(),
                modules: modules.clone(),
            })
        };
        if s.action.is_none() {
            s.manual_steps.push("Install Unity Hub (or the Unity CLI) first.".into());
        }
    }
    plan.push(s);

    // 8. Unity project
    let mut s = step("unity-project", "Unity project", true, "The game project the studio manages (an existing project or a new empty one).");
    s.you_provide.push("A folder for the project (existing Unity project, or an empty folder for a new one).".into());
    match project {
        Some(root) => {
            let version_file = root.join("ProjectSettings").join("ProjectVersion.txt");
            s.status = if version_file.is_file() {
                ToolStatus::Ready
            } else {
                ToolStatus::NeedsManualStep("This folder is not a Unity project yet.".into())
            };
            s.locations.push(loc("Project root", root));
            s.locations.push(loc("ProjectVersion.txt", version_file));
            if s.status != ToolStatus::Ready {
                s.action = Some(SetupAction::CreateUnityProject);
            }
        }
        None => {
            s.status = ToolStatus::Missing;
            s.action = Some(SetupAction::CreateUnityProject);
        }
    }
    plan.push(s);

    // 9. Python launcher
    let mut s = if !os.is_windows() {
        let mut s = step(
            "py",
            "Python 3 (python3)",
            true,
            if os == Platform::Linux {
                "Runs MCP servers in a private Python environment. Debian and Ubuntu require python3-venv."
            } else {
                "Runs MCP servers in a private Python environment. Homebrew manages the system interpreter."
            },
        );
        s.get_it.push(link("Python downloads", "https://www.python.org/downloads/"));
        s.locations.extend(found_location(status, "py", "python3"));
        if let Some(v) = crate::install::studio_venv_python(env) {
            s.locations.push(loc("Studio Python environment", v));
        }
        s
    } else {
        let mut s = step("py", "Python launcher (py)", true, "Runs the Blender and Tripo MCP servers as `py -m …` (never uvx/pip.exe shims, which Smart App Control can block).");
        s.get_it.push(link("Python for Windows", "https://www.python.org/downloads/windows/"));
        s.locations.extend(found_location(status, "py", "py.exe"));
        s
    };
    s.status = item_status(status, "py");
    s.action = install_if_missing(status, cfg, "py", env);
    plan.push(s);

    // 10. Blender
    let blender = status.path_of("blender").map(Path::to_path_buf);
    let mut s = step("blender", "Blender", false, "Mesh cleanup, UVs, pivots and FBX export for the 3D and animation agents.");
    s.status = item_status(status, "blender");
    s.get_it.push(link("Blender download", "https://www.blender.org/download/"));
    for b in &status.blender_installs {
        s.locations.push(loc(format!("Blender {}", b.version.as_deref().unwrap_or("")).trim(), &b.path));
    }
    s.action = install_if_missing(status, cfg, "blender", env);
    plan.push(s);

    // 11. Blender MCP add-on
    let mut s = step(
        "blender-mcp-addon",
        "Blender MCP add-on",
        false,
        "Installs the `mcp-for-blender` Python package and its Blender add-on (module `blender_mcp`).",
    );
    s.status = item_status(status, "blender-mcp-addon");
    s.get_it.push(link("blender-mcp on GitHub", "https://github.com/ahujasid/blender-mcp"));
    match status.path_of("blender-mcp-addon") {
        Some(p) => s.locations.push(loc("Installed add-on", p)),
        None => {
            if let Some(dir) = status.blender_addon_dirs.iter().find(|d| d.ends_with(Path::new("scripts").join("addons"))) {
                s.locations.push(loc("Add-on will be copied to", dir.join("blender_mcp.py")));
            }
        }
    }
    if s.status != ToolStatus::Ready {
        if let Some(mut r) = recipe_for_env("blender-mcp-addon", cfg, env) {
            if let Some(b) = &blender {
                r.steps.extend(blender_enable_addon_recipe(b).steps);
            }
            s.action = Some(SetupAction::Install(r));
        }
    } else if let Some(b) = &blender {
        s.action = Some(SetupAction::EnableBlenderAddon(blender_enable_addon_recipe(b)));
    }
    s.manual_steps.push(
        "Manual alternative: Blender → Edit > Preferences > Add-ons → enable \"MCP for Blender\", then Connect in the N-panel (port 9876).".into(),
    );
    plan.push(s);

    // 12. Blender MCP connection
    let mut s = step(
        "blender-mcp-connect",
        "Blender MCP connection",
        false,
        "Blender must be running with the add-on's server on 127.0.0.1:9876 (loopback only) while 3D/animation agents work.",
    );
    s.status = item_status(status, "blender-socket");
    if s.status != ToolStatus::Ready {
        if let Some(b) = &blender {
            s.action = Some(SetupAction::LaunchBlenderWithMcp { blender: b.clone() });
        }
    }
    plan.push(s);

    // 13-15. Media tools
    for (id, title, summary, url_label, url) in [
        ("ffmpeg", "FFmpeg", "Audio mastering exports (.ogg) for the audio agent.", "FFmpeg", "https://ffmpeg.org/"),
        ("oxipng", "oxipng", "Lossless PNG optimization for sprites and UI art.", "oxipng", "https://github.com/shssoichiro/oxipng"),
        ("uv", "uv", "Fast Python package manager (optional helper for MCP servers).", "uv docs", "https://docs.astral.sh/uv/"),
    ] {
        let mut s = step(id, title, false, summary);
        s.status = item_status(status, id);
        s.get_it.push(link(url_label, url));
        s.locations.extend(found_location(status, id, &format!("{id} executable")));
        s.action = install_if_missing(status, cfg, id, env);
        plan.push(s);
    }

    // 16. GitHub / GitLab CLI
    let mut s = step("git-host-cli", "GitHub CLI or GitLab CLI", false, "Lets the merge queue open pull/merge requests and read issues.");
    s.you_provide.push("A GitHub or GitLab account with access to the project repository.".into());
    s.get_it.push(link("GitHub CLI", "https://cli.github.com/"));
    s.get_it.push(link("GitLab CLI", "https://gitlab.com/gitlab-org/cli"));
    s.locations.extend(found_location(status, "gh", &exe("gh")));
    s.locations.extend(found_location(status, "glab", &exe("glab")));
    if status.path_of("gh").is_some() {
        s.status = item_status(status, "gh-auth");
        if s.status != ToolStatus::Ready {
            s.action = Some(SetupAction::GhAuthLogin);
        }
        s.manual_steps.push("Or run `gh auth login --web` in a terminal.".into());
    } else if status.path_of("glab").is_some() {
        s.status = ToolStatus::Ready;
        s.manual_steps.push("Run `glab auth login` if you have not signed in yet.".into());
    } else {
        s.status = ToolStatus::Missing;
        s.action = recipe_for_env("gh", cfg, env).map(SetupAction::Install);
    }
    plan.push(s);

    // 17. API keys
    for (name, url_label, url) in [
        ("TRIPO_API_KEY", "Tripo platform (API Keys page)", "https://platform.tripo3d.ai"),
        ("ELEVENLABS_API_KEY", "ElevenLabs API keys", "https://elevenlabs.io/app/settings/api-keys"),
    ] {
        let desc = KNOWN_SECRETS.iter().find(|(n, _)| *n == name).map(|(_, d)| *d).unwrap_or("");
        let mut s = step(&format!("secret-{name}"), &format!("API key: {name}"), false, desc);
        s.you_provide.push(format!("Your {name} (create it on the provider's site)."));
        s.get_it.push(link(url_label, url));
        s.action = Some(SetupAction::SaveSecret { name: name.into() });
        s.manual_steps.push(os.secret_store_hint(name, SERVICE));
        plan.push(s);
    }

    // 18. Sculta
    let mut s = step("sculta", "Sculta (unverified)", false, "Headless parametric / modular / collision mesh generator for the 3D agent.");
    s.status = item_status(status, "sculta");
    s.you_provide.push(format!("The path to your {} (set `paths.sculta` in toolchain.toml), or a verified download URL + SHA-256.", exe("sculta")));
    if env.platform.is_macos() {
        s.get_it.push(link("Sculta source and documentation", "https://github.com/wrong-nebula/sculta"));
    } else {
        s.get_it.push(search_link("Sculta headless parametric modeling CLI"));
    }
    s.locations.extend(found_location(status, "sculta", &exe("sculta")));
    if let Some(cfg_dir) = &env.config_dir {
        s.locations.push(loc("toolchain.toml (paths.sculta)", cfg_dir.join("toolchain.toml")));
    }
    s.action = install_if_missing(status, cfg, "sculta", env);
    if env.platform.is_macos() {
        s.manual_steps.push("Install Node.js 18+ with npm, then rescan to enable the local Sculta installer.".into());
    }
    plan.push(s);

    // 19. Bezi
    let mut s = step("bezi", "Bezi (optional Unity AI assistant)", false, "Informational: Bezi runs inside the Unity Editor.");
    s.status = item_status(status, "bezi");
    s.get_it.push(link("Bezi", "https://www.bezi.com/"));
    s.manual_steps = status.get("bezi").map(|i| i.manual_steps.clone()).unwrap_or_default();
    s.action = Some(SetupAction::OpenUrl("https://www.bezi.com/".into()));
    plan.push(s);

    plan
}

/// Overlay secret presence (from [`crate::SecretsVault::list_known`]) onto the
/// `secret-*` steps, which [`setup_plan`] cannot see.
pub fn apply_secret_status(plan: &mut [SetupStep], secrets: &[SecretInfo]) {
    for s in plan.iter_mut() {
        if let Some(name) = s.id.strip_prefix("secret-") {
            if let Some(info) = secrets.iter().find(|i| i.name == name) {
                s.status = if info.is_set { ToolStatus::Ready } else { ToolStatus::Missing };
            }
        }
    }
}

/// One combined, confirmable recipe that installs every missing required or
/// recommended winget/Homebrew/pip tool, in dependency order. `None` if nothing is missing.
pub fn install_all_missing(status: &ToolchainStatus, cfg: &ToolchainConfig) -> Option<InstallRecipe> {
    install_all_missing_with(status, cfg, &ScanEnv::from_process())
}

/// [`install_all_missing`] for an explicit environment (platform).
pub fn install_all_missing_with(status: &ToolchainStatus, cfg: &ToolchainConfig, env: &ScanEnv) -> Option<InstallRecipe> {
    let ids = [
        "codex", "git", "git-lfs", "unity-hub", "unity-cli", "py", "blender", "ffmpeg", "oxipng", "uv",
    ];
    let mut steps = Vec::new();
    let mut post: Vec<String> = Vec::new();
    let mut unverified = false;
    let mut titles = Vec::new();
    for id in ids {
        if !missing(status, id) {
            continue;
        }
        if let Some(r) = recipe_for_env(id, cfg, env) {
            titles.push(r.title.clone());
            unverified |= r.unverified;
            steps.extend(r.steps);
            for p in r.post_install_manual_steps {
                if !post.contains(&p) {
                    post.push(p);
                }
            }
        }
    }
    // The add-on needs Python; py.exe is found again at run time (the per-user
    // launcher dir is searched even if the studio's PATH is stale).
    let py_available = !missing(status, "py") || titles.iter().any(|t| t.contains("Python"));
    if missing(status, "blender-mcp-addon") && py_available {
        if let Some(r) = recipe_for_env("blender-mcp-addon", cfg, env) {
            titles.push(r.title.clone());
            steps.extend(r.steps);
            post.extend(r.post_install_manual_steps);
        }
    }
    if steps.is_empty() {
        return None;
    }
    Some(InstallRecipe {
        tool_id: "all-missing".into(),
        title: format!("Install {}", titles.join(", ")),
        steps,
        requires_confirmation: true,
        unverified,
        post_install_manual_steps: post,
    })
}

/// Every exact path the studio uses.
pub fn locations(project: Option<&Path>) -> Vec<Location> {
    locations_with(project, &ScanEnv::from_process())
}

pub(crate) fn locations_with(project: Option<&Path>, env: &ScanEnv) -> Vec<Location> {
    let mut out = Vec::new();
    if let Some(c) = &env.config_dir {
        out.push(loc("Studio app config", c.join("config.toml")));
        out.push(loc("Toolchain overrides", c.join("toolchain.toml")));
    }
    if let Some(h) = &env.studio_home {
        out.push(loc("Studio bin dir", h.join("bin")));
        out.push(loc("Studio logs", h.join("logs")));
        out.push(loc("Studio downloads", h.join("downloads")));
    }
    if let Some(c) = &env.codex_home {
        out.push(loc("Codex home", c));
        out.push(loc("Codex sign-in (auth.json)", c.join("auth.json")));
        out.push(loc("Codex global config", c.join("config.toml")));
    }
    let editor_log = match env.platform {
        Platform::Windows => env.local_app_data.as_ref().map(|l| l.join("Unity").join("Editor").join("Editor.log")),
        Platform::MacOS => env.user_profile.as_ref().map(|h| h.join("Library").join("Logs").join("Unity").join("Editor.log")),
        Platform::Linux => env.user_profile.as_ref().map(|h| h.join(".config/unity3d/Editor.log")),
    };
    if let Some(l) = editor_log {
        out.push(loc("Unity Editor.log", l));
    }
    match env.platform {
        Platform::Windows => {
            let pf = program_files(env);
            out.push(loc("Unity Hub", pf.join("Unity Hub").join("Unity Hub.exe")));
            out.push(loc("Unity editors (Hub default)", pf.join("Unity").join("Hub").join("Editor")));
        }
        Platform::MacOS => {
            let apps = applications(env);
            out.push(loc("Unity Hub", apps.join("Unity Hub.app")));
            out.push(loc("Unity editors (Hub default)", apps.join("Unity").join("Hub").join("Editor")));
            if let Some(v) = crate::install::studio_venv_python(env) {
                out.push(loc("Studio Python environment", v.parent().and_then(Path::parent).unwrap_or(&v)));
            }
        }
        Platform::Linux => {}
    }
    if let Some(base) = crate::detect::blender_user_config_base(env) {
        let label = if env.platform.is_windows() {
            "Blender user config (add-ons under <version>\\scripts\\addons)"
        } else {
            "Blender user config (add-ons under <version>/scripts/addons)"
        };
        out.push(loc(label, base));
    }
    if let Some(root) = project {
        for (label, rel) in [
            ("Project root", ""),
            ("Project Codex config", ".codex/config.toml"),
            ("Agent rules & memories", ".gamedev-agent"),
            ("Studio database", ".gamedev-studio/studio.db"),
            ("Symbol index", ".gamedev-studio/index.db"),
            ("Asset previews", ".gamedev-studio/previews"),
            ("Agent worktrees", "worktrees"),
            ("Tier-2 staging", "_Staging"),
            ("Unity bridge heartbeat", "Library/AgentBridge/heartbeat.json"),
            ("Unity bridge package", "Packages/com.studio.agentbridge"),
            ("Unity package manifest", "Packages/manifest.json"),
            ("Game design document", "Docs/GDD.md"),
        ] {
            let p = if rel.is_empty() { root.to_path_buf() } else { root.join(rel) };
            out.push(loc(label, p));
        }
    }
    out
}

fn status_word(s: &ToolStatus) -> String {
    match s {
        ToolStatus::Ready => "ready".into(),
        ToolStatus::Missing => "missing".into(),
        ToolStatus::NeedsManualStep(m) => format!("needs step: {m}"),
        ToolStatus::Unknown => "unknown".into(),
    }
}

/// Replace the user's profile path with a placeholder and mask anything that
/// looks like a credential.
pub(crate) fn redact(text: &str, env: &ScanEnv) -> String {
    let mut out = text.to_string();
    if let Some(home) = &env.user_profile {
        let h = crate::display_path(home);
        if h.len() > 3 {
            out = out.replace(&h, if env.platform.is_windows() { "%USERPROFILE%" } else { "~" });
        }
    }
    const PREFIXES: [&str; 9] = ["sk-", "sk_", "tsk_", "ghp_", "gho_", "github_pat_", "glpat-", "xi_", "eyJ"];
    let mut result = String::with_capacity(out.len());
    let mut token = String::new();
    let flush = |token: &mut String, result: &mut String| {
        let secretish = token.len() >= 16 && PREFIXES.iter().any(|p| token.starts_with(p));
        if secretish {
            result.push_str("<redacted>");
        } else {
            result.push_str(token);
        }
        token.clear();
    };
    for c in out.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
            token.push(c);
        } else {
            flush(&mut token, &mut result);
            result.push(c);
        }
    }
    flush(&mut token, &mut result);
    result
}

/// A copyable plain-text report (paths under the user profile and anything
/// key-like are redacted; secret values are never included).
pub fn diagnostics(status: &ToolchainStatus, cfg: &ToolchainConfig, project: Option<&Path>) -> String {
    diagnostics_with(status, cfg, project, &ScanEnv::from_process())
}

pub(crate) fn diagnostics_with(status: &ToolchainStatus, cfg: &ToolchainConfig, project: Option<&Path>, env: &ScanEnv) -> String {
    let mut t = String::new();
    let _ = writeln!(t, "MAGS — toolchain diagnostics");
    let _ = writeln!(
        t,
        "studio {} | os {} {} | scanned_at_ms {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        status.scanned_at_ms
    );
    let _ = writeln!(t, "\n[tools]");
    for i in &status.items {
        let _ = writeln!(
            t,
            "{:<24} {:<14} {}{}",
            i.id,
            status_word(&i.status),
            i.path.as_deref().map(crate::display_path).unwrap_or_default(),
            i.version.as_deref().map(|v| format!("  ({v})")).unwrap_or_default()
        );
    }
    let _ = writeln!(t, "\n[codex login] {:?}", status.codex_login);
    let _ = writeln!(t, "\n[unity editors]");
    for e in &status.unity_editors {
        let _ = writeln!(t, "{}  {}", e.version, crate::display_path(&e.path));
    }
    let _ = writeln!(t, "\n[blender]");
    for b in &status.blender_installs {
        let _ = writeln!(t, "{}  {}", b.version.as_deref().unwrap_or("?"), crate::display_path(&b.path));
    }
    for d in &status.blender_addon_dirs {
        let _ = writeln!(t, "add-on dir: {}", crate::display_path(d));
    }
    let _ = writeln!(t, "\n[locations]");
    for l in locations_with(project, env) {
        let _ = writeln!(t, "{:<4} {:<40} {}", if l.exists { "ok" } else { "--" }, l.label, crate::display_path(&l.path));
    }
    let _ = writeln!(t, "\n[toolchain.toml]");
    let _ = writeln!(t, "{}", cfg.to_toml().unwrap_or_else(|e| format!("<unserializable: {e}>")));
    let _ = writeln!(t, "[secrets] values are never included; names: {}", KNOWN_SECRETS.iter().map(|(n, _)| *n).collect::<Vec<_>>().join(", "));
    redact(&t, env)
}

/// Executable to invoke for Hub CLI commands (`"<hub>" -- --headless …`):
/// the binary inside `Unity Hub.app` on macOS, `Unity Hub.exe` in an install dir.
pub fn unity_hub_cli(hub: &Path) -> PathBuf {
    if hub.extension().is_some_and(|e| e == "app") {
        hub.join("Contents").join("MacOS").join("Unity Hub")
    } else if hub.is_dir() {
        hub.join("Unity Hub.exe")
    } else {
        hub.to_path_buf()
    }
}

/// Unity editor versions (`6000.0.32f1`, …) in order of appearance, deduplicated.
pub fn parse_editor_versions(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for tok in text.split(|c: char| !(c.is_ascii_alphanumeric() || c == '.')) {
        if is_editor_version(tok) && !out.iter().any(|v| v == tok) {
            out.push(tok.to_string());
        }
    }
    out
}

fn is_editor_version(tok: &str) -> bool {
    let parts: Vec<&str> = tok.split('.').collect();
    if parts.len() != 3 || parts[0].len() != 4 || !parts[0].bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if !parts[1].bytes().all(|b| b.is_ascii_digit()) || parts[1].is_empty() {
        return false;
    }
    let p = parts[2];
    let Some(pos) = p.find(|c: char| c.is_ascii_alphabetic()) else { return false };
    let (num, rest) = p.split_at(pos);
    !num.is_empty()
        && num.bytes().all(|b| b.is_ascii_digit())
        && rest.len() >= 2
        && matches!(rest.as_bytes()[0], b'a' | b'b' | b'f' | b'p' | b'x')
        && rest[1..].bytes().all(|b| b.is_ascii_digit())
}

fn version_key(v: &str) -> Vec<u64> {
    v.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).filter_map(|s| s.parse().ok()).collect()
}

/// Pick the newest LTS Unity 6 editor from a releases listing. Lines that
/// mention "LTS" win; otherwise the newest final (`f`) 6000.x release is
/// returned (which may be a non-LTS update release — the UI should say so).
pub fn newest_lts(releases_output: &str) -> Option<String> {
    let newest = |vs: Vec<String>| {
        vs.into_iter()
            .filter(|v| v.starts_with("6000.") && v.contains('f'))
            .max_by_key(|v| version_key(v))
    };
    let lts: Vec<String> = releases_output
        .lines()
        .filter(|l| l.to_ascii_uppercase().contains("LTS"))
        .flat_map(parse_editor_versions)
        .collect();
    newest(lts).or_else(|| newest(parse_editor_versions(releases_output)))
}

/// Available releases via the Hub 3 CLI. Unity Hub 4.0+ refuses Hub CLI
/// commands — that case returns an error recommending the Unity CLI.
pub fn unity_hub_releases(hub: &Path) -> Result<Vec<String>> {
    let exe = unity_hub_cli(hub);
    let (ok, text) = run_with_timeout(&exe, &["--", "--headless", "editors", "--releases"], Duration::from_secs(120))
        .with_context(|| format!("running {} -- --headless editors --releases", exe.display()))?;
    let versions = parse_editor_versions(&text);
    if !ok || versions.is_empty() {
        if text.contains("unity editors") || text.to_ascii_lowercase().contains("unity cli") {
            let how = Platform::current().unity_cli_hint();
            bail!("Unity Hub 4.0+ no longer runs Hub CLI commands; install the Unity CLI (`{how}`) and use `unity editors -r`");
        }
        bail!("Unity Hub returned no releases (exit ok: {ok})");
    }
    Ok(versions)
}

/// Available releases via the Unity CLI (`unity editors -r`).
pub fn unity_cli_releases(unity_cli: &Path) -> Result<Vec<String>> {
    let (ok, text) = run_with_timeout(unity_cli, &["editors", "-r"], Duration::from_secs(120))
        .with_context(|| format!("running {} editors -r", unity_cli.display()))?;
    let versions = parse_editor_versions(&text);
    if !ok || versions.is_empty() {
        bail!("`unity editors -r` returned no releases (exit ok: {ok})");
    }
    Ok(versions)
}

fn split_changeset(version: &str) -> (&str, Option<&str>) {
    match version.split_once('@') {
        Some((v, c)) if !c.is_empty() => (v, Some(c)),
        _ => (version, None),
    }
}

/// Hub 3 CLI editor install. `version` may be `6000.0.32f1@<changeset>`.
/// Unity Hub 4.0+ does not run this; prefer [`install_unity_editor_cli_recipe`].
pub fn install_unity_editor_recipe(hub: &Path, version: &str, modules: &[&str]) -> InstallRecipe {
    let (v, changeset) = split_changeset(version);
    let mut args: Vec<String> = ["--", "--headless", "install", "--version", v].iter().map(|s| s.to_string()).collect();
    if let Some(c) = changeset {
        args.extend(["--changeset".to_string(), c.to_string()]);
    }
    if !modules.is_empty() {
        args.push("--module".into());
        args.extend(modules.iter().map(|m| m.to_string()));
    }
    InstallRecipe {
        tool_id: "unity-editor".into(),
        title: format!("Unity Editor {v} (Unity Hub)"),
        steps: vec![InstallStep::Run {
            description: format!("Install Unity {v} through Unity Hub"),
            command: Command { program: crate::display_path(&unity_hub_cli(hub)), args },
        }],
        requires_confirmation: true,
        unverified: false,
        post_install_manual_steps: vec![
            "Requires Unity Hub 3.x; Hub 4.0+ only accepts the Unity CLI (`unity install`).".into(),
        ],
    }
}

/// Unity CLI editor install: `unity install <version|lts> [-c <changeset>] [-m <module>...]`.
pub fn install_unity_editor_cli_recipe(unity_cli: &Path, version: &str, modules: &[&str]) -> InstallRecipe {
    let (v, changeset) = split_changeset(version);
    let mut args = vec!["install".to_string(), v.to_string()];
    if let Some(c) = changeset {
        args.extend(["-c".to_string(), c.to_string()]);
    }
    if !modules.is_empty() {
        args.push("-m".into());
        args.extend(modules.iter().map(|m| m.to_string()));
    }
    InstallRecipe {
        tool_id: "unity-editor".into(),
        title: format!("Unity Editor {v} (Unity CLI)"),
        steps: vec![InstallStep::Run {
            description: format!("Install Unity {v} with the Unity CLI"),
            command: Command { program: crate::display_path(unity_cli), args },
        }],
        requires_confirmation: true,
        unverified: false,
        post_install_manual_steps: vec![
            "If the editor asks for a license, activate one in Unity Hub → Preferences → Licenses.".into(),
        ],
    }
}

/// Create an empty Unity project in batch mode.
pub fn create_unity_project_recipe(unity: &Path, project: &Path) -> InstallRecipe {
    let project_s = crate::display_path(project);
    let log = crate::display_path(&project.join("create.log"));
    InstallRecipe {
        tool_id: "unity-project".into(),
        title: format!("New Unity project at {project_s}"),
        steps: vec![
            InstallStep::CreateDir { path: project.to_path_buf() },
            InstallStep::Run {
                description: "Create the Unity project (batch mode)".into(),
                command: Command {
                    program: crate::display_path(unity),
                    args: vec![
                        "-batchmode".into(),
                        "-quit".into(),
                        "-createProject".into(),
                        project_s.clone(),
                        "-logFile".into(),
                        log,
                    ],
                },
            },
        ],
        requires_confirmation: true,
        unverified: false,
        post_install_manual_steps: vec!["Then run \"Initialize Game Project\" to add the studio files and bridge package.".into()],
    }
}

/// A package the studio recommends in `Packages/manifest.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RecommendedPackage {
    pub name: String,
    /// `None`: version is tied to the editor (core package); add it through
    /// the bridge's `package_add` command so the editor resolves it.
    pub version: Option<String>,
    pub why: String,
}

/// Recommended packages for Unity 6 without knowing the exact editor. See
/// [`recommended_packages_for`]; URP/HDRP carry no version here.
pub fn recommended_packages(pipeline: &str) -> Vec<RecommendedPackage> {
    recommended_packages_for(pipeline, None, &BTreeMap::new())
}

/// Recommended packages for a specific editor.
///
/// Version choice, most to least authoritative:
/// 1. the version **bundled with that editor** (`Editor/Data/Resources/PackageManager`,
///    see [`editor_bundled_packages`]) — always compatible and resolvable offline;
///    Unity 6000.7 bundles e.g. Input System 6.7.0, Localization 2.0.0, Test Framework 1.9.0,
///    URP 17.x, so pinning older registry versions would downgrade or break them;
/// 2. the newest registry version whose `unity` minimum the editor satisfies
///    (checked on packages.unity.com, Dec 2026: Input System 1.20.2 needs 6000.0,
///    1.19.0 is the last for 2022.3);
/// 3. `None` (core packages such as URP when nothing is known) — added later through
///    the bridge's `package_add`.
pub fn recommended_packages_for(pipeline: &str, editor_version: Option<&str>, bundled: &BTreeMap<String, String>) -> Vec<RecommendedPackage> {
    let unity6 = editor_version.map(|v| v.split('.').next().and_then(|m| m.parse::<u32>().ok()).unwrap_or(6000) >= 6000).unwrap_or(true);
    let pick = |name: &str, registry: Option<&str>| -> Option<String> { bundled.get(name).cloned().or_else(|| registry.map(String::from)) };
    let p = |name: &str, registry: Option<&str>, why: &str| RecommendedPackage { name: name.into(), version: pick(name, registry), why: why.into() };
    let mut out = Vec::new();
    match pipeline.to_ascii_lowercase().as_str() {
        "urp" | "universal" | "com.unity.render-pipelines.universal" => {
            out.push(p("com.unity.render-pipelines.universal", None, "URP render pipeline (version matches the editor)"))
        }
        "hdrp" | "high-definition" | "com.unity.render-pipelines.high-definition" => {
            out.push(p("com.unity.render-pipelines.high-definition", None, "HDRP render pipeline (version matches the editor)"))
        }
        _ => {}
    }
    out.push(p("com.unity.inputsystem", Some(if unity6 { "1.20.2" } else { "1.19.0" }), "Input System action maps"));
    out.push(p("com.unity.test-framework", Some("1.4.6"), "Unity Test Framework (EditMode/PlayMode tests)"));
    out.push(p("com.unity.localization", Some("1.5.14"), "Localization string tables"));
    out.push(p("com.unity.nuget.newtonsoft-json", Some("3.2.2"), "JSON for the agent bridge"));
    out
}

/// The editor's data dir: `Editor/Data` for `…/Editor/Unity.exe` (Windows) or
/// `…/Editor/Unity` (Linux); `Unity.app/Contents` for
/// `…/Unity.app/Contents/MacOS/Unity` (macOS — `Contents/Resources/PackageManager`
/// holds `BuiltInPackages` and the offline `Editor/*.tgz`). A `.app` bundle path is accepted too.
fn editor_data_dir(unity_exe: &Path) -> Option<PathBuf> {
    if unity_exe.extension().is_some_and(|e| e == "app") {
        let d = unity_exe.join("Contents");
        return d.is_dir().then_some(d);
    }
    let parent = unity_exe.parent()?;
    let d = if parent.file_name().is_some_and(|n| n == "MacOS") {
        parent.parent()?.to_path_buf()
    } else {
        parent.join("Data")
    };
    d.is_dir().then_some(d)
}

/// Packages that ship inside an editor install: `BuiltInPackages/<name>/package.json`
/// plus the offline tarballs `Editor/<name>-<version>.tgz`. Built-in folders win.
pub fn editor_bundled_packages(unity_exe: &Path) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let Some(data) = editor_data_dir(unity_exe) else { return out };
    let pm = data.join("Resources/PackageManager");
    if let Ok(rd) = std::fs::read_dir(pm.join("Editor")) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            let Some(stem) = name.strip_suffix(".tgz") else { continue };
            // name-1.2.3 → split at the last '-' that is followed by a digit.
            if let Some(i) = stem.match_indices('-').map(|(i, _)| i).filter(|&i| stem[i + 1..].starts_with(|c: char| c.is_ascii_digit())).last() {
                out.insert(stem[..i].to_owned(), stem[i + 1..].to_owned());
            }
        }
    }
    if let Ok(rd) = std::fs::read_dir(pm.join("BuiltInPackages")) {
        for e in rd.flatten() {
            let Ok(text) = std::fs::read_to_string(e.path().join("package.json")) else { continue };
            let Ok(v) = serde_json::from_str::<serde_json::Value>(text.trim_start_matches('\u{feff}')) else { continue };
            if let (Some(n), Some(ver)) = (v["name"].as_str(), v["version"].as_str()) {
                if !n.starts_with("com.unity.modules.") {
                    out.insert(n.to_owned(), ver.to_owned());
                }
            }
        }
    }
    out
}

/// Editor version from a Hub-style install path (`…/Hub/Editor/<version>/Editor/Unity.exe`,
/// `…/Hub/Editor/<version>/Unity.app/Contents/MacOS/Unity` on macOS) or from
/// `Editor/Data/../../` folder names; `None` when the path does not encode it.
pub fn editor_version_from_path(unity_exe: &Path) -> Option<String> {
    unity_exe
        .ancestors()
        .filter_map(|a| a.file_name()?.to_str())
        .find(|n| {
            let mut it = n.split('.');
            matches!((it.next(), it.next()), (Some(a), Some(b)) if a.len() == 4 && a.chars().all(|c| c.is_ascii_digit()) && b.chars().next().is_some_and(|c| c.is_ascii_digit()))
        })
        .map(|n| n.trim_start_matches("Unity-").to_owned())
}

/// [`recommended_packages_patch_for`] for an installed editor executable.
pub fn recommended_packages_patch_for_editor(manifest_json: &str, pipeline: &str, unity_exe: &Path) -> Result<String> {
    let bundled = editor_bundled_packages(unity_exe);
    let version = editor_version_from_path(unity_exe);
    recommended_packages_patch_for(manifest_json, pipeline, version.as_deref(), &bundled)
}

/// Add the versioned [`recommended_packages`] missing from a Unity
/// `Packages/manifest.json`. Existing entries are never removed or changed;
/// unversioned (core) packages are skipped — add them with `package_add`.
/// Returns the input unchanged when nothing is missing.
pub fn recommended_packages_patch(manifest_json: &str, pipeline: &str) -> Result<String> {
    recommended_packages_patch_for(manifest_json, pipeline, None, &BTreeMap::new())
}

/// Like [`recommended_packages_patch`] with editor-aware versions ([`recommended_packages_for`]).
pub fn recommended_packages_patch_for(manifest_json: &str, pipeline: &str, editor_version: Option<&str>, bundled: &BTreeMap<String, String>) -> Result<String> {
    let parsed: serde_json::Value = serde_json::from_str(manifest_json).context("manifest.json is not valid JSON")?;
    let deps = parsed
        .get("dependencies")
        .and_then(|d| d.as_object())
        .context("manifest.json has no \"dependencies\" object")?;
    let to_add: Vec<(String, String)> = recommended_packages_for(pipeline, editor_version, bundled)
        .into_iter()
        .filter_map(|p| p.version.map(|v| (p.name, v)))
        .filter(|(name, _)| !deps.contains_key(name))
        .collect();
    manifest_add_dependencies(manifest_json, &to_add)
}

/// Add `(name, version-or-url)` entries to a Unity `Packages/manifest.json`, keeping its
/// formatting (indentation, other keys). Entries that already exist are never changed.
/// Returns the input unchanged when nothing is missing.
pub fn manifest_add_dependencies(manifest_json: &str, add: &[(String, String)]) -> Result<String> {
    let parsed: serde_json::Value = serde_json::from_str(manifest_json).context("manifest.json is not valid JSON")?;
    let deps = parsed
        .get("dependencies")
        .and_then(|d| d.as_object())
        .context("manifest.json has no \"dependencies\" object")?;
    let to_add: Vec<(String, String)> = add.iter().filter(|(n, _)| !deps.contains_key(n)).cloned().collect();
    if to_add.is_empty() {
        return Ok(manifest_json.to_string());
    }

    let (open, close) = find_dependencies_span(manifest_json).context("could not locate the dependencies object")?;
    let body = &manifest_json[open + 1..close];
    // Indentation of existing entries (default: 4 spaces, Unity's style).
    let indent = body
        .lines()
        .find(|l| l.trim_start().starts_with('"'))
        .map(|l| l[..l.len() - l.trim_start().len()].to_string())
        .unwrap_or_else(|| "    ".into());
    let closing_indent = manifest_json[..close]
        .rsplit('\n')
        .next()
        .filter(|s| s.trim().is_empty())
        .unwrap_or("  ")
        .to_string();

    let mut entries: Vec<(String, String)> = deps
        .iter()
        .map(|(k, v)| (k.clone(), serde_json::to_string(v).unwrap_or_else(|_| "\"\"".into())))
        .collect();
    entries.extend(to_add.into_iter().map(|(k, v)| (k, serde_json::to_string(&v).unwrap_or_default())));
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    let mut block = String::from("{\n");
    for (i, (k, v)) in entries.iter().enumerate() {
        let comma = if i + 1 < entries.len() { "," } else { "" };
        let _ = writeln!(block, "{indent}{}: {v}{comma}", serde_json::to_string(k).unwrap_or_default());
    }
    block.push_str(&closing_indent);
    block.push('}');

    let mut out = String::with_capacity(manifest_json.len() + 256);
    out.push_str(&manifest_json[..open]);
    out.push_str(&block);
    out.push_str(&manifest_json[close + 1..]);
    serde_json::from_str::<serde_json::Value>(&out).context("patched manifest is not valid JSON")?;
    Ok(out)
}

/// Byte offsets of the `{` and matching `}` of the top-level "dependencies".
fn find_dependencies_span(json: &str) -> Option<(usize, usize)> {
    let b = json.as_bytes();
    let mut depth = 0i32;
    let mut i = 0;
    let mut last_key: Option<(usize, usize)> = None;
    let mut target_open: Option<usize> = None;
    while i < b.len() {
        match b[i] {
            b'"' => {
                let start = i + 1;
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                last_key = Some((start, i));
            }
            b'{' => {
                if depth == 1 && target_open.is_none() {
                    if let Some((s, e)) = last_key {
                        if &json[s..e] == "dependencies" {
                            target_open = Some(i);
                        }
                    }
                }
                depth += 1;
            }
            b'}' => {
                depth -= 1;
                if depth == 1 {
                    if let Some(open) = target_open {
                        return Some((open, i));
                    }
                }
            }
            b',' => last_key = None,
            _ => {}
        }
        i += 1;
    }
    None
}

/// Python lines (unindented) that pin the add-on's listener to loopback.
fn blender_prefs_lines() -> Vec<String> {
    vec![
        format!("a = bpy.context.preferences.addons.get('{BLENDER_MCP_MODULE}')"),
        "p = a.preferences if a is not None else None".into(),
        "for k, v in (('bind_address', '127.0.0.1'), ('allow_remote_connections', False)):".into(),
        "    if p is not None and hasattr(p, k): setattr(p, k, v)".into(),
    ]
}

/// Join `(indent level, line)` pairs into Python source (4 spaces per level).
fn python_source(lines: &[(usize, String)]) -> String {
    let mut src = String::new();
    for (level, line) in lines {
        src.push_str(&"    ".repeat(*level));
        src.push_str(line);
        src.push('\n');
    }
    src
}

/// Enable the add-on persistently in the user's Blender preferences (headless
/// Blender, user prefs kept — no `--factory-startup`). Also pins the add-on's
/// listener to loopback.
pub fn blender_enable_addon_recipe(blender_exe: &Path) -> InstallRecipe {
    let m = BLENDER_MCP_MODULE;
    let mut lines: Vec<(usize, String)> = vec![
        (0, "import bpy, addon_utils".into()),
        (0, format!("addon_utils.enable('{m}', default_set=True, persistent=True)")),
        (0, format!("if bpy.context.preferences.addons.get('{m}') is None: raise RuntimeError('add-on {m} could not be enabled')")),
    ];
    lines.extend(blender_prefs_lines().into_iter().map(|l| (0, l)));
    lines.push((0, "bpy.ops.wm.save_userpref()".into()));
    let expr = python_source(&lines);
    InstallRecipe {
        tool_id: "blender-mcp-addon".into(),
        title: "Enable the MCP for Blender add-on".into(),
        steps: vec![InstallStep::Run {
            description: "Enable the add-on in Blender's preferences (headless)".into(),
            command: Command {
                program: crate::display_path(blender_exe),
                args: vec![
                    "--background".into(),
                    "--python-exit-code".into(),
                    "1".into(),
                    "--python-expr".into(),
                    expr,
                ],
            },
        }],
        requires_confirmation: true,
        unverified: false,
        post_install_manual_steps: vec![],
    }
}

/// The command [`launch_blender_with_mcp`] runs.
pub fn launch_blender_command(blender_exe: &Path) -> Command {
    let m = BLENDER_MCP_MODULE;
    let port = BLENDER_MCP_PORT;
    let mut lines: Vec<(usize, String)> = vec![
        (0, "import bpy, addon_utils".into()),
        (0, "def _studio_start_mcp():".into()),
        (1, "try:".into()),
        (2, format!("if bpy.context.preferences.addons.get('{m}') is None: addon_utils.enable('{m}', default_set=True, persistent=True)")),
    ];
    lines.extend(blender_prefs_lines().into_iter().map(|l| (2, l)));
    lines.extend([
        (2, "s = bpy.context.scene".to_string()),
        (2, format!("if hasattr(s, 'blendermcp_port'): s.blendermcp_port = {port}")),
        (2, "if not getattr(s, 'blendermcp_server_running', False): bpy.ops.blendermcp.start_server()".to_string()),
        (1, "except Exception as e:".to_string()),
        (2, "print('MAGS: could not start MCP for Blender:', e)".to_string()),
        (1, "return None".to_string()),
        (0, "bpy.app.timers.register(_studio_start_mcp, first_interval=1.5)".to_string()),
    ]);
    let expr = python_source(&lines);
    Command {
        program: crate::display_path(blender_exe),
        args: vec!["--python-expr".into(), expr],
    }
}

/// Start Blender's GUI with the MCP server on 127.0.0.1:9876. The process is
/// detached (not waited on); `CREATE_NO_WINDOW` only hides its console.
pub fn launch_blender_with_mcp(blender_exe: &Path) -> Result<()> {
    let cmd = launch_blender_command(blender_exe);
    studio_proc::std_command(&cmd.program)
        .args(&cmd.args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .with_context(|| format!("starting {}", blender_exe.display()))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::detect::{CodexLoginState, ToolItem};

    fn item(id: &str, status: ToolStatus, path: Option<&str>) -> ToolItem {
        ToolItem {
            id: id.into(),
            display: id.into(),
            status,
            path: path.map(PathBuf::from),
            version: None,
            install: None,
            manual_steps: vec![],
            docs_url: None,
        }
    }

    fn status_all_missing() -> ToolchainStatus {
        let ids = [
            "codex", "py", "uv", "ffmpeg", "oxipng", "git", "gh", "glab", "git-lfs", "gh-auth", "sculta", "unity-cli",
            "unity-hub", "unity-editor", "blender", "blender-mcp-addon", "blender-socket", "codex-login", "bezi",
        ];
        ToolchainStatus {
            items: ids.iter().map(|id| item(id, ToolStatus::Missing, None)).collect(),
            unity_editors: vec![],
            blender_installs: vec![],
            blender_addon_dirs: vec![],
            codex_login: CodexLoginState::Unknown,
            scanned_at_ms: 0,
        }
    }

    fn win_env(root: &Path) -> ScanEnv {
        ScanEnv {
            path_var: None,
            extra_dirs: vec![],
            studio_home: Some(root.join("Local/gamedev-studio")),
            app_data: Some(root.join("Roaming")),
            local_app_data: Some(root.join("Local")),
            user_profile: Some(root.join("Users/dev")),
            codex_home: Some(root.join("Users/dev/.codex")),
            config_dir: Some(root.join("Roaming/gamedev-studio")),
            program_files: vec![root.join("Program Files")],
            platform: Platform::Windows,
            applications: vec![],
            cwd: root.to_path_buf(),
            codex_login_timeout: Duration::from_secs(1),
            socket_timeout: Duration::from_millis(50),
        }
    }

    #[test]
    fn plan_order_and_required_flags() {
        let tmp = tempfile::tempdir().unwrap();
        let env = win_env(tmp.path());
        let plan = setup_plan_with(&status_all_missing(), &ToolchainConfig::default(), None, &env);
        let ids: Vec<&str> = plan.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "codex-cli", "codex-signin", "codex-windows-sandbox", "git-lfs", "unity-hub", "unity-cli", "unity-editor",
                "unity-project", "py", "blender", "blender-mcp-addon", "blender-mcp-connect", "ffmpeg", "oxipng", "uv",
                "git-host-cli", "secret-TRIPO_API_KEY", "secret-ELEVENLABS_API_KEY", "sculta", "bezi"
            ]
        );
        let required: Vec<&str> = plan.iter().filter(|s| s.required).map(|s| s.id.as_str()).collect();
        assert_eq!(
            required,
            ["codex-cli", "codex-signin", "codex-windows-sandbox", "git-lfs", "unity-hub", "unity-editor", "unity-project", "py"]
        );
        let by = |id: &str| plan.iter().find(|s| s.id == id).unwrap();
        assert!(matches!(by("codex-signin").action, Some(SetupAction::CodexSignIn)));
        assert!(matches!(by("codex-windows-sandbox").action, Some(SetupAction::CodexWindowsSandbox)));
        assert!(by("codex-signin").locations[0].path.ends_with(".codex/auth.json"));
        match &by("git-lfs").action {
            Some(SetupAction::Install(r)) => {
                let shown: Vec<String> = r.steps.iter().map(|s| s.description()).collect();
                assert!(shown[0].contains("Git.Git") && shown[1].contains("GitHub.GitLFS") && shown[2].contains("git lfs install"), "{shown:?}");
            }
            other => panic!("{other:?}"),
        }
        assert!(by("unity-hub").locations[0].path.ends_with("Unity Hub/Unity Hub.exe"));
        assert!(by("unity-editor").action.is_none(), "needs Hub or CLI first");
        assert!(matches!(by("unity-project").action, Some(SetupAction::CreateUnityProject)));
        assert!(matches!(by("secret-TRIPO_API_KEY").action, Some(SetupAction::SaveSecret { .. })));
        assert!(by("secret-TRIPO_API_KEY").manual_steps[0].contains("TRIPO_API_KEY.gamedev-studio"));
        assert!(by("sculta").get_it[0].label.starts_with("search: "));
        assert!(by("sculta").action.is_none());

        let mut plan2 = plan.clone();
        apply_secret_status(
            &mut plan2,
            &[SecretInfo { name: "TRIPO_API_KEY".into(), description: String::new(), is_set: true }],
        );
        assert_eq!(plan2.iter().find(|s| s.id == "secret-TRIPO_API_KEY").unwrap().status, ToolStatus::Ready);
    }

    #[test]
    fn plan_actions_follow_what_is_installed() {
        let tmp = tempfile::tempdir().unwrap();
        let env = win_env(tmp.path());
        let mut st = status_all_missing();
        for (id, path) in [
            ("unity-cli", r"C:\Users\dev\AppData\Local\Microsoft\WindowsApps\unity.exe"),
            ("blender", r"C:\Program Files\Blender Foundation\Blender 4.5\blender.exe"),
            ("gh", r"C:\Program Files\GitHub CLI\gh.exe"),
            ("blender-mcp-addon", r"C:\addons\blender_mcp.py"),
        ] {
            let it = st.items.iter_mut().find(|i| i.id == id).unwrap();
            it.status = ToolStatus::Ready;
            it.path = Some(path.into());
        }
        st.items.iter_mut().find(|i| i.id == "gh-auth").unwrap().status = ToolStatus::NeedsManualStep("x".into());
        let cfg = ToolchainConfig { unity_version: Some("6000.0.32f1@abcdef123456".into()), ..Default::default() };
        let plan = setup_plan_with(&st, &cfg, Some(tmp.path()), &env);
        let by = |id: &str| plan.iter().find(|s| s.id == id).unwrap();
        match &by("unity-editor").action {
            Some(SetupAction::Install(r)) => match &r.steps[0] {
                InstallStep::Run { command, .. } => {
                    assert!(command.program.ends_with("unity.exe"));
                    assert_eq!(command.args, ["install", "6000.0.32f1", "-c", "abcdef123456"]);
                }
                other => panic!("{other:?}"),
            },
            other => panic!("{other:?}"),
        }
        assert!(matches!(by("blender-mcp-addon").action, Some(SetupAction::EnableBlenderAddon(_))));
        assert!(matches!(by("blender-mcp-connect").action, Some(SetupAction::LaunchBlenderWithMcp { .. })));
        assert!(matches!(by("git-host-cli").action, Some(SetupAction::GhAuthLogin)));
        assert!(matches!(by("unity-project").status, ToolStatus::NeedsManualStep(_)));

        // Hub-only path → InstallUnityEditor with "lts" for the app to resolve.
        let mut st2 = status_all_missing();
        let hub = st2.items.iter_mut().find(|i| i.id == "unity-hub").unwrap();
        hub.status = ToolStatus::Ready;
        hub.path = Some(r"C:\Program Files\Unity Hub\Unity Hub.exe".into());
        let plan = setup_plan_with(&st2, &ToolchainConfig::default(), None, &env);
        match &plan.iter().find(|s| s.id == "unity-editor").unwrap().action {
            Some(SetupAction::InstallUnityEditor { version, modules, .. }) => {
                assert_eq!(version, "lts");
                assert!(modules.is_empty());
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn linux_setup_uses_native_paths_and_isolates_python() {
        let tmp = tempfile::tempdir().unwrap();
        let mut env = crate::detect::mac_test_env(tmp.path());
        env.platform = Platform::Linux;
        env.local_app_data = None;
        let cfg = ToolchainConfig::default();
        let plan = setup_plan_with(&status_all_missing(), &cfg, None, &env);
        let by = |id: &str| plan.iter().find(|s| s.id == id).unwrap();
        assert_eq!(by("py").title, "Python 3 (python3)");
        assert!(by("unity-editor").locations[0].path.ends_with("Editor/Unity"));
        assert!(by("unity-hub").locations[0].path.ends_with("unityhub"));
        assert!(by("unity-cli").action.is_none());
        for item in &plan {
            if let Some(SetupAction::Install(r)) = &item.action {
                assert!(r.requires_confirmation);
                for step in &r.steps {
                    if let InstallStep::Run { command, .. } = step {
                        assert!(!["winget", "py", "brew"].contains(&command.program.as_str()));
                    }
                }
            }
        }
        let pip = recipe_for_env("blender-mcp-addon", &cfg, &env).unwrap();
        let InstallStep::Run { command, .. } = &pip.steps[1] else { panic!() };
        assert!(Path::new(&command.program).ends_with("venv/bin/python3"));
        env.studio_home = None;
        assert!(recipe_for_env("blender-mcp-addon", &cfg, &env).is_none());
    }

    #[test]
    fn install_all_missing_combines_in_order() {
        let tmp = tempfile::tempdir().unwrap();
        let env = win_env(tmp.path());
        let r = install_all_missing_with(&status_all_missing(), &ToolchainConfig::default(), &env).unwrap();
        assert!(r.requires_confirmation);
        let ids: Vec<String> = r
            .steps
            .iter()
            .filter_map(|s| match s {
                InstallStep::Run { command, .. } if command.program == "winget" => {
                    command.args.iter().position(|a| a == "--id").map(|i| command.args[i + 1].clone())
                }
                _ => None,
            })
            .collect();
        assert_eq!(
            ids,
            ["OpenAI.Codex", "Git.Git", "GitHub.GitLFS", "Unity.UnityHub", "Unity.CLI", "Python.Python.3.13", "BlenderFoundation.Blender", "Gyan.FFmpeg", "Shssoichiro.Oxipng", "astral-sh.uv"]
        );
        assert!(r.steps.iter().any(|s| matches!(s, InstallStep::CopyBlenderAddon { .. })));
        let mut ready = status_all_missing();
        for i in &mut ready.items {
            i.status = ToolStatus::Ready;
        }
        assert!(install_all_missing_with(&ready, &ToolchainConfig::default(), &env).is_none());
        assert!(install_all_missing(&ready, &ToolchainConfig::default()).is_none());
    }

    fn mac_status_all_missing() -> ToolchainStatus {
        let mut st = status_all_missing();
        st.items.push(item("homebrew", ToolStatus::NeedsManualStep("install Homebrew".into()), None));
        st
    }

    #[test]
    #[cfg_attr(windows, ignore = "simulates macOS paths; on a Windows host Path::join inserts backslashes")]
    fn macos_plan_uses_homebrew_keychain_and_app_bundles() {
        let tmp = tempfile::tempdir().unwrap();
        let env = crate::detect::mac_test_env(tmp.path());
        let plan = setup_plan_with(&mac_status_all_missing(), &ToolchainConfig::default(), None, &env);
        let ids: Vec<&str> = plan.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(&ids[..4], ["homebrew", "codex-cli", "codex-signin", "codex-windows-sandbox"]);
        let by = |id: &str| plan.iter().find(|s| s.id == id).unwrap();
        let brew = by("homebrew");
        assert!(brew.required && brew.action.is_none(), "the Homebrew installer is never run by the studio");
        assert!(brew.manual_steps[0].contains("Homebrew/install/HEAD/install.sh"));
        let sandbox = by("codex-windows-sandbox");
        assert!(!sandbox.required && sandbox.status == ToolStatus::Ready && sandbox.action.is_none());
        match &by("codex-cli").action {
            Some(SetupAction::Install(r)) => assert!(matches!(&r.steps[0], InstallStep::Run { command, .. } if command.args.ends_with(&["--cask".to_string(), "codex".to_string()]))),
            other => panic!("{other:?}"),
        }
        assert!(by("codex-cli").locations[0].path.ends_with("codex"));
        match &by("git-lfs").action {
            Some(SetupAction::Install(r)) => {
                let shown: Vec<String> = r.steps.iter().map(|s| s.description()).collect();
                assert!(shown[0].contains("brew") && shown[0].ends_with("install git") && shown[1].ends_with("install git-lfs") && shown[2].contains("git lfs install"), "{shown:?}");
            }
            other => panic!("{other:?}"),
        }
        assert!(by("unity-hub").locations[0].path.ends_with("Applications/Unity Hub.app/Contents/MacOS/Unity Hub"));
        assert!(by("unity-editor").summary.contains("mac-il2cpp") && by("unity-editor").summary.contains("windows-mono"));
        assert!(by("unity-editor").locations[0].path.ends_with("Unity/Hub/Editor/<version>/Unity.app/Contents/MacOS/Unity"));
        assert_eq!(by("py").title, "Python 3 (python3)");
        assert!(by("py").locations.iter().any(|l| l.path.ends_with("gamedev-studio/venv/bin/python3")));
        match &by("blender-mcp-addon").action {
            Some(SetupAction::Install(r)) => assert!(r.steps.iter().any(|s| matches!(s, InstallStep::CopyBlenderAddon { python } if python.ends_with("venv/bin/python3")))),
            other => panic!("{other:?}"),
        }
        let secret = by("secret-TRIPO_API_KEY");
        assert!(secret.manual_steps[0].contains("macOS Keychain") && secret.manual_steps[0].contains("`TRIPO_API_KEY`"));
        assert!(by("sculta").you_provide[0].contains("your sculta ("));
        for s in &plan {
            if let Some(SetupAction::Install(r)) = &s.action {
                assert!(r.steps.iter().all(|st| !st.description().contains("winget")), "{}: {r:?}", s.id);
            }
        }

        let all = install_all_missing_with(&mac_status_all_missing(), &ToolchainConfig::default(), &env).unwrap();
        let brewed: Vec<String> = all
            .steps
            .iter()
            .filter_map(|s| match s {
                InstallStep::Run { command, .. } if command.program == "/usr/bin/env" => command.args.last().cloned(),
                _ => None,
            })
            .collect();
        assert_eq!(brewed, ["codex", "git", "git-lfs", "unity-hub", "unity-cli", "python@3.13", "blender", "ffmpeg", "oxipng", "uv"]);
        assert!(all.steps.iter().any(|s| matches!(s, InstallStep::CopyBlenderAddon { .. })));
    }

    #[test]
    #[cfg_attr(windows, ignore = "simulates macOS paths; on a Windows host Path::join inserts backslashes")]
    fn macos_locations_and_redaction() {
        let tmp = tempfile::tempdir().unwrap();
        let env = crate::detect::mac_test_env(tmp.path());
        let locs = locations_with(None, &env);
        let get = |label: &str| locs.iter().find(|l| l.label == label).unwrap_or_else(|| panic!("{label}"));
        assert!(get("Studio app config").path.ends_with("Users/dev/Library/Application Support/gamedev-studio/config.toml"));
        assert!(get("Studio logs").path.ends_with("Library/Application Support/gamedev-studio/logs"));
        assert!(get("Codex home").path.ends_with("Users/dev/.codex"));
        assert!(get("Unity Editor.log").path.ends_with("Users/dev/Library/Logs/Unity/Editor.log"));
        assert!(get("Unity Hub").path.ends_with("Applications/Unity Hub.app"));
        assert!(get("Unity editors (Hub default)").path.ends_with("Applications/Unity/Hub/Editor"));
        assert!(get("Studio Python environment").path.ends_with("gamedev-studio/venv"));
        assert!(get("Blender user config (add-ons under <version>/scripts/addons)").path.ends_with("Library/Application Support/Blender"));

        let mut st = status_all_missing();
        st.items[0].path = Some(tmp.path().join("Users/dev/.local/bin/codex"));
        let report = diagnostics_with(&st, &ToolchainConfig::default(), None, &env);
        let home = crate::display_path(&tmp.path().join("Users/dev"));
        assert!(!report.contains(&home), "user profile path must be redacted");
        assert!(report.contains("~/.local/bin/codex") && report.contains("~/Library/Logs/Unity/Editor.log"));
    }

    #[test]
    fn macos_editor_bundle_layout() {
        let tmp = tempfile::tempdir().unwrap();
        // Layout of Unity's own 6000.3.30f1 macOS installer (Unity.app/Contents/…).
        let app = tmp.path().join("Applications/Unity/Hub/Editor/6000.3.30f1/Unity.app");
        let pm = app.join("Contents/Resources/PackageManager");
        std::fs::create_dir_all(pm.join("BuiltInPackages/com.unity.inputsystem")).unwrap();
        std::fs::write(pm.join("BuiltInPackages/com.unity.inputsystem/package.json"), r#"{"name":"com.unity.inputsystem","version":"1.17.0"}"#).unwrap();
        std::fs::create_dir_all(pm.join("Editor")).unwrap();
        std::fs::write(pm.join("Editor/com.unity.nuget.newtonsoft-json-3.2.2.tgz"), b"").unwrap();
        let exe = app.join("Contents/MacOS/Unity");
        std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
        std::fs::write(&exe, b"").unwrap();
        assert_eq!(crate::detect::mac_editor_exe(&tmp.path().join("Applications/Unity/Hub/Editor/6000.3.30f1")), exe);
        for p in [&exe, &app] {
            let b = editor_bundled_packages(p);
            assert_eq!(b["com.unity.inputsystem"], "1.17.0", "{}", p.display());
            assert_eq!(b["com.unity.nuget.newtonsoft-json"], "3.2.2");
        }
        assert_eq!(editor_version_from_path(&exe).as_deref(), Some("6000.3.30f1"));
        assert_eq!(
            unity_hub_cli(Path::new("/Applications/Unity Hub.app")),
            Path::new("/Applications/Unity Hub.app/Contents/MacOS/Unity Hub")
        );
        let r = install_unity_editor_cli_recipe(Path::new("/opt/homebrew/bin/unity"), "6000.3.30f1", &["mac-il2cpp", "windows-mono"]);
        assert!(matches!(&r.steps[0], InstallStep::Run { command, .. } if command.args == ["install", "6000.3.30f1", "-m", "mac-il2cpp", "windows-mono"]));
    }

    #[test]
    fn recipe_argv_shapes() {
        let hub = Path::new(r"C:\Program Files\Unity Hub\Unity Hub.exe");
        let r = install_unity_editor_recipe(hub, "6000.0.32f1@b2e806cf271c", &["windows-il2cpp"]);
        match &r.steps[0] {
            InstallStep::Run { command, .. } => {
                assert_eq!(command.program, r"C:\Program Files\Unity Hub\Unity Hub.exe");
                assert_eq!(
                    command.args,
                    ["--", "--headless", "install", "--version", "6000.0.32f1", "--changeset", "b2e806cf271c", "--module", "windows-il2cpp"]
                );
            }
            other => panic!("{other:?}"),
        }
        let r = install_unity_editor_cli_recipe(Path::new("/opt/unity"), "lts", &[]);
        match &r.steps[0] {
            InstallStep::Run { command, .. } => assert_eq!(command.args, ["install", "lts"]),
            other => panic!("{other:?}"),
        }
        let r = create_unity_project_recipe(Path::new("/opt/Unity/Editor/Unity"), Path::new("/games/Sky"));
        assert!(matches!(&r.steps[0], InstallStep::CreateDir { path } if path == Path::new("/games/Sky")));
        match &r.steps[1] {
            InstallStep::Run { command, .. } => {
                let log = crate::display_path(&Path::new("/games/Sky").join("create.log")); // `\` on Windows
                assert_eq!(command.args, ["-batchmode", "-quit", "-createProject", "/games/Sky", "-logFile", log.as_str()]);
            }
            other => panic!("{other:?}"),
        }
        let r = blender_enable_addon_recipe(Path::new("/opt/blender/blender"));
        match &r.steps[0] {
            InstallStep::Run { command, .. } => {
                assert_eq!(&command.args[..4], ["--background", "--python-exit-code", "1", "--python-expr"]);
                assert!(!command.args.iter().any(|a| a == "--factory-startup"));
                let expr = &command.args[4];
                assert!(expr.contains("addon_utils.enable('blender_mcp', default_set=True, persistent=True)"));
                assert!(expr.contains("bpy.ops.wm.save_userpref()"));
                assert!(expr.contains("'bind_address', '127.0.0.1'") && expr.contains("'allow_remote_connections', False"));
            }
            other => panic!("{other:?}"),
        }
        let c = launch_blender_command(Path::new("/opt/blender/blender"));
        assert_eq!(c.args[0], "--python-expr");
        let expr = &c.args[1];
        assert!(expr.contains("bpy.app.timers.register(_studio_start_mcp"));
        assert!(expr.contains("bpy.ops.blendermcp.start_server()"));
        assert!(expr.contains("s.blendermcp_port = 9876"));
        assert!(expr.contains("'bind_address', '127.0.0.1'"));
        assert!(!expr.contains("0.0.0.0"));
        // The generated Python must at least be well-formed (indentation, syntax).
        if let Ok(py) = which::which("python3") {
            for src in [expr.as_str(), match &blender_enable_addon_recipe(Path::new("b")).steps[0] {
                InstallStep::Run { command, .. } => command.args[4].as_str(),
                _ => unreachable!(),
            }] {
                let out = studio_proc::std_command(&py)
                    .args(["-I", "-c", "import ast,sys; ast.parse(sys.argv[1])", src])
                    .output()
                    .unwrap();
                assert!(out.status.success(), "{}\n{src}", String::from_utf8_lossy(&out.stderr));
            }
        }
    }

    #[test]
    fn releases_parsing() {
        let text = "6000.0.32f1 (LTS)\n6000.2.9f1\n6000.3.4f1 LTS\n2022.3.55f1 , installed at C:\\x\n6000.4.0b3\nnoise 1.2.3\n";
        assert_eq!(parse_editor_versions(text), ["6000.0.32f1", "6000.2.9f1", "6000.3.4f1", "2022.3.55f1", "6000.4.0b3"]);
        assert_eq!(newest_lts(text).as_deref(), Some("6000.3.4f1"));
        assert_eq!(newest_lts("6000.1.2f1\n6000.0.9f1\n6000.4.0b3").as_deref(), Some("6000.1.2f1"));
        assert_eq!(newest_lts("nothing"), None);
        assert_eq!(unity_hub_cli(Path::new("/nonexistent/Unity Hub.exe")), Path::new("/nonexistent/Unity Hub.exe"));
    }

    #[test]
    fn packages_patch_is_additive_and_idempotent() {
        let manifest = "{\n  \"dependencies\": {\n    \"com.unity.ai.navigation\": \"2.0.5\",\n    \"com.unity.inputsystem\": \"1.11.2\",\n    \"com.unity.modules.physics\": \"1.0.0\"\n  },\n  \"testables\": [\"com.studio.agentbridge\"]\n}\n";
        let out = recommended_packages_patch(manifest, "URP").unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        let d = v["dependencies"].as_object().unwrap();
        assert_eq!(d["com.unity.inputsystem"], "1.11.2", "existing versions are never changed");
        assert_eq!(d["com.unity.test-framework"], "1.4.6");
        assert_eq!(d["com.unity.localization"], "1.5.14");
        assert_eq!(d["com.unity.nuget.newtonsoft-json"], "3.2.2");
        assert!(d.contains_key("com.unity.ai.navigation") && d.contains_key("com.unity.modules.physics"));
        assert!(!d.contains_key("com.unity.render-pipelines.universal"), "core package left to package_add");
        assert_eq!(v["testables"][0], "com.studio.agentbridge");
        assert!(out.contains("    \"com.unity.ai.navigation\": \"2.0.5\",\n"), "{out}");
        assert!(out.ends_with("  },\n  \"testables\": [\"com.studio.agentbridge\"]\n}\n"), "{out}");
        assert_eq!(recommended_packages_patch(&out, "URP").unwrap(), out);
        assert!(recommended_packages("HDRP").iter().any(|p| p.name.ends_with("high-definition") && p.version.is_none()));
        assert!(recommended_packages_patch("{}", "URP").is_err());
        assert!(recommended_packages_patch("nope", "URP").is_err());
    }

    #[test]
    fn packages_follow_the_editor() {
        let tmp = tempfile::tempdir().unwrap();
        let editor = tmp.path().join("Hub/Editor/6000.7.0f1/Editor");
        let pm = editor.join("Data/Resources/PackageManager");
        for (n, v) in [("com.unity.inputsystem", "6.7.0"), ("com.unity.render-pipelines.universal", "17.7.0"), ("com.unity.modules.ai", "1.0.0")] {
            std::fs::create_dir_all(pm.join("BuiltInPackages").join(n)).unwrap();
            std::fs::write(pm.join("BuiltInPackages").join(n).join("package.json"), format!("\u{feff}{{\"name\":\"{n}\",\"version\":\"{v}\"}}")).unwrap();
        }
        std::fs::create_dir_all(pm.join("Editor")).unwrap();
        std::fs::write(pm.join("Editor/com.unity.nuget.newtonsoft-json-3.2.2.tgz"), b"").unwrap();
        std::fs::write(pm.join("Editor/com.unity.2d.tilemap.extras-10.0.2.tgz"), b"").unwrap();
        let exe = editor.join("Unity.exe");
        let b = editor_bundled_packages(&exe);
        assert_eq!(b["com.unity.inputsystem"], "6.7.0");
        assert_eq!(b["com.unity.2d.tilemap.extras"], "10.0.2");
        assert!(!b.contains_key("com.unity.modules.ai"));
        assert_eq!(editor_version_from_path(&exe).as_deref(), Some("6000.7.0f1"));
        let manifest = "{\n  \"dependencies\": {\n    \"com.unity.modules.physics\": \"1.0.0\"\n  }\n}\n";
        let out: serde_json::Value = serde_json::from_str(&recommended_packages_patch_for_editor(manifest, "URP", &exe).unwrap()).unwrap();
        let d = &out["dependencies"];
        assert_eq!(d["com.unity.inputsystem"], "6.7.0", "bundled version wins over the registry pin");
        assert_eq!(d["com.unity.render-pipelines.universal"], "17.7.0", "URP gets the editor's version");
        assert_eq!(d["com.unity.localization"], "1.5.14");
        // 2022.3 editors get the last compatible Input System.
        let old = recommended_packages_for("Builtin", Some("2022.3.62f1"), &BTreeMap::new());
        assert_eq!(old.iter().find(|p| p.name == "com.unity.inputsystem").unwrap().version.as_deref(), Some("1.19.0"));
        assert_eq!(editor_version_from_path(Path::new("C:/Tools/Unity/Editor/Unity.exe")), None);
    }

    #[test]
    fn locations_for_project_and_diagnostics_redaction() {
        let tmp = tempfile::tempdir().unwrap();
        let env = win_env(tmp.path());
        let project = tmp.path().join("Users/dev/Games/Sky");
        std::fs::create_dir_all(project.join(".gamedev-agent")).unwrap();
        std::fs::create_dir_all(project.join("_Staging")).unwrap();
        let locs = locations_with(Some(&project), &env);
        let get = |label: &str| locs.iter().find(|l| l.label == label).unwrap_or_else(|| panic!("{label}"));
        assert!(get("Studio app config").path.ends_with("Roaming/gamedev-studio/config.toml"));
        assert!(get("Toolchain overrides").path.ends_with("Roaming/gamedev-studio/toolchain.toml"));
        assert!(get("Studio logs").path.ends_with("Local/gamedev-studio/logs"));
        assert!(get("Studio bin dir").path.ends_with("Local/gamedev-studio/bin"));
        assert!(get("Codex sign-in (auth.json)").path.ends_with("Users/dev/.codex/auth.json"));
        assert!(get("Codex global config").path.ends_with(".codex/config.toml"));
        assert!(get("Unity Editor.log").path.ends_with("Local/Unity/Editor/Editor.log"));
        assert!(get("Agent rules & memories").exists);
        assert!(get("Tier-2 staging").exists);
        assert!(!get("Studio database").exists);
        for label in ["Project Codex config", "Symbol index", "Asset previews", "Agent worktrees", "Unity bridge heartbeat", "Unity bridge package"] {
            get(label);
        }
        assert!(get("Studio database").path.ends_with(".gamedev-studio/studio.db"));
        assert!(get("Symbol index").path.ends_with(".gamedev-studio/index.db"));

        let mut st = status_all_missing();
        st.items[0].path = Some(tmp.path().join("Users/dev/bin/codex.exe"));
        st.items[0].version = Some("token sk-proj-abcdefghijklmnopqrstuvwxyz".into());
        let report = diagnostics_with(&st, &ToolchainConfig::default(), Some(&project), &env);
        let home = crate::display_path(&tmp.path().join("Users/dev"));
        assert!(!report.contains(&home), "user profile path must be redacted");
        assert!(!report.contains("sk-proj-abcdefghijklmnopqrstuvwxyz"));
        assert!(report.contains("<redacted>"));
        assert!(report.contains("[tools]") && report.contains("[locations]") && report.contains("blender_port"));
    }
}
