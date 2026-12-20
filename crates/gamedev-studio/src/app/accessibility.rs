//! Accessibility panel: audit the open project (static checks always; uGUI/TextMeshPro
//! colours, a Game view screenshot and an optional Play Mode flash test when the Unity
//! Editor has the project open), preview the screenshot under four colour-vision
//! deficiencies, and write `Docs/ACCESSIBILITY.md` on request.

use super::{editor::PreviewScope, StudioApp, Tab};
use crate::widgets::{button, chip, primary, theme::*};
use anyhow::{Context as _, Result};
use gpui::{div, img, prelude::*, px, rgb, Context, Div, ObjectFit, PathPromptOptions, RenderImage, SharedString};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;
use studio_core::engine::Studio;
use studio_core::unity::{CallOptions, UnityBridge};
use studio_media::a11y::Cvd;
use studio_media::a11y_audit::{AuditReport, Severity};

#[derive(Default)]
pub struct A11yUi {
    project: Option<(Weak<Studio>, u64)>,
    simulation: usize,
    pub running: bool,
    pub flash_test: bool,
    pub show_info: bool,
    /// Screenshot chosen by the user (otherwise a fresh Game view capture when Unity is open).
    pub screenshot: Option<PathBuf>,
    pub outcome: Option<Arc<AuditOutcome>>,
    pub error: Option<String>,
    pub written: Option<String>,
}

impl A11yUi {
    fn owns_project(&self, studio: &Arc<Studio>, generation: u64) -> bool {
        self.project.as_ref().is_some_and(|(project, opened)| {
            *opened == generation && project.ptr_eq(&Arc::downgrade(studio))
        })
    }
}

pub struct AuditOutcome {
    pub report: AuditReport,
    cvd: Option<VisionComparison>,
    pub notes: Vec<String>,
    pub live: bool,
}

struct VisionComparison {
    image_source: String,
    original: Arc<RenderImage>,
    simulations: [Arc<RenderImage>; 4],
}

fn read_screenshot(path: &Path) -> Result<image::RgbaImage> {
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(8192);
    limits.max_image_height = Some(8192);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    Ok(reader.decode().with_context(|| "Decode accessibility screenshot")?.into_rgba8())
}

fn vision_comparison(img: &image::RgbaImage, image_source: String) -> VisionComparison {
    let small = if img.width() > 720 || img.height() > 720 {
        let longest = img.width().max(img.height()) as u64;
        let fit = |side: u32| (u64::from(side) * 720 / longest).max(1) as u32;
        let (w, h) = (fit(img.width()), fit(img.height()));
        image::imageops::resize(img, w, h, image::imageops::FilterType::Triangle)
    } else {
        img.clone()
    };
    let simulations = Cvd::ALL.map(|cvd| {
        super::lighting::to_render_image(studio_media::a11y::simulate_image(&small, cvd))
    });
    VisionComparison { image_source, original: super::lighting::to_render_image(small), simulations }
}

/// Run the audit against the main project. Live checks only use an Editor that already has
/// the project open (never batch mode: these checks need a rendered Game view).
pub async fn run_audit(project: PathBuf, editor: Option<PathBuf>, screenshot: Option<PathBuf>, flash_test: bool) -> Result<AuditOutcome> {
    let bridge = UnityBridge::new(&project, editor);
    let opts = |secs| CallOptions { timeout: Duration::from_secs(secs), role: "studio".into(), allow_batch: false };
    let live = bridge.is_online();
    let mut notes = vec![];
    if !live {
        notes.push("Unity is closed. Live uGUI/TextMeshPro, camera capture and flash checks were skipped.".to_string());
    }
    let mut ui_dump: Option<Value> = None;
    let mut image_source = screenshot.as_ref().and_then(|p| p.file_name())
        .map_or_else(|| "Selected screenshot".into(), |name| name.to_string_lossy().into_owned());
    let mut shot = screenshot;
    let mut frames: Option<(PathBuf, f32)> = None;
    if live {
        match bridge.call_live("ui_colors_dump", json!({}), &opts(60)).await.and_then(|r| r.into_result()) {
            Ok(v) => ui_dump = Some(v),
            Err(e) => notes.push(format!("ui_colors_dump: {e:#} (update the bridge package from Setup if it is older than 0.6.0)")),
        }
        let playing = bridge.heartbeat().is_some_and(|h| h.is_playing);
        if shot.is_none() {
            image_source = if playing { "Attached Unity Game view" } else { "Attached Unity camera" }.into();
            let args = if playing { json!({"view": "game"}) } else { json!({"view": "camera", "width": 1920, "height": 1080}) };
            match bridge.call_live("screenshot", args, &opts(60)).await.and_then(|r| r.into_result()) {
                Ok(v) => shot = v.get("path").and_then(Value::as_str).map(PathBuf::from),
                Err(e) => notes.push(format!("screenshot: {e:#}")),
            }
            if !playing {
                notes.push("Edit Mode: the screenshot is the main camera only — press Play first to include runtime UI.".into());
            }
        }
        if flash_test {
            let fps = 15u32;
            match bridge.call_live("capture_frames", json!({"count": 45, "fps": fps}), &opts(300)).await.and_then(|r| r.into_result()) {
                Ok(v) => frames = v.get("outDir").and_then(Value::as_str).map(|d| (PathBuf::from(d), fps as f32)),
                Err(e) => notes.push(format!("flash test: {e:#}")),
            }
        }
    }
    tokio::task::spawn_blocking(move || {
        let img = match &shot {
            Some(p) => Some(read_screenshot(p)?),
            None => None,
        };
        let flash = match &frames {
            Some((d, fps)) => Some(studio_media::a11y::analyse_flashes(&studio_media::a11y_audit::load_frames(d, 1200)?, *fps)),
            None => None,
        };
        let inputs = studio_media::a11y_audit::LiveInputs { ui_dump: ui_dump.as_ref(), screenshot: img.as_ref(), flash };
        let report = studio_media::a11y_audit::audit(&project, &Default::default(), &inputs)?;
        let cvd = img.as_ref().map(|image| vision_comparison(image, image_source));
        Ok(AuditOutcome { report, cvd, notes, live })
    })
    .await?
}

/// Write `Docs/ACCESSIBILITY.md` and `Docs/QA/accessibility.json` in the project.
pub fn write_report(project: &Path, report: &AuditReport) -> Result<PathBuf> {
    let name = project.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Game".into());
    let date = super::store_kit::local_date();
    let md = project.join("Docs").join("ACCESSIBILITY.md");
    std::fs::create_dir_all(md.parent().unwrap())?;
    std::fs::write(&md, studio_media::a11y_audit::to_markdown(report, &name, &date))?;
    let js = project.join("Docs").join("QA").join("accessibility.json");
    std::fs::create_dir_all(js.parent().unwrap())?;
    std::fs::write(&js, serde_json::to_string_pretty(report)?)?;
    Ok(md)
}

fn sev_color(s: Severity) -> u32 {
    match s {
        Severity::Error => ERR,
        Severity::Warning => WARN,
        Severity::Info => MUTED,
    }
}

impl StudioApp {
    fn a11y_sync_project(&mut self, studio: &Arc<Studio>) {
        let generation = self.backend.project_generation();
        if !self.a11y.owns_project(studio, generation) {
            self.a11y = A11yUi { project: Some((Arc::downgrade(studio), generation)), ..Default::default() };
        }
    }

    fn a11y_project_current(&self) -> bool {
        self.backend.studio().is_some_and(|studio| self.a11y.owns_project(&studio, self.backend.project_generation()))
    }

    pub(in crate::app) fn accessibility_dock_preview(&self, scope: &PreviewScope, cx: &mut Context<Self>) -> Div {
        let panel = div().flex().flex_col().gap_2().text_xs();
        if !self.a11y_project_current() {
            return panel.text_color(rgb(MUTED)).child("Open Accessibility to audit this project.");
        }
        let Some(outcome) = &self.a11y.outcome else {
            return panel.text_color(rgb(MUTED)).child(if self.a11y.running {
                "Audit in progress…"
            } else if self.a11y.error.is_some() {
                "Audit failed. Open Accessibility for details."
            } else {
                "Run an audit in Accessibility to see its results here."
            });
        };
        let counts = &outcome.report.counts;
        let panel = panel
            .child(div().text_color(rgb(TEXT)).child(if outcome.live { "Audit with Unity attached" } else { "Static audit results" }))
            .child(div().flex().flex_wrap().gap_1()
                .child(chip(format!("{} errors", counts.errors), if counts.errors > 0 { ERR } else { OK }))
                .child(chip(format!("{} warnings", counts.warnings), if counts.warnings > 0 { WARN } else { OK }))
                .child(chip(format!("{} notes", counts.info), MUTED)));
        if outcome.cvd.is_some() {
            panel.child(self.a11y_vision_preview(outcome, Some(scope), cx))
        } else {
            panel.child(div().text_color(rgb(MUTED)).child("This audit has no screenshot. Choose one in Accessibility to compare color vision."))
        }
    }

    fn a11y_vision_preview(&self, outcome: &Arc<AuditOutcome>, scope: Option<&PreviewScope>, cx: &mut Context<Self>) -> Div {
        let panel = div().flex().flex_col().gap_1();
        let Some(vision) = &outcome.cvd else { return panel };
        let selection = self.a11y.simulation;
        let height = if scope.is_some() { 126. } else { 180. };
        let comparison = |label: &str, image: &Arc<RenderImage>| {
            div().flex_1().min_w_0().flex().flex_col().gap_1().bg(rgb(PANEL2)).p_2().rounded_md()
                .child(div().text_xs().text_color(rgb(TEXT)).truncate().child(label.to_owned()))
                .child(img(image.clone()).w_full().h(px(height)).object_fit(ObjectFit::Contain))
        };
        let option_id = if scope.is_some() { "a11y-dock-cvd" } else { "a11y-cvd" };
        let choices = div().flex().flex_wrap().gap_1().children(Cvd::ALL.into_iter().enumerate().map(|(i, cvd)| {
            let scope = scope.cloned();
            let shown = Arc::downgrade(outcome);
            button((option_id, i as u64), cvd.label(), if i == selection { ACCENT } else { MUTED })
                .on_click(cx.listener(move |this, _, w, cx| {
                    let visible = scope.as_ref().map_or(this.tab == Tab::Accessibility, |scope| scope.current(this, w, cx));
                    if visible && this.a11y_project_current()
                        && this.a11y.outcome.as_ref().is_some_and(|current| shown.ptr_eq(&Arc::downgrade(current)))
                    {
                        this.a11y.simulation = i;
                        cx.notify();
                    }
                }))
        }));
        panel
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} · Machado simulation at full severity", vision.image_source)))
            .child(choices)
            .child(div().flex().gap_2()
                .child(comparison("Original", &vision.original))
                .child(comparison(Cvd::ALL[selection].label(), &vision.simulations[selection])))
    }

    fn start_a11y_audit(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.a11y_sync_project(&s);
        if self.a11y.running {
            return;
        }
        let generation = self.backend.project_generation();
        self.a11y.running = true;
        self.a11y.outcome = None;
        self.a11y.error = None;
        self.a11y.written = None;
        let (project, editor) = (s.paths.root.clone(), s.config().unity.editor_path.clone());
        let (shot, flash) = (self.a11y.screenshot.clone(), self.a11y.flash_test);
        let h = self.backend.rt.spawn(run_audit(project, editor, shot, flash));
        cx.spawn(async move |this, cx| {
            let r = h.await.map_err(|e| anyhow::anyhow!("worker failed: {e}")).and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                if app.backend.project_generation() != generation || !app.a11y_project_current() {
                    return;
                }
                app.a11y.running = false;
                match r {
                    Ok(o) => app.a11y.outcome = Some(Arc::new(o)),
                    Err(e) => app.a11y.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn pick_a11y_screenshot(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.a11y_sync_project(&s);
        if self.a11y.running {
            return;
        }
        let generation = self.backend.project_generation();
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Select a screenshot (PNG/JPG)".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    let _ = this.update(cx, |app, cx| {
                        if app.backend.project_generation() != generation || !app.a11y_project_current() {
                            return;
                        }
                        if app.a11y.running {
                            return;
                        }
                        app.a11y.screenshot = Some(p);
                        app.a11y.outcome = None;
                        app.a11y.written = None;
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub(super) fn accessibility_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        let Some(studio) = self.backend.studio() else {
            return div().text_xs().text_color(rgb(MUTED)).child("Open a Unity project to audit it.").into_any_element();
        };
        self.a11y_sync_project(&studio);
        let root = studio.paths.root.clone();
        let online = UnityBridge::new(&root, None).is_online();
        let ui = &self.a11y;
        let mut body = div().flex().flex_col().gap_2();
        body = body
            .child(desk.heading("Audit", "Audit"))
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "WCAG contrast and text size (UI Toolkit files; uGUI/TextMeshPro and real pixels when Unity is open), keyboard/mouse and gamepad bindings, \
                 hold-to-press actions, a rebinding screen, subtitles for voice clips, colour-vision collisions and flashing (≤ 3 per second). \
                 Automated checks catch a subset — also play with a controller only and with sound off.",
            ))
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .items_center()
                    .child(primary("a11y-run", if ui.running { "Auditing…" } else { "Run audit" }, ACCENT).on_click(cx.listener(|this, _, _, cx| this.start_a11y_audit(cx))))
                    .child(button("a11y-flash", if ui.flash_test { "☑ Flash test (3 s in Play Mode)" } else { "☐ Flash test (3 s in Play Mode)" }, if online { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                        if this.a11y.running {
                            return;
                        }
                        this.a11y.flash_test = !this.a11y.flash_test;
                        this.a11y.outcome = None;
                        this.a11y.written = None;
                        cx.notify();
                    })))
                    .child(button("a11y-shot", match &ui.screenshot { Some(p) => format!("Screenshot: {}", p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()), None => "Use a screenshot…".into() }, ACCENT).on_click(cx.listener(|this, _, _, cx| this.pick_a11y_screenshot(cx))))
                    .when(ui.screenshot.is_some(), |d| {
                        d.child(button("a11y-shot-clear", "✕", MUTED).on_click(cx.listener(|this, _, _, cx| {
                            if this.a11y.running {
                                return;
                            }
                            this.a11y.screenshot = None;
                            this.a11y.outcome = None;
                            this.a11y.written = None;
                            cx.notify();
                        })))
                    })
                    .child(chip(if online { "Unity open: live checks on" } else { "Unity closed: static checks only" }, if online { OK } else { MUTED })),
            );
        if let Some(e) = &ui.error {
            body = body.child(div().text_xs().text_color(rgb(ERR)).child(e.clone()));
        }
        let Some(o) = ui.outcome.clone() else {
            return body.into_any_element();
        };
        let shown = Arc::downgrade(&o);
        let r = &o.report;
        body = body.child(
            div()
                .flex()
                .gap_1()
                .items_center()
                .child(chip(format!("{} error(s)", r.counts.errors), if r.counts.errors > 0 { ERR } else { OK }))
                .child(chip(format!("{} warning(s)", r.counts.warnings), if r.counts.warnings > 0 { WARN } else { OK }))
                .child(chip(format!("{} note(s)", r.counts.info), MUTED))
                .child(button("a11y-write", "Write Docs/ACCESSIBILITY.md", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                    if !this.a11y_project_current() {
                        return;
                    }
                    let Some(o) = shown.upgrade().filter(|o| this.a11y.outcome.as_ref().is_some_and(|current| Arc::ptr_eq(o, current))) else { return };
                    this.a11y.written = Some(match write_report(&root, &o.report) {
                        Ok(p) => format!("wrote {}", p.display()),
                        Err(e) => format!("could not write the report: {e:#}"),
                    });
                    cx.notify();
                })))
                .child(button("a11y-info", if ui.show_info { "Hide notes" } else { "Show notes" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.a11y.show_info = !this.a11y.show_info;
                    cx.notify();
                }))),
        );
        if let Some(w) = &ui.written {
            body = body.child(div().text_xs().text_color(rgb(MUTED)).child(w.clone()));
        }
        for n in &o.notes {
            body = body.child(div().text_xs().text_color(rgb(WARN)).child(n.clone()));
        }
        // checks that ran / were skipped
        let mut checks = div().flex().flex_col().gap_0p5();
        for (k, v) in &r.checks {
            checks = checks.child(div().text_xs().text_color(rgb(TEXT)).child(format!("✓ {k}: {v}")));
        }
        for (k, v) in &r.skipped {
            checks = checks.child(div().text_xs().text_color(rgb(MUTED)).child(format!("– {k}: {v}")));
        }
        body = body.child(desk.heading("Checks", "Checks")).child(checks);

        if o.cvd.is_some() {
            body = body
                .child(desk.heading("Color vision", "Color vision comparison"))
                .child(self.a11y_vision_preview(&o, None, cx));
        }
        if let Some(fl) = &r.flash {
            body = body.child(desk.heading("Flashing", "FLASHING")).child(div().text_xs().text_color(rgb(if fl.fail { ERR } else { OK })).child(format!(
                "{} frames at {:.0} fps: peak {:.1} flashes/s {}",
                fl.frames,
                fl.fps,
                fl.max_flashes_per_sec,
                if fl.fail { "— FAILS the 3-per-second limit" } else { "— within limits" }
            )));
        }
        body = body.child(desk.heading("Findings", format!("FINDINGS ({})", r.findings.len())));
        for (i, f) in r.findings.iter().enumerate().filter(|(_, f)| ui.show_info || f.severity != Severity::Info).take(200) {
            body = body.child(
                div()
                    .id(SharedString::from(format!("a11y-f-{i}")))
                    .flex()
                    .flex_col()
                    .gap_0p5()
                    .p_1()
                    .rounded_md()
                    .bg(rgb(PANEL2))
                    .child(
                        div()
                            .flex()
                            .gap_1()
                            .items_center()
                            .child(chip(f.severity.label(), sev_color(f.severity)))
                            .child(chip(f.category, ACCENT))
                            .child(div().flex_1().min_w_0().text_xs().text_color(rgb(TEXT)).child(f.title.clone())),
                    )
                    .when_some(f.location.clone(), |d, l| d.child(div().font_family(MONO).text_xs().text_color(rgb(MUTED)).truncate().child(l)))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(f.detail.clone()))
                    .child(div().text_xs().text_color(rgb(OK)).child(format!("Fix: {}", f.fix))),
            );
        }
        if !o.live {
            body = body.child(div().text_xs().text_color(rgb(MUTED)).child("Open the project in Unity (and press Play) for uGUI/TextMeshPro, measured contrast and flash checks."));
        }
        body.into_any_element()
    }
}
