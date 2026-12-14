//! Per-project **capabilities & skills**: optional engines/tools a project opts
//! into (navigation, VFX, mesh compression, pixel VFX, Jolt physics, Aseprite,
//! ImageMagick, UniTask, VContainer, Graphy, Addressables).
//!
//! A capability bundles, per project:
//! * Unity packages to add to `Packages/manifest.json` (editor-aware versions, pinned git tags),
//! * native tools (downloaded with a pinned hash, installed via winget, or a path you provide),
//! * agent **skills** — Codex/agentskills.io `SKILL.md` folders written to
//!   `<project>/.agents/skills/<name>/` (the repository skill location Codex scans from the
//!   working directory up to the repository root),
//! * a line in the `Active Project Capabilities` block of `.gamedev-agent/GLOBAL_RULES.md`,
//! * routing: [`required_skills`] attaches the matching skills to agent turns as explicit
//!   `skill` inputs, so they are loaded on turn 1 without being asked.
//!
//! Settings live in `.gamedev-agent/project.toml` (committed with the project). Installing
//! anything onto *this machine* additionally needs a one-time local consent in the app
//! (see `StudioConfig::capability_consent`), so cloning a project never triggers downloads.

use crate::roles::Role;
use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const PROJECT_TOML: &str = ".gamedev-agent/project.toml";
pub const SKILLS_DIR: &str = ".agents/skills";
pub const MANAGED_MARKER: &str = ".studio-managed.json";
pub const RULES_START: &str = "<!-- studio:capabilities:start (generated from .gamedev-agent/project.toml — edit there) -->";
pub const RULES_END: &str = "<!-- studio:capabilities:end -->";

// ------------------------------------------------------------------ settings

/// `.gamedev-agent/project.toml`.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProjectCapabilities {
    #[serde(default)]
    pub capabilities: BTreeMap<String, CapabilitySettings>,
    /// Every other top-level table (`[publish]`, `[github]`, `[build]`, `[playtest]`, `[localization]`,
    /// `[budget]`, `[models]`, `[plugins]` — see [`crate::project_settings`]) is kept verbatim so saving capabilities never drops it.
    #[serde(flatten, default)]
    pub other: toml::Table,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CapabilitySettings {
    #[serde(default)]
    pub enabled: bool,
    /// Install packages/tools automatically (`auto_install_upm` / `auto_install_cli` accepted).
    #[serde(default = "yes", alias = "auto_install_upm", alias = "auto_install_cli")]
    pub auto_install: bool,
    /// Capability-specific options (`backend`, `compression_mode`, `exe_path`, `default_fps`, …).
    #[serde(flatten)]
    pub options: toml::Table,
}

fn yes() -> bool {
    true
}

impl Default for CapabilitySettings {
    fn default() -> Self {
        Self { enabled: false, auto_install: true, options: toml::Table::new() }
    }
}

impl CapabilitySettings {
    pub fn str_opt(&self, key: &str) -> Option<&str> {
        self.options.get(key).and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty())
    }
    pub fn int_opt(&self, key: &str) -> Option<i64> {
        self.options.get(key).and_then(|v| v.as_integer())
    }
    pub fn bool_opt(&self, key: &str) -> Option<bool> {
        self.options.get(key).and_then(|v| v.as_bool())
    }
}

impl ProjectCapabilities {
    pub fn path(root: &Path) -> PathBuf {
        root.join(PROJECT_TOML)
    }

    /// Missing file → defaults (everything off). A broken file is an error (never silently reset).
    pub fn load(root: &Path) -> Result<Self> {
        let p = Self::path(root);
        match std::fs::read_to_string(&p) {
            Ok(text) => {
                let mut c: Self = toml::from_str(&text).with_context(|| format!("parsing {}", p.display()))?;
                c.capabilities.retain(|k, _| capability(k).is_some());
                Ok(c)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e).with_context(|| format!("reading {}", p.display())),
        }
    }

    pub fn save(&self, root: &Path) -> Result<()> {
        self.validate()?;
        let p = Self::path(root);
        if let Some(d) = p.parent() {
            std::fs::create_dir_all(d)?;
        }
        // Every catalog entry is written so the file documents what is available.
        let mut full = self.clone();
        for c in CATALOG {
            full.capabilities.entry(c.id.to_owned()).or_insert_with(|| default_settings(c));
        }
        let body = toml::to_string_pretty(&full)?;
        let text = format!(
            "# Per-project capabilities & skills for MAGS.\n\
             # Toggle them in the app (Settings → Capabilities & Skills) or edit here; the studio then\n\
             # installs packages/tools, syncs .agents/skills/ and updates .gamedev-agent/GLOBAL_RULES.md.\n\n{body}"
        );
        crate::unity::atomic_write(&p, text.as_bytes())
    }

    /// A feature's own table in project.toml (`[playtest]`, `[localization]`, …); defaults when
    /// absent or unreadable.
    pub fn feature<T: serde::de::DeserializeOwned + Default>(root: &Path, name: &str) -> T {
        Self::load(root).ok().and_then(|c| c.other.get(name).cloned()).and_then(|v| v.try_into().ok()).unwrap_or_default()
    }

    /// Store a feature table in project.toml (capabilities and other tables are kept).
    pub fn set_feature<T: Serialize>(root: &Path, name: &str, value: &T) -> Result<()> {
        let mut c = Self::load(root)?;
        c.other.insert(name.to_owned(), toml::Value::try_from(value)?);
        c.save(root)
    }

    pub fn settings(&self, id: &str) -> CapabilitySettings {
        self.capabilities.get(id).cloned().unwrap_or_else(|| capability(id).map(default_settings).unwrap_or_default())
    }

    pub fn is_enabled(&self, id: &str) -> bool {
        self.capabilities.get(id).is_some_and(|s| s.enabled)
    }

    pub fn set_enabled(&mut self, id: &str, on: bool) {
        let mut s = self.settings(id);
        s.enabled = on;
        self.capabilities.insert(id.to_owned(), s);
    }

    pub fn set_option(&mut self, id: &str, key: &str, value: toml::Value) {
        let mut s = self.settings(id);
        s.options.insert(key.to_owned(), value);
        self.capabilities.insert(id.to_owned(), s);
    }

    pub fn enabled(&self) -> Vec<&'static Capability> {
        CATALOG.iter().filter(|c| self.is_enabled(c.id)).collect()
    }

    pub fn validate(&self) -> Result<()> {
        for (id, s) in &self.capabilities {
            let c = capability(id).with_context(|| format!("unknown capability `{id}`"))?;
            for o in c.options {
                let Some(v) = s.options.get(o.key) else { continue };
                match o.kind {
                    OptionKind::Choice(choices) => {
                        let v = v.as_str().with_context(|| format!("{id}.{} must be a string", o.key))?;
                        anyhow::ensure!(choices.contains(&v), "{id}.{} must be one of {}", o.key, choices.join(", "));
                    }
                    OptionKind::Int { min, max } => {
                        let n = v.as_integer().with_context(|| format!("{id}.{} must be an integer", o.key))?;
                        anyhow::ensure!((min..=max).contains(&n), "{id}.{} must be {min}..={max}", o.key);
                    }
                    OptionKind::Bool => anyhow::ensure!(v.is_bool(), "{id}.{} must be true/false", o.key),
                    OptionKind::Path => anyhow::ensure!(v.is_str(), "{id}.{} must be a path string", o.key),
                }
            }
        }
        Ok(())
    }

    /// The set recommended for a brand-new project (no downloads beyond Unity packages + gltfpack).
    pub fn recommended_for_new_project() -> Self {
        let mut c = Self::default();
        for cap in CATALOG.iter().filter(|c| c.recommended) {
            c.set_enabled(cap.id, true);
        }
        c
    }
}

fn default_settings(c: &Capability) -> CapabilitySettings {
    let mut s = CapabilitySettings::default();
    for o in c.options {
        s.options.insert(o.key.to_owned(), o.default.to_value());
    }
    s
}

// ------------------------------------------------------------------ catalog

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OptionKind {
    Choice(&'static [&'static str]),
    Int { min: i64, max: i64 },
    Bool,
    Path,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum OptionDefault {
    Str(&'static str),
    Int(i64),
    Bool(bool),
}

impl OptionDefault {
    fn to_value(self) -> toml::Value {
        match self {
            OptionDefault::Str(s) => toml::Value::String(s.into()),
            OptionDefault::Int(i) => toml::Value::Integer(i),
            OptionDefault::Bool(b) => toml::Value::Boolean(b),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct OptionSpec {
    pub key: &'static str,
    pub label: &'static str,
    pub kind: OptionKind,
    pub default: OptionDefault,
}

/// A native tool a capability needs on this machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolNeed {
    /// Downloaded with a pinned SHA-256 into the studio's `bin` dir (per-platform builds).
    Download(&'static PlatformDownload),
    /// A system package: winget on Windows, Homebrew on macOS; found on PATH / known dirs.
    System(&'static SystemTool),
    /// Paid/manual app: the user points the studio at it via an option key.
    UserExe { option: &'static str, title: &'static str, get_it: &'static str, candidates: &'static [&'static str] },
    /// Python 3.11+ or uv (runs third-party skill tooling).
    PythonOrUv,
    /// A skill's own setup script, run once per machine (e.g. effekseer-vfx: EffekseerCore +
    /// .NET runtime, ~250 MB): PowerShell on Windows, `/bin/sh` on macOS/Linux.
    SkillSetup { skill: &'static str, windows_script: &'static str, unix_script: &'static str, title: &'static str },
    /// A pinned, hash-verified copy of a tool repository (read-only for agents).
    RemoteTree(&'static RemoteTree),
    /// Built from pinned source on this machine (personal-use licenses such as Aseprite's EULA).
    SourceBuild(&'static SourceBuild),
    /// A multi-file tool archive (binary + data such as ML models), SHA-256 pinned per platform,
    /// unpacked into `tools/<dir>/` (shared by all projects).
    Bundle(&'static ToolBundle),
}

/// Files of a repository at a pinned commit, verified with [`tree_hash`] over `include`d paths
/// (relative to the repository root) and installed into `%LOCALAPPDATA%\gamedev-studio\tools\<dir>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteTree {
    pub name: &'static str,
    pub repo: &'static str,
    pub commit: &'static str,
    /// Path prefixes (folders end with `/`) to install.
    pub include: &'static [&'static str],
    pub tree_sha256: &'static str,
    pub license: &'static str,
    /// Env var agents get pointing at the install dir.
    pub env: &'static str,
}

impl RemoteTree {
    pub fn archive_url(&self) -> String {
        format!("https://codeload.github.com/{}/zip/{}", self.repo, self.commit)
    }
    pub fn dir_name(&self) -> String {
        format!("{}-{}", self.name, &self.commit[..12])
    }
    pub fn includes(&self, rel: &str) -> bool {
        self.include.iter().any(|p| if p.ends_with('/') { rel.starts_with(p) } else { rel == *p })
    }
}

/// patch-gg/pixelfx (MIT): 244 code-driven pixel-art effects + render/check tools (Node >= 18).
pub static PIXELFX_LIB: RemoteTree = RemoteTree {
    name: "pixelfx",
    repo: "patch-gg/pixelfx",
    commit: "5294518ce7c72e48b6100a744596e0acf57f2826",
    include: &["src/", "tools/", "docs/CATALOG.md", "package.json", "package-lock.json", "LICENSE", "NOTICE.md", "README.md"],
    tree_sha256: "e16b30d86f3d8ddfeebd150415aed03370bad0338fe7f4224e12bec12c2b5951",
    license: "MIT",
    env: "PIXELFX_HOME",
};

/// A tool compiled locally from a pinned git commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SourceBuild {
    pub name: &'static str,
    pub title: &'static str,
    pub git_url: &'static str,
    pub tag: &'static str,
    /// The tag must resolve to this commit (git objects are content-addressed, submodules pinned).
    pub commit: &'static str,
    /// Prebuilt dependency archive (zip) + SHA-256 — Windows x64 (the macOS Skia pins live in
    /// `toolchain_manager::skia_prebuilt`, which the macOS build recipe uses).
    pub dep_url: &'static str,
    pub dep_sha256: &'static str,
    /// `exe` relative to the source dir once built (Windows / macOS-Linux).
    pub exe: &'static str,
    pub exe_unix: &'static str,
    /// Option key that receives the built exe path.
    pub option: &'static str,
    pub license_note: &'static str,
    pub needs: &'static [&'static str],
    pub minutes: u32,
}

/// Aseprite v1.3.18.6 built with VS 2022 + CMake + Ninja against the prebuilt Skia m124
/// (`INSTALL.md`). EULA §: "You may only compile and modify the source code … for your own
/// personal purpose" — the binary stays on this machine and is never bundled or shared.
pub static ASEPRITE_BUILD: SourceBuild = SourceBuild {
    name: "aseprite",
    title: "Aseprite (built from source for personal use)",
    git_url: "https://github.com/aseprite/aseprite.git",
    tag: "v1.3.18.6",
    commit: "331e898ef405d919539c03fd1675691cfa16c3a3",
    dep_url: "https://github.com/aseprite/skia/releases/download/m124-08a5439a6b/Skia-Windows-Release-x64.zip",
    dep_sha256: "5a371a4b2819bb4eb96e36cd75fa623585e1d5477e253a970302b6f2471b6934",
    exe: "build/bin/aseprite.exe",
    exe_unix: "build/bin/aseprite",
    option: "exe_path",
    license_note: "Aseprite EULA: compiling for your own personal use is allowed; do not redistribute the binary.",
    needs: &[
        "Windows: Visual Studio 2022 C++ Build Tools + Windows SDK, CMake, Ninja (winget)",
        "macOS: Xcode or the Command Line Tools, CMake, Ninja (Homebrew)",
        "Git",
    ],
    minutes: 30,
};

/// A tool installed with the platform package manager.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemTool {
    pub title: &'static str,
    pub winget: Option<&'static str>,
    pub brew_formula: Option<&'static str>,
    pub brew_cask: Option<&'static str>,
    /// Executable base name (`magick`; `.exe` is added on Windows).
    pub exe: &'static str,
    /// macOS app-bundle executable for casks that do not link a CLI (e.g. Godot).
    pub mac_app_exe: Option<&'static str>,
}

impl SystemTool {
    pub fn exe_name(&self) -> String {
        if cfg!(windows) { format!("{}.exe", self.exe) } else { self.exe.to_owned() }
    }
    /// "winget install X" / "brew install [--cask] X" for this machine.
    pub fn install_hint(&self) -> String {
        if cfg!(target_os = "macos") {
            match (self.brew_formula, self.brew_cask) {
                (Some(f), _) => format!("brew install {f}"),
                (None, Some(c)) => format!("brew install --cask {c}"),
                _ => "install it yourself".into(),
            }
        } else {
            self.winget.map(|w| format!("winget install {w}")).unwrap_or_else(|| "install it yourself".into())
        }
    }
}

pub static IMAGEMAGICK: SystemTool = SystemTool { title: "ImageMagick", winget: Some("ImageMagick.ImageMagick"), brew_formula: Some("imagemagick"), brew_cask: None, exe: "magick", mac_app_exe: None };
pub static NODE: SystemTool = SystemTool { title: "Node.js LTS (runs the pixelfx tools)", winget: Some("OpenJS.NodeJS.LTS"), brew_formula: Some("node"), brew_cask: None, exe: "node", mac_app_exe: None };
pub static GODOT: SystemTool = SystemTool {
    title: "Godot 4 (renders the review filmstrips)",
    winget: Some("GodotEngine.GodotEngine"),
    brew_formula: None,
    brew_cask: Some("godot"),
    exe: "godot",
    mac_app_exe: Some("/Applications/Godot.app/Contents/MacOS/Godot"),
};
pub static UV: SystemTool = SystemTool { title: "uv (Python runner)", winget: Some("astral-sh.uv"), brew_formula: Some("uv"), brew_cask: None, exe: "uv", mac_app_exe: None };

/// A pinned download with one build per platform (`None`: not available there).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlatformDownload {
    pub windows: Option<PinnedDownload>,
    pub macos: Option<PinnedDownload>,
}

impl PlatformDownload {
    pub fn host(&self) -> Option<&PinnedDownload> {
        if cfg!(windows) {
            self.windows.as_ref()
        } else if cfg!(target_os = "macos") {
            self.macos.as_ref()
        } else {
            None
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedDownload {
    pub name: &'static str,
    pub version: &'static str,
    pub url: &'static str,
    /// SHA-256 of the downloaded archive.
    pub sha256: &'static str,
    /// File inside the zip to install.
    pub member: &'static str,
    pub exe: &'static str,
    pub license: &'static str,
}

/// A tool shipped as a zip of several files (executable + DLLs + model data): installed whole
/// into `<studio data>/tools/<dir>/` after the archive's SHA-256 matched.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolBundle {
    pub name: &'static str,
    pub title: &'static str,
    pub version: &'static str,
    pub license: &'static str,
    /// Folder under the studio's tools dir.
    pub dir: &'static str,
    pub exe_windows: &'static str,
    pub exe_unix: &'static str,
    /// Env var agents get pointing at the install folder.
    pub env: &'static str,
    pub windows: Option<BundleZip>,
    pub macos: Option<BundleZip>,
    pub linux: Option<BundleZip>,
}

/// One platform's archive of a [`ToolBundle`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BundleZip {
    pub url: &'static str,
    pub sha256: &'static str,
    pub bytes: u64,
    /// Archive members to install (folders end with `/`); demo files etc. are left out.
    pub include: &'static [&'static str],
}

impl ToolBundle {
    pub fn host(&self) -> Option<&BundleZip> {
        if cfg!(windows) {
            self.windows.as_ref()
        } else if cfg!(target_os = "macos") {
            self.macos.as_ref()
        } else {
            self.linux.as_ref()
        }
    }

    pub fn exe_name(&self) -> &'static str {
        if cfg!(windows) {
            self.exe_windows
        } else {
            self.exe_unix
        }
    }
}

/// Install folder of a [`ToolBundle`].
pub fn bundle_dir(b: &ToolBundle) -> Option<PathBuf> {
    tools_dir().map(|d| d.join(b.dir))
}

/// The bundle's executable (whether or not it is installed yet).
pub fn bundle_exe(b: &ToolBundle) -> Option<PathBuf> {
    bundle_dir(b).map(|d| d.join(b.exe_name()))
}

/// Real-ESRGAN portable build (xinntao/Real-ESRGAN release v0.2.5.0, `realesrgan-ncnn-vulkan-20220424-*.zip`,
/// BSD-3-Clause; models realesrgan-x4plus, realesrgan-x4plus-anime and realesr-animevideov3 are
/// inside). SHA-256 computed from the downloaded release assets (Dec 2026); the macOS binary is
/// universal (x86_64 + arm64). Needs a Vulkan-capable GPU at run time.
pub static REALESRGAN: ToolBundle = ToolBundle {
    name: "realesrgan-ncnn-vulkan",
    title: "Real-ESRGAN (AI upscaler)",
    version: "0.2.5.0",
    license: "BSD-3-Clause",
    dir: "realesrgan-ncnn-vulkan-20220424",
    exe_windows: "realesrgan-ncnn-vulkan.exe",
    exe_unix: "realesrgan-ncnn-vulkan",
    env: "REALESRGAN_HOME",
    windows: Some(BundleZip {
        url: "https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0/realesrgan-ncnn-vulkan-20220424-windows.zip",
        sha256: "abc02804e17982a3be33675e4d471e91ea374e65b70167abc09e31acb412802d",
        bytes: 45_474_481,
        include: &["realesrgan-ncnn-vulkan.exe", "vcomp140.dll", "vcomp140d.dll", "models/"],
    }),
    macos: Some(BundleZip {
        url: "https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0/realesrgan-ncnn-vulkan-20220424-macos.zip",
        sha256: "e0ad05580abfeb25f8d8fb55aaf7bedf552c375b5b4d9bd3c8d59764d2cc333a",
        bytes: 51_817_124,
        include: &["realesrgan-ncnn-vulkan", "models/"],
    }),
    linux: Some(BundleZip {
        url: "https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0/realesrgan-ncnn-vulkan-20220424-ubuntu.zip",
        sha256: "e5aa6eb131234b87c0c51f82b89390f5e3e642b7b70f2b9bbe95b6a285a40c96",
        bytes: 46_931_474,
        include: &["realesrgan-ncnn-vulkan", "models/"],
    }),
};

/// gltfpack v1.3 (zeux/meshoptimizer, MIT). Hashes computed from the release assets (Dec 2026).
pub static GLTFPACK: PlatformDownload = PlatformDownload {
    windows: Some(PinnedDownload {
        name: "gltfpack",
        version: "1.3",
        url: "https://github.com/zeux/meshoptimizer/releases/download/v1.3/gltfpack-windows.zip",
        sha256: "f6e9c09d66af23da3da71b86f0652d2413e81c734e0aecd1cd3d0e6e6e8645c0",
        member: "gltfpack.exe",
        exe: "gltfpack.exe",
        license: "MIT",
    }),
    macos: Some(PinnedDownload {
        name: "gltfpack",
        version: "1.3",
        url: "https://github.com/zeux/meshoptimizer/releases/download/v1.3/gltfpack-macos.zip",
        sha256: "1002fe6a437aa005eca541502c27b8d2b184f91f4ad0c6d282e3614a1e35e75a",
        member: "gltfpack",
        exe: "gltfpack",
        license: "MIT",
    }),
};

/// A third-party skill folder fetched at a pinned commit and verified by file-tree hash
/// ([`tree_hash`]) before it is installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteSkill {
    pub name: &'static str,
    pub repo: &'static str,
    pub commit: &'static str,
    /// Folder inside the repository.
    pub subdir: &'static str,
    pub tree_sha256: &'static str,
    pub license: &'static str,
    /// What the skill does on your machine when used (shown before installing).
    pub runs: &'static str,
}

impl RemoteSkill {
    pub fn archive_url(&self) -> String {
        format!("https://codeload.github.com/{}/zip/{}", self.repo, self.commit)
    }
    pub fn web_url(&self) -> String {
        format!("https://github.com/{}/tree/{}/{}", self.repo, self.commit, self.subdir)
    }
}

pub static REMOTE_SKILLS: &[RemoteSkill] = &[
    RemoteSkill {
        name: "effekseer-vfx",
        repo: "kanaworksai-hue/effekseer-vfx-skill",
        commit: "b0eea1085f2e3e0fa0b5cc77c58c9a845f0bec96",
        subdir: "skills/effekseer-vfx",
        tree_sha256: "1c79e21c1164d97f54f37fba6aa10b6637c962805e8c3e506d153006092f2975",
        license: "MIT",
        runs: "Python recipes + shell/PowerShell scripts; its setup downloads EffekseerCore, a .NET runtime and the Effekseer Godot plugin (~250 MB into %USERPROFILE%\\.cache\\effekseer-vfx); renders filmstrips with Godot 4",
    },
    RemoteSkill {
        name: "vfx-review",
        repo: "kanaworksai-hue/effekseer-vfx-skill",
        commit: "b0eea1085f2e3e0fa0b5cc77c58c9a845f0bec96",
        subdir: "skills/vfx-review",
        tree_sha256: "72443f7522e4e101da758de16654f5e1bb9bbfffbd0e7e4682825fe1f83a2f54",
        license: "MIT",
        runs: "instructions only (scores rendered filmstrips)",
    },
    RemoteSkill {
        name: "pixelfx",
        repo: "patch-gg/pixelfx",
        commit: "5294518ce7c72e48b6100a744596e0acf57f2826",
        subdir: "skills/pixelfx",
        tree_sha256: "faa0710e375ff048dacfe68391366c9f114bf0bb5bd5c610773eb59ef03e6860",
        license: "MIT",
        runs: "Node.js tools from the pinned pixelfx copy (render/check/new effects); its \"publish on Patch\" section is overridden by the studio rules (nothing is published)",
    },
];

pub fn remote_skill(name: &str) -> Option<&'static RemoteSkill> {
    REMOTE_SKILLS.iter().find(|r| r.name == name)
}

/// A Unity package a capability needs, resolved for a given editor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackageReq {
    pub name: String,
    /// Version (`2.0.17`) or git URL with a pinned tag (`https://…git?path=…#tag`).
    pub spec: String,
    pub why: String,
}

#[derive(Debug)]
pub struct Capability {
    /// Stable id (`[capabilities.<id>]`).
    pub id: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub category: &'static str,
    /// Third-party package marked work-in-progress by its authors.
    pub experimental: bool,
    /// Turned on for New Game Projects.
    pub recommended: bool,
    /// Agents that get the skills.
    pub roles: &'static [Role],
    /// Skill folders (bundled in `studio-templates/skills/` or [`REMOTE_SKILLS`]).
    pub skills: &'static [&'static str],
    pub options: &'static [OptionSpec],
    /// Lower-case keywords in a task that make the skills mandatory for that turn.
    pub intents: &'static [&'static str],
    /// `true`: the skills are attached to every turn of the listed roles.
    pub always: bool,
    /// Routing rule written into GLOBAL_RULES.md.
    pub rule: &'static str,
    pub tools: &'static [ToolNeed],
    pub docs: &'static str,
}

const NAV_BACKENDS: &[&str] = &["unity_ai_navigation", "unirecast"];
const MESHOPT_MODES: &[&str] = &["cc", "c", "cz", "none"];
const TEXTURE_MODES: &[&str] = &["none", "ktx2"];

pub static CATALOG: &[Capability] = &[
    Capability {
        id: "recast",
        title: "Recast navigation (NavMesh, crowds)",
        summary: "Pathfinding without custom A*: Unity AI Navigation (Recast/Detour inside) or UniRecast (DotRecast C# port).",
        category: "Gameplay",
        experimental: false,
        recommended: true,
        roles: &[Role::UnitySystems, Role::QaTelemetry],
        skills: &["recast-navigation"],
        options: &[OptionSpec { key: "backend", label: "Backend", kind: OptionKind::Choice(NAV_BACKENDS), default: OptionDefault::Str("unity_ai_navigation") }],
        intents: &["navmesh", "nav mesh", "pathfind", "path find", "navigation", "crowd", "avoidance", "patrol", "chase", "follow the player", "enemy ai", "npc", "waypoint", "off-mesh", "agent movement"],
        always: false,
        rule: "Pathfinding, NavMesh, crowds/avoidance, patrol/chase AI → MUST use the `recast-navigation` skill (never hand-roll A*).",
        tools: &[],
        docs: "https://docs.unity3d.com/Packages/com.unity.ai.navigation@latest",
    },
    Capability {
        id: "effekseer",
        title: "Effekseer VFX",
        summary: "Particle/real-time VFX authored as code (brief → recipe → EffekseerCore build → filmstrip review) and played in Unity via EffekseerForUnity.",
        category: "VFX",
        experimental: false,
        recommended: false,
        roles: &[Role::UiDesign2d, Role::UnitySystems],
        skills: &["effekseer-vfx", "vfx-review", "effekseer-unity"],
        options: &[],
        intents: &["vfx", "particle", "effect", "explosion", "slash", "spell", "magic", "impact", "hit spark", "muzzle", "beam", "projectile fx", "aura", "trail", "efkefc", "effekseer"],
        always: false,
        rule: "Particle / real-time VFX (hits, slashes, spells, explosions, beams) → MUST use `effekseer-vfx` to author (workspace `_Staging/<idea-id>/vfx/`, pass `--project _Staging/<idea-id>/vfx`), then `vfx-review` for an independent score before submitting; Unity wiring → `effekseer-unity`.",
        tools: &[
            ToolNeed::PythonOrUv,
            ToolNeed::System(&GODOT),
            ToolNeed::SkillSetup {
                skill: "effekseer-vfx",
                windows_script: "scripts/setup.ps1",
                unix_script: "scripts/setup.sh",
                title: "EffekseerCore + .NET runtime (the skill's own setup, ~250 MB)",
            },
        ],
        docs: "https://github.com/kanaworksai-hue/effekseer-vfx-skill",
    },
    Capability {
        id: "meshoptimizer",
        title: "meshoptimizer / gltfpack",
        summary: "Smaller, faster meshes: .glb files are compressed with gltfpack on Accept & Import; Unity decodes them with glTFast + meshopt.decompress.",
        category: "3D",
        experimental: false,
        recommended: true,
        roles: &[Role::Modeling3d, Role::AnimationRigging],
        skills: &["meshoptimizer-gltfpack"],
        options: &[
            OptionSpec { key: "compression_mode", label: "Mesh compression on import", kind: OptionKind::Choice(MESHOPT_MODES), default: OptionDefault::Str("cc") },
            OptionSpec { key: "texture_compression", label: "Texture compression", kind: OptionKind::Choice(TEXTURE_MODES), default: OptionDefault::Str("none") },
        ],
        intents: &["glb", "gltf", "mesh", "model", "lod", "export", "decimat", "simplif", "optimi"],
        always: false,
        rule: "3D models: export **uncompressed** .glb (or .fbx); the studio runs gltfpack on Accept & Import. Use the `meshoptimizer-gltfpack` skill for simplification/LOD cleanup; never submit pre-compressed (-c/-cc/-cz/-tc) files — the gate cannot audit them.",
        tools: &[ToolNeed::Download(&GLTFPACK)],
        docs: "https://meshoptimizer.org/gltf/",
    },
    Capability {
        id: "ai-upscaler",
        title: "AI texture upscaler (Real-ESRGAN)",
        summary: "Upscale textures ×2/×3/×4 and clean up noisy or JPEG-blocky ones with Real-ESRGAN, locally on the GPU (Vulkan). Pixel art keeps its pixels (Scale2x/Scale3x, no AI), tileable textures stay tileable, transparency is kept. Materials tab → Upscale & clean up; agents use texture_upscale.",
        category: "2D",
        experimental: false,
        recommended: false,
        roles: &[Role::UiDesign2d, Role::Modeling3d],
        skills: &["texture-upscaling"],
        options: &[OptionSpec { key: "tile_size", label: "GPU tile size (0 = auto; lower it if the GPU runs out of memory)", kind: OptionKind::Int { min: 0, max: 1024 }, default: OptionDefault::Int(0) }],
        intents: &["upscale", "upscaling", "upres", "up-res", "super resolution", "super-resolution", "enhance texture", "denoise", "jpeg artifact", "jpeg artefact", "low-res texture", "blurry texture", "higher resolution"],
        always: false,
        rule: "Upscaling or cleaning up textures → texture_upscale per the `texture-upscaling` skill: pixel art uses mode pixel (nearest / scale2x / scale3x — never the AI model), photos and PBR maps mode ai (model general), painted art model anime; pass tileable:true for repeating textures; never upscale normal/height maps with the AI model (rebuild them from the upscaled albedo with material_from_textures).",
        tools: &[ToolNeed::Bundle(&REALESRGAN)],
        docs: "https://github.com/xinntao/Real-ESRGAN",
    },
    Capability {
        id: "pixelfx",
        title: "pixelfx (pixel-art VFX library)",
        summary: "patch-gg/pixelfx: 244 code-driven pixel effects (fire, magic, impacts, UI, weather…) rendered to frame-locked sprite sheets, palette-matched, sliced and animated in Unity.",
        category: "2D",
        experimental: false,
        recommended: false,
        roles: &[Role::UiDesign2d, Role::AnimationRigging],
        skills: &["pixelfx", "pixelfx-vfx"],
        options: &[OptionSpec { key: "default_fps", label: "Frame rate", kind: OptionKind::Int { min: 4, max: 60 }, default: OptionDefault::Int(12) }],
        intents: &["pixel", "pixel art", "8-bit", "16-bit", "retro", "sprite sheet", "flipbook", "frame animation", "vfx", "effect", "explosion", "spell", "pickup", "sparkle", "juice"],
        always: false,
        rule: "Pixel-art VFX / sprite animations → MUST use `pixelfx-vfx` (studio workflow) with the `pixelfx` library skill: search the 244 existing effects first, render with `--sheet --out _Staging/<idea-id>/sprites/pixelfx`, palette from the style bible, slice + `sprite-pixel` preset + unity_sprite_animation. NEVER run the upstream \"Publish it on Patch\" steps (no pch, no global npm installs, no curl|sh).",
        tools: &[
            ToolNeed::System(&NODE),
            ToolNeed::RemoteTree(&PIXELFX_LIB),
        ],
        docs: "https://github.com/patch-gg/pixelfx",
    },
    Capability {
        id: "jolt",
        title: "Jolt Physics",
        summary: "Jolt v5.3 bindings (Burst/Jobs friendly) for deterministic or high-body-count physics instead of PhysX. Work-in-progress package.",
        category: "Gameplay",
        experimental: true,
        recommended: false,
        roles: &[Role::UnitySystems, Role::QaTelemetry],
        skills: &["jolt-physics"],
        options: &[OptionSpec { key: "replace_physx_for_gameplay", label: "Use Jolt for gameplay physics", kind: OptionKind::Bool, default: OptionDefault::Bool(true) }],
        intents: &["physics", "rigidbody", "collision", "ragdoll", "destruction", "deterministic", "simulation", "jolt", "many bodies", "debris"],
        always: false,
        rule: "Physics simulation (rigid bodies, collisions, debris, determinism) → MUST use `jolt-physics` and follow `replace_physx_for_gameplay` in project.toml.",
        tools: &[],
        docs: "https://github.com/seep/JoltPhysicsUnity",
    },
    Capability {
        id: "aseprite",
        title: "Aseprite CLI",
        summary: "Headless `aseprite -b` exports (packed sheets + JSON, tags → clips). Built from the official source on this machine (personal-use EULA), or point it at your own Aseprite.exe.",
        category: "2D",
        experimental: false,
        recommended: false,
        roles: &[Role::UiDesign2d, Role::AnimationRigging],
        skills: &["aseprite-cli"],
        options: &[OptionSpec { key: "exe_path", label: "Aseprite.exe", kind: OptionKind::Path, default: OptionDefault::Str("") }],
        intents: &[".aseprite", ".ase", "aseprite", "sprite sheet", "pixel"],
        always: false,
        rule: ".aseprite/.ase sources → MUST export with the `aseprite-cli` skill (batch mode), then slice/animate with the bridge tools.",
        tools: &[ToolNeed::SourceBuild(&ASEPRITE_BUILD)],
        docs: "https://www.aseprite.org/docs/cli/",
    },
    Capability {
        id: "imagemagick",
        title: "ImageMagick",
        summary: "`magick` batch texture work: URP/HDRP mask-map channel packing, roughness→smoothness, normal-map Y flip, resizing.",
        category: "2D",
        experimental: false,
        recommended: false,
        roles: &[Role::Modeling3d, Role::UiDesign2d],
        skills: &["imagemagick-textures"],
        options: &[],
        intents: &["mask map", "maskmap", "channel pack", "roughness", "smoothness", "metallic", "normal map", "texture", "resize", "pbr"],
        always: false,
        rule: "Texture channel packing (URP/HDRP mask maps), roughness→smoothness, normal-map conversion → MUST use the `imagemagick-textures` skill.",
        tools: &[ToolNeed::System(&IMAGEMAGICK)],
        docs: "https://imagemagick.org/script/command-line-processing.php",
    },
    Capability {
        id: "unitask",
        title: "UniTask (async/await)",
        summary: "Zero-allocation async/await for Unity — cleaner loading flows and state machines than coroutines.",
        category: "Architecture",
        experimental: false,
        recommended: true,
        roles: &[Role::UnitySystems],
        skills: &["unitask-async"],
        options: &[],
        intents: &[],
        always: true,
        rule: "Async gameplay code (loading, timers, sequences) → use UniTask per the `unitask-async` skill; no `async void`, always pass a CancellationToken tied to the object's lifetime.",
        tools: &[],
        docs: "https://github.com/Cysharp/UniTask",
    },
    Capability {
        id: "vcontainer",
        title: "VContainer (dependency injection)",
        summary: "Fast DI for Unity: LifetimeScopes instead of singletons and FindObjectOfType.",
        category: "Architecture",
        experimental: false,
        recommended: false,
        roles: &[Role::UnitySystems],
        skills: &["vcontainer-di"],
        options: &[],
        intents: &[],
        always: true,
        rule: "Wiring systems together → register them in a VContainer LifetimeScope per the `vcontainer-di` skill; no new singletons or FindObjectOfType.",
        tools: &[],
        docs: "https://vcontainer.hadashikick.jp/",
    },
    Capability {
        id: "graphy",
        title: "Graphy (FPS / memory overlay)",
        summary: "Drop-in FPS, RAM and audio overlay for play-mode checks.",
        category: "QA",
        experimental: false,
        recommended: false,
        roles: &[Role::QaTelemetry],
        skills: &["graphy-profiler"],
        options: &[],
        intents: &[],
        always: true,
        rule: "Play-mode performance checks → show the Graphy overlay (`graphy-profiler` skill) in screenshots and keep unity_profiler_gate as the pass/fail number.",
        tools: &[],
        docs: "https://github.com/Tayx94/graphy",
    },
    Capability {
        id: "addressables",
        title: "Addressables (content loading)",
        summary: "Async content loading and bundles instead of Resources/ — keeps memory and build size under control.",
        category: "Architecture",
        experimental: false,
        recommended: false,
        roles: &[Role::UnitySystems],
        skills: &["addressables-content"],
        options: &[],
        intents: &["addressable", "load asset", "asset bundle", "dlc", "streaming", "level loading", "resources.load", "memory"],
        always: false,
        rule: "Loading content at runtime → Addressables per the `addressables-content` skill (no new Resources/ folders; release every handle).",
        tools: &[],
        docs: "https://docs.unity3d.com/Packages/com.unity.addressables@latest",
    },
    Capability {
        id: "netcode",
        title: "Multiplayer (Netcode for GameObjects)",
        summary: "Host/client multiplayer with Unity Netcode for GameObjects + Unity Transport, the multiplayer starter kit, Multiplayer Play Mode and latency presets. Local tests stay on 127.0.0.1.",
        category: "Gameplay",
        experimental: false,
        recommended: false,
        roles: &[Role::UnitySystems, Role::QaTelemetry],
        skills: &["netcode-gameobjects"],
        options: &[
            OptionSpec { key: "network_simulator", label: "Network Simulator (Multiplayer Tools: latency/loss presets)", kind: OptionKind::Bool, default: OptionDefault::Bool(false) },
            OptionSpec { key: "play_mode", label: "Multiplayer Play Mode (Unity 6: virtual players in the Editor)", kind: OptionKind::Bool, default: OptionDefault::Bool(true) },
        ],
        intents: &["multiplayer", "netcode", "networked", "network", "online", "co-op", "coop", "host", "client", "server", "rpc", "networkvariable", "lobby", "pvp", "lag", "latency"],
        always: false,
        rule: "Multiplayer/networked gameplay → Netcode for GameObjects per the `netcode-gameobjects` skill: start from the multiplayer starter kit, server-written NetworkVariables + validated RPCs, local tests on 127.0.0.1 only, run netcode_check before finishing.",
        tools: &[],
        docs: "https://docs.unity3d.com/Packages/com.unity.netcode.gameobjects@latest",
    },
    Capability {
        id: "ink",
        title: "ink (narrative & dialogue)",
        summary: "inkle's ink scripting for branching dialogue: .ink scripts, dialogue lints, stable line ids, voice lines and subtitles.",
        category: "Narrative",
        experimental: false,
        recommended: false,
        roles: &[Role::UiDesign2d, Role::UnitySystems, Role::AudioSound],
        skills: &["ink-narrative"],
        options: &[],
        intents: &["dialogue", "dialog", "conversation", "branching", "story", "narrative", "npc talk", "quest text", "cutscene script", "voice line", "subtitle", ".ink", "ink script"],
        always: false,
        rule: "Dialogue and story text → ink scripts under Assets/_Project/Narrative per the `ink-narrative` skill (#speaker / #id tags, dialogue_check clean); runtime code reads them through Ink.Runtime.Story.",
        tools: &[],
        docs: "https://github.com/inkle/ink-unity-integration",
    },
    Capability {
        id: "steam",
        title: "Steamworks (achievements, stats, cloud saves, Workshop)",
        summary: "Steamworks.NET 2025.165.0 + the `steam` starter kit: Achievements.Unlock / Stats.Add from Design/steam/achievements.toml, Steam Cloud saves, rich presence, Workshop mods (data-only loader). A test backend runs the game without Steam.",
        category: "Platform",
        experimental: false,
        recommended: false,
        roles: &[Role::UnitySystems, Role::QaTelemetry],
        skills: &["steamworks-net"],
        options: &[OptionSpec { key: "app_id", label: "Steam App ID (480 = Spacewar test app)", kind: OptionKind::Int { min: 0, max: 4_294_967_295 }, default: OptionDefault::Int(480) }],
        intents: &["steam", "steamworks", "achievement", "stats", "cloud save", "rich presence", "workshop", "mod support", "mods", "ugc"],
        always: false,
        rule: "Steam features (achievements, stats, cloud saves, rich presence, Workshop/mods) → MUST use the `steamworks-net` skill: the `steam` starter kit API with the generated SteamIds constants, definitions edited with steam_achievements; never call Steamworks.* directly from gameplay code.",
        tools: &[],
        docs: "https://steamworks.github.io/",
    },
];

pub fn capability(id: &str) -> Option<&'static Capability> {
    CATALOG.iter().find(|c| c.id == id)
}

// ------------------------------------------------------------------ packages

fn unity6(editor_version: Option<&str>) -> bool {
    editor_version.and_then(|v| v.split('.').next()?.parse::<u32>().ok()).map(|m| m >= 6000).unwrap_or(true)
}

/// Unity packages the enabled capabilities need for this editor. `bundled` are the versions
/// shipped inside the editor (`toolchain_manager::editor_bundled_packages`) — they win.
/// Registry pins were checked on packages.unity.com (Dec 2026); git packages are pinned to tags.
pub fn package_requirements(caps: &ProjectCapabilities, editor_version: Option<&str>, bundled: &BTreeMap<String, String>) -> Vec<PackageReq> {
    let u6 = unity6(editor_version);
    let reg = |name: &str, v6: &str, v22: &str, why: &str| PackageReq {
        name: name.into(),
        spec: bundled.get(name).cloned().unwrap_or_else(|| if u6 { v6 } else { v22 }.to_owned()),
        why: why.into(),
    };
    let git = |name: &str, url: &str, why: &str| PackageReq { name: name.into(), spec: url.into(), why: why.into() };
    let mut out = vec![];
    for c in caps.enabled() {
        let s = caps.settings(c.id);
        if !s.auto_install {
            continue;
        }
        match c.id {
            "recast" => match s.str_opt("backend").unwrap_or("unity_ai_navigation") {
                "unirecast" => out.push(git("com.ikpil.unirecast", "https://github.com/ikpil/UniRecast.git#2026.1.137", "UniRecast (DotRecast) navigation, MIT")),
                _ => out.push(reg("com.unity.ai.navigation", "2.0.17", "1.1.7", "Unity AI Navigation (NavMeshSurface, Recast/Detour)")),
            },
            "effekseer" => out.push(git(
                "org.effekseer.effekseerforunity",
                "https://github.com/effekseer/EffekseerForUnity_Release.git?path=Assets/Effekseer#1808",
                "EffekseerForUnity 1.80.8 runtime, MIT",
            )),
            "meshoptimizer" => {
                out.push(reg("com.unity.cloud.gltfast", "6.21.0", "6.18.0", "glTFast: imports .glb/.gltf"));
                out.push(reg("com.unity.meshopt.decompress", "0.3.0-exp.1", "0.2.0-exp.1", "decodes EXT_meshopt_compression (experimental package)"));
                if s.str_opt("texture_compression") == Some("ktx2") {
                    out.push(reg("com.unity.cloud.ktx", "3.8.0", "3.6.3", "KTX2/BasisU textures"));
                }
            }
            "jolt" => out.push(git("com.seep.jolt", JOLT_PIN, "Jolt Physics bindings 0.6.0 (work in progress), MIT")),
            "unitask" => out.push(git("com.cysharp.unitask", "https://github.com/Cysharp/UniTask.git?path=src/UniTask/Assets/Plugins/UniTask#2.5.11", "UniTask 2.5.11, MIT")),
            "vcontainer" => out.push(git("jp.hadashikick.vcontainer", "https://github.com/hadashiA/VContainer.git?path=VContainer/Assets/VContainer#1.19.0", "VContainer 1.19.0, MIT")),
            "graphy" => {
                // Graphy 4 uses UnityEngine.UI but does not declare uGUI in its manifest.
                // Install it first even when an existing project already has Graphy.
                out.push(reg("com.unity.ugui", "2.0.0", "1.0.0", "Unity UI for Graphy's text and image components"));
                out.push(git("com.tayx.graphy", "https://github.com/Tayx94/graphy.git#v4.0.0", "Graphy 4.0.0, MIT"));
            }
            "addressables" => out.push(reg("com.unity.addressables", "5.0.0", "1.29.0", "Addressables")),
            "netcode" => out.extend(crate::netcode::package_requirements(&s, editor_version, bundled)),
            // `upm` branch at the 2.0.0 tag (needs Unity 2022.3+); pinned by commit
            "ink" => out.push(git(
                "com.inkle.ink-unity-integration",
                "https://github.com/inkle/ink-unity-integration.git#73cc147969899710843f473fdb06cea0e4d50fed",
                "ink-unity-integration 2.0.0, MIT",
            )),
            // tag 2025.165.0 → commit ea51b029… (pinned by hash: tags can move)
            "steam" => out.push(git(
                "com.rlabrecque.steamworks.net",
                "https://github.com/rlabrecque/Steamworks.NET.git?path=/com.rlabrecque.steamworks.net#ea51b029a5dbcb47a99d3c1fac930b811672ed32",
                "Steamworks.NET 2025.165.0 (Steamworks SDK wrapper), MIT",
            )),
            _ => {}
        }
    }
    out
}

pub const JOLT_PIN: &str = "https://github.com/seep/JoltPhysicsUnity.git#v0.6.0";
pub const JOLT_ARCHIVE: &str = "com.seep.jolt-0.6.0-mags2.tgz";
pub(crate) const PREVIOUS_JOLT: &str = "file:com.seep.jolt-0.6.0-mags1.tgz";

// A custom rebuild can have the same name. The third archive was repacked
// with the same 769 entries as the shipped Apple Silicon package. Keep the
// original tarball for rollback and leave all other builds untouched.
pub(crate) fn shipped_jolt_v1(root: &Path) -> bool {
    let packages = root.join("Packages");
    let path = packages.join(PREVIOUS_JOLT.trim_start_matches("file:"));
    if packages.is_symlink() || path.is_symlink() || !path.is_file() || !path.metadata().is_ok_and(|m| m.len() < 64 << 20) {
        return false;
    }
    std::fs::read(path).is_ok_and(|data| matches!(hex(&Sha256::digest(data)).as_str(),
        "f02fd62140bec4e94f99d63eaba65b07ffae7ea85fd986dc22f0b90d315b7a12" |
        "4d36e8c65a3e9ceecb1104b775a27fd499e98814191ea36f82bdbe0e9b5ef4a6" |
        "bcd758224cb4dfbfbd08622a4516308f74a49a3407659f5c6e9c9c37e5a1c3c3"))
}

/// Only replace the specific unsupported package MAGS installed. Respect custom forks,
/// embedded packages, disabled auto-install and any other user-chosen version.
pub fn install_mac_jolt(root: &Path, archive: &Path, manifest: &str) -> Result<bool> {
    let mut json: serde_json::Value = serde_json::from_str(manifest)?;
    let deps = json.get_mut("dependencies").and_then(|v| v.as_object_mut()).context("missing dependencies")?;
    let local = format!("file:{JOLT_ARCHIVE}");
    let packages = root.join("Packages");
    if packages.is_symlink() || packages.join("com.seep.jolt").exists() { return Ok(false); }
    let path = packages.join("manifest.json");
    let target = packages.join(JOLT_ARCHIVE);
    let current = deps.get("com.seep.jolt").and_then(|v| v.as_str());
    let already_local = current == Some(local.as_str());
    if !already_local && current.is_some() && current != Some(JOLT_PIN)
        && !(current == Some(PREVIOUS_JOLT) && shipped_jolt_v1(root)) { return Ok(false); }
    if path.is_symlink() || target.is_symlink() { anyhow::bail!("Refusing to update a symlinked Jolt package or manifest"); }
    if already_local && target.is_file() { return Ok(false); }
    if !archive.is_file() { anyhow::bail!("This build is missing the Apple Silicon Jolt archive. Run tools/macos/bundle.sh on an ARM Mac."); }
    if target.exists() {
        if std::fs::read(&target)? != std::fs::read(archive)? { anyhow::bail!("A different copy of {JOLT_ARCHIVE} already exists"); }
    } else {
        let tmp = packages.join(format!(".{}.tmp", uuid::Uuid::new_v4()));
        std::fs::copy(archive, &tmp)?;
        let copied = std::fs::hard_link(&tmp, &target);
        let _ = std::fs::remove_file(tmp);
        copied?;
    }
    if !already_local {
        deps.insert("com.seep.jolt".into(), local.into());
        if std::fs::read_to_string(&path)? != manifest { anyhow::bail!("Unity manifest changed during Jolt setup. Sync again."); }
        let patched = serde_json::to_string_pretty(&json)? + "\n";
        crate::unity::atomic_write(&path, patched.as_bytes())?;
    }
    Ok(true)
}

/// Requirements missing from a manifest's `dependencies` (existing entries are never changed).
pub fn missing_packages(manifest_json: &str, reqs: &[PackageReq]) -> Result<Vec<PackageReq>> {
    let v: serde_json::Value = serde_json::from_str(manifest_json).context("Packages/manifest.json is not valid JSON")?;
    let deps = v.get("dependencies").and_then(|d| d.as_object()).context("manifest.json has no dependencies object")?;
    Ok(reqs.iter().filter(|r| !deps.contains_key(&r.name)).cloned().collect())
}

// ------------------------------------------------------------------ skills

/// Content hash of a skill folder: sorted relative paths, each `path \0 sha256(bytes)`.
/// The marker file is excluded. Matches the hash pinned in [`REMOTE_SKILLS`].
pub fn tree_hash(files: &[(String, Vec<u8>)]) -> String {
    let mut sorted: Vec<&(String, Vec<u8>)> = files.iter().filter(|(p, _)| p != MANAGED_MARKER).collect();
    sorted.sort_by(|a, b| a.0.cmp(&b.0));
    let mut h = Sha256::new();
    for (p, data) in sorted {
        h.update(p.as_bytes());
        h.update([0u8]);
        h.update(Sha256::digest(data));
    }
    hex(&h.finalize())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

pub fn read_tree(dir: &Path) -> Result<Vec<(String, Vec<u8>)>> {
    let mut out = vec![];
    for e in walkdir::WalkDir::new(dir).follow_links(false) {
        let e = e?;
        if e.file_type().is_file() {
            let rel = e.path().strip_prefix(dir)?.to_string_lossy().replace('\\', "/");
            out.push((rel, std::fs::read(e.path())?));
        }
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ManagedMarker {
    pub managed_by: String,
    pub capability: String,
    /// `bundled` or `<repo>@<commit>`.
    pub source: String,
    pub tree_sha256: String,
}

pub fn skills_root(root: &Path) -> PathBuf {
    root.join(SKILLS_DIR)
}

/// Machine-wide skill store (`%LOCALAPPDATA%\gamedev-studio\skills`): every skill version is
/// stored **once** and shared by all projects; a project only switches skills on or off.
/// Layout: `<store>/<name>-<content hash prefix>/<name>/SKILL.md` — the outer folder is the
/// skill root handed to Codex (`skills/extraRoots/set`).
pub fn skill_store() -> PathBuf {
    crate::config::studio_data_dir().map(|d| d.join("skills")).unwrap_or_else(|| std::env::temp_dir().join("gamedev-studio-skills"))
}

fn read_marker(dir: &Path) -> Option<ManagedMarker> {
    serde_json::from_str(&std::fs::read_to_string(dir.join(MANAGED_MARKER)).ok()?).ok()
}

fn bundled_files(name: &str) -> Option<Vec<(String, Vec<u8>)>> {
    studio_templates::bundled_skill(name).map(|b| b.files().into_iter().map(|(p, d)| (p, d.to_vec())).collect())
}

/// Content hash of the version a project should use (bundled: embedded files; remote: the pin).
fn wanted_hash(name: &str) -> Option<String> {
    match remote_skill(name) {
        Some(r) => Some(r.tree_sha256.to_owned()),
        None => bundled_files(name).map(|f| tree_hash(&f)),
    }
}

/// Skill root in the store for the wanted version (may not exist yet).
pub fn store_root(store: &Path, name: &str) -> Option<PathBuf> {
    wanted_hash(name).map(|h| store.join(format!("{name}-{}", &h[..12])))
}

/// `true` when the wanted version is in the store and intact.
pub fn store_has(store: &Path, name: &str) -> bool {
    let (Some(r), Some(h)) = (store_root(store, name), wanted_hash(name)) else { return false };
    let dir = r.join(name);
    read_marker(&dir).is_some_and(|m| m.tree_sha256 == h) && read_tree(&dir).map(|f| tree_hash(&f) == h).unwrap_or(false)
}

/// Write a skill folder atomically (staging dir + rename) into `<parent>/<name>` with its marker.
fn write_skill_dir(parent: &Path, name: &str, capability: &str, source: &str, files: &[(String, Vec<u8>)]) -> Result<()> {
    anyhow::ensure!(is_safe_name(name), "bad skill name `{name}`");
    std::fs::create_dir_all(parent)?;
    let stage = parent.join(format!(".{name}.staging"));
    let _ = std::fs::remove_dir_all(&stage);
    for (rel, data) in files {
        anyhow::ensure!(
            !rel.is_empty() && Path::new(rel).components().all(|c| matches!(c, std::path::Component::Normal(_))),
            "unsafe path `{rel}` in skill {name}"
        );
        let p = stage.join(rel);
        std::fs::create_dir_all(p.parent().unwrap())?;
        std::fs::write(&p, data)?;
    }
    let marker = ManagedMarker { managed_by: "gamedev-studio".into(), capability: capability.into(), source: source.into(), tree_sha256: tree_hash(files) };
    std::fs::write(stage.join(MANAGED_MARKER), serde_json::to_vec_pretty(&marker)?)?;
    let dest = parent.join(name);
    if dest.exists() {
        std::fs::remove_dir_all(&dest).with_context(|| format!("replacing {}", dest.display()))?;
    }
    std::fs::rename(&stage, &dest)?;
    Ok(())
}

fn is_safe_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 64 && n.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

#[derive(Debug, Default, Clone, PartialEq, Serialize)]
pub struct SkillSyncReport {
    /// Added to the machine-wide store (first use on this machine, or a new version).
    pub stored: Vec<String>,
    /// Already in the store — just switched on for this project.
    pub reused: Vec<String>,
    /// Old per-project copies the studio made, removed now that the store is shared.
    pub removed: Vec<String>,
    /// A per-project copy someone edited — kept and used for this project instead of the store.
    pub kept_modified: Vec<String>,
    /// Third-party skills that still need the (one-time, machine-wide) download.
    pub needs_download: Vec<String>,
    /// Enabled skills with no bundled source (should not happen in release builds).
    pub missing_source: Vec<String>,
}

/// Skills the enabled capabilities need, with their capability id.
pub fn desired_skills(caps: &ProjectCapabilities) -> BTreeMap<&'static str, &'static str> {
    let mut m = BTreeMap::new();
    for c in caps.enabled() {
        for s in c.skills {
            m.entry(*s).or_insert(c.id);
        }
    }
    m
}

/// A project-local skill folder that overrides the store: the user's own folder (no studio
/// marker), or a studio copy someone edited.
fn project_override(root: &Path, name: &str) -> Option<PathBuf> {
    let dir = skills_root(root).join(name);
    if !dir.join("SKILL.md").is_file() {
        return None;
    }
    match read_marker(&dir) {
        None => Some(dir),
        Some(m) => (read_tree(&dir).map(|f| tree_hash(&f)).ok()? != m.tree_sha256).then_some(dir),
    }
}

/// Offline part of the sync. Bundled skills are put into the machine-wide store once (shared
/// by every project); third-party skills not yet in the store are reported for download.
/// Per-project copies made by older versions are removed when unmodified. Folders the studio
/// did not create, and edited ones, are never touched.
pub fn sync_skills(root: &Path, store: &Path, caps: &ProjectCapabilities) -> Result<SkillSyncReport> {
    let mut rep = SkillSyncReport::default();
    // migrate: drop unmodified per-project copies (enabled or not) — the store serves them now
    if let Ok(rd) = std::fs::read_dir(skills_root(root)) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || !e.path().is_dir() {
                continue;
            }
            let Some(marker) = read_marker(&e.path()) else { continue };
            if tree_hash(&read_tree(&e.path())?) == marker.tree_sha256 {
                std::fs::remove_dir_all(e.path())?;
                rep.removed.push(name);
            } else {
                rep.kept_modified.push(name);
            }
        }
    }
    for (name, cap) in desired_skills(caps) {
        if store_has(store, name) {
            rep.reused.push(name.into());
            continue;
        }
        if remote_skill(name).is_some() {
            rep.needs_download.push(name.into());
            continue;
        }
        let Some(files) = bundled_files(name) else {
            rep.missing_source.push(name.into());
            continue;
        };
        write_skill_dir(&store_root(store, name).unwrap(), name, cap, "bundled", &files)?;
        rep.stored.push(name.into());
    }
    Ok(rep)
}

/// Verify a downloaded third-party skill and put it into the machine-wide store.
pub fn install_remote_skill(store: &Path, skill: &RemoteSkill, capability: &str, files: Vec<(String, Vec<u8>)>) -> Result<()> {
    let got = tree_hash(&files);
    anyhow::ensure!(
        got == skill.tree_sha256,
        "{} from {}@{} does not match the pinned content hash (got {got}, expected {}) — not installed",
        skill.name,
        skill.repo,
        &skill.commit[..10],
        skill.tree_sha256
    );
    let parent = store.join(format!("{}-{}", skill.name, &skill.tree_sha256[..12]));
    write_skill_dir(&parent, skill.name, capability, &format!("{}@{}", skill.repo, skill.commit), &files)
}

/// `SKILL.md` a project uses for `name`: its own override, else the shared store copy.
pub fn skill_md(root: &Path, store: &Path, name: &str) -> Option<PathBuf> {
    if let Some(d) = project_override(root, name) {
        return Some(d.join("SKILL.md"));
    }
    store_has(store, name).then(|| store_root(store, name).unwrap().join(name).join("SKILL.md"))
}

/// Skill roots to give Codex (`skills/extraRoots/set`) for this project: the store root of every
/// enabled skill (no override) plus the project's own `.agents/skills` when it exists.
pub fn skill_roots(root: &Path, store: &Path, caps: &ProjectCapabilities) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = desired_skills(caps)
        .into_keys()
        .filter(|n| project_override(root, n).is_none() && store_has(store, n))
        .filter_map(|n| store_root(store, n))
        .collect();
    let local = skills_root(root);
    if local.is_dir() {
        out.push(local);
    }
    out
}

// ------------------------------------------------------------------ routing

/// Skills that MUST be loaded for a turn of `role` working on `task_text` (installed ones only).
pub fn required_skills(root: &Path, store: &Path, caps: &ProjectCapabilities, role: Role, task_text: &str) -> Vec<(String, PathBuf)> {
    let text = format!(" {} ", task_text.to_lowercase());
    let mut out: Vec<(String, PathBuf)> = vec![];
    for c in caps.enabled() {
        if !c.roles.contains(&role) {
            continue;
        }
        if !(c.always || c.intents.iter().any(|k| text.contains(k))) {
            continue;
        }
        for s in skills_for_role(c, role) {
            if out.iter().any(|(n, _)| n == s) {
                continue;
            }
            if let Some(p) = skill_md(root, store, s) {
                out.push((s.to_string(), p));
            }
        }
    }
    out
}

/// Which of a capability's skills a role uses (authoring vs. wiring split for Effekseer).
fn skills_for_role(c: &Capability, role: Role) -> Vec<&'static str> {
    match (c.id, role) {
        ("effekseer", Role::UnitySystems) => vec!["effekseer-unity"],
        ("effekseer", _) => vec!["effekseer-vfx", "vfx-review"],
        _ => c.skills.to_vec(),
    }
}

/// The generated `## Active Project Capabilities` block.
pub fn rules_block(caps: &ProjectCapabilities) -> String {
    let mut s = format!("{RULES_START}\n## Active Project Capabilities\n\n");
    let on = caps.enabled();
    if on.is_empty() {
        s += "None enabled. (Settings → Capabilities & Skills.)\n";
    } else {
        s += "The skills are attached to your turn (and listed in your skills). When a task matches a row, loading and following that skill is MANDATORY.\n\n| Capability | Agents | Rule |\n|---|---|---|\n";
        for c in &on {
            let set = caps.settings(c.id);
            let mut rule = c.rule.to_owned();
            match c.id {
                "recast" => rule += &format!(" Backend: `{}`.", set.str_opt("backend").unwrap_or("unity_ai_navigation")),
                "meshoptimizer" => rule += &format!(" Import compression: `{}`.", set.str_opt("compression_mode").unwrap_or("cc")),
                "pixelfx" => rule += &format!(" Frame rate: {} fps.", set.int_opt("default_fps").unwrap_or(12)),
                "jolt" => {
                    rule += if set.bool_opt("replace_physx_for_gameplay").unwrap_or(true) { " Gameplay physics uses Jolt." } else { " PhysX stays the default; Jolt only where asked." }
                }
                _ => {}
            }
            let roles: Vec<&str> = c.roles.iter().map(|r| r.dir()).collect();
            s += &format!("| {}{} | {} | {} |\n", c.title, if c.experimental { " (experimental)" } else { "" }, roles.join(", "), rule.replace('|', "\\|"));
        }
    }
    s += &format!("{RULES_END}\n");
    s
}

/// Developer instructions with the **live** capabilities block: agents read GLOBAL_RULES.md from
/// their worktree (the last commit), so a stale or missing block is replaced by the current one.
pub fn with_live_rules(instructions: &str, caps: &ProjectCapabilities) -> String {
    let stripped = match (instructions.find(RULES_START), instructions.find(RULES_END)) {
        (Some(a), Some(b)) if b > a => format!("{}{}", &instructions[..a], &instructions[b + RULES_END.len()..]),
        _ => instructions.to_owned(),
    };
    if caps.enabled().is_empty() {
        return stripped;
    }
    format!("{}\n\n{}", stripped.trim_end(), rules_block(caps))
}

/// Replace (or append) the generated block in GLOBAL_RULES.md. Returns `true` if it changed.
pub fn write_rules_block(root: &Path, caps: &ProjectCapabilities) -> Result<bool> {
    let p = root.join(".gamedev-agent/GLOBAL_RULES.md");
    let Ok(text) = std::fs::read_to_string(&p) else { return Ok(false) };
    let block = rules_block(caps);
    let new = match (text.find(RULES_START), text.find(RULES_END)) {
        (Some(a), Some(b)) if b > a => format!("{}{}{}", &text[..a], block, text[b + RULES_END.len()..].trim_start_matches('\n')),
        _ => format!("{}\n\n{block}", text.trim_end()),
    };
    if new == text {
        return Ok(false);
    }
    crate::unity::atomic_write(&p, new.as_bytes())?;
    Ok(true)
}

/// Directory where pinned downloads are installed (`%LOCALAPPDATA%\gamedev-studio\bin`).
pub fn tools_bin_dir() -> Option<PathBuf> {
    crate::config::studio_data_dir().map(|d| d.join("bin"))
}

/// gltfpack arguments for import-time compression (`compression_mode` / `texture_compression`).
/// `-kn -km` keep named nodes and materials so prefab wiring by name survives.
pub fn gltfpack_args(input: &Path, output: &Path, mode: &str, textures: &str) -> Vec<String> {
    let mut a = vec!["-i".to_string(), input.to_string_lossy().into_owned(), "-o".into(), output.to_string_lossy().into_owned(), "-kn".into(), "-km".into()];
    match mode {
        "c" => a.push("-c".into()),
        "cz" => a.push("-cz".into()),
        "none" => {}
        _ => a.push("-cc".into()),
    }
    if textures == "ktx2" {
        a.push("-tc".into());
    }
    a
}

/// The gltfpack executable: the pinned download, else `gltfpack` on PATH.
pub fn gltfpack_exe() -> Option<PathBuf> {
    let pinned = GLTFPACK.host().and_then(|d| tools_bin_dir().map(|b| b.join(d.exe))).filter(|p| p.is_file());
    pinned.or_else(|| which_on_path(if cfg!(windows) { "gltfpack.exe" } else { "gltfpack" }))
}

fn which_on_path(exe: &str) -> Option<PathBuf> {
    std::env::split_paths(&std::env::var_os("PATH")?).map(|d| d.join(exe)).find(|p| p.is_file())
}

/// Compress an imported `.glb`/`.gltf` in place (atomic replace). Returns (bytes before, after).
pub async fn compress_imported_mesh(path: &Path, settings: &CapabilitySettings) -> Result<(u64, u64)> {
    let exe = gltfpack_exe().context("gltfpack is not installed (Settings → Capabilities → meshoptimizer → Install)")?;
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("glb");
    let tmp = path.with_extension(format!("gltfpack.{ext}"));
    let before = std::fs::metadata(path)?.len();
    let args = gltfpack_args(path, &tmp, settings.str_opt("compression_mode").unwrap_or("cc"), settings.str_opt("texture_compression").unwrap_or("none"));
    let out = tokio::time::timeout(std::time::Duration::from_secs(300), studio_proc::tokio_command(&exe).args(&args).output())
        .await
        .context("gltfpack timed out")??;
    if !out.status.success() || !tmp.is_file() {
        let _ = std::fs::remove_file(&tmp);
        anyhow::bail!("gltfpack failed: {}", String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or_default());
    }
    let after = std::fs::metadata(&tmp)?.len();
    std::fs::rename(&tmp, path)?;
    Ok((before, after))
}

/// Where [`RemoteTree`]s are installed (`%LOCALAPPDATA%\gamedev-studio\tools`).
pub fn tools_dir() -> Option<PathBuf> {
    crate::config::studio_data_dir().map(|d| d.join("tools"))
}

/// Where [`SourceBuild`]s are cloned and compiled (`%LOCALAPPDATA%\gamedev-studio\build`).
pub fn build_dir() -> Option<PathBuf> {
    crate::config::studio_data_dir().map(|d| d.join("build"))
}

pub fn remote_tree_dir(t: &RemoteTree) -> Option<PathBuf> {
    tools_dir().map(|d| d.join(t.dir_name()))
}

pub fn source_build_exe(b: &SourceBuild) -> Option<PathBuf> {
    build_dir().map(|d| d.join(format!("{}-{}", b.name, b.tag)).join(if cfg!(windows) { b.exe } else { b.exe_unix }))
}

/// Extra environment for `codex app-server` (and therefore every agent shell) from the
/// enabled capabilities: `PATH` prefixes (studio bin dir, tool folders) and tool homes such
/// as `PIXELFX_HOME`. `known_exes` are resolved tool paths (from detection) whose folders are
/// prepended so freshly winget-installed tools work without restarting the app.
pub fn agent_env(caps: &ProjectCapabilities, known_exes: &[PathBuf]) -> (Vec<PathBuf>, Vec<(String, String)>) {
    let mut path: Vec<PathBuf> = vec![];
    let mut vars = vec![];
    if let Some(b) = tools_bin_dir() {
        path.push(b);
    }
    for c in caps.enabled() {
        for t in c.tools {
            match t {
                ToolNeed::RemoteTree(rt) => {
                    if let Some(d) = remote_tree_dir(rt) {
                        vars.push((rt.env.to_owned(), d.to_string_lossy().into_owned()));
                    }
                }
                ToolNeed::SourceBuild(b) => {
                    let exe = caps.settings(c.id).str_opt(b.option).map(PathBuf::from).or_else(|| source_build_exe(b));
                    if let Some(dir) = exe.as_deref().and_then(Path::parent) {
                        path.push(dir.to_path_buf());
                    }
                }
                ToolNeed::Bundle(b) => {
                    if let Some(d) = bundle_dir(b) {
                        vars.push((b.env.to_owned(), d.to_string_lossy().into_owned()));
                        path.push(d);
                    }
                }
                _ => {}
            }
        }
    }
    for e in known_exes {
        if let Some(d) = e.parent() {
            if !path.iter().any(|p| p == d) {
                path.push(d.to_path_buf());
            }
        }
    }
    (path, vars)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    fn project() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join(".gamedev-agent")).unwrap();
        std::fs::write(t.path().join(".gamedev-agent/GLOBAL_RULES.md"), "# Rules\n\nkeep me\n").unwrap();
        t
    }

    #[test]
    fn project_toml_round_trip_and_aliases() {
        let t = project();
        let text = "[capabilities.recast]\nenabled = true\nauto_install_upm = true\nbackend = \"unirecast\"\n\n[capabilities.pixelfx]\nenabled = false\nexe_path = \"\"\ndefault_fps = 12\n\n[capabilities.nope]\nenabled = true\n";
        std::fs::write(t.path().join(PROJECT_TOML), text).unwrap();
        let c = ProjectCapabilities::load(t.path()).unwrap();
        assert!(c.is_enabled("recast") && !c.is_enabled("pixelfx") && !c.capabilities.contains_key("nope"));
        assert_eq!(c.settings("recast").str_opt("backend"), Some("unirecast"));
        c.save(t.path()).unwrap();
        let again = ProjectCapabilities::load(t.path()).unwrap();
        assert_eq!(again.settings("recast").str_opt("backend"), Some("unirecast"));
        assert_eq!(again.capabilities.len(), CATALOG.len(), "every catalog entry is written");
        let mut bad = again.clone();
        bad.set_option("recast", "backend", toml::Value::String("astar".into()));
        assert!(bad.validate().is_err());
        bad.set_option("recast", "backend", toml::Value::String("unity_ai_navigation".into()));
        bad.set_option("pixelfx", "default_fps", toml::Value::Integer(500));
        assert!(bad.validate().is_err());
        assert!(ProjectCapabilities::load(tempfile::tempdir().unwrap().path()).unwrap().enabled().is_empty());
    }

    #[test]
    fn other_tables_survive_a_save() {
        let t = project();
        let text = "[capabilities.recast]\nenabled = true\n\n[budget]\ndaily_cap = 2000000\ncount_cached_input = true\n\n[some.nested]\nx = [1, 2]\n";
        std::fs::write(t.path().join(PROJECT_TOML), text).unwrap();
        let mut c = ProjectCapabilities::load(t.path()).unwrap();
        c.set_enabled("jolt", true);
        c.save(t.path()).unwrap();
        let written = std::fs::read_to_string(t.path().join(PROJECT_TOML)).unwrap();
        let again = ProjectCapabilities::load(t.path()).unwrap();
        assert!(again.is_enabled("recast") && again.is_enabled("jolt"));
        assert_eq!(again.other, c.other);
        let ov = crate::budget::parse_override(&written).unwrap().expect("[budget] kept");
        assert_eq!((ov.daily_cap, ov.count_cached_input), (Some(2_000_000), Some(true)));
        let table: toml::Table = toml::from_str(&written).unwrap();
        assert_eq!(table["some"]["nested"]["x"].as_array().map(|a| a.len()), Some(2));
    }

    #[test]
    fn mac_jolt_migrates_only_the_default_pin_and_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let path = root.join("Packages/manifest.json");
        std::fs::create_dir(root.join("Packages")).unwrap();
        let archive = root.join("package.tgz");
        std::fs::write(&archive, "build").unwrap();
        let custom = root.join("Packages").join(PREVIOUS_JOLT.trim_start_matches("file:"));
        std::fs::write(&custom, "custom rebuild").unwrap();
        for spec in ["file:custom", PREVIOUS_JOLT, JOLT_PIN] {
            let before = serde_json::json!({"dependencies":{"com.seep.jolt":spec,"other":"1"}}).to_string();
            std::fs::write(&path, &before).unwrap();
            assert_eq!(install_mac_jolt(root, &archive, &before).unwrap(), spec == JOLT_PIN);
            let after = std::fs::read_to_string(&path).unwrap();
            if spec == JOLT_PIN {
                assert!(after.contains(JOLT_ARCHIVE));
                assert_eq!(std::fs::read(root.join("Packages").join(JOLT_ARCHIVE)).unwrap(), b"build");
            } else { assert_eq!(after, before); }
            assert!(!install_mac_jolt(root, &archive, &after).unwrap());
        }
    }

    #[test]
    fn graphy_repairs_missing_ui_without_repinning_packages() {
        let mut c = ProjectCapabilities::default();
        c.set_enabled("graphy", true);
        let bundled = [("com.unity.ugui".to_owned(), "2.5.0".to_owned())].into();
        let reqs = package_requirements(&c, Some("6000.5.10f1"), &bundled);
        let missing = missing_packages(r#"{"dependencies":{"com.tayx.graphy":"file:local"}}"#, &reqs).unwrap();
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].name, "com.unity.ugui");
        assert_eq!(missing[0].spec, "2.5.0");
        assert_eq!(package_requirements(&c, Some("2022.3.62f3"), &BTreeMap::new())[0].spec, "1.0.0");
        assert!(missing_packages(r#"{"dependencies":{"com.tayx.graphy":"custom","com.unity.ugui":"2.0.0"}}"#, &reqs).unwrap().is_empty());
    }

    #[test]
    fn packages_follow_backend_and_editor() {
        let mut c = ProjectCapabilities::default();
        for id in ["recast", "meshoptimizer", "jolt", "unitask"] {
            c.set_enabled(id, true);
        }
        let bundled: BTreeMap<String, String> = [("com.unity.ai.navigation".to_string(), "2.0.18".to_string())].into();
        let r = package_requirements(&c, Some("6000.7.0f1"), &bundled);
        let get = |r: &[PackageReq], n: &str| r.iter().find(|p| p.name == n).map(|p| p.spec.clone());
        assert_eq!(get(&r, "com.unity.ai.navigation").as_deref(), Some("2.0.18"), "editor-bundled wins");
        assert_eq!(get(&r, "com.unity.cloud.gltfast").as_deref(), Some("6.21.0"));
        assert!(get(&r, "com.seep.jolt").unwrap().ends_with("#v0.6.0"));
        assert!(get(&r, "com.cysharp.unitask").unwrap().contains("?path=src/UniTask/Assets/Plugins/UniTask#2.5.11"));
        let old = package_requirements(&c, Some("2022.3.62f3"), &BTreeMap::new());
        assert_eq!(get(&old, "com.unity.ai.navigation").as_deref(), Some("1.1.7"));
        assert_eq!(get(&old, "com.unity.meshopt.decompress").as_deref(), Some("0.2.0-exp.1"));
        c.set_option("recast", "backend", toml::Value::String("unirecast".into()));
        let r = package_requirements(&c, Some("6000.7.0f1"), &bundled);
        assert!(get(&r, "com.unity.ai.navigation").is_none() && get(&r, "com.ikpil.unirecast").is_some());
        let m = "{\"dependencies\":{\"com.cysharp.unitask\":\"file:../local\"}}";
        let missing = missing_packages(m, &r).unwrap();
        assert!(!missing.iter().any(|p| p.name == "com.cysharp.unitask"), "never touches an existing entry");
        let mut c2 = c.clone();
        let mut s = c2.settings("jolt");
        s.auto_install = false;
        c2.capabilities.insert("jolt".into(), s);
        assert!(get(&package_requirements(&c2, None, &bundled), "com.seep.jolt").is_none(), "auto_install = false");
    }

    #[test]
    fn rules_block_is_regenerated_in_place() {
        let t = project();
        let mut c = ProjectCapabilities::default();
        c.set_enabled("meshoptimizer", true);
        assert!(write_rules_block(t.path(), &c).unwrap());
        let text = std::fs::read_to_string(t.path().join(".gamedev-agent/GLOBAL_RULES.md")).unwrap();
        assert!(text.starts_with("# Rules\n\nkeep me\n") && text.contains("meshoptimizer-gltfpack") && text.contains("Import compression: `cc`"));
        assert!(!write_rules_block(t.path(), &c).unwrap(), "idempotent");
        c.set_enabled("meshoptimizer", false);
        c.set_enabled("jolt", true);
        write_rules_block(t.path(), &c).unwrap();
        let text = std::fs::read_to_string(t.path().join(".gamedev-agent/GLOBAL_RULES.md")).unwrap();
        assert_eq!(text.matches(RULES_START).count(), 1);
        assert!(!text.contains("meshoptimizer-gltfpack") && text.contains("Jolt Physics (experimental)"));
    }

    #[test]
    fn skills_are_stored_once_and_shared_across_projects() {
        let store = tempfile::tempdir().unwrap();
        let (p1, p2) = (project(), project());
        let mut c = ProjectCapabilities::default();
        c.set_enabled("unitask", true);
        let r1 = sync_skills(p1.path(), store.path(), &c).unwrap();
        assert_eq!(r1.stored, vec!["unitask-async".to_string()], "first project stores it");
        let r2 = sync_skills(p2.path(), store.path(), &c).unwrap();
        assert!(r2.stored.is_empty() && r2.reused == vec!["unitask-async".to_string()], "second project reuses it: {r2:?}");
        assert!(!skills_root(p1.path()).join("unitask-async").exists() && !skills_root(p2.path()).join("unitask-async").exists(), "no per-project copies");
        let md = skill_md(p2.path(), store.path(), "unitask-async").unwrap();
        assert!(md.starts_with(store.path()));
        assert_eq!(skill_roots(p2.path(), store.path(), &c), vec![md.parent().unwrap().parent().unwrap().to_path_buf()]);
        // disabled in one project: gone from its roots, still in the store for the others
        let off = ProjectCapabilities::default();
        assert!(skill_roots(p1.path(), store.path(), &off).is_empty());
        assert!(skill_md(p2.path(), store.path(), "unitask-async").is_some());
        assert!(required_skills(p1.path(), store.path(), &off, Role::UnitySystems, "load async").is_empty());
        assert_eq!(required_skills(p2.path(), store.path(), &c, Role::UnitySystems, "anything").len(), 1, "always-on skill");
    }

    #[test]
    fn project_overrides_and_legacy_copies() {
        let store = tempfile::tempdir().unwrap();
        let t = project();
        let mut c = ProjectCapabilities::default();
        c.set_enabled("unitask", true);
        // a legacy unmodified studio copy is migrated away; an edited one is kept and wins
        let files = bundled_files("unitask-async").unwrap();
        write_skill_dir(&skills_root(t.path()), "unitask-async", "unitask", "bundled", &files).unwrap();
        write_skill_dir(&skills_root(t.path()), "vcontainer-di", "vcontainer", "bundled", &bundled_files("vcontainer-di").unwrap()).unwrap();
        std::fs::write(skills_root(t.path()).join("vcontainer-di/SKILL.md"), "---\nname: vcontainer-di\ndescription: my own edited version of this skill\n---\n").unwrap();
        let r = sync_skills(t.path(), store.path(), &c).unwrap();
        assert!(r.removed.contains(&"unitask-async".to_string()) && r.kept_modified.contains(&"vcontainer-di".to_string()), "{r:?}");
        c.set_enabled("vcontainer", true);
        assert!(skill_md(t.path(), store.path(), "vcontainer-di").unwrap().starts_with(t.path()), "edited project copy overrides the store");
        // the user's own skills are never touched and are offered to Codex
        std::fs::create_dir_all(skills_root(t.path()).join("my-own-skill")).unwrap();
        std::fs::write(skills_root(t.path()).join("my-own-skill/SKILL.md"), "x").unwrap();
        sync_skills(t.path(), store.path(), &ProjectCapabilities::default()).unwrap();
        assert!(skills_root(t.path()).join("my-own-skill/SKILL.md").exists());
        assert!(skill_roots(t.path(), store.path(), &c).contains(&skills_root(t.path())));
    }

    #[test]
    fn remote_skills_are_verified_and_routed() {
        let store = tempfile::tempdir().unwrap();
        let t = project();
        let mut c = ProjectCapabilities::default();
        c.set_enabled("effekseer", true);
        let r = sync_skills(t.path(), store.path(), &c).unwrap();
        assert!(r.needs_download.contains(&"effekseer-vfx".to_string()) && r.needs_download.contains(&"vfx-review".to_string()));
        let skill = remote_skill("vfx-review").unwrap();
        let fake = vec![("SKILL.md".to_string(), b"---\nname: vfx-review\ndescription: tampered\n---\n".to_vec())];
        assert!(install_remote_skill(store.path(), skill, "effekseer", fake.clone()).is_err(), "hash mismatch is refused");
        assert!(!store_has(store.path(), "vfx-review"));
        let req = required_skills(t.path(), store.path(), &c, Role::UiDesign2d, "Create a fire slash VFX for the sword");
        assert!(req.iter().all(|(n, _)| n != "vfx-review"), "not installed → not attached");
        assert!(required_skills(t.path(), store.path(), &c, Role::AudioSound, "fire slash vfx").is_empty(), "other roles unaffected");
        assert!(required_skills(t.path(), store.path(), &c, Role::UiDesign2d, "make a pause menu").iter().all(|(n, _)| n != "effekseer-vfx"), "no intent, no skill");
    }

    #[test]
    fn tree_hash_matches_toolchain_manager_vector() {
        let files = vec![("b/x.txt".to_string(), b"y".to_vec()), ("SKILL.md".to_string(), b"x".to_vec())];
        assert_eq!(tree_hash(&files), "4e69cae5a2b9ee0e13770124036fe0bd21b252e935ceb7d11b179b2081613561");
        let mut with_marker = files.clone();
        with_marker.push((MANAGED_MARKER.to_string(), b"{}".to_vec()));
        assert_eq!(tree_hash(&with_marker), "4e69cae5a2b9ee0e13770124036fe0bd21b252e935ceb7d11b179b2081613561", "marker is excluded");
    }

    #[test]
    fn gltfpack_flags() {
        let a = gltfpack_args(Path::new("in.glb"), Path::new("out.glb"), "cc", "none");
        assert_eq!(a, ["-i", "in.glb", "-o", "out.glb", "-kn", "-km", "-cc"]);
        assert!(gltfpack_args(Path::new("a"), Path::new("b"), "cz", "ktx2").ends_with(&["-cz".to_string(), "-tc".to_string()]));
        assert!(!gltfpack_args(Path::new("a"), Path::new("b"), "none", "none").iter().any(|x| x.starts_with("-c")));
    }

    #[test]
    fn live_rules_replace_stale_blocks() {
        let mut c = ProjectCapabilities::default();
        let stale = format!("rules\n{RULES_START}\nold stuff\n{RULES_END}\nmore");
        assert_eq!(with_live_rules(&stale, &c), "rules\n\nmore");
        c.set_enabled("unitask", true);
        let live = with_live_rules(&stale, &c);
        assert!(!live.contains("old stuff") && live.contains("unitask-async") && live.matches(RULES_START).count() == 1);
    }

    #[test]
    fn catalog_is_consistent() {
        let ids: BTreeSet<&str> = CATALOG.iter().map(|c| c.id).collect();
        assert_eq!(ids.len(), CATALOG.len());
        for c in CATALOG {
            assert!(!c.skills.is_empty() && !c.roles.is_empty(), "{}", c.id);
            assert!(c.always || !c.intents.is_empty(), "{} needs intents or always", c.id);
            for o in c.options {
                let v = o.default.to_value();
                if let OptionKind::Choice(ch) = o.kind {
                    assert!(ch.contains(&v.as_str().unwrap()), "{}.{} default not a choice", c.id, o.key);
                }
            }
        }
        for c in CATALOG {
            for sk in c.skills {
                assert!(studio_templates::bundled_skill(sk).is_some() || remote_skill(sk).is_some(), "{}: skill {sk} has no bundled or pinned source", c.id);
            }
        }
        for b in studio_templates::bundled_skills() {
            assert!(CATALOG.iter().any(|c| c.skills.contains(&b.name)), "bundled skill {} belongs to no capability", b.name);
        }
        for r in REMOTE_SKILLS {
            assert!(r.commit.len() == 40 && r.tree_sha256.len() == 64 && r.archive_url().starts_with("https://codeload.github.com/"));
        }
        for d in [GLTFPACK.windows.as_ref(), GLTFPACK.macos.as_ref()].into_iter().flatten() {
            assert_eq!(d.sha256.len(), 64);
        }
        for z in [REALESRGAN.windows.as_ref(), REALESRGAN.macos.as_ref(), REALESRGAN.linux.as_ref()].into_iter().flatten() {
            assert!(z.sha256.len() == 64 && z.sha256.chars().all(|c| c.is_ascii_hexdigit()));
            assert!(z.url.starts_with("https://github.com/xinntao/Real-ESRGAN/releases/download/v0.2.5.0/"));
            assert!(z.include.contains(&"models/") && z.include.iter().any(|m| m.starts_with("realesrgan-ncnn-vulkan")));
            assert!(!z.include.iter().any(|m| m.ends_with(".mp4") || m.ends_with(".jpg")), "demo files are not installed");
        }
        let ai = capability("ai-upscaler").unwrap();
        assert!(matches!(ai.tools, [ToolNeed::Bundle(b)] if b.name == "realesrgan-ncnn-vulkan"));
        assert!(ProjectCapabilities::recommended_for_new_project().is_enabled("recast"));
    }
}
