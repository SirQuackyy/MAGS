//! Toolchain & MCP Setup Wizard backend for MAGS.
//!
//! * [`scan`] / [`probe_live`] — fast, side-effect-free detection of external
//!   tools (Codex, Python launcher, uv, ffmpeg, oxipng, Sculta, gh, glab, git,
//!   `unity` CLI, Unity editors, Blender + the MCP add-on, the Blender socket on
//!   127.0.0.1, the Unity agent bridge, `codex login` state).
//! * [`install`] — runs an [`InstallRecipe`] (pure data) only when the UI calls
//!   it after explicit user confirmation. Every child process uses
//!   `studio_proc` (`CREATE_NO_WINDOW`).
//! * [`SecretsVault`] — Windows Credential Manager / macOS Keychain (service
//!   `gamedev-studio`) secrets injected as environment variables when spawning
//!   `codex app-server` via [`secret_env`].
//! * [`Platform`] — Windows installs via winget, macOS via Homebrew
//!   ([`system_package_recipe`]).
//! * [`render_codex_config`] / [`write_project_config`] — the project's
//!   `.codex/config.toml` with resolved absolute paths, preserving user edits.
//! * [`setup_plan`] — the guided, in-app setup checklist (what you provide,
//!   where to get it, exact locations, and the action that completes it).
//!
//! Nothing in this crate listens on a socket. The only network activity is a
//! client-side connect to 127.0.0.1 (Blender add-on probe), downloads
//! performed by explicitly confirmed install recipes, and the GitHub release
//! check / explicitly confirmed self-update in [`update`].

mod capability_recipes;
mod codex_config;
mod config;
mod detect;
mod install;
mod linux;
mod platform;
mod publish_tools;
mod sculta;
mod secrets;
mod setup;
pub mod update;

use std::io::Write;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};

pub use capability_recipes::{
    aseprite_build_recipe, aseprite_build_recipe_for, find_build_toolchain, find_macos_sdk, find_vs_dev_cmd, pinned_bundle_recipe, pinned_zip_tool_recipe,
    skia_prebuilt, skill_setup_recipe, verified_tree_recipe, winget_tool_recipe, SourceBuildSpec,
};
pub use codex_config::{
    render_codex_config, write_project_config, ConfigContext, McpServerEntry, MANAGED_MARKER,
};
pub use config::{
    BrewNames, PipPackages, ScultaSource, ToolchainConfig, TripoConfig, UnityCliConfig, WingetIds,
};
pub use platform::{
    brew_program_in, brew_spec, homebrew_bin_dirs, mac_arch, system_package_recipe, Platform, SystemPackage,
    HOMEBREW_BIN_DIRS, HOMEBREW_INSTALL_COMMAND,
};
pub use detect::{
    probe_blender_socket, probe_live, scan, scan_with, BlenderInstall, CodexLoginState,
    LiveStatus, ScanEnv, ToolItem, ToolStatus, ToolchainStatus, UnityEditor, HEARTBEAT_FRESH_MS,
};
pub use install::{
    install, recipe_for, recipe_for_env, sha256_file, studio_venv_python, tree_hash, verify_sha256, Command, InstallLog, InstallProgress,
    InstallRecipe, InstallStep, ProgressSink, StepLog,
};
pub use setup::{
    apply_secret_status, blender_enable_addon_recipe, create_unity_project_recipe, diagnostics,
    install_all_missing, install_all_missing_with, install_unity_editor_cli_recipe, install_unity_editor_recipe,
    launch_blender_command, launch_blender_with_mcp, locations, newest_lts, parse_editor_versions,
    editor_bundled_packages, editor_version_from_path, recommended_packages, recommended_packages_for, recommended_packages_patch, recommended_packages_patch_for, recommended_packages_patch_for_editor, manifest_add_dependencies, setup_plan, unity_cli_releases, unity_hub_cli,
    unity_hub_releases, Link, Location, RecommendedPackage, SetupAction, SetupStep,
    BLENDER_MCP_MODULE, BLENDER_MCP_PORT,
};
pub use publish_tools::{butler_archive_sha256, butler_channel, butler_path, butler_recipe, steamcmd_path, steamcmd_recipe, BUTLER_VERSION};
pub use secrets::{
    secret_env, SecretEnv, SecretInfo, SecretString, SecretsVault, KNOWN_SECRETS, STUDIO_ONLY_SECRETS,
    SERVICE as SECRETS_SERVICE,
};

/// `%LOCALAPPDATA%\gamedev-studio` on Windows; `~/Library/Application Support/gamedev-studio`
/// on macOS; `$XDG_DATA_HOME/gamedev-studio` (or `~/.local/share/gamedev-studio`) elsewhere.
pub fn studio_home() -> Option<PathBuf> {
    ScanEnv::from_process().studio_home
}

/// `<studio_home>\bin` — where downloaded / cargo-installed tools live.
pub fn studio_bin_dir() -> Option<PathBuf> {
    studio_home().map(|h| h.join("bin"))
}

/// `%APPDATA%\gamedev-studio` on Windows; `~/Library/Application Support/gamedev-studio`
/// on macOS (the same dir as the data); `$XDG_CONFIG_HOME/gamedev-studio` (or
/// `~/.config/gamedev-studio`) elsewhere.
pub fn studio_config_dir() -> Option<PathBuf> {
    let var = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    match Platform::current() {
        Platform::Windows => var("APPDATA").map(|d| d.join("gamedev-studio")),
        Platform::MacOS => var("HOME").map(|h| mac_app_support(&h).join("gamedev-studio")),
        Platform::Linux => var("XDG_CONFIG_HOME")
            .or_else(|| var("HOME").map(|h| h.join(".config")))
            .map(|d| d.join("gamedev-studio")),
    }
}

/// `~/Library/Application Support`.
pub(crate) fn mac_app_support(home: &Path) -> PathBuf {
    home.join("Library").join("Application Support")
}

/// Write via a sibling temp file + rename (replaces existing files on Windows too).
pub(crate) fn write_atomic(target: &Path, contents: &[u8]) -> Result<()> {
    let parent = target
        .parent()
        .with_context(|| format!("{} has no parent directory", target.display()))?;
    std::fs::create_dir_all(parent).with_context(|| format!("creating {}", parent.display()))?;
    if let Ok(meta) = std::fs::symlink_metadata(target) {
        if meta.file_type().is_symlink() {
            bail!("refusing to overwrite symlink {}", target.display());
        }
    }
    let name = target
        .file_name()
        .with_context(|| format!("{} has no file name", target.display()))?
        .to_string_lossy();
    let tmp = parent.join(format!(".{name}.{}.tmp", std::process::id()));
    {
        let mut f =
            std::fs::File::create(&tmp).with_context(|| format!("creating {}", tmp.display()))?;
        f.write_all(contents)?;
        f.sync_all()?;
    }
    if let Err(e) = std::fs::rename(&tmp, target) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("moving {} into place", target.display()));
    }
    Ok(())
}

/// Strip the `\\?\` verbatim prefix `canonicalize` adds on Windows.
pub(crate) fn display_path(p: &Path) -> String {
    let s = p.to_string_lossy().into_owned();
    if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        return rest.to_string();
    }
    s
}

/// Absolute on the host, or a Windows drive/UNC path (so configs for Windows
/// can be rendered and tested on any host).
pub(crate) fn is_absolute_any(p: &Path) -> bool {
    if p.is_absolute() {
        return true;
    }
    let s = p.to_string_lossy();
    let b = s.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/'))
        || s.starts_with(r"\\")
}
