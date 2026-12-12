//! The 3-pane studio window.
//! Left: project switcher, live health, dynamic agent lanes.
//! Center: prompt, interactive dependency DAG, virtualized JSON-RPC/event stream.
//! Right: verification inspector (Tier-1 blueprint gate, Tier-2 review queue,
//! pitches, checkpoints, toolchain wizard, agent transcripts).

mod ai_playtest;
mod accessibility;
mod backlog;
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
mod playtest;
mod plugins;
mod narrative;
mod lipsync;
mod dubbing;
mod items;
mod progression;
mod settings;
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

use crate::backend::Backend;
use crate::preview::AssetPreview;
use crate::state::{Model, RowKind};
use crate::widgets::{button, chip, dot, fmt_tokens, primary, section, theme::*, ts_label, InputEvent, TextInput};
use gpui::{
    canvas, div, point, prelude::*, px, rgb, uniform_list, Bounds, Context, Entity, FocusHandle, PathBuilder, Pixels,
    ScrollStrategy, SharedString, Task, UniformListScrollHandle, Window,
};
use std::path::PathBuf;
use std::sync::Arc;
use studio_core::blueprint::{GateDecision, GateState};
use studio_core::dag::{Dag, TaskStatus};
use studio_core::db::{BacklogItem, BacklogStatus, CheckpointRow, PitchRow, ReviewItem, ReviewStatus};
use studio_core::events::{LaneState, Level};
use studio_core::health::Probe;
use studio_core::review::ReviewDecision;
use studio_core::Role;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Filter {
    All,
    Rpc,
    Logs,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Tab {
    Setup,
    Settings,
    Forge,
    Backlog,
    Blueprint,
    Review,
    Pitches,
    Checkpoints,
    Toolchain,
    Usage,
    Performance,
    Ship,
    Playtests,
    Heatmaps,
    Golden,
    Soak,
    Cutscenes,
    Animator,
    Vfx,
    Localization,
    Accessibility,
    StoreKit,
    Balance,
    Crashes,
    Levels,
    Lighting,
    Terrain,
    SceneDressing,
    PhysicsFx,
    EnemyAi,
    FeelTuner,
    Materials,
    SketchLevel,
    UiFlow,
    DesignDoc,
    Knowledge,
    Chat,
    Jam,
    Upgrades,
    Tweak,
    Music,
    Narrative,
    Items,
    Progression,
    Tutorial,
    Cameras,
    Abilities,
    Environment,
    Vehicles,
    SurfaceAudio,
    Anim2d,
    Devices,
    CodeHealth,
    Devlog,
    GameCi,
    Licenses,
    Release,
    AgentReview,
    Architecture,
    Coverage,
    Difficulty,
    Workspace,
    Lane(Role),
}

pub struct StudioApp {
    backend: Arc<Backend>,
    model: Model,
    prompt: Entity<TextInput>,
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
    selected_review: Option<i64>,
    preview: Entity<AssetPreview>,
    pitches: Vec<PitchRow>,
    checkpoints: Vec<CheckpointRow>,
    toolchain: Option<toolchain_manager::ToolchainStatus>,
    confirm_install: Option<String>,
    issues: Vec<studio_core::forge::Issue>,
    attachments: Vec<PathBuf>,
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
    palette_sel: usize,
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
    pub fn new(backend: Arc<Backend>, cx: &mut Context<Self>) -> Self {
        let prompt = cx.new(|cx| TextInput::new(cx, &palette::keys_label("Describe a feature, bug, asset or question…  (Enter send · Ctrl+Shift+Enter quick edit · Shift+Enter newline · Ctrl+K commands)"), true));
        let palette_input = cx.new(|cx| TextInput::new(cx, "Type a command…", false));
        let backlog_input = cx.new(|cx| TextInput::new(cx, "Request to queue (feature, asset, bug, or a quick tweak)…", true));
        let constraints = cx.new(|cx| TextInput::new(cx, "Constraint to add (e.g. \"no new save-data fields\")", false));
        let feedback = cx.new(|cx| TextInput::new(cx, "Review note / feedback for the agent", true));
        let project_path = cx.new(|cx| TextInput::new(cx, r"Project folder, e.g. D:\Games\MyUnityProject", false));
        let secret = cx.new(|cx| TextInput::new(cx, &format!("Paste API key (stored in {})", toolchain_manager::Platform::current().secret_store_name()), false).masked());
        let preview = cx.new(|_| AssetPreview::new());
        let new_project_path = cx.new(|cx| TextInput::new(cx, r"New project folder, e.g. D:\Games\MyNewGame", false));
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
        let settings = settings::SettingsForm::new(&backend.config(), cx);
        let budget_ui = budget::BudgetUi::new(&backend.config().budget, cx);
        let models_ui = models::ModelsUi::new(cx);
        let timeline_ui = timeline::TimelineUi::new(cx);

        cx.subscribe(&prompt, |this: &mut Self, input, ev: &InputEvent, cx| match ev {
            InputEvent::Submit(text) if !text.is_empty() => this.submit_prompt(text.clone(), cx),
            InputEvent::SubmitAlt(text) if !text.is_empty() => {
                input.update(cx, |p, _| p.text.clear());
                this.quick_edit(text.clone(), cx);
            }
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
                if !c.is_empty() {
                    this.gate(GateDecision::EditConstraints { constraints: vec![c.clone()] }, cx);
                    input.update(cx, |i, _| i.text.clear());
                }
            }
        })
        .detach();
        cx.subscribe(&backlog_input, |this: &mut Self, input, ev: &InputEvent, cx| match ev {
            InputEvent::Submit(t) if !t.is_empty() => {
                input.update(cx, |i, _| i.text.clear());
                this.enqueue_text(t.clone(), false);
                cx.notify();
            }
            InputEvent::SubmitAlt(t) if !t.is_empty() => {
                input.update(cx, |i, _| i.text.clear());
                this.enqueue_text(t.clone(), true);
                cx.notify();
            }
            _ => {}
        })
        .detach();
        cx.subscribe(&palette_input, |this: &mut Self, _, ev: &InputEvent, cx| {
            match ev {
                InputEvent::Submit(_) => {
                    let m = this.palette_matches(cx);
                    if let Some(e) = m.get(this.palette_sel.min(m.len().saturating_sub(1))).cloned() {
                        this.palette_open = false;
                        this.palette_pending_blur = true;
                        this.run_cmd(e.cmd, cx);
                    }
                }
                InputEvent::Nav(d) => {
                    let n = this.palette_matches(cx).len().min(14);
                    if n > 0 {
                        this.palette_sel = (this.palette_sel as i64 + *d as i64).rem_euclid(n as i64) as usize;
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
            while let Ok(first) = rx.recv().await {
                let mut batch = vec![first];
                while let Ok(e) = rx.try_recv() {
                    batch.push(e);
                    if batch.len() >= 4096 {
                        break;
                    }
                }
                if this
                    .update(cx, |app, cx| {
                        let mut merged = false;
                        let mut scene = false;
                        for e in batch {
                            merged |= playtest::is_main_merge(&e);
                            scene |= scene_merge::is_merge_event(&e);
                            app.model.apply(e);
                        }
                        if merged {
                            app.playtests_after_merge(cx);
                        }
                        if scene {
                            app.refresh_scene_sessions(true);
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
            if this.update(cx, |app, cx| if app.model.paused_until_ms.is_some() { cx.notify() }).is_err() {
                break;
            }
        });

        let first_run = backend.config().projects.is_empty();
        if let Some(last) = backend.config().last_project {
            backend.open_project(&last);
        }
        backend.refresh_codex();
        let mut app = Self {
            backend,
            model: Model::default(),
            prompt,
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
            tab: if first_run { Tab::Setup } else { Tab::Blueprint },
            review: vec![],
            selected_review: None,
            preview,
            pitches: vec![],
            checkpoints: vec![],
            toolchain: None,
            confirm_install: None,
            issues: vec![],
            attachments: vec![],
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
            focus: cx.focus_handle(),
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
            palette_sel: 0,
            backlog: vec![],
            backlog_input,
            backlog_priority: 3,
            uncommitted: 0,
            voice: Default::default(),
            plugins_ui: Default::default(),
            _tasks: vec![pump, tick],
        };
        app.refresh_backlog();
        app.scan_toolchain();
        if app.toolchain.as_ref().is_some_and(|t| !t.core_ready()) {
            app.tab = Tab::Setup;
        }
        app
    }

    fn refresh_lists(&mut self) {
        self.refresh_crashes();
        let Some(s) = self.backend.studio() else { return };
        self.review = s.db.review_items(None).unwrap_or_default().into_iter().filter(|i| !matches!(i.status, ReviewStatus::Superseded)).rev().collect();
        self.pitches = s.db.pitches().unwrap_or_default();
        if let Some(idea) = &self.model.selected_idea {
            self.checkpoints = s.db.checkpoints(idea).unwrap_or_default();
        }
        for idea in s.db.ideas().unwrap_or_default() {
            let v = self.model.ideas.entry(idea.id.clone()).or_default();
            if v.title.is_empty() {
                v.title = idea.title.clone();
            }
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
            if v.diff.is_none() && v.merge.as_ref().is_some_and(|m| m.1) && !v.discarded {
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
        self.backend.spawn("quick-edit", async move { studio.quick_edit(text).await.map(|_| ()) });
        self.tab = Tab::Blueprint;
        cx.notify();
    }

    fn run_game(&mut self) {
        match self.model.build_output.clone() {
            Some(exe) if self.ship_run_output(&exe) => {}
            Some(exe) => {
                if let Err(e) = studio_core::unity_meta::launch_player(std::path::Path::new(&exe)) {
                    self.backend.log(Level::Error, "run", format!("{e:#}"));
                }
            }
            None => self.backend.log(Level::Warn, "run", format!("no build yet — {} first ({}+B)", crate::app::BUILD_LABEL, palette::MOD_LABEL)),
        }
    }

    fn build_dev(&mut self) {
        if self.backend.studio().is_some() {
            let idea = self.model.selected_idea.clone().filter(|i| {
                let v = self.model.ideas.get(i);
                v.and_then(|v| v.merge.as_ref()).map(|m| m.1).unwrap_or(false) && v.is_some_and(|v| v.merged_commit.is_none())
            });
            self.ship_build(idea, true);
        }
    }

    fn save_point(&mut self) {
        if let Some(s) = self.backend.studio() {
            if let Err(e) = s.save_point(None) {
                self.backend.log(Level::Error, "git", format!("{e:#}"));
            }
            self.uncommitted = studio_core::bootstrap::uncommitted_changes(&s.paths.root);
        }
    }

    fn merge_feature(&mut self, idea: String) {
        if let Some(s) = self.backend.studio() {
            if let Ok(c) = s.merge_to_main(&idea).map(|_| s.main_merge_commit(&idea)) {
                self.model.ideas.entry(idea).or_default().merged_commit = c;
            }
            self.uncommitted = studio_core::bootstrap::uncommitted_changes(&s.paths.root);
        }
    }

    fn undo_merge(&mut self, idea: String) {
        if let Some(s) = self.backend.studio() {
            if s.undo_merge(&idea).is_ok() {
                self.model.ideas.entry(idea).or_default().merged_commit = None;
            }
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
        let refs = std::mem::take(&mut self.attachments);
        self.backend.spawn("submit", async move { studio.submit_with_refs(text, labels, refs).await.map(|_| ()) });
        cx.notify();
    }

    fn submit_prompt(&mut self, text: String, cx: &mut Context<Self>) {
        self.prompt.update(cx, |p, _| p.text.clear());
        self.submit_with_attachments(text, vec![], cx);
    }

    fn gate(&mut self, d: GateDecision, cx: &mut Context<Self>) {
        let (Some(studio), Some(idea)) = (self.backend.studio(), self.model.selected_idea.clone()) else { return };
        self.backend.spawn("gate", async move { studio.decide_gate(idea, d).await });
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

    fn top_bar(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let paused = self.model.paused_until_ms;
        let now = studio_core::db::now_ms();
        div()
            .flex()
            .items_center()
            .gap_2()
            .px_3()
            .h(px(40.))
            .bg(rgb(PANEL))
            .border_b_1()
            .border_color(rgb(BORDER))
            .child(div().text_sm().font_weight(gpui::FontWeight::BOLD).text_color(rgb(ACCENT)).child("GameDev Agent Studio"))
            .child(self.workspace_switcher(cx))
            .child(div().flex_1())
            .when_some(paused, |d, until| {
                let label = if until == i64::MAX {
                    format!("⏸ {}", self.model.pause_reason)
                } else {
                    let secs = ((until - now) / 1000).max(0);
                    format!("⏸ rate limited — resuming in {}:{:02}", secs / 60, secs % 60)
                };
                d.child(chip(label, WARN))
            })
            .child(button("pause", "Pause all", WARN).on_click(cx.listener(|this, _, _, cx| {
                if let Some(s) = this.backend.studio() {
                    s.pause_all();
                }
                cx.notify();
            })))
            .child(button("resume", "Resume", OK).on_click(cx.listener(|this, _, _, cx| {
                if let Some(s) = this.backend.studio() {
                    s.resume_all();
                }
                this.model.paused_until_ms = None;
                cx.notify();
            })))
            .child({
                let (on, detail) = (self.backend.config().autopilot.enabled, self.model.autopilot.1.clone());
                button("autopilot", if on { format!("✈ Autopilot: {}", if detail.is_empty() { "on".into() } else { detail.chars().take(48).collect::<String>() }) } else { "✈ Autopilot off".into() }, if on { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                    this.tab = Tab::Backlog;
                    this.refresh_backlog();
                    cx.notify();
                }))
            })
            .child(button("savepoint", if self.uncommitted > 0 { format!("💾 Save point ({})", self.uncommitted) } else { "💾 Save point".into() }, if self.uncommitted > 0 { WARN } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                this.save_point();
                cx.notify();
            })))
            .child(primary("build", format!("▶ {}", self.ship_build_label()), OK).on_click(cx.listener(|this, _, _, _| this.build_dev())))
            .when(self.model.build_output.is_some(), |d| {
                d.child(button("rungame", "▶ Run game (F5)", OK).on_click(cx.listener(|this, _, _, _| this.run_game())))
            })
            .child(button("openunity", "Open in Unity", ACCENT).on_click(cx.listener(|this, _, _, _| {
                if let Some(s) = this.backend.studio() {
                    this.backend.spawn("unity", async move { s.open_in_unity(None, None).await.map(|_| ()) });
                }
            })))
            .when(!self.bundle_committed, |d| {
                d.child(primary("commitbundle", "Commit studio bundle", WARN).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(s) = this.backend.studio() {
                        if let Err(e) = s.commit_bundle() {
                            this.backend.log(Level::Error, "git", format!("{e:#}"));
                        }
                    }
                    this.scan_toolchain();
                    cx.notify();
                })))
            })
            .when(self.model.health.get("unity").is_some_and(|p| p.detail.contains("update to")), |d| {
                d.child(button("updbridge", "Update Unity bridge", WARN).on_click(cx.listener(|this, _, _, _| {
                    if let Some(s) = this.backend.studio() {
                        if let Err(e) = s.update_bridge() {
                            this.backend.log(Level::Error, "unity", format!("{e:#}"));
                        }
                    }
                })))
            })
            .child(button("tools", "Setup", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                this.tab = Tab::Setup;
                this.scan_toolchain();
                this.backend.refresh_codex();
                cx.notify();
            })))
            .child(button("palette", format!("⌘ {}+K", palette::MOD_LABEL), MUTED).on_click(cx.listener(|this, _, window, cx| this.open_palette(window, cx))))
    }

    fn left(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let cfg = self.backend.config();
        let current = self.backend.studio().map(|s| s.paths.root.clone());
        let health = self.model.health.probes.clone();
        let lanes: Vec<_> = self.model.lanes.values().cloned().collect();
        div()
            .id("left")
            .w(px(270.))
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
            .child(section("PROJECTS"))
            .children(cfg.projects.iter().enumerate().map(|(i, p)| {
                let path = p.path.clone();
                let active = current.as_ref() == Some(&p.path);
                div()
                    .id(("proj", i as u64))
                    .px_2()
                    .py_1()
                    .rounded_md()
                    .cursor_pointer()
                    .when(active, |d| d.bg(rgb(PANEL2)))
                    .hover(|d| d.bg(rgb(PANEL2)))
                    .child(div().text_sm().text_color(rgb(if active { ACCENT } else { TEXT })).child(p.name.clone()))
                    .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(p.path.display().to_string()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.backend.open_project(&path);
                        cx.notify();
                    }))
            }))
            .child(self.project_path.clone())
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(button("open", "Open", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        let p = this.project_path.read(cx).text.trim().to_owned();
                        if !p.is_empty() {
                            this.backend.open_project(&PathBuf::from(p));
                        }
                    })))
                    .child(primary("init", "Initialize Game Project", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        let p = this.project_path.read(cx).text.trim().to_owned();
                        let root = if p.is_empty() { this.backend.studio().map(|s| s.paths.root.clone()) } else { Some(PathBuf::from(p)) };
                        if let Some(root) = root {
                            this.backend.initialize_project(&root, this.use_lfs);
                        }
                    }))),
            )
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
                    .child(div().flex_1().text_xs().text_color(rgb(MUTED)).truncate().child(p.detail))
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

    fn dag_view(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        const W: f32 = 168.0;
        const H: f32 = 46.0;
        const GX: f32 = 56.0;
        const GY: f32 = 12.0;
        let nodes = self.model.selected_idea.as_ref().and_then(|i| self.model.ideas.get(i)).map(|v| v.nodes.clone()).unwrap_or_default();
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
        for n in &nodes {
            let Some(to) = pos.get(&n.id).copied() else { continue };
            for d in &n.deps {
                if let Some(from) = pos.get(d).copied() {
                    edges.push((from, to, n.status == TaskStatus::Done));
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
                        div()
                            .id(SharedString::from(format!("node-{}", n.id)))
                            .absolute()
                            .left(px(x))
                            .top(px(y))
                            .w(px(W))
                            .h(px(H))
                            .p_1()
                            .rounded_md()
                            .bg(rgb(PANEL2))
                            .border_1()
                            .border_color(rgb(status_color(n.status)))
                            .cursor_pointer()
                            .child(div().flex().gap_1().items_center().child(chip(role.badge(), role.color())).child(div().text_xs().text_color(rgb(status_color(n.status))).child(format!("{:?}", n.status))))
                            .child(div().text_xs().text_color(rgb(TEXT)).truncate().child(n.title.clone()))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.tab = Tab::Lane(role);
                                cx.notify();
                            }))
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
            Filter::Logs => self.model.rows.iter().enumerate().filter(|(_, r)| r.kind != RowKind::Rpc).map(|(i, _)| i).collect(),
        };
        self.filtered_len_at = self.model.rows.len();
    }

    fn center(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.recompute_filter();
        let mic = self.mic_button(cx);
        let dag = self.dag_view(cx);
        let count = self.filtered.len();
        if self.follow && count > 0 {
            self.stream.scroll_to_item(count - 1, ScrollStrategy::Bottom);
        }
        let ideas: Vec<(String, String, Option<GateState>)> =
            self.model.ideas.iter().rev().map(|(id, v)| (id.clone(), v.title.clone(), v.gate)).take(12).collect();
        let selected = self.model.selected_idea.clone();
        let filter_btn = |id: &'static str, label: &'static str, f: Filter, cur: Filter| {
            button(id, label, if f == cur { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.filter = f;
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
                    .gap_2()
                    .items_start()
                    .child(div().flex_1().child(self.prompt.clone()))
                    .child(mic)
                    .child(primary("send", "Send", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        let t = this.prompt.read(cx).text.trim().to_owned();
                        if !t.is_empty() {
                            this.submit_prompt(t, cx);
                        }
                    })))
                    .child(button("quick", "⚡ Quick edit", WARN).on_click(cx.listener(|this, _, _, cx| {
                        let t = this.prompt.read(cx).text.trim().to_owned();
                        if !t.is_empty() {
                            this.prompt.update(cx, |p, _| p.text.clear());
                            this.quick_edit(t, cx);
                        } else {
                            this.backend.log(Level::Warn, "quick-edit", "type the tweak first, e.g. \"increase PlayerController.jumpHeight to 7\"");
                        }
                    })))
                    .child(button("queue", "+ Backlog", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        let t = this.prompt.read(cx).text.trim().to_owned();
                        if !t.is_empty() {
                            this.prompt.update(cx, |p, _| p.text.clear());
                            this.enqueue_text(t, false);
                        }
                        this.tab = Tab::Backlog;
                        cx.notify();
                    })))
                    .child(button("issues", "Issues", MUTED).on_click(cx.listener(|this, _, _, cx| {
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
                    }))),
            )
            .child(
                div().flex().flex_wrap().gap_1().children(ideas.into_iter().map(|(id, title, gate)| {
                    let sel = selected.as_ref() == Some(&id);
                    let c = match gate {
                        Some(GateState::AwaitingApproval) => WARN,
                        Some(GateState::Approved) => OK,
                        Some(GateState::Rejected) => ERR,
                        _ => MUTED,
                    };
                    let (done, running, total) = self.model.status_counts(&id);
                    let idc = id.clone();
                    div()
                        .id(SharedString::from(format!("idea-{id}")))
                        .px_2()
                        .py_1()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(if sel { ACCENT } else { BORDER }))
                        .cursor_pointer()
                        .child(div().flex().gap_1().items_center().child(dot(c)).child(div().text_xs().text_color(rgb(TEXT)).child(title)))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{done}/{total} done · {running} running")))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.model.selected_idea = Some(idc.clone());
                            this.tab = Tab::Blueprint;
                            this.refresh_lists();
                            cx.notify();
                        }))
                })),
            )
            .child(dag)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(section("EVENT STREAM"))
                    .child(filter_btn("f-all", "All", Filter::All, self.filter))
                    .child(filter_btn("f-rpc", "JSON-RPC", Filter::Rpc, self.filter))
                    .child(filter_btn("f-log", "Harness", Filter::Logs, self.filter))
                    .child(div().flex_1())
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{count} rows")))
                    .child(button("follow", if self.follow { "● Follow" } else { "○ Follow" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.follow = !this.follow;
                        cx.notify();
                    }))),
            )
            .child(
                uniform_list(
                    "stream",
                    count,
                    cx.processor(|this, range: std::ops::Range<usize>, _window, _cx| {
                        range
                            .filter_map(|ix| {
                                let row = this.model.rows.get(*this.filtered.get(ix)?)?;
                                let (c, tag) = match row.kind {
                                    RowKind::Rpc => (ACCENT, "rpc"),
                                    RowKind::Log(Level::Error) => (ERR, "err"),
                                    RowKind::Log(Level::Warn) => (WARN, "wrn"),
                                    RowKind::Log(_) => (MUTED, "log"),
                                };
                                Some(
                                    div()
                                        .id(ix)
                                        .flex()
                                        .gap_2()
                                        .h(px(18.))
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

    fn right(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let pending = self.review.iter().filter(|i| i.status == ReviewStatus::Pending).count();
        let tab_btn = |id: &'static str, label: String, t: Tab, cur: Tab| {
            button(id, label, if t == cur { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.tab = t;
                this.refresh_lists();
                cx.notify();
            }))
        };
        let setup_todo = self.setup_steps.iter().filter(|s| s.required && !matches!(s.status, toolchain_manager::ToolStatus::Ready)).count();
        let tabs = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(tab_btn("t-ws", "Workspace".into(), Tab::Workspace, self.tab))
            .child(tab_btn("t-su", if setup_todo > 0 { format!("Setup ({setup_todo} to do)") } else { "Setup ✓".into() }, Tab::Setup, self.tab))
            .child(tab_btn("t-fg", "Asset Forge".into(), Tab::Forge, self.tab))
            .child(tab_btn("t-lv", "Levels".into(), Tab::Levels, self.tab))
            .child(tab_btn("t-li", "Lighting".into(), Tab::Lighting, self.tab))
            .child(tab_btn("t-tr", "Terrain".into(), Tab::Terrain, self.tab))
            .child(tab_btn("t-sd", "Dressing".into(), Tab::SceneDressing, self.tab))
            .child(tab_btn("t-pfx", "Physics FX".into(), Tab::PhysicsFx, self.tab))
            .child(tab_btn("t-eai", "Enemy AI".into(), Tab::EnemyAi, self.tab))
            .child(tab_btn("t-ft", "Feel tuner".into(), Tab::FeelTuner, self.tab))
            .child(tab_btn("t-mat", "Materials".into(), Tab::Materials, self.tab))
            .child(tab_btn("t-skl", "Sketch level".into(), Tab::SketchLevel, self.tab))
            .child(tab_btn("t-uf", "UI flow".into(), Tab::UiFlow, self.tab))
            .child(tab_btn("t-bp", "Blueprint".into(), Tab::Blueprint, self.tab))
            .child(tab_btn("t-bl", {
                let q = self.backlog.iter().filter(|i| matches!(i.status, BacklogStatus::Queued | BacklogStatus::Running)).count();
                if q > 0 { format!("Backlog ({q})") } else { "Backlog".into() }
            }, Tab::Backlog, self.tab))
            .child(tab_btn("t-rv", format!("Review ({pending})"), Tab::Review, self.tab))
            .child(tab_btn("t-pi", "Pitches".into(), Tab::Pitches, self.tab))
            .child(tab_btn("t-cp", "Checkpoints".into(), Tab::Checkpoints, self.tab))
            .child(tab_btn("t-sh", "Ship".into(), Tab::Ship, self.tab))
            .child(tab_btn("t-pt", "Playtests".into(), Tab::Playtests, self.tab))
            .child(tab_btn("t-hm", "Heatmaps".into(), Tab::Heatmaps, self.tab))
            .child(tab_btn("t-gl", "Golden tests".into(), Tab::Golden, self.tab))
            .child(tab_btn("t-soak", "Soak".into(), Tab::Soak, self.tab))
            .child(tab_btn("t-cs", "Cutscenes".into(), Tab::Cutscenes, self.tab))
            .child(tab_btn("t-an", "Animator".into(), Tab::Animator, self.tab))
            .child(tab_btn("t-vfx", "VFX".into(), Tab::Vfx, self.tab))
            .child(tab_btn("t-ln", "Localization".into(), Tab::Localization, self.tab))
            .child(tab_btn("t-gd", "Design doc".into(), Tab::DesignDoc, self.tab))
            .child(tab_btn("t-kb", "Knowledge".into(), Tab::Knowledge, self.tab))
            .child(tab_btn("t-chat", "Chat".into(), Tab::Chat, self.tab))
            .child(tab_btn("t-jm", "Jam".into(), Tab::Jam, self.tab))
            .child(tab_btn("t-tw", "Tweak".into(), Tab::Tweak, self.tab))
            .child(tab_btn("t-mu", "Music".into(), Tab::Music, self.tab))
            .child(tab_btn("t-nv", "Narrative".into(), Tab::Narrative, self.tab))
            .child(tab_btn("t-it", "Items".into(), Tab::Items, self.tab))
            .child(tab_btn("t-pg", "Progression".into(), Tab::Progression, self.tab))
            .child(tab_btn("t-tu", "Tutorial".into(), Tab::Tutorial, self.tab))
            .child(tab_btn("t-cam", "Cameras".into(), Tab::Cameras, self.tab))
            .child(tab_btn("t-abl", "Abilities".into(), Tab::Abilities, self.tab))
            .child(tab_btn("t-env", "Environment".into(), Tab::Environment, self.tab))
            .child(tab_btn("t-veh", "Vehicles".into(), Tab::Vehicles, self.tab))
            .child(tab_btn("t-sfa", "Surface audio".into(), Tab::SurfaceAudio, self.tab))
            .child(tab_btn("t-a2d", "2D animation".into(), Tab::Anim2d, self.tab))
            .child(tab_btn("t-dv", "Devices".into(), Tab::Devices, self.tab))
            .child(tab_btn("t-dl", "Devlog".into(), Tab::Devlog, self.tab))
            .child(tab_btn("t-tc", "Toolchain".into(), Tab::Toolchain, self.tab))
            .child(tab_btn("t-up", "Upgrades".into(), Tab::Upgrades, self.tab))
            .child(tab_btn("t-us", "Usage".into(), Tab::Usage, self.tab))
            .child(tab_btn("t-pf", "Performance".into(), Tab::Performance, self.tab))
            .child(tab_btn("t-ch", "Code health".into(), Tab::CodeHealth, self.tab))
            .child(tab_btn("t-gci", "Game CI".into(), Tab::GameCi, self.tab))
            .child(tab_btn("t-lic", "Licenses".into(), Tab::Licenses, self.tab))
            .child(tab_btn("t-rel", "Release".into(), Tab::Release, self.tab))
            .child(tab_btn("t-arv", "Agent review".into(), Tab::AgentReview, self.tab))
            .child(tab_btn("t-arch", "Architecture".into(), Tab::Architecture, self.tab))
            .child(tab_btn("t-cov", "Coverage".into(), Tab::Coverage, self.tab))
            .child(tab_btn("t-dd", "Difficulty".into(), Tab::Difficulty, self.tab))
            .child(tab_btn("t-a11y", "Accessibility".into(), Tab::Accessibility, self.tab))
            .child(tab_btn("t-sk", "Store kit".into(), Tab::StoreKit, self.tab))
            .child(tab_btn("t-ba", "Balance".into(), Tab::Balance, self.tab))
            .child(tab_btn("t-cr", "Crashes".into(), Tab::Crashes, self.tab))
            .child(tab_btn("t-st", "Settings".into(), Tab::Settings, self.tab));
        let body = match self.tab {
            Tab::Blueprint => self.blueprint_tab(cx).into_any_element(),
            Tab::Review => self.review_tab(cx).into_any_element(),
            Tab::Pitches => self.pitches_tab(cx).into_any_element(),
            Tab::Checkpoints => self.checkpoints_tab(cx).into_any_element(),
            Tab::Toolchain => self.toolchain_tab(cx).into_any_element(),
            Tab::Ship => self.ship_tab(cx).into_any_element(),
            Tab::Setup => self.setup_tab(cx).into_any_element(),
            Tab::Workspace => self.workspace_tab(cx).into_any_element(),
            Tab::Settings => self.settings_tab(cx).into_any_element(),
            Tab::Balance => self.balance_tab(cx).into_any_element(),
            Tab::Forge => self.forge_tab(cx).into_any_element(),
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
        div()
            .id("right")
            .w(px(560.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .bg(rgb(PANEL))
            .border_l_1()
            .border_color(rgb(BORDER))
            .p_2()
            .flex()
            .flex_col()
            .gap_2()
            .child(tabs)
            .child(body)
    }

    fn blueprint_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(idea) = self.model.selected_idea.clone() else {
            return div().text_xs().text_color(rgb(MUTED)).child("Send a prompt. Ideation goes straight to the Ideation agent; anything else gets a Feature Blueprint Card here for Tier-1 approval.");
        };
        let timeline = (!self.model.ideas.get(&idea).is_some_and(|v| v.quick)).then(|| self.timeline_section(&idea, cx));
        let v = self.model.ideas.get(&idea);
        let gate = v.and_then(|v| v.gate);
        let merge = v.and_then(|v| v.merge.clone());
        let pr = v.and_then(|v| v.pr.clone());
        if v.is_some_and(|v| v.quick) {
            return self.quick_card(idea, cx);
        }
        let diff = v.and_then(|v| v.diff.clone());
        let main_merge = v.and_then(|v| v.main_merge.clone());
        let merged_commit = v.and_then(|v| v.merged_commit.clone());
        let plugin_gates = self.backend.studio().map(|s| s.plugin_gate_results(&idea)).unwrap_or_default();
        let uncommitted = self.uncommitted;
        let Some(bp) = v.and_then(|v| v.blueprint.clone()) else {
            return div()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{idea}: {:?} — drafting blueprint and running the adversarial critique…", gate.unwrap_or(GateState::Drafting))))
                .children(timeline);
        };
        let awaiting = gate == Some(GateState::AwaitingApproval);
        let estimate = if awaiting { self.budget_estimate_line(&idea) } else { None };
        let sev = |s: &str| match s { "blocker" => ERR, "major" => WARN, _ => MUTED };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().flex().items_center().gap_2().child(div().text_lg().text_color(rgb(TEXT)).child(bp.title.clone())).child(chip(format!("{:?}", gate.unwrap_or(GateState::Drafting)), if awaiting { WARN } else { MUTED })))
            .child(div().text_sm().text_color(rgb(TEXT)).child(bp.summary.clone()))
            .child(section("ACTIVATED AGENTS"))
            .child(div().flex().flex_wrap().gap_1().children(bp.activated_agents.iter().map(|r| chip(r.display_name(), r.color()))))
            .child(section("C# ARCHITECTURE"))
            .children(bp.architecture.modules.iter().map(|m| {
                div()
                    .child(div().text_xs().text_color(rgb(ACCENT)).child(format!("{} · {} · asmdef {}", m.name, m.namespace, m.asmdef)))
                    .children(m.classes.iter().map(|c| div().pl_2().text_xs().text_color(rgb(TEXT)).child(format!("{} [{}] — {}", c.name, c.kind, c.responsibility))))
            }))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("Event channels: {} · Save data: {}", bp.architecture.event_channels.join(", "), bp.architecture.save_data_impact)))
            .child(section("ASSET & ANIMATION MANIFEST"))
            .children(bp.assets.iter().map(|a| {
                div().text_xs().text_color(rgb(TEXT)).child(format!(
                    "{:?} · {} — {} [{}]{}",
                    a.kind,
                    a.name,
                    a.description,
                    a.budget,
                    if a.clips.is_empty() { String::new() } else { format!(" clips: {}", a.clips.join(", ")) }
                ))
            }))
            .child(section("UTF TEST PLAN"))
            .children(bp.test_plan.iter().map(|t| div().text_xs().text_color(rgb(TEXT)).child(format!("[{}] {} — {}", t.kind, t.name, t.asserts))))
            .child(section("SCOPE"))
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
                        .child(div().text_xs().text_color(rgb(sev(&c.severity))).child(format!("{} · {} · {}", c.severity, c.role.badge(), c.title)))
                        .child(div().text_xs().text_color(rgb(TEXT)).child(format!("{} → {}", c.detail, c.suggestion)))
                }))
            })
            .when(!bp.risks.is_empty(), |d| d.child(section("RISKS")).children(bp.risks.iter().map(|r| div().text_xs().text_color(rgb(TEXT)).child(format!("• {r}")))))
            .when(!bp.constraints.is_empty(), |d| d.child(section("HUMAN CONSTRAINTS")).children(bp.constraints.iter().map(|r| div().text_xs().text_color(rgb(WARN)).child(format!("• {r}")))))
            .when(awaiting && uncommitted > 0, |d| {
                d.child(div().text_xs().text_color(rgb(WARN)).child(format!("{uncommitted} uncommitted change(s) in your project are invisible to agents (they start from your last commit). Use “Save point & approve” to include them.")))
            })
            .when(awaiting, |d| {
                d.child(section("TIER-1 GATE"))
                    .children(estimate)
                    .child(
                        div()
                            .flex()
                            .gap_2()
                            .child(primary("approve", "✔ Approve Idea", OK).on_click(cx.listener(|this, _, _, cx| this.gate(GateDecision::Approve, cx))))
                            .when(uncommitted > 0, |d| {
                                d.child(primary("sp-approve", format!("💾 Save point & approve ({uncommitted} changes)"), WARN).on_click(cx.listener(|this, _, _, cx| {
                                    let (Some(studio), Some(idea)) = (this.backend.studio(), this.model.selected_idea.clone()) else { return };
                                    this.backend.spawn("gate", async move { studio.save_point_and_approve(idea).await });
                                    this.uncommitted = 0;
                                    cx.notify();
                                })))
                            })
                            .child(button("reject", "✖ Reject", ERR).on_click(cx.listener(|this, _, _, cx| {
                                let reason = this.feedback.update(cx, |f, _| f.take());
                                this.gate(GateDecision::Reject { reason }, cx);
                            }))),
                    )
                    .child(self.constraints.clone())
                    .child(div().text_xs().text_color(rgb(MUTED)).child("Enter adds the constraint and re-drafts the blueprint (with a fresh critique pass)."))
            })
            .when_some(merge, |d, (msg, ok)| {
                d.child(section("MERGE QUEUE")).child(div().text_xs().text_color(rgb(if ok { OK } else { ERR })).child(msg)).child(plugins::gate_results(&plugin_gates, !ok, cx)).when(ok, |d| {
                    d.when_some(diff.clone(), |d, diff| d.child(diff_view(&diff)))
                        .child(
                            div()
                                .flex()
                                .flex_wrap()
                                .gap_2()
                                .when(diff.is_some(), |d| d.child(diff_view::review_button(cx)))
                                .when(merged_commit.is_some(), |d| d.child(ai_playtest::feature_button(cx)))
                                .when(merged_commit.is_none(), |d| {
                                    d.child(primary("merge-main", "⤵ Merge into my project", OK).on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(idea) = this.model.selected_idea.clone() {
                                            this.merge_feature(idea);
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
            .when_some(pr, |d, url| d.child(div().text_xs().text_color(rgb(ACCENT)).child(url)))
            .child(self.team_panel(&idea, cx))
            .when(gate == Some(GateState::Approved), |d| {
                d.child(button("open-feature", "Open this feature in Unity (integration worktree)", ACCENT).on_click(cx.listener(|this, _, _, _| {
                    if let (Some(s), Some(idea)) = (this.backend.studio(), this.model.selected_idea.clone()) {
                        this.backend.spawn("unity", async move { s.open_in_unity(Some(idea), None).await.map(|_| ()) });
                    }
                })))
            })
            .children(timeline)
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
        let failed = node.as_ref().is_some_and(|n| matches!(n.status, TaskStatus::Failed | TaskStatus::Cancelled));
        let lane = self.model.lanes.get(&Role::UnitySystems).filter(|l| l.idea.as_deref() == Some(idea.as_str())).map(|l| l.detail.clone());
        let summary = if diff.is_some() || failed {
            self.backend.studio().and_then(|s| s.db.tasks(&idea).ok()).and_then(|t| t.into_iter().next()).and_then(|(_, _, s)| s)
        } else {
            None
        };
        let status = if discarded {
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
            .when(!discarded, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .when(v.is_some_and(|v| v.diff.is_some()), |d| d.child(diff_view::review_button(cx)))
                        .when(merged.is_none() && v.is_some_and(|v| v.diff.is_some()), |d| {
                            d.child(primary("qe-apply", "✔ Apply to my project", OK).on_click(cx.listener(|this, _, _, cx| {
                                if let Some(i) = this.model.selected_idea.clone() {
                                    this.merge_feature(i);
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
                            d.child(button("qe-discard", "✖ Discard", ERR).on_click(cx.listener(|this, _, _, cx| {
                                if let Some(i) = this.model.selected_idea.clone() {
                                    this.discard(i);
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
        let items = self.review.clone();
        let selected = self.selected_review;
        let sel_item = items.iter().find(|i| Some(i.id) == selected).cloned();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(rgb(MUTED)).child("Every generated model, animation clip, sprite, UI screen and audio cue lands in _Staging/<idea>/ and waits here before Unity may wire it. Accepting imports it with the right import preset and a stable GUID."))
            .when(self.review.iter().any(|i| i.status == ReviewStatus::Pending && i.auto_pass), |d| {
                d.child(button("accept-all", "✔ Accept all items that passed the automated checks", OK).on_click(cx.listener(|this, _, _, cx| {
                    let ids: Vec<i64> = this.review.iter().filter(|i| i.status == ReviewStatus::Pending && i.auto_pass && Some(&i.idea_id) == this.model.selected_idea.as_ref().or(Some(&i.idea_id))).map(|i| i.id).collect();
                    for id in ids {
                        this.review_decide(id, ReviewDecision::Accept, cx);
                    }
                })))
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.selected_review = Some(id);
                        if let Some(it) = this.review.iter().find(|i| i.id == id).cloned() {
                            let abs = it.worktree.join(&it.path);
                            let abs = if abs.exists() { abs } else { it.destination.as_ref().map(|d| it.worktree.join(d)).unwrap_or(abs) };
                            this.preview.update(cx, |p, cx| p.load(abs, it.kind, it.previews.clone(), it.auto_report.clone(), cx));
                        }
                        cx.notify();
                    }))
            }))
            .when_some(sel_item, |d, it| {
                let pending = it.status == ReviewStatus::Pending;
                let id = it.id;
                d.child(section("INSPECTOR"))
                    .child(self.preview.clone())
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} · {} · asset id {}", it.idea_id, it.role.display_name(), it.asset_id.clone().unwrap_or("-".into()))))
                    .when(!it.notes.is_empty(), |d| d.child(div().text_xs().text_color(rgb(TEXT)).child(format!("Agent notes: {}", it.notes))))
                    .when(pending, |d| {
                        d.child(self.feedback.clone()).child(
                            div()
                                .flex()
                                .gap_2()
                                .child(primary("accept", "✔ Accept & Import to Unity", OK).on_click(cx.listener(move |this, _, _, cx| this.review_decide(id, ReviewDecision::Accept, cx))))
                                .child(button("sendback", "↺ Send Back for Improvement", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                                    let feedback = this.feedback.update(cx, |f, _| f.take());
                                    if feedback.trim().is_empty() {
                                        this.backend.log(Level::Warn, "review", "write feedback for the agent first");
                                        return;
                                    }
                                    this.review_decide(id, ReviewDecision::SendBack { feedback }, cx)
                                })))
                                .child(button("rjct", "✖ Reject", ERR).on_click(cx.listener(move |this, _, _, cx| {
                                    let reason = this.feedback.update(cx, |f, _| f.take());
                                    this.review_decide(id, ReviewDecision::Reject { reason: if reason.is_empty() { "rejected".into() } else { reason } }, cx)
                                }))),
                        )
                    })
            })
    }

    fn pitches_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let latest = self.model.ideation.last().map(|(t, _)| t.clone());
        let issues = self.issues.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .when_some(latest, |d, t| d.child(section("IDEATION")).child(div().text_xs().text_color(rgb(TEXT)).child(t)))
            .child(section("PITCHES"))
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
            }))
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
            })
    }

    fn checkpoints_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(rgb(MUTED)).child("Git snapshot + agent thread state before/after every step. Rewind restores files and reverts the Codex thread (thread/revert)."))
            .children(self.checkpoints.iter().rev().take(100).map(|c| {
                let id = c.id;
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().w(px(60.)).text_xs().text_color(rgb(MUTED)).child(ts_label(c.created_ms)))
                    .child(div().flex_1().text_xs().text_color(rgb(TEXT)).truncate().child(format!("{} #{} — {}", c.task_id, c.step, c.label)))
                    .child(button(("rw", id as u64), "⟲ Rewind to here", WARN).on_click(cx.listener(move |this, _, _, _| {
                        if let Some(s) = this.backend.studio() {
                            this.backend.spawn("rewind", async move { s.rewind(id).await });
                        }
                    })))
            }))
    }

    fn toolchain_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let status = self.toolchain.clone();
        let confirm = self.confirm_install.clone();
        let vault_persistent = self.backend.vault.is_persistent();
        div()
            .flex()
            .flex_col()
            .gap_1()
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
            })
            .child(section("SECRETS VAULT"))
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
            .child(div().text_xs().text_color(rgb(MUTED)).child("Bezi runs as its own Unity extension — install it from bezi.com and sign in inside Unity; use it alongside the agents for manual spatial/UI tweaks."))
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
        div()
            .id("toasts")
            .on_click(cx.listener(|this, _, _, cx| {
                this.model.toasts.clear();
                cx.notify();
            }))
            .absolute()
            .bottom(px(12.))
            .right(px(580.))
            .flex()
            .flex_col()
            .gap_1()
            .children(self.model.toasts.iter().rev().take(3).map(|(t, b)| {
                div()
                    .w(px(300.))
                    .p_2()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .border_1()
                    .border_color(rgb(WARN))
                    .child(div().text_xs().text_color(rgb(WARN)).child(t.clone()))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(b.clone()))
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
        if self.palette_pending_blur {
            self.palette_pending_blur = false;
            window.focus(&self.focus, cx);
        }
        let top = self.top_bar(cx);
        let left = self.left(cx);
        let center = self.center(cx);
        let right = self.right(cx);
        let palette = self.palette_open.then(|| self.palette_overlay(cx));
        let review = self.diff_review.is_some().then(|| self.diff_review_overlay(cx));
        let budget_banner = self.budget_banner(cx);
        let sheet = self.balance.sheet.is_some().then(|| self.balance_sheet_overlay(cx));
        let jam_banner = self.jam_banner(cx);
        let scene_banner = self.scene_merge_banner(cx);
        let scene_overlay = self.scene_merge.open.is_some().then(|| self.scene_merge_overlay(cx));
        div()
            .id("root")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &palette::TogglePalette, window, cx| this.open_palette(window, cx)))
            .on_action(cx.listener(|this, _: &palette::RunGame, _, cx| this.run_cmd(palette::Cmd::RunGame, cx)))
            .on_action(cx.listener(|this, _: &palette::BuildDev, _, cx| this.run_cmd(palette::Cmd::Build, cx)))
            .on_action(cx.listener(|this, _: &palette::OpenInUnity, _, cx| this.run_cmd(palette::Cmd::OpenUnity, cx)))
            .on_action(cx.listener(|this, _: &palette::SavePoint, _, cx| this.run_cmd(palette::Cmd::SavePoint, cx)))
            .on_action(cx.listener(|this, _: &palette::ToggleAutopilot, _, cx| this.run_cmd(palette::Cmd::Autopilot, cx)))
            // push-to-talk works whichever input has focus
            .capture_key_down(cx.listener(Self::voice_key_down))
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
                    let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
                    if matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "webp" | "tga" | "psd" | "gif" | "bmp") {
                        if !this.attachments.contains(p) {
                            this.attachments.push(p.clone());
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
            .child(top)
            .children(budget_banner)
            .children(jam_banner)
            .children(scene_banner)
            .child(div().flex_1().min_h_0().flex().child(left).child(center).child(right))
            .child(self.toasts(cx))
            .children(review)
            .children(scene_overlay)
            .children(sheet)
            .children(palette)
    }
}

