//! Cameras tab: gameplay camera sets in `Design/cameras/*.toml` — presets, a per-rig inspector
//! with a small diagram (shoulder offset, top-down angle, side-scroller dead/soft zones and
//! bounds), "Build in Unity" (Cinemachine 3/2 or the cameras kit), frame previews and live
//! tuning in Play Mode (with "Keep" to write a tuned value back). Agents have the same actions:
//! camera_rig / camera_rig_build / camera_rig_live / camera_rig_preview.

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, img, prelude::*, px, rgb, Context, Div, Entity, SharedString};
use serde_json::{json, Value};
use std::path::PathBuf;
use studio_core::camera_rig::{self, CameraSet, RigKind, RigSpec, SetEntry};
use studio_core::events::Level;

#[derive(Default)]
pub struct CamerasUi {
    list: Vec<SetEntry>,
    selected: Option<String>,
    editor: Option<Entity<TextInput>>,
    editor_for: Option<String>,
    loaded_ms: i64,
    busy: Option<&'static str>,
    last_build: Option<Value>,
    live: Option<Value>,
    sheet: Option<PathBuf>,
}

const DIAGRAM_W: f32 = 236.;
const DIAGRAM_H: f32 = 120.;

fn dot(x: f32, y: f32, size: f32, color: u32) -> Div {
    div().absolute().left(px(x - size / 2.)).top(px(y - size / 2.)).w(px(size)).h(px(size)).rounded_full().bg(rgb(color))
}

fn label(x: f32, y: f32, text: impl Into<SharedString>) -> Div {
    div().absolute().left(px(x)).top(px(y)).text_xs().text_color(rgb(MUTED)).child(text.into())
}

fn rect(x: f32, y: f32, w: f32, h: f32, color: u32) -> Div {
    div().absolute().left(px(x)).top(px(y)).w(px(w.max(1.))).h(px(h.max(1.))).border_1().border_color(rgb(color))
}

/// Dots along a line (gpui has no lines; a dotted path reads fine at this size).
fn dotted(x0: f32, y0: f32, x1: f32, y1: f32, color: u32) -> Vec<Div> {
    let n = (((x1 - x0).powi(2) + (y1 - y0).powi(2)).sqrt() / 6.).clamp(2., 40.) as usize;
    (1..n).map(|i| {
        let t = i as f32 / n as f32;
        dot(x0 + (x1 - x0) * t, y0 + (y1 - y0) * t, 2., color)
    })
    .collect()
}

/// A small, labelled sketch of what the rig does.
fn diagram(set: &CameraSet, r: &RigSpec) -> Div {
    let s = camera_rig::resolve(r);
    let kind = r.kind.unwrap_or(RigKind::ThirdPerson);
    let mut d = div().relative().w(px(DIAGRAM_W)).h(px(DIAGRAM_H)).rounded_sm().bg(rgb(BG)).border_1().border_color(rgb(BORDER)).overflow_hidden();
    match kind {
        RigKind::ThirdPerson | RigKind::Aim | RigKind::LockOn => {
            // seen from above: target at the top, camera behind it
            let scale = 70. / (s.distance.max(0.5) + 1.);
            let (tx, ty) = (DIAGRAM_W / 2., 28.);
            let side = if kind == RigKind::LockOn { 0. } else { s.shoulder_offset[0] * s.camera_side };
            let (cx, cy) = (tx + side * scale * 3., ty + s.distance * scale);
            d = d.children(dotted(cx, cy, tx, ty, ACCENT)).child(dot(tx, ty, 10., OK)).child(dot(cx, cy, 10., ACCENT)).child(label(tx + 8., ty - 8., r.follow.clone().unwrap_or_else(|| "player".into())));
            if kind == RigKind::LockOn {
                for (i, t) in r.targets.iter().enumerate() {
                    let (x, y) = (tx + 40. + 26. * i as f32, ty - 12.);
                    d = d.child(dot(x, y, 9., ERR)).child(label(x + 6., y - 2., t.rsplit('/').next().unwrap_or(t).to_owned()));
                }
                d = d.child(label(6., DIAGRAM_H - 16., format!("frames the group at {:.0}% of the screen", s.framing_size * 100.)));
            } else {
                d = d.child(label(6., DIAGRAM_H - 16., format!("{:.1} m behind · shoulder {:+.1} m · FOV {:.0}°", s.distance, side, s.fov)));
            }
        }
        RigKind::TopDown | RigKind::Isometric => {
            // seen from the side: ground line, target, camera high and behind
            let off = camera_rig::fixed_angle_offset(kind, &s).unwrap_or([0., 10., -10.]);
            let back = (off[0] * off[0] + off[2] * off[2]).sqrt();
            let scale = 80. / back.max(off[1]).max(1.);
            let (tx, ty) = (40., DIAGRAM_H - 24.);
            let (cx, cy) = (tx + back * scale, ty - off[1] * scale);
            d = d
                .child(div().absolute().left(px(8.)).top(px(ty + 5.)).w(px(DIAGRAM_W - 16.)).h(px(1.)).bg(rgb(BORDER)))
                .children(dotted(cx, cy, tx, ty, ACCENT))
                .child(dot(tx, ty, 10., OK))
                .child(dot(cx, cy, 10., ACCENT))
                .child(label(8., 6., format!("pitch {:.0}° · yaw {:.0}° · {}", s.pitch, s.yaw, if s.orthographic { format!("ortho {:.1}", s.ortho_size) } else { format!("FOV {:.0}°", s.fov) })))
                .child(label(cx - 30., (cy + 6.).min(ty - 14.), format!("{:.1} m up", off[1])));
        }
        RigKind::SideScroller => {
            // the screen with the dead zone (no camera movement) and soft zone (catch-up)
            let w = DIAGRAM_W - 24.;
            let h = (w / set.aspect).min(DIAGRAM_H - 30.);
            let w = h * set.aspect;
            let (x0, y0) = ((DIAGRAM_W - w) / 2., 6.);
            let (sx, sy) = (x0 + s.screen_position[0] * w, y0 + (1. - s.screen_position[1]) * h);
            let (dzw, dzh) = (s.dead_zone[0] * w, s.dead_zone[1] * h);
            let (szw, szh) = (s.soft_zone[0] * w, s.soft_zone[1] * h);
            let (dzw_m, szw_m) = camera_rig::zone_world_sizes(&s, set.aspect);
            let view = camera_rig::view_size(&s, set.aspect);
            d = d
                .child(rect(x0, y0, w, h, BORDER))
                .child(rect(sx - szw / 2., sy - szh / 2., szw, szh, WARN))
                .child(rect(sx - dzw / 2., sy - dzh / 2., dzw, dzh, OK))
                .child(dot(sx, sy, 7., ACCENT))
                .child(label(6., DIAGRAM_H - 18., format!("view {:.1}×{:.1} · dead {:.1}×{:.1} · soft {:.1}×{:.1} m", view[0], view[1], dzw_m[0], dzw_m[1], szw_m[0], szw_m[1])));
            if let Some(b) = &s.bounds {
                let travel = camera_rig::camera_travel(b, view);
                d = d.child(label(x0 + 4., y0 + 2., match travel {
                    Some(t) => format!("camera x {:.0}…{:.0}, y {:.0}…{:.0}", t.min[0], t.max[0], t.min[1], t.max[1]),
                    None => "⚠ view larger than bounds".to_owned(),
                }));
            }
        }
        RigKind::FirstPerson => {
            d = d.child(dot(DIAGRAM_W / 2., DIAGRAM_H / 2. - 8., 14., ACCENT)).child(label(10., DIAGRAM_H / 2. + 8., format!("camera at {} · FOV {:.0}° · mouse/stick look", r.follow.clone().unwrap_or_else(|| "the head".into()), s.fov)));
        }
        RigKind::Cinematic => {
            d = d.child(label(10., DIAGRAM_H / 2. - 14., format!("hands the screen to Cutscene_{}", r.cutscene.clone().unwrap_or_default()))).child(label(10., DIAGRAM_H / 2. + 2., format!("then returns to {}", r.return_to.clone().or_else(|| set.start_state()).unwrap_or_default())));
        }
    }
    d
}

/// Value of a tunable for `rig` in the last live status (if any).
fn live_value(live: &Value, rig: &str, field: &str) -> Option<f64> {
    live["rigs"].as_array()?.iter().find(|r| r["id"] == rig)?.get(field)?.as_f64()
}

impl StudioApp {
    fn refresh_cameras(&mut self, force: bool) {
        let now = studio_core::db::now_ms();
        if !force && now - self.cameras_ui.loaded_ms < 3000 {
            return;
        }
        self.cameras_ui.loaded_ms = now;
        if let Some(s) = self.backend.studio() {
            self.cameras_ui.list = s.camera_sets();
            if self.cameras_ui.selected.is_none() {
                self.cameras_ui.selected = self.cameras_ui.list.first().map(|e| e.name.clone());
            }
        }
    }

    fn camera_editor(&mut self, entry: &SetEntry, cx: &mut Context<Self>) -> Entity<TextInput> {
        if self.cameras_ui.editor_for.as_deref() != Some(entry.path.as_str()) || self.cameras_ui.editor.is_none() {
            let text = self.backend.studio().and_then(|s| std::fs::read_to_string(s.paths.root.join(&entry.path)).ok()).unwrap_or_default();
            self.cameras_ui.editor = Some(cx.new(|cx| {
                let mut t = TextInput::new(cx, "TOML camera set (Shift+Enter for a new line)", true);
                t.text = text;
                t
            }));
            self.cameras_ui.editor_for = Some(entry.path.clone());
        }
        self.cameras_ui.editor.clone().expect("editor")
    }

    fn new_camera_set(&mut self, preset: &str) {
        let Some(s) = self.backend.studio() else { return };
        let root = s.paths.root.clone();
        let base = camera_rig::preset_set(preset, "").map(|p| p.name).unwrap_or_else(|_| "cameras".into());
        let name = std::iter::once(base.clone()).chain((2..100).map(|i| format!("{base}-{i}"))).find(|n| !root.join(camera_rig::set_rel(n)).exists()).unwrap_or(base);
        match camera_rig::preset_set(preset, &name).and_then(|set| camera_rig::save(&root, &set)) {
            Ok(rel) => {
                self.backend.log(Level::Info, "cameras", format!("created {rel} from the {preset} preset — set follow/targets to your hierarchy paths"));
                self.cameras_ui.selected = Some(name);
                self.cameras_ui.editor_for = None;
            }
            Err(e) => self.backend.log(Level::Error, "cameras", format!("{e:#}")),
        }
        self.refresh_cameras(true);
    }

    fn save_camera_set(&mut self, entry: &SetEntry, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let Some(text) = self.cameras_ui.editor.as_ref().map(|e| e.read(cx).text.clone()) else { return };
        match camera_rig::parse(&text) {
            Ok(set) => {
                let issues = camera_rig::validate(&set);
                if camera_rig::has_errors(&issues) {
                    self.backend.log(Level::Error, "cameras", format!("{} not saved — {}", entry.path, issues.iter().filter(|i| i.is_error()).map(|i| i.to_string()).collect::<Vec<_>>().join("; ")));
                    return;
                }
                match std::fs::write(s.paths.root.join(&entry.path), &text) {
                    Ok(()) => self.backend.log(Level::Info, "cameras", format!("saved {} ({} rig(s){})", entry.path, set.rigs.len(), if issues.is_empty() { String::new() } else { format!(", {} warning(s)", issues.len()) })),
                    Err(e) => self.backend.log(Level::Error, "cameras", format!("{e:#}")),
                }
            }
            Err(e) => self.backend.log(Level::Error, "cameras", format!("{} not saved — {e:#}", entry.path)),
        }
        self.refresh_cameras(true);
    }

    fn camera_job<T: Send + 'static>(&mut self, busy: &'static str, fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static, cx: &mut Context<Self>, done: impl FnOnce(&mut StudioApp, T) + 'static) {
        self.cameras_ui.busy = Some(busy);
        self.run_bg("cameras", async move { Ok(fut.await) }, cx, move |app, r: anyhow::Result<T>| {
            app.cameras_ui.busy = None;
            match r {
                Ok(v) => done(app, v),
                Err(e) => app.backend.log(Level::Error, "cameras", format!("{e:#}")),
            }
        });
    }

    fn camera_live(&mut self, name: String, action: &'static str, rig: Option<String>, field: Option<&'static str>, value: Option<Value>, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.camera_job("talking to Unity…", async move { s.camera_rig_live(&name, action, rig.as_deref(), field, value).await }, cx, |app, v| app.cameras_ui.live = Some(v));
    }

    /// Write the live value of `field` back into the TOML.
    fn keep_live_camera(&mut self, name: &str, rig: &str, field: &str, value: Value) {
        let Some(s) = self.backend.studio() else { return };
        let r = camera_rig::find(&s.paths.root, name).and_then(|e| {
            let mut set = e.set.ok_or_else(|| anyhow::anyhow!("the set does not parse"))?;
            camera_rig::apply_live_value(&mut set, rig, field, &value)?;
            camera_rig::save(&s.paths.root, &set)
        });
        match r {
            Ok(rel) => self.backend.log(Level::Info, "cameras", format!("kept {rig}.{field} = {value} in {rel}")),
            Err(e) => self.backend.log(Level::Error, "cameras", format!("{e:#}")),
        }
        self.cameras_ui.editor_for = None;
        self.refresh_cameras(true);
    }

    fn rig_card(&mut self, set: &CameraSet, r: &RigSpec, ix: usize, cx: &mut Context<Self>) -> Div {
        let st = camera_rig::resolve(r);
        let kind = r.kind.unwrap_or(RigKind::ThirdPerson);
        let is_start = set.start_state().as_deref() == Some(r.id.as_str());
        let live = self.cameras_ui.live.clone();
        let live_active = live.as_ref().and_then(|l| l["state"].as_str()).map(|s| s == r.id).unwrap_or(false);
        let mut card = div().flex().gap_2().p_2().rounded_sm().bg(rgb(PANEL2)).child(diagram(set, r));
        let mut info = div()
            .flex()
            .flex_col()
            .flex_1()
            .gap_1()
            .child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(div().text_sm().text_color(rgb(TEXT)).child(r.id.clone()))
                    .child(chip(kind.name(), ACCENT))
                    .when(is_start, |d| d.child(chip("start", OK)))
                    .when(live_active, |d| d.child(chip("live", WARN))),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(if r.description.is_empty() { kind.blurb().to_owned() } else { r.description.clone() }))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "damping {:.2}/{:.2}/{:.2}{}{}",
                st.damping[0],
                st.damping[1],
                st.damping[2],
                if st.noise == camera_rig::NoiseProfile::None { String::new() } else { format!(" · noise {} ×{:.1}", st.noise.name(), st.noise_amplitude) },
                if kind == RigKind::ThirdPerson && st.orbit { " · free orbit" } else { "" }
            )));
        if let Some(l) = live.as_ref().filter(|l| l["playing"].as_bool() == Some(true)) {
            let name = set.name.clone();
            let mut row = div().flex().flex_wrap().gap_1().items_center();
            for (field, step, unit) in [("fov", 5.0, "°"), ("distance", 0.5, " m")] {
                if (kind == RigKind::FirstPerson && field == "distance") || kind == RigKind::Cinematic {
                    continue;
                }
                let cur = live_value(l, &r.id, field);
                row = row.child(div().text_xs().text_color(rgb(TEXT)).child(format!("{field} {}{unit}", cur.map(|v| format!("{v:.1}")).unwrap_or_else(|| "?".into()))));
                for (sign, tag) in [(-1.0, "−"), (1.0, "+")] {
                    let (n, rid) = (name.clone(), r.id.clone());
                    row = row.child(button(SharedString::from(format!("cam-{ix}-{field}-{tag}")), tag, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(c) = cur {
                            this.camera_live(n.clone(), "set", Some(rid.clone()), Some(field), Some(json!(c + sign * step)), cx);
                        }
                        cx.notify();
                    })));
                }
                if let Some(c) = cur {
                    let (n, rid) = (name.clone(), r.id.clone());
                    row = row.child(button(SharedString::from(format!("cam-{ix}-{field}-keep")), "Keep", OK).on_click(cx.listener(move |this, _, _, cx| {
                        this.keep_live_camera(&n, &rid, field, json!(c));
                        cx.notify();
                    })));
                }
            }
            if !live_active {
                let (n, rid) = (name.clone(), r.id.clone());
                row = row.child(button(SharedString::from(format!("cam-{ix}-live")), "Make live", WARN).on_click(cx.listener(move |this, _, _, cx| {
                    this.camera_live(n.clone(), "state", Some(rid.clone()), None, None, cx);
                    cx.notify();
                })));
            }
            info = info.child(row);
        }
        card = card.child(info);
        card
    }

    pub(super) fn cameras_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        let wide = self.nav.window_width >= 1200.;
        self.refresh_cameras(false);
        let entry = self.cameras_ui.selected.as_ref().and_then(|n| self.cameras_ui.list.iter().find(|e| &e.name == n)).cloned();
        let editor = entry.as_ref().map(|e| self.camera_editor(e, cx));
        let busy = self.cameras_ui.busy;

        let mut presets = div().flex().flex_wrap().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child("New from preset:"));
        for p in camera_rig::PRESETS {
            let id = p.id;
            presets = presets.child(button(SharedString::from(format!("cam-preset-{id}")), p.title, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                this.new_camera_set(id);
                cx.notify();
            })));
        }

        let mut list = vec![];
        for (ix, e) in self.cameras_ui.list.iter().enumerate() {
            let sel = self.cameras_ui.selected.as_deref() == Some(e.name.as_str());
            let n = e.name.clone();
            let errors = e.issues.iter().filter(|i| i.is_error()).count();
            list.push(
                div()
                    .id(("cam-row", ix as u64))
                    .flex()
                    .gap_2()
                    .items_center()
                    .p_1()
                    .rounded_sm()
                    .bg(rgb(if sel { PANEL2 } else { PANEL }))
                    .cursor_pointer()
                    .child(div().text_sm().text_color(rgb(TEXT)).child(e.name.clone()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} rig(s)", e.set.as_ref().map(|s| s.rigs.len()).unwrap_or(0))))
                    .child(chip(if errors > 0 { format!("{errors} error(s)") } else if e.issues.is_empty() { "ok".to_owned() } else { format!("{} warning(s)", e.issues.len()) }, if errors > 0 { ERR } else if e.issues.is_empty() { OK } else { WARN }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cameras_ui.selected = Some(n.clone());
                        this.cameras_ui.live = None;
                        cx.notify();
                    })),
            );
        }

        let mut detail = div().flex().flex_col().gap_1();
        if let Some(e) = entry.clone() {
            for i in &e.issues {
                detail = detail.child(div().text_xs().text_color(rgb(if i.is_error() { ERR } else { WARN })).child(format!("• {i}")));
            }
            if let Some(set) = e.set.clone() {
                let (nb, np, ns) = (set.name.clone(), set.name.clone(), set.name.clone());
                let can_build = !camera_rig::has_errors(&e.issues);
                detail = detail.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(primary("cam-build", if busy == Some("building…") { "Building…" } else { "▶ Build in Unity" }, if can_build { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                            if this.cameras_ui.busy.is_none() && can_build {
                                let Some(s) = this.backend.studio() else { return };
                                let n = nb.clone();
                                this.camera_job("building…", async move { s.camera_rig_build(&n, None).await }, cx, |app, v| app.cameras_ui.last_build = Some(v));
                            }
                            cx.notify();
                        })))
                        .child(button("cam-preview", "Preview frames", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            if this.cameras_ui.busy.is_none() {
                                let Some(s) = this.backend.studio() else { return };
                                let n = np.clone();
                                let out = s.paths.root.join(".gamedev-studio").join("cameras").join(format!("{n}-{}.png", studio_core::db::now_ms()));
                                this.camera_job(
                                    "rendering previews…",
                                    async move {
                                        let r = s.camera_rig_preview(&n, None, 480, 270).await?;
                                        let frames: Vec<PathBuf> = r["frames"].as_array().map(|f| f.iter().filter_map(|x| x["path"].as_str().map(PathBuf::from)).collect()).unwrap_or_default();
                                        if frames.is_empty() {
                                            anyhow::bail!("no frames were rendered");
                                        }
                                        let o = out.clone();
                                        tokio::task::spawn_blocking(move || studio_media::contact_sheet::compose(&frames, 3, 1440, &o)).await??;
                                        Ok(out)
                                    },
                                    cx,
                                    |app, p: PathBuf| {
                                        if let Some(old) = app.cameras_ui.sheet.replace(p) {
                                            let _ = std::fs::remove_file(old);
                                        }
                                    },
                                );
                            }
                            cx.notify();
                        })))
                        .child(button("cam-status", "Live status (Play Mode)", WARN).on_click(cx.listener(move |this, _, _, cx| {
                            if this.cameras_ui.busy.is_none() {
                                this.camera_live(ns.clone(), "status", None, None, None, cx);
                            }
                            cx.notify();
                        })))
                        .when_some(busy, |d, b| d.child(div().text_xs().text_color(rgb(WARN)).child(b))),
                );
                if let Ok(p) = camera_rig::plan(&set) {
                    detail = detail.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "{} · starts in {} · default blend {:.1} s {}{}",
                        p.root_name,
                        p.default_state,
                        p.default_blend.time,
                        p.default_blend.style.name(),
                        if p.blends.is_empty() { String::new() } else { format!(" · {} custom blend(s)", p.blends.len()) }
                    )));
                }
                if let Some(l) = &self.cameras_ui.live {
                    detail = detail.child(div().text_xs().text_color(rgb(if l["playing"].as_bool() == Some(true) { OK } else { MUTED })).child(if l["playing"].as_bool() == Some(true) {
                        format!("Play Mode · live state: {} · backend {}", l["state"].as_str().unwrap_or("?"), l["backend"].as_str().unwrap_or("?"))
                    } else {
                        "Edit Mode — enter Play Mode in Unity to tune values live".to_owned()
                    }));
                }
                detail = detail.child(section("RIGS (one per camera state)"));
                for (ix, r) in set.rigs.iter().enumerate() {
                    let card = self.rig_card(&set, r, ix, cx);
                    detail = detail.child(card);
                }
            }
            if let Some(b) = &self.cameras_ui.last_build {
                detail = detail.child(div().text_xs().text_color(rgb(OK)).child(format!(
                    "built {} in {} with {} ({} rig(s)){}",
                    b["root"].as_str().unwrap_or("?"),
                    b["scene"].as_str().unwrap_or("?"),
                    b["backend"].as_str().unwrap_or("?"),
                    b["rigs"].as_array().map(Vec::len).unwrap_or(0),
                    if b["saved"].as_bool() == Some(true) { " — scene saved" } else { "" }
                )));
                for w in b["warnings"].as_array().into_iter().flatten().filter_map(|w| w.as_str()) {
                    detail = detail.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {w}")));
                }
                detail = detail.child(div().text_xs().text_color(rgb(MUTED)).child("In gameplay code: StudioCameraDirector.Main.SetState(\"combat\") (namespace Game.Starter.Cameras)"));
            }
            if let Some(sheet) = self.cameras_ui.sheet.clone().filter(|p| p.is_file()) {
                detail = detail.child(section("PREVIEW (main camera from each rig)")).child(img(sheet).w(px(530.)));
            }
            if let Some(ed) = editor {
                let ent = e.clone();
                detail = detail
                    .child(section(SharedString::from(format!("SET ({})", e.path))))
                    .child(div().min_h(px(160.)).child(ed))
                    .child(button("cam-save", "Validate & save", OK).on_click(cx.listener(move |this, _, _, cx| {
                        this.save_camera_set(&ent, cx);
                        cx.notify();
                    })));
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(sections.panel("Camera presets")
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Gameplay cameras live in Design/cameras/<name>.toml: one rig per camera state (explore, combat, aim, boss, a cutscene) plus the blends between them. \"Build in Unity\" creates Cinemachine cameras (or the cameras kit's own rig without Cinemachine); tune them live in Play Mode and Keep what feels right.",
            ))
                .child(presets)
                .child(div().flex().gap_2().child(button("cam-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.refresh_cameras(true);
                this.cameras_ui.editor_for = None;
                cx.notify();
            })))))
            .child(crate::app::desk::pair(wide,
                sections.panel("Camera sets")
                .child(section(SharedString::from(format!("CAMERA SETS ({})", self.cameras_ui.list.len()))))
                .when(self.cameras_ui.list.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No camera sets yet — start from a preset above, or ask Unity Systems for camera_rig.")))
                .children(list),
                sections.panel("Rig inspector")
                .child(detail)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_values_are_read_from_status() {
        let l = json!({"playing": true, "state": "explore", "rigs": [{"id": "explore", "fov": 55.5, "distance": 4.0}]});
        assert_eq!(live_value(&l, "explore", "fov"), Some(55.5));
        assert_eq!(live_value(&l, "aim", "fov"), None);
        assert_eq!(live_value(&json!({}), "explore", "fov"), None);
    }

    #[test]
    fn dotted_lines_have_bounded_points() {
        assert!(dotted(0., 0., 1000., 1000., ACCENT).len() <= 40);
        assert!(!dotted(0., 0., 3., 0., ACCENT).is_empty());
    }
}
