//! Global studio configuration (`%APPDATA%\gamedev-studio\config.toml`) and
//! per-project paths.

use crate::resilience::CompactionPolicy;
use crate::roles::Role;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ProjectEntry {
    pub name: String,
    pub path: PathBuf,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct CodexConfig {
    /// `codex.exe`; resolved from PATH when unset.
    pub path: Option<PathBuf>,
    pub model: Option<String>,
    pub effort: Option<String>,
    /// Per-role model overrides (e.g. a cheaper model for critique passes).
    pub role_models: BTreeMap<Role, String>,
    /// Model + reasoning effort per route (role dir, `quick-edit`, `ideation-chat`); see `crate::models`.
    pub routes: BTreeMap<String, crate::models::ModelChoice>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct UnityConfig {
    pub editor_path: Option<PathBuf>,
    /// Optional external eval CLI, e.g. `["unity", "command", "eval", "{code}"]`.
    pub eval_cli: Option<Vec<String>>,
    pub version: String,
    pub render_pipeline: String,
    pub allow_batch: bool,
    pub build_output_dir: String,
}

impl Default for UnityConfig {
    fn default() -> Self {
        Self {
            editor_path: None,
            eval_cli: None,
            version: "6000.0".into(),
            render_pipeline: "URP".into(),
            allow_batch: true,
            build_output_dir: "Builds/Windows".into(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct BlenderConfig {
    /// Loopback only — the Blender MCP add-on's own socket; the studio only connects as a client.
    pub host: String,
    pub port: u16,
    /// MCP server proxied by `blender_queue_lock` (`py -m` avoids the Smart App Control os error 4551 on uvx).
    pub mcp_command: Vec<String>,
}

impl Default for BlenderConfig {
    fn default() -> Self {
        Self { host: "127.0.0.1".into(), port: 9876, mcp_command: vec![studio_proc::Tool::Python.default_program().into(), "-m".into(), "blender_mcp".into()] }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Forge {
    #[default]
    Auto,
    Github,
    Gitlab,
    None,
}

/// Earliest start for approved source-only cross-workflow inputs.
/// Delivery and merge always require the complete verification chain.
#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum SourceScheduling {
    #[default]
    Strict,
    Balanced,
    Accelerated,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct HarnessConfig {
    pub source_scheduling: SourceScheduling,
    pub lease_secs: u64,
    pub max_parallel_agents: usize,
    /// Optional simultaneous task limits per specialist pool. Absent or
    /// zero means share the global slots. Never stops an active worker.
    #[serde(skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub worker_pool_limits: std::collections::BTreeMap<String, usize>,
    pub max_task_retries: u32,
    pub compaction: CompactionPolicy,
    /// Regexes for sandbox-escalation commands that may be auto-approved.
    pub auto_approve_commands: Vec<String>,
    pub forge: Forge,
    /// Open a PR automatically when QA passes (off: the user clicks "Open PR").
    pub auto_open_pr: bool,
    pub notifications: bool,
    /// Path to `gamedev-studio-mcp.exe` (defaults to next to the app executable).
    pub studio_mcp_exe: Option<PathBuf>,
    /// Copy the main project's Unity `Library/` into new Unity-facing worktrees so
    /// their first Editor/batch open does not re-import everything (0 = off).
    pub seed_library_max_gb: f64,
    /// Apply the asset import preset (sprite/model/animation/audio) automatically on Accept & Import.
    pub auto_import_presets: bool,
}

impl Default for HarnessConfig {
    fn default() -> Self {
        Self {
            source_scheduling: SourceScheduling::Strict,
            lease_secs: 180,
            max_parallel_agents: 4,
            worker_pool_limits: Default::default(),
            max_task_retries: 2,
            compaction: CompactionPolicy::default(),
            auto_approve_commands: vec![],
            forge: Forge::Auto,
            auto_open_pr: false,
            notifications: true,
            studio_mcp_exe: None,
            seed_library_max_gb: 12.0,
            auto_import_presets: true,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct StudioConfig {
    pub projects: Vec<ProjectEntry>,
    pub last_project: Option<PathBuf>,
    pub codex: CodexConfig,
    pub unity: UnityConfig,
    pub blender: BlenderConfig,
    pub sculta_path: Option<PathBuf>,
    pub harness: HarnessConfig,
    pub autopilot: AutopilotConfig,
    pub asset_library: AssetLibraryConfig,
    /// Capabilities this machine agreed to install tools / third-party skills for
    /// (`.gamedev-agent/project.toml` alone never triggers downloads — see `capabilities`).
    pub capability_consent: std::collections::BTreeSet<String>,
    /// Machine-specific tool paths for capabilities (`"aseprite.exe_path"` → path). Kept here,
    /// not in the committed project.toml, so every project on this machine reuses them.
    pub capability_paths: std::collections::BTreeMap<String, PathBuf>,
    pub updates: UpdatesConfig,
    /// Token budget caps (per feature / day / autopilot run, rate-limit threshold).
    pub budget: crate::budget::BudgetConfig,
    /// Voice Quick Edit (push-to-talk speech-to-text).
    pub voice: crate::voice::VoiceConfig,
    /// Plugins this machine agreed to run code for: plugin name → the content hash that was
    /// reviewed. A changed plugin (different hash) must be approved again.
    pub plugin_consent: BTreeMap<String, String>,
    /// Remote build/agent runners reached over the user's own OpenSSH (see `remote`).
    pub runners: crate::remote::RunnersConfig,
    /// Local model server (Ollama / LM Studio / OpenAI-compatible) for cheap routes (see `local_models`).
    pub local_models: crate::local_models::LocalModelsConfig,
    /// Multi-project workspace: background policy, workspace daily cap, shared library folder.
    pub workspace: crate::workspace::WorkspaceConfig,
    /// Studio window preferences: sidebar pins/recents/workspace filter and onboarding progress.
    pub ui: UiPrefs,
}

/// `[ui]`: how the studio window is laid out for this user (machine-level, never in a project).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct UiPrefs {
    /// Sidebar favourites, as stable tab ids (`"review"`, `"music"`…), in pin order.
    pub pinned_tabs: Vec<String>,
    /// Most recently opened tabs, newest first (capped).
    pub recent_tabs: Vec<String>,
    /// Sidebar workspace filter: `all` (default), `design`, `code`, `art`, `audio`, `qa`, `ship`.
    pub nav_workspace: String,
    /// Sidebar groups the user folded.
    pub collapsed_groups: Vec<String>,
    /// Sidebar shows icons only.
    pub sidebar_collapsed: bool,
    pub onboarding: OnboardingPrefs,
    /// Studio version whose "What's new" the user has seen (empty = first run).
    pub last_seen_version: String,
}

/// First-run wizard progress.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct OnboardingPrefs {
    pub completed: bool,
    pub skipped: bool,
    /// Wizard step to resume at (stable id, e.g. `"project"`).
    pub step: String,
}

/// `[updates]`: Settings → Updates (stable channel = the repository's latest non-prerelease release).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct UpdatesConfig {
    /// GitHub `owner/name` the release check reads (`/repos/{repo}/releases/latest`).
    pub repo: String,
    /// Check at startup, at most once a day (installing always needs a click).
    pub check_on_startup: bool,
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self { repo: "SirQuackyy/MAGS".into(), check_on_startup: true }
    }
}

/// `[asset_library]`: free (CC0) online sources and asset packs already on disk,
/// searched by the asset agents' `asset_library_search` / `asset_library_fetch`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AssetLibraryConfig {
    /// Folders with downloaded/bought packs (Kenney, Quaternius, itch.io bundles; loose files or .zip).
    pub folders: Vec<PathBuf>,
    /// Also search the Unity Asset Store cache (`%APPDATA%\Unity\Asset Store-5.x`), `~\GameAssets` and `~\Downloads`.
    pub include_default_folders: bool,
    /// Allow Poly Haven / ambientCG (CC0) search and downloads (HTTPS client only).
    pub online: bool,
    /// Per-fetch download cap.
    pub max_download_mb: u64,
    /// Default resolution for texture/HDRI/model fetches (`1k`, `2k`, `4k`).
    pub default_resolution: String,
}

impl Default for AssetLibraryConfig {
    fn default() -> Self {
        Self { folders: vec![], include_default_folders: true, online: true, max_download_mb: 512, default_resolution: "1k".into() }
    }
}

impl AssetLibraryConfig {
    /// Configured folders plus (optionally) the defaults, de-duplicated, existing or not.
    pub fn search_folders(&self, defaults: &[PathBuf]) -> Vec<PathBuf> {
        let mut out: Vec<PathBuf> = self.folders.clone();
        if self.include_default_folders {
            out.extend(defaults.iter().cloned());
        }
        let mut seen = std::collections::BTreeSet::new();
        out.retain(|p| seen.insert(p.clone()));
        out
    }
}

/// `[autopilot]`: unattended backlog processing. Every policy defaults to the
/// conservative choice; nothing is ever pushed to a remote.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct AutopilotConfig {
    /// Work through the backlog automatically.
    pub enabled: bool,
    /// Features the backlog runner keeps in flight at once.
    pub max_parallel_features: usize,
    /// Prepare read-only plans while other workflows execute or await approval.
    pub plan_ahead: bool,
    /// Approve eligible blueprints after dependency and review checks, regardless of size.
    pub auto_approve_blueprints: bool,
    /// Accept & Import review items whose automated gate passed with no warnings.
    pub auto_accept_passing_assets: bool,
    /// Merge finished features into your project's current branch (local only) when QA passed and the tree is clean.
    pub auto_merge_to_main: bool,
    /// Resolve new task-branch conflicts on the owning desktop. Never implies main approval.
    pub auto_resolve_conflicts: bool,
    /// Validate manually requested drafts in an isolated Unity project before review.
    pub validate_unity_drafts: bool,
    /// Route short "tweak" prompts (e.g. "increase jump height to 7") to Quick Edit without the `quick:` prefix.
    pub quick_edit_auto: bool,
    /// Stop launching backlog items after the first failure.
    pub stop_on_failure: bool,
}

impl Default for AutopilotConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            max_parallel_features: 1,
            plan_ahead: true,
            auto_approve_blueprints: false,
            auto_accept_passing_assets: false,
            auto_merge_to_main: false,
            auto_resolve_conflicts: false,
            validate_unity_drafts: false,
            quick_edit_auto: false,
            stop_on_failure: true,
        }
    }
}

impl StudioConfig {
    /// `%APPDATA%\gamedev-studio\config.toml` (shared with toolchain.toml and the MCP server).
    pub fn default_path() -> Option<PathBuf> {
        studio_config_dir().map(|d| d.join("config.toml"))
    }

    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let cfg: Self = toml::from_str(&std::fs::read_to_string(path)?)?;
        cfg.validate()?;
        Ok(cfg)
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        self.validate()?;
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        let tmp = path.with_extension("toml.tmp");
        std::fs::write(&tmp, toml::to_string_pretty(self)?)?;
        std::fs::rename(tmp, path)?;
        Ok(())
    }

    pub fn validate(&self) -> Result<()> {
        let h = self.blender.host.as_str();
        if !(h == "127.0.0.1" || h == "localhost" || h == "::1") {
            bail!("blender.host must be a loopback address (got `{h}`)");
        }
        for re in &self.harness.auto_approve_commands {
            regex::Regex::new(re).map_err(|e| anyhow::anyhow!("bad auto_approve_commands regex `{re}`: {e}"))?;
        }
        if !(1..=8192).contains(&self.asset_library.max_download_mb) {
            bail!("asset_library.max_download_mb must be 1..=8192");
        }
        if !matches!(self.asset_library.default_resolution.to_ascii_lowercase().as_str(), "1k" | "2k" | "4k" | "8k") {
            bail!("asset_library.default_resolution must be 1k, 2k, 4k or 8k");
        }
        let part_ok = |p: &str| !p.is_empty() && p != "." && p != ".." && p.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
        if !self.updates.repo.split_once('/').is_some_and(|(o, r)| part_ok(o) && part_ok(r)) {
            bail!("updates.repo must look like owner/name (got `{}`)", self.updates.repo);
        }
        self.budget.validate()?;
        self.voice.validate()?;
        self.runners.validate()?;
        self.local_models.validate()?;
        self.workspace.validate()?;
        Ok(())
    }

    pub fn add_project(&mut self, path: &Path) {
        if !self.projects.iter().any(|p| p.path == path) {
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "project".into());
            self.projects.push(ProjectEntry { name, path: path.to_path_buf() });
        }
        self.last_project = Some(path.to_path_buf());
    }

    pub fn model_for(&self, role: Role) -> Option<String> {
        self.codex.role_models.get(&role).cloned().or_else(|| self.codex.model.clone())
    }

    pub fn studio_mcp_exe(&self) -> PathBuf {
        if let Some(p) = &self.harness.studio_mcp_exe {
            // Previous builds routed through a paired service. Always use the
            // matching local helper for those installs, even on a cold restart.
            if !p.file_name().and_then(|x|x.to_str()).is_some_and(|s|s.starts_with("mags-route-")) {
                return p.clone();
            }
        }
        let name = if cfg!(windows) { "gamedev-studio-mcp.exe" } else { "gamedev-studio-mcp" };
        std::env::current_exe()
            .ok()
            .and_then(|e| e.parent().map(|d| d.join(name)))
            .filter(|p| p.is_file())
            .unwrap_or_else(|| PathBuf::from(name))
    }
}

/// App config dir: `%APPDATA%\gamedev-studio` on Windows,
/// `~/Library/Application Support/gamedev-studio` on macOS, `$XDG_CONFIG_HOME/gamedev-studio`
/// (or `~/.config/gamedev-studio`) on Linux. An explicit `XDG_CONFIG_HOME` also wins on macOS
/// (used by tests to isolate config). Same rule as `toolchain_manager::studio_config_dir`.
pub fn studio_config_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        return std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join("gamedev-studio"));
    }
    if let Some(x) = std::env::var_os("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(x).join("gamedev-studio"));
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    Some(if cfg!(target_os = "macos") { home.join("Library/Application Support/gamedev-studio") } else { home.join(".config/gamedev-studio") })
}

/// Keep an operator's migration hold outside the checked-out repository.
/// A project file or a phone request cannot release a local maintenance hold.
pub fn account_binding_path(root: &std::path::Path) -> Option<PathBuf> {
    use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
    use sha2::{Digest, Sha256};
    let root = root.canonicalize().ok()?;
    let name = URL_SAFE_NO_PAD.encode(Sha256::digest(root.as_os_str().as_encoded_bytes()));
    Some(studio_config_dir()?.join("account-projects").join(name))
}

pub fn account_migration_held(root: &std::path::Path) -> bool {
    account_binding_path(root).is_some_and(|path| {
        match path.with_extension("hold").symlink_metadata() {
            Err(e) => e.kind() != std::io::ErrorKind::NotFound,
            Ok(_) => true,
        }
    })
}

/// Data dir (logs, bin, tools, skills, caches): `%LOCALAPPDATA%\gamedev-studio` on Windows,
/// `~/Library/Application Support/gamedev-studio` on macOS, `$XDG_DATA_HOME/gamedev-studio`
/// (or `~/.local/share/gamedev-studio`) on Linux; `XDG_DATA_HOME` also wins on macOS.
pub fn studio_data_dir() -> Option<PathBuf> {
    if cfg!(windows) {
        return std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("gamedev-studio"));
    }
    if let Some(x) = std::env::var_os("XDG_DATA_HOME") {
        return Some(PathBuf::from(x).join("gamedev-studio"));
    }
    let home = PathBuf::from(std::env::var_os("HOME")?);
    Some(if cfg!(target_os = "macos") { home.join("Library/Application Support/gamedev-studio") } else { home.join(".local/share/gamedev-studio") })
}

pub fn logs_dir() -> Option<PathBuf> {
    studio_data_dir().map(|d| d.join("logs"))
}

/// Unity's Editor log (`%LOCALAPPDATA%\Unity\Editor\Editor.log` on Windows).
pub fn unity_editor_log() -> Option<PathBuf> {
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join("Unity").join("Editor").join("Editor.log"))
    } else if cfg!(target_os = "macos") {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join("Library/Logs/Unity/Editor.log"))
    } else {
        std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/unity3d/Editor.log"))
    }
}

/// Well-known paths inside a managed Unity project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectPaths {
    pub root: PathBuf,
}

impl ProjectPaths {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        Self { root: crate::guard::dunce_canonical(&root.into()) }
    }
    pub fn studio_dir(&self) -> PathBuf {
        self.root.join(".gamedev-studio")
    }
    pub fn db_path(&self) -> PathBuf {
        self.studio_dir().join("studio.db")
    }
    pub fn previews_dir(&self) -> PathBuf {
        self.studio_dir().join("previews")
    }
    pub fn agent_dir(&self, role: Role) -> PathBuf {
        self.root.join(".gamedev-agent").join(role.dir())
    }
    pub fn gdd(&self) -> PathBuf {
        self.root.join("Docs").join("GDD.md")
    }
    pub fn staging_rel(idea: &str) -> String {
        format!("_Staging/{idea}")
    }
    pub fn is_initialized(&self) -> bool {
        self.root.join(".gamedev-agent/GLOBAL_RULES.md").is_file()
    }
    pub fn is_unity_project(&self) -> bool {
        self.root.join("Assets").is_dir() && self.root.join("ProjectSettings").is_dir()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_loopback_validation() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("config.toml");
        let mut cfg = StudioConfig::default();
        cfg.add_project(Path::new("C:/Games/MyGame"));
        cfg.codex.role_models.insert(Role::QaTelemetry, "gpt-5-mini".into());
        cfg.save(&p).unwrap();
        let back = StudioConfig::load(&p).unwrap();
        assert_eq!(back, cfg);
        assert_eq!(back.model_for(Role::QaTelemetry).as_deref(), Some("gpt-5-mini"));
        let mut bad = cfg.clone();
        bad.blender.host = "0.0.0.0".into();
        assert!(bad.validate().is_err());
    }

    #[test]
    fn updates_defaults_and_repo_validation() {
        let cfg: StudioConfig = toml::from_str("").unwrap();
        assert_eq!(cfg.updates.repo, "SirQuackyy/MAGS");
        assert!(cfg.updates.check_on_startup);
        cfg.validate().unwrap();
        let cfg: StudioConfig = toml::from_str("[updates]\nrepo = \"me/fork\"\ncheck_on_startup = false\n").unwrap();
        assert_eq!(cfg.updates, UpdatesConfig { repo: "me/fork".into(), check_on_startup: false });
        for bad in ["", "nope", "a/b/c", "../x", "a/.."] {
            let mut c = cfg.clone();
            c.updates.repo = bad.into();
            assert!(c.validate().is_err(), "{bad:?}");
        }
    }
}
