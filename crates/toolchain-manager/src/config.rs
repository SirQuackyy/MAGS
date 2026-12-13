//! User-editable toolchain overrides, stored by the app at
//! `%APPDATA%\gamedev-studio\toolchain.toml` (Windows) or
//! `~/Library/Application Support/gamedev-studio/toolchain.toml` (macOS).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};

/// Overrides for detection, installers and generated MCP entries.
///
/// Every field has a sensible default, so an empty `toolchain.toml` is valid.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ToolchainConfig {
    /// Explicit executable paths keyed by tool id (`codex`, `py`, `uv`,
    /// `ffmpeg`, `oxipng`, `sculta`, `gh`, `glab`, `git`, `git-lfs`,
    /// `unity-cli`, `unity-hub`, `unity-editor`, `blender`). An override that
    /// does not exist makes the tool report `Missing` instead of silently
    /// falling back to `PATH`.
    pub paths: BTreeMap<String, PathBuf>,
    /// winget package ids used by the silent installers (Windows).
    pub winget: WingetIds,
    /// Homebrew formula/cask names used by the installers (macOS).
    pub brew: BrewNames,
    /// PyPI package names installed with `py -m pip install -U <pkg>` (macOS:
    /// into the studio's venv, see [`crate::studio_venv_python`]).
    pub pip: PipPackages,
    /// Optional Sculta source override. On macOS the default installer uses
    /// npm and an upstream archive pinned to a specific Git revision.
    pub sculta_source: Option<ScultaSource>,
    /// Arguments for the generated `[mcp_servers.sculta]` entry.
    pub sculta_mcp_args: Vec<String>,
    /// Unity's official CLI (`unity`).
    pub unity_cli: UnityCliConfig,
    /// Optional Tripo MCP server.
    pub tripo: TripoConfig,
    /// Port of the Blender MCP add-on. The host is always 127.0.0.1.
    pub blender_port: u16,
    /// Command (program + args) the studio's `blender_queue_lock` proxy spawns.
    pub blender_mcp_command: Vec<String>,
    /// Extra secret names (beyond the built-in known list) the vault manages.
    pub extra_secret_names: Vec<String>,
    /// Unity Editor version to install (e.g. `6000.0.32f1`, optionally
    /// `6000.0.32f1@<changeset>`). `None`: the newest LTS.
    pub unity_version: Option<String>,
    /// Extra Unity modules to install with the editor (e.g. `windows-il2cpp`).
    /// Windows Mono builds need none.
    pub unity_modules: Vec<String>,
}

impl Default for ToolchainConfig {
    fn default() -> Self {
        Self {
            paths: BTreeMap::new(),
            winget: WingetIds::default(),
            brew: BrewNames::default(),
            pip: PipPackages::default(),
            sculta_source: None,
            sculta_mcp_args: vec!["mcp".into()],
            unity_cli: UnityCliConfig::default(),
            tripo: TripoConfig::default(),
            blender_port: 9876,
            blender_mcp_command: vec![default_python().into(), "-m".into(), "blender_mcp".into()],
            extra_secret_names: Vec::new(),
            unity_version: None,
            unity_modules: Vec::new(),
        }
    }
}

impl ToolchainConfig {
    /// Load from a TOML file; a missing file yields the defaults.
    pub fn load(path: &Path) -> Result<Self> {
        match std::fs::read_to_string(path) {
            Ok(text) => toml_edit::de::from_str(&text)
                .with_context(|| format!("parsing {}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
        }
    }

    /// Serialize to TOML text.
    pub fn to_toml(&self) -> Result<String> {
        toml_edit::ser::to_string_pretty(self).context("serializing toolchain config")
    }

    /// Save atomically (temp file + rename).
    pub fn save(&self, path: &Path) -> Result<()> {
        crate::write_atomic(path, self.to_toml()?.as_bytes())
    }

    /// Default location: `%APPDATA%\gamedev-studio\toolchain.toml` on Windows,
    /// `~/Library/Application Support/gamedev-studio/toolchain.toml` on macOS,
    /// `$XDG_CONFIG_HOME/gamedev-studio/toolchain.toml` (or `~/.config/…`) elsewhere.
    pub fn default_path() -> Option<PathBuf> {
        crate::studio_config_dir().map(|d| d.join("toolchain.toml"))
    }

    pub(crate) fn path_override(&self, id: &str) -> Option<&Path> {
        self.paths.get(id).map(PathBuf::as_path)
    }
}

/// winget ids (each verified against microsoft/winget-pkgs manifests, Dec 2026).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WingetIds {
    pub codex: String,
    pub python: String,
    pub unity_hub: String,
    pub unity_cli: String,
    pub git_lfs: String,
    pub ffmpeg: String,
    pub uv: String,
    pub oxipng: String,
    pub git: String,
    pub gh: String,
    pub glab: String,
    pub blender: String,
}

impl Default for WingetIds {
    fn default() -> Self {
        Self {
            codex: "OpenAI.Codex".into(),
            python: "Python.Python.3.13".into(),
            unity_hub: "Unity.UnityHub".into(),
            unity_cli: "Unity.CLI".into(),
            git_lfs: "GitHub.GitLFS".into(),
            ffmpeg: "Gyan.FFmpeg".into(),
            uv: "astral-sh.uv".into(),
            oxipng: "Shssoichiro.Oxipng".into(),
            git: "Git.Git".into(),
            gh: "GitHub.cli".into(),
            glab: "GLab.GLab".into(),
            blender: "BlenderFoundation.Blender".into(),
        }
    }
}

/// `py` (Windows launcher) or `python3` on macOS. Linux keeps `py` so a
/// `py` shim or the detection fallback (`python3`) resolves it.
fn default_python() -> &'static str {
    if cfg!(target_os = "macos") {
        "python3"
    } else {
        "py"
    }
}

/// Homebrew names (macOS). A value may be prefixed `cask:` / `formula:`;
/// bare names use the per-field default kind documented below. Verified on
/// formulae.brew.sh (Dec 2026).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BrewNames {
    /// cask (OpenAI Codex CLI)
    pub codex: String,
    pub python: String,
    /// cask
    pub unity_hub: String,
    /// cask (`unity` command)
    pub unity_cli: String,
    pub git_lfs: String,
    pub ffmpeg: String,
    pub uv: String,
    pub oxipng: String,
    pub git: String,
    pub gh: String,
    pub glab: String,
    /// cask
    pub blender: String,
}

impl Default for BrewNames {
    fn default() -> Self {
        Self {
            codex: "cask:codex".into(),
            python: "python@3.13".into(),
            unity_hub: "cask:unity-hub".into(),
            unity_cli: "cask:unity-cli".into(),
            git_lfs: "git-lfs".into(),
            ffmpeg: "ffmpeg".into(),
            uv: "uv".into(),
            oxipng: "oxipng".into(),
            git: "git".into(),
            gh: "gh".into(),
            glab: "glab".into(),
            blender: "cask:blender".into(),
        }
    }
}

/// PyPI package names.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct PipPackages {
    /// `mcp-for-blender` is the current name; `blender-mcp` 2.x is a shim
    /// that just depends on it. Both install the `blender_mcp` module.
    pub blender_mcp: String,
    /// `tripo-mcp` (provenance unverified; installs a top-level `server` module).
    pub tripo_mcp: String,
}

impl Default for PipPackages {
    fn default() -> Self {
        Self {
            blender_mcp: "mcp-for-blender".into(),
            tripo_mcp: "tripo-mcp".into(),
        }
    }
}

/// Explicit Sculta source. There is deliberately no default.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ScultaSource {
    /// `cargo install <crate_name> --version <version> --locked --root <studio home>`.
    /// No `sculta` crate existed on crates.io when this was written, so only
    /// use this with a crate you have verified.
    Cargo { crate_name: String, version: String },
    /// Download `url` (https only) and require its SHA-256 to equal `sha256`
    /// before placing it in the studio `bin` dir as `file_name`.
    Url { url: String, sha256: String, file_name: String },
}

/// Unity's official standalone CLI (`unity`), the replacement for the Hub
/// CLI (Unity Hub 4.0+ no longer runs `-- --headless` commands). Installed by
/// default with `winget install Unity.CLI`; `unity mcp` starts its MCP server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UnityCliConfig {
    /// Executable name searched on PATH and in the studio bin dir.
    pub program: String,
    /// Optional install command override (program + args). Empty: use the
    /// verified winget package `WingetIds::unity_cli`.
    pub install_command: Vec<String>,
    /// Arguments for the generated `[mcp_servers.unity]` entry.
    pub mcp_args: Vec<String>,
}

impl Default for UnityCliConfig {
    fn default() -> Self {
        Self {
            program: "unity".into(),
            install_command: Vec::new(),
            mcp_args: vec!["mcp".into()],
        }
    }
}

/// Optional Tripo MCP server.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TripoConfig {
    pub enabled: bool,
    pub command: String,
    /// `tripo-mcp` 0.1.2 ships a top-level module named `server`; `-P` keeps
    /// Python from importing a `server.py` from the working directory.
    pub args: Vec<String>,
}

impl Default for TripoConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            command: default_python().into(),
            args: vec!["-P".into(), "-m".into(), "server".into()],
        }
    }
}
