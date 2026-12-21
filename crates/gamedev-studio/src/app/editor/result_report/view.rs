use super::*;
#[cfg(debug_assertions)]
mod input;
use crate::app::StudioApp;
use crate::widgets::{button, theme::*};
use gpui::{div, prelude::*, rgb, Context, Div};

type Dispatch = fn(&mut StudioApp, &Request, &mut Context<StudioApp>);

impl Document {
    pub(in crate::app) fn view(
        &self,
        visit: &Arc<()>,
        dispatch: Dispatch,
        cx: &Context<StudioApp>,
    ) -> Div {
        let listen = |action| {
            let pressed = self.painted(action, visit);
            cx.listener(move |s, _: &gpui::ClickEvent, w, cx| {
                let Some(request) = pressed.current(&s.nav.workflow_controls) else {
                    return;
                };
                if w.pending_input().is_some() || (s.editor_visible() && !s.editor_unobstructed()) {
                    return;
                }
                dispatch(s, request, cx);
            })
        };
        let (value, path) = self.current();
        let count = length(value);
        let pages = self.pages();
        let page = self.page;
        let fields = self.json.is_none();
        let mut controls = div().flex().flex_wrap().gap_1().items_center();
        for (index, (title, action, visible)) in [
            ("Root", Action::Root, !self.path.is_empty()),
            ("Up", Action::Up, !self.path.is_empty()),
            (
                if fields { "JSON" } else { "Fields" },
                Action::Json,
                value.is_array() || value.is_object(),
            ),
            ("First", Action::First, page > 1),
            ("Previous", Action::Prev, page > 0),
            ("Next", Action::Next, page + 1 < pages),
            ("Last", Action::Last, page + 2 < pages),
        ]
        .into_iter()
        .enumerate()
        {
            if !visible {
                continue;
            }
            let control = button(("result-navigation", index), title, MUTED)
                .tab_index(0)
                .focus(|d| d.border_color(rgb(ACCENT)).bg(rgb(PANEL2)))
                .on_click(listen(action));
            #[cfg(debug_assertions)]
            let control = input::measure(control, action, cx);
            controls = controls.child(control);
        }
        let heading = if self.mode == Mode::History {
            "Recorded result"
        } else {
            "Local JSON snapshot"
        };
        let mut card = div()
            .tab_group()
            .flex()
            .flex_col()
            .flex_none()
            .min_w_0()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(PANEL))
            .text_xs()
            .text_color(rgb(TEXT))
            .child(
                div()
                    .text_color(rgb(ACCENT))
                    .child(format!("{heading}  ·  Read only")),
            )
            .child(div().text_color(rgb(MUTED)).child(format!(
                "{}  ·  Page {} of {}  ·  {} hidden",
                if fields {
                    summary(value)
                } else {
                    "Normalized JSON".into()
                },
                page + 1,
                pages,
                self.hidden
            )))
            .child(
                div()
                    .id("result-breadcrumb")
                    .truncate()
                    .child(bounded(&path, 108))
                    .tooltip(crate::app::perf::tip(path)),
            )
            .when(self.path.is_empty() && fields, |d| {
                d.children(self.shader.as_ref().map(shader::ShaderCheck::view))
                    .children(self.mesh_audit.as_ref().map(mesh_audit::MeshAudit::view))
                    .children(self.readiness.as_ref().map(readiness::Readiness::view))
                    .children(self.system_kits.as_ref().map(system_kits::KitList::view))
                    .children(self.usage.as_ref().map(usage::SavedUsage::view))
                    .children(self.jam_schedule.as_ref().map(jam_schedule::SavedSchedule::view))
                    .children(self.backlog.as_ref().map(backlog::SavedBacklog::view))
            })
            .child(controls);
        if let Some(text) = &self.json {
            card = card.child(
                div()
                    .id("result-json")
                    .overflow_x_scroll()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(BG))
                    .font_family(MONO)
                    .child(text[page].clone()),
            );
        } else if count == 0 {
            card = card.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("This collection is empty."),
            );
        } else {
            for i in page * ROWS..((page + 1) * ROWS).min(count) {
                let Some((key, child)) = entry(value, i) else {
                    continue;
                };
                let detail = summary(child);
                let field = div()
                    .id(("result-field", i))
                    .tab_index(0)
                    .flex()
                    .flex_col()
                    .min_w_0()
                    .gap_px()
                    .p_2()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BG))
                    .bg(rgb(BG))
                    .hover(|d| d.bg(rgb(PANEL2)))
                    .focus(|d| d.border_color(rgb(ACCENT)).bg(rgb(PANEL2)))
                    .cursor_pointer()
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_color(rgb(ACCENT))
                                    .child(key),
                            )
                            .child("›"),
                    )
                    .child(div().truncate().child(detail))
                    .on_click(listen(Action::Open(i)));
                #[cfg(debug_assertions)]
                let field = input::measure(field, Action::Open(i), cx);
                card = card.child(field);
            }
        }
        card.child(div().text_color(rgb(MUTED)).child(if self.mode==Mode::History {
            "Inputs, free text and unrecognized fields are withheld. This record does not verify a live result."
        } else {
            "Sensitive fields are hidden. Values come from the loaded file. Refresh to inspect changes."
        }))
    }
}
