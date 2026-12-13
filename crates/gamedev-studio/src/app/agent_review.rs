//! Agent review tab: per-role cards (success rate with an 8-week sparkline, retries, gate
//! failures by gate, Tier-1 / Tier-2 rejections, tokens and minutes per task, current model
//! route), the common failure patterns, routing advice (Apply changes Settings → Models), A/B
//! outcomes, and AGENT.md / GLOBAL_RULES.md improvement proposals shown as diffs — Accept
//! writes and commits the file, Reject records the decision. Agents only read these stats.

use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*};
use gpui::{div, prelude::*, px, rgb, Context, SharedString};
use std::collections::BTreeSet;
use studio_core::agent_review::proposals::{line_diff, DiffOp};
use studio_core::agent_review::{AdviceKind, MetricSnapshot, ProposalStatus, RoleStats};
use studio_core::engine::agent_review::AgentReviewView;
use studio_core::events::Level;
use studio_core::Role;

pub(super) struct AgentReviewUi {
    view: Option<AgentReviewView>,
    loaded_ms: i64,
    error: Option<String>,
    generating: BTreeSet<Role>,
    confirm_accept: Option<String>,
    dismissed_advice: BTreeSet<String>,
    expanded: BTreeSet<String>,
    message: Option<(u32, String)>,
}

impl AgentReviewUi {
    pub fn new() -> Self {
        Self { view: None, loaded_ms: 0, error: None, generating: BTreeSet::new(), confirm_accept: None, dismissed_advice: BTreeSet::new(), expanded: BTreeSet::new(), message: None }
    }
}

fn pct(v: Option<f64>) -> String {
    v.map(|r| format!("{:.0}%", r * 100.0)).unwrap_or_else(|| "—".into())
}

fn rate_color(v: Option<f64>) -> u32 {
    match v {
        Some(r) if r >= 0.85 => OK,
        Some(r) if r >= 0.6 => WARN,
        Some(_) => ERR,
        None => MUTED,
    }
}

/// Bar heights (px) for the weekly success sparkline: `None` weeks get a 2 px grey stub.
fn spark_heights(weeks: &[Option<f64>], max_px: f32) -> Vec<(f32, u32)> {
    weeks.iter().map(|w| match w {
        Some(r) => ((r.clamp(0.0, 1.0) as f32 * max_px).max(2.0), rate_color(Some(*r))),
        None => (2.0, BORDER),
    }).collect()
}

/// Fold long unchanged runs of a diff: keep 2 lines of context around changes.
fn fold_diff(lines: &[(DiffOp, String)]) -> Vec<Option<(DiffOp, String)>> {
    let near = |i: usize| lines.iter().enumerate().any(|(j, (o, _))| *o != DiffOp::Same && j.abs_diff(i) <= 2);
    let mut out: Vec<Option<(DiffOp, String)>> = vec![];
    for (i, l) in lines.iter().enumerate() {
        if l.0 != DiffOp::Same || near(i) {
            out.push(Some(l.clone()));
        } else if out.last().is_none_or(|x| x.is_some()) {
            out.push(None);
        }
    }
    out
}

fn snapshot_line(s: &MetricSnapshot) -> String {
    format!("{} task(s) · success {} · gate failures/task {} · Tier-2 rejects {}", s.tasks, pct(s.success_rate), s.gate_failures_per_task.map(|v| format!("{v:.2}")).unwrap_or_else(|| "—".into()), pct(s.tier2_reject_rate))
}

impl StudioApp {
    fn agent_review_refresh(&mut self, force: bool) {
        let now = studio_core::db::now_ms();
        if !force && now - self.agent_review_ui.loaded_ms < 10_000 {
            return;
        }
        let Some(s) = self.backend.studio() else { return };
        self.agent_review_ui.loaded_ms = now;
        match s.agent_review() {
            Ok(v) => {
                self.agent_review_ui.view = Some(v);
                self.agent_review_ui.error = None;
            }
            Err(e) => self.agent_review_ui.error = Some(format!("{e:#}")),
        }
    }

    fn agent_review_propose(&mut self, role: Role, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if !self.agent_review_ui.generating.insert(role) {
            return;
        }
        let handle = self.backend.rt.spawn(async move { s.agent_review_generate(role).await });
        cx.spawn(async move |this, cx| {
            let r = handle.await;
            let _ = this.update(cx, |app, cx| {
                app.agent_review_ui.generating.remove(&role);
                app.agent_review_ui.message = Some(match r {
                    Ok(Ok((n, dropped))) => (if n > 0 { OK } else { MUTED }, format!("{}: {n} proposal(s){}", role.display_name(), if dropped.is_empty() { String::new() } else { format!(" ({} dropped: {})", dropped.len(), dropped.join("; ")) })),
                    Ok(Err(e)) => (ERR, format!("{e:#}")),
                    Err(e) => (ERR, format!("{e}")),
                });
                app.agent_review_refresh(true);
                cx.notify();
            });
        })
        .detach();
    }

    fn agent_review_decide(&mut self, id: String, accept: bool) {
        let Some(s) = self.backend.studio() else { return };
        let r = if accept { s.agent_review_accept(&id).map(|c| format!("accepted{}", c.map(|c| format!(" (commit {})", &c[..c.len().min(10)])).unwrap_or_default())) } else { s.agent_review_reject(&id).map(|_| "rejected".to_string()) };
        self.agent_review_ui.message = Some(match r {
            Ok(m) => (OK, m),
            Err(e) => (ERR, format!("{e:#}")),
        });
        self.agent_review_ui.confirm_accept = None;
        self.agent_review_refresh(true);
    }

    /// Apply routing advice: change the machine route in Settings → Models (the user clicked).
    fn agent_review_apply_advice(&mut self, route_key: String, suggested: studio_core::models::ModelChoice) {
        let mut cfg = self.backend.config();
        cfg.codex.routes.insert(route_key.clone(), suggested.clone());
        self.backend.save_config(cfg);
        self.backend.log(Level::Info, "agent-review", format!("route {route_key} → {} (Settings → Models)", suggested.label()));
        self.agent_review_ui.message = Some((OK, format!("{route_key} now uses {} — new sessions pick it up", suggested.label())));
        self.agent_review_refresh(true);
    }

    fn agent_review_role_card(&self, s: &RoleStats, cx: &mut Context<Self>) -> gpui::AnyElement {
        let role = s.role;
        let generating = role.is_some_and(|r| self.agent_review_ui.generating.contains(&r));
        let mut spark = div().flex().items_end().gap(px(2.)).h(px(24.));
        for (h, c) in spark_heights(&s.weekly_success, 24.0) {
            spark = spark.child(div().w(px(6.)).h(px(h)).bg(rgb(c)).rounded_sm());
        }
        let mut gates = div().flex().flex_wrap().gap_1();
        for (k, n) in &s.gate_failures {
            gates = gates.child(chip(format!("{} ×{n}", k.label()), WARN));
        }
        let mut card = div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .w(px(330.))
            .rounded_md()
            .bg(rgb(PANEL2))
            .child(div().flex().items_center().gap_1().child(div().flex_1().text_sm().text_color(rgb(TEXT)).child(s.role_name())).child(chip(format!("success {}", pct(s.success_rate)), rate_color(s.success_rate))))
            .child(div().flex().gap_2().items_end().child(spark).child(div().text_xs().text_color(rgb(MUTED)).child("last 8 weeks")))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{} task(s): {} done, {} failed, {} cancelled · {} retries · avg {:.1} attempt(s)",
                s.tasks, s.done, s.failed, s.cancelled, s.retries, s.avg_attempts
            )))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "{} tokens/task · {} min/task · model: {}",
                s.tokens_per_task.map(|t| format!("{:.0}k", t / 1000.0)).unwrap_or_else(|| "—".into()),
                s.minutes_per_task.map(|m| format!("{m:.1}")).unwrap_or_else(|| "—".into()),
                if s.route.is_empty() { "default" } else { s.route.as_str() }
            )));
        if s.tier2_total > 0 {
            card = card.child(div().text_xs().text_color(rgb(if s.tier2_rejected > 0 { WARN } else { MUTED })).child(format!("Tier-2: {} of {} asset(s) rejected or sent back", s.tier2_rejected, s.tier2_total)));
        }
        if s.tier1_rejected + s.tier1_revised > 0 {
            card = card.child(div().text_xs().text_color(rgb(WARN)).child(format!("Tier-1: {} blueprint(s) rejected, {} revised with constraints", s.tier1_rejected, s.tier1_revised)));
        }
        if !s.gate_failures.is_empty() {
            card = card.child(gates);
        }
        if let Some(r) = role {
            card = card.child(
                button(SharedString::from(format!("ar-prop-{}", r.dir())), if generating { "Asking the Ideation agent…".to_string() } else { "Propose instruction improvements".to_string() }, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                    this.agent_review_propose(r, cx);
                    cx.notify();
                })),
            );
        }
        card.into_any_element()
    }

    pub(super) fn agent_review_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        if self.backend.studio().is_none() {
            return div().text_xs().text_color(rgb(MUTED)).child("Open a Unity project first (Setup tab).").into_any_element();
        }
        self.agent_review_refresh(false);
        let mut col = div().flex().flex_col().gap_2();
        col = col.child(div().text_xs().text_color(rgb(MUTED)).child(
            "How each agent is doing, from what the studio recorded: finished tasks, retries, merge-gate failures, your blueprint and asset rejections, tokens and time. Ask for instruction improvements per role — they arrive as diffs you accept or reject; nothing changes on its own. Routing advice suggests model settings; Apply changes Settings → Models.",
        ));
        col = col.child(div().flex().gap_1().child(button("ar-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
            this.agent_review_refresh(true);
            cx.notify();
        }))));
        if let Some((c, m)) = &self.agent_review_ui.message {
            col = col.child(div().text_xs().text_color(rgb(*c)).child(m.clone()));
        }
        if let Some(e) = &self.agent_review_ui.error {
            col = col.child(div().text_xs().text_color(rgb(ERR)).child(format!("⚠ {e}")));
        }
        let Some(view) = self.agent_review_ui.view.clone() else {
            return col.into_any_element();
        };

        // ------------------------------------------------------------ roles
        col = col.child(desk.heading("Roles", "Roles"));
        if view.stats.is_empty() {
            col = col.child(div().text_xs().text_color(rgb(MUTED)).child("No agent activity yet — stats appear after the first features run."));
        }
        let mut grid = div().flex().flex_wrap().gap_2();
        for s in &view.stats {
            grid = grid.child(self.agent_review_role_card(s, cx));
        }
        col = col.child(grid);

        // ------------------------------------------------------------ patterns
        col = col.child(desk.heading("Failures", format!("COMMON FAILURE PATTERNS ({})", view.clusters.len())));
        if view.clusters.is_empty() {
            col = col.child(div().text_xs().text_color(rgb(MUTED)).child("No repeated failure pattern yet."));
        }
        for c in &view.clusters {
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .p_1()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .child(div().flex().gap_1().items_center().child(chip(format!("×{}", c.count), WARN)).child(div().text_xs().text_color(rgb(TEXT)).child(c.label.clone())).child(div().text_xs().text_color(rgb(MUTED)).child(c.roles.iter().map(|r| r.display_name()).collect::<Vec<_>>().join(", "))))
                    .children(c.examples.iter().map(|e| div().text_xs().text_color(rgb(MUTED)).child(format!("“{e}”")))),
            );
        }

        // ------------------------------------------------------------ routing advice
        let advice: Vec<_> = view.advice.iter().filter(|a| !self.agent_review_ui.dismissed_advice.contains(&a.route_key)).cloned().collect();
        col = col.child(desk.heading("Routing", format!("ROUTING ADVICE ({})", advice.len())));
        if advice.is_empty() {
            col = col.child(div().text_xs().text_color(rgb(MUTED)).child(format!("Nothing to suggest (needs at least {} finished tasks per role).", studio_core::agent_review::MIN_TASKS)));
        }
        for (ix, a) in advice.into_iter().enumerate() {
            let (key, sug, key2) = (a.route_key.clone(), a.suggested.clone(), a.route_key.clone());
            col = col.child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .p_1()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .child(chip(if a.kind == AdviceKind::Cheaper { "cheaper" } else { "stronger" }, if a.kind == AdviceKind::Cheaper { OK } else { WARN }))
                    .child(div().w(px(140.)).text_xs().text_color(rgb(TEXT)).child(a.role.display_name()))
                    .child(div().flex_1().text_xs().text_color(rgb(MUTED)).child(format!("{} → {} — {}", if a.current.is_empty() { "default".into() } else { a.current.label() }, a.suggested.label(), a.reason)))
                    .child(button(SharedString::from(format!("ar-apply{ix}")), "Apply", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                        this.agent_review_apply_advice(key.clone(), sug.clone());
                        cx.notify();
                    })))
                    .child(button(SharedString::from(format!("ar-dismiss{ix}")), "Dismiss", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        this.agent_review_ui.dismissed_advice.insert(key2.clone());
                        cx.notify();
                    }))),
            );
        }
        if !view.ab.is_empty() {
            col = col.child(desk.heading("Experiments", "A/B OUTCOMES"));
            let mut row = div().flex().flex_wrap().gap_1();
            for (m, (w, l)) in &view.ab {
                row = row.child(chip(format!("{m}: {w} kept / {l} discarded"), if w >= l { OK } else { MUTED }));
            }
            col = col.child(row);
        }

        // ------------------------------------------------------------ proposals
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        let pending = view.proposals.iter().filter(|p| p.status == ProposalStatus::Pending).count();
        col = col.child(desk.heading("Proposals", format!("IMPROVEMENT PROPOSALS ({pending} pending)")));
        if view.proposals.is_empty() {
            col = col.child(div().text_xs().text_color(rgb(MUTED)).child("None yet — use \"Propose instruction improvements\" on a role card."));
        }
        for (ix, p) in view.proposals.iter().take(40).enumerate() {
            let id = p.id.clone();
            let expanded = p.status == ProposalStatus::Pending || self.agent_review_ui.expanded.contains(&p.id);
            let (status_txt, status_col) = match p.status {
                ProposalStatus::Pending => ("pending", ACCENT),
                ProposalStatus::Accepted => ("accepted", OK),
                ProposalStatus::Rejected => ("rejected", MUTED),
            };
            let mut card = div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .rounded_md()
                .bg(rgb(PANEL2))
                .child(
                    div()
                        .id(SharedString::from(format!("ar-p{ix}")))
                        .flex()
                        .gap_1()
                        .items_center()
                        .cursor_pointer()
                        .child(chip(status_txt, status_col))
                        .child(chip(p.role.display_name(), MUTED))
                        .child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(p.title.clone()))
                        .child(div().text_xs().text_color(rgb(MUTED)).child(p.file.clone()))
                        .on_click(cx.listener({
                            let id = id.clone();
                            move |this, _, _, cx| {
                                if !this.agent_review_ui.expanded.remove(&id) {
                                    this.agent_review_ui.expanded.insert(id.clone());
                                }
                                cx.notify();
                            }
                        })),
                );
            if expanded {
                card = card
                    .when(!p.rationale.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("Why: {}", p.rationale))))
                    .when(!p.expected_effect.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("Expected: {}", p.expected_effect))));
                // diff against the current file (shows the edit even if the proposal is stale)
                let old = root.as_ref().and_then(|r| std::fs::read_to_string(r.join(&p.file)).ok()).unwrap_or_default();
                let new = studio_core::agent_review::proposals::apply_edits(&old, &p.edits).ok();
                let mut diff = div().flex().flex_col().p_1().rounded_md().bg(rgb(BG)).font_family(MONO);
                match (&p.status, new) {
                    (ProposalStatus::Pending, Some(new)) => {
                        for l in fold_diff(&line_diff(&old, &new)) {
                            diff = diff.child(match l {
                                None => div().text_xs().text_color(rgb(MUTED)).child("  ⋯"),
                                Some((DiffOp::Add, t)) => div().text_xs().text_color(rgb(OK)).child(format!("+ {t}")),
                                Some((DiffOp::Del, t)) => div().text_xs().text_color(rgb(ERR)).child(format!("- {t}")),
                                Some((DiffOp::Same, t)) => div().text_xs().text_color(rgb(MUTED)).child(format!("  {t}")),
                            });
                        }
                        card = card.child(diff);
                    }
                    (ProposalStatus::Pending, None) => card = card.child(div().text_xs().text_color(rgb(WARN)).child("The file changed since this proposal was made — generate proposals again.")),
                    _ => {
                        for e in &p.edits {
                            diff = diff.child(div().text_xs().text_color(rgb(OK)).child(format!("+ {}", e.replace.lines().next().unwrap_or_default())));
                        }
                        card = card.child(diff);
                    }
                }
                if let Some(b) = &p.baseline {
                    card = card.child(div().text_xs().text_color(rgb(MUTED)).child(format!("Before: {}", snapshot_line(b))));
                }
                if p.status == ProposalStatus::Accepted {
                    let after = self.backend.studio().and_then(|s| s.agent_review_after(p));
                    card = card.child(div().text_xs().text_color(rgb(TEXT)).child(match after {
                        Some(a) if a.tasks > 0 => format!("After: {}", snapshot_line(&a)),
                        _ => "After: no tasks finished since it was accepted yet".into(),
                    }));
                }
                if p.status == ProposalStatus::Pending {
                    let confirming = self.agent_review_ui.confirm_accept.as_deref() == Some(p.id.as_str());
                    let (a_id, r_id) = (id.clone(), id.clone());
                    card = card.child(
                        div()
                            .flex()
                            .gap_1()
                            .child(if confirming {
                                primary(SharedString::from(format!("ar-acc{ix}")), format!("Confirm: write + commit {}", p.file), OK).on_click(cx.listener(move |this, _, _, cx| {
                                    this.agent_review_decide(a_id.clone(), true);
                                    cx.notify();
                                }))
                            } else {
                                primary(SharedString::from(format!("ar-acc{ix}")), "Accept…", OK).on_click(cx.listener(move |this, _, _, cx| {
                                    this.agent_review_ui.confirm_accept = Some(a_id.clone());
                                    cx.notify();
                                }))
                            })
                            .child(button(SharedString::from(format!("ar-rej{ix}")), "Reject", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                this.agent_review_decide(r_id.clone(), false);
                                cx.notify();
                            }))),
                    );
                }
            }
            col = col.child(card);
        }
        col.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sparkline_and_colors() {
        let h = spark_heights(&[None, Some(1.0), Some(0.5), Some(0.0)], 24.0);
        assert_eq!(h[0], (2.0, BORDER));
        assert_eq!(h[1], (24.0, OK));
        assert_eq!(h[2].0, 12.0);
        assert_eq!(h[3], (2.0, ERR), "a 0% week still shows a red stub");
        assert_eq!(pct(Some(0.856)), "86%");
        assert_eq!(pct(None), "—");
    }

    #[test]
    fn diff_folding_keeps_context() {
        let old: String = (0..20).map(|i| format!("line {i}\n")).collect();
        let new = old.replace("line 10\n", "line ten\n");
        let f = fold_diff(&line_diff(&old, &new));
        let shown: Vec<_> = f.iter().flatten().collect();
        assert!(shown.iter().any(|(o, t)| *o == DiffOp::Add && t == "line ten"));
        assert!(shown.iter().any(|(_, t)| t == "line 8") && !shown.iter().any(|(_, t)| t == "line 2"));
        assert_eq!(f.iter().filter(|x| x.is_none()).count(), 2, "one fold before, one after");
    }
}
