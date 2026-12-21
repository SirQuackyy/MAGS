use super::{kind_color, Element, ElementKind, Screen, StudioApp, GRID_H, GRID_W};
use crate::widgets::{button, chip, theme::*};
use gpui::{div, prelude::*, relative, rgb, Context, Div, PathPromptOptions};
use std::sync::Arc;
use studio_core::events::Level;

#[derive(Default)]
pub(super) struct ProposalReview {
    request: Option<Arc<()>>,
    pending: Option<Proposal>,
    applied: Option<Proposal>,
    selection: Option<(bool, usize)>,
}

struct Proposal {
    before: Screen,
    elements: Vec<Element>,
}

impl Proposal {
    fn can_apply(&self, selected: Option<&Screen>) -> bool {
        selected == Some(&self.before)
    }

    fn can_revert(&self, selected: Option<&Screen>) -> bool {
        selected
            .is_some_and(|screen| screen.id == self.before.id && screen.elements == self.elements)
    }
}

impl ProposalReview {
    pub(super) fn can_request(&self) -> bool {
        self.request.is_none() && self.pending.is_none()
    }
}

impl StudioApp {
    pub(super) fn ui_flow_from_image(&mut self, cx: &mut Context<Self>) {
        if !self.ui_flow.proposal.can_request() {
            return;
        }
        let (Some(flow), Some(before), Some(studio)) = (
            self.ui_flow.flow.clone(),
            self.ui_flow.selected_screen().cloned(),
            self.backend.studio(),
        ) else {
            return;
        };
        if self.ui_flow.root.as_ref() != Some(&studio.paths.root) {
            return;
        }
        let request = Arc::new(());
        self.ui_flow.proposal.request = Some(request.clone());
        let picker = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Pick a sketch or mock-up of this screen".into()),
        });
        let rt = self.backend.rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let image = match picker.await {
                Ok(Ok(Some(paths))) => paths.into_iter().next(),
                _ => None,
            };
            let current = this.update(cx, |app, _| {
                app.ui_flow
                    .proposal
                    .request
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(active, &request))
                    && app
                        .backend
                        .studio()
                        .is_some_and(|active| Arc::ptr_eq(&active, &studio))
                    && app.ui_flow.selected_screen() == Some(&before)
            });
            let result = if let (Ok(true), Some(image)) = (current, image) {
                let worker = studio.clone();
                let screen_id = before.id.clone();
                Some(
                    rt.spawn(async move {
                        worker
                            .ui_wireframe_from_image(&flow, &screen_id, &image)
                            .await
                    })
                    .await,
                )
            } else {
                None
            };
            let _ = this.update(cx, |app, cx| {
                let review = &mut app.ui_flow.proposal;
                if !review
                    .request
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(active, &request))
                {
                    return;
                }
                review.request = None;
                if app
                    .backend
                    .studio()
                    .is_some_and(|active| Arc::ptr_eq(&active, &studio))
                {
                    match result {
                        Some(Ok(Ok(elements))) => {
                            review.pending = Some(Proposal { before, elements });
                            review.selection = None;
                        }
                        Some(Ok(Err(e))) => {
                            app.backend.log(Level::Error, "ui-flow", format!("{e:#}"))
                        }
                        Some(Err(e)) => app.backend.log(Level::Error, "ui-flow", format!("{e}")),
                        None => {}
                    }
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn ui_flow_apply_proposal(&mut self, cx: &mut Context<Self>) {
        if !self
            .ui_flow
            .proposal
            .pending
            .as_ref()
            .is_some_and(|proposal| proposal.can_apply(self.ui_flow.selected_screen()))
            || !self.ui_flow_project_matches()
        {
            return;
        }
        let Some(proposal) = self.ui_flow.proposal.pending.take() else {
            return;
        };
        let Some(screen) = self.ui_flow.screen_mut() else {
            return;
        };
        screen.elements.clone_from(&proposal.elements);
        self.ui_flow.proposal.applied = Some(proposal);
        self.ui_flow.touch();
        self.ui_flow_select_element(None, cx);
        cx.notify();
    }

    fn ui_flow_revert_proposal(&mut self, cx: &mut Context<Self>) {
        if !self
            .ui_flow
            .proposal
            .applied
            .as_ref()
            .is_some_and(|proposal| proposal.can_revert(self.ui_flow.selected_screen()))
            || !self.ui_flow_project_matches()
        {
            return;
        }
        let Some(proposal) = self.ui_flow.proposal.applied.take() else {
            return;
        };
        let Some(screen) = self.ui_flow.screen_mut() else {
            return;
        };
        screen.elements = proposal.before.elements;
        self.ui_flow.touch();
        self.ui_flow_select_element(None, cx);
        cx.notify();
    }

    fn ui_flow_project_matches(&self) -> bool {
        self.backend
            .studio()
            .is_some_and(|studio| self.ui_flow.root.as_ref() == Some(&studio.paths.root))
    }

    pub(super) fn ui_flow_proposal(
        &self,
        selected: Option<&Screen>,
        cx: &mut Context<Self>,
    ) -> Option<Div> {
        let review = &self.ui_flow.proposal;
        if review.request.is_some() {
            return Some(div().child(chip("Preparing wireframe proposal…", WARN)));
        }
        let Some(proposal) = &review.pending else {
            return review
                .applied
                .as_ref()
                .filter(|item| item.can_revert(selected))
                .map(|_| {
                    div().child(
                        button("uf-revert", "Revert applied wireframe", WARN)
                            .on_click(cx.listener(|app, _, _, cx| app.ui_flow_revert_proposal(cx))),
                    )
                });
        };
        let can_apply = proposal.can_apply(selected) && self.ui_flow_project_matches();
        let decisions = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .when(can_apply, |d| {
                d.child(
                    button("uf-proposal-apply", "Apply to draft", ACCENT)
                        .on_click(cx.listener(|app, _, _, cx| app.ui_flow_apply_proposal(cx))),
                )
            })
            .child(
                button("uf-proposal-discard", "Discard proposal", MUTED).on_click(cx.listener(
                    |app, _, _, cx| {
                        app.ui_flow.proposal.pending = None;
                        app.ui_flow.proposal.selection = None;
                        cx.notify();
                    },
                )),
            );
        let hint = if can_apply {
            "Select a control to inspect its action or binding. Save flow to write accepted changes."
        } else if selected.is_some_and(|screen| screen.id == proposal.before.id) {
            "This draft changed while the proposal was pending. Discard and regenerate from the current draft."
        } else {
            "Return to the proposal’s original screen to apply it."
        };
        let detail = review
            .selection
            .and_then(|(after, index)| {
                if after {
                    &proposal.elements
                } else {
                    &proposal.before.elements
                }
                .get(index)
            })
            .map(|element| {
                let [x, y, w, h] = element.rect;
                format!(
                    "{} · {} · ({x}, {y}) · {w} × {h} cells · {} · {}",
                    element.kind.as_str(),
                    element.id,
                    element.action.as_deref().unwrap_or("No action"),
                    element.bind.as_deref().unwrap_or("No binding"),
                )
            });
        Some(
            self.nav
                .sections
                .panel("Review wireframe")
                .child(
                    div()
                        .text_xs()
                        .text_color(rgb(TEXT))
                        .child(proposal.before.display_title().to_string()),
                )
                .child(decisions)
                .child(div().text_xs().text_color(rgb(MUTED)).child(hint))
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .child(proposal_canvas(
                            "Before",
                            &proposal.before.elements,
                            false,
                            review.selection,
                            cx,
                        ))
                        .child(proposal_canvas(
                            "Proposed",
                            &proposal.elements,
                            true,
                            review.selection,
                            cx,
                        )),
                )
                .when_some(detail, |d, detail| {
                    d.child(div().text_xs().text_color(rgb(TEXT)).child(detail))
                }),
        )
    }
}

fn proposal_canvas(
    title: &str,
    elements: &[Element],
    after: bool,
    selection: Option<(bool, usize)>,
    cx: &mut Context<StudioApp>,
) -> Div {
    let mut canvas = div()
        .relative()
        .w_full()
        .aspect_ratio(f32::from(GRID_W) / f32::from(GRID_H))
        .bg(rgb(BG))
        .border_1()
        .border_color(rgb(BORDER))
        .overflow_hidden();
    let ordered = elements
        .iter()
        .enumerate()
        .filter(|(_, e)| e.kind == ElementKind::Panel)
        .chain(
            elements
                .iter()
                .enumerate()
                .filter(|(_, e)| e.kind != ElementKind::Panel),
        );
    for (index, element) in ordered {
        let [x, y, w, h] = element.rect;
        let color = if selection == Some((after, index)) {
            WARN
        } else {
            kind_color(element.kind)
        };
        canvas = canvas.child(
            div()
                .id((
                    if after {
                        "uf-proposed-control"
                    } else {
                        "uf-original-control"
                    },
                    index as u64,
                ))
                .absolute()
                .left(relative(f32::from(x) / f32::from(GRID_W)))
                .top(relative(f32::from(y) / f32::from(GRID_H)))
                .w(relative(f32::from(w) / f32::from(GRID_W)))
                .h(relative(f32::from(h) / f32::from(GRID_H)))
                .overflow_hidden()
                .cursor_pointer()
                .border_1()
                .border_color(rgb(color))
                .bg(rgb(PANEL))
                .text_xs()
                .text_color(rgb(TEXT))
                .truncate()
                .child(if element.text.is_empty() {
                    element.id.clone()
                } else {
                    element.text.clone()
                })
                .on_click(cx.listener(move |app, _, _, cx| {
                    app.ui_flow.proposal.selection = Some((after, index));
                    cx.notify();
                })),
        );
    }
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap_1()
        .child(
            div()
                .text_xs()
                .text_color(rgb(TEXT))
                .child(format!("{title} · {} controls", elements.len())),
        )
        .child(canvas)
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_core::ui_flow::ScreenKind;

    #[test]
    fn proposal_cannot_overwrite_newer_drafts_or_revert_later_elements() {
        let screen = Screen::new("main_menu", "Main Menu", ScreenKind::Full);
        let button = Element::new("play", ElementKind::Button, "Play", [12, 8, 8, 2]);
        let review = Proposal {
            before: screen.clone(),
            elements: vec![button.clone()],
        };
        assert!(review.can_apply(Some(&screen)));
        assert!(!review.can_apply(None));
        let mut other = screen.clone();
        other.id = "settings".into();
        assert!(!review.can_apply(Some(&other)));
        let mut edited = screen.clone();
        edited.title = "Edited".into();
        assert!(!review.can_apply(Some(&edited)));
        edited.elements.push(button);
        assert!(review.can_revert(Some(&edited)));
        edited.elements[0].text = "Resume".into();
        assert!(!review.can_revert(Some(&edited)));
    }
}
