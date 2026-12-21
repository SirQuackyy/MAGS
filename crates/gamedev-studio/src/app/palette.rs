//! Command palette (Ctrl+K / Ctrl+Shift+P) and global keyboard shortcuts.

use super::{forge, search, StudioApp, Tab};
use crate::widgets::{chip, theme::*};
use gpui::{actions, div, prelude::*, px, rgb, App, Context, KeyBinding, SharedString, Window};
use std::{path::PathBuf, sync::Arc, time::Instant};
use studio_core::events::Level;

actions!(studio, [TogglePalette, RunGame, BuildDev, OpenInUnity, SavePoint, ToggleAutopilot]);

/// The primary shortcut modifier label: Cmd on macOS, Ctrl elsewhere.
pub const MOD_LABEL: &str = if cfg!(target_os = "macos") { "Cmd" } else { "Ctrl" };

/// Shortcut labels are written with "Ctrl+"; show "Cmd+" on macOS.
pub fn keys_label(s: &str) -> String {
    s.replace("Ctrl+", &format!("{MOD_LABEL}+"))
}

/// Global key bindings (registered once at startup): Cmd on macOS, Ctrl elsewhere.
pub fn bind_keys(cx: &mut App) {
    #[cfg(target_os = "macos")]
    const K: [&str; 6] = ["cmd-k", "cmd-shift-p", "cmd-b", "cmd-shift-u", "cmd-shift-s", "cmd-shift-a"];
    #[cfg(not(target_os = "macos"))]
    const K: [&str; 6] = ["ctrl-k", "ctrl-shift-p", "ctrl-b", "ctrl-shift-u", "ctrl-shift-s", "ctrl-shift-a"];
    if super::editor::enabled() {
        super::editor::shortcuts::install(cx);
        return;
    }
    cx.bind_keys([
        KeyBinding::new(K[0], TogglePalette, None),
        KeyBinding::new(K[1], TogglePalette, None),
        KeyBinding::new("f5", RunGame, None),
        KeyBinding::new(K[2], BuildDev, None),
        KeyBinding::new(K[3], OpenInUnity, None),
        KeyBinding::new(K[4], SavePoint, None),
        KeyBinding::new(K[5], ToggleAutopilot, None),
    ]);
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cmd {
    Editor(super::editor::shortcuts::Command),
    ResumeDraft(super::workspace::request::Request),
    SaveLocalDraft(super::workspace::request::Request),
    Send,
    QuickEdit,
    Enqueue,
    RunGame,
    Build,
    OpenUnity,
    OpenFeatureUnity,
    SavePoint,
    MergeFeature,
    UndoMerge,
    DiscardQuick,
    Autopilot,
    PlanGdd,
    Report,
    PauseAll,
    ResumeAll,
    AcceptAllPassing,
    CommitBundle,
    UpdateBridge,
    CopyDiagnostics,
    SyncCapabilities,
    RunDoctor,
    AiPlaytest,
    /// Open the "Resolve scene conflicts" window for the newest parked merge.
    SceneConflicts,
    /// Local multiplayer test: host + N clients of the last build (127.0.0.1).
    Multiplayer(usize),
    Tab(Tab),
    Forge(forge::ForgeKind),
    /// Open a feature in the Blueprint tab.
    SelectIdea(String),
    /// Open a web page (studio docs) in the browser.
    OpenUrl(String),
    /// Open a project asset in Review or locate it from the legacy shell.
    OpenAsset { path: PathBuf, generation: u64 },
    /// Open the first-run studio tour.
    Tour,
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub cmd: Cmd,
    pub label: String,
    pub keys: String,
}

/// Every palette entry (labels double as search text).
pub fn entries() -> Vec<Entry> {
    let e = |cmd, label: &str, keys: &str| Entry { cmd, label: label.to_owned(), keys: keys_label(keys) };
    let mut v = vec![
        e(Cmd::Send, "Send prompt (blueprint / ideation)", "Enter"),
        e(Cmd::QuickEdit, "Quick edit — run the prompt as a small tweak (no blueprint)", "Ctrl+Shift+Enter"),
        e(Cmd::Enqueue, "Add prompt to backlog", ""),
        e(Cmd::RunGame, "Run game (last build)", "F5"),
        e(Cmd::Build, if cfg!(target_os = "macos") { "Build macOS app (Dev)" } else { "Build Windows (Dev)" }, "Ctrl+B"),
        e(Cmd::OpenUnity, "Open project in Unity", "Ctrl+Shift+U"),
        e(Cmd::OpenFeatureUnity, "Open selected feature in Unity", ""),
        e(Cmd::SavePoint, "Save point — review a local Git commit", "Ctrl+Shift+S"),
        e(Cmd::MergeFeature, "Review before Merge or Apply quick edit", ""),
        e(Cmd::UndoMerge, "Undo merge of selected feature", ""),
        e(Cmd::DiscardQuick, "Review before discarding a quick edit", ""),
        e(Cmd::Autopilot, "Autopilot on/off", "Ctrl+Shift+A"),
        e(Cmd::PlanGdd, "Plan backlog from GDD", ""),
        e(Cmd::Report, "Write session report", ""),
        e(Cmd::PauseAll, "Pause all agents", ""),
        e(Cmd::ResumeAll, "Resume agents", ""),
        e(Cmd::AcceptAllPassing, "Accept all review items that passed the automated checks", ""),
        e(Cmd::CommitBundle, "Commit studio bundle", ""),
        e(Cmd::UpdateBridge, "Update Unity bridge package", ""),
        e(Cmd::CopyDiagnostics, "Copy diagnostics (secrets redacted)", ""),
        e(Cmd::SyncCapabilities, "Sync capabilities & skills (packages, tools, .agents/skills)", ""),
        e(Cmd::Tab(Tab::Backlog), "Go to Backlog / Autopilot", ""),
        e(Cmd::Tab(Tab::Blueprint), "Go to Blueprint", ""),
        e(Cmd::Tab(Tab::Review), "Go to Review queue", ""),
        e(Cmd::Tab(Tab::Chat), "Go to Chat — ask about the project or request an edit (shared with Unity)", ""),
        e(Cmd::Tab(Tab::Forge), "Go to Asset Forge", ""),
        e(Cmd::Tab(Tab::Levels), "Go to Level generator (BSP / caves / WFC / 3D graybox)", ""),
        e(Cmd::Tab(Tab::Lighting), "Go to Lighting — moods, post-processing, probes, bake", ""),
        e(Cmd::Tab(Tab::Terrain), "Go to Terrain — heightmaps, erosion, biomes, scatter, build in Unity", ""),
        e(Cmd::Tab(Tab::SceneDressing), "Go to Scene dressing — furnish a room from a theme (tavern, lab, forest…)", ""),
        e(Cmd::Tab(Tab::PhysicsFx), "Go to Physics FX — ragdolls, cloth & hair, destructible props", ""),
        e(Cmd::Tab(Tab::Materials), "Go to Materials — PBR material generator + material library", ""),
        e(Cmd::Tab(Tab::Forge), "Go to Asset Forge — Image → 3D model (Tripo) and its job list", ""),
        e(Cmd::Tab(Tab::SketchLevel), "Go to Sketch level — paint or import a hand-drawn level, validate, build, decorate", ""),
        e(Cmd::Tab(Tab::UiFlow), "Go to UI flow — screen graph, wireframes, generate UI Toolkit screens", ""),
        e(Cmd::Tab(Tab::Pitches), "Go to Pitches / Issues", ""),
        e(Cmd::Tab(Tab::Checkpoints), "Go to Checkpoints", ""),
        e(Cmd::Tab(Tab::Architecture), "Go to Architecture — layer rules, guardrail violations", ""),
        e(Cmd::Tab(Tab::Coverage), "Go to Coverage — test coverage map, generate missing tests", ""),
        e(Cmd::Tab(Tab::Release), "Go to Release — go/no-go checklist, version bump, release tag, hotfix branches", ""),
        e(Cmd::Tab(Tab::AgentReview), "Go to Agent review — agent success rates, failure patterns, instruction proposals", ""),
        e(Cmd::Tab(Tab::Playtests), "Go to Playtests (record / replay / regression tests)", ""),
        e(Cmd::AiPlaytest, "Playtest with AI — the QA agent plays the open Editor and reports bugs", ""),
        e(Cmd::Tab(Tab::Localization), "Go to Localization (translate missing strings)", ""),
        e(Cmd::Tab(Tab::Localization), "Localization QA — every UI screen × locale: overflow, cut-off text, missing glyphs, RTL", ""),
        e(Cmd::Tab(Tab::Narrative), "Go to Narrative — ink dialogue check, line ids, voices, subtitles", ""),
        e(Cmd::Tab(Tab::Progression), "Go to Progression — quest graph, soft-locks, critical path", ""),
        e(Cmd::Tab(Tab::Music), "Go to Music — adaptive music: stems, intensity layers, states & transitions, build into Unity", ""),
        e(Cmd::Tab(Tab::Items), "Go to Items — inventory, crafting & loot (check, simulate drops, build into Unity)", ""),
        e(Cmd::Tab(Tab::Setup), "System kits — settings / pause / main menu / save slots / photo mode / inventory (Setup → Starter kits)", ""),
        e(Cmd::Tab(Tab::Cameras), "Go to Cameras — gameplay camera rigs, presets, live tuning", ""),
        e(Cmd::Tab(Tab::Abilities), "Go to Abilities — abilities & weapons, DPS / time-to-kill, build ScriptableObjects", ""),
        e(Cmd::Tab(Tab::SurfaceAudio), "Go to Surface audio — footsteps & impacts per surface, coverage, generate takes, reverb zones", ""),
        e(Cmd::Tab(Tab::Anim2d), "Go to 2D animation — sprite frames from a base sprite, onion skin, spritesheets, 2D rigs", ""),
        e(Cmd::Tab(Tab::Devices), "Go to Devices — run on an Android phone (USB) / iPhone, logcat, crashes, device performance", ""),
        e(Cmd::Tab(Tab::Devlog), "Write a devlog — draft from this week's features, fixes and GIFs; copy for Steam / itch.io", ""),
        e(Cmd::SceneConflicts, "Resolve scene conflicts — pick yours / theirs for overlapping scene & prefab changes", ""),
        e(Cmd::Tab(Tab::Ship), "Steamworks — achievements, stats, cloud saves, Workshop (Ship tab)", ""),
        e(Cmd::Tab(Tab::Setup), "Go to Setup", ""),
        e(Cmd::Tab(Tab::Workspace), "Go to Workspace — switch projects, shared asset library, shared kits", ""),
        e(Cmd::Tab(Tab::Settings), "Go to Settings", ""),
        e(Cmd::Tab(Tab::Balance), "Go to Balance (simulations & data tables)", ""),
        e(Cmd::Tab(Tab::Toolchain), "Go to Toolchain / API keys", ""),
        e(Cmd::RunDoctor, "Run Doctor — self-test (Codex, MCP, Unity, Blender, git, GPU, disk)", ""),
        e(Cmd::Tab(Tab::Usage), "Go to Usage — tokens & rate limits", ""),
        e(Cmd::Tab(Tab::Performance), "Go to Performance history — frame time & build size", ""),
        e(Cmd::Tab(Tab::Performance), "Perf fixer — audit the open scene, apply & verify fixes (Performance tab)", ""),
        e(Cmd::Tab(Tab::Difficulty), "Go to Difficulty — dynamic difficulty profiles, simulate & fit on playtests", ""),
        e(Cmd::Tab(Tab::Crashes), "Go to Crashes — import player logs / crash reports, file bugs", ""),
        e(Cmd::Tab(Tab::Golden), "Go to Golden tests — screenshot regression, accept/reject baselines", ""),
        e(Cmd::Tab(Tab::Soak), "Go to Soak — hours-long leak / drift / crash tests", ""),
        e(Cmd::Tab(Tab::EnemyAi), "Go to Enemy AI — behaviour trees, build, live debugger", ""),
        e(Cmd::Tab(Tab::FeelTuner), "Go to Feel tuner — jump arc, acceleration, coyote time → CharacterFeel", ""),
        e(Cmd::Tab(Tab::Environment), "Go to Environment — day/night timeline, weather states & transitions, water, live preview", ""),
        e(Cmd::Tab(Tab::Vehicles), "Go to Vehicles — car/boat/hover tuner, torque curve, gears, 0–100, test tracks", ""),
        e(Cmd::Multiplayer(1), "Multiplayer test: launch host + 1 client (last build, 127.0.0.1)", ""),
        e(Cmd::Multiplayer(2), "Multiplayer test: launch host + 2 clients (last build, 127.0.0.1)", ""),
        e(Cmd::Tour, "Studio tour — the first-run wizard (sign-in, project, Doctor, starter kit, first feature)", ""),
        e(Cmd::Tab(Tab::Home), "Go to Home — what needs you, suggested next steps", ""),
    ];
    for (k, label) in forge::KINDS.iter().copied() {
        v.push(Entry { cmd: Cmd::Forge(k), label: format!("Asset Forge: {label}"), keys: String::new() });
    }
    v
}

/// Case-insensitive match: every whitespace-separated word must occur in the label (the
/// palette itself ranks with [`search::rank`]; kept for the label tests).
#[cfg(test)]
pub fn filter(all: &[Entry], query: &str) -> Vec<Entry> {
    let q = query.to_lowercase();
    let words: Vec<&str> = q.split_whitespace().collect();
    all.iter().filter(|e| {
        let l = e.label.to_lowercase();
        words.iter().all(|w| l.contains(w))
    }).cloned().collect()
}

impl StudioApp {
    pub(super) fn reset_palette_selection(&mut self) {
        self.palette_sel = (!self.palette_query.trim().is_empty()).then_some(0);
        self.palette_scroll.scroll_to_item(0);
    }

    pub(super) fn open_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_open = !self.palette_open;
        self.bind_palette_batch();
        if self.palette_open {
            self.refresh_asset_index(cx);
            self.palette_query.clear();
            self.reset_palette_selection();
            self.palette_input.update(cx, |i, _| i.text.clear());
            let fh = self.palette_input.read(cx).focus_handle();
            window.focus(&fh, cx);
        } else {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    pub(super) fn close_palette(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.palette_open = false;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Global search: actions, tabs, features, backlog, docs and project assets, grouped by kind.
    pub(super) fn palette_matches(&self, cx: &Context<Self>) -> Vec<search::Hit> {
        let query = self.palette_input.read(cx).text.clone();
        let mut items: Vec<search::Item> = entries()
            .into_iter()
            .map(|e| search::Item {
                kind: if matches!(e.cmd, Cmd::Tab(_)) { search::Kind::Tab } else { search::Kind::Action },
                label: e.label,
                detail: String::new(),
                keywords: String::new(),
                keys: e.keys,
                cmd: e.cmd,
            })
            .collect();
        if !query.trim().is_empty() {
            if let Some(ticket) = self.local_request_ticket(cx) {
                items.push(search::Item {
                    kind: search::Kind::Action,
                    label: "Save draft locally".into(),
                    detail: "Keep request text and module notes on this computer".into(),
                    keywords: "park unsent request composer prompt".into(),
                    keys: String::new(),
                    cmd: Cmd::SaveLocalDraft(ticket),
                });
            }
            if let Some(ticket) = self.request_visit(cx) {
                items.push(search::Item {
                    kind: search::Kind::Action,
                    label: "Resume draft".into(),
                    detail: "Focus the unsent request in this project".into(),
                    keywords: "continue edit request composer prompt".into(),
                    keys: String::new(),
                    cmd: Cmd::ResumeDraft(ticket),
                });
            }
        }
        if super::editor::enabled() {
            items.retain(|item| !matches!(item.cmd,Cmd::OpenUnity | Cmd::RunGame));
            if self.editor_visible() { items.retain(|item| !matches!(item.cmd,Cmd::AcceptAllPassing | Cmd::Build)); }
            for item in &mut items {
                if self.editor_visible() && matches!(item.cmd, Cmd::SavePoint) {
                    item.label = "Save point — review a local Git commit".into();
                    item.keywords = "workspace branch changes".into();
                }
                if matches!(item.cmd, Cmd::SavePoint|Cmd::Autopilot|Cmd::Build) { item.keys.clear(); }
            }
            for &(command, label, _) in super::editor::shortcuts::REGISTRY {
                if matches!(command, super::editor::shortcuts::Command::Palette | super::editor::shortcuts::Command::VertexHold) { continue; }
                if command == super::editor::shortcuts::Command::VertexLatch && !self.vertex_available() { continue; }
                if command == super::editor::shortcuts::Command::ToolRowPlacement && !self.tool_column_ready() { continue; }
                if command.tool_tab_command() && self.tool_tab_destination(command).is_none() { continue; }
                if command.camera_timeline() && !self.camera_tools_ready(command, cx) { continue; }
                items.push(search::Item { kind:search::Kind::Action, label:label.into(), detail:"Editor".into(),
                    keywords:"Unity".into(), keys:super::editor::shortcuts::key(command), cmd:Cmd::Editor(command) });
            }
        }
        if self.editor_visible() {
            items.extend(self.editor.palette_tools(&query));
        }
        items.extend(search::tab_items(self.editor_visible()));
        if !query.trim().is_empty() {
            items.extend(self.model.ideas.iter().filter(|(_, v)| !v.discarded && !v.title.is_empty()).map(|(id, v)| search::Item {
                kind: search::Kind::Idea,
                label: v.title.clone(),
                detail: id.clone(),
                keywords: v.blueprint.as_ref().map(|b| b.summary.clone()).unwrap_or_default(),
                keys: String::new(),
                cmd: Cmd::SelectIdea(id.clone()),
            }));
            items.extend(self.backlog.iter().map(|b| search::Item {
                kind: search::Kind::Backlog,
                label: b.prompt.chars().take(90).collect(),
                detail: format!("{:?}", b.status).to_lowercase(),
                keywords: b.labels.join(" "),
                keys: String::new(),
                cmd: Cmd::Tab(Tab::Backlog),
            }));
            items.extend(search::doc_items(&self.backend.config().updates.repo));
        }
        let limit = if query.trim().is_empty() { 14 } else { 6 };
        if let Some(studio) = self.backend.studio() {
            self.asset_index.rank(self.backend.project_generation(), &studio.paths.root, &items, &query, limit, 24)
        } else {
            search::rank(&items, &query, limit, 24)
        }
    }

    /// Refresh the asset-name index for search (at most once a minute).
    fn refresh_asset_index(&mut self, cx: &mut Context<Self>) {
        let generation = self.backend.project_generation();
        let Some(root) = self.backend.studio().map(|studio| studio.paths.root.clone()) else {
            return;
        };
        let started = Instant::now();
        if !self.asset_index.begin(generation, &root, started) {
            return;
        }
        let scan_root = root.clone();
        let backend = Arc::downgrade(&self.backend);
        cx.spawn(async move |app, cx| {
            let Some(assets) = cx.background_executor()
                .spawn(async move {
                    search::scan_asset_search(&scan_root, generation, 20_000, || {
                        backend.upgrade().is_some_and(|backend| backend.project_generation() == generation)
                    })
                })
                .await
            else { return };
            let _ = app.update(cx, |app, cx| {
                if app.backend.project_generation() == generation
                    && app.backend.studio().is_some_and(|studio| studio.paths.root == root)
                {
                    let selected = if app.palette_open && !app.palette_query.trim().is_empty() {
                        app.palette_sel.map(|index| {
                            app.palette_matches(cx).into_iter().nth(index).map(|hit| hit.item)
                        })
                    } else {
                        None
                    };
                    app.asset_index.finish(generation, &root, started, assets);
                    if app.palette_open {
                        if let Some(selected) = selected {
                            let updated = app.palette_matches(cx);
                            // A background result must not make Return execute a different command.
                            app.palette_sel = match selected {
                                Some(selected) => updated.iter().position(|hit| {
                                    hit.item.cmd == selected.cmd && hit.item.label == selected.label
                                }),
                                None => (!updated.is_empty()).then_some(0),
                            };
                            if let Some(index) = app.palette_sel {
                                app.palette_scroll.scroll_to_item(index);
                            }
                        }
                        cx.notify();
                    }
                }
            });
        }).detach();
    }

    pub(super) fn run_cmd(&mut self, cmd: Cmd, cx: &mut Context<Self>) {
        let studio = self.backend.studio();
        let idea = self.model.selected_idea.clone();
        let prompt_text = self.prompt.read(cx).text.trim().to_owned();
        match cmd {
            Cmd::Editor(cmd) => self.editor_command(cmd, cx),
            Cmd::ResumeDraft(ticket) => self.queue_request_visit(ticket, cx),
            Cmd::SaveLocalDraft(ticket) => self.save_local_request(ticket, cx),
            Cmd::Send | Cmd::QuickEdit | Cmd::Enqueue if studio.is_none() && self.editor_visible() => {
                // A disconnected editor lab has no scheduler. Setup would start
                // app-server discovery and discard the user's editing context.
                #[cfg(debug_assertions)]
                if std::env::var("MAGS_CHECK_INPUT").as_deref()==Ok("keyboard-acceptance") {
                    println!("MAGS_COMPOSER_ROUTE {cmd:?}");
                }
                self.backend.log(Level::Warn, "request", "Codex is offline in this lab. Your draft is unchanged.");
            }
            Cmd::Send | Cmd::QuickEdit | Cmd::Enqueue if studio.is_none() => {
                self.go_tab(Tab::Setup);
                self.backend.log(Level::Warn, "request", "Open a project first. Your request is saved on Home.");
            }
            Cmd::Send | Cmd::QuickEdit | Cmd::Enqueue if !studio.as_ref().is_some_and(|s| self.workspace_ui.owns_draft(s)) => {
                self.backend.log(Level::Warn, "request", "Project changed. Review the restored draft before sending.");
                cx.notify();
            }
            Cmd::Send | Cmd::QuickEdit | Cmd::Enqueue if prompt_text.is_empty() => {
                self.tab = Tab::Home;
                self.backend.log(Level::Warn, "request", "Describe your request first.");
            }
            Cmd::QuickEdit if !self.attachments.is_empty() || !self.nav.modules.steps().is_empty() => {
                self.tab = Tab::Home;
                self.backend.log(Level::Warn, "request", "Use Start request to include modules or references.");
            }
            Cmd::Send => {
                let goal = self.draft_request(&prompt_text, cx);
                let Some(owner) = studio else { return };
                self.nav.filter = super::workflow::Filter::All;
                self.tab = Tab::Workflows;
                self.submit_owned(owner, goal, vec![], self.saved_request_version(), cx);
                self.prompt.update(cx, |p, _| p.text.clear());
                self.nav.modules = Default::default();
                self.nav.notes.clear();
            }
            Cmd::QuickEdit => {
                self.prompt.update(cx, |p, _| p.text.clear());
                let Some(owner) = studio else { return };
                self.quick_edit_owned(owner, prompt_text, self.saved_request_version(), cx);
            }
            Cmd::Enqueue => {
                let Some(owner) = studio else { return };
                if self.enqueue_owned(&owner, self.draft_request(&prompt_text, cx), false, true) {
                    self.retire_request_preview(cx);
                    super::workspace::local_request::retire(&owner.db, self.saved_request_version().as_deref());
                    self.nav.modules = Default::default();
                    self.nav.notes.clear();
                    self.prompt.update(cx, |p, _| p.text.clear());
                    self.tab = Tab::Backlog;
                }
            }
            Cmd::RunGame => self.run_game(),
            Cmd::Build if self.editor_visible() => {
                self.editor_command(super::editor::shortcuts::Command::BuildPreview, cx);
            }
            Cmd::Build => self.build_dev(cx),
            Cmd::OpenUnity if self.editor_visible() => self.open_editor_project(cx),
            Cmd::OpenUnity => {
                if let Some(s) = studio {
                    self.backend.spawn("unity", async move { s.open_in_unity(None, None).await.map(|_| ()) });
                }
            }
            Cmd::OpenFeatureUnity => {
                if let (Some(s), Some(i)) = (studio, idea) {
                    self.backend.spawn("unity", async move { s.open_in_unity(Some(i), None).await.map(|_| ()) });
                }
            }
            Cmd::SavePoint => self.review_save_point(cx),
            Cmd::MergeFeature => {
                if let Some(i) = idea {
                    self.open_diff_review(i, cx);
                }
            }
            Cmd::UndoMerge => {
                if let Some(i) = idea {
                    self.undo_merge(i);
                }
            }
            Cmd::DiscardQuick => {
                if let Some(i) = idea {
                    self.review_quick_discard(i, cx);
                }
            }
            Cmd::Autopilot => self.toggle_autopilot(cx),
            Cmd::PlanGdd => {
                self.plan_from_gdd();
                self.tab = Tab::Backlog;
            }
            Cmd::Report => {
                self.write_report_now();
                self.tab = Tab::Backlog;
            }
            Cmd::PauseAll => {
                if let Some(s) = studio {
                    s.pause_all();
                }
            }
            Cmd::ResumeAll => {
                if let Some(s) = studio {
                    s.resume_all();
                }
                self.model.paused_until_ms = None;
            }
            Cmd::AcceptAllPassing => self.accept_palette_batch(cx),
            Cmd::CommitBundle => {
                if let Some(s) = studio {
                    if let Err(e) = s.commit_bundle() {
                        self.backend.log(Level::Error, "git", format!("{e:#}"));
                    }
                }
                self.scan_toolchain();
            }
            Cmd::UpdateBridge => {
                if let Some(s) = studio {
                    if let Err(e) = s.update_bridge() {
                        self.backend.log(Level::Error, "unity", format!("{e:#}"));
                    }
                }
            }
            Cmd::SyncCapabilities => {
                if let Some(root) = studio.map(|s| s.paths.root.clone()) {
                    self.backend.sync_capabilities(root);
                }
            }
            Cmd::CopyDiagnostics => {
                if let Some(st) = self.toolchain.as_ref() {
                    let project = studio.map(|s| s.paths.root.clone());
                    let text = toolchain_manager::diagnostics(st, &self.backend.toolchain_cfg.lock().unwrap(), project.as_deref());
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    self.backend.log(Level::Info, "setup", "diagnostics copied to the clipboard (secrets redacted)");
                }
            }
            Cmd::RunDoctor => {
                self.tab = Tab::Setup;
                self.run_doctor();
            }
            Cmd::AiPlaytest => self.start_ai_playtest(String::new(), cx),
            Cmd::SceneConflicts => {
                self.refresh_scene_sessions(true);
                match self.scene_merge.sessions.first().map(|s| s.id.clone()) {
                    Some(id) => self.open_scene_session(id, cx),
                    None => self.backend.log(studio_core::events::Level::Info, "scene-merge", "no scene/prefab merge is waiting for you".to_owned()),
                }
            }
            Cmd::Multiplayer(n) => self.launch_multiplayer(n, cx),
            Cmd::Tab(t) => self.go_tab(t),
            Cmd::Forge(k) => {
                self.forge.kind = k;
                self.tab = Tab::Forge;
            }
            Cmd::SelectIdea(id) => {
                self.model.selected_idea = Some(id);
                self.tab = Tab::Blueprint;
                self.refresh_lists();
            }
            Cmd::OpenUrl(url) => cx.open_url(&url),
            Cmd::OpenAsset { path, generation } => {
                if self.backend.project_generation() == generation
                    && studio.is_some_and(|studio| path.starts_with(studio.paths.root.join("Assets")))
                {
                    if self.editor_visible() {
                        self.inspect_tool_files_at(vec![path], None, "Project", cx);
                    } else {
                        reveal(&path, &self.backend);
                    }
                }
            }
            Cmd::Tour => self.open_wizard(),
        }
        cx.notify();
    }

    pub(super) fn palette_overlay(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let matches = self.palette_matches(cx);
        let sel = self.palette_sel;
        let mut rows: Vec<gpui::AnyElement> = vec![];
        let mut last_kind = None;
        for (i, h) in matches.into_iter().enumerate() {
            let starts_group = last_kind != Some(h.item.kind);
            last_kind = Some(h.item.kind);
            let cmd = h.item.cmd.clone();
            let ticket=matches!(cmd,Cmd::AcceptAllPassing).then(||self.palette_batch_token());
            rows.push(
                div().flex_none()
                    .when(starts_group, |d| d.child(div().px_2().pt_1().text_xs()
                        .text_color(rgb(MUTED)).font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(h.item.kind.label().to_uppercase())))
                    .child(div()
                    .id(SharedString::from(format!("pal-{i}")))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .when(Some(i) == sel, |d| d.bg(rgb(BORDER)))
                    .hover(|d| d.bg(rgb(BORDER)))
                    .child(div().flex_1().min_w_0().truncate().text_sm().text_color(rgb(TEXT)).child(h.item.label.clone()))
                    .when(!h.item.detail.is_empty(), |d| d.child(div().max_w(px(200.)).truncate().text_xs().text_color(rgb(MUTED)).child(h.item.detail.clone())))
                    .when(!h.item.keys.is_empty(), |d| d.child(chip(h.item.keys.clone(), MUTED)))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if !this.palette_open || !window.is_window_active()
                            || cx.active_window() != Some(window.window_handle())
                        {
                            return;
                        }
                        if let Some(batch) = &ticket {
                            if window.pending_input().is_some()
                                || !batch.as_ref().zip(this.palette_batch_token()).is_some_and(|(before, now)| before.ptr_eq(&now))
                            {
                                return;
                            }
                        }
                        this.close_palette(window, cx);
                        this.run_cmd(cmd.clone(), cx);
                    }))
                    ).into_any_element(),
            );
        }
        div()
            .absolute()
            .inset_0()
            .pt(px(48.))
            .occlude()
            .flex()
            .items_start()
            .justify_center()
            .child(
                div()
                    .id("palette")
                    .w(px(640_f32.min(self.nav.window_width - 32.)))
                    .max_h(px(620_f32.min((self.nav.window_height - 64.).max(120.))))
                    .p_2()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .border_1()
                    .border_color(rgb(ACCENT))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().flex_none().child(self.palette_input.clone()))
                    .child(div().id("palette-results").min_h_0().overflow_y_scroll()
                        .track_scroll(&self.palette_scroll).flex().flex_col().gap_1().children(rows))
                    .child(div().flex_none().text_xs().text_color(rgb(MUTED)).child("↑/↓ select · Enter open · Esc close")),
            )
    }
}

/// Show a file in the system file manager (Explorer / Finder / the desktop's file manager).
pub(in crate::app) fn reveal(p: &std::path::Path, backend: &crate::backend::Backend) {
    let r = if cfg!(windows) {
        studio_proc::std_command("explorer").arg(format!("/select,{}", p.display())).spawn()
    } else if cfg!(target_os = "macos") {
        studio_proc::std_command("/usr/bin/open").arg("-R").arg(p).spawn()
    } else {
        studio_proc::std_command("xdg-open").arg(p.parent().unwrap_or(p)).spawn()
    };
    if let Err(e) = r {
        backend.log(Level::Warn, "search", format!("could not show {}: {e}", p.display()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_filters_by_words() {
        let all = entries();
        assert!(all.len() > 25);
        let m = filter(&all, "quick");
        assert_eq!(m[0].cmd, Cmd::QuickEdit);
        let m = filter(&all, "forge char");
        assert_eq!(m.len(), 1);
        assert!(matches!(m[0].cmd, Cmd::Forge(forge::ForgeKind::Character)));
        assert_eq!(filter(&all, "").len(), all.len());
        assert!(filter(&all, "zzz nothing").is_empty());
        assert!(filter(&all, "SAVE point").iter().any(|e| e.cmd == Cmd::SavePoint));
    }
}
