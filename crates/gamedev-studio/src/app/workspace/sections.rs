//! A single Workspace route. Only the selected surface handles editor input.
//! The rail sits outside the scroll area so recovery controls remain reachable.
use super::*;
use gpui::{Div, FontWeight};
use std::time::Instant;

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(in crate::app) enum Section {
    #[default]
    Repository,
    Sync,
    Jobs,
    Projects,
}

impl Section {
    const ALL: [Self; 4] = [Self::Repository, Self::Sync, Self::Jobs, Self::Projects];

    fn step(self, forward: bool) -> Self {
        let pos = Self::ALL.iter().position(|v| *v == self).unwrap();
        Self::ALL[(pos + if forward { 1 } else { Self::ALL.len() - 1 }) % Self::ALL.len()]
    }

    fn name(self) -> &'static str {
        match self {
            Self::Repository => "Git & LFS",
            Self::Sync => "Sync & devices",
            Self::Jobs => "Cloud jobs",
            Self::Projects => "Projects",
        }
    }
}

impl WorkspaceUi {
    pub(in crate::app) fn browsing_repository(&self) -> bool {
        self.section == Section::Repository
    }
    pub(in crate::app) fn open_repository(&mut self) {
        self.section = Section::Repository;
    }
}

impl StudioApp {
    pub(in crate::app) fn workspace_section_key(&self) -> &'static str {
        if self.tab == Tab::Workspace && self.editor_visible() {
            self.workspace_ui.section.name()
        } else {
            ""
        }
    }

    fn open_workspace_section(&mut self, section: Section, cx: &mut Context<Self>) {
        if self.tab != Tab::Workspace
            || !self.editor_visible()
            || self.workspace_ui.section == section
        {
            return;
        }
        self.workspace_ui.section = section;
        if section == Section::Jobs {
            self.refresh_receipt_history(cx);
        } else if section == Section::Projects {
            self.refresh_workspace(true, cx);
        }
        cx.notify();
    }

    pub(in crate::app) fn cycle_workspace_section(
        &mut self,
        forward: bool,
        cx: &mut Context<Self>,
    ) {
        self.open_workspace_section(self.workspace_ui.section.step(forward), cx);
    }

    pub(in crate::app) fn workspace_offline_services(
        &self,
        jobs: bool,
        cx: &mut Context<Self>,
    ) -> Div {
        let (headline, help, rows) = if jobs {
            (
                "Open a project to see its cloud jobs",
                "Job history follows the paired project. You can still inspect files and Git changes here.",
                [
                    ("Job feed", "No service report"),
                    (
                        "Submission receipts",
                        "Open a project to read its local history",
                    ),
                    ("Queue and budget", "No service settings available"),
                ],
            )
        } else {
            (
                "Choose a project to connect",
                "Open a project, then pair it with the same workspace on your phone.",
                [
                    ("Checkpoint", "No accepted revision reported"),
                    ("Companion", "Device replies have not been checked"),
                    (
                        "Snapshot archive",
                        "Separate from your Git branch and LFS objects",
                    ),
                ],
            )
        };
        let mut content = div()
            .flex()
            .flex_col()
            .gap_2()
            .min_w_0()
            .child(div().text_sm().text_color(rgb(TEXT)).child(headline))
            .child(div().text_xs().text_color(rgb(MUTED)).child(help));
        for (title, detail) in rows {
            content = content.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .p_2()
                    .rounded_sm()
                    .bg(rgb(0x141921))
                    .child(
                        div()
                            .w(px(144.))
                            .text_xs()
                            .text_color(rgb(TEXT))
                            .child(title),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w(px(160.))
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(detail),
                    ),
            );
        }
        let link = |id, text, section, color, cx: &mut Context<Self>| {
            crate::widgets::button(id, text, color).on_click(cx.listener(move |app, _, _, cx| {
                app.open_workspace_section(section, cx);
            }))
        };
        content.child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(link(
                    "offline-projects",
                    "Browse projects",
                    Section::Projects,
                    ACCENT,
                    cx,
                ))
                .child(link(
                    "offline-branch",
                    "View Git & LFS",
                    Section::Repository,
                    MUTED,
                    cx,
                )),
        )
    }

    pub(in crate::app) fn workspace_rail(&self, cx: &mut Context<Self>) -> Option<Div> {
        if self.tab != Tab::Workspace || !self.editor_visible() {
            return None;
        }
        let (sync, jobs) = self.workspace_service_labels();
        let (repo, changes) = self.workspace_repository_labels();
        let projects = if self.workspace_ui.loaded_ms > 0 {
            format!(
                "{} open · {} tracked",
                self.workspace_ui.totals.open_engines, self.workspace_ui.totals.projects
            )
        } else {
            "Project library".to_owned()
        };
        let labels = [repo, sync, jobs, projects];
        let mut rail = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .p_1()
            .min_w_0()
            .bg(rgb(0x141921));
        for (i, (section, subtitle)) in Section::ALL.into_iter().zip(labels).enumerate() {
            let active = section == self.workspace_ui.section;
            rail = rail.child(
                div()
                    .id(("workspace-section", i))
                    .flex_1()
                    .min_w(px(126.))
                    .flex()
                    .flex_col()
                    .gap_1()
                    .px_2()
                    .py_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .bg(rgb(if active { 0x223c60 } else { 0x1c222d }))
                    .border_b_2()
                    .border_color(rgb(if active { 0x679dff } else { 0x242c39 }))
                    .hover(|d| d.bg(rgb(0x293951)))
                    .child(
                        div()
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(if active { ACCENT } else { TEXT }))
                            .child(section.name()),
                    )
                    .child(
                        div()
                            .text_xs()
                            .truncate()
                            .text_color(rgb(MUTED))
                            .child(subtitle),
                    )
                    .on_click(cx.listener(move |app, _, w, cx| {
                        w.focus(&app.focus, cx);
                        app.open_workspace_section(section, cx);
                    })),
            );
        }
        let mut header = div().flex_none().flex().flex_col().child(rail);
        if self.workspace_ui.browsing_repository() {
            header = header.child(
                div()
                    .px_2()
                    .py_1()
                    .text_xs()
                    .text_color(rgb(MUTED))
                    .child(changes),
            );
        }
        Some(header)
    }
}

pub(in crate::app) fn age(value: Option<Instant>) -> String {
    match value.map(|t| t.elapsed().as_secs()) {
        None => "not checked".to_owned(),
        Some(n) if n < 60 => format!("{n}s ago"),
        Some(n) if n < 3600 => format!("{}m ago", n / 60),
        Some(n) => format!("{}h ago", n / 3600),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn workspace_reaches_all_sections_in_either_direction_and_resets_for_git_handoff() {
        let mut ui = WorkspaceUi::default();
        for section in Section::ALL {
            assert_eq!(ui.section, section);
            assert_eq!(section.step(true).step(false), section);
            assert_eq!(ui.browsing_repository(), section == Section::Repository);
            ui.section = section.step(true);
        }
        assert!(ui.browsing_repository());
        ui.section = Section::Jobs;
        ui.open_repository();
        assert!(ui.browsing_repository());
    }
}
