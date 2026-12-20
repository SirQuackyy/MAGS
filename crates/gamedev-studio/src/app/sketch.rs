//! Sketch level tab: paint a level on a grid (wall, floor, door, water, pit, ramp, spawn, goal,
//! enemy, pickup, hazard + floor levels 0-9) with brush / rectangle / line / fill / height
//! tools, undo/redo, zoom; import a hand-drawn photo (colour clusters → tiles you map); check it
//! with the level generator's validator (reachability, path, pacing by distance), then Build in
//! Unity (`level_build`), ask an agent to clean it up, or send it to an agent to decorate.
//! Agents have the same operations through the `level_sketch` tool.

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, img, prelude::*, px, rgb, Context, Entity, MouseButton, MouseMoveEvent, ObjectFit, PathPromptOptions, RenderImage, SharedString};
use std::path::PathBuf;
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;
use studio_core::events::Level;
use studio_core::level_sketch::{self as ls, Export, Sketch, SketchEditor, Tile};
use studio_core::Role;
use studio_media::color_cluster::{self, Clustered};

const SIZES: [(&str, usize, usize); 4] = [("Small", 24, 16), ("Medium", 32, 20), ("Large", 48, 32), ("Huge", 64, 40)];
const MODES: [(&str, &str); 3] = [("blockout", "3D blockout"), ("probuilder", "ProBuilder"), ("tilemap", "2D Tilemap")];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SketchTool {
    Brush,
    Rect,
    Line,
    Fill,
    Height,
}

impl SketchTool {
    const ALL: [SketchTool; 5] = [SketchTool::Brush, SketchTool::Rect, SketchTool::Line, SketchTool::Fill, SketchTool::Height];

    fn label(self) -> &'static str {
        match self {
            SketchTool::Brush => "✎ Brush",
            SketchTool::Rect => "▭ Rectangle",
            SketchTool::Line => "╱ Line",
            SketchTool::Fill => "▧ Fill",
            SketchTool::Height => "⛰ Floor level",
        }
    }
}

pub struct ImportState {
    image: PathBuf,
    source: image::RgbaImage,
    preview: Arc<RenderImage>,
    clustered: Clustered,
    mapping: Vec<Tile>,
    colors: usize,
}

impl ImportState {
    fn load(image: PathBuf, width: usize, height: usize) -> anyhow::Result<Self> {
        let source = color_cluster::load(&image)?;
        let clustered = color_cluster::cluster(&source, width, height, 5)?;
        let mapping = clustered.palette.iter().map(|p| ls::suggest_tile(p.rgb)).collect();
        let preview = super::lighting::to_render_image(
            image::DynamicImage::ImageRgba8(source.clone()).thumbnail(400, 280).to_rgba8(),
        );
        Ok(Self { image, source, preview, clustered, mapping, colors: 5 })
    }

    fn recluster(&mut self, change: isize) -> anyhow::Result<()> {
        let colors = self.colors.saturating_add_signed(change).clamp(2, 8);
        if colors != self.colors {
            let clustered = color_cluster::cluster(&self.source, self.clustered.width, self.clustered.height, colors)?;
            self.mapping = clustered.palette.iter().map(|p| ls::suggest_tile(p.rgb)).collect();
            self.clustered = clustered;
            self.colors = colors;
        }
        Ok(())
    }

    fn proposal(&self, name: &str) -> anyhow::Result<Sketch> {
        ls::from_clusters(name, self.clustered.width, self.clustered.height, &self.clustered.cells, &self.mapping)
    }
}

pub struct SketchUi {
    pub editor: Option<SketchEditor>,
    pub root: Option<PathBuf>,
    pub names: Vec<String>,
    pub tool: SketchTool,
    pub tile: Tile,
    pub brush: usize,
    pub level: u8,
    pub zoom: f32,
    pub show_levels: bool,
    pub drag: Option<((usize, usize), (usize, usize))>,
    pub size: usize,
    pub mode: &'static str,
    pub name: Entity<TextInput>,
    pub import: Option<ImportState>,
    import_request: u64,
    pub busy: Option<&'static str>,
    cleanup: Option<CleanupProposal>,
    /// Validation of the current editor state (recomputed when `version` changes).
    pub export: Option<Result<Export, String>>,
    version: u64,
    export_version: u64,
}

impl SketchUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            editor: None,
            root: None,
            names: vec![],
            tool: SketchTool::Brush,
            tile: Tile::Wall,
            brush: 1,
            level: 1,
            zoom: 14.0,
            show_levels: true,
            drag: None,
            size: 1,
            mode: "blockout",
            name: cx.new(|cx| TextInput::new(cx, "Level name (e.g. Crypt 01)", false)),
            import: None,
            import_request: 0,
            busy: None,
            cleanup: None,
            export: None,
            version: 1,
            export_version: 0,
        }
    }

    fn changed(&mut self) {
        self.version += 1;
        self.cleanup = None;
    }

    fn refresh_export(&mut self) {
        if self.export_version == self.version {
            return;
        }
        self.export_version = self.version;
        self.export = self.editor.as_ref().map(|e| ls::to_layout(&e.to_sketch(), 0, usize::MAX).map_err(|e| format!("{e:#}")));
    }
}

struct CleanupProposal {
    owner: Weak<Studio>,
    version: u64,
    before: Sketch,
    after: Sketch,
    before_tiles: Vec<Tile>,
    after_tiles: Vec<Tile>,
    changes: Vec<bool>,
    count: usize,
    validation: String,
}

impl CleanupProposal {
    fn new(owner: Weak<Studio>, version: u64, before: Sketch, after: Sketch) -> anyhow::Result<Option<Self>> {
        anyhow::ensure!(
            before.width > 0 && before.width == after.width && before.height == after.height,
            "Cleanup changed the sketch dimensions"
        );
        let before_tiles = before.cells()?;
        let after_tiles = after.cells()?;
        let changes: Vec<_> = before_tiles.iter().zip(&after_tiles).map(|(a, b)| a != b).collect();
        let count = changes.iter().filter(|changed| **changed).count();
        if count == 0 {
            return Ok(None);
        }
        let validation = ls::to_layout(&after, 0, usize::MAX)
            .map(|export| ls::summary(&export))
            .unwrap_or_else(|error| format!("{error:#}"));
        Ok(Some(Self { owner, version, before, after, before_tiles, after_tiles, changes, count, validation }))
    }

    fn matches_revision(&self, version: u64, editor: &SketchEditor) -> bool {
        version == self.version && editor.to_sketch() == self.before
    }

    fn current(&self, owner: Option<Arc<Studio>>, ui: &SketchUi) -> bool {
        owner.is_some_and(|active| self.owner.ptr_eq(&Arc::downgrade(&active)))
            && ui.editor.as_ref().is_some_and(|editor| self.matches_revision(ui.version, editor))
    }
}

/// Cells the current drag would touch (rect outline/fill or line preview).
pub fn preview_cells(tool: SketchTool, a: (usize, usize), b: (usize, usize)) -> Vec<(usize, usize)> {
    match tool {
        SketchTool::Rect => {
            let (x0, x1, y0, y1) = (a.0.min(b.0), a.0.max(b.0), a.1.min(b.1), a.1.max(b.1));
            (y0..=y1).flat_map(|y| (x0..=x1).map(move |x| (x, y))).collect()
        }
        SketchTool::Line => ls::line_cells((a.0 as i64, a.1 as i64), (b.0 as i64, b.1 as i64)).into_iter().map(|(x, y)| (x as usize, y as usize)).collect(),
        _ => vec![b],
    }
}

impl StudioApp {
    fn sketch_clear_import(&mut self, cx: &mut Context<Self>) {
        self.sketch.import_request += 1;
        if let Some(import) = self.sketch.import.take() {
            cx.drop_image(import.preview, None);
        }
    }

    fn sketch_load_list(&mut self, cx: &mut Context<Self>) {
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        if self.sketch.root != root {
            self.sketch_clear_import(cx);
            self.sketch.root = root.clone();
            self.sketch.editor = None;
            self.sketch.changed();
        }
        self.sketch.names = root.as_deref().map(ls::list).unwrap_or_default();
    }

    fn sketch_open(&mut self, name: &str, cx: &mut Context<Self>) {
        let Some(root) = self.sketch.root.clone() else { return };
        match ls::load(&root, name).and_then(|s| SketchEditor::new(&s)) {
            Ok(e) => {
                self.sketch_clear_import(cx);
                let n = e.name.clone();
                self.sketch.name.update(cx, |t, _| t.text = n);
                self.sketch.editor = Some(e);
                self.sketch.changed();
            }
            Err(e) => self.backend.log(Level::Error, "sketch", format!("{e:#}")),
        }
    }

    fn sketch_new(&mut self, cx: &mut Context<Self>) {
        let name = self.sketch.name.read(cx).text.trim().to_string();
        let name = if name.is_empty() { format!("Sketch {}", self.sketch.names.len() + 1) } else { name };
        let (_, w, h) = SIZES[self.sketch.size.min(SIZES.len() - 1)];
        match Sketch::new(&name, w, h).and_then(|s| SketchEditor::new(&s)) {
            Ok(e) => {
                self.sketch_clear_import(cx);
                self.sketch.editor = Some(e);
                self.sketch.changed();
                self.sketch_save();
            }
            Err(e) => self.backend.log(Level::Error, "sketch", format!("{e:#}")),
        }
    }

    fn sketch_save(&mut self) {
        let (Some(root), Some(ed)) = (self.sketch.root.clone(), self.sketch.editor.as_mut()) else { return };
        let s = ed.to_sketch();
        match ls::save(&root, &s) {
            Ok(p) => {
                ed.dirty = false;
                self.backend.log(Level::Info, "sketch", format!("saved {}", p.display()));
                self.sketch.names = ls::list(&root);
            }
            Err(e) => self.backend.log(Level::Error, "sketch", format!("{e:#}")),
        }
    }

    fn sketch_down(&mut self, x: usize, y: usize) {
        let (tool, tile, size, level) = (self.sketch.tool, self.sketch.tile, self.sketch.brush, self.sketch.level);
        let Some(ed) = self.sketch.editor.as_mut() else { return };
        match tool {
            SketchTool::Brush => {
                ed.begin_stroke();
                ed.paint(x, y, tile, size);
            }
            SketchTool::Height => {
                ed.begin_stroke();
                ed.set_level(x, y, level, size);
            }
            SketchTool::Fill => {
                ed.fill(x, y, tile);
            }
            SketchTool::Rect | SketchTool::Line => {}
        }
        self.sketch.drag = Some(((x, y), (x, y)));
        self.sketch.changed();
    }

    fn sketch_move(&mut self, x: usize, y: usize) {
        let (tool, tile, size, level) = (self.sketch.tool, self.sketch.tile, self.sketch.brush, self.sketch.level);
        let Some((a, b)) = self.sketch.drag else { return };
        if b == (x, y) {
            return;
        }
        self.sketch.drag = Some((a, (x, y)));
        if let Some(ed) = self.sketch.editor.as_mut() {
            match tool {
                SketchTool::Brush => ed.paint(x, y, tile, size),
                SketchTool::Height => ed.set_level(x, y, level, size),
                _ => {}
            }
        }
        self.sketch.changed();
    }

    fn sketch_up(&mut self, x: usize, y: usize) {
        let (tool, tile) = (self.sketch.tool, self.sketch.tile);
        let Some((a, _)) = self.sketch.drag.take() else { return };
        if let Some(ed) = self.sketch.editor.as_mut() {
            match tool {
                SketchTool::Rect => ed.rect(a.0, a.1, x, y, tile, true),
                SketchTool::Line => ed.line(a.0, a.1, x, y, tile),
                _ => {}
            }
            ed.end_stroke();
        }
        self.sketch.changed();
    }

    fn sketch_import(&mut self, scroll: gpui::ScrollHandle, cx: &mut Context<Self>) {
        let Some(root) = self.sketch.root.clone() else { return };
        self.sketch.import_request += 1;
        let request = self.sketch.import_request;
        let w = self.sketch.editor.as_ref().map(|e| e.width()).unwrap_or(SIZES[self.sketch.size].1);
        let h = self.sketch.editor.as_ref().map(|e| e.height()).unwrap_or(SIZES[self.sketch.size].2);
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Pick a photo / drawing of the level".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(img) = paths.into_iter().next() else { return };
            let result = cx.background_executor().spawn(async move { ImportState::load(img, w, h) }).await;
            let _ = this.update(cx, |app, cx| {
                if app.sketch.import_request != request
                    || !app.backend.studio().is_some_and(|s| s.paths.root == root)
                {
                    return;
                }
                match result {
                    Ok(import) => {
                        app.sketch_clear_import(cx);
                        app.sketch.import = Some(import);
                        scroll.set_offset(Default::default());
                    }
                    Err(e) => app.backend.log(Level::Error, "sketch", format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sketch_recluster(&mut self, change: isize) {
        if let Some(import) = self.sketch.import.as_mut() {
            if let Err(e) = import.recluster(change) {
                self.backend.log(Level::Error, "sketch", format!("{e:#}"));
            }
        }
    }

    fn sketch_apply_import(&mut self, cx: &mut Context<Self>) {
        self.sketch_load_list(cx);
        let Some(imp) = self.sketch.import.as_ref() else { return };
        let name = self.sketch.editor.as_ref().map(|e| e.name.clone()).unwrap_or_else(|| "Imported".into());
        match imp.proposal(&name) {
            Ok(s) => {
                let r = match self.sketch.editor.as_mut() {
                    Some(ed) => ed.replace(&s),
                    None => SketchEditor::new(&s).map(|e| self.sketch.editor = Some(e)),
                };
                if let Err(e) = r {
                    self.backend.log(Level::Error, "sketch", format!("{e:#}"));
                } else {
                    self.sketch_clear_import(cx);
                    self.sketch.changed();
                }
            }
            Err(e) => self.backend.log(Level::Error, "sketch", format!("{e:#}")),
        }
    }

    fn sketch_cleanup(&mut self, cx: &mut Context<Self>) {
        if self.sketch.busy.is_some() || self.sketch.cleanup.is_some() {
            return;
        }
        let (Some(studio), Some(ed)) = (self.backend.studio(), self.sketch.editor.as_ref()) else { return };
        let before = ed.to_sketch();
        let submitted = before.clone();
        let owner = Arc::downgrade(&studio);
        let version = self.sketch.version;
        self.sketch.busy = Some("the Ideation agent is cleaning up the sketch…");
        cx.notify();
        let handle = self.backend.rt.spawn(async move {
            let after = studio.sketch_cleanup(&submitted).await?;
            CleanupProposal::new(owner, version, before, after)
        });
        cx.spawn(async move |this, cx| {
            let r = handle.await;
            let _ = this.update(cx, |app, cx| {
                app.sketch.busy = None;
                match r {
                    Ok(Ok(Some(proposal))) if proposal.current(app.backend.studio(), &app.sketch) => {
                        app.sketch.cleanup = Some(proposal);
                    }
                    Ok(Ok(Some(_))) => app.backend.log(Level::Warn, "sketch", "The cleanup was for an earlier sketch."),
                    Ok(Ok(None)) => app.backend.log(Level::Info, "sketch", "Cleanup returned the same tiles."),
                    Ok(Err(e)) => app.backend.log(Level::Error, "sketch", format!("{e:#}")),
                    Err(e) => app.backend.log(Level::Error, "sketch", format!("{e}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn sketch_apply_cleanup(&mut self, cx: &mut Context<Self>) {
        let Some(proposal) = self.sketch.cleanup.take() else { return };
        if !proposal.current(self.backend.studio(), &self.sketch) {
            self.backend.log(Level::Warn, "sketch", "The cleanup was for an earlier sketch.");
            cx.notify();
            return;
        }
        if let Some(editor) = self.sketch.editor.as_mut() {
            match editor.replace(&proposal.after) {
                Ok(()) => self.sketch.changed(),
                Err(error) => self.backend.log(Level::Error, "sketch", format!("{error:#}")),
            }
        }
        cx.notify();
    }

    fn sketch_decorate(&mut self, role: Role) {
        let (Some(studio), Some(ed)) = (self.backend.studio(), self.sketch.editor.as_ref()) else { return };
        let s = ed.to_sketch();
        let b = self.backend.clone();
        self.backend.spawn("sketch", async move {
            let idea = studio.sketch_decorate(&s, role)?;
            b.log(Level::Info, "sketch", format!("{idea}: {} is decorating level {}", role.display_name(), ls::stem(&s.name)));
            Ok(())
        });
    }

    fn sketch_build(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Some(Ok(ex))) = (self.sketch.root.clone(), self.sketch.export.clone()) else { return };
        if !ex.layout.validation.ok {
            self.backend.log(Level::Warn, "sketch", format!("fix the sketch first: {}", ex.layout.validation.issues.join("; ")));
            return;
        }
        let stem = self.sketch.editor.as_ref().map(|e| ls::stem(&e.name)).unwrap_or_else(|| "Sketch".into());
        let mode = self.sketch.mode;
        self.start_level_build(root, ex.layout, stem, mode, cx);
    }

    pub(super) fn sketch_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        self.sketch_load_list(cx);
        self.sketch.refresh_export();
        let intro = div().text_xs().text_color(rgb(MUTED)).child(
            "Paint a level, or import a photo of one you drew on paper. The same checks as the level generator run as you draw (goal reachable, every enemy/pickup reachable, pacing by distance). Build it in Unity as a blockout, ProBuilder or 2D Tilemap — or send it to an agent to decorate. Agents use the level_sketch tool.",
        );
        if self.sketch.root.is_none() {
            return div().flex().flex_col().gap_1().child(intro).child(div().text_xs().text_color(rgb(MUTED)).child("Open a project first.")).into_any_element();
        }
        let ui = &self.sketch;
        let toggle = |id: String, label: String, on: bool| button(SharedString::from(id), label, if on { ACCENT } else { MUTED });

        // files
        let mut files = div().flex().flex_wrap().gap_1().items_center().child(div().text_xs().text_color(rgb(MUTED)).child("Sketches:"));
        for n in ui.names.clone() {
            let on = ui.editor.as_ref().is_some_and(|e| ls::stem(&e.name) == n);
            let n2 = n.clone();
            files = files.child(toggle(format!("sk-open-{n}"), n, on).on_click(cx.listener(move |this, _, _, cx| {
                this.sketch_open(&n2, cx);
                cx.notify();
            })));
        }
        let mut sizes = div().flex().flex_wrap().gap_1();
        for (i, (label, w, h)) in SIZES.iter().enumerate() {
            sizes = sizes.child(toggle(format!("sk-size-{i}"), format!("{label} {w}×{h}"), ui.size == i).on_click(cx.listener(move |this, _, _, cx| {
                if this.sketch.editor.is_none() && this.sketch.size != i {
                    this.sketch_clear_import(cx);
                }
                this.sketch.size = i;
                cx.notify();
            })));
        }
        let import_scroll = sections.scroll.clone();
        let new_row = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .child(div().w(px(240.)).child(ui.name.clone()))
            .child(sizes)
            .child(primary("sk-new", "+ New sketch", OK).on_click(cx.listener(|this, _, _, cx| {
                this.sketch_new(cx);
                cx.notify();
            })))
            .child(button("sk-import", "🖼 Import drawing / photo", ACCENT).on_click(cx.listener(move |this, _, _, cx| this.sketch_import(import_scroll.clone(), cx))));

        let mut out = div().flex().flex_col().gap_1();

        if let Some(imp) = &ui.import {
            out = out.child(self.sketch_import_panel(imp, &sections, cx));
        }
        if let Some(proposal) = &ui.cleanup {
            out = out.child(self.sketch_cleanup_panel(proposal, &sections, cx));
        }

        let out = out.child(intro).child(section("SKETCHES")).child(files).child(new_row);

        let Some(ed) = self.sketch.editor.as_ref() else {
            return out.child(div().text_xs().text_color(rgb(MUTED)).child("Create a sketch or open one above.")).into_any_element();
        };
        let ui = &self.sketch;

        // palette + tools
        let mut palette = div().flex().flex_wrap().gap_1();
        for t in Tile::ALL {
            let on = ui.tile == t;
            palette = palette.child(
                div()
                    .id(SharedString::from(format!("sk-tile-{}", t.as_str())))
                    .flex()
                    .items_center()
                    .gap_0p5()
                    .px_1()
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(if on { ACCENT } else { BORDER }))
                    .cursor_pointer()
                    .child(div().w(px(12.)).h(px(12.)).rounded_sm().bg(rgb(t.color())).border_1().border_color(rgb(BORDER)))
                    .child(div().text_xs().text_color(rgb(if on { TEXT } else { MUTED })).child(format!("{} {}", t.glyph() as char, t.as_str())))
                    .tooltip(super::perf::tip(t.hint()))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.sketch.tile = t;
                        if this.sketch.tool == SketchTool::Height {
                            this.sketch.tool = SketchTool::Brush;
                        }
                        cx.notify();
                    })),
            );
        }
        let mut tools = div().flex().flex_wrap().gap_1().items_center();
        for t in SketchTool::ALL {
            tools = tools.child(toggle(format!("sk-tool-{:?}", t), t.label().into(), ui.tool == t).on_click(cx.listener(move |this, _, _, cx| {
                this.sketch.tool = t;
                cx.notify();
            })));
        }
        tools = tools
            .child(button("sk-b-", "−", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.sketch.brush = this.sketch.brush.saturating_sub(1).max(1);
                cx.notify();
            })))
            .child(div().text_xs().text_color(rgb(TEXT)).child(format!("brush {}", ui.brush)))
            .child(button("sk-b+", "+", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.sketch.brush = (this.sketch.brush + 1).min(9);
                cx.notify();
            })))
            .when(ui.tool == SketchTool::Height, |d| {
                d.child(button("sk-l-", "level −", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.sketch.level = this.sketch.level.saturating_sub(1);
                    cx.notify();
                })))
                .child(chip(format!("level {}", ui.level), WARN))
                .child(button("sk-l+", "level +", MUTED).on_click(cx.listener(|this, _, _, cx| {
                    this.sketch.level = (this.sketch.level + 1).min(9);
                    cx.notify();
                })))
            })
            .child(button("sk-undo", "↶ Undo", if ed.can_undo() { TEXT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                if let Some(e) = this.sketch.editor.as_mut() {
                    e.undo();
                }
                this.sketch.changed();
                cx.notify();
            })))
            .child(button("sk-redo", "↷ Redo", if ed.can_redo() { TEXT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
                if let Some(e) = this.sketch.editor.as_mut() {
                    e.redo();
                }
                this.sketch.changed();
                cx.notify();
            })))
            .child(button("sk-z-", "zoom −", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.sketch.zoom = (this.sketch.zoom - 2.0).max(6.0);
                cx.notify();
            })))
            .child(button("sk-z+", "zoom +", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.sketch.zoom = (this.sketch.zoom + 2.0).min(28.0);
                cx.notify();
            })))
            .child(toggle("sk-lv".into(), "show levels".into(), ui.show_levels).on_click(cx.listener(|this, _, _, cx| {
                this.sketch.show_levels = !this.sketch.show_levels;
                cx.notify();
            })))
            .when(ed.dirty, |d| d.child(primary("sk-save", "💾 Save", OK).on_click(cx.listener(|this, _, _, cx| {
                this.sketch_save();
                cx.notify();
            }))));

        // canvas
        let cell = ui.zoom;
        let preview: Vec<(usize, usize)> = match (ui.tool, ui.drag) {
            (SketchTool::Rect | SketchTool::Line, Some((a, b))) => preview_cells(ui.tool, a, b),
            _ => vec![],
        };
        let mut grid = div().flex().flex_col().bg(rgb(BG)).p_1();
        for y in 0..ed.height() {
            let mut row = div().flex();
            for x in 0..ed.width() {
                let t = ed.tile(x, y);
                let lvl = ed.level(x, y);
                let hot = preview.contains(&(x, y));
                let color = if hot { ui.tile.color() } else { t.color() };
                let lift = if t == Tile::Floor { (lvl as u32 * 0x0d0d0d).min(0x606060) } else { 0 };
                row = row.child(
                    div()
                        .w(px(cell))
                        .h(px(cell))
                        .flex_none()
                        .bg(rgb(color.saturating_add(lift)))
                        .border_r_1()
                        .border_b_1()
                        .border_color(rgb(if hot { WARN } else { PANEL }))
                        .when(ui.show_levels && lvl > 0 && cell >= 10.0, |d| d.child(div().text_size(px(cell * 0.6)).text_color(rgb(0x101010)).child(lvl.to_string())))
                        .on_mouse_down(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                            this.sketch_down(x, y);
                            cx.notify();
                        }))
                        .on_mouse_move(cx.listener(move |this, ev: &MouseMoveEvent, _, cx| {
                            if ev.pressed_button == Some(MouseButton::Left) && this.sketch.drag.is_some() {
                                this.sketch_move(x, y);
                                cx.notify();
                            }
                        }))
                        .on_mouse_up(MouseButton::Left, cx.listener(move |this, _, _, cx| {
                            this.sketch_up(x, y);
                            cx.notify();
                        })),
                );
            }
            grid = grid.child(row);
        }
        let canvas = div().id("sk-canvas").max_h(px(640.)).overflow_scroll().rounded_md().border_1().border_color(rgb(BORDER)).child(grid);

        // checks + pacing
        let checks = match &ui.export {
            None => div().into_any_element(),
            Some(Err(e)) => div().text_xs().text_color(rgb(ERR)).child(e.clone()).into_any_element(),
            Some(Ok(ex)) => {
                let v = &ex.layout.validation;
                let bars = |label: &str, vals: &[usize; 5], color: u32| {
                    let max = vals.iter().copied().max().unwrap_or(0).max(1) as f32;
                    div()
                        .flex()
                        .items_end()
                        .gap_1()
                        .child(div().w(px(70.)).text_xs().text_color(rgb(MUTED)).child(label.to_string()))
                        .children(vals.iter().map(move |&n| div().w(px(26.)).h(px(4. + 28. * n as f32 / max)).bg(rgb(color)).child(div().text_xs().text_color(rgb(0x101010)).child(if n > 0 { n.to_string() } else { String::new() }))))
                };
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_xs().text_color(rgb(if v.ok { OK } else { ERR })).child(ls::summary(ex)))
                    .children(ex.warnings.iter().map(|w| div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {w}"))))
                    .when(v.ok || v.goal_reachable, |d| {
                        d.child(div().text_xs().text_color(rgb(MUTED)).child("Pacing — markers by distance from the spawn (start → far end):"))
                            .child(bars("enemies", &ex.pacing.enemies, 0xD9534F))
                            .child(bars("pickups", &ex.pacing.pickups, 0xF2C230))
                            .child(bars("hazards", &ex.pacing.hazards, 0xE8590C))
                    })
                    .into_any_element()
            }
        };
        let valid = matches!(&ui.export, Some(Ok(ex)) if ex.layout.validation.ok);
        let mut modes = div().flex().flex_wrap().gap_1();
        for (id, label) in MODES {
            modes = modes.child(toggle(format!("sk-m-{id}"), label.into(), ui.mode == id).on_click(cx.listener(move |this, _, _, cx| {
                this.sketch.mode = id;
                cx.notify();
            })));
        }
        let stem = ls::stem(&ed.name);
        let ascii = ed.to_sketch().ascii();
        let building = ui.root.as_deref().is_some_and(|root| self.level_build_pending(root));
        let actions = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .items_center()
            .when(valid && !building, |d| d.child(primary("sk-build", format!("Build new Scenes/Levels/{stem}.unity"), OK).on_click(cx.listener(|this, _, _, cx| {
                if this.sketch.root.as_deref().is_some_and(|root| !this.level_build_pending(root))
                    && (!this.editor_visible() || this.editor_unobstructed())
                {
                    this.sketch_save();
                    this.sketch_build(cx);
                }
            }))))
            .when(building, |d| d.child(chip("Building in Unity…", MUTED)))
            .child(modes)
            .when(ui.busy.is_none(), |d| {
                d.when(ui.cleanup.is_none(), |d| {
                    d.child(button("sk-clean", "✨ Ask agent to clean up", ACCENT)
                        .on_click(cx.listener(|this, _, _, cx| this.sketch_cleanup(cx))))
                })
                    .when(valid, |d| {
                        d.child(button("sk-deco-us", "🎨 Decorate (Unity Systems)", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                            this.sketch_save();
                            this.sketch_decorate(Role::UnitySystems);
                            cx.notify();
                        })))
                        .child(button("sk-deco-3d", "🧱 Model a kit (3D Modeling)", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                            this.sketch_save();
                            this.sketch_decorate(Role::Modeling3d);
                            cx.notify();
                        })))
                    })
            })
            .when_some(ui.busy, |d, b| d.child(chip(b, WARN)))
            .child(button("sk-copy", "Copy ASCII", MUTED).on_click(cx.listener(move |_, _, _, cx| {
                cx.write_to_clipboard(gpui::ClipboardItem::new_string(ascii.clone()));
            })));

        out
            .child(sections.panel("Canvas")
                .child(section(format!("EDIT · {}{}", ed.name, if ed.dirty { " (unsaved)" } else { "" })))
                .child(palette)
                .child(tools)
                .child(canvas))
            .child(sections.panel("Checks")
                .child(checks))
            .child(sections.panel("Export")
                .child(actions)
                .children(self.level_build_report(cx))
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Build writes Assets/_Project/Levels/<Name>.level.json and builds it through the bridge (doors get a frame, water is a sunken volume off the NavMesh). Decorate starts a Quick-Edit-style task you review and merge as usual.",
            )))
            .into_any_element()
    }

    fn sketch_cleanup_panel(&self, proposal: &CleanupProposal, sections: &super::desk::Sections, cx: &mut Context<Self>) -> impl IntoElement {
        let width = proposal.before.width;
        let cell = (235.0 / width.max(proposal.before.height) as f32).min(10.0);
        let comparison = div().flex().flex_wrap().items_start().gap_2()
            .child(div().flex().flex_col().child(section("Current tiles"))
                .child(tile_preview(&proposal.before_tiles, width, cell, Some(&proposal.changes))))
            .child(div().flex().flex_col().child(section("Proposed tiles"))
                .child(tile_preview(&proposal.after_tiles, width, cell, Some(&proposal.changes))));
        let attached = self.backend.studio().is_some_and(|studio| proposal.owner.ptr_eq(&Arc::downgrade(&studio)));
        let actions = div().flex().flex_wrap().items_center().gap_1()
            .when(attached, |d| d.child(primary("sk-clean-apply", "Apply cleanup", OK)
                .on_click(cx.listener(|this, _, _, cx| this.sketch_apply_cleanup(cx)))))
            .when(!attached, |d| d.child(div().text_xs().text_color(rgb(WARN)).child("This proposal belongs to an earlier Studio session.")))
            .child(button("sk-clean-discard", "Discard", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.sketch.cleanup = None;
                cx.notify();
            })));
        div().flex().flex_col().gap_2().p_2().rounded_md().border_1().border_color(rgb(ACCENT))
            .child(sections.heading("Review cleanup", "Review cleanup"))
            .child(chip(format!("{} changed tiles", proposal.count), ACCENT))
            .child(comparison)
            .child(div().text_xs().text_color(rgb(MUTED)).child(proposal.validation.clone()))
            .child(actions)
    }

    fn sketch_import_panel(&self, imp: &ImportState, sections: &super::desk::Sections, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rows = div().flex().flex_col().gap_0p5();
        for (i, c) in imp.clustered.palette.iter().enumerate() {
            let current = imp.mapping.get(i).copied().unwrap_or(Tile::Floor);
            let mut picks = div().flex().flex_wrap().gap_0p5();
            for t in [Tile::Floor, Tile::Wall, Tile::Empty, Tile::Water, Tile::Pit, Tile::Door, Tile::Hazard, Tile::Spawn, Tile::Goal, Tile::Enemy, Tile::Pickup] {
                picks = picks.child(
                    button(SharedString::from(format!("sk-map-{i}-{}", t.as_str())), t.as_str(), if t == current { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(m) = this.sketch.import.as_mut().and_then(|imp| imp.mapping.get_mut(i)) {
                            *m = t;
                        }
                        cx.notify();
                    })),
                );
            }
            rows = rows.child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(div().w(px(18.)).h(px(18.)).rounded_sm().bg(rgb(((c.rgb[0] as u32) << 16) | ((c.rgb[1] as u32) << 8) | c.rgb[2] as u32)).border_1().border_color(rgb(BORDER)))
                    .child(div().w(px(110.)).text_xs().text_color(rgb(TEXT)).child(format!("{} · {:.0}%", c.hex, c.share * 100.0)))
                    .child(picks),
            );
        }
        let (w, h) = (imp.clustered.width, imp.clustered.height);
        let proposal = imp.proposal("Preview").and_then(|s| s.cells());
        let cell = (216.0 / w.max(h).max(1) as f32).min(10.0);
        let mut grid = div().flex().flex_col().gap_1().p_2().bg(rgb(BG)).rounded_md()
            .child(section("Mapped tiles"));
        match &proposal {
            Ok(tiles) => {
                grid = grid.child(tile_preview(tiles, w, cell, None));
            }
            Err(e) => grid = grid.child(div().text_xs().text_color(rgb(MUTED)).child(format!("{e:#}"))),
        }
        let source = div().flex().flex_col().gap_1().p_2().bg(rgb(BG)).rounded_md()
            .w(px((w as f32 * cell).max(160.0)))
            .child(section("Source drawing"))
            .child(img(imp.preview.clone()).w_full().h(px((h as f32 * cell).clamp(105.0, 192.0))).object_fit(ObjectFit::Contain));
        let apply = if proposal.is_ok() {
            primary("sk-imp-ok", "Use mapped tiles", OK).on_click(cx.listener(|this, _, _, cx| {
                this.sketch_apply_import(cx);
                cx.notify();
            })).into_any_element()
        } else {
            div().into_any_element()
        };
        div()
            .flex()
            .flex_col()
            .gap_1()
            .p_1()
            .rounded_md()
            .border_1()
            .border_color(rgb(ACCENT))
            .child(sections.heading("Review import", format!("{} · {}×{} tiles", imp.image.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(), w, h)))
            .child(div().flex().flex_wrap().items_start().gap_2().child(source).child(grid))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .flex_wrap()
                    .child(apply)
                    .child(button("sk-imp-no", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.sketch_clear_import(cx);
                        cx.notify();
                    }))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .flex_wrap()
                    .child(section(format!("Map {} colours", imp.clustered.palette.len())))
                    .child(button("sk-imp-k-", "Fewer colours", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.sketch_recluster(-1);
                        cx.notify();
                    })))
                    .child(button("sk-imp-k+", "More colours", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.sketch_recluster(1);
                        cx.notify();
                    }))),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child("Map each colour to a tile. Connected spawn, goal, enemy and pickup blobs each become one marker."))
            .child(rows)
    }
}

fn tile_preview(tiles: &[Tile], width: usize, cell: f32, changes: Option<&[bool]>) -> gpui::Div {
    let mut grid = div().flex().flex_col();
    for (y, tiles) in tiles.chunks_exact(width).enumerate() {
        let mut row = div().flex();
        for (x, tile) in tiles.iter().enumerate() {
            let changed = changes.and_then(|bits| bits.get(y * width + x)).copied() == Some(true);
            row = row.child(div().w(px(cell)).h(px(cell)).flex_none().bg(rgb(tile.color()))
                .when(changed, |d| d.border_1().border_color(rgb(ACCENT))));
        }
        grid = grid.child(row);
    }
    grid
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_preview_is_inert_until_apply_and_rejects_stale_revisions() {
        let before = Sketch::new("Room", 12, 8).unwrap();
        let mut editor = SketchEditor::new(&before).unwrap();
        let mut after = before.clone();
        after.rows[2].replace_range(2..3, "S");
        assert!(CleanupProposal::new(Weak::new(), 1, before.clone(), before.clone())
            .unwrap().is_none());
        let proposal = CleanupProposal::new(Weak::new(), 1, before.clone(), after.clone())
            .unwrap().unwrap();
        assert_eq!(proposal.count, 1);
        assert!(proposal.changes[2 * before.width + 2]);
        assert_eq!(editor.to_sketch(), before);
        assert!(proposal.matches_revision(1, &editor));
        assert!(!proposal.matches_revision(2, &editor));

        editor.replace(&proposal.after).unwrap();
        assert_eq!(editor.to_sketch().rows, after.rows);
        assert!(!proposal.matches_revision(1, &editor));
        assert!(editor.undo());
        assert_eq!(editor.to_sketch(), before);
        assert!(!proposal.matches_revision(3, &editor));
    }

    #[test]
    fn import_reuses_the_selected_drawing_and_applies_the_preview_as_one_undo() -> anyhow::Result<()> {
        let dir = tempfile::tempdir()?;
        let drawing = dir.path().join("spawn.png");
        let original = image::Rgba([24, 188, 75, 255]);
        image::RgbaImage::from_pixel(48, 32, original).save(&drawing)?;
        let mut import = ImportState::load(drawing.clone(), 24, 16)?;
        image::RgbaImage::from_pixel(48, 32, image::Rgba([245, 5, 12, 255])).save(&drawing)?;

        import.recluster(1)?;
        assert_eq!(import.clustered.palette[0].rgb, [24, 188, 75]);
        import.mapping.fill(Tile::Spawn);
        let preview = import.proposal("Preview")?;
        let tiles = preview.cells()?;
        assert_eq!(tiles.iter().filter(|tile| **tile == Tile::Spawn).count(), 1);

        let initial = Sketch::new("Level", 24, 16)?;
        let mut editor = SketchEditor::new(&initial)?;
        editor.replace(&import.proposal("Level")?)?;
        assert_eq!(editor.to_sketch().rows, preview.rows);
        editor.undo();
        assert_eq!(editor.to_sketch().rows, initial.rows);
        Ok(())
    }

    #[test]
    fn previews_follow_the_tool() {
        assert_eq!(preview_cells(SketchTool::Rect, (1, 1), (2, 2)).len(), 4);
        assert_eq!(preview_cells(SketchTool::Line, (0, 0), (3, 0)), vec![(0, 0), (1, 0), (2, 0), (3, 0)]);
        assert_eq!(preview_cells(SketchTool::Brush, (0, 0), (5, 5)), vec![(5, 5)]);
    }
}
