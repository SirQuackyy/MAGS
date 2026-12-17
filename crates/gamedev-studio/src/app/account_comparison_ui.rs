//! Account jobs only. No prompts, answers or private job data in widget IDs,
//! notifications, errors, markdown, local preferences or clipboard actions.
use super::{
    account::{
        self,
        recovery::{
            comparison::{Answer, Panel, Scope, State},
            Record,
        },
    },
    pickup::preview,
    StudioApp,
};
use crate::widgets::{button, theme::*};
use gpui::{div, prelude::*, px, rgb, Context, Div, SharedString};

impl StudioApp {
    fn compare_results(&mut self, scope: Scope, cx: &mut Context<Self>) {
        if self.settings.account_busy {
            return;
        }
        let Some(ticket) = scope.begin(&mut self.settings.account, account::epoch()) else {
            return;
        };
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move { scope.load() })
                .await;
            let _ = this.update(cx, |app, cx| {
                let settings = &mut app.settings;
                if settings.account_busy {
                    Panel::close(&mut settings.account, ticket);
                } else {
                    Panel::finish(&mut settings.account, account::epoch(), ticket, result);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn comparison_panel(
        &self,
        index: usize,
        row: &Record,
        cx: &mut Context<Self>,
    ) -> Div {
        let account = &self.settings.account;
        let Some(scope) = Scope::current(account, row, account::epoch()) else {
            return div()
                .text_xs()
                .text_color(rgb(MUTED))
                .child("Refresh account jobs to compare results.");
        };
        let Some(panel) = account
            .jobs
            .comparison
            .as_ref()
            .filter(|p| p.scope == scope)
        else {
            return div().child(
                button(("compare-results", index as u64), "Compare results", ACCENT).on_click(
                    cx.listener(move |app, _, _, cx| app.compare_results(scope.clone(), cx)),
                ),
            );
        };
        let ticket = panel.ticket;
        let header = div()
            .flex()
            .items_center()
            .gap_2()
            .flex_wrap()
            .child(div().text_sm().child("Private results · Read only"))
            .child(
                button(("close-comparison", index as u64), "Close", MUTED).on_click(cx.listener(
                    move |app, _, _, cx| {
                        Panel::close(&mut app.settings.account, ticket);
                        cx.notify();
                    },
                )),
            );
        let mut pane = div().flex().flex_col().gap_2().min_w_0().child(header);
        match &panel.state {
            State::Pending => pane.child(div().text_sm().child("Loading private results…")),
            State::Unavailable => pane.child(div().text_sm().text_color(rgb(WARN)).child(
                "Couldn’t verify this comparison. Refresh account jobs, then compare again.",
            )),
            State::Loaded(body) => {
                let mut columns = div().flex().gap_2().min_w_0().flex_wrap();
                if let Some(accepted) = &body.accepted {
                    columns = columns.child(self.answer_view(panel, 0, accepted, cx));
                } else {
                    pane = pane.child(div().text_sm().child("No result has been accepted yet."));
                }
                if body.earlier.is_empty() {
                    pane = pane.child(
                        div()
                            .text_sm()
                            .child("No earlier result has been saved for comparison."),
                    );
                } else {
                    let mut earlier = div().flex().flex_col().flex_1().min_w(px(210.)).gap_2();
                    for (i, answer) in body.earlier.iter().enumerate() {
                        earlier = earlier.child(self.answer_view(panel, i + 1, answer, cx));
                    }
                    columns = columns.child(earlier);
                }
                pane.child(columns)
            }
        }
    }

    fn answer_view(
        &self,
        panel: &Panel,
        slot: usize,
        answer: &Answer,
        cx: &mut Context<Self>,
    ) -> Div {
        let ticket = panel.ticket;
        let n = panel.pages[slot];
        let Some((part, total)) = answer.page(n) else {
            return div();
        };
        let device = answer.desktop(&panel.scope, &self.settings.account.jobs.targets);
        let label = if slot == 0 {
            "Accepted"
        } else {
            "Earlier · comparison only"
        };
        let mut pane = div()
            .flex()
            .flex_col()
            .gap_1()
            .flex_1()
            .min_w(px(210.))
            .child(
                div()
                    .text_sm()
                    .text_color(rgb(if slot == 0 { ACCENT } else { TEXT }))
                    .child(format!("{label} · Generation {}", answer.generation)),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(device))
            .child(
                div()
                    .id(SharedString::from(format!("result-{ticket}-{slot}-{n}")))
                    .overflow_scroll()
                    .max_h(px(260.))
                    .min_w_0()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(BG))
                    .text_sm()
                    .font_family(MONO)
                    .child(preview(part)),
            );
        if total > 1 {
            let mut controls = div()
                .flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .child(div().text_xs().child(format!("Page {} of {total}", n + 1)));
            for (label, next) in [
                ("Previous", n.checked_sub(1)),
                ("Next", (n + 1 < total).then_some(n + 1)),
            ] {
                let Some(next) = next else { continue };
                controls = controls.child(button((label, slot as u64), label, ACCENT).on_click(
                    cx.listener(move |app, _, _, cx| {
                        if let Some(p) = app
                            .settings
                            .account
                            .jobs
                            .comparison
                            .as_mut()
                            .filter(|p| p.ticket == ticket && p.pages[slot] == n)
                        {
                            p.pages[slot] = next;
                            cx.notify();
                        }
                    }),
                ));
            }
            pane = pane.child(controls);
        }
        pane
    }
}
