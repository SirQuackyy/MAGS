//! Host platform and its package manager.
//!
//! Windows installs through winget, macOS through Homebrew (formulae and
//! casks), Linux through the detected distribution manager and polkit.
//!
//! Homebrew names were verified on formulae.brew.sh (Dec 2026): formulae
//! `git`, `git-lfs`, `python@3.13`, `ffmpeg`, `oxipng`, `uv`, `gh`, `glab`,
//! `node`, `imagemagick`, `cmake`, `ninja`; casks `blender`, `unity-hub`,
//! `godot`, `codex` (OpenAI Codex CLI) and `unity-cli` (Unity CLI — documented
//! at docs.unity.com/en-us/unity-cli/use-unity-cli: `brew install --cask unity-cli`).

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::install::{Command, InstallRecipe, InstallStep};

/// The OS the studio runs on (or a recipe/plan is built for).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Platform {
    Windows,
    MacOS,
    Linux,
}

impl Platform {
    pub fn current() -> Self {
        if cfg!(windows) {
            Platform::Windows
        } else if cfg!(target_os = "macos") {
            Platform::MacOS
        } else {
            Platform::Linux
        }
    }

    pub fn is_windows(self) -> bool {
        self == Platform::Windows
    }

    pub fn is_macos(self) -> bool {
        self == Platform::MacOS
    }

    /// `name.exe` on Windows, `name` elsewhere (for labels and lookups).
    pub fn exe(self, name: &str) -> String {
        if self.is_windows() && !name.ends_with(".exe") {
            format!("{name}.exe")
        } else {
            name.to_string()
        }
    }

    /// The Python launcher the studio invokes (`py -m …` on Windows, `python3 -m …` elsewhere).
    pub fn python(self) -> &'static str {
        if self.is_windows() {
            "py"
        } else {
            "python3"
        }
    }

    pub(crate) fn unity_cli_hint(self) -> &'static str {
        match self {
            Self::Windows => "winget install Unity.CLI",
            Self::MacOS => "brew install --cask unity-cli",
            Self::Linux => "use the Unity Hub GUI or configure an available Unity CLI",
        }
    }

    /// Human name of the package manager used by installers.
    pub fn package_manager(self) -> &'static str {
        match self {
            Platform::Windows => "winget",
            Platform::MacOS => "Homebrew",
            Platform::Linux => "your system package manager",
        }
    }

    /// Where secrets persist (shown in the Setup tab).
    pub fn secret_store_name(self) -> &'static str {
        match self {
            Platform::Windows => "Windows Credential Manager",
            Platform::MacOS => "macOS Keychain",
            Platform::Linux => "memory only (not persisted on Linux)",
        }
    }

    /// Where the user can see/remove a stored secret named `name`.
    pub fn secret_store_hint(self, name: &str, service: &str) -> String {
        match self {
            Platform::Windows => format!(
                "Stored in Windows Credential Manager: Control Panel → Credential Manager → Windows Credentials → Generic Credentials → `{name}.{service}`. It is injected only into the Codex process environment, never written to files."
            ),
            Platform::MacOS => format!(
                "Stored in the macOS Keychain (login keychain, item `{service}`, account `{name}`; see Keychain Access). It is injected only into the Codex process environment, never written to files."
            ),
            Platform::Linux => format!(
                "Not persisted on Linux: `{name}` is kept in memory for this session and injected only into the Codex process environment."
            ),
        }
    }
}

/// A tool as known to each OS package manager. `brew_formula` and
/// `brew_cask` are alternatives (a cask wins when both are set).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SystemPackage {
    pub winget: Option<&'static str>,
    pub brew_formula: Option<&'static str>,
    pub brew_cask: Option<&'static str>,
}

/// Official Homebrew installer (shown as a manual step; never run by the
/// studio because it needs an interactive sudo prompt).
pub const HOMEBREW_INSTALL_COMMAND: &str =
    r#"/bin/bash -c "$(curl -fsSL https://raw.githubusercontent.com/Homebrew/install/HEAD/install.sh)""#;

/// Homebrew's bin dirs: `/opt/homebrew/bin` (Apple Silicon) and `/usr/local/bin` (Intel).
/// GUI apps do not inherit the login shell's PATH, so these are searched explicitly.
pub const HOMEBREW_BIN_DIRS: [&str; 2] = ["/opt/homebrew/bin", "/usr/local/bin"];

/// The `brew` executable: the first existing one in `dirs`, else the
/// architecture's default location (so a recipe still shows the right path).
pub fn brew_program_in(dirs: &[PathBuf]) -> PathBuf {
    if let Some(p) = dirs.iter().map(|d| d.join("brew")).find(|p| p.is_file()) {
        return p;
    }
    PathBuf::from(if cfg!(target_arch = "x86_64") { "/usr/local/bin/brew" } else { "/opt/homebrew/bin/brew" })
}

/// Default Homebrew bin dirs as paths.
pub fn homebrew_bin_dirs() -> Vec<PathBuf> {
    HOMEBREW_BIN_DIRS.iter().map(PathBuf::from).collect()
}

/// Parse a configured brew spec: `cask:<name>`, `formula:<name>`, or a bare
/// name that is a cask when `default_cask`.
pub fn brew_spec(spec: &str, default_cask: bool) -> (bool, &str) {
    if let Some(n) = spec.strip_prefix("cask:") {
        (true, n)
    } else if let Some(n) = spec.strip_prefix("formula:") {
        (false, n)
    } else {
        (default_cask, spec)
    }
}

/// One `brew install` step (non-interactive, no auto-update).
pub(crate) fn brew_install_step(brew: &Path, name: &str, cask: bool) -> InstallStep {
    let mut args = vec!["HOMEBREW_NO_AUTO_UPDATE=1".to_string(), crate::display_path(brew), "install".into()];
    if cask {
        args.push("--cask".into());
    }
    args.push(name.into());
    InstallStep::Run {
        description: format!("Install {name} with Homebrew{}", if cask { " (cask)" } else { "" }),
        command: Command::new("/usr/bin/env", args),
    }
}

pub(crate) fn brew_recipe(tool_id: &str, title: &str, brew: &Path, name: &str, cask: bool) -> InstallRecipe {
    InstallRecipe {
        tool_id: tool_id.into(),
        title: title.into(),
        steps: vec![brew_install_step(brew, name, cask)],
        requires_confirmation: true,
        unverified: false,
        post_install_manual_steps: vec![format!(
            "Needs Homebrew (https://brew.sh). If it is missing, install it in Terminal first: {HOMEBREW_INSTALL_COMMAND}"
        )],
    }
}

/// The installer for `pkg` on `platform`: winget on Windows, Homebrew on
/// macOS, and a fixed list of Linux system packages when supported.
pub fn system_package_recipe(tool_id: &str, title: &str, pkg: &SystemPackage, platform: Platform) -> Option<InstallRecipe> {
    match platform {
        Platform::Windows => pkg.winget.map(|id| crate::capability_recipes::winget_tool_recipe(tool_id, title, id)),
        Platform::MacOS => {
            let brew = brew_program_in(&homebrew_bin_dirs());
            match (pkg.brew_cask, pkg.brew_formula) {
                (Some(c), _) => Some(brew_recipe(tool_id, title, &brew, c, true)),
                (None, Some(f)) => Some(brew_recipe(tool_id, title, &brew, f, false)),
                (None, None) => None,
            }
        }
        Platform::Linux => crate::linux::recipe(tool_id, title),
    }
}

/// Architecture of the macOS build host (`arm64` or `x86_64`).
pub fn mac_arch() -> &'static str {
    if cfg!(target_arch = "x86_64") {
        "x86_64"
    } else {
        "arm64"
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IMAGEMAGICK: SystemPackage = SystemPackage { winget: Some("ImageMagick.ImageMagick"), brew_formula: Some("imagemagick"), brew_cask: None };
    const GODOT: SystemPackage = SystemPackage { winget: Some("GodotEngine.GodotEngine"), brew_formula: None, brew_cask: Some("godot") };

    #[test]
    fn system_packages_per_platform() {
        let w = system_package_recipe("imagemagick", "ImageMagick", &IMAGEMAGICK, Platform::Windows).unwrap();
        assert!(matches!(&w.steps[0], InstallStep::Run { command, .. } if command.program == "winget" && command.args.contains(&"ImageMagick.ImageMagick".to_string())));
        let m = system_package_recipe("imagemagick", "ImageMagick", &IMAGEMAGICK, Platform::MacOS).unwrap();
        match &m.steps[0] {
            InstallStep::Run { command, .. } => {
                assert_eq!(command.program, "/usr/bin/env");
                assert_eq!(command.args[0], "HOMEBREW_NO_AUTO_UPDATE=1");
                assert!(command.args[1].ends_with("/brew"));
                assert_eq!(&command.args[2..], ["install", "imagemagick"]);
            }
            other => panic!("{other:?}"),
        }
        assert!(m.post_install_manual_steps[0].contains("Homebrew/install/HEAD/install.sh"));
        let g = system_package_recipe("godot", "Godot", &GODOT, Platform::MacOS).unwrap();
        assert!(matches!(&g.steps[0], InstallStep::Run { command, .. } if command.args.ends_with(&["install".to_string(), "--cask".to_string(), "godot".to_string()])));
        assert!(system_package_recipe("godot", "Godot", &GODOT, Platform::Linux).is_none());
        let none = SystemPackage { winget: None, brew_formula: None, brew_cask: None };
        assert!(system_package_recipe("x", "x", &none, Platform::MacOS).is_none());
    }

    #[test]
    fn brew_resolution_and_specs() {
        let t = tempfile::tempdir().unwrap();
        let intel = t.path().join("usr/local/bin");
        std::fs::create_dir_all(&intel).unwrap();
        std::fs::write(intel.join("brew"), b"").unwrap();
        let arm = t.path().join("opt/homebrew/bin");
        assert_eq!(brew_program_in(&[arm.clone(), intel.clone()]), intel.join("brew"), "first existing wins");
        std::fs::create_dir_all(&arm).unwrap();
        std::fs::write(arm.join("brew"), b"").unwrap();
        assert_eq!(brew_program_in(&[arm.clone(), intel]), arm.join("brew"));
        assert!(brew_program_in(&[]).to_string_lossy().ends_with("/bin/brew"), "falls back to the default prefix");
        assert_eq!(brew_spec("cask:codex", false), (true, "codex"));
        assert_eq!(brew_spec("formula:git", true), (false, "git"));
        assert_eq!(brew_spec("git", false), (false, "git"));
    }

    #[test]
    fn platform_names() {
        assert_eq!(Platform::Windows.exe("codex"), "codex.exe");
        assert_eq!(Platform::MacOS.exe("codex"), "codex");
        assert_eq!(Platform::MacOS.python(), "python3");
        assert_eq!(Platform::Windows.python(), "py");
        assert!(Platform::MacOS.secret_store_hint("TRIPO_API_KEY", "gamedev-studio").contains("macOS Keychain"));
        assert!(Platform::Windows.secret_store_hint("TRIPO_API_KEY", "gamedev-studio").contains("`TRIPO_API_KEY.gamedev-studio`"));
        assert_eq!(Platform::MacOS.secret_store_name(), "macOS Keychain");
    }
}
