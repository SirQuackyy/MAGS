//! Read-only preflight for the managed Studio tools. A grant is not a
//! successful call. Never probe a provider, inspect a key or start a worker.
use serde_json::Value;
use std::sync::LazyLock;
use studio_core::{
    agent_jobs::JobKind, ai_playtest, codex::agent::studio_mcp_env_vars, guard::WriteGuard,
    roles::ALL_ROLES, Role,
};

#[cfg(test)]
mod tests;

#[derive(Default, Clone, Copy)]
pub(super) struct Facts {
    pub project: bool,
    pub attached: bool,
    pub screenshot: bool,
    pub batch: bool,
    pub eval_cli: bool,
    pub library_online: bool,
    pub qa_playtest: bool,
    pub paused: bool,
    pub auto_accept: bool,
    pub setup: Option<bool>,
    pub blender: Option<bool>,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Need {
    Project,
    Unity,
    Attached,
    OptionalUnity,
    Library,
    Blender,
    Queue,
    Staging,
    Review,
    Plan,
    Proposal,
    External,
    Workflow,
    OpenAI,
    ElevenLabs,
    Tripo,
    Unknown,
}

impl Need {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Project => "Project context and role file rules",
            Self::Unity => "Unity bridge for the assigned worktree",
            Self::Attached => "Matching Unity Editor open with AgentBridge",
            Self::OptionalUnity => "Local files or Unity, depending on the operation",
            Self::Library => "Configured asset sources and license checks",
            Self::Blender => "Local Blender installation and render queue",
            Self::Queue => "Blender MCP add-on and exclusive queue",
            Self::Staging => "Feature context and role-owned staging folder",
            Self::Review => "Staged file, asset checks and Tier 2 review",
            Self::Plan => "Plan only. Publishing and CI changes stay manual.",
            Self::Proposal => "Proposed baseline only. Acceptance stays with the reviewer.",
            Self::External => "Provider or licensed local input. Check the selected source.",
            Self::Workflow => "Studio queue and workflow policy",
            Self::OpenAI => "OpenAI Images access and a reviewed cost limit",
            Self::ElevenLabs => "ElevenLabs access. Check usage before generation.",
            Self::Tripo => "Tripo access and a reviewed generation budget",
            Self::Unknown => "Unrecognized tool. Refresh the installed inventory.",
        }
    }
}

// Enumerate all shipped IDs. New IDs fail closed and the sweep catches
// missing classifications. A selected action can narrow the requirements.
fn requirement(id: &str, args: &Value) -> Need {
    use Need::*;
    let action = args["action"].as_str().unwrap_or("");
    match id {
        "image_generate" | "material_generate" => OpenAI,
        "sprite_frames_generate" if action == "run" => OpenAI,
        "surface_audio_map" if action == "generate" && args["source"] == "elevenlabs" => ElevenLabs,
        "surface_audio_map" if action == "generate" => Staging,
        "audio_generate" | "voice_list" => ElevenLabs,
        "voice_dub" if action == "run" => ElevenLabs,
        "voice_lines_generate" if args["dryRun"] != true => ElevenLabs,
        "lipsync_generate" if args["alignment"] == "forced" && args["dryRun"] != true => ElevenLabs,
        "model_from_image" => Tripo,
        "extmodels_search" | "extmodels_import" => External,
        "asset_library_fetch" | "asset_library_search" => Library,
        "auto_rig" | "retarget" | "blender_batch" | "model_postprocess" | "fracture_mesh" => {
            Blender
        }
        "blender_queue_lock" => Queue,
        "submit_for_review" => Review,
        "golden_accept" => Proposal,
        "game_ci_preview" | "publish_plan" => Plan,
        "shared_library_import" | "material_from_textures" | "sfx_generate" => Staging,
        "studio_job" | "backlog" | "knowledge_remember" | "tests_generate" => Workflow,
        "unity_input_record" if action == "list" => Project,
        "ui_screen_generate" if args["previewOnly"] == true => Project,
        "cutscene_build" | "cutscene_preview" | "camera_rig_preview" | "camera_rig_live"
        | "camera_rig_build" | "unity_input_record" | "unity_play_session" | "unity_play_step"
        | "tweak_list" | "tweak_set" => Attached,
        "difficulty_profile" if action == "apply" => Unity,
        "material_library" if matches!(action, "apply" | "create") => Unity,
        "l10n_visual_qa" if action == "run" => Unity,
        "ai_tree_build"
        | "ai_debug"
        | "animator_build"
        | "animator_inspect"
        | "cloth_setup"
        | "data_table"
        | "destructible_build"
        | "dressing_apply"
        | "dressing_probe"
        | "environment_build"
        | "environment_live"
        | "feel_apply"
        | "golden_capture"
        | "import_fix"
        | "input_rebind_ui_create"
        | "items_build"
        | "lighting_apply"
        | "lighting_bake"
        | "lighting_probes"
        | "lighting_snapshot"
        | "lipsync_bake"
        | "music_build"
        | "perf_verify"
        | "prop_scatter"
        | "ragdoll_build"
        | "reverb_zones_build"
        | "rig_setup"
        | "shader_preview"
        | "spritesheet_import"
        | "surface_audio_build"
        | "terrain_build"
        | "unity_blockout"
        | "unity_compile"
        | "unity_console"
        | "unity_create_animator"
        | "unity_create_asset"
        | "unity_create_material"
        | "unity_import_settings"
        | "unity_import_unitypackage"
        | "unity_input_replay"
        | "unity_level_build"
        | "unity_live_eval"
        | "unity_localization_tables"
        | "unity_multiplayer_scene"
        | "unity_package_add"
        | "unity_play_mode"
        | "unity_prefab_wire"
        | "unity_profiler_gate"
        | "unity_run_tests"
        | "unity_scene_graph"
        | "unity_screenshot"
        | "unity_setup_project"
        | "unity_sprite_animation"
        | "unity_sprite_slice"
        | "unity_starter_scene"
        | "unity_system_kit_hookup"
        | "vehicle_apply"
        | "vfx_build"
        | "vfx_preview" => Unity,
        "ability_build"
        | "accessibility_audit"
        | "doctor_quick"
        | "dressing_plan"
        | "feel_profile"
        | "lipsync_map"
        | "localization_string_extractor"
        | "material_library"
        | "perf_audit"
        | "perf_fix"
        | "playtest_heatmap"
        | "rig2d_setup"
        | "save_schema_snapshot"
        | "shader_check"
        | "shader_create"
        | "ui_screen_generate"
        | "vehicle_test_track"
        | "voice_dub"
        | "voice_dub_status" => OptionalUnity,
        "ability_balance"
        | "ability_design"
        | "agent_stats"
        | "ai_tree_check"
        | "animation_contact_sheet_renderer"
        | "animator_spec"
        | "architecture_check"
        | "architecture_rules"
        | "audio_batch_master"
        | "balance_simulate"
        | "build_size_report"
        | "camera_rig"
        | "code_health"
        | "coverage_gaps"
        | "coverage_map"
        | "crash_list"
        | "cutscene_script"
        | "dialogue_check"
        | "dialogue_lines"
        | "difficulty_fit"
        | "difficulty_profile"
        | "difficulty_simulate"
        | "environment_spec"
        | "game_context_snapshot"
        | "gdd_and_symbol_indexer"
        | "gdd_sections"
        | "golden_compare"
        | "items_design"
        | "items_icons"
        | "jam_status"
        | "knowledge_search"
        | "l10n_visual_qa"
        | "level_generate"
        | "level_sketch"
        | "license_audit"
        | "lighting_presets"
        | "lipsync_generate"
        | "loot_simulate"
        | "memory_append"
        | "mesh_budget_and_rig_auditor"
        | "music_analyze"
        | "music_fix"
        | "music_hooks"
        | "music_project"
        | "netcode_check"
        | "perf_history"
        | "playtest_list"
        | "progression_check"
        | "release_prepare"
        | "release_status"
        | "report_progress"
        | "save_migration_scaffold"
        | "scene_merge_status"
        | "shared_kit_install"
        | "shared_kits_list"
        | "shared_library_search"
        | "soak_report"
        | "sprite_frames_generate"
        | "sprite_tool"
        | "spritesheet_pack"
        | "steam_achievements"
        | "studio_status"
        | "style_bible_checker"
        | "surface_audio_map"
        | "system_kits_list"
        | "terrain_generate"
        | "texture_tileable"
        | "texture_upscale"
        | "tutorial_mechanics"
        | "ui_flow"
        | "ui_resolution_matrix_renderer"
        | "unity_starter_kit_install"
        | "usage_report"
        | "vehicle_profile"
        | "vfx_presets"
        | "voice_lines_generate"
        | "workspace_projects" => Project,
        _ => Unknown,
    }
}

// Probe only the static destination determined by the operation. Never
// resolve a user path or grant permission based on a successful preview.
static FILE_RULES: LazyLock<[WriteGuard; 8]> =
    LazyLock::new(|| ALL_ROLES.map(|r| WriteGuard::new(r, None)));

fn restriction(id: &str, role: Role, args: &Value, need: Need) -> Option<&'static str> {
    use Role::*;
    let action = args["action"].as_str().unwrap_or("");
    let path = match (id, action) {
        ("ability_design", "save") => Some("Design/abilities/example.toml"),
        ("camera_rig", "save" | "from_preset" | "keep_live") => Some("Design/cameras/example.toml"),
        ("ui_flow", "starter") if args["save"] == true => Some("Design/ui/flow.toml"),
        ("ui_flow", "set" | "set_screen" | "remove_screen" | "add_edge" | "remove_edge") => {
            Some("Design/ui/flow.toml")
        }
        ("items_design", "template" | "set" | "upsert") => Some("Design/items/example.toml"),
        ("difficulty_profile", "new" | "set") => Some("Design/difficulty/example.toml"),
        ("environment_spec", "save") => Some("Design/environment/example.toml"),
        ("vehicle_profile", "save") => Some("Design/vehicles/example.toml"),
        _ => None,
    };
    if let Some(path) = path {
        if !FILE_RULES
            .iter()
            .any(|g| g.role == role && g.check_rel(path).is_allowed())
        {
            return Some(
                "This role cannot write that design folder. Choose a read action or another role.",
            );
        }
    }
    match (id, action) {
        ("studio_job", _)
            if args["kind"].is_string()
                && !JobKind::parse(args["kind"].as_str()?)
                    .is_some_and(|kind| kind.roles().contains(&role)) =>
        {
            return Some("This role cannot queue the selected job. Check the job type.")
        }
        ("material_library", "apply" | "create") if !matches!(role, Modeling3d | UiDesign2d) => {
            return Some("This role can list, search and find duplicates only.")
        }
        ("data_table", "import") | ("difficulty_profile", "apply") if role != UnitySystems => {
            return Some("Only Unity Systems can perform the selected operation.")
        }
        ("surface_audio_map", "generate") if role != AudioSound => {
            return Some("Only Audio & Sound generates takes. Use Plan to inspect coverage.")
        }
        ("surface_audio_map", "save" | "default") if !matches!(role, AudioSound | UnitySystems) => {
            return Some("This role can only read, check coverage or plan surface audio.")
        }
        ("sprite_frames_generate", "new" | "save" | "run" | "reprocess")
            if !matches!(role, UiDesign2d | AnimationRigging) =>
        {
            return Some("This role can list, read or plan animation sets only.")
        }
        ("image_generate", _) => {
            let purpose = args["purpose"].as_str().unwrap_or("concept");
            if role == IdeationGeneralist && purpose != "concept" {
                return Some("Ideation generates concept art only.");
            }
            if role == Modeling3d && !matches!(purpose, "concept" | "texture") {
                return Some("3D Modeling generates concept art and textures only.");
            }
        }
        ("asset_library_fetch", _) => {
            let kind = args["type"].as_str().unwrap_or("any");
            if kind != "any"
                && !matches!(
                    (role, kind),
                    (Modeling3d, "model" | "texture" | "hdri" | "package")
                        | (AnimationRigging, "model" | "package")
                        | (UiDesign2d, "texture")
                        | (AudioSound, "audio")
                )
            {
                return Some("The selected asset type is outside this role’s staging scope.");
            }
        }
        _ => (),
    }
    let key = match need {
        Need::OpenAI => "OPENAI_API_KEY",
        Need::Tripo => "TRIPO_API_KEY",
        Need::ElevenLabs => "ELEVENLABS_API_KEY",
        _ => return None,
    };
    (!studio_mcp_env_vars(role).contains(&key))
        .then_some("The managed worker does not receive this provider’s credential for this role.")
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Status {
    Mismatch,
    NoGrant,
    Restricted,
    NoProject,
    Paused,
    Check,
    Conditional,
}
impl Status {
    pub(super) fn label(self) -> &'static str {
        match self {
            Self::Mismatch => "Inventory mismatch",
            Self::NoGrant => "No role grant",
            Self::Restricted => "Restricted",
            Self::NoProject => "No project",
            Self::Paused => "Paused",
            Self::Check => "Needs a check",
            Self::Conditional => "Role permitted",
        }
    }
}

/// Only existing, inert settings destinations. No capability toggles, setup
/// scans, external URLs or approval decisions belong on an access link.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum Help {
    Approvals,
    Runtime,
    Credentials,
    Usage,
    Library,
    Unity,
    Limits,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Report {
    pub grant: bool,
    pub need: Need,
    pub status: Status,
    pub reason: &'static str,
    pub help: Option<Help>,
}

impl Report {
    fn with_help(mut self, help: Help) -> Self {
        self.help = Some(help);
        self
    }
}

pub(super) fn inspect(id: &str, roles: &str, role: Role, args: &Value, facts: Facts) -> Report {
    use Status::*;
    let grant = role.may_call(id);
    let listed = roles.split_ascii_whitespace().any(|r| r == role.dir());
    let need = requirement(id, args);
    let result = |status, reason| Report {
        grant,
        need,
        status,
        reason,
        help: None,
    };
    if need == Need::Unknown || grant != listed {
        return result(
            Mismatch,
            "Built-in policy and the local inventory do not agree. Refresh the inventory.",
        );
    }
    if !grant {
        return result(
            NoGrant,
            "Choose a role marked +. A panel or draft cannot grant access.",
        );
    }
    if let Some(issue) = restriction(id, role, args, need) {
        return result(Restricted, issue);
    }
    if !facts.project {
        return result(
            NoProject,
            "Open a project to route work. You can still prepare inputs locally.",
        )
        .with_help(Help::Runtime);
    }
    if facts.paused {
        return result(
            Paused,
            "New agent turns are paused by a global budget or rate limit. Check Usage.",
        )
        .with_help(Help::Usage);
    }
    if role == Role::QaTelemetry && facts.qa_playtest && !ai_playtest::allowed_during_session(id) {
        return result(Restricted, "QA in this project’s AI playtest can only play or observe. Other worktrees are checked separately.");
    }
    if id == "studio_job" && !args["kind"].is_string() {
        return result(
            Check,
            "Choose a job type to check this role’s queue permissions.",
        );
    }
    if need == Need::Library && !facts.library_online {
        if matches!(args["source"].as_str(), Some("polyhaven" | "ambientcg")) {
            return result(
                Restricted,
                "Online asset sources are off in Settings. Choose Local.",
            )
            .with_help(Help::Library);
        }
        if args["source"] != "local" {
            return result(
                Check,
                "Only local library sources are enabled. Check the file type and license.",
            )
            .with_help(Help::Library);
        }
    }
    if need == Need::Attached && !facts.attached {
        return result(Check, "No matching Editor attached here. Open the assigned worktree in Unity. Batch is unavailable for this action.").with_help(Help::Unity);
    }
    if need == Need::Unity {
        if id == "unity_live_eval" && facts.eval_cli {
            return result(Check,"An external evaluation command is configured. Check its availability and review the code first.");
        }
        if id == "unity_screenshot" && facts.attached && !facts.screenshot {
            return result(Check, "The connected Editor does not advertise screenshots. Check AgentBridge for the assigned worktree.").with_help(Help::Unity);
        }
        if !facts.attached {
            return result(
                Check,
                if facts.batch {
                    "No Editor attached here. Batch is allowed in settings. The worker still checks its own Editor and project lock."
                } else {
                    "Batch is off and no Editor is attached here. Open the assigned worktree in Unity."
                },
            ).with_help(Help::Limits);
        }
    }
    if matches!(need, Need::Blender | Need::Queue) && facts.blender != Some(true) {
        return result(Check, "Blender was not confirmed in the last Setup scan. Check its installation and configured path.").with_help(Help::Runtime);
    }
    if facts.setup != Some(true) {
        return result(
            Check,
            if facts.setup == Some(false) {
                "The last Setup scan was incomplete. Check Codex, sign-in and Python."
            } else {
                "No Setup scan available. Check the local agent runtime in Setup."
            },
        )
        .with_help(Help::Runtime);
    }
    match need {
        Need::OpenAI | Need::ElevenLabs | Need::Tripo => result(Check, "Provider access and credits are unverified. No account was queried.").with_help(Help::Credentials),
        Need::Unity | Need::Attached => result(Check, "An Editor is attached here. The assigned worker must verify its own bridge and command support.").with_help(Help::Unity),
        Need::Staging | Need::Review => result(Check, "The assigned feature and destination will be checked before staging or review."),
        Need::External => result(Check, "Verify the source, access and reuse rights before importing."),
        _ => result(Conditional, "The dispatcher still checks the assigned task, arguments and approvals.").with_help(Help::Approvals),
    }
}

/// One round-trip to a trusted local settings page. Project identity is
/// checked separately by the owning Form. A later visit cannot reuse it.
pub(super) struct Visit {
    pub help: Help,
    role: Role,
    form: std::sync::Weak<()>,
    page: std::sync::Weak<()>,
    // The destination gets its navigation stamp at first paint, after the
    // originating click. Leaving via Home may not change the tool dock.
    displayed: std::sync::OnceLock<std::sync::Weak<()>>,
}

impl Visit {
    pub(super) fn new(
        help: Help,
        role: Role,
        form: &std::sync::Arc<()>,
        page: &std::sync::Arc<()>,
    ) -> Self {
        Self {
            help,
            role,
            form: std::sync::Arc::downgrade(form),
            page: std::sync::Arc::downgrade(page),
            displayed: Default::default(),
        }
    }

    pub(super) fn displayed_on(&self, page: &std::sync::Arc<()>) -> bool {
        self.displayed
            .get_or_init(|| std::sync::Arc::downgrade(page))
            .ptr_eq(&std::sync::Arc::downgrade(page))
    }

    pub(super) fn matches(
        &self,
        role: Option<Role>,
        form: &std::sync::Arc<()>,
        page: &std::sync::Arc<()>,
    ) -> bool {
        role == Some(self.role)
            && self.form.ptr_eq(&std::sync::Arc::downgrade(form))
            && self.page.ptr_eq(&std::sync::Arc::downgrade(page))
    }
}

/// The same form can survive leaving a tool, and a role can be picked again.
/// Each painted control belongs to one disclosure in one particular view.
pub(super) struct AccessClick {
    page: std::sync::Weak<()>,
    dock: std::sync::Weak<()>,
    disclosure: std::sync::Weak<()>,
}
impl AccessClick {
    pub(super) fn new(
        page: &std::sync::Arc<()>,
        dock: &std::sync::Arc<()>,
        disclosure: &std::sync::Arc<()>,
    ) -> Self {
        Self {
            page: std::sync::Arc::downgrade(page),
            dock: std::sync::Arc::downgrade(dock),
            disclosure: std::sync::Arc::downgrade(disclosure),
        }
    }
    pub(super) fn matches(
        &self,
        page: &std::sync::Arc<()>,
        dock: &std::sync::Arc<()>,
        disclosure: &std::sync::Arc<()>,
    ) -> bool {
        self.page.ptr_eq(&std::sync::Arc::downgrade(page))
            && self.dock.ptr_eq(&std::sync::Arc::downgrade(dock))
            && self
                .disclosure
                .ptr_eq(&std::sync::Arc::downgrade(disclosure))
    }
}
