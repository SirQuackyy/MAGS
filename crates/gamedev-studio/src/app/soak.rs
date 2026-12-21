//! Soak tab: hours-long test sessions with live memory / frame-time / object-count charts and the
//! findings (leaks, drift, error bursts, crashes) of every run.

mod dock;
mod history;
mod timeline;

use super::{StudioApp, Tab};
use super::workspace::draft_owner::Owner;
use crate::widgets::{button, chip, primary, section, theme::*};
use gpui::{div, prelude::*, px, rgb, Context, Div, SharedString};
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;
use studio_core::events::Level;
use studio_core::soak::{self, FindingKind, RunStatus, Severity, SoakEvent, SoakMode, SoakOptions, SoakRun, SoakSample};

use self::history::{History, Selection};
use self::timeline::{Series, Span};

const CHART_H: f32 = 54.0;

pub struct SoakUi {
    mode: SoakMode,
    duration_min: u32,
    sample_every_sec: u32,
    seed: i64,
    replay: Option<String>,
    runs: Vec<SoakRun>,
    selection: Selection,
    samples: Vec<SoakSample>,
    samples_available: bool,
    events: Vec<SoakEvent>,
    owner: Owner<Studio>,
    focused_finding: Option<usize>,
    samples_for: Option<(String, i64)>,
    loaded_ms: Option<i64>,
    loading_history: bool,
    pending_start: Option<Arc<()>>,
    message: Option<(u32, String)>,
    tick_scheduled: bool,
}

#[derive(Clone)]
struct ReviewControl {
    route: Weak<()>,
    studio: Weak<Studio>,
    selection: Selection,
}

impl ReviewControl {
    fn current(&self, app: &StudioApp, window: &gpui::Window) -> Option<Arc<Studio>> {
        app.backend.studio().filter(|studio| {
            app.tab == Tab::Soak
                && window.is_window_active()
                && (!app.editor_visible() || app.editor_unobstructed())
                && self.studio.ptr_eq(&Arc::downgrade(studio))
                && self.route.ptr_eq(&Arc::downgrade(&app.nav.workflow_controls))
                && self.selection.matches(&app.soak_ui.selection)
        })
    }
}

impl Default for SoakUi {
    fn default() -> Self {
        Self {
            mode: SoakMode::Random,
            duration_min: 30,
            sample_every_sec: 10,
            seed: 1,
            replay: None,
            runs: Vec::new(),
            selection: Selection::default(),
            samples: Vec::new(),
            samples_available: false,
            events: Vec::new(),
            owner: Owner::default(),
            focused_finding: None,
            samples_for: None,
            loaded_ms: None,
            loading_history: false,
            pending_start: None,
            message: None,
            tick_scheduled: false,
        }
    }
}

fn sev_color(s: Severity) -> u32 {
    match s {
        Severity::High => ERR,
        Severity::Medium => WARN,
        Severity::Low => ACCENT,
        Severity::Info => MUTED,
    }
}

fn status_label(s: RunStatus) -> (&'static str, u32) {
    match s {
        RunStatus::Running => ("running", ACCENT),
        RunStatus::Finished => ("finished", OK),
        RunStatus::Stopped => ("stopped", MUTED),
        RunStatus::Crashed => ("crashed", ERR),
        RunStatus::Failed => ("failed", ERR),
    }
}

fn chart(id: &str, title: &str, unit: &str, series: &Series, color: u32) -> Div {
    let range = series.minimum.zip(series.maximum);
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_md()
        .bg(rgb(PANEL2))
        .w(px(256.))
        .max_w_full()
        .child(
            div()
                .flex()
                .items_center()
                .child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(title.to_owned()))
                .child(div().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(
                    series.latest.map(|v| format!("{v:.1} {unit}")).unwrap_or_else(|| "—".into()),
                )),
        )
        .child(
            div()
                .flex()
                .items_end()
                .gap(px(1.))
                .h(px(CHART_H))
                .children(series.bars.iter().enumerate().map(|(index, bar)| {
                    let cell = div().id(SharedString::from(format!("{id}-{index}"))).flex_1();
                    match (bar, range) {
                        (Some(value), Some((min, max))) => {
                            let ratio = (value - min) / (max - min).max(1e-9);
                            let height = (ratio * 0.85 + 0.15) as f32 * CHART_H;
                            cell.h(px(height)).bg(rgb(color)).tooltip(super::perf::tip(format!("{value:.2} {unit}")))
                        }
                        _ => cell.h(px(2.)).bg(rgb(BORDER)).tooltip(super::perf::tip("No measurement in this interval")),
                    }
                })),
        )
        .child(div().text_xs().text_color(rgb(MUTED)).child(
            range.map(|(min, max)| format!("min {min:.1} · max {max:.1} {unit}"))
                .unwrap_or_else(|| "No measurements in range".into()),
        ))
        .when(series.missing > 0, |chart| {
            chart.child(div().text_xs().text_color(rgb(MUTED)).child(
                format!("{} samples without a frame measurement", series.missing),
            ))
        })
}

impl StudioApp {
    pub(super) fn select_recorded_soak(&mut self, id: &str, cx: &mut Context<Self>) {
        self.bind_soak();
        self.soak_ui.select(id.to_owned(), true);
        self.refresh_soak(cx);
    }

    fn bind_soak(&mut self) {
        let studio = self.backend.studio();
        if !self.soak_ui.owner.owns(studio.as_ref()) {
            self.soak_ui = SoakUi::default();
            self.soak_ui.owner.bind(studio.as_ref());
        }
    }

    fn refresh_soak(&mut self, cx: &mut Context<Self>) {
        self.bind_soak();
        let Some(studio) = self.backend.studio() else { return };
        let ui = &mut self.soak_ui;
        let now = studio_core::db::now_ms();
        let interval = if soak::running_in(&studio.paths.root) { 2000 } else { 5000 };
        if ui.loading_history || ui.loaded_ms.is_some_and(|last| now - last < interval) {
            return;
        }
        ui.loading_history = true;
        let request = ui.selection.clone();
        let cached = ui.samples_for.clone();
        cx.spawn(async move |this, cx| {
            let source = Arc::downgrade(&studio);
            let selection = request.clone();
            let history = cx.background_executor().spawn(async move {
                History::read(&studio, selection, cached)
            }).await;
            let _ = this.update(cx, |app, cx| {
                let active = app.backend.studio();
                let ui = &mut app.soak_ui;
                if !ui.owner.owns(active.as_ref())
                    || !active.as_ref().is_some_and(|studio| source.ptr_eq(&Arc::downgrade(studio)))
                {
                    return;
                }
                ui.loading_history = false;
                if ui.selection.matches(&request) {
                    ui.install_history(history, now);
                }
                cx.notify();
            });
        }).detach();
    }

    fn soak_start_now(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let ui = &self.soak_ui;
        if !ui.owner.owns(Some(&s)) || ui.pending_start.is_some() || soak::running_in(&s.paths.root) {
            return;
        }
        let opts = SoakOptions {
            mode: ui.mode,
            duration_min: ui.duration_min,
            sample_every_sec: ui.sample_every_sec,
            seed: ui.seed,
            replay: ui.replay.clone(),
            build: self.model.build_output.clone().map(Into::into),
            ..Default::default()
        };
        let ticket = Arc::new(());
        self.soak_ui.pending_start = Some(Arc::clone(&ticket));
        self.soak_ui.message = None;
        self.run_bg("soak", async move { Ok(s.soak_start(opts).await) }, cx, move |app, r: anyhow::Result<String>| {
            if !app.soak_ui.owner.owns(app.backend.studio().as_ref())
                || !app.soak_ui.pending_start.as_ref().is_some_and(|pending| Arc::ptr_eq(pending, &ticket))
            {
                return;
            }
            app.soak_ui.pending_start = None;
            match r {
                Ok(id) => {
                    app.soak_ui.select(id.clone(), false);
                    app.soak_ui.message = Some((ACCENT, format!("soak test {id} started — leave it running; this tab updates live")));
                }
                Err(e) => app.soak_ui.message = Some((ERR, format!("{e:#}"))),
            }
            app.soak_ui.loaded_ms = None;
        });
    }

    pub(super) fn soak_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        self.refresh_soak(cx);
        // Schedule refreshes only for the active project's session.
        let active = self.backend.studio();
        let live = active.as_ref().is_some_and(|s| soak::running_in(&s.paths.root));
        if let Some(active) = active.as_ref().filter(|_| live && !self.soak_ui.tick_scheduled) {
            let source = Arc::downgrade(active);
            // keep the live charts moving while the tab is open (one pending tick at a time)
            self.soak_ui.tick_scheduled = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(2000)).await;
                let _ = this.update(cx, |app, cx| {
                    let active = app.backend.studio();
                    if active.as_ref().is_some_and(|active| source.ptr_eq(&Arc::downgrade(active)))
                        && app.soak_ui.owner.owns(active.as_ref())
                    {
                        app.soak_ui.tick_scheduled = false;
                        app.refresh_soak(cx);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        let root = active.as_ref().map(|s| s.paths.root.clone());
        let running_id = root.as_ref().and_then(|root| soak::current_run_id_in(root));
        let owner = active.as_ref().map(Arc::downgrade);
        let replays: Vec<String> = self
            .backend
            .studio()
            .map(|s| s.playtests().into_iter().filter(|p| p.replay == format!("Tests/Replays/{}/replay.json", p.name)).map(|p| p.name).collect())
            .unwrap_or_default();
        let has_build = self.model.build_output.is_some();
        let ui = &self.soak_ui;
        let control = ReviewControl {
            route: Arc::downgrade(&self.nav.workflow_controls),
            studio: owner.clone().unwrap_or_default(),
            selection: ui.selection.clone(),
        };

        let mode_btns: Vec<_> = SoakMode::ALL
            .iter()
            .enumerate()
            .map(|(i, m)| {
                let m = *m;
                let on = ui.mode == m;
                div()
                    .id(("sk-mode", i as u64))
                    .flex()
                    .flex_col()
                    .p_1()
                    .w(px(150.))
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(if on { ACCENT } else { BORDER }))
                    .bg(rgb(if on { PANEL2 } else { PANEL }))
                    .cursor_pointer()
                    .child(div().text_xs().text_color(rgb(if on { ACCENT } else { TEXT })).child(m.label()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(m.hint()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.soak_ui.mode = m;
                        cx.notify();
                    }))
            })
            .collect();
        let dur_btns: Vec<_> = [(10u32, "10 min"), (30, "30 min"), (120, "2 h"), (480, "8 h"), (720, "12 h")]
            .into_iter()
            .enumerate()
            .map(|(i, (m, label))| {
                button(("sk-dur", i as u64), label, if ui.duration_min == m { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    this.soak_ui.duration_min = m;
                    cx.notify();
                }))
            })
            .collect();
        let every_btns: Vec<_> = [(5u32, "5 s"), (10, "10 s"), (30, "30 s"), (60, "1 min")]
            .into_iter()
            .enumerate()
            .map(|(i, (s, label))| {
                button(("sk-every", i as u64), label, if ui.sample_every_sec == s { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    this.soak_ui.sample_every_sec = s;
                    cx.notify();
                }))
            })
            .collect();
        let replay_btns: Vec<_> = replays
            .iter()
            .enumerate()
            .map(|(i, r)| {
                let r = r.clone();
                let on = ui.replay.as_deref() == Some(r.as_str());
                button(("sk-rep", i as u64), r.clone(), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    this.soak_ui.replay = Some(r.clone());
                    cx.notify();
                }))
            })
            .collect();
        let mode_note: Option<(u32, String)> = match ui.mode {
            SoakMode::Replay if replays.is_empty() => Some((WARN, "No recordings yet — record one on the Playtests tab first.".into())),
            SoakMode::Replay if ui.replay.is_none() => Some((WARN, "Pick the recording to loop.".into())),
            SoakMode::Ai => Some((WARN, "AI laps use tokens (each lap is a full AI playtest session; budgets apply).".into())),
            SoakMode::Build if !has_build => Some((WARN, "No build yet — build the game first, with the soak starter kit (Setup → Starter kits → Soak) installed.".into())),
            SoakMode::Build => Some((MUTED, format!("Runs {} with -soak; the SoakProbe quits it after the duration.", self.model.build_output.clone().unwrap_or_default()))),
            SoakMode::Random | SoakMode::Idle => Some((MUTED, "Runs in your open Editor (bridge 0.8.0+); it enters Play Mode itself. Press Stop here, not Unity's Play button.".into())),
            _ => None,
        };

        let selected_index = ui.selection.run.as_ref().and_then(|id| {
            ui.runs.iter().position(|run| &run.id == id)
        });
        let sel = selected_index.map(|index| &ui.runs[index]);
        let samples = &ui.samples;
        let recorded = Span::recorded(samples, &ui.events);
        let has_timeline = !samples.is_empty() || !ui.events.is_empty();
        let interval = sel.as_ref().map_or(10.0, |r| f64::from(r.options.sample_every_sec.max(1)));
        let focused = ui.focused_finding.filter(|_| has_timeline).and_then(|index| {
            let finding = sel.as_ref()?.analysis.as_ref()?.findings.get(index)?;
            recorded.finding(finding, interval)
        });
        let span = focused.unwrap_or(recorded);
        let in_view = |time| span.contains(time);
        let charts = div()
            .flex()
            .flex_wrap()
            .gap_2()
            .child(chart("sk-mono", "Managed heap", "MB", &timeline::series(samples, span, interval, |s| Some(s.mono_used_mb)), ACCENT))
            .child(chart("sk-alloc", "Allocated memory", "MB", &timeline::series(samples, span, interval, |s| Some(s.allocated_mb)), ACCENT))
            .child(chart("sk-p95", "Frame time p95", "ms", &timeline::series(samples, span, interval, |s| (s.frames > 0).then_some(s.frame_ms_p95)), WARN))
            .child(chart("sk-obj", "Scene objects", "", &timeline::series(samples, span, interval, |s| Some(s.game_objects as f64)), OK))
            .child(chart("sk-err", "Errors per sample", "", &timeline::series(samples, span, interval, |s| Some(s.errors as f64)), ERR));
        let mut events_in_range: Vec<_> = ui.events.iter().filter(|e| in_view(e.t)).collect();
        events_in_range.sort_by(|a, b| a.t.total_cmp(&b.t));
        let event_count = events_in_range.len();
        let events: Vec<_> = events_in_range.into_iter().take(8).map(|event| {
            div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{} · {} · {}", soak::fmt_dur(event.t), event.event, event.detail
            ))
        }).collect();

        let run_rows: Vec<_> = ui
            .runs
            .iter()
            .take(20)
            .enumerate()
            .map(|(i, r)| {
                let on = ui.selection.run.as_deref() == Some(r.id.as_str());
                let (label, color) = status_label(r.status);
                let worst = r.analysis.as_ref().and_then(|a| a.worst());
                let id = r.id.clone();
                let control = control.clone();
                div()
                    .id(("sk-run", i as u64))
                    .flex()
                    .gap_2()
                    .items_center()
                    .px_1()
                    .rounded_sm()
                    .bg(rgb(if on { PANEL2 } else { PANEL }))
                    .cursor_pointer()
                    .child(div().text_xs().text_color(rgb(TEXT)).child(super::perf::when(r.started_ms)))
                    .child(chip(label, color))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} · {}", r.options.mode.label(), soak::fmt_dur(r.options.duration_min as f64 * 60.0))))
                    .when_some(worst, |d, w| d.child(chip(format!("worst: {w:?}").to_lowercase(), sev_color(w))))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if control.current(this, window).is_none()
                            || !this.soak_ui.runs.iter().any(|run| run.id == id)
                        {
                            return;
                        }
                        this.soak_ui.select(id.clone(), true);
                        this.refresh_soak(cx);
                        cx.notify();
                    }))
            })
            .collect();

        let findings: Vec<_> = sel
            .as_ref()
            .and_then(|r| r.analysis.as_ref().map(|a| (r.id.clone(), a.findings.clone())))
            .map(|(id, fs)| {
                fs.into_iter()
                    .enumerate()
                    .map(|(i, f)| {
                        let id = id.clone();
                        let filed = f.severity == Severity::High; // auto-filed
                        let focus_control = control.clone();
                        let bug_control = control.clone();
                        let can_focus = has_timeline
                            && f.kind != FindingKind::NotEnoughData
                            && recorded.finding(&f, interval).is_some();
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .items_center()
                            .child(chip(format!("{:?}", f.severity).to_lowercase(), sev_color(f.severity)))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{:.0}%", f.confidence * 100.0)))
                            .child(div().flex_1().min_w_0().text_xs().text_color(rgb(TEXT)).child(f.message.clone()))
                            .when(can_focus, |row| {
                                let on = ui.focused_finding == Some(i);
                                row.child(button(("sk-finding", i as u64), if on { "Focused" } else { "Focus range" }, if on { ACCENT } else { MUTED })
                                    .tooltip(super::perf::tip(format!("{} to {}", soak::fmt_dur(f.t_start), soak::fmt_dur(f.t_end))))
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        if focus_control.current(this, window).is_some() {
                                            this.soak_ui.focused_finding = Some(i);
                                            cx.notify();
                                        }
                                    })))
                            })
                            .when(!filed && !matches!(f.kind, FindingKind::NotEnoughData), |d| {
                                d.child(button(("sk-bug", i as u64), "File bug", MUTED).on_click(cx.listener(move |this, _, window, cx| {
                                    if let Some(s) = bug_control.current(this, window) {
                                        match s.soak_file_bug(&id, i) {
                                            Ok(b) => this.soak_ui.message = Some((OK, format!("backlog bug #{b} filed"))),
                                            Err(e) => this.backend.log(Level::Error, "soak", format!("{e:#}")),
                                        }
                                    }
                                    cx.notify();
                                })))
                            })
                    })
                    .collect()
            })
            .unwrap_or_default();

        let navigation = selected_index.filter(|_| ui.runs.len() > 1).map(|index| {
            let mut row = div().flex().flex_wrap().items_center().gap_1()
                .child(div().text_xs().text_color(rgb(MUTED))
                    .child(format!("Run {} of {}", index + 1, ui.runs.len())));
            for (older, id, label) in [
                (false, "sk-newer-run", "Newer run"),
                (true, "sk-older-run", "Older run"),
            ] {
                let Some(run) = history::adjacent_run(&ui.runs, index, older) else { continue };
                let destination = run.id.clone();
                let control = control.clone();
                row = row.child(button(id, label, MUTED)
                    .tooltip(super::perf::tip(format!("{} · {}", run.options.mode.label(), super::perf::when(run.started_ms))))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if control.current(this, window).is_some()
                            && this.soak_ui.runs.iter().any(|run| run.id == destination)
                        {
                            this.soak_ui.select(destination.clone(), true);
                            this.refresh_soak(cx);
                            cx.notify();
                        }
                    })));
            }
            row
        });
        let header = sel.map(|r| {
            let now = studio_core::db::now_ms();
            let (label, color) = status_label(r.status);
            let elapsed = r.finished_ms.unwrap_or(now).saturating_sub(r.started_ms).max(0) as f64 / 1000.0;
            let left = r.deadline_ms().saturating_sub(now).max(0) as f64 / 1000.0;
            let report = root.as_ref().and_then(|root| soak::saved_report(root, r));
            let id = r.id.clone();
            let report_control = control.clone();
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .items_center()
                .child(div().text_sm().text_color(rgb(TEXT)).child(r.id.clone()))
                .child(chip(label, color))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "{} · {} elapsed{}{}{}",
                    r.options.mode.label(),
                    soak::fmt_dur(elapsed),
                    if r.status == RunStatus::Running { format!(" · {} left", soak::fmt_dur(left)) } else { String::new() },
                    if r.laps > 0 { format!(" · lap {}", r.laps) } else { String::new() },
                    r.detail.as_ref().map(|d| format!(" · {d}")).unwrap_or_default()
                )))
                .when_some(report, |d, path| d.child(button("sk-report", "Open report", MUTED)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        let Some(studio) = report_control.current(this, window) else { return };
                        let root = &studio.paths.root;
                        if soak::load_run(root, &id).and_then(|run| soak::saved_report(root, &run)).as_ref() == Some(&path) {
                            cx.open_with_system(&path);
                        }
                    }))))
        });
        let clean_run = sel.as_ref().is_some_and(|run| {
            run.status == RunStatus::Finished
                && !samples.is_empty()
                && run.analysis.as_ref().is_some_and(|analysis| analysis.findings.is_empty())
        });
        let message = ui.message.clone();
        let busy = ui.pending_start.is_some();
        let can_start = !live && !busy && match ui.mode {
            SoakMode::Replay => ui.replay.is_some(),
            SoakMode::Build => has_build,
            _ => true,
        };

        let start = primary(
            "sk-start",
            if busy { "Starting…" } else { "Start soak test" },
            if can_start { ACCENT } else { MUTED },
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            if can_start {
                this.soak_start_now(cx);
            }
            cx.notify();
        }));

        div()
            .flex()
            .flex_col()
            .gap_3()
            .when_some(running_id, |d, run_id| {
                d.child(button("sk-stop-pinned", "Stop and analyse soak", ERR).on_click(cx.listener(move |this, _, _, cx| {
                    if this.backend.studio().is_some_and(|studio| {
                        owner.as_ref().is_some_and(|owner| owner.ptr_eq(&Arc::downgrade(&studio)))
                            && soak::request_stop_run(&studio.paths.root, &run_id)
                    }) {
                        this.soak_ui.message = Some((MUTED, "Stopping and saving samples…".into()));
                        cx.notify();
                    }
                })))
            })
            .when(ui.selection.exact && sel.is_none(), |d| {
                d.child(sections.panel("Run review").child(div().text_xs().text_color(rgb(MUTED))
                    .child(if ui.loaded_ms.is_none() {
                        "Loading the recorded run…"
                    } else {
                        "The recorded run is unavailable in this project. Choose a run from history to inspect it."
                    })))
            })
            .when_some(header, |d, h| {
                d.child(sections.panel("Run review")
                    .when_some(navigation, |d, navigation| d.child(navigation))
                    .child(h)
                    .when(clean_run, |d| d.child(div().text_xs().text_color(rgb(OK))
                        .child("No issues detected in the recorded samples.")))
                    .when(!findings.is_empty(), |d| d.child(section("Findings")).children(findings))
                    .when(has_timeline, |d| d.child(div().flex().flex_wrap().gap_2().items_center()
                        .child(div().text_xs().text_color(rgb(TEXT)).child(format!(
                            "{} · {} to {} · {} samples",
                            if focused.is_some() { "Finding window" } else { "Recorded timeline" },
                            soak::fmt_dur(span.start), soak::fmt_dur(span.end),
                            samples.iter().filter(|s| in_view(s.t)).count()
                        )))
                        .when(focused.is_some(), |d| d.child(button("sk-full-range", "Show full run", ACCENT)
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if control.current(this, window).is_some() {
                                    this.soak_ui.focused_finding = None;
                                    cx.notify();
                                }
                            }))))))
                    .when(!samples.is_empty(), |d| d.child(charts))
                    .when(samples.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(
                        if ui.loading_history {
                            "Loading sample recording…"
                        } else if ui.samples_available {
                            "No sample readings in this recording."
                        } else {
                            "Sample recording is unavailable."
                        },
                    )))
                    .when(event_count > 0, |d| d.child(section(format!("Events in range ({event_count})"))).children(events))
                    .when(event_count > 8, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Showing the first 8 events in this range."))))
            })
            .child(sections.panel("Test setup")
                .child(div().flex().flex_wrap().gap_1().children(mode_btns))
                .when(self.soak_ui.mode == SoakMode::Replay && !replay_btns.is_empty(), |d| d.child(div().flex().flex_wrap().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child("recording:")).children(replay_btns)))
                .when_some(mode_note, |d, (c, t)| d.child(div().text_xs().text_color(rgb(c)).child(t)))
                .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .items_center()
                    .child(div().text_xs().text_color(rgb(MUTED)).child("duration"))
                    .children(dur_btns)
                    .child(div().w(px(12.)))
                    .child(div().text_xs().text_color(rgb(MUTED)).child("sample every"))
                    .children(every_btns)
                    .child(div().w(px(12.)))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("seed {}", self.soak_ui.seed)))
                    .child(button("sk-seed", "new seed", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.soak_ui.seed = (studio_core::db::now_ms() % 100_000) + 1;
                        cx.notify();
                    }))),
            )
                .child(div().flex().child(start))
                .when_some(message, |d, (c, m)| d.child(div().text_xs().text_color(rgb(c)).child(m))))
            .child(sections.panel("Run history")
                .child(section(SharedString::from(format!("RUNS ({})", self.soak_ui.runs.len()))))
                .when(run_rows.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(if ui.loading_history { "Loading run history…" } else { "No soak tests yet." })))
                .children(run_rows))
    }
}
