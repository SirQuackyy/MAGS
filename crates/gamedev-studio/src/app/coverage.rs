//! Coverage tab: which public types and methods your tests reach — a folder heatmap tree, the
//! riskiest untested code, the untested public API, per-type details, "Generate tests" (a QA
//! quick task) and measured line coverage through Unity's Code Coverage package.
//!
//! Two numbers are always labelled apart: *static reference coverage* (a test references it) and
//! *measured line coverage* (lines actually executed in a measured run).

use super::editor::PreviewScope;
use super::perf::{tip, when};
use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*};
use gpui::{div, prelude::*, px, rgb, Context, SharedString};
use std::collections::{BTreeSet, HashSet};
use std::sync::{Arc, Weak};
use studio_core::coverage::opencover::Platform;
use studio_core::coverage::{self, CoverageConfig, CoverageReport, Node, TypeCov};
use studio_core::engine::Studio;
use studio_core::events::Level;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    Folders,
    Risk,
    Gaps,
}

#[derive(Default)]
pub(super) struct CoverageUi {
    project: Weak<Studio>,
    dock_pick: Option<usize>,
    report: Option<Arc<CoverageReport>>,
    running: bool,
    measuring: bool,
    error: Option<String>,
    expanded: HashSet<String>,
    selected: Option<String>,
    picked: BTreeSet<String>,
    view: View,
    gate: Option<String>,
}

impl CoverageUi {
    fn current(&self, owner: &Arc<Studio>) -> bool {
        self.project.ptr_eq(&Arc::downgrade(owner))
    }
}

/// Heat colour for a percentage (words accompany it, so colour is never the only cue).
pub fn heat(pct: f64) -> u32 {
    if pct >= 70.0 {
        OK
    } else if pct >= 30.0 {
        WARN
    } else {
        ERR
    }
}

/// Folder rows to show: a node is visible when every ancestor folder is expanded.
pub fn visible_nodes<'a>(nodes: &'a [Node], expanded: &HashSet<String>) -> Vec<&'a Node> {
    nodes
        .iter()
        .filter(|n| {
            let segs: Vec<&str> = n.path.split('/').collect();
            (1..segs.len()).all(|k| expanded.contains(&segs[..k].join("/")))
        })
        .collect()
}

/// Types declared directly in `folder` (not in subfolders).
pub fn types_in<'a>(report: &'a CoverageReport, folder: &str) -> Vec<&'a TypeCov> {
    let mut v: Vec<&TypeCov> = report.types.iter().filter(|t| t.file.rsplit_once('/').map(|(d, _)| d) == Some(folder)).collect();
    v.sort_by(|a, b| a.name.cmp(&b.name));
    v
}

fn bar(pct: f64, w: f32) -> gpui::Div {
    div().w(px(w)).h(px(8.)).rounded_sm().bg(rgb(BORDER)).child(div().h(px(8.)).w(px((w * (pct as f32 / 100.0)).clamp(0.0, w))).rounded_sm().bg(rgb(heat(pct))))
}

impl StudioApp {
    fn cov_bind_project(&mut self, owner: &Arc<Studio>) {
        if !self.cov.current(owner) {
            self.cov = CoverageUi {
                project: Arc::downgrade(owner),
                ..CoverageUi::default()
            };
        }
    }

    fn cov_owner(&self) -> Option<Arc<Studio>> {
        self.backend
            .studio()
            .filter(|studio| self.cov.current(studio))
    }

    pub(in crate::app) fn coverage_dock_preview(
        &self,
        scope: &PreviewScope,
        cx: &Context<Self>,
    ) -> gpui::Div {
        let label = |text: String| div().text_xs().text_color(rgb(MUTED)).child(text);
        let mut panel = div().flex().flex_col().gap_2();
        if self.cov_owner().is_none() {
            return panel.child(label(
                "Open Coverage controls to analyze this project.".into(),
            ));
        }
        let Some(report) = &self.cov.report else {
            let status = match &self.cov.error {
                Some(error) => error.clone(),
                None if self.cov.running => "Analyzing this project…".into(),
                None => "Open Coverage controls to analyze this project.".into(),
            };
            return panel.child(label(status));
        };

        let stats = &report.summary;
        panel = panel
            .child(label("Last completed analysis · Static references".into()))
            .child(label(format!(
                "{} of {} types · {} of {} public methods named by tests",
                stats.tested_types, stats.types, stats.tested_methods, stats.public_methods
            )))
            .child(label(match &report.measured {
                Some(result) => format!(
                    "Measured line coverage: {:.0}% · {}",
                    result.pct(),
                    when(result.generated_ms)
                ),
                None => "Measured line coverage: Unavailable".into(),
            }))
            .child(label(format!(
                "{} EditMode · {} PlayMode test definitions",
                stats.edit_mode, stats.play_mode
            )));
        if let Some(error) = &self.cov.error {
            panel = panel.child(label(format!("Latest refresh failed: {error}")));
        } else if self.cov.running || self.cov.measuring {
            panel = panel.child(label("Refreshing coverage…".into()));
        }

        let rows = report
            .types
            .iter()
            .enumerate()
            .filter(|(_, ty)| !ty.tested() || ty.untested_methods().next().is_some())
            .take(8);
        let mut picks = div().flex().flex_wrap().gap_1();
        let mut has_gaps = false;
        for (index, ty) in rows {
            has_gaps = true;
            let selected = self.cov.dock_pick == Some(index);
            let scope = scope.clone();
            let snapshot = Arc::downgrade(report);
            let name = if ty.namespace.is_empty() {
                ty.name.clone()
            } else {
                format!("{}.{}", ty.namespace, ty.name)
            };
            picks = picks.child(
                button(
                    ("coverage-dock-type", index),
                    name,
                    if selected { ACCENT } else { MUTED },
                )
                .max_w_full()
                .truncate()
                .on_click(cx.listener(move |app, _, window, cx| {
                    if scope.current(app, window, cx)
                        && app.cov_owner().is_some()
                        && app
                            .cov
                            .report
                            .as_ref()
                            .is_some_and(|report| snapshot.ptr_eq(&Arc::downgrade(report)))
                    {
                        app.cov.dock_pick = (!selected).then_some(index);
                        cx.notify();
                    }
                })),
            );
        }
        if !has_gaps {
            return panel.child(label(if report.types.is_empty() {
                "No public types found in Assets.".into()
            } else {
                "No static gaps found.".into()
            }));
        }
        panel = panel
            .child(label("Highest-risk reference gaps".into()))
            .child(picks);
        if let Some(ty) = self.cov.dock_pick.and_then(|index| report.types.get(index)) {
            panel = panel
                .child(label(format!("{}:{}", ty.file, ty.line)))
                .child(label(ty.risk_reason(report.churn_days)));
            for method in ty.untested_methods().take(8) {
                panel = panel.child(label(format!("{} · line {}", method.name, method.line)));
            }
        }
        panel
    }

    fn cov_run(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.cov_bind_project(&s);
        if self.cov.running {
            return;
        }
        let owner = Arc::downgrade(&s);
        self.cov.running = true;
        self.cov.error = None;
        let root = s.paths.root.clone();
        self.cov.gate = Some(CoverageConfig::load(&root).gate);
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { coverage::analyze(&root) }).await;
            let _ = this.update(cx, |app, cx| {
                if !app.cov_owner().is_some_and(|current| owner.ptr_eq(&Arc::downgrade(&current))) {
                    return;
                }
                app.cov.running = false;
                match r {
                    Ok(rep) => {
                        if app.cov.expanded.is_empty() {
                            for n in rep.folders.iter().filter(|n| n.depth <= 2) {
                                app.cov.expanded.insert(n.path.clone());
                            }
                        }
                        let names: HashSet<&str> = rep.types.iter().map(|t| t.name.as_str()).collect();
                        app.cov.picked.retain(|p| names.contains(p.as_str()));
                        app.cov.report = Some(Arc::new(rep));
                        app.cov.dock_pick = None;
                    }
                    Err(e) => app.cov.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn cov_generate(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.cov_owner() else { return };
        let types: Vec<String> = self.cov.picked.iter().cloned().collect();
        if types.is_empty() {
            return;
        }
        if types.len() > coverage::tasks::MAX_TYPES {
            self.cov.error = Some(format!("pick at most {} types per test task", coverage::tasks::MAX_TYPES));
            cx.notify();
            return;
        }
        self.backend.spawn("coverage", async move { s.start_tests_task(types, "").map(|_| ()) });
        self.backend.log(Level::Info, "coverage", "QA test-writing task queued — follow it on the Board; review its diff like a quick edit");
        self.cov.picked.clear();
        cx.notify();
    }

    fn cov_measure(&mut self, platforms: Vec<Platform>, cx: &mut Context<Self>) {
        let Some(s) = self.cov_owner() else { return };
        if self.cov.measuring {
            return;
        }
        let owner = Arc::downgrade(&s);
        self.cov.measuring = true;
        self.cov.error = None;
        let h = self.backend.rt.spawn(async move { s.measure_coverage(&platforms).await });
        cx.spawn(async move |this, cx| {
            let r = h.await.map_err(|e| anyhow::anyhow!("worker failed: {e}")).and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                if !app.cov_owner().is_some_and(|current| owner.ptr_eq(&Arc::downgrade(&current))) {
                    return;
                }
                app.cov.measuring = false;
                match r {
                    Ok(_) => app.cov_run(cx),
                    Err(e) => app.cov.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn cov_set_gate(&mut self, gate: &str, cx: &mut Context<Self>) {
        let Some(s) = self.cov_owner() else { return };
        let mut c = CoverageConfig::load(&s.paths.root);
        c.gate = gate.to_owned();
        match c.save(&s.paths.root) {
            Ok(()) => self.cov.gate = Some(gate.to_owned()),
            Err(e) => self.cov.error = Some(format!("{e:#}")),
        }
        cx.notify();
    }

    fn cov_toggle_pick(&mut self, name: String, cx: &mut Context<Self>) {
        if !self.cov.picked.remove(&name) {
            self.cov.picked.insert(name);
        }
        cx.notify();
    }

    pub(super) fn coverage_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(studio) = self.backend.studio() else {
            return div().text_xs().text_color(rgb(MUTED)).child("Open a Unity project to map its test coverage.").into_any_element();
        };
        self.cov_bind_project(&studio);
        let root = studio.paths.root.clone();
        let mut col = div().flex().flex_col().gap_1();
        col = col.child(div().text_xs().text_color(rgb(MUTED)).child(
            "Which code your tests reach. Static reference coverage: a test class mentions the type (and names the method) — fast and always available, but mentioning is not running. Measured line coverage: lines actually executed, from Unity's Code Coverage package. Tick types and click Generate tests to have QA write the missing ones.",
        ));
        let n_picked = self.cov.picked.len();
        let rep = self.cov.report.clone();
        let pkg = rep.as_ref().is_some_and(|r| r.package_installed);
        let mut bar_row = div().flex().flex_wrap().gap_1().items_center().child(primary("cv-run", if self.cov.running { "Analysing…" } else if rep.is_some() { "Analyse again" } else { "Analyse tests" }, ACCENT).on_click(cx.listener(|this, _, _, cx| this.cov_run(cx))));
        if pkg {
            bar_row = bar_row
                .child(button("cv-m-e", if self.cov.measuring { "Measuring…" } else { "Measure line coverage (EditMode)" }, ACCENT).tooltip(tip("Runs the tests headless with the Code Coverage package. Close the Unity Editor first — Unity can't open the project twice.")).on_click(cx.listener(|this, _, _, cx| this.cov_measure(vec![Platform::EditMode], cx))))
                .child(button("cv-m-b", "EditMode + PlayMode", MUTED).tooltip(tip("Two headless runs, results merged")).on_click(cx.listener(|this, _, _, cx| this.cov_measure(vec![Platform::EditMode, Platform::PlayMode], cx))));
        }
        bar_row = bar_row.child(div().flex_1());
        if n_picked > 0 {
            bar_row = bar_row
                .child(button("cv-clear", "Clear selection", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.cov.picked.clear();
                    cx.notify();
                })))
                .child(primary("cv-gen", format!("Generate tests for {n_picked} type(s)"), OK).on_click(cx.listener(|this, _, _, cx| this.cov_generate(cx))));
        }
        col = col.child(bar_row);
        if let Some(e) = &self.cov.error {
            col = col.child(div().text_xs().text_color(rgb(ERR)).child(e.clone()));
        }
        let Some(rep) = rep else {
            if !self.cov.running {
                self.cov_run(cx);
            }
            return col.into_any_element();
        };

        // ---- summary cards
        let s = &rep.summary;
        let card = |title: &str, big: String, sub: String, pct: Option<f64>| {
            div()
                .flex()
                .flex_col()
                .gap_1()
                .p_2()
                .w(px(250.))
                .rounded_md()
                .bg(rgb(PANEL2))
                .child(div().text_xs().text_color(rgb(MUTED)).child(title.to_owned()))
                .child(div().text_lg().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child(big))
                .when_some(pct, |d, p| d.child(bar(p, 200.)))
                .child(div().text_xs().text_color(rgb(MUTED)).child(sub))
        };
        let type_pct = coverage::pct(s.tested_types, s.types);
        let meth_pct = coverage::pct(s.tested_methods, s.public_methods);
        let measured = rep.measured.as_ref().map(|m| card("MEASURED LINE COVERAGE", format!("{:.0}%", m.pct()), format!("{} of {} lines · measured {}", m.lines_covered, m.lines_total, when(m.generated_ms)), Some(m.pct()))).unwrap_or_else(|| {
            card("MEASURED LINE COVERAGE", "not measured".into(), if pkg { "Close Unity, then Measure line coverage".into() } else { "needs the Code Coverage package (Package Manager)".into() }, None)
        });
        col = col.child(
            div()
                .flex()
                .flex_wrap()
                .gap_2()
                .child(card("STATIC REFERENCE COVERAGE — TYPES", format!("{}/{} ({type_pct:.0}%)", s.tested_types, s.types), "public classes/structs a test mentions".into(), Some(type_pct)))
                .child(card("STATIC REFERENCE COVERAGE — METHODS", format!("{}/{} ({meth_pct:.0}%)", s.tested_methods, s.public_methods), "public methods named in a test of their type".into(), Some(meth_pct)))
                .child(measured)
                .child(card("TESTS", format!("{}", s.tests), format!("{} EditMode · {} PlayMode · {}", s.edit_mode, s.play_mode, if s.test_assemblies.is_empty() { "no test assembly".to_owned() } else { s.test_assemblies.join(", ") }), None)),
        );
        for n in &rep.notes {
            col = col.child(div().text_xs().text_color(rgb(WARN)).child(format!("• {n}")));
        }

        // ---- merge gate setting
        let gate = self.cov.gate.clone().unwrap_or_else(|| "warn".into());
        let mut g = div().flex().gap_1().items_center().child(div().text_xs().text_color(rgb(MUTED)).child("Merge gate — new public types need at least one test:"));
        for (m, label) in [("off", "Off"), ("warn", "Warn"), ("block", "Block")] {
            g = g.child(button(SharedString::from(format!("cv-g-{m}")), label, if gate == m { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| this.cov_set_gate(m, cx))));
        }
        col = col.child(g);

        // ---- view switch
        let mut views = div().flex().gap_1().pt_1();
        for (v, label) in [(View::Folders, "Folders"), (View::Risk, "Riskiest"), (View::Gaps, "Untested public API")] {
            views = views.child(button(SharedString::from(format!("cv-v-{label}")), label, if self.cov.view == v { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.cov.view = v;
                cx.notify();
            })));
        }
        col = col.child(views);
        let body = match self.cov.view {
            View::Folders => self.cov_folders(&rep, cx),
            View::Risk => self.cov_risk(&rep, cx),
            View::Gaps => self.cov_gaps(&rep, cx),
        };
        let detail = self.cov.selected.clone().and_then(|n| rep.type_named(&n).cloned()).map(|t| self.cov_detail(&root, &t, rep.churn_days, cx));
        col = col.child(div().flex().gap_2().items_start().child(div().flex_1().min_w_0().child(body)).when_some(detail, |d, x| d.child(x)));
        col.into_any_element()
    }

    fn cov_type_row(&mut self, t: &TypeCov, indent: usize, days: u32, cx: &mut Context<Self>) -> gpui::AnyElement {
        let name = t.name.clone();
        let (n1, n2) = (name.clone(), name.clone());
        let picked = self.cov.picked.contains(&name);
        let untested = t.untested_methods().count();
        div()
            .flex()
            .gap_1()
            .items_center()
            .pl(px(indent as f32 * 14.0))
            .child(button(SharedString::from(format!("cv-pick-{name}")), if picked { "☑" } else { "☐" }, if picked { OK } else { MUTED }).tooltip(tip("select for Generate tests")).on_click(cx.listener(move |this, _, _, cx| this.cov_toggle_pick(n1.clone(), cx))))
            .child(
                div()
                    .id(SharedString::from(format!("cv-t-{name}")))
                    .text_xs()
                    .font_family(MONO)
                    .text_color(rgb(if self.cov.selected.as_deref() == Some(name.as_str()) { ACCENT } else { TEXT }))
                    .cursor_pointer()
                    .child(name.clone())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cov.selected = Some(n2.clone());
                        cx.notify();
                    })),
            )
            .child(if t.tested() { chip(format!("{} test(s)", t.tests.len()), OK) } else { chip("no tests", ERR) })
            .when(untested > 0 && t.tested(), |d| d.child(chip(format!("{untested} untested method(s)"), WARN)))
            .when_some(t.measured_pct, |d, p| d.child(chip(format!("{p:.0}% lines"), heat(p))))
            .child(div().flex_1())
            .child(div().id(SharedString::from(format!("cv-r-{name}"))).text_xs().text_color(rgb(MUTED)).child(format!("risk {:.0}", t.risk)).tooltip(tip(t.risk_reason(days))))
            .into_any_element()
    }

    fn cov_folders(&mut self, rep: &CoverageReport, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut col = div().flex().flex_col().gap(px(2.));
        if rep.folders.is_empty() {
            return col.child(div().text_xs().text_color(rgb(MUTED)).child("No public classes or structs under Assets/ yet.")).into_any_element();
        }
        let nodes: Vec<Node> = visible_nodes(&rep.folders, &self.cov.expanded).into_iter().cloned().collect();
        for n in nodes {
            let open = self.cov.expanded.contains(&n.path);
            let path = n.path.clone();
            let label = n.path.rsplit('/').next().unwrap_or(&n.path).to_owned();
            let pct = n.type_pct();
            col = col.child(
                div()
                    .id(SharedString::from(format!("cv-f-{}", n.path)))
                    .flex()
                    .gap_1()
                    .items_center()
                    .pl(px(n.depth as f32 * 14.0))
                    .cursor_pointer()
                    .hover(|s| s.bg(rgb(PANEL2)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.cov.expanded.remove(&path) {
                            this.cov.expanded.insert(path.clone());
                        }
                        cx.notify();
                    }))
                    .child(div().w(px(12.)).text_xs().text_color(rgb(MUTED)).child(if open { "▾" } else { "▸" }))
                    .child(div().w(px(200.)).truncate().text_xs().text_color(rgb(TEXT)).child(format!("{label}/")))
                    .child(bar(pct, 120.))
                    .child(div().w(px(220.)).text_xs().text_color(rgb(MUTED)).child(format!("types {}/{} ({pct:.0}%) · methods {}/{}", n.tested_types, n.types, n.tested_methods, n.methods)))
                    .when_some(n.measured_pct(), |d, p| d.child(chip(format!("{p:.0}% lines measured"), heat(p)))),
            );
            if open {
                for t in types_in(rep, &n.path) {
                    let t = t.clone();
                    col = col.child(self.cov_type_row(&t, n.depth + 1, rep.churn_days, cx));
                }
            }
        }
        col.into_any_element()
    }

    fn cov_risk(&mut self, rep: &CoverageReport, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut col = div().flex().flex_col().gap(px(2.)).child(div().text_xs().text_color(rgb(MUTED)).child("Riskiest first: complexity × recent changes × how untested. Hover a risk score for the reason."));
        let top: Vec<TypeCov> = rep.types.iter().take(40).cloned().collect();
        for t in &top {
            col = col.child(self.cov_type_row(t, 0, rep.churn_days, cx));
        }
        if !top.is_empty() {
            let names: Vec<String> = top.iter().filter(|t| !t.tested()).take(coverage::tasks::MAX_TYPES.min(5)).map(|t| t.name.clone()).collect();
            if !names.is_empty() {
                col = col.child(button("cv-pick-top", format!("Select the top {} untested", names.len()), ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                    this.cov.picked.extend(names.iter().cloned());
                    cx.notify();
                })));
            }
        }
        col.into_any_element()
    }

    fn cov_gaps(&mut self, rep: &CoverageReport, cx: &mut Context<Self>) -> gpui::AnyElement {
        let mut col = div().flex().flex_col().gap(px(2.));
        let gaps: Vec<TypeCov> = rep.types.iter().filter(|t| t.untested_methods().next().is_some()).cloned().collect();
        if gaps.is_empty() {
            return col.child(div().text_xs().text_color(rgb(OK)).child("Every public method is named by a test of its type.")).into_any_element();
        }
        for t in gaps.iter().take(80) {
            col = col.child(self.cov_type_row(t, 0, rep.churn_days, cx));
            col = col.child(div().pl(px(28.)).text_xs().font_family(MONO).text_color(rgb(MUTED)).child(t.untested_methods().map(|m| m.name.clone()).collect::<Vec<_>>().join(", ")));
        }
        col.into_any_element()
    }

    fn cov_detail(&mut self, root: &std::path::Path, t: &TypeCov, days: u32, cx: &mut Context<Self>) -> gpui::AnyElement {
        let path = root.join(&t.file);
        let mut c = div().flex().flex_col().gap_1().p_2().w(px(330.)).rounded_md().border_1().border_color(rgb(ACCENT));
        c = c
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().text_sm().text_color(rgb(TEXT)).font_weight(gpui::FontWeight::SEMIBOLD).child(t.name.clone()))
                    .child(button("cv-close", "×", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.cov.selected = None;
                        cx.notify();
                    }))),
            )
            .child(div().id("cv-open").text_xs().font_family(MONO).text_color(rgb(ACCENT)).cursor_pointer().child(format!("{}:{}", t.file, t.line)).on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&path))))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} · {}{}", t.kind, t.assembly, if t.unity_object { " · MonoBehaviour/ScriptableObject → PlayMode tests" } else { " · plain C# → EditMode tests" })))
            .child(div().text_xs().text_color(rgb(MUTED)).child(t.risk_reason(days)))
            .when_some(t.measured_pct, |d, p| d.child(div().text_xs().text_color(rgb(heat(p))).child(format!("{p:.0}% of this file's lines ran in the last measured run"))));
        c = c.child(self.nav.sections.heading("Methods", format!("PUBLIC METHODS ({})", t.methods.len())));
        for m in &t.methods {
            c = c.child(div().flex().gap_1().child(div().text_xs().text_color(rgb(if m.tested { OK } else { ERR })).child(if m.tested { "✓" } else { "✗" })).child(div().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(m.name.clone())).child(div().text_xs().text_color(rgb(MUTED)).child(format!("complexity {}", m.complexity))));
        }
        c = c.child(self.nav.sections.heading("Tests", format!("TESTS THAT REFERENCE IT ({})", t.tests.len())));
        if t.tests.is_empty() {
            c = c.child(div().text_xs().text_color(rgb(MUTED)).child("none yet"));
        }
        for x in t.tests.iter().take(12) {
            c = c.child(div().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(x.clone()));
        }
        let name = t.name.clone();
        let picked = self.cov.picked.contains(&name);
        c = c.child(button("cv-d-pick", if picked { "Selected for Generate tests" } else { "Select for Generate tests" }, if picked { OK } else { ACCENT }).on_click(cx.listener(move |this, _, _, cx| this.cov_toggle_pick(name.clone(), cx))));
        c.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(p: &str, depth: usize) -> Node {
        Node { path: p.into(), depth, ..Default::default() }
    }

    #[test]
    fn tree_visibility_and_heat() {
        let nodes = vec![node("Assets", 0), node("Assets/_Project", 1), node("Assets/_Project/Scripts", 2), node("Assets/_Project/Scripts/Core", 3)];
        let mut open: HashSet<String> = HashSet::new();
        assert_eq!(visible_nodes(&nodes, &open).len(), 1, "only the root until it is expanded");
        open.insert("Assets".into());
        open.insert("Assets/_Project".into());
        assert_eq!(visible_nodes(&nodes, &open).iter().map(|n| n.path.as_str()).collect::<Vec<_>>(), vec!["Assets", "Assets/_Project", "Assets/_Project/Scripts"]);
        assert_eq!(heat(90.0), OK);
        assert_eq!(heat(50.0), WARN);
        assert_eq!(heat(5.0), ERR);
    }
}
