//! Levels tab: generate a layout (BSP / cave / WFC / 3D graybox) with a seed, preview it as a
//! coloured grid with its pacing curve, regenerate, and build it in Unity through the bridge
//! (`level_build_new`) into `Assets/_Project/Scenes/Levels/<Name>.unity`.

use super::{StudioApp, Tab};
use super::editor::{OutputScope, PreviewScope};
use crate::backend::Backend;
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use anyhow::{bail, ensure, Context as _, Result};
use gpui::{canvas, div, point, prelude::*, px, rgb, size, Bounds, Context, Div, Entity,
    FocusHandle, Pixels, SharedString, Stateful, Window};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use std::time::Duration;
use studio_core::editor_session::EditorSession;
use studio_core::engine::Studio;
use studio_core::events::{Level, StudioEvent};
use studio_core::levelgen::{self, grid::Terrain, DifficultyCurve, GenParams, LevelKind, Layout, MarkerKind, RoomRole};
use studio_core::unity::{CallOptions, UnityBridge};
use studio_core::tool_preview::Asset;

const SIZES: [(&str, usize, usize); 3] = [("Small", 32, 20), ("Medium", 48, 32), ("Large", 72, 44)];
const MODES: [(&str, &str); 3] = [("blockout", "3D blockout"), ("probuilder", "ProBuilder"), ("tilemap", "2D Tilemap")];

pub struct LevelGenUi {
    pub kind: LevelKind,
    pub size: usize,
    pub seed: u64,
    pub rooms: Option<usize>,
    pub curve: DifficultyCurve,
    pub density: f32,
    pub mode: &'static str,
    pub name: Entity<TextInput>,
    pub layout: Option<Result<Layout, String>>,
    pub busy: bool,
    revision: u64,
    map: Option<Arc<LevelMap>>,
    show_route: bool,
    route_focus: FocusHandle,
    pending_builds: BTreeSet<PathBuf>,
    last_build: Option<Arc<LevelBuildAttempt>>,
}

impl LevelGenUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            kind: LevelKind::Bsp,
            size: 1,
            seed: 1,
            rooms: None,
            curve: DifficultyCurve::Standard,
            density: 1.0,
            mode: "blockout",
            name: cx.new(|cx| TextInput::new(cx, "Level name (e.g. Crypt_01)", false)),
            layout: None,
            busy: false,
            revision: 0,
            map: None,
            show_route: false,
            route_focus: cx.focus_handle().tab_index(0).tab_stop(true),
            pending_builds: BTreeSet::new(),
            last_build: None,
        }
    }

    pub fn params(&self) -> GenParams {
        let (_, mut w, mut h) = SIZES[self.size.min(SIZES.len() - 1)];
        if self.kind == LevelKind::Wfc {
            w = w.min(levelgen::MAX_WFC_SIZE);
            h = h.min(levelgen::MAX_WFC_SIZE);
        }
        let mut p = GenParams::new(self.kind, w, h, self.seed);
        p.rooms = self.rooms;
        p.difficulty_curve = self.curve.clone();
        p.enemy_density = Some(self.density);
        p
    }
}

struct LevelBuildAttempt {
    owner: Weak<Studio>,
    source: Tab,
    stem: String,
    mode: &'static str,
    title: &'static str,
    detail: String,
    map: Option<Asset>,
}

struct LevelBuildReceipt {
    detail: String,
    map: Option<Asset>,
}

/// Fill colour of one preview cell (`level` brightens raised floors).
pub fn cell_color(c: u8, level: u8) -> Option<u32> {
    Some(match c {
        b'#' => 0x47576a,
        b'.' | b'_' => {
            let base = 0x8893a0u32;
            let lift = (level as u32 * 0x161616).min(0x707070);
            base + lift
        }
        b'/' => 0xB48A4F,
        b'D' => 0xC1A27C,
        b'~' => 0x356F92,
        b'S' => 0x3CB371,
        b'G' => 0x4A90E2,
        b'E' => 0xD9534F,
        b'P' => 0xF2C230,
        b'^' => 0xE8590C,
        _ => return None,
    })
}

/// File/scene stem for the level name (defaults to `<kind>_<seed>`).
pub fn level_stem(name: &str, layout: &Layout) -> String {
    let n = name.trim();
    if n.is_empty() {
        format!("{}_{}", layout.kind.as_str(), layout.seed)
    } else {
        studio_core::shader::file_stem(n)
    }
}

impl StudioApp {
    fn regenerate_level(&mut self, cx: &mut Context<Self>) {
        let p = self.levelgen.params();
        self.levelgen.busy = true;
        self.levelgen.map = None;
        self.levelgen.revision = self.levelgen.revision.wrapping_add(1);
        let revision = self.levelgen.revision;
        let task = cx.background_executor().spawn(async move {
            levelgen::generate(&p)
                .and_then(|layout| Ok((LevelMap::new(&layout)?, layout)))
                .map_err(|e| format!("{e:#}"))
        });
        cx.spawn(async move |this, cx| {
            let r = task.await;
            let _ = this.update(cx, |app, cx| {
                if revision != app.levelgen.revision { return; }
                app.levelgen.layout = Some(r.map(|(map, layout)| {
                    app.levelgen.map = Some(Arc::new(map));
                    layout
                }));
                app.levelgen.busy = false;
                cx.notify();
            });
        })
        .detach();
    }

    fn build_level(&mut self, revision: u64, cx: &mut Context<Self>) {
        if self.levelgen.busy || self.levelgen.revision != revision {
            return;
        }
        let Some(root) = self.backend.studio().map(|s| s.paths.root.clone()) else {
            self.backend.log(Level::Warn, "level", "open a project first");
            return;
        };
        let Some(Ok(layout)) = self.levelgen.layout.clone() else { return };
        let stem = level_stem(&self.levelgen.name.read(cx).text, &layout);
        let mode = self.levelgen.mode;
        self.start_level_build(root, layout, stem, mode, cx);
    }

    pub(super) fn level_build_pending(&self, root: &Path) -> bool {
        self.levelgen.pending_builds.contains(root)
    }

    pub(super) fn start_level_build(
        &mut self,
        root: PathBuf,
        layout: Layout,
        stem: String,
        mode: &'static str,
        cx: &mut Context<Self>,
    ) {
        let Some(studio) = self.backend.studio().filter(|studio| studio.paths.root == root) else {
            return;
        };
        if self.editor_visible() && !self.editor_unobstructed() {
            return;
        }
        if !self.levelgen.pending_builds.insert(root.clone()) {
            return;
        }
        let owner = Arc::downgrade(&studio);
        let source = self.tab;
        self.levelgen.last_build = None;
        let backend = self.backend.clone();
        backend.log(Level::Info, "level", format!("building {stem} in Unity ({mode})…"));
        self.env_bg(build_in_unity(backend, root.clone(), layout, stem.clone(), mode), cx, move |app, result, _| {
            app.levelgen.pending_builds.remove(&root);
            let (title, detail, map) = match result {
                Ok(receipt) => ("Level built", receipt.detail, receipt.map),
                Err(error) => {
                    let message = format!("{error:#}");
                    app.backend.log(Level::Warn, "level", message.clone());
                    ("Level build unsuccessful", message, None)
                }
            };
            if app.backend.studio().is_some_and(|current| owner.ptr_eq(&Arc::downgrade(&current))) {
                let _ = app.backend.tx.try_send(StudioEvent::Toast { title: title.into(), body: detail.clone() });
                app.levelgen.last_build = Some(Arc::new(LevelBuildAttempt { owner, source, stem, mode, title, detail, map }));
            }
        });
        cx.notify();
    }

    pub(super) fn level_build_report(&self, cx: &Context<Self>) -> Option<Div> {
        let build = self.levelgen.last_build.as_ref()?;
        if build.source != self.tab || !self.backend.studio().is_some_and(|studio| {
            build.owner.ptr_eq(&Arc::downgrade(&studio))
                && !self.level_build_pending(&studio.paths.root)
        }) {
            return None;
        }
        let mode = MODES.iter().find(|(id, _)| *id == build.mode)
            .map_or(build.mode, |(_, title)| *title);
        let mut report = div().flex().flex_col().min_w_0().gap_1().p_2().rounded_md().bg(rgb(PANEL2))
            .child(section(format!("{} · {} · {mode}", build.title, build.stem)))
            .child(div().text_xs().text_color(rgb(TEXT)).child(build.detail.clone()));
        if let Some(map) = build.map.as_ref().filter(|_| self.editor_visible()) {
            let map = map.clone();
            let attempt = Arc::downgrade(build);
            let scope = OutputScope::capture(self);
            report = report.child(div().flex().child(
                button("level-build-review-map", "Inspect saved level map", ACCENT)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if app.editor_visible() && app.editor_unobstructed()
                            && scope.as_ref().is_some_and(|scope| scope.current(app))
                            && app.levelgen.last_build.as_ref().is_some_and(|current| {
                                current.source == app.tab && attempt.ptr_eq(&Arc::downgrade(current))
                            })
                        {
                            app.inspect_saved_capture(vec![map.clone()], "Unity level layout", cx);
                        }
                    })),
            ));
        }
        Some(report)
    }

    pub(super) fn levels_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let wide = self.nav.window_width >= 1200.;
        if self.levelgen.layout.is_none() && !self.levelgen.busy {
            self.regenerate_level(cx);
        }
        let ui = &self.levelgen;
        let toggle = |id: SharedString, label: String, on: bool| button(id, label, if on { ACCENT } else { MUTED });
        let mut kinds = div().flex().flex_wrap().gap_1();
        for k in LevelKind::ALL {
            kinds = kinds.child(toggle(SharedString::from(format!("lg-k-{}", k.as_str())), k.title().into(), ui.kind == k).on_click(cx.listener(move |this, _, _, cx| {
                this.levelgen.kind = k;
                this.regenerate_level(cx);
            })));
        }
        let mut sizes = div().flex().flex_wrap().gap_1();
        for (i, (label, w, h)) in SIZES.iter().enumerate() {
            sizes = sizes.child(toggle(SharedString::from(format!("lg-s-{i}")), format!("{label} {w}×{h}"), ui.size == i).on_click(cx.listener(move |this, _, _, cx| {
                this.levelgen.size = i;
                this.regenerate_level(cx);
            })));
        }
        let mut curves = div().flex().flex_wrap().gap_1();
        for (label, c) in [("Standard pacing", DifficultyCurve::Standard), ("Linear", DifficultyCurve::Linear), ("Flat", DifficultyCurve::Flat)] {
            let on = ui.curve == c;
            curves = curves.child(toggle(SharedString::from(format!("lg-c-{label}")), label.into(), on).on_click(cx.listener(move |this, _, _, cx| {
                this.levelgen.curve = c.clone();
                this.regenerate_level(cx);
            })));
        }
        let mut density = div().flex().flex_wrap().gap_1();
        for (label, d) in [("No enemies", 0.0f32), ("Few", 0.5), ("Normal", 1.0), ("Many", 2.0)] {
            density = density.child(toggle(SharedString::from(format!("lg-d-{label}")), label.into(), (ui.density - d).abs() < 0.01).on_click(cx.listener(move |this, _, _, cx| {
                this.levelgen.density = d;
                this.regenerate_level(cx);
            })));
        }
        let rooms_label = ui.rooms.map(|r| format!("Rooms/zones: {r}")).unwrap_or_else(|| "Rooms/zones: auto".into());
        let seed_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(primary("lg-new", "Randomize seed", OK).on_click(cx.listener(|this, _, _, cx| {
                let next = studio_core::levelgen::rng::Rng::new(this.levelgen.seed ^ std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(7)).next_u64() % 1_000_000;
                this.levelgen.seed = next;
                this.regenerate_level(cx);
            })))
            .child(button("lg-prev", "Previous", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.levelgen.seed = this.levelgen.seed.saturating_sub(1);
                this.regenerate_level(cx);
            })))
            .child(div().text_xs().text_color(rgb(TEXT)).child(format!("seed {}", ui.seed)))
            .child(button("lg-next", "Next", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.levelgen.seed = this.levelgen.seed.wrapping_add(1);
                this.regenerate_level(cx);
            })))
            .child(button("lg-r-", "−", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.levelgen.rooms = match this.levelgen.rooms {
                    None => Some(6),
                    Some(r) if r <= 2 => None,
                    Some(r) => Some(r - 1),
                };
                this.regenerate_level(cx);
            })))
            .child(div().text_xs().text_color(rgb(MUTED)).child(rooms_label))
            .child(button("lg-r+", "+", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.levelgen.rooms = Some(this.levelgen.rooms.map(|r| (r + 1).min(40)).unwrap_or(8));
                this.regenerate_level(cx);
            })));

        let mut modes = div().flex().flex_wrap().gap_1();
        for (id, label) in MODES {
            modes = modes.child(toggle(SharedString::from(format!("lg-m-{id}")), label.into(), ui.mode == id).on_click(cx.listener(move |this, _, _, cx| {
                this.levelgen.mode = id;
                cx.notify();
            })));
        }

        let body = match &ui.layout {
            _ if ui.busy => div().text_sm().text_color(rgb(MUTED)).child("Updating preview…").into_any_element(),
            None => div().text_xs().text_color(rgb(MUTED)).child("Generating…").into_any_element(),
            Some(Err(e)) => div().text_xs().text_color(rgb(ERR)).child(e.clone()).into_any_element(),
            Some(Ok(l)) => layout_view(l, self.level_map_preview(None, cx)).into_any_element(),
        };
        let stem = match &ui.layout {
            Some(Ok(l)) => level_stem(&ui.name.read(cx).text, l),
            _ => "Level".into(),
        };
        let building = self.backend.studio()
            .is_some_and(|studio| self.level_build_pending(&studio.paths.root));
        let can_build = matches!(&ui.layout, Some(Ok(_))) && !ui.busy && !building;
        let revision = ui.revision;
        let ascii = match &ui.layout {
            _ if ui.busy => None,
            Some(Ok(l)) => Some(format!("{}\n{}", l.summary(), l.ascii())),
            _ => None,
        };

        let controls = sections.panel("Layout")
            .child(crate::app::desk::caption("Layout type"))
            .child(kinds)
            .child(crate::app::desk::caption("Map size"))
            .child(sizes)
            .child(crate::app::desk::caption("Difficulty curve"))
            .child(curves)
            .child(crate::app::desk::caption("Enemy density"))
            .child(density)
            .child(seed_row);
        let preview = sections.panel("Map preview").child(body);
        let (first, second) = if wide { (controls, preview) } else { (preview, controls) };
        div().flex().flex_col().gap_3()
            .child(crate::app::desk::pair(wide, first, second))
            .child(sections.panel("Build in Unity")
                .child(crate::app::desk::caption("Scene name"))
                .child(ui.name.clone())
                .child(crate::app::desk::caption("Use a new name. Builds open a new scene and save its reviewed map in Project."))
                .child(crate::app::desk::caption("Build mode"))
                .child(modes)
                .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .when(can_build, |d| {
                        d.child(primary("lg-build", format!("Build new Scenes/Levels/{stem}.unity"), OK).on_click(cx.listener(move |this, _, _, cx| this.build_level(revision, cx))))
                    })
                    .when(building, |d| d.child(chip("Building in Unity…", MUTED)))
                    .when_some(ascii, |d, text| {
                        d.child(button("lg-copy", "Copy ASCII", ACCENT).on_click(cx.listener(move |_, _, _, cx| {
                            cx.write_to_clipboard(gpui::ClipboardItem::new_string(text.clone()));
                        })))
                    }),
            )
                .children(self.level_build_report(cx))
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Writes Assets/_Project/Levels/<Name>.level.json and opens/creates the level scene in the connected Editor (refuses if another open scene has unsaved changes). 3D builds are re-checked on a temporary NavMesh; with AI Navigation installed a NavMesh is baked too.",
            )))
    }

    pub(super) fn levels_dock_preview(&self, scope: &PreviewScope, cx: &Context<Self>) -> Div {
        let body = map_column();
        if self.levelgen.busy {
            return body.child("Updating map preview…");
        }
        match &self.levelgen.layout {
            Some(Ok(layout)) => body
                .child(div().text_color(rgb(TEXT)).child(layout.summary()))
                .child(self.level_map_preview(Some(scope), cx)),
            Some(Err(error)) => body.text_color(rgb(ERR)).child(error.clone()),
            None => body.child("Open Levels controls to generate a layout."),
        }
    }

    fn level_map_preview(&self, scope: Option<&PreviewScope>, cx: &Context<Self>) -> Div {
        let body = map_column();
        let Some(map) = self.levelgen.map.clone() else { return body };
        let show = self.levelgen.show_route;
        let Some(steps) = map.route_steps() else {
            return body.child(map.view(false, 172.)).child("No reachable spawn-to-goal route.");
        };
        let scope = scope.cloned();
        let revision = self.levelgen.revision;
        let toggle = move |app: &mut Self, w: &mut Window, cx: &mut Context<Self>| {
            if !app.levelgen.busy
                && app.levelgen.revision == revision
                && scope.as_ref().map_or(app.tab == super::Tab::Levels, |scope| scope.current(app, w, cx))
            {
                app.levelgen.show_route = !app.levelgen.show_route;
                cx.notify();
            }
        };
        body.child(div().flex().flex_wrap().items_center().gap_2()
            .child(route_button("lg-route", show, &self.levelgen.route_focus, toggle, cx))
            .child(format!("Spawn → goal · {steps} steps")))
            .child(map.view(show, 172.))
    }
}

pub(in crate::app) fn route_button(
    id: &'static str,
    show: bool,
    focus: &FocusHandle,
    toggle: impl Fn(&mut StudioApp, &mut Window, &mut Context<StudioApp>) + 'static,
    cx: &Context<StudioApp>,
) -> Stateful<Div> {
    let focus_on_click = focus.clone();
    // GPUI dispatches a click on Enter or Space release for a focused button.
    button(id, if show { "Hide route" } else { "Show route" }, if show { ACCENT } else { MUTED })
        .track_focus(focus)
        .focus(|d| d.border_color(rgb(ACCENT)).bg(rgb(PANEL2)))
        .on_click(cx.listener(move |app, event: &gpui::ClickEvent, w, cx| {
            cx.stop_propagation();
            if !event.is_keyboard() {
                w.focus(&focus_on_click, cx);
            }
            toggle(app, w, cx);
        }))
}

fn map_column() -> Div {
    div().flex().flex_col().min_w_0().gap_2().text_xs().text_color(rgb(MUTED))
}

pub(in crate::app) use studio_core::levelgen::SAVED_LEVEL_PREVIEW_LIMIT;

pub(in crate::app) fn is_saved_level(path: &Path) -> bool {
    path.file_name().is_some_and(|name| {
        name.to_string_lossy().to_ascii_lowercase().ends_with(".level.json")
    })
}

pub(in crate::app) struct LevelMap {
    width: usize,
    height: usize,
    colors: Vec<Option<u32>>,
    route: Vec<(usize, usize)>,
}

impl LevelMap {
    pub(in crate::app) fn new(layout: &Layout) -> Result<Self> {
        let grid = layout.to_grid()?;
        let heights = layout.height_cells()?;
        let colors = grid.cells.iter().copied().enumerate()
            .map(|(i, glyph)| cell_color(glyph, heights.as_ref().map_or(0, |h| h[i])))
            .collect();
        let marker = |kind: MarkerKind| {
            let mut matches = layout.markers.iter().filter(|m| m.kind == kind);
            let m = matches.next()?;
            (matches.next().is_none() && m.x < grid.w && m.y < grid.h
                && grid.get(m.x, m.y) == kind.glyph()).then_some((m.x, m.y))
        };
        let route = marker(MarkerKind::Spawn).zip(marker(MarkerKind::Goal))
            .and_then(|(start, goal)| Terrain::new(&grid, heights.as_deref(), &layout.ramps).path(start, goal))
            .unwrap_or_default();
        Ok(Self { width: grid.w, height: grid.h, colors, route })
    }

    pub(in crate::app) fn saved(bytes: &[u8]) -> Result<(Self, u64)> {
        let layout: Layout = serde_json::from_slice(bytes)?;
        anyhow::ensure!(layout.version == 1, "Unsupported level format");
        let limit = levelgen::MAX_SIZE;
        anyhow::ensure!(
            (1..=limit).contains(&layout.width)
                && (1..=limit).contains(&layout.height)
                && layout.grid.len() == layout.height
                && layout.grid.iter().all(|row| row.len() <= layout.width),
            "Level grid is outside preview limits",
        );
        anyhow::ensure!(layout.ramps.iter().all(|r| r.from < 9), "Invalid ramp height");
        Ok((Self::new(&layout)?, layout.used_seed))
    }

    pub(in crate::app) fn route_steps(&self) -> Option<usize> {
        self.route.len().checked_sub(1)
    }

    pub(in crate::app) fn dimensions(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    pub(in crate::app) fn view(self: Arc<Self>, show_route: bool, height: f32) -> impl IntoElement {
        let inset = 6.;
        div().w_full().h(px(height)).flex_none().bg(rgb(BG)).child(canvas(
            |_, _, _| (),
            move |bounds: Bounds<Pixels>, (), w, _| {
                let (width, height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
                let cell = ((width - 2. * inset) / self.width as f32)
                    .min((height - 2. * inset) / self.height as f32);
                if cell <= 0. { return; }
                let origin = bounds.origin + point(
                    px((width - self.width as f32 * cell) / 2.),
                    px((height - self.height as f32 * cell) / 2.),
                );
                let center = |x: usize, y: usize| origin + point(
                    px((x as f32 + 0.5) * cell), px((y as f32 + 0.5) * cell),
                );
                for (i, &color) in self.colors.iter().enumerate() {
                    if let Some(color) = color {
                        let top = origin + point(px((i % self.width) as f32 * cell), px((i / self.width) as f32 * cell));
                        w.paint_quad(gpui::fill(Bounds::new(top, size(px(cell), px(cell))), rgb(color)));
                    }
                }
                if let (true, Some((&start, rest))) = (show_route, self.route.split_first()) {
                    let mut path = gpui::PathBuilder::stroke(px((cell * 0.4).max(1.)));
                    path.move_to(center(start.0, start.1));
                    for &(x, y) in rest {
                        path.line_to(center(x, y));
                    }
                    if let Ok(path) = path.build() {
                        w.paint_path(path, rgb(0xFFDEF5));
                    }
                }
            },
        ).size_full())
    }
}

fn layout_view(l: &Layout, map: Div) -> impl IntoElement {
    // pacing along the critical path
    let mut bars = div().flex().items_end().gap_0p5().h(px(44.));
    for id in &l.critical_path {
        if let Some(room) = l.rooms.iter().find(|r| r.id == *id) {
            let color = match room.role {
                RoomRole::Start => 0x3CB371,
                RoomRole::Goal => 0x4A90E2,
                _ => if room.difficulty >= 0.85 { 0xD9534F } else if room.difficulty >= 0.5 { 0xF2C230 } else { 0x8F9399 },
            };
            bars = bars.child(div().w(px(10.)).h(px(4. + 40. * room.difficulty)).bg(rgb(color)));
        }
    }
    let v = &l.validation;
    let legend = div()
        .flex()
        .flex_wrap()
        .gap_1()
        .child(chip("# wall", MUTED))
        .child(chip(". floor", TEXT))
        .child(chip("/ ramp", 0xB48A4F))
        .child(chip("S spawn", OK))
        .child(chip("G goal", BLUE))
        .child(chip("E enemy", ERR))
        .child(chip("P pickup", 0xF2C230))
        .child(chip("^ hazard", 0xE8590C));
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(map)
        .child(div().text_xs().text_color(rgb(TEXT)).child(l.summary()))
        .child(legend)
        .child(div().text_xs().text_color(rgb(MUTED)).child("Pacing along the critical path (spawn → goal):"))
        .child(bars)
        .child(div().text_xs().text_color(rgb(if v.ok { OK } else { ERR })).child(if v.ok {
            format!("✓ reachable: goal in {} steps, {} markers checked (attempt {})", v.path_length.unwrap_or(0), l.markers.len(), v.attempts)
        } else {
            format!("✗ {}", v.issues.join("; "))
        }))
}

/// Build exactly the reviewed layout in an unused destination (explicit click only).
async fn build_in_unity(b: Arc<Backend>, root: PathBuf, layout: Layout, stem: String, mode: &'static str) -> Result<LevelBuildReceipt> {
    let root = root.canonicalize()?;
    let session = EditorSession::attach(&root).await
        .context("Connect the matching Unity Editor before building a level")?;
    if !session.supports("level_new_destination") || !session.supports("level_build_new") {
        bail!("Update AgentBridge in this project to build a new level from MAGS. The map preview is still available.");
    }
    session.reconcile_pending_writes()?;
    let bridge = UnityBridge::new(&root, None);
    let mut opts = CallOptions { timeout: Duration::from_secs(8), role: "studio".into(), allow_batch: false };
    let ready = bridge.call_live("level_new_destination", serde_json::json!({ "stem": stem }), &opts)
        .await?.into_result()?;
    let scene = format!("Assets/_Project/Scenes/Levels/{stem}.unity");
    let json_rel = format!("Assets/_Project/Levels/{stem}.level.json");
    ensure!(ready["scene"] == scene && ready["layout"] == json_rel, "Unity reported another build destination");
    let epoch = ready["editorEpoch"].as_str().filter(|epoch| !epoch.is_empty())
        .context("Unity did not identify the level build session")?;
    session.validate().context("Unity changed before the build. Reconnect and review the destination")?;
    opts.timeout = Duration::from_secs(600);
    let args = serde_json::json!({ "layout": layout, "mode": mode, "stem": stem, "editorEpoch": epoch });
    let response = match bridge.call_interactive("level_build_new", args, &opts).await {
        Err(error) if EditorSession::write_outcome_unconfirmed(&error) => {
            return Err(error.context(
                "Level build unconfirmed. Check the destination in Unity and reconnect for the original receipt.",
            ));
        }
        result => result?,
    };
    let r = response.into_result()?;
    ensure!(r["saved"] == true && r["scene"] == scene, "Unity did not confirm the reviewed scene was saved");
    if r["layout"] != json_rel {
        let reason = r["layoutError"].as_str().unwrap_or("Unity returned no saved map");
        bail!("{scene} was saved, but the level map was not confirmed: {reason}");
    }
    let nav = navmesh_report(&r["navmesh"]);
    let map = r["layoutSha256"].as_str()
        .filter(|sha| sha.len() == 64 && sha.bytes().all(|byte| byte.is_ascii_hexdigit()))
        .map(|sha| Asset { relative: json_rel.into(), sha256: sha.to_ascii_lowercase() });
    let mut detail = format!("{scene} · {nav}");
    if map.is_none() {
        detail.push_str(" · Open the map from Project. Unity did not report a saved map revision.");
    }
    b.log(Level::Info, "level", format!("built {scene}: {} objects · {nav} · {}", r["objects"], r["warnings"]));
    Ok(LevelBuildReceipt { detail, map })
}

fn navmesh_report(nav: &serde_json::Value) -> String {
    let reason = nav["reason"].as_str();
    match nav["ok"].as_bool() {
        Some(true) => match nav["goalPathMeters"].as_f64() {
            Some(meters) => format!("NavMesh: every marker reachable · {meters:.2} m to goal"),
            None => "NavMesh: every marker reachable".into(),
        },
        Some(false) => {
            if let Some(reason) = reason {
                return format!("NavMesh failed: {reason}");
            }
            let Some(markers) = nav["unreachable"].as_array().filter(|markers| !markers.is_empty()) else {
                return "NavMesh failed: no marker details in Unity’s response".into();
            };
            match markers.first().and_then(|marker| Some((
                marker["kind"].as_str()?, marker["x"].as_u64()?, marker["y"].as_u64()?,
                marker["reason"].as_str()?,
            ))) {
                Some((kind, x, y, why)) => format!("NavMesh: {} unreachable · {kind} at ({x}, {y}): {why}", markers.len()),
                None => format!("NavMesh: {} unreachable", markers.len()),
            }
        }
        None => reason.unwrap_or("NavMesh not checked").into(),
    }
}

#[cfg(test)]
fn write_layout(root: &Path, rel: &str, layout: &Layout) -> Result<()> {
    let path = root.join(rel);
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(&path, serde_json::to_string_pretty(layout)?)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_unreachable_spawn_and_first_divergent_marker() {
        let failed_spawn = serde_json::json!({"ok": false, "reason": "the spawn is not on the NavMesh"});
        assert_eq!(navmesh_report(&failed_spawn), "NavMesh failed: the spawn is not on the NavMesh");
        let failed_marker = serde_json::json!({"ok": false, "unreachable": [
            {"kind": "goal", "x": 2, "y": 8, "reason": "no path"},
        ]});
        assert_eq!(navmesh_report(&failed_marker), "NavMesh: 1 unreachable · goal at (2, 8): no path");
        assert_eq!(navmesh_report(&serde_json::json!({"ok": true, "goalPathMeters": 12})),
            "NavMesh: every marker reachable · 12.00 m to goal");
        assert_eq!(navmesh_report(&serde_json::Value::Null), "NavMesh not checked");
    }

    #[test]
    fn preview_routes_agree_with_layout_validation_and_stop_at_the_goal() {
        for kind in LevelKind::ALL {
            let layout = levelgen::generate(&GenParams::new(kind, 40, 30, 7)).unwrap();
            let map = LevelMap::new(&layout).unwrap();
            assert_eq!(map.route_steps(), layout.validation.path_length, "{kind:?}");
            for (kind, cell) in [(MarkerKind::Spawn, map.route.first()), (MarkerKind::Goal, map.route.last())] {
                let marker = layout.markers.iter().find(|marker| marker.kind == kind).unwrap();
                assert_eq!(cell, Some(&(marker.x, marker.y)));
            }
            let mut blocked = layout;
            blocked.grid.iter_mut().for_each(|row| *row = "#".repeat(blocked.width));
            assert!(LevelMap::new(&blocked).unwrap().route.is_empty());
        }
    }

    #[test]
    fn colours_and_names() {
        assert_eq!(cell_color(b' ', 0), None);
        assert!(cell_color(b'.', 2).unwrap() > cell_color(b'.', 0).unwrap(), "raised floors are brighter");
        let l = levelgen::generate(&GenParams::new(LevelKind::Cave, 24, 16, 4)).unwrap();
        assert_eq!(level_stem("", &l), "cave_4");
        assert_eq!(level_stem("crypt level 2", &l), "CryptLevel2");
        let tmp = std::env::temp_dir().join(format!("gds-levelgen-{}", std::process::id()));
        write_layout(&tmp, "Assets/_Project/Levels/X.level.json", &l).unwrap();
        let back: Layout = serde_json::from_str(&std::fs::read_to_string(tmp.join("Assets/_Project/Levels/X.level.json")).unwrap()).unwrap();
        let _ = std::fs::remove_dir_all(&tmp);
        assert_eq!(back, l);
    }
}
