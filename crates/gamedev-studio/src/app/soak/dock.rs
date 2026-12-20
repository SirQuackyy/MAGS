//! Read-only soak history beside another tool and the Scene viewport.
use super::*;
use crate::app::editor::PreviewScope;

impl StudioApp {
    pub(in crate::app) fn soak_dock_preview(
        &self,
        scope: &PreviewScope,
        cx: &mut Context<Self>,
    ) -> Div {
        let ui = &self.soak_ui;
        let panel = div().flex().flex_col().gap_2().text_xs();
        let Some(studio) = self.backend.studio() else {
            return panel
                .text_color(rgb(MUTED))
                .child("Open a project to inspect soak history.");
        };
        let current = ui.owner.owns(Some(&studio));
        let loading = current && ui.loading_history;
        let scope_for_read = scope.clone();
        let refresh = button("soak-dock-refresh", "Read soak history", ACCENT).on_click(
            cx.listener(move |app, _, window, cx| {
                if scope_for_read.current(app, window, cx) {
                    app.bind_soak();
                    app.soak_ui.loaded_ms = None;
                    app.refresh_soak(cx);
                    cx.notify();
                }
            }),
        );
        let panel = panel.child(if loading {
            div().text_color(rgb(MUTED)).child("Reading recordings…")
        } else {
            div().child(refresh)
        });
        let selected = ui.selection.run.as_deref();
        let run = current
            .then(|| ui.runs.iter().find(|run| Some(run.id.as_str()) == selected))
            .flatten();
        let Some(run) = run else {
            let message = if !current || ui.loaded_ms.is_none() {
                "Read history to inspect a recording."
            } else if selected.is_some() {
                "The selected recording is unavailable."
            } else {
                "This project has no soak recordings."
            };
            return panel.child(div().text_color(rgb(MUTED)).child(message));
        };
        let (status, color) = status_label(run.status);
        let panel = panel.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(chip(status, color))
                .child(div().text_color(rgb(TEXT)).child(format!(
                    "{} · {}",
                    run.options.mode.label(),
                    super::super::perf::when(run.started_ms),
                ))),
        );
        let panel = panel.when(run.status == RunStatus::Running, |panel| {
            panel.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("Snapshot. Read again for the latest samples."),
            )
        });
        if !ui.samples_available {
            return panel.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("Samples are unavailable for this recording."),
            );
        }
        if ui.samples.is_empty() && ui.events.is_empty() {
            return panel.child(
                div()
                    .text_color(rgb(MUTED))
                    .child("This recording has no samples or events."),
            );
        }
        let recorded = Span::recorded(&ui.samples, &ui.events);
        let interval = f64::from(run.options.sample_every_sec.max(1));
        let findings = run
            .analysis
            .as_ref()
            .map_or(&[][..], |analysis| analysis.findings.as_slice());
        let focused = ui
            .focused_finding
            .and_then(|index| findings.get(index))
            .and_then(|finding| recorded.finding(finding, interval));
        let span = focused.unwrap_or(recorded);

        let selection = ui.selection.clone();
        let scope_for_reset = scope.clone();
        let reset = button("soak-dock-all", "Full recording", MUTED).on_click(cx.listener(
            move |app, _, window, cx| {
                if scope_for_reset.current(app, window, cx)
                    && selection.matches(&app.soak_ui.selection)
                {
                    app.soak_ui.focused_finding = None;
                    cx.notify();
                }
            },
        ));
        let choices = findings
            .iter()
            .enumerate()
            .take(8)
            .filter_map(|(index, finding)| {
                let range = recorded.finding(finding, interval)?;
                if finding.kind == FindingKind::NotEnoughData {
                    return None;
                }
                let finding = finding.clone();
                let label = format!("{} · {}", soak::fmt_dur(range.start), finding.message);
                let scope = scope.clone();
                let selection = ui.selection.clone();
                let run_id = run.id.clone();
                Some(
                    button(
                        ("soak-dock-finding", index),
                        label,
                        if ui.focused_finding == Some(index) {
                            ACCENT
                        } else {
                            sev_color(finding.severity)
                        },
                    )
                    .max_w_full()
                    .on_click(cx.listener(move |app, _, window, cx| {
                        if scope.current(app, window, cx)
                            && selection.matches(&app.soak_ui.selection)
                            && app
                                .soak_ui
                                .runs
                                .iter()
                                .find(|run| run.id == run_id)
                                .and_then(|run| run.analysis.as_ref()?.findings.get(index))
                                == Some(&finding)
                        {
                            app.soak_ui.focused_finding = Some(index);
                            cx.notify();
                        }
                    })),
                )
            });
        let range_label = format!(
            "{} to {}",
            soak::fmt_dur(span.start),
            soak::fmt_dur(span.end)
        );
        panel
            .child(div().text_color(rgb(TEXT)).child(range_label))
            .when(focused.is_some(), |panel| panel.child(reset))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_2()
                    .child(chart(
                        "soak-dock-frame",
                        "Frame time p95",
                        "ms",
                        &timeline::series(&ui.samples, span, interval, |s| {
                            (s.frames > 0).then_some(s.frame_ms_p95)
                        }),
                        WARN,
                    ))
                    .child(chart(
                        "soak-dock-memory",
                        "Allocated memory",
                        "MB",
                        &timeline::series(&ui.samples, span, interval, |s| Some(s.allocated_mb)),
                        ACCENT,
                    )),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .items_start()
                    .children(choices),
            )
    }
}
