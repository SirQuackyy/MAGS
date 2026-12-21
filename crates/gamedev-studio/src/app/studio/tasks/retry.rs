//! Explicit, local-only recovery. No retry is inferred from a failed run being visible.
use super::*;
use studio_core::db::RetryReview;

#[derive(Clone)]
struct Origin {
    tab: Tab,
    studio: Weak<Studio>,
    idea: String,
}

pub(super) struct Card {
    origin: Origin,
    pub(super) review: Option<RetryReview>,
    pub(super) stale: bool,
    pub(super) back: FocusHandle,
}

impl Origin {
    fn current(&self, s: &StudioApp) -> Option<Arc<Studio>> {
        let studio = s.backend.studio()?;
        (s.tab == self.tab
            && (s.tab != Tab::Blueprint || s.model.selected_idea.as_deref() == Some(&self.idea))
            && s.workspace_ui.owns_draft(&studio)
            && self.studio.ptr_eq(&Arc::downgrade(&studio)))
        .then_some(studio)
    }

    fn show(&self, s: &mut StudioApp, w: &mut Window, cx: &mut Context<StudioApp>) {
        let Some(studio) = self.current(s) else {
            return;
        };
        let back = cx.focus_handle().tab_stop(true);
        let review = studio.db.review_retry(&self.idea).ok();
        w.focus(&back, cx);
        s.nav.workflow_inspector.2 = Some(Arc::new(Card {
            origin: self.clone(),
            review,
            stale: false,
            back,
        }));
    }
}

#[derive(Clone)]
enum Choice {
    Preview(Origin),
    Cancel(Arc<Card>),
    Confirm(Arc<Card>),
}

impl Choice {
    fn dispatch(&self, s: &mut StudioApp, w: &mut Window, cx: &mut Context<StudioApp>) {
        if !w.is_window_active()
            || cx.active_window() != Some(w.window_handle())
            || w.pending_input().is_some()
            || (s.editor_visible() && !s.editor_unobstructed())
        {
            return;
        }
        match self {
            Self::Preview(source) => source.show(s, w, cx),
            Self::Cancel(card) | Self::Confirm(card) => {
                let Some(studio) = card.origin.current(s) else {
                    return;
                };
                if !s
                    .nav
                    .workflow_inspector
                    .2
                    .as_ref()
                    .is_some_and(|c| Arc::ptr_eq(c, card))
                {
                    return;
                }
                // Only this exact, currently displayed review may be consumed.
                s.nav.workflow_inspector.2 = None;
                if matches!(self, Self::Confirm(_)) {
                    if let Some(proof) = card
                        .review
                        .as_ref()
                        .filter(|p| !card.stale && p.blocked().is_none())
                    {
                        let current = s
                            .model
                            .ideas
                            .get(proof.idea())
                            .is_some_and(|v| workflow::status(v).retry)
                            && studio.db.review_retry(proof.idea()).is_ok_and(|new| {
                                new.blocked().is_none() && new.revision() == proof.revision()
                            });
                        if current {
                            // Synthetic navigation tests must never call an agent, even if a
                            // future regression allows a deliberately stale click through.
                            #[cfg(debug_assertions)]
                            if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("workflow-tasks")
                            {
                                eprintln!("MAGS_FLOW_FAILED scheduler dispatch");
                                cx.quit();
                                return;
                            }
                            s.backend
                                .spawn("retry", studio.retry_reviewed(proof.clone()));
                        } else {
                            s.nav.workflow_inspector.2 = Some(Arc::new(Card {
                                origin: card.origin.clone(),
                                review: None,
                                stale: true,
                                back: card.back.clone(),
                            }));
                            w.focus(&card.back, cx);
                        }
                    }
                }
            }
        }
        cx.notify();
    }

    fn bind(
        self,
        name: &'static str,
        label: impl Into<SharedString>,
        color: u32,
        cx: &mut Context<StudioApp>,
    ) -> Stateful<Div> {
        let id = match &self {
            Self::Preview(source) => &source.idea,
            Self::Cancel(card) | Self::Confirm(card) => &card.origin.idea,
        };
        let button = button(SharedString::from(format!("{name}-{id}")), label, color);
        #[cfg(debug_assertions)]
        let button = replay::mark(name, button, cx);
        let click = self.clone();
        button
            .tab_index(0)
            .focus(|d| d.border_color(rgb(ACCENT)).bg(rgb(PANEL2)))
            .on_click(cx.listener(move |s, _, w, cx| click.dispatch(s, w, cx)))
            .on_key_down(cx.listener(move |s, event: &KeyDownEvent, w, cx| {
                if event.keystroke.modifiers != Default::default()
                    || event.prefer_character_input
                    || w.pending_input().is_some()
                {
                    return;
                }
                let choice = match (event.keystroke.key.as_str(), &self) {
                    ("enter", _) => self.clone(),
                    ("escape", Self::Cancel(card) | Self::Confirm(card)) => {
                        Self::Cancel(card.clone())
                    }
                    _ => return,
                };
                cx.stop_propagation();
                if !event.is_held {
                    choice.dispatch(s, w, cx);
                }
            }))
    }
}

pub(in crate::app::studio) fn open(s: &StudioApp, id: &str, cx: &mut Context<StudioApp>) -> Div {
    let Some(studio) = s.backend.studio().filter(|v| s.workspace_ui.owns_draft(v)) else {
        return hint("Reopen the project to review a retry.");
    };
    let origin = Origin {
        tab: s.tab,
        studio: Arc::downgrade(&studio),
        idea: id.to_owned(),
    };
    div().child(Choice::Preview(origin).bind("retry-preview", "Review retry", ACCENT, cx))
}

pub(in crate::app::studio) fn panel(
    s: &StudioApp,
    id: &str,
    eligible: bool,
    cx: &mut Context<StudioApp>,
) -> Option<Div> {
    let card = s
        .nav
        .workflow_inspector
        .2
        .as_ref()
        .filter(|card| card.origin.idea == id && card.origin.current(s).is_some())?;
    let back = Choice::Cancel(card.clone())
        .bind("retry-back", "Back", MUTED, cx)
        .track_focus(&card.back);
    let mut controls = div().flex().flex_wrap().items_center().gap_2().child(back);
    let mut panel = div()
        .flex()
        .flex_col()
        .gap_2()
        .p_3()
        .rounded_md()
        .bg(rgb(PANEL2))
        .border_1()
        .border_color(rgb(BORDER));
    if !eligible || card.stale {
        panel = panel.child(title("Retry stopped")).child(hint(
            "The workflow changed. Nothing was queued. Review its current state before retrying.",
        ));
    } else if let Some(review) = &card.review {
        let failed = review
            .selected()
            .iter()
            .filter(|n| n.status == TaskStatus::Failed)
            .count();
        let dependents = review.selected().len() - failed;
        panel = panel
            .child(title(format!(
                "Review retry · {} selected · {} unchanged",
                review.selected().len(),
                review.kept()
            )))
            .child(hint(format!(
                "Failed {failed} · Cancelled downstream {dependents} · Revision {}",
                &review.revision()[..12]
            )));
        for n in review.selected() {
            panel = panel.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if n.status == TaskStatus::Failed {
                                ERR
                            } else {
                                LILAC
                            }))
                            .child(n.id.clone()),
                    )
                    .child(div().text_xs().text_color(rgb(TEXT)).child(n.title.clone()))
                    .child(hint(format!(
                        "{} · {}",
                        n.role.display_name(),
                        if n.status == TaskStatus::Failed {
                            "Failed"
                        } else {
                            "Cancelled downstream"
                        }
                    ))),
            );
        }
        if let Some(blocked) = review.blocked() {
            panel = panel.child(div().text_xs().text_color(rgb(WARN)).child(blocked));
        } else {
            panel=panel.child(hint("Keeps completed work and files. Starts fresh agent threads with reset retry limits. Usage may incur charges."));
            controls = controls.child(Choice::Confirm(card.clone()).bind(
                "retry-confirm",
                "Retry listed tasks",
                ACCENT,
                cx,
            ));
        }
    } else {
        panel=panel.child(hint("No verified retry set. Refresh the workflow and check approval, task status and dependencies."));
    }
    Some(panel.child(controls))
}
