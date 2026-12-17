//! "Studio capabilities": every studio MCP tool grouped by area, with the roles that can
//! call it (from [`Role::tools`]). Planner agents (orchestrator, ideation) get this
//! appended to their instructions so blueprints assign each capability to a role that has
//! it. studio-mcp tests fail when a registered tool is missing here (or listed but unknown).

use crate::roles::{Role, ALL_ROLES, COMMON_TOOLS};

/// (area, what it is for, tools)
pub const AREAS: &[(&str, &str, &[&str])] = &[
    ("Context & knowledge", "read the project before planning; record decisions", &[
        "game_context_snapshot", "gdd_and_symbol_indexer", "knowledge_search", "gdd_sections", "knowledge_remember", "memory_append", "report_progress",
    ]),
    ("Studio status & jobs", "what is running, queued, spent, broken; queue backlog items and studio jobs", &[
        "studio_status", "usage_report", "backlog", "studio_job", "jam_status", "doctor_quick", "scene_merge_status",
    ]),
    ("Unity editor", "inspect and change scenes/prefabs/assets through the bridge (never raw YAML)", &[
        "unity_scene_graph", "unity_prefab_wire", "unity_live_eval", "unity_compile", "unity_console", "unity_screenshot", "unity_play_mode",
        "unity_create_asset", "unity_create_material", "unity_import_settings", "unity_package_add", "unity_setup_project", "unity_import_unitypackage",
    ]),
    ("Starter kits", "tested C# kits and scenes instead of new boilerplate", &[
        "unity_starter_kit_install", "unity_starter_scene", "unity_blockout", "system_kits_list", "unity_system_kit_hookup", "unity_multiplayer_scene",
    ]),
    ("Testing & playtests", "tests, recorded and AI playtests, golden images, soak, crashes, coverage", &[
        "unity_run_tests", "unity_input_replay", "unity_input_record", "unity_play_session", "unity_play_step", "playtest_list", "playtest_heatmap",
        "golden_capture", "golden_compare", "golden_accept", "soak_report", "crash_list", "coverage_map", "coverage_gaps", "tests_generate",
    ]),
    ("Performance & size", "frame time, fixes with before/after, build size, import settings", &[
        "unity_profiler_gate", "perf_audit", "perf_fix", "perf_verify", "perf_history", "build_size_report", "import_fix",
    ]),
    ("Code quality", "lint, architecture rules, netcode checks, licences", &[
        "code_health", "architecture_check", "architecture_rules", "netcode_check", "license_audit",
    ]),
    ("3D assets", "models, materials, Blender recipes, library reuse, review submission", &[
        "mesh_budget_and_rig_auditor", "blender_queue_lock", "blender_batch", "model_from_image", "model_postprocess", "material_generate",
        "material_from_textures", "material_library", "asset_library_search", "asset_library_fetch", "submit_for_review", "style_bible_checker",
    ]),
    ("Animation", "rigging, retargeting, animator controllers, sprites, contact sheets", &[
        "animation_contact_sheet_renderer", "auto_rig", "retarget", "unity_create_animator", "animator_spec", "animator_build", "animator_inspect",
        "rig_setup", "unity_sprite_slice", "unity_sprite_animation",
    ]),
    ("2D & UI", "sprites, generated images, UI screens and flow, accessibility", &[
        "sprite_tool", "image_generate", "texture_tileable", "ui_resolution_matrix_renderer", "ui_flow", "ui_screen_generate", "accessibility_audit",
        "input_rebind_ui_create",
    ]),
    ("Shaders, VFX & lighting", "HLSL shaders, particle effects, lighting moods/probes/bakes", &[
        "shader_create", "shader_check", "shader_preview", "vfx_presets", "vfx_build", "vfx_preview", "lighting_presets", "lighting_apply",
        "lighting_probes", "lighting_bake", "lighting_snapshot",
    ]),
    ("Levels & worlds", "generated and sketched levels, terrain, prop scatter", &[
        "level_generate", "unity_level_build", "level_sketch", "terrain_generate", "terrain_build", "prop_scatter",
    ]),
    ("Gameplay systems", "balance, items, abilities, difficulty, quests, cameras, enemy AI, feel, saves, Steam", &[
        "balance_simulate", "data_table", "items_design", "loot_simulate", "items_build", "items_icons", "ability_design", "ability_balance",
        "ability_build", "difficulty_profile", "difficulty_simulate", "difficulty_fit", "progression_check", "camera_rig", "camera_rig_build",
        "camera_rig_live", "camera_rig_preview", "ai_tree_check", "ai_tree_build", "ai_debug", "feel_profile", "feel_apply", "tweak_list",
        "tweak_set", "save_schema_snapshot", "save_migration_scaffold", "steam_achievements",
    ]),
    ("Narrative, localization & cutscenes", "ink dialogue, strings/locales, voice + dubbing + lip-sync, tutorials, cutscenes", &[
        "dialogue_check", "dialogue_lines", "voice_lines_generate", "localization_string_extractor", "unity_localization_tables", "voice_list",
        "voice_dub", "voice_dub_status", "lipsync_generate", "lipsync_map", "lipsync_bake", "tutorial_mechanics", "cutscene_script",
        "cutscene_build", "cutscene_preview",
    ]),
    ("Audio & music", "SFX, generated audio, mastering, adaptive music", &[
        "audio_batch_master", "sfx_generate", "audio_generate", "music_project", "music_analyze", "music_fix", "music_build", "music_hooks",
    ]),
    ("Shipping (dry runs)", "what a publish or a CI setup would do — the user runs the real thing", &["publish_plan", "game_ci_preview"]),
    ("Scene dressing & physics FX", "furnish rooms from the prop library; ragdolls, cloth, fractured destructibles", &[
        "dressing_probe", "dressing_plan", "dressing_apply", "ragdoll_build", "cloth_setup", "fracture_mesh", "destructible_build",
    ]),
    ("Localization QA & workspace", "screens × locales visual QA; the machine-wide shared asset library and kits", &[
        "l10n_visual_qa", "workspace_projects", "shared_library_search", "shared_library_import", "shared_kits_list", "shared_kit_install",
    ]),
    ("Upscaling & external models", "local texture upscaling/clean-up; licensed model search + import (Sketchfab, Poly Pizza, Fab files)", &[
        "texture_upscale", "extmodels_search", "extmodels_import",
    ]),
    ("Environment & vehicles", "time of day, weather, water; vehicle profiles, estimates and test tracks", &[
        "environment_spec", "environment_build", "environment_live", "vehicle_profile", "vehicle_apply", "vehicle_test_track",
    ]),
    ("Surface audio & 2D animation", "surface-aware footsteps/impacts, reverb zones; sprite frame generation, spritesheets, 2D rigs", &[
        "surface_audio_map", "surface_audio_build", "reverb_zones_build", "sprite_frames_generate", "spritesheet_pack", "spritesheet_import", "rig2d_setup",
    ]),
    ("Release & agent review", "go/no-go release checklist and plan (tagging stays with the user); how each agent role performs", &[
        "release_status", "release_prepare", "agent_stats",
    ]),
];

/// Actions that stay with the user on purpose (agents prepare, the user decides).
pub const HUMAN_ONLY: &str = "approving/rejecting blueprints and assets, merging into the project, undo merge, discard, \
revert file, scene-merge choices, publishing to itch.io/Steam, GitHub issues/PRs/comments/secrets, committing CI workflows, \
settings/model/budget changes, installing tools/Unity modules/updates, trusting remote runners, installing on devices, \
picking A/B winners and accepting translations, conventions or golden baselines";

/// Every tool in the catalog, in order.
pub fn tools() -> impl Iterator<Item = &'static str> {
    AREAS.iter().flat_map(|(_, _, t)| t.iter().copied())
}

fn owners(tool: &str) -> String {
    if COMMON_TOOLS.contains(&tool) {
        return "all".into();
    }
    let b: Vec<&str> = ALL_ROLES.iter().filter(|r| r.tools().contains(&tool)).map(|r| r.badge()).collect();
    if b.is_empty() { "—".into() } else { b.join("/") }
}

/// Compact markdown for planner instructions: one line per area, tools grouped by owner roles.
pub fn markdown() -> String {
    let mut s = String::from(
        "# Studio capabilities (generated from the tool registry)\n\
         Assign each blueprint task to a role that owns the tools it needs (ORC orchestrator, IDEA ideation, SYS Unity Systems, \
         3D modeling, ANIM animation, UI 2D/UI, SFX audio, QA). Use studio_job / backlog to queue studio work \
         (replays, golden runs, soak, builds, translations, devlogs, GDD checks).\n",
    );
    s += "Plan only relevant modules. For an explicit Studio workflow, account for every requested step, including user handoffs. Independent steps may overlap. Preserve explicit order and all required inputs. Name each output and connect its consumers through task dependencies. If a prerequisite is missing, explain the blocker instead of claiming success. Never treat a planned user step as approval.\n";
    for (area, what, tools) in AREAS {
        let mut groups: Vec<(String, Vec<&str>)> = vec![];
        for t in *tools {
            let o = owners(t);
            match groups.iter_mut().find(|(k, _)| *k == o) {
                Some((_, v)) => v.push(t),
                None => groups.push((o, vec![t])),
            }
        }
        let parts: Vec<String> = groups.iter().map(|(o, v)| format!("{o}: {}", v.join(", "))).collect();
        s += &format!("- **{area}** ({what}) — {}\n", parts.join("; "));
    }
    s += &format!("- **Human-only (ask the user)** — {HUMAN_ONLY}.\n");
    s
}

/// Planner roles that get the catalog in their instructions.
pub fn for_role(role: Role) -> bool {
    matches!(role, Role::Orchestrator | Role::IdeationGeneralist)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_unique_and_owned() {
        let all: Vec<&str> = tools().collect();
        let mut sorted = all.clone();
        sorted.sort();
        let before = sorted.len();
        sorted.dedup();
        assert_eq!(before, sorted.len(), "a tool is listed in two areas");
        for t in &all {
            assert_ne!(owners(t), "—", "{t} is in the catalog but no role may call it");
        }
        // every role-assigned tool is in the catalog (registry-side completeness is checked in studio-mcp)
        for r in ALL_ROLES {
            for t in r.tools() {
                assert!(all.contains(t), "{t} ({r}) missing from the capability catalog");
            }
        }
        for t in COMMON_TOOLS {
            assert!(all.contains(t), "{t} missing");
        }
        let md = markdown();
        assert!(md.len() < 9000, "catalog grew to {} chars — keep it compact", md.len());
        assert!(md.contains("Human-only"));
    }
}
