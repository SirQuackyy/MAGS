//! Direct dialogue edits with a file-specific preview and confirmation.
use super::*;
use crate::app::nav::Tab;
use std::sync::{Arc, Weak};
use studio_core::{engine::Studio, narrative::reviewed_ids};

#[derive(Default)]
pub(super) struct State {
    owner: Option<Weak<Studio>>,
    pending: Option<Arc<()>>,
    review: Option<Arc<reviewed_ids::Review>>,
    file: usize,
    line: usize,
    notice: Option<(String, bool)>,
}

impl StudioApp {
    pub(super) fn scope_line_ids(&mut self) {
        let owner = self.backend.studio().map(|studio| Arc::downgrade(&studio));
        let same = match (&self.narrative_ui.ids.owner, &owner) {
            (Some(old), Some(new)) => old.ptr_eq(new),
            (None, None) => true,
            _ => false,
        };
        if !same {
            let ui = &mut self.narrative_ui;
            ui.loaded = false;
            ui.scanning = false;
            ui.report = None;
            ui.story = 0;
            ui.selected = None;
            ui.selected_finding = None;
            ui.plan = None;
            ui.status = None;
            ui.generating = false;
            ui.voice_take = Default::default();
            ui.playback = Default::default();
            self.narrative_ui.ids = State {
                owner,
                ..Default::default()
            };
        }
    }

    fn start_line_id_review(
        &mut self,
        expected: Option<(Arc<reviewed_ids::Review>, usize)>,
        cx: &mut Context<Self>,
    ) {
        if self.tab != Tab::Narrative || !self.editor_visible() {
            return;
        }
        let Some(studio) = self.backend.studio() else {
            return;
        };
        let owner = Arc::downgrade(&studio);
        let state = &mut self.narrative_ui.ids;
        if state.pending.is_some() || state.owner.as_ref().is_none_or(|old| !old.ptr_eq(&owner)) {
            return;
        }
        if let Some((shown, file)) = &expected {
            if *file != state.file || state.review.as_ref().is_none_or(|r| !Arc::ptr_eq(r, shown)) {
                return;
            }
        }
        let visit = Arc::new(());
        let root = studio.paths.root.clone();
        state.pending = Some(visit.clone());
        state.notice = None;
        state.review = None;
        let task = self.backend.rt.spawn_blocking(move || {
            let applied = if let Some((review, file)) = expected {
                Some(reviewed_ids::apply(&root, &review.scripts[file])?)
            } else {
                None
            };
            anyhow::Ok((reviewed_ids::plan(&root), applied))
        });
        cx.spawn(async move |this, cx| {
            let outcome = task.await.unwrap_or_else(|error| Err(error.into()));
            let _ = this.update(cx, |app, cx| {
                let state = &mut app.narrative_ui.ids;
                if state
                    .pending
                    .as_ref()
                    .is_none_or(|r| !Arc::ptr_eq(r, &visit))
                    || !app
                        .backend
                        .studio()
                        .is_some_and(|studio| owner.ptr_eq(&Arc::downgrade(&studio)))
                {
                    return;
                }
                state.pending = None;
                match outcome {
                    Ok((review, applied)) => {
                        state.review = Some(Arc::new(review));
                        state.file = 0;
                        state.line = 0;
                        if let Some(count) = applied {
                            state.notice = Some((
                                format!(
                                    "Added {count} reviewed line ID{}.",
                                    if count == 1 { "" } else { "s" }
                                ),
                                true,
                            ));
                            app.narrative_ui.loaded = false;
                        }
                    }
                    Err(error) => state.notice = Some((error.to_string(), false)),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    pub(super) fn line_id_button(
        &self,
        cx: &mut Context<Self>,
    ) -> Option<gpui::Stateful<gpui::Div>> {
        if !self.editor_visible() {
            return None;
        }
        let busy = self.narrative_ui.ids.pending.is_some();
        let action = button(
            "nv-review-ids",
            if busy {
                "Preparing line IDs…"
            } else {
                "Review line IDs"
            },
            ACCENT,
        )
        .tab_index(0);
        Some(if busy || self.backend.studio().is_none() {
            action.cursor_default().opacity(0.45)
        } else {
            action.on_click(cx.listener(|app, _, _, cx| app.start_line_id_review(None, cx)))
        })
    }

    pub(super) fn line_id_review(&self, cx: &mut Context<Self>) -> Option<gpui::Div> {
        if !self.editor_visible() {
            return None;
        }
        let state = &self.narrative_ui.ids;
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .rounded_md()
            .p_2()
            .bg(rgb(PANEL));
        if let Some((notice, ok)) = &state.notice {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(if *ok { OK } else { WARN }))
                    .child(notice.clone()),
            );
        }
        let Some(review) = state.review.as_ref() else {
            return state.notice.is_some().then_some(panel);
        };
        panel = panel.child(div().text_sm().child("Dialogue line ID review"));
        if !review.manual.is_empty() {
            panel = panel.child(
                div()
                    .text_xs()
                    .text_color(rgb(WARN))
                    .child(format!("{} line(s) need manual IDs.", review.manual.len())),
            );
        }
        let dismiss = review.clone();
        let close = button("nv-dismiss-ids", "Close review", MUTED)
            .tab_index(0)
            .on_click(cx.listener(move |app, _, _, cx| {
                let state = &mut app.narrative_ui.ids;
                if state
                    .review
                    .as_ref()
                    .is_some_and(|r| Arc::ptr_eq(r, &dismiss))
                {
                    state.review = None;
                    cx.notify();
                }
            }));
        let Some(file) = review.scripts.get(state.file) else {
            return Some(
                panel
                    .child(div().text_xs().child("No automatic line IDs to add."))
                    .child(close),
            );
        };
        let file_index = state.file;
        let line_index = state.line;
        panel = panel.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
            "{} · File {} of {}",
            file.path,
            file_index + 1,
            review.scripts.len(),
        )));
        if let Some(line) = file.lines.get(line_index) {
            panel = panel.child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_2()
                    .rounded_sm()
                    .bg(rgb(BG))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "Line {} · Change {} of {}",
                        line.line,
                        line_index + 1,
                        file.lines.len(),
                    )))
                    .child(div().text_sm().child(line.text.clone()))
                    .child(div().text_xs().text_color(rgb(OK)).child(format!(
                        "{} {}",
                        if line.above {
                            "Insert above"
                        } else {
                            "Append tag"
                        },
                        line.tag,
                    ))),
            );
        }
        let mut navigation = div().flex().flex_wrap().gap_1();
        for (id, title, next_file, next_line) in [
            (
                "nv-prev-id-file",
                "Previous file",
                file_index.checked_sub(1),
                None,
            ),
            (
                "nv-next-id-file",
                "Next file",
                (file_index + 1 < review.scripts.len()).then_some(file_index + 1),
                None,
            ),
            (
                "nv-prev-id-line",
                "Previous change",
                None,
                line_index.checked_sub(1),
            ),
            (
                "nv-next-id-line",
                "Next change",
                None,
                (line_index + 1 < file.lines.len()).then_some(line_index + 1),
            ),
        ] {
            let control = button(id, title, MUTED).tab_index(0);
            let shown = review.clone();
            navigation = navigation.child(if next_file.is_some() || next_line.is_some() {
                control.on_click(cx.listener(move |app, _, _, cx| {
                    let state = &mut app.narrative_ui.ids;
                    if state.file != file_index
                        || state.line != line_index
                        || state
                            .review
                            .as_ref()
                            .is_none_or(|r| !Arc::ptr_eq(r, &shown))
                    {
                        return;
                    }
                    if let Some(file) = next_file {
                        state.file = file;
                        state.line = 0;
                    } else if let Some(line) = next_line {
                        state.line = line;
                    }
                    cx.notify();
                }))
            } else {
                control.cursor_default().opacity(0.45)
            });
        }
        let shown = review.clone();
        Some(
            panel.child(navigation).child(
                div().flex().flex_wrap().gap_1().child(close).child(
                    button(
                        "nv-apply-reviewed-ids",
                        format!(
                            "Apply {} ID{} to this file",
                            file.lines.len(),
                            if file.lines.len() == 1 { "" } else { "s" }
                        ),
                        ACCENT,
                    )
                    .tab_index(0)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        app.start_line_id_review(Some((shown.clone(), file_index)), cx);
                    })),
                ),
            ),
        )
    }
}
