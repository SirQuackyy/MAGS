//! Tutorial tab: mechanics found in the project → an onboarding plan written by the Ideation
//! agent (editable here) → Build (tutorial starter kit + generated step assets) → Test with AI
//! (a "brand-new player" AI playtest) and a per-step funnel; slow or stuck steps land in the
//! backlog. See `studio_core::tutorial`.

mod preview;

use self::preview::Rehearsal;
use super::StudioApp;
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Entity, SharedString};
use studio_core::events::Level;
use studio_core::tutorial::funnel::{FunnelThresholds, StepFunnel};
use studio_core::tutorial::mechanics::MechanicsReport;
use studio_core::tutorial::plan::{self, BuildReport, Issue, StepPlan, TutorialPlan};
use studio_core::tutorial::{self, FunnelOverview, GenerateOutcome, TutorialSettings, TutorialTestOutcome};

struct StepInputs {
    title: Entity<TextInput>,
    prompt: Entity<TextInput>,
    trigger: Entity<TextInput>,
    expected: Entity<TextInput>,
    hint: Entity<TextInput>,
}

struct GeneratedDraft {
    previous: Option<TutorialPlan>,
}

#[derive(Default)]
pub struct TutorialUi {
    owner: Option<Weak<Studio>>,
    rehearsal: Option<Rehearsal>,
    rehearsal_message: Option<String>,
    job_error: Option<String>,
    proposed: Option<GeneratedDraft>,
    mechanics: Option<MechanicsReport>,
    plan: Option<TutorialPlan>,
    inputs: Vec<StepInputs>,
    instructions: Option<Entity<TextInput>>,
    issues: Vec<Issue>,
    build: Option<BuildReport>,
    last_test: Option<TutorialTestOutcome>,
    overview: Option<FunnelOverview>,
    settings: TutorialSettings,
    busy: Option<&'static str>,
    loaded: bool,
}

fn input(cx: &mut Context<StudioApp>, placeholder: &str, value: String) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut t = TextInput::new(cx, placeholder, false);
        t.text = value;
        t
    })
}

fn issue_color(i: &Issue) -> u32 {
    if i.level == "error" {
        ERR
    } else {
        WARN
    }
}

impl StudioApp {
    fn tutorial_owns_current_project(&self) -> bool {
        self.tutorial_ui.owner.as_ref().zip(self.backend.studio())
            .is_some_and(|(owner, project)| owner.ptr_eq(&Arc::downgrade(&project)))
    }

    fn refresh_tutorial(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.tutorial_ui.loaded = true;
        self.tutorial_ui.settings = TutorialSettings::load(&s.paths.root);
        let plan = s.tutorial_plan();
        self.set_tutorial_plan(plan, cx);
        if self.tutorial_ui.instructions.is_none() {
            self.tutorial_ui.instructions = Some(input(cx, "Designer notes for the generator (optional), e.g. \"keep it under 2 minutes, teach the grapple last\"", String::new()));
        }
    }

    fn set_tutorial_plan(&mut self, plan: Option<TutorialPlan>, cx: &mut Context<Self>) {
        self.tutorial_ui.inputs = plan
            .as_ref()
            .map(|p| {
                p.steps
                    .iter()
                    .map(|st| StepInputs {
                        title: input(cx, "Title", st.title.clone()),
                        prompt: input(cx, "Prompt — controls as {ActionName}", st.prompt.clone()),
                        trigger: input(cx, "action:Jump x2 | marker:id | signal:id | timer:5s", plan::format_trigger(&st.trigger)),
                        expected: input(cx, "s", st.expected_seconds.to_string()),
                        hint: input(cx, "Hint when it takes too long (optional)", st.hint.clone()),
                    })
                    .collect()
            })
            .unwrap_or_default();
        self.tutorial_ui.plan = plan;
        self.tutorial_ui.rehearsal = None;
        self.tutorial_ui.rehearsal_message = None;
    }

    /// The plan with the editor's current text (trigger typos are reported, the old trigger kept).
    fn plan_from_inputs(&mut self, cx: &mut Context<Self>) -> Option<TutorialPlan> {
        let mut p = self.tutorial_ui.plan.clone()?;
        let mut problems = vec![];
        for (st, inp) in p.steps.iter_mut().zip(&self.tutorial_ui.inputs) {
            let read = |e: &Entity<TextInput>, cx: &mut Context<Self>| e.read(cx).text.trim().to_owned();
            st.title = read(&inp.title, cx);
            st.prompt = read(&inp.prompt, cx);
            st.hint = read(&inp.hint, cx);
            match plan::parse_trigger(&read(&inp.trigger, cx)) {
                Ok(t) => st.trigger = t,
                Err(e) => problems.push(Issue { level: "error".into(), step: Some(st.id.clone()), message: format!("{e:#}") }),
            }
            match read(&inp.expected, cx).trim_end_matches(['s', 'S']).trim().parse::<u32>() {
                Ok(n) => st.expected_seconds = n,
                Err(_) => problems.push(Issue {
                    level: "error".into(),
                    step: Some(st.id.clone()),
                    message: "Expected duration needs a whole number of seconds.".into(),
                }),
            }
        }
        if !problems.is_empty() {
            self.tutorial_ui.issues = problems;
            return None;
        }
        Some(p)
    }

    fn tutorial_job<T: Send + 'static>(
        &mut self,
        label: &'static str,
        fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut StudioApp, T, &mut Context<StudioApp>) + 'static,
    ) {
        if self.tutorial_ui.busy.is_some() || !self.tutorial_owns_current_project() {
            return;
        }
        let Some(owner) = self.tutorial_ui.owner.clone() else { return };
        self.tutorial_ui.busy = Some(label);
        self.tutorial_ui.job_error = None;
        let handle = self.backend.rt.spawn(fut);
        cx.spawn(async move |this, cx| {
            let r = handle.await;
            let _ = this.update(cx, |app, cx| {
                if !app.tutorial_owns_current_project()
                    || !app.tutorial_ui.owner.as_ref().is_some_and(|active| owner.ptr_eq(active))
                {
                    return;
                }
                app.tutorial_ui.busy = None;
                let error = match r {
                    Ok(Ok(v)) => {
                        done(app, v, cx);
                        None
                    }
                    Ok(Err(error)) => Some(format!("{error:#}")),
                    Err(error) => Some(format!("Background task failed: {error}")),
                };
                if let Some(error) = error {
                    app.backend.log(Level::Error, "tutorial", error.clone());
                    app.tutorial_ui.job_error = Some(error);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn tutorial_scan(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.tutorial_job("scanning the project…", async move { s.tutorial_mechanics() }, cx, |app, m: MechanicsReport, _| {
            app.backend.log(Level::Info, "tutorial", format!("{} mechanic(s) in {} script(s), {} action asset(s)", m.mechanics.len(), m.scripts_scanned, m.action_assets.len()));
            app.tutorial_ui.mechanics = Some(m);
        });
    }

    fn tutorial_generate(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let previous = if let Some(draft) = &self.tutorial_ui.proposed {
            draft.previous.clone()
        } else if self.tutorial_ui.plan.is_some() {
            let Some(previous) = self.plan_from_inputs(cx) else { return };
            Some(previous)
        } else {
            None
        };
        let notes = self.tutorial_ui.instructions.as_ref().map(|e| e.read(cx).text.clone()).unwrap_or_default();
        self.tutorial_job("the Ideation agent is drafting the tutorial…", s.tutorial_generate_draft(notes), cx, move |app, out: GenerateOutcome, cx| {
            app.tutorial_ui.issues = out.issues;
            app.set_tutorial_plan(Some(out.plan), cx);
            app.tutorial_ui.proposed = Some(GeneratedDraft { previous });
        });
    }

    fn tutorial_save(&mut self, then_build: bool, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let Some(p) = self.plan_from_inputs(cx) else { return };
        self.tutorial_job(if then_build { "building the tutorial…" } else { "saving…" }, async move {
            let (plan, issues) = s.tutorial_save_plan(&p)?;
            let build = if then_build && !plan::has_errors(&issues) { Some(s.tutorial_build().await?) } else { None };
            Ok((plan, issues, build))
        }, cx, move |app, (plan, issues, build): (TutorialPlan, Vec<Issue>, Option<BuildReport>), cx| {
            if then_build && plan::has_errors(&issues) {
                app.backend.log(Level::Warn, "tutorial", "fix the errors in the plan before building");
            }
            app.tutorial_ui.issues = issues;
            if build.is_some() {
                app.tutorial_ui.build = build;
            }
            app.set_tutorial_plan(Some(plan), cx);
            app.tutorial_ui.proposed = None;
        });
    }

    fn tutorial_test(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if studio_core::ai_playtest::running() {
            self.backend.log(Level::Warn, "tutorial", "an AI playtest is already running");
            return;
        }
        self.tutorial_job("the AI tester is playing the tutorial as a new player…", s.tutorial_test_ai(), cx, |app, out: TutorialTestOutcome, _| {
            app.tutorial_ui.last_test = Some(out);
            app.refresh_backlog();
        });
    }

    fn tutorial_funnels(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.tutorial_job("reading recordings…", async move { Ok(s.tutorial_funnels()) }, cx, |app, o: FunnelOverview, _| {
            if o.sessions.is_empty() {
                app.backend.log(Level::Info, "tutorial", "no playtest recording contains tutorial events yet (record a playtest with the tutorial running; bridge ≥ 0.7.0)");
            }
            app.tutorial_ui.overview = Some(o);
        });
    }

    fn edit_tutorial_steps(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut Vec<StepPlan>)) {
        if !self.tutorial_owns_current_project() || self.tutorial_ui.busy.is_some() { return }
        let Some(mut p) = self.plan_from_inputs(cx) else { return };
        f(&mut p.steps);
        self.set_tutorial_plan(Some(p), cx);
    }

    fn set_tutorial_flag(&mut self, cx: &mut Context<Self>, f: impl FnOnce(&mut TutorialPlan)) {
        if !self.tutorial_owns_current_project() || self.tutorial_ui.busy.is_some() { return }
        if let Some(mut p) = self.plan_from_inputs(cx) {
            f(&mut p);
            self.set_tutorial_plan(Some(p), cx);
        }
    }

    fn funnel_rows(steps: &[StepFunnel], th: &FunnelThresholds) -> Vec<gpui::Div> {
        let max = steps.iter().filter_map(|s| s.seconds).fold(1.0_f64, f64::max).max(steps.iter().map(|s| th.limit(s.expected_seconds)).fold(1.0, f64::max));
        steps
            .iter()
            .map(|s| {
                let secs = s.seconds.unwrap_or(0.0);
                let color = if !s.flags.is_empty() {
                    ERR
                } else if s.completed {
                    OK
                } else if s.reached {
                    WARN
                } else {
                    MUTED
                };
                let w = (secs / max * 220.0).clamp(2.0, 220.0) as f32;
                let limit_x = (th.limit(s.expected_seconds) / max * 220.0).clamp(0.0, 220.0) as f32;
                div()
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().w(px(150.)).flex_none().text_xs().text_color(rgb(TEXT)).truncate().child(format!("{}. {}", s.index + 1, s.title)))
                            .child(
                                div()
                                    .relative()
                                    .w(px(222.))
                                    .h(px(10.))
                                    .rounded_sm()
                                    .bg(rgb(BG))
                                    .child(div().absolute().left_0().top_0().h(px(10.)).w(px(w)).rounded_sm().bg(rgb(color)))
                                    .child(div().absolute().top_0().left(px(limit_x)).w(px(1.)).h(px(10.)).bg(rgb(MUTED))),
                            )
                            .child(div().text_xs().text_color(rgb(color)).child(if !s.reached {
                                "not reached".to_owned()
                            } else if s.skipped {
                                "skipped".to_owned()
                            } else {
                                format!("{secs:.0} s{}", if s.retries > 0 { format!(" · {} retr.", s.retries) } else { String::new() })
                            })),
                    )
                    .when(!s.flags.is_empty(), |d| d.child(div().pl(px(158.)).text_xs().text_color(rgb(ERR)).child(s.flags.join("; "))))
                    .children(s.notes.iter().filter(|n| n.kind != "retry").take(2).map(|n| div().pl(px(158.)).text_xs().text_color(rgb(MUTED)).truncate().child(format!("t≈{:.0}s [{}] {}", n.at_sec, n.kind, n.text))))
            })
            .collect()
    }

    pub(super) fn tutorial_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let studio = self.backend.studio();
        let owner = studio.as_ref().map(Arc::downgrade);
        let same_owner = match (&self.tutorial_ui.owner, &owner) {
            (Some(active), Some(next)) => active.ptr_eq(next),
            (None, None) => true,
            _ => false,
        };
        if !same_owner {
            self.tutorial_ui = TutorialUi { owner, ..Default::default() };
        }
        if !self.tutorial_ui.loaded {
            self.refresh_tutorial(cx);
        }
        let root = studio.map(|s| s.paths.root.clone());
        let busy = self.tutorial_ui.busy.or(tutorial::busy().then_some("working…"));
        let armed = self.backend.studio().is_some_and(|s| s.tutorial_force_armed());
        let th = self.tutorial_ui.settings.thresholds();
        let ui = &self.tutorial_ui;

        let mut mech_rows = vec![];
        if let Some(m) = &ui.mechanics {
            for x in m.mechanics.iter().filter(|x| x.importance != "meta") {
                let binds: Vec<String> = x.bindings.iter().map(|(d, l)| format!("{d}: {}", l.join(", "))).collect();
                let used = x.handlers.first().map(|h| format!("{}.{} ({}){}", h.class, h.method, h.how, if h.effects.is_empty() { String::new() } else { format!(" → {}", h.effects.join(", ")) }));
                mech_rows.push(
                    div()
                        .flex()
                        .flex_col()
                        .p_1()
                        .rounded_sm()
                        .bg(rgb(PANEL2))
                        .child(
                            div()
                                .flex()
                                .gap_2()
                                .items_center()
                                .child(div().text_sm().text_color(rgb(TEXT)).child(x.action.clone()))
                                .child(chip(x.verb.clone(), ACCENT))
                                .child(chip(x.importance.clone(), if x.importance == "essential" { OK } else { MUTED }))
                                .when(x.gdd_mentions > 0, |d| d.child(chip(format!("GDD ×{}", x.gdd_mentions), WARN))),
                        )
                        .child(div().text_xs().text_color(rgb(MUTED)).child(if binds.is_empty() { "no bindings found".to_owned() } else { binds.join(" · ") }))
                        .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(used.map(|u| format!("{u}{}", if x.handlers.len() > 1 { format!(" +{} more", x.handlers.len() - 1) } else { String::new() })).unwrap_or_else(|| "no gameplay code reads it".into()))),
                );
            }
            let meta: Vec<String> = m.mechanics.iter().filter(|x| x.importance == "meta").map(|x| x.action.clone()).collect();
            if !meta.is_empty() {
                mech_rows.push(div().text_xs().text_color(rgb(MUTED)).child(format!("not taught (menus/UI): {}", meta.join(", "))));
            }
            for n in &m.notes {
                mech_rows.push(div().text_xs().text_color(rgb(WARN)).child(n.clone()));
            }
        }

        let plan = ui.plan.clone();
        let mut step_cards = vec![];
        if let Some(p) = &plan {
            for (ix, (st, inp)) in p.steps.iter().zip(&ui.inputs).enumerate() {
                let n = p.steps.len();
                let [title, prompt, trigger, expected, hint] =
                    [&inp.title, &inp.prompt, &inp.trigger, &inp.expected, &inp.hint].map(|field| {
                        if ui.busy.is_some() {
                            div().min_h(px(26.)).px_1().text_sm().text_color(rgb(MUTED))
                                .child(field.read(cx).text.clone())
                        } else {
                            div().child(field.clone())
                        }
                    });
                let step_issues: Vec<&Issue> = ui.issues.iter().filter(|i| i.step.as_deref() == Some(st.id.as_str())).collect();
                step_cards.push(
                    div()
                        .flex()
                        .flex_col()
                        .gap_1()
                        .p_2()
                        .rounded_md()
                        .bg(rgb(PANEL2))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap_2()
                                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{}. {}", ix + 1, st.id)))
                                .when(!st.mechanic.is_empty(), |d| d.child(chip(st.mechanic.clone(), ACCENT)))
                                .child(div().flex_1())
                                .when(ix > 0, |d| {
                                    d.child(button(("tu-up", ix as u64), "↑", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                        this.edit_tutorial_steps(cx, |s| s.swap(ix, ix - 1));
                                        cx.notify();
                                    })))
                                })
                                .when(ix + 1 < n, |d| {
                                    d.child(button(("tu-down", ix as u64), "↓", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                        this.edit_tutorial_steps(cx, |s| s.swap(ix, ix + 1));
                                        cx.notify();
                                    })))
                                })
                                .child(button(("tu-del", ix as u64), "✕", ERR).on_click(cx.listener(move |this, _, _, cx| {
                                    this.edit_tutorial_steps(cx, |s| {
                                        s.remove(ix);
                                    });
                                    cx.notify();
                                }))),
                        )
                        .child(title)
                        .child(prompt)
                        .child(div().flex().gap_1().child(trigger.flex_1()).child(expected.w(px(70.))))
                        .child(hint)
                        .when(!st.practice_area.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("practice: {}", st.practice_area))))
                        .children(step_issues.into_iter().map(|i| div().text_xs().text_color(rgb(issue_color(i))).child(i.message.clone()))),
                );
            }
        }
        let general_issues: Vec<Issue> = ui.issues.iter().filter(|i| i.step.is_none()).cloned().collect();

        let rehearsal = plan.as_ref().is_some_and(|p| !p.steps.is_empty()).then(|| self.tutorial_preview(cx));

        let toggle = |id: &'static str, label: &'static str, on: bool, f: fn(&mut TutorialPlan)| {
            button(id, format!("{}{label}", if on { "● " } else { "○ " }), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.set_tutorial_flag(cx, f);
                cx.notify();
            }))
        };

        let build_line = ui.build.as_ref().map(|b| {
            let mut t = format!(
                "built: {} file(s) written, {} unchanged, {} removed{}",
                b.written.len() + b.kit_written.len(),
                b.unchanged.len(),
                b.removed.len(),
                if b.kit_skipped_modified.is_empty() { String::new() } else { format!(" · edited kit files kept: {}", b.kit_skipped_modified.join(", ")) }
            );
            if let Some(l) = &b.localization {
                t += &format!(" · {l}");
            }
            t
        });

        let test = ui.last_test.clone();
        let overview = ui.overview.clone();
        let flagged_total = test.as_ref().map(|t| t.funnel.flagged().count()).unwrap_or(0);

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(sections.panel("Tutorial brief")
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Onboarding from your actual controls: scan the Input System actions and the code that reads them, let the Ideation agent draft one step per mechanic (prompts use {ActionName}, shown as the player's real key or button), edit, then Build — the tutorial starter kit plus generated steps in Assets/_Project/Tutorial/Generated/ that start on the first play. Test with AI plays it as a brand-new player and flags slow or confusing steps.",
            ))
                .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(button("tu-scan", "Scan mechanics", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.tutorial_scan(cx);
                        cx.notify();
                    })))
                    .child(primary("tu-gen", if plan.is_some() { "✨ Regenerate plan" } else { "✨ Generate plan" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        if this.tutorial_ui.busy.is_none() {
                            this.tutorial_generate(cx);
                        }
                        cx.notify();
                    })))
                    .when(plan.is_some(), |d| {
                        d.child(button("tu-save", "Save plan", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.tutorial_save(false, cx);
                            cx.notify();
                        })))
                        .child(primary("tu-build", "Build in project", OK).on_click(cx.listener(|this, _, _, cx| {
                            if this.tutorial_ui.busy.is_none() {
                                this.tutorial_save(true, cx);
                            }
                            cx.notify();
                        })))
                        .child(primary("tu-test", "🤖 Test with AI", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                            if this.tutorial_ui.busy.is_none() {
                                this.tutorial_test(cx);
                            }
                            cx.notify();
                        })))
                    })
                    .child(button("tu-funnel", "Funnel from recordings", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.tutorial_funnels(cx);
                        cx.notify();
                    })))
                    .when_some(root.clone().filter(|r| r.join(plan::PLAN_FILE).is_file()), |d, r| {
                        d.child(button("tu-open", "Open plan.json", MUTED).on_click(cx.listener(move |_, _, _, cx| {
                            cx.open_with_system(&r.join(plan::PLAN_FILE));
                        })))
                    }),
            )
                .when_some(ui.instructions.clone(), |d, i| d.child(i))
                .when_some(busy, |d, b| d.child(div().text_xs().text_color(rgb(WARN)).child(b)))
                .when_some(ui.job_error.clone(), |d, error| d.child(div().text_xs().text_color(rgb(ERR)).child(error)))
                .when_some(build_line, |d, l| d.child(div().text_xs().text_color(rgb(OK)).child(l))))
            .when(ui.proposed.is_some(), |d| d.child(sections.panel("Generated draft")
                .child(div().text_xs().text_color(rgb(MUTED)).child("Review the proposed tutorial in Player rehearsal. Save plan keeps the draft. Build in project creates Unity assets."))
                .child(button("tu-discard-draft", "Discard generated draft", MUTED).on_click(cx.listener(|app, _, _, cx| {
                    if app.tutorial_ui.busy.is_none() && app.tutorial_owns_current_project() {
                        if let Some(draft) = app.tutorial_ui.proposed.take() {
                            app.set_tutorial_plan(draft.previous, cx);
                            app.tutorial_ui.issues.clear();
                        }
                    }
                    cx.notify();
                })))))
            .when_some(rehearsal, |d, rehearsal| d.child(rehearsal))
            .child(sections.panel("Mechanics")
                .child(section(SharedString::from(format!(
                "MECHANICS{}",
                ui.mechanics.as_ref().map(|m| format!(" ({} teachable)", m.teachable().count())).unwrap_or_default()
            ))))
                .when(ui.mechanics.is_none(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Scan to list the actions a tutorial can teach.")))
                .children(mech_rows))
            .child(sections.panel("Steps")
                .child(section(SharedString::from(format!(
                "PLAN ({}){}",
                plan::PLAN_FILE,
                plan.as_ref().map(|p| format!(" — {} · {} step(s)", p.title, p.steps.len())).unwrap_or_default()
            ))))
                .when(plan.is_none(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No plan yet — Generate one (needs Codex) or write Design/tutorial/plan.json.")))
                .when_some(plan.clone(), |d, p| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .child(toggle("tu-auto", "Start on first play (FTUE)", p.auto_start, |p| p.auto_start = !p.auto_start))
                        .child(toggle("tu-skip", "Allow skipping", p.allow_skip, |p| p.allow_skip = !p.allow_skip))
                        .child(
                            button("tu-force", format!("{}Force start on next Play (Editor)", if armed { "● " } else { "○ " }), if armed { WARN } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(s) = this.backend.studio().filter(|_| this.tutorial_owns_current_project()) {
                                    if let Err(e) = s.tutorial_force_start(!armed) {
                                        this.backend.log(Level::Warn, "tutorial", format!("{e:#}"));
                                    }
                                }
                                cx.notify();
                            })),
                        ),
                )
                .when(!p.notes.is_empty(), |d| d.child(div().text_xs().text_color(rgb(WARN)).child(format!("Level design: {}", p.notes))))
            })
                .children(general_issues.iter().map(|i| div().text_xs().text_color(rgb(issue_color(i))).child(i.message.clone())))
                .children(step_cards)
                .when(plan.is_some(), |d| {
                d.child(button("tu-add", "+ Add step", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.edit_tutorial_steps(cx, |s| {
                        let n = s.len() + 1;
                        s.push(StepPlan {
                            id: format!("step_{n}"),
                            title: format!("Step {n}"),
                            prompt: "Press {Jump}".into(),
                            trigger: plan::Trigger { kind: plan::TriggerKind::Action, target: "Jump".into(), count: 1 },
                            expected_seconds: 15,
                            ..Default::default()
                        });
                    });
                    cx.notify();
                })))
            })
                .when_some(test, |d, t| {
                d.child(section(SharedString::from(format!("LAST AI TEST — {} ({} flagged)", t.funnel.session, flagged_total))))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "{} · {} backlog item(s) · AI report {}",
                        t.report_path,
                        t.items.len(),
                        t.ai.report_path
                    )))
                    .when(!t.funnel.started, |d| d.child(div().text_xs().text_color(rgb(ERR)).child("The tutorial did not start in the session — Build it first and update the Unity bridge to 0.7.0+.")))
                    .children(Self::funnel_rows(&t.funnel.steps, &th))
                    .when_some(root.clone(), |d, r| {
                        let p = r.join(&t.report_path);
                        d.child(button("tu-report", "Open tutorial.md", MUTED).on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&p))))
                    })
            })
                .when_some(overview, |d, o| {
                d.child(section(SharedString::from(format!("FUNNEL ACROSS {} RECORDING(S)", o.sessions.len()))))
                    .children(o.aggregate.iter().map(|a| {
                        let rate = a.completion_rate();
                        let w = (rate * 220.0).clamp(2.0, 220.0) as f32;
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().w(px(150.)).flex_none().text_xs().text_color(rgb(TEXT)).truncate().child(a.title.clone()))
                            .child(div().w(px(222.)).h(px(10.)).rounded_sm().bg(rgb(BG)).child(div().h(px(10.)).w(px(w)).rounded_sm().bg(rgb(if a.flagged > 0 { ERR } else { OK }))))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                                "{}/{} done · median {} · {} flagged",
                                a.completed,
                                a.reached,
                                a.median_seconds.map(|m| format!("{m:.0} s")).unwrap_or_else(|| "—".into()),
                                a.flagged
                            )))
                    }))
            }))
    }
}
