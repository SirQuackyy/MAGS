//! Studio onboarding: the first-run wizard (welcome → Codex sign-in → project → Doctor →
//! starter kit → optional sample feature → done), the short "?" guide on every tab, and the
//! "What's new" panel after an update. Step logic and the guide table are pure + tested.

use super::nav::Tab;
use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*};
use gpui::{div, prelude::*, px, rgb, Context};
use studio_core::events::Level;

// ------------------------------------------------------------------ wizard

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    Welcome,
    SignIn,
    Project,
    Doctor,
    StarterKit,
    Sample,
    Done,
}

impl Step {
    pub const ALL: [Step; 7] = [Step::Welcome, Step::SignIn, Step::Project, Step::Doctor, Step::StarterKit, Step::Sample, Step::Done];

    pub fn id(self) -> &'static str {
        match self {
            Step::Welcome => "welcome",
            Step::SignIn => "sign-in",
            Step::Project => "project",
            Step::Doctor => "doctor",
            Step::StarterKit => "starter-kit",
            Step::Sample => "sample",
            Step::Done => "done",
        }
    }

    pub fn parse(id: &str) -> Step {
        Step::ALL.iter().copied().find(|s| s.id() == id).unwrap_or(Step::Welcome)
    }

    pub fn title(self) -> &'static str {
        match self {
            Step::Welcome => "Welcome to MAGS — your Multi Agent Game Studio",
            Step::SignIn => "Sign in to Codex",
            Step::Project => "Pick or create a Unity project",
            Step::Doctor => "Check your toolchain",
            Step::StarterKit => "Start from a kit (optional)",
            Step::Sample => "Try a first feature (optional)",
            Step::Done => "You're set",
        }
    }

    fn index(self) -> usize {
        Step::ALL.iter().position(|s| *s == self).unwrap_or(0)
    }

    pub fn next(self) -> Step {
        Step::ALL[(self.index() + 1).min(Step::ALL.len() - 1)]
    }

    pub fn prev(self) -> Step {
        Step::ALL[self.index().saturating_sub(1)]
    }

    /// Optional steps can be skipped without doing anything.
    pub fn optional(self) -> bool {
        matches!(self, Step::StarterKit | Step::Sample)
    }
}

/// What the wizard needs to know about the machine and project.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WizardCtx {
    pub signed_in: bool,
    pub project_open: bool,
    pub doctor_ran: bool,
    pub doctor_failures: usize,
    pub kit_installed: bool,
    pub sample_sent: bool,
}

/// Is a step already satisfied (so the wizard can tick it and move on)?
pub fn step_done(s: Step, c: &WizardCtx) -> bool {
    match s {
        Step::Welcome => true,
        Step::SignIn => c.signed_in,
        Step::Project => c.project_open,
        Step::Doctor => c.doctor_ran && c.doctor_failures == 0,
        Step::StarterKit => c.kit_installed,
        Step::Sample => c.sample_sent,
        Step::Done => true,
    }
}

/// Can the user press Next? Required steps need to be done; Doctor may pass with warnings
/// once it has run (failures are listed, not blocking — some tools are optional).
pub fn can_advance(s: Step, c: &WizardCtx) -> bool {
    match s {
        Step::SignIn | Step::Project => step_done(s, c),
        Step::Doctor => c.doctor_ran,
        _ => true,
    }
}

/// Where to resume: the saved step, but never past the first unmet required step.
pub fn resume_step(saved: &str, c: &WizardCtx) -> Step {
    let saved = Step::parse(saved);
    for s in Step::ALL {
        if s.index() >= saved.index() {
            break;
        }
        if !s.optional() && !can_advance(s, c) {
            return s;
        }
    }
    saved
}

/// Show the wizard at start-up: a machine that never finished or skipped it and has no
/// projects yet (existing users are not interrupted; they can open it from Home / Ctrl+K).
pub fn auto_show(prefs: &studio_core::config::UiPrefs, has_projects: bool) -> bool {
    !prefs.onboarding.completed && !prefs.onboarding.skipped && !has_projects
}

pub const SAMPLE_PROMPT: &str = "Add a double jump to the player: a second jump in mid-air with a small dust puff and a jump sound. Keep it tunable.";

#[derive(Default)]
pub struct OnboardingUi {
    pub open: bool,
    pub step: Option<Step>,
    pub sample_sent: bool,
    /// "What's new" panel is showing.
    pub whats_new: bool,
}

// ------------------------------------------------------------------ guides

/// A tab's "?" walkthrough.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Guide {
    Steps(&'static [&'static str]),
    /// Deliberately no guide (agent transcripts).
    None,
}

/// The short how-to for a tab (3–5 steps, friendly and accurate).
pub fn guide(t: Tab) -> Guide {
    use Guide::Steps;
    match t {
        Tab::Home => Steps(&[
            "Describe your request and press Enter to start. Shift+Enter starts a new line.",
            "Use Quick edit for a small change without a plan, or Backlog to save it for later.",
            "Open a workflow to approve its plan, resolve failures or review the result.",
            "Use Ctrl/Cmd+K to search actions, tools, workflows, docs and assets.",
        ]),
        Tab::Workflows => Steps(&[
            "Workflows that need attention appear first. Filter the list to see active runs or finished tasks.",
            "Open a workflow to review the plan and inspect task dependencies.",
            "Retry failed tasks keeps completed steps and restarts failed tasks and their blocked dependents.",
        ]),
        Tab::Activity => Steps(&[
            "Check service status and open an agent to inspect its transcript.",
            "Filter events or click a row to read the full message. Turn off Follow to inspect earlier events.",
        ]),
        Tab::Tools => Steps(&[
            "Use the discipline filters to narrow the catalog. All restores every group.",
            "Click a group to expand it. Open a tool and choose Pin for quick access in the sidebar.",
        ]),
        Tab::Blueprint => Steps(&[
            "Start a request from Home and open a workflow to review its plan.",
            "Review the scope, risks and tests before you approve. Add a constraint to request a revision.",
            "Show dependencies to inspect the task graph or select an agent for its transcript.",
            "Review the changes before merging into your project.",
        ]),
        Tab::Backlog => Steps(&[
            "Queue requests here (features, assets, bugs or quick tweaks) or Plan backlog from GDD.",
            "Turn on Autopilot to work through the queue; auto-approve rules are in Settings.",
            "Agents can add items too (labelled with their role); nothing runs until autopilot or you start it.",
        ]),
        Tab::Pitches => Steps(&[
            "Ideation pitches appear here with scope and asset-cost estimates.",
            "Promote a pitch to a feature to hand it to the Orchestrator.",
            "GitHub issues with the studio label show up here when GitHub sync is on (Ship tab).",
        ]),
        Tab::DesignDoc => Steps(&[
            "Docs/GDD.md is shown by section; blueprints link the sections they implement.",
            "Merged features mark their sections 'possibly stale'.",
            "Check consistency compares the doc with the code and proposes doc patches or backlog tasks.",
        ]),
        Tab::Knowledge => Steps(&[
            "Decisions are recorded automatically on approvals, rejections and merges.",
            "Search across decisions, conventions, commits and comments; Ask answers 'why is X like this?' with citations.",
            "Type 'remember: …' in the prompt box to add a decision yourself.",
        ]),
        Tab::Chat => Steps(&[
            "Ask questions about the project (read-only) or request an Edit (runs as a Quick Edit you review).",
            "The same conversations appear in Unity: Window → Studio → Agent Studio → Chat.",
            "Attach the Unity selection or Console errors for context.",
        ]),
        Tab::Jam => Steps(&[
            "Enter the theme and hours — the studio plans must-haves and nice-to-haves into the backlog.",
            "The countdown banner tracks milestones; the scope cutter proposes cuts when you fall behind.",
            "Submit opens the Ship tab — publishing always needs your click.",
        ]),
        Tab::Narrative => Steps(&[
            "Write ink scripts under Assets/_Project/Narrative; Check flags dead ends and unreachable knots.",
            "Add line ids, then generate voice lines (cost shown first) and sync subtitles.",
            "The Lip-sync section builds mouth-shape tracks for each voice line.",
        ]),
        Tab::Progression => Steps(&[
            "Describe areas, gates, items, abilities and quests in Design/progression.toml.",
            "Check finds unreachable content, soft-locks and circular requirements.",
            "The critical path and ability-gate order help plan level design.",
        ]),
        Tab::UiFlow => Steps(&[
            "Add screens and connect them with buttons, back, input actions or events.",
            "Drag elements on the wireframe grid (or turn a sketch into a wireframe).",
            "Build generates UI Toolkit screens, controllers and the navigation router.",
        ]),
        Tab::Tutorial => Steps(&[
            "Scan finds your Input System actions and the code that uses them.",
            "Generate a step plan, edit it, then Build to install the tutorial runner.",
            "Test with AI plays it as a new player and shows a per-step funnel.",
        ]),
        Tab::Balance => Steps(&[
            "Open a ScriptableObject type as a sortable grid and edit values like a spreadsheet.",
            "Simulate XP curves, economies and drop tables from Design/balance/*.toml.",
            "Percentile bands show how different players experience the numbers.",
        ]),
        Tab::Items => Steps(&[
            "Define items, recipes, loot tables and vendors in Design/items/*.toml.",
            "Check finds unobtainable items, crafting loops and price arbitrage; simulate drops live.",
            "Build creates the ScriptableObjects; install the inventory kit for a ready-made screen.",
        ]),
        Tab::Abilities => Steps(&[
            "Define abilities and weapons with costs, cooldowns and effects.",
            "Compare DPS and time-to-kill against enemy archetypes; outliers are flagged.",
            "Build writes the ability assets for the abilities starter kit.",
        ]),
        Tab::Difficulty => Steps(&[
            "Pick a target experience and edit the difficulty curves.",
            "Simulate on recorded playtests, or Fit to find settings that keep players in the target band.",
            "Apply to Unity writes the DifficultyProfile asset.",
        ]),
        Tab::Checkpoints => Steps(&[
            "Every agent turn makes a checkpoint of its worktree.",
            "Rewind a task to an earlier checkpoint if an agent went the wrong way.",
        ]),
        Tab::CodeHealth => Steps(&[
            "Run a scan for per-frame allocations, lookups in Update, cycles and oversized classes.",
            "Unused scripts and assets can be moved to _Unused/ (with their .meta) after you confirm.",
            "The merge gate only reports problems a feature introduces.",
        ]),
        Tab::Architecture => Steps(&[
            "Pick a preset or Suggest rules from the current code.",
            "Click links in the layer diagram to allow, restrict to events, or forbid them.",
            "Violations a feature introduces warn or block at merge, depending on the mode.",
        ]),
        Tab::Coverage => Steps(&[
            "See which types and folders have tests (static references) and, optionally, measured line coverage.",
            "The riskiest untested code is ranked by complexity and recent churn.",
            "Pick types and Generate tests to queue a QA task.",
        ]),
        Tab::Upgrades => Steps(&[
            "Upgrade Unity in an isolated worktree: the API updater runs, then an agent fixes what's left.",
            "Check for package updates; safe ones can be bundled into one reviewable feature.",
            "Review changes before applying — nothing touches your project until then.",
        ]),
        Tab::Tweak => Steps(&[
            "Mark fields [Tweakable] and open Play Mode — sliders appear here live.",
            "When Play Mode ends, choose which changes to keep; nothing is saved silently.",
            "Save presets and A/B them; the Feel section tunes the feel kit.",
        ]),
        Tab::FeelTuner => Steps(&[
            "Describe movement in designer terms: jump height, time to apex, coyote time, acceleration.",
            "The arc preview shows the result against presets like Snappy or Floaty.",
            "Apply to Unity writes the CharacterFeel asset the starter controllers read.",
        ]),
        Tab::Review => Steps(&[
            "Assets the agents made wait here (the Tier-2 gate) with previews and automated checks.",
            "Accept imports them into the project; Reject or Send back with feedback.",
            "Bulk acceptance covers passing submissions awaiting their first decision.",
        ]),
        Tab::Forge => Steps(&[
            "Pick what to make (character, prop, sprite, sound…) and describe it.",
            "Image → 3D and External models (Sketchfab, Poly Pizza, Fab files) are here too, with licences tracked.",
            "Everything goes through the Review queue before it reaches your project.",
        ]),
        Tab::Materials => Steps(&[
            "Describe a material — normal, roughness and AO maps are derived from the albedo.",
            "Tweak the sliders and check the lit sphere preview, then Save or Create in Unity.",
            "Upscale & clean up improves textures locally; the library finds duplicates.",
        ]),
        Tab::Vfx => Steps(&[
            "Start from a preset (explosion, smoke, magic burst…) and adjust the sliders.",
            "The budget meter warns about mobile and desktop costs.",
            "Build creates the particle prefab; Preview renders frames from Unity.",
        ]),
        Tab::Animator => Steps(&[
            "Write states, blend trees and transitions in a readable spec, or import a controller.",
            "Findings flag unreachable states and bad conditions.",
            "Build updates the Animator Controller in place; Set up rig adds IK and look-at.",
        ]),
        Tab::Anim2d => Steps(&[
            "Generate frames for an action from a base sprite (cost shown first).",
            "Check timing with onion skin, then Pack & import into a spritesheet with clips.",
            "Rig builds a cut-out rig; skeletal weights need Unity's Skinning Editor.",
        ]),
        Tab::Cutscenes => Steps(&[
            "Write a shot list: camera preset, subject, duration, dialogue lines.",
            "Optionally generate storyboard frames, then Build in Unity (Timeline + Cinemachine).",
            "The contact sheet shows the result without entering Play Mode.",
        ]),
        Tab::PhysicsFx => Steps(&[
            "Ragdoll: build a ragdoll on a Humanoid character in one click.",
            "Cloth: pick a preset (cape, flag, skirt, hair) and the colliders are placed for you.",
            "Destruction: fracture a mesh in Blender and get an intact + broken prefab pair.",
        ]),
        Tab::SceneDressing => Steps(&[
            "Pick a theme and a room, then Probe to read walls, doors and surfaces.",
            "Plan places props from your library while keeping walkways clear.",
            "Apply adds them as one Undo step; Remove takes them out again.",
        ]),
        Tab::Music => Steps(&[
            "Create a project from a template, then import or generate stems per layer.",
            "Drag the intensity slider to hear the mix; edit states and transitions in the graph.",
            "Analyze checks tempo, loops and alignment; Build into Unity creates the music assets.",
        ]),
        Tab::SurfaceAudio => Steps(&[
            "Check the surface × event matrix (footsteps, landings, impacts) for missing sounds.",
            "Generate free procedural takes, or ask the audio agent for paid ones.",
            "Build writes the SurfaceAudioMap; reverb zones come from your level layout.",
        ]),
        Tab::Levels => Steps(&[
            "Choose a generator (rooms, caves, WFC dungeon, 3D graybox), size and pacing.",
            "Regenerate with new seeds until it feels right; reachability is checked for you.",
            "Build turns it into a blockout scene in Unity.",
        ]),
        Tab::SketchLevel => Steps(&[
            "Paint walls, floors, doors, spawns and goals on the grid — or import a photo of a drawing.",
            "Validate checks reachability and pacing.",
            "Build in Unity, then ask an agent to decorate it.",
        ]),
        Tab::Terrain => Steps(&[
            "Pick a preset and tune noise, erosion and biomes — the preview updates live.",
            "Assign ground textures (Find CC0 texture downloads them on click).",
            "Build creates the Terrain with trees, grass and props.",
        ]),
        Tab::Lighting => Steps(&[
            "Choose a mood preset and adjust sun, ambient, fog and post-processing.",
            "Apply shows before/after renders with an exposure check; Restore undoes it.",
            "Place probes and Bake with a progress bar.",
        ]),
        Tab::Environment => Steps(&[
            "Edit the 24-hour timeline: sun, ambient and sky per time of day.",
            "Add weather states and how they transition; set up water.",
            "Build into Unity, then preview time and weather live in Play Mode.",
        ]),
        Tab::Vehicles => Steps(&[
            "Pick a preset (arcade, drift, kart…) and tune the profile.",
            "Derived numbers show top speed and 0–100 before you test.",
            "Apply to Unity, and build a test track to drive on.",
        ]),
        Tab::Cameras => Steps(&[
            "Create a camera set with one rig per gameplay state (explore, combat, aim…).",
            "Start from a preset and tune distance, damping and dead zones.",
            "Build in Unity, then tune live in Play Mode.",
        ]),
        Tab::EnemyAi => Steps(&[
            "Start from a template tree (melee, ranged, coward) and edit nodes in the inspector.",
            "Findings flag unknown actions, missing keys and loops that never end.",
            "Build in Unity, then Watch an enemy to see its tree light up live.",
        ]),
        Tab::Playtests => Steps(&[
            "Record a playtest from here or Unity's Agent Studio window.",
            "Make regression test turns a recording into a QA task.",
            "Playtest with AI lets the QA agent play and file bugs; Replay all checks every recording.",
        ]),
        Tab::Heatmaps => Steps(&[
            "Capture a top-down map of a level.",
            "Pick a layer (time spent, deaths, events) and filter sessions.",
            "Hot spots are listed with world coordinates; export the PNG to share.",
        ]),
        Tab::Golden => Steps(&[
            "Set up views in Tests/Golden/golden.toml (generated from your build scenes).",
            "Features that touch visuals are captured and compared at merge.",
            "Accept a new baseline only when the change is intended.",
        ]),
        Tab::Soak => Steps(&[
            "Pick a mode (random input, replay loop, AI laps, player build) and a duration.",
            "Live charts show memory, objects and frame time.",
            "Leaks, drift and crashes become findings and backlog bugs.",
        ]),
        Tab::Crashes => Steps(&[
            "Drop player logs or crash folders here, or scan this machine.",
            "Crashes are grouped by stack and linked to the build that produced them.",
            "Create bug sends one to the backlog with the stack and owner.",
        ]),
        Tab::Performance => Steps(&[
            "Frame-time and build-size history per scene and target, with regression alerts.",
            "Perf fixer audits the open scene, applies safe fixes and keeps only the ones that help.",
            "The Size section breaks builds down and fixes import settings.",
        ]),
        Tab::Accessibility => Steps(&[
            "Run the audit for colour-blind previews, contrast, flashing and input checks.",
            "Missing subtitles and rebinding screens are flagged with fixes.",
            "The report lands in Docs/ACCESSIBILITY.md.",
        ]),
        Tab::Devices => Steps(&[
            "Plug in an Android phone with USB debugging and Build & Run.",
            "Logcat is filtered to your game; crashes are saved for the Crashes tab.",
            "On a Mac, iPhones build through Xcode after you confirm.",
        ]),
        Tab::Release => Steps(&[
            "The go/no-go checklist rolls up tests, golden, soak, perf, licences and more.",
            "Bump the version and draft the notes, then create the release branch and tag (local).",
            "Build all targets, then publish from the Ship tab when you're ready.",
        ]),
        Tab::Ship => Steps(&[
            "Pick a build target and check which Unity modules are installed.",
            "Preview WebGL builds locally (127.0.0.1 only).",
            "Publishing to itch.io or Steam shows a dry run first and needs your confirmation.",
        ]),
        Tab::StoreKit => Steps(&[
            "Capture a trailer from a replay; the studio cuts highlight reels and GIFs.",
            "Generate Steam and itch.io image sizes with smart crops.",
            "Everything is written to Marketing/<date>/.",
        ]),
        Tab::GameCi => Steps(&[
            "Preview GitHub Actions workflows for your game (GameCI), with pinned actions.",
            "Write & commit adds them to your repo; you push yourself.",
            "Set secret… opens gh's own prompt — secret values never pass through the studio.",
        ]),
        Tab::Licenses => Steps(&[
            "The audit lists every third-party package, asset, font and generated file with its licence.",
            "Issues flag GPL, non-commercial or unknown licences.",
            "Write files creates LICENSES.md, CREDITS.md and the in-game credits data.",
        ]),
        Tab::Devlog => Steps(&[
            "Draft a devlog from this week's merged features, fixes and media.",
            "Edit the text and pick GIFs or screenshots.",
            "Copy as Markdown, Steam or itch.io format — posting is up to you.",
        ]),
        Tab::Localization => Steps(&[
            "Pick locales and translate missing strings; review each translation before it's used.",
            "Voice dubbing creates localized voice lines (cost shown first).",
            "Localization QA renders every screen in every language and flags overflow and missing glyphs.",
        ]),
        Tab::Workspace => Steps(&[
            "Switch between your game projects; background projects can keep running or pause.",
            "Promote accepted assets to the shared library and import them into other projects.",
            "Share kits and plugins across projects on this machine.",
        ]),
        Tab::Usage => Steps(&[
            "Token usage per feature, role and task, plus your rate-limit windows.",
            "Set budget caps per feature, per day and per autopilot run.",
            "When a cap is hit, agents pause and a banner offers Raise / Resume.",
        ]),
        Tab::AgentReview => Steps(&[
            "See how each agent role performs: success rate, retries and gate failures.",
            "Failure patterns and routing advice suggest cheaper or stronger models.",
            "Proposals edit AGENT.md instructions only when you accept them.",
        ]),
        Tab::Settings => Steps(&[
            "Models per role, local models, budgets, voice, plugins, runners and updates live here.",
            "Settings are per machine; project overrides go in .gamedev-agent/project.toml.",
        ]),
        Tab::Setup => Steps(&[
            "Follow the checklist: Codex sign-in, Unity, git/LFS and optional tools.",
            "Run Doctor to self-test everything and copy a redacted report.",
            "Create a New Game Project or install starter and system kits here.",
        ]),
        Tab::Toolchain => Steps(&[
            "Install or locate the tools the studio uses.",
            "Store API keys (OpenAI, ElevenLabs, Tripo…) in your OS keychain — never in project files.",
        ]),
        Tab::Lane(_) => Guide::None,
    }
}

// ------------------------------------------------------------------ what's new

/// The studio's own changelog, compiled in.
const CHANGELOG_MD: &str = include_str!("../../../../CHANGELOG.md");

/// Bullet lines of the changelog section for `version` (falls back to "Unreleased").
pub fn whats_new(changelog: &str, version: &str) -> Vec<String> {
    let mut section: Option<Vec<String>> = None;
    let mut fallback: Option<Vec<String>> = None;
    let mut cur: Option<(bool, Vec<String>)> = None;
    let flush = |cur: &mut Option<(bool, Vec<String>)>, section: &mut Option<Vec<String>>, fallback: &mut Option<Vec<String>>, is_unrel: bool| {
        if let Some((is_ver, lines)) = cur.take() {
            if is_ver && section.is_none() {
                *section = Some(lines);
            } else if is_unrel && fallback.is_none() {
                *fallback = Some(lines);
            }
        }
    };
    let mut cur_unrel = false;
    for line in changelog.lines() {
        if let Some(h) = line.strip_prefix("## ") {
            flush(&mut cur, &mut section, &mut fallback, cur_unrel);
            let h = h.trim();
            cur_unrel = h.to_ascii_lowercase().starts_with("[unreleased]");
            cur = Some((h.starts_with(&format!("[{version}]")), vec![]));
        } else if let Some((_, lines)) = cur.as_mut() {
            if let Some(b) = line.strip_prefix("- ") {
                lines.push(b.trim().to_owned());
            }
        }
    }
    flush(&mut cur, &mut section, &mut fallback, cur_unrel);
    section.or(fallback).unwrap_or_default()
}

/// Show "What's new": the user has used an older version before (first runs skip it).
pub fn show_whats_new(last_seen: &str, current: &str) -> bool {
    !last_seen.is_empty() && last_seen != current
}

// ------------------------------------------------------------------ app side

impl StudioApp {
    pub(super) fn wizard_ctx(&self) -> WizardCtx {
        let signed_in = matches!(self.backend.codex.lock().unwrap().account, Some(studio_core::codex::protocol::AccountState::ChatGpt { .. }) | Some(studio_core::codex::protocol::AccountState::ApiKey) | Some(studio_core::codex::protocol::AccountState::Other(_)));
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        let run = self.doctor.run.lock().unwrap().clone();
        let failures = run.results.iter().filter(|c| matches!(c.status, studio_core::doctor::Status::Fail)).count();
        // where starter kits install (studio-templates `STARTER_INSTALL_DIR`)
        let kit_installed = root.as_ref().is_some_and(|r| {
            std::fs::read_dir(r.join("Assets/_Project/Scripts/Starter")).map(|rd| rd.flatten().any(|e| e.path().is_dir())).unwrap_or(false)
        });
        WizardCtx { signed_in, project_open: root.is_some(), doctor_ran: run.finished_ms.is_some(), doctor_failures: failures, kit_installed, sample_sent: self.onboarding.sample_sent }
    }

    pub(super) fn open_wizard(&mut self) {
        let ctx = self.wizard_ctx();
        self.onboarding.step = Some(resume_step(&self.nav.prefs.onboarding.step, &ctx));
        self.onboarding.open = true;
    }

    fn wizard_goto(&mut self, s: Step) {
        self.onboarding.step = Some(s);
        self.nav.prefs.onboarding.step = s.id().to_owned();
        if s == Step::Done {
            self.nav.prefs.onboarding.completed = true;
        }
        self.save_ui_prefs();
    }

    pub(super) fn wizard_overlay(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let step = self.onboarding.step.unwrap_or(Step::Welcome);
        let ctx = self.wizard_ctx();
        let done = step_done(step, &ctx);
        let codex = self.backend.codex.lock().unwrap().clone();
        let progress = div().flex().gap_1().children(Step::ALL.iter().filter(|s| **s != Step::Done).map(|s| {
            let c = if *s == step { ACCENT } else if step_done(*s, &ctx) { OK } else { BORDER };
            div().h(px(4.)).flex_1().rounded_sm().bg(rgb(c))
        }));
        let body: gpui::AnyElement = match step {
            Step::Welcome => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_sm().text_color(rgb(TEXT)).child("A team of AI agents builds your Unity game with you — and you approve every step."))
                .child(div().text_xs().text_color(rgb(MUTED)).child("Sign in to Codex, open a project and choose local-first or cloud sync in Setup. Pair your iPhone with the same name. You can leave at any time and resume from Home."))
                .into_any_element(),
            Step::SignIn => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_xs().text_color(rgb(MUTED)).child("The agents run on Codex. Sign in with your ChatGPT account (a browser window opens)."))
                .child(if done {
                    chip("✓ Signed in", OK).into_any_element()
                } else {
                    primary("wiz-signin", if codex.signing_in { "Waiting for browser…" } else { "Sign in with ChatGPT" }, OK)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.backend.codex_sign_in();
                            cx.notify();
                        }))
                        .into_any_element()
                })
                .child(button("wiz-recheck", "Check again", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.backend.refresh_codex();
                    cx.notify();
                })))
                .into_any_element(),
            Step::Project => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_xs().text_color(rgb(MUTED)).child("Drop a Unity project folder here or open Setup to browse and create projects. You can choose a starter kit for a playable sample."))
                .when(done, |d| d.child(button("wiz-sync", "Set up cloud and iPhone sync", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                    this.onboarding.open = false;
                    this.go_tab(Tab::Setup);
                    cx.notify();
                }))))
                .child(if done {
                    chip(format!("✓ {}", self.backend.studio().map(|s| s.paths.root.display().to_string()).unwrap_or_default()), OK).into_any_element()
                } else {
                    div()
                        .flex()
                        .gap_1()
                        .child(primary("wiz-newproj", "Open or create a project", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                            this.onboarding.open = false;
                            this.go_tab(Tab::Setup);
                            cx.notify();
                        })))
                        .into_any_element()
                })
                .into_any_element(),
            Step::Doctor => {
                let run = self.doctor.run.lock().unwrap().clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(div().text_xs().text_color(rgb(MUTED)).child("Doctor checks Codex, the studio MCP server, Unity and the bridge, Blender, git/LFS, GPU and disk."))
                    .child(if run.running {
                        chip("Running…", ACCENT).into_any_element()
                    } else if ctx.doctor_ran {
                        chip(if ctx.doctor_failures == 0 { "✓ All checks passed".to_owned() } else { format!("{} check(s) failed — see Setup → Doctor for fixes", ctx.doctor_failures) }, if ctx.doctor_failures == 0 { OK } else { WARN }).into_any_element()
                    } else {
                        primary("wiz-doctor", "Run Doctor", ACCENT)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.run_doctor();
                                cx.notify();
                            }))
                            .into_any_element()
                    })
                    .into_any_element()
            }
            Step::StarterKit => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_xs().text_color(rgb(MUTED)).child("Starter kits are tested C# you own — controllers, save system, menus — so agents build on them instead of writing boilerplate. Install one from Setup → Starter kits."))
                .child(if done {
                    chip("✓ A starter kit is installed", OK).into_any_element()
                } else {
                    button("wiz-kits", "Open starter kits", ACCENT)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.onboarding.open = false;
                            this.go_tab(Tab::Setup);
                            cx.notify();
                        }))
                        .into_any_element()
                })
                .into_any_element(),
            Step::Sample => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_xs().text_color(rgb(MUTED)).child("Send a small first feature to see the flow: the Orchestrator drafts a blueprint, you approve it, agents build it in their own worktrees, and you review before anything reaches your project."))
                .child(div().p_2().rounded_md().bg(rgb(BG)).text_xs().text_color(rgb(TEXT)).child(SAMPLE_PROMPT))
                .child(if self.onboarding.sample_sent {
                    chip("✓ Sent — open Workflows", OK).into_any_element()
                } else {
                    primary("wiz-sample", "Send this feature", OK)
                        .on_click(cx.listener(|this, _, _, cx| {
                            if this.backend.studio().is_none() {
                                this.backend.log(Level::Warn, "tour", "open a project first");
                                return;
                            }
                            this.onboarding.sample_sent = true;
                            this.submit_prompt(SAMPLE_PROMPT.to_owned(), cx);
                            cx.notify();
                        }))
                        .into_any_element()
                })
                .into_any_element(),
            Step::Done => div()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_sm().text_color(rgb(TEXT)).child("Home shows what needs you and what to do next."))
                .child(div().text_xs().text_color(rgb(MUTED)).child("Choose How to use for a short guide. Ctrl/Cmd+K searches everything."))
                .into_any_element(),
        };
        let can_next = can_advance(step, &ctx);
        div()
            .absolute()
            .top_0()
            .left_0()
            .right_0()
            .bottom_0()
            .flex()
            .items_center()
            .justify_center()
            .bg(gpui::rgba(0x00000099))
            .child(
                div()
                    .id("wizard")
                    .w(px(540_f32.min(self.nav.window_width - 32.)))
                    .max_h(px((self.nav.window_height - 32.).max(120.))).overflow_y_scroll()
                    .p_4()
                    .rounded_lg()
                    .bg(rgb(PANEL2))
                    .border_1()
                    .border_color(rgb(ACCENT))
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(progress)
                    .child(div().text_lg().font_weight(gpui::FontWeight::BOLD).text_color(rgb(TEXT)).child(step.title()))
                    .child(body)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .when(step != Step::Welcome && step != Step::Done, |d| {
                                d.child(button("wiz-back", "← Back", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                    this.wizard_goto(step.prev());
                                    cx.notify();
                                })))
                            })
                            .child(div().flex_1())
                            .when(step != Step::Done, |d| {
                                d.child(button("wiz-later", "Finish later", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                    this.onboarding.open = false;
                                    this.nav.prefs.onboarding.step = step.id().to_owned();
                                    this.save_ui_prefs();
                                    cx.notify();
                                })))
                                .child(button("wiz-skip", "Skip tour", MUTED).on_click(cx.listener(|this, _, _, cx| {
                                    this.onboarding.open = false;
                                    this.nav.prefs.onboarding.skipped = true;
                                    this.save_ui_prefs();
                                    cx.notify();
                                })))
                            })
                            .child(if step == Step::Done {
                                primary("wiz-finish", "Go to Home", OK)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.onboarding.open = false;
                                        this.wizard_goto(Step::Done);
                                        this.go_tab(Tab::Home);
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            } else if can_next {
                                primary("wiz-next", if step.optional() && !done { "Skip this step →" } else { "Next →" }, ACCENT)
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.wizard_goto(step.next());
                                        cx.notify();
                                    }))
                                    .into_any_element()
                            } else {
                                chip("Finish this step to continue", MUTED).into_any_element()
                            }),
                    ),
            )
    }

    /// The "?" walkthrough for the current tab (under the tab header).
    pub(super) fn guide_panel(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.nav.guide_open {
            return None;
        }
        let Guide::Steps(steps) = guide(self.tab) else { return None };
        Some(
            div()
                .p_2()
                .rounded_md()
                .bg(rgb(PANEL2))
                .border_1()
                .border_color(rgb(ACCENT))
                .flex()
                .flex_col()
                .gap_1()
                .child(div().flex().items_center().child(section("HOW THIS TAB WORKS")).child(div().flex_1()).child(button("guide-close", "Close", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.nav.guide_open = false;
                    cx.notify();
                }))))
                .children(steps.iter().enumerate().map(|(i, s)| {
                    div()
                        .flex()
                        .gap_2()
                        .child(div().w(px(18.)).flex_none().text_xs().text_color(rgb(ACCENT)).child(format!("{}.", i + 1)))
                        .child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(*s))
                })),
        )
    }

    /// "What's new" after an update (dismiss records the version as seen).
    pub(super) fn whats_new_panel(&mut self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        if !self.onboarding.whats_new {
            return None;
        }
        let version = env!("CARGO_PKG_VERSION");
        let items = whats_new(CHANGELOG_MD, version);
        Some(
            div()
                .id("whats-new")
                .absolute()
                .top(px(48.))
                .right(px(16.))
                .w(px(420.))
                .max_h(px(520.))
                .overflow_y_scroll()
                .p_3()
                .rounded_lg()
                .bg(rgb(PANEL2))
                .border_1()
                .border_color(rgb(OK))
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_sm().font_weight(gpui::FontWeight::BOLD).text_color(rgb(TEXT)).child(format!("What's new in {version}")))
                .children(items.into_iter().take(14).map(|b| div().flex().gap_2().child(div().text_xs().text_color(rgb(OK)).child("•")).child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(b.replace("**", "")))))
                .child(div().flex().justify_end().child(primary("wn-ok", "Got it", OK).on_click(cx.listener(move |this, _, _, cx| {
                    this.onboarding.whats_new = false;
                    this.nav.prefs.last_seen_version = version.to_owned();
                    this.save_ui_prefs();
                    cx.notify();
                })))),
        )
    }
}

/// Every tab (by id) with its guide length.
#[cfg(test)]
pub fn guide_lengths() -> Vec<(&'static str, usize)> {
    super::nav::ALL
        .iter()
        .map(|t| {
            let n = match guide(*t) {
                Guide::Steps(s) => s.len(),
                Guide::None => 0,
            };
            (super::nav::meta(*t).id, n)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use super::super::nav;
    use studio_core::config::UiPrefs;

    #[test]
    fn steps_round_trip_and_walk() {
        for s in Step::ALL {
            assert_eq!(Step::parse(s.id()), s);
        }
        assert_eq!(Step::parse("bogus"), Step::Welcome);
        assert_eq!(Step::Welcome.prev(), Step::Welcome);
        assert_eq!(Step::Done.next(), Step::Done);
        assert_eq!(Step::Project.next(), Step::Doctor);
        assert!(Step::StarterKit.optional() && Step::Sample.optional() && !Step::Project.optional());
    }

    #[test]
    fn required_steps_gate_next_and_resume_never_skips_them() {
        let mut c = WizardCtx::default();
        assert!(!can_advance(Step::SignIn, &c));
        assert!(can_advance(Step::StarterKit, &c), "optional steps can be skipped");
        assert!(!can_advance(Step::Doctor, &c), "Doctor must have run");
        c.doctor_ran = true;
        c.doctor_failures = 2;
        assert!(can_advance(Step::Doctor, &c) && !step_done(Step::Doctor, &c), "failures are shown, not blocking");
        // saved at "sample" but not signed in → resume at sign-in
        assert_eq!(resume_step("sample", &c), Step::SignIn);
        c.signed_in = true;
        assert_eq!(resume_step("sample", &c), Step::Project);
        c.project_open = true;
        assert_eq!(resume_step("sample", &c), Step::Sample);
        assert_eq!(resume_step("", &c), Step::Welcome);
    }

    #[test]
    fn wizard_shows_only_for_new_machines() {
        let p = UiPrefs::default();
        assert!(auto_show(&p, false));
        assert!(!auto_show(&p, true), "existing users are not interrupted");
        let mut s = UiPrefs::default();
        s.onboarding.skipped = true;
        assert!(!auto_show(&s, false));
        let mut d = UiPrefs::default();
        d.onboarding.completed = true;
        assert!(!auto_show(&d, false));
    }

    #[test]
    fn every_tab_has_a_short_guide_or_an_explicit_none() {
        for (id, n) in guide_lengths() {
            assert!((2..=5).contains(&n), "{id}: guides have 2–5 steps (got {n})");
        }
        assert_eq!(guide(Tab::Lane(studio_core::Role::QaTelemetry)), Guide::None);
        for t in nav::ALL {
            if let Guide::Steps(s) = guide(*t) {
                for line in s {
                    assert!(line.len() < 180, "{}: keep guide steps short: {line}", nav::meta(*t).id);
                    assert!(line.ends_with('.') || line.ends_with(')'), "{}: full sentences: {line}", nav::meta(*t).id);
                }
            }
        }
    }

    #[test]
    fn whats_new_reads_the_version_section() {
        let md = "# Changelog\n\n## [Unreleased]\n- next thing\n\n## [0.2.0] - 2027-01-01\n- **Big** feature\n- fix\n\n## [0.1.0]\n- first\n";
        assert_eq!(whats_new(md, "0.2.0"), vec!["**Big** feature", "fix"]);
        assert_eq!(whats_new(md, "0.1.0"), vec!["first"]);
        assert_eq!(whats_new(md, "9.9.9"), vec!["next thing"], "falls back to Unreleased");
        assert!(!whats_new(CHANGELOG_MD, env!("CARGO_PKG_VERSION")).is_empty(), "the shipped changelog covers this version");
        assert!(show_whats_new("0.1.0", "0.2.0"));
        assert!(!show_whats_new("", "0.2.0"), "first run");
        assert!(!show_whats_new("0.2.0", "0.2.0"));
    }
}
