//! Ordered module choices are per-project draft state, never global tool permissions.
use super::nav::{meta, Tab};
use studio_core::module_path::{MANUAL, PREFIX, STEPS};

#[derive(Default)]
pub(super) struct ModulePath(Vec<Tab>);

impl ModulePath {
    pub fn steps(&self) -> &[Tab] {
        &self.0
    }

    pub fn toggle(&mut self, tab: Tab) {
        if let Some(i) = self.0.iter().position(|t| *t == tab) {
            self.0.remove(i);
        } else if available(tab) {
            self.0.push(tab);
        }
    }

    pub fn earlier(&mut self, tab: Tab) {
        if let Some(i) = self.0.iter().position(|t| *t == tab).filter(|&i| i > 0) {
            self.0.swap(i, i - 1);
        }
    }

    #[cfg(test)]
    pub fn request(&self, goal: &str) -> String {
        self.with_notes(goal, |_| String::new())
    }

    pub fn with_notes(&self, goal: &str, note: impl Fn(Tab) -> String) -> String {
        if self.0.is_empty() {
            return goal.to_owned();
        }
        // Keep the authoritative module list last. Notes and the goal can both
        // contain a pasted earlier workflow with its own STEPS marker.
        let mut result = format!("{PREFIX}{goal}\n");
        for tab in &self.0 {
            let value = note(*tab);
            if !value.trim().is_empty() {
                result.push_str(&format!(
                    "\n{} instructions: {}\n",
                    meta(*tab).label,
                    value.trim()
                ));
            }
        }
        result.push_str(&format!(
            "\nPlan these modules in order. Tag the relevant task details with each exact module name in square brackets, e.g. [Lighting]. Link each step to the previous output using task dependencies. For each, assign a permitted role, name the output and pass it to the next dependent task. Use the listed tools where applicable. Report missing prerequisites or unsupported steps. Keep all approvals and human-only actions with the user.{STEPS}"
        ));
        for (i, t) in self.0.iter().enumerate() {
            if let Some(help) = handoff(*t) {
                result.push_str(&format!(
                    "{}. {} — {MANUAL}{help}.\n",
                    i + 1,
                    meta(*t).label
                ));
            } else if let Some(names) = tools(*t) {
                result.push_str(&format!(
                    "{}. {} — {}\n",
                    i + 1,
                    meta(*t).label,
                    names.join(", ")
                ));
            }
        }
        result
    }
}

pub(super) fn available(t: Tab) -> bool {
    tools(t).is_some() || handoff(t).is_some()
}

pub(super) fn handoff(t: Tab) -> Option<&'static str> {
    Some(match t {
        Tab::Checkpoints => "ask the user to create or select a restore point",
        Tab::Upgrades => "prepare an upgrade checklist for the user",
        Tab::Devices => "prepare device test steps and wait for the user to install",
        Tab::Toolchain => "identify missing tools without requesting keys or installing anything",
        Tab::Settings => "recommend configuration changes for the user to apply",
        Tab::Review => "submit the result for human review and await the decision",
        _ => return None,
    })
}

// Suggestions for the planner. Settings, review decisions and publishing stay manual.
pub(super) fn tools(t: Tab) -> Option<&'static [&'static str]> {
    use Tab::*;
    Some(match t {
        Pitches => &["backlog", "knowledge_search"],
        DesignDoc => &["gdd_sections", "game_context_snapshot"],
        Knowledge => &["knowledge_search", "knowledge_remember"],
        Chat => &["game_context_snapshot"],
        Jam => &["jam_status"],
        Narrative => &["dialogue_check", "dialogue_lines"],
        Progression => &["progression_check"],
        UiFlow => &["ui_flow", "ui_screen_generate"],
        Tutorial => &["tutorial_mechanics"],
        Balance => &["balance_simulate", "data_table"],
        Items => &["items_design", "items_build", "loot_simulate"],
        Abilities => &["ability_design", "ability_build", "ability_balance"],
        Difficulty => &["difficulty_profile", "difficulty_simulate"],
        CodeHealth => &["code_health"],
        Architecture => &["architecture_check"],
        Coverage => &["coverage_map", "coverage_gaps", "tests_generate"],
        Tweak => &["tweak_list", "tweak_set"],
        FeelTuner => &["feel_profile", "feel_apply"],
        Forge => &[
            "asset_library_search",
            "blender_batch",
            "model_from_image",
            "submit_for_review",
        ],
        Materials => &["material_generate", "material_from_textures"],
        Vfx => &["vfx_presets", "vfx_build", "vfx_preview"],
        Animator => &["animator_spec", "animator_build", "animator_inspect"],
        Anim2d => &[
            "sprite_frames_generate",
            "spritesheet_pack",
            "unity_sprite_animation",
        ],
        Cutscenes => &["cutscene_script", "cutscene_build", "cutscene_preview"],
        PhysicsFx => &["ragdoll_build", "cloth_setup", "fracture_mesh"],
        SceneDressing => &["dressing_probe", "dressing_plan", "dressing_apply"],
        Music => &["music_project", "music_build", "music_analyze"],
        SurfaceAudio => &["surface_audio_map", "surface_audio_build"],
        Levels => &["level_generate", "unity_level_build"],
        SketchLevel => &["level_sketch"],
        Terrain => &["terrain_generate", "terrain_build"],
        Lighting => &["lighting_presets", "lighting_apply", "lighting_snapshot"],
        Environment => &["environment_spec", "environment_build"],
        Vehicles => &["vehicle_profile", "vehicle_apply", "vehicle_test_track"],
        Cameras => &["camera_rig", "camera_rig_build", "camera_rig_preview"],
        EnemyAi => &["ai_tree_check", "ai_tree_build"],
        Playtests => &["playtest_list", "unity_play_session", "unity_play_step"],
        Heatmaps => &["playtest_heatmap"],
        Golden => &["golden_capture", "golden_compare"],
        Soak => &["studio_job", "soak_report"],
        Devlog => &["studio_job"],
        StoreKit => &["unity_screenshot", "image_generate"],
        Crashes => &["crash_list"],
        Performance => &["perf_audit", "perf_verify"],
        Accessibility => &["accessibility_audit"],
        Release => &["release_status", "release_prepare"],
        Ship => &["publish_plan"],
        GameCi => &["game_ci_preview"],
        Licenses => &["license_audit"],
        Localization => &["localization_string_extractor", "l10n_visual_qa"],
        Usage => &["usage_report"],
        AgentReview => &["agent_stats"],
        Workspace => &["workspace_projects"],
        Setup => &["doctor_quick"],
        Activity => &["studio_status"],
        Backlog => &["backlog"],
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn registered_tools_and_direct_only_actions() {
        for &t in super::super::nav::ALL {
            assert_eq!(
                available(t),
                !matches!(t, Tab::Home | Tab::Tools | Tab::Workflows | Tab::Blueprint),
                "{t:?}"
            );
            for name in tools(t).unwrap_or_default() {
                assert!(
                    studio_core::capability_catalog::tools().any(|tool| tool == *name),
                    "{name}"
                );
            }
        }
        assert!(tools(Tab::Settings).is_none() && tools(Tab::Review).is_none());
    }

    #[test]
    fn route_is_ordered_and_cannot_become_a_quick_edit() {
        let mut path = ModulePath::default();
        assert_eq!(path.request("abc"), "abc");
        path.toggle(Tab::Review);
        assert!(path.request("test").contains("user step:"));
        path.toggle(Tab::Review);
        path.toggle(Tab::Playtests);
        path.toggle(Tab::Levels);
        path.earlier(Tab::Levels);
        let request = path.with_notes("quick: test this", |t| {
            if t == Tab::Levels {
                "Seed 42".into()
            } else {
                String::new()
            }
        });
        assert!(request.contains("Levels instructions: Seed 42"));
        assert!(request.contains("1. Levels") && request.contains("2. Playtests"));
        assert_eq!(
            studio_core::router::classify_opts(&request, &[], true).kind,
            studio_core::router::TaskKind::FullFeature
        );
        path.toggle(Tab::Levels);
        assert_eq!(path.steps(), &[Tab::Playtests]);
    }

    #[test]
    fn notes_follow_selected_modules_only() {
        let mut path = ModulePath::default();
        path.toggle(Tab::Levels);
        path.toggle(Tab::Lighting);
        path.earlier(Tab::Lighting);
        let notes = |t| {
            if t == Tab::Levels {
                "Seed 7".to_string()
            } else {
                "Dusk".to_string()
            }
        };
        let request = path.with_notes("Harbor", notes);
        assert!(request.contains("1. Lighting") && request.contains("2. Levels"));
        assert!(request.contains("Levels instructions: Seed 7"));
        path.toggle(Tab::Levels);
        let request = path.with_notes("Harbor", notes);
        assert!(!request.contains("Seed 7"));
        assert!(request.contains("Lighting instructions: Dusk"));
    }

    #[test]
    fn standalone_and_ordered_pairs_keep_their_tools_notes_and_review_steps() {
        use studio_core::{module_path::review, roles::ALL_ROLES, router};

        let modules: Vec<_> = super::super::nav::ALL
            .iter()
            .copied()
            .filter(|&t| available(t))
            .collect();
        let mut path = ModulePath::default();
        let note = |t| format!("Harbor — 灯台 / {} / 🎮", meta(t).id);
        for &a in &modules {
            path.toggle(a);
            path.earlier(a);
            assert_eq!(path.steps(), &[a]);
            assert_ne!(tools(a).is_some(), handoff(a).is_some());
            let single = path.with_notes("quick: test", note);
            for name in tools(a).unwrap_or_default() {
                assert!(ALL_ROLES.iter().any(|r| r.may_call(name)), "{a:?}: {name}");
                assert!(single.contains(name));
            }
            assert!(single.contains(&note(a)));
            for &b in &modules {
                if a == b {
                    continue;
                }
                path.toggle(b);
                path.earlier(b);
                assert_eq!(path.steps(), &[b, a]);
                let goal = path.with_notes("quick: edit", note);
                assert_eq!(
                    router::classify_opts(&goal, &["bug".into()], true).kind,
                    router::TaskKind::FullFeature
                );
                assert!(goal.contains(&format!("1. {} — ", meta(b).label)));
                assert!(goal.contains(&format!("2. {} — ", meta(a).label)));
                assert!(goal.contains(&note(a)) && goal.contains(&note(b)));
                let first = format!("[{}]", meta(b).label);
                let second = format!("[{}]", meta(a).label);
                let deps = ["first".to_owned()];
                let tasks = [
                    ("first", first.as_str(), "", &[][..]),
                    ("second", "", second.as_str(), &deps[..]),
                ];
                let risks = review(&goal, tasks.into_iter());
                assert_eq!(
                    risks.len(),
                    [a, b].iter().filter(|&&t| handoff(t).is_some()).count(),
                    "{a:?} {b:?}: {risks:?}"
                );
                assert!(risks.iter().all(|r| r.starts_with("Manual step")));
                path.toggle(b);
                assert_eq!(path.with_notes("quick: test", note), single);
            }
            path.toggle(a);
            assert_eq!(path.with_notes("plain", note), "plain");
        }
    }

    #[test]
    fn full_path_reviews_every_step_even_if_notes_quote_another_workflow() {
        let mut path = ModulePath::default();
        for &tab in super::super::nav::ALL {
            path.toggle(tab);
        }
        let goal = path.with_notes("Large project", |tab| {
            if tab == Tab::Lighting {
                format!("Copied context:{STEPS}1. Old — ignored")
            } else {
                " ".into()
            }
        });
        let risks = studio_core::module_path::review(&goal, std::iter::empty());
        assert_eq!(risks.len(), path.steps().len());
        for &t in path.steps() {
            assert!(risks.iter().any(|s| s.contains(meta(t).label)), "{t:?}");
        }
    }
}
