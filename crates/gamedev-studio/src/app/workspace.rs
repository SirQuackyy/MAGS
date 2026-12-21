//! Workspace tab: every game project on this machine with a status card (Unity version, bridge,
//! running agents, blueprints and assets waiting for you, today's tokens), quick switch, the
//! background policy, the shared asset library (promote from this project / import into it) and
//! shared kits / plugins. The top bar's project switcher lives here too.

use super::{StudioApp, Tab};
pub(super) mod sections;
pub(in crate::app) mod draft_owner;
mod drafts;
pub(super) mod local_request;
mod project_home;
mod saved_scene;
pub(super) mod request;
use sections::Section;
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString};
use std::path::PathBuf;
use studio_core::events::Level;
use studio_core::workspace::{BackgroundPolicy, ProjectStatus, SharedAsset, SharedKit, Totals};

use studio_core::project_library::Offer;

#[derive(Clone)]
enum LibraryItem { Asset(SharedAsset), Kit(SharedKit) }
impl LibraryItem {
    fn key(&self)->String { match self { Self::Asset(a)=>format!("asset/{}",a.id), Self::Kit(k)=>format!("kit/{}",k.id) } }
}

#[derive(Default)]
pub struct WorkspaceUi {
    pub(super) section: Section,
    request_focus: Option<request::Request>,
    pub(super) request_image_picker: Option<std::sync::Arc<()>>,
    pub(super) request_preview: Option<super::studio::request_preview::Preview>,
    saved_local_request: Option<String>,
    share_key: Option<String>,
    share_epoch: u64,
    share_offer: Option<Offer>,
    share_status: String,
    sharing: bool,
    statuses: Vec<ProjectStatus>,
    supervisors: std::collections::HashMap<PathBuf,(bool,bool,Option<crate::worker::HostPulse>)>,
    drafts: std::collections::BTreeMap<PathBuf,drafts::Saved<super::desk::Notes>>,
    totals: Totals,
    shared: Vec<SharedAsset>,
    kits: Vec<SharedKit>,
    promotable: Vec<(i64, studio_core::blueprint::AssetKind, String)>,
    plugins: Vec<String>,
    loaded_ms: i64,
    add_path: Option<Entity<TextInput>>,
    kit_folder: Option<Entity<TextInput>>,
    kit_id: Option<Entity<TextInput>>,
    filter: Option<Entity<TextInput>>,
    confirm_remove: Option<PathBuf>,
    /// Active project root last rendered (the views are reset when it changes).
    seen_root: Option<PathBuf>,
    last_scenes: std::collections::BTreeMap<PathBuf, String>,
    draft_owner: draft_owner::Owner<studio_core::engine::Studio>,
}

impl WorkspaceUi {
    pub(super) fn owns_draft(&self, studio: &std::sync::Arc<studio_core::engine::Studio>) -> bool {
        self.draft_owner.owns(Some(studio)) && self.seen_root.as_ref() == Some(&studio.paths.root)
    }
    pub(super) fn previous_root(&self) -> Option<PathBuf> { self.seen_root.clone() }
}

fn input(cx: &mut Context<StudioApp>, placeholder: &str) -> Entity<TextInput> {
    cx.new(|cx| TextInput::new(cx, placeholder, false))
}

/// "3 min ago" style label.
pub fn ago(ms: Option<i64>, now: i64) -> String {
    let Some(t) = ms else { return "no activity yet".into() };
    let s = ((now - t) / 1000).max(0);
    match s {
        0..=59 => "just now".into(),
        60..=3599 => format!("{} min ago", s / 60),
        3600..=86_399 => format!("{} h ago", s / 3600),
        _ => format!("{} d ago", s / 86_400),
    }
}

/// Other projects for the top-bar quick switch: not the active one, loaded first, then most
/// recent activity; at most `n`.
pub fn quick_switch(statuses: &[ProjectStatus], n: usize) -> Vec<&ProjectStatus> {
    let mut v: Vec<&ProjectStatus> = statuses.iter().filter(|s| !s.active && s.exists).collect();
    v.sort_by(|a, b| b.loaded.cmp(&a.loaded).then(b.last_activity_ms.cmp(&a.last_activity_ms)));
    v.truncate(n);
    v
}

impl StudioApp {
    pub(super) fn refresh_workspace(&mut self, force: bool, cx: &mut Context<Self>) {
        let now = studio_core::db::now_ms();
        if !force && now - self.workspace_ui.loaded_ms < 3000 {
            return;
        }
        self.workspace_ui.loaded_ms = now;
        let b = &self.backend;
        self.workspace_ui.statuses = b.workspace_status();
        self.workspace_ui.supervisors=self.workspace_ui.statuses.iter().filter(|st|st.exists)
            .map(|st|(st.root.clone(),(super::SessionHost::bound(&st.root),crate::worker::background_enabled(&st.root),
                (!st.loaded).then(||crate::worker::pulse(&st.root)).flatten()))).collect();
        self.workspace_ui.totals = studio_core::workspace::totals(&self.workspace_ui.statuses);
        self.workspace_ui.shared = b.shared_assets();
        self.workspace_ui.kits = b.shared_kits();
        self.workspace_ui.promotable = b.promotable_assets();
        self.workspace_ui.plugins = b.project_plugins();
        if self.workspace_ui.add_path.is_none() {
            self.workspace_ui.add_path = Some(input(cx, "Unity project folder"));
            self.workspace_ui.kit_folder = Some(input(cx, "Folder to share as a kit, e.g. Assets/_Project/Scripts/Inventory"));
            self.workspace_ui.kit_id = Some(input(cx, "kit id, e.g. inventory-plus"));
            self.workspace_ui.filter = Some(input(cx, "Search the shared library"));
        }
    }

    fn workspace_switch(&mut self, root: PathBuf, cx: &mut Context<Self>) {
        self.backend.open_project(&root);
        self.workspace_ui.loaded_ms = 0;
        cx.notify();
    }

    /// When the active project changed (from here, Setup or the tray), start the per-project
    /// views clean: lanes, feature cards and the stream are rebuilt from the new project's
    /// database and events.
    pub(super) fn workspace_track_switch(&mut self, cx: &mut Context<Self>) {
        let active = self.backend.studio();
        self.env_track_project(active.as_ref(), cx);
        self.feel_track_project(active.as_ref(), cx);
        self.veh_track_project(active.as_ref(), cx);
        self.camera_track_project(active.as_ref());
        self.ai_track_project(active.as_ref(), cx);
        if !self.workspace_ui.draft_owner.owns(active.as_ref()) {
            let cur = active.as_ref().map(|s| s.paths.root.clone());
            self.asset_index = Default::default();
            self.workspace_ui.request_focus = None;
            self.workspace_ui.request_image_picker = None;
            self.retire_request_preview(cx);
            self.workspace_ui.saved_local_request = None;
            self.workspace_ui.open_repository();
            self.reset_service_draft(cx);
            self.retire_workflow_controls();
            self.retire_save_review();
            self.retire_project_publish(cx);
            self.retire_output_browser(cx);
            self.perf_fixer.retire();
            self.size_ui.retire();
            self.soak_ui = Default::default();
            self.balance.retire(cx);
            self.code_health.retire();
            self.vfx_ui = Default::default();
            self.workspace_ui.loaded_ms = 0;
            self.workspace_ui.share_epoch=self.workspace_ui.share_epoch.wrapping_add(1);
            self.workspace_ui.share_key=None;
            self.workspace_ui.share_offer=None;
            self.workspace_ui.sharing=false;
            self.workspace_ui.share_status.clear();
            if let Some(previous) = self.workspace_ui.seen_root.clone() {
                // Never send another project's request or reference images by accident.
                let saved = self.park_draft(cx);
                self.workspace_ui.drafts.insert(previous, saved);
                self.constraints.update(cx, |p, _| p.take());
                self.feedback.update(cx, |p, _| p.take());
                self.decisions = Default::default();
                self.palette_open = false;
                self.model = crate::state::Model { review_dirty: true, backlog_dirty: true, setup_dirty: true, ..Default::default() };
                self.home = Default::default();
                self.playtest_ui = Default::default();
                self.issues.clear();
                self.selected_review = None;
                self.diff_review = None;
                self.review.clear();
                self.pitches.clear();
                self.checkpoints.clear();
                self.backlog.clear();
                self.nav.event_detail = None;
                self.nav.page_key = None;
                self.filtered_len_at = usize::MAX;
                self.nav.filter = Default::default();
                self.nav.show_graph = false;
                self.tab = Tab::Home;
            }
            // Drop any disconnected view before binding the newly active project.
            self.knowledge_ui=Default::default();
            let saved=cur.as_ref().and_then(|root|self.workspace_ui.drafts.remove(root));
            self.workspace_ui.loaded_ms = 0;
            self.workspace_ui.seen_root = cur;
            self.workspace_ui.draft_owner.bind(active.as_ref());
            if let Some(studio) = active.as_ref() {
                let scenes = &mut self.workspace_ui.last_scenes;
                scenes.remove(&studio.paths.root);
                match saved_scene::restore(&studio.db, &studio.paths.root) {
                    Ok(Some(path)) => { scenes.insert(studio.paths.root.clone(), path); }
                    Ok(None) => {}
                    Err(error) => tracing::warn!(%error, "Could not restore the last saved scene"),
                }
            }
            self.refresh_lists();
            let restore_local = saved.is_none();
            if let Some(saved)=saved { self.resume_draft(saved,cx); }
            self.load_local_request(restore_local, cx);
        }
    }

    pub(super) fn remember_editor_scene(&mut self) {
        let Some(studio) = self.backend.studio().filter(|s| self.workspace_ui.owns_draft(s)) else {
            return;
        };
        let Some(path) = self.editor.saved_scene_observation(&studio.paths.root) else {
            return;
        };
        let root = &studio.paths.root;
        let scenes = &mut self.workspace_ui.last_scenes;
        match saved_scene::remember(&studio.db, root, scenes.get(root).map(String::as_str), &path) {
            Ok(true) => { scenes.insert(root.clone(), path); }
            Ok(false) => {}
            Err(error) => tracing::warn!(%error, "Could not remember the last saved scene"),
        }
    }

    /// Top bar: active project + quick switch to recently used / open projects.
    pub(super) fn workspace_switcher(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_workspace(false, cx);
        let active = self.backend.studio().map(|s| s.paths.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).unwrap_or_else(|| "no project".into());
        let others = quick_switch(&self.workspace_ui.statuses, usize::from(self.nav.window_width >= 1360.));
        let label = |name: &str| if name.chars().count() > 18 { format!("{}…", name.chars().take(17).collect::<String>()) } else { name.to_owned() };
        div()
            .flex()
            .items_center()
            .gap_1()
            .child(button("ws-active", format!("{}  ▾", label(&active)), ACCENT).on_click(cx.listener(|this, _, _, cx| {
                this.tab = Tab::Workspace;
                this.refresh_workspace(true, cx);
                cx.notify();
            })))
            .children(others.into_iter().enumerate().map(|(i, st)| {
                let root = st.root.clone();
                let loaded = st.loaded;
                let label = format!("Switch to {}", label(&st.name));
                button(("ws-quick", i as u64), label, if loaded { TEXT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| this.workspace_switch(root.clone(), cx)))
            }))
    }

    fn prepare_library_share(&mut self,item:LibraryItem,cx:&mut Context<Self>){
        let Some(studio)=self.backend.studio() else{return};
        if self.workspace_ui.sharing{return}
        let root=studio.paths.root.clone();
        let lib=self.backend.shared_library();
        let key=item.key();
        let ui=&mut self.workspace_ui;
        ui.share_epoch=ui.share_epoch.wrapping_add(1);
        let epoch=ui.share_epoch;
        ui.sharing=true;
        ui.share_key=Some(key);
        ui.share_offer=None;
        ui.share_status="Checking file names, sizes and contents…".into();
        cx.notify();
        cx.spawn(async move|this,cx|{
            let r=cx.background_executor().spawn(async move{
                match item{
                    LibraryItem::Asset(a)=>lib.ok_or_else(||anyhow::anyhow!("Open the asset library first.")).and_then(|lib|Offer::asset(&root,&lib,a)),
                    LibraryItem::Kit(k)=>studio_core::workspace::shared_kits_dir().ok_or_else(||anyhow::anyhow!("Open the kit library first.")).and_then(|folder|Offer::kit(&root,&folder,k)),
                }
            }).await;
            let _=this.update(cx,|app,cx|{
                let ui=&mut app.workspace_ui;
                if ui.share_epoch!=epoch{return}
                ui.sharing=false;
                match r{
                    Ok(offer)=>{ui.share_status.clear();ui.share_offer=Some(offer);}
                    Err(e)=>ui.share_status=format!("Could not prepare this item. {e:#}"),
                }
                cx.notify();
            });
        }).detach();
    }
    fn confirm_library_share(&mut self,cx:&mut Context<Self>){
        let Some(studio)=self.backend.studio() else{return};
        let ui=&mut self.workspace_ui;
        if ui.sharing{return}
        let Some(offer)=ui.share_offer.take() else{return};
        let root=studio.paths.root.clone();
        let epoch=ui.share_epoch;
        ui.sharing=true;
        ui.share_status="Verifying and copying the reviewed files…".into();
        cx.notify();
        cx.spawn(async move|this,cx|{
            let r=cx.background_executor().spawn(async move{offer.publish(&root).map(|_|offer.destination)}).await;
            let _=this.update(cx,|app,cx|{
                let ui=&mut app.workspace_ui;
                if ui.share_epoch!=epoch{return}
                ui.sharing=false;
                ui.share_status=match r{
                    Ok(dest)=>format!("Saved to {dest}. Use Project sync to send it to the paired workspace. On iPhone, open Studio → Project library after sync."),
                    Err(e)=>format!("Could not share this item. {e:#}"),
                };
                cx.notify();
            });
        }).detach();
    }
    fn project_share_panel(&self,cx:&mut Context<Self>)->gpui::Div{
        let ui=&self.workspace_ui;
        let mut panel=div().flex().flex_col().gap_1().p_2().border_1().border_color(rgb(MUTED)).rounded_md();
        if !ui.share_status.is_empty(){
            panel=panel.child(div().text_xs().text_color(rgb(TEXT)).child(ui.share_status.clone()));
        }
        if let Some(offer)=&ui.share_offer{
            panel=panel
                .child(div().text_sm().text_color(rgb(TEXT)).child(format!("Share {} with this project?",offer.title)))
                .child(div().text_xs().text_color(rgb(ACCENT)).child(format!("{}  →  {}",offer.root.display(),offer.destination)))
                .child(div().text_xs().text_color(rgb(MUTED)).child("Everyone who can read this repository will see these files and their attribution after sync. Check that you have permission to share them. The copy stays outside Unity until imported."))
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!("{} files · {:.2} MiB · {}",offer.files().count(),offer.bytes as f64/1048576.0,offer.attribution)));
            for file in offer.files(){
                panel=panel.child(div().text_xs().text_color(rgb(MUTED)).child(file.clone()));
            }
            panel=panel.child(button("library-share-copy","Add to project library",OK).on_click(cx.listener(|app,_,_,cx|app.confirm_library_share(cx))));
        }
        if !ui.sharing{
            panel=panel.child(button("library-share-close",if ui.share_offer.is_some(){"Cancel"}else{"Close"},MUTED).on_click(cx.listener(|app,_,_,cx|{
                app.workspace_ui.share_offer=None;
                app.workspace_ui.share_key=None;
                app.workspace_ui.share_status.clear();
                cx.notify();
            })));
        }
        panel
    }


    pub(super) fn workspace_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        self.refresh_workspace(false, cx);
        if !self.editor_visible() {
            if let Some(panel)=self.save_panel(cx) {return panel}
        }
        if self.editor_visible() {
            match self.workspace_ui.section {
                Section::Repository => return self.repository_panel(cx),
                Section::Sync | Section::Jobs => return self.cloud_panel(cx),
                Section::Projects => {}
            }
        }
        let ui = &self.workspace_ui;
        let cfg = self.backend.config();
        let now = studio_core::db::now_ms();
        let t = ui.totals.clone();
        let mut out = div()
            .flex()
            .flex_col()
            .gap_1()
            .when(self.editor_visible(), |d|d.child(self.recent_projects_dock(cx)))
            .when(!self.editor_visible(), |d| d.child(self.cloud_panel(cx)).child(div().text_sm().text_color(rgb(MUTED)).child("Local folders on this computer")))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(chip(format!("{} project(s)", t.projects), ACCENT))
                    .child(chip(format!("{} open", t.open_engines), MUTED))
                    .child(chip(format!("{} agent turn(s) running", t.running_agents), if t.running_agents > 0 { OK } else { MUTED }))
                    .child(chip(format!("{} blueprint(s) to approve", t.open_gates), if t.open_gates > 0 { WARN } else { MUTED }))
                    .child(chip(format!("{} asset(s) to review", t.pending_reviews), if t.pending_reviews > 0 { WARN } else { MUTED }))
                    .child(chip(
                        format!("{} tokens today{}", crate::widgets::fmt_tokens(t.today_tokens), cfg.workspace.daily_cap.map(|c| format!(" / {} workspace cap", crate::widgets::fmt_tokens(c))).unwrap_or_default()),
                        MUTED,
                    )),
            )
            .child(desk.heading("Background", "Background"))
            .child(div().flex().gap_1().children([BackgroundPolicy::KeepRunning, BackgroundPolicy::Pause, BackgroundPolicy::Close].into_iter().enumerate().map(|(i, p)| {
                let on = cfg.workspace.background == p;
                button(("ws-policy", i as u64), format!("{} {}", if on { "●" } else { "○" }, p.label()), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    this.backend.set_background_policy(p);
                    cx.notify();
                }))
            })))
            .child(div().text_xs().text_color(rgb(MUTED)).child(match cfg.workspace.background {
                BackgroundPolicy::KeepRunning => "Agents keep working in the background (up to the max background engines, then the oldest idle project closes).",
                BackgroundPolicy::Pause => "No new agent turns start in the project you leave; it resumes when you switch back.",
                BackgroundPolicy::Close => "The project you leave is shut down completely and reopens when you switch back.",
            }))
            .child(desk.heading("Projects", "Projects"));
        for (i, st) in ui.statuses.iter().enumerate() {
            let root = st.root.clone();
            let (r2, r3) = (root.clone(), root.clone());
            let (bound,background,host)=ui.supervisors.get(&root).cloned().unwrap_or_default();
            let target=root.clone();
            let confirm = ui.confirm_remove.as_ref() == Some(&root);
            let card = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(rgb(if st.active { BORDER } else { PANEL2 }))
                .when(st.exists && bound,|d|{
                    d.child(div().flex().items_center().gap_2()
                      .child(button(("ws-host",i as u64),if background {"Stop background execution"}else{"Keep running after quit"},if background {WARN}else{ACCENT})
                        .on_click(cx.listener(move|this,_,_,cx|{
                            crate::worker::preference(this.backend.clone(),target.clone(),!background);
                            this.workspace_ui.loaded_ms=0;cx.notify();
                        })))
                      .child(div().text_xs().text_color(rgb(MUTED)).child(if background {
                         "This desktop can work while signed in, even when the window is closed."
                      }else{"Applies to this folder and account on this desktop."})))
                })
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(div().text_sm().text_color(rgb(if st.active { ACCENT } else { TEXT })).child(st.name.clone()))
                        .when(st.active, |d| d.child(chip("active", ACCENT)))
                        .when_some(host.as_ref(),|d,h|d.child(chip(if h.draining {"Finishing active tasks"}else if h.connected {"Background host · connected"}else{"Background host · reconnecting"},if h.connected {OK}else{WARN})))
                        .when(st.loaded && !st.active, |d| d.child(chip("open in background", OK)))
                        .when(!st.exists, |d| d.child(chip("folder missing", ERR)))
                        .child(div().flex_1())
                        .when(!st.active && st.exists, |d| {
                            let editor = self.editor_visible();
                            let title = if host.is_some() { "Take control" } else if editor && !st.loaded { "Open" } else { "Switch" };
                            d.when_some(project_home::setup_blocker(st).filter(|_| editor), |d, blocker| {
                                d.child(chip(blocker, WARN))
                            })
                            .child(primary(("ws-open", i as u64), title, ACCENT)
                                .on_click(cx.listener(move |this, _, _, cx| this.workspace_switch(r2.clone(), cx))))
                        })
                        .when(st.loaded && !st.active, |d| {
                            d.child(button(("ws-close", i as u64), "Close", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                this.backend.close_project_engine(&r3);
                                this.workspace_ui.loaded_ms = 0;
                                cx.notify();
                            })))
                        })
                        .when(!st.active && host.is_none(), |d| {
                            let r4 = root.clone();
                            d.child(button(("ws-rm", i as u64), if confirm { "Really remove?" } else { "Remove" }, if confirm { ERR } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                                if this.workspace_ui.confirm_remove.as_ref() == Some(&r4) {
                                    if let Err(e) = this.backend.remove_project(&r4) {
                                        this.backend.log(Level::Error, "workspace", format!("{e:#}"));
                                    }
                                    this.workspace_ui.confirm_remove = None;
                                    this.workspace_ui.loaded_ms = 0;
                                } else {
                                    this.workspace_ui.confirm_remove = Some(r4.clone());
                                }
                                cx.notify();
                            })))
                        }),
                )
                .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(st.root.display().to_string()))
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .child(chip(st.unity_version.clone().map(|v| format!("Unity {v}")).unwrap_or_else(|| "no Unity project".into()), MUTED))
                        .child(chip(if st.bridge_online { "Editor online" } else { "Editor closed" }, if st.bridge_online { OK } else { MUTED }))
                        .when(!st.initialized && st.exists && (!self.editor_visible() || st.active), |d| d.child(chip("not initialized", WARN)))
                        .when(st.running_agents > 0, |d| d.child(chip(format!("{} agent(s) running", st.running_agents), OK)))
                        .when(st.open_gates > 0, |d| d.child(chip(format!("{} blueprint(s) to approve", st.open_gates), WARN)))
                        .when(st.pending_reviews > 0, |d| d.child(chip(format!("{} asset(s) to review", st.pending_reviews), WARN)))
                        .child(chip(format!("{} tokens today", crate::widgets::fmt_tokens(st.today_tokens)), MUTED))
                        .child(chip(ago(st.last_activity_ms, now), MUTED)),
                );
            out = out.child(card);
        }
        if ui.statuses.is_empty() {
            out = out.child(div().text_xs().text_color(rgb(MUTED)).child("No projects yet — add a folder below or create one on the Setup tab."));
        }
        out = out.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .when_some(ui.add_path.clone(), |d, inp| d.child(div().flex_1().child(inp)))
                .child(button("ws-add", "Add & open", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                    let p = this.workspace_ui.add_path.as_ref().map(|e| e.read(cx).text.trim().to_owned()).unwrap_or_default();
                    if !p.is_empty() {
                        this.workspace_switch(PathBuf::from(p), cx);
                    }
                })))
                .child(button("ws-new", "New game project…", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.tab = Tab::Setup;
                    cx.notify();
                }))),
        );

        // shared asset library
        let filter = ui.filter.as_ref().map(|e| e.read(cx).text.trim().to_ascii_lowercase()).unwrap_or_default();
        let lib = self.backend.shared_library();
        out = out
            .child(desk.heading("Shared assets", SharedString::from(format!("SHARED ASSET LIBRARY ({} asset(s){})", ui.shared.len(), lib.as_ref().map(|d| format!(" · {}", d.display())).unwrap_or_default()))))
            .child(div().text_xs().text_color(rgb(MUTED)).child("Import an asset here for local review, or choose Share with project to make a reviewed copy available to this workspace’s cloud tools and iPhone. Your other projects stay private."))
            .when_some(ui.filter.clone(), |d, f| d.child(f));
        for (i, a) in ui.shared.iter().filter(|a| filter.is_empty() || format!("{} {} {}", a.name, a.tags.join(" "), a.provenance.source_project).to_ascii_lowercase().contains(&filter)).take(60).enumerate() {
            let item=LibraryItem::Asset(a.clone());
            let expanded=ui.share_key.as_deref()==Some(item.key().as_str());
            let id = a.id.clone();
            out = out.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_1()
                    .child(chip(a.kind.staging_dir(), ACCENT))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(a.name.clone()))
                    .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(format!("from {} · {} · {}", a.provenance.source_project, a.provenance.license, a.provenance.origin)))
                    .child(div().flex_1())
                    .child(button(("ws-share-import",i as u64),"Share with project…",ACCENT).on_click(cx.listener(move |this,_,_,cx|{
                        this.prepare_library_share(item.clone(),cx);
                    })))
                    .child(button(("ws-import", i as u64), "Import into this project", OK).on_click(cx.listener(move |this, _, _, cx| {
                        if let Err(e) = this.backend.import_shared(&id) {
                            this.backend.log(Level::Error, "workspace", format!("{e:#}"));
                        }
                        cx.notify();
                    }))),
            );
            if expanded {out=out.child(self.project_share_panel(cx));}
        }
        if !ui.promotable.is_empty() {
            out = out.child(div().text_xs().text_color(rgb(MUTED)).child("Share an imported asset of this project:"));
            for (item, kind, dest) in ui.promotable.iter().take(20) {
                let (item, dest2) = (*item, dest.clone());
                out = out.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .px_1()
                        .child(chip(kind.staging_dir(), MUTED))
                        .child(div().text_xs().text_color(rgb(TEXT)).truncate().child(dest2))
                        .child(div().flex_1())
                        .child(button(("ws-promote", item as u64), "Promote to shared library", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                            match this.backend.promote_review_item(item) {
                                Ok(_) => this.workspace_ui.loaded_ms = 0,
                                Err(e) => this.backend.log(Level::Error, "workspace", format!("{e:#}")),
                            }
                            cx.notify();
                        }))),
                );
            }
        }

        // shared kits + plugins
        out = out
            .child(desk.heading("Shared kits", SharedString::from(format!("SHARED KITS ({})", ui.kits.len()))))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("Your own scripts / UI folders, reusable across projects. Installing copies them into {}/<kit>/ and never overwrites files you edited.", studio_core::workspace::KIT_INSTALL_DIR)));
        for (i, k) in ui.kits.iter().enumerate() {
            let item=LibraryItem::Kit(k.clone());
            let expanded=ui.share_key.as_deref()==Some(item.key().as_str());
            let id = k.id.clone();
            out = out.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_1()
                    .child(div().text_xs().text_color(rgb(TEXT)).child(k.title.clone()))
                    .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(format!("{} file(s) · from {} ({})", k.files.len(), k.source_project, k.source_folder)))
                    .child(div().flex_1())
                    .child(button(("ws-share-kit",i as u64),"Share with project…",ACCENT).on_click(cx.listener(move |this,_,_,cx|{
                        this.prepare_library_share(item.clone(),cx);
                    })))
                    .child(button(("ws-kit", i as u64), "Install into this project", OK).on_click(cx.listener(move |this, _, _, cx| {
                        if let Err(e) = this.backend.install_kit(&id) {
                            this.backend.log(Level::Error, "workspace", format!("{e:#}"));
                        }
                        cx.notify();
                    }))),
            );
            if expanded {out=out.child(self.project_share_panel(cx));}
        }
        out = out.child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .when_some(ui.kit_folder.clone(), |d, f| d.child(div().flex_1().child(f)))
                .when_some(ui.kit_id.clone(), |d, f| d.child(div().w(px(180.)).child(f)))
                .child(button("ws-kit-export", "Export as kit", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                    let folder = this.workspace_ui.kit_folder.as_ref().map(|e| e.read(cx).text.trim().to_owned()).unwrap_or_default();
                    let id = this.workspace_ui.kit_id.as_ref().map(|e| e.read(cx).text.trim().to_owned()).unwrap_or_default();
                    match this.backend.export_kit(&folder, &id, &id) {
                        Ok(_) => this.workspace_ui.loaded_ms = 0,
                        Err(e) => this.backend.log(Level::Error, "workspace", format!("{e:#}")),
                    }
                    cx.notify();
                }))),
        );
        if !ui.plugins.is_empty() {
            out = out.child(div().text_xs().text_color(rgb(MUTED)).child("Project plugins — move one to the machine store so every project can enable it:"));
            out = out.child(div().flex().flex_wrap().gap_1().children(ui.plugins.iter().enumerate().map(|(i, name)| {
                let n = name.clone();
                button(("ws-plugin", i as u64), format!("Share plugin {name}"), MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    if let Err(e) = this.backend.export_plugin(&n) {
                        this.backend.log(Level::Error, "workspace", format!("{e:#}"));
                    }
                    cx.notify();
                }))
            })));
        }
        out.child(button("ws-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
            this.refresh_workspace(true, cx);
            cx.notify();
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn st(name: &str, active: bool, loaded: bool, last: Option<i64>) -> ProjectStatus {
        ProjectStatus { name: name.into(), root: PathBuf::from(format!("/g/{name}")), exists: true, active, loaded, last_activity_ms: last, ..Default::default() }
    }

    #[test]
    fn quick_switch_prefers_open_then_recent_and_skips_the_active_one() {
        let v = vec![st("A", true, true, Some(9)), st("B", false, false, Some(8)), st("C", false, true, Some(1)), st("D", false, false, Some(5)), ProjectStatus { exists: false, ..st("E", false, false, Some(99)) }];
        let names: Vec<&str> = quick_switch(&v, 3).iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["C", "B", "D"]);
        assert_eq!(quick_switch(&v, 1).len(), 1);
    }

    #[test]
    fn ago_labels() {
        assert_eq!(ago(None, 0), "no activity yet");
        assert_eq!(ago(Some(1_000), 30_000), "just now");
        assert_eq!(ago(Some(0), 5 * 60_000), "5 min ago");
        assert_eq!(ago(Some(0), 3 * 3_600_000), "3 h ago");
        assert_eq!(ago(Some(0), 2 * 86_400_000), "2 d ago");
    }
}
