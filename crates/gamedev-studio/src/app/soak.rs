//! Soak tab: hours-long test sessions with live memory / frame-time / object-count charts and the
//! findings (leaks, drift, error bursts, crashes) of every run.

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*};
use gpui::{div, prelude::*, px, rgb, Context, Div, SharedString};
use studio_core::events::Level;
use studio_core::soak::{self, FindingKind, RunStatus, Severity, SoakMode, SoakOptions, SoakRun, SoakSample};

const CHART_H: f32 = 54.0;
const CHART_BARS: usize = 96;

pub struct SoakUi {
    mode: SoakMode,
    duration_min: u32,
    sample_every_sec: u32,
    seed: i64,
    replay: Option<String>,
    runs: Vec<SoakRun>,
    selected: Option<String>,
    samples: Vec<SoakSample>,
    samples_for: Option<(String, i64)>,
    loaded_ms: i64,
    busy: bool,
    message: Option<(u32, String)>,
    tick_scheduled: bool,
}

impl Default for SoakUi {
    fn default() -> Self {
        Self { mode: SoakMode::Random, duration_min: 30, sample_every_sec: 10, seed: 1, replay: None, runs: vec![], selected: None, samples: vec![], samples_for: None, loaded_ms: 0, busy: false, message: None, tick_scheduled: false }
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

/// Bars for the last [`CHART_BARS`] buckets of a series (bucket max), scaled to its own range.
fn chart(id: &str, title: &str, unit: &str, values: &[f64], color: u32) -> Div {
    let n = values.len();
    let bucket = n.div_ceil(CHART_BARS).max(1);
    let bars: Vec<f64> = values.chunks(bucket).map(|c| c.iter().copied().fold(f64::MIN, f64::max)).collect();
    let (lo, hi) = bars.iter().fold((f64::MAX, f64::MIN), |(a, b), v| (a.min(*v), b.max(*v)));
    let span = (hi - lo).max(1e-9);
    let last = values.last().copied();
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_md()
        .bg(rgb(PANEL2))
        .w(px(270.))
        .child(
            div()
                .flex()
                .items_center()
                .child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(title.to_owned()))
                .child(div().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(last.map(|v| format!("{v:.1} {unit}")).unwrap_or_else(|| "–".into()))),
        )
        .child(if bars.is_empty() {
            div().h(px(CHART_H)).flex().items_center().justify_center().text_xs().text_color(rgb(MUTED)).child("no samples yet")
        } else {
            div().flex().items_end().gap(px(1.)).h(px(CHART_H)).children(bars.iter().enumerate().map(|(i, v)| {
                // baseline at the series minimum (a flat line stays low, growth stands out)
                let h = (((v - lo) / span) * 0.85 + 0.15) as f32 * CHART_H;
                div().id(SharedString::from(format!("{id}-{i}"))).w(px(2.)).h(px(h.max(1.0))).bg(rgb(color)).tooltip(super::perf::tip(format!("{v:.2} {unit}")))
            }))
        })
        .child(div().text_xs().text_color(rgb(MUTED)).child(if bars.is_empty() { String::new() } else { format!("min {lo:.1} · max {hi:.1} {unit}") }))
}

impl StudioApp {
    fn refresh_soak(&mut self, force: bool) {
        let now = studio_core::db::now_ms();
        let live = soak::running();
        if !force && now - self.soak_ui.loaded_ms < if live { 2000 } else { 5000 } {
            return;
        }
        self.soak_ui.loaded_ms = now;
        let Some(s) = self.backend.studio() else { return };
        self.soak_ui.runs = s.soak_runs();
        if let Some(cur) = soak::current_run_id_in(&s.paths.root) {
            if self.soak_ui.selected.is_none() || live && self.soak_ui.samples_for.as_ref().is_some_and(|(id, _)| *id == cur) {
                self.soak_ui.selected = Some(cur);
            }
        }
        if self.soak_ui.selected.as_ref().is_none_or(|id| !self.soak_ui.runs.iter().any(|r| &r.id == id)) {
            self.soak_ui.selected = self.soak_ui.runs.first().map(|r| r.id.clone());
        }
        if let Some(run) = self.soak_ui.selected.as_ref().and_then(|id| self.soak_ui.runs.iter().find(|r| &r.id == id)) {
            // re-read while running; once finished only when the selection changes
            let stamp = run.finished_ms.unwrap_or(now);
            if run.status == RunStatus::Running || self.soak_ui.samples_for.as_ref() != Some(&(run.id.clone(), stamp)) {
                self.soak_ui.samples = s.soak_samples(run).0;
                self.soak_ui.samples_for = Some((run.id.clone(), stamp));
            }
        }
    }

    fn soak_start_now(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let ui = &self.soak_ui;
        let opts = SoakOptions {
            mode: ui.mode,
            duration_min: ui.duration_min,
            sample_every_sec: ui.sample_every_sec,
            seed: ui.seed,
            replay: ui.replay.clone(),
            build: self.model.build_output.clone().map(Into::into),
            ..Default::default()
        };
        self.soak_ui.busy = true;
        self.soak_ui.message = None;
        self.run_bg("soak", async move { Ok(s.soak_start(opts).await) }, cx, |app, r: anyhow::Result<String>| {
            app.soak_ui.busy = false;
            match r {
                Ok(id) => {
                    app.soak_ui.selected = Some(id.clone());
                    app.soak_ui.message = Some((ACCENT, format!("soak test {id} started — leave it running; this tab updates live")));
                }
                Err(e) => app.soak_ui.message = Some((ERR, format!("{e:#}"))),
            }
            app.refresh_soak(true);
        });
    }

    pub(super) fn soak_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        self.refresh_soak(false);
        // live = this project's session (a soak running for another workspace project isn't shown here)
        let live = self.backend.studio().is_some_and(|s| soak::running_in(&s.paths.root));
        if live && !self.soak_ui.tick_scheduled {
            // keep the live charts moving while the tab is open (one pending tick at a time)
            self.soak_ui.tick_scheduled = true;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(2000)).await;
                let _ = this.update(cx, |app, cx| {
                    app.soak_ui.tick_scheduled = false;
                    cx.notify();
                });
            })
            .detach();
        }
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        let replays: Vec<String> = self
            .backend
            .studio()
            .map(|s| s.playtests().into_iter().filter(|p| p.replay == format!("Tests/Replays/{}/replay.json", p.name)).map(|p| p.name).collect())
            .unwrap_or_default();
        let has_build = self.model.build_output.is_some();
        let ui = &self.soak_ui;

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

        let sel = ui.selected.as_ref().and_then(|id| ui.runs.iter().find(|r| &r.id == id)).cloned();
        let samples = ui.samples.clone();
        let mono: Vec<f64> = samples.iter().map(|s| s.mono_used_mb).collect();
        let alloc: Vec<f64> = samples.iter().map(|s| s.allocated_mb).collect();
        let p95: Vec<f64> = samples.iter().filter(|s| s.frames > 0).map(|s| s.frame_ms_p95).collect();
        let objs: Vec<f64> = samples.iter().map(|s| s.game_objects as f64).collect();
        let errs: Vec<f64> = samples.iter().map(|s| s.errors as f64).collect();

        let run_rows: Vec<_> = ui
            .runs
            .iter()
            .take(20)
            .enumerate()
            .map(|(i, r)| {
                let on = ui.selected.as_deref() == Some(r.id.as_str());
                let (label, color) = status_label(r.status);
                let worst = r.analysis.as_ref().and_then(|a| a.worst());
                let id = r.id.clone();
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
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.soak_ui.selected = Some(id.clone());
                        this.refresh_soak(true);
                        cx.notify();
                    }))
            })
            .collect();

        let findings: Vec<_> = sel
            .as_ref()
            .and_then(|r| r.analysis.as_ref().map(|a| (r.id.clone(), a.findings.clone(), r.backlog_ids.len())))
            .map(|(id, fs, _)| {
                fs.into_iter()
                    .enumerate()
                    .map(|(i, f)| {
                        let id = id.clone();
                        let filed = f.severity == Severity::High; // auto-filed
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(chip(format!("{:?}", f.severity).to_lowercase(), sev_color(f.severity)))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{:.0}%", f.confidence * 100.0)))
                            .child(div().flex_1().min_w_0().text_xs().text_color(rgb(TEXT)).child(f.message.clone()))
                            .when(!filed && !matches!(f.kind, FindingKind::NotEnoughData), |d| {
                                d.child(button(("sk-bug", i as u64), "File bug", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(s) = this.backend.studio() {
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

        let header = sel.as_ref().map(|r| {
            let now = studio_core::db::now_ms();
            let (label, color) = status_label(r.status);
            let elapsed = (r.finished_ms.unwrap_or(now) - r.started_ms) as f64 / 1000.0;
            let left = ((r.deadline_ms() - now) as f64 / 1000.0).max(0.0);
            let report = root.as_ref().map(|p| r.report_path(p)).filter(|p| p.is_file());
            div()
                .flex()
                .gap_2()
                .items_center()
                .child(div().text_sm().text_color(rgb(TEXT)).child(r.id.clone()))
                .child(chip(label, color))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "{} · {} elapsed{}{} · {} samples{}",
                    r.options.mode.label(),
                    soak::fmt_dur(elapsed),
                    if r.status == RunStatus::Running { format!(" · {} left", soak::fmt_dur(left)) } else { String::new() },
                    if r.laps > 0 { format!(" · lap {}", r.laps) } else { String::new() },
                    samples.len(),
                    r.detail.as_ref().map(|d| format!(" · {d}")).unwrap_or_default()
                )))
                .when_some(report, |d, p| d.child(button("sk-report", "Open report", MUTED).on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&p)))))
        });
        let message = ui.message.clone();
        let busy = ui.busy;
        let can_start = !live && !busy && match ui.mode {
            SoakMode::Replay => ui.replay.is_some(),
            SoakMode::Build => has_build,
            _ => true,
        };

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Leave the game running for minutes to hours and watch what creeps: managed and native memory (judged on the floor after each garbage collection, so a normal sawtooth is fine), \
                 object counts, frame time and errors. Crashes and unexpected Play Mode exits are caught; serious findings become backlog bugs with the sample timeline.",
            ))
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
                .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(primary("sk-start", if busy { "starting…" } else { "▶ Start soak test" }, if can_start { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                        if can_start {
                            this.soak_start_now(cx);
                        }
                        cx.notify();
                    })))
                    .when(live, |d| {
                        d.child(button("sk-stop", "■ Stop (analyse what we have)", ERR).on_click(cx.listener(|this, _, _, cx| {
                            soak::request_stop();
                            this.soak_ui.message = Some((MUTED, "stopping — the session saves, exits Play Mode and analyses its samples".into()));
                            cx.notify();
                        })))
                    }),
            )
                .when_some(message, |d, (c, m)| d.child(div().text_xs().text_color(rgb(c)).child(m)))
                .when_some(header, |d, h| d.child(section(if live { "LIVE" } else { "RUN" })).child(h))
                .when(sel.is_some(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(chart("sk-mono", "Managed heap", "MB", &mono, ACCENT))
                        .child(chart("sk-alloc", "Allocated memory", "MB", &alloc, ACCENT))
                        .child(chart("sk-p95", "Frame time p95", "ms", &p95, WARN))
                        .child(chart("sk-obj", "Scene objects", "", &objs, OK))
                        .child(chart("sk-err", "Errors per sample", "", &errs, ERR)),
                )
            })
                .when(!findings.is_empty(), |d| d.child(section("FINDINGS")).children(findings))
                .when(sel.as_ref().is_some_and(|r| r.status != RunStatus::Running && r.analysis.as_ref().is_some_and(|a| a.findings.iter().all(|f| f.severity == Severity::Info))), |d| {
                d.child(div().text_xs().text_color(rgb(OK)).child("No leaks, drift, error bursts or crashes found."))
            }))
            .child(sections.panel("Run history")
                .child(section(SharedString::from(format!("RUNS ({})", self.soak_ui.runs.len()))))
                .when(run_rows.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No soak tests yet.")))
                .children(run_rows))
    }
}
