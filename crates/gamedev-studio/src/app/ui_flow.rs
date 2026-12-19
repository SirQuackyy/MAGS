//! UI flow tab: the game's screen graph (Design/ui/flow.toml) — add/connect/delete screens, a
//! per-screen inspector, a wireframe canvas (drag rectangles on a 32 × 18 grid, typed as button /
//! label / slider / …), findings (unreachable screens, dead ends, missing back, d-pad
//! reachability), "Sketch → wireframe" (the 2D/UI agent reads an image), and Build: UXML + USS +
//! controllers + router config through `studio_core::ui_flow::gen`, checked with the resolution
//! matrix; "Wire into Unity" runs the bridge's `ui_flow_build`. Agents have the same operations
//! as the `ui_flow` / `ui_screen_generate` tools.

mod focus_preview;
mod preview;

use super::graph_view::graph_view;
use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, Context, Entity, MouseButton, MouseMoveEvent, PathPromptOptions, SharedString};
use std::path::PathBuf;
use std::time::Duration;
use studio_core::events::Level;
use studio_core::narrative::graph::{Finding, Severity};
use studio_core::ui_flow::{self as uf, gen, Edge, Element, ElementKind, Flow, Screen, ScreenKind, Transition, GRID_H, GRID_W};
use studio_core::unity::{CallOptions, UnityBridge};

const CELL: f32 = 18.0;

pub struct UiFlowUi {
    pub flow: Option<Flow>,
    pub root: Option<PathBuf>,
    pub findings: Vec<Finding>,
    pub dirty: bool,
    pub screen: Option<String>,
    pub element: Option<usize>,
    pub tool: ElementKind,
    pub drag: Option<((u16, u16), (u16, u16))>,
    pub busy: Option<&'static str>,
    pub report: Option<String>,
    pub matrix: Vec<(String, bool, Vec<String>)>,
    preview: preview::Preview,
    focus_preview: focus_preview::FocusPreview,
    /// Elements before the last image proposal (one-step revert).
    pub before_proposal: Option<(String, Vec<Element>)>,
    pub new_screen: Entity<TextInput>,
    pub title: Entity<TextInput>,
    pub el_text: Entity<TextInput>,
    pub el_action: Entity<TextInput>,
    pub el_bind: Entity<TextInput>,
    pub edge_trigger: Entity<TextInput>,
    pub edge_to: Option<String>,
    /// Screen clicked in the graph (applied on the next render, where the inputs can be updated).
    pub pending_select: Option<String>,
}

impl UiFlowUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            flow: None,
            root: None,
            findings: vec![],
            dirty: false,
            screen: None,
            element: None,
            tool: ElementKind::Button,
            drag: None,
            busy: None,
            report: None,
            matrix: vec![],
            preview: preview::Preview::default(),
            focus_preview: focus_preview::FocusPreview::new(cx),
            before_proposal: None,
            new_screen: cx.new(|cx| TextInput::new(cx, "New screen name (e.g. Level Select)", false)),
            title: cx.new(|cx| TextInput::new(cx, "Screen title", false)),
            el_text: cx.new(|cx| TextInput::new(cx, "Text / label", false)),
            el_action: cx.new(|cx| TextInput::new(cx, "Button action: navigate:<screen> · open:<screen> · back · quit · event:<Name>", false)),
            el_bind: cx.new(|cx| TextInput::new(cx, "Value binding name (sliders, toggles, …)", false)),
            edge_trigger: cx.new(|cx| TextInput::new(cx, "Trigger: action:Pause · event:PlayerDied · timer:3", false)),
            edge_to: None,
            pending_select: None,
        }
    }

    fn recheck(&mut self) {
        self.findings = self.flow.as_ref().map(uf::check).unwrap_or_default();
    }

    fn selected_screen(&self) -> Option<&Screen> {
        self.flow.as_ref()?.screen(self.screen.as_deref()?)
    }

    fn screen_mut(&mut self) -> Option<&mut Screen> {
        let id = self.screen.clone()?;
        self.flow.as_mut()?.screen_mut(&id)
    }

    fn touch(&mut self) {
        self.dirty = true;
        self.focus_preview.reset();
        self.recheck();
    }
}

/// Normalised rect of a drag between two cells (inclusive).
pub fn drag_rect(a: (u16, u16), b: (u16, u16)) -> [u16; 4] {
    let (x0, x1) = (a.0.min(b.0), a.0.max(b.0));
    let (y0, y1) = (a.1.min(b.1), a.1.max(b.1));
    [x0, y0, (x1 - x0 + 1).max(1), (y1 - y0 + 1).max(1)]
}

/// A click without dragging drops the tool's default size at the cell (clamped to the grid).
pub fn place_rect(kind: ElementKind, a: (u16, u16), b: (u16, u16)) -> [u16; 4] {
    let r = drag_rect(a, b);
    if r[2] == 1 && r[3] == 1 {
        let (w, h) = kind.default_size();
        let (w, h) = (w.min(GRID_W), h.min(GRID_H));
        [a.0.min(GRID_W - w), a.1.min(GRID_H - h), w, h]
    } else {
        r
    }
}

fn kind_color(k: ElementKind) -> u32 {
    match k {
        ElementKind::Button => ACCENT,
        ElementKind::Title | ElementKind::Label | ElementKind::Text => TEXT,
        ElementKind::Panel => BORDER,
        ElementKind::Image => 0xcba6f7,
        _ => OK,
    }
}

fn sev_color(s: Severity) -> u32 {
    match s {
        Severity::Error => ERR,
        Severity::Warning => WARN,
        Severity::Info => MUTED,
    }
}

impl StudioApp {
    fn ui_flow_load(&mut self) {
        let Some(root) = self.backend.studio().map(|s| s.paths.root.clone()) else { return };
        if self.ui_flow.root.as_ref() == Some(&root) && (self.ui_flow.flow.is_some() || self.ui_flow.dirty) {
            return;
        }
        self.ui_flow.root = Some(root.clone());
        self.ui_flow.preview.clear();
        self.ui_flow.focus_preview.reset();
        match uf::load(&root) {
            Ok(f) => {
                self.ui_flow.screen = f.as_ref().map(|f| f.start.clone());
                self.ui_flow.flow = f;
                self.ui_flow.dirty = false;
            }
            Err(e) => self.backend.log(Level::Error, "ui-flow", format!("{e:#}")),
        }
        self.ui_flow.recheck();
    }

    fn ui_flow_save(&mut self) {
        let (Some(root), Some(flow)) = (self.ui_flow.root.clone(), self.ui_flow.flow.clone()) else { return };
        match uf::save(&root, &flow) {
            Ok(p) => {
                self.ui_flow.dirty = false;
                self.backend.log(Level::Info, "ui-flow", format!("saved {}", p.display()));
            }
            Err(e) => self.backend.log(Level::Error, "ui-flow", format!("{e:#}")),
        }
    }

    fn ui_flow_select_element(&mut self, idx: Option<usize>, cx: &mut Context<Self>) {
        self.ui_flow.element = idx;
        let el = idx.and_then(|i| self.ui_flow.screen.as_ref().and_then(|s| self.ui_flow.flow.as_ref()?.screen(s)?.elements.get(i).cloned()));
        let (t, a, b) = el.map(|e| (e.text, e.action.unwrap_or_default(), e.bind.unwrap_or_default())).unwrap_or_default();
        self.ui_flow.el_text.update(cx, |x, _| x.text = t);
        self.ui_flow.el_action.update(cx, |x, _| x.text = a);
        self.ui_flow.el_bind.update(cx, |x, _| x.text = b);
    }

    fn ui_flow_select_screen(&mut self, id: String, cx: &mut Context<Self>) {
        self.ui_flow.focus_preview.reset();
        let title = self.ui_flow.flow.as_ref().and_then(|f| f.screen(&id)).map(|s| s.title.clone()).unwrap_or_default();
        self.ui_flow.title.update(cx, |x, _| x.text = title);
        self.ui_flow.screen = Some(id);
        self.ui_flow_select_element(None, cx);
    }

    fn ui_flow_finish_drag(&mut self, cx: &mut Context<Self>) {
        let Some((a, b)) = self.ui_flow.drag.take() else { return };
        let tool = self.ui_flow.tool;
        let Some(screen) = self.ui_flow.screen_mut() else { return };
        let id = screen.next_element_id(tool);
        let mut e = Element::new(&id, tool, "", place_rect(tool, a, b));
        e.text = match tool {
            ElementKind::Button => "Button".into(),
            ElementKind::Title => screen.display_title().to_string(),
            ElementKind::Label | ElementKind::Text => "Text".into(),
            ElementKind::Toggle | ElementKind::Slider | ElementKind::Dropdown | ElementKind::Input => "Option".into(),
            _ => String::new(),
        };
        if tool.focusable() && !screen.elements.iter().any(|x| x.focus) {
            e.focus = true;
        }
        screen.elements.push(e);
        let idx = screen.elements.len() - 1;
        self.ui_flow.touch();
        self.ui_flow_select_element(Some(idx), cx);
    }

    fn ui_flow_build(&mut self, wire: bool, cx: &mut Context<Self>) {
        let (Some(root), Some(flow)) = (self.ui_flow.root.clone(), self.ui_flow.flow.clone()) else { return };
        if uf::has_errors(&self.ui_flow.findings) {
            self.backend.log(Level::Warn, "ui-flow", "fix the errors in the findings list first");
            return;
        }
        self.ui_flow_save();
        self.ui_flow.busy = Some(if wire { "building + wiring into Unity…" } else { "building screens…" });
        let editor = self.backend.config().unity.editor_path.clone();
        let fut = async move {
            let r2 = root.clone();
            let (report, matrix) = tokio::task::spawn_blocking(move || -> anyhow::Result<_> {
                let report = gen::build(&r2, &flow, None, &|_| true)?;
                let matrix: Vec<(String, bool, Vec<String>)> = report
                    .uxml
                    .iter()
                    .map(|rel| match studio_media::uxml::render_matrix(&r2.join(rel), &studio_media::uxml::MatrixOptions::default()) {
                        Ok(m) => (
                            rel.clone(),
                            m.pass,
                            m.per_resolution.iter().filter(|p| !p.pass).map(|p| format!("{}: {} overlap(s), {} offscreen, {} overflow(s)", p.name, p.overlaps.len(), p.offscreen.len(), p.text_overflow.len())).collect(),
                        ),
                        Err(e) => (rel.clone(), false, vec![format!("{e:#}")]),
                    })
                    .collect();
                Ok((report, matrix))
            })
            .await??;
            let mut scene = None;
            if wire {
                let bridge = UnityBridge::new(&root, editor);
                if !bridge.is_online() {
                    anyhow::bail!("Unity is not connected — open the project in the Editor, then Wire into Unity again (the files are written)");
                }
                let opts = CallOptions { timeout: Duration::from_secs(180), role: "studio".into(), allow_batch: false };
                let r = bridge.call("ui_flow_build", serde_json::json!({"config": gen::CONFIG_ASSET, "addToScene": true}), &opts).await?.into_result()?;
                scene = Some(r);
            }
            Ok((report, matrix, scene))
        };
        let handle = self.backend.rt.spawn(fut);
        cx.spawn(async move |this, cx| {
            let r = handle.await;
            let _ = this.update(cx, |app, cx| {
                app.ui_flow.busy = None;
                match r {
                    Ok(Ok((report, matrix, scene))) => {
                        let passed = matrix.iter().filter(|m| m.1).count();
                        let mut msg = format!(
                            "{} file(s) written, {} unchanged, {} controller(s) kept · resolution matrix {passed}/{} screens pass",
                            report.written.len(),
                            report.unchanged.len(),
                            report.kept.len(),
                            matrix.len()
                        );
                        if let Some(s) = &scene {
                            if s["pending"].as_bool() == Some(true) {
                                msg += " · Unity is compiling — click Wire into Unity again in a moment";
                            } else {
                                msg += &format!(" · router: {}", s["router"].as_str().unwrap_or("?"));
                            }
                        }
                        for w in &report.warnings {
                            app.backend.log(Level::Warn, "ui-flow", w.clone());
                        }
                        app.backend.log(Level::Info, "ui-flow", msg.clone());
                        app.ui_flow.report = Some(msg);
                        app.ui_flow.matrix = matrix;
                    }
                    Ok(Err(e)) => app.backend.log(Level::Error, "ui-flow", format!("{e:#}")),
                    Err(e) => app.backend.log(Level::Error, "ui-flow", format!("background task failed: {e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn ui_flow_from_image(&mut self, cx: &mut Context<Self>) {
        let (Some(flow), Some(screen)) = (self.ui_flow.flow.clone(), self.ui_flow.screen.clone()) else { return };
        let Some(studio) = self.backend.studio() else { return };
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Pick a sketch / mock-up of this screen".into()) });
        let rt = self.backend.rt.handle().clone();
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(img) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |app, cx| {
                app.ui_flow.busy = Some("the 2D/UI agent is reading the sketch…");
                cx.notify();
            });
            let s2 = studio.clone();
            let (f2, sc2) = (flow.clone(), screen.clone());
            let r = rt.spawn(async move { s2.ui_wireframe_from_image(&f2, &sc2, &img).await }).await;
            let _ = this.update(cx, |app, cx| {
                app.ui_flow.busy = None;
                match r {
                    Ok(Ok(els)) => {
                        if let Some(s) = app.ui_flow.screen_mut() {
                            let before = std::mem::replace(&mut s.elements, els);
                            app.ui_flow.before_proposal = Some((screen.clone(), before));
                        }
                        app.ui_flow.touch();
                        app.ui_flow_select_element(None, cx);
                    }
                    Ok(Err(e)) => app.backend.log(Level::Error, "ui-flow", format!("{e:#}")),
                    Err(e) => app.backend.log(Level::Error, "ui-flow", format!("{e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn ui_flow_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        self.ui_flow_load();
        if let Some(id) = self.ui_flow.pending_select.take() {
            self.ui_flow_select_screen(id, cx);
        }
        let intro = div().text_xs().text_color(rgb(MUTED)).child(
            "Design every screen of your game and how players move between them. Draw a wireframe per screen (drag on the grid), then Build: UI Toolkit UXML + USS in your style, a controller per screen and a router that handles back / Esc / gamepad B and d-pad focus. Agents use the same flow through the ui_flow and ui_screen_generate tools.",
        );
        if self.backend.studio().is_none() {
            return div().flex().flex_col().gap_1().child(intro).child(div().text_xs().text_color(rgb(MUTED)).child("Open a project first.")).into_any_element();
        }
        let Some(flow) = self.ui_flow.flow.clone() else {
            return div()
                .flex()
                .flex_col()
                .gap_1()
                .child(intro)
                .child(section("NO UI FLOW YET"))
                .child(div().text_xs().text_color(rgb(TEXT)).child("Start from a template (main menu, settings, HUD, pause, game over, credits) or an empty flow."))
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .child(primary("uf-starter", "★ Start from template", OK).on_click(cx.listener(|this, _, _, cx| {
                            this.ui_flow.flow = Some(Flow::starter());
                            this.ui_flow.screen = Some("main_menu".into());
                            this.ui_flow.touch();
                            this.ui_flow_save();
                            cx.notify();
                        })))
                        .child(button("uf-empty", "Empty flow", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                            let mut s = Screen::new("main_menu", "Main Menu", ScreenKind::Full);
                            s.back = "none".into();
                            this.ui_flow.flow = Some(Flow { version: 1, start: "main_menu".into(), screens: vec![s], edges: vec![] });
                            this.ui_flow.screen = Some("main_menu".into());
                            this.ui_flow.touch();
                            this.ui_flow_save();
                            cx.notify();
                        }))),
                )
                .into_any_element();
        };
        let screen = self.ui_flow.screen.as_ref().and_then(|id| flow.screen(id)).cloned();
        let preview = screen.as_ref().map(|s| self.ui_flow_preview(s, cx));
        let focus_preview = screen.as_ref().map(|s| self.ui_flow_focus_preview(s, cx));
        let inspector = match screen {
            None => div().text_xs().text_color(rgb(MUTED)).child("Click a screen in the graph to edit it.").into_any_element(),
            Some(s) => self.ui_flow_inspector(&flow, &s, cx).into_any_element(),
        };
        let ui = &self.ui_flow;
        let summary = uf::summary(&flow, &ui.findings);
        let g = flow.graph(&ui.findings);
        let graph = graph_view("uf-graph", &g, 220.0, ui.screen.as_deref(), |app, id| app.ui_flow.pending_select = Some(id), cx);

        let actions = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .child(div().text_xs().text_color(rgb(TEXT)).child(summary))
            .when(ui.dirty, |d| d.child(primary("uf-save", "💾 Save flow", OK).on_click(cx.listener(|this, _, _, cx| {
                this.ui_flow_save();
                cx.notify();
            }))))
            .when(ui.busy.is_none(), |d| {
                d.child(primary("uf-build", "⚙ Build screens", ACCENT).on_click(cx.listener(|this, _, _, cx| this.ui_flow_build(false, cx))))
                    .child(button("uf-wire", "⤴ Build + wire into Unity", ACCENT).on_click(cx.listener(|this, _, _, cx| this.ui_flow_build(true, cx))))
            })
            .when_some(ui.busy, |d, b| d.child(chip(b, WARN)))
            .child(button("uf-reload", "↻ Reload from disk", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.ui_flow.flow = None;
                this.ui_flow.dirty = false;
                this.ui_flow.root = None;
                cx.notify();
            })));

        let new_screen = div()
            .flex()
            .gap_1()
            .items_center()
            .child(div().w(px(260.)).child(ui.new_screen.clone()))
            .children(ScreenKind::ALL.into_iter().map(|k| {
                button(SharedString::from(format!("uf-add-{}", k.as_str())), format!("+ {}", k.as_str()), MUTED).on_click(cx.listener(move |this, _, _, cx| {
                    let name = this.ui_flow.new_screen.read(cx).text.trim().to_string();
                    let name = if name.is_empty() { format!("New {}", k.as_str()) } else { name };
                    let Some(f) = this.ui_flow.flow.as_mut() else { return };
                    let id = f.next_screen_id(&name);
                    f.screens.push(Screen::new(&id, &name, k));
                    this.ui_flow.new_screen.update(cx, |t, _| t.text.clear());
                    this.ui_flow.touch();
                    this.ui_flow_select_screen(id, cx);
                    cx.notify();
                }))
            }));

        let findings = div().flex().flex_col().gap_0p5().children(ui.findings.iter().take(40).enumerate().map(|(i, f)| {
            let sub = f.subject.clone();
            div()
                .id(SharedString::from(format!("uf-f{i}")))
                .flex()
                .gap_1()
                .cursor_pointer()
                .child(chip(f.severity.label(), sev_color(f.severity)))
                .child(div().text_xs().text_color(rgb(TEXT)).child(format!("{} — {}", f.message, f.hint)))
                .on_click(cx.listener(move |this, _, _, cx| {
                    if this.ui_flow.flow.as_ref().is_some_and(|fl| fl.screen(&sub).is_some()) {
                        this.ui_flow_select_screen(sub.clone(), cx);
                        cx.notify();
                    }
                }))
        }));

        let matrix = div().flex().flex_col().gap_0p5().children(ui.matrix.iter().map(|(rel, pass, problems)| {
            div()
                .text_xs()
                .text_color(rgb(if *pass { OK } else { WARN }))
                .child(if *pass { format!("✓ {rel} — 1080p · 4K · 21:9 · 16:10") } else { format!("⚠ {rel}: {}", problems.join("; ")) })
        }));

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(intro)
            .child(sections.panel("Screen flow")
                .child(actions)
                .when_some(ui.report.clone(), |d, r| d.child(div().text_xs().text_color(rgb(OK)).child(r)))
                .child(graph))
            .children(preview)
            .children(focus_preview)
            .child(sections.panel("Edit screens")
                .child(div().flex().flex_wrap().gap_1().child(chip("start", OK)).child(chip("screen", ACCENT)).child(chip("modal", 0xcba6f7)).child(chip("hud", WARN)).child(chip("overlay", MUTED)))
                .child(new_screen)
                .when(!ui.findings.is_empty(), |d| d.child(section(format!("CHECKS ({})", ui.findings.len()))).child(findings))
                .when(!ui.matrix.is_empty(), |d| d.child(section("RESOLUTION MATRIX")).child(matrix))
                .child(inspector))
            .into_any_element()
    }

    fn ui_flow_inspector(&mut self, flow: &Flow, s: &Screen, cx: &mut Context<Self>) -> impl IntoElement {
        let ui = &self.ui_flow;
        let toggle = |id: String, label: String, on: bool| button(SharedString::from(id), label, if on { ACCENT } else { MUTED });
        let mut kinds = div().flex().flex_wrap().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child("Kind:"));
        for k in ScreenKind::ALL {
            kinds = kinds.child(toggle(format!("uf-k-{}", k.as_str()), k.label().into(), s.kind == k).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(sc) = this.ui_flow.screen_mut() {
                    sc.kind = k;
                }
                this.ui_flow.touch();
                cx.notify();
            })));
        }
        let mut trans = div().flex().flex_wrap().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child("Transition:"));
        for t in Transition::ALL {
            trans = trans.child(toggle(format!("uf-t-{}", t.as_str()), t.as_str().replace('_', " "), s.transition == t).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(sc) = this.ui_flow.screen_mut() {
                    sc.transition = t;
                }
                this.ui_flow.touch();
                cx.notify();
            })));
        }
        let back_now = s.back().map(|b| b.as_string()).unwrap_or_else(|_| s.back.clone());
        let mut backs = div().flex().flex_wrap().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child("Back / Esc / B:"));
        let mut opts: Vec<(String, String)> = vec![("pop".into(), "return to previous".into()), ("none".into(), "does nothing".into())];
        opts.extend(flow.screens.iter().filter(|o| o.id != s.id).map(|o| (format!("to:{}", o.id), format!("go to {}", o.display_title()))));
        for (val, label) in opts.into_iter().take(10) {
            let on = back_now == val;
            let v2 = val.clone();
            backs = backs.child(toggle(format!("uf-b-{val}"), label, on).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(sc) = this.ui_flow.screen_mut() {
                    sc.back = v2.clone();
                }
                this.ui_flow.touch();
                cx.notify();
            })));
        }
        let is_start = flow.start == s.id;
        let head = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .child(div().w(px(220.)).child(ui.title.clone()))
            .child(button("uf-title", "Set title", MUTED).on_click(cx.listener(|this, _, _, cx| {
                let t = this.ui_flow.title.read(cx).text.trim().to_string();
                if let Some(sc) = this.ui_flow.screen_mut() {
                    sc.title = t;
                }
                this.ui_flow.touch();
                cx.notify();
            })))
            .when(!is_start, |d| {
                d.child(button("uf-start", "Make start screen", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    let id = this.ui_flow.screen.clone();
                    if let (Some(f), Some(id)) = (this.ui_flow.flow.as_mut(), id) {
                        f.start = id;
                    }
                    this.ui_flow.touch();
                    cx.notify();
                })))
                .child(button("uf-del", "🗑 Delete screen", ERR).on_click(cx.listener(|this, _, _, cx| {
                    let id = this.ui_flow.screen.take();
                    if let (Some(f), Some(id)) = (this.ui_flow.flow.as_mut(), id) {
                        f.screens.retain(|x| x.id != id);
                        f.edges.retain(|e| e.from != id && e.to != id);
                        this.ui_flow.screen = Some(f.start.clone());
                    }
                    this.ui_flow.touch();
                    cx.notify();
                })))
            })
            .child(toggle("uf-root".into(), if s.root { "✓ entry point (shown by gameplay code)".into() } else { "entry point?".into() }, s.root).on_click(cx.listener(|this, _, _, cx| {
                if let Some(sc) = this.ui_flow.screen_mut() {
                    sc.root = !sc.root;
                }
                this.ui_flow.touch();
                cx.notify();
            })));

        // ---------------- wireframe
        let mut tools = div().flex().flex_wrap().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child("Draw:"));
        for k in ElementKind::ALL {
            tools = tools.child(toggle(format!("uf-tool-{}", k.as_str()), k.as_str().into(), ui.tool == k).on_click(cx.listener(move |this, _, _, cx| {
                this.ui_flow.tool = k;
                cx.notify();
            })));
        }
        tools = tools
            .child(button("uf-img", "🖼 Sketch → wireframe (2D/UI agent)", ACCENT).on_click(cx.listener(|this, _, _, cx| this.ui_flow_from_image(cx))))
            .when(ui.before_proposal.as_ref().is_some_and(|(id, _)| *id == s.id), |d| {
                d.child(button("uf-revert", "↶ Revert proposal", WARN).on_click(cx.listener(|this, _, _, cx| {
                    if let Some((id, els)) = this.ui_flow.before_proposal.take() {
                        if let Some(sc) = this.ui_flow.flow.as_mut().and_then(|f| f.screen_mut(&id)) {
                            sc.elements = els;
                        }
                    }
                    this.ui_flow.touch();
                    cx.notify();
                })))
            });
        let preview = ui.drag.map(|(a, b)| place_rect(ui.tool, a, b));
        let mut grid = div().relative().w(px(GRID_W as f32 * CELL)).h(px(GRID_H as f32 * CELL)).bg(rgb(if s.kind == ScreenKind::Full { BG } else { PANEL2 })).border_1().border_color(rgb(BORDER));
        let mut cells = div().absolute().left_0().top_0().flex().flex_col();
        for y in 0..GRID_H {
            let mut row = div().flex();
            for x in 0..GRID_W {
                let hot = preview.is_some_and(|[px0, py0, pw, ph]| x >= px0 && x < px0 + pw && y >= py0 && y < py0 + ph);
                row = row.child(
                    div()
                        .w(px(CELL))
                        .h(px(CELL))
                        .border_r_1()
                        .border_b_1()
                        .border_color(rgb(PANEL))
                        .when(hot, |d| d.bg(rgb(0x2f3a55)))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                            this.ui_flow.drag = Some(((x, y), (x, y)));
                            cx.notify();
                        }))
                        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                            if ev.pressed_button == Some(MouseButton::Left) {
                                if let Some((a, b)) = this.ui_flow.drag {
                                    if b != (x, y) {
                                        this.ui_flow.drag = Some((a, (x, y)));
                                        cx.notify();
                                    }
                                }
                            }
                        }))
                        .on_mouse_up(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                            if let Some((a, _)) = this.ui_flow.drag {
                                this.ui_flow.drag = Some((a, (x, y)));
                                this.ui_flow_finish_drag(cx);
                                cx.notify();
                            }
                        })),
                );
            }
            cells = cells.child(row);
        }
        grid = grid.child(cells);
        // panels first so other elements stay clickable on top
        let mut order: Vec<usize> = (0..s.elements.len()).filter(|&i| s.elements[i].kind == ElementKind::Panel).collect();
        order.extend((0..s.elements.len()).filter(|&i| s.elements[i].kind != ElementKind::Panel));
        for i in order {
            let e = &s.elements[i];
            let [x, y, w, h] = e.rect;
            let sel = ui.element == Some(i);
            let color = kind_color(e.kind);
            grid = grid.child(
                div()
                    .id(SharedString::from(format!("uf-el-{i}")))
                    .absolute()
                    .left(px(x as f32 * CELL))
                    .top(px(y as f32 * CELL))
                    .w(px(w as f32 * CELL))
                    .h(px(h as f32 * CELL))
                    .rounded_sm()
                    .border_1()
                    .border_color(rgb(if sel { WARN } else { color }))
                    .bg(rgb(if e.kind == ElementKind::Panel { PANEL } else { 0x1d2433 }))
                    .overflow_hidden()
                    .px_0p5()
                    .cursor_pointer()
                    .child(div().text_xs().text_color(rgb(color)).truncate().child(format!(
                        "{}{} {}",
                        if e.focus { "◉ " } else { "" },
                        e.kind.as_str(),
                        if e.text.is_empty() { e.id.clone() } else { e.text.clone() }
                    )))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.ui_flow.drag = None;
                        this.ui_flow_select_element(Some(i), cx);
                        cx.notify();
                    })),
            );
        }
        let el_inspector = match ui.element.and_then(|i| s.elements.get(i).map(|e| (i, e.clone()))) {
            None => div().text_xs().text_color(rgb(MUTED)).child("Drag on the grid to add a ").child(ui.tool.as_str().to_string()).child(" (click = default size); click an element to edit it.").into_any_element(),
            Some((i, e)) => {
                let nudge = |id: &'static str, label: &'static str, dx: i32, dy: i32, dw: i32, dh: i32| {
                    button(id, label, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(el) = this.ui_flow.screen_mut().and_then(|sc| sc.elements.get_mut(i)) {
                            let [x, y, w, h] = el.rect;
                            let nw = (w as i32 + dw).clamp(1, GRID_W as i32) as u16;
                            let nh = (h as i32 + dh).clamp(1, GRID_H as i32) as u16;
                            let nx = (x as i32 + dx).clamp(0, (GRID_W - nw) as i32) as u16;
                            let ny = (y as i32 + dy).clamp(0, (GRID_H - nh) as i32) as u16;
                            el.rect = [nx, ny, nw, nh];
                        }
                        this.ui_flow.touch();
                        cx.notify();
                    }))
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .p_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!("{} `{}` at {:?}", e.kind.as_str(), e.id, e.rect)))
                    .child(div().flex().gap_1().child(div().w(px(260.)).child(ui.el_text.clone())).when(e.kind == ElementKind::Button, |d| d.child(div().w(px(380.)).child(ui.el_action.clone()))))
                    .when(matches!(e.kind, ElementKind::Toggle | ElementKind::Slider | ElementKind::Dropdown | ElementKind::List | ElementKind::Input), |d| d.child(div().w(px(260.)).child(ui.el_bind.clone())))
                    .when(e.kind == ElementKind::Button, |d| {
                        // quick picks for the action
                        let mut picks = div().flex().flex_wrap().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child("Quick:"));
                        let mut options: Vec<String> = vec!["back".into(), "quit".into()];
                        options.extend(flow.screens.iter().filter(|o| o.id != s.id).map(|o| if matches!(o.kind, ScreenKind::Modal | ScreenKind::Overlay) { format!("open:{}", o.id) } else { format!("navigate:{}", o.id) }));
                        for (n, opt) in options.into_iter().take(12).enumerate() {
                            let o2 = opt.clone();
                            picks = picks.child(button(SharedString::from(format!("uf-pick-{n}")), opt, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                this.ui_flow.el_action.update(cx, |t, _| t.text = o2.clone());
                                cx.notify();
                            })));
                        }
                        d.child(picks)
                    })
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .child(primary("uf-apply", "✓ Apply", OK).on_click(cx.listener(move |this, _, _, cx| {
                                let text = this.ui_flow.el_text.read(cx).text.clone();
                                let action = this.ui_flow.el_action.read(cx).text.trim().to_string();
                                let bind = this.ui_flow.el_bind.read(cx).text.trim().to_string();
                                if let Some(el) = this.ui_flow.screen_mut().and_then(|sc| sc.elements.get_mut(i)) {
                                    el.text = text;
                                    el.action = (!action.is_empty() && el.kind == ElementKind::Button).then_some(action);
                                    el.bind = (!bind.is_empty()).then_some(bind);
                                }
                                this.ui_flow.touch();
                                cx.notify();
                            })))
                            .when(e.kind.focusable(), |d| {
                                d.child(button("uf-focus", if e.focus { "◉ default focus" } else { "○ make default focus" }, if e.focus { OK } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                                    if let Some(sc) = this.ui_flow.screen_mut() {
                                        for (j, el) in sc.elements.iter_mut().enumerate() {
                                            el.focus = j == i;
                                        }
                                    }
                                    this.ui_flow.touch();
                                    cx.notify();
                                })))
                            })
                            .child(nudge("uf-l", "←", -1, 0, 0, 0))
                            .child(nudge("uf-r", "→", 1, 0, 0, 0))
                            .child(nudge("uf-u", "↑", 0, -1, 0, 0))
                            .child(nudge("uf-d", "↓", 0, 1, 0, 0))
                            .child(nudge("uf-w+", "W+", 0, 0, 1, 0))
                            .child(nudge("uf-w-", "W−", 0, 0, -1, 0))
                            .child(nudge("uf-h+", "H+", 0, 0, 0, 1))
                            .child(nudge("uf-h-", "H−", 0, 0, 0, -1))
                            .child(button("uf-eldel", "🗑 Delete", ERR).on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(sc) = this.ui_flow.screen_mut() {
                                    if i < sc.elements.len() {
                                        sc.elements.remove(i);
                                    }
                                }
                                this.ui_flow.touch();
                                this.ui_flow_select_element(None, cx);
                                cx.notify();
                            }))),
                    )
                    .into_any_element()
            }
        };

        // ---------------- edges from this screen
        let edges: Vec<(usize, Edge)> = flow.edges.iter().cloned().enumerate().filter(|(_, e)| e.from == s.id).collect();
        let mut edge_list = div().flex().flex_col().gap_0p5();
        for (i, e) in edges {
            edge_list = edge_list.child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!("→ {} on {}", e.to, e.trigger)))
                    .child(button(SharedString::from(format!("uf-edel-{i}")), "remove", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(f) = this.ui_flow.flow.as_mut() {
                            if i < f.edges.len() {
                                f.edges.remove(i);
                            }
                        }
                        this.ui_flow.touch();
                        cx.notify();
                    }))),
            );
        }
        let mut targets = div().flex().flex_wrap().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child("to:"));
        for o in flow.screens.iter().filter(|o| o.id != s.id) {
            let id = o.id.clone();
            let on = ui.edge_to.as_deref() == Some(id.as_str());
            targets = targets.child(toggle(format!("uf-eto-{id}"), o.display_title().to_string(), on).on_click(cx.listener(move |this, _, _, cx| {
                this.ui_flow.edge_to = Some(id.clone());
                cx.notify();
            })));
        }
        let add_edge = div().flex().flex_wrap().gap_1().items_center().child(div().w(px(320.)).child(ui.edge_trigger.clone())).child(targets).child(button("uf-eadd", "+ Add transition", ACCENT).on_click(cx.listener(|this, _, _, cx| {
            let trig = this.ui_flow.edge_trigger.read(cx).text.trim().to_string();
            let (Some(from), Some(to)) = (this.ui_flow.screen.clone(), this.ui_flow.edge_to.clone()) else {
                this.backend.log(Level::Warn, "ui-flow", "pick the target screen first");
                return;
            };
            if let Err(e) = uf::Trigger::parse(&trig) {
                this.backend.log(Level::Warn, "ui-flow", format!("{e:#}"));
                return;
            }
            if let Some(f) = this.ui_flow.flow.as_mut() {
                f.edges.push(Edge { from, to, trigger: trig });
            }
            this.ui_flow.edge_trigger.update(cx, |t, _| t.text.clear());
            this.ui_flow.touch();
            cx.notify();
        })));

        div()
            .flex()
            .flex_col()
            .gap_1()
            .child(section(format!("SCREEN · {} ({}){}", s.display_title(), s.id, if is_start { " · start" } else { "" })))
            .child(head)
            .child(kinds)
            .child(trans)
            .child(backs)
            .child(section("WIREFRAME (32 × 18)"))
            .child(tools)
            .child(grid)
            .child(el_inspector)
            .child(section("OTHER TRANSITIONS (input actions, game events, timers)"))
            .child(edge_list)
            .child(add_edge)
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Gameplay code triggers these with UIFlowRouter.Instance.TriggerAction(\"Pause\") / TriggerEvent(\"PlayerDied\"); timers run by themselves.",
            ))
    }

}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drag_rects_normalise_and_clicks_use_default_sizes() {
        assert_eq!(drag_rect((5, 4), (2, 1)), [2, 1, 4, 4]);
        assert_eq!(place_rect(ElementKind::Button, (3, 3), (3, 3)), [3, 3, 8, 2], "click → default button size");
        assert_eq!(place_rect(ElementKind::Button, (30, 17), (30, 17)), [24, 16, 8, 2], "clamped into the grid");
        assert_eq!(place_rect(ElementKind::Label, (1, 1), (4, 1)), [1, 1, 4, 1], "drag keeps its size");
    }

    #[test]
    fn colours_cover_every_kind() {
        for k in ElementKind::ALL {
            let _ = kind_color(k);
        }
        assert_eq!(sev_color(Severity::Error), ERR);
    }
}
