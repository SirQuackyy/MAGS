//! "Playtest with AI": the QA & Telemetry agent plays your open Editor through
//! `unity_play_session` / `unity_play_step` (see `studio_core::ai_playtest`), then its report
//! lands in Tests/Playtests/<date>-ai/report.md and every bug / soft-lock in the backlog.
//! Entry points: the Playtests tab section, the feature card (after a merge) and the palette.

use super::StudioApp;
use crate::widgets::{button, primary, section, theme::*};
use gpui::{div, prelude::*, rgb, Context, Stateful};
use studio_core::ai_playtest::{self, AiPlaytestOutcome, AiPlaytestSettings};
use studio_core::events::Level;

#[derive(Default)]
pub struct AiPlaytestUi {
    last: Option<AiPlaytestOutcome>,
    settings: Option<AiPlaytestSettings>,
}

/// Goal for a playtest of one feature: its blueprint title + summary.
pub fn feature_goal(title: &str, summary: &str) -> String {
    let summary = summary.trim();
    if summary.is_empty() {
        format!("Test the feature \"{}\" that was just merged: use it the way a player would, then try to break it.", title.trim())
    } else {
        format!("Test the feature \"{}\" that was just merged: {summary}\nUse it the way a player would, then try to break it.", title.trim())
    }
}

/// "🤖 Playtest with AI" on the feature card (plays your project, so only after the merge).
pub(super) fn feature_button(cx: &mut Context<StudioApp>) -> Stateful<gpui::Div> {
    button("ai-playtest-feature", "🤖 Playtest with AI", ACCENT).on_click(cx.listener(|this, _, _, cx| {
        let goal = this.model.selected_idea.as_ref().and_then(|i| this.model.ideas.get(i)).and_then(|v| v.blueprint.as_ref()).map(|b| feature_goal(&b.title, &b.summary)).unwrap_or_default();
        this.start_ai_playtest(goal, cx);
        cx.notify();
    }))
}

impl StudioApp {
    /// Start an AI playtest (empty `goal`: explore the current build).
    pub(super) fn start_ai_playtest(&mut self, goal: String, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else {
            self.backend.log(Level::Warn, "ai-playtest", "open a project first");
            return;
        };
        if ai_playtest::running() {
            self.backend.log(Level::Warn, "ai-playtest", "an AI playtest is already running — Stop it on the Playtests tab");
            return;
        }
        self.tab = super::Tab::Playtests;
        self.run_bg("ai-playtest", s.ai_playtest(goal), cx, |app, out: AiPlaytestOutcome| {
            app.ai_playtest_ui.last = Some(out);
            app.refresh_backlog();
        });
        // repaint when it ends (also on failure) so the Stop button goes away
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
            while ai_playtest::running() {
                cx.background_executor().timer(std::time::Duration::from_millis(1000)).await;
            }
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn set_ai_settings(&mut self, f: impl FnOnce(&mut AiPlaytestSettings)) {
        let Some(s) = self.backend.studio() else { return };
        let mut st = AiPlaytestSettings::load(&s.paths.root);
        f(&mut st);
        match st.save(&s.paths.root) {
            Ok(()) => self.ai_playtest_ui.settings = Some(st),
            Err(e) => self.backend.log(Level::Error, "ai-playtest", format!("{e:#}")),
        }
    }

    /// Section of the Playtests tab.
    pub(super) fn ai_playtest_section(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        if self.ai_playtest_ui.settings.is_none() {
            self.ai_playtest_ui.settings = root.as_ref().map(|r| AiPlaytestSettings::load(r));
        }
        let st = self.ai_playtest_ui.settings.clone().unwrap_or_default();
        // this project's session only (another workspace project may be running one)
        let running = root.as_deref().is_some_and(ai_playtest::running_in);
        let last = self.ai_playtest_ui.last.clone();

        let mut steps = vec![];
        for (i, n) in [60u32, 120, 250].into_iter().enumerate() {
            steps.push(button(("ai-steps", i as u64), format!("{n} steps"), if st.max_steps == n { WARN } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.set_ai_settings(|s| s.max_steps = n);
                cx.notify();
            })));
        }
        let mut mins = vec![];
        for (i, n) in [5u32, 15, 30].into_iter().enumerate() {
            mins.push(button(("ai-mins", i as u64), format!("{n} min"), if st.max_minutes == n { WARN } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.set_ai_settings(|s| s.max_minutes = n);
                cx.notify();
            })));
        }

        let last_el = last.map(|o| {
            let r = &o.report;
            let path = root.as_ref().map(|root| root.join(&o.report_path));
            let line = format!(
                "last run {}: {} bug(s), {} soft-lock(s), {} confusing, {} fun note(s){}",
                o.meta.name,
                r.bugs.len(),
                r.soft_locks.len(),
                r.confusing.len(),
                r.fun.len(),
                if o.bugs.is_empty() { String::new() } else { format!(" · {} backlog item(s) queued", o.bugs.len()) }
            );
            let color = if r.bugs.is_empty() && r.soft_locks.is_empty() { OK } else { WARN };
            div()
                .flex()
                .flex_col()
                .gap_0p5()
                .child(div().text_xs().text_color(rgb(color)).child(line))
                .when(!r.summary.is_empty(), |d| d.child(div().text_xs().text_color(rgb(TEXT)).child(r.summary.clone())))
                .when_some(o.meta.note.clone(), |d, n| d.child(div().text_xs().text_color(rgb(WARN)).child(n)))
                .when_some(path, |d, p| {
                    d.child(button("ai-open-report", format!("Open {}", o.report_path), ACCENT).on_click(cx.listener(move |_, _, _, cx| {
                        cx.open_with_system(&p);
                    })))
                })
        });

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("AI PLAYTESTER"))
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "The QA agent plays your open Editor (Play Mode, Input System), looks at a screenshot after every step and reports bugs with repro steps, soft-locks, confusing moments, fun notes and difficulty spikes. The run is recorded like a playtest (replayable), the report goes to Tests/Playtests/<date>-ai/report.md and bugs land in the backlog. It only plays and observes — no edits.",
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(if running {
                        primary("ai-stop", "■ Stop AI playtest", ERR).on_click(cx.listener(|this, _, _, cx| {
                            if ai_playtest::cancel() {
                                this.backend.log(Level::Info, "ai-playtest", "stopping — the session is saved and Play Mode exited");
                            }
                            cx.notify();
                        }))
                    } else {
                        primary("ai-start", "🤖 Playtest with AI", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                            this.start_ai_playtest(String::new(), cx);
                            cx.notify();
                        }))
                    })
                    .child(div().text_xs().text_color(rgb(MUTED)).child("Budget"))
                    .children(steps)
                    .children(mins),
            )
            .when(running, |d| d.child(div().text_xs().text_color(rgb(ACCENT)).child("● the AI playtester is playing — watch it in Unity; Stop ends the run and keeps what it found")))
            .when_some(last_el, |d, el| d.child(el))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn feature_goal_mentions_the_feature() {
        let g = feature_goal(" Double jump ", "Press space twice to jump again mid-air.");
        assert!(g.starts_with("Test the feature \"Double jump\"") && g.contains("Press space twice"));
        assert!(!feature_goal("Dash", "").contains("\n"));
    }
}
