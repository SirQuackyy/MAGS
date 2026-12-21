//! Extra assertions on the explicitly disconnected two-Studio Chat replay.
//! The two Studio databases are real. Last scenes are simulated labels.
use super::*;
use anyhow::{ensure, Result};
use studio_core::{config::ProjectEntry, engine::Studio, workspace};

impl StudioApp {
    pub(in crate::app) fn populated_home_fixture(
        &mut self,
        owner: &Arc<Studio>,
        other: &Arc<Studio>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        ensure!(
            self.backend.config().projects.is_empty()
                && self.workspace_ui.owns_draft(owner)
                && self.workspace_section_key() == "Projects"
                && self.tab == Tab::Workspace
                && self
                    .backend
                    .studio()
                    .is_some_and(|s| Arc::ptr_eq(&s, owner))
        );
        let home = PathBuf::from(std::env::var_os("HOME").unwrap_or_default());
        let names = ["Alpha", "Beta"].map(|label| home.join(label).join("Pier"));
        let active = &owner.paths.root;
        let recent = &other.paths.root;
        ensure!(active != recent && names.contains(active) && names.contains(recent));
        let mut statuses = Vec::new();
        let now = studio_core::db::now_ms();
        for s in [owner, other] {
            let path = s.paths.root.clone();
            let scene = if path == names[0] {
                "Assets/Beach.unity"
            } else {
                "Assets/Cave.unity"
            };
            self.workspace_ui
                .last_scenes
                .insert(path.clone(), scene.into());
            statuses.push(workspace::project_status(
                &ProjectEntry {
                    name: "Pier".into(),
                    path,
                },
                Some((s.as_ref(), Arc::ptr_eq(s, owner), now)),
                workspace::today_start_ms(),
                false,
            ));
        }
        self.workspace_ui.totals = workspace::totals(&statuses);
        self.workspace_ui.statuses = statuses;
        self.workspace_ui.loaded_ms = now;
        let ui = &self.workspace_ui;
        let shown = quick_switch(&ui.statuses, 4);
        ensure!(
            ui.totals.projects == 2
                && ui.totals.open_engines == 2
                && shown.len() == 1
                && shown[0].root == *recent
                && ui.drafts.get(recent).is_some_and(|d| d.unfinished())
                && !self.prompt.read(cx).text.is_empty()
                && !ui.drafts.contains_key(active)
        );
        ensure!(
            ui.last_scenes[recent] != ui.last_scenes[active]
                && super::recent_title(shown[0], &ui.statuses)
                    == if recent == &names[0] {
                        "Pier · Alpha"
                    } else {
                        "Pier · Beta"
                    }
        );
        cx.notify();
        Ok(())
    }
}
