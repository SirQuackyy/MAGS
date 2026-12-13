//! Usage tab: token totals per feature, per agent role and per task (input / cached / output),
//! the Codex rate-limit windows, and the most expensive tasks.

use super::perf::tip;
use super::StudioApp;
use crate::widgets::{button, section, theme::*};
use gpui::{div, prelude::*, px, rgb, relative, Context, Div, SharedString};
use std::time::{Duration, Instant};
use studio_core::usage::{fmt_tokens, UsageRow, UsageSummary};

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Range {
    Day,
    Week,
    #[default]
    All,
}

impl Range {
    fn since_ms(self) -> Option<i64> {
        let now = studio_core::db::now_ms();
        match self {
            Range::Day => Some(now - 86_400_000),
            Range::Week => Some(now - 7 * 86_400_000),
            Range::All => None,
        }
    }
    fn label(self) -> &'static str {
        match self {
            Range::Day => "Last 24 h",
            Range::Week => "Last 7 days",
            Range::All => "All time",
        }
    }
}

const TOP_N: usize = 10;

#[derive(Default)]
pub struct UsageUi {
    pub range: Range,
    cache: Option<(Instant, Range, UsageSummary)>,
}

/// Horizontal magnitude bar (single hue) in a fixed track.
fn hbar(frac: f64) -> Div {
    div()
        .w(px(140.))
        .h(px(6.))
        .rounded_xs()
        .bg(rgb(PANEL2))
        .child(div().h_full().rounded_xs().bg(rgb(ACCENT)).w(relative(frac.clamp(0.0, 1.0) as f32)))
}

fn usage_rows(id: &'static str, rows: &[UsageRow]) -> Vec<gpui::Stateful<Div>> {
    let max = rows.iter().map(|r| r.tokens.total).max().unwrap_or(0).max(1) as f64;
    rows.iter()
        .enumerate()
        .map(|(i, r)| {
            let t = r.tokens;
            let detail: SharedString = format!(
                "{} · {} thread(s)\ninput {} (cached {}, {:.0}%) · output {} (reasoning {}) · total {}",
                r.label,
                r.threads,
                fmt_tokens(t.input),
                fmt_tokens(t.cached_input),
                if t.input > 0 { t.cached_input as f64 * 100.0 / t.input as f64 } else { 0.0 },
                fmt_tokens(t.output),
                fmt_tokens(t.reasoning),
                fmt_tokens(t.total)
            )
            .into();
            div()
                .id((id, i as u64))
                .flex()
                .items_center()
                .gap_2()
                .py(px(2.))
                .hover(|d| d.bg(rgb(PANEL2)))
                .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(TEXT)).child(r.label.clone()))
                .child(hbar(t.total as f64 / max))
                .child(div().w(px(150.)).text_xs().font_family(MONO).text_color(rgb(MUTED)).child(format!(
                    "{:>7} in {:>7} out",
                    fmt_tokens(t.input),
                    fmt_tokens(t.output)
                )))
                .child(div().w(px(56.)).text_xs().font_family(MONO).text_color(rgb(TEXT)).child(fmt_tokens(t.total)))
                .tooltip(tip(detail))
        })
        .collect()
}

impl StudioApp {
    fn usage_summary(&mut self) -> Option<UsageSummary> {
        let s = self.backend.studio()?;
        let range = self.usage_ui.range;
        if let Some((at, r, sum)) = &self.usage_ui.cache {
            if *r == range && at.elapsed() < Duration::from_secs(2) {
                return Some(sum.clone());
            }
        }
        let sum = studio_core::usage::summary(&s.db, range.since_ms(), TOP_N).unwrap_or_default();
        self.usage_ui.cache = Some((Instant::now(), range, sum.clone()));
        Some(sum)
    }

    pub(super) fn usage_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let Some(sum) = self.usage_summary() else {
            return div().text_xs().text_color(rgb(MUTED)).child("Open a project to see its token usage.");
        };
        let studio = self.backend.studio();
        let limits = studio.as_ref().and_then(|s| s.gate.latest().map(|snap| (None, snap)).or_else(|| studio_core::usage::load_rate_limits(&s.db).map(|r| (Some(r.ts_ms), r.snapshot))));
        let now_s = studio_core::db::now_ms() / 1000;
        let range = self.usage_ui.range;
        let o = sum.overall;

        let mut limit_rows: Vec<Div> = vec![];
        match &limits {
            Some((stored_at, snap)) => {
                for (label, used, reset) in studio_core::usage::windows(snap, now_s) {
                    let (fill, state) = match used {
                        100.. => (ERR, "✕ limit reached"),
                        80..=99 => (WARN, "▲ almost used up"),
                        _ => (ACCENT, ""),
                    };
                    limit_rows.push(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().w(px(110.)).text_xs().text_color(rgb(TEXT)).child(label))
                            .child(div().w(px(180.)).h(px(8.)).rounded_xs().bg(rgb(PANEL2)).child(div().h_full().rounded_xs().bg(rgb(fill)).w(relative(used as f32 / 100.0))))
                            .child(div().w(px(70.)).text_xs().font_family(MONO).text_color(rgb(TEXT)).child(format!("{used}% used")))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(reset))
                            .when(!state.is_empty(), |d| d.child(div().text_xs().text_color(rgb(fill)).child(state))),
                    );
                }
                if let Some(ts) = stored_at {
                    limit_rows.push(div().text_xs().text_color(rgb(MUTED)).child(format!("snapshot from {} (refresh for current numbers)", super::perf::when(*ts))));
                }
                if limit_rows.is_empty() {
                    limit_rows.push(div().text_xs().text_color(rgb(MUTED)).child("Codex reported no rate-limit windows for this account."));
                }
            }
            None => limit_rows.push(div().text_xs().text_color(rgb(MUTED)).child("No rate-limit snapshot yet — agents report one while they run, or click Refresh limits.")),
        }

        let range_btns: Vec<_> = [Range::Day, Range::Week, Range::All]
            .into_iter()
            .map(|r| {
                button(SharedString::from(format!("ur-{r:?}")), r.label(), if r == range { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    this.usage_ui.range = r;
                    this.usage_ui.cache = None;
                    cx.notify();
                }))
            })
            .collect();

        let stat = |label: &'static str, v: String| {
            div()
                .flex()
                .flex_col()
                .p_2()
                .rounded_md()
                .bg(rgb(PANEL2))
                .child(div().text_xs().text_color(rgb(MUTED)).child(label))
                .child(div().text_lg().font_family(MONO).text_color(rgb(TEXT)).child(v))
        };
        let cached_pct = if o.input > 0 { o.cached_input as f64 * 100.0 / o.input as f64 } else { 0.0 };

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().text_xs().text_color(rgb(MUTED)).child("Tokens used by this project's Codex threads (each thread's latest cumulative count)."))
                    .children(range_btns)
                    .child(button("u-refresh", "Refresh limits", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.backend.refresh_rate_limits();
                        this.usage_ui.cache = None;
                        cx.notify();
                    }))),
            )
            .child(sections.panel("Rate limits")
                .children(limit_rows))
            .child(sections.panel("Usage breakdown")
                .child(section(format!("TOTALS — {}", range.label().to_uppercase())))
                .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(stat("Total tokens", fmt_tokens(o.total)))
                    .child(stat("Input", fmt_tokens(o.input)))
                    .child(stat("Cached input", format!("{} ({cached_pct:.0}%)", fmt_tokens(o.cached_input))))
                    .child(stat("Output", fmt_tokens(o.output)))
                    .child(stat("Threads", sum.threads.to_string())),
            )
                .when(sum.threads == 0, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No agent activity recorded in this range yet.")))
                .when(!sum.by_feature.is_empty(), |d| d.child(section("PER FEATURE")).children(usage_rows("uf", &sum.by_feature)))
                .when(!sum.by_role.is_empty(), |d| d.child(section("PER AGENT ROLE")).children(usage_rows("ur", &sum.by_role)))
                .when(!sum.top_tasks.is_empty(), |d| d.child(section(format!("TOP {TOP_N} MOST EXPENSIVE TASKS"))).children(usage_rows("ut", &sum.top_tasks))))
    }
}
