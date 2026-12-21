use super::*;
use studio_core::narrative::playback::{Action, Page};

#[derive(Default)]
pub(super) struct State {
    page: Option<Arc<Page>>,
    pending: Option<Arc<()>>,
    error: Option<String>,
}

impl StudioApp {
    fn play_ink(
        &mut self,
        path: &str,
        expected: Option<&Arc<Page>>,
        action: Action,
        cx: &mut Context<Self>,
    ) {
        let ui = &mut self.narrative_ui;
        if ui.playback.pending.is_some()
            || expected.is_some_and(|expected| {
                !ui.playback
                    .page
                    .as_ref()
                    .is_some_and(|page| Arc::ptr_eq(page, expected))
            })
            || !ui
                .report
                .as_ref()
                .and_then(|report| report.stories.get(ui.story))
                .is_some_and(|story| story.main_file == path)
        {
            return;
        }
        let Some(studio) = self.backend.studio() else {
            return;
        };
        let owner = Arc::downgrade(&studio);
        let request = Arc::new(());
        let previous = ui.playback.page.clone();
        ui.playback.pending = Some(request.clone());
        ui.playback.error = None;
        let path = path.to_owned();
        self.run_bg(
            "narrative",
            async move {
                Ok(studio
                    .narrative_playback(&path, previous.as_deref(), action)
                    .await)
            },
            cx,
            move |app, result| {
                if !app
                    .backend
                    .studio()
                    .is_some_and(|studio| owner.ptr_eq(&Arc::downgrade(&studio)))
                {
                    return;
                }
                let state = &mut app.narrative_ui.playback;
                if !state
                    .pending
                    .as_ref()
                    .is_some_and(|active| Arc::ptr_eq(active, &request))
                {
                    return;
                }
                state.pending = None;
                match result {
                    Ok(page) => state.page = Some(Arc::new(page)),
                    Err(error) => {
                        state.error = Some(format!("{error:#}"));
                        // A lost acknowledgement can have advanced this in-memory story.
                        // Require a fresh Start before offering any further choice.
                        state.page = None;
                    }
                }
            },
        );
        cx.notify();
    }

    pub(super) fn ink_preview(&self, path: &str, cx: &mut Context<Self>) -> gpui::Div {
        let state = &self.narrative_ui.playback;
        let page = state.page.as_ref().filter(|page| page.path == path);
        let busy = state.pending.is_some();
        let start_path = path.to_owned();
        let label = if page.is_some() {
            "Restart story"
        } else {
            "Play Ink story"
        };
        let mut panel = div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .rounded_md()
            .bg(rgb(PANEL2))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(
                        div()
                            .flex_1()
                            .text_sm()
                            .text_color(rgb(TEXT))
                            .child("Ink playthrough"),
                    )
                    .when(!busy, |row| {
                        row.child(button("ink-play", label, ACCENT).tab_index(0).on_click(
                            cx.listener(move |app, _, _, cx| {
                                app.play_ink(&start_path, None, Action::Start, cx)
                            }),
                        ))
                    })
                    .when(busy, |row| row.child(chip("Reading from Unity…", MUTED))),
            );
        if let Some(error) = &state.error {
            panel = panel.child(div().text_xs().text_color(rgb(WARN)).child(error.clone()));
        } else if page.is_none() && !busy {
            panel = panel.child(div().text_xs().text_color(rgb(MUTED)).child(
                "Run the imported story in the attached Unity Editor and choose branches here.",
            ));
        }
        if let Some(page) = page {
            panel = panel.child(
                div()
                    .id("ink-turn")
                    .max_h(gpui::px(176.))
                    .overflow_y_scroll()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .children(page.lines.iter().map(|line| {
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .when(!line.text.is_empty(), |row| {
                                row.child(
                                    div()
                                        .text_sm()
                                        .text_color(rgb(TEXT))
                                        .child(line.text.clone()),
                                )
                            })
                            .when(!line.tags.is_empty(), |row| {
                                row.child(
                                    div()
                                        .text_xs()
                                        .text_color(rgb(MUTED))
                                        .child(line.tags.join(" · ")),
                                )
                            })
                    })),
            );
            if !busy {
                let continue_page = page.clone();
                panel = panel
                    .when(page.can_continue, |panel| {
                        panel.child(
                            button("ink-continue", "Continue", ACCENT)
                                .tab_index(0)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    app.play_ink(
                                        &continue_page.path,
                                        Some(&continue_page),
                                        Action::Continue,
                                        cx,
                                    );
                                })),
                        )
                    })
                    .children(page.choices.iter().enumerate().map(|(index, label)| {
                        let page = page.clone();
                        button(("ink-choice", index as u64), label.clone(), ACCENT)
                            .tab_index(0)
                            .on_click(cx.listener(move |app, _, _, cx| {
                                app.play_ink(&page.path, Some(&page), Action::Choose(index), cx)
                            }))
                    }))
                    .when(!page.can_continue && page.choices.is_empty(), |panel| {
                        panel.child(div().text_xs().text_color(rgb(MUTED)).child("End of story"))
                    });
            }
        }
        panel
    }
}
