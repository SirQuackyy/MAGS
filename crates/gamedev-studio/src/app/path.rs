//! A draft step gets a stable identity independent of tab, position and label.
use super::nav::{meta, Tab};
use studio_core::module_path::{Intent, Step, MANIFEST, MANUAL, PREFIX, STEPS};
use uuid::Uuid;
#[derive(Debug, Copy, Clone)]
pub(super) struct Entry {
    pub tab: Tab,
    pub id: Uuid,
    pub mode: Intent,
    pub after: bool,
    pub method: usize,
}
impl PartialEq<Tab> for Entry {
    fn eq(&self, rhs: &Tab) -> bool {
        self.tab == *rhs
    }
}
#[derive(Default)]
pub(super) struct ModulePath {
    rows: Vec<Entry>,
    selected: Option<Uuid>,
}
impl ModulePath {
    pub fn steps(&self) -> &[Entry] {
        &self.rows
    }
    pub fn focused(&self, tab: Tab) -> Option<usize> {
        self.rows
            .iter()
            .position(|s| s.tab == tab && Some(s.id) == self.selected)
            .or_else(|| self.rows.iter().rposition(|s| s.tab == tab))
    }
    pub fn focus(&mut self, id: Uuid) {
        self.selected = Some(id);
    }
    pub fn add(&mut self, tab: Tab) {
        if available(tab) && self.rows.len() < 128 {
            let id = Uuid::new_v4();
            self.rows.push(Entry {
                tab,
                id,
                mode: if handoff(tab).is_some() {
                    Intent::ManualReview
                } else {
                    Intent::PreferredMethod
                },
                after: false,
                method: 0,
            });
            self.selected = Some(id);
        }
    }
    pub(super) fn restore(&mut self, mut entry: Entry) -> bool {
        if !available(entry.tab) || self.rows.len() >= 128
            || self.rows.iter().any(|row| row.id == entry.id)
        {
            return false;
        }
        if handoff(entry.tab).is_some() {
            entry.mode = Intent::ManualReview;
        }
        if entry.method >= tools(entry.tab).unwrap_or_default().len() {
            entry.method = 0;
        }
        entry.after &= !self.rows.is_empty();
        self.rows.push(entry);
        self.selected = Some(entry.id);
        true
    }
    pub fn remove(&mut self, id: Uuid) {
        if let Some(i) = self.rows.iter().position(|t| t.id == id) {
            self.rows.remove(i);
            if let Some(s) = self.rows.get_mut(i) {
                s.after = false
            }
            if self.selected == Some(id) {
                self.selected = None;
            }
        }
    }
    // Used by the existing render fixtures to select a tab exactly once.
    pub fn toggle(&mut self, tab: Tab) {
        if let Some(i) = self.focused(tab) {
            self.remove(self.rows[i].id)
        } else {
            self.add(tab)
        }
    }
    pub fn move_up(&mut self, id: Uuid) {
        if let Some(i) = self.rows.iter().position(|t| t.id == id).filter(|&i| i > 0) {
            self.rows.swap(i, i - 1);
            if i == 1 {
                self.rows[0].after = false
            }
        }
    }
    pub fn mode(&mut self, id: Uuid) {
        if let Some(s) = self
            .rows
            .iter_mut()
            .find(|s| s.id == id && handoff(s.tab).is_none())
        {
            s.mode = match s.mode {
                Intent::PreferredMethod => Intent::RequiredOutput,
                Intent::RequiredOutput => Intent::ManualReview,
                Intent::ManualReview => Intent::RequiredMethod,
                Intent::RequiredMethod => Intent::PreferredMethod,
            }
        }
    }
    pub fn next_method(&mut self, id: Uuid) {
        if let Some(s) = self.rows.iter_mut().find(|e| e.id == id) {
            let count = tools(s.tab).unwrap_or_default().len();
            if count > 0 {
                s.method = (s.method + 1) % count;
            }
        }
    }
    pub fn order(&mut self, id: Uuid) {
        if let Some(s) = self.rows.iter_mut().skip(1).find(|s| s.id == id) {
            s.after = !s.after
        }
    }
    #[cfg(test)]
    pub(super) fn earlier(&mut self, tab: Tab) {
        if let Some(i) = self.focused(tab) {
            self.move_up(self.rows[i].id)
        }
    }
    #[cfg(test)]
    pub fn request(&self, goal: &str) -> String {
        self.with_notes(goal, |_| String::new())
    }
    #[cfg(test)]
    pub(super) fn with_notes(&self, goal: &str, note: impl Fn(Tab) -> String) -> String {
        self.draft(goal, |entry| note(entry.tab))
    }
    pub fn draft(&self, goal: &str, note: impl Fn(Entry) -> String) -> String {
        if self.rows.is_empty() {
            return goal.to_owned();
        }
        let mut result = format!("{PREFIX}{goal}\n");
        for &entry in &self.rows {
            let value = note(entry);
            if !value.trim().is_empty() {
                result.push_str(&format!(
                    "\nStep {} · {} instructions: {}\n",
                    entry.id,
                    meta(entry.tab).label,
                    value.trim()
                ));
            }
        }
        result.push_str(&format!("\nPlan independent steps in parallel. Never infer dependencies from display order. Preserve explicit after edges as direct task dependencies. Map each unique id to exactly one task in contract.steps. For required-output, produce a typed contract.outputs entry or specialist producesAssets entry whose id equals the step UUID. For required-method, assign the single selected registered tool in contract.methods to a permitted role. Use separate tasks for repeated required invocations. For preferred-method, prefer the listed tools where permitted or supply a verified alternative. For manual-review, add owner-review to checks and describe the exact handoff. Never perform a user action or infer payment or approval. Keep all role, project, budget and platform limits.{STEPS}"));
        let mut rows = Vec::new();
        for (i, entry) in self.rows.iter().enumerate() {
            let tab = entry.tab;
            let all = tools(tab).unwrap_or_default();
            let names = if entry.mode == Intent::RequiredMethod {
                &all[entry.method..entry.method + 1]
            } else {
                all
            };
            let action = handoff(tab)
                .map(|help| format!("{MANUAL}{help}."))
                .unwrap_or_else(|| names.join(", "));
            result.push_str(&format!("{}. {} — {}\n", i + 1, meta(tab).label, action));
            rows.push(Step {
                id: entry.id,
                module: meta(tab).id.to_owned(),
                tools: names.iter().map(|v| v.to_string()).collect(),
                intent: entry.mode,
                after: if entry.after && i > 0 {
                    Some(self.rows[i - 1].id)
                } else {
                    None
                },
            });
        }
        result.push_str(MANIFEST);
        result.push_str(
            &serde_json::to_string(&rows).expect("workflow steps contain only UUIDs and strings"),
        );
        result.push('\n');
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
    fn repeated_steps_keep_their_notes_order_and_intent() {
        let mut path = ModulePath::default();
        path.add(Tab::Levels);
        path.add(Tab::Levels);
        let ids = [path.steps()[0].id, path.steps()[1].id];
        assert_ne!(ids[0], ids[1]);
        path.mode(ids[0]);
        path.order(ids[1]);
        let text = path.draft("Build two rooms", |s| {
            if s.id == ids[0] {
                "seed 77".into()
            } else {
                "seed 44".into()
            }
        });
        let parsed = studio_core::module_path::parse(&text).unwrap();
        assert_eq!(parsed[1].after, Some(ids[0]));
        assert_eq!(parsed[0].intent, Intent::RequiredOutput);
        assert!(text.contains(&format!("{} · Levels instructions: seed 77", ids[0])));
        assert!(text.contains(&format!("{} · Levels instructions: seed 44", ids[1])));
        path.remove(ids[0]);
        let parsed = studio_core::module_path::parse(&path.request("Build one")).unwrap();
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, ids[1]);
        assert!(parsed[0].after.is_none());
    }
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
            assert!(risks.iter().any(|s| s.contains(meta(t.tab).label)), "{t:?}");
        }
    }
}
