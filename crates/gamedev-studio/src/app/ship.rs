//! Ship tab: build-target picker (with Unity module status + "Install module"), the in-app
//! WebGL preview (loopback-only static server), one-click publishing to itch.io / Steam with a
//! dry-run preview and an explicit confirmation, and GitHub issue sync.
//!
//! Outward-facing actions (uploading a build, creating/commenting/closing GitHub issues,
//! installing a module) only happen on an explicit click; publishing additionally shows the
//! exact list of folders/destinations/files first. Issue progress comments are posted only
//! while "Sync issues" is enabled for the project.

use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{div, prelude::*, rgb, Context, Entity, SharedString};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;
use studio_core::build_targets::{self, BuildTarget, ModuleStatus};
use studio_core::events::Level;
use studio_core::project_settings::{AndroidSettings, PublishSettings, ShipSettings};
use studio_core::publish::{self, PublishCredentials, PublishPlan, PublishRequest, Secret};
use studio_core::webgl_preview::PreviewServer;
use toolchain_manager::Platform;

#[derive(Clone)]
struct PublishReview {
    owner: Weak<Studio>,
    plan: Arc<PublishPlan>,
    confirmed: bool,
}

impl PublishReview {
    fn owns(&self, owner: &Arc<Studio>, drawn: &Arc<PublishPlan>) -> bool {
        self.owner.ptr_eq(&Arc::downgrade(owner)) && Arc::ptr_eq(&self.plan, drawn)
    }

    fn take_confirmed(review: &mut Option<Self>, owner: &Arc<Studio>, drawn: &Arc<PublishPlan>) -> Option<Self> {
        review.take_if(|r| r.confirmed && r.owns(owner, drawn) && !r.plan.is_empty())
    }

    fn recheck(&self, current: &PublishPlan) -> bool {
        self.plan.as_ref() == current
    }
}

pub struct ShipUi {
    pub target: Option<BuildTarget>,
    pub modules: Vec<ModuleStatus>,
    builds: Vec<(Weak<Studio>, Weak<()>)>,
    /// The running WebGL preview server (dropped = stopped).
    pub preview: Option<PreviewServer>,
    preview_owner: Weak<Studio>,
    pub confirm_tool: Option<&'static str>,
    // publish
    pub itch: bool,
    pub steam: bool,
    pub targets: BTreeSet<BuildTarget>,
    pub version: Entity<TextInput>,
    pub notes: Entity<TextInput>,
    release_notes_drafts: BTreeMap<PathBuf, String>,
    pub steam_password: Entity<TextInput>,
    pub steam_guard: Entity<TextInput>,
    publish_review: Option<PublishReview>,
    publish_check: Option<Arc<()>>,
    publish_job: Option<(Weak<Studio>, Weak<()>)>,
    // settings form
    pub loaded_for: Option<PathBuf>,
    pub itch_user: Entity<TextInput>,
    pub itch_game: Entity<TextInput>,
    pub steam_appid: Entity<TextInput>,
    pub steam_depots: Entity<TextInput>,
    pub steam_branch: Entity<TextInput>,
    pub gh_repo: Entity<TextInput>,
    pub gh_label: Entity<TextInput>,
    pub gh_sync: bool,
    pub app_bundle: bool,
    android_saved: Option<AndroidSettings>,
    android_feedback: Option<(u32, String)>,
    pub keystore: Entity<TextInput>,
    pub key_alias: Entity<TextInput>,
}

fn input(cx: &mut Context<StudioApp>, placeholder: &str, masked: bool) -> Entity<TextInput> {
    cx.new(|cx| {
        let t = TextInput::new(cx, placeholder, false);
        if masked { t.masked() } else { t }
    })
}

impl ShipUi {
    pub(super) fn retire_publish_review(&mut self) {
        self.publish_review = None;
        self.publish_check = None;
    }

    fn publishing(&self, owner: Option<&Arc<Studio>>) -> bool {
        self.publish_job.as_ref().is_some_and(|(scope, job)| {
            job.strong_count() > 0 && owner.is_none_or(|studio| scope.ptr_eq(&Arc::downgrade(studio)))
        })
    }

    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            target: None,
            modules: vec![],
            builds: vec![],
            preview: None,
            preview_owner: Weak::new(),
            confirm_tool: None,
            itch: true,
            steam: false,
            targets: [BuildTarget::host()].into_iter().collect(),
            version: input(cx, "Version (e.g. 1.0.0)", false),
            notes: cx.new(|cx| TextInput::new(cx, "Release notes (Markdown) — Draft notes fills them from merged features", true)),
            release_notes_drafts: BTreeMap::new(),
            steam_password: input(cx, "Steam password (asked now, never stored; empty = cached steamcmd login)", true),
            steam_guard: input(cx, "Steam Guard code (if asked)", true),
            publish_review: None,
            publish_check: None,
            publish_job: None,
            loaded_for: None,
            itch_user: input(cx, "itch.io user (itch.io/<user>)", false),
            itch_game: input(cx, "itch.io game (<user>.itch.io/<game>)", false),
            steam_appid: input(cx, "Steam App ID", false),
            steam_depots: input(cx, "Depots: windows64=1001, macos=1002, linux64=1003", false),
            steam_branch: input(cx, "Branch to set live (e.g. beta; empty = none)", false),
            gh_repo: input(cx, "GitHub repo (owner/name)", false),
            gh_label: input(cx, "Issue label to sync (default: studio)", false),
            gh_sync: false,
            app_bundle: false,
            android_saved: None,
            android_feedback: None,
            keystore: input(cx, "Android keystore path (optional; passwords from the secret store)", false),
            key_alias: input(cx, "Android key alias", false),
        }
    }
}

fn set(cx: &mut Context<StudioApp>, e: &Entity<TextInput>, v: String) {
    e.update(cx, |t, _| t.text = v);
}

fn get(cx: &Context<StudioApp>, e: &Entity<TextInput>) -> String {
    e.read(cx).text.trim().to_owned()
}

fn toggle_label(on: bool, label: &str) -> String {
    format!("{}{label}", if on { "● " } else { "○ " })
}

impl StudioApp {
    fn ship_editor(&self) -> Option<PathBuf> {
        self.backend.config().unity.editor_path.clone().or_else(|| self.toolchain.as_ref().and_then(|s| s.path_of("unity-editor").map(PathBuf::from)))
    }

    fn ship_refresh_modules(&mut self) {
        self.ship.modules = match self.ship_editor() {
            Some(e) => build_targets::detect_modules(&e, cfg!(target_os = "macos")),
            None => vec![],
        };
    }

    /// Load project settings into the form once per project.
    fn ship_load(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if self.ship.loaded_for.as_deref() == Some(s.paths.root.as_path()) {
            return;
        }
        self.ship.loaded_for = Some(s.paths.root.clone());
        let notes = self.ship.release_notes_drafts.remove(&s.paths.root).unwrap_or_default();
        set(cx, &self.ship.notes, notes);
        self.ship.target = Some(s.last_build_target());
        let st = s.ship_settings();
        let p = &st.publish;
        set(cx, &self.ship.itch_user, p.itch.user.clone());
        set(cx, &self.ship.itch_game, p.itch.game.clone());
        set(cx, &self.ship.steam_appid, if p.steam.appid > 0 { p.steam.appid.to_string() } else { String::new() });
        set(cx, &self.ship.steam_depots, p.steam.depots.iter().map(|(k, v)| format!("{k}={v}")).collect::<Vec<_>>().join(", "));
        set(cx, &self.ship.steam_branch, p.steam.branch.clone());
        set(cx, &self.ship.gh_repo, st.github.repo.clone());
        set(cx, &self.ship.gh_label, st.github.label.clone());
        self.ship.gh_sync = st.github.sync_issues;
        self.ship.android_feedback = None;
        if self.editor_visible() {
            match AndroidSettings::load(&s.paths.root) {
                Ok(settings) => self.set_android_draft(settings, cx),
                Err(error) => {
                    self.set_android_draft(AndroidSettings::default(), cx);
                    self.ship.android_saved = None;
                    self.ship.android_feedback = Some((WARN, error.to_string()));
                }
            }
        } else {
            self.set_android_draft(st.build.android.clone(), cx);
        }
        set(cx, &self.ship.version, s.default_publish_version());
        self.ship.steam = p.steam.configured();
        self.ship.itch = p.itch.configured() || !self.ship.steam;
        self.ship_refresh_modules();
    }

    fn ship_form(&self, s: &Studio, cx: &Context<Self>) -> anyhow::Result<ShipSettings> {
        let mut st = if self.editor_visible() {
            ShipSettings::load(&s.paths.root)?
        } else {
            s.ship_settings()
        };
        st.publish.itch.user = get(cx, &self.ship.itch_user);
        st.publish.itch.game = get(cx, &self.ship.itch_game);
        let appid = get(cx, &self.ship.steam_appid);
        st.publish.steam.appid = if appid.is_empty() { 0 } else { appid.parse().map_err(|_| anyhow::anyhow!("Steam App ID must be a number"))? };
        st.publish.steam.depots.clear();
        for part in get(cx, &self.ship.steam_depots).split([',', ';']).map(str::trim).filter(|p| !p.is_empty()) {
            let (k, v) = part.split_once('=').ok_or_else(|| anyhow::anyhow!("depots: use target=depot, e.g. windows64=1001"))?;
            let t = BuildTarget::parse(k).ok_or_else(|| anyhow::anyhow!("depots: unknown target `{}`", k.trim()))?;
            st.publish.steam.depots.insert(t.id().into(), v.trim().parse().map_err(|_| anyhow::anyhow!("depots: `{}` is not a depot id", v.trim()))?);
        }
        st.publish.steam.branch = get(cx, &self.ship.steam_branch);
        st.github.repo = get(cx, &self.ship.gh_repo);
        let label = get(cx, &self.ship.gh_label);
        st.github.label = if label.is_empty() { "studio".into() } else { label };
        st.github.sync_issues = self.ship.gh_sync;
        if !self.editor_visible() {
            st.build.android = self.android_draft(cx);
        }
        st.validate()?;
        Ok(st)
    }

    fn android_draft(&self, cx: &Context<Self>) -> AndroidSettings {
        AndroidSettings {
            app_bundle: self.ship.app_bundle,
            keystore: get(cx, &self.ship.keystore),
            key_alias: get(cx, &self.ship.key_alias),
        }
    }

    fn set_android_draft(&mut self, settings: AndroidSettings, cx: &mut Context<Self>) {
        self.ship.app_bundle = settings.app_bundle;
        set(cx, &self.ship.keystore, settings.keystore.clone());
        set(cx, &self.ship.key_alias, settings.key_alias.clone());
        self.ship.android_saved = Some(settings);
    }

    fn edit_android_settings(
        &mut self,
        owner: &super::editor::OutputScope,
        save: bool,
        cx: &mut Context<Self>,
    ) {
        let Some(project) = self.backend.studio().filter(|p| {
            owner.current(self)
                && !self.editor.in_lab()
                && self.editor_visible()
                && self.tab == super::Tab::Ship
                && !self.build_picker_open()
                && self.ship.target == Some(BuildTarget::Android)
                && self.ship.loaded_for.as_ref() == Some(&p.paths.root)
        }) else { return };
        let root = &project.paths.root;
        let result = if save {
            let draft = self.android_draft(cx);
            self.ship.android_saved.as_ref()
                .ok_or_else(|| anyhow::anyhow!("Reload saved settings before editing."))
                .and_then(|expected| draft.save_draft(root, expected))
                .map(|()| draft)
        } else {
            AndroidSettings::load(root)
        };
        self.ship.android_feedback = Some(match result {
            Ok(settings) => {
                self.set_android_draft(settings, cx);
                self.editor.invalidate_build_settings();
                (OK, if save { "Android settings saved." } else { "Saved Android settings loaded." }.into())
            }
            Err(error) => (WARN, error.to_string()),
        });
        cx.notify();
    }

    fn save_ship_form(&self, studio: &Studio, cx: &Context<Self>) -> anyhow::Result<()> {
        let settings = self.ship_form(studio, cx)?;
        if self.editor_visible() {
            settings.save_without_build(&studio.paths.root)
        } else {
            studio.save_ship_settings(&settings)
        }
    }

    fn ship_save(&mut self, cx: &Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if self.ship.loaded_for.as_deref() != Some(s.paths.root.as_path()) {
            return;
        }
        if let Err(e) = self.save_ship_form(&s, cx) {
            self.backend.log(Level::Error, "ship", format!("{e:#}"));
        }
    }

    pub(super) fn retire_project_publish(&mut self, cx: &mut Context<Self>) {
        self.ship.retire_publish_review();
        if let Some(root) = self.ship.loaded_for.take() {
            let notes = self.ship.notes.update(cx, |field, _| field.take());
            if !notes.is_empty() {
                self.ship.release_notes_drafts.insert(root, notes);
            }
        }
        self.ship.target = None;
        self.ship.confirm_tool = None;
        self.ship.targets = [BuildTarget::host()].into_iter().collect();
        for input in [&self.ship.steam_password, &self.ship.steam_guard] {
            input.update(cx, |field, _| { field.take(); });
        }
    }

    pub(super) fn ship_signing(&self) -> studio_core::engine::ship::AndroidSigning {
        let get = |n: &str| self.backend.vault.get(n).ok().flatten().map(|v| Secret::new(v.expose())).unwrap_or_default();
        studio_core::engine::ship::AndroidSigning { keystore_pass: get("ANDROID_KEYSTORE_PASS"), keyalias_pass: get("ANDROID_KEYALIAS_PASS") }
    }

    pub(super) fn ship_building(&self, studio: &Arc<Studio>) -> bool {
        let owner = Arc::downgrade(studio);
        self.ship.builds.iter().any(|(s, job)| s.ptr_eq(&owner) && job.strong_count() > 0)
    }

    /// Build the selected target through the same local or configured runner route.
    pub(super) fn ship_build(&mut self, idea: Option<String>, development: bool, cx: &mut Context<Self>) {
        #[cfg(debug_assertions)]
        if self.editor.run_last_sandbox() {
            eprintln!("MAGS_RUN_LAST_BLOCKED build");
            return;
        }
        let Some(s) = self.backend.studio() else { return };
        if self.ship_building(&s) || self.ship.publishing(Some(&s)) {
            return;
        }
        let target = self.ship.target.unwrap_or_else(|| s.last_build_target());
        #[cfg(all(debug_assertions, target_os = "macos"))]
        if !super::editor::build_profile::player_replay::allows(self, &s, target, None) {
            return;
        }
        let signing = (target == BuildTarget::Android).then(|| self.ship_signing());
        self.ship.builds.retain(|(owner, job)| owner.strong_count() > 0 && job.strong_count() > 0);
        let job = Arc::new(());
        self.ship.builds.push((Arc::downgrade(&s), Arc::downgrade(&job)));
        self.ship.retire_publish_review();
        self.model.build_output = None;
        self.run_bg("build", async move {
            let _in_flight = job;
            s.build_for_target(idea, target, development, signing).await.map(|_| ())
        }, cx, |_, ()| {});
        cx.notify();
    }

    /// Label of the main Build button: the target picked in the Ship tab (or last used).
    pub(super) fn ship_build_label(&mut self) -> String {
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        if self.ship.target.is_none() || self.ship.loaded_for != root {
            self.ship.target = self.backend.studio().map(|s| s.last_build_target());
        }
        format!("Build {} (Dev)", self.ship.target.unwrap_or_else(BuildTarget::host).label())
    }

    /// The Ship page has an explicit preview action for the main project.
    pub(super) fn ship_preview(&mut self) {
        let Some(s) = self.backend.studio() else { return };
        let dir = s.webgl_build_dir();
        self.preview_directory(&s, &dir.canonicalize().unwrap_or(dir));
    }

    pub(super) fn stop_stale_preview(&mut self) {
        if self.ship.preview.is_some() && !self.backend.studio()
            .is_some_and(|s| self.ship.preview_owner.ptr_eq(&Arc::downgrade(&s)))
        {
            self.ship.preview = None;
        }
    }

    fn preview_directory(&mut self, owner: &Arc<Studio>, dir: &Path) {
        self.ship.preview = None;
        match PreviewServer::start(dir) {
            Ok(srv) if srv.root() == dir && self.backend.studio().is_some_and(|s| Arc::ptr_eq(&s, owner)) => {
                let url = srv.url();
                self.backend.log(Level::Info, "preview", format!("WebGL preview at {url} (127.0.0.1 only; stops when you switch projects, click Stop preview or quit)"));
                let _ = self.backend.tx.try_send(studio_core::events::StudioEvent::OpenUrl { url });
                self.ship.preview_owner = Arc::downgrade(owner);
                self.ship.preview = Some(srv);
            }
            Ok(_) => self.backend.log(Level::Warn, "preview", "The project or build folder changed. Preview stopped."),
            Err(e) => self.backend.log(Level::Error, "preview", format!("{e:#}")),
        }
    }

    /// Run only the existing result. A failed validation is terminal, including
    /// when a WebGL folder has lost its index or belongs to another project.
    pub(super) fn ship_run_output(&mut self, out: &str) {
        let Some(owner) = self.backend.studio() else { return };
        if self.ship_building(&owner) {
            return;
        }
        let (target, path) = match owner.checked_run_output(Path::new(out)) {
            Ok(result) => result,
            Err(e) => {
                self.backend.log(Level::Warn, "run", format!("Cannot run the last build. {e}"));
                return;
            }
        };
        if !self.backend.studio().is_some_and(|s| Arc::ptr_eq(&s, &owner)) {
            return;
        }
        #[cfg(all(debug_assertions, target_os = "macos"))]
        if !super::editor::build_profile::player_replay::allows(self, &owner, target, Some(&path)) {
            return;
        }
        // The input lab stops before *every* external effect, even if its
        // observer has been dropped or the selected target unexpectedly changed.
        #[cfg(debug_assertions)]
        if self.editor.run_last_sandbox() {
            self.editor.observe_last_build(&owner, target, &path);
            return;
        }
        match target {
            BuildTarget::Webgl => self.preview_directory(&owner, &path),
            BuildTarget::Android => self.backend.log(Level::Info, "run", "Install the Android build on a device. Use adb install -r for an APK."),
            BuildTarget::Ios => self.backend.log(Level::Info, "run", "Open the iOS build in Xcode on a Mac to sign and run it."),
            _ => {
                if let Err(e) = studio_core::unity_meta::launch_player(&path) {
                    self.backend.log(Level::Error, "run", format!("{e:#}"));
                }
            }
        }
    }

    fn ship_tools(&self) -> (PathBuf, PathBuf, PathBuf) {
        let bin = studio_core::capabilities::tools_bin_dir().unwrap_or_else(|| PathBuf::from("bin"));
        let downloads = studio_core::config::studio_data_dir().map(|d| d.join("downloads")).unwrap_or_else(std::env::temp_dir);
        let p = Platform::current();
        let butler = Some(toolchain_manager::butler_path(&bin, p)).filter(|p| p.is_file()).or_else(|| crate::backend::caps::find_exe(if cfg!(windows) { "butler.exe" } else { "butler" })).unwrap_or_else(|| toolchain_manager::butler_path(&bin, p));
        let steamcmd = Some(toolchain_manager::steamcmd_path(&bin, p)).filter(|p| p.is_file()).or_else(|| crate::backend::caps::find_exe(if cfg!(windows) { "steamcmd.exe" } else { "steamcmd" })).unwrap_or_else(|| toolchain_manager::steamcmd_path(&bin, p));
        (butler, steamcmd, downloads)
    }

    fn ship_request(&self, cx: &Context<Self>) -> PublishRequest {
        PublishRequest { itch: self.ship.itch, steam: self.ship.steam, targets: self.ship.targets.iter().copied().collect(), version: get(cx, &self.ship.version), notes: self.ship.notes.read(cx).text.clone() }
    }

    fn check_publish_plan(
        &mut self,
        studio: Arc<Studio>,
        settings: PublishSettings,
        request: PublishRequest,
        user: Option<String>,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, PublishPlan, &mut Context<Self>) + 'static,
    ) {
        let check = Arc::new(());
        self.ship.publish_check = Some(check.clone());
        let root = studio.build_root(&studio.paths.root);
        let staging = studio.paths.studio_dir().join("steam");
        let payload = request.clone();
        let expected_settings = settings.clone();
        let job = self.backend.rt.spawn_blocking(move || {
            publish::make_plan(&settings, &root, &staging, &payload, user.as_deref())
        });
        cx.spawn(async move |this, cx| {
            let result = job.await;
            let _ = this.update(cx, |app, cx| {
                if !app.ship.publish_check.as_ref().is_some_and(|current| Arc::ptr_eq(current, &check)) {
                    return;
                }
                app.ship.publish_check = None;
                if app.backend.studio().is_some_and(|active| Arc::ptr_eq(&studio, &active)) {
                    if app.ship_request(cx) != request
                        || !app.ship_form(&studio, cx).is_ok_and(|form| form.publish == expected_settings)
                        || app.ship_building(&studio)
                    {
                        app.backend.log(Level::Warn, "publish", "The release inputs changed. Preview the upload again.");
                    } else {
                        match result {
                            Ok(Ok(plan)) => done(app, plan, cx),
                            Ok(Err(error)) => app.backend.log(Level::Error, "publish", format!("{error:#}")),
                            Err(error) => app.backend.log(Level::Error, "publish", format!("Build review interrupted: {error}")),
                        }
                    }
                }
                cx.notify();
            });
        }).detach();
    }

    fn ship_publish_review(&mut self, owner: &Weak<Studio>, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio().filter(|s| owner.ptr_eq(&Arc::downgrade(s))) else { return };
        if self.ship.loaded_for.as_deref() != Some(s.paths.root.as_path())
            || self.ship.publishing(None) || self.ship_building(&s) || self.ship.publish_check.is_some()
        {
            return;
        }
        self.ship.retire_publish_review();
        let settings = match self.ship_form(&s, cx) {
            Ok(form) => form.publish,
            Err(error) => {
                self.backend.log(Level::Error, "publish", format!("{error:#}"));
                return;
            }
        };
        if self.ship.notes.read(cx).text.trim().is_empty() {
            if let Ok(notes) = s.draft_release_notes(&get(cx, &self.ship.version)) {
                set(cx, &self.ship.notes, notes);
            }
        }
        let request = self.ship_request(cx);
        let user = (request.steam && !self.editor.in_lab()).then(|| self.backend.vault
            .get("STEAM_USERNAME").ok().flatten().map(|u| u.expose().to_owned())).flatten();
        let owner = owner.clone();
        self.check_publish_plan(s, settings, request, user, cx, move |app, plan, _| {
            app.ship.publish_review = Some(PublishReview { owner, plan: Arc::new(plan), confirmed: false });
        });
    }

    fn ship_confirm_publish(&mut self, drawn: &Arc<PublishPlan>, confirmed: bool) {
        let Some(owner) = self.backend.studio() else { return };
        if let Some(review) = self.ship.publish_review.as_mut().filter(|r| r.owns(&owner, drawn)) {
            review.confirmed = confirmed && !drawn.is_empty();
        }
    }

    fn ship_publish(&mut self, drawn: &Arc<PublishPlan>, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if self.editor.in_lab() || self.ship.publishing(None) || self.ship_building(&s) || self.ship.publish_check.is_some() {
            return;
        }
        // Consume the exact approval before rechecking inputs or looking up
        // credentials. Rejected and failed actions must be reviewed again.
        let Some(review) = PublishReview::take_confirmed(&mut self.ship.publish_review, &s, drawn) else { return };
        let current = s.ship_settings();
        if !self.ship_form(&s, cx).is_ok_and(|settings| settings.publish == current.publish) {
            self.backend.log(Level::Warn, "publish", "Save the changed destination settings and preview uploads again.");
            return;
        }
        let request = self.ship_request(cx);
        let user = request.steam.then(|| self.backend.vault.get("STEAM_USERNAME")
            .ok().flatten().map(|u| u.expose().to_owned())).flatten();
        self.check_publish_plan(s.clone(), current.publish, request.clone(), user.clone(), cx, move |app, checked, cx| {
            if !app.ship_form(&s, cx).is_ok_and(|settings| settings.publish == s.ship_settings().publish) {
                app.backend.log(Level::Warn, "publish", "Save the changed destination settings and preview uploads again.");
                return;
            }
            if !review.recheck(&checked) {
                app.ship.publish_review = Some(PublishReview { owner: Arc::downgrade(&s), plan: Arc::new(checked), confirmed: false });
                app.backend.log(Level::Warn, "publish", "The release plan changed. Review it and confirm again.");
                return;
            }
            app.ship_execute(s, &request, user, checked, cx);
        });
    }

    fn ship_execute(
        &mut self,
        s: Arc<Studio>,
        request: &PublishRequest,
        user: Option<String>,
        checked: PublishPlan,
        cx: &mut Context<Self>,
    ) {
        let secret = |e: &Entity<TextInput>, cx: &mut Context<Self>| {
            let v = e.update(cx, |t, _| t.take());
            Some(Secret::new(v.trim())).filter(|s| !s.is_empty())
        };
        let creds = PublishCredentials {
            butler_api_key: request.itch.then(|| self.backend.vault.get("BUTLER_API_KEY")
                .ok().flatten().map(|k| Secret::new(k.expose()))).flatten(),
            steam_user: user,
            steam_password: secret(&self.ship.steam_password, cx),
            steam_guard: secret(&self.ship.steam_guard, cx),
        };
        let (butler, steamcmd, _) = self.ship_tools();
        let job = Arc::new(());
        self.ship.publish_job = Some((Arc::downgrade(&s), Arc::downgrade(&job)));
        self.run_bg("publish", async move {
            let _running = job;
            s.publish(checked, butler, steamcmd, creds).await.map(|_| ())
        }, cx, |_, ()| {});
    }

    pub(super) fn ship_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        self.ship_load(cx);
        if self.build_picker_open() {
            // The preview target can differ from the saved player target.
            // Keep every build, install and publish action outside the picker.
            return self.build_profile_card(self.ship.target.unwrap_or_else(BuildTarget::host), cx);
        }
        if self.backend.studio().is_none() {
            if self.editor_visible() {
                return self.build_profile_card(BuildTarget::host(), cx);
            }
            return div().flex().flex_col().gap_2()
                .child(div().text_sm().text_color(rgb(MUTED)).child("Open a Unity project to build, preview or publish it."))
                .child(button("ship-open-project", "Open setup", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                    this.go_tab(super::Tab::Setup);
                    cx.notify();
                })));
        }
        let selected = self.ship.target.unwrap_or_else(BuildTarget::host);
        let editor = self.ship_editor();
        let editor_version = editor.as_deref().and_then(toolchain_manager::editor_version_from_path);
        let unity_cli = self.toolchain.as_ref().and_then(|s| s.path_of("unity-cli").map(PathBuf::from));

        // ---------------------------------------------------------------- targets
        let mut target_btns = vec![];
        for t in BuildTarget::ALL {
            let m = self.ship.modules.iter().find(|m| m.target == t).cloned();
            let mark = match &m {
                Some(m) if m.restriction.is_some() => " ⛔",
                Some(m) if m.installed => " ✓",
                Some(_) => " ✗",
                None => "",
            };
            let color = if t == selected { ACCENT } else if m.as_ref().is_some_and(|m| m.installed) { TEXT } else { MUTED };
            target_btns.push(button(SharedString::from(format!("bt-{}", t.id())), format!("{}{mark}", t.label()), color).on_click(cx.listener(move |this, _, _, cx| {
                this.ship.target = Some(t);
                if let Some(s) = this.backend.studio() {
                    s.set_last_build_target(t);
                }
                cx.notify();
            })));
        }
        let sel_mod = self.ship.modules.iter().find(|m| m.target == selected).cloned();
        let module_note = match (&sel_mod, &editor) {
            (_, None) => "No Unity Editor configured — install one in Setup or set its path in Settings.".to_owned(),
            (Some(m), _) if m.restriction.is_some() => m.restriction.unwrap_or_default().to_owned(),
            (Some(m), _) if m.installed => format!("{} Build Support is installed in this Editor.", selected.label()),
            (Some(m), _) => format!("{} Build Support is not installed (Unity module `{}`).", selected.label(), m.module_id),
            (None, _) => String::new(),
        };
        let can_install = sel_mod.as_ref().is_some_and(|m| !m.installed && m.restriction.is_none());
        let confirming_module = self.ship.confirm_tool == Some("module");
        let install_args = editor_version.as_deref().map(|v| build_targets::install_module_args(v, selected));

        let build_box = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(desk.heading("Build target", "Build target"))
            .child(div().flex().flex_wrap().gap_1().when(!self.editor_visible(), |d|d.children(target_btns)).child(button("bt-rescan", "Rescan modules", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.ship_refresh_modules();
                cx.notify();
            }))))
            .child(div().text_xs().text_color(rgb(MUTED)).child(module_note))
            .when(can_install && !confirming_module, |d| {
                d.child(button("bt-inst", format!("Install {} module…", selected.label()), OK).on_click(cx.listener(|this, _, _, cx| {
                    this.ship.confirm_tool = Some("module");
                    cx.notify();
                })))
            })
            .when(can_install && confirming_module, |d| match (unity_cli.clone(), install_args.clone()) {
                (Some(cli), Some(args)) => {
                    let shown = format!("{} {}", cli.display(), args.join(" "));
                    d.child(div().font_family(MONO).text_xs().text_color(rgb(TEXT)).child(format!("will run: {shown}")))
                        .child(div().text_xs().text_color(rgb(MUTED)).child("Downloads the module from Unity (works for Editors installed by Unity Hub / the Unity CLI). Android includes the SDK/NDK tools and OpenJDK child modules."))
                        .child(div().flex().gap_1().child(primary("bt-inst-ok", "Confirm install", OK).on_click(cx.listener(move |this, _, _, cx| {
                            this.ship.confirm_tool = None;
                            let recipe = toolchain_manager::InstallRecipe {
                                tool_id: format!("unity-module-{}", selected.id()),
                                title: format!("Unity {} Build Support", selected.label()),
                                steps: vec![toolchain_manager::InstallStep::Run {
                                    description: format!("unity {}", args.join(" ")),
                                    command: toolchain_manager::Command::new(cli.display().to_string(), args.clone()),
                                }],
                                requires_confirmation: true,
                                unverified: false,
                                post_install_manual_steps: vec![],
                            };
                            this.backend.run_install(recipe);
                            cx.notify();
                        }))).child(button("bt-inst-no", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.ship.confirm_tool = None;
                            cx.notify();
                        }))))
                }
                _ => d.child(div().text_xs().text_color(rgb(WARN)).child("Needs the Unity CLI (Setup → Unity CLI) and an Editor installed by Unity Hub/CLI — or add the module in Unity Hub → Installs → ⚙ → Add modules.")),
            })
            .when(selected == BuildTarget::Android, |d| d.child(desk.heading("Android settings", "Android settings")))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .when(!self.editor_visible(), |d| d
                        .child(primary("bt-dev", format!("Build {} (Dev)", selected.label()), OK).on_click(cx.listener(|this, _, _, cx| this.ship_build(None, true, cx))))
                        .child(button("bt-rel", format!("Build {} (Release)", selected.label()), ACCENT).on_click(cx.listener(|this, _, _, cx| this.ship_build(None, false, cx)))))
                    .when(selected == BuildTarget::Android, |d| {
                        d.child(button("bt-aab", toggle_label(self.ship.app_bundle, "App Bundle (.aab)"), if self.ship.app_bundle { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                            this.ship.app_bundle = !this.ship.app_bundle;
                            this.ship.android_feedback = None;
                            if !this.editor_visible() {
                                this.ship_save(cx);
                            }
                            cx.notify();
                        })))
                    }),
            )
            .when(selected == BuildTarget::Android, |d| {
                let return_scope = self.editor_visible().then(|| super::editor::OutputScope::capture(self)).flatten();
                d.child(div().flex().gap_1().child(div().flex_1().child(self.ship.keystore.clone())).child(div().w_48().child(self.ship.key_alias.clone())))
                    .child(div().text_xs().text_color(rgb(MUTED)).child("Signed builds read ANDROID_KEYSTORE_PASS / ANDROID_KEYALIAS_PASS from the secret store and run headless (close the Editor); without a keystore Unity signs with its debug key."))
                    .when_some(return_scope, |d, scope| {
                        let reload_scope = scope.clone();
                        let save_scope = scope.clone();
                        let dirty = self.ship.android_saved.as_ref().is_some_and(|saved| saved != &self.android_draft(cx));
                        d.child(div().flex().flex_wrap().gap_1()
                            .when(dirty, |d| d.child(button("android-save-settings", "Save Android settings", OK)
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    if window.is_window_active() {
                                        app.edit_android_settings(&save_scope, true, cx);
                                    }
                                }))))
                            .child(button("android-reload-settings", "Reload saved", MUTED)
                                .on_click(cx.listener(move |app, _, window, cx| {
                                    if window.is_window_active() {
                                        app.edit_android_settings(&reload_scope, false, cx);
                                    }
                                }))))
                        .when(dirty, |d| d.child(div().text_xs().text_color(rgb(WARN))
                            .child("Android draft. Builds use saved settings.")))
                        .when_some(self.ship.android_feedback.clone().filter(|(tone, _)| !dirty || *tone == WARN), |d, (tone, text)| {
                            d.child(div().text_xs().text_color(rgb(tone)).child(text))
                        })
                        .child(button("android-back-to-profile", "Back to Build Profiles", MUTED)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                if app.tab == super::Tab::Ship && !app.build_picker_open()
                                    && app.ship.target == Some(BuildTarget::Android) && scope.current(app)
                                {
                                    app.nav.sections.scroll.set_offset(Default::default());
                                    cx.notify();
                                }
                            })))
                    })
            })
            .child(desk.heading("Web preview", "Web preview"))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(button("pv-start", "Preview WebGL", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.ship_preview();
                        cx.notify();
                    })))
                    .when(self.ship.preview.is_some(), |d| {
                        let url = self.ship.preview.as_ref().map(|p| p.url()).unwrap_or_default();
                        d.child(chip(url, OK)).child(button("pv-stop", "Stop preview", WARN).on_click(cx.listener(|this, _, _, cx| {
                            this.ship.preview = None;
                            this.backend.log(Level::Info, "preview", "WebGL preview stopped");
                            cx.notify();
                        })))
                    }),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child("Serves the WebGL build folder read-only on 127.0.0.1 (random port, this computer only) and opens your browser."));

        // ---------------------------------------------------------------- publish
        let (butler, steamcmd, downloads) = self.ship_tools();
        let bin = studio_core::capabilities::tools_bin_dir().unwrap_or_else(|| PathBuf::from("bin"));
        let mut tool_rows = vec![];
        for (id, label, path, recipe) in [
            ("butler", "butler (itch.io)", butler.clone(), toolchain_manager::butler_recipe(Platform::current(), toolchain_manager::mac_arch() == "arm64", &downloads, &bin)),
            ("steamcmd", "steamcmd (Steam)", steamcmd.clone(), toolchain_manager::steamcmd_recipe(Platform::current(), &downloads, &bin)),
        ] {
            let ok = path.is_file();
            let confirming = self.ship.confirm_tool == Some(id);
            tool_rows.push(
                div()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .items_center()
                            .child(chip(if ok { format!("{label} ✓") } else { format!("{label} — not installed") }, if ok { OK } else { WARN }))
                            .when(!ok && !confirming, |d| {
                                d.child(button(SharedString::from(format!("tool-{id}")), "Install…", OK).on_click(cx.listener(move |this, _, _, cx| {
                                    this.ship.confirm_tool = Some(id);
                                    cx.notify();
                                })))
                            }),
                    )
                    .when(confirming, |d| {
                        let r = recipe.clone();
                        d.children(r.steps.iter().map(|s| div().pl_2().font_family(MONO).text_xs().text_color(rgb(MUTED)).child(s.description())))
                            .child(div().flex().gap_1().child(primary(SharedString::from(format!("tool-ok-{id}")), "Confirm install", OK).on_click(cx.listener(move |this, _, _, cx| {
                                this.ship.confirm_tool = None;
                                this.backend.run_install(r.clone());
                                cx.notify();
                            }))).child(button(SharedString::from(format!("tool-no-{id}")), "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                                this.ship.confirm_tool = None;
                                cx.notify();
                            }))))
                    }),
            );
        }
        let mut pub_targets = vec![];
        for t in BuildTarget::ALL.into_iter().filter(|t| t.publishable()) {
            let on = self.ship.targets.contains(&t);
            pub_targets.push(button(SharedString::from(format!("pt-{}", t.id())), toggle_label(on, t.label()), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                if !this.ship.targets.remove(&t) {
                    this.ship.targets.insert(t);
                }
                this.ship.retire_publish_review();
                cx.notify();
            })));
        }
        let publish_review = self.ship.publish_review.clone();
        let publishing = self.ship.publishing(None);
        let checking = self.ship.publish_check.is_some();
        let publish_owner = self.backend.studio().as_ref().map(Arc::downgrade);
        let last = self.backend.studio().and_then(|s| s.last_publish_label());

        let publish_box = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(desk.heading("Publish", "Publish"))
            .child(div().text_xs().text_color(rgb(MUTED)).child(match &last {
                Some(l) => format!("Last published: {l}"),
                None => "Not published from the studio yet.".into(),
            }))
            .children(tool_rows)
            .child(div().flex().gap_1().child(div().flex_1().child(self.ship.itch_user.clone())).child(div().flex_1().child(self.ship.itch_game.clone())))
            .child(div().flex().gap_1().child(div().w_32().child(self.ship.steam_appid.clone())).child(div().flex_1().child(self.ship.steam_depots.clone())).child(div().w_48().child(self.ship.steam_branch.clone())))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(button("pb-itch", toggle_label(self.ship.itch, "itch.io"), if self.ship.itch { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        this.ship.itch = !this.ship.itch;
                        this.ship.retire_publish_review();
                        cx.notify();
                    })))
                    .child(button("pb-steam", toggle_label(self.ship.steam, "Steam"), if self.ship.steam { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        this.ship.steam = !this.ship.steam;
                        this.ship.retire_publish_review();
                        cx.notify();
                    })))
                    .child(div().w_4())
                    .children(pub_targets),
            )
            .child(div().flex().gap_1().child(div().w_40().child(self.ship.version.clone())).child(button("pb-notes", "Draft notes from merged features", MUTED).on_click(cx.listener(|this, _, _, cx| {
                if let Some(s) = this.backend.studio() {
                    match s.draft_release_notes(&get(cx, &this.ship.version)) {
                        Ok(n) => set(cx, &this.ship.notes, n),
                        Err(e) => this.backend.log(Level::Error, "publish", format!("{e:#}")),
                    }
                }
                cx.notify();
            }))).child(button("pb-save", "Save settings", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.ship_save(cx);
                cx.notify();
            }))))
            .child(self.ship.notes.clone())
            .when(self.ship.steam, |d| d.child(div().flex().gap_1().child(div().flex_1().child(self.ship.steam_password.clone())).child(div().w_48().child(self.ship.steam_guard.clone()))))
            .when(publishing, |d| d.child(div().text_sm().child("Publish in progress")))
            .when(checking, |d| d.child(div().text_sm().child("Checking build files…")))
            .when_some(publish_owner.filter(|_| !publishing && !checking), |d, owner| {
                d.child(div().flex().gap_1().child(primary("pb-dry", "Dry run (preview uploads)", ACCENT)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ship_publish_review(&owner, cx);
                        cx.notify();
                    }))))
            })
            .when_some(publish_review, |d, review| {
                let confirm = review.confirmed;
                let p = review.plan;
                let lab = self.editor.in_lab();
                let ready = !p.is_empty() && !publishing && !lab;
                d.child(div().text_xs().text_color(rgb(TEXT)).child(p.confirmation()))
                    .children(p.warnings.iter().map(|w| div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {w}"))))
                    .children(p.commands.iter().map(|c| div().pl_2().font_family(MONO).text_xs().text_color(rgb(MUTED)).child(c.clone())))
                    .children(p.steam.iter().flat_map(|(_, _, v)| v.iter()).map(|(path, text)| {
                        div().pl_2().flex().flex_col().child(div().text_xs().text_color(rgb(MUTED)).child(path.display().to_string())).child(div().font_family(MONO).text_xs().text_color(rgb(MUTED)).child(text.clone()))
                    }))
                    .when(lab, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Uploads are disabled in this preview project.")))
                    .when(ready, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Save any destination changes before uploading.")))
                    .when(ready && !confirm, |d| {
                        let drawn = p.clone();
                        d.child(primary("pb-go", "Publish…", OK).on_click(cx.listener(move |this, _, _, cx| {
                            this.ship_confirm_publish(&drawn, true);
                            cx.notify();
                        })))
                    })
                    .when(ready && confirm, |d| {
                        let drawn = p.clone();
                        let cancelled = p.clone();
                        d.child(div().text_xs().text_color(rgb(WARN)).child("This uploads the folders listed above to the destinations shown — publicly visible on itch.io / Steam depending on your page and branch settings. Continue?"))
                            .child(div().flex().gap_1().child(primary("pb-yes", "Upload now", OK).on_click(cx.listener(move |this, _, _, cx| {
                                this.ship_publish(&drawn, cx);
                                cx.notify();
                            }))).child(button("pb-no", "Cancel", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                this.ship_confirm_publish(&cancelled, false);
                                cx.notify();
                            }))))
                    })
            })
            .child(div().text_xs().text_color(rgb(MUTED)).child("Keys: BUTLER_API_KEY and STEAM_USERNAME from Toolchain → Secrets vault (never given to agents). Release notes are prepended to Docs/CHANGELOG.md after a successful upload."));

        // ---------------------------------------------------------------- github
        let backlog: Vec<(i64, String, Option<String>)> = self
            .backlog
            .iter()
            .filter(|b| !b.status.is_terminal())
            .take(12)
            .map(|b| (b.id, b.prompt.lines().next().unwrap_or("").chars().take(70).collect(), self.backend.studio().and_then(|s| s.github_issue_for_backlog(b.id)).map(|l| l.url)))
            .collect();
        let github_box = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(desk.heading("Issues", "GITHUB ISSUES"))
            .child(div().flex().gap_1().child(div().flex_1().child(self.ship.gh_repo.clone())).child(div().w_48().child(self.ship.gh_label.clone())))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(button("gh-sync", toggle_label(self.ship.gh_sync, "Sync issues (comment progress, close on merge)"), if self.ship.gh_sync { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        this.ship.gh_sync = !this.ship.gh_sync;
                        this.ship_save(cx);
                        cx.notify();
                    })))
                    .child(button("gh-import", "Import labelled issues → Backlog", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.ship_save(cx);
                        if let Some(s) = this.backend.studio() {
                            this.backend.spawn("github", async move { s.github_import_issues().await.map(|_| ()) });
                        }
                        cx.notify();
                    }))),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Uses your own `gh auth login`. While sync is on, the studio comments on the linked issue when its blueprint is approved and its PR is opened, and closes it when the feature is merged (plus the Projects v2 status if [github] project is set in project.toml). Nothing is written to GitHub while sync is off except the buttons below.",
            ))
            .children(backlog.into_iter().map(|(id, title, link)| {
                div().flex().gap_1().items_center().child(div().flex_1().text_xs().text_color(rgb(TEXT)).truncate().child(format!("#{id} {title}"))).child(match link {
                    Some(url) => chip(url, OK).into_any_element(),
                    None => button(SharedString::from(format!("gh-mk-{id}")), "Create issue", MUTED)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.ship_save(cx);
                            if let Some(s) = this.backend.studio() {
                                this.backend.spawn("github", async move { s.github_create_issue(id).await.map(|_| ()) });
                            }
                            cx.notify();
                        }))
                        .into_any_element(),
                })
            }))
            .child(self.team_settings_box(cx));

        let steam_box = self.steam_panel(cx);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .when(self.editor_visible(), |d| d.child(self.build_profile_card(selected, cx)))
            .child(build_box).child(publish_box).child(github_box).child(steam_box)
    }
}

#[cfg(test)]
mod publish_review_tests {
    use super::*;

    #[tokio::test]
    async fn publish_confirms_only_the_drawn_plan_for_the_current_owner_once() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let (tx, _events) = studio_core::events::channel();
        let owner = Studio::open(dir.path(), Default::default(), tx).await?;
        let other_dir = tempfile::tempdir()?;
        let (other_tx, _other_events) = studio_core::events::channel();
        let other_owner = Studio::open(other_dir.path(), Default::default(), other_tx).await?;
        let target = BuildTarget::Macos;
        let build = target.folder(dir.path());
        std::fs::create_dir_all(&build)?;
        std::fs::write(build.join("player"), b"player")?;
        let mut settings = ShipSettings::default();
        settings.publish.itch.user = "local-lab".into();
        settings.publish.itch.game = "draft".into();
        let request = PublishRequest {
            itch: true,
            targets: vec![target],
            version: "1.0.0".into(),
            notes: "Reviewed notes".into(),
            ..PublishRequest::default()
        };
        let plan = studio_core::publish::make_plan(&settings.publish, dir.path(), &dir.path().join("unused"), &request, None)?;
        assert_eq!(plan.items.len(), 1);
        let plan = Arc::new(plan);
        let mut pending = Some(PublishReview {
            owner: Arc::downgrade(&owner),
            plan: plan.clone(),
            confirmed: false,
        });
        assert!(PublishReview::take_confirmed(&mut pending, &owner, &plan).is_none());
        pending.as_mut().unwrap().confirmed = true;
        assert!(PublishReview::take_confirmed(&mut pending, &other_owner, &plan).is_none());
        let stale = Arc::new(plan.as_ref().clone());
        assert!(PublishReview::take_confirmed(&mut pending, &owner, &stale).is_none());
        let review = PublishReview::take_confirmed(&mut pending, &owner, &plan).unwrap();
        assert!(PublishReview::take_confirmed(&mut pending, &owner, &plan).is_none());

        let mut edited = plan.as_ref().clone();
        assert!(review.recheck(&edited));
        edited.version = "1.0.1".into();
        assert_eq!(plan.items, edited.items);
        assert!(!review.recheck(&edited));
        edited = plan.as_ref().clone();
        edited.notes.push_str(" changed");
        assert!(!review.recheck(&edited));
        edited = plan.as_ref().clone();
        edited.itch[0].1 = "somewhere-else:mac".into();
        assert!(!review.recheck(&edited));

        std::fs::write(build.join("player"), b"update")?;
        let rebuilt = studio_core::publish::make_plan(
            &settings.publish,
            dir.path(),
            &dir.path().join("unused"),
            &request,
            None,
        )?;
        assert_eq!(plan.items[0].files, rebuilt.items[0].files);
        assert_eq!(plan.items[0].bytes, rebuilt.items[0].bytes);
        assert_ne!(plan.items[0].sha256, rebuilt.items[0].sha256);
        assert!(!review.recheck(&rebuilt));
        owner.shutdown().await;
        other_owner.shutdown().await;
        Ok(())
    }
}
