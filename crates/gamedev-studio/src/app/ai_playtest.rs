//! "Playtest with AI": the QA & Telemetry agent plays your open Editor through
//! `unity_play_session` / `unity_play_step` (see `studio_core::ai_playtest`), then its report
//! lands in Tests/Playtests/<date>-ai/report.md and every bug / soft-lock in the backlog.
//! Entry points: the Playtests tab section, the feature card (after a merge) and the palette.

use super::{editor::OutputScope, StudioApp, Tab};
use crate::widgets::{button, primary, theme::*};
use gpui::{div, prelude::*, rgb, Context, Stateful};
use std::{
    path::{Component, Path, PathBuf},
    sync::{Arc, Weak},
};
use studio_core::ai_playtest::{self, AiPlaytestOutcome, AiPlaytestSettings};
use studio_core::engine::Studio;
use studio_core::events::Level;
use studio_core::tool_preview::Asset;

#[derive(Default)]
pub struct AiPlaytestUi {
    last: Option<(Weak<Studio>, Arc<AiPlaytestOutcome>)>,
    settings: Option<AiPlaytestSettings>,
}

fn report_path(outcome: &AiPlaytestOutcome) -> Option<PathBuf> {
    let path = Path::new(&outcome.report_path);
    let mut tail = path.strip_prefix(ai_playtest::REPORTS_DIR).ok()?.components();
    match (tail.next(), tail.next(), tail.next()) {
        (Some(Component::Normal(_)), Some(Component::Normal(name)), None) if name == "report.md" => {
            Some(path.to_owned())
        }
        _ => None,
    }
}

fn report_asset(outcome: &AiPlaytestOutcome) -> Option<Asset> {
    let sha256 = outcome.report_sha256.as_deref()
        .filter(|sha| sha.len() == 64 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()))?;
    Some(Asset {
        relative: report_path(outcome)?,
        sha256: sha256.to_ascii_lowercase(),
    })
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

/// "Start automated test" on the feature card (plays your project, so only after the merge).
pub(super) fn feature_button(cx: &mut Context<StudioApp>) -> Stateful<gpui::Div> {
    button("ai-playtest-feature", "Start automated test", ACCENT).on_click(cx.listener(|this, _, _, cx| {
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
        let owner = Arc::downgrade(&s);
        self.run_bg("ai-playtest", s.ai_playtest(goal), cx, move |app, out: AiPlaytestOutcome| {
            if app.backend.studio().is_some_and(|current| Weak::ptr_eq(&owner, &Arc::downgrade(&current))) {
                app.ai_playtest_ui.last = Some((owner, Arc::new(out)));
                app.refresh_backlog();
            }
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
        let studio = self.backend.studio();
        let root = studio.as_ref().map(|s| s.paths.root.clone());
        if self.ai_playtest_ui.settings.is_none() {
            self.ai_playtest_ui.settings = root.as_ref().map(|r| AiPlaytestSettings::load(r));
        }
        let st = self.ai_playtest_ui.settings.clone().unwrap_or_default();
        // this project's session only (another workspace project may be running one)
        let running = root.as_deref().is_some_and(ai_playtest::running_in);
        let last = self.ai_playtest_ui.last.clone().filter(|(owner, _)| {
            studio.as_ref().is_some_and(|current| Weak::ptr_eq(owner, &Arc::downgrade(current)))
        });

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

        let last_el = last.map(|(owner, o)| {
            let r = &o.report;
            let scope = self.editor_visible().then(|| OutputScope::capture(self)).flatten();
            let has_verified_report = report_asset(&o).is_some();
            let path = report_path(&o).filter(|_| scope.is_none() || has_verified_report);
            let caption = if scope.is_some() { "Inspect playtest report" } else { "Open playtest report" };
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
                .when(scope.is_some() && !has_verified_report, |d| {
                    d.child(div().text_xs().text_color(rgb(MUTED)).child("This result has no verified report file."))
                })
                .when_some(path, |d, p| {
                    d.child(button("ai-open-report", caption, ACCENT).on_click(cx.listener(move |app, _, _, cx| {
                        let Some(current) = app.backend.studio().filter(|current| {
                            app.tab == Tab::Playtests
                                && Weak::ptr_eq(&owner, &Arc::downgrade(current))
                                && app.ai_playtest_ui.last.as_ref().is_some_and(|(_, outcome)| Arc::ptr_eq(outcome, &o))
                        }) else { return; };
                        if let Some(scope) = &scope {
                            if scope.current(app) && app.output_root().as_ref() == Some(&current.paths.root) {
                                if let Some(asset) = report_asset(&o) {
                                    app.inspect_saved_capture(vec![asset], "AI playtest report", cx);
                                }
                            }
                        } else if !app.editor_visible() {
                            cx.open_with_system(&current.paths.root.join(&p));
                        }
                    })))
                })
        });

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Open Unity in Play Mode with the Input System enabled. The QA agent records its run and adds reproducible bugs to the backlog. It cannot edit the project.",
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
                        primary("ai-start", "Start automated test", ACCENT).on_click(cx.listener(|this, _, _, cx| {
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

    #[test]
    fn report_preview_uses_only_the_recorded_markdown_in_the_playtest_directory() {
        let mut outcome = AiPlaytestOutcome {
            report_path: "Tests/Playtests/local-ai/report.md".into(),
            report_sha256: Some("ab".repeat(32)),
            ..Default::default()
        };
        let original = report_asset(&outcome).unwrap();
        assert_eq!(original.relative, Path::new("Tests/Playtests/local-ai/report.md"));
        assert_eq!(original.sha256, "ab".repeat(32));
        for path in ["Tests/Playtests/../report.md", "/Tests/Playtests/local-ai/report.md",
            "Tests/Playtests/local-ai/report.json", "Tests/Playtests/report.md"] {
            outcome.report_path = path.into();
            assert!(report_asset(&outcome).is_none());
        }
        outcome.report_path = "Tests/Playtests/local-ai/report.md".into();
        outcome.report_sha256 = None;
        assert!(report_asset(&outcome).is_none());
    }
}
