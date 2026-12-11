//! Settings: everything in `%APPDATA%\gamedev-studio\config.toml`, editable in-app.

use super::StudioApp;
use crate::widgets::{button, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, rgb, Context, Entity, SharedString};
use studio_core::config::StudioConfig;
use studio_core::events::Level;
use studio_core::roles::ALL_ROLES;

pub struct SettingsForm {
    pub unity_path: Entity<TextInput>,
    pub build_dir: Entity<TextInput>,
    pub parallel: Entity<TextInput>,
    pub lease: Entity<TextInput>,
    pub retries: Entity<TextInput>,
    pub seed_gb: Entity<TextInput>,
    pub auto_approve: Entity<TextInput>,
    pub ap_parallel: Entity<TextInput>,
    pub ap_scripts: Entity<TextInput>,
    pub ap_assets: Entity<TextInput>,
    pub lib_folders: Entity<TextInput>,
    pub lib_mb: Entity<TextInput>,
    pub update_repo: Entity<TextInput>,
    pub draft: StudioConfig,
}

fn input(cx: &mut Context<StudioApp>, placeholder: &str, value: String) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut t = TextInput::new(cx, placeholder, false);
        t.text = value;
        t
    })
}

impl SettingsForm {
    pub fn new(cfg: &StudioConfig, cx: &mut Context<StudioApp>) -> Self {
        Self {
            unity_path: input(cx, r"Unity.exe path (auto-detected from Unity Hub)", cfg.unity.editor_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default()),
            build_dir: input(cx, "Build output folder (relative to project)", cfg.unity.build_output_dir.clone()),
            parallel: input(cx, "Max agents running at once", cfg.harness.max_parallel_agents.to_string()),
            lease: input(cx, "Stall lease (seconds)", cfg.harness.lease_secs.to_string()),
            retries: input(cx, "Retries per task", cfg.harness.max_task_retries.to_string()),
            seed_gb: input(cx, "Seed worktree Library up to N GB (0 = off)", cfg.harness.seed_library_max_gb.to_string()),
            auto_approve: input(cx, "Auto-approve sandbox escalations (regexes, comma separated)", cfg.harness.auto_approve_commands.join(", ")),
            ap_parallel: input(cx, "Autopilot: features at once", cfg.autopilot.max_parallel_features.to_string()),
            ap_scripts: input(cx, "Auto-approve: max scripts", cfg.autopilot.max_scripts.to_string()),
            ap_assets: input(cx, "Auto-approve: max assets", cfg.autopilot.max_assets.to_string()),
            lib_folders: input(
                cx,
                r"Asset pack folders (Kenney, Quaternius, itch bundles…), separated by ;",
                cfg.asset_library.folders.iter().map(|p| p.display().to_string()).collect::<Vec<_>>().join("; "),
            ),
            lib_mb: input(cx, "Max download per fetch (MB)", cfg.asset_library.max_download_mb.to_string()),
            update_repo: input(cx, "Update repository (GitHub owner/name)", cfg.updates.repo.clone()),
            draft: cfg.clone(),
        }
    }
}

impl StudioApp {
    pub(super) fn settings_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let models: Vec<String> = self.backend.codex.lock().unwrap().models.iter().map(|m| m.model.clone()).collect();
        let d = self.settings.draft.clone();
        let toggle = |id: &'static str, label: &'static str, on: bool, f: fn(&mut StudioConfig)| {
            button(id, format!("{}{label}", if on { "● " } else { "○ " }), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                f(&mut this.settings.draft);
                cx.notify();
            }))
        };
        let toggles = vec![
            toggle("s-notif", "Windows notifications", d.harness.notifications, |c| c.harness.notifications = !c.harness.notifications),
            toggle("s-batch", "Allow Unity batch mode when the Editor is closed", d.unity.allow_batch, |c| c.unity.allow_batch = !c.unity.allow_batch),
            toggle("s-presets", "Auto-apply import presets on Accept", d.harness.auto_import_presets, |c| c.harness.auto_import_presets = !c.harness.auto_import_presets),
            toggle("s-pr", "Open PR automatically when QA passes", d.harness.auto_open_pr, |c| c.harness.auto_open_pr = !c.harness.auto_open_pr),
        ];
        let ap_toggles = vec![
            toggle("s-ap-on", "Autopilot enabled (works through the Backlog)", d.autopilot.enabled, |c| c.autopilot.enabled = !c.autopilot.enabled),
            toggle("s-ap-approve", "Auto-approve blueprints with no blocker/major findings within the limits", d.autopilot.auto_approve_blueprints, |c| c.autopilot.auto_approve_blueprints = !c.autopilot.auto_approve_blueprints),
            toggle("s-ap-accept", "Auto-accept assets that passed with zero warnings", d.autopilot.auto_accept_passing_assets, |c| c.autopilot.auto_accept_passing_assets = !c.autopilot.auto_accept_passing_assets),
            toggle("s-ap-merge", "Auto-merge into my project when QA passed and the tree is clean", d.autopilot.auto_merge_to_main, |c| c.autopilot.auto_merge_to_main = !c.autopilot.auto_merge_to_main),
            toggle("s-ap-quick", "Route small tweaks to Quick Edit automatically", d.autopilot.quick_edit_auto, |c| c.autopilot.quick_edit_auto = !c.autopilot.quick_edit_auto),
            toggle("s-ap-stop", "Stop the autopilot after the first failure", d.autopilot.stop_on_failure, |c| c.autopilot.stop_on_failure = !c.autopilot.stop_on_failure),
        ];
        let lib_toggles = vec![
            toggle("s-lib-online", "Search & download free CC0 assets (Poly Haven, ambientCG)", d.asset_library.online, |c| c.asset_library.online = !c.asset_library.online),
            toggle(
                "s-lib-defaults",
                "Also search the Unity Asset Store cache, ~/GameAssets and ~/Downloads",
                d.asset_library.include_default_folders,
                |c| c.asset_library.include_default_folders = !c.asset_library.include_default_folders,
            ),
        ];
        let mut resolutions = vec![];
        for r in ["1k", "2k", "4k"] {
            let on = d.asset_library.default_resolution.eq_ignore_ascii_case(r);
            resolutions.push(button(SharedString::from(format!("res-{r}")), r, if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.settings.draft.asset_library.default_resolution = r.to_string();
                cx.notify();
            })));
        }
        let capabilities = self.capabilities_section(cx);
        let updates = self.updates_section(cx);
        let budgets = self.budget_section(cx);
        let effort_opts = ["default", "low", "medium", "high"];
        let mut efforts = vec![];
        for e in effort_opts {
            let on = d.codex.effort.as_deref().unwrap_or("default") == e;
            efforts.push(button(SharedString::from(format!("eff-{e}")), e, if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.settings.draft.codex.effort = if e == "default" { None } else { Some(e.to_string()) };
                cx.notify();
            })));
        }
        let mut default_models = vec![];
        for m in std::iter::once("default".to_string()).chain(models.iter().cloned()) {
            let on = d.codex.model.clone().unwrap_or_else(|| "default".into()) == m;
            let mm = m.clone();
            default_models.push(button(SharedString::from(format!("dm-{m}")), m.clone(), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.settings.draft.codex.model = if mm == "default" { None } else { Some(mm.clone()) };
                cx.notify();
            })));
        }
        let mut role_rows = vec![];
        for r in ALL_ROLES {
            let current = d.codex.role_models.get(&r).cloned().unwrap_or_else(|| "inherit".into());
            let opts: Vec<String> = std::iter::once("inherit".to_string()).chain(models.iter().cloned()).collect();
            role_rows.push(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().w(gpui::px(150.)).text_xs().text_color(rgb(TEXT)).child(r.display_name()))
                    .child(button(SharedString::from(format!("rm-{}", r.dir())), current.clone(), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                        // cycle through inherit → each model
                        let idx = opts.iter().position(|o| *o == current).unwrap_or(0);
                        let next = opts[(idx + 1) % opts.len()].clone();
                        if next == "inherit" {
                            this.settings.draft.codex.role_models.remove(&r);
                        } else {
                            this.settings.draft.codex.role_models.insert(r, next);
                        }
                        cx.notify();
                    }))),
            );
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "Saved to {}",
                StudioConfig::default_path().map(|p| p.display().to_string()).unwrap_or_default()
            )))
            .child(section("CODEX MODEL"))
            .child(div().flex().flex_wrap().gap_1().children(default_models))
            .when(models.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Sign in (Setup tab) to load the models your subscription offers.")))
            .child(section("REASONING EFFORT"))
            .child(div().flex().gap_1().children(efforts))
            .child(section("PER-AGENT MODEL (click to cycle)"))
            .children(role_rows)
            .child(section("UNITY"))
            .child(self.settings.unity_path.clone())
            .child(self.settings.build_dir.clone())
            .child(section("HARNESS"))
            .child(div().flex().gap_1().child(self.settings.parallel.clone()).child(self.settings.lease.clone()).child(self.settings.retries.clone()))
            .child(self.settings.seed_gb.clone())
            .child(self.settings.auto_approve.clone())
            .child(div().flex().flex_col().gap_1().children(toggles))
            .child(section("AUTOPILOT (Backlog tab)"))
            .child(div().flex().gap_1().child(self.settings.ap_parallel.clone()).child(self.settings.ap_scripts.clone()).child(self.settings.ap_assets.clone()))
            .child(div().flex().flex_col().gap_1().children(ap_toggles))
            .child(budgets)
            .child(capabilities)
            .child(section("ASSET LIBRARY (free CC0 + your packs)"))
            .child(self.settings.lib_folders.clone())
            .child(div().flex().items_center().gap_1().child(self.settings.lib_mb.clone()).child(div().text_xs().text_color(rgb(MUTED)).child("default resolution")).children(resolutions))
            .child(div().flex().flex_col().gap_1().children(lib_toggles))
            .child(updates)
            .child(primary("s-save", "Save settings", OK).on_click(cx.listener(|this, _, _, cx| {
                let mut c = this.settings.draft.clone();
                let read = |e: &Entity<TextInput>, cx: &mut Context<Self>| e.read(cx).text.trim().to_owned();
                let up = read(&this.settings.unity_path, cx);
                c.unity.editor_path = if up.is_empty() { None } else { Some(up.into()) };
                c.unity.build_output_dir = read(&this.settings.build_dir, cx);
                if let Ok(n) = read(&this.settings.parallel, cx).parse() {
                    c.harness.max_parallel_agents = n;
                }
                if let Ok(n) = read(&this.settings.lease, cx).parse() {
                    c.harness.lease_secs = n;
                }
                if let Ok(n) = read(&this.settings.retries, cx).parse() {
                    c.harness.max_task_retries = n;
                }
                if let Ok(n) = read(&this.settings.seed_gb, cx).parse() {
                    c.harness.seed_library_max_gb = n;
                }
                c.harness.auto_approve_commands = read(&this.settings.auto_approve, cx).split(',').map(|s| s.trim().to_owned()).filter(|s| !s.is_empty()).collect();
                if let Ok(n) = read(&this.settings.ap_parallel, cx).parse::<usize>() {
                    c.autopilot.max_parallel_features = n.max(1);
                }
                if let Ok(n) = read(&this.settings.ap_scripts, cx).parse() {
                    c.autopilot.max_scripts = n;
                }
                if let Ok(n) = read(&this.settings.ap_assets, cx).parse() {
                    c.autopilot.max_assets = n;
                }
                c.asset_library.folders =
                    read(&this.settings.lib_folders, cx).split(';').map(|s| s.trim()).filter(|s| !s.is_empty()).map(std::path::PathBuf::from).collect();
                if let Ok(n) = read(&this.settings.lib_mb, cx).parse() {
                    c.asset_library.max_download_mb = n;
                }
                c.updates.repo = read(&this.settings.update_repo, cx);
                match c.validate() {
                    Ok(()) => {
                        this.backend.save_config(c.clone());
                        this.settings.draft = c;
                        this.backend.log(Level::Info, "settings", "saved (max-parallel changes apply after reopening the project)");
                    }
                    Err(e) => this.backend.log(Level::Error, "settings", format!("{e:#}")),
                }
                cx.notify();
            })))
    }
}
