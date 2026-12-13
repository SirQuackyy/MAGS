//! Scene dressing tab: pick a theme (tavern, sci-fi lab, forest clearing, dungeon, or a saved
//! `Design/dressing/*.toml`), point at a room in the open scene, tune density / seed / prop sets,
//! then Probe → Plan (a top-down map of every placement and the kept-clear paths) → Apply (one
//! Undo step in Unity) or Remove. Agents do the same through `dressing_probe` / `dressing_plan` /
//! `dressing_apply`.

use super::lighting::to_render_image;
use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use anyhow::{bail, Result};
use gpui::{div, img, prelude::*, px, rgb, Context, Entity, RenderImage, SharedString};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use studio_core::events::{Level, StudioEvent};
use studio_core::scene_dressing::{self as dressing, DressPlan, DressRoom, DressTheme, PlacementMode, PlanOptions, PropCandidate};
use studio_core::unity::{CallOptions, UnityBridge};

pub struct SceneDressingUi {
    pub theme: DressTheme,
    pub seed: u64,
    pub density: f32,
    pub set_sel: usize,
    pub target: Entity<TextInput>,
    pub keywords: Entity<TextInput>,
    pub room: Option<DressRoom>,
    pub catalog: Vec<PropCandidate>,
    pub probe_note: Option<String>,
    pub plan: Option<DressPlan>,
    pub map: Option<Arc<RenderImage>>,
    pub preview: Option<Arc<RenderImage>>,
    pub busy: Option<String>,
    pub status: Option<(bool, String)>,
}

impl SceneDressingUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        let theme = dressing::preset("tavern").unwrap_or_default();
        Self {
            density: theme.density,
            theme,
            seed: 1,
            set_sel: 0,
            target: cx.new(|cx| TextInput::new(cx, "Room object or volume in the open scene, e.g. Level/Room_03", false)),
            keywords: cx.new(|cx| TextInput::new(cx, "keywords for the selected set, comma separated (barrel, crate)", false)),
            room: None,
            catalog: vec![],
            probe_note: None,
            plan: None,
            map: None,
            preview: None,
            busy: None,
            status: None,
        }
    }
}

fn opts(secs: u64) -> CallOptions {
    CallOptions { timeout: Duration::from_secs(secs), role: "studio".into(), allow_batch: false }
}

/// RGB per placement mode on the map (also used for the legend).
pub fn mode_color(m: PlacementMode) -> [u8; 3] {
    match m {
        PlacementMode::Wall => [130, 170, 255],
        PlacementMode::Corner => [203, 166, 247],
        PlacementMode::Center => [249, 226, 175],
        PlacementMode::Surface => [166, 227, 161],
        PlacementMode::Ceiling => [148, 226, 213],
        PlacementMode::Floor => [250, 179, 135],
    }
}

/// Top-down map of a room and its plan: floor, kept-clear cells, doors, walls and one disc per
/// placement (colour by mode). `size` is the long side in pixels.
pub fn dressing_map(room: &DressRoom, plan: Option<&DressPlan>, size: u32) -> image::RgbaImage {
    let w_m = (room.max[0] - room.min[0]).max(0.1);
    let h_m = (room.max[1] - room.min[1]).max(0.1);
    let scale = size as f32 / w_m.max(h_m);
    let (w, h) = (((w_m * scale).round() as u32).max(8), ((h_m * scale).round() as u32).max(8));
    let mut im = image::RgbaImage::from_pixel(w, h, image::Rgba([33, 37, 47, 255]));
    // world (x, z) → pixel; z grows upwards on the map
    let to_px = |x: f32, z: f32| -> (f32, f32) { ((x - room.min[0]) * scale, h as f32 - (z - room.min[1]) * scale) };
    let disc = |im: &mut image::RgbaImage, cx: f32, cy: f32, r: f32, c: [u8; 3], a: f32| {
        let r = r.max(1.5);
        for y in (cy - r).floor().max(0.0) as u32..((cy + r).ceil() as u32).min(h) {
            for x in (cx - r).floor().max(0.0) as u32..((cx + r).ceil() as u32).min(w) {
                let d = ((x as f32 + 0.5 - cx).powi(2) + (y as f32 + 0.5 - cy).powi(2)).sqrt();
                if d <= r {
                    let p = im.get_pixel_mut(x, y);
                    for i in 0..3 {
                        p.0[i] = (p.0[i] as f32 * (1.0 - a) + c[i] as f32 * a) as u8;
                    }
                }
            }
        }
    };
    if let Some(g) = &room.walkable {
        for r in 0..g.rows {
            for c in 0..g.cols {
                if !g.walkable(c, r) {
                    let ctr = g.center_of(c, r);
                    let (px_, py) = to_px(ctr[0], ctr[1]);
                    disc(&mut im, px_, py, g.cell * scale * 0.6, [20, 22, 27], 0.9);
                }
            }
        }
        if let Some(p) = plan {
            if let Some((_, cells)) = p.reserved.iter().find(|(id, _)| id == &room.id) {
                for (c, r) in cells {
                    let ctr = g.center_of(*c, *r);
                    let (px_, py) = to_px(ctr[0], ctr[1]);
                    disc(&mut im, px_, py, g.cell * scale * 0.55, [166, 227, 161], 0.18);
                }
            }
        }
    }
    for wall in &room.walls {
        let steps = (wall.length() * scale).ceil().max(1.0) as u32;
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let (px_, py) = to_px(wall.a[0] + (wall.b[0] - wall.a[0]) * t, wall.a[1] + (wall.b[1] - wall.a[1]) * t);
            disc(&mut im, px_, py, 1.6, [138, 145, 161], 1.0);
        }
    }
    for d in &room.doors {
        let (px_, py) = to_px(d.center[0], d.center[1]);
        disc(&mut im, px_, py, (d.width / 2.0 * scale).max(3.0), [243, 139, 168], 0.8);
    }
    if let Some(p) = plan {
        for pl in p.placements.iter().filter(|pl| pl.room == room.id) {
            let (px_, py) = to_px(pl.position[0], pl.position[2]);
            let alpha = if pl.mode.blocks_floor() { 0.9 } else { 0.55 };
            disc(&mut im, px_, py, pl.radius * scale, mode_color(pl.mode), alpha);
        }
    }
    im
}

fn editor_bridge(root: &std::path::Path, editor: Option<PathBuf>) -> Result<UnityBridge> {
    let bridge = UnityBridge::new(root, editor);
    if !bridge.is_online() {
        bail!("Unity is not connected — open the project in the Editor first");
    }
    Ok(bridge)
}

impl StudioApp {
    fn dressing_root(&self) -> Option<PathBuf> {
        self.backend.studio().map(|s| s.paths.root.clone())
    }

    fn dressing_redraw_map(&mut self) {
        self.dressing.map = self.dressing.room.as_ref().map(|r| to_render_image(dressing_map(r, self.dressing.plan.as_ref(), 420)));
    }

    fn dressing_probe(&mut self, cx: &mut Context<Self>) {
        let Some(root) = self.dressing_root() else { return };
        let target = self.dressing.target.read(cx).text.trim().to_string();
        if target.is_empty() {
            self.dressing.status = Some((false, "type the room object (or a trigger volume) to dress".into()));
            return;
        }
        let editor = self.backend.config().unity.editor_path.clone();
        let mut kws: Vec<String> = self.dressing.theme.props.iter().flat_map(|p| p.keywords.iter().cloned().chain(p.prefab.iter().cloned())).collect();
        kws.sort();
        kws.dedup();
        self.dressing.busy = Some(format!("measuring {target} in Unity…"));
        self.env_bg(
            async move {
                let bridge = editor_bridge(&root, editor)?;
                let r = bridge.call("dress_scene_probe", json!({"target": target, "keywords": kws, "id": "area"}), &opts(180)).await?.into_result()?;
                let dir = root.join(".gamedev-studio").join("dressing");
                std::fs::create_dir_all(&dir)?;
                std::fs::write(dir.join("last-probe.json"), serde_json::to_vec_pretty(&r)?)?;
                Ok(r)
            },
            cx,
            |app, r: Result<Value>, _| {
                app.dressing.busy = None;
                match r {
                    Ok(v) => match serde_json::from_value::<DressRoom>(v["room"].clone()) {
                        Ok(room) => {
                            app.dressing.catalog = v["prefabs"].as_array().map(|a| a.iter().filter_map(|x| serde_json::from_value(x.clone()).ok()).collect()).unwrap_or_default();
                            app.dressing.probe_note = Some(format!(
                                "{:.1} × {:.1} m · {} door(s) · {} surface(s) · {} prefab candidate(s){}",
                                room.max[0] - room.min[0],
                                room.max[1] - room.min[1],
                                room.doors.len(),
                                room.surfaces.len(),
                                app.dressing.catalog.len(),
                                if v["navMesh"] == json!(true) { " · NavMesh" } else { " · no NavMesh (ray-cast samples)" }
                            ));
                            app.dressing.room = Some(room);
                            app.dressing.plan = None;
                            app.dressing_redraw_map();
                            app.dressing.status = None;
                        }
                        Err(e) => app.dressing.status = Some((false, format!("probe result: {e}"))),
                    },
                    Err(e) => app.dressing.status = Some((false, format!("{e:#}"))),
                }
            },
        );
    }

    fn dressing_plan(&mut self) {
        let Some(room) = self.dressing.room.clone() else {
            self.dressing.status = Some((false, "Probe a room first".into()));
            return;
        };
        let ui = &mut self.dressing;
        let opts = PlanOptions { seed: ui.seed, density: Some(ui.density), id: None };
        match dressing::plan(&ui.theme, std::slice::from_ref(&room), &ui.catalog, &opts) {
            Ok(p) => {
                ui.status = Some((true, format!("{} placement(s) planned · {} triangles · {} draw calls", p.placements.len(), p.budget.triangles, p.budget.draw_calls)));
                if let Some(root) = self.backend.studio().map(|s| s.paths.root.clone()) {
                    let dir = root.join(".gamedev-studio").join("dressing");
                    let _ = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(format!("plan-{}.json", p.id)), serde_json::to_vec_pretty(&p).unwrap_or_default()));
                }
                self.dressing.plan = Some(p);
                self.dressing_redraw_map();
            }
            Err(e) => ui.status = Some((false, format!("{e:#}"))),
        }
    }

    fn dressing_apply(&mut self, remove: bool, cx: &mut Context<Self>) {
        let Some(root) = self.dressing_root() else { return };
        let editor = self.backend.config().unity.editor_path.clone();
        let args = if remove {
            let Some(p) = &self.dressing.plan else {
                self.dressing.status = Some((false, "nothing to remove: plan (and apply) first".into()));
                return;
            };
            json!({"action": "remove", "id": p.id})
        } else {
            let Some(p) = &self.dressing.plan else {
                self.dressing.status = Some((false, "Plan first".into()));
                return;
            };
            if p.placements.is_empty() {
                self.dressing.status = Some((false, "the plan is empty — see the notes".into()));
                return;
            }
            dressing::apply_args(p, None)
        };
        self.dressing.busy = Some(if remove { "removing the dressing…".into() } else { "placing props in Unity…".into() });
        self.env_bg(
            async move {
                let bridge = editor_bridge(&root, editor)?;
                let r = bridge.call("dress_scene", args, &opts(240)).await?.into_result()?;
                let shot = if !remove { bridge.call("screenshot", json!({"view": "camera", "width": 960, "height": 540}), &opts(60)).await.ok().and_then(|x| x.into_result().ok()) } else { None };
                let image = shot.and_then(|s| s["path"].as_str().map(PathBuf::from)).and_then(|p| image::open(p).ok()).map(|i| i.to_rgba8());
                Ok((r, image))
            },
            cx,
            move |app, r, _| {
                app.dressing.busy = None;
                match r {
                    Ok((v, image)) => {
                        let msg = if remove { format!("removed {} object(s) ({})", v["removed"], v["group"].as_str().unwrap_or("")) } else { format!("placed {} prop(s) under {} — Edit > Undo in Unity reverts it", v["placed"], v["group"].as_str().unwrap_or("")) };
                        if let Some(m) = v["missing"].as_array().filter(|m| !m.is_empty()) {
                            app.backend.log(Level::Warn, "dressing", format!("missing prefabs: {m:?}"));
                        }
                        app.backend.log(Level::Info, "dressing", msg.clone());
                        let _ = app.backend.tx.try_send(StudioEvent::Toast { title: "Scene dressing".into(), body: msg.clone() });
                        app.dressing.preview = image.map(to_render_image);
                        app.dressing.status = Some((true, msg));
                    }
                    Err(e) => app.dressing.status = Some((false, format!("{e:#}"))),
                }
            },
        );
    }

    fn dressing_save_theme(&mut self) {
        let Some(root) = self.dressing_root() else { return };
        let t = &self.dressing.theme;
        let r = t.validate().and_then(|_| {
            let rel = t.path();
            let abs = root.join(&rel);
            std::fs::create_dir_all(abs.parent().unwrap_or(&root))?;
            std::fs::write(&abs, t.to_toml()?)?;
            Ok(rel)
        });
        self.dressing.status = Some(match r {
            Ok(rel) => (true, format!("saved {rel}")),
            Err(e) => (false, format!("{e:#}")),
        });
    }

    fn dressing_set_keywords(&mut self, cx: &mut Context<Self>) {
        let text = self.dressing.keywords.read(cx).text.clone();
        let i = self.dressing.set_sel;
        if let Some(set) = self.dressing.theme.props.get_mut(i) {
            set.keywords = text.split(',').map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).collect();
            if set.keywords.is_empty() && set.prefab.is_none() {
                self.dressing.status = Some((false, "a prop set needs at least one keyword (or a prefab)".into()));
            } else {
                self.dressing.status = None;
                self.dressing_plan();
            }
        }
    }

    pub(super) fn scene_dressing_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let wide = self.nav.window_width >= 1200.;
        let root = self.dressing_root();
        let ui = &self.dressing;
        let toggle = |id: SharedString, label: String, on: bool| button(id, label, if on { ACCENT } else { MUTED });

        // ---- themes
        let mut themes = div().flex().flex_wrap().gap_1().items_center().child(div().text_xs().text_color(rgb(MUTED)).child("Theme:"));
        for (id, title) in dressing::PRESETS {
            let on = ui.theme.stem() == *id;
            themes = themes.child(toggle(SharedString::from(format!("dr-p-{id}")), title.to_string(), on).on_click(cx.listener(move |this, _, _, _| {
                if let Some(t) = dressing::preset(id) {
                    this.dressing.density = t.density;
                    this.dressing.theme = t;
                    this.dressing.set_sel = 0;
                    this.dressing_plan();
                }
            })));
        }
        if let Some(r) = &root {
            for (stem, path) in dressing::list_themes(r) {
                themes = themes.child(button(SharedString::from(format!("dr-f-{stem}")), format!("📄 {stem}"), ACCENT).on_click(cx.listener(move |this, _, _, _| match DressTheme::load(&path) {
                    Ok(t) => {
                        this.dressing.density = t.density;
                        this.dressing.theme = t;
                        this.dressing.set_sel = 0;
                        this.dressing_plan();
                    }
                    Err(e) => this.dressing.status = Some((false, format!("{e:#}"))),
                })));
            }
        }

        // ---- area
        let area = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_1().child(ui.target.clone()))
            .child(primary("dr-probe", "📐 Probe room", ACCENT).on_click(cx.listener(|this, _, _, cx| this.dressing_probe(cx))));

        // ---- knobs
        let mut dens = div().flex().items_center().gap_1().child(div().w(px(90.)).text_xs().text_color(rgb(TEXT)).child("Density"));
        for i in 0..10 {
            let v = (i + 1) as f32 / 10.0;
            let lit = v <= ui.density + 1e-4;
            dens = dens.child(div().id(SharedString::from(format!("dr-d-{i}"))).w(px(18.)).h(px(12.)).rounded_xs().bg(rgb(if lit { ACCENT } else { BORDER })).cursor_pointer().on_click(cx.listener(move |this, _, _, _| {
                this.dressing.density = v;
                this.dressing_plan();
            })));
        }
        dens = dens.child(div().text_xs().text_color(rgb(ACCENT)).child(format!("{:.0}%", ui.density * 100.0)));
        let seed = div()
            .flex()
            .items_center()
            .gap_1()
            .child(div().w(px(90.)).text_xs().text_color(rgb(TEXT)).child("Variation"))
            .child(button("dr-s-prev", "◀", MUTED).on_click(cx.listener(|this, _, _, _| {
                this.dressing.seed = this.dressing.seed.saturating_sub(1).max(1);
                this.dressing_plan();
            })))
            .child(div().text_xs().text_color(rgb(TEXT)).child(format!("seed {}", ui.seed)))
            .child(button("dr-s-next", "▶", MUTED).on_click(cx.listener(|this, _, _, _| {
                this.dressing.seed += 1;
                this.dressing_plan();
            })))
            .child(primary("dr-plan", "🪑 Plan", OK).on_click(cx.listener(|this, _, _, _| this.dressing_plan())));

        // ---- prop sets
        let mut sets = div().flex().flex_col().gap_1();
        for (i, p) in ui.theme.props.iter().enumerate() {
            let sel = i == ui.set_sel;
            let placed = ui.plan.as_ref().and_then(|pl| pl.sets.iter().find(|s| s.set == p.name)).map(|s| format!("{}/{} placed · {} prefab(s)", s.placed, s.wanted, s.candidates)).unwrap_or_default();
            let c = mode_color(p.mode);
            let color = ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | c[2] as u32;
            sets = sets.child(
                div()
                    .id(SharedString::from(format!("dr-set-{i}")))
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_1()
                    .rounded_md()
                    .bg(rgb(if sel { PANEL2 } else { PANEL }))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.dressing.set_sel = i;
                        let kw = this.dressing.theme.props.get(i).map(|p| p.keywords.join(", ")).unwrap_or_default();
                        this.dressing.keywords.update(cx, |t, _| t.text = kw);
                    }))
                    .child(chip(p.mode.title(), color))
                    .child(div().w(px(150.)).text_xs().text_color(rgb(TEXT)).child(p.name.clone()))
                    .child(div().flex_1().text_xs().text_color(rgb(MUTED)).child(if p.keywords.is_empty() { p.prefab.clone().unwrap_or_default() } else { p.keywords.join(", ") }))
                    .child(button(SharedString::from(format!("dr-w-dec-{i}")), "−", MUTED).on_click(cx.listener(move |this, _, _, _| {
                        if let Some(s) = this.dressing.theme.props.get_mut(i) {
                            s.weight = (s.weight - 0.5).max(0.0);
                        }
                        this.dressing_plan();
                    })))
                    .child(div().w(px(40.)).text_xs().text_color(rgb(ACCENT)).child(format!("×{:.1}", p.weight)))
                    .child(button(SharedString::from(format!("dr-w-inc-{i}")), "+", MUTED).on_click(cx.listener(move |this, _, _, _| {
                        if let Some(s) = this.dressing.theme.props.get_mut(i) {
                            s.weight = (s.weight + 0.5).min(10.0);
                        }
                        this.dressing_plan();
                    })))
                    .child(div().w(px(150.)).text_xs().text_color(rgb(MUTED)).child(placed)),
            );
        }
        let kw_row = div()
            .flex()
            .items_center()
            .gap_2()
            .child(div().flex_1().child(ui.keywords.clone()))
            .child(button("dr-kw", "Set keywords", ACCENT).on_click(cx.listener(|this, _, _, cx| this.dressing_set_keywords(cx))))
            .child(button("dr-save", "Save theme", MUTED).on_click(cx.listener(|this, _, _, _| this.dressing_save_theme())));

        // ---- map + actions
        let mut legend = div().flex().flex_wrap().gap_1();
        for m in PlacementMode::ALL {
            let c = mode_color(m);
            legend = legend.child(chip(m.title(), ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | c[2] as u32));
        }
        legend = legend.child(chip("door", ERR)).child(chip("kept clear", OK));
        let actions = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .child(primary("dr-apply", "✔ Apply in Unity", OK).on_click(cx.listener(|this, _, _, cx| this.dressing_apply(false, cx))))
            .child(button("dr-remove", "✖ Remove dressing", ERR).on_click(cx.listener(|this, _, _, cx| this.dressing_apply(true, cx))));
        let notes = ui.plan.as_ref().map(|p| p.notes.clone()).unwrap_or_default();

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Furnish a room from a theme: probe the room in the open scene (walls, doors, tables, NavMesh), plan the props — paths between doors stay walkable and nothing overlaps — check the map, then apply it as one Undo step. Agents use dressing_probe / dressing_plan / dressing_apply.",
            ))
            .child(crate::app::desk::pair(wide,
                sections.panel("Theme")
                .child(themes)
                .child(div().text_xs().text_color(rgb(MUTED)).child(ui.theme.description.clone())),
                sections.panel("Room")
                .child(area)
                .when_some(ui.probe_note.clone(), |d, n| d.child(div().text_xs().text_color(rgb(TEXT)).child(n)))))
            .child(sections.panel("Distribution")
                .child(dens)
                .child(seed))
            .child(sections.panel("Props")
                .child(sets)
                .child(kw_row)
                .when_some(ui.busy.clone(), |d, b| d.child(div().text_xs().text_color(rgb(ACCENT)).child(b)))
                .when_some(ui.status.clone(), |d, (ok, s)| d.child(div().text_xs().text_color(rgb(if ok { OK } else { ERR })).child(s))))
            .child(sections.panel("Placement plan")
                .child(legend)
                .child(
                div()
                    .flex()
                    .gap_2()
                    .when_some(ui.map.clone(), |d, im| d.child(div().rounded_md().bg(rgb(BG)).p_0p5().child(img(im).w(px(420.)).h(px(320.)))))
                    .when_some(ui.preview.clone(), |d, im| d.child(div().rounded_md().bg(rgb(BG)).p_0p5().child(img(im).w(px(420.)).h(px(236.))))),
            )
                .children(notes.into_iter().map(|n| div().text_xs().text_color(rgb(WARN)).child(format!("· {n}"))))
                .child(actions))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn map_draws_walls_doors_and_props() {
        let mut room = DressRoom::rect("r", [0.0, 0.0], [8.0, 4.0], 0.0, Some(3.0));
        room.doors = vec![dressing::Door { center: [0.0, 2.0], width: 1.2 }];
        let cat = vec![PropCandidate { path: "Assets/P/Barrel.prefab".into(), name: "Barrel".into(), labels: vec![], size: Some([0.6, 1.0, 0.6]), triangles: 100, renderers: 1 }];
        let plan = dressing::plan(&dressing::preset("tavern").unwrap(), std::slice::from_ref(&room), &cat, &PlanOptions::default()).unwrap();
        let im = dressing_map(&room, Some(&plan), 200);
        assert_eq!((im.width(), im.height()), (200, 100), "keeps the room's aspect");
        // the door (left edge, middle) is drawn in the door colour
        let p = im.get_pixel(1, 50).0;
        assert!(p[0] > 150 && p[1] < 150, "door pixel {p:?}");
        // at least one placement disc is drawn
        assert!(!plan.placements.is_empty());
        let pl = &plan.placements[0];
        let c = mode_color(pl.mode);
        let (x, y) = (((pl.position[0]) * 25.0) as u32, (100.0 - pl.position[2] * 25.0) as u32);
        let px_ = im.get_pixel(x.min(199), y.min(99)).0;
        assert!(px_[0].abs_diff(c[0]) < 90 && px_[1].abs_diff(c[1]) < 90, "placement colour {px_:?} vs {c:?}");
        let empty = dressing_map(&room, None, 120);
        assert_eq!(empty.width(), 120);
    }
}
