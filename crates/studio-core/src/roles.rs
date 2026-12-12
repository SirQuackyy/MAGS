//! The eight agent roles, their owned folders and their MCP tool allowlists.
//! Source of truth: `docs/project-layout.md`.

use serde::{Deserialize, Serialize};
use std::fmt;
use std::str::FromStr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Role {
    Orchestrator,
    IdeationGeneralist,
    UnitySystems,
    #[serde(rename = "3d-modeling")]
    Modeling3d,
    AnimationRigging,
    #[serde(rename = "2d-ui-design")]
    UiDesign2d,
    AudioSound,
    QaTelemetry,
}

pub const ALL_ROLES: [Role; 8] = [
    Role::Orchestrator,
    Role::IdeationGeneralist,
    Role::UnitySystems,
    Role::Modeling3d,
    Role::AnimationRigging,
    Role::UiDesign2d,
    Role::AudioSound,
    Role::QaTelemetry,
];

/// Globs denied for every role (the "Zero Raw YAML Law" and harness files).
pub const GLOBAL_DENY: &[&str] = &[
    "**/*.unity",
    "**/*.prefab",
    "**/*.mat",
    "**/*.anim",
    "**/*.controller",
    "**/*.overrideController",
    "**/*.asset",
    "**/*.meta",
    "ProjectSettings/**",
    "Library/**",
    ".git/**",
    ".gamedev-agent/GLOBAL_RULES.md",
    ".gamedev-agent/*/AGENT.md",
    ".gamedev-agent/style-bible/**",
    // plugins run code on the user's machine after consent — agents never edit them
    ".gamedev-agent/plugins/**",
    // architecture guardrails are the user's rules — agents read them, never relax them
    ".gamedev-agent/architecture.toml",
    ".codex/**",
    ".gamedev-studio/**",
];

/// Tools every role may call.
pub const COMMON_TOOLS: &[&str] =
    &["memory_append", "report_progress", "gdd_and_symbol_indexer", "game_context_snapshot", "knowledge_search", "release_status"];

impl Role {
    /// Folder name under `.gamedev-agent/`.
    pub fn dir(self) -> &'static str {
        match self {
            Role::Orchestrator => "orchestrator",
            Role::IdeationGeneralist => "ideation-generalist",
            Role::UnitySystems => "unity-systems",
            Role::Modeling3d => "3d-modeling",
            Role::AnimationRigging => "animation-rigging",
            Role::UiDesign2d => "2d-ui-design",
            Role::AudioSound => "audio-sound",
            Role::QaTelemetry => "qa-telemetry",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Role::Orchestrator => "Lead Orchestrator",
            Role::IdeationGeneralist => "Ideation & Generalist",
            Role::UnitySystems => "Unity Systems",
            Role::Modeling3d => "3D Modeling",
            Role::AnimationRigging => "Animation & Rigging",
            Role::UiDesign2d => "2D / UI Design",
            Role::AudioSound => "Audio & Sound",
            Role::QaTelemetry => "QA & Telemetry",
        }
    }

    /// Short badge for lanes / DAG nodes.
    pub fn badge(self) -> &'static str {
        match self {
            Role::Orchestrator => "ORC",
            Role::IdeationGeneralist => "IDEA",
            Role::UnitySystems => "SYS",
            Role::Modeling3d => "3D",
            Role::AnimationRigging => "ANIM",
            Role::UiDesign2d => "UI",
            Role::AudioSound => "SFX",
            Role::QaTelemetry => "QA",
        }
    }

    /// RGB accent used by the UI.
    pub fn color(self) -> u32 {
        match self {
            Role::Orchestrator => 0xC792EA,
            Role::IdeationGeneralist => 0xFFCB6B,
            Role::UnitySystems => 0x82AAFF,
            Role::Modeling3d => 0xF78C6C,
            Role::AnimationRigging => 0xFF5370,
            Role::UiDesign2d => 0x89DDFF,
            Role::AudioSound => 0xC3E88D,
            Role::QaTelemetry => 0x7FDBCA,
        }
    }

    /// Write allowlist (globs relative to the worktree root). `{idea}` is
    /// replaced with the idea id when an idea is known, otherwise `*`.
    pub fn write_globs(self) -> &'static [&'static str] {
        match self {
            Role::Orchestrator => &["Docs/**"],
            Role::IdeationGeneralist => &["Docs/GDD.md", "Docs/Pitches/**", "Design/balance/**", "Design/cutscenes/**", "Design/difficulty/**", "Design/levels/**"],
            Role::UnitySystems => &[
                "Assets/_Project/Scripts/**",
                "Assets/_Project/Levels/**",
                "Assets/_Project/Tests/**",
                "Assets/_Project/Localization/**",
                "Packages/manifest.json",
                "Design/balance/**",
                "Tests/Saves/**",
                "Design/progression.toml",
                "Design/steam/**",
                "Design/animation/**",
                "Design/lighting/**",
                "Design/terrain/**",
                "Design/ai/**",
                "Design/feel/**",
                "Assets/_Project/AI/**",
                "Assets/_Project/Settings/Feel/**",
                "Design/difficulty/**",
                // UI flow designer (generated screens) + hand-drawn level sketches
                "Design/ui/**",
                "Assets/_Project/UI/Flow/**",
                "Design/levels/**",
                "Design/items/**",
                "Assets/_Project/Data/Items/**",
                "Design/cameras/**",
                "Design/abilities/**",
                "Assets/_Project/Abilities/**",
                "Assets/_Project/Cameras/**",
                "Design/dressing/**",
                // weather, day/night & water specs + vehicle profiles (assets are written by the bridge)
                "Design/environment/**",
                "Design/vehicles/**",
                // surface audio map (footsteps / impacts)
                "Design/audio/**",
            ],
            Role::Modeling3d => &["_Staging/{idea}/models/**", "Assets/_Project/Shaders/**", "Design/vfx/**", "Design/lighting/**", "Design/terrain/**", "Design/dressing/**", "Design/environment/**"],
            Role::AnimationRigging => &["_Staging/{idea}/animations/**", "Design/cutscenes/**", "Design/animation/**", "Assets/_Project/Audio/**/*.visemes.json", "Design/lipsync/**", "Design/cameras/**", "Assets/_Project/Cameras/**", "Design/anim2d/**"],
            Role::UiDesign2d => &[
                "_Staging/{idea}/sprites/**",
                "_Staging/{idea}/ui/**",
                "_Staging/{idea}/vfx/**",
                "Assets/_Project/Localization/**",
                "Assets/_Project/Shaders/UI/**",
                // narrative mode: ink scripts + character bibles
                "Assets/_Project/Narrative/**",
                "Design/characters/**",
                "Design/steam/icons/**",
                "Design/vfx/**",
                // UI flow designer: the flow + generated UXML/USS (controllers are Unity Systems')
                "Design/ui/**",
                "Assets/_Project/UI/Flow/**",
                // 2D animation sets: specs, frames, raw generations
                "Design/anim2d/**",
            ],
            Role::AudioSound => &["_Staging/{idea}/audio/**", "Assets/_Project/Scripts/Audio/**", "Design/music/**", "Assets/_Project/Audio/**/*.visemes.json", "Design/lipsync/**", "Design/audio/**"],
            Role::QaTelemetry => &["Assets/_Project/Tests/**", "Assets/_Project/Localization/**", "Tests/Replays/**", "Tests/Saves/**", "Tests/Golden/**", "Docs/QA/**", "Docs/ACCESSIBILITY.md"],
        }
    }

    /// Role-specific MCP tools (in addition to [`COMMON_TOOLS`]).
    pub fn tools(self) -> &'static [&'static str] {
        match self {
            // read-only CC0/local library search lets planners budget "reuse X" instead of "generate X"
            Role::Orchestrator => &["asset_library_search", "architecture_check", "architecture_rules", "coverage_map", "coverage_gaps", "tests_generate", "perf_audit", "voice_dub_status", "ui_flow", "items_design", "system_kits_list", "studio_status", "usage_report", "backlog", "studio_job", "jam_status", "doctor_quick", "scene_merge_status", "playtest_list", "gdd_sections", "knowledge_remember", "perf_history", "publish_plan", "game_ci_preview", "release_prepare", "agent_stats", "workspace_projects", "shared_library_search", "shared_kits_list", "surface_audio_map", "sprite_frames_generate"],
            Role::IdeationGeneralist => &["asset_library_search", "image_generate", "balance_simulate", "data_table", "level_generate", "dialogue_check", "progression_check", "tutorial_mechanics", "cutscene_script", "playtest_heatmap", "terrain_generate", "difficulty_profile", "difficulty_simulate", "difficulty_fit", "material_library", "ui_flow", "level_sketch", "items_design", "loot_simulate", "system_kits_list", "camera_rig", "ability_design", "ability_balance", "studio_status", "backlog", "studio_job", "jam_status", "playtest_list", "gdd_sections", "knowledge_remember", "agent_stats", "dressing_plan", "extmodels_search", "environment_spec", "vehicle_profile"],
            Role::UnitySystems => &[
                "unity_scene_graph",
                "unity_prefab_wire",
                "unity_live_eval",
                "unity_run_tests",
                "unity_compile",
                "unity_console",
                "unity_screenshot",
                "unity_play_mode",
                "unity_create_asset",
                "unity_create_material",
                "unity_import_settings",
                "unity_create_animator",
                "unity_package_add",
                "unity_setup_project",
                "unity_import_unitypackage",
                "unity_blockout",
                "unity_starter_kit_install",
                "unity_starter_scene",
                "unity_sprite_slice",
                "unity_sprite_animation",
                "localization_string_extractor",
                "unity_localization_tables",
                "asset_library_search",
                "input_rebind_ui_create",
                "balance_simulate",
                "data_table",
                "save_schema_snapshot",
                "save_migration_scaffold",
                "netcode_check",
                "unity_multiplayer_scene",
                "crash_list",
                "level_generate",
                "unity_level_build",
                "tweak_list",
                "tweak_set",
                "feel_apply",
                "progression_check",
                "steam_achievements",
                "code_health",
                "build_size_report",
                "import_fix",
                "license_audit",
                "animator_spec",
                "animator_build",
                "animator_inspect",
                "rig_setup",
                "lighting_presets",
                "lighting_apply",
                "lighting_probes",
                "lighting_bake",
                "lighting_snapshot",
                "terrain_generate",
                "terrain_build",
                "prop_scatter",
                "music_hooks",
                "music_project",
                "ai_tree_check",
                "ai_tree_build",
                "ai_debug",
                "feel_profile",
                "architecture_check",
                "architecture_rules",
                "coverage_map",
                "coverage_gaps",
                "tests_generate",
                "perf_audit",
                "perf_fix",
                "perf_verify",
                "difficulty_profile",
                "difficulty_simulate",
                "difficulty_fit",
                "ui_flow",
                "ui_screen_generate",
                "level_sketch",
                "items_design",
                "loot_simulate",
                "items_build",
                "items_icons",
                "system_kits_list",
                "unity_system_kit_hookup",
                "camera_rig",
                "camera_rig_build",
                "camera_rig_live",
                "camera_rig_preview",
                "ability_design",
                "ability_balance",
                "ability_build",
                "studio_status",
                "backlog",
                "studio_job",
                "doctor_quick",
                "scene_merge_status",
                "playtest_list",
                "gdd_sections",
                "perf_history",
                "game_ci_preview",
                "dressing_probe",
                "dressing_plan",
                "dressing_apply",
                "ragdoll_build",
                "cloth_setup",
                "destructible_build",
                "shared_kits_list",
                "shared_kit_install",
                "shared_library_search",
                "environment_spec",
                "environment_build",
                "environment_live",
                "vehicle_profile",
                "vehicle_apply",
                "vehicle_test_track",
                "surface_audio_map",
                "surface_audio_build",
                "reverb_zones_build",
            ],
            Role::Modeling3d => &[
                "mesh_budget_and_rig_auditor",
                "style_bible_checker",
                "blender_queue_lock",
                "blender_batch",
                "asset_library_search",
                "asset_library_fetch",
                "submit_for_review",
                "image_generate",
                "texture_tileable",
                "shader_create",
                "shader_check",
                "shader_preview",
                "build_size_report",
                "import_fix",
                "vfx_presets",
                "vfx_build",
                "vfx_preview",
                "lighting_presets",
                "lighting_apply",
                "lighting_probes",
                "lighting_bake",
                "lighting_snapshot",
                "terrain_generate",
                "terrain_build",
                "prop_scatter",
                "perf_audit",
                "perf_fix",
                "perf_verify",
                "model_from_image",
                "model_postprocess",
                "material_generate",
                "material_from_textures",
                "material_library",
                "texture_upscale",
                "extmodels_search",
                "extmodels_import",
                "level_sketch",
                "perf_history",
                "dressing_probe",
                "dressing_plan",
                "dressing_apply",
                "ragdoll_build",
                "cloth_setup",
                "fracture_mesh",
                "destructible_build",
                "shared_library_search",
                "shared_library_import",
                "environment_spec",
                "environment_build",
                "environment_live",
            ],
            Role::AnimationRigging => &[
                "mesh_budget_and_rig_auditor",
                "animation_contact_sheet_renderer",
                "blender_queue_lock",
                "blender_batch",
                "unity_sprite_slice",
                "unity_sprite_animation",
                "unity_import_settings",
                "asset_library_search",
                "asset_library_fetch",
                "submit_for_review",
                "auto_rig",
                "retarget",
                "ragdoll_build",
                "cloth_setup",
                "build_size_report",
                "import_fix",
                "cutscene_script",
                "cutscene_build",
                "cutscene_preview",
                "animator_spec",
                "animator_build",
                "animator_inspect",
                "rig_setup",
                "lipsync_generate",
                "lipsync_map",
                "lipsync_bake",
                "model_postprocess",
                "camera_rig",
                "camera_rig_build",
                "camera_rig_live",
                "camera_rig_preview",
                "shared_library_search",
                "shared_library_import",
                "sprite_frames_generate",
                "spritesheet_pack",
                "spritesheet_import",
                "rig2d_setup",
            ],
            Role::UiDesign2d => &[
                "ui_resolution_matrix_renderer",
                "style_bible_checker",
                "localization_string_extractor",
                "unity_localization_tables",
                "unity_screenshot",
                "sprite_tool",
                "unity_sprite_slice",
                "unity_sprite_animation",
                "unity_import_settings",
                "asset_library_search",
                "asset_library_fetch",
                "submit_for_review",
                "image_generate",
                "texture_tileable",
                "accessibility_audit",
                "shader_create",
                "shader_check",
                "shader_preview",
                "dialogue_check",
                "dialogue_lines",
                "tutorial_mechanics",
                "build_size_report",
                "import_fix",
                "vfx_presets",
                "vfx_build",
                "vfx_preview",
                "material_generate",
                "material_from_textures",
                "material_library",
                "ui_flow",
                "ui_screen_generate",
                "items_design",
                "items_icons",
                "system_kits_list",
                "studio_job",
                "gdd_sections",
                "shared_library_search",
                "shared_library_import",
                "l10n_visual_qa",
                "texture_upscale",
                "sprite_frames_generate",
                "spritesheet_pack",
                "spritesheet_import",
                "rig2d_setup",
            ],
            Role::AudioSound => &[
                "audio_batch_master",
                "sfx_generate",
                "unity_create_asset",
                "asset_library_search",
                "asset_library_fetch",
                "submit_for_review",
                "audio_generate",
                "voice_list",
                "voice_lines_generate",
                "build_size_report",
                "import_fix",
                "music_project",
                "music_analyze",
                "music_fix",
                "music_build",
                "lipsync_generate",
                "lipsync_map",
                "lipsync_bake",
                "voice_dub",
                "voice_dub_status",
                "shared_library_search",
                "shared_library_import",
                "environment_spec",
                "surface_audio_map",
                "surface_audio_build",
                "reverb_zones_build",
            ],
            Role::QaTelemetry => &[
                "unity_input_replay",
                "unity_input_record",
                "unity_play_session",
                "unity_play_step",
                "unity_localization_tables",
                "unity_profiler_gate",
                "unity_run_tests",
                "unity_compile",
                "unity_console",
                "unity_screenshot",
                "unity_play_mode",
                "unity_scene_graph",
                "unity_live_eval",
                "ui_resolution_matrix_renderer",
                "localization_string_extractor",
                "accessibility_audit",
                "save_schema_snapshot",
                "save_migration_scaffold",
                "netcode_check",
                "crash_list",
                "dialogue_check",
                "progression_check",
                "steam_achievements",
                "code_health",
                "build_size_report",
                "playtest_heatmap",
                "license_audit",
                "golden_capture",
                "golden_compare",
                "golden_accept",
                "soak_report",
                "ai_tree_check",
                "ai_debug",
                "architecture_check",
                "architecture_rules",
                "coverage_map",
                "coverage_gaps",
                "tests_generate",
                "perf_audit",
                "difficulty_profile",
                "difficulty_simulate",
                "difficulty_fit",
                "voice_dub_status",
                "items_design",
                "loot_simulate",
                "camera_rig_live",
                "ability_balance",
                "studio_status",
                "usage_report",
                "backlog",
                "studio_job",
                "doctor_quick",
                "playtest_list",
                "gdd_sections",
                "perf_history",
                "publish_plan",
                "game_ci_preview",
                "l10n_visual_qa",
                "surface_audio_map",
            ],
        }
    }

    pub fn may_call(self, tool: &str) -> bool {
        COMMON_TOOLS.contains(&tool) || self.tools().contains(&tool)
    }

    /// Roles that only read the repository (no worktree needed).
    pub fn needs_worktree(self) -> bool {
        !matches!(self, Role::Orchestrator | Role::IdeationGeneralist)
    }

    /// Asset-producing roles whose output goes through the Tier-2 gate.
    pub fn produces_assets(self) -> bool {
        matches!(self, Role::Modeling3d | Role::AnimationRigging | Role::UiDesign2d | Role::AudioSound)
    }

    /// Roles that should receive the style bible in their context.
    pub fn uses_style_bible(self) -> bool {
        matches!(
            self,
            Role::Modeling3d | Role::AnimationRigging | Role::UiDesign2d | Role::AudioSound | Role::IdeationGeneralist
        )
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.dir())
    }
}

impl FromStr for Role {
    type Err = String;
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        ALL_ROLES
            .iter()
            .copied()
            .find(|r| r.dir().eq_ignore_ascii_case(s.trim()))
            .ok_or_else(|| format!("unknown role `{s}`"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_round_trip() {
        for r in ALL_ROLES {
            assert_eq!(r.dir().parse::<Role>().unwrap(), r);
            let j = serde_json::to_string(&r).unwrap();
            assert_eq!(j, format!("\"{}\"", r.dir()));
            assert_eq!(serde_json::from_str::<Role>(&j).unwrap(), r);
        }
    }

    #[test]
    fn tool_allowlists() {
        assert!(Role::QaTelemetry.may_call("unity_profiler_gate"));
        assert!(!Role::Modeling3d.may_call("unity_live_eval"));
        assert!(Role::AudioSound.may_call("memory_append"));
        assert!(Role::AudioSound.may_call("sfx_generate") && !Role::UnitySystems.may_call("sfx_generate"));
        assert!(Role::UiDesign2d.may_call("sprite_tool") && Role::Modeling3d.may_call("blender_batch"));
        assert!(Role::Orchestrator.may_call("asset_library_search") && !Role::Orchestrator.may_call("asset_library_fetch"));
        assert!(!Role::QaTelemetry.may_call("asset_library_fetch"));
        assert!(Role::UnitySystems.may_call("unity_level_build") && Role::IdeationGeneralist.may_call("level_generate"));
        assert!(!Role::IdeationGeneralist.may_call("unity_level_build"));
        assert!(Role::Modeling3d.may_call("shader_create") && Role::UiDesign2d.may_call("shader_preview") && !Role::UnitySystems.may_call("shader_create"));
    }
}
