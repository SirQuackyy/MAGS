//! Token budgets: the caps form (Settings and the Usage tab), the "paused by budget" banner with
//! Raise cap / Resume once / Resume, and cost estimates next to "Approve" / "Start autopilot".

use super::StudioApp;
use crate::widgets::{button, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, px, relative, rgb, AnyElement, Context, Div, Entity, SharedString};
use std::time::{Duration, Instant};
use studio_core::budget::{parse_tokens, BudgetConfig, CapField, Check, CheckLevel, Unit};
use studio_core::engine::{BudgetResume, LaunchEstimate};
use studio_core::events::Level;
use studio_core::usage::fmt_tokens;

pub struct BudgetUi {
    feature: Entity<TextInput>,
    daily: Entity<TextInput>,
    run: Entity<TextInput>,
    rate: Entity<TextInput>,
    count_cached: bool,
    error: Option<String>,
    estimates: Vec<(Instant, String, LaunchEstimate)>,
}

/// Cap → text the parser reads back exactly ("500k", "2M", "123456").
fn cap_text(v: Option<i64>) -> String {
    match v {
        None => String::new(),
        Some(n) if n % 1_000_000 == 0 => format!("{}M", n / 1_000_000),
        Some(n) if n % 1_000 == 0 => format!("{}k", n / 1_000),
        Some(n) => n.to_string(),
    }
}

fn input(cx: &mut Context<StudioApp>, placeholder: &str, value: String) -> Entity<TextInput> {
    cx.new(|cx| {
        let mut t = TextInput::new(cx, placeholder, false);
        t.text = value;
        t
    })
}

impl BudgetUi {
    pub fn new(cfg: &BudgetConfig, cx: &mut Context<StudioApp>) -> Self {
        Self {
            feature: input(cx, "Per-feature cap (e.g. 2M) — empty = none", cap_text(cfg.feature_cap)),
            daily: input(cx, "Per-day cap, all agents (e.g. 10M)", cap_text(cfg.daily_cap)),
            run: input(cx, "Per-autopilot-run cap (e.g. 20M)", cap_text(cfg.autopilot_run_cap)),
            rate: input(cx, "Stop at rate-limit % (e.g. 90)", cfg.rate_limit_stop_pct.map(|p| p.to_string()).unwrap_or_default()),
            count_cached: cfg.count_cached_input,
            error: None,
            estimates: vec![],
        }
    }

    fn load(&mut self, cfg: &BudgetConfig, cx: &mut Context<StudioApp>) {
        let set = |e: &Entity<TextInput>, v: String, cx: &mut Context<StudioApp>| e.update(cx, |t, _| t.text = v);
        set(&self.feature, cap_text(cfg.feature_cap), cx);
        set(&self.daily, cap_text(cfg.daily_cap), cx);
        set(&self.run, cap_text(cfg.autopilot_run_cap), cx);
        set(&self.rate, cfg.rate_limit_stop_pct.map(|p| p.to_string()).unwrap_or_default(), cx);
        self.count_cached = cfg.count_cached_input;
        self.estimates.clear();
    }

    /// Read the form into a copy of `base` (errors are shown under the form).
    fn read(&self, base: &BudgetConfig, cx: &Context<StudioApp>) -> Result<BudgetConfig, String> {
        let text = |e: &Entity<TextInput>| e.read(cx).text.trim().to_owned();
        let mut b = base.clone();
        b.feature_cap = parse_tokens(&text(&self.feature)).map_err(|e| format!("per-feature cap: {e}"))?;
        b.daily_cap = parse_tokens(&text(&self.daily)).map_err(|e| format!("per-day cap: {e}"))?;
        b.autopilot_run_cap = parse_tokens(&text(&self.run)).map_err(|e| format!("autopilot run cap: {e}"))?;
        let rate = text(&self.rate);
        b.rate_limit_stop_pct = if rate.is_empty() { None } else { Some(rate.trim_end_matches('%').trim().parse().map_err(|_| format!("rate-limit threshold: `{rate}` is not a percentage"))?) };
        b.count_cached_input = self.count_cached;
        b.validate().map_err(|e| format!("{e:#}"))?;
        Ok(b)
    }
}

fn level_color(c: &Check) -> u32 {
    if c.ignored {
        return MUTED;
    }
    match c.level {
        CheckLevel::Ok => ACCENT,
        CheckLevel::Warn => WARN,
        CheckLevel::Exceeded => ERR,
    }
}

fn check_row(c: &Check) -> Div {
    let color = level_color(c);
    div()
        .flex()
        .items_center()
        .gap_2()
        .child(div().w(px(220.)).truncate().text_xs().text_color(rgb(TEXT)).child(c.label.clone()))
        .child(div().w(px(180.)).h(px(8.)).rounded_xs().bg(rgb(PANEL2)).child(div().h_full().rounded_xs().bg(rgb(color)).w(relative(c.fraction().clamp(0.0, 1.0) as f32))))
        .child(div().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(c.amount()))
        .when(c.ignored, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("resumed — not enforced for this scope")))
        .when(!c.ignored && c.effective_cap > c.cap, |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("includes resume-once headroom (cap {})", fmt_tokens(c.cap)))))
}

fn field_name(f: CapField) -> &'static str {
    match f {
        CapField::Feature => "feature_cap",
        CapField::Daily => "daily_cap",
        CapField::AutopilotRun => "autopilot_run_cap",
        CapField::RateLimit => "rate_limit_stop_pct",
    }
}

impl StudioApp {
    fn save_budget(&mut self, b: BudgetConfig, cx: &mut Context<Self>) {
        let mut c = self.backend.config();
        c.budget = b.clone();
        if let Err(e) = c.validate() {
            self.budget_ui.error = Some(format!("{e:#}"));
            return;
        }
        self.backend.save_config(c);
        self.settings.draft.budget = b.clone();
        self.budget_ui.load(&b, cx);
        self.budget_ui.error = None;
        if let Some(s) = self.backend.studio() {
            s.budget_refresh();
        }
        self.backend.log(Level::Info, "budget", "token budgets saved");
    }

    /// "Raise cap": ×1.5 of what has been spent (or of the cap), rate-limit threshold +5 %.
    fn raise_cap(&mut self, c: &Check, cx: &mut Context<Self>) {
        let mut b = self.backend.config().budget;
        let bump = |cap: i64| ((c.spent.max(cap) as f64 * 1.5 / 1000.0).ceil() as i64 * 1000).max(cap + 1000);
        match c.scope.field() {
            CapField::Feature => b.feature_cap = Some(bump(b.feature_cap.unwrap_or(c.cap))),
            CapField::Daily => b.daily_cap = Some(bump(b.daily_cap.unwrap_or(c.cap))),
            CapField::AutopilotRun => b.autopilot_run_cap = Some(bump(b.autopilot_run_cap.unwrap_or(c.cap))),
            CapField::RateLimit => b.rate_limit_stop_pct = Some((c.spent.max(c.cap) as i32 + 5).min(100)),
        }
        self.save_budget(b, cx);
    }

    fn resume_budget(&mut self, key: String, how: BudgetResume) {
        if let Some(s) = self.backend.studio() {
            if let Err(e) = s.budget_resume(&key, how) {
                self.backend.log(Level::Warn, "budget", format!("{e:#}"));
            }
        }
    }

    /// Banner under the top bar while a budget pause is active.
    pub(super) fn budget_banner(&mut self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = self.backend.studio()?;
        let view = s.budget_view();
        if view.paused.is_empty() {
            return None;
        }
        let pct = view.effective.resume_once_pct;
        let rows: Vec<Div> = view
            .paused
            .iter()
            .enumerate()
            .map(|(i, p)| {
                let c = p.check.clone();
                let key = c.scope.key();
                let from_project = view.project_override.as_ref().is_some_and(|o| o.sets(c.scope.field()));
                let scope_note = if c.scope.is_global() { "no agent turn starts until this is resolved" } else { "only this scope's tasks are paused; other work continues" };
                let (k1, k2) = (key.clone(), key.clone());
                let c2 = c.clone();
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_2()
                    .child(div().text_xs().font_weight(gpui::FontWeight::BOLD).text_color(rgb(WARN)).child(format!("⏸ {} — {}", c.label, c.amount())))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(scope_note))
                    .child(div().flex_1())
                    .child(if from_project {
                        div().text_xs().text_color(rgb(MUTED)).child(format!("cap set in project.toml [budget] {}", field_name(c.scope.field()))).into_any_element()
                    } else {
                        button(("bud-raise", i as u64), if c.unit == Unit::Percent { "Raise threshold (+5 %)" } else { "Raise cap (×1.5)" }, ACCENT)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.raise_cap(&c2, cx);
                                cx.notify();
                            }))
                            .into_any_element()
                    })
                    .child(button(("bud-once", i as u64), if c.unit == Unit::Percent { "Resume for this window".to_owned() } else { format!("Resume once (+{pct} %)") }, OK).on_click(cx.listener(move |this, _, _, cx| {
                        this.resume_budget(k1.clone(), BudgetResume::Once);
                        cx.notify();
                    })))
                    .child(button(("bud-always", i as u64), "Resume (ignore cap)", WARN).on_click(cx.listener(move |this, _, _, cx| {
                        this.resume_budget(k2.clone(), BudgetResume::Always);
                        cx.notify();
                    })))
            })
            .collect();
        Some(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .px_3()
                .py_1()
                .bg(rgb(PANEL2))
                .border_b_1()
                .border_color(rgb(WARN))
                .child(div().text_xs().text_color(rgb(TEXT)).child(
                    "Agents paused by a token budget: running agent turns were interrupted and their tasks marked paused (no retries used). Merges and gates are not affected.",
                ))
                .children(rows)
                .into_any_element(),
        )
    }

    /// Caps form + live spend (Settings and the Usage tab).
    pub(super) fn budget_section(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let studio = self.backend.studio();
        let view = studio.as_ref().map(|s| s.budget_view());
        let cc = self.budget_ui.count_cached;
        let mut status: Vec<Div> = vec![];
        if let Some(v) = &view {
            for c in &v.checks {
                status.push(check_row(c));
            }
            if v.effective.daily_cap.is_some() {
                status.push(div().text_xs().text_color(rgb(MUTED)).child(format!("The daily budget resets at local midnight ({}).", super::perf::when(v.day_resets_ms))));
            }
            if let Some(why) = &v.autopilot_block {
                status.push(div().text_xs().text_color(rgb(WARN)).child(format!("Autopilot is not launching new items: {why}")));
            }
            if let Some(o) = &v.project_override {
                let mut parts = vec![];
                for (name, val) in [("feature cap", o.feature_cap), ("daily cap", o.daily_cap), ("autopilot run cap", o.autopilot_run_cap)] {
                    if let Some(v) = val {
                        parts.push(format!("{name} {}", fmt_tokens(v)));
                    }
                }
                if let Some(p) = o.rate_limit_stop_pct {
                    parts.push(format!("rate-limit stop {p} %"));
                }
                if let Some(b) = o.count_cached_input {
                    parts.push(format!("count cached input = {b}"));
                }
                status.push(div().text_xs().text_color(rgb(ACCENT)).child(format!("This project's .gamedev-agent/project.toml [budget] overrides: {}.", parts.join(", "))));
            }
            if let Some(e) = &v.override_error {
                status.push(div().text_xs().text_color(rgb(ERR)).child(format!("project.toml [budget] ignored: {e}")));
            }
        }
        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section("TOKEN BUDGETS"))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "Agents warn at {} % and pause at 100 % of a cap. Spend = input + output tokens{}. Leave a field empty for no cap; 500k, 1.5M and 250000 all work. A project can override these in .gamedev-agent/project.toml [budget].",
                self.backend.config().budget.warn_pct,
                if cc { " (cached input included)" } else { " (cached input excluded)" }
            )))
            .child(div().flex().gap_1().child(self.budget_ui.feature.clone()).child(self.budget_ui.daily.clone()))
            .child(div().flex().gap_1().child(self.budget_ui.run.clone()).child(self.budget_ui.rate.clone()))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(button("bud-cached", format!("{}Count cached input tokens", if cc { "● " } else { "○ " }), if cc { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        this.budget_ui.count_cached = !this.budget_ui.count_cached;
                        cx.notify();
                    })))
                    .child(primary("bud-save", "Save budgets", OK).on_click(cx.listener(|this, _, _, cx| {
                        let base = this.backend.config().budget;
                        match this.budget_ui.read(&base, cx) {
                            Ok(b) => this.save_budget(b, cx),
                            Err(e) => this.budget_ui.error = Some(e),
                        }
                        cx.notify();
                    }))),
            )
            .when_some(self.budget_ui.error.clone(), |d, e| d.child(div().text_xs().text_color(rgb(ERR)).child(e)))
            .when(view.is_none(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("Open a project to see what it has spent against these caps.")))
            .children(status)
    }

    fn cached_estimate(&mut self, key: &str, f: impl FnOnce(&studio_core::engine::Studio) -> anyhow::Result<LaunchEstimate>) -> Option<LaunchEstimate> {
        let s = self.backend.studio()?;
        self.budget_ui.estimates.retain(|(at, _, _)| at.elapsed() < Duration::from_secs(3));
        if let Some((_, _, e)) = self.budget_ui.estimates.iter().find(|(_, k, _)| k == key) {
            return Some(e.clone());
        }
        let e = f(s.as_ref()).ok()?;
        self.budget_ui.estimates.push((Instant::now(), key.to_owned(), e.clone()));
        Some(e)
    }

    fn estimate_line(e: &LaunchEstimate, no_history: &str) -> Div {
        let mut parts = vec![match &e.estimate {
            Some(est) => format!("Estimated cost: ~{} tokens ({})", fmt_tokens(est.tokens), est.basis),
            None => format!("Estimated cost: no history yet ({no_history})"),
        }];
        for (label, left) in &e.remaining {
            parts.push(format!("{label} left: {}", if *left <= 0 { "none".to_owned() } else { fmt_tokens(*left) }));
        }
        div()
            .flex()
            .flex_col()
            .child(div().text_xs().text_color(rgb(MUTED)).child(SharedString::from(parts.join(" · "))))
            .when_some(e.warning.clone(), |d, w| d.child(div().text_xs().text_color(rgb(WARN)).child(format!("▲ {w}"))))
    }

    /// Next to "Approve Idea": estimate for building this blueprint vs the caps left.
    pub(super) fn budget_estimate_line(&mut self, idea: &str) -> Option<Div> {
        let id = idea.to_owned();
        let e = self.cached_estimate(&format!("feature:{idea}"), move |s| s.budget_feature_estimate(&id))?;
        Some(Self::estimate_line(&e, "it is learned from features you finish"))
    }

    /// Next to "Start autopilot": estimate for the queued backlog vs the caps left.
    pub(super) fn autopilot_estimate_line(&mut self) -> Option<Div> {
        let e = self.cached_estimate("autopilot", |s| s.budget_autopilot_estimate())?;
        if e.estimate.is_none() && e.remaining.is_empty() {
            return None;
        }
        Some(Self::estimate_line(&e, "finish a feature first"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cap_text_round_trips_through_the_parser() {
        for v in [None, Some(500_000), Some(2_000_000), Some(1_234_567), Some(1_500), Some(7)] {
            assert_eq!(parse_tokens(&cap_text(v)).unwrap(), v, "{v:?}");
        }
        assert_eq!(cap_text(Some(2_000_000)), "2M");
        assert_eq!(cap_text(Some(1_500_000)), "1500k");
    }
}
