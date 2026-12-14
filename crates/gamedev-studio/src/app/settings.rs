//! Settings: everything in `%APPDATA%\gamedev-studio\config.toml`, editable in-app.

use super::StudioApp;
use crate::widgets::{button, primary, theme::*, TextInput};
use gpui::{div, prelude::*, rgb, Context, Entity, SharedString};
use studio_core::config::StudioConfig;
use studio_core::events::Level;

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
            unity_path: input(cx, r"Auto-detect from Unity Hub", cfg.unity.editor_path.as_ref().map(|p| p.display().to_string()).unwrap_or_default()),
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
    // Bind the control to the project it was rendered for, even during a project switch.
    pub(super) fn tool_mode_button(&self, id: &'static str, studio: std::sync::Arc<studio_core::engine::Studio>, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let on = studio.auto_accept_tools();
        button(id, if on { "Auto-accept on · Turn off" } else { "Auto-accept all project tools" }, WARN)
            .on_click(cx.listener(move |this, _, _, cx| {
                if !this.backend.studio().is_some_and(|active| std::sync::Arc::ptr_eq(&active, &studio)) { return; }
                if let Err(error) = studio.set_auto_accept_tools(!on) {
                    this.backend.log(Level::Error, "tools", format!("Tool approval setting failed. {error:#}"));
                }
                cx.notify();
            }))
    }

    fn project_session(&self, root: &std::path::Path, action: &'static str) {
        if !self.backend.studio().is_some_and(|s| s.paths.root == root) { return; }
        let cfg = self.backend.config();
        let Some(adapter) = cfg.harness.studio_mcp_exe.as_ref().filter(|path| {
            studio_core::config::studio_config_dir().is_some_and(|dir| trusted_adapter(path, &dir))
        }).cloned() else {
            self.backend.log(Level::Warn, "sync", "Pair this project with a compatible service adapter first. Local tools remain available.");
            return;
        };
        let root = root.to_owned();
        let b = self.backend.clone();
        b.log(Level::Info, "sync", if action == "stop" { "Requesting disconnect." } else { "Checking project pairing. Complete sign-in in your browser if requested." });
        self.backend.spawn("sync", async move {
            use tokio::io::{AsyncBufReadExt, BufReader};
            use std::process::Stdio;
            let mut child = studio_proc::tokio_command(&adapter)
                .args(["--mags-session", action]).arg(&root).arg(std::process::id().to_string())
                .current_dir(adapter.parent().unwrap()).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null())
                .spawn()?;
            let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
            while let Some(line) = lines.next_line().await? {
                // Never relay raw adapter output, credentials, URLs or filenames to the event log.
                match line.as_str() {
                    "MAGS_CONNECTED" => b.log(Level::Info, "sync", "Project connected. Local tools have priority."),
                    "MAGS_SYNCED" => b.log(Level::Info, "sync", "Project checkpoint verified."),
                    "MAGS_CONFLICT" => b.log(Level::Warn, "sync", "Conflicting edits. Check both devices before resuming."),
                    "MAGS_RETRY" => b.log(Level::Warn, "sync", "Checkpoint incomplete. Keeping local edits and retrying."),
                    "MAGS_UNPAIRED" => b.log(Level::Warn, "sync", "This project has no saved pairing. Enable it through your service adapter."),
                    "MAGS_ACTIVE" => b.log(Level::Info, "sync", "A session is already active for this project."),
                    _ => {}
                }
            }
            anyhow::ensure!(child.wait().await?.success(), "Session request failed. Check pairing, sign-in, branch and adapter version.");
            b.log(Level::Info, "sync", "Session request finished.");
            Ok(())
        });
    }

    pub(super) fn settings_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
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
        let plugins = self.plugins_section(cx);
        let voice = self.voice_settings_section(cx);
        let runners = self.runners_section(cx);
        let local_models = self.local_models_section(cx);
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
        let model_routes = self.models_section(cx);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "Configuration file · {}",
                StudioConfig::default_path().map(|p| p.display().to_string()).unwrap_or_default()
            )))
            .child(sections.panel("Save changes")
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
                this.local_models_commit(&mut c, cx);
                match c.validate() {
                    Ok(()) => {
                        this.backend.save_config(c.clone());
                        this.settings.draft = c;
                        this.backend.log(Level::Info, "settings", "saved (max-parallel changes apply after reopening the project)");
                    }
                    Err(e) => this.backend.log(Level::Error, "settings", format!("{e:#}")),
                }
                cx.notify();
            }))))
            .when_some(self.backend.studio(), |d, studio| d.child(sections.panel("Tool approvals")
                .child(div().text_sm().text_color(rgb(TEXT)).child(format!("Current project · {}", studio.paths.root.display())))
                .child(div().text_xs().text_color(rgb(WARN)).child("Applies immediately to pending and future MCP calls, including edits, code execution and tools that use provider credits. Only enable this for a trusted project."))
                .child(div().flex().child(self.tool_mode_button("settings-tool-mode", studio, cx)))
                .child(div().text_xs().text_color(rgb(MUTED)).child("Saved on this device. Sign-ins, sandbox permissions and budget stops stay separate. Configure plan, asset and merge rules under Automation."))))
            .when_some(self.backend.studio(), |d, studio| {
                let root = studio.paths.root.clone();
                let once = root.clone();
                let stop = root.clone();
                d.child(sections.panel("Project sync")
                    .child(div().text_sm().text_color(rgb(TEXT)).child(format!("Active folder · {}", root.display())))
                    .child(div().text_xs().text_color(rgb(MUTED)).child("Requires a paired adapter. Sync exchanges source files and assets. A connected session can use paid hosted tools when local execution fails. Check Activity for results."))
                    .child(div().flex().flex_wrap().gap_2()
                        .child(button("sync-start", "Connect", ACCENT).on_click(cx.listener(move |this, _, _, _| this.project_session(&root, "watch"))))
                        .child(button("sync-once", "Sync once", MUTED).on_click(cx.listener(move |this, _, _, _| this.project_session(&once, "sync"))))
                        .child(button("sync-stop", "Disconnect", MUTED).on_click(cx.listener(move |this, _, _, _| this.project_session(&stop, "stop"))))))
            })
            .child(sections.panel("Default model")
                .child(div().flex().flex_wrap().gap_1().children(default_models))
                .when(models.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Sign in (Setup tab) to load the models your subscription offers."))))
            .child(sections.panel("Reasoning")
                .child(div().flex().flex_wrap().gap_2().children(efforts)))
            .child(sections.panel("Agent models")
                .child(model_routes))
            .child(sections.panel("Local models")
                .child(local_models))
            .child(sections.panel("Unity")
                .child(crate::app::desk::field("Unity editor path", self.settings.unity_path.clone()))
                .child(crate::app::desk::field("Build output folder", self.settings.build_dir.clone())))
            .child(sections.panel("Execution limits")
                .child(div().flex().flex_wrap().gap_2().child(crate::app::desk::field("Concurrent agents", self.settings.parallel.clone())).child(crate::app::desk::field("Stall timeout (seconds)", self.settings.lease.clone())).child(crate::app::desk::field("Retries per task", self.settings.retries.clone())))
                .child(crate::app::desk::field("Worktree cache limit (GB)", self.settings.seed_gb.clone()))
                .child(crate::app::desk::field("Auto-approval patterns", self.settings.auto_approve.clone()))
                .child(div().flex().flex_col().gap_1().children(toggles)))
            .child(sections.panel("Automation")
                .child(div().flex().flex_wrap().gap_2().child(crate::app::desk::field("Parallel features", self.settings.ap_parallel.clone())).child(crate::app::desk::field("Script limit", self.settings.ap_scripts.clone())).child(crate::app::desk::field("Asset limit", self.settings.ap_assets.clone())))
                .child(div().flex().flex_col().gap_1().children(ap_toggles)))
            .child(sections.panel("Budget")
                .child(budgets))
            .child(sections.panel("Capabilities")
                .child(capabilities))
            .child(sections.panel("Plugins")
                .child(plugins))
            .child(sections.panel("Voice")
                .child(voice))
            .child(sections.panel("Asset library")
                .child(crate::app::desk::field("Asset folders", self.settings.lib_folders.clone()))
                .child(div().flex().items_center().gap_1().child(crate::app::desk::field("Download limit (MB)", self.settings.lib_mb.clone())).child(div().text_xs().text_color(rgb(MUTED)).child("default resolution")).children(resolutions))
                .child(div().flex().flex_col().gap_1().children(lib_toggles)))
            .child(sections.panel("Runners")
                .child(runners))
            .child(sections.panel("Updates")
                .child(updates))
    }
}

fn trusted_adapter(path: &std::path::Path, dir: &std::path::Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else { return false };
    let Some(id) = name.strip_prefix("mags-route-").and_then(|n| n.strip_suffix(std::env::consts::EXE_SUFFIX)) else { return false };
    path.is_absolute() && path.parent() == Some(dir) && id.len() == 12
        && id.bytes().all(|c| c.is_ascii_hexdigit())
        && path.symlink_metadata().is_ok_and(|m| m.is_file())
}

#[cfg(test)]
mod project_session_tests {
    use super::*;
    #[test]
    fn only_the_registered_user_adapter_is_a_session_target() {
        let dir = std::env::temp_dir().join(format!("mags-route-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("mags-route-012345abcdef{}", std::env::consts::EXE_SUFFIX));
        std::fs::write(&path, b"fixture").unwrap();
        assert!(trusted_adapter(&path, &dir));
        assert!(!trusted_adapter(&path, dir.parent().unwrap()));
        assert!(!trusted_adapter(&dir.join("unrelated"), &dir));
        std::fs::remove_file(path).unwrap();
        let _ = std::fs::remove_dir(dir);
    }
}
