//! Performance tab: p95 frame-time trend per scene (every `unity_profiler_gate` run) and
//! player-build size per target, with the regressions the alert rule flagged.

use super::StudioApp;
use crate::widgets::{button, chip, section, theme::*};
use gpui::{div, prelude::*, px, rgb, AnyView, App, Context, Div, SharedString, Window};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use studio_core::engine::Studio;
use studio_core::perf::{self, fmt_bytes, BuildRun, PerfRun};

/// Runs shown per scene / target.
const HISTORY: usize = 30;
const SPARK_H: f32 = 36.0;
/// The frame budget the profiler gate enforces by default (60 fps).
const BUDGET_MS: f64 = 16.6;

type History = (Vec<(String, Vec<PerfRun>)>, Vec<(String, Vec<BuildRun>)>, Vec<(i64, String)>);

#[derive(Default)]
pub struct PerfUi {
    studio: Weak<Studio>,
    cache: Option<(Instant, History)>,
    selected_profiler: Option<i64>,
    selected_build: Option<i64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RunSelection {
    Profiler(i64),
    Build(i64),
}

impl RunSelection {
    fn select(self, ui: &mut PerfUi) {
        match self {
            Self::Profiler(id) => ui.selected_profiler = Some(id),
            Self::Build(id) => ui.selected_build = Some(id),
        }
    }
}

/// Hover tooltip body.
pub struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div()
            .px_2()
            .py_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(BORDER))
            .bg(rgb(PANEL))
            .text_xs()
            .text_color(rgb(TEXT))
            .child(self.0.clone())
    }
}

/// `.tooltip(tip(text))` for any stateful element.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

/// Local date + time, e.g. "Dec 11 14:05".
pub fn when(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms)
        .map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%b %d %H:%M").to_string())
        .unwrap_or_default()
}

/// One sparkline: bars anchored to the baseline, single hue; flagged (regressed) bars use the
/// error color and the caption says so in words, so color is never the only cue.
fn spark(runs: &RunChart, selected: RunSelection, cx: &mut Context<StudioApp>) -> Div {
    let heights = perf::sparkline(&runs.values);
    div()
        .flex()
        .items_end()
        .gap(px(2.))
        .h(px(SPARK_H))
        .children(heights.into_iter().enumerate().map(|(i, height)| {
            let run = runs.ids[i];
            let missing = runs.values[i].is_none();
            let color = if missing {
                BORDER
            } else if runs.flagged[i] {
                ERR
            } else {
                ACCENT
            };
            div()
                .id(SharedString::from(format!("{}-{i}", runs.id)))
                .w(px(6.))
                .h_full()
                .flex()
                .items_end()
                .cursor_pointer()
                .when(run == selected, |d| d.bg(rgb(BORDER)).rounded_xs())
                .child(
                    div()
                        .w_full()
                        .h(px(if missing { 2.0 } else { (height as f32 * SPARK_H).max(2.0) }))
                        .rounded_t_xs()
                        .bg(rgb(color)),
                )
                .tooltip(tip(runs.tips[i].clone()))
                .on_click(cx.listener(move |this, _, _, cx| {
                    run.select(&mut this.perf_ui);
                    cx.notify();
                }))
        }))
}

struct RunChart {
    id: String,
    ids: Vec<RunSelection>,
    values: Vec<Option<f64>>,
    flagged: Vec<bool>,
    tips: Vec<String>,
}

impl RunChart {
    fn controls(&self, selected: Option<RunSelection>, cx: &mut Context<StudioApp>) -> Option<(usize, Div)> {
        let latest = self.ids.len().checked_sub(1)?;
        let index = selected.and_then(|run| self.ids.iter().position(|&id| id == run)).unwrap_or(latest);
        let mut controls = div().flex().flex_wrap().items_center().gap_2();
        for (label, key, destination) in [("Older", "older", index.checked_sub(1)), ("Newer", "newer", (index < latest).then_some(index + 1))] {
            controls = if let Some(destination) = destination {
                let run = self.ids[destination];
                controls.child(
                    button(SharedString::from(format!("{}-{key}", self.id)), label, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                        run.select(&mut this.perf_ui);
                        cx.notify();
                    })),
                )
            } else {
                controls.child(div().px_2().text_xs().text_color(rgb(MUTED)).child(label))
            };
        }
        Some((
            index,
            controls.child(div().text_xs().text_color(rgb(MUTED)).child(format!("Run {} of {}", index + 1, self.ids.len()))),
        ))
    }
}

fn run_details(title: String, values: Vec<String>, alert: Option<&str>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_md()
        .bg(rgb(PANEL))
        .child(div().text_xs().text_color(rgb(TEXT)).child(title))
        .child(div().flex().flex_wrap().gap_2().children(values.into_iter().map(|value| chip(value, MUTED))))
        .when_some(alert, |d, message| d.child(div().text_xs().text_color(rgb(ERR)).child(message.to_owned())))
}

fn format_metric(value: Option<f64>, label: &str, unit: &str) -> String {
    match value.filter(|v| v.is_finite()) {
        Some(value) => format!("{label} {value:.2}{unit}"),
        None => format!("{label} unavailable"),
    }
}

fn card(title: String, right: String, body: Div, caption: Option<(u32, String)>) -> Div {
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
                .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(TEXT)).child(title))
                .child(div().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(right)),
        )
        .child(body)
        .when_some(caption, |d, (c, t)| d.child(div().text_xs().text_color(rgb(c)).child(t)))
}

fn scene_card(i: usize, scene: &str, runs: &[PerfRun], selected: Option<RunSelection>, cx: &mut Context<StudioApp>) -> Div {
    let values: Vec<Option<f64>> = runs.iter().map(|r| r.p95_ms).collect();
    let flagged: Vec<bool> = runs.iter().map(|r| r.alert.is_some()).collect();
    let tips = runs
        .iter()
        .map(|r| match r.p95_ms {
            Some(p) => format!(
                "{} · p95 {p:.2} ms · p50 {} · p99 {} · {} frames{}{}{}",
                when(r.ts_ms),
                r.p50_ms.map(|v| format!("{v:.2}")).unwrap_or("–".into()),
                r.p99_ms.map(|v| format!("{v:.2}")).unwrap_or("–".into()),
                r.frames,
                r.draw_calls.map(|d| format!(" · {d:.0} draw calls")).unwrap_or_default(),
                if r.pass { " · gate passed" } else { " · gate failed" },
                r.alert.as_ref().map(|_| " · ▲ regression").unwrap_or_default()
            ),
            None => format!("{} · no frames measured", when(r.ts_ms)),
        })
        .collect();
    let last = runs.last();
    let measured: Vec<f64> = values.iter().rev().skip(1).flatten().copied().take(perf::BASELINE_RUNS).collect();
    let right = match last.and_then(|r| r.p95_ms) {
        Some(p) => format!("p95 {p:.2} ms{}", perf::median(&measured).map(|m| format!(" · median {m:.2}")).unwrap_or_default()),
        None => "no frames".into(),
    };
    let over = last.and_then(|r| r.p95_ms).is_some_and(|p| p > BUDGET_MS);
    let caption = match last {
        Some(r) if r.alert.is_some() => Some((ERR, format!("▲ regression in the latest run — {}", r.alert.clone().unwrap_or_default()))),
        Some(_) if over => Some((WARN, format!("▲ over the {BUDGET_MS} ms (60 fps) budget"))),
        _ => None,
    };
    let chart = RunChart {
        id: format!("ps{i}"),
        ids: runs.iter().map(|run| RunSelection::Profiler(run.id)).collect(),
        values,
        flagged,
        tips,
    };
    let Some((index, controls)) = chart.controls(selected, cx) else {
        return div();
    };
    let run = &runs[index];
    let current = chart.ids[index];
    let gate = if run.pass { "Gate passed" } else { "Gate failed" };
    let metrics = vec![
        format!("{} frames", run.frames),
        format_metric(run.p50_ms, "p50", " ms"),
        format_metric(run.p95_ms, "p95", " ms"),
        format_metric(run.p99_ms, "p99", " ms"),
        format_metric(run.draw_calls, "Draw calls", ""),
        run.gc_alloc_bytes
            .filter(|value| value.is_finite())
            .map(|value| format!("GC average {}", fmt_bytes(value)))
            .unwrap_or_else(|| "GC average unavailable".into()),
    ];
    let details = run_details(format!("Capture #{} · {} · {gate}", run.id, when(run.ts_ms)), metrics, run.alert.as_deref());
    card(scene.to_owned(), right, spark(&chart, current, cx), caption).child(controls).child(details)
}

fn build_card(i: usize, target: &str, runs: &[BuildRun], selected: Option<RunSelection>, cx: &mut Context<StudioApp>) -> Div {
    let values: Vec<Option<f64>> = runs.iter().map(|r| r.size_bytes.map(|s| s as f64)).collect();
    let flagged: Vec<bool> = runs.iter().map(|r| r.alert.is_some()).collect();
    let tips = runs
        .iter()
        .map(|r| {
            format!(
                "{} · {} · {:.0} s{}{}",
                when(r.ts_ms),
                if r.ok {
                    r.size_bytes.map(|s| fmt_bytes(s as f64)).unwrap_or_else(|| "size unknown".into())
                } else {
                    "✕ failed".into()
                },
                r.duration_s,
                r.idea_id.as_ref().map(|i| format!(" · {i}")).unwrap_or_default(),
                r.alert.as_ref().map(|_| " · ▲ size regression").unwrap_or_default()
            )
        })
        .collect();
    let failed = runs.iter().filter(|r| !r.ok).count();
    let right = match runs.iter().rev().find(|r| r.ok) {
        Some(r) => format!("{} · {:.0} s", r.size_bytes.map(|s| fmt_bytes(s as f64)).unwrap_or("?".into()), r.duration_s),
        None => "no successful build".into(),
    };
    let caption = match runs.last() {
        Some(r) if r.alert.is_some() => Some((ERR, format!("▲ {}", r.alert.clone().unwrap_or_default()))),
        _ if failed > 0 => Some((MUTED, format!("{failed} of the last {} build(s) failed (grey stubs)", runs.len()))),
        _ => None,
    };
    let chart = RunChart {
        id: format!("pb{i}"),
        ids: runs.iter().map(|run| RunSelection::Build(run.id)).collect(),
        values,
        flagged,
        tips,
    };
    let Some((index, controls)) = chart.controls(selected, cx) else {
        return div();
    };
    let run = &runs[index];
    let current = chart.ids[index];
    let status = if run.ok { "Build succeeded" } else { "Build failed" };
    let metrics = vec![
        run.size_bytes.map(|bytes| fmt_bytes(bytes as f64)).unwrap_or_else(|| "Size unavailable".into()),
        format!("{:.1} s", run.duration_s),
    ];
    let details = run_details(format!("Build #{} · {} · {status}", run.id, when(run.ts_ms)), metrics, run.alert.as_deref());
    card(target.to_owned(), right, spark(&chart, current, cx), caption).child(controls).child(details)
}

impl StudioApp {
    fn perf_history(&mut self) -> Option<History> {
        let Some(s) = self.backend.studio() else {
            self.perf_ui = PerfUi::default();
            return None;
        };
        if !Weak::ptr_eq(&self.perf_ui.studio, &Arc::downgrade(&s)) {
            self.perf_ui = PerfUi {
                studio: Arc::downgrade(&s),
                ..PerfUi::default()
            };
        }
        if let Some((at, h)) = &self.perf_ui.cache {
            if at.elapsed() < Duration::from_secs(2) {
                return Some(h.clone());
            }
        }
        let h = (
            perf::perf_history(&s.db, HISTORY).unwrap_or_default(),
            perf::build_history(&s.db, HISTORY).unwrap_or_default(),
            perf::recent_alerts(&s.db, 8).unwrap_or_default(),
        );
        self.perf_ui.cache = Some((Instant::now(), h.clone()));
        Some(h)
    }

    pub(super) fn perf_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let Some((scenes, builds, alerts)) = self.perf_history() else {
            return div().text_xs().text_color(rgb(MUTED)).child("Open a project to see its performance history.");
        };
        let profiler = self.perf_ui.selected_profiler.map(RunSelection::Profiler);
        let build = self.perf_ui.selected_build.map(RunSelection::Build);
        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(sections.panel("Profiler")
                .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().text_xs().text_color(rgb(MUTED)).child(format!(
                        "Every profiler gate run and player build is recorded. A run is flagged ▲ when it is more than {:.0}% worse than the median of the previous {} comparable runs (at least {} needed).",
                        perf::THRESHOLD * 100.0,
                        perf::BASELINE_RUNS,
                        perf::MIN_BASELINE
                    )))
                    .child(button("pf-refresh", "Refresh", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.perf_ui.cache = None;
                        cx.notify();
                    }))),
            )
                .when(!alerts.is_empty(), |d| {
                d.child(section("RECENT REGRESSIONS")).children(alerts.iter().map(|(ts, a)| {
                    div().flex().gap_2().child(chip("▲ regression", ERR)).child(div().text_xs().text_color(rgb(MUTED)).child(when(*ts))).child(div().flex_1().min_w_0().text_xs().text_color(rgb(TEXT)).child(a.clone()))
                }))
            }))
            .child(sections.panel("Frame time")
                .child(section(format!("FRAME TIME p95 PER SCENE (last {HISTORY} profiler runs, select a bar or browse runs)")))
                .when(scenes.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No profiler runs yet — the QA agent's unity_profiler_gate records one per capture.")))
                .children(scenes.iter().enumerate().map(|(i, (scene, runs))| scene_card(i, scene, runs, profiler, cx))))
            .child(sections.panel("Build history")
                .child(section(format!("BUILD SIZE PER TARGET (last {HISTORY} builds)")))
                .when(builds.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("No builds yet — {} records one.", super::BUILD_LABEL))))
                .children(builds.iter().enumerate().map(|(i, (target, runs))| build_card(i, target, runs, build, cx))))
            .child(sections.panel("Fixes")
                .child(self.perf_fixer_panel(cx)))
            .child(sections.panel("Size analysis")
                .child(self.size_panel(cx)))
    }
}
