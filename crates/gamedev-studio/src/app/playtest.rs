//! Playtests tab: record a playtest in Unity, browse recordings (duration, errors, thumbnail),
//! turn one into a QA regression test, and replay all of them (on demand or after each merge
//! into your project). Failing replays become backlog bugs.

use super::{editor::{OutputScope, PreviewScope}, StudioApp, Tab};
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;
use crate::widgets::{button, chip, primary, section, theme::*};
use gpui::{div, img, prelude::*, px, rgb, Context, Div, SharedString};
use serde_json::Value;
use studio_core::events::{Level, StudioEvent};
use studio_core::playtest::{self, Playtest, PlaytestSettings, ReplayReport};

#[derive(Default)]
pub struct PlaytestUi {
    session: Arc<()>,
    owner: Option<Weak<Studio>>,
    list: Vec<Playtest>,
    report: Option<ReplayReport>,
    settings: PlaytestSettings,
    loaded_ms: i64,
    /// Last `input_record` answer (start/stop/status).
    status: Option<Value>,
    busy: Option<&'static str>,
    preview_request: Option<Arc<()>>,
    preview_error: Option<&'static str>,
}

/// A feature was merged into the user's project (not an undo).
pub fn is_main_merge(e: &StudioEvent) -> bool {
    matches!(e, StudioEvent::MainMerge { ok: true, undone: false, commit: Some(_), .. })
}

impl StudioApp {
    /// Run `fut` on the backend runtime; `done` gets the value on the UI thread, errors go to the log.
    pub(super) fn run_bg<T: Send + 'static>(
        &mut self,
        what: &'static str,
        fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut StudioApp, T) + 'static,
    ) {
        let handle = self.backend.rt.spawn(fut);
        cx.spawn(async move |this, cx| {
            let r = handle.await;
            let _ = this.update(cx, |app, cx| {
                match r {
                    Ok(Ok(v)) => done(app, v),
                    Ok(Err(e)) => app.backend.log(Level::Error, what, format!("{e:#}")),
                    Err(e) => app.backend.log(Level::Error, what, format!("background task failed: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn refresh_playtests(&mut self, force: bool) {
        let now = studio_core::db::now_ms();
        if !force && now - self.playtest_ui.loaded_ms < 3000 {
            return;
        }
        self.playtest_ui.loaded_ms = now;
        if let Some(s) = self.backend.studio() {
            self.playtest_ui.owner = Some(Arc::downgrade(&s));
            self.playtest_ui.list = s.playtests();
            self.playtest_ui.report = ReplayReport::load(&s.paths.root);
            self.playtest_ui.settings = PlaytestSettings::load(&s.paths.root);
        }
    }

    fn inspect_playtest(
        &mut self, recording: Playtest, scope: OutputScope, dock: Option<PreviewScope>,
        cx: &mut Context<Self>,
    ) {
        let Some(root) = self.output_root().filter(|_| {
            self.editor_visible() && scope.current(self)
                && dock.as_ref().map_or(self.tab == Tab::Playtests, |dock| dock.visible(self))
                && self.playtest_ui.list.contains(&recording)
        }) else { return; };
        let request = Arc::new(());
        self.playtest_ui.preview_request = Some(request.clone());
        self.playtest_ui.preview_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let assets = cx.background_executor().spawn(async move {
                if playtest::list(&root).contains(&recording) {
                    Some(recording.preview_files(&root))
                } else {
                    None
                }
            }).await;
            let _ = this.update(cx, |app, cx| {
                let ui = &mut app.playtest_ui;
                if !ui.preview_request.as_ref().is_some_and(|active| Arc::ptr_eq(active, &request)) {
                    return;
                }
                ui.preview_request = None;
                if !scope.current(app)
                    || !dock.as_ref().map_or(app.tab == Tab::Playtests, |dock| dock.visible(app))
                    || !app.editor_unobstructed()
                {
                    return;
                }
                match assets {
                    Some(assets) if !assets.is_empty() => {
                        app.inspect_saved_capture(assets, "Playtest recording", cx);
                    }
                    other => {
                        let message = if other.is_some() {
                            "No readable captures or recording files."
                        } else {
                            "Recording changed. Refresh Playtests before opening it."
                        };
                        app.playtest_ui.preview_error = Some(message);
                        app.backend.log(Level::Warn, "playtest", message);
                        cx.notify();
                    }
                }
            });
        }).detach();
    }

    pub(super) fn playtest_dock_preview(&self, dock: &PreviewScope, cx: &Context<Self>) -> Div {
        let mut out = div().flex().flex_col().gap_2().text_sm();
        let ui = &self.playtest_ui;
        let Some(scope) = OutputScope::capture(self).filter(|_| {
            self.backend.studio().is_some_and(|studio| {
                ui.owner.as_ref().is_some_and(|owner| owner.ptr_eq(&Arc::downgrade(&studio)))
            })
        }) else {
            return out.child("Open Playtests controls to load this project's recordings.");
        };
        if let Some(report) = &ui.report {
            out = out.child(chip(format!(
                "Saved replay · {}/{} passed · {}",
                report.outcomes.len() - report.failed(), report.outcomes.len(),
                crate::widgets::ts_label(report.finished_ms),
            ), if report.failed() == 0 { OK } else { ERR }));
        }
        if let Some(error) = ui.preview_error {
            out = out.child(div().text_xs().text_color(rgb(WARN)).child(error));
        }
        if ui.list.is_empty() {
            return out.child("No recordings yet under Tests/Replays/.");
        }
        for (index, recording) in ui.list.iter().take(12).enumerate() {
            let selected = recording.clone();
            let scope = scope.clone();
            let dock = dock.clone();
            out = out.child(div().flex().flex_col().gap_1().p_2().rounded_md().bg(rgb(PANEL2))
                .child(button(("pt-dock-recording", index as u64), recording.name.clone(), ACCENT)
                    .on_click(cx.listener(move |app, _, window, cx| {
                        if dock.current(app, window, cx) {
                            app.inspect_playtest(selected.clone(), scope.clone(), Some(dock.clone()), cx);
                        }
                    })))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "{:.1} s · {} events · {} captures · {} errors",
                    recording.duration_s, recording.events, recording.shots().len(), recording.errors().len(),
                ))));
        }
        if ui.list.len() > 12 {
            out = out.child(div().text_xs().text_color(rgb(MUTED)).child("Open controls for all recordings."));
        }
        out
    }

    /// Called from the event pump after a merge into the project.
    pub(super) fn playtests_after_merge(&mut self, s: Arc<Studio>, cx: &mut Context<Self>) {
        if !PlaytestSettings::load(&s.paths.root).replay_after_merge || playtest::replay_running() || s.playtests().is_empty() {
            return;
        }
        self.backend.log(Level::Info, "playtest", "merged — replaying every playtest against the new build…");
        self.replay_for(s, None, "after merge", cx);
    }

    fn replay_playtests(&mut self, only: Option<String>, trigger: &'static str, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.replay_for(s, only, trigger, cx);
    }

    fn replay_for(&mut self, s: Arc<Studio>, only: Option<String>, trigger: &'static str, cx: &mut Context<Self>) {
        if !self.workspace_ui.owns_draft(&s) || !self.backend.studio().is_some_and(|current| Arc::ptr_eq(&current, &s)) {
            return;
        }
        let session = Arc::downgrade(&self.playtest_ui.session);
        let completed = session.clone();
        self.playtest_ui.busy = Some("replaying…");
        self.run_bg("playtest", s.replay_playtests(trigger, only), cx, move |app, r: ReplayReport| {
            if !completed.ptr_eq(&Arc::downgrade(&app.playtest_ui.session)) { return; }
            app.playtest_ui.busy = None;
            app.playtest_ui.report = Some(r);
            app.refresh_backlog();
        });
        // clear the busy marker on failure too
        cx.spawn(async move |this, cx| {
            while playtest::replay_running() {
                cx.background_executor().timer(std::time::Duration::from_millis(500)).await;
            }
            let _ = this.update(cx, |app, cx| {
                if !session.ptr_eq(&Arc::downgrade(&app.playtest_ui.session)) { return; }
                app.playtest_ui.busy = None;
                app.refresh_playtests(true);
                cx.notify();
            });
        })
        .detach();
    }

    fn record(&mut self, action: &'static str, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else {
            self.backend.log(Level::Warn, "playtest", "open a project first");
            return;
        };
        let session = Arc::downgrade(&self.playtest_ui.session);
        self.run_bg("playtest", async move { s.playtest_record(action, None).await }, cx, move |app, v: Value| {
            if !session.ptr_eq(&Arc::downgrade(&app.playtest_ui.session)) { return; }
            if action == "stop" {
                app.refresh_playtests(true);
            }
            app.playtest_ui.status = Some(v);
        });
    }

    fn set_playtest_settings(&mut self, f: impl FnOnce(&mut PlaytestSettings)) {
        let Some(s) = self.backend.studio() else { return };
        let mut st = PlaytestSettings::load(&s.paths.root);
        f(&mut st);
        match st.save(&s.paths.root) {
            Ok(()) => self.playtest_ui.settings = st,
            Err(e) => self.backend.log(Level::Error, "playtest", format!("{e:#}")),
        }
    }

    pub(super) fn playtest_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let wide = self.nav.window_width >= 1200.;
        self.refresh_playtests(false);
        let ai = self.ai_playtest_section(cx);
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        let ui = &self.playtest_ui;
        let st = ui.settings.clone();
        let status = ui.status.clone().unwrap_or(Value::Null);
        let recording = status["recording"].as_bool() == Some(true) || status["armed"].as_bool() == Some(true);
        let busy = ui.busy.or(playtest::replay_running().then_some("replaying…"));

        let status_line = if status["recording"].as_bool() == Some(true) {
            (format!("● REC {} — {:.0} s · {} events · {} error(s) — play in Unity, then Stop", status["name"].as_str().unwrap_or(""), status["elapsedS"].as_f64().unwrap_or(0.0), status["events"], status["errors"]), ERR)
        } else if status["armed"].as_bool() == Some(true) {
            (format!("○ {} armed — Unity is entering Play Mode", status["name"].as_str().unwrap_or("")), WARN)
        } else if let Some(dir) = status["dir"].as_str().filter(|_| status["durationS"].is_number()) {
            (format!("saved {dir} — {:.1} s, {} events, {} error(s)", status["durationS"].as_f64().unwrap_or(0.0), status["events"], status["errors"]), OK)
        } else {
            ("Record in Unity (Window › Studio › Agent Studio › Record playtest) or here; Play Mode ending saves the recording.".to_owned(), MUTED)
        };

        let toggle = |id: &'static str, label: &'static str, on: bool, f: fn(&mut PlaytestSettings)| {
            button(id, format!("{}{label}", if on { "● " } else { "○ " }), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.set_playtest_settings(f);
                cx.notify();
            }))
        };
        let mut shot_btns = vec![];
        for (i, secs) in [0.0, 2.0, 5.0, 10.0].into_iter().enumerate() {
            let on = (st.screenshot_every_sec - secs).abs() < 1e-6;
            shot_btns.push(
                button(("pt-shot", i as u64), if secs == 0.0 { "none".to_owned() } else { format!("{secs:.0} s") }, if on { WARN } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    this.set_playtest_settings(|s| s.screenshot_every_sec = secs);
                    cx.notify();
                })),
            );
        }

        let report = ui.report.clone();
        let result_of = |name: &str| report.as_ref().and_then(|r| r.outcomes.iter().find(|o| o.name == name)).cloned();
        let preview_scope = self.editor_visible().then(|| OutputScope::capture(self)).flatten();
        let mut cards = vec![];
        for (ix, p) in ui.list.iter().enumerate() {
            let errors = p.errors();
            let thumb = root.as_ref().and_then(|r| p.thumbnail(r));
            let outcome = result_of(&p.name);
            let meta = format!(
                "{:.1} s · {} events · {} shot(s){}",
                p.duration_s,
                p.events,
                p.shots().len(),
                if p.expect.is_some() { " · expect.json ✓" } else { "" }
            );
            let (name_a, name_b) = (p.name.clone(), p.name.clone());
            let mut info = div()
                .flex()
                .flex_col()
                .flex_1()
                .gap_0p5()
                .child(
                    div()
                        .flex()
                        .gap_2()
                        .items_center()
                        .child(div().text_sm().text_color(rgb(TEXT)).child(p.name.clone()))
                        .child(chip(if errors.is_empty() { "clean".to_owned() } else { format!("{} error(s)", errors.len()) }, if errors.is_empty() { OK } else { ERR }))
                        .when_some(outcome.as_ref(), |d, o| d.child(chip(if o.passed { "replay ✓".to_owned() } else { "replay ✗".to_owned() }, if o.passed { OK } else { ERR }))),
                )
                .child(div().text_xs().text_color(rgb(MUTED)).child(meta));
            if let Some(e) = errors.first() {
                info = info.child(div().text_xs().text_color(rgb(ERR)).truncate().child(format!("t={:.1}s {}", e.t, e.message.lines().next().unwrap_or(""))));
            }
            if let Some(o) = outcome.as_ref().filter(|o| !o.passed) {
                info = info.child(div().text_xs().text_color(rgb(WARN)).truncate().child(format!(
                    "{}{}",
                    o.failures.first().cloned().unwrap_or_default(),
                    o.bug.map(|b| format!(" — bug #{b} queued")).unwrap_or_default()
                )));
            }
            cards.push(
                div()
                    .flex()
                    .gap_2()
                    .p_2()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .child(match thumb {
                        Some(t) => div().w(px(128.)).h(px(72.)).rounded_sm().overflow_hidden().child(img(t).w(px(128.)).h(px(72.))),
                        None => div().w(px(128.)).h(px(72.)).rounded_sm().bg(rgb(BG)).flex().items_center().justify_center().text_xs().text_color(rgb(MUTED)).child("no screenshot"),
                    })
                    .child(info)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_1()
                            .when_some(preview_scope.clone(), |d, scope| {
                                let recording = p.clone();
                                d.child(button(("pt-inspect-recording", ix as u64), "Inspect recording", ACCENT)
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.inspect_playtest(recording.clone(), scope.clone(), None, cx);
                                    })))
                            })
                            .child(button(("pt-reg", ix as u64), "Make regression test", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(s) = this.backend.studio() {
                                    // runs on the tokio runtime: the quick task spawns its executor there
                                    let name = name_a.clone();
                                    this.run_bg("playtest", async move { s.make_regression_test(&name) }, cx, |app, idea: String| {
                                        app.backend.log(Level::Info, "playtest", format!("{idea}: QA is writing the regression test — review the diff when it is ready"));
                                    });
                                }
                                cx.notify();
                            })))
                            .child(button(("pt-one", ix as u64), "Replay", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                this.replay_playtests(Some(name_b.clone()), "on demand", cx);
                                cx.notify();
                            }))),
                    ),
            );
        }
        let summary = report.as_ref().map(|r| {
            let failed = r.failed();
            let bugs = r.outcomes.iter().filter(|o| o.bug.is_some()).count();
            (
                format!(
                    "last run ({}, {}): {}/{} passed{}",
                    r.trigger,
                    crate::widgets::ts_label(r.finished_ms),
                    r.outcomes.len() - failed,
                    r.outcomes.len(),
                    if bugs > 0 { format!(" · {bugs} bug(s) queued") } else { String::new() }
                ),
                if failed == 0 { OK } else { ERR },
            )
        });
        let empty = ui.list.is_empty();

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(crate::app::desk::pair(wide,
                sections.panel("Record and replay")
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Record yourself playing: input, console errors and a screenshot every few seconds go to Tests/Replays/<name>/. Any recording can become a regression test (QA writes expect.json + tests) and every recording is replayed against new builds; failures land in the backlog as bugs with the screenshot.",
            ))
                .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(if recording {
                        primary("pt-stop", "■ Stop recording", ERR).on_click(cx.listener(|this, _, _, cx| {
                            this.record("stop", cx);
                            cx.notify();
                        }))
                    } else {
                        primary("pt-rec", "● Record playtest", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                            this.record("start", cx);
                            cx.notify();
                        }))
                    })
                    .child(button("pt-status", "Status", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.record("status", cx);
                        cx.notify();
                    })))
                    .child(button("pt-all", if busy.is_some() { "Replaying…" } else { "▶ Replay all" }, if busy.is_some() { MUTED } else { OK }).on_click(cx.listener(|this, _, _, cx| {
                        if !playtest::replay_running() {
                            this.replay_playtests(None, "on demand", cx);
                        }
                        cx.notify();
                    })))
                    .child(button("pt-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_playtests(true);
                        cx.notify();
                    }))),
            )
                .child(div().text_xs().text_color(rgb(status_line.1)).child(status_line.0))
                .when_some(summary, |d, (text, color)| d.child(div().text_xs().text_color(rgb(color)).child(text))),
                sections.panel("Automated test")
                .child(ai)))
            .child(sections.panel("Recordings")
                .child(section(SharedString::from(format!("RECORDINGS ({})", ui.list.len()))))
                .when(empty, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No recordings yet under Tests/Replays/.")))
                .when_some(ui.preview_error, |d, error| d.child(div().text_xs().text_color(rgb(WARN)).child(error)))
                .children(cards))
            .child(sections.panel("Replay settings")
                .child(toggle("pt-after-merge", "Replay all playtests after each merge into my project (needs the Editor open)", st.replay_after_merge, |s| s.replay_after_merge = !s.replay_after_merge))
                .child(div().flex().items_center().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child("Screenshot every")).children(shot_btns)))
    }
}
