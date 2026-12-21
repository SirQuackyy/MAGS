//! Multi-project workspace: several game projects in one studio.
//!
//! * **Engines** — one [`Studio`] per open project, keyed by project root; exactly one is
//!   *active* (the UI shows it). Switching projects applies the [`BackgroundPolicy`] to the one
//!   being left: keep its agents running, pause them, or close its engine. Each engine has its
//!   own event channel; a forwarder passes the active project's events to the UI unchanged and
//!   turns a background project's events into prefixed toasts / warnings (nothing else leaks
//!   into the active project's views).
//! * **Status** — per project: Unity version, bridge online, running agents, blueprints waiting
//!   for approval, assets waiting for review, last activity, today's tokens; plus workspace
//!   totals and an optional workspace-wide daily token cap (pauses every open project).
//! * **Shared asset library** — machine-level folder (`<data dir>/shared-library/<kind>/<id>/`)
//!   with provenance + licence per asset. Promote an imported asset of one project; import it
//!   into another through the normal staging → Tier-2 review flow. The asset library search
//!   (`asset_library_search`) includes it.
//! * **Shared kits** — export a project's own script folder as a reusable kit
//!   (`<data dir>/shared-kits/<id>/`) and install it into other projects (never overwriting
//!   files you edited); project plugins can be moved to the machine plugin store.

use crate::blueprint::{AssetKind, GateState};
use crate::config::{ProjectEntry, StudioConfig};
use crate::db::{now_ms, Db};
use crate::engine::Studio;
use crate::events::{self, EventTx, Level, StudioEvent};
use anyhow::{bail, Context, Result};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::Arc;

mod desktop;
pub use desktop::DesktopEvents;

// ------------------------------------------------------------------ config

/// What happens to the project you switch away from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum BackgroundPolicy {
    /// Its agents keep working; their toasts and warnings show up prefixed with the project name.
    KeepRunning,
    /// No new agent turns start (running turns finish); resumed when you switch back.
    #[default]
    Pause,
    /// Shut its engine down (Codex app-server, pollers); reopened when you switch back.
    Close,
}

impl BackgroundPolicy {
    pub fn label(self) -> &'static str {
        match self {
            BackgroundPolicy::KeepRunning => "Keep running",
            BackgroundPolicy::Pause => "Pause",
            BackgroundPolicy::Close => "Close",
        }
    }
}

/// `[workspace]` in the machine config.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceConfig {
    pub background: BackgroundPolicy,
    /// At most this many engines stay open in the background (oldest idle ones are closed).
    pub max_background: usize,
    /// Tokens all open projects together may spend per local day (pauses every project).
    pub daily_cap: Option<i64>,
    /// Shared asset library folder (default `<data dir>/shared-library`).
    pub shared_library: Option<PathBuf>,
}

impl Default for WorkspaceConfig {
    fn default() -> Self {
        Self { background: BackgroundPolicy::Pause, max_background: 3, daily_cap: None, shared_library: None }
    }
}

impl WorkspaceConfig {
    pub fn validate(&self) -> Result<()> {
        if self.max_background > 16 {
            bail!("workspace.max_background must be 0–16");
        }
        if self.daily_cap.is_some_and(|c| c <= 0) {
            bail!("workspace.daily_cap must be positive");
        }
        Ok(())
    }
}

pub fn shared_library_dir(cfg: &WorkspaceConfig) -> Option<PathBuf> {
    cfg.shared_library.clone().or_else(|| crate::config::studio_data_dir().map(|d| d.join("shared-library")))
}

pub fn shared_kits_dir() -> Option<PathBuf> {
    crate::config::studio_data_dir().map(|d| d.join("shared-kits"))
}

// ------------------------------------------------------------------ engines

struct Slot {
    inbox: Option<Arc<desktop::Inbox>>,
    studio: Arc<Studio>,
    active: Arc<AtomicBool>,
    last_activity: Arc<AtomicI64>,
    /// The workspace paused it (and resumes it when it becomes active again).
    paused_by_workspace: bool,
    forwarder: tokio::task::JoinHandle<()>,
}

/// What [`Engines::activate`] did.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Switch {
    /// The project was already open (reused, no new engine).
    pub reused: bool,
    pub paused: Vec<PathBuf>,
    pub closed: Vec<PathBuf>,
    pub resumed: bool,
}

/// One engine per open project; one active.
pub struct Engines {
    slots: Mutex<BTreeMap<PathBuf, Slot>>,
    active: Mutex<Option<PathBuf>>,
    ui: EventTx,
    wake: Option<async_channel::Sender<()>>,
}

fn display_name(root: &Path) -> String {
    root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| root.display().to_string())
}

/// How an event of a *background* project reaches the UI: toasts and warnings/errors are
/// prefixed with the project name, merges and builds become an info line, everything else
/// (lanes, DAGs, RPC traffic …) stays out of the active project's views.
pub fn background_event(project: &str, ev: &StudioEvent) -> Option<StudioEvent> {
    match ev {
        StudioEvent::Toast { title, body } => Some(StudioEvent::Toast { title: format!("[{project}] {title}"), body: body.clone() }),
        StudioEvent::Log { level, source, message, .. } if matches!(level, Level::Warn | Level::Error) => Some(StudioEvent::log(*level, format!("{project}/{source}"), message.clone())),
        StudioEvent::MainMerge { idea, ok, message, .. } => Some(StudioEvent::log(if *ok { Level::Info } else { Level::Warn }, format!("{project}/merge"), format!("{idea}: {message}"))),
        StudioEvent::MergeQueue { idea, message, ok } => Some(StudioEvent::log(if *ok { Level::Info } else { Level::Warn }, format!("{project}/merge"), format!("{idea}: {message}"))),
        StudioEvent::Build { ok, message, .. } => Some(StudioEvent::log(if *ok { Level::Info } else { Level::Warn }, format!("{project}/build"), message.clone())),
        StudioEvent::Gate { idea, state: GateState::AwaitingApproval } => Some(StudioEvent::log(Level::Info, format!("{project}/gate"), format!("{idea}: blueprint waiting for your approval"))),
        _ => None,
    }
}

/// Events that count as "activity" for the status card (not health polls or RPC chatter).
fn is_activity(ev: &StudioEvent) -> bool {
    !matches!(ev, StudioEvent::Rpc { .. } | StudioEvent::Health(_) | StudioEvent::Log { level: Level::Debug, .. })
}

impl Engines {
    pub fn new(ui: EventTx) -> Self {
        Self { slots: Mutex::new(BTreeMap::new()), active: Mutex::new(None), ui, wake: None }
    }

    pub fn active_root(&self) -> Option<PathBuf> {
        self.active.lock().clone()
    }

    pub fn active(&self) -> Option<Arc<Studio>> {
        let root = self.active_root()?;
        self.slots.lock().get(&root).map(|s| s.studio.clone())
    }

    pub fn get(&self, root: &Path) -> Option<Arc<Studio>> {
        self.slots.lock().get(root).map(|s| s.studio.clone())
    }

    /// Open engines: `(root, studio, active, last activity ms)`.
    pub fn loaded(&self) -> Vec<(PathBuf, Arc<Studio>, bool, i64)> {
        self.slots.lock().iter().map(|(r, s)| (r.clone(), s.studio.clone(), s.active.load(Ordering::SeqCst), s.last_activity.load(Ordering::SeqCst))).collect()
    }

    /// A per-project event channel. Events go to the UI unchanged while `root` is active,
    /// otherwise through [`background_event`]. Must be called inside a tokio runtime.
    fn channel(&self, root: &Path) -> (EventTx, Arc<AtomicBool>, Arc<AtomicI64>, tokio::task::JoinHandle<()>, Option<Arc<desktop::Inbox>>) {
        let (tx, rx) = events::channel();
        let active = Arc::new(AtomicBool::new(false));
        let last = Arc::new(AtomicI64::new(now_ms()));
        let (ui, a2, l2, name) = (self.ui.clone(), active.clone(), last.clone(), display_name(root));
        let inbox = self.wake.as_ref().map(desktop::Inbox::new);
        let route = inbox.clone();
        let h = tokio::spawn(async move {
            while let Ok(ev) = rx.recv().await {
                if is_activity(&ev) {
                    l2.store(now_ms(), Ordering::SeqCst);
                }
                let out = match &route {
                    Some(queue) => queue.route(&a2, &name, ev),
                    None if a2.load(Ordering::SeqCst) => Some(ev),
                    None => background_event(&name, &ev),
                };
                if let Some(e) = out {
                    if ui.send(e).await.is_err() {
                        break;
                    }
                }
            }
        });
        (tx, active, last, h, inbox)
    }

    /// Make `root` the active project. `open` creates its engine when it is not open yet (it
    /// gets the project's event sender); the project being left gets `policy`; background
    /// engines beyond `max_background` are closed (oldest idle first).
    pub async fn activate<F, Fut>(&self, root: &Path, policy: BackgroundPolicy, max_background: usize, open: F) -> Result<(Arc<Studio>, Switch)>
    where
        F: FnOnce(EventTx) -> Fut,
        Fut: std::future::Future<Output = Result<Arc<Studio>>>,
    {
        let mut sw = Switch::default();
        let prev = self.active_root();
        if prev.as_deref() == Some(root) {
            if let Some(s) = self.get(root) {
                sw.reused = true;
                return Ok((s, sw));
            }
        }
        // leave the previous project
        if let Some(p) = prev.filter(|p| p != root) {
            let mut close = None;
            {
                let mut slots = self.slots.lock();
                if let Some(slot) = slots.get_mut(&p) {
                    if let Some(inbox) = &slot.inbox {
                        inbox.leave(&slot.active, &display_name(&p), &self.ui);
                    } else {
                        slot.active.store(false, Ordering::SeqCst);
                    }
                    match policy {
                        BackgroundPolicy::KeepRunning => {}
                        BackgroundPolicy::Pause => {
                            slot.studio.pause_all();
                            slot.paused_by_workspace = true;
                            sw.paused.push(p.clone());
                        }
                        BackgroundPolicy::Close => close = slots.remove(&p),
                    }
                }
            }
            if let Some(slot) = close {
                slot.studio.shutdown().await;
                slot.forwarder.abort();
                sw.closed.push(p.clone());
            }
        }
        *self.active.lock() = Some(root.to_path_buf());
        // reuse an open engine
        let existing = {
            let mut slots = self.slots.lock();
            slots.get_mut(root).map(|slot| {
                slot.active.store(true, Ordering::SeqCst);
                let resume = std::mem::take(&mut slot.paused_by_workspace);
                (slot.studio.clone(), resume)
            })
        };
        let studio = match existing {
            Some((s, resume)) => {
                sw.reused = true;
                if resume {
                    s.resume_all();
                    sw.resumed = true;
                }
                s
            }
            None => {
                let (tx, active, last, forwarder, inbox) = self.channel(root);
                active.store(true, Ordering::SeqCst);
                let s = match open(tx).await {
                    Ok(s) => s,
                    Err(e) => {
                        forwarder.abort();
                        *self.active.lock() = None;
                        return Err(e);
                    }
                };
                self.slots.lock().insert(root.to_path_buf(), Slot { studio: s.clone(), active, last_activity: last, paused_by_workspace: false, forwarder, inbox });
                s
            }
        };
        sw.closed.extend(self.trim(max_background).await);
        Ok((studio, sw))
    }

    /// Close background engines beyond `max`: idle ones (no running agent turn) first, oldest
    /// activity first. Busy engines are never closed here.
    async fn trim(&self, max: usize) -> Vec<PathBuf> {
        let victims: Vec<Slot> = {
            let mut slots = self.slots.lock();
            let mut bg: Vec<(PathBuf, i64)> = slots.iter().filter(|(_, s)| !s.active.load(Ordering::SeqCst) && s.studio.running_count() == 0).map(|(r, s)| (r.clone(), s.last_activity.load(Ordering::SeqCst))).collect();
            let background_total = slots.values().filter(|s| !s.active.load(Ordering::SeqCst)).count();
            if background_total <= max {
                return vec![];
            }
            bg.sort_by_key(|(_, t)| *t);
            bg.into_iter().take(background_total - max).filter_map(|(r, _)| slots.remove(&r)).collect()
        };
        let mut closed = vec![];
        for slot in victims {
            closed.push(slot.studio.paths.root.clone());
            slot.studio.shutdown().await;
            slot.forwarder.abort();
        }
        closed
    }

    /// Shut one engine down (not the active one).
    pub async fn close(&self, root: &Path) -> Result<()> {
        if self.active_root().as_deref() == Some(root) {
            bail!("switch to another project before closing the active one");
        }
        let slot = self.slots.lock().remove(root);
        if let Some(slot) = slot {
            slot.studio.shutdown().await;
            slot.forwarder.abort();
        }
        Ok(())
    }

    pub async fn shutdown_all(&self) {
        let slots: Vec<Slot> = std::mem::take(&mut *self.slots.lock()).into_values().collect();
        *self.active.lock() = None;
        for s in slots {
            s.studio.shutdown().await;
            s.forwarder.abort();
        }
    }

    /// Pause every open project (workspace daily cap); returns how many were paused.
    pub fn pause_everything(&self, reason: &str) -> usize {
        let slots = self.slots.lock();
        for s in slots.values() {
            s.studio.gate.pause_manual(reason);
        }
        slots.len()
    }
}

// ------------------------------------------------------------------ status

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ProjectStatus {
    pub name: String,
    pub root: PathBuf,
    pub exists: bool,
    /// The studio bundle is installed (`.gamedev-agent/GLOBAL_RULES.md`).
    pub initialized: bool,
    pub unity_version: Option<String>,
    pub bridge_online: bool,
    /// An engine is open for it in this app.
    pub loaded: bool,
    pub active: bool,
    pub running_agents: usize,
    /// Blueprints waiting for your approval.
    pub open_gates: usize,
    /// Assets waiting in the Tier-2 review.
    pub pending_reviews: usize,
    pub last_activity_ms: Option<i64>,
    pub today_tokens: i64,
}

/// Local midnight today (the daily caps' day boundary).
pub fn today_start_ms() -> i64 {
    crate::budget::day_start_ms(now_ms(), &jiff::tz::TimeZone::system())
}

pub fn unity_version(root: &Path) -> Option<String> {
    std::fs::read_to_string(root.join("ProjectSettings/ProjectVersion.txt")).ok()?.lines().find_map(|l| l.strip_prefix("m_EditorVersion:").map(|v| v.trim().to_owned()))
}

/// Status of one listed project; `loaded` = `(studio, active, last activity)` when its engine is open.
pub fn project_status(entry: &ProjectEntry, loaded: Option<(&Studio, bool, i64)>, day_start_ms: i64, count_cached: bool) -> ProjectStatus {
    let root = &entry.path;
    let mut st = ProjectStatus { name: entry.name.clone(), root: root.clone(), exists: root.is_dir(), ..Default::default() };
    if !st.exists {
        return st;
    }
    st.initialized = root.join(".gamedev-agent/GLOBAL_RULES.md").is_file();
    st.unity_version = unity_version(root);
    st.bridge_online = crate::unity::UnityBridge::new(root, None).is_online();
    let db_path = root.join(".gamedev-studio/studio.db");
    let opened;
    let db: Option<&Db> = match loaded {
        Some((s, active, last)) => {
            st.loaded = true;
            st.active = active;
            st.running_agents = s.running_count();
            st.last_activity_ms = Some(last);
            Some(&s.db)
        }
        None if db_path.is_file() => {
            // A second UI may be reading a supervised host's project. Opening a
            // status card must never migrate, initialize or write its database.
            opened = Db::open_read_only(&db_path).ok();
            opened.as_ref()
        }
        None => None,
    };
    if let Some(db) = db {
        if let Ok(ideas) = db.ideas() {
            st.open_gates = ideas.iter().filter(|i| i.gate == GateState::AwaitingApproval).count();
            if st.last_activity_ms.is_none() {
                st.last_activity_ms = ideas.iter().map(|i| i.created_ms).max();
            }
        }
        st.pending_reviews = db.review_items(Some(crate::db::ReviewStatus::Pending)).map(|v| v.len()).unwrap_or(0);
        st.today_tokens = crate::budget::spend_since(db, day_start_ms, None, count_cached).unwrap_or(0);
    }
    st
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Totals {
    pub projects: usize,
    pub open_engines: usize,
    pub running_agents: usize,
    pub open_gates: usize,
    pub pending_reviews: usize,
    pub today_tokens: i64,
}

pub fn totals(statuses: &[ProjectStatus]) -> Totals {
    Totals {
        projects: statuses.len(),
        open_engines: statuses.iter().filter(|s| s.loaded).count(),
        running_agents: statuses.iter().map(|s| s.running_agents).sum(),
        open_gates: statuses.iter().map(|s| s.open_gates).sum(),
        pending_reviews: statuses.iter().map(|s| s.pending_reviews).sum(),
        today_tokens: statuses.iter().map(|s| s.today_tokens).sum(),
    }
}

/// Workspace daily cap check: `Some(reason)` when every project should pause.
pub fn workspace_cap_reason(cfg: &WorkspaceConfig, today_tokens: i64) -> Option<String> {
    let cap = cfg.daily_cap?;
    (today_tokens >= cap).then(|| format!("Workspace token budget: {} of {} tokens used today across all projects", crate::usage::fmt_tokens(today_tokens), crate::usage::fmt_tokens(cap)))
}

/// Effective budget of each project (machine caps + that project's `[budget]` override).
pub fn project_budgets(cfg: &StudioConfig) -> Vec<(PathBuf, crate::budget::BudgetConfig)> {
    cfg.projects
        .iter()
        .map(|p| {
            let ov = crate::budget::load_override(&p.path).ok().flatten();
            (p.path.clone(), crate::budget::effective(&cfg.budget, ov.as_ref()))
        })
        .collect()
}

pub fn remove_project(cfg: &mut StudioConfig, root: &Path) -> bool {
    let before = cfg.projects.len();
    cfg.projects.retain(|p| p.path != root);
    if cfg.last_project.as_deref() == Some(root) {
        cfg.last_project = cfg.projects.first().map(|p| p.path.clone());
    }
    cfg.projects.len() != before
}

// ------------------------------------------------------------------ shared asset library

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub struct Provenance {
    pub source_project: String,
    /// Project-relative path it was promoted from.
    pub source_path: String,
    pub license: String,
    /// Where it originally came from: `own work`, `cc0: Poly Haven`, `generated: OpenAI` …
    pub origin: String,
    pub credit: String,
    pub promoted_ms: i64,
    /// File → SHA-256.
    pub sha256: BTreeMap<String, String>,
    pub notes: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedAsset {
    pub id: String,
    pub name: String,
    pub kind: AssetKind,
    /// Files in the asset folder (main file first).
    pub files: Vec<String>,
    pub tags: Vec<String>,
    pub provenance: Provenance,
}

impl SharedAsset {
    pub fn dir(&self, lib: &Path) -> PathBuf {
        lib.join(self.kind.staging_dir()).join(&self.id)
    }
}

fn slug(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_matches('-').chars().take(48).collect()
}

fn sha256(p: &Path) -> Result<String> {
    crate::review::sha256_file(p)
}

/// Licence + origin of a project file: its `<file>.provenance.json` sidecar (generated / fetched
/// assets), a `Docs/CREDITS.md` line naming it, else own work.
pub fn detect_license(project_root: &Path, rel: &str) -> (String, String, String) {
    let abs = project_root.join(rel);
    let sidecar = PathBuf::from(format!("{}.provenance.json", abs.display()));
    if let Ok(t) = std::fs::read_to_string(&sidecar) {
        if let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) {
            let lic = v["license"].as_str().or(v["licence"].as_str()).unwrap_or("").to_owned();
            let origin = v["provider"].as_str().or(v["source"].as_str()).or(v["model"].as_str()).map(|p| format!("generated/fetched: {p}")).unwrap_or_else(|| "see provenance sidecar".into());
            let credit = v["credit"].as_str().or(v["author"].as_str()).unwrap_or("").to_owned();
            return (if lic.is_empty() { "see provenance (provider terms)".into() } else { lic }, origin, credit);
        }
    }
    let file = Path::new(rel).file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default();
    if let Ok(credits) = std::fs::read_to_string(project_root.join("Docs/CREDITS.md")) {
        if let Some(line) = credits.lines().find(|l| !file.is_empty() && l.contains(&file)) {
            let lower = line.to_ascii_lowercase();
            let lic = if lower.contains("cc0") {
                "CC0 1.0"
            } else if lower.contains("cc-by") || lower.contains("cc by") {
                "CC BY (attribution required)"
            } else {
                "see Docs/CREDITS.md"
            };
            return (lic.into(), "credited in Docs/CREDITS.md".into(), line.trim().trim_start_matches(['-', '*', ' ']).to_owned());
        }
    }
    let project = project_root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    (format!("Own work (made in {project})"), "own work".into(), String::new())
}

/// Copy a project asset (+ sidecars with the same stem, never `.meta`) into the shared library.
pub fn promote(lib: &Path, project_root: &Path, rel: &str, kind: AssetKind, tags: &[String], notes: &str) -> Result<SharedAsset> {
    let rel = rel.replace('\\', "/");
    if rel.split('/').any(|c| c == "..") || Path::new(&rel).is_absolute() {
        bail!("bad asset path `{rel}`");
    }
    let src = project_root.join(&rel);
    if !src.is_file() {
        bail!("{rel} does not exist in this project");
    }
    let stem = src.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let name = stem.clone();
    let main_sha = sha256(&src)?;
    let id = format!("{}-{}", slug(&name), &main_sha[..8]);
    let dir = lib.join(kind.staging_dir()).join(&id);
    if dir.join("asset.json").is_file() {
        bail!("this exact asset is already in the shared library ({id})");
    }
    std::fs::create_dir_all(&dir)?;
    let mut files = vec![];
    let mut shas = BTreeMap::new();
    let main_name = src.file_name().unwrap().to_string_lossy().into_owned();
    std::fs::copy(&src, dir.join(&main_name))?;
    shas.insert(main_name.clone(), main_sha);
    files.push(main_name);
    if let Some(parent) = src.parent() {
        let mut side: Vec<PathBuf> = std::fs::read_dir(parent)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.is_file() && p != &src)
            .filter(|p| p.file_name().map(|n| n.to_string_lossy().starts_with(&format!("{stem}."))).unwrap_or(false) || p.file_stem().map(|s| s.to_string_lossy().starts_with(&format!("{stem}_"))).unwrap_or(false))
            .filter(|p| !p.extension().is_some_and(|x| x.eq_ignore_ascii_case("meta")))
            .collect();
        side.sort();
        for p in side.into_iter().take(32) {
            let n = p.file_name().unwrap().to_string_lossy().into_owned();
            std::fs::copy(&p, dir.join(&n))?;
            shas.insert(n.clone(), sha256(&p)?);
            files.push(n);
        }
    }
    let (license, origin, credit) = detect_license(project_root, &rel);
    std::fs::write(dir.join("LICENSE.txt"), format!("{license}\n\nOrigin: {origin}\n{}", if credit.is_empty() { String::new() } else { format!("Credit: {credit}\n") }))?;
    let asset = SharedAsset {
        id,
        name,
        kind,
        files,
        tags: tags.to_vec(),
        provenance: Provenance {
            source_project: project_root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            source_path: rel,
            license,
            origin,
            credit,
            promoted_ms: now_ms(),
            sha256: shas,
            notes: notes.to_owned(),
        },
    };
    std::fs::write(dir.join("asset.json"), serde_json::to_vec_pretty(&asset)?)?;
    Ok(asset)
}

pub fn list_shared(lib: &Path) -> Vec<SharedAsset> {
    let mut out = vec![];
    let Ok(kinds) = std::fs::read_dir(lib) else { return out };
    for k in kinds.flatten() {
        let Ok(items) = std::fs::read_dir(k.path()) else { continue };
        for it in items.flatten() {
            if let Ok(t) = std::fs::read(it.path().join("asset.json")) {
                if let Ok(a) = serde_json::from_slice::<SharedAsset>(&t) {
                    out.push(a);
                }
            }
        }
    }
    out.sort_by(|a, b| b.provenance.promoted_ms.cmp(&a.provenance.promoted_ms).then(a.id.cmp(&b.id)));
    out
}

pub fn find_shared(lib: &Path, id: &str) -> Result<SharedAsset> {
    if id.is_empty() || !id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        bail!("bad shared asset id `{id}`");
    }
    list_shared(lib).into_iter().find(|a| a.id == id).with_context(|| format!("no shared asset `{id}`"))
}

/// Simple token search over name, tags, kind and provenance.
pub fn search_shared(lib: &Path, query: &str, kind: Option<AssetKind>) -> Vec<SharedAsset> {
    let q: Vec<String> = query.split_whitespace().map(|w| w.to_ascii_lowercase()).collect();
    let mut hits: Vec<(usize, SharedAsset)> = list_shared(lib)
        .into_iter()
        .filter(|a| kind.is_none_or(|k| a.kind == k))
        .filter_map(|a| {
            if q.is_empty() {
                return Some((0, a));
            }
            let hay = format!("{} {} {} {} {}", a.name, a.tags.join(" "), a.kind.staging_dir(), a.provenance.source_project, a.provenance.origin).to_ascii_lowercase();
            let score = q.iter().filter(|w| hay.contains(w.as_str())).count();
            (score > 0).then_some((score, a))
        })
        .collect();
    hits.sort_by_key(|h| std::cmp::Reverse(h.0));
    hits.into_iter().map(|(_, a)| a).collect()
}

/// Copy a shared asset into `<worktree>/<staging_rel>/<name>/` with a provenance sidecar; returns
/// the staged project-relative paths (main file first). The caller submits it for review.
pub fn stage_shared(lib: &Path, asset: &SharedAsset, worktree: &Path, staging_rel: &str) -> Result<Vec<String>> {
    if staging_rel.split('/').any(|c| c == "..") || !staging_rel.starts_with("_Staging/") {
        bail!("shared assets are staged under _Staging/ only");
    }
    let src_dir = asset.dir(lib);
    let rel_dir = format!("{}/{}", staging_rel.trim_end_matches('/'), asset.name);
    let dest = worktree.join(&rel_dir);
    std::fs::create_dir_all(&dest)?;
    let mut out = vec![];
    for f in &asset.files {
        if f.contains('/') || f.contains('\\') || f == ".." {
            bail!("bad file name in the shared library: {f}");
        }
        let s = src_dir.join(f);
        let got = sha256(&s)?;
        if asset.provenance.sha256.get(f).is_some_and(|want| *want != got) {
            bail!("{f} in the shared library changed after it was promoted (checksum mismatch) — promote it again");
        }
        std::fs::copy(&s, dest.join(f))?;
        out.push(format!("{rel_dir}/{f}"));
    }
    if let Some(main) = asset.files.first() {
        let side = dest.join(format!("{main}.provenance.json"));
        if !side.exists() {
            std::fs::write(&side, serde_json::to_vec_pretty(&serde_json::json!({
                "source": "shared-library", "sharedAssetId": asset.id, "license": asset.provenance.license, "origin": asset.provenance.origin,
                "credit": asset.provenance.credit, "sourceProject": asset.provenance.source_project, "sourcePath": asset.provenance.source_path,
            }))?)?;
        }
    }
    Ok(out)
}

/// Prompt for the asset agent that imports a shared asset through the normal review gate.
pub fn import_prompt(asset: &SharedAsset) -> String {
    format!(
        "Import the shared library asset `{id}` (“{name}”, {kind}, licence: {lic}, from project {proj}) into this project: call `shared_library_import {{id:\"{id}\"}}`, check it like any other asset (budgets / style / audio checks for its kind), then `submit_for_review` the main file. Do not change it unless a check fails.",
        id = asset.id,
        name = asset.name,
        kind = asset.kind.staging_dir(),
        lic = asset.provenance.license,
        proj = asset.provenance.source_project
    )
}

// ------------------------------------------------------------------ shared kits

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SharedKit {
    pub id: String,
    pub title: String,
    pub description: String,
    pub source_project: String,
    pub source_folder: String,
    /// Relative to the kit folder.
    pub files: Vec<String>,
    pub exported_ms: i64,
}

const KIT_EXTS: &[&str] = &["cs", "asmdef", "asmref", "uxml", "uss", "md", "txt", "json", "shader", "hlsl", "cginc", "inputactions"];
pub const KIT_INSTALL_DIR: &str = "Assets/_Project/Scripts/Shared";

fn valid_kit_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 48 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

fn collect_kit_files(dir: &Path, base: &Path, out: &mut Vec<String>, depth: usize) {
    if depth > 8 || out.len() > 500 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let p = e.path();
        let n = e.file_name().to_string_lossy().into_owned();
        if n.starts_with('.') {
            continue;
        }
        if p.is_dir() {
            collect_kit_files(&p, base, out, depth + 1);
        } else if p.extension().map(|x| x.to_string_lossy().to_ascii_lowercase()).is_some_and(|x| KIT_EXTS.contains(&x.as_str())) {
            if let Ok(r) = p.strip_prefix(base) {
                out.push(r.to_string_lossy().replace('\\', "/"));
            }
        }
    }
}

/// Export a project folder (scripts, asmdefs, UXML/USS …; no `.meta`, no binaries) as a kit.
pub fn export_kit(kits: &Path, project_root: &Path, folder_rel: &str, id: &str, title: &str, description: &str) -> Result<SharedKit> {
    if !valid_kit_id(id) {
        bail!("kit id must be letters, digits, - and _ (≤ 48)");
    }
    let folder_rel = folder_rel.replace('\\', "/").trim_end_matches('/').to_owned();
    if !folder_rel.starts_with("Assets/") || folder_rel.split('/').any(|c| c == "..") {
        bail!("export a folder under Assets/");
    }
    let src = project_root.join(&folder_rel);
    if !src.is_dir() {
        bail!("{folder_rel} is not a folder of this project");
    }
    let mut files = vec![];
    collect_kit_files(&src, &src, &mut files, 0);
    if files.is_empty() {
        bail!("{folder_rel} has no scripts or UI files to share");
    }
    let dir = kits.join(id);
    if dir.exists() {
        std::fs::remove_dir_all(&dir)?;
    }
    for f in &files {
        let d = dir.join("files").join(f);
        std::fs::create_dir_all(d.parent().unwrap())?;
        std::fs::copy(src.join(f), &d)?;
    }
    let kit = SharedKit {
        id: id.into(),
        title: if title.trim().is_empty() { id.into() } else { title.trim().into() },
        description: description.trim().into(),
        source_project: project_root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
        source_folder: folder_rel,
        files,
        exported_ms: now_ms(),
    };
    std::fs::write(dir.join("kit.json"), serde_json::to_vec_pretty(&kit)?)?;
    Ok(kit)
}

pub fn list_kits(kits: &Path) -> Vec<SharedKit> {
    let mut out: Vec<SharedKit> = std::fs::read_dir(kits)
        .map(|rd| rd.flatten().filter_map(|e| std::fs::read(e.path().join("kit.json")).ok()).filter_map(|b| serde_json::from_slice(&b).ok()).collect())
        .unwrap_or_default();
    out.sort_by(|a, b| a.id.cmp(&b.id));
    out
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KitInstall {
    pub written: Vec<String>,
    pub unchanged: Vec<String>,
    /// Existing files that differ (you edited them): left alone.
    pub kept: Vec<String>,
}

/// Install a shared kit into `<root>/Assets/_Project/Scripts/Shared/<id>/`.
pub fn install_kit(kits: &Path, id: &str, root: &Path) -> Result<KitInstall> {
    if !valid_kit_id(id) {
        bail!("bad kit id `{id}`");
    }
    let kit: SharedKit = serde_json::from_slice(&std::fs::read(kits.join(id).join("kit.json")).with_context(|| format!("no shared kit `{id}`"))?)?;
    let mut rep = KitInstall::default();
    for f in &kit.files {
        if f.split('/').any(|c| c == ".." || c.is_empty()) {
            bail!("bad file in kit: {f}");
        }
        let src = kits.join(id).join("files").join(f);
        let rel = format!("{KIT_INSTALL_DIR}/{id}/{f}");
        let dest = root.join(&rel);
        let new = std::fs::read(&src)?;
        match std::fs::read(&dest) {
            Ok(old) if old == new => rep.unchanged.push(rel),
            Ok(_) => rep.kept.push(rel),
            Err(_) => {
                std::fs::create_dir_all(dest.parent().unwrap())?;
                std::fs::write(&dest, &new)?;
                rep.written.push(rel);
            }
        }
    }
    Ok(rep)
}

/// Move a project plugin (`.gamedev-agent/plugins/<name>`) to the machine plugin store so every
/// project can enable it. Refuses to replace a different machine plugin of the same name.
pub fn export_plugin(project_root: &Path, name: &str, machine: &Path) -> Result<PathBuf> {
    if !valid_kit_id(name) {
        bail!("bad plugin name `{name}`");
    }
    let src = crate::plugins::project_dir(project_root).join(name);
    crate::plugins::load_plugin(&src, crate::plugins::Scope::Project).with_context(|| format!("{name} is not a valid project plugin"))?;
    let dest = machine.join(name);
    if dest.exists() {
        let same = crate::plugins::content_hash(&src).ok() == crate::plugins::content_hash(&dest).ok();
        if !same {
            bail!("a different machine plugin named `{name}` already exists — rename one of them");
        }
        return Ok(dest);
    }
    copy_dir(&src, &dest, 0)?;
    Ok(dest)
}

fn copy_dir(src: &Path, dest: &Path, depth: usize) -> Result<()> {
    if depth > 8 {
        bail!("plugin folder too deep");
    }
    std::fs::create_dir_all(dest)?;
    for e in std::fs::read_dir(src)?.flatten() {
        let p = e.path();
        let d = dest.join(e.file_name());
        if p.is_dir() {
            copy_dir(&p, &d, depth + 1)?;
        } else if p.is_file() {
            std::fs::copy(&p, &d)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::StudioConfig;
    use crate::events::channel;

    fn paused(s: &Studio) -> bool {
        matches!(s.gate.status(), crate::resilience::GateStatus::Paused { .. })
    }

    #[tokio::test]
    async fn switching_projects_applies_the_background_policy() {
        let (ui, ui_rx) = channel();
        let engines = Engines::new(ui);
        let a = crate::worktree::tests::init_repo();
        let b = crate::worktree::tests::init_repo();
        let (ra, rb) = (a.path().to_path_buf(), b.path().to_path_buf());
        let opener = |root: PathBuf| move |tx: EventTx| async move { Studio::open(&root, StudioConfig::default(), tx).await };

        let (sa, sw) = engines.activate(&ra, BackgroundPolicy::Pause, 3, opener(ra.clone())).await.unwrap();
        assert!(!sw.reused && engines.active_root() == Some(ra.clone()));
        // active project's events reach the UI unchanged
        sa.emit(StudioEvent::log(Level::Debug, "x", "hello from A"));
        let got = tokio::time::timeout(std::time::Duration::from_secs(5), ui_rx.recv()).await.unwrap().unwrap();
        assert!(matches!(got, StudioEvent::Log { ref message, .. } if message == "hello from A"));

        // switch to B: A is paused (no new turns), stays open, its events are filtered
        let (sb, sw) = engines.activate(&rb, BackgroundPolicy::Pause, 3, opener(rb.clone())).await.unwrap();
        assert_eq!(sw.paused, vec![ra.clone()]);
        assert!(paused(&sa), "A paused");
        assert!(!paused(&sb));
        sa.emit(StudioEvent::log(Level::Debug, "x", "A chatter"));
        sa.emit(StudioEvent::Toast { title: "Build done".into(), body: "ok".into() });
        let got = tokio::time::timeout(std::time::Duration::from_secs(5), ui_rx.recv()).await.unwrap().unwrap();
        let a_name = display_name(&ra);
        assert!(matches!(got, StudioEvent::Toast { ref title, .. } if *title == format!("[{a_name}] Build done")), "{got:?}");
        assert_eq!(engines.loaded().len(), 2);

        // back to A: same engine, resumed because the workspace paused it
        let (sa2, sw) = engines.activate(&ra, BackgroundPolicy::KeepRunning, 3, |_tx| async { panic!("must reuse the open engine") }).await.unwrap();
        assert!(sw.reused && sw.resumed && Arc::ptr_eq(&sa, &sa2));
        assert!(!paused(&sa));
        assert!(!paused(&sb), "KeepRunning leaves B running");

        // Close policy shuts the project you leave
        let (_, sw) = engines.activate(&rb, BackgroundPolicy::Close, 3, |_tx| async { panic!("B is open") }).await.unwrap();
        assert_eq!(sw.closed, vec![ra.clone()]);
        assert!(engines.get(&ra).is_none() && engines.loaded().len() == 1);
        assert!(engines.close(&rb).await.is_err(), "the active project cannot be closed");
        engines.shutdown_all().await;
        assert!(engines.active().is_none());
    }

    #[tokio::test]
    async fn project_auto_hold_does_not_follow_the_selected_tab() {
        let (ui, _rx) = channel();
        let engines = Engines::new(ui);
        let a = crate::worktree::tests::init_repo();
        let b = crate::worktree::tests::init_repo();
        let open = |root: PathBuf| move |tx: EventTx| async move {
            Studio::open(&root, StudioConfig::default(), tx).await
        };
        let policy = BackgroundPolicy::KeepRunning;
        let (first, _) = engines.activate(a.path(), policy, 3, open(a.path().into())).await.unwrap();
        first.db.meta_set("account-auto-enabled", "yes").unwrap();
        let (second, _) = engines.activate(b.path(), policy, 3, open(b.path().into())).await.unwrap();
        assert!(first.project_auto_active() && !second.project_auto_active());
        second.db.meta_set("account-auto-enabled", "yes").unwrap();
        assert!(first.project_auto_active() && second.project_auto_active());
        assert!(!paused(&first) && !paused(&second));
        first.db.meta_set("account-auto-hold", "yes").unwrap();
        assert!(!first.project_auto_active() && first.project_auto_enabled());
        assert!(second.project_auto_active());
        assert!(crate::engine::ProjectLease::try_acquire(a.path()).unwrap().is_none());
        assert!(crate::engine::ProjectLease::try_acquire(b.path()).unwrap().is_none());
        engines.shutdown_all().await;
    }

    #[tokio::test]
    async fn background_engines_are_capped() {
        let (ui, _rx) = channel();
        let engines = Engines::new(ui);
        let repos: Vec<tempfile::TempDir> = (0..4).map(|_| crate::worktree::tests::init_repo()).collect();
        for r in &repos {
            let root = r.path().to_path_buf();
            let r2 = root.clone();
            engines.activate(&root, BackgroundPolicy::KeepRunning, 1, move |tx| async move { Studio::open(&r2, StudioConfig::default(), tx).await }).await.unwrap();
        }
        // 1 active + at most 1 in the background
        assert_eq!(engines.loaded().len(), 2);
        assert!(engines.get(repos[3].path()).is_some() && engines.get(repos[2].path()).is_some());
        engines.shutdown_all().await;
    }

    #[test]
    fn background_event_filter() {
        assert!(background_event("P", &StudioEvent::log(Level::Info, "x", "y")).is_none());
        assert!(background_event("P", &StudioEvent::BacklogChanged).is_none());
        match background_event("P", &StudioEvent::log(Level::Error, "unity", "boom")) {
            Some(StudioEvent::Log { source, level: Level::Error, .. }) => assert_eq!(source, "P/unity"),
            other => panic!("{other:?}"),
        }
        assert!(matches!(background_event("P", &StudioEvent::Gate { idea: "i".into(), state: GateState::AwaitingApproval }), Some(StudioEvent::Log { .. })));
        assert!(background_event("P", &StudioEvent::Gate { idea: "i".into(), state: GateState::Drafting }).is_none());
    }

    #[test]
    fn unloaded_project_status_reads_during_rollback_mode_transaction() -> anyhow::Result<()> {
        let project = tempfile::tempdir()?;
        let db_path = project.path().join(".gamedev-studio/studio.db");
        {
            let db = Db::open(&db_path)?;
            let idea = db.create_idea("Grapple", "Add a grapple", "full-feature", None)?;
            db.set_gate(&idea, GateState::AwaitingApproval)?;
        }
        let reader = rusqlite::Connection::open(&db_path)?;
        reader.pragma_update(None, "journal_mode", "DELETE")?;
        reader.execute_batch("BEGIN")?;
        let count: i64 = reader.query_row("SELECT COUNT(*) FROM ideas", [], |row| row.get(0))?;
        assert_eq!(count, 1);

        let entry = ProjectEntry { name: "Grapple lab".into(), path: project.path().into() };
        let status = project_status(&entry, None, 0, false);
        assert_eq!(status.open_gates, 1);
        assert!(status.last_activity_ms.is_some());
        reader.execute_batch("COMMIT")?;
        let mode: String = reader.pragma_query_value(None, "journal_mode", |row| row.get(0))?;
        assert_eq!(mode, "delete");
        Ok(())
    }

    #[test]
    fn status_and_per_project_budgets_are_separate() {
        let a = crate::worktree::tests::init_repo();
        let b = crate::worktree::tests::init_repo();
        for (repo, tokens) in [(&a, 1000i64), (&b, 250)] {
            std::fs::create_dir_all(repo.path().join("ProjectSettings")).unwrap();
            std::fs::write(repo.path().join("ProjectSettings/ProjectVersion.txt"), "m_EditorVersion: 6000.7.0f1\nm_EditorVersionWithRevision: x\n").unwrap();
            let db = Db::open(&repo.path().join(".gamedev-studio/studio.db")).unwrap();
            db.with(|c| c.execute("INSERT INTO token_ledger(ts_ms,thread_id,idea_id,task_id,role,input,cached_input,output) VALUES(?1,'t',NULL,NULL,'unity-systems',?2,0,0)", rusqlite::params![now_ms(), tokens]).map(|_| ())).unwrap();
            let idea = db.create_idea("Grapple", "add a grapple", "Full-Feature", None).unwrap();
            db.set_gate(&idea, GateState::AwaitingApproval).unwrap();
        }
        std::fs::write(b.path().join(".gamedev-agent-placeholder"), "").unwrap();
        let entry = |r: &tempfile::TempDir| ProjectEntry { name: display_name(r.path()), path: r.path().to_path_buf() };
        let sa = project_status(&entry(&a), None, 0, false);
        let sb = project_status(&entry(&b), None, 0, false);
        assert_eq!((sa.today_tokens, sb.today_tokens), (1000, 250), "each project's own ledger");
        assert_eq!((sa.open_gates, sa.unity_version.as_deref()), (1, Some("6000.7.0f1")));
        assert!(!sa.loaded && !sa.bridge_online && !sa.initialized && sa.last_activity_ms.is_some());
        let t = totals(&[sa, sb]);
        assert_eq!((t.projects, t.today_tokens, t.open_gates), (2, 1250, 2));
        let cfg = WorkspaceConfig { daily_cap: Some(1200), ..Default::default() };
        assert!(workspace_cap_reason(&cfg, t.today_tokens).unwrap().starts_with("Workspace token budget"));
        assert!(workspace_cap_reason(&cfg, 1000).is_none());
        assert!(workspace_cap_reason(&WorkspaceConfig::default(), 1 << 40).is_none());
        // per-project [budget] overrides apply to that project only
        std::fs::create_dir_all(b.path().join(".gamedev-agent")).unwrap();
        std::fs::write(b.path().join(".gamedev-agent/project.toml"), "[budget]\ndaily_cap = 5000\n").unwrap();
        let mut sc = StudioConfig::default();
        sc.add_project(a.path());
        sc.add_project(b.path());
        sc.budget.daily_cap = Some(100_000);
        let caps: BTreeMap<PathBuf, Option<i64>> = project_budgets(&sc).into_iter().map(|(p, c)| (p, c.daily_cap)).collect();
        assert_eq!(caps[a.path()], Some(100_000));
        assert_eq!(caps[b.path()], Some(5000));
        assert!(remove_project(&mut sc, a.path()) && sc.projects.len() == 1 && sc.last_project.as_deref() == Some(b.path()));
        let missing = project_status(&ProjectEntry { name: "gone".into(), path: a.path().join("nope") }, None, 0, false);
        assert!(!missing.exists);
    }

    #[test]
    fn shared_library_promote_search_and_stage_keep_provenance() {
        let proj = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let lib = tempfile::tempdir().unwrap();
        let dir = proj.path().join("Assets/_Project/Art/Models/idea-1");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("SM_Crate.fbx"), b"fbx-bytes").unwrap();
        std::fs::write(dir.join("SM_Crate.fbx.meta"), b"guid").unwrap();
        std::fs::write(dir.join("SM_Crate_Albedo.png"), b"png").unwrap();
        std::fs::write(dir.join("SM_Crate.fbx.provenance.json"), br#"{"provider":"Poly Haven","license":"CC0 1.0","credit":"Poly Haven"}"#).unwrap();
        std::fs::write(dir.join("Other.fbx"), b"x").unwrap();
        let a = promote(lib.path(), proj.path(), "Assets/_Project/Art/Models/idea-1/SM_Crate.fbx", AssetKind::Model, &["prop".into(), "wood".into()], "nice crate").unwrap();
        assert_eq!(a.files, vec!["SM_Crate.fbx", "SM_Crate.fbx.provenance.json", "SM_Crate_Albedo.png"], "sidecars travel, .meta never");
        assert_eq!(a.provenance.license, "CC0 1.0");
        assert!(a.provenance.origin.contains("Poly Haven"));
        assert!(a.dir(lib.path()).join("LICENSE.txt").is_file());
        assert!(promote(lib.path(), proj.path(), "Assets/_Project/Art/Models/idea-1/SM_Crate.fbx", AssetKind::Model, &[], "").is_err(), "no duplicates");
        assert!(promote(lib.path(), proj.path(), "../secret", AssetKind::Model, &[], "").is_err());
        // own work without a sidecar
        std::fs::create_dir_all(proj.path().join("Assets/_Project/Audio/i")).unwrap();
        std::fs::write(proj.path().join("Assets/_Project/Audio/i/sfx_jump.wav"), b"wav").unwrap();
        let s = promote(lib.path(), proj.path(), "Assets/_Project/Audio/i/sfx_jump.wav", AssetKind::Audio, &[], "").unwrap();
        assert!(s.provenance.license.starts_with("Own work"));

        assert_eq!(search_shared(lib.path(), "wood crate", None).first().map(|x| x.id.clone()), Some(a.id.clone()));
        assert_eq!(search_shared(lib.path(), "", Some(AssetKind::Audio)).len(), 1);
        assert!(search_shared(lib.path(), "spaceship", None).is_empty());
        assert_eq!(find_shared(lib.path(), &a.id).unwrap(), a);
        assert!(find_shared(lib.path(), "../x").is_err());

        let staged = stage_shared(lib.path(), &a, other.path(), "_Staging/idea-9/models").unwrap();
        assert_eq!(staged[0], "_Staging/idea-9/models/SM_Crate/SM_Crate.fbx");
        let side: serde_json::Value = serde_json::from_slice(&std::fs::read(other.path().join("_Staging/idea-9/models/SM_Crate/SM_Crate.fbx.provenance.json")).unwrap()).unwrap();
        assert_eq!(side["license"], "CC0 1.0", "the original sidecar travels with the asset");
        assert!(stage_shared(lib.path(), &a, other.path(), "Assets/x").is_err(), "staging only");
        // tampering is detected
        std::fs::write(a.dir(lib.path()).join("SM_Crate.fbx"), b"changed").unwrap();
        assert!(stage_shared(lib.path(), &a, other.path(), "_Staging/idea-9/models").unwrap_err().to_string().contains("checksum"));
        assert!(import_prompt(&a).contains(&format!("shared_library_import {{id:\"{}\"}}", a.id)));
    }

    #[test]
    fn shared_kits_export_install_and_keep_edits() {
        let proj = tempfile::tempdir().unwrap();
        let other = tempfile::tempdir().unwrap();
        let kits = tempfile::tempdir().unwrap();
        let src = proj.path().join("Assets/_Project/Scripts/Inventory");
        std::fs::create_dir_all(src.join("UI")).unwrap();
        std::fs::write(src.join("Inventory.cs"), "class Inventory {}").unwrap();
        std::fs::write(src.join("Inventory.cs.meta"), "guid").unwrap();
        std::fs::write(src.join("UI/Grid.uxml"), "<ui:UXML/>").unwrap();
        std::fs::write(src.join("icon.png"), "png").unwrap();
        let k = export_kit(kits.path(), proj.path(), "Assets/_Project/Scripts/Inventory/", "inventory-plus", "Inventory+", "grid inventory").unwrap();
        assert_eq!(k.files, vec!["Inventory.cs", "UI/Grid.uxml"], "scripts and UI only — no .meta, no binaries");
        assert!(export_kit(kits.path(), proj.path(), "../outside", "x", "", "").is_err());
        assert!(export_kit(kits.path(), proj.path(), "Assets/_Project/Scripts/Inventory", "bad id!", "", "").is_err());
        assert_eq!(list_kits(kits.path()), vec![k.clone()]);

        let r = install_kit(kits.path(), "inventory-plus", other.path()).unwrap();
        assert_eq!(r.written.len(), 2);
        let installed = other.path().join("Assets/_Project/Scripts/Shared/inventory-plus/Inventory.cs");
        std::fs::write(&installed, "class Inventory { /* my edit */ }").unwrap();
        let r = install_kit(kits.path(), "inventory-plus", other.path()).unwrap();
        assert_eq!((r.kept.len(), r.unchanged.len(), r.written.len()), (1, 1, 0), "your edits are kept");
        assert!(std::fs::read_to_string(&installed).unwrap().contains("my edit"));
        assert!(install_kit(kits.path(), "missing", other.path()).is_err());
    }
}
