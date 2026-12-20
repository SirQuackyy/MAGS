//! Golden tests tab: screenshot regression tests. A grid of views with pass/changed/new badges,
//! a baseline | capture | diff viewer per view, Accept new baseline / Reject (each confirmed),
//! runs from the merge gate and from "Run golden tests", and baseline management.

use super::{editor::{OutputScope, PreviewScope}, StudioApp};
use crate::widgets::{button, chip, primary, section, theme::*};
use gpui::{div, img, prelude::*, px, rgb, Context, Div, SharedString};
use std::collections::BTreeSet;
use std::{path::PathBuf, sync::{Arc, Weak}};
use studio_core::engine::Studio;
use studio_core::events::Level;
use studio_core::golden::{self, GoldenConfig, GoldenRun, ViewResult, ViewStatus};

#[derive(Default)]
pub struct GoldenUi {
    runs: Vec<GoldenRun>,
    config: Option<Result<GoldenConfig, String>>,
    selected_run: Option<String>,
    selected_view: Option<String>,
    picked: BTreeSet<String>,
    /// Armed two-step confirmation: ("accept" | "reject", keys).
    confirm: Option<(&'static str, Vec<String>)>,
    busy: Option<&'static str>,
    loaded_ms: i64,
    owner: Option<(Weak<Studio>, u64)>,
    message: Option<(u32, String)>,
}

impl GoldenUi {
    fn owns(&self, studio: &Arc<Studio>, generation: u64) -> bool {
        self.owner.as_ref().is_some_and(|(owner, current)| {
            *current == generation && owner.ptr_eq(&Arc::downgrade(studio))
        })
    }
}

fn status_color(s: ViewStatus) -> u32 {
    match s {
        ViewStatus::Pass | ViewStatus::Approved => OK,
        ViewStatus::Fail | ViewStatus::Rejected => ERR,
        ViewStatus::NeedsApproval | ViewStatus::Missing => WARN,
        ViewStatus::New => ACCENT,
    }
}

fn status_icon(s: ViewStatus) -> &'static str {
    match s {
        ViewStatus::Pass => "✓",
        ViewStatus::Approved => "✓",
        ViewStatus::Fail => "✗",
        ViewStatus::Rejected => "✗",
        ViewStatus::NeedsApproval => "!",
        ViewStatus::Missing => "?",
        ViewStatus::New => "+",
    }
}

impl StudioApp {
    fn refresh_golden(&mut self, force: bool) {
        let Some(s) = self.backend.studio() else {
            self.golden_ui = GoldenUi::default();
            return;
        };
        let generation = self.backend.project_generation();
        if !self.golden_ui.owns(&s, generation) {
            self.golden_ui = GoldenUi { owner: Some((Arc::downgrade(&s), generation)), ..GoldenUi::default() };
        }
        let now = studio_core::db::now_ms();
        if !force && now - self.golden_ui.loaded_ms < 3000 {
            return;
        }
        self.golden_ui.loaded_ms = now;
        self.golden_ui.runs = s.golden_runs();
        self.golden_ui.config = Some(s.golden_config().map_err(|e| format!("{e:#}")).and_then(|c| c.ok_or_else(String::new)));
        let ui = &mut self.golden_ui;
        if ui.selected_run.as_ref().is_none_or(|id| !ui.runs.iter().any(|r| &r.id == id)) {
            ui.selected_run = ui.runs.first().map(|r| r.id.clone());
            ui.selected_view = None;
        }
    }

    fn golden_selected(&self) -> Option<&GoldenRun> {
        let id = self.golden_ui.selected_run.as_ref()?;
        self.golden_ui.runs.iter().find(|r| &r.id == id)
    }

    fn golden_selected_view<'a>(&self, run: &'a GoldenRun) -> Option<&'a ViewResult> {
        if let Some(key) = &self.golden_ui.selected_view {
            return run.views.iter().find(|view| &view.key == key);
        }
        run.views.iter().find(|view| view.status.blocks(false) || view.status == ViewStatus::New)
    }

    fn golden_run_now(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let generation = self.backend.project_generation();
        let owner = Arc::downgrade(&s);
        self.golden_ui.busy = Some("capturing in Unity…");
        self.golden_ui.message = None;
        self.run_bg("golden", async move { Ok(s.golden_run_project().await) }, cx, move |app, r: anyhow::Result<GoldenRun>| {
            if app.backend.project_generation() != generation
                || app.backend.studio().is_none_or(|current| !owner.ptr_eq(&Arc::downgrade(&current)))
            {
                return;
            }
            app.golden_ui.busy = None;
            match r {
                Ok(run) => {
                    app.golden_ui.message = Some((if run.blocking().is_empty() && run.capture_error.is_none() { OK } else { WARN }, run.summary()));
                    app.golden_ui.selected_run = Some(run.id.clone());
                    app.golden_ui.selected_view = None;
                    app.golden_ui.picked.clear();
                }
                Err(e) => app.golden_ui.message = Some((ERR, format!("{e:#}"))),
            }
            app.refresh_golden(true);
        });
    }

    pub(in crate::app) fn golden_dock_preview(
        &self,
        scope: &PreviewScope,
        cx: &mut Context<Self>,
    ) -> Div {
        let panel = div().flex().flex_col().gap_1().text_xs();
        let run = self.backend.studio()
            .filter(|studio| self.golden_ui.owns(studio, self.backend.project_generation()))
            .and_then(|_| self.golden_selected());
        let Some(run) = run else {
            return panel.text_color(rgb(MUTED)).child("Open Golden tests to choose a recorded run.");
        };

        let mut panel = panel
            .child(div().text_color(rgb(TEXT)).child("Recorded captures"))
            .child(div().text_color(rgb(MUTED)).child(run.summary()));
        for (index, view) in run.views.iter().enumerate() {
            let mut row = div().flex().items_center().min_w_0().gap_1()
                .child(div().flex_1().min_w_0().truncate().child(view.key.clone()))
                .child(chip(view.status.label(), status_color(view.status)));
            if view.capture.is_some() {
                let view = view.clone();
                let run_id = run.id.clone();
                let scope = scope.clone();
                row = row.child(button(("golden-dock-inspect", index), "Inspect", ACCENT)
                    .on_click(cx.listener(move |app, _, w, cx| {
                        if scope.current(app, w, cx)
                            && app.golden_selected().is_some_and(|run| run.id == run_id
                                && run.views.iter().any(|current| current == &view))
                        {
                            app.inspect_golden_view(&run_id, &view, cx);
                        }
                    })));
            }
            panel = panel.child(row);
        }
        panel
    }

    fn golden_decide(&mut self, action: &'static str, keys: Vec<String>) {
        let (Some(s), Some(run)) = (self.backend.studio(), self.golden_selected().cloned()) else { return };
        let r = match action {
            "accept" => s.golden_accept(&run.id, &keys).map(|m| (OK, m)),
            _ => s.golden_reject(&run.id, &keys, "").map(|id| (WARN, format!("rejected {} view(s){}", keys.len(), id.map(|i| format!(" — backlog bug #{i} asks for the fix")).unwrap_or_default()))),
        };
        match r {
            Ok(m) => self.golden_ui.message = Some(m),
            Err(e) => {
                self.golden_ui.message = Some((ERR, format!("{e:#}")));
                self.backend.log(Level::Error, "golden", format!("{e:#}"));
            }
        }
        self.golden_ui.confirm = None;
        self.golden_ui.picked.clear();
        self.refresh_golden(true);
    }

    fn golden_view_card(&self, run: &GoldenRun, ix: usize, v: &ViewResult, cx: &mut Context<Self>) -> impl IntoElement {
        let root = self.backend.studio().map(|s| s.paths.root.clone()).unwrap_or_default();
        let selected = self.golden_ui.selected_view.as_deref() == Some(v.key.as_str());
        let picked = self.golden_ui.picked.contains(&v.key);
        let thumb = v.capture.as_ref().map(|c| run.file(&root, c));
        let key = v.key.clone();
        let key2 = v.key.clone();
        let c = status_color(v.status);
        div()
            .id(("gv", ix as u64))
            .w(px(178.))
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(if selected { ACCENT } else { BORDER }))
            .bg(rgb(PANEL2))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| {
                this.golden_ui.selected_view = Some(key.clone());
                cx.notify();
            }))
            .child(match thumb {
                Some(p) => div().h(px(96.)).flex().items_center().justify_center().bg(rgb(BG)).child(img(p).max_h(px(96.)).max_w(px(170.))),
                None => div().h(px(96.)).flex().items_center().justify_center().bg(rgb(BG)).text_xs().text_color(rgb(MUTED)).child("not captured"),
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().px_1().rounded_sm().bg(rgb(c)).text_xs().text_color(rgb(BG)).child(format!("{} {}", status_icon(v.status), v.status.label())))
                    .child(div().flex_1())
                    .child(
                        div()
                            .id(("gv-pick", ix as u64))
                            .text_xs()
                            .text_color(rgb(if picked { ACCENT } else { MUTED }))
                            .child(if picked { "☑" } else { "☐" })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                cx.stop_propagation();
                                if !this.golden_ui.picked.remove(&key2) {
                                    this.golden_ui.picked.insert(key2.clone());
                                }
                                cx.notify();
                            })),
                    ),
            )
            .child(div().text_xs().text_color(rgb(TEXT)).truncate().child(v.key.clone()))
            .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(v.diff.as_ref().map(|d| format!("{:.2}% · SSIM {:.3}", d.changed_pct, d.ssim)).unwrap_or_else(|| v.note.clone().unwrap_or_default())))
    }

    fn golden_detail(&self, run: &GoldenRun, v: &ViewResult, cx: &mut Context<Self>) -> Div {
        let root = self.backend.studio().map(|s| s.paths.root.clone()).unwrap_or_default();
        let pane = |title: &'static str, p: Option<PathBuf>, empty: &'static str| {
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap_1()
                .child(div().text_xs().text_color(rgb(MUTED)).child(title))
                .child(match p {
                    Some(p) => div().bg(rgb(BG)).rounded_sm().flex().justify_center().child(img(p).max_w(px(330.)).max_h(px(220.))),
                    None => div().h(px(120.)).bg(rgb(BG)).rounded_sm().flex().items_center().justify_center().text_xs().text_color(rgb(MUTED)).child(empty),
                })
        };
        let keys = vec![v.key.clone()];
        let (k1, k2) = (keys.clone(), keys.clone());
        let confirm = self.golden_ui.confirm.clone();
        let can_decide = v.capture.is_some() && !matches!(v.status, ViewStatus::Pass);
        let feature = run.idea.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_2()
            .rounded_md()
            .bg(rgb(PANEL))
            .border_1()
            .border_color(rgb(BORDER))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().text_sm().text_color(rgb(TEXT)).child(v.key.clone()))
                    .child(chip(format!("{} {}", status_icon(v.status), v.status.label()), status_color(v.status)))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(v.baseline_rel.clone())),
            )
            .child(
                div()
                    .flex()
                    .gap_2()
                    .child(pane("BASELINE (expected)", v.baseline.as_ref().map(|b| run.file(&root, b)), "no baseline yet"))
                    .child(pane("CAPTURE (now)", v.capture.as_ref().map(|c| run.file(&root, c)), "not captured"))
                    .child(pane("DIFF (red = changed · teal = edge jitter forgiven · blue = ignored)", v.heatmap.as_ref().map(|h| run.file(&root, h)), "—")),
            )
            .when_some(v.diff.as_ref(), |d, diff| {
                d.child(div().text_xs().text_color(rgb(TEXT)).child(diff.describe()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "{} of {} px differ · max ΔE {:.1} · {} px masked",
                        diff.changed_pixels, diff.compared_pixels, diff.max_delta_e, diff.masked_pixels
                    )))
                    .when_some(diff.bbox, |d, (x, y, width, height)| {
                        d.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                            "Changed region {width} × {height} px at ({x}, {y})"
                        )))
                    })
            })
            .when_some(v.note.clone(), |d, n| d.child(div().text_xs().text_color(rgb(if v.status.blocks(false) { WARN } else { MUTED })).child(n)))
            .when(can_decide, |d| match confirm.as_ref().filter(|(_, k)| *k == keys) {
                Some((what, _)) => {
                    let what = *what;
                    d.child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(div().text_xs().text_color(rgb(WARN)).child(if what == "accept" {
                                if feature.is_some() { "Commit this capture as the new baseline on the feature branch?" } else { "Write this capture into Tests/Golden as the new baseline?" }
                            } else {
                                "Reject: keep the baseline and file a backlog bug to fix the change?"
                            }))
                            .child(primary("gd-yes", if what == "accept" { "Yes, accept" } else { "Yes, reject" }, if what == "accept" { OK } else { ERR }).on_click(cx.listener(move |this, _, _, cx| {
                                this.golden_decide(what, k1.clone());
                                cx.notify();
                            })))
                            .child(button("gd-no", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                                this.golden_ui.confirm = None;
                                cx.notify();
                            }))),
                    )
                }
                None => d.child(
                    div()
                        .flex()
                        .gap_2()
                        .child(primary("gd-accept", "✓ Accept new baseline", OK).on_click(cx.listener({
                            let k = keys.clone();
                            move |this, _, _, cx| {
                                this.golden_ui.confirm = Some(("accept", k.clone()));
                                cx.notify();
                            }
                        })))
                        .child(button("gd-reject", "✗ Reject (file a bug)", ERR).on_click(cx.listener(move |this, _, _, cx| {
                            this.golden_ui.confirm = Some(("reject", k2.clone()));
                            cx.notify();
                        }))),
                ),
            })
    }

    pub(super) fn golden_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        self.refresh_golden(false);
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        let ui = &self.golden_ui;
        let busy = ui.busy;
        let cfg = ui.config.clone();
        let run = self.golden_selected().cloned();
        let message = ui.message.clone();

        let intro = div().text_xs().text_color(rgb(MUTED)).child(
            "Screenshot regression tests: each view (a scene camera or a pose × resolution) is rendered deterministically and compared with its committed baseline \
             (perceptual ΔE per pixel + SSIM, 1-px anti-aliasing allowance, ignore masks). Features that touch scenes, prefabs, materials, shaders or lighting run this \
             before they can merge — accept intended changes, reject regressions.",
        );

        // ---- setup / config
        let config_block = match &cfg {
            Some(Ok(c)) => {
                let views = c.plan().map(|p| p.len()).unwrap_or(0);
                let p = root.as_ref().map(|r| r.join(golden::CONFIG_PATH));
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(chip(format!("{} scene(s) · {} capture(s)", c.scenes.len(), views), ACCENT))
                    .child(chip(
                        format!(
                            "merge gate: {}",
                            match c.gate.mode {
                                golden::GateMode::Block => "blocks on changes",
                                golden::GateMode::Warn => "warn only",
                                golden::GateMode::Off => "off",
                            }
                        ),
                        if c.gate.mode == golden::GateMode::Block { OK } else { WARN },
                    ))
                    .child(chip(format!("ΔE {:.1} · ≤ {:.2}% changed · SSIM ≥ {:.3}", c.defaults.delta_e, c.defaults.max_changed_pct, c.defaults.min_ssim), MUTED))
                    .when_some(p, |d, p| d.child(button("gd-open", "Edit golden.toml", MUTED).on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&p)))))
            }
            Some(Err(e)) if !e.is_empty() => div().text_xs().text_color(rgb(ERR)).child(format!("Tests/Golden/golden.toml has a problem: {e}")),
            _ => div()
                .flex()
                .gap_2()
                .items_center()
                .child(div().text_xs().text_color(rgb(TEXT)).child("No golden tests yet."))
                .child(primary("gd-init", "Create Tests/Golden/golden.toml", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                    if let Some(s) = this.backend.studio() {
                        match s.golden_init() {
                            Ok(p) => {
                                this.golden_ui.message = Some((OK, format!("created {} from your Build Settings scenes — adjust the views, then Run golden tests and accept the first baselines", p.display())));
                                cx.open_with_system(&p);
                            }
                            Err(e) => this.golden_ui.message = Some((ERR, format!("{e:#}"))),
                        }
                    }
                    this.refresh_golden(true);
                    cx.notify();
                }))),
        };
        let has_cfg = matches!(cfg, Some(Ok(_)));

        // ---- runs list
        let run_rows: Vec<_> = ui
            .runs
            .iter()
            .take(15)
            .enumerate()
            .map(|(i, r)| {
                let on = ui.selected_run.as_deref() == Some(r.id.as_str());
                let bad = !r.blocking().is_empty();
                let id = r.id.clone();
                div()
                    .id(("gr", i as u64))
                    .flex()
                    .gap_2()
                    .items_center()
                    .px_1()
                    .rounded_sm()
                    .bg(rgb(if on { PANEL2 } else { PANEL }))
                    .cursor_pointer()
                    .child(div().text_xs().text_color(rgb(if bad { ERR } else if r.capture_error.is_some() { WARN } else { OK })).child(if bad { "✗" } else if r.capture_error.is_some() { "!" } else { "✓" }))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(super::perf::when(r.started_ms)))
                    .child(div().text_xs().text_color(rgb(ACCENT)).child(r.idea.clone().map(|i| format!("feature {i}")).unwrap_or_else(|| "your project".into())))
                    .child(div().flex_1().min_w_0().truncate().text_xs().text_color(rgb(MUTED)).child(r.summary()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.golden_ui.selected_run = Some(id.clone());
                        this.golden_ui.selected_view = None;
                        this.golden_ui.picked.clear();
                        this.golden_ui.confirm = None;
                        cx.notify();
                    }))
            })
            .collect();

        let mut grid = vec![];
        let mut detail = None;
        let mut review_action = None;
        let mut bulk = None;
        if let Some(r) = &run {
            for (i, v) in r.views.iter().enumerate() {
                grid.push(self.golden_view_card(r, i, v, cx).into_any_element());
            }
            if let Some(v) = self.golden_selected_view(r) {
                detail = Some(self.golden_detail(r, v, cx));
                if let Some(scope) = OutputScope::capture(self)
                    .filter(|_| self.editor_visible() && v.capture.is_some())
                {
                    let run_id = r.id.clone();
                    let view = v.clone();
                    review_action = Some(
                        div().flex().flex_wrap().items_center().gap_2()
                            .child(button("gd-review", "Open in Review beside Scene", ACCENT)
                                .on_click(cx.listener(move |app, _, _, cx| {
                                    if scope.current(app) && app.golden_selected().is_some_and(|run| {
                                        run.id == run_id && app.golden_selected_view(run) == Some(&view)
                                    }) {
                                        app.inspect_golden_view(&run_id, &view, cx);
                                    }
                                })))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(v.key.clone())),
                    );
                }
            }
            let changed: Vec<String> = r.views.iter().filter(|v| v.capture.is_some() && matches!(v.status, ViewStatus::Fail | ViewStatus::New | ViewStatus::NeedsApproval)).map(|v| v.key.clone()).collect();
            let picked: Vec<String> = self.golden_ui.picked.iter().cloned().collect();
            let confirm = self.golden_ui.confirm.clone();
            let idea = r.idea.clone();
            let mut row = div().flex().gap_2().items_center();
            match confirm.filter(|(_, k)| *k == picked || *k == changed) {
                Some((what, keys)) if keys.len() > 1 => {
                    let n = keys.len();
                    row = row
                        .child(div().text_xs().text_color(rgb(WARN)).child(format!("{} {n} view(s)?", if what == "accept" { "Accept new baselines for" } else { "Reject" })))
                        .child(primary("gd-bulk-yes", "Yes", if what == "accept" { OK } else { ERR }).on_click(cx.listener(move |this, _, _, cx| {
                            this.golden_decide(what, keys.clone());
                            cx.notify();
                        })))
                        .child(button("gd-bulk-no", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.golden_ui.confirm = None;
                            cx.notify();
                        })));
                }
                _ => {
                    if picked.len() > 1 {
                        let (a, b) = (picked.clone(), picked.clone());
                        row = row
                            .child(button("gd-pick-accept", format!("Accept {} picked", picked.len()), OK).on_click(cx.listener(move |this, _, _, cx| {
                                this.golden_ui.confirm = Some(("accept", a.clone()));
                                cx.notify();
                            })))
                            .child(button("gd-pick-reject", format!("Reject {} picked", picked.len()), ERR).on_click(cx.listener(move |this, _, _, cx| {
                                this.golden_ui.confirm = Some(("reject", b.clone()));
                                cx.notify();
                            })));
                    } else if changed.len() > 1 {
                        let c = changed.clone();
                        row = row.child(button("gd-all-accept", format!("Accept all {} changed/new", changed.len()), OK).on_click(cx.listener(move |this, _, _, cx| {
                            this.golden_ui.confirm = Some(("accept", c.clone()));
                            cx.notify();
                        })));
                    }
                }
            }
            if let Some(idea) = idea {
                let still = !r.blocking().is_empty();
                row = row.child(button("gd-rerun", "↻ Re-run merge queue", if still { MUTED } else { ACCENT }).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(s) = this.backend.studio() {
                        s.rerun_merge_queue(idea.clone());
                        this.golden_ui.message = Some((ACCENT, format!("re-running the merge queue for {idea} (the golden gate captures again)")));
                    }
                    cx.notify();
                })));
            }
            bulk = Some(row);
        }

        let baseline_count = root.as_ref().map(|r| walk_pngs(&r.join(golden::GOLDEN_DIR))).unwrap_or(0);
        let baseline_dir = root.as_ref().map(|r| r.join(golden::GOLDEN_DIR));

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(intro)
            .child(sections.panel("Capture settings")
                .child(config_block)
                .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(
                        primary("gd-run", busy.unwrap_or("▶ Run golden tests"), if has_cfg { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                            if this.golden_ui.busy.is_none() && has_cfg {
                                this.golden_run_now(cx);
                            }
                            cx.notify();
                        })),
                    )
                    .child(div().text_xs().text_color(rgb(MUTED)).child("captures your project in the open Editor (or headless when batch mode is on) and compares with Tests/Golden"))
                    .child(div().flex_1())
                    .child(chip(format!("{baseline_count} baseline PNG(s)"), MUTED))
                    .when_some(baseline_dir.filter(|d| d.is_dir()), |d, p| d.child(button("gd-folder", "Open baselines folder", MUTED).on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&p))))),
            )
                .when_some(message, |d, (c, m)| d.child(div().text_xs().text_color(rgb(c)).child(m))))
            .child(sections.panel("Runs")
                .child(section(SharedString::from(format!("RUNS ({})", self.golden_ui.runs.len()))))
                .when(run_rows.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No runs yet — Run golden tests, or merge a feature that changes visuals.")))
                .children(run_rows))
            .child(sections.panel("Compare")
                .children(review_action)
                .when_some(run.as_ref(), |d, r| {
                d.child(section(SharedString::from(format!(
                    "VIEWS — {}{}",
                    r.idea.clone().map(|i| format!("feature {i} vs {}", r.base.clone().unwrap_or_default())).unwrap_or_else(|| "your project".into()),
                    r.capture_error.as_ref().map(|e| format!(" · capture failed: {e}")).unwrap_or_default()
                ))))
                .children(r.warnings.iter().take(6).map(|w| div().text_xs().text_color(rgb(WARN)).child(w.clone())))
                .child(div().flex().flex_wrap().gap_2().children(grid))
            })
                .when_some(bulk, |d, b| d.child(b))
                .when_some(detail, |d, x| d.child(x)))
    }
}

fn walk_pngs(dir: &std::path::Path) -> usize {
    std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| {
            let p = e.path();
            if p.is_dir() {
                walk_pngs(&p)
            } else {
                usize::from(p.extension().is_some_and(|x| x == "png"))
            }
        })
        .sum()
}
