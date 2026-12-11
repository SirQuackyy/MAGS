//! Upgrades tab backend: the dependency check (registry reads over HTTPS with curl, git tags
//! with `git ls-remote`), queueing / running updates, the Unity upgrade plan (the target
//! Editor's bundled packages), Editor installs via Hub/CLI, and the gltfpack pin patch.
//!
//! Network use: only GETs of package metadata (packages.unity.com, the project's own
//! scopedRegistries, api.nuget.org), `git ls-remote` of the project's git packages and of
//! the studio's pinned GitHub repos, and — only on "Make patch" — the pinned release assets
//! from GitHub. Nothing is uploaded; nothing is installed without a click.

use super::Backend;
use anyhow::{bail, Context, Result};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use studio_core::deps_update::{self as du, DepSource, DependencyUpdate, DepsCheck, MaintenanceSettings, PinKind, PinStatus, StudioPin};
use studio_core::events::{Level, StudioEvent};
use studio_core::upgrade as up;

const USER_AGENT: &str = "gamedev-studio (dependency check)";
const MAX_REGISTRY_BYTES: u64 = 40 << 20;
const MAX_ASSET_BYTES: u64 = 100 << 20;
/// Hosts a GitHub release download may be served from (after redirects).
const RELEASE_HOSTS: &[&str] = &["github.com", "objects.githubusercontent.com", "release-assets.githubusercontent.com"];

#[derive(Clone, Default)]
pub struct DepsUi {
    pub checking: bool,
    pub progress: Option<String>,
    pub error: Option<String>,
    /// Patch files written by "Make patch" (pin id → path).
    pub patches: BTreeMap<String, PathBuf>,
    pub patching: Option<String>,
    /// "Install Unity <v>?" waiting for confirmation.
    pub confirm_install: Option<String>,
}

static UI: OnceLock<Mutex<DepsUi>> = OnceLock::new();

fn ui() -> std::sync::MutexGuard<'static, DepsUi> {
    UI.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

pub fn state() -> DepsUi {
    ui().clone()
}

pub fn set_confirm_install(v: Option<String>) {
    ui().confirm_install = v;
}

fn curl_program() -> PathBuf {
    if cfg!(windows) {
        if let Some(sys) = std::env::var_os("SystemRoot") {
            let p = PathBuf::from(sys).join("System32").join("curl.exe");
            if p.is_file() {
                return p;
            }
        }
        return PathBuf::from("curl.exe");
    }
    let p = PathBuf::from("/usr/bin/curl");
    if p.is_file() {
        p
    } else {
        PathBuf::from("curl")
    }
}

/// HTTPS GET into `out`; returns (status, effective URL). Redirects stay on HTTPS.
async fn curl_get(url: &str, out: &Path, max_bytes: u64, max_secs: u32) -> Result<(u16, String)> {
    if !url.starts_with("https://") {
        bail!("refusing non-https URL {url}");
    }
    let mut cmd = studio_proc::tokio_command(curl_program());
    cmd.args(["--silent", "--show-error", "--location", "--proto", "=https", "--proto-redir", "=https", "--max-redirs", "5", "--connect-timeout", "20"])
        .arg("--max-time")
        .arg(max_secs.to_string())
        .arg("--max-filesize")
        .arg(max_bytes.to_string())
        .args(["-A", USER_AGENT, "-H", "Accept: application/json, */*"])
        .arg("-o")
        .arg(out)
        .args(["-w", "%{http_code} %{url_effective}"])
        .arg(url)
        .stdin(std::process::Stdio::null())
        .kill_on_drop(true);
    let o = tokio::time::timeout(Duration::from_secs(max_secs as u64 + 10), cmd.output()).await.context("curl timed out")?.context("running curl")?;
    if !o.status.success() {
        let _ = std::fs::remove_file(out);
        bail!("GET {url} failed: {}", String::from_utf8_lossy(&o.stderr).trim());
    }
    let w = String::from_utf8_lossy(&o.stdout).into_owned();
    let (code, eff) = w.trim().split_once(' ').unwrap_or((w.trim(), ""));
    Ok((code.parse().unwrap_or(0), eff.to_owned()))
}

async fn get_text(url: &str, tmp: &Path) -> Result<(u16, String)> {
    let f = tmp.join(format!("r-{}.json", uuid_like()));
    let (status, _) = curl_get(url, &f, MAX_REGISTRY_BYTES, 60).await?;
    let text = std::fs::read_to_string(&f).unwrap_or_default();
    let _ = std::fs::remove_file(&f);
    Ok((status, text))
}

fn uuid_like() -> String {
    format!("{:x}{:x}", toolchain_manager::update::now_ms(), std::process::id())
}

/// `git ls-remote` with prompts disabled (a private repo fails instead of asking).
async fn ls_remote(url: &str, args: &[&str]) -> Result<String> {
    let mut cmd = studio_proc::tokio_command("git");
    cmd.arg("ls-remote").args(args).arg(url).env("GIT_TERMINAL_PROMPT", "0").env("GIT_SSH_COMMAND", "ssh -o BatchMode=yes").stdin(std::process::Stdio::null()).kill_on_drop(true);
    let o = tokio::time::timeout(Duration::from_secs(45), cmd.output()).await.context("git ls-remote timed out")?.context("running git")?;
    if !o.status.success() {
        bail!("git ls-remote {url}: {}", String::from_utf8_lossy(&o.stderr).lines().last().unwrap_or("failed"));
    }
    Ok(String::from_utf8_lossy(&o.stdout).into_owned())
}

/// The studio's pins plus butler (pinned in toolchain-manager).
pub fn all_pins() -> Vec<StudioPin> {
    let mut v = du::studio_pins();
    v.push(StudioPin {
        id: "butler".into(),
        title: "butler (itch.io uploader)".into(),
        repo: "itchio/butler".into(),
        pin: PinKind::ReleaseTag { current: format!("v{}", toolchain_manager::BUTLER_VERSION) },
        file: "crates/toolchain-manager/src/publish_tools.rs".into(),
        patchable: false,
    });
    v
}

fn set_progress(p: Option<String>) {
    ui().progress = p;
}

impl Backend {
    /// The Editor this project uses (the configured one) and its bundled packages.
    fn project_editor(&self) -> (String, BTreeMap<String, String>) {
        let cfg = self.config();
        let root = self.studio().map(|s| s.paths.root.clone());
        let version = root.as_deref().and_then(up::read_project_version).map(|p| p.editor_version).unwrap_or_else(|| cfg.unity.version.clone());
        let bundled = cfg.unity.editor_path.as_deref().filter(|p| p.is_file()).map(toolchain_manager::editor_bundled_packages).unwrap_or_default();
        (version, bundled)
    }

    /// Weekly check when the project opens (reads only; see [`MaintenanceSettings`]).
    pub fn deps_check_if_due(self: &Arc<Self>) {
        let Some(studio) = self.studio() else { return };
        let settings = MaintenanceSettings::load(&studio.paths.root);
        if !settings.weekly_check {
            return;
        }
        let last = studio.last_deps_check().map(|c| c.checked_ms).unwrap_or(0);
        if du::check_due(last, studio_core::db::now_ms()) {
            self.deps_check(true);
        }
    }

    /// "Check now" (or the scheduled check when `scheduled`).
    pub fn deps_check(self: &Arc<Self>, scheduled: bool) {
        {
            let mut u = ui();
            if u.checking {
                return;
            }
            u.checking = true;
            u.error = None;
        }
        let this = self.clone();
        self.rt.spawn(async move {
            let r = this.run_deps_check().await;
            let mut queued = None;
            match &r {
                Ok(check) => {
                    this.log(Level::Info, "deps", check.headline());
                    if let Some(studio) = this.studio() {
                        let _ = studio.save_deps_check(check);
                        if scheduled && MaintenanceSettings::load(&studio.paths.root).auto_queue_safe {
                            let fresh: Vec<DependencyUpdate> = check.safe().into_iter().filter(|u| !studio.queued_update_ids().contains(&u.id)).collect();
                            if !fresh.is_empty() {
                                queued = studio.queue_dependency_updates(fresh).ok();
                            }
                        }
                    }
                }
                Err(e) => this.log(Level::Warn, "deps", format!("dependency check failed: {e:#}")),
            }
            if let Some(id) = queued {
                this.log(Level::Info, "deps", format!("queued the safe updates as backlog #{id}"));
            }
            {
                let mut u = ui();
                u.checking = false;
                u.progress = None;
                u.error = r.err().map(|e| format!("{e:#}"));
            }
            let _ = this.tx.try_send(StudioEvent::BacklogChanged);
        });
    }

    async fn run_deps_check(&self) -> Result<DepsCheck> {
        let studio = self.studio().context("open a project first")?;
        let root = studio.paths.root.clone();
        let (editor, bundled) = self.project_editor();
        let tmp = tempfile_dir()?;
        let mut check = DepsCheck { checked_ms: studio_core::db::now_ms(), editor_version: editor.clone(), ..Default::default() };

        // Unity packages (manifest.json)
        if let Ok(manifest) = std::fs::read_to_string(root.join(du::MANIFEST)) {
            let deps = du::classify_manifest(&manifest)?;
            let n = deps.len();
            for (i, d) in deps.iter().enumerate() {
                set_progress(Some(format!("checking {} ({}/{n})", d.name, i + 1)));
                match &d.source {
                    DepSource::Module | DepSource::Local => {}
                    DepSource::Registry { url } => {
                        if bundled.contains_key(&d.name) {
                            continue; // Editor-managed: the Unity upgrade assistant moves these
                        }
                        if !url.starts_with("https://") {
                            check.skipped.push((d.name.clone(), format!("registry {url} is not HTTPS")));
                            continue;
                        }
                        match get_text(&format!("{}/{}", url.trim_end_matches('/'), d.name), &tmp).await {
                            Ok((200, body)) => match du::parse_registry_package(&body) {
                                Ok(pkg) => check.updates.extend(du::registry_updates(d, &pkg, &editor, &bundled)),
                                Err(e) => check.errors.push(format!("{}: {e:#}", d.name)),
                            },
                            Ok((404, _)) => check.skipped.push((d.name.clone(), format!("not found on {url}"))),
                            Ok((s, _)) => check.errors.push(format!("{}: HTTP {s} from {url}", d.name)),
                            Err(e) => check.errors.push(format!("{}: {e:#}", d.name)),
                        }
                    }
                    DepSource::Git { ls_remote: url, .. } => {
                        if let Some(why) = du::git_skip_reason(d) {
                            check.skipped.push((d.name.clone(), why));
                            continue;
                        }
                        match ls_remote(url, &["--tags", "--refs"]).await {
                            Ok(out) => check.updates.extend(du::git_updates(d, &du::parse_ls_remote_tags(&out))),
                            Err(e) => check.errors.push(format!("{}: {e:#}", d.name)),
                        }
                    }
                }
            }
        }

        // NuGetForUnity
        if let Ok(xml) = std::fs::read_to_string(root.join(du::PACKAGES_CONFIG)) {
            for e in du::parse_packages_config(&xml) {
                set_progress(Some(format!("checking NuGet {}", e.id)));
                match get_text(&du::nuget_index_url(&e.id), &tmp).await {
                    Ok((200, body)) => match du::nuget_updates(&e, &body) {
                        Ok(u) => check.updates.extend(u),
                        Err(err) => check.errors.push(format!("{}: {err:#}", e.id)),
                    },
                    Ok((s, _)) => check.errors.push(format!("NuGet {}: HTTP {s}", e.id)),
                    Err(err) => check.errors.push(format!("NuGet {}: {err:#}", e.id)),
                }
            }
        }

        // the studio's own pins (report only)
        for pin in all_pins() {
            set_progress(Some(format!("checking pin {}", pin.title)));
            let url = format!("https://github.com/{}.git", pin.repo);
            let args: &[&str] = match pin.pin {
                PinKind::ReleaseTag { .. } => &["--tags", "--refs"],
                PinKind::Commit { .. } => &[],
            };
            match ls_remote(&url, args).await {
                Ok(out) => check.pins.push(du::pin_status(&pin, &out)),
                Err(e) => check.pins.push(PinStatus { pin, latest: None, compare_url: None, note: Some(format!("check failed: {e:#}")) }),
            }
        }
        let _ = std::fs::remove_dir_all(&tmp);
        check.updates.sort_by(|a, b| (!a.auto, &a.name).cmp(&(!b.auto, &b.name)));
        Ok(check)
    }

    /// Put the chosen updates on the backlog as one bundle.
    pub fn deps_queue(&self, updates: Vec<DependencyUpdate>) {
        match self.studio().context("open a project first").and_then(|s| s.queue_dependency_updates(updates)) {
            Ok(id) => self.log(Level::Info, "deps", format!("queued as backlog #{id} — the autopilot runs it (or start it from the Backlog tab)")),
            Err(e) => self.log(Level::Warn, "deps", format!("{e:#}")),
        }
    }

    /// Run the chosen updates now (worktree + verify task; you Apply the result).
    pub fn deps_run_now(self: &Arc<Self>, updates: Vec<DependencyUpdate>) {
        let this = self.clone();
        self.spawn("deps", async move {
            let studio = this.studio().context("open a project first")?;
            let idea = studio.start_dependency_update(updates, None)?;
            this.log(Level::Info, "deps", format!("{idea}: updating in a worktree — Apply the result when it is ready"));
            Ok(())
        });
    }

    pub fn save_maintenance(&self, s: &MaintenanceSettings) {
        let r = self.studio().context("open a project first").and_then(|st| s.save(&st.paths.root));
        if let Err(e) = r {
            self.log(Level::Warn, "deps", format!("saving [maintenance]: {e:#}"));
        }
    }

    // ------------------------------------------------------------------ Unity upgrade

    /// "Upgrade to <editor>" (explicit click).
    pub fn start_unity_upgrade(self: &Arc<Self>, editor: toolchain_manager::UnityEditor) {
        let this = self.clone();
        self.spawn("upgrade", async move {
            let studio = this.studio().context("open a project first")?;
            let bundled = toolchain_manager::editor_bundled_packages(&editor.path);
            let plan = studio_core::engine::upgrade::UnityUpgradePlan {
                target_version: editor.version.clone(),
                target_revision: None,
                editor_path: editor.path.clone(),
                bundled,
                editor_timeout: Duration::from_secs(up::EDITOR_TIMEOUT_MINUTES * 60),
            };
            let idea = studio.start_unity_upgrade(plan)?;
            this.log(Level::Info, "upgrade", format!("{idea}: upgrading to Unity {} in a worktree — your project is untouched until you Apply", editor.version));
            Ok(())
        });
    }

    /// Install an Editor through the Unity CLI (preferred) or Unity Hub — after the user confirmed.
    pub fn install_unity_editor(self: &Arc<Self>, version: &str) -> Result<()> {
        let status = self.scan(self.studio().map(|s| s.paths.root.clone()).as_deref());
        let recipe = if let Some(cli) = status.path_of("unity-cli") {
            toolchain_manager::install_unity_editor_cli_recipe(cli, version, &[])
        } else if let Some(hub) = status.path_of("unity-hub") {
            toolchain_manager::install_unity_editor_recipe(hub, version, &[])
        } else {
            bail!("install the Unity CLI or Unity Hub first (Setup tab)");
        };
        self.run_install(recipe);
        Ok(())
    }

    /// Re-detect the Editor after an upgrade was applied (ProjectVersion changed).
    pub fn reconfigure_unity(&self) {
        let root = self.studio().map(|s| s.paths.root.clone());
        let status = self.scan(root.as_deref());
        self.auto_configure(&status, root.as_deref());
    }

    // ------------------------------------------------------------------ pin patches

    /// Download the new gltfpack archives, verify them (HTTPS from GitHub, size cap, the
    /// expected executable inside) and write a PR-ready patch with their SHA-256.
    pub fn make_pin_patch(self: &Arc<Self>, pin: PinStatus) {
        let Some(latest) = pin.latest.clone() else { return };
        if pin.pin.id != "gltfpack" {
            self.log(Level::Warn, "deps", format!("{}: report only — bump it by hand", pin.pin.title));
            return;
        }
        ui().patching = Some(pin.pin.id.clone());
        let this = self.clone();
        self.rt.spawn(async move {
            let r = make_gltfpack_patch(latest.trim_start_matches('v')).await;
            let mut u = ui();
            u.patching = None;
            match r {
                Ok(p) => {
                    this.log(Level::Info, "deps", format!("patch written: {} — apply it in the studio repo with `git apply`", p.display()));
                    u.patches.insert(pin.pin.id.clone(), p);
                }
                Err(e) => {
                    this.log(Level::Warn, "deps", format!("gltfpack {latest}: {e:#}"));
                    u.error = Some(format!("{e:#}"));
                }
            }
            drop(u);
            let _ = this.tx.try_send(StudioEvent::BacklogChanged);
        });
    }
}

fn tempfile_dir() -> Result<PathBuf> {
    let d = studio_core::config::studio_data_dir().context("studio data folder unknown")?.join("tmp").join(format!("deps-{}", uuid_like()));
    std::fs::create_dir_all(&d)?;
    Ok(d)
}

async fn make_gltfpack_patch(version: &str) -> Result<PathBuf> {
    if !version.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        bail!("unexpected version {version}");
    }
    let dir = tempfile_dir()?;
    let mut shas = BTreeMap::new();
    for (platform, url, member) in du::gltfpack_urls(version) {
        let zip = dir.join(format!("gltfpack-{platform}.zip"));
        let (status, eff) = curl_get(&url, &zip, MAX_ASSET_BYTES, 600).await?;
        if status != 200 {
            bail!("{url}: HTTP {status}");
        }
        let host = toolchain_manager::update::url_host(&eff).unwrap_or_default();
        if !RELEASE_HOSTS.contains(&host.as_str()) {
            bail!("{url} was served from unexpected host {host}");
        }
        let out = dir.join(platform);
        toolchain_manager::update::extract_zip_to(&zip, &out).with_context(|| format!("{url} is not a valid zip"))?;
        let exe = out.join(member);
        if !std::fs::metadata(&exe).map(|m| m.is_file() && m.len() > 0).unwrap_or(false) {
            bail!("{url} does not contain {member}");
        }
        shas.insert(platform.to_string(), toolchain_manager::sha256_file(&zip)?);
    }
    let patch = du::gltfpack_patch(version, &shas)?;
    let out_dir = studio_core::config::studio_data_dir().context("studio data folder unknown")?.join("pin-updates");
    std::fs::create_dir_all(&out_dir)?;
    let path = out_dir.join(format!("gltfpack-{version}.patch"));
    std::fs::write(&path, patch)?;
    let _ = std::fs::remove_dir_all(&dir);
    Ok(path)
}
