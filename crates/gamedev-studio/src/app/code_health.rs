//! Code health tab: Unity C# performance lints, the assembly-definition graph with cycles,
//! namespace cycles, oversized classes, and the unused script / asset finder with a confirmed
//! "Move to _Unused/" (file + `.meta`, so GUIDs and references survive a move back).

use super::{workspace::draft_owner::Owner, StudioApp};
use crate::widgets::{button, chip, primary, theme::*};
use gpui::{div, prelude::*, px, rgb, Context, SharedString};
use std::sync::Arc;
use std::time::SystemTime;
use studio_core::code_health::{self, refs, HealthReport, Options, Severity};
use studio_core::engine::Studio;
use studio_core::events::Level;
use studio_core::perf::fmt_bytes;

/// Findings shown before "Show more".
const PAGE: usize = 60;

pub(super) mod source;

#[derive(Default)]
pub(super) struct HealthUi {
    report: Option<Arc<HealthReport>>,
    running: bool,
    error: Option<String>,
    include_unused: bool,
    min_severity: Option<Severity>,
    category: Option<&'static str>,
    shown: usize,
    /// Paths waiting for the user to confirm "Move to _Unused/".
    confirm_move: Option<Vec<String>>,
    owner: Owner<Studio>,
    scan_started: Option<SystemTime>,
    source: Option<Arc<source::Selection>>,
    excerpt: Option<Result<Vec<source::Line>, &'static str>>,
}

impl HealthUi {
    pub(super) fn retire(&mut self) {
        *self = Self { include_unused: self.include_unused, ..Default::default() };
    }

    fn attach(&mut self, studio: &Arc<Studio>) {
        if !self.owner.owns(Some(studio)) {
            self.retire();
            self.owner.bind(Some(studio));
        }
    }
}

pub(super) fn severity_color(s: Severity) -> u32 {
    match s {
        Severity::High => ERR,
        Severity::Medium => WARN,
        Severity::Low => MUTED,
    }
}

const CATEGORIES: &[&str] = &["performance", "allocation", "architecture", "style", "unused"];

impl StudioApp {
    fn run_code_health(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.code_health.attach(&s);
        if self.code_health.running {
            return;
        }
        self.code_health.running = true;
        self.code_health.error = None;
        self.code_health.confirm_move = None;
        self.code_health.source = None;
        self.code_health.excerpt = None;
        self.code_health.report = None;
        let started = SystemTime::now();
        let owner = Arc::downgrade(&s);
        let root = s.paths.root.clone();
        let opts = Options { lints: true, architecture: true, unused: self.code_health.include_unused, ..Default::default() };
        cx.spawn(async move |this, cx| {
            let r = cx.background_executor().spawn(async move { code_health::analyze(&root, &opts) }).await;
            let _ = this.update(cx, |app, cx| {
                if !app.code_health_current(&owner) {
                    return;
                }
                app.code_health.running = false;
                match r {
                    Ok(rep) => {
                        let c = rep.counts();
                        app.backend.log(
                            Level::Info,
                            "code-health",
                            format!(
                                "{} high, {} medium, {} low in {} scripts ({} ms){}",
                                c.get(&Severity::High).unwrap_or(&0),
                                c.get(&Severity::Medium).unwrap_or(&0),
                                c.get(&Severity::Low).unwrap_or(&0),
                                rep.stats.cs_files,
                                rep.stats.ms,
                                if rep.unused_assets.is_empty() { String::new() } else { format!("; {} unused asset candidate(s)", rep.unused_assets.len()) }
                            ),
                        );
                        app.code_health.shown = PAGE;
                        app.code_health.scan_started = Some(started);
                        app.code_health.report = Some(Arc::new(rep));
                    }
                    Err(e) => app.code_health.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn move_unused(&mut self, paths: Vec<String>, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if !self.code_health.owner.owns(Some(&s)) || self.code_health.confirm_move.as_ref() != Some(&paths) {
            return;
        }
        match refs::move_to_unused(&s.paths.root, &paths) {
            Ok(moved) => {
                self.backend.log(Level::Info, "code-health", format!("moved {} asset(s) (+ .meta) to Assets/_Unused/ — Unity re-imports them on focus; move them back the same way if something breaks", moved.len()));
            }
            Err(e) => self.backend.log(Level::Error, "code-health", format!("{e:#}")),
        }
        self.code_health.confirm_move = None;
        self.run_code_health(cx);
    }

    pub(super) fn code_health_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        let Some(studio) = self.backend.studio() else {
            return div().text_xs().text_color(rgb(MUTED)).child("Open a Unity project to analyse its code.").into_any_element();
        };
        self.code_health.attach(&studio);
        let ui = &self.code_health;
        if ui.source.is_some() {
            return self.code_health_source(cx).into_any_element();
        }
        let mut col = div().flex().flex_col().gap_1();
        col = col.child(div().text_xs().text_color(rgb(MUTED)).child(
            "Static analysis of your C# and assets — nothing runs in Unity. Per-frame rules cover Update / FixedUpdate / LateUpdate and private helpers only they call. The merge gate reports findings a feature introduces (warn-only unless [code_health] gate = \"block-high\" in .gamedev-agent/project.toml).",
        ));
        col = col.child(
            div()
                .flex()
                .gap_1()
                .items_center()
                .child(primary("ch-run", if ui.running { "Analysing…" } else if ui.report.is_some() { "Analyse again" } else { "Analyse project" }, ACCENT).on_click(cx.listener(|this, _, _, cx| this.run_code_health(cx))))
                .child(button("ch-unused", if ui.include_unused { "☑ Include unused assets" } else { "☐ Include unused assets" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.code_health.include_unused = !this.code_health.include_unused;
                    cx.notify();
                }))),
        );
        if let Some(e) = &ui.error {
            col = col.child(div().text_xs().text_color(rgb(ERR)).child(e.clone()));
        }
        let Some(rep) = ui.report.clone() else {
            return col.into_any_element();
        };
        let counts = rep.counts();
        col = col.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .items_center()
                .child(chip(format!("{} high", counts.get(&Severity::High).unwrap_or(&0)), ERR))
                .child(chip(format!("{} medium", counts.get(&Severity::Medium).unwrap_or(&0)), WARN))
                .child(chip(format!("{} low", counts.get(&Severity::Low).unwrap_or(&0)), MUTED))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} scripts · {} classes · {} ms", rep.stats.cs_files, rep.stats.classes, rep.stats.ms))),
        );

        // ---- filters
        let mut filters = div().flex().flex_wrap().gap_1();
        for (i, (label, sev)) in [("All", None), ("High", Some(Severity::High)), ("Medium+", Some(Severity::Medium))].into_iter().enumerate() {
            let on = ui.min_severity == sev;
            filters = filters.child(button(SharedString::from(format!("ch-sev{i}")), label, if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.code_health.min_severity = sev;
                this.code_health.shown = PAGE;
                cx.notify();
            })));
        }
        for (i, c) in std::iter::once(None).chain(CATEGORIES.iter().copied().map(Some)).enumerate() {
            let on = ui.category == c;
            filters = filters.child(button(SharedString::from(format!("ch-cat{i}")), c.unwrap_or("any category"), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.code_health.category = c;
                this.code_health.shown = PAGE;
                cx.notify();
            })));
        }
        col = col.child(filters);

        // ---- findings
        let visible: Vec<&code_health::Finding> = rep
            .findings
            .iter()
            .filter(|f| ui.min_severity.is_none_or(|m| f.severity >= m))
            .filter(|f| ui.category.is_none_or(|c| f.category() == c))
            .collect();
        col = col.child(desk.heading("Findings", format!("FINDINGS ({})", visible.len())));
        if visible.is_empty() {
            col = col.child(div().text_xs().text_color(rgb(OK)).child("Nothing matches these filters."));
        }
        for (i, f) in visible.iter().take(ui.shown.max(PAGE)).enumerate() {
            let finding = (*f).clone();
            let report = Arc::downgrade(&rep);
            col = col.child(
                div()
                    .flex()
                    .flex_col()
                    .p_1()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .items_center()
                            .child(chip(f.severity.label(), severity_color(f.severity)))
                            .child(chip(f.rule.clone(), MUTED))
                            .child(
                                div()
                                    .id(SharedString::from(format!("ch-file{i}")))
                                    .flex_1()
                                    .min_w_0()
                                    .truncate()
                                    .text_xs()
                                    .font_family(MONO)
                                    .text_color(rgb(ACCENT))
                                    .cursor_pointer()
                                    .child(format!("{}:{}", f.file, f.line))
                                    .on_click(cx.listener(move |app, _, _, cx| {
                                        app.open_code_health_source(&report, &finding, cx);
                                    })),
                            ),
                    )
                    .child(div().text_xs().text_color(rgb(TEXT)).child(f.message.clone()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(f.hint.clone())),
            );
        }
        if visible.len() > ui.shown.max(PAGE) {
            let more = visible.len() - ui.shown.max(PAGE);
            col = col.child(button("ch-more", format!("Show {} more", more.min(PAGE)), MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.code_health.shown = this.code_health.shown.max(PAGE) + PAGE;
                cx.notify();
            })));
        }

        // ---- architecture
        col = col.child(desk.heading("Assemblies", format!("ASSEMBLIES ({})", rep.assemblies.len())));
        let in_cycle = |n: &str| rep.asmdef_cycles.iter().any(|c| c.iter().any(|x| x == n));
        for a in &rep.assemblies {
            col = col.child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .items_center()
                    .child(div().text_xs().font_family(MONO).text_color(rgb(if in_cycle(&a.name) { ERR } else { TEXT })).child(a.name.clone()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} script(s){}", a.scripts, if a.editor_only { " · editor" } else { "" })))
                    .when(in_cycle(&a.name), |d| d.child(chip("cycle", ERR)))
                    .when(!a.references.is_empty(), |d| d.child(div().text_xs().text_color(rgb(TEXT)).child(format!("→ {}", a.references.join(", ")))))
                    .when(!a.external.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child(format!("(+{} package refs)", a.external.len())))),
            );
        }
        if rep.assemblies.iter().all(|a| a.path.is_empty()) {
            col = col.child(div().text_xs().text_color(rgb(MUTED)).child("No .asmdef files — every script compiles into Assembly-CSharp (slower iteration as the project grows)."));
        }
        if !rep.namespace_cycles.is_empty() {
            col = col.child(desk.heading("Cycles", "Cycles"));
            for c in &rep.namespace_cycles {
                col = col.child(div().text_xs().font_family(MONO).text_color(rgb(WARN)).child(c.join(" ↔ ")));
            }
        }

        // ---- unused
        if !rep.unused_assets.is_empty() || !rep.unused_scripts.is_empty() {
            let total: u64 = rep.unused_assets.iter().map(|a| a.bytes).sum();
            col = col.child(desk.heading("Unused", format!("UNUSED CANDIDATES ({} assets, {}; {} scripts)", rep.unused_assets.len(), fmt_bytes(total as f64), rep.unused_scripts.len())));
            for n in &rep.notes {
                col = col.child(div().text_xs().text_color(rgb(WARN)).child(n.clone()));
            }
            col = col.child(div().text_xs().text_color(rgb(MUTED)).child("Not referenced by build scenes, Resources, StreamingAssets, Addressables or project settings. Code can still load things by path — review before moving. Moves keep the .meta (GUID), so moving back restores every reference."));
            if let Some(pending) = ui.confirm_move.clone() {
                let n = pending.len();
                col = col.child(
                    div()
                        .flex()
                        .gap_1()
                        .items_center()
                        .p_1()
                        .rounded_md()
                        .border_1()
                        .border_color(rgb(WARN))
                        .child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(format!("Move {n} file(s) and their .meta to Assets/_Unused/?")))
                        .child(primary("ch-mv-ok", "Move", WARN).on_click(cx.listener(move |this, _, _, cx| this.move_unused(pending.clone(), cx))))
                        .child(button("ch-mv-no", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.code_health.confirm_move = None;
                            cx.notify();
                        }))),
                );
            } else if !rep.unused_assets.is_empty() {
                let all: Vec<String> = rep.unused_assets.iter().map(|a| a.path.clone()).collect();
                col = col.child(button("ch-mv-all", format!("Move all {} assets to _Unused/…", all.len()), WARN).on_click(cx.listener(move |this, _, _, cx| {
                    this.code_health.confirm_move = Some(all.clone());
                    cx.notify();
                })));
            }
            for (i, a) in rep.unused_assets.iter().take(80).enumerate() {
                let p = a.path.clone();
                col = col.child(
                    div()
                        .flex()
                        .gap_1()
                        .items_center()
                        .child(chip(a.kind.clone(), MUTED))
                        .child(div().flex_1().min_w_0().truncate().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(a.path.clone()))
                        .child(div().w(px(64.)).text_xs().text_color(rgb(MUTED)).child(fmt_bytes(a.bytes as f64)))
                        .child(button(SharedString::from(format!("ch-mv{i}")), "Move…", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            this.code_health.confirm_move = Some(vec![p.clone()]);
                            cx.notify();
                        }))),
                );
            }
            if rep.unused_assets.len() > 80 {
                col = col.child(div().text_xs().text_color(rgb(MUTED)).child(format!("… {} more (largest shown first)", rep.unused_assets.len() - 80)));
            }
            for s in &rep.unused_scripts {
                col = col.child(div().flex().gap_1().child(chip("script", MUTED)).child(div().text_xs().font_family(MONO).text_color(rgb(TEXT)).child(s.clone())));
            }
        } else if self.code_health.include_unused || rep.stats.assets_scanned > 0 {
            col = col.child(desk.heading("Unused", "Unused")).child(div().text_xs().text_color(rgb(OK)).child(if rep.stats.assets_scanned > 0 { "No unreferenced assets found." } else { "Tick \"Include unused assets\" and analyse again." }));
        }
        col.into_any_element()
    }
}
