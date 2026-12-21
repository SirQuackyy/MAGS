//! Localization tab → "Localization QA": every UI screen × locale captured with the
//! translations; a grid with issue badges, source vs. locale side by side with the issue boxes
//! drawn over the capture, and actions per issue (shorter translation → review queue, widen
//! element / add fallback font → quick task).

use super::{editor::PreviewScope, StudioApp};
use crate::widgets::{button, chip, primary, theme::*};
use gpui::{div, img, prelude::*, px, relative, rgb, Context, Div, SharedString};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;
use studio_core::engine::l10n_qa::l10n_qa_running;
use studio_core::l10n_qa::{self, Issue, IssueKind, Mode, QaAction, QaRun, RunRequest, Screen, ScreenKind, Severity};

#[derive(Default)]
pub struct L10nQaUi {
    owner: Option<Weak<Studio>>,
    run: Option<QaRun>,
    loaded_ms: i64,
    pseudo: bool,
    /// Selected cell (screen path, locale).
    sel: Option<(String, String)>,
    resolution: Option<String>,
    picked: BTreeSet<String>,
    last: Option<String>,
    dock_selection: Option<CaptureSelection>,
    dock_canvas_index: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CaptureSelection {
    screen: usize,
    locale: usize,
    resolution: usize,
}

#[derive(Clone, Copy)]
enum CaptureAxis {
    Screen,
    Locale,
    Resolution,
}

impl CaptureAxis {
    fn label(self) -> &'static str {
        match self {
            Self::Screen => "Screen",
            Self::Locale => "Locale",
            Self::Resolution => "Resolution",
        }
    }

    fn select(self, run: &QaRun, mut pick: CaptureSelection, index: usize) -> CaptureSelection {
        match self {
            Self::Screen => {
                let prior = pick.items(run).map(|(_, _, resolution)| resolution);
                pick.screen = index;
                pick.resolution = run.screens.get(index)
                    .and_then(|screen| review_resolutions(run, screen).iter().position(|resolution| Some(*resolution) == prior))
                    .unwrap_or(0);
            }
            Self::Locale => pick.locale = index,
            Self::Resolution => pick.resolution = index,
        }
        pick
    }
}

impl CaptureSelection {
    fn initial(run: &QaRun) -> Self {
        Self {
            screen: 0,
            locale: run.locales.iter().position(|locale| locale != &run.source_locale).unwrap_or(0),
            resolution: 0,
        }
    }

    fn items<'a>(self, run: &'a QaRun) -> Option<(&'a str, &'a str, &'a str)> {
        let screen = run.screens.get(self.screen)?;
        Some((
            &screen.path,
            run.locales.get(self.locale)?,
            *review_resolutions(run, screen).get(self.resolution)?,
        ))
    }
}

/// Scene captures use the actual Game view size. A UXML panel uses the requested render sizes.
fn review_resolutions<'a>(run: &'a QaRun, screen: &Screen) -> Vec<&'a str> {
    if screen.kind == ScreenKind::Scene {
        let actual: BTreeSet<_> = run.shots.iter().filter(|shot| shot.screen == screen.path)
            .map(|shot| shot.resolution.as_str())
            .chain(run.issues.iter().filter(|issue| issue.screen == screen.path)
                .map(|issue| issue.resolution.as_str()))
            .filter(|resolution| l10n_qa::parse_resolution(resolution).is_some())
            .collect();
        if !actual.is_empty() {
            return actual.into_iter().collect();
        }
    }
    run.resolutions.iter().map(String::as_str).collect()
}

/// Display width of a capture in the side-by-side view.
const SHOT_W: f32 = 420.0;

fn res_dims(label: &str) -> (f32, f32) {
    l10n_qa::parse_resolution(label).map(|(w, h)| (w as f32, h as f32)).unwrap_or((1920.0, 1080.0))
}

/// Issue box in display pixels for a capture shown `SHOT_W` wide.
pub fn overlay_box(rect: [f32; 4], resolution: &str) -> Option<[f32; 4]> {
    let (w, _) = res_dims(resolution);
    let k = SHOT_W / w.max(1.0);
    (rect[2] > 0.0 && rect[3] > 0.0).then(|| [rect[0] * k, rect[1] * k, (rect[2] * k).max(2.0), (rect[3] * k).max(2.0)])
}

/// Actions at least one picked issue supports (each action is applied to the issues it fits).
pub fn common_actions(issues: &[&Issue]) -> Vec<QaAction> {
    [QaAction::Shorten, QaAction::Widen, QaAction::FontFallback].into_iter().filter(|a| !issues.is_empty() && issues.iter().any(|i| i.kind.actions().contains(a))).collect()
}

fn kind_color(k: IssueKind) -> u32 {
    match k {
        IssueKind::Overflow | IssueKind::MissingGlyphs => ERR,
        IssueKind::Truncated | IssueKind::Clipped => WARN,
        IssueKind::Rtl => ACCENT,
    }
}

fn capture_path(root: &Path, run: &QaRun, screen: &str, locale: &str, resolution: &str) -> Option<PathBuf> {
    let shot = l10n_qa::shot_for(run, screen, locale, Some(resolution))?;
    let path = Path::new(&shot.png);
    if path.extension()?.to_str()? != "png"
        || !path.components().all(|part| matches!(part, std::path::Component::Normal(_)))
    {
        return None;
    }
    let root = root.canonicalize().ok()?;
    let shots = root.join(l10n_qa::shots_rel(l10n_qa::safe_run_id(&run.id).ok()?));
    let path = root.join(path).canonicalize().ok()?;
    (path.starts_with(shots) && path.is_file()).then_some(path)
}

fn capture_pane(
    title: String,
    path: Option<PathBuf>,
    res: &str,
    issues: &[&Issue],
    selected_rect: Option<[f32; 4]>,
) -> Div {
    let (w, h) = res_dims(res);
    let display_height = SHOT_W * h / w;
    let mut frame = div().relative().w_full().aspect_ratio(w / h)
        .overflow_hidden().bg(rgb(BG)).rounded_sm();
    if let Some(path) = path {
        frame = frame.child(img(path).absolute().top_0().left_0().size_full());
        for issue in issues {
            if let Some([x, y, width, height]) = overlay_box(issue.rect, res) {
                frame = frame.child(div().absolute()
                    .left(relative(x / SHOT_W)).top(relative(y / display_height))
                    .w(relative(width / SHOT_W)).h(relative(height / display_height))
                    .border_2().border_color(rgb(kind_color(issue.kind))));
            }
        }
        if let Some([x, y, width, height]) = selected_rect.and_then(|rect| overlay_box(rect, res)) {
            frame = frame.child(div().absolute()
                .left(relative(x / SHOT_W)).top(relative(y / display_height))
                .w(relative(width / SHOT_W)).h(relative(height / display_height))
                .border_2().border_color(rgb(ACCENT)));
        }
    } else {
        frame = frame.child(div().p_2().text_xs().text_color(rgb(MUTED))
            .child("Capture unavailable at this resolution"));
    }
    div().min_w_0().max_w(px(SHOT_W)).flex().flex_col().gap_1()
        .child(div().text_xs().text_color(rgb(MUTED)).child(title)).child(frame)
}

impl StudioApp {
    pub(super) fn l10n_qa_dock_preview(&self, scope: &PreviewScope, cx: &Context<Self>) -> Div {
        let Some(owner) = self.backend.studio() else {
            return div().child("Open a project to compare its captures.");
        };
        let ui = &self.l10n_qa_ui;
        let owner_ref = Arc::downgrade(&owner);
        let run = ui.run.as_ref()
            .filter(|_| ui.owner.as_ref().is_some_and(|saved| saved.ptr_eq(&owner_ref)));
        let refresh_scope = scope.clone();
        let mut panel = div().flex().flex_col().gap_2().child(
            div().flex().flex_wrap().items_center().gap_2()
                .child(chip(match run.map(|run| run.mode) {
                    Some(Mode::Unity) => "Captured in Unity",
                    Some(Mode::Offline) => "Offline estimate",
                    None => "No review loaded",
                }, MUTED))
                .child(button("dock-l10n-qa-load", "Load latest", ACCENT).on_click(
                    cx.listener(move |app, _, w, cx| {
                        if refresh_scope.current(app, w, cx) {
                            app.refresh_l10n_qa(true);
                            cx.notify();
                        }
                    }),
                )),
        );
        let Some(run) = run else {
            return panel.child(div().text_xs().text_color(rgb(MUTED))
                .child("Load the most recent report or run Visual QA from Localization controls."));
        };
        let previous = ui.dock_selection;
        let selection = previous.unwrap_or_else(|| CaptureSelection::initial(run));
        let Some((screen, locale, resolution)) = selection.items(run) else {
            return panel.child(div().text_xs().text_color(rgb(MUTED))
                .child("This report has no complete screen, locale and resolution selection."));
        };
        let selected_screen = &run.screens[selection.screen];
        if selected_screen.kind == ScreenKind::Scene {
            panel = panel.child(div().text_xs().text_color(rgb(MUTED))
                .child("Scene captures use the Unity Game view size."));
        }
        let resolution_count = review_resolutions(run, selected_screen).len();
        for (axis, value, index, len) in [
            (CaptureAxis::Screen, screen, selection.screen, run.screens.len()),
            (CaptureAxis::Locale, locale, selection.locale, run.locales.len()),
            (CaptureAxis::Resolution, resolution, selection.resolution, resolution_count),
        ] {
            let name = axis.label();
            let mut row = div().flex().items_center().flex_wrap().gap_1()
                .child(div().text_xs().text_color(rgb(MUTED))
                    .child(format!("{name} {} of {len}", index + 1)));
            for (label, step) in [("Previous", -1), ("Next", 1)] {
                let Some(index) = index.checked_add_signed(step).filter(|index| *index < len) else {
                    continue;
                };
                let next = axis.select(run, selection, index);
                let Some((expected_screen, expected_locale, expected_resolution)) = next.items(run) else {
                    continue;
                };
                let expected = (expected_screen.to_owned(), expected_locale.to_owned(), expected_resolution.to_owned());
                let title = format!("{label} {}", name.to_lowercase());
                let id = SharedString::from(format!("dock-l10n-qa-{name}-{step}"));
                let scope = scope.clone();
                let owner = owner_ref.clone();
                let run_id = run.id.clone();
                row = row.child(button(id, title, ACCENT).on_click(cx.listener(
                    move |app, _, w, cx| {
                        if !scope.current(app, w, cx) {
                            return;
                        }
                        let ui = &mut app.l10n_qa_ui;
                        if ui.dock_selection == previous
                            && ui.owner.as_ref().is_some_and(|current| current.ptr_eq(&owner))
                            && ui.run.as_ref().filter(|run| run.id == run_id)
                                .and_then(|run| next.items(run))
                                == Some((expected.0.as_str(), expected.1.as_str(), expected.2.as_str()))
                        {
                            ui.dock_selection = Some(next);
                            ui.dock_canvas_index = 0;
                            cx.notify();
                        }
                    },
                )));
            }
            panel = panel.child(row).child(div().text_xs().min_w_0().child(value.to_owned()));
        }
        let issues: Vec<_> = run.issues.iter().filter(|issue|
            issue.screen == screen && issue.locale == locale && issue.resolution == resolution
        ).collect();
        let root = &owner.paths.root;
        let source = capture_path(root, run, screen, &run.source_locale, resolution);
        let localized = capture_path(root, run, screen, locale, resolution);
        let layouts: Vec<_> = run.canvas_text_layouts.iter().filter(|layout| {
            localized.is_some() && run.mode == Mode::Unity
                && layout.screen == screen && layout.locale == locale && layout.resolution == resolution
        }).collect();
        let index = ui.dock_canvas_index;
        let layout = layouts.get(index);
        panel = panel.child(capture_pane(format!("Source · {}", run.source_locale), source, resolution, &[], None).w_full());
        if let Some(layout) = layout {
            let mut controls = div().flex().flex_wrap().items_center().gap_1()
                .child(chip(format!("Canvas text {} of {}", index + 1, layouts.len()), ACCENT));
            for (label, step) in [("Previous text", -1), ("Next text", 1)] {
                let Some(next) = index.checked_add_signed(step).filter(|next| *next < layouts.len()) else {
                    continue;
                };
                let item_scope = scope.clone();
                let owner = owner_ref.clone();
                let run_id = run.id.clone();
                let id = SharedString::from(format!("dock-l10n-qa-canvas-{step}"));
                controls = controls.child(button(id, label, ACCENT).on_click(cx.listener(move |app, _, w, cx| {
                    if !item_scope.current(app, w, cx) {
                        return;
                    }
                    let ui = &mut app.l10n_qa_ui;
                    if ui.dock_canvas_index == index && ui.dock_selection == previous
                        && ui.owner.as_ref().is_some_and(|current| current.ptr_eq(&owner))
                        && ui.run.as_ref().is_some_and(|current| current.id == run_id)
                    {
                        ui.dock_canvas_index = next;
                        cx.notify();
                    }
                })));
            }
            let font = if layout.font.is_empty() { "Font unavailable" } else { &layout.font };
            let unit = if layout.rendered_lines == 1 { "line" } else { "lines" };
            panel = panel.child(div().flex().flex_col().gap_1().text_xs()
                .child(controls)
                .child(layout.element.clone())
                .child(format!("{font} · {} rendered {unit}", layout.rendered_lines))
                .child(div().text_color(rgb(MUTED)).child("Check the capture and findings for clipped text.")));
        } else if selected_screen.kind == ScreenKind::Scene {
            panel = panel.child(div().text_xs().text_color(rgb(MUTED))
                .child("No Canvas font or line measurements for this capture."));
        }
        panel.child(capture_pane(format!("{locale} · {} findings", issues.len()),
            localized, resolution, &issues, layout.map(|layout| layout.rect)).w_full())
    }

    fn refresh_l10n_qa(&mut self, force: bool) {
        let studio = self.backend.studio();
        let ui = &mut self.l10n_qa_ui;
        let changed = match (ui.owner.as_ref(), studio.as_ref()) {
            (Some(owner), Some(studio)) => !owner.ptr_eq(&Arc::downgrade(studio)),
            (None, None) => false,
            _ => true,
        };
        if changed {
            *ui = L10nQaUi { owner: studio.as_ref().map(Arc::downgrade), ..Default::default() };
        }
        let now = studio_core::db::now_ms();
        if !force && now - ui.loaded_ms < 4000 {
            return;
        }
        ui.loaded_ms = now;
        let run = studio.and_then(|studio| studio.l10n_qa_latest());
        if ui.run.as_ref().map(|run| &run.id) != run.as_ref().map(|run| &run.id) {
            ui.sel = None;
            ui.resolution = None;
            ui.picked.clear();
            ui.dock_selection = None;
            ui.dock_canvas_index = 0;
        }
        ui.run = run;
    }

    fn start_l10n_qa(&mut self, offline: bool, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if l10n_qa_running() {
            return;
        }
        let req = RunRequest { pseudo: self.l10n_qa_ui.pseudo, offline, ..Default::default() };
        let owner = Arc::downgrade(&s);
        let preview = (!offline).then(|| self.editor.capture_preview_origin(&s.paths.root)).flatten();
        self.run_bg("l10n-qa", s.l10n_qa_run(req), cx, move |app, run: QaRun| {
            if !app.backend.studio().is_some_and(|studio| owner.ptr_eq(&Arc::downgrade(&studio))) {
                return;
            }
            app.l10n_qa_ui.sel = None;
            app.l10n_qa_ui.resolution = None;
            app.l10n_qa_ui.picked.clear();
            app.l10n_qa_ui.dock_selection = None;
            app.l10n_qa_ui.dock_canvas_index = 0;
            // A successful Editor capture completes after returning to Edit Mode.
            // Reattach the preview through the usual read-only handshake once.
            if let Some(origin) = preview.filter(|_| run.mode == Mode::Unity) {
                app.editor.recover_after_capture(origin);
            }
            app.l10n_qa_ui.run = Some(run);
        });
    }

    fn l10n_qa_act_picked(
        &mut self,
        run_id: &str,
        picked: &BTreeSet<String>,
        action: QaAction,
        cx: &mut Context<Self>,
    ) {
        let Some(studio) = self.backend.studio() else { return };
        let owner = Arc::downgrade(&studio);
        let ui = &self.l10n_qa_ui;
        if picked.is_empty() || &ui.picked != picked
            || !ui.owner.as_ref().is_some_and(|current| current.ptr_eq(&owner))
            || !ui.run.as_ref().is_some_and(|run| run.id == run_id)
        {
            return;
        }
        let ids: Vec<String> = picked.iter().cloned().collect();
        let run_id = run_id.to_owned();
        let acted_on = run_id.clone();
        self.l10n_qa_ui.last = Some(format!("{} …", action.label()));
        self.l10n_qa_ui.picked.clear();
        self.run_bg("l10n-qa", async move { studio.l10n_qa_act(&run_id, &ids, action).await }, cx,
            move |app, msg: String| {
                let ui = &mut app.l10n_qa_ui;
                if ui.owner.as_ref().is_some_and(|current| current.ptr_eq(&owner))
                    && ui.run.as_ref().is_some_and(|run| run.id == acted_on)
                {
                    ui.last = Some(msg);
                }
                if app.backend.studio().is_some_and(|studio| owner.ptr_eq(&Arc::downgrade(&studio))) {
                    app.l10n_ui_reload();
                }
            });
    }

    fn l10n_ui_reload(&mut self) {
        // the translation review list above picks up shortened proposals on its next refresh
        self.l10n_qa_ui.loaded_ms = 0;
    }

    pub(super) fn l10n_qa_section(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_l10n_qa(false);
        let ui = &self.l10n_qa_ui;
        let running = l10n_qa_running();
        let online = self.backend.studio().map(|s| studio_core::unity::UnityBridge::new(&s.paths.root, None).is_online()).unwrap_or(false);
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        let mut out = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(self.nav.sections.heading("Visual QA", "Localization QA (every screen × locale)"))
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Compare each locale with the source for clipped text, missing glyphs and right-to-left layout. Unity captures use Play Mode and project fonts. Offline checks estimate fit.",
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap_1()
                    .child(primary("l10nqa-run", if running { "Checking…".to_string() } else if online { "Run in Unity".into() } else { "Run (offline estimate)".into() }, if running { MUTED } else { OK }).on_click(cx.listener(|this, _, _, cx| {
                        this.start_l10n_qa(false, cx);
                        cx.notify();
                    })))
                    .when(online, |d| {
                        d.child(button("l10nqa-off", "Offline estimate", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.start_l10n_qa(true, cx);
                            cx.notify();
                        })))
                    })
                    .child(button("l10nqa-pseudo", format!("{} include {} pseudo-locale", if ui.pseudo { "●" } else { "○" }, l10n_qa_pseudo()), if ui.pseudo { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        this.l10n_qa_ui.pseudo = !this.l10n_qa_ui.pseudo;
                        cx.notify();
                    })))
                    .child(button("l10nqa-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_l10n_qa(true);
                        cx.notify();
                    })))
                    .when_some(ui.last.clone(), |d, m| d.child(div().text_xs().text_color(rgb(MUTED)).child(m))),
            );
        let Some(run) = ui.run.clone() else {
            return out.child(div().text_xs().text_color(rgb(MUTED)).child("No run yet. Tip: turn on the pseudo-locale to catch tight layouts before anything is translated."));
        };
        let s = l10n_qa::summarize(&run);
        out = out.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(chip(format!("{} error(s)", s.errors), if s.errors > 0 { ERR } else { OK }))
                .child(chip(format!("{} warning(s)", s.warnings), if s.warnings > 0 { WARN } else { MUTED }))
                .child(chip(match run.mode {
                    Mode::Unity => "captured in Unity",
                    Mode::Offline => "offline estimate",
                }, MUTED))
                .child(chip(format!("{} · {}", run.id, run.resolutions.join(" / ")), MUTED))
                .children(s.worst_locales.iter().take(4).map(|(l, n)| chip(format!("{l}: {n}"), ERR)))
                .children(run.untranslated.iter().take(4).map(|(l, n)| chip(format!("{l}: {n} untranslated"), WARN))),
        );
        for w in run.warnings.iter().take(4) {
            out = out.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {w}")));
        }

        // grid: screens (rows) × locales (columns)
        let mut grid = div().flex().flex_col().gap_1().p_1().rounded_md().bg(rgb(PANEL2));
        grid = grid.child(
            div()
                .flex()
                .gap_1()
                .child(div().w(px(170.)).text_xs().text_color(rgb(MUTED)).child("screen"))
                .children(run.locales.iter().map(|l| div().w(px(78.)).text_xs().text_color(rgb(MUTED)).child(l.clone()))),
        );
        for (si, sc) in run.screens.iter().enumerate() {
            let resolutions = review_resolutions(&run, sc);
            let repeated_title = run.screens.iter().any(|other| other.title == sc.title && other.path != sc.path);
            let mut row = div().flex().gap_1().items_center().child(
                div().w(px(170.)).text_xs().text_color(rgb(TEXT))
                    .when(!repeated_title, |label| label.truncate())
                    .child(if repeated_title { sc.path.clone() } else { sc.title.clone() }),
            );
            for (li, l) in run.locales.iter().enumerate() {
                let c = s.cells.get(&sc.path).and_then(|r| r.get(l)).cloned().unwrap_or_default();
                let selected = ui.sel.as_ref().is_some_and(|(p, x)| p == &sc.path && x == l);
                let (label, color) = if c.errors > 0 {
                    (format!("✖ {}", c.errors + c.warnings), ERR)
                } else if c.warnings > 0 {
                    (format!("⚠ {}", c.warnings), WARN)
                } else if !resolutions.is_empty() && resolutions.iter().all(|res| {
                    l10n_qa::shot_for(&run, &sc.path, l, Some(res)).is_some()
                }) {
                    ("No findings".into(), OK)
                } else {
                    ("Incomplete".into(), MUTED)
                };
                let (p, lc) = (sc.path.clone(), l.clone());
                row = row.child(
                    div()
                        .id(("l10nqa-cell", (si * 1000 + li) as u64))
                        .w(px(78.))
                        .px_1()
                        .rounded_sm()
                        .cursor_pointer()
                        .when(selected, |d| d.bg(rgb(BORDER)))
                        .hover(|d| d.bg(rgb(BORDER)))
                        .text_xs()
                        .text_color(rgb(color))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.l10n_qa_ui.sel = Some((p.clone(), lc.clone()));
                            this.l10n_qa_ui.picked.clear();
                            cx.notify();
                        })),
                );
            }
            grid = grid.child(row);
        }
        out = out.child(grid);

        // detail for the selected cell
        let Some((screen, locale)) = ui.sel.clone() else {
            return out.child(div().text_xs().text_color(rgb(MUTED)).child("Click a cell to compare the source and the locale and act on its issues."));
        };
        let Some(screen_record) = run.screens.iter().find(|record| record.path == screen) else {
            return out.child(div().text_xs().text_color(rgb(MUTED)).child("Select a screen from the current run."));
        };
        let resolutions = review_resolutions(&run, screen_record);
        let Some(res) = ui.resolution.as_deref().filter(|res| resolutions.contains(res))
            .or_else(|| resolutions.first().copied())
        else {
            return out.child(div().text_xs().text_color(rgb(MUTED)).child("No resolutions recorded for this run."));
        };
        let issues: Vec<&Issue> = run.issues.iter()
            .filter(|i| i.screen == screen && i.locale == locale && i.resolution == res)
            .collect();
        if screen_record.kind == ScreenKind::Scene {
            out = out.child(div().text_xs().text_color(rgb(MUTED))
                .child("Scene captures use the Unity Game view size."));
        }
        out = out.child(div().flex().flex_wrap().gap_1()
            .children(resolutions.into_iter().enumerate().map(|(index, candidate)| {
                let selected = candidate == res;
                let candidate = candidate.to_owned();
                button(("l10nqa-resolution", index as u64), candidate.clone(), if selected { MUTED } else { ACCENT })
                    .when(!selected, |button| button.on_click(cx.listener(move |app, _, _, cx| {
                        app.l10n_qa_ui.resolution = Some(candidate.clone());
                        app.l10n_qa_ui.picked.clear();
                        cx.notify();
                    })))
            })));
        out = out.child(div().text_xs().text_color(rgb(MUTED)).child(screen.clone()));
        let shot = |locale: &str| capture_path(root.as_ref()?, &run, &screen, locale, res);
        let source = shot(&run.source_locale);
        let localized = shot(&locale);
        let has_localized = localized.is_some();
        let title = Path::new(&screen).file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default();
        out = out.child(div().flex().gap_2()
            .child(capture_pane(format!("{title} · source ({})", run.source_locale), source, res, &[], None).flex_1())
            .child(capture_pane(format!("{locale} · {res} · {} issue(s)", issues.len()), localized, res, &issues, None).flex_1()));
        if issues.is_empty() {
            let (message, color) = if has_localized {
                ("No findings at this resolution.", OK)
            } else {
                ("No findings recorded. The locale capture is unavailable.", MUTED)
            };
            return out.child(div().text_xs().text_color(rgb(color)).child(message));
        }
        let picked: Vec<&Issue> = issues.iter().copied().filter(|i| ui.picked.contains(&i.id)).collect();
        let actions = common_actions(&picked);
        let all_ids: Vec<String> = issues.iter().map(|i| i.id.clone()).collect();
        out = out.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap_1()
                .child(button("l10nqa-all", if picked.len() == issues.len() { "Select none" } else { "Select all" }, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    if this.l10n_qa_ui.picked.len() == all_ids.len() {
                        this.l10n_qa_ui.picked.clear();
                    } else {
                        this.l10n_qa_ui.picked = all_ids.iter().cloned().collect();
                    }
                    cx.notify();
                })))
                .children([QaAction::Shorten, QaAction::Widen, QaAction::FontFallback].into_iter().enumerate().map(|(ix, a)| {
                    let on = actions.contains(&a);
                    let run_id = run.id.clone();
                    let chosen = ui.picked.clone();
                    button(("l10nqa-act", ix as u64), a.label(), if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                        if on {
                            this.l10n_qa_act_picked(&run_id, &chosen, a, cx);
                        }
                        cx.notify();
                    }))
                }))
                .child(div().text_xs().text_color(rgb(MUTED)).child(SharedString::from(match actions.as_slice() {
                    [] => "pick issues to act on them".to_string(),
                    _ => "Shorten → the translator agent proposes shorter text in the review queue above · Widen / Font → a quick task you review and apply".into(),
                }))),
        );
        for i in issues.iter().take(120) {
            let id = i.id.clone();
            let on = ui.picked.contains(&i.id);
            out = out.child(
                div()
                    .id(SharedString::from(format!("l10nqa-i-{}", i.id)))
                    .flex()
                    .gap_2()
                    .items_start()
                    .px_1()
                    .rounded_sm()
                    .cursor_pointer()
                    .hover(|d| d.bg(rgb(PANEL2)))
                    .child(div().text_xs().text_color(rgb(if on { ACCENT } else { MUTED })).child(if on { "☑" } else { "☐" }))
                    .child(chip(i.kind.label(), kind_color(i.kind)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_xs().text_color(rgb(TEXT)).when(!on, |d| d.truncate()).child(format!("{} · “{}”", i.element, i.text)))
                            .child(div().text_xs().text_color(rgb(if i.severity == Severity::Error { ERR } else { MUTED })).child(i.detail.clone()))
                            .when_some(i.source_text.clone(), |d, src| d.child(div().text_xs().text_color(rgb(MUTED)).when(!on, |d| d.truncate()).child(format!("Source · {src}")))),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.l10n_qa_ui.picked.remove(&id) {
                            this.l10n_qa_ui.picked.insert(id.clone());
                        }
                        cx.notify();
                    })),
            );
        }
        out
    }
}

fn l10n_qa_pseudo() -> &'static str {
    studio_core::engine::l10n_qa::PSEUDO
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dock_defaults_to_an_exact_non_source_capture() {
        let mut run: QaRun = serde_json::from_value(serde_json::json!({
            "id": "fixture", "startedMs": 1, "finishedMs": 2, "mode": "unity",
            "sourceLocale": "en", "locales": ["en", "fr"], "resolutions": ["640x360", "360x240"],
            "screens": [], "shots": [], "issues": [], "warnings": []
        })).unwrap();
        let pick = CaptureSelection::initial(&run);
        assert!(pick.items(&run).is_none());
        for path in ["Assets/UI/Pier/Hud.uxml", "Assets/UI/Market/Hud.uxml"] {
            run.screens.push(serde_json::from_value(serde_json::json!({
                "path": path, "title": "Hud", "kind": "uxml",
            })).unwrap());
        }
        assert_eq!(pick.items(&run), Some(("Assets/UI/Pier/Hud.uxml", "fr", "640x360")));
        assert_eq!(
            CaptureSelection { screen: 1, resolution: 1, ..pick }.items(&run),
            Some(("Assets/UI/Market/Hud.uxml", "fr", "360x240")),
        );
        assert!(CaptureSelection { resolution: 2, ..pick }.items(&run).is_none());
    }

    #[test]
    fn mixed_report_uses_the_scene_capture_size_when_switching_screens() {
        let run: QaRun = serde_json::from_value(serde_json::json!({
            "id": "fixture", "startedMs": 1, "finishedMs": 2, "mode": "unity",
            "sourceLocale": "en", "locales": ["en", "fr"], "resolutions": ["640x360", "360x240"],
            "screens": [
                {"path": "Assets/Hud.uxml", "title": "Toolkit", "kind": "uxml"},
                {"path": "Assets/Hud.unity", "title": "Canvas", "kind": "scene"}
            ],
            "shots": [
                {"screen": "Assets/Hud.unity", "locale": "en", "resolution": "1212x578", "png": "en.png"},
                {"screen": "Assets/Hud.unity", "locale": "fr", "resolution": "1212x578", "png": "fr.png"}
            ],
            "issues": [], "warnings": []
        })).unwrap();
        let toolkit = CaptureSelection { resolution: 1, ..CaptureSelection::initial(&run) };
        let canvas = CaptureAxis::Screen.select(&run, toolkit, 1);
        assert_eq!(canvas.items(&run), Some(("Assets/Hud.unity", "fr", "1212x578")));
        assert_eq!(review_resolutions(&run, &run.screens[1]), vec!["1212x578"]);
        let toolkit = CaptureAxis::Screen.select(&run, canvas, 0);
        assert_eq!(toolkit.items(&run), Some(("Assets/Hud.uxml", "fr", "640x360")));
    }

    fn issue(kind: IssueKind) -> Issue {
        Issue {
            id: format!("{kind:?}"),
            kind,
            severity: Severity::Error,
            screen: "s".into(),
            locale: "de".into(),
            resolution: "1920x1080".into(),
            element: "e".into(),
            text: "t".into(),
            source_text: None,
            detail: String::new(),
            over_px: [0.0; 2],
            missing: vec![],
            rect: [960.0, 540.0, 192.0, 54.0],
        }
    }

    #[test]
    fn overlay_scales_to_the_display_width() {
        let b = overlay_box([960.0, 540.0, 192.0, 54.0], "1920x1080").unwrap();
        assert_eq!(b, [210.0, 118.125, 42.0, 11.8125]);
        assert_eq!(overlay_box([0.0, 0.0, 1.0, 1.0], "3840x2160").unwrap()[2], 2.0, "tiny boxes stay visible");
        assert!(overlay_box([0.0, 0.0, 0.0, 0.0], "1920x1080").is_none(), "offline issues have no box");
    }

    #[test]
    fn actions_offered_for_the_picked_issues() {
        let (o, g) = (issue(IssueKind::Overflow), issue(IssueKind::MissingGlyphs));
        assert_eq!(common_actions(&[&o]), vec![QaAction::Shorten, QaAction::Widen]);
        assert_eq!(common_actions(&[&g]), vec![QaAction::FontFallback]);
        assert_eq!(common_actions(&[&o, &g]), vec![QaAction::Shorten, QaAction::Widen, QaAction::FontFallback]);
        assert!(common_actions(&[]).is_empty());
    }

    #[test]
    fn capture_comparison_requires_the_exact_resolution_and_run_directory() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let mut run: QaRun = serde_json::from_value(serde_json::json!({
            "id": "fixture", "startedMs": 1, "finishedMs": 2, "mode": "unity",
            "sourceLocale": "en", "locales": ["en", "de"],
            "resolutions": ["1920x1080", "2560x1080"],
            "screens": [], "shots": [], "issues": [], "warnings": []
        })).unwrap();
        let png = PathBuf::from(l10n_qa::shots_rel(&run.id)).join("capture.png");
        std::fs::create_dir_all(root.join(png.parent().unwrap())).unwrap();
        std::fs::write(root.join(&png), b"fixture").unwrap();
        run.shots.push(l10n_qa::Shot {
            screen: "menu".into(), locale: "de".into(), resolution: "1920x1080".into(),
            png: png.to_string_lossy().into_owned(),
        });
        assert_eq!(capture_path(&root, &run, "menu", "de", "1920x1080"), Some(root.join(&png)));
        assert!(capture_path(&root, &run, "menu", "de", "2560x1080").is_none());
        assert!(capture_path(&root, &run, "menu", "en", "1920x1080").is_none());
        let mut other = run.shots[0].clone();
        other.screen = "elsewhere/menu".into();
        other.png = other.png.to_ascii_uppercase();
        run.shots.push(other);
        assert!(capture_path(&root, &run, "menu", "de", "1920x1080").is_none());
        run.shots.pop();
        assert_eq!(capture_path(&root, &run, "menu", "de", "1920x1080"), Some(root.join(&png)));
        std::fs::remove_file(root.join(&png)).unwrap();
        assert!(capture_path(&root, &run, "menu", "de", "1920x1080").is_none());
        run.shots[0].png = "unrelated.png".into();
        std::fs::write(root.join("unrelated.png"), b"fixture").unwrap();
        assert!(capture_path(&root, &run, "menu", "de", "1920x1080").is_none());
    }
}
