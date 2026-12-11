//! Performance → Perf fixer: audit the open scene (+ optional Play Mode capture + C# scan),
//! findings ranked by estimated gain, Apply / Apply all safe (confirmed, journaled, Undo last),
//! Verify (capture → apply each fix kind → capture → keep or revert) with before/after bars, and
//! "Fix code with agent" (a Unity Systems quick task for pooling / per-frame lookups).
//!
//! Everything goes through the running Editor (the bridge mailbox); agents have the same actions
//! as MCP tools (`perf_audit`, `perf_fix`, `perf_verify`).

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*};
use gpui::{div, prelude::*, px, relative, rgb, Context, SharedString};
use std::collections::BTreeSet;
use std::sync::Arc;
use studio_core::events::Level;
use studio_core::perf_fix::{self, AuditRequest, FixPlan, Impact, PerfAudit, PerfFinding, Verdict, VerifyReport};

#[derive(Default)]
pub(super) struct PerfFixerUi {
    capture: bool,
    mobile: bool,
    audit: Option<Arc<PerfAudit>>,
    selected: BTreeSet<String>,
    expanded: BTreeSet<String>,
    busy: Option<&'static str>,
    error: Option<String>,
    /// (label, findings) waiting for the user to confirm.
    confirm: Option<(String, Vec<PerfFinding>)>,
    verify: Option<Arc<VerifyReport>>,
    loaded: bool,
}

/// Bars for the verify result: (label, before, after, kept). Missing values drop the row.
pub(super) fn verify_rows(r: &VerifyReport) -> Vec<(String, f64, f64, bool)> {
    let mut rows: Vec<(String, f64, f64, bool)> =
        r.groups.iter().filter_map(|g| Some((format!("{} · {}", g.op.as_str(), g.metric.label()), g.before?, g.after?, g.kept))).collect();
    if let (Some(b), Some(a)) = (&r.baseline, &r.last) {
        rows.push(("frame time p95 (ms), first → last capture".into(), b.frame_time_ms.p95, a.frame_time_ms.p95, true));
    }
    rows
}

/// Widths (0..1) of the before/after bars on a shared scale.
pub(super) fn bar_widths(before: f64, after: f64) -> (f32, f32) {
    let max = before.max(after);
    if max <= 0.0 {
        return (0.0, 0.0);
    }
    ((before / max) as f32, (after / max) as f32)
}

fn impact_color(i: Impact) -> u32 {
    match i {
        Impact::High => ERR,
        Impact::Medium => WARN,
        Impact::Low => MUTED,
    }
}

fn verdict_text(v: &Verdict) -> String {
    match v {
        Verdict::Improved { pct } => format!("improved {:.1}%", pct * 100.0),
        Verdict::NoChange { pct } => format!("no measurable change ({:+.1}%)", -pct * 100.0),
        Verdict::Regressed { pct } => format!("worse ({:+.1}%)", -pct * 100.0),
        Verdict::Unmeasured => "counter not available".into(),
    }
}

impl StudioApp {
    fn pf_spawn<T: Send + 'static>(
        &mut self,
        busy: &'static str,
        fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
        done: impl FnOnce(&mut StudioApp, T, &mut Context<StudioApp>) + 'static,
        cx: &mut Context<Self>,
    ) {
        if self.perf_fixer.busy.is_some() {
            return;
        }
        self.perf_fixer.busy = Some(busy);
        self.perf_fixer.error = None;
        let h = self.backend.rt.spawn(fut);
        cx.spawn(async move |this, cx| {
            let r = h.await.map_err(|e| anyhow::anyhow!("worker failed: {e}")).and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                app.perf_fixer.busy = None;
                match r {
                    Ok(v) => done(app, v, cx),
                    Err(e) => app.perf_fixer.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn pf_audit(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let req = AuditRequest { scene: None, capture_seconds: if self.perf_fixer.capture { 5.0 } else { 0.0 }, code: true, mobile: self.perf_fixer.mobile };
        let busy = if req.capture_seconds > 0.0 { "Auditing + 5 s Play Mode capture…" } else { "Auditing the open scene…" };
        self.pf_spawn(busy, async move { s.perf_audit(req).await }, |app, a, _| {
            app.perf_fixer.selected = a.safe_findings().map(|f| f.id.clone()).collect();
            app.perf_fixer.verify = None;
            app.perf_fixer.audit = Some(Arc::new(a));
        }, cx);
    }

    fn pf_chosen(&self, ids: &BTreeSet<String>) -> Vec<PerfFinding> {
        self.perf_fixer.audit.as_ref().map(|a| a.findings.iter().filter(|f| ids.contains(&f.id)).cloned().collect()).unwrap_or_default()
    }

    fn pf_apply(&mut self, findings: Vec<PerfFinding>, label: String, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.perf_fixer.confirm = None;
        self.pf_spawn("Applying fixes in the Editor…", async move { s.perf_apply(&findings, &label).await }, |app, r, cx| {
            app.backend.log(if r.errors.is_empty() { Level::Info } else { Level::Warn }, "perf", format!("applied {} change(s); saved {}{}", r.applied.len(), r.saved.join(", "), if r.errors.is_empty() { String::new() } else { format!("; errors: {}", r.errors.join("; ")) }));
            app.pf_audit(cx);
        }, cx);
    }

    fn pf_verify(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let chosen: Vec<PerfFinding> = self.pf_chosen(&self.perf_fixer.selected).into_iter().filter(|f| matches!(f.fix, FixPlan::Editor { .. })).collect();
        if chosen.is_empty() {
            self.perf_fixer.error = Some("select findings with an editor fix to verify".into());
            cx.notify();
            return;
        }
        self.pf_spawn("Verifying: capture → fix → capture per fix kind…", async move { s.perf_verify(&chosen, None, 5.0).await }, |app, r, _| {
            app.perf_fixer.verify = Some(Arc::new(r));
        }, cx);
    }

    fn pf_undo(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.pf_spawn("Undoing the last fix batch…", async move { s.perf_undo_last().await }, |app, r, cx| {
            match r {
                Some((label, r)) => app.backend.log(Level::Info, "perf", format!("undid “{label}” ({} value(s) restored)", r.applied.len())),
                None => app.backend.log(Level::Info, "perf", "nothing to undo"),
            }
            app.pf_audit(cx);
        }, cx);
    }

    fn pf_code_fix(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let chosen: Vec<PerfFinding> = self.pf_chosen(&self.perf_fixer.selected).into_iter().filter(|f| matches!(f.fix, FixPlan::Code { .. })).collect();
        match s.perf_code_fix(&chosen) {
            Ok(idea) => self.backend.log(Level::Info, "perf", format!("{idea}: Unity Systems is fixing {} code finding(s) — review the diff when it's done", chosen.len())),
            Err(e) => self.perf_fixer.error = Some(format!("{e:#}")),
        }
        cx.notify();
    }

    fn pf_finding_row(&self, i: usize, f: &PerfFinding, cx: &mut Context<Self>) -> gpui::Div {
        let ui = &self.perf_fixer;
        let on = ui.selected.contains(&f.id);
        let open = ui.expanded.contains(&f.id);
        let (id, id2) = (f.id.clone(), f.id.clone());
        let selectable = matches!(f.fix, FixPlan::Editor { .. } | FixPlan::Code { .. });
        let mut row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(if selectable {
                div()
                    .id(SharedString::from(format!("pf-sel{i}")))
                    .w(px(18.))
                    .text_sm()
                    .text_color(rgb(if on { ACCENT } else { MUTED }))
                    .cursor_pointer()
                    .child(if on { "☑" } else { "☐" })
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.perf_fixer.selected.remove(&id) {
                            this.perf_fixer.selected.insert(id.clone());
                        }
                        cx.notify();
                    }))
                    .into_any_element()
            } else {
                div().w(px(18.)).into_any_element()
            })
            .child(chip(f.impact.label(), impact_color(f.impact)))
            .child(chip(f.fix.kind(), if f.safe { OK } else { MUTED }))
            .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(TEXT)).child(f.title.clone()))
            .child(div().w(px(220.)).text_xs().text_color(rgb(OK)).truncate().child(f.gain.text.clone()))
            .child(button(SharedString::from(format!("pf-x{i}")), if open { "Less" } else { "Details" }, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                if !this.perf_fixer.expanded.remove(&id2) {
                    this.perf_fixer.expanded.insert(id2.clone());
                }
                cx.notify();
            })));
        if !open {
            return div().child(row);
        }
        let mut more = div().flex().flex_col().gap_1().pl(px(26.)).child(div().text_xs().text_color(rgb(MUTED)).child(f.detail.clone()));
        let fix_text = match &f.fix {
            FixPlan::Editor { op, targets } => format!("Editor fix: {} on {} target(s){}", op.as_str(), targets.len(), if f.safe { " — safe (doesn't change gameplay)" } else { " — changes behaviour slightly: check after" }),
            FixPlan::Code { instructions, locations } => format!("Code fix ({} location(s)): {instructions}", locations.len()),
            FixPlan::Tool { tool, note, .. } => format!("Run `{tool}`: {note}"),
            FixPlan::Manual { steps } => format!("By hand: {steps}"),
        };
        more = more.child(div().text_xs().text_color(rgb(ACCENT)).child(fix_text));
        for t in f.targets.iter().take(8) {
            more = more.child(div().text_xs().font_family(MONO).text_color(rgb(MUTED)).truncate().child(t.path.clone()));
        }
        if f.target_count > 8 {
            more = more.child(div().text_xs().text_color(rgb(MUTED)).child(format!("… {} more", f.target_count - 8)));
        }
        row = row.w_full();
        div().flex().flex_col().gap_1().child(row).child(more)
    }

    pub(super) fn perf_fixer_panel(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.perf_fixer.loaded {
            self.perf_fixer.loaded = true;
            if let Some(s) = self.backend.studio() {
                self.perf_fixer.audit = perf_fix::load_last(&s.paths.root).map(Arc::new);
            }
        }
        let ui = &self.perf_fixer;
        let mut col = div().flex().flex_col().gap_1().child(section("PERF FIXER"));
        col = col.child(div().text_xs().text_color(rgb(MUTED)).child(
            "Finds what slows the open scene down, ranks it by estimated gain, and fixes it: editor fixes are applied with Undo and can be verified (kept only if a capture shows they help); code fixes go to the Unity Systems agent. Needs the project open in Unity.",
        ));

        // ---- toolbar
        let journal = self.backend.studio().map(|s| perf_fix::journal_entries(&s.paths.root).len()).unwrap_or(0);
        let mut bar = div().flex().flex_wrap().items_center().gap_1();
        bar = bar.child(primary("pf-audit", ui.busy.unwrap_or("Audit scene"), ACCENT).on_click(cx.listener(|this, _, _, cx| this.pf_audit(cx))));
        bar = bar.child(button("pf-cap", if ui.capture { "☑ with 5 s capture" } else { "☐ with 5 s capture" }, if ui.capture { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
            this.perf_fixer.capture = !this.perf_fixer.capture;
            cx.notify();
        })));
        bar = bar.child(button("pf-mob", if ui.mobile { "☑ mobile budgets" } else { "☐ mobile budgets" }, if ui.mobile { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
            this.perf_fixer.mobile = !this.perf_fixer.mobile;
            cx.notify();
        })));
        if journal > 0 {
            bar = bar.child(button("pf-undo", format!("Undo last fix ({journal} in history)"), WARN).on_click(cx.listener(|this, _, _, cx| this.pf_undo(cx))));
        }
        col = col.child(bar);
        if let Some(e) = &ui.error {
            col = col.child(div().text_xs().text_color(rgb(ERR)).child(e.clone()));
        }

        // ---- confirmation
        if let Some((label, fs)) = &ui.confirm {
            let n: usize = fs.iter().map(|f| match &f.fix {
                FixPlan::Editor { targets, .. } => targets.len(),
                _ => 0,
            }).sum();
            let (fs2, label2) = (fs.clone(), label.clone());
            col = col.child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .p_1()
                    .border_1()
                    .border_color(rgb(WARN))
                    .rounded_md()
                    .child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(format!("{label}: change {n} object(s)/material(s) in the open scene and save it? Undo last fix restores them.")))
                    .child(primary("pf-ok", "Apply", WARN).on_click(cx.listener(move |this, _, _, cx| this.pf_apply(fs2.clone(), label2.clone(), cx))))
                    .child(button("pf-no", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.perf_fixer.confirm = None;
                        cx.notify();
                    }))),
            );
        }

        // ---- findings
        let Some(audit) = ui.audit.clone() else {
            return col.child(div().text_xs().text_color(rgb(MUTED)).child("No audit yet — open a scene in Unity and press Audit scene."));
        };
        let total: f64 = audit.findings.iter().map(|f| f.gain.ms).sum();
        col = col.child(div().text_xs().text_color(rgb(TEXT)).child(format!(
            "{} · {} renderers · {} materials · {} pipeline — {} finding(s), ~{total:.2} ms/frame estimated{}",
            if audit.scenes.is_empty() { "open scene".to_string() } else { audit.scenes.join(", ") },
            audit.renderers,
            audit.materials,
            audit.pipeline,
            audit.findings.len(),
            audit.capture.as_ref().map(|c| format!(" · captured p50 {:.1} ms / p95 {:.1} ms", c.frame_time_ms.p50, c.frame_time_ms.p95)).unwrap_or_default()
        )));
        for n in &audit.notes {
            col = col.child(div().text_xs().text_color(rgb(WARN)).child(n.clone()));
        }
        if audit.findings.is_empty() {
            col = col.child(div().text_xs().text_color(rgb(OK)).child("Nothing to fix by these rules. Try with a capture, or on mobile budgets."));
        }
        let sel = ui.selected.clone();
        let sel_editor = audit.findings.iter().filter(|f| sel.contains(&f.id) && matches!(f.fix, FixPlan::Editor { .. })).count();
        let sel_code = audit.findings.iter().filter(|f| sel.contains(&f.id) && matches!(f.fix, FixPlan::Code { .. })).count();
        let safe: Vec<PerfFinding> = audit.safe_findings().cloned().collect();
        let mut acts = div().flex().flex_wrap().items_center().gap_1();
        if !safe.is_empty() {
            acts = acts.child(button("pf-safe", format!("Apply all safe ({})", safe.len()), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                this.perf_fixer.confirm = Some(("Apply all safe fixes".into(), safe.clone()));
                cx.notify();
            })));
        }
        if sel_editor > 0 {
            acts = acts
                .child(button("pf-apply", format!("Apply selected ({sel_editor})"), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                    let chosen: Vec<PerfFinding> = this.pf_chosen(&this.perf_fixer.selected).into_iter().filter(|f| matches!(f.fix, FixPlan::Editor { .. })).collect();
                    this.perf_fixer.confirm = Some(("Apply selected fixes".into(), chosen));
                    cx.notify();
                })))
                .child(primary("pf-verify", format!("Verify selected ({sel_editor})"), OK).on_click(cx.listener(|this, _, _, cx| this.pf_verify(cx))));
        }
        if sel_code > 0 {
            acts = acts.child(button("pf-code", format!("Fix code with agent ({sel_code})"), ACCENT).on_click(cx.listener(|this, _, _, cx| this.pf_code_fix(cx))));
        }
        col = col.child(acts);
        for (i, f) in audit.findings.iter().enumerate().take(40) {
            col = col.child(self.pf_finding_row(i, f, cx));
        }
        if audit.findings.len() > 40 {
            col = col.child(div().text_xs().text_color(rgb(MUTED)).child(format!("… {} more (lower estimated gain)", audit.findings.len() - 40)));
        }

        // ---- verify result
        if let Some(r) = self.perf_fixer.verify.clone() {
            col = col.child(section("VERIFY RESULT")).child(div().text_xs().text_color(rgb(TEXT)).child(r.summary()));
            for (k, (label, before, after, kept)) in verify_rows(&r).into_iter().enumerate() {
                let (wb, wa) = bar_widths(before, after);
                col = col.child(
                    div()
                        .id(SharedString::from(format!("pf-v{k}")))
                        .flex()
                        .flex_col()
                        .gap_0p5()
                        .child(div().flex().gap_2().child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(label)).child(div().text_xs().font_family(MONO).text_color(rgb(if kept { OK } else { MUTED })).child(format!("{before:.1} → {after:.1}{}", if kept { "  ✓ kept" } else { "  ✗ reverted" }))))
                        .child(div().h(px(5.)).w_full().rounded_sm().bg(rgb(PANEL)).child(div().h_full().rounded_sm().w(relative(wb)).bg(rgb(MUTED))))
                        .child(div().h(px(5.)).w_full().rounded_sm().bg(rgb(PANEL)).child(div().h_full().rounded_sm().w(relative(wa)).bg(rgb(if kept { OK } else { WARN })))),
                );
            }
            for g in r.groups.iter() {
                let line = match &g.error {
                    Some(e) => format!("{}: {e}", g.op.as_str()),
                    None => format!("{}: {} — {}", g.op.as_str(), g.metric.label(), verdict_text(&g.verdict)),
                };
                col = col.child(div().text_xs().text_color(rgb(MUTED)).child(line));
            }
        }
        col
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use studio_core::perf_fix::{AvgMax, CaptureDetail, Dist, EditorOp, GroupOutcome, Metric};

    #[test]
    fn verify_rows_and_bars() {
        let cap = |p95: f64| CaptureDetail { frames: 10, frame_time_ms: Dist { p95, ..Default::default() }, batches: Some(AvgMax { avg: 1.0, max: 1.0 }), ..Default::default() };
        let g = |op: EditorOp, b: Option<f64>, a: Option<f64>, kept: bool| GroupOutcome { op, metric: op.metric(), targets: 3, findings: vec![], before: b, after: a, verdict: Verdict::Unmeasured, kept, items: vec![], error: None };
        let r = VerifyReport { baseline: Some(cap(14.0)), last: Some(cap(12.0)), groups: vec![g(EditorOp::StaticBatching, Some(400.0), Some(250.0), true), g(EditorOp::ShadowsOff, None, None, false)] };
        let rows = verify_rows(&r);
        assert_eq!(rows.len(), 2, "unmeasured group dropped, frame-time row added");
        assert!(rows[0].0.contains("static_batching") && rows[0].0.contains(Metric::Batches.label()));
        assert_eq!(rows[1].1, 14.0);
        assert_eq!(bar_widths(400.0, 200.0), (1.0, 0.5));
        assert_eq!(bar_widths(0.0, 0.0), (0.0, 0.0));
        assert_eq!(bar_widths(100.0, 150.0).1, 1.0);
        assert!(verdict_text(&Verdict::Improved { pct: 0.25 }).contains("25.0%"));
    }
}
