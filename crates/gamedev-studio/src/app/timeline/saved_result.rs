//! One selected, saved event per workspace. Never send its arguments to the
//! form, load an attachment named inside it or re-run a tool to fill a gap.
use super::*;
use crate::app::editor::result_report::{recorded_result, Document, Request};
use std::sync::Weak;
use studio_core::{engine::Studio, Role};

pub(super) struct Recorded {
    project: Weak<Studio>,
    controls: Weak<()>,
    thread: String,
    id: i64,
    role: Role,
    report: Result<Document, String>,
}

impl Recorded {
    pub(super) fn retained(&self, before: &[TimelineEvent], after: &[TimelineEvent]) -> bool {
        crate::app::editor::result_report::retained(before, after, self.id, &self.thread)
    }

    fn current(&self, app: &StudioApp) -> bool {
        let t = &app.timeline_ui;
        app.tab == crate::app::Tab::Blueprint
            && t.view.shows(self.id, EventKind::ToolCall)
            && t.thread.as_deref() == Some(self.thread.as_str())
            && t.view.current(&self.controls)
            && app.model.selected_idea.as_deref() == Some(t.idea.as_str())
            && t.threads.iter().any(|th| {
                th.thread_id == self.thread
                    && th.role == self.role
                    && th.idea.as_ref() == Some(&t.idea)
            })
            && app.backend.studio().is_some_and(|s| {
                app.workspace_ui.owns_draft(&s)
                    && self.project.ptr_eq(&Arc::downgrade(&s))
                    && app
                        .backend
                        .engines
                        .active()
                        .is_some_and(|active| Arc::ptr_eq(&s, &active))
            })
    }
}

fn browse(app: &mut StudioApp, request: &Request, cx: &mut Context<StudioApp>) {
    if !app
        .timeline_ui
        .saved_result
        .as_ref()
        .is_some_and(|r| r.current(app))
    {
        return;
    }
    if app
        .timeline_ui
        .saved_result
        .as_mut()
        .and_then(|row| row.report.as_mut().ok())
        .is_some_and(|doc| doc.apply(request))
    {
        cx.notify();
    }
}

fn note(text: impl Into<SharedString>) -> gpui::Div {
    div()
        .p_2()
        .rounded_md()
        .bg(rgb(BG))
        .text_xs()
        .text_color(rgb(MUTED))
        .child(text.into())
}

impl StudioApp {
    pub(super) fn saved_tool_result(
        &mut self,
        e: &TimelineEvent,
        thread: Option<&ThreadInfo>,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let t = &self.timeline_ui;
        let Some(project) = self.backend.studio().filter(|s| {
            self.workspace_ui.owns_draft(s)
                && t.recorded_by.ptr_eq(&Arc::downgrade(s))
                && self
                    .backend
                    .engines
                    .active()
                    .is_some_and(|active| Arc::ptr_eq(s, &active))
        }) else {
            return note("Reopen this project to inspect its recorded result.");
        };
        let Some(thread) = thread.filter(|th| {
            t.view.shows(e.id, EventKind::ToolCall)
                && th.thread_id == e.thread_id
                && t.thread.as_ref() == Some(&e.thread_id)
                && th.idea.as_ref() == Some(&t.idea)
                && self.model.selected_idea.as_ref() == Some(&t.idea)
        }) else {
            return note("Select the original tool event to inspect its recorded result.");
        };
        if !t.saved_result.as_ref().is_some_and(|r| r.current(self)) {
            // Decode once per selection. The stored timeline cap is 12 KiB.
            // Do not infer a successful job from the transport status.
            let report = recorded_result(&e.title, &e.body, e.truncated, e.status.as_deref()==Some("completed"), thread.role)
                .map_err(str::to_owned)
                .and_then(|body| Document::history(body).map_err(|why| {
                    format!("Recorded text · {} bytes · {} lines. {why} Inputs and free text are hidden.",
                        body.len(), body.lines().count())
                }));
            self.timeline_ui.saved_result = Some(Recorded {
                project: Arc::downgrade(&project),
                controls: t.view.ticket(),
                thread: e.thread_id.clone(),
                id: e.id,
                role: thread.role,
                report,
            });
        }
        match &self.timeline_ui.saved_result.as_ref().unwrap().report {
            Ok(document) => document.view(&self.nav.workflow_controls, browse, cx),
            Err(message) => note(message.clone()),
        }
    }
}
