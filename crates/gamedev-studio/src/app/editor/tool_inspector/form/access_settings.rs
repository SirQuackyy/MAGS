//! Link to an existing section. Navigation cannot set a value, start Setup's
//! automatic scan or apply an approval. Keep the source form in memory only.
use super::access::{inspect, Help, Report, Visit};
use super::access_panel::facts;
use super::*;
use gpui::Window;
use studio_core::Role;

impl Help {
    fn page(self) -> Tab {
        match self {
            Self::Runtime | Self::Credentials => Tab::Toolchain,
            Self::Usage => Tab::Usage,
            Self::Library | Self::Unity | Self::Limits | Self::Approvals => Tab::Settings,
        }
    }

    fn section(self) -> Option<&'static str> {
        Some(match self {
            Self::Approvals => "Tool approvals",
            Self::Runtime => "Installed tools",
            Self::Credentials => "Credentials",
            Self::Library => "Asset library",
            Self::Unity => "Unity",
            Self::Limits => "Execution limits",
            Self::Usage => return None, // Token budgets head the page.
        })
    }

    fn title(self) -> &'static str {
        match self {
            Self::Usage => "Usage & budgets",
            Self::Limits => "Unity batch setting",
            Self::Unity => "Unity editor path",
            _ => self.section().unwrap_or("Settings"),
        }
    }
}

fn can_leave(app: &StudioApp, w: &Window) -> bool {
    let e = &app.editor;
    app.editor_visible()
        && app.editor_unobstructed()
        && w.is_window_active()
        && e.windows.main == Some(w.window_handle())
        && e.dock.context == tool_dock::ContextTab::Inputs
        && !e.capture
        && !e.dock.scene_focus
        && e.dock.moving.is_none()
        && e.camera_drag.is_none()
        && e.drag.is_none()
        && e.resizing.is_none()
        && e.delete_review.is_none()
        && !e.components.field_open()
        && !app.build_picker_open()
        && w.pending_input().is_none()
}

fn current(app: &StudioApp) -> Option<(&Form, &Arc<Visit>)> {
    let form = app.editor.tool_form.as_ref()?;
    let visit = form.access_visit.as_ref()?;
    (app.tab == visit.help.page()
        && app.editor.tool_detail.is_none()
        && form.scope.same_project(app)
        && app.backend.studio().is_none_or(|s| {
            app.workspace_ui.owns_draft(&s)
                && app
                    .backend
                    .engines
                    .active()
                    .is_some_and(|active| Arc::ptr_eq(&s, &active))
        })
        && visit.matches(form.access_role, &form.key, &app.editor.dock.visit_token)
        && schema(form.scope.tab, form.scope.tool).is_some())
    .then_some((form, visit))
}

// A new page populates its section anchors during paint. On a slow first
// frame allow one extra tick. Never snap to a different page or open a panel.
fn reveal(
    app: &mut StudioApp,
    w: &mut Window,
    cx: &mut Context<StudioApp>,
    stamp: Weak<Visit>,
    retry: bool,
) {
    let Some((_, current)) = current(app) else {
        return;
    };
    if !can_leave(app, w) || !stamp.ptr_eq(&Arc::downgrade(current)) {
        return;
    }
    let expected = format!("content-{}-", nav::meta(app.tab).id);
    if app.nav.page_key.as_deref() != Some(expected.as_str()) {
        if retry {
            cx.on_next_frame(w, move |s, w, cx| reveal(s, w, cx, stamp, false));
            cx.notify();
        }
        return;
    }
    if let Some(name) = current.help.section() {
        if let Some(anchor) = app.nav.sections.anchor(name) {
            anchor.scroll_to(w, cx);
        }
    } else {
        app.nav.sections.scroll.set_offset(Default::default());
    }
    cx.notify();
}

impl Form {
    pub(super) fn settings_link(
        &self,
        help: Help,
        expected: Report,
        role: Role,
        source: &StudioApp,
        cx: &Context<StudioApp>,
    ) -> impl IntoElement {
        let key = Arc::downgrade(&self.key);
        let click = self.access_click(source);
        let args = self.access_arguments(cx);
        let button = button(
            "tool-access-settings",
            format!("View {}  ↗", help.title()),
            MUTED,
        );
        #[cfg(debug_assertions)]
        let button = favorite_check::access::target("access-settings", button, cx);
        button
            .tooltip(crate::app::perf::tip(
                "Inspect this setting and return to the same inputs. No permissions are changed.",
            ))
            .on_click(cx.listener(move |app, _, w, cx| {
                let Some(form) = Self::access_current(app, &key, &click) else {
                    return;
                };
                let Some(spec) = schema(app.tab, form.scope.tool) else {
                    return;
                };
                if !can_leave(app, w)
                    || form.access_role != Some(role)
                    || form
                        .fields
                        .iter()
                        .any(|f| f.input.read(cx).composition_pending())
                    || form.access_arguments(cx) != args
                    || inspect(spec.id, spec.roles, role, &args, facts(app)) != expected
                {
                    return;
                }
                let destination = help.page();
                app.editor_command(Command::Page(destination), cx);
                if app.tab != destination || app.editor.tool_detail.is_some() {
                    return;
                }
                app.editor.dock.visit(destination);
                let Some(form) = app.editor.tool_form.as_mut() else {
                    return;
                };
                let visit = Arc::new(Visit::new(
                    help,
                    role,
                    &form.key,
                    &app.editor.dock.visit_token,
                ));
                let stamp = Arc::downgrade(&visit);
                form.access_controls = Arc::new(());
                form.access_visit = Some(visit);
                w.focus(&app.pane_focus(w), cx);
                cx.on_next_frame(w, move |app, w, cx| reveal(app, w, cx, stamp, true));
                cx.notify();
            }))
    }
}

pub(in crate::app::editor::tool_inspector) fn back_to_form(
    app: &StudioApp,
    cx: &Context<StudioApp>,
) -> Option<Div> {
    let (form, visit) = current(app)?;
    if !visit.displayed_on(&app.nav.workflow_controls) {
        return None;
    }
    let stamp = Arc::downgrade(visit);
    let back = button("back-to-tool-form", "Return to inputs", ACCENT);
    #[cfg(debug_assertions)]
    let back = favorite_check::access::target("access-back", back, cx);
    Some(
        col()
            .gap_1()
            .p_2()
            .flex_none()
            .rounded_md()
            .bg(rgb(0x10141b))
            .child(label(format!(
                "{} · {}",
                routes::title(app.tab),
                visit.help.section().unwrap_or("Token budgets")
            )))
            .child(form.scope.tool.replace('_', " "))
            .child(label(
                "Your draft stays in this window. Returning does not save settings.",
            ))
            .child(back.on_click(cx.listener(move |app, _, w, cx| {
                let Some((form, visit)) = current(app) else {
                    return;
                };
                if !can_leave(app, w)
                    || !stamp.ptr_eq(&Arc::downgrade(visit))
                    || !visit.displayed_on(&app.nav.workflow_controls)
                {
                    return;
                }
                let destination = (form.scope.tab, form.scope.tool);
                // This is a return to an existing form, not a new Locate command.
                // Do not refresh Setup/remote lists or write the recent-tool list.
                let e = &mut app.editor;
                if let Some(form) = e.tool_form.as_mut() {
                    form.access_visit = None;
                }
                e.release();
                e.dock.leave_asset_row();
                e.dock.visit(destination.0);
                e.dock.context = tool_dock::ContextTab::Inputs;
                e.dock.tree = false;
                e.dock.scene_focus = false;
                e.maximized = false;
                e.tool_detail = Some(destination);
                app.tab = destination.0;
                w.focus(&app.pane_focus(w), cx);
                cx.notify();
            }))),
    )
}
