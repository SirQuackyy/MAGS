//! Performance tab: p95 frame-time trend per scene (every `unity_profiler_gate` run) and
//! player-build size per target, with the regressions the alert rule flagged.

use super::StudioApp;
use crate::widgets::{button, chip, section, theme::*};
use gpui::{div, prelude::*, px, rgb, AnyView, App, Context, Div, SharedString, Window};
use std::time::{Duration, Instant};
use studio_core::perf::{self, fmt_bytes, BuildRun, PerfRun};

/// Runs shown per scene / target.
const HISTORY: usize = 30;
const SPARK_H: f32 = 36.0;
/// The frame budget the profiler gate enforces by default (60 fps).
const BUDGET_MS: f64 = 16.6;

type History = (Vec<(String, Vec<PerfRun>)>, Vec<(String, Vec<BuildRun>)>, Vec<(i64, String)>);

#[derive(Default)]
pub struct PerfUi {
    cache: Option<(Instant, History)>,
}

/// Hover tooltip body.
pub struct Tip(SharedString);

impl Render for Tip {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        div().px_2().py_1().rounded_md().border_1().border_color(rgb(BORDER)).bg(rgb(PANEL)).text_xs().text_color(rgb(TEXT)).child(self.0.clone())
    }
}

/// `.tooltip(tip(text))` for any stateful element.
pub fn tip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = text.into();
    move |_, cx| cx.new(|_| Tip(text.clone())).into()
}

/// Local date + time, e.g. "Dec 11 14:05".
pub fn when(ms: i64) -> String {
    jiff::Timestamp::from_millisecond(ms).map(|t| t.to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%b %d %H:%M").to_string()).unwrap_or_default()
}

/// One sparkline: bars anchored to the baseline, single hue; flagged (regressed) bars use the
/// error color and the caption says so in words, so color is never the only cue.
fn spark(id: &str, values: &[Option<f64>], flagged: &[bool], tips: Vec<String>) -> Div {
    let heights = perf::sparkline(values);
    div().flex().items_end().gap(px(2.)).h(px(SPARK_H)).children(heights.into_iter().enumerate().zip(tips).map(|((i, h), t)| {
        let bad = flagged.get(i).copied().unwrap_or(false);
        let missing = values.get(i).copied().flatten().is_none();
        div()
            .id(SharedString::from(format!("{id}-{i}")))
            .w(px(6.))
            .h(px(if missing { 2.0 } else { (h as f32 * SPARK_H).max(2.0) }))
            .rounded_t_xs()
            .bg(rgb(if missing { BORDER } else if bad { ERR } else { ACCENT }))
            .tooltip(tip(t))
    }))
}

fn card(title: String, right: String, body: Div, caption: Option<(u32, String)>) -> Div {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .p_2()
        .rounded_md()
        .bg(rgb(PANEL2))
        .child(div().flex().items_center().gap_2().child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(TEXT)).child(title)).child(div().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(right)))
        .child(body)
        .when_some(caption, |d, (c, t)| d.child(div().text_xs().text_color(rgb(c)).child(t)))
}

fn scene_card(i: usize, scene: &str, runs: &[PerfRun]) -> Div {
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
    card(scene.to_owned(), right, spark(&format!("ps{i}"), &values, &flagged, tips), caption)
}

fn build_card(i: usize, target: &str, runs: &[BuildRun]) -> Div {
    let values: Vec<Option<f64>> = runs.iter().map(|r| r.size_bytes.map(|s| s as f64)).collect();
    let flagged: Vec<bool> = runs.iter().map(|r| r.alert.is_some()).collect();
    let tips = runs
        .iter()
        .map(|r| {
            format!(
                "{} · {} · {:.0} s{}{}",
                when(r.ts_ms),
                if r.ok { r.size_bytes.map(|s| fmt_bytes(s as f64)).unwrap_or_else(|| "size unknown".into()) } else { "✕ failed".into() },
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
    card(target.to_owned(), right, spark(&format!("pb{i}"), &values, &flagged, tips), caption)
}

impl StudioApp {
    fn perf_history(&mut self) -> Option<History> {
        let s = self.backend.studio()?;
        if let Some((at, h)) = &self.perf_ui.cache {
            if at.elapsed() < Duration::from_secs(2) {
                return Some(h.clone());
            }
        }
        let h = (perf::perf_history(&s.db, HISTORY).unwrap_or_default(), perf::build_history(&s.db, HISTORY).unwrap_or_default(), perf::recent_alerts(&s.db, 8).unwrap_or_default());
        self.perf_ui.cache = Some((Instant::now(), h.clone()));
        Some(h)
    }

    pub(super) fn perf_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let Some((scenes, builds, alerts)) = self.perf_history() else {
            return div().text_xs().text_color(rgb(MUTED)).child("Open a project to see its performance history.");
        };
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
                .child(section(format!("FRAME TIME p95 PER SCENE (last {HISTORY} profiler runs, hover a bar for details)")))
                .when(scenes.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No profiler runs yet — the QA agent's unity_profiler_gate records one per capture.")))
                .children(scenes.iter().enumerate().map(|(i, (scene, runs))| scene_card(i, scene, runs))))
            .child(sections.panel("Build history")
                .child(section(format!("BUILD SIZE PER TARGET (last {HISTORY} builds)")))
                .when(builds.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("No builds yet — {} records one.", super::BUILD_LABEL))))
                .children(builds.iter().enumerate().map(|(i, (target, runs))| build_card(i, target, runs))))
            .child(sections.panel("Fixes")
                .child(self.perf_fixer_panel(cx)))
            .child(sections.panel("Size analysis")
                .child(self.size_panel(cx)))
    }
}
