//! Scene dressing tab: pick a theme (tavern, sci-fi lab, forest clearing, dungeon, or a saved
//! `Design/dressing/*.toml`), point at a room in the open scene, tune density / seed / prop sets,
//! then Probe → Plan (a top-down map of every placement and the kept-clear paths) → Apply (one
//! Undo step in Unity) or Remove. Agents do the same through `dressing_probe` / `dressing_plan` /
//! `dressing_apply`.

mod prefab_preview;

use super::editor::PreviewScope;
use super::lighting::to_render_image;
use super::StudioApp;
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use anyhow::{bail, Context as _, Result};
use gpui::{canvas, div, img, prelude::*, px, rgb, Bounds, ClickEvent, Context, Div, Entity, Pixels, Point, RenderImage, SharedString};
use serde_json::{json, Value};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, Weak};
use studio_core::editor_session::EditorSession;
use studio_core::engine::Studio;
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
    capture: Option<Arc<RenderImage>>,
    prefab_preview: Option<prefab_preview::Request>,
    pub busy: Option<String>,
    pub status: Option<(bool, String)>,
    owner: Weak<Studio>,
    probe: Option<Probe>,
    selected_room: Option<(String, String)>,
    selected: Option<usize>,
    applied: Option<AppliedDressing>,
}

struct AppliedDressing {
    scene: String,
    plan: String,
    group: String,
    epoch: String,
}

struct Probe {
    target: String,
    target_id: Option<String>,
    keywords: Vec<String>,
    scene: String,
    scope: Option<String>,
    reviewed_writes: bool,
}

fn theme_keywords(theme: &DressTheme) -> Vec<String> {
    let mut keywords: Vec<_> = theme.props.iter()
        .flat_map(|prop| prop.keywords.iter().chain(&prop.prefab).cloned()).collect();
    keywords.sort();
    keywords.dedup();
    keywords
}

fn reviewed_scope(value: &Value) -> Option<String> {
    let scope = value.as_str()?;
    (scope.len() == 32 && scope.bytes().all(|b| b.is_ascii_hexdigit())).then(|| scope.to_owned())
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
            capture: None,
            prefab_preview: None,
            busy: None,
            status: None,
            owner: Weak::new(),
            probe: None,
            selected_room: None,
            selected: None,
            applied: None,
        }
    }

    fn clear_plan(&mut self) {
        self.plan = None;
        self.selected = None;
    }

    fn clear_probe(&mut self, cx: &mut Context<StudioApp>) {
        self.clear_plan();
        self.clear_prefab_preview(cx);
        self.room = None;
        self.probe = None;
        self.catalog.clear();
        self.probe_note = None;
        let map = self.map.take();
        let capture = self.capture.take();
        if map.is_some() || capture.is_some() {
            cx.defer(move |cx| {
                for image in map.into_iter().chain(capture) {
                    cx.drop_image(image, None);
                }
            });
        }
    }

    fn room_id(&self, typed: &str) -> Option<&str> {
        self.selected_room.as_ref().filter(|(name, _)| name == typed).map(|(_, id)| id.as_str())
    }

    fn matches_probe(&self, target: &str) -> bool {
        self.probe.as_ref().is_some_and(|probe| {
            probe.target == target && probe.target_id.as_deref() == self.room_id(target)
                && probe.keywords == theme_keywords(&self.theme)
        })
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
#[cfg(test)]
fn dressing_map(room: &DressRoom, plan: Option<&DressPlan>, size: u32) -> image::RgbaImage {
    placement_map(room, plan, None, size)
}

struct MapProjection {
    width: u32,
    height: u32,
    scale: f32,
    min: [f32; 2],
}

impl MapProjection {
    fn new(room: &DressRoom, size: u32) -> Self {
        let width = (room.max[0] - room.min[0]).max(0.1);
        let height = (room.max[1] - room.min[1]).max(0.1);
        let scale = size as f32 / width.max(height);
        Self {
            width: ((width * scale).round() as u32).max(8),
            height: ((height * scale).round() as u32).max(8),
            scale,
            min: room.min,
        }
    }

    fn pixel(&self, x: f32, z: f32) -> (f32, f32) {
        ((x - self.min[0]) * self.scale, self.height as f32 - (z - self.min[1]) * self.scale)
    }

    fn pick(&self, room: &str, plan: &DressPlan, bounds: Bounds<Pixels>, point: Point<Pixels>) -> Option<usize> {
        let width = self.width as f32;
        let height = self.height as f32;
        let (area_width, area_height) = (f32::from(bounds.size.width), f32::from(bounds.size.height));
        let fit = (area_width / width).min(area_height / height);
        if !fit.is_finite() || fit <= 0.0 {
            return None;
        }
        let x = (f32::from(point.x - bounds.origin.x) - (area_width - width * fit) * 0.5) / fit;
        let y = (f32::from(point.y - bounds.origin.y) - (area_height - height * fit) * 0.5) / fit;
        if !(0.0..width).contains(&x) || !(0.0..height).contains(&y) {
            return None;
        }
        plan.placements.iter().enumerate()
            .filter(|(_, prop)| prop.room == room)
            .filter_map(|(index, prop)| {
                let (center_x, center_y) = self.pixel(prop.position[0], prop.position[2]);
                let radius = (prop.radius * self.scale).max(5.0 / fit);
                let distance = (x - center_x).hypot(y - center_y);
                (distance <= radius).then_some((index, distance))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(index, _)| index)
    }
}

const PLACEMENT_MAP_SIZE: u32 = 420;

fn placement_map(
    room: &DressRoom, plan: Option<&DressPlan>, selected: Option<usize>, size: u32,
) -> image::RgbaImage {
    let projection = MapProjection::new(room, size);
    let (w, h, scale) = (projection.width, projection.height, projection.scale);
    let mut im = image::RgbaImage::from_pixel(w, h, image::Rgba([33, 37, 47, 255]));
    // world (x, z) → pixel; z grows upwards on the map
    let to_px = |x, z| projection.pixel(x, z);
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
        for (index, pl) in p.placements.iter().enumerate().filter(|(_, pl)| pl.room == room.id) {
            let (px_, py) = to_px(pl.position[0], pl.position[2]);
            let alpha = if pl.mode.blocks_floor() { 0.9 } else { 0.55 };
            if selected == Some(index) {
                disc(&mut im, px_, py, (pl.radius * scale).max(2.0) + 3.0, [245, 249, 255], 1.0);
            }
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

fn dressing_capture(root: &std::path::Path, response: studio_core::unity::BridgeResponse) -> Option<image::RgbaImage> {
    if !response.ok || response.result["view"] != "camera" { return None; }
    let id = &response.id;
    if id.len() != 36 || id.bytes().enumerate().any(|(i, byte)| {
        if matches!(i, 8 | 13 | 18 | 23) { byte != b'-' } else { !byte.is_ascii_hexdigit() }
    }) {
        return None;
    }
    let shots = root.join("Library").join("AgentBridge").join("shots");
    let path = shots.join(format!("{id}.png"));
    let requested = PathBuf::from(response.result["path"].as_str()?);
    let canonical_root = root.canonicalize().ok()?;
    let captured = path.canonicalize().ok()?;
    if requested.canonicalize().ok()? != captured
        || captured.parent()? != canonical_root.join("Library/AgentBridge/shots")
        || captured.metadata().ok()?.len() > 8 * 1024 * 1024
    {
        return None;
    }
    let mut reader = image::ImageReader::with_format(
        std::io::BufReader::new(std::fs::File::open(captured).ok()?), image::ImageFormat::Png,
    );
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(960);
    limits.max_image_height = Some(540);
    limits.max_alloc = Some(16 * 1024 * 1024);
    reader.limits(limits);
    Some(reader.decode().ok()?.to_rgba8())
}

fn dressing_image(image: Arc<RenderImage>, height: f32) -> Div {
    div()
        .relative()
        .w_full()
        .max_w(px(420.))
        .h(px(height))
        .flex_none()
        .overflow_hidden()
        .rounded_md()
        .bg(rgb(BG))
        .child(img(image).absolute().inset_0().size_full().object_fit(gpui::ObjectFit::Contain))
}

impl StudioApp {
    fn dressing_owner(&self) -> Option<Arc<Studio>> {
        self.backend.studio().filter(|studio| self.backend.engines.active()
            .is_some_and(|active| Arc::ptr_eq(studio, &active)))
    }

    fn dressing_sync_owner(&mut self, owner: Option<&Arc<Studio>>, cx: &mut Context<Self>) {
        let owner = owner.map(Arc::downgrade).unwrap_or_default();
        if !self.dressing.owner.ptr_eq(&owner) {
            self.dressing.owner = owner;
            self.dressing.clear_probe(cx);
            self.dressing.selected_room = None;
            self.dressing.applied = None;
            self.dressing.status = None;
        }
    }

    fn dressing_redraw_map(&mut self, cx: &mut Context<Self>) {
        let ui = &mut self.dressing;
        ui.clear_prefab_preview(cx);
        let next = ui.room.as_ref()
            .map(|room| to_render_image(placement_map(room, ui.plan.as_ref(), ui.selected, PLACEMENT_MAP_SIZE)));
        if let Some(old) = std::mem::replace(&mut ui.map, next) {
            cx.drop_image(old, None);
        }
        cx.notify();
    }

    fn dressing_probe(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.dressing_owner() else { return };
        if self.dressing.busy.is_some() {
            return;
        }
        self.dressing_sync_owner(Some(&owner), cx);
        let root = owner.paths.root.clone();
        let target = self.dressing.target.read(cx).text.trim().to_string();
        if target.is_empty() {
            self.dressing.status = Some((false, "type the room object (or a trigger volume) to dress".into()));
            return;
        }
        let editor = self.backend.config().unity.editor_path.clone();
        let keywords = theme_keywords(&self.dressing.theme);
        let target_id = self.dressing.room_id(&target).map(str::to_owned);
        let mut args = json!({"target": target, "keywords": keywords, "id": "area"});
        if let Some(id) = &target_id {
            args["targetId"] = json!(id);
        }
        let owner = Arc::downgrade(&owner);
        self.dressing.clear_probe(cx);
        self.dressing.busy = Some(format!("measuring {target} in Unity…"));
        self.env_bg(
            async move {
                let bridge = editor_bridge(&root, editor)?;
                let expected_target = args["targetId"].as_str().map(str::to_owned);
                let r = bridge.call("dress_scene_probe", args, &opts(180)).await?.into_result()?;
                if expected_target.as_deref().is_some_and(|id| r["targetId"].as_str() != Some(id)) {
                    bail!("The attached bridge could not verify the selected room. Update the bridge or enter its unique hierarchy path.");
                }
                let dir = root.join(".gamedev-studio").join("dressing");
                std::fs::create_dir_all(&dir)?;
                std::fs::write(dir.join("last-probe.json"), serde_json::to_vec_pretty(&r)?)?;
                Ok(r)
            },
            cx,
            move |app, r: Result<Value>, cx| {
                app.dressing.busy = None;
                if !app.dressing_owner().is_some_and(|current| owner.ptr_eq(&Arc::downgrade(&current)))
                    || app.dressing.target.read(cx).text.trim() != target
                    || app.dressing.room_id(&target) != target_id.as_deref()
                    || theme_keywords(&app.dressing.theme) != keywords
                {
                    return;
                }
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
                            let scope = reviewed_scope(&v["dressingScope"]);
                            app.dressing.probe = Some(Probe {
                                target,
                                target_id,
                                keywords,
                                scene: v["scene"].as_str().unwrap_or("").to_owned(),
                                reviewed_writes: scope.is_some(),
                                scope,
                            });
                            app.dressing.room = Some(room);
                            app.dressing_redraw_map(cx);
                            app.dressing.status = None;
                        }
                        Err(e) => app.dressing.status = Some((false, format!("probe result: {e}"))),
                    },
                    Err(e) => app.dressing.status = Some((false, format!("{e:#}"))),
                }
            },
        );
    }

    fn dressing_plan(&mut self, cx: &mut Context<Self>) {
        let owner = self.dressing_owner();
        self.dressing_sync_owner(owner.as_ref(), cx);
        self.dressing.clear_plan();
        self.dressing.clear_prefab_preview(cx);
        if !self.dressing.matches_probe(self.dressing.target.read(cx).text.trim()) {
            self.dressing.clear_probe(cx);
            self.dressing.status = Some((false, "Probe the room to refresh its prefab candidates.".into()));
            return;
        }
        let Some(room) = self.dressing.room.clone() else { return; };
        let ui = &mut self.dressing;
        let opts = PlanOptions {
            seed: ui.seed,
            density: Some(ui.density),
            id: None,
        };
        match dressing::plan(&ui.theme, std::slice::from_ref(&room), &ui.catalog, &opts) {
            Ok(p) => {
                ui.status = Some((true, format!("{} placement(s) planned · {} triangles · {} draw calls", p.placements.len(), p.budget.triangles, p.budget.draw_calls)));
                if let Some(root) = owner.as_ref().map(|studio| &studio.paths.root) {
                    let dir = root.join(".gamedev-studio").join("dressing");
                    let _ = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(dir.join(format!("plan-{}.json", p.id)), serde_json::to_vec_pretty(&p).unwrap_or_default()));
                }
                self.dressing.selected = (!p.placements.is_empty()).then_some(0);
                self.dressing.plan = Some(p);
                self.dressing_redraw_map(cx);
            }
            Err(e) => {
                ui.status = Some((false, format!("{e:#}")));
                self.dressing_redraw_map(cx);
            },
        }
    }

    fn dressing_apply(
        &mut self,
        remove: bool,
        rendered_scope: &str,
        rendered_map: Option<&Weak<RenderImage>>,
        cx: &mut Context<Self>,
    ) {
        let Some(owner) = self.dressing_owner() else { return };
        self.dressing_sync_owner(Some(&owner), cx);
        let root = owner.paths.root.clone();
        let ui = &mut self.dressing;
        if ui.busy.is_some() || !ui.matches_probe(ui.target.read(cx).text.trim())
        {
            return;
        }
        let Some(probe) = &ui.probe else { return };
        let Some(scope) = probe.scope.as_deref().filter(|scope| *scope == rendered_scope) else { return };
        if !remove && !rendered_map.zip(ui.map.as_ref()).is_some_and(|(before, now)|
            before.ptr_eq(&Arc::downgrade(now)))
        {
            return;
        }
        let scene = probe.scene.clone();
        let (id, expected, mut args) = if remove {
            let Some(applied) = &ui.applied else { return };
            if applied.scene != scene { return; }
            (applied.plan.clone(), None, json!({
                "action": "remove",
                "id": applied.plan,
                "expectedGroup": applied.group,
                "expectedEpoch": applied.epoch,
            }))
        } else {
            let Some(plan) = ui.plan.as_ref().filter(|p| !p.placements.is_empty()) else { return };
            let id = uuid::Uuid::new_v4().simple().to_string();
            let mut args = dressing::apply_args(plan, None);
            args["id"] = json!(id);
            (id, Some(plan.placements.len() as u64), args)
        };
        args["save"] = json!(false);
        args["expectedDressingScope"] = json!(scope);
        if let Some(probe) = &mut ui.probe {
            probe.scope = None;
        }
        let owner = Arc::downgrade(&owner);
        ui.busy = Some(if remove { "Removing dressing in Unity…" } else { "Applying reviewed plan in Unity…" }.into());
        self.env_bg(
            async move {
                let session = EditorSession::attach(&root).await?;
                if !session.supports("dress_scene_reviewed") {
                    bail!("Update the attached Unity bridge before applying or removing Scene Dressing.");
                }
                session.reconcile_pending_writes()?;
                session.validate()?;
                let root = root.canonicalize()?;
                let bridge = UnityBridge::new(&root, None);
                let receipt = bridge.call_interactive("dress_scene_reviewed", args, &opts(240)).await;
                let value = match receipt {
                    Ok(reply) => reply.into_result()?,
                    Err(error) if EditorSession::write_outcome_unconfirmed(&error) => {
                        return Err(error).context("Check the original dressing change in Unity. Reconnect to recover the receipt.");
                    }
                    Err(error) => return Err(error),
                };
                if value["scene"] != scene || value["group"] != format!("Dressing_{id}") || value["saved"] != false {
                    bail!("Check the dressing group in Unity. The result did not match the reviewed scene.");
                }
                let (applied, capture, message) = if let Some(expected) = expected {
                    let group = value["groupInstance"].as_str().filter(|group| !group.is_empty());
                    let epoch = value["epoch"].as_str().filter(|epoch| !epoch.is_empty());
                    let Some((group, epoch)) = group.zip(epoch).filter(|_| value["placed"] == expected) else {
                        bail!("Check the dressing group in Unity. The result did not confirm every placement.");
                    };
                    let still_in_scene = || async {
                        session.request("editor_objects", json!({"action": "status"})).await
                            .is_ok_and(|status| status["activeScene"] == scene && status["epoch"] == epoch && status["playing"] == false)
                    };
                    let capture = if still_in_scene().await {
                        let image = bridge.call_live("screenshot", json!({"view": "camera", "width": 960, "height": 540}), &opts(8))
                            .await.ok().and_then(|reply| dressing_capture(&root, reply));
                        if still_in_scene().await { image } else { None }
                    } else {
                        None
                    };
                    (Some(AppliedDressing { scene, plan: id, group: group.to_owned(), epoch: epoch.to_owned() }), capture,
                        format!("Placed {expected} props in Unity. The scene is unsaved."))
                } else {
                    (None, None, "Removed the dressing group. Use Unity Undo to restore it.".into())
                };
                Ok((applied, capture, message))
            },
            cx,
            move |app, result, cx| {
                app.dressing.busy = None;
                if !app.dressing_owner().is_some_and(|current| owner.ptr_eq(&Arc::downgrade(&current))) {
                    return;
                }
                match result {
                    Ok((applied, capture, message)) => {
                        app.dressing.applied = applied;
                        if let Some(old) = std::mem::replace(&mut app.dressing.capture, capture.map(to_render_image)) {
                            cx.drop_image(old, None);
                        }
                        app.backend.log(Level::Info, "dressing", message.clone());
                        let _ = app.backend.tx.try_send(StudioEvent::Toast {
                            title: "Scene Dressing".into(), body: message.clone(),
                        });
                        app.dressing.status = Some((true, message));
                    }
                    Err(error) => app.dressing.status = Some((false, format!("{error:#}"))),
                }
            },
        );
    }

    fn dressing_save_theme(&mut self, cx: &mut Context<Self>) {
        let Some(owner) = self.dressing_owner() else { return };
        self.dressing_sync_owner(Some(&owner), cx);
        let root = &owner.paths.root;
        let t = &self.dressing.theme;
        let r = t.validate().and_then(|_| {
            let rel = t.path();
            let abs = root.join(&rel);
            std::fs::create_dir_all(abs.parent().unwrap_or(root))?;
            std::fs::write(&abs, t.to_toml()?)?;
            Ok(rel)
        });
        self.dressing.status = Some(match r {
            Ok(rel) => (true, format!("saved {rel}")),
            Err(e) => (false, format!("{e:#}")),
        });
        cx.notify();
    }

    fn dressing_set_keywords(&mut self, cx: &mut Context<Self>) {
        let text = self.dressing.keywords.read(cx).text.clone();
        let i = self.dressing.set_sel;
        if let Some(set) = self.dressing.theme.props.get_mut(i) {
            let keywords: Vec<_> = text.split(',').map(|k| k.trim().to_string()).filter(|k| !k.is_empty()).collect();
            if keywords.is_empty() && set.prefab.is_none() {
                self.dressing.status = Some((false, "a prop set needs at least one keyword (or a prefab)".into()));
            } else {
                set.keywords = keywords;
                self.dressing.status = None;
                self.dressing_plan(cx);
            }
        }
    }

    fn dressing_placement(&self, scope: Option<&PreviewScope>, cx: &Context<Self>) -> Option<Div> {
        let ui = &self.dressing;
        ui.plan.as_ref().filter(|plan| !plan.placements.is_empty()).map(|plan| {
            let len = plan.placements.len();
            let index = ui.selected.unwrap_or(0).min(len - 1);
            let prop = &plan.placements[index];
            let map = ui.map.as_ref().map(Arc::downgrade);
            let dock = scope.cloned();
            let nav = |id, title, target, cx: &Context<Self>| {
                let map = map.clone();
                let dock = dock.clone();
                button(id, title, ACCENT).tab_index(0)
                    .on_click(cx.listener(move |this, _, w, cx| {
                        if dock.as_ref().is_some_and(|scope| !scope.current(this, w, cx)) {
                            return;
                        }
                        if map.as_ref().zip(this.dressing.map.as_ref()).is_some_and(|(before, now)|
                            before.ptr_eq(&Arc::downgrade(now)))
                        {
                            this.dressing.selected = Some(target);
                            this.dressing_redraw_map(cx);
                        }
                    }))
            };
            div().flex().flex_col().gap_1()
                .child(div().flex().flex_wrap().gap_1().items_center()
                    .when(index > 0, |d| d.child(nav("dr-prev-placement", "Previous", index - 1, cx)))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(format!("Placement {} of {len} · {}", index + 1, prop.set)))
                    .when(index + 1 < len, |d| d.child(nav("dr-next-placement", "Next", index + 1, cx))))
                .child(div().text_xs().text_color(rgb(MUTED)).child(prop.prefab.clone()))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "X {:.2} · Y {:.2} · Z {:.2} m   Yaw {:.1}°   Scale {:.2}×",
                    prop.position[0], prop.position[1], prop.position[2], prop.yaw, prop.scale
                )))
                .children(self.dressing_prefab_card(&prop.prefab, scope, cx))
        })
    }

    fn dressing_map_view(&self, image: Arc<RenderImage>, height: f32, scope: Option<&PreviewScope>, cx: &Context<Self>) -> Div {
        let map = Arc::downgrade(&image);
        let view = dressing_image(image, height);
        if self.dressing.plan.as_ref().is_none_or(|plan| plan.placements.is_empty()) {
            return view;
        }
        let bounds = Rc::new(Cell::new(None));
        let hit = bounds.clone();
        let dock = scope.cloned();
        view.child(canvas(|_, _, _| {}, move |area, _, _, _| hit.set(Some(area))).absolute().inset_0().size_full())
            .child(div().id("dr-placement-map").absolute().inset_0().size_full().cursor_pointer()
                .tooltip(super::tooltip("Select a proposed placement"))
                .on_click(cx.listener(move |app, event, window, cx| {
                    let (ClickEvent::Mouse(click), Some(area)) = (event, bounds.get()) else { return };
                    let ui = &app.dressing;
                    if !window.is_window_active()
                        || dock.as_ref().is_some_and(|scope| !scope.current(app, window, cx))
                        || !app.editor_unobstructed()
                        || !app.dressing_owner().is_some_and(|owner| ui.owner.ptr_eq(&Arc::downgrade(&owner)))
                        || !ui.matches_probe(ui.target.read(cx).text.trim())
                        || !ui.map.as_ref().is_some_and(|current| map.ptr_eq(&Arc::downgrade(current)))
                    {
                        return;
                    }
                    let Some((room, plan)) = ui.room.as_ref().zip(ui.plan.as_ref()) else { return };
                    let projection = MapProjection::new(room, PLACEMENT_MAP_SIZE);
                    let down = projection.pick(&room.id, plan, area, click.down.position);
                    let up = projection.pick(&room.id, plan, area, click.up.position);
                    if let Some(index) = up.filter(|index| Some(*index) == down && Some(*index) != ui.selected) {
                        app.dressing.selected = Some(index);
                        app.dressing_redraw_map(cx);
                    }
                })))
    }

    pub(super) fn dressing_dock_preview(&self, scope: &PreviewScope, cx: &Context<Self>) -> Div {
        let body = div().flex().flex_col().min_w_0().gap_2().text_xs();
        let ui = &self.dressing;
        let current = self.dressing_owner().is_some_and(|owner| ui.owner.ptr_eq(&Arc::downgrade(&owner)))
            && ui.matches_probe(ui.target.read(cx).text.trim());
        if !current {
            return body.text_color(rgb(MUTED)).child("Open Scene Dressing controls to probe a room and plan placements.");
        }
        body
            .when_some(ui.map.clone(), |d, map| d.child(
                self.dressing_map_view(map, 166., Some(scope), cx)
            ))
            .children(self.dressing_placement(Some(scope), cx))
            .when_some(ui.capture.clone(), |d, image| d
                .child(div().text_color(rgb(MUTED)).child("Unity camera still after Apply"))
                .child(dressing_image(image, 130.)))
    }

    pub(super) fn scene_dressing_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let owner = self.dressing_owner();
        self.dressing_sync_owner(owner.as_ref(), cx);
        let typed = self.dressing.target.read(cx).text.trim();
        if self.dressing.selected_room.as_ref().is_some_and(|(name, _)| name != typed) {
            self.dressing.selected_room = None;
        }
        if self.dressing.probe.is_some() && !self.dressing.matches_probe(typed) {
            self.dressing.clear_probe(cx);
            self.dressing.status = Some((false, "Room or prefab filters changed. Probe again.".into()));
        }
        let root = owner.as_ref().map(|owner| owner.paths.root.clone());
        let room_selection = root.as_deref().and_then(|root| self.dressing_room_selection(root));
        let ui = &self.dressing;
        let toggle = |id: SharedString, label: String, on: bool| button(id, label, if on { ACCENT } else { MUTED });

        // ---- themes
        let mut themes = div().flex().flex_wrap().gap_1().items_center().child(div().text_xs().text_color(rgb(MUTED)).child("Theme:"));
        for (id, title) in dressing::PRESETS {
            let on = ui.theme.stem() == *id;
            themes = themes.child(toggle(SharedString::from(format!("dr-p-{id}")), title.to_string(), on).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(t) = dressing::preset(id) {
                    this.dressing.density = t.density;
                    this.dressing.theme = t;
                    this.dressing.set_sel = 0;
                    this.dressing_plan(cx);
                }
            })));
        }
        if let Some(r) = &root {
            for (stem, path) in dressing::list_themes(r) {
                themes = themes.child(button(SharedString::from(format!("dr-f-{stem}")), format!("📄 {stem}"), ACCENT).on_click(cx.listener(move |this, _, _, cx| match DressTheme::load(&path) {
                    Ok(t) => {
                        this.dressing.density = t.density;
                        this.dressing.theme = t;
                        this.dressing.set_sel = 0;
                        this.dressing_plan(cx);
                    }
                    Err(e) => this.dressing.status = Some((false, format!("{e:#}"))),
                })));
            }
        }

        // ---- area
        let area = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(div().flex_1().min_w(px(170.)).child(ui.target.clone()))
            .when_some(room_selection, |row, (name, id)| row.child(
                button("dr-selection", "Use Scene Selection", ACCENT)
                    .on_click(cx.listener(move |app, _, _, cx| {
                        let selected = app.dressing_owner()
                            .and_then(|studio| app.dressing_room_selection(&studio.paths.root));
                        if selected.as_ref().is_some_and(|(current_name, current_id)| current_name == &name && current_id == &id) {
                            app.dressing.clear_probe(cx);
                            app.dressing.target.update(cx, |input, cx| {
                                input.take();
                                input.text = name.clone();
                                cx.notify();
                            });
                            app.dressing.selected_room = Some((name.clone(), id.clone()));
                            app.dressing_probe(cx);
                        }
                    })),
            ))
            .child(primary("dr-probe", "Probe Room", ACCENT).on_click(cx.listener(|this, _, _, cx| this.dressing_probe(cx))));

        // ---- knobs
        let mut dens = div().flex().flex_wrap().items_center().gap_1().child(div().w(px(90.)).text_xs().text_color(rgb(TEXT)).child("Density"));
        for i in 0..10 {
            let v = (i + 1) as f32 / 10.0;
            let lit = v <= ui.density + 1e-4;
            dens = dens.child(div().id(SharedString::from(format!("dr-d-{i}"))).w(px(18.)).h(px(12.)).rounded_xs().bg(rgb(if lit { ACCENT } else { BORDER })).cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                this.dressing.density = v;
                this.dressing_plan(cx);
            })));
        }
        dens = dens.child(div().text_xs().text_color(rgb(ACCENT)).child(format!("{:.0}%", ui.density * 100.0)));
        let seed = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_1()
            .child(div().w(px(90.)).text_xs().text_color(rgb(TEXT)).child("Variation"))
            .child(button("dr-s-prev", "◀", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.dressing.seed = this.dressing.seed.saturating_sub(1).max(1);
                this.dressing_plan(cx);
            })))
            .child(div().text_xs().text_color(rgb(TEXT)).child(format!("seed {}", ui.seed)))
            .child(button("dr-s-next", "▶", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.dressing.seed = this.dressing.seed.saturating_add(1);
                this.dressing_plan(cx);
            })))
            .child(primary("dr-plan", "Build Plan", OK).on_click(cx.listener(|this, _, _, cx| this.dressing_plan(cx))));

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
                    .flex_wrap()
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
                    .child(div().min_w(px(90.)).text_xs().text_color(rgb(TEXT)).child(p.name.clone()))
                    .child(div().flex_1().text_xs().text_color(rgb(MUTED)).child(if p.keywords.is_empty() { p.prefab.clone().unwrap_or_default() } else { p.keywords.join(", ") }))
                    .child(button(SharedString::from(format!("dr-w-dec-{i}")), "−", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.dressing.theme.props.get_mut(i) {
                            s.weight = (s.weight - 0.5).max(0.0);
                        }
                        this.dressing_plan(cx);
                    })))
                    .child(div().w(px(40.)).text_xs().text_color(rgb(ACCENT)).child(format!("×{:.1}", p.weight)))
                    .child(button(SharedString::from(format!("dr-w-inc-{i}")), "+", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.dressing.theme.props.get_mut(i) {
                            s.weight = (s.weight + 0.5).min(10.0);
                        }
                        this.dressing_plan(cx);
                    })))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(placed)),
            );
        }
        let kw_row = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(div().flex_1().min_w(px(160.)).child(ui.keywords.clone()))
            .child(button("dr-kw", "Set keywords", ACCENT).on_click(cx.listener(|this, _, _, cx| this.dressing_set_keywords(cx))))
            .child(button("dr-save", "Save theme", MUTED).on_click(cx.listener(|this, _, _, cx| this.dressing_save_theme(cx))));

        // ---- map + actions
        let mut legend = div().flex().flex_wrap().gap_1();
        for m in PlacementMode::ALL {
            let c = mode_color(m);
            legend = legend.child(chip(m.title(), ((c[0] as u32) << 16) | ((c[1] as u32) << 8) | c[2] as u32));
        }
        legend = legend.child(chip("door", ERR)).child(chip("kept clear", OK));
        let blocked = if ui.busy.is_some() {
            Some("Waiting for Unity.")
        } else if root.is_none() {
            Some("Open a project to work on its dressing.")
        } else if ui.probe.is_none() {
            Some("Probe the room to preview placements.")
        } else if ui.probe.as_ref().is_some_and(|p| p.scope.is_none()) {
            if ui.probe.as_ref().is_some_and(|p| p.reviewed_writes) {
                Some("Probe the room again to review another change or remove the applied dressing.")
            } else {
                Some("This probe couldn't verify the scene for editing. Use a saved active scene and the current Unity bridge.")
            }
        } else if ui.plan.as_ref().is_none_or(|plan| plan.placements.is_empty()) {
            Some("Build a plan with at least one placement.")
        } else {
            None
        };
        let can_remove = ui.busy.is_none() && root.is_some()
            && ui.applied.as_ref().is_some_and(|applied| {
                ui.probe.as_ref().is_some_and(|probe| probe.scene == applied.scene && probe.scope.is_some())
            });
        let apply_scope = ui.probe.as_ref().and_then(|probe| probe.scope.clone());
        let remove_scope = apply_scope.clone();
        let rendered_map = ui.map.as_ref().map(Arc::downgrade);
        let actions = div()
            .flex()
            .flex_wrap()
            .gap_1()
            .when(blocked.is_none(), |d| d.child(
                primary("dr-apply", "Apply Reviewed Plan", OK).tab_index(0)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(scope) = apply_scope.as_deref() {
                            this.dressing_apply(false, scope, rendered_map.as_ref(), cx);
                        }
                    })),
            ))
            .when(can_remove, |d| d.child(
                button("dr-remove", "Remove Applied Dressing", ERR).tab_index(0)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(scope) = remove_scope.as_deref() {
                            this.dressing_apply(true, scope, None, cx);
                        }
                    })),
            ))
            .when_some(blocked, |d, why| d.child(div().text_xs().text_color(rgb(MUTED)).child(why)));
        let placement = self.dressing_placement(None, cx);
        let notes = ui.plan.as_ref().map(|p| p.notes.clone()).unwrap_or_default();

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(sections.panel("Room")
                .child(area)
                .when_some(ui.probe_note.clone(), |d, n| d.child(div().text_xs().text_color(rgb(TEXT)).child(n)))
                .when_some(ui.busy.clone(), |d, b| d.child(div().text_xs().text_color(rgb(ACCENT)).child(b)))
                .when_some(ui.status.clone(), |d, (ok, s)| d.child(div().text_xs().text_color(rgb(if ok { OK } else { ERR })).child(s))))
            .child(sections.panel("Theme")
                .child(themes)
                .child(div().text_xs().text_color(rgb(MUTED)).child(ui.theme.description.clone())))
            .child(sections.panel("Distribution")
                .child(dens)
                .child(seed))
            .child(sections.panel("Placement plan")
                .child(legend)
                .when_some(ui.map.clone(), |d, map| d.child(self.dressing_map_view(map, 210., None, cx)))
                .children(placement)
                .children(notes.into_iter().map(|n| div().text_xs().text_color(rgb(WARN)).child(n)))
                .child(actions)
                .when_some(ui.capture.clone(), |d, image| d.child(
                    div().w_full().max_w(px(420.)).flex().flex_col().gap_1()
                        .child(div().text_xs().text_color(rgb(MUTED)).child("Unity camera still after Apply"))
                        .child(dressing_image(image, 236.))
                )))
            .child(sections.panel("Prop Sets").child(sets).child(kw_row))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reviewed_writes_require_a_bridge_scope() {
        let scope = "826a8f2c78dc4e2e980faaf14a83bd4d";
        assert_eq!(reviewed_scope(&json!(scope)).as_deref(), Some(scope));
        for value in [Value::Null, json!(true), json!(""), json!(&scope[1..]), json!(scope.replace("a", "/"))] {
            assert!(reviewed_scope(&value).is_none());
        }
    }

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
        let focused = placement_map(&room, Some(&plan), Some(0), 200);
        assert_ne!(im.as_raw(), focused.as_raw(), "selecting a prop must change the preview");
        let projection = MapProjection::new(&room, 200);
        let area = Bounds::new(gpui::point(px(30.), px(50.)), gpui::size(px(120.), px(140.)));
        let (cx, cy) = projection.pixel(pl.position[0], pl.position[2]);
        let center = gpui::point(px(30. + cx * 0.6), px(90. + cy * 0.6));
        assert_eq!(projection.pick(&room.id, &plan, area, center), Some(0));
        assert_eq!(projection.pick("another room", &plan, area, center), None);
        let gutter = gpui::point(center.x, px(60.));
        assert_eq!(projection.pick(&room.id, &plan, area, gutter), None);
        let empty = dressing_map(&room, None, 120);
        assert_eq!(empty.width(), 120);
    }
}
