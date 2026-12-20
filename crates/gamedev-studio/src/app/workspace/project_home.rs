//! Project and context entry points stay in the existing Workspace dock.
use super::super::editor::{shortcuts::Command, Panel};
use super::*;
use std::sync::Arc;

#[cfg(debug_assertions)]
mod lab;

// A short disambiguator is visible without hovering. The exact path still
// owns the action and remains available in the tooltip.
fn recent_title(entry: &ProjectStatus, statuses: &[ProjectStatus]) -> String {
    if statuses
        .iter()
        .any(|other| other.exists && other.name == entry.name && other.root != entry.root)
    {
        if let Some(parent) = entry.root.parent().and_then(|dir| dir.file_name()) {
            return format!("{} · {}", entry.name, parent.to_string_lossy());
        }
    }
    entry.name.clone()
}

pub(super) fn setup_blocker(entry: &ProjectStatus) -> Option<&'static str> {
    if !entry.exists {
        return Some("Folder missing");
    }
    if entry.unity_version.is_none() {
        return Some("Unity version file missing");
    }
    if !entry.initialized {
        return Some("Studio setup needed");
    }
    None
}

impl StudioApp {
    #[cfg(debug_assertions)]
    pub(in crate::app) fn home_lab_empty(&self) -> bool {
        self.backend.studio().is_none()
            && self.backend.config().projects.is_empty()
            && self.workspace_ui.statuses.is_empty()
            && self.workspace_ui.last_scenes.is_empty()
            && self.workspace_ui.totals.projects == 0
    }

    pub(in crate::app) fn show_project_picker(&mut self, cx: &mut Context<Self>) {
        if !self.editor_visible() || !self.editor_unobstructed() {
            return;
        }
        self.editor_command(Command::Page(Tab::Workspace), cx);
        if self.tab == Tab::Workspace {
            self.workspace_ui.section = Section::Projects;
            self.refresh_workspace(true, cx);
            cx.notify();
        }
    }

    pub(super) fn recent_projects_dock(&self, cx: &mut Context<Self>) -> gpui::Div {
        let owner = self
            .backend
            .studio()
            .filter(|s| self.workspace_ui.owns_draft(s));
        let active = owner.as_ref().and_then(|studio| {
            self.workspace_ui
                .statuses
                .iter()
                .find(|status| status.active && status.loaded && status.root == studio.paths.root)
        });
        let current = self.project_scene_label();
        let old = owner
            .as_ref()
            .and_then(|s| self.workspace_ui.last_scenes.get(&s.paths.root));
        let scene = match (&current, old) {
            (Some(name), _) => format!("Current scene   ·   {name}"),
            (None, Some(name)) => format!("Last seen in this session   ·   {name}"),
            _ => "No saved scene reported in this session".into(),
        };
        let jump = |id: &'static str, title: &'static str, cmd: Command, cx: &mut Context<Self>| {
            let view = button(id, title, ACCENT)
                .on_click(cx.listener(move |s, _, _, cx| s.editor_command(cmd, cx)));
            #[cfg(debug_assertions)]
            let view = if id == "resume-scene"
                || std::env::var("MAGS_PROJECTS_CHECK").as_deref() == Ok("1")
            {
                Self::home_lab_target(id, view, cx)
            } else {
                view
            };
            view
        };
        let summary = |service: &str| {
            self.model
                .health
                .get(service)
                .map(|p| format!("{:?}", p.state))
                .unwrap_or_else(|| "Unknown".into())
        };
        let queued = self
            .backlog
            .iter()
            .filter(|item| item.status == studio_core::db::BacklogStatus::Queued)
            .count();
        let visit = self.request_visit(cx);
        let draft = visit.is_some();
        let mut dock=div().flex().flex_col().gap_2().p_3().rounded_md().bg(rgb(PANEL2))
            .child(div().flex().items_center().gap_2().flex_wrap()
                .child(div().text_sm().text_color(rgb(TEXT)).child(if draft{"Unsent request"}else{"Current project"}))
                .when_some(visit, |d,ticket| {
                    let click = ticket.clone();
                    d.child(button("resume-request", "Resume draft", ACCENT)
                        .tab_index(0)
                        .focus(|style|style.border_color(rgb(TEXT)))
                        .tooltip(crate::app::perf::tip("Edit the current request in Agent without sending it"))
                        .on_click(cx.listener(move |s, _, w, cx| {
                            if s.workspace_section_key() == "Projects" && s.request_window_ready(w) {
                                s.run_cmd(crate::app::palette::Cmd::ResumeDraft(click.clone()),cx);
                            }
                        }))
                        .on_key_down(cx.listener(move |s, ev:&gpui::KeyDownEvent, w, cx| {
                            if ev.keystroke.key == "enter" && ev.keystroke.modifiers == Default::default()
                                && !ev.prefer_character_input && w.pending_input().is_none() {
                                cx.stop_propagation();
                                if !ev.is_held && s.workspace_section_key() == "Projects" && s.request_window_ready(w) {
                                    s.run_cmd(crate::app::palette::Cmd::ResumeDraft(ticket.clone()),cx);
                                }
                            }
                        })))
                }))
            .child(div().text_xs().text_color(rgb(MUTED)).child(scene))
            .when_some(owner.as_ref().map(|_| self.workspace_repository_labels()), |d, (branch, details)| {
                d.child(div().flex().flex_wrap().items_center().gap_1()
                    .child(div().text_xs().text_color(rgb(TEXT)).child(branch))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(details)))
            })
            .when_some(active, |d, status| {
                let work = format!(
                    "{} running · {} plans to approve · {} assets to review",
                    status.running_agents, status.open_gates, status.pending_reviews
                );
                d.child(div().text_xs().text_color(rgb(MUTED)).child(work))
            })
            .child(div().flex().flex_wrap().gap_1()
                .child(jump("resume-scene","Scene",Command::Panel(Panel::Scene),cx))
                .child(jump("resume-queue","Backlog",Command::Page(Tab::Backlog),cx))
                .child(jump("resume-knowledge","Knowledge",Command::Page(Tab::Knowledge),cx))
                .child(jump("resume-setup","Setup",Command::Page(Tab::Setup),cx)))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{queued} queued   ·   Latest checks   ·   Unity {}   ·   Codex {}   ·   Blender {}",summary("unity"),summary("codex"),summary("blender"))));
        if let Some(owner) = owner {
            let now = studio_core::db::now_ms();
            let projects = quick_switch(&self.workspace_ui.statuses, 4);
            if !projects.is_empty() {
                let policy = self.backend.config().workspace;
                let note = match policy.background {
                    BackgroundPolicy::KeepRunning => "Current tasks keep running",
                    BackgroundPolicy::Pause => "Current turns finish, then pause",
                    BackgroundPolicy::Close => "Switching closes the current engine",
                };
                dock = dock
                    .child(div().text_sm().mt_1().child("Recent projects"))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "{note} · Background limit {}",
                        policy.max_background
                    )));
            }
            for (index, status) in projects.into_iter().enumerate() {
                let dest = status.root.clone();
                let borrowed = Arc::downgrade(&owner);
                if dest == owner.paths.root {
                    continue;
                }
                let draft = self
                    .workspace_ui
                    .drafts
                    .get(&dest)
                    .is_some_and(|d| d.unfinished());
                let when = ago(status.last_activity_ms, now);
                let scene = self
                    .workspace_ui
                    .last_scenes
                    .get(&dest)
                    .and_then(|s| s.rsplit('/').next())
                    .map(|n| format!("   ·   {n}"))
                    .unwrap_or_default();
                let state = if status.loaded { "Open" } else { "Recent" };
                // Folder names can collide. Keep the exact local path available
                // on hover and bind the click to the displayed directory.
                let card = div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_sm()
                            .truncate()
                            .child(recent_title(status, &self.workspace_ui.statuses)),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .truncate()
                            .child(format!(
                                "{state}   ·   {when}{scene}{}",
                                if draft { "   ·   Draft" } else { "" }
                            )),
                    );
                let loaded = status.loaded;
                let ticket = self.backend.loaded_switch(&owner, &dest);
                let tooltip = dest.display().to_string();
                let switch = move |app: &mut StudioApp,
                                   w: &mut gpui::Window,
                                   cx: &mut Context<StudioApp>| {
                    if !w.is_window_active()
                        || cx.active_window() != Some(w.window_handle())
                        || w.pending_input().is_some()
                        || !app
                            .backend
                            .config()
                            .projects
                            .iter()
                            .any(|project| project.path == dest)
                        || app.tab != Tab::Workspace
                        || app.workspace_ui.section != Section::Projects
                        || !app.editor_unobstructed()
                        || !app.backend.studio().is_some_and(|s| {
                            borrowed.ptr_eq(&Arc::downgrade(&s)) && app.workspace_ui.owns_draft(&s)
                        })
                        || !app
                            .workspace_ui
                            .statuses
                            .iter()
                            .any(|s| s.root == dest && s.exists && !s.active && s.loaded == loaded)
                    {
                        return;
                    }
                    // Return focus to the editor before the project card leaves the focus tree.
                    if loaded {
                        if ticket
                            .as_ref()
                            .is_some_and(|t| app.backend.switch_loaded(t))
                        {
                            w.focus(&app.focus, cx);
                        } else {
                            app.backend.log(
                                Level::Warn,
                                "workspace",
                                "Project state changed. Review the refreshed list.",
                            );
                        }
                        app.workspace_ui.loaded_ms = 0;
                        cx.notify();
                    } else if ticket.is_none() && app.backend.engines.get(&dest).is_none() {
                        #[cfg(debug_assertions)]
                        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("thread-switch") {
                            eprintln!("MAGS_THREAD_FAILED unexpected project open");
                            return;
                        }
                        w.focus(&app.focus, cx);
                        app.workspace_switch(dest.clone(), cx);
                    }
                };
                let keyboard = switch.clone();
                let title = if loaded { "Switch" } else { "Open" };
                let control = button(("recent-switch", index as u64), title, ACCENT)
                    .tab_index(0)
                    .focus(|style| style.border_color(rgb(TEXT)))
                    .on_click(cx.listener(move |app, _, w, cx| switch(app, w, cx)))
                    .on_key_down(cx.listener(move |app, event: &gpui::KeyDownEvent, w, cx| {
                        if event.keystroke.key == "enter"
                            && event.keystroke.modifiers == Default::default()
                            && !event.prefer_character_input
                            && w.pending_input().is_none()
                        {
                            cx.stop_propagation();
                            if !event.is_held {
                                keyboard(app, w, cx);
                            }
                        }
                    }));
                #[cfg(debug_assertions)]
                let control =
                    if std::env::var("MAGS_THREAD_PICKER").as_deref() == Ok("1") && index == 0 {
                        Self::home_lab_target("recent-switch", control, cx)
                    } else {
                        control
                    };
                dock = dock.child(
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .child(
                            card.id(("recent-label", index as u64))
                                .tooltip(crate::app::perf::tip(tooltip)),
                        )
                        .child(
                            div().flex().flex_col().items_end().gap_1()
                                .child(control)
                                .when_some(setup_blocker(status), |d, blocker| {
                                    d.child(div().text_xs().text_color(rgb(WARN)).child(blocker))
                                }),
                        ),
                );
            }
        }
        dock
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguish_recent_projects_even_when_the_duplicate_is_active() {
        let mut entries = ["Alpha", "Beta"].map(|name| ProjectStatus {
            root: PathBuf::from(name).join("Pier"),
            name: "Pier".into(),
            exists: true,
            ..Default::default()
        });
        entries[0].active = true;
        assert_eq!(recent_title(&entries[1], &entries), "Pier · Beta");
        entries[0].exists = false;
        assert_eq!(recent_title(&entries[1], &entries), "Pier");
    }
}
