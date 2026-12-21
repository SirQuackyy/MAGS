//! Multi-project workspace on the backend: status of every listed project, closing background
//! engines, the workspace-wide daily token cap, and the shared asset library / shared kits.

mod switch;
use super::Backend;
use anyhow::{bail, Context, Result};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use studio_core::blueprint::{self, AssetKind};
use studio_core::events::{Level, StudioEvent};
use studio_core::workspace::{self, KitInstall, ProjectStatus, SharedAsset, SharedKit, Switch};

impl Backend {
    /// Every 60 s: enforce the workspace daily cap across open projects.
    pub(super) fn start_workspace_monitor(self: &Arc<Self>) {
        let weak = Arc::downgrade(self);
        self.rt.spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(60)).await;
                let Some(this) = weak.upgrade() else { return };
                this.workspace_cap_tick();
            }
        });
    }

    pub(super) fn log_switch(&self, sw: &Switch) {
        for p in &sw.paused {
            self.log(Level::Info, "workspace", format!("{} paused in the background (switch back to resume)", p.display()));
        }
        for p in &sw.closed {
            self.log(Level::Info, "workspace", format!("{} closed (engine shut down)", p.display()));
        }
        if sw.resumed {
            self.log(Level::Info, "workspace", "resumed the agents this project had when you left it");
        }
    }

    fn day_start(&self) -> i64 {
        workspace::today_start_ms()
    }

    /// Status of every project in the workspace (open engines included).
    pub fn workspace_status(&self) -> Vec<ProjectStatus> {
        let cfg = self.config();
        let loaded = self.engines.loaded();
        let day = self.day_start();
        cfg.projects
            .iter()
            .map(|p| {
                let l = loaded.iter().find(|(r, ..)| r == &p.path).map(|(_, s, active, last)| (s.as_ref(), *active, *last));
                let mut status=workspace::project_status(p, l, day, cfg.budget.count_cached_input);
                if !status.loaded {
                    if let Some(host)=crate::worker::pulse(&p.path){status.running_agents=host.active;}
                }
                status
            })
            .collect()
    }

    fn workspace_cap_tick(&self) {
        let cfg = self.config();
        if cfg.workspace.daily_cap.is_none() {
            return;
        }
        let day = self.day_start();
        let total: i64 = self.engines.loaded().iter().map(|(_, s, ..)| studio_core::budget::spend_since(&s.db, day, None, cfg.budget.count_cached_input).unwrap_or(0)).sum();
        match workspace::workspace_cap_reason(&cfg.workspace, total) {
            Some(reason) => {
                if !self.workspace_capped.swap(true, Ordering::SeqCst) {
                    let n = self.engines.pause_everything(&reason);
                    self.log(Level::Warn, "workspace", format!("{reason} — paused {n} open project(s); raise [workspace] daily_cap in Settings or resume tomorrow"));
                    let _ = self.tx.try_send(StudioEvent::Toast { title: "Workspace budget reached".into(), body: reason });
                }
            }
            None => self.workspace_capped.store(false, Ordering::SeqCst),
        }
    }

    /// Shut a background project's engine down.
    pub fn close_project_engine(self: &Arc<Self>, root: &Path) {
        let this = self.clone();
        let root = root.to_path_buf();
        self.spawn("workspace", async move {
            let _publication=this.switch_publish.lock().await;
            this.engines.close(&root).await?;
            this.log(Level::Info, "workspace", format!("closed {}", root.display()));
            Ok(())
        });
    }

    /// Forget a project (the folder is not touched). Its engine is closed first.
    pub fn remove_project(self: &Arc<Self>, root: &Path) -> Result<()> {
        let _publication=self.switch_publish.try_lock().context("A project is switching. Refresh the list before removing it.")?;
        if self.engines.active_root().as_deref() == Some(root) {
            bail!("switch to another project before removing this one from the workspace");
        }
        let mut cfg = self.config();
        if workspace::remove_project(&mut cfg, root) {
            self.save_config(cfg);
            self.close_project_engine(root);
            self.log(Level::Info, "workspace", format!("removed {} from the workspace (files untouched)", root.display()));
        }
        Ok(())
    }

    pub fn set_background_policy(&self, policy: workspace::BackgroundPolicy) {
        let mut cfg = self.config();
        cfg.workspace.background = policy;
        self.save_config(cfg);
    }

    // ------------------------------------------------------------ shared library

    pub fn shared_library(&self) -> Option<PathBuf> {
        workspace::shared_library_dir(&self.config().workspace)
    }

    pub fn shared_assets(&self) -> Vec<SharedAsset> {
        self.shared_library().map(|d| workspace::list_shared(&d)).unwrap_or_default()
    }

    /// Promote an imported asset (Tier-2 review item) of the active project to the shared library.
    pub fn promote_review_item(&self, item_id: i64) -> Result<SharedAsset> {
        let s = self.studio().context("open a project first")?;
        let item = s.db.review_item(item_id)?.context("review item not found")?;
        let dest = item.destination.clone().context("only imported assets can be shared (accept it in Review first)")?;
        let lib = self.shared_library().context("no data folder for the shared library")?;
        let a = workspace::promote(&lib, &s.paths.root, &dest, item.kind, &[], &item.notes)?;
        self.log(Level::Info, "workspace", format!("shared {} → {} ({})", dest, a.id, a.provenance.license));
        Ok(a)
    }

    /// Import a shared asset into the active project through the normal review flow: a quick
    /// task for the asset's owner role stages it with `shared_library_import` and submits it.
    pub fn import_shared(self: &Arc<Self>, id: &str) -> Result<String> {
        let s = self.studio().context("open a project first")?;
        let lib = self.shared_library().context("no shared library")?;
        let asset = workspace::find_shared(&lib, id)?;
        let prompt = workspace::import_prompt(&asset);
        let role = asset.kind.owner();
        let mut bp = blueprint::quick_edit_blueprint(&prompt);
        bp.title = format!("Import shared asset: {}", asset.name);
        bp.activated_agents = vec![role];
        if let Some(t) = bp.tasks.first_mut() {
            t.role = role;
            t.title = format!("Import {} from the shared library", asset.name);
            t.detail = format!("{prompt}\n\nFinish with a one-line summary. If a check fails and the asset cannot be fixed quickly, reply `STATUS: BLOCKED` with the reason.");
        }
        // start_quick_task spawns the scheduler: give it the runtime context of this (UI) thread
        let _rt = self.rt.enter();
        let idea = s.start_quick_task(bp, &prompt, Some(format!("shared-library:{id}")))?;
        self.log(Level::Info, "workspace", format!("importing {} — the {} agent stages it for your review ({idea})", asset.name, role.display_name()));
        Ok(idea)
    }

    pub fn shared_kits(&self) -> Vec<SharedKit> {
        workspace::shared_kits_dir().map(|d| workspace::list_kits(&d)).unwrap_or_default()
    }

    pub fn export_kit(&self, folder: &str, id: &str, title: &str) -> Result<SharedKit> {
        let s = self.studio().context("open a project first")?;
        let kits = workspace::shared_kits_dir().context("no data folder for shared kits")?;
        let k = workspace::export_kit(&kits, &s.paths.root, folder, id, title, "")?;
        self.log(Level::Info, "workspace", format!("exported {} file(s) from {folder} as shared kit `{}`", k.files.len(), k.id));
        Ok(k)
    }

    pub fn install_kit(&self, id: &str) -> Result<KitInstall> {
        let s = self.studio().context("open a project first")?;
        let kits = workspace::shared_kits_dir().context("no shared kits")?;
        let r = workspace::install_kit(&kits, id, &s.paths.root)?;
        self.log(
            Level::Info,
            "workspace",
            format!("kit `{id}`: {} written, {} unchanged{} → {}/{id}/", r.written.len(), r.unchanged.len(), if r.kept.is_empty() { String::new() } else { format!(", {} kept (you edited them)", r.kept.len()) }, workspace::KIT_INSTALL_DIR),
        );
        Ok(r)
    }

    /// Project plugins (names) of the active project.
    pub fn project_plugins(&self) -> Vec<String> {
        let Some(s) = self.studio() else { return vec![] };
        let mut v: Vec<String> = std::fs::read_dir(studio_core::plugins::project_dir(&s.paths.root))
            .map(|rd| rd.flatten().filter(|e| e.path().join("plugin.toml").is_file()).map(|e| e.file_name().to_string_lossy().into_owned()).collect())
            .unwrap_or_default();
        v.sort();
        v
    }

    pub fn export_plugin(&self, name: &str) -> Result<PathBuf> {
        let s = self.studio().context("open a project first")?;
        let machine = studio_core::plugins::machine_dir().context("no data folder for plugins")?;
        let p = workspace::export_plugin(&s.paths.root, name, &machine)?;
        self.log(Level::Info, "workspace", format!("plugin `{name}` is now in the machine store ({}) — enable it per project in Settings → Plugins", p.display()));
        Ok(p)
    }

    /// Imported assets of the active project that can be promoted (newest first).
    pub fn promotable_assets(&self) -> Vec<(i64, AssetKind, String)> {
        let Some(s) = self.studio() else { return vec![] };
        let mut v: Vec<(i64, AssetKind, String)> = s
            .db
            .review_items(Some(studio_core::db::ReviewStatus::Imported))
            .unwrap_or_default()
            .into_iter()
            .filter_map(|i| i.destination.clone().filter(|d| s.paths.root.join(d).is_file()).map(|d| (i.id, i.kind, d)))
            .collect();
        v.sort_by_key(|x| std::cmp::Reverse(x.0));
        v.truncate(50);
        v
    }
}
