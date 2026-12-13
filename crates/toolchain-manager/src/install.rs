//! Installers as data. Recipes are only executed by [`install`], which the UI
//! calls after the user confirmed the exact steps shown to them.

use std::collections::VecDeque;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::{AsyncBufReadExt, BufReader};

use crate::config::{ScultaSource, ToolchainConfig};
use crate::detect::ScanEnv;
use crate::platform::Platform;

/// A child process to run (always through `studio_proc`, `CREATE_NO_WINDOW`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Command {
    pub program: String,
    pub args: Vec<String>,
}

impl Command {
    pub fn new(program: impl Into<String>, args: impl IntoIterator<Item = impl Into<String>>) -> Self {
        Self {
            program: program.into(),
            args: args.into_iter().map(Into::into).collect(),
        }
    }

    /// Shell-like rendering for the confirmation dialog.
    pub fn display(&self) -> String {
        std::iter::once(self.program.as_str())
            .chain(self.args.iter().map(String::as_str))
            .map(|a| if a.contains(' ') { format!("\"{a}\"") } else { a.to_string() })
            .collect::<Vec<_>>()
            .join(" ")
    }
}

/// One step of a recipe.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InstallStep {
    /// Run a command; non-zero exit fails the recipe.
    Run { description: String, command: Command },
    /// Ask `python` where the `blender_mcp` package lives; if it ships an
    /// add-on file (`bundled/addon.py` in mcp-for-blender), copy it into the
    /// newest Blender user add-ons dir as `blender_mcp.py`. Otherwise the
    /// manual enable step is reported instead (not a failure).
    CopyBlenderAddon { python: String },
    /// Create a directory (and parents) if missing.
    CreateDir { path: PathBuf },
    /// Download `url` (https only) with `curl`, require SHA-256 == `sha256`,
    /// then move it to `<dest_dir>/<file_name>`. Refused without a valid hash.
    DownloadVerified {
        url: String,
        sha256: String,
        file_name: String,
        dest_dir: PathBuf,
    },
    /// Extract `include`d entries (path prefixes; `""` = everything) of a zip into `dest_dir`
    /// (zip-slip safe, staged then swapped in). `strip_root` drops the archive's top folder.
    ExtractZip { archive: PathBuf, include: Vec<String>, strip_root: bool, dest_dir: PathBuf },
    /// Download a GitHub source archive (`https://codeload.github.com/…/zip/<commit>`), keep only
    /// `include`d paths below `subdir`, and install into `dest_dir` **only if** their
    /// [`tree_hash`] equals `tree_sha256` (content pinning; the zip bytes themselves can vary).
    FetchVerifiedTree { url: String, subdir: String, include: Vec<String>, tree_sha256: String, dest_dir: PathBuf },
    /// Write a text file (e.g. a build script).
    WriteFile { path: PathBuf, contents: String },
    /// `git -C dir rev-parse HEAD` must equal `commit`.
    VerifyGitCommit { dir: PathBuf, commit: String },
}

impl InstallStep {
    pub fn description(&self) -> String {
        match self {
            InstallStep::Run { description, command } => format!("{description}: {}", command.display()),
            InstallStep::CopyBlenderAddon { python } => {
                format!("Copy the Blender MCP add-on into Blender's add-ons folder (via `{python}`)")
            }
            InstallStep::CreateDir { path } => format!("Create folder {}", path.display()),
            InstallStep::DownloadVerified { url, sha256, file_name, dest_dir } => format!(
                "Download {url}, verify SHA-256 {sha256}, install as {}",
                dest_dir.join(file_name).display()
            ),
            InstallStep::ExtractZip { archive, include, dest_dir, .. } => format!(
                "Extract {}{} into {}",
                archive.display(),
                if include.iter().all(|i| i.is_empty()) { String::new() } else { format!(" ({})", include.join(", ")) },
                dest_dir.display()
            ),
            InstallStep::FetchVerifiedTree { url, subdir, tree_sha256, dest_dir, .. } => format!(
                "Download {url}, verify the content of `{}` (tree SHA-256 {}), install into {}",
                if subdir.is_empty() { "/" } else { subdir },
                &tree_sha256[..tree_sha256.len().min(16)],
                dest_dir.display()
            ),
            InstallStep::WriteFile { path, .. } => format!("Write {}", path.display()),
            InstallStep::VerifyGitCommit { dir, commit } => format!("Verify {} is at commit {}", dir.display(), &commit[..commit.len().min(12)]),
        }
    }
}

/// An installer offered to the user. Pure data: nothing runs until
/// [`install`] is called.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InstallRecipe {
    pub tool_id: String,
    pub title: String,
    pub steps: Vec<InstallStep>,
    /// Always `true`: the UI must show the steps and get a click first.
    pub requires_confirmation: bool,
    /// The command/package source could not be verified; the UI should say so.
    pub unverified: bool,
    /// Shown after a successful install (e.g. "enable the add-on in Blender").
    pub post_install_manual_steps: Vec<String>,
}

/// Progress events streamed while a recipe runs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum InstallProgress {
    StepStarted { step: usize, total: usize, description: String },
    Output { step: usize, line: String },
    StepFinished { step: usize, success: bool, message: Option<String> },
}

type SinkFn = dyn Fn(InstallProgress) + Send + Sync;

/// Where [`install`] reports progress.
#[derive(Clone, Default)]
pub struct ProgressSink(Option<Arc<SinkFn>>);

impl ProgressSink {
    pub fn new(f: impl Fn(InstallProgress) + Send + Sync + 'static) -> Self {
        Self(Some(Arc::new(f)))
    }

    pub fn noop() -> Self {
        Self(None)
    }

    /// A sink feeding an unbounded tokio channel.
    pub fn channel() -> (Self, tokio::sync::mpsc::UnboundedReceiver<InstallProgress>) {
        let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
        (Self::new(move |p| {
            let _ = tx.send(p);
        }), rx)
    }

    fn emit(&self, p: InstallProgress) {
        if let Some(f) = &self.0 {
            f(p);
        }
    }
}

impl fmt::Debug for ProgressSink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(if self.0.is_some() { "ProgressSink(fn)" } else { "ProgressSink(noop)" })
    }
}

/// Per-step result.
#[derive(Debug, Clone, Serialize)]
pub struct StepLog {
    pub description: String,
    pub success: bool,
    pub exit_code: Option<i32>,
    /// Last [`OUTPUT_TAIL`] lines of combined stdout/stderr.
    pub output_tail: Vec<String>,
    pub message: Option<String>,
}

/// Result of [`install`]. `success == false` means a step failed (see its log);
/// later steps were not run.
#[derive(Debug, Clone, Serialize)]
pub struct InstallLog {
    pub tool_id: String,
    pub success: bool,
    pub steps: Vec<StepLog>,
    pub manual_steps: Vec<String>,
}

const OUTPUT_TAIL: usize = 200;

fn winget(tool_id: &str, title: &str, id: &str) -> InstallRecipe {
    InstallRecipe {
        tool_id: tool_id.into(),
        title: title.into(),
        steps: vec![InstallStep::Run {
            description: format!("Install {id} silently with winget"),
            command: Command::new(
                "winget",
                [
                    "install",
                    "-e",
                    "--id",
                    id,
                    "--silent",
                    "--accept-source-agreements",
                    "--accept-package-agreements",
                ],
            ),
        }],
        requires_confirmation: true,
        unverified: false,
        post_install_manual_steps: vec![
            "Restart MAGS if the tool is still not detected (PATH changes apply to new processes).".into(),
        ],
    }
}

/// The installer offered for a tool id on this machine, built from `cfg`.
/// `None` when no safe automated installer exists (e.g. Sculta without a
/// configured source, Bezi).
pub fn recipe_for(tool_id: &str, cfg: &ToolchainConfig) -> Option<InstallRecipe> {
    recipe_for_env(tool_id, cfg, &ScanEnv::from_process())
}

/// [`recipe_for`] for an explicit environment: its `platform` picks winget
/// (Windows), Homebrew (macOS) or a Linux distribution package manager.
pub fn recipe_for_env(tool_id: &str, cfg: &ToolchainConfig, env: &ScanEnv) -> Option<InstallRecipe> {
    match env.platform {
        Platform::Windows => winget_recipe_for(tool_id, cfg, env),
        Platform::Linux => match tool_id {
            "blender-mcp-addon" | "tripo-mcp" if env.studio_home.is_some() => pip_recipe_for(tool_id, cfg, env),
            "sculta" | "unity-cli" => pip_recipe_for(tool_id, cfg, env),
            "py" => crate::linux::recipe(tool_id, "Python 3"),
            _ => crate::linux::recipe(tool_id, tool_id),
        },
        Platform::MacOS => brew_recipe_for(tool_id, cfg, env),
    }
}

/// macOS and Linux use the studio's own Python environment
/// (`~/Library/Application Support/gamedev-studio/venv`). Homebrew marks its
/// Python as externally managed (PEP 668), so `pip install` into it fails;
/// MCP packages go into this venv and Codex starts them with its interpreter.
/// Windows uses the Python launcher.
pub fn studio_venv_python(env: &ScanEnv) -> Option<PathBuf> {
    if env.platform.is_windows() {
        return None;
    }
    Some(env.studio_home.as_ref()?.join("venv").join("bin").join("python3"))
}

/// macOS Python executables to look for, best first: the versioned binary of
/// the configured formula (`python@3.13` installs only `bin/python3.13`; the
/// unversioned `python3` comes from Homebrew's default `python3` or python.org),
/// then `python3`.
pub(crate) fn mac_python_names(cfg: &ToolchainConfig) -> Vec<String> {
    let (_, formula) = crate::platform::brew_spec(&cfg.brew.python, false);
    let mut names = Vec::new();
    if let Some(v) = formula.strip_prefix("python@") {
        names.push(format!("python{v}"));
    }
    names.push("python3".to_string());
    names
}

/// The Python that creates the macOS venv: a Homebrew/python.org one
/// (Apple's `/usr/bin/python3` is 3.9, too old for `mcp-for-blender`, which
/// needs ≥ 3.10), else where the configured Homebrew formula installs it.
fn mac_base_python(cfg: &ToolchainConfig, env: &ScanEnv) -> PathBuf {
    let names = mac_python_names(cfg);
    let refs: Vec<&str> = names.iter().map(String::as_str).collect();
    env.which(&refs).filter(|p| p != Path::new(MAC_SYSTEM_PYTHON)).unwrap_or_else(|| {
        let brew = crate::platform::brew_program_in(&crate::platform::homebrew_bin_dirs());
        brew.with_file_name(&names[0])
    })
}

/// Apple's Command Line Tools Python (3.9; a CLT-install shim on fresh Macs).
pub(crate) const MAC_SYSTEM_PYTHON: &str = "/usr/bin/python3";

/// `pip install -U <pkg>` steps (+ the interpreter later steps must use).
fn pip_install_steps(pkg: &str, cfg: &ToolchainConfig, env: &ScanEnv) -> (Vec<InstallStep>, String) {
    if let Some(venv_py) = studio_venv_python(env) {
        let venv = venv_py.parent().and_then(Path::parent).map(Path::to_path_buf).unwrap_or_default();
        let py = crate::display_path(&venv_py);
        let base = if env.platform == Platform::Linux {
            env.which(&["python3"]).unwrap_or_else(|| PathBuf::from("/usr/bin/python3"))
        } else {
            mac_base_python(cfg, env)
        };
        let steps = vec![
            InstallStep::Run {
                description: "Create the studio's isolated Python environment".into(),
                command: Command::new(crate::display_path(&base), ["-m".to_string(), "venv".into(), crate::display_path(&venv)]),
            },
            InstallStep::Run {
                description: format!("Install the `{pkg}` Python package"),
                command: Command::new(py.clone(), ["-m", "pip", "install", "-U", pkg]),
            },
        ];
        return (steps, py);
    }
    let py = env.platform.python();
    let steps = vec![InstallStep::Run {
        description: format!("Install the `{pkg}` Python package"),
        command: Command::new(py, ["-m", "pip", "install", "-U", pkg]),
    }];
    (steps, py.into())
}

/// Recipes that are the same on every OS apart from the Python interpreter.
fn pip_recipe_for(tool_id: &str, cfg: &ToolchainConfig, env: &ScanEnv) -> Option<InstallRecipe> {
    Some(match tool_id {
        "blender-mcp-addon" => InstallRecipe {
            tool_id: tool_id.into(),
            title: "Blender MCP (Python package + Blender add-on)".into(),
            steps: {
                let (mut steps, python) = pip_install_steps(&cfg.pip.blender_mcp, cfg, env);
                steps.push(InstallStep::CopyBlenderAddon { python });
                steps
            },
            requires_confirmation: true,
            unverified: false,
            post_install_manual_steps: vec![
                "In Blender: Edit > Preferences > Add-ons > enable \"MCP for Blender\", then press Connect in the N-panel (port 9876).".into(),
            ],
        },
        "tripo-mcp" => InstallRecipe {
            tool_id: tool_id.into(),
            title: "Tripo MCP (Python package)".into(),
            steps: pip_install_steps(&cfg.pip.tripo_mcp, cfg, env).0,
            requires_confirmation: true,
            unverified: true,
            post_install_manual_steps: vec![
                "Store your Tripo API key in the studio's secrets vault as TRIPO_API_KEY.".into(),
            ],
        },
        // Keep the optional 3D server in its own prefix. The upstream archive
        // contains its WASM engine, CLI and MCP entry points, with no build step.
        "sculta" if env.platform.is_macos() && cfg.sculta_source.is_none() && cfg.path_override("sculta").is_none() => {
            let npm = env.which(&["npm"])?;
            let prefix = env.studio_home.as_ref()?.join("tools/sculta");
            InstallRecipe {
                tool_id: "sculta".into(),
                title: "Sculta 0.4.6 (CLI and MCP)".into(),
                steps: vec![InstallStep::Run {
                    description: "Install Sculta from wrong-nebula/sculta in the MAGS tools folder".into(),
                    command: Command::new(crate::display_path(&npm), [
                        "install".to_owned(), "--prefix".into(), crate::display_path(&prefix),
                        "--ignore-scripts".into(), "--no-audit".into(), "--no-fund".into(), "--no-save".into(),
                        "https://codeload.github.com/wrong-nebula/sculta/tar.gz/e6abfe4393e367d77213e9663e30d0542ac92b38".into(),
                    ]),
                }],
                requires_confirmation: true,
                unverified: true,
                post_install_manual_steps: vec!["Rescan tools and regenerate the project MCP configuration to enable Sculta for modeling and animation.".into()],
            }
        }
        "sculta" => sculta_recipe(cfg)?,
        "unity-cli" => {
            let (program, args) = cfg.unity_cli.install_command.split_first()?;
            InstallRecipe {
                tool_id: tool_id.into(),
                title: "Unity CLI (custom command)".into(),
                steps: vec![InstallStep::Run {
                    description: "Install the Unity CLI".into(),
                    command: Command::new(program.as_str(), args.iter().map(String::as_str)),
                }],
                requires_confirmation: true,
                unverified: true,
                post_install_manual_steps: vec![],
            }
        }
        _ => return None,
    })
}

fn winget_recipe_for(tool_id: &str, cfg: &ToolchainConfig, env: &ScanEnv) -> Option<InstallRecipe> {
    let w = &cfg.winget;
    let r = match tool_id {
        "codex" => {
            let mut r = winget("codex", "OpenAI Codex CLI", &w.codex);
            r.post_install_manual_steps.push("Then run `codex login` and sign in with ChatGPT.".into());
            r
        }
        "py" => winget("py", "Python 3 + py launcher", &w.python),
        "uv" => winget("uv", "uv / uvx", &w.uv),
        "ffmpeg" => winget("ffmpeg", "FFmpeg", &w.ffmpeg),
        "oxipng" => winget("oxipng", "oxipng", &w.oxipng),
        "git" => winget("git", "Git", &w.git),
        "gh" => {
            let mut r = winget("gh", "GitHub CLI", &w.gh);
            r.post_install_manual_steps.push("Then run `gh auth login`.".into());
            r
        }
        "glab" => {
            let mut r = winget("glab", "GitLab CLI", &w.glab);
            r.post_install_manual_steps.push("Then run `glab auth login`.".into());
            r
        }
        "blender" => winget("blender", "Blender", &w.blender),
        "unity-editor" => {
            let mut r = winget("unity-editor", "Unity Hub", &w.unity_hub);
            r.post_install_manual_steps.push(
                "Open Unity Hub, sign in, and install the project's editor version (Installs → Install Editor).".into(),
            );
            r
        }
        "unity-cli" if cfg.unity_cli.install_command.is_empty() => {
            let mut r = winget("unity-cli", "Unity CLI", &w.unity_cli);
            r.post_install_manual_steps.push("Optional: run `unity auth login` to sign in with your Unity ID from the CLI.".into());
            r
        }
        "git-lfs" => {
            let mut r = winget("git-lfs", "Git LFS", &w.git_lfs);
            r.steps.push(InstallStep::Run {
                description: "Enable Git LFS for your user".into(),
                command: Command::new("git", ["lfs", "install"]),
            });
            r
        }
        "unity-hub" => {
            let mut r = winget("unity-hub", "Unity Hub", &w.unity_hub);
            r.post_install_manual_steps.push(
                "Open Unity Hub, sign in with your Unity ID (https://id.unity.com) and activate a Personal license (Hub → Preferences → Licenses).".into(),
            );
            r
        }
        _ => return pip_recipe_for(tool_id, cfg, env),
    };
    Some(r)
}

/// macOS: Homebrew formulae/casks ([`crate::BrewNames`]); `brew` is resolved
/// in the Homebrew prefixes because GUI apps do not inherit the shell PATH.
fn brew_recipe_for(tool_id: &str, cfg: &ToolchainConfig, env: &ScanEnv) -> Option<InstallRecipe> {
    let b = &cfg.brew;
    let brew = env.which(&["brew"]).unwrap_or_else(|| crate::platform::brew_program_in(&crate::platform::homebrew_bin_dirs()));
    let mk = |id: &str, title: &str, spec: &str| {
        let (cask, name) = crate::platform::brew_spec(spec, false);
        crate::platform::brew_recipe(id, title, &brew, name, cask)
    };
    let r = match tool_id {
        "codex" => {
            let mut r = mk("codex", "OpenAI Codex CLI", &b.codex);
            r.post_install_manual_steps.push("Then run `codex login` and sign in with ChatGPT.".into());
            r
        }
        "py" => mk("py", "Python 3 (python3)", &b.python),
        "uv" => mk("uv", "uv / uvx", &b.uv),
        "ffmpeg" => mk("ffmpeg", "FFmpeg", &b.ffmpeg),
        "oxipng" => mk("oxipng", "oxipng", &b.oxipng),
        "git" => mk("git", "Git", &b.git),
        "gh" => {
            let mut r = mk("gh", "GitHub CLI", &b.gh);
            r.post_install_manual_steps.push("Then run `gh auth login`.".into());
            r
        }
        "glab" => {
            let mut r = mk("glab", "GitLab CLI", &b.glab);
            r.post_install_manual_steps.push("Then run `glab auth login`.".into());
            r
        }
        "blender" => mk("blender", "Blender", &b.blender),
        "unity-editor" => {
            let mut r = mk("unity-editor", "Unity Hub", &b.unity_hub);
            r.post_install_manual_steps.push(
                "Open Unity Hub, sign in, and install the project's editor version (Installs → Install Editor).".into(),
            );
            r
        }
        "unity-cli" if cfg.unity_cli.install_command.is_empty() => {
            let mut r = mk("unity-cli", "Unity CLI", &b.unity_cli);
            r.post_install_manual_steps.push("Optional: run `unity auth login` to sign in with your Unity ID from the CLI.".into());
            r
        }
        "git-lfs" => {
            let mut r = mk("git-lfs", "Git LFS", &b.git_lfs);
            r.steps.push(InstallStep::Run {
                description: "Enable Git LFS for your user".into(),
                command: Command::new("git", ["lfs", "install"]),
            });
            r
        }
        "unity-hub" => {
            let mut r = mk("unity-hub", "Unity Hub", &b.unity_hub);
            r.post_install_manual_steps.push(
                "Open Unity Hub, sign in with your Unity ID (https://id.unity.com) and activate a Personal license (Hub → Preferences → Licenses).".into(),
            );
            r
        }
        _ => return pip_recipe_for(tool_id, cfg, env),
    };
    Some(r)
}

fn sculta_recipe(cfg: &ToolchainConfig) -> Option<InstallRecipe> {
    let env = ScanEnv::from_process();
    let home = env.studio_home?;
    let step = match cfg.sculta_source.as_ref()? {
        ScultaSource::Cargo { crate_name, version } => InstallStep::Run {
            description: format!("cargo install {crate_name} {version}"),
            command: Command::new(
                "cargo",
                [
                    "install".to_string(),
                    crate_name.clone(),
                    "--version".into(),
                    version.clone(),
                    "--locked".into(),
                    "--root".into(),
                    crate::display_path(&home),
                ],
            ),
        },
        ScultaSource::Url { url, sha256, file_name } => {
            let step = InstallStep::DownloadVerified {
                url: url.clone(),
                sha256: sha256.clone(),
                file_name: file_name.clone(),
                dest_dir: home.join("bin"),
            };
            validate_download(&step).ok()?;
            step
        }
    };
    Some(InstallRecipe {
        tool_id: "sculta".into(),
        title: "Sculta".into(),
        steps: vec![step],
        requires_confirmation: true,
        unverified: true,
        post_install_manual_steps: vec![],
    })
}

fn is_sha256_hex(s: &str) -> bool {
    s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn validate_download(step: &InstallStep) -> Result<()> {
    if let InstallStep::DownloadVerified { url, sha256, file_name, .. } = step {
        if !url.starts_with("https://") {
            bail!("refusing non-https download URL {url}");
        }
        if !is_sha256_hex(sha256.trim()) {
            bail!("refusing download without a valid SHA-256 (64 hex chars)");
        }
        let plain = Path::new(file_name)
            .components()
            .all(|c| matches!(c, std::path::Component::Normal(_)))
            && !file_name.contains(['/', '\\'])
            && !file_name.is_empty();
        if !plain {
            bail!("refusing download file name {file_name:?}");
        }
    }
    Ok(())
}

/// SHA-256 of a file as lowercase hex.
pub fn sha256_file(path: &Path) -> Result<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(path).with_context(|| format!("opening {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf)?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

/// Fail unless `path` hashes to `expected` (hex, case-insensitive).
pub fn verify_sha256(path: &Path, expected: &str) -> Result<()> {
    let expected = expected.trim().to_ascii_lowercase();
    if !is_sha256_hex(&expected) {
        bail!("expected SHA-256 is not 64 hex characters");
    }
    let actual = sha256_file(path)?;
    if actual != expected {
        bail!(
            "SHA-256 mismatch for {}: expected {expected}, got {actual}",
            path.display()
        );
    }
    Ok(())
}

/// Verify a downloaded file and move it into place; deletes it on mismatch.
pub(crate) fn place_verified(part: &Path, expected: &str, dest: &Path) -> Result<()> {
    if let Err(e) = verify_sha256(part, expected) {
        let _ = std::fs::remove_file(part);
        return Err(e);
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent)?;
    }
    if std::fs::rename(part, dest).is_err() {
        std::fs::copy(part, dest).with_context(|| format!("installing {}", dest.display()))?;
        let _ = std::fs::remove_file(part);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dest, std::fs::Permissions::from_mode(0o755));
    }
    Ok(())
}

/// Run a recipe. Call only after the user confirmed `recipe.steps`.
///
/// Returns `Err` for recipes that are refused outright (empty, missing or
/// malformed SHA-256, non-https URL); otherwise an [`InstallLog`] whose
/// `success` says whether every step succeeded.
pub async fn install(recipe: &InstallRecipe, sink: &ProgressSink) -> Result<InstallLog> {
    if recipe.steps.is_empty() {
        bail!("recipe {} has no steps", recipe.tool_id);
    }
    for step in &recipe.steps {
        validate_download(step)?;
    }
    let total = recipe.steps.len();
    let mut log = InstallLog {
        tool_id: recipe.tool_id.clone(),
        success: true,
        steps: Vec::new(),
        manual_steps: Vec::new(),
    };
    for (i, step) in recipe.steps.iter().enumerate() {
        let description = step.description();
        sink.emit(InstallProgress::StepStarted { step: i, total, description: description.clone() });
        let result = match step {
            InstallStep::Run { command, .. } => run_command(command, i, sink).await,
            InstallStep::CopyBlenderAddon { python } => copy_blender_addon(python, i, sink, &mut log.manual_steps).await,
            InstallStep::CreateDir { path } => std::fs::create_dir_all(path)
                .map(|_| (None, vec![format!("created {}", path.display())]))
                .map_err(|e| StepError::msg(format!("creating {}: {e}", path.display()))),
            InstallStep::DownloadVerified { url, sha256, file_name, dest_dir } => {
                download_verified(url, sha256, &dest_dir.join(file_name), i, sink).await
            }
            InstallStep::ExtractZip { archive, include, strip_root, dest_dir } => {
                extract_zip(archive, include, *strip_root, "", dest_dir).map(|n| (None, vec![format!("extracted {n} file(s) into {}", dest_dir.display())])).map_err(|e| StepError::msg(format!("{e:#}")))
            }
            InstallStep::FetchVerifiedTree { url, subdir, include, tree_sha256, dest_dir } => fetch_verified_tree(url, subdir, include, tree_sha256, dest_dir, i, sink).await,
            InstallStep::WriteFile { path, contents } => path
                .parent()
                .map(std::fs::create_dir_all)
                .transpose()
                .and_then(|_| std::fs::write(path, contents))
                .map(|_| (None, vec![format!("wrote {}", path.display())]))
                .map_err(|e| StepError::msg(format!("writing {}: {e}", path.display()))),
            InstallStep::VerifyGitCommit { dir, commit } => {
                let git = Command::new("git", ["-C".to_string(), crate::display_path(dir), "rev-parse".into(), "HEAD".into()]);
                match run_command(&git, i, sink).await {
                    Ok((code, tail)) if tail.iter().any(|l| l.trim() == commit.as_str()) => Ok((code, tail)),
                    Ok((code, tail)) => Err(StepError { code, message: format!("{} is not at the pinned commit {commit}", dir.display()), tail }),
                    Err(e) => Err(e),
                }
            }
        };
        let (success, exit_code, tail, message) = match result {
            Ok((code, tail)) => (true, code, tail, None),
            Err(StepError { code, tail, message }) => (false, code, tail, Some(message)),
        };
        sink.emit(InstallProgress::StepFinished { step: i, success, message: message.clone() });
        log.steps.push(StepLog { description, success, exit_code, output_tail: tail, message });
        if !success {
            log.success = false;
            return Ok(log);
        }
    }
    log.manual_steps.extend(recipe.post_install_manual_steps.iter().cloned());
    Ok(log)
}

struct StepError {
    code: Option<i32>,
    tail: Vec<String>,
    message: String,
}

impl StepError {
    fn msg(message: impl Into<String>) -> Self {
        Self { code: None, tail: Vec::new(), message: message.into() }
    }
}

type StepResult = std::result::Result<(Option<i32>, Vec<String>), StepError>;

fn resolve_program(program: &str) -> PathBuf {
    let env = ScanEnv::from_process();
    let mut dirs = env.extra_dirs.clone();
    if let Some(p) = &env.path_var {
        dirs.extend(std::env::split_paths(p));
    }
    std::env::join_paths(dirs)
        .ok()
        .and_then(|paths| which::which_in(program, Some(paths), &env.cwd).ok())
        // App Execution Aliases (winget.exe) can defeat `which`; let
        // CreateProcess resolve the bare name in that case.
        .unwrap_or_else(|| PathBuf::from(program))
}

async fn run_command(cmd: &Command, step: usize, sink: &ProgressSink) -> StepResult {
    let program = resolve_program(&cmd.program);
    let mut child = studio_proc::tokio_command(&program)
        .args(&cmd.args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| StepError::msg(format!("could not start `{}`: {e}", cmd.program)))?;

    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<String>();
    if let Some(out) = child.stdout.take() {
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                let _ = tx.send(l);
            }
        });
    }
    if let Some(err) = child.stderr.take() {
        let tx = tx.clone();
        tokio::spawn(async move {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(l)) = lines.next_line().await {
                let _ = tx.send(l);
            }
        });
    }
    drop(tx);

    let mut tail: VecDeque<String> = VecDeque::new();
    while let Some(line) = rx.recv().await {
        sink.emit(InstallProgress::Output { step, line: line.clone() });
        if tail.len() == OUTPUT_TAIL {
            tail.pop_front();
        }
        tail.push_back(line);
    }
    let status = child
        .wait()
        .await
        .map_err(|e| StepError::msg(format!("waiting for `{}`: {e}", cmd.program)))?;
    let tail: Vec<String> = tail.into();
    if status.success() {
        Ok((status.code(), tail))
    } else {
        Err(StepError {
            code: status.code(),
            tail,
            message: format!("`{}` exited with {status}", cmd.display()),
        })
    }
}

async fn copy_blender_addon(
    python: &str,
    step: usize,
    sink: &ProgressSink,
    manual: &mut Vec<String>,
) -> StepResult {
    let program = resolve_program(python);
    let out = tokio::time::timeout(
        Duration::from_secs(60),
        studio_proc::tokio_command(&program)
            .args(["-c", "import blender_mcp, os; print(os.path.dirname(blender_mcp.__file__))"])
            .stdin(Stdio::null())
            .output(),
    )
    .await
    .map_err(|_| StepError::msg("timed out locating the blender_mcp package"))?
    .map_err(|e| StepError::msg(format!("could not start `{python}`: {e}")))?;
    if !out.status.success() {
        return Err(StepError {
            code: out.status.code(),
            tail: String::from_utf8_lossy(&out.stderr).lines().map(String::from).collect(),
            message: "the blender_mcp Python package is not importable".into(),
        });
    }
    let pkg_dir = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    let manual_enable = "In Blender: Edit > Preferences > Add-ons > Install from disk… / enable \"MCP for Blender\", then press Connect in the N-panel (port 9876).".to_string();
    let Some(source) = [pkg_dir.join("bundled").join("addon.py"), pkg_dir.join("addon.py")]
        .into_iter()
        .find(|p| p.is_file())
    else {
        sink.emit(InstallProgress::Output { step, line: "package ships no add-on file; manual step required".into() });
        manual.push(manual_enable);
        return Ok((None, vec!["package ships no add-on file".into()]));
    };
    let env = ScanEnv::from_process();
    let Some(dest_dir) = crate::detect::blender_addon_dirs(&env).into_iter().find(|d| d.ends_with(Path::new("scripts").join("addons"))) else {
        manual.push(format!(
            "Blender's user folder was not found (start Blender once). Then install {} via Edit > Preferences > Add-ons > Install from disk…",
            source.display()
        ));
        return Ok((None, vec!["no Blender user add-ons dir found".into()]));
    };
    let contents = std::fs::read(&source)
        .map_err(|e| StepError::msg(format!("reading {}: {e}", source.display())))?;
    let dest = dest_dir.join("blender_mcp.py");
    crate::write_atomic(&dest, &contents).map_err(|e| StepError::msg(format!("{e:#}")))?;
    let line = format!("copied {} -> {}", source.display(), dest.display());
    sink.emit(InstallProgress::Output { step, line: line.clone() });
    Ok((None, vec![line]))
}

async fn download_verified(url: &str, sha256: &str, dest: &Path, step: usize, sink: &ProgressSink) -> StepResult {
    let env = ScanEnv::from_process();
    let downloads = env
        .studio_home
        .as_ref()
        .map(|h| h.join("downloads"))
        .ok_or_else(|| StepError::msg("studio home directory is unknown"))?;
    std::fs::create_dir_all(&downloads).map_err(|e| StepError::msg(format!("creating {}: {e}", downloads.display())))?;
    let file_name = dest.file_name().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let part = downloads.join(format!("{file_name}.part"));
    let curl = Command::new(
        if cfg!(windows) { "curl.exe" } else { "curl" },
        [
            "-L".to_string(),
            "--fail".into(),
            "--silent".into(),
            "--show-error".into(),
            "--proto".into(),
            "=https".into(),
            "--proto-redir".into(),
            "=https".into(),
            "-o".into(),
            crate::display_path(&part),
            url.to_string(),
        ],
    );
    let (code, mut tail) = run_command(&curl, step, sink).await?;
    place_verified(&part, sha256, dest).map_err(|e| StepError {
        code,
        tail: tail.clone(),
        message: format!("{e:#}"),
    })?;
    tail.push(format!("verified and installed {}", dest.display()));
    Ok((code, tail))
}

/// Content hash of a file tree: sorted relative paths, each hashed as `path \0 sha256(bytes)`.
/// Must stay identical to `studio_core::capabilities::tree_hash` (shared test vector below).
pub fn tree_hash(files: &[(String, Vec<u8>)]) -> String {
    use sha2::{Digest, Sha256};
    let mut sorted: Vec<&(String, Vec<u8>)> = files.iter().collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut h = Sha256::new();
    for (p, data) in sorted {
        h.update(p.as_bytes());
        h.update([0u8]);
        h.update(Sha256::digest(data));
    }
    h.finalize().iter().map(|b| format!("{b:02x}")).collect()
}

fn safe_rel(rel: &str) -> bool {
    !rel.is_empty() && !rel.contains('\\') && Path::new(rel).components().all(|c| matches!(c, std::path::Component::Normal(_)))
}

/// Read the selected entries of a zip: `(relative path, bytes)`. Entries are taken relative to
/// the archive root (or its single top folder when `strip_root`), then to `subdir`.
fn read_zip_selection(archive: &Path, include: &[String], strip_root: bool, subdir: &str) -> Result<Vec<(String, Vec<u8>)>> {
    use std::io::Read;
    let f = std::fs::File::open(archive).with_context(|| format!("opening {}", archive.display()))?;
    let mut z = zip::ZipArchive::new(f).context("not a zip archive")?;
    let sub = subdir.trim_matches('/');
    let mut out = vec![];
    let mut total: u64 = 0;
    for i in 0..z.len() {
        let mut e = z.by_index(i)?;
        if e.is_dir() || e.is_symlink() {
            continue;
        }
        let name = e.name()?.replace('\\', "/");
        let rel = if strip_root { name.split_once('/').map(|(_, r)| r.to_owned()).unwrap_or_default() } else { name };
        let rel = if sub.is_empty() {
            rel
        } else {
            match rel.strip_prefix(&format!("{sub}/")) {
                Some(r) => r.to_owned(),
                None => continue,
            }
        };
        if !include.iter().any(|p| p.is_empty() || if p.ends_with('/') { rel.starts_with(p.as_str()) } else { rel == *p }) {
            continue;
        }
        if !safe_rel(&rel) {
            bail!("unsafe path in archive: {rel:?}");
        }
        total += e.size();
        if total > 4 << 30 {
            bail!("archive selection is larger than 4 GB");
        }
        let mut data = Vec::with_capacity(e.size() as usize);
        e.read_to_end(&mut data)?;
        out.push((rel, data));
    }
    Ok(out)
}

/// Write files into `dest` atomically: a sibling staging dir is filled, then swapped in.
fn install_tree(files: &[(String, Vec<u8>)], dest: &Path) -> Result<usize> {
    let parent = dest.parent().context("destination has no parent")?;
    std::fs::create_dir_all(parent)?;
    let stage = parent.join(format!(".{}.staging", dest.file_name().and_then(|n| n.to_str()).unwrap_or("tree")));
    let _ = std::fs::remove_dir_all(&stage);
    for (rel, data) in files {
        let p = stage.join(rel);
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(&p, data)?;
    }
    if dest.exists() {
        if dest.is_dir() {
            std::fs::remove_dir_all(dest)?;
        } else {
            std::fs::remove_file(dest)?;
        }
    }
    std::fs::rename(&stage, dest)?;
    Ok(files.len())
}

fn extract_zip(archive: &Path, include: &[String], strip_root: bool, subdir: &str, dest_dir: &Path) -> Result<usize> {
    let files = read_zip_selection(archive, include, strip_root, subdir)?;
    if files.is_empty() {
        bail!("nothing matched in {}", archive.display());
    }
    // single files (e.g. gltfpack.exe) go into an existing bin dir without replacing it
    if include.len() == 1 && !include[0].is_empty() && !include[0].ends_with('/') && files.len() == 1 {
        std::fs::create_dir_all(dest_dir)?;
        let dest = dest_dir.join(Path::new(&files[0].0).file_name().context("bad name")?);
        crate::write_atomic(&dest, &files[0].1)?;
        // macOS/Linux: a single tool binary must be executable (zip modes are not restored).
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755));
        }
        return Ok(1);
    }
    install_tree(&files, dest_dir)
}

async fn fetch_verified_tree(url: &str, subdir: &str, include: &[String], tree_sha256: &str, dest_dir: &Path, step: usize, sink: &ProgressSink) -> StepResult {
    if !url.starts_with("https://codeload.github.com/") {
        return Err(StepError::msg(format!("refusing source archive outside codeload.github.com: {url}")));
    }
    if !is_sha256_hex(tree_sha256) {
        return Err(StepError::msg("refusing an unpinned source tree (no tree SHA-256)"));
    }
    let env = ScanEnv::from_process();
    let downloads = env.studio_home.as_ref().map(|h| h.join("downloads")).ok_or_else(|| StepError::msg("studio home directory is unknown"))?;
    std::fs::create_dir_all(&downloads).map_err(|e| StepError::msg(format!("{e}")))?;
    let part = downloads.join(format!("src-{}.zip.part", sha256_hex(url.as_bytes())));
    let curl = Command::new(
        if cfg!(windows) { "curl.exe" } else { "curl" },
        ["-L", "--fail", "--silent", "--show-error", "--proto", "=https", "--proto-redir", "=https", "-o"]
            .into_iter()
            .map(String::from)
            .chain([crate::display_path(&part), url.to_string()]),
    );
    let (code, mut tail) = run_command(&curl, step, sink).await?;
    let result = (|| -> Result<usize> {
        let files = read_zip_selection(&part, include, true, subdir)?;
        let got = tree_hash(&files);
        if got != tree_sha256.to_ascii_lowercase() {
            bail!("content of {url} ({subdir}) does not match the pinned hash: got {got}, expected {tree_sha256}");
        }
        install_tree(&files, dest_dir)
    })();
    let _ = std::fs::remove_file(&part);
    match result {
        Ok(n) => {
            tail.push(format!("verified {n} file(s), installed into {}", dest_dir.display()));
            Ok((code, tail))
        }
        Err(e) => Err(StepError { code, tail, message: format!("{e:#}") }),
    }
}

fn sha256_hex(b: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(b).iter().take(8).map(|x| format!("{x:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Shared with `studio_core::capabilities` tests: both implementations must agree.
    const TREE_VECTOR: &str = "4e69cae5a2b9ee0e13770124036fe0bd21b252e935ceb7d11b179b2081613561";

    #[test]
    fn tree_hash_vector_and_zip_selection() {
        let files = vec![("b/x.txt".to_string(), b"y".to_vec()), ("SKILL.md".to_string(), b"x".to_vec())];
        let h = tree_hash(&files);
        assert_eq!(h.len(), 64);
        assert_eq!(h, tree_hash(&[files[1].clone(), files[0].clone()]), "order independent");
        assert_eq!(h, TREE_VECTOR);
        // zip with a top folder, a subdir selection and a zip-slip entry
        let dir = tempfile::tempdir().unwrap();
        let zp = dir.path().join("a.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&zp).unwrap());
            let o: zip::write::SimpleFileOptions = Default::default();
            for (n, d) in [("repo-abc/skills/s/SKILL.md", "x"), ("repo-abc/skills/s/b/x.txt", "y"), ("repo-abc/README.md", "r")] {
                w.start_file(n, o).unwrap();
                std::io::Write::write_all(&mut w, d.as_bytes()).unwrap();
            }
            w.finish().unwrap();
        }
        let sel = read_zip_selection(&zp, &["".into()], true, "skills/s").unwrap();
        assert_eq!(tree_hash(&sel), h);
        let dest = dir.path().join("out/s");
        assert_eq!(extract_zip(&zp, &["".into()], true, "skills/s", &dest).unwrap(), 2);
        assert!(dest.join("b/x.txt").is_file() && !dest.join("README.md").exists());
        let only = read_zip_selection(&zp, &["README.md".into()], true, "").unwrap();
        assert_eq!(only.len(), 1);
        let evil = dir.path().join("evil.zip");
        {
            let mut w = zip::ZipWriter::new(std::fs::File::create(&evil).unwrap());
            w.start_file("top/../../escape.txt", zip::write::SimpleFileOptions::default()).unwrap();
            std::io::Write::write_all(&mut w, b"x").unwrap();
            w.finish().unwrap();
        }
        assert!(read_zip_selection(&evil, &["".into()], true, "").is_err(), "zip-slip refused");
    }

    #[test]
    fn sha256_known_vector_and_mismatch() {
        let dir = tempfile::tempdir().unwrap();
        let f = dir.path().join("x.bin");
        std::fs::write(&f, b"abc").unwrap();
        let good = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(sha256_file(&f).unwrap(), good);
        verify_sha256(&f, &good.to_uppercase()).unwrap();
        let bad = "0".repeat(64);
        assert!(verify_sha256(&f, &bad).unwrap_err().to_string().contains("mismatch"));
        assert!(verify_sha256(&f, "").is_err());

        let dest = dir.path().join("bin").join("sculta");
        assert!(place_verified(&f, &bad, &dest).is_err());
        assert!(!f.exists(), "mismatched download must be deleted");
        assert!(!dest.exists());

        std::fs::write(&f, b"abc").unwrap();
        place_verified(&f, good, &dest).unwrap();
        assert!(dest.is_file());
    }

    #[tokio::test]
    async fn install_refuses_download_without_hash_or_https() {
        for (url, sha) in [
            ("https://example.invalid/sculta.exe", ""),
            ("https://example.invalid/sculta.exe", "not-a-hash"),
            ("http://example.invalid/sculta.exe", &"a".repeat(64)[..]),
        ] {
            let recipe = InstallRecipe {
                tool_id: "sculta".into(),
                title: "Sculta".into(),
                steps: vec![InstallStep::DownloadVerified {
                    url: url.into(),
                    sha256: sha.into(),
                    file_name: "sculta.exe".into(),
                    dest_dir: std::env::temp_dir(),
                }],
                requires_confirmation: true,
                unverified: true,
                post_install_manual_steps: vec![],
            };
            assert!(install(&recipe, &ProgressSink::noop()).await.is_err(), "{url} {sha}");
        }
        let bad_name = InstallStep::DownloadVerified {
            url: "https://x.invalid/a".into(),
            sha256: "a".repeat(64),
            file_name: "..\\evil.exe".into(),
            dest_dir: std::env::temp_dir(),
        };
        assert!(validate_download(&bad_name).is_err());
    }

    #[test]
    fn sculta_requires_a_source_or_mac_npm() {
        let cfg = ToolchainConfig::default();
        let tmp = tempfile::tempdir().unwrap();
        let env = crate::detect::mac_test_env(tmp.path());
        assert!(recipe_for_env("sculta", &cfg, &env).is_none());
        let mut cfg2 = cfg.clone();
        cfg2.sculta_source = Some(ScultaSource::Url {
            url: "https://example.invalid/sculta.exe".into(),
            sha256: String::new(),
            file_name: "sculta.exe".into(),
        });
        assert!(recipe_for("sculta", &cfg2).is_none(), "no hash, no recipe");
        cfg2.sculta_source = Some(ScultaSource::Url {
            url: "https://example.invalid/sculta.exe".into(),
            sha256: "ab".repeat(32),
            file_name: "sculta.exe".into(),
        });
        if crate::studio_home().is_some() {
            let r = recipe_for("sculta", &cfg2).unwrap();
            assert!(r.requires_confirmation && r.unverified);
        }
    }

    /// recipe_for() on Windows: winget + `py -m pip`.
    fn win_recipe(id: &str, cfg: &ToolchainConfig) -> Option<InstallRecipe> {
        recipe_for_env(id, cfg, &ScanEnv::for_platform(Platform::Windows))
    }

    #[test]
    fn recipes_are_confirmable_data() {
        let cfg = ToolchainConfig { blender_mcp_command: vec!["py".into(), "-m".into(), "blender_mcp".into()], ..Default::default() };
        for id in ["codex", "py", "uv", "ffmpeg", "oxipng", "git", "git-lfs", "gh", "glab", "blender", "unity-hub", "unity-editor", "blender-mcp-addon", "unity-cli", "tripo-mcp"] {
            let r = win_recipe(id, &cfg).unwrap_or_else(|| panic!("{id}"));
            assert!(r.requires_confirmation, "{id}");
            assert!(!r.steps.is_empty());
        }
        let ff = win_recipe("ffmpeg", &cfg).unwrap();
        match &ff.steps[0] {
            InstallStep::Run { command, .. } => {
                assert_eq!(command.program, "winget");
                assert!(command.args.windows(2).any(|w| w == ["--id", "Gyan.FFmpeg"]));
                assert!(command.args.iter().any(|a| a == "--silent"));
            }
            other => panic!("{other:?}"),
        }
        let bl = win_recipe("blender-mcp-addon", &cfg).unwrap();
        match &bl.steps[0] {
            InstallStep::Run { command, .. } => {
                assert_eq!(command.display(), "py -m pip install -U mcp-for-blender");
            }
            other => panic!("{other:?}"),
        }
        let uc = win_recipe("unity-cli", &cfg).unwrap();
        assert!(!uc.unverified);
        assert!(matches!(&uc.steps[0], InstallStep::Run { command, .. } if command.args.iter().any(|a| a == "Unity.CLI")));
        let lfs = win_recipe("git-lfs", &cfg).unwrap();
        assert!(matches!(&lfs.steps[1], InstallStep::Run { command, .. } if command.display() == "git lfs install"));
        assert!(win_recipe("bezi", &cfg).is_none());
        if Platform::current().is_windows() {
            for id in ["codex", "py", "git-lfs", "blender-mcp-addon", "unity-cli"] {
                assert_eq!(recipe_for(id, &cfg), win_recipe(id, &cfg), "{id}: Windows recipes unchanged");
            }
        }
    }

    /// The `brew install` argv after `/usr/bin/env HOMEBREW_NO_AUTO_UPDATE=1 <brew>`.
    fn brew_args(step: &InstallStep) -> Vec<String> {
        match step {
            InstallStep::Run { command, .. } => {
                assert_eq!(command.program, "/usr/bin/env");
                assert_eq!(command.args[0], "HOMEBREW_NO_AUTO_UPDATE=1");
                assert!(command.args[1].ends_with("/brew"), "{:?}", command.args);
                command.args[2..].to_vec()
            }
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn macos_recipes_use_homebrew() {
        let t = tempfile::tempdir().unwrap();
        let env = crate::detect::mac_test_env(t.path());
        let cfg = ToolchainConfig::default();
        for (id, args) in [
            ("codex", &["install", "--cask", "codex"][..]),
            ("py", &["install", "python@3.13"][..]),
            ("uv", &["install", "uv"][..]),
            ("ffmpeg", &["install", "ffmpeg"][..]),
            ("oxipng", &["install", "oxipng"][..]),
            ("git", &["install", "git"][..]),
            ("gh", &["install", "gh"][..]),
            ("glab", &["install", "glab"][..]),
            ("blender", &["install", "--cask", "blender"][..]),
            ("unity-hub", &["install", "--cask", "unity-hub"][..]),
            ("unity-editor", &["install", "--cask", "unity-hub"][..]),
            ("unity-cli", &["install", "--cask", "unity-cli"][..]),
            ("git-lfs", &["install", "git-lfs"][..]),
        ] {
            let r = recipe_for_env(id, &cfg, &env).unwrap_or_else(|| panic!("{id}"));
            assert!(r.requires_confirmation && !r.unverified, "{id}");
            assert_eq!(brew_args(&r.steps[0]), args, "{id}");
            assert!(r.post_install_manual_steps.iter().any(|m| m.contains("https://brew.sh")), "{id}");
            for s in &r.steps {
                assert!(!s.description().contains("winget"), "{id}: {s:?}");
            }
        }
        let lfs = recipe_for_env("git-lfs", &cfg, &env).unwrap();
        assert!(matches!(&lfs.steps[1], InstallStep::Run { command, .. } if command.display() == "git lfs install"));
        // A configured spec can flip formula/cask.
        let mut custom = cfg.clone();
        custom.brew.ffmpeg = "cask:ffmpeg-gui".into();
        assert_eq!(brew_args(&recipe_for_env("ffmpeg", &custom, &env).unwrap().steps[0]), ["install", "--cask", "ffmpeg-gui"]);
        assert!(recipe_for_env("bezi", &cfg, &env).is_none());
        assert!(recipe_for_env("sculta", &cfg, &env).is_none());
    }

    #[test]
    #[cfg_attr(windows, ignore = "simulates macOS paths; on a Windows host Path::join inserts backslashes")]
    fn macos_pip_packages_go_into_the_studio_venv() {
        let t = tempfile::tempdir().unwrap();
        let env = crate::detect::mac_test_env(t.path());
        let venv_py = studio_venv_python(&env).unwrap();
        assert!(venv_py.ends_with("Library/Application Support/gamedev-studio/venv/bin/python3"), "{}", venv_py.display());
        assert!(studio_venv_python(&ScanEnv::for_platform(Platform::Windows)).is_none());
        let r = recipe_for_env("blender-mcp-addon", &ToolchainConfig::default(), &env).unwrap();
        match &r.steps[..] {
            [InstallStep::Run { command: venv, .. }, InstallStep::Run { command: pip, .. }, InstallStep::CopyBlenderAddon { python }] => {
                assert!(venv.program.ends_with("/python3.13"), "brew python@3.13 installs bin/python3.13: {}", venv.program);
                assert_eq!(venv.args[..2], ["-m", "venv"]);
                assert!(venv.args[2].ends_with("gamedev-studio/venv"));
                assert_eq!(pip.program, crate::display_path(&venv_py));
                assert_eq!(pip.args, ["-m", "pip", "install", "-U", "mcp-for-blender"]);
                assert_eq!(python, &crate::display_path(&venv_py));
            }
            other => panic!("{other:?}"),
        }
        let tripo = recipe_for_env("tripo-mcp", &ToolchainConfig::default(), &env).unwrap();
        assert!(matches!(&tripo.steps[1], InstallStep::Run { command, .. } if command.program == crate::display_path(&venv_py)));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn install_runs_steps_and_streams_output() {
        let recipe = InstallRecipe {
            tool_id: "demo".into(),
            title: "demo".into(),
            steps: vec![
                InstallStep::Run { description: "say".into(), command: Command::new("sh", ["-c", "echo hello; echo oops 1>&2"]) },
                InstallStep::Run { description: "fail".into(), command: Command::new("sh", ["-c", "exit 3"]) },
                InstallStep::Run { description: "never".into(), command: Command::new("sh", ["-c", "echo never"]) },
            ],
            requires_confirmation: true,
            unverified: false,
            post_install_manual_steps: vec!["post".into()],
        };
        let (sink, mut rx) = ProgressSink::channel();
        let log = install(&recipe, &sink).await.unwrap();
        assert!(!log.success);
        assert_eq!(log.steps.len(), 2);
        assert!(log.steps[0].success);
        assert!(log.steps[0].output_tail.contains(&"hello".to_string()));
        assert!(log.steps[0].output_tail.contains(&"oops".to_string()));
        assert_eq!(log.steps[1].exit_code, Some(3));
        assert!(log.manual_steps.is_empty(), "post steps only on success");
        drop(sink);
        let mut events = Vec::new();
        while let Ok(e) = rx.try_recv() {
            events.push(e);
        }
        assert!(events.iter().any(|e| matches!(e, InstallProgress::Output { line, .. } if line == "hello")));
        assert!(events.iter().any(|e| matches!(e, InstallProgress::StepFinished { step: 1, success: false, .. })));
    }
}
