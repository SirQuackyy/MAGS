//! Project-aware studio with a single workspace and global approval banners.

mod studio;
mod decisions;
mod checkpoints;
mod render_check;
pub(crate) mod editor;
mod workflow;
pub(crate) mod cloud_records;
mod ai_playtest;
mod accessibility;
mod backlog;
mod runner_prompt;
mod budget;
mod balance;

/// "Build" button label for this platform's standalone target.
pub const BUILD_LABEL: &str = if cfg!(target_os = "macos") { "Build macOS app (Dev)" } else { "Build Windows (Dev)" };
mod capabilities;
mod code_health;
mod architecture;
mod coverage;
mod difficulty;
mod perf_fixer;
mod crashes;
mod design_doc;
mod devices;
mod cutscenes;
mod animator;
mod vfx;
mod diff_view;
mod repair_diff;
mod knowledge;
mod local_models;
mod editor_chat;
mod doctor;
mod forge;
mod game_ci;
mod licenses;
mod release;
mod agent_review;
mod graph_view;
mod golden;
mod heatmaps;
mod img3d;
mod l10n;
mod l10n_qa;
mod workspace;
mod materials;
mod extmodels_panel;
mod upscale_panel;
mod models;
mod levelgen;
mod lighting;
mod terrain;
mod scene_dressing;
mod physics_fx;
mod enemy_ai;
mod feel_tuner;
mod sketch;
mod ui_flow;
pub mod palette;
mod perf;
pub(crate) use perf::tip as tooltip;
mod playtest;
mod plugins;
mod narrative;
mod lipsync;
mod dubbing;
mod items;
mod progression;
mod settings;
pub(crate) use settings::{SessionHost, SessionPool, account_epoch};
pub(crate) use settings::account::{transient as transient_account_error, verify as verify_saved_project};
mod soak;
mod timeline;
mod tutorial;
mod cameras;
mod abilities;
mod environment;
mod vehicles;
mod surface_audio;
mod anim2d;
mod setup;
mod steam;
mod size_panel;
mod usage;
mod updates;
mod ship;
mod team;
mod voice;
mod store_kit;
mod runners;
mod jam;
mod upgrades;
mod tweak;
mod devlog;
mod scene_merge;
mod music;
mod nav;
mod repair_selection;
mod path;
mod desk;
mod search;
mod onboarding;
mod home;

use crate::backend::Backend;
use crate::preview::AssetPreview;
use crate::state::{Model, RowKind};
use crate::widgets::{button, chip, dot, fmt_tokens, primary, section, theme::*, ts_label, InputEvent, TextInput};
use gpui::{
    canvas, div, point, prelude::*, px, rgb, uniform_list, Bounds, Context, Entity, FocusHandle, PathBuilder, Pixels,
    ScrollHandle, ScrollStrategy, SharedString, Task, UniformListScrollHandle, Window,
};
use std::path::PathBuf;
use std::sync::Arc;
use studio_core::blueprint::{GateDecision, GateState};
use studio_core::dag::{Dag, TaskStatus};
use studio_core::db::{BacklogItem, CheckpointRow, PitchRow, ReviewItem, ReviewStatus};
use studio_core::events::{LaneState, Level};
use studio_core::health::Probe;
use studio_core::review::ReviewDecision;
use studio_core::Role;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Rpc,
    Logs,
    Problems,
}

/// Studio tabs are generated from the navigation table (`nav.rs`).
pub use nav::Tab;

pub struct StudioApp {
    editor: editor::Editor,
    backend: Arc<Backend>,
    model: Model,
    prompt: Entity<TextInput>,
    decisions: decisions::State,
    constraints: Entity<TextInput>,
    feedback: Entity<TextInput>,
    project_path: Entity<TextInput>,
    secret: Entity<TextInput>,
    secret_name: String,
    stream: UniformListScrollHandle,
    follow: bool,
    filter: Filter,
    filtered: Vec<usize>,
    filtered_len_at: usize,
    tab: Tab,
    review: Vec<ReviewItem>,
    revising_checkouts: std::collections::BTreeSet<PathBuf>,
    selected_review: Option<i64>,
    preview: Entity<AssetPreview>,
    pitches: Vec<PitchRow>,
    checkpoints: Vec<CheckpointRow>,
    checkpoint_review: checkpoints::State,
    toolchain: Option<toolchain_manager::ToolchainStatus>,
    confirm_install: Option<String>,
    issues: Vec<studio_core::forge::Issue>,
    attachments: Vec<PathBuf>,
    launch_check: Option<runner_prompt::Pending>,
    forge: forge::ForgeState,
    new_project_path: Entity<TextInput>,
    pipeline: &'static str,
    use_lfs: bool,
    /// New Game Project starter: (kit id, scene id) or none.
    starter: Option<(&'static str, &'static str)>,
    bundle_committed: bool,
    settings: settings::SettingsForm,
    caps_ui: capabilities::CapsUi,
    doctor: doctor::DoctorUi,
    usage_ui: usage::UsageUi,
    perf_ui: perf::PerfUi,
    code_health: code_health::HealthUi,
    game_ci: game_ci::GameCiUi,
    licenses: licenses::LicensesUi,
    release_ui: release::ReleaseUi,
    agent_review_ui: agent_review::AgentReviewUi,
    /// Architecture tab: guardrail rules (`.gamedev-agent/architecture.toml`).
    arch: architecture::ArchUi,
    /// Coverage tab: test coverage map.
    cov: coverage::CoverageUi,
    perf_fixer: perf_fixer::PerfFixerUi,
    difficulty_ui: difficulty::DifficultyUi,
    size_ui: size_panel::SizeUi,
    ship: ship::ShipUi,
    playtest_ui: playtest::PlaytestUi,
    heatmap_ui: heatmaps::HeatmapUi,
    golden_ui: golden::GoldenUi,
    soak_ui: soak::SoakUi,
    cutscene_ui: cutscenes::CutsceneUi,
    animator_ui: animator::AnimatorUi,
    vfx_ui: vfx::VfxUi,
    ai_playtest_ui: ai_playtest::AiPlaytestUi,
    l10n_ui: l10n::L10nUi,
    /// Localization tab → Localization QA.
    l10n_qa_ui: l10n_qa::L10nQaUi,
    /// Workspace tab + top-bar project switcher.
    workspace_ui: workspace::WorkspaceUi,
    tutorial_ui: tutorial::TutorialUi,
    cameras_ui: cameras::CamerasUi,
    abilities_ui: abilities::AbilitiesUi,
    surface_ui: surface_audio::SurfaceAudioUi,
    anim2d_ui: anim2d::Anim2dUi,
    budget_ui: budget::BudgetUi,
    team: team::TeamUi,
    design_doc_ui: design_doc::DesignDocUi,
    knowledge_ui: knowledge::KnowledgeUi,
    /// Settings → Local models.
    local_ui: local_models::LocalModelsUi,
    /// Chat tab (shared with Unity's Agent Studio window).
    chat_ui: editor_chat::EditorChatUi,
    runners_ui: runners::RunnersUi,
    jam_ui: jam::JamUi,
    upgrades_ui: upgrades::UpgradesUi,
    tweak_ui: tweak::TweakUi,
    music_ui: music::MusicUi,
    narrative_ui: narrative::NarrativeUi,
    lipsync_ui: lipsync::LipsyncUi,
    dub_ui: dubbing::DubUi,
    items_ui: items::ItemsUi,
    progression_ui: progression::ProgressionUi,
    devices: devices::DevicesUi,
    steam: steam::SteamUi,
    devlog: devlog::DevlogUi,
    scene_merge: scene_merge::SceneMergeUi,
    setup_steps: Vec<toolchain_manager::SetupStep>,
    /// Root focus: global shortcuts (gpui actions) dispatch through it.
    pub focus: FocusHandle,
    palette_open: bool,
    /// Visual diff review overlay ("Review changes").
    diff_review: Option<diff_view::ReviewUi>,
    /// Settings → Models and A/B runs.
    models_ui: models::ModelsUi,
    /// Agent run timeline on the feature card.
    timeline_ui: timeline::TimelineUi,
    a11y: accessibility::A11yUi,
    store_kit: store_kit::StoreKitUi,
    /// Balance tab: simulation models + ScriptableObject data sheets.
    balance: balance::BalanceUi,
    crashes: crashes::CrashesUi,
    /// Levels tab (generator + preview + build in Unity).
    levelgen: levelgen::LevelGenUi,
    /// Lighting tab (moods, probes, bake) and Terrain tab (generator + build).
    lighting: lighting::LightingUi,
    terrain: terrain::TerrainUi,
    /// Scene dressing tab (themes, probe, plan map, apply) and Physics FX tab (ragdoll, cloth, destruction).
    dressing: scene_dressing::SceneDressingUi,
    physfx: physics_fx::PhysicsFxUi,
    /// Enemy AI tab (behaviour trees + live debugger).
    enemy_ai_ui: enemy_ai::EnemyAiUi,
    /// Feel tuner tab (designer jump/move values → CharacterFeel).
    feel_ui: feel_tuner::FeelTunerUi,
    /// Environment tab (day/night, weather, water) and Vehicles tab (profile tuner, test tracks).
    env_ui: environment::EnvironmentUi,
    veh_ui: vehicles::VehiclesUi,
    /// Asset Forge → Image → 3D options + job list.
    img3d: img3d::Img3dUi,
    /// Materials tab (PBR generator + library).
    materials: materials::MaterialsUi,
    upscale_ui: upscale_panel::UpscaleUi,
    extmodels_ui: extmodels_panel::ExtModelsUi,
    /// Sketch level tab (paint / import a level, validate, build, decorate).
    sketch: sketch::SketchUi,
    /// UI flow tab (screen graph, wireframes, generated UI Toolkit screens).
    ui_flow: ui_flow::UiFlowUi,
    palette_input: Entity<TextInput>,
    palette_query: String,
    palette_scroll: ScrollHandle,
    palette_sel: Option<usize>,
    /// Return focus to the root after the palette closes from a keyboard event.
    palette_pending_blur: bool,
    backlog: Vec<BacklogItem>,
    backlog_input: Entity<TextInput>,
    backlog_priority: i64,
    /// Uncommitted changes in the main project (agents work from HEAD).
    uncommitted: usize,
    /// Voice Quick Edit (push-to-talk) state.
    voice: voice::VoiceUi,
    plugins_ui: plugins::PluginsUi,
    /// Sidebar, pins, recents, workspaces.
    nav: nav::NavUi,
    /// Home dashboard caches.
    home: home::HomeUi,
    /// First-run wizard, tab guides, What's new.
    onboarding: onboarding::OnboardingUi,
    /// Asset file names for global search (refreshed when the palette opens).
    asset_index: search::AssetIndex,
    render_check: Option<render_check::Probe>,
    _tasks: Vec<Task<()>>,
}

fn role_color(r: Role) -> u32 {
    r.color()
}

fn status_color(s: TaskStatus) -> u32 {
    match s {
        TaskStatus::Pending => MUTED,
        TaskStatus::Ready => TEXT,
        TaskStatus::Running => ACCENT,
        TaskStatus::AwaitingReview => WARN,
        TaskStatus::Paused => WARN,
        TaskStatus::Done => OK,
        TaskStatus::Failed => ERR,
        TaskStatus::Cancelled => MUTED,
    }
}

fn lane_color(s: LaneState) -> u32 {
    match s {
        LaneState::Idle | LaneState::Done => OK,
        LaneState::Starting | LaneState::Thinking | LaneState::RunningCommand | LaneState::CallingTool => ACCENT,
        LaneState::AwaitingReview | LaneState::Paused => WARN,
        LaneState::Stalled | LaneState::Failed => ERR,
    }
}

impl StudioApp {
    pub fn new(backend: Arc<Backend>, check: bool, cx: &mut Context<Self>) -> Self {
        let prompt = cx.new(|cx| TextInput::new(cx, "Describe a feature, bug, asset or question…", true));
        let palette_input = cx.new(|cx| TextInput::new(cx, "Type a command…", false));
        let backlog_input = cx.new(|cx| TextInput::new(cx, "Request to queue (feature, asset, bug, or a quick tweak)…", true));
        let constraints = cx.new(|cx| TextInput::new(cx, "Constraint to add (e.g. \"no new save-data fields\")", false));
        let feedback = cx.new(|cx| TextInput::new(cx, "Review note / feedback for the agent", true));
        let project_path = cx.new(|cx| TextInput::new(cx, "Path to your Unity project", false));
        let secret = cx.new(|cx| TextInput::new(cx, &format!("Paste API key (stored in {})", toolchain_manager::Platform::current().secret_store_name()), false).masked());
        let preview = cx.new(|_| AssetPreview::new());
        let new_project_path = cx.new(|cx| TextInput::new(cx, "Choose a folder for your new project", false));
        let forge = forge::ForgeState::new(cx);
        let ship = ship::ShipUi::new(cx);
        let team = team::TeamUi::new(cx);
        let balance = balance::BalanceUi::new(cx);
        let runners_ui = runners::RunnersUi::new(cx);
        let jam_ui = jam::JamUi::new(cx);
        let arch = architecture::ArchUi::new(cx);
        let upgrades_ui = upgrades::UpgradesUi::new(cx);
        let tweak_ui = tweak::TweakUi::new(cx);
        let music_ui = music::MusicUi::new(cx);
        let devices = devices::DevicesUi::new(cx);
        let steam = steam::SteamUi::new(cx);
        let game_ci = game_ci::GameCiUi::new(cx);
        let licenses = licenses::LicensesUi::new(cx);
        let release_ui = release::ReleaseUi::new(cx);
        let settings = settings::SettingsForm::new(&backend.config(), &backend.sessions, !check, cx);
        let budget_ui = budget::BudgetUi::new(&backend.config().budget, cx);
        let models_ui = models::ModelsUi::new(cx);
        let timeline_ui = timeline::TimelineUi::new(cx);

        cx.subscribe(&prompt, |this: &mut Self, _, ev: &InputEvent, cx| match ev {
            InputEvent::Submit(_) => this.run_cmd(palette::Cmd::Send, cx),
            InputEvent::SubmitAlt(_) => this.run_cmd(palette::Cmd::QuickEdit, cx),
            _ => {}
        })
        .detach();
        cx.subscribe(&project_path, |this: &mut Self, _, ev: &InputEvent, cx| {
            if let InputEvent::Submit(p) = ev {
                if !p.is_empty() {
                    this.backend.open_project(&PathBuf::from(p));
                    cx.notify();
                }
            }
        })
        .detach();
        cx.subscribe(&constraints, |this: &mut Self, input, ev: &InputEvent, cx| {
            if let InputEvent::Submit(c) = ev {
                this.submit_constraint(&input, c, cx);
            }
        })
        .detach();
        cx.subscribe(&backlog_input, |this: &mut Self, input, ev: &InputEvent, cx| match ev {
            InputEvent::Submit(t) if !t.is_empty() => {
                if this.enqueue_text(t.clone(), false, false) {
                    input.update(cx, |i, _| i.text.clear());
                }
                cx.notify();
            }
            InputEvent::SubmitAlt(t) if !t.is_empty() => {
                if this.enqueue_text(t.clone(), true, false) {
                    input.update(cx, |i, _| i.text.clear());
                }
                cx.notify();
            }
            _ => {}
        })
        .detach();
        cx.observe(&palette_input, |this: &mut Self, input, cx| {
            let query = &input.read(cx).text;
            if this.palette_query != *query {
                this.palette_query.clone_from(query);
                this.reset_palette_selection();
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&palette_input, |this: &mut Self, _, ev: &InputEvent, cx| {
            match ev {
                InputEvent::Submit(_) => {
                    if !this.palette_open {return}
                    let m = this.palette_matches(cx);
                    if let Some(e) = this.palette_sel.and_then(|index| m.get(index)).cloned() {
                        this.palette_open = false;
                        this.palette_pending_blur = true;
                        this.run_cmd(e.item.cmd, cx);
                    }
                }
                InputEvent::Nav(d) => {
                    if !this.palette_open { return }
                    let n = this.palette_matches(cx).len();
                    if n > 0 {
                        let index = this.palette_sel.map_or_else(
                            || if *d < 0 { n - 1 } else { 0 },
                            |index| (index as i64 + i64::from(*d)).rem_euclid(n as i64) as usize,
                        );
                        this.palette_sel = Some(index);
                        this.palette_scroll.scroll_to_item(index);
                    }
                }
                InputEvent::Cancel => {
                    this.palette_open = false;
                    this.palette_pending_blur = true;
                }
                InputEvent::SubmitAlt(_) => {}
            }
            cx.notify();
        })
        .detach();

        // Event pump: drain the engine channel in batches, one re-render per batch.
        let rx = backend.rx.clone();
        let pump = cx.spawn(async move |this, cx| {
            while let Some(mut batch) = rx.next_batch().await {
                if this
                    .update(cx, |app, cx| {
                        // Resolve the actual slot here, not when the background receiver woke.
                        app.workspace_track_switch(cx);
                        let owner = app.backend.studio().filter(|s| app.workspace_ui.owns_draft(s));
                        if let Some(s) = &owner {
                            batch.extend(app.backend.engines.desktop_events(s));
                        }
                        let mut merged = false;
                        let mut scene = false;
                        for e in batch {
                            merged |= playtest::is_main_merge(&e);
                            scene |= scene_merge::is_merge_event(&e);
                            app.model.apply(e);
                        }
                        app.resume_paired_folder();
                        if let Some(s) = owner.filter(|owner| app.backend.studio().is_some_and(|s| Arc::ptr_eq(&s, owner))) {
                            if merged { app.playtests_after_merge(s, cx); }
                            if scene { app.refresh_scene_sessions(true); }
                        }
                        if app.model.review_dirty {
                            app.model.review_dirty = false;
                            app.refresh_lists();
                        }
                        for url in std::mem::take(&mut app.model.open_urls) {
                            cx.open_url(&url);
                        }
                        if app.model.setup_dirty {
                            app.model.setup_dirty = false;
                            app.caps_ui.cache = None;
                            app.scan_toolchain();
                        }
                        if app.model.backlog_dirty {
                            app.model.backlog_dirty = false;
                            app.refresh_backlog();
                        }
                        cx.notify();
                    })
                    .is_err()
                {
                    break;
                }
            }
        });
        // 1 Hz tick for countdowns.
        let tick = cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(std::time::Duration::from_secs(1)).await;
            if this.update(cx, |app, cx| {
                // A network transition or wake need not produce an engine event.
                app.account_tick(cx);
                app.resume_paired_folder();
                if app.model.paused_until_ms.is_some() || app.workspace_ages_visible() { cx.notify() }
            }).is_err() {
                break;
            }
        });

        let first_run = backend.config().projects.is_empty();
        let ui_prefs = backend.config().ui;
        let mut monitoring=false;
        if !check && editor::lab().is_none() {
            let cfg=backend.config();
            if cfg.projects.iter().any(|project|crate::worker::background_enabled(&project.path)) {
                if let Err(e)=crate::worker::start_supervisor(){ backend.log(studio_core::events::Level::Warn,"background",e.to_string()); }
            }
            if let Some(last)=cfg.last_project {
                monitoring=crate::worker::pulse(&last).is_some();
                if !monitoring {backend.restore_project(&last);}
            }
            backend.refresh_codex();
        }
        let mut app = Self {
            editor: editor::Editor::new(),
            backend,
            model: Model::default(),
            prompt,
            decisions: Default::default(),
            constraints,
            feedback,
            project_path,
            secret,
            secret_name: "TRIPO_API_KEY".into(),
            stream: UniformListScrollHandle::new(),
            follow: true,
            filter: Filter::All,
            filtered: vec![],
            filtered_len_at: usize::MAX,
            tab: if monitoring { Tab::Workspace } else {Tab::Home},
            review: vec![],
            revising_checkouts: Default::default(),
            selected_review: None,
            preview,
            pitches: vec![],
            checkpoints: vec![],
            checkpoint_review: Default::default(),
            toolchain: None,
            confirm_install: None,
            issues: vec![],
            attachments: vec![],
            launch_check: None,
            forge,
            balance,
            new_project_path,
            pipeline: "URP",
            use_lfs: true,
            starter: Some(("third-person", "third-person")),
            bundle_committed: true,
            settings,
            caps_ui: Default::default(),
            doctor: Default::default(),
            usage_ui: Default::default(),
            perf_ui: Default::default(),
            code_health: Default::default(),
            game_ci,
            licenses,
            release_ui,
            agent_review_ui: agent_review::AgentReviewUi::new(),
            arch,
            cov: Default::default(),
            perf_fixer: Default::default(),
            difficulty_ui: Default::default(),
            size_ui: Default::default(),
            ship,
            playtest_ui: Default::default(),
            heatmap_ui: Default::default(),
            golden_ui: Default::default(),
            soak_ui: Default::default(),
            cutscene_ui: Default::default(),
            animator_ui: Default::default(),
            vfx_ui: Default::default(),
            ai_playtest_ui: Default::default(),
            l10n_ui: Default::default(),
            l10n_qa_ui: Default::default(),
            workspace_ui: Default::default(),
            tutorial_ui: Default::default(),
            cameras_ui: Default::default(),
            abilities_ui: Default::default(),
            surface_ui: Default::default(),
            anim2d_ui: Default::default(),
            budget_ui,
            team,
            design_doc_ui: Default::default(),
            knowledge_ui: Default::default(),
            local_ui: Default::default(),
            chat_ui: Default::default(),
            runners_ui,
            jam_ui,
            upgrades_ui,
            tweak_ui,
            music_ui,
            narrative_ui: Default::default(),
            lipsync_ui: Default::default(),
            dub_ui: Default::default(),
            items_ui: Default::default(),
            progression_ui: Default::default(),
            devices,
            steam,
            devlog: Default::default(),
            scene_merge: Default::default(),
            setup_steps: vec![],
            focus: cx.focus_handle().tab_stop(editor::enabled()),
            palette_open: false,
            diff_review: None,
            models_ui,
            timeline_ui,
            a11y: Default::default(),
            store_kit: store_kit::StoreKitUi::new(cx),
            crashes: Default::default(),
            levelgen: levelgen::LevelGenUi::new(cx),
            lighting: lighting::LightingUi::new(cx),
            terrain: terrain::TerrainUi::new(cx),
            dressing: scene_dressing::SceneDressingUi::new(cx),
            physfx: physics_fx::PhysicsFxUi::new(cx),
            enemy_ai_ui: enemy_ai::EnemyAiUi::new(cx),
            feel_ui: feel_tuner::FeelTunerUi::new(cx),
            env_ui: environment::EnvironmentUi::new(cx),
            veh_ui: vehicles::VehiclesUi::new(cx),
            img3d: Default::default(),
            materials: materials::MaterialsUi::new(cx),
            upscale_ui: Default::default(),
            extmodels_ui: extmodels_panel::ExtModelsUi::new(cx),
            sketch: sketch::SketchUi::new(cx),
            ui_flow: ui_flow::UiFlowUi::new(cx),
            palette_pending_blur: false,
            palette_input,
            palette_query: String::new(),
            palette_scroll: ScrollHandle::new(),
            palette_sel: Some(0),
            backlog: vec![],
            backlog_input,
            backlog_priority: 3,
            uncommitted: 0,
            voice: Default::default(),
            plugins_ui: Default::default(),
            nav: nav::NavUi { prefs: ui_prefs.clone(), window_width: 1180.0, ..Default::default() },
            home: Default::default(),
            onboarding: onboarding::OnboardingUi {
                whats_new: onboarding::show_whats_new(&ui_prefs.last_seen_version, env!("CARGO_PKG_VERSION")),
                ..Default::default()
            },
            asset_index: Default::default(),
            render_check: None,
            _tasks: vec![pump, tick],
        };
        if check {
            app.start_render_check(cx);
            return app;
        }
        app.start_editor(cx);
        if editor::lab().is_some() {
            app.onboarding.whats_new = false;
            return app;
        }
        app.refresh_backlog();
        app.scan_toolchain();
        // Home lists unfinished setup; brand-new machines get the guided tour instead.
        if onboarding::auto_show(&ui_prefs, !first_run) {
            app.open_wizard();
        }
        if ui_prefs.last_seen_version.is_empty() {
            // first run: nothing is "new" yet
            app.nav.prefs.last_seen_version = env!("CARGO_PKG_VERSION").to_owned();
            app.save_ui_prefs();
        }
        app
    }

    fn refresh_lists(&mut self) {
        self.refresh_crashes();
        let Some(s) = self.backend.studio() else { return };
        self.revising_checkouts = s.db.review_revision_checkouts().unwrap_or_default();
        self.review = s.db.review_items(None).unwrap_or_default().into_iter().filter(|i| !matches!(i.status, ReviewStatus::Superseded)).rev().collect();
        self.pitches = s.db.pitches().unwrap_or_default();
        if let Ok(reply) = s.db.latest_ideation_reply() {
            self.model.latest_ideation_reply = reply;
        }
        if let Some(idea) = &self.model.selected_idea {
            self.checkpoints = s.db.checkpoints(idea).unwrap_or_default();
        }
        for (key,_) in s.db.meta_prefixed("mags-deleted:").unwrap_or_default() {
            if let Some(id)=key.strip_prefix("mags-deleted:") {
                self.model.ideas.remove(id);
                if self.model.selected_idea.as_deref()==Some(id) {self.model.selected_idea=None;}
            }
        }
        let mut states=s.db.with(|c|{
            let mut q=c.prepare("SELECT idea,phase,affected,releases,downstream FROM workflow_state_v2")?;
            let states=q.query_map([],|r|Ok((r.get::<_,String>(0)?,(r.get::<_,String>(1)?,r.get::<_,u32>(2)? as usize,r.get::<_,u32>(3)? as usize,r.get::<_,u32>(4)? as usize))))?
                .collect::<Result<std::collections::HashMap<_,_>,_>>()?;
            Ok(states)
        }).unwrap_or_default();
        for idea in s.db.ideas().unwrap_or_default() {
            let v = self.model.ideas.entry(idea.id.clone()).or_default();
            if v.title.is_empty() {
                v.title = idea.title.clone();
            }
            if let Some((phase,affected,releases,downstream))=states.remove(&idea.id){
                v.phase_v2=phase; v.impact_v2=(affected,releases,downstream);
            }
            v.planning_failed=s.db.meta_get(&format!("mags-plan-error:{}",idea.id)).ok().flatten().is_some();
            v.cancelled = s.db.meta_get(&format!("mags-cancelled:{}", idea.id)).ok().flatten().is_some();
            v.gate = v.gate.or(Some(idea.gate));
            if v.blueprint.is_none() {
                v.blueprint = idea.blueprint.clone();
            }
            if v.nodes.is_empty() {
                v.nodes = s.db.tasks(&idea.id).unwrap_or_default().into_iter().map(|(n, _, _)| n).collect();
            }
            v.quick = idea.kind == studio_core::router::TaskKind::QuickEdit.label();
            v.merged_commit = s.main_merge_commit(&idea.id);
            v.discarded |= s.db.meta_get(&format!("discarded:{}", idea.id)).ok().flatten().is_some();
            if let Ok(Some(revert)) = s.main_merge_revert(&idea.id) {
                v.record_merge_revert(Some(revert));
                continue;
            }
            // MergeQueue is a live event. Its durable marker keeps completed work
            // actionable even if the app was closed before the user reviewed it.
            if matches!(v.phase_v2.as_str(), "adopted" | "return-pending") {
                v.merge = None;
                v.diff = None;
                v.main_merge = None;
                continue;
            }
            if s.rechecking_integration(&idea.id) {
                v.phase_v2 = "rechecking".into();
                v.merge = None;
                v.diff = None;
                continue;
            } else if v.phase_v2=="rechecking" { v.phase_v2.clear(); }
            let ready = !v.discarded && s.db.meta_get(&format!("merge-done:{}", idea.id)).ok().flatten().is_some();
            if ready && !v.merge.as_ref().is_some_and(|m| m.1) {
                v.merge = Some(("Integration checks passed.".to_owned(), true));
            }
            if !ready && v.merged_commit.is_none() && !v.nodes.is_empty()
                && v.nodes.iter().all(|n| n.status == studio_core::dag::TaskStatus::Done) {
                if let Ok(Some(reason)) = s.db.meta_get(&format!("merge-blocked:{}", idea.id)) {
                    v.merge = Some((reason, false));
                }
            }
            if !ready && v.merge.as_ref().is_some_and(|m| m.1) && v.merged_commit.is_none() {
                v.merge = None;
                v.diff = None;
            }
            if v.diff.is_none() && ready && v.merged_commit.is_none() && self.model.selected_idea.as_ref() == Some(&idea.id) {
                v.diff = s.feature_diff(&idea.id).ok();
            }
        }
        self.uncommitted = studio_core::bootstrap::uncommitted_changes(&s.paths.root);
        self.refresh_backlog();
    }

    // ------------------------------------------------------------ actions

    fn quick_edit(&mut self, text: String, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else {
            self.backend.log(Level::Warn, "ui", "open or initialize a project first (Setup tab)");
            self.tab = Tab::Setup;
            return;
        };
        self.quick_edit_owned(studio, text, None, cx);
    }

    fn quick_edit_owned(&mut self, studio: Arc<studio_core::engine::Studio>, text: String, saved_draft: Option<String>, cx: &mut Context<Self>) {
        self.backend.spawn("quick-edit", async move {
            studio.clone().quick_edit(text).await?;
            workspace::local_request::retire(&studio.db, saved_draft.as_deref());
            Ok(())
        });
        self.nav.filter = workflow::Filter::All;
        self.tab = Tab::Workflows;
        cx.notify();
    }

    fn run_game(&mut self) {
        match self.model.build_output.clone() {
            Some(output) => self.ship_run_output(&output),
            None => self.backend.log(Level::Warn, "run", format!("no build yet — {} first ({}+B)", crate::app::BUILD_LABEL, palette::MOD_LABEL)),
        }
    }

    fn build_dev(&mut self, cx: &mut Context<Self>) {
        if self.backend.studio().is_some() {
            let idea = self.model.selected_idea.clone().filter(|_| self.tab == Tab::Blueprint).filter(|i| {
                let v = self.model.ideas.get(i);
                v.and_then(|v| v.merge.as_ref()).map(|m| m.1).unwrap_or(false) && v.is_some_and(|v| v.merged_commit.is_none() && v.merge_revert.is_none())
            });
            self.ship_build(idea, true, cx);
        }
    }

    fn undo_merge(&mut self, idea: String) {
        if let Some(s) = self.backend.studio() {
            self.backend.spawn("undo-merge", async move {
                tokio::task::spawn_blocking(move || s.undo_merge(&idea)).await??;
                Ok(())
            });
        }
    }

    fn discard(&mut self, idea: String) {
        if let Some(s) = self.backend.studio() {
            if let Err(e) = s.discard(&idea) {
                self.backend.log(Level::Error, "quick-edit", format!("{e:#}"));
            }
        }
    }

    fn scan_toolchain(&mut self) {
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        let cfg = self.backend.toolchain_cfg.lock().unwrap().clone();
        let status = toolchain_manager::scan(root.as_deref(), &cfg);
        self.backend.auto_configure(&status, root.as_deref());
        self.setup_steps = toolchain_manager::setup_plan(&status, &cfg, root.as_deref());
        self.toolchain = Some(status);
        self.bundle_committed = root.as_deref().map(|r| !r.join(".gamedev-agent").exists() || studio_core::bootstrap::bundle_committed(r)).unwrap_or(true);
    }

    fn submit_with_attachments(&mut self, text: String, labels: Vec<String>, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else {
            self.backend.log(Level::Warn, "ui", "open or initialize a project first (Setup tab)");
            self.tab = Tab::Setup;
            return;
        };
        self.submit_owned(studio, text, labels, None, cx);
    }

    fn submit_owned(&mut self, studio: Arc<studio_core::engine::Studio>, text: String, labels: Vec<String>, saved_draft: Option<String>, cx: &mut Context<Self>) {
        if !self.backend.studio().is_some_and(|current| Arc::ptr_eq(&current, &studio)) {
            self.backend.log(Level::Warn, "runner", "Project changed. Review the request in the current project.");
            return;
        }
        if self.launch_check.is_some() {
            self.backend.log(Level::Warn, "runner", "Finish reviewing the pending request first.");
            return;
        }
        let refs = std::mem::take(&mut self.attachments);
        self.retire_request_preview(cx);
        self.review_launch(studio.paths.root.clone(), runner_prompt::Action::Submit(text, labels, refs, saved_draft), cx);
        cx.notify();
    }

    fn submit_prompt(&mut self, text: String, cx: &mut Context<Self>) {
        if self.backend.studio().is_some() {
            self.prompt.update(cx, |p, _| { if p.text.trim() == text { p.text.clear(); } });
            self.nav.filter = workflow::Filter::All;
            self.tab = Tab::Workflows;
        }
        self.submit_with_attachments(text, vec![], cx);
    }

    fn gate(&mut self, d: GateDecision, cx: &mut Context<Self>) {
        let (Some(studio), Some(idea)) = (self.backend.studio(), self.model.selected_idea.clone()) else { return };
        if matches!(d, GateDecision::Approve) {
            self.review_launch(studio.paths.root.clone(), runner_prompt::Action::Approve(idea), cx);
        } else {
            self.backend.spawn("gate", async move { studio.decide_gate(idea, d).await });
        }
        cx.notify();
    }

    fn review_decide(&mut self, id: i64, d: ReviewDecision, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else { return };
        self.backend.spawn("review", async move { studio.review_decision(id, d).await });
        self.preview.update(cx, |p, cx| p.clear(cx));
        self.selected_review = None;
        cx.notify();
    }

    // ------------------------------------------------------------- panes

    fn agents(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let health = self.model.health.probes.clone();
        let lanes: Vec<_> = self.model.lanes.values().cloned().collect();
        div()
            .id("agents")
            .w(px(if self.nav.window_width >= 1100. { 270. } else { 214. }))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .bg(rgb(PANEL))
            .border_r_1()
            .border_color(rgb(BORDER))
            .p_2()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("LIVE HEALTH"))
            .children(health.into_iter().map(|p| {
                let c = match p.state {
                    Probe::Online => OK,
                    Probe::Offline => WARN,
                    Probe::Missing => ERR,
                    Probe::Unknown => MUTED,
                };
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(dot(c))
                    .child(div().w(px(56.)).text_xs().text_color(rgb(TEXT)).child(p.name))
                    .child(div().flex_1().min_w_0().text_xs().text_color(rgb(MUTED)).child(p.detail))
            }))
            .child(section("ACTIVE AGENT LANES"))
            .when(lanes.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No agents running — only the agents a task needs are spun up.")))
            .children(lanes.into_iter().map(|l| {
                let role = l.role;
                div()
                    .id(SharedString::from(format!("lane-{}", role.dir())))
                    .p_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .border_l_4()
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(PANEL2)))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .child(chip(role.badge(), role_color(role)))
                            .child(div().text_xs().text_color(rgb(TEXT)).child(role.display_name()))
                            .child(div().flex_1())
                            .child(dot(lane_color(l.state))),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(l.detail.clone()))
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .when_some(l.task.clone(), |d, t| d.child(t))
                            .when_some(l.tokens, |d, t| d.child(format!("{} tok", fmt_tokens(t))))
                            .when_some(l.context_pct, |d, p| d.child(format!("ctx {p:.0}%"))),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.tab = Tab::Lane(role);
                        cx.notify();
                    }))
            }))
    }

    fn dag_view(&self, view: Option<&studio::tasks::View>, cx: &mut Context<Self>) -> impl IntoElement {
        const W: f32 = 168.0;
        const H: f32 = 46.0;
        const GX: f32 = 56.0;
        const GY: f32 = 12.0;
        let nodes = view.map(studio::tasks::View::nodes).or_else(||
            self.model.selected_idea.as_ref().and_then(|i| self.model.ideas.get(i)).map(|v| v.nodes.clone())).unwrap_or_default();
        let dag = Dag::from_nodes(nodes.clone()).ok();
        let mut pos = std::collections::BTreeMap::new();
        if let Some(d) = &dag {
            let layers = d.layers();
            let mut rows: std::collections::BTreeMap<usize, usize> = Default::default();
            for n in d.nodes() {
                let l = layers.get(&n.id).copied().unwrap_or(0);
                let r = rows.entry(l).or_default();
                pos.insert(n.id.clone(), (12.0 + l as f32 * (W + GX), 12.0 + *r as f32 * (H + GY)));
                *r += 1;
            }
        }
        let max_x = pos.values().map(|p| p.0).fold(0.0f32, f32::max) + W + 24.0;
        let max_y = pos.values().map(|p| p.1).fold(0.0f32, f32::max) + H + 24.0;
        let mut edges: Vec<((f32, f32), (f32, f32), bool)> = vec![];
        let visible=dag.as_ref().map(Dag::display_edges).unwrap_or_default();
        for n in &nodes {
            let Some(to) = pos.get(&n.id).copied() else { continue };
            for d in visible.get(&n.id).unwrap_or(&n.deps) {
                if let Some(from) = pos.get(d).copied() {
                    let done = dag.as_ref().and_then(|g|g.get(d)).is_some_and(|p|p.status == TaskStatus::Done);
                    edges.push((from, to, done));
                }
            }
        }
        div()
            .id("dag")
            .h(px(250.))
            .w_full()
            .overflow_scroll()
            .bg(rgb(BG))
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .relative()
                    .w(px(max_x.max(400.)))
                    .h(px(max_y.max(120.)))
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds: Bounds<Pixels>, _, window, _| {
                                for ((fx, fy), (tx, ty), done) in &edges {
                                    let a = point(bounds.origin.x + px(fx + W), bounds.origin.y + px(fy + H / 2.0));
                                    let b = point(bounds.origin.x + px(*tx), bounds.origin.y + px(ty + H / 2.0));
                                    let mut pb = PathBuilder::stroke(px(1.5));
                                    pb.move_to(a);
                                    pb.cubic_bezier_to(b, point(a.x + px(GX / 2.0), a.y), point(b.x - px(GX / 2.0), b.y));
                                    if let Ok(path) = pb.build() {
                                        window.paint_path(path, rgb(if *done { OK } else { BORDER }));
                                    }
                                }
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .children(nodes.iter().map(|n| {
                        let (x, y) = pos.get(&n.id).copied().unwrap_or((0.0, 0.0));
                        let role = n.role;
                        let task = n.id.clone();
                        let selected = view.is_some_and(|v| v.active(self, &task));
                        let tile = div()
                            .id(SharedString::from(format!("node-{}", n.id)))
                            .absolute()
                            .left(px(x))
                            .top(px(y))
                            .w(px(W))
                            .h(px(H))
                            .p_1()
                            .rounded_md()
                            .bg(rgb(if selected {tint(ACCENT)} else {PANEL2}))
                            .border_1()
                            .border_color(rgb(if selected {ACCENT} else {status_color(n.status)}))
                            .cursor_pointer()
                            .child(div().flex().gap_1().items_center().child(chip(role.badge(), role.color())).child(div().text_xs().text_color(rgb(status_color(n.status))).child(format!("{:?}", n.status))))
                            .child(div().text_xs().text_color(rgb(TEXT)).truncate().child(n.title.clone()));
                        if let Some(view) = view { view.graph_node(tile, task, cx) } else { tile }
                    })),
            )
    }

    fn recompute_filter(&mut self) {
        if self.filtered_len_at == self.model.rows.len() && self.filter == Filter::All {
            return;
        }
        self.filtered = match self.filter {
            Filter::All => (0..self.model.rows.len()).collect(),
            Filter::Rpc => self.model.rows.iter().enumerate().filter(|(_, r)| r.kind == RowKind::Rpc).map(|(i, _)| i).collect(),
            Filter::Problems => self.model.rows.iter().enumerate().filter(|(_, r)| matches!(r.kind, RowKind::Log(Level::Warn | Level::Error))).map(|(i, _)| i).collect(),
            Filter::Logs => self.model.rows.iter().enumerate().filter(|(_, r)| r.kind != RowKind::Rpc).map(|(i, _)| i).collect(),
        };
        self.filtered_len_at = self.model.rows.len();
    }

    fn activity(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let agents = self.agents(cx);
        let stream = self.event_stream(cx);
        div().flex_1().min_h_0().flex().child(agents).child(stream)
    }

    fn event_stream(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.recompute_filter();
        let count = self.filtered.len();
        if self.follow && count > 0 {
            self.stream.scroll_to_item(count - 1, ScrollStrategy::Bottom);
        }
        let filter_btn = |id: &'static str, label: &'static str, f: Filter, cur: Filter| {
            button(id, label, if f == cur { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.filter = f;
                this.nav.event_detail = None;
                this.filtered_len_at = usize::MAX;
                cx.notify();
            }))
        };
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_wrap()
                    .child(filter_btn("f-all", "All", Filter::All, self.filter))
                    .child(filter_btn("f-err", "Warnings & errors", Filter::Problems, self.filter))
                    .child(filter_btn("f-rpc", "Tools", Filter::Rpc, self.filter))
                    .child(filter_btn("f-log", "Studio", Filter::Logs, self.filter))
                    .child(div().flex_1())
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{count} rows")))
                    .child(button("follow", if self.follow { "● Follow" } else { "○ Follow" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.follow = !this.follow;
                        cx.notify();
                    }))),
            )
            .when_some(self.nav.event_detail.clone(), |d, detail| {
                d.child(div().id("event-detail").max_h(px(150.)).overflow_scroll().p_2().bg(rgb(PANEL2))
                    .child(button("close-event", "Close details", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.nav.event_detail = None;
                        cx.notify();
                    })))
                    .child(div().text_sm().child(detail)))
            })
            .when(count == 0, |d| d.child(div().text_sm().text_color(rgb(MUTED)).child("No matching events yet.")))
            .child(
                uniform_list(
                    "stream",
                    count,
                    cx.processor(|this, range: std::ops::Range<usize>, _window, cx| {
                        range
                            .filter_map(|ix| {
                                let row = this.model.rows.get(*this.filtered.get(ix)?)?;
                                let (c, tag) = match row.kind {
                                    RowKind::Rpc => (ACCENT, "rpc"),
                                    RowKind::Log(Level::Error) => (ERR, "err"),
                                    RowKind::Log(Level::Warn) => (WARN, "wrn"),
                                    RowKind::Log(_) => (MUTED, "log"),
                                };
                                let detail = format!("{}  {}\n{}", ts_label(row.ts), row.source, row.text);
                                Some(
                                    div()
                                        .id(ix)
                                        .cursor_pointer()
                                        .hover(|d| d.bg(rgb(PANEL2)))
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.nav.event_detail = Some(detail.clone());
                                            cx.notify();
                                        }))
                                        .flex()
                                        .gap_2()
                                        .h(px(23.))
                                        .font_family(MONO)
                                        .text_xs()
                                        .whitespace_nowrap()
                                        .overflow_hidden()
                                        .child(div().w(px(60.)).flex_none().text_color(rgb(MUTED)).child(ts_label(row.ts)))
                                        .child(div().w(px(26.)).flex_none().text_color(rgb(c)).child(tag))
                                        .child(div().w(px(80.)).flex_none().text_color(rgb(MUTED)).truncate().child(row.source.clone()))
                                        .child(div().flex_1().min_w_0().text_color(rgb(TEXT)).truncate().child(row.text.clone())),
                                )
                            })
                            .collect::<Vec<_>>()
                    }),
                )
                .track_scroll(&self.stream)
                .flex_1()
                .min_h(px(120.))
                .bg(rgb(BG))
                .rounded_md()
                .p_1(),
            )
    }

    fn workspace_content(&mut self, cx: &mut Context<Self>, pane_height: Option<f32>) -> impl IntoElement {
        let short_forge = pane_height.filter(|&height| height < 460. && self.forge_has_preview());
        let compact = short_forge.is_some();
        let key = if self.tab == Tab::Blueprint { self.model.selected_idea.as_deref().unwrap_or_default() } else { "" };
        let key = if self.tab == Tab::Workspace { self.workspace_section_key() } else { key };
        let tab_id = nav::meta(self.tab).id;
        let id = SharedString::from(format!("content-{tab_id}-{key}"));
        let studio = self.backend.studio();
        let project_changed = !self.nav.section_project.owns(studio.as_ref());
        if project_changed {
            self.nav.section_project.bind(studio.as_ref());
            self.nav.section_scrolls.clear();
            self.nav.related_tools.clear();
        }
        self.nav.related_tools.retain_at(self.tab);
        let connections = self.connections(cx);
        let remember_scroll = self.editor_visible()
            && !matches!(self.tab, Tab::Blueprint | Tab::Workspace | Tab::Lane(_));
        let changed = project_changed || self.nav.page_key.as_ref() != Some(&id)
            || self.nav.section_tracks_tool != remember_scroll;
        self.nav.page_key = Some(id.clone());
        self.nav.section_tracks_tool = remember_scroll;
        if remember_scroll {
            self.nav.sections.scroll = self.nav.section_scrolls.entry(tab_id).or_default().clone();
        }
        self.nav.sections.begin(changed && !remember_scroll);
        let guide = self.guide_panel(cx);
        let body = match self.tab {
            Tab::Home => self.home_tab(cx).into_any_element(),
            Tab::Workflows => self.workflows(false, cx).into_any_element(),
            Tab::Tools => self.tool_catalog(cx).into_any_element(),
            Tab::Activity => self.activity(cx).into_any_element(),
            Tab::Blueprint => div().flex().flex_col().gap_3().child(self.workflow_header(cx)).child(self.blueprint_tab(cx)).into_any_element(),
            Tab::Review => self.review_tab(cx).into_any_element(),
            Tab::Pitches => self.pitches_tab(cx).into_any_element(),
            Tab::Checkpoints => self.checkpoints_tab(cx).into_any_element(),
            Tab::Toolchain => self.toolchain_tab(cx).into_any_element(),
            Tab::Ship => self.ship_tab(cx).into_any_element(),
            Tab::Setup => self.setup_tab(cx).into_any_element(),
            Tab::Workspace => self.workspace_tab(cx).into_any_element(),
            Tab::Settings => self.settings_tab(cx).into_any_element(),
            Tab::Balance => self.balance_tab(cx).into_any_element(),
            Tab::Forge => self.forge_tab(cx, short_forge).into_any_element(),
            Tab::Levels => self.levels_tab(cx).into_any_element(),
            Tab::Lighting => self.lighting_tab(cx).into_any_element(),
            Tab::Terrain => self.terrain_tab(cx).into_any_element(),
            Tab::SceneDressing => self.scene_dressing_tab(cx).into_any_element(),
            Tab::PhysicsFx => self.physics_fx_tab(cx).into_any_element(),
            Tab::EnemyAi => self.enemy_ai_tab(cx).into_any_element(),
            Tab::FeelTuner => self.feel_tuner_tab(cx).into_any_element(),
            Tab::Materials => self.materials_tab(cx).into_any_element(),
            Tab::SketchLevel => self.sketch_tab(cx).into_any_element(),
            Tab::UiFlow => self.ui_flow_tab(cx).into_any_element(),
            Tab::Backlog => self.backlog_tab(cx).into_any_element(),
            Tab::Usage => div().flex().flex_col().gap_2().child(self.budget_section(cx)).child(self.usage_tab(cx)).into_any_element(),
            Tab::Performance => self.perf_tab(cx).into_any_element(),
            Tab::CodeHealth => self.code_health_tab(cx).into_any_element(),
            Tab::GameCi => self.game_ci_tab(cx).into_any_element(),
            Tab::Licenses => self.licenses_tab(cx).into_any_element(),
            Tab::Release => self.release_tab(cx).into_any_element(),
            Tab::AgentReview => self.agent_review_tab(cx).into_any_element(),
            Tab::Architecture => self.architecture_tab(cx).into_any_element(),
            Tab::Coverage => self.coverage_tab(cx).into_any_element(),
            Tab::Difficulty => self.difficulty_tab(cx).into_any_element(),
            Tab::Playtests => self.playtest_tab(cx).into_any_element(),
            Tab::Heatmaps => self.heatmaps_tab(cx).into_any_element(),
            Tab::Golden => self.golden_tab(cx).into_any_element(),
            Tab::Soak => self.soak_tab(cx).into_any_element(),
            Tab::Cutscenes => self.cutscenes_tab(cx).into_any_element(),
            Tab::Animator => self.animator_tab(cx).into_any_element(),
            Tab::Vfx => self.vfx_tab(cx).into_any_element(),
            Tab::Localization => div().flex().flex_col().gap_2().child(self.l10n_tab(cx)).child(self.dubbing_section(cx)).child(self.l10n_qa_section(cx)).into_any_element(),
            Tab::Accessibility => self.accessibility_tab(cx).into_any_element(),
            Tab::StoreKit => self.store_kit_tab(cx).into_any_element(),
            Tab::Crashes => self.crashes_tab(cx).into_any_element(),
            Tab::DesignDoc => self.design_doc_tab(cx).into_any_element(),
            Tab::Knowledge => self.knowledge_tab(cx).into_any_element(),
            Tab::Chat => self.editor_chat_tab(cx).into_any_element(),
            Tab::Jam => self.jam_tab(cx).into_any_element(),
            Tab::Upgrades => self.upgrades_tab(cx).into_any_element(),
            Tab::Tweak => self.tweak_tab(cx).into_any_element(),
            Tab::Music => self.music_tab(cx).into_any_element(),
            Tab::Narrative => div().flex().flex_col().gap_2().child(self.narrative_tab(cx)).child(self.lipsync_section(cx)).into_any_element(),
            Tab::Items => self.items_tab(cx).into_any_element(),
            Tab::Progression => self.progression_tab(cx).into_any_element(),
            Tab::Tutorial => self.tutorial_tab(cx).into_any_element(),
            Tab::Cameras => self.cameras_tab(cx).into_any_element(),
            Tab::Abilities => self.abilities_tab(cx).into_any_element(),
            Tab::Environment => self.environment_tab(cx).into_any_element(),
            Tab::Vehicles => self.vehicles_tab(cx).into_any_element(),
            Tab::SurfaceAudio => self.surface_audio_tab(cx).into_any_element(),
            Tab::Anim2d => self.anim2d_tab(cx).into_any_element(),
            Tab::Devices => self.devices_tab(cx).into_any_element(),
            Tab::Devlog => self.devlog_tab(cx).into_any_element(),
            Tab::Lane(r) => self.lane_tab(r, cx).into_any_element(),
        };
        let header = self.tab_header(cx, compact);
        let page = div().relative().flex_1().min_w_0().h_full().flex().flex_col()
            .children(self.paint_marker()).child(header);
        let (connections_above, connections_below) = if compact { (None, connections) } else { (connections, None) };
        let page = page.children(connections_above).children(guide);
        if self.tab == Tab::Activity {
            return page.child(body);
        }
        page.children(self.workspace_rail(cx))
            .children(self.nav.sections.links(cx))
            .children(self.forge_decision_bar(cx, compact))
            .children(self.recorded_result_bar(cx))
            .child(div().id(id).flex_1().min_h_0().overflow_scroll().track_scroll(&self.nav.sections.scroll)
                .child(div().w_full().min_w(px(320.))
                    .p(px(if compact { 8. } else { 12. }))
                    .child(body).children(connections_below)))
    }

    fn blueprint_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let Some(idea) = self.model.selected_idea.clone() else {
            return div().text_xs().text_color(rgb(MUTED)).child("Choose a workflow to see its plan and progress, or start a request on Home.");
        };
        let timeline = (!self.model.ideas.get(&idea).is_some_and(|v| v.quick)).then(|| self.timeline_section(&idea, cx));
        let v = self.model.ideas.get(&idea);
        let gate = v.and_then(|v| v.gate);
        let merge = v.filter(|v| !v.discarded && v.merge_revert.is_none()).and_then(|v| v.merge.clone());
        let pr = v.and_then(|v| v.pr.clone());
        if v.is_some_and(|v| v.quick) {
            return self.quick_card(idea, cx);
        }
        let diff = v.and_then(|v| v.diff.clone());
        let main_merge = v.and_then(|v| v.main_merge.clone());
        let merged_commit = v.and_then(|v| v.merged_commit.clone());
        let merge_revert = v.and_then(|v| v.merge_revert.clone());
        let plugin_gates = self.backend.studio().map(|s| s.plugin_gate_results(&idea)).unwrap_or_default();
        let uncommitted = self.uncommitted;
        let Some(bp) = v.and_then(|v| v.blueprint.clone()) else {
            return div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_sm().text_color(rgb(MUTED)).child(if gate == Some(GateState::Rejected) {
                    "This request was rejected."
                } else { "No approved plan yet. Check Activity for progress or errors." }))
                .child(button("plan-logs", "View activity", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                    this.go_tab(Tab::Activity);
                    cx.notify();
                })))
                .children(timeline);
        };
        let awaiting = gate == Some(GateState::AwaitingApproval);
        self.bind_plan(&idea, &bp, awaiting, cx);
        let estimate = if awaiting { self.budget_estimate_line(&idea) } else { None };
        let sev = |s: &str| match s { "blocker" => ERR, "major" => WARN, _ => MUTED };
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(sections.panel("Plan")
                .child(div().text_sm().text_color(rgb(TEXT)).child(bp.summary.clone()))
                .when(matches!(gate, Some(GateState::Revising | GateState::Critiquing)), |d| {
                    d.child(div().text_xs().text_color(rgb(WARN)).child("Review in progress. This is the last published plan."))
                })
                .when(!bp.constraints.is_empty(), |d| {
                    let heading = if gate == Some(GateState::Approved) {
                        "APPROVED CONSTRAINTS"
                    } else {
                        "CONSTRAINTS IN THIS PLAN"
                    };
                    d.child(section(heading)).children(bp.constraints.iter().map(|constraint| {
                        div().text_sm().text_color(rgb(TEXT)).child(format!("• {constraint}"))
                    }))
                })
                .when(!bp.risks.is_empty(), |d| d.child(section("RISKS")).children(bp.risks.iter().map(|r| div().text_sm().text_color(rgb(WARN)).child(format!("• {r}")))))
                .when(awaiting && uncommitted > 0, |d| {
                d.child(div().text_xs().text_color(rgb(WARN)).child(format!("{uncommitted} uncommitted change(s) in your project are invisible to agents (they start from your last commit). Use “Save point & approve” to include them.")))
            })
                .when(awaiting, |d| {
                d.child(section("PLAN APPROVAL"))
                    .when_some(self.backlog.iter().find(|i|i.idea_id.as_deref()==Some(idea.as_str())).and_then(|i|i.note.clone()),|d,n| d.child(div().text_sm().text_color(rgb(ACCENT)).child(n)))
                    .children(estimate)
                    .child(
                        div()
                            .flex().flex_wrap()
                            .gap_2()
                            .child(primary("approve", "Approve plan", OK).on_click(self.plan_click(decisions::PlanAction::Approve,cx)))
                            .when(uncommitted > 0, |d| {
                                d.child(primary("sp-approve", format!("Review save point & approve… ({uncommitted} changes)"), WARN)
                                    .on_click(self.plan_click(decisions::PlanAction::SaveAndApprove,cx)))
                            })
                            .child(button("reject", "Reject", ERR).on_click(self.plan_click(decisions::PlanAction::Reject,cx))),
                    )
                    .child(self.constraints.clone())
                    .child(div().text_xs().text_color(rgb(MUTED)).child("Enter adds the constraint and re-drafts the blueprint (with a fresh critique pass)."))
            })
                .when_some(merge, |d, (msg, ok)| {
                d.child(section("MERGE QUEUE"))
                    .child(div().text_xs().text_color(rgb(if ok { OK } else { ERR })).child(msg))
                    .child(plugins::gate_results(&plugin_gates, !ok, cx))
                    .when(!ok, |d| d.child(diff_view::review_button_with_label("Inspect candidate changes", cx)))
                    .when(ok, |d| {
                    d.when_some(diff.clone(), |d, diff| d.child(diff_view(&diff)))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .when(diff.is_some() && merged_commit.is_some(), |d| d.child(diff_view::review_button(cx)))
                                .when(merged_commit.is_some(), |d| d.child(ai_playtest::feature_button(cx)))
                                .when(merged_commit.is_none(), |d| {
                                    d.child(primary("merge-main", "Review and merge…", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(idea) = this.model.selected_idea.clone() {
                                            this.open_diff_review(idea, cx);
                                        }
                                        cx.notify();
                                    })))
                                })
                                .when_some(merged_commit.clone(), |d, c| {
                                    d.child(chip(format!("merged as {}", &c[..8.min(c.len())]), OK)).child(button("undo-merge", "↶ Undo merge", WARN).on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(idea) = this.model.selected_idea.clone() {
                                            this.undo_merge(idea);
                                        }
                                        cx.notify();
                                    })))
                                })
                                .child(button("pr", "Open PR", ACCENT).on_click(cx.listener(|this, _, _, _| {
                                    if let (Some(s), Some(idea)) = (this.backend.studio(), this.model.selected_idea.clone()) {
                                        this.backend.spawn("pr", async move { s.open_pr(idea).await.map(|_| ()) });
                                    }
                                }))),
                        )
                        .when_some(main_merge.clone(), |d, (ok, m)| d.child(div().text_xs().text_color(rgb(if ok { OK } else { ERR })).child(m)))
                })
            })
                .when_some(merge_revert, |d, rev| d.child(chip(format!("Merge reverted · {rev:.8}"), MUTED)))
                .when_some(pr, |d, url| d.child(div().text_xs().text_color(rgb(ACCENT)).child(url))))
            .child(sections.panel("Agents")
                .child(div().flex().flex_wrap().gap_1().children(bp.activated_agents.iter().map(|r| chip(r.display_name(), r.color())))))
            .child(sections.panel("Architecture")
                .children(bp.architecture.modules.iter().map(|m| {
                div()
                    .child(div().text_xs().text_color(rgb(ACCENT)).child(format!("{} · {} · asmdef {}", m.name, m.namespace, m.asmdef)))
                    .children(m.classes.iter().map(|c| div().pl_2().text_xs().text_color(rgb(TEXT)).child(format!("{} [{}] — {}", c.name, c.kind, c.responsibility))))
            }))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("Event channels: {} · Save data: {}", bp.architecture.event_channels.join(", "), bp.architecture.save_data_impact))))
            .child(sections.panel("Assets and animation")
                .children(bp.assets.iter().map(|a| {
                div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "{:?} · {} — {} [{}]{}",
                    a.kind,
                    a.name,
                    a.description,
                    a.budget,
                    if a.clips.is_empty() { String::new() } else { format!(" clips: {}", a.clips.join(", ")) }
                ))
            })))
            .child(sections.panel("Tests")
                .children(bp.test_plan.iter().map(|t| div().text_xs().text_color(rgb(TEXT)).child(format!("[{}] {} — {}", t.kind, t.name, t.asserts)))))
            .child(sections.panel("Scope")
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                "{} scripts · {} models · {} animations · {} UI screens · {} SFX",
                bp.scope.scripts, bp.scope.models, bp.scope.animations, bp.scope.ui_screens, bp.scope.sfx
            )))
                .when(!bp.critique.is_empty(), |d| {
                d.child(section("ADVERSARIAL CRITIQUE (Unity Systems + QA)")).children(bp.critique.iter().map(|c| {
                    div()
                        .p_1()
                        .rounded_sm()
                        .border_l_4()
                        .border_color(rgb(sev(&c.severity)))
                        .child(div().text_xs().text_color(rgb(sev(&c.severity))).child(format!("{} · {} · {} · {}", if studio_core::autopilot::blocks_start(c) {"Before start"}else{"Advisory"}, c.severity, c.role.badge(), c.title)))
                        .child(div().text_xs().text_color(rgb(TEXT)).child(format!("{} → {}", c.detail, c.suggestion)))
                }))
            })
                .child(self.team_panel(&idea, cx))
                .when(gate == Some(GateState::Approved), |d| {
                d.child(button("open-feature", "Open this feature in Unity (integration worktree)", ACCENT).on_click(cx.listener(|this, _, _, _| {
                    if let (Some(s), Some(idea)) = (this.backend.studio(), this.model.selected_idea.clone()) {
                        this.backend.spawn("unity", async move { s.open_in_unity(Some(idea), None).await.map(|_| ()) });
                    }
                })))
            })
                .children(timeline))
    }

    fn quick_card(&mut self, idea: String, cx: &mut Context<Self>) -> gpui::Div {
        let ab = self.ab_panel(&idea, cx);
        let timeline = self.timeline_section(&idea, cx);
        let v = self.model.ideas.get(&idea);
        let bp = v.and_then(|v| v.blueprint.clone());
        let node = v.and_then(|v| v.nodes.first().cloned());
        let diff = v.and_then(|v| v.diff.clone());
        let merged = v.and_then(|v| v.merged_commit.clone());
        let main_merge = v.and_then(|v| v.main_merge.clone());
        let discarded = v.is_some_and(|v| v.discarded);
        let merge_revert = v.and_then(|v| v.merge_revert.clone());
        let failed = node.as_ref().is_some_and(|n| matches!(n.status, TaskStatus::Failed | TaskStatus::Cancelled));
        let lane = self.model.lanes.get(&Role::UnitySystems).filter(|l| l.idea.as_deref() == Some(idea.as_str())).map(|l| l.detail.clone());
        let summary = if diff.is_some() || failed {
            self.backend.studio().and_then(|s| s.db.tasks(&idea).ok()).and_then(|t| t.into_iter().next()).and_then(|(_, _, s)| s)
        } else {
            None
        };
        let status = if let Some(rev) = &merge_revert {
            (format!("Apply reverted · {rev:.8}"), MUTED)
        } else if discarded {
            ("discarded".to_owned(), MUTED)
        } else if merged.is_some() {
            ("applied to your project".to_owned(), OK)
        } else if diff.is_some() {
            ("ready — review the diff, then Apply or Discard".to_owned(), WARN)
        } else if failed {
            ("failed — see the summary / lane transcript".to_owned(), ERR)
        } else {
            (lane.clone().unwrap_or_else(|| "Unity Systems is working…".into()), ACCENT)
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().items_center().gap_2().child(chip("⚡ QUICK EDIT", WARN)).child(div().text_lg().text_color(rgb(TEXT)).child(bp.as_ref().map(|b| b.title.clone()).unwrap_or_else(|| idea.clone()))))
            .child(div().text_xs().text_color(rgb(MUTED)).child("No blueprint gate: one Unity Systems agent edits its own worktree, compiles with unity_compile, and you decide on the diff."))
            .when_some(bp.map(|b| b.summary), |d, p| d.child(section("REQUEST")).child(div().text_sm().text_color(rgb(TEXT)).child(p)))
            .child(section("STATUS"))
            .child(div().text_xs().text_color(rgb(status.1)).child(status.0))
            .when_some(summary, |d, s| d.child(section("AGENT SUMMARY")).child(div().p_1().rounded_md().bg(rgb(BG)).text_xs().text_color(rgb(TEXT)).child(s)))
            .when_some(diff, |d, diff| d.child(section("DIFF")).child(diff_view(&diff)))
            .when(!discarded && merge_revert.is_none(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .when(merged.is_some() && v.is_some_and(|v| v.diff.is_some()), |d| d.child(diff_view::review_button(cx)))
                        .when(merged.is_none() && v.is_some_and(|v| v.diff.is_some()), |d| {
                            d.child(primary("qe-apply", "Review and apply…", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                                if let Some(i) = this.model.selected_idea.clone() {
                                    this.open_diff_review(i, cx);
                                }
                                cx.notify();
                            })))
                            .child(button("qe-open", "Try it in Unity first (worktree)", ACCENT).on_click(cx.listener(|this, _, _, _| {
                                if let (Some(s), Some(i)) = (this.backend.studio(), this.model.selected_idea.clone()) {
                                    this.backend.spawn("unity", async move { s.open_in_unity(Some(i), None).await.map(|_| ()) });
                                }
                            })))
                        })
                        .when(merged.is_none(), |d| {
                            d.child(button("qe-discard", "Discard…", ERR).on_click(cx.listener(|this, _, _, cx| {
                                if let Some(i) = this.model.selected_idea.clone() {
                                    this.review_quick_discard(i, cx);
                                }
                                cx.notify();
                            })))
                        })
                        .when_some(merged.clone(), |d, c| {
                            d.child(chip(format!("applied as {}", &c[..8.min(c.len())]), OK)).child(button("qe-undo", "↶ Undo", WARN).on_click(cx.listener(|this, _, _, cx| {
                                if let Some(i) = this.model.selected_idea.clone() {
                                    this.undo_merge(i);
                                }
                                cx.notify();
                            })))
                        }),
                )
            })
            .when_some(main_merge, |d, (ok, m)| d.child(div().text_xs().text_color(rgb(if ok { OK } else { ERR })).child(m)))
            .child(ab)
            .child(timeline)
    }

    fn review_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let items = self.review.clone();
        let selected = self.selected_review;
        let sel_item = items.iter().find(|i| Some(i.id) == selected).cloned();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(sections.panel("Review queue")
                .when(!decisions::passing(&self.review, self.model.selected_idea.as_deref(), &self.revising_checkouts).is_empty(), |d| {
                d.child(button("accept-all", "✔ Accept passing submissions awaiting their first decision", OK).on_click(self.passing_click(cx)))
            })
                .children(items.into_iter().take(80).map(|it| {
                let id = it.id;
                let c = match it.status {
                    ReviewStatus::Pending => WARN,
                    ReviewStatus::Accepted | ReviewStatus::Imported => OK,
                    ReviewStatus::Rejected => ERR,
                    ReviewStatus::SentBack => ACCENT,
                    ReviewStatus::Superseded => MUTED,
                };
                div()
                    .id(("rv", id as u64))
                    .flex()
                    .items_center()
                    .gap_1()
                    .p_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(Some(id) == selected, |d| d.bg(rgb(PANEL2)))
                    .hover(|d| d.bg(rgb(PANEL2)))
                    .child(chip(format!("{:?}", it.kind), it.role.color()))
                    .child(div().flex_1().min_w_0().text_xs().text_color(rgb(TEXT)).truncate().child(it.path.rsplit('/').next().unwrap_or(&it.path).to_owned()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("r{}", it.revision)))
                    .child(chip(format!("{:?}", it.status), c))
                    .on_click(self.workflow_click(cx,move |this, studio, cx| {
                        if this.tab!=Tab::Review || !studio.db.review_item(id).ok().flatten().is_some_and(|now|decisions::same_row(&it,&now)){return}
                        if let Some(it) = this.review.iter().find(|r| decisions::same_row(r,&it)).cloned() {
                            this.selected_review = Some(id);
                            let abs = it.worktree.join(&it.path);
                            let abs = if abs.exists() { abs } else { it.destination.as_ref().map(|d| it.worktree.join(d)).unwrap_or(abs) };
                            this.preview.update(cx, |p, cx| p.load(abs, it.kind, it.previews.clone(), it.auto_report.clone(), cx));
                        }
                        cx.notify();
                    }))
            })))
            .child(sections.panel("Selection")
                .when_some(sel_item, |d, it| {
                let waiting = self.revising_checkouts.contains(&it.worktree);
                let pending = it.status == ReviewStatus::Pending;
                d.child(section("INSPECTOR"))
                    .when(waiting && pending, |d| d.child(div().text_xs().text_color(rgb(WARN))
                        .child(decisions::REVISION_WAITING)))
                    .when_some(it.feedback.clone(), |d, note| {
                        d.child(section("PREVIOUS REVIEW FEEDBACK"))
                            .child(div().text_xs().text_color(rgb(TEXT)).child(note))
                    })
                    .child(self.preview.clone())
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} · {} · asset id {}", it.idea_id, it.role.display_name(), it.asset_id.clone().unwrap_or("-".into()))))
                    .when(!it.notes.is_empty(), |d| d.child(div().text_xs().text_color(rgb(TEXT)).child(format!("Agent notes: {}", it.notes))))
                    .when(pending && !waiting, |d| {
                        d.child(self.feedback.clone()).child(
                            div()
                                .flex()
                                .gap_2()
                                .child(primary("accept", "✔ Accept & Import to Unity", OK).on_click(self.review_click(&it,decisions::ItemAction::Accept,cx)))
                                .child(button("sendback", "↺ Send Back for Improvement", ACCENT).on_click(self.review_click(&it,decisions::ItemAction::SendBack,cx)))
                                .child(button("rjct", "✖ Reject", ERR).on_click(self.review_click(&it,decisions::ItemAction::Reject,cx))),
                        )
                    })
            }))
    }

    fn pitches_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let latest = self.model.latest_ideation_reply.clone();
        let issues = self.issues.clone();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(sections.panel("Ideas and issues")
                .child(button("issues", "Load GitHub issues", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        if let Some(s) = this.backend.studio() {
                            let entity = cx.entity().downgrade();
                            let tx = this.backend.tx.clone();
                            let handle = this.backend.rt.spawn(async move { s.list_issues().await });
                            cx.spawn(async move |_, cx| {
                                match handle.await {
                                    Ok(Ok(issues)) => {
                                        let _ = entity.update(cx, |this, cx| {
                                            this.issues = issues;
                                            this.tab = Tab::Pitches;
                                            cx.notify();
                                        });
                                    }
                                    Ok(Err(e)) => {
                                        let _ = tx.try_send(studio_core::events::StudioEvent::log(Level::Error, "issues", format!("{e:#}")));
                                    }
                                    Err(_) => {}
                                }
                            })
                            .detach();
                        }
                    })))
                .when_some(latest, |d, t| d.child(section("IDEATION")).child(div().text_xs().text_color(rgb(TEXT)).child(t))))
            .child(sections.panel("Pitches")
                .children(self.pitches.iter().take(30).map(|p| {
                let id = p.id;
                let fresh = p.status == "new";
                div()
                    .p_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(div().flex().gap_1().child(div().text_sm().text_color(rgb(TEXT)).child(p.title.clone())).child(chip(p.status.clone(), if fresh { WARN } else { MUTED })))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(p.body.clone()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "Cost: {} scripts · {} models · {} anims · {} UI · {} SFX",
                        p.cost["scripts"], p.cost["models"], p.cost["animations"], p.cost["uiScreens"], p.cost["sfx"]
                    )))
                    .when(fresh, |d| {
                        d.child(
                            div()
                                .flex()
                                .gap_1()
                                .child(primary(("promote", id as u64), "Promote Pitch to Feature", OK).on_click(cx.listener(move |this, _, _, _| {
                                    if let Some(s) = this.backend.studio() {
                                        this.backend.spawn("promote", async move { s.promote_pitch(id).await.map(|_| ()) });
                                    }
                                })))
                                .child(button(("rejp", id as u64), "Reject (log reason)", ERR).on_click(cx.listener(move |this, _, _, cx| {
                                    let reason = this.feedback.update(cx, |f, _| f.take());
                                    if let Some(s) = this.backend.studio() {
                                        if let Err(e) = s.reject_pitch(id, if reason.is_empty() { "not a fit" } else { &reason }) {
                                            this.backend.log(Level::Error, "pitch", format!("{e:#}"));
                                        }
                                    }
                                    this.refresh_lists();
                                    cx.notify();
                                }))),
                        )
                    })
            })))
            .child(sections.panel("Feedback")
                .child(self.feedback.clone())
                .when(!issues.is_empty(), |d| {
                d.child(section("OPEN ISSUES (gh / glab)")).children(issues.into_iter().map(|i| {
                    let n = i.number;
                    let issue = i.clone();
                    div()
                        .flex()
                        .gap_1()
                        .items_center()
                        .child(div().flex_1().text_xs().text_color(rgb(TEXT)).truncate().child(format!("#{n} {}", i.title)))
                        .child(button(("issue", n), "Start", ACCENT).on_click(cx.listener(move |this, _, _, _| {
                            if let Some(s) = this.backend.studio() {
                                let issue = issue.clone();
                                this.backend.spawn("issue", async move { s.start_issue(issue).await.map(|_| ()) });
                            }
                        })))
                }))
            }))
    }

    fn toolchain_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let status = self.toolchain.clone();
        let confirm = self.confirm_install.clone();
        let vault_persistent = self.backend.vault.is_persistent();
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(sections.panel("Installed tools")
                .child(
                div()
                    .flex()
                    .gap_1()
                    .child(button("rescan", "Rescan", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.scan_toolchain();
                        cx.notify();
                    })))
                    .child(button("wcfg", "Write .codex/config.toml", ACCENT).on_click(cx.listener(|this, _, _, _| {
                        if let (Some(s), Some(st)) = (this.backend.studio(), this.toolchain.clone()) {
                            let cfg = this.backend.toolchain_cfg.lock().unwrap().clone();
                            let ctx = toolchain_manager::ConfigContext::from_status(&s.paths.root, this.backend.config().studio_mcp_exe(), &st, &cfg);
                            match toolchain_manager::write_project_config(&s.paths.root, &ctx) {
                                Ok(p) => this.backend.log(Level::Info, "toolchain", format!("wrote {}", p.display())),
                                Err(e) => this.backend.log(Level::Error, "toolchain", format!("{e:#}")),
                            }
                        }
                    }))),
            )
                .when_some(status, |d, st| {
                d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("Codex login: {:?}", st.codex_login))).children(st.items.into_iter().map(|it| {
                    let (c, label) = match &it.status {
                        toolchain_manager::ToolStatus::Ready => (OK, "ready".to_string()),
                        toolchain_manager::ToolStatus::Missing => (ERR, "missing".to_string()),
                        toolchain_manager::ToolStatus::NeedsManualStep(s) => (WARN, s.clone()),
                        toolchain_manager::ToolStatus::Unknown => (MUTED, "unknown".to_string()),
                    };
                    let id = it.id.clone();
                    let recipe = it.install.clone();
                    let confirming = confirm.as_deref() == Some(it.id.as_str());
                    div()
                        .p_1()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(BORDER))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(dot(c))
                                .child(div().text_xs().text_color(rgb(TEXT)).child(it.display.clone()))
                                .child(div().flex_1().text_xs().text_color(rgb(MUTED)).truncate().child(label))
                                .when_some(recipe.clone().filter(|_| !confirming && !matches!(it.status, toolchain_manager::ToolStatus::Ready)), |d, _| {
                                    let id = id.clone();
                                    d.child(button(SharedString::from(format!("inst-{id}")), "Install", OK).on_click(cx.listener(move |this, _, _, cx| {
                                        this.confirm_install = Some(id.clone());
                                        cx.notify();
                                    })))
                                }),
                        )
                        .when_some(it.path.clone(), |d, p| d.child(div().text_xs().text_color(rgb(MUTED)).truncate().child(p.display().to_string())))
                        .children(it.manual_steps.iter().map(|s| div().text_xs().text_color(rgb(WARN)).child(format!("• {s}"))))
                        .when(confirming, |d| {
                            let r = recipe.clone().unwrap();
                            d.child(div().text_xs().text_color(rgb(TEXT)).child(format!("{} — will run:", r.title)))
                                .children(r.steps.iter().map(|s| div().pl_2().font_family(MONO).text_xs().text_color(rgb(MUTED)).child(format!("{s:?}"))))
                                .when(r.unverified, |d| d.child(div().text_xs().text_color(rgb(ERR)).child("⚠ unverified source — review the command before confirming")))
                                .child(
                                    div()
                                        .flex()
                                        .gap_1()
                                        .child(primary(SharedString::from(format!("conf-{id}")), "Confirm install", OK).on_click(cx.listener(move |this, _, _, cx| {
                                            this.confirm_install = None;
                                            let recipe = r.clone();
                                            let tx = this.backend.tx.clone();
                                            this.backend.spawn("install", async move {
                                                let tx2 = tx.clone();
                                                let sink = toolchain_manager::ProgressSink::new(move |p| {
                                                    let _ = tx2.try_send(studio_core::events::StudioEvent::log(Level::Info, "install", format!("{p:?}")));
                                                });
                                                let log = toolchain_manager::install(&recipe, &sink).await?;
                                                let _ = tx.try_send(studio_core::events::StudioEvent::log(Level::Info, "install", format!("{} finished: {:?}", recipe.title, log)));
                                                Ok(())
                                            });
                                            cx.notify();
                                        })))
                                        .child(button("cancel-inst", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                                            this.confirm_install = None;
                                            cx.notify();
                                        }))),
                                )
                        })
                }))
            }))
            .child(sections.panel("Credentials")
                .child(div().text_xs().text_color(rgb(MUTED)).child(if vault_persistent {
                format!("Stored in {}; injected as env vars into codex app-server only.", toolchain_manager::Platform::current().secret_store_name())
            } else {
                "In-memory only on this OS (Windows: Credential Manager, macOS: Keychain).".to_owned()
            }))
                .child(div().flex().gap_1().children(toolchain_manager::KNOWN_SECRETS.iter().map(|(n, _)| {
                let name = n.to_string();
                let sel = self.secret_name == name;
                button(SharedString::from(format!("sec-{name}")), name.clone(), if sel { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    this.secret_name = name.clone();
                    cx.notify();
                }))
            })))
                .child(self.secret.clone())
                .child(button("savesec", "Save secret", OK).on_click(cx.listener(|this, _, _, cx| {
                let v = this.secret.update(cx, |s, _| s.take());
                if v.trim().is_empty() {
                    return;
                }
                match this.backend.vault.set(&this.secret_name, v.trim()) {
                    Ok(()) => this.backend.log(Level::Info, "vault", format!("saved {} (restart the project to inject it)", this.secret_name)),
                    Err(e) => this.backend.log(Level::Error, "vault", format!("{e:#}")),
                }
                cx.notify();
            })))
                .child(div().text_xs().text_color(rgb(MUTED)).child("Bezi runs as its own Unity extension — install it from bezi.com and sign in inside Unity; use it alongside the agents for manual spatial/UI tweaks.")))
    }

    fn lane_tab(&mut self, role: Role, cx: &mut Context<Self>) -> impl IntoElement {
        let lane = self.model.lanes.get(&role).cloned();
        let idea = lane.as_ref().and_then(|l| l.idea.clone());
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().gap_1().child(chip(role.badge(), role.color())).child(div().text_sm().text_color(rgb(TEXT)).child(role.display_name())))
            .when(role.needs_worktree() && idea.is_some(), |d| {
                d.child(button("open-wt", "Open this agent's worktree in Unity", ACCENT).on_click(cx.listener(move |this, _, _, _| {
                    if let Some(s) = this.backend.studio() {
                        let idea = idea.clone();
                        this.backend.spawn("unity", async move { s.open_in_unity(idea, Some(role)).await.map(|_| ()) });
                    }
                })))
            })
            .when_some(lane, |d, l| {
                d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("{:?} · {} · {}", l.state, l.idea.unwrap_or_default(), l.task.unwrap_or_default())))
                    .child(div().p_1().rounded_md().bg(rgb(BG)).font_family(MONO).text_xs().text_color(rgb(TEXT)).child(l.transcript.chars().rev().take(20_000).collect::<Vec<_>>().into_iter().rev().collect::<String>()))
            })
    }

    fn toasts(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let show_queue_notice = self.tab != Tab::Review;
        div()
            .id("toasts")
            .on_click(cx.listener(|this, _, _, cx| {
                this.model.toasts.clear();
                cx.notify();
            }))
            .absolute()
            .bottom(px(12.))
            .right(px(16.))
            .flex()
            .flex_col()
            .gap_1()
            .children(self.model.toasts.iter().rev()
                .filter(|(title, _)| show_queue_notice || title != studio_core::review::QUEUE_TOAST_TITLE)
                .take(2).map(|(t, b)| {
                div()
                    .w(px(300.))
                    .p_2()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .border_1()
                    .border_color(rgb(WARN))
                    .child(div().text_xs().text_color(rgb(WARN)).child(t.clone()))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(b.chars().take(230).collect::<String>()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child("Click to dismiss"))
            }))
    }
}

/// Compact file list for a [`studio_core::gitops::DiffSummary`].
fn diff_view(d: &studio_core::gitops::DiffSummary) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .p_1()
        .rounded_md()
        .bg(rgb(BG))
        .child(div().text_xs().text_color(rgb(TEXT)).child(d.headline()))
        .children(d.files.iter().take(30).map(|f| {
            let c = match f.status.as_str() {
                "added" => OK,
                "deleted" => ERR,
                _ => ACCENT,
            };
            div()
                .flex()
                .gap_2()
                .font_family(MONO)
                .text_xs()
                .child(div().w(px(64.)).flex_none().text_color(rgb(c)).child(f.status.clone()))
                .child(div().flex_1().min_w_0().truncate().text_color(rgb(TEXT)).child(f.path.clone()))
                .child(div().flex_none().text_color(rgb(MUTED)).child(if f.binary { "binary".to_owned() } else { format!("+{} −{}", f.insertions, f.deletions) }))
        }))
        .when(d.files.len() > 30, |e| e.child(div().text_xs().text_color(rgb(MUTED)).child(format!("… and {} more", d.files.len() - 30))))
}

impl Render for StudioApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.nav.window_width = f32::from(window.viewport_size().width);
        self.nav.window_height = f32::from(window.viewport_size().height);
        self.workspace_track_switch(cx);
        self.sync_surface_audio();
        self.stop_stale_preview();
        self.track_tab_change();
        if self.palette_pending_blur {
            self.palette_pending_blur = false;
            window.focus(&self.focus, cx);
        }
        self.focus_pending_request(window, cx);
        let show = self.editor_visible();
        let top = (!show).then(|| self.top_bar(cx));
        let workspace = if show {
            self.editor_shell(window, cx).into_any_element()
        } else {
            div().flex_1().min_h_0().flex().child(self.sidebar(cx)).child(self.workspace_content(cx, None)).into_any_element()
        };
        let palette = self.palette_open.then(|| self.palette_overlay(cx));
        let keyboard = self.keyboard_overlay(window, cx);
        let review = self.diff_review.as_ref().is_some_and(|r| !show || r.full_width).then(|| self.diff_review_overlay(false, cx));
        let tool_banner = self.backend.studio().and_then(|studio| studio.pending_tool().map(|request| (studio, request))).map(|(studio, request)| {
            let decline = request.clone();
            div().flex().flex_col().gap_1().p_2().bg(rgb(PANEL2))
                .child(div().text_sm().text_color(rgb(WARN)).child(format!("Tool approval · {}", request.title)))
                .child(div().id("tool-arguments").max_h(px(140.)).overflow_scroll().text_xs().child(request.details.clone()))
                .when(!studio.auto_accept_tools(), |d| d.child(div().text_xs().text_color(rgb(WARN))
                    .child("Auto-accept covers pending and future calls for this project, including code execution and tools that spend credits.")))
                .when(studio.auto_accept_tools(), |d| d.child(div().text_xs().text_color(rgb(WARN))
                    .child("This request falls outside the saved permissions. Review its source and parameters.")))
                .child(div().flex().flex_wrap().gap_2()
                    .when(!studio.auto_accept_tools(), |d| d.child(self.tool_mode_button("banner-tool-mode", studio, cx)))
                    .child(button("decline-tool", "Decline", MUTED).on_click(cx.listener(move |_, _, _, cx| {
                        decline.answer(false);
                        cx.notify();
                    })))
                    .child(button("allow-tool", "Allow once", ACCENT).on_click(cx.listener(move |_, _, _, cx| {
                        request.answer(true);
                        cx.notify();
                    }))))
        });
        let budget_banner = self.budget_banner(cx);
        let sheet = self.balance_sheet_modal_open().then(|| self.balance_sheet(false, cx));
        let jam_banner = self.jam_banner(cx);
        let scene_banner = self.scene_merge_banner(cx);
        let scene_overlay = self.scene_merge.open.is_some().then(|| self.scene_merge_overlay(cx));
        let wizard = self.onboarding.open.then(|| self.wizard_overlay(cx));
        let whats_new = self.whats_new_panel(cx);
        div()
            .id("root")
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::editor_action))
            .capture_key_down(cx.listener(|this, ev: &gpui::KeyDownEvent, _window, cx| {
                if this.keyboard_open() {
                    if this.keyboard_search_key(ev, _window, cx) { return; }
                    this.keyboard_input(ev, cx);
                    cx.stop_propagation();
                    return;
                }
                if this.layout_picker_open() || this.rename_open() { return; }
                if ev.keystroke.key == "escape" && !this.palette_open && this.diff_review.is_some()
                    && this.scene_merge.open.is_none() && !this.onboarding.open && !this.balance_sheet_modal_open()
                    && this.focus.is_focused(_window) {
                    this.cancel_diff_review(cx);
                    cx.stop_propagation();
                    return;
                }
                if ev.keystroke.key == "escape" && !this.palette_open && this.diff_review.is_none()
                    && this.scene_merge.open.is_none() && !this.onboarding.open && !this.balance_sheet_modal_open()
                    && this.nav.repair_preview.take().is_some() {
                    cx.stop_propagation();
                    cx.notify();
                    return;
                }
                this.review_key(ev, _window, cx);
            }))
            .on_key_down(cx.listener(Self::editor_key))
            .on_key_up(cx.listener(Self::game_key_up))
            .on_modifiers_changed(cx.listener(Self::scene_drag_modifiers))
            .on_action(cx.listener(|this, _: &palette::TogglePalette, window, cx| this.open_palette(window, cx)))
            .on_action(cx.listener(|this, _: &palette::RunGame, _, cx| this.run_cmd(palette::Cmd::RunGame, cx)))
            .on_action(cx.listener(|this, _: &palette::BuildDev, _, cx| this.run_cmd(palette::Cmd::Build, cx)))
            .on_action(cx.listener(|this, _: &palette::OpenInUnity, _, cx| this.run_cmd(palette::Cmd::OpenUnity, cx)))
            .on_action(cx.listener(|this, _: &palette::SavePoint, _, cx| this.run_cmd(palette::Cmd::SavePoint, cx)))
            .on_action(cx.listener(|this, _: &palette::ToggleAutopilot, _, cx| this.run_cmd(palette::Cmd::Autopilot, cx)))
            // push-to-talk works whichever input has focus
            .capture_key_down(cx.listener(|this, ev, w, cx| {
                if !this.keyboard_open() && !this.layout_picker_open() && !this.rename_open() { this.voice_key_down(ev, w, cx); }
            }))
            .capture_key_up(cx.listener(Self::voice_key_up))
            .on_drop(cx.listener(|this, paths: &gpui::ExternalPaths, _, cx| {
                if this.tab == Tab::Crashes && this.crashes_drop(paths.paths(), cx) {
                    cx.notify();
                    return;
                }
                if this.tab == Tab::Music && this.music_drop(paths.paths(), cx) {
                    cx.notify();
                    return;
                }
                for p in paths.paths() {
                    if studio::request_image_path(p) {
                        if !this.attachments.contains(p) {
                            this.attachments.push(p.clone());
                            if this.tab != Tab::Forge {
                                this.tab = Tab::Home;
                            }
                        }
                    } else if p.is_dir() && p.join("Assets").is_dir() {
                        this.backend.open_project(p);
                    } else {
                        this.backend.log(Level::Warn, "drop", format!("ignored {} (drop images as references, or a Unity project folder to open it)", p.display()));
                    }
                }
                cx.notify();
            }))
            .relative()
            .size_full()
            .flex()
            .flex_col()
            .bg(rgb(BG))
            .text_color(rgb(TEXT))
            .font_family(UI)
            .children(top)
            .children(self.launch_banner(cx))
            .children(tool_banner)
            .children(budget_banner)
            .children(jam_banner)
            .children(scene_banner)
            .child(workspace)
            .child(self.toasts(cx))
            .children(review)
            .when(!show, |root| root.children(self.repair_lens(cx)))
            .children(scene_overlay)
            .children(sheet)
            .children(whats_new)
            .children(wizard)
            .children(palette)
            .children(keyboard)
    }
}

