use super::*;
use studio_core::tutorial::plan::{Trigger, TriggerKind};

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Device {
    #[default]
    Keyboard,
    Gamepad,
}

impl Device {
    fn label(self) -> &'static str {
        match self {
            Self::Keyboard => "Keyboard & mouse",
            Self::Gamepad => "Gamepad",
        }
    }

    fn binding(self, mechanics: &MechanicsReport, action: &str) -> Option<String> {
        let controls = match self {
            Self::Keyboard => &["keyboard", "mouse"][..],
            Self::Gamepad => &["gamepad"][..],
        };
        let mut labels = Vec::new();
        for mechanic in mechanics
            .mechanics
            .iter()
            .filter(|item| item.action.eq_ignore_ascii_case(action))
        {
            for label in controls
                .iter()
                .filter_map(|device| mechanic.bindings.get(*device))
                .flatten()
            {
                if !labels.contains(&label) {
                    labels.push(label);
                }
            }
        }
        (!labels.is_empty()).then(|| {
            labels
                .into_iter()
                .map(String::as_str)
                .collect::<Vec<_>>()
                .join(" / ")
        })
    }
}

fn resolve_prompt(text: &str, mechanics: Option<&MechanicsReport>, device: Device) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some((before, tail)) = rest.split_once('{') {
        let Some((action, after)) = tail.split_once('}') else {
            break;
        };
        out.push_str(before);
        let action = action.trim();
        match mechanics.and_then(|report| device.binding(report, action)) {
            Some(binding) => out.push_str(&binding),
            None => out.push_str(action),
        }
        rest = after;
    }
    out.push_str(rest);
    out
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Outcome {
    #[default]
    Running,
    Completed,
    Skipped,
}

pub(super) struct Rehearsal {
    plan: TutorialPlan,
    outcome: Outcome,
    index: usize,
    elapsed: u32,
    presses: u32,
    device: Device,
}

impl Rehearsal {
    fn new(plan: TutorialPlan) -> Self {
        Self {
            plan,
            outcome: Outcome::Running,
            index: 0,
            elapsed: 0,
            presses: 0,
            device: Device::default(),
        }
    }

    fn step(&self) -> Option<&StepPlan> {
        (self.outcome == Outcome::Running)
            .then(|| self.plan.steps.get(self.index))
            .flatten()
    }

    fn next_step(&mut self) {
        self.index += 1;
        self.elapsed = 0;
        self.presses = 0;
        if self.index == self.plan.steps.len() {
            self.outcome = Outcome::Completed;
        }
    }

    fn trigger(&mut self, event: &Trigger) {
        let Some(step) = self.step() else { return };
        if step.trigger.kind != event.kind || step.trigger.target != event.target {
            return;
        }
        let required_count = step.trigger.count.max(1);
        let complete = match event.kind {
            TriggerKind::Action => {
                self.presses = self.presses.saturating_add(1);
                self.presses >= required_count
            }
            TriggerKind::Marker | TriggerKind::Signal => true,
            TriggerKind::Timer => {
                self.elapsed = self.elapsed.max(event.count);
                self.elapsed >= required_count
            }
        };
        if complete {
            self.next_step();
        }
    }

    fn wait_for_hint(&mut self) {
        if let Some(step) = self.step() {
            let expected = step.expected_seconds.max(1);
            if step.trigger.kind == TriggerKind::Timer && expected >= step.trigger.count.max(1) {
                return;
            }
            self.elapsed = self.elapsed.max(expected);
        }
    }

    fn skip(&mut self) {
        if self.plan.allow_skip && self.outcome == Outcome::Running {
            self.outcome = Outcome::Skipped;
        }
    }
}

impl StudioApp {
    pub(super) fn tutorial_preview(&self, cx: &mut Context<Self>) -> gpui::Div {
        let ui = &self.tutorial_ui;
        let start = primary(
            "tu-preview-start",
            if ui.rehearsal.is_some() {
                "Preview current draft"
            } else {
                "Start rehearsal"
            },
            ACCENT,
        )
        .on_click(cx.listener(|app, _, _, cx| {
            if app.tutorial_ui.busy.is_none() && app.tutorial_owns_current_project() {
                app.tutorial_ui.rehearsal = None;
                let new_plan = app.plan_from_inputs(cx);
                app.tutorial_ui.rehearsal_message = if let Some(draft) = new_plan {
                    let (actions, meta) = app
                        .tutorial_ui
                        .mechanics
                        .as_ref()
                        .map(|report| {
                            (
                                report.action_names(),
                                report
                                    .mechanics
                                    .iter()
                                    .filter(|m| m.importance == "meta")
                                    .map(|m| m.action.clone())
                                    .collect::<Vec<_>>(),
                            )
                        })
                        .unwrap_or_default();
                    let (candidate, issues) = plan::validate(&draft, &actions, &meta);
                    if let Some(issue) = issues.iter().find(|issue| issue.level == "error") {
                        Some(issue.message.clone())
                    } else {
                        app.tutorial_ui.rehearsal = Some(Rehearsal::new(candidate));
                        None
                    }
                } else {
                    Some("Correct the draft fields under Steps to start the rehearsal.".into())
                };
            }
            cx.notify();
        }));
        let mut panel = self.nav.sections.panel("Player rehearsal")
            .child(div().text_xs().text_color(rgb(MUTED)).child("Simulate the draft and discovered controls beside Scene. Save and Unity Play are separate."))
            .child(start)
            .when_some(ui.rehearsal_message.clone(), |d, message| {
                d.child(div().text_xs().text_color(rgb(ERR)).child(message))
            });
        let Some(run) = &ui.rehearsal else {
            return panel;
        };
        let update = |id: &'static str, label: &'static str, device: Device| {
            button(id, label, if run.device == device { ACCENT } else { MUTED }).on_click(
                cx.listener(move |app, _, _, cx| {
                    if app.tutorial_owns_current_project() {
                        if let Some(run) = &mut app.tutorial_ui.rehearsal {
                            run.device = device;
                        }
                    }
                    cx.notify();
                }),
            )
        };
        panel = panel.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(update(
                    "tu-preview-keyboard",
                    Device::Keyboard.label(),
                    Device::Keyboard,
                ))
                .child(update(
                    "tu-preview-gamepad",
                    Device::Gamepad.label(),
                    Device::Gamepad,
                )),
        );
        let Some(step) = run.step() else {
            return panel.child(chip(
                if run.outcome == Outcome::Skipped {
                    "Rehearsal skipped"
                } else {
                    "Rehearsal complete"
                },
                OK,
            ));
        };
        let trigger = step.trigger.clone();
        let step_index = run.index;
        let label = match trigger.kind {
            TriggerKind::Action => format!("Simulate {}", trigger.target),
            TriggerKind::Signal => format!("Simulate signal {}", trigger.target),
            TriggerKind::Marker => format!("Simulate reaching {}", trigger.target),
            TriggerKind::Timer => format!("Advance to {} s", trigger.count.max(1)),
        };
        let hint_shown = run.elapsed >= step.expected_seconds.max(1);
        let can_reach_hint = trigger.kind != TriggerKind::Timer
            || step.expected_seconds.max(1) < trigger.count.max(1);
        panel.child(
            div()
                .flex()
                .flex_col()
                .gap_2()
                .p_3()
                .rounded_md()
                .bg(rgb(PANEL2))
                .child(chip(
                    format!("Step {} of {}", run.index + 1, run.plan.steps.len()),
                    ACCENT,
                ))
                .child(
                    div()
                        .text_sm()
                        .text_color(rgb(TEXT))
                        .child(step.title.clone()),
                )
                .child(div().text_sm().text_color(rgb(TEXT)).child(resolve_prompt(
                    &step.prompt,
                    ui.mechanics.as_ref(),
                    run.device,
                )))
                .when(ui.mechanics.is_none(), |d| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child("Scan mechanics to show discovered control bindings."),
                    )
                })
                .when(hint_shown && !step.hint.is_empty(), |d| {
                    d.child(div().text_sm().text_color(rgb(WARN)).child(resolve_prompt(
                        &step.hint,
                        ui.mechanics.as_ref(),
                        run.device,
                    )))
                })
                .when(!step.practice_area.is_empty(), |d| {
                    d.child(
                        div()
                            .text_xs()
                            .text_color(rgb(MUTED))
                            .child(step.practice_area.clone()),
                    )
                })
                .when(trigger.kind == TriggerKind::Action, |d| {
                    d.child(chip(
                        format!(
                            "{} / {} simulated presses",
                            run.presses,
                            trigger.count.max(1)
                        ),
                        MUTED,
                    ))
                })
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .child(
                            primary("tu-preview-trigger", label, ACCENT).on_click(cx.listener(
                                move |app, _, _, cx| {
                                    if app.tutorial_owns_current_project() {
                                        if let Some(run) = app
                                            .tutorial_ui
                                            .rehearsal
                                            .as_mut()
                                            .filter(|run| run.index == step_index)
                                        {
                                            run.trigger(&trigger);
                                        }
                                    }
                                    cx.notify();
                                },
                            )),
                        )
                        .when(
                            !hint_shown && can_reach_hint && !step.hint.is_empty(),
                            |d| {
                                d.child(
                                    button("tu-preview-hint", "Simulate waiting for hint", MUTED)
                                        .on_click(cx.listener(move |app, _, _, cx| {
                                            if app.tutorial_owns_current_project() {
                                                if let Some(run) = app
                                                    .tutorial_ui
                                                    .rehearsal
                                                    .as_mut()
                                                    .filter(|run| run.index == step_index)
                                                {
                                                    run.wait_for_hint();
                                                }
                                            }
                                            cx.notify();
                                        })),
                                )
                            },
                        )
                        .when(run.plan.allow_skip, |d| {
                            d.child(button("tu-preview-skip", "Skip rehearsal", MUTED).on_click(
                                cx.listener(|app, _, _, cx| {
                                    if app.tutorial_owns_current_project() {
                                        if let Some(run) = &mut app.tutorial_ui.rehearsal {
                                            run.skip();
                                        }
                                    }
                                    cx.notify();
                                }),
                            ))
                        }),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_core::tutorial::mechanics::Mechanic;

    #[test]
    fn resolves_the_selected_device_and_handles_unknown_actions() {
        let report = MechanicsReport {
            mechanics: vec![Mechanic {
                action: "Jump".into(),
                map: "Player".into(),
                verb: "jump".into(),
                importance: "essential".into(),
                bindings: [
                    ("keyboard".into(), vec!["Space".into()]),
                    ("gamepad".into(), vec!["South".into()]),
                ]
                .into(),
                handlers: vec![],
                gdd_mentions: 0,
                order: 0,
                sources: vec![],
            }],
            ..Default::default()
        };
        let prompt = "Press { Jump }, use {Map}, then wait {";
        assert_eq!(
            resolve_prompt(prompt, Some(&report), Device::Keyboard),
            "Press Space, use Map, then wait {"
        );
        assert_eq!(
            resolve_prompt(prompt, Some(&report), Device::Gamepad),
            "Press South, use Map, then wait {"
        );
    }

    #[test]
    fn rehearses_exact_events_repeat_counts_hints_and_timer_in_order() {
        let jump = Trigger {
            kind: TriggerKind::Action,
            target: "Jump".into(),
            count: 2,
        };
        let marker = Trigger {
            kind: TriggerKind::Marker,
            target: "Dock".into(),
            count: 1,
        };
        let signal = Trigger {
            kind: TriggerKind::Signal,
            target: "Dock".into(),
            count: 1,
        };
        let timer = Trigger {
            kind: TriggerKind::Timer,
            target: String::new(),
            count: 5,
        };
        let plan = TutorialPlan {
            allow_skip: false,
            steps: [jump.clone(), marker.clone(), signal.clone(), timer.clone()]
                .into_iter()
                .map(|trigger| StepPlan {
                    trigger,
                    expected_seconds: 3,
                    ..Default::default()
                })
                .collect(),
            ..Default::default()
        };
        let mut run = Rehearsal::new(plan);
        run.skip();
        assert!(run.step().is_some());
        run.trigger(&marker);
        assert_eq!(run.presses, 0);
        run.trigger(&jump);
        assert_eq!(run.presses, 1);
        run.wait_for_hint();
        assert_eq!(run.elapsed, 3);
        run.trigger(&jump);
        assert_eq!(run.index, 1);
        assert_eq!(run.elapsed, 0);
        run.trigger(&signal);
        assert_eq!(run.index, 1);
        run.trigger(&marker);
        run.trigger(&signal);
        assert_eq!(run.index, 3);
        run.trigger(&Trigger {
            count: 4,
            ..timer.clone()
        });
        assert_eq!(run.index, 3);
        run.trigger(&timer);
        assert!(run.outcome == Outcome::Completed);
        assert!(run.step().is_none());
    }
}
