//! Vehicles tab: tune a `VehicleProfile` (vehicles starter kit) in designer terms.
//!
//! * presets (Arcade, Sim-lite, Drift, Heavy truck, Kart, Speedboat, Hover racer) and saved
//!   profiles (`Design/vehicles/<name>.toml`)
//! * kind / drivetrain / differential toggles and slider rows for every value of the kind
//! * a torque-curve editor (click a column to move the nearest point; add / remove points) with
//!   the derived power curve, and the gear list (− / + per ratio, add / remove gears)
//! * derived numbers: top speed (and what limits it), 0–100 km/h, peak power, kW/t, front/rear
//!   weight, top speed per gear, plus review warnings
//! * Save, Apply to Unity (`vehicle_profile_apply`, optionally onto a scene object's controller)
//! * a test-track generator (oval / figure-8 / hill-climb) with a map preview and Build
//!   (`level_build` blockout)
//!
//! Every action is also an agent tool (`vehicle_profile`, `vehicle_apply`, `vehicle_test_track`).

use super::levelgen::{cell_color, LevelMap};
use std::{collections::HashSet, path::PathBuf, sync::Arc};

use studio_core::engine::Studio;

use super::{
    workspace::draft_owner::{Owner, ProjectAction},
    StudioApp,
};
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{canvas, div, point, prelude::*, px, rgb, Bounds, Context, Entity, PathBuilder, Pixels, SharedString};
use studio_core::vehicles::{self as veh, Differential, Drivetrain, TrackKind, VehicleKind, VehicleProfile, FIELDS};

const CELLS: usize = 24;
const CURVE_H: f32 = 140.0;
/// Columns of the clickable torque-curve grid (rpm fraction steps) and rows (torque steps).
const GRID_X: usize = 20;
const GRID_Y: usize = 10;

pub struct VehiclesUi {
    profile: VehicleProfile,
    saved: Vec<String>,
    owner: Owner<Studio>,
    name: Entity<TextInput>,
    assign_to: Entity<TextInput>,
    selected_point: usize,
    drive_sample: usize,
    track: TrackKind,
    track_scale: usize,
    track_width: usize,
    status: Option<(String, u32)>,
    pending: HashSet<PathBuf>,
}

impl VehiclesUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        let profile = veh::preset("Sim-lite").unwrap_or_default();
        let name = profile.name.clone();
        Self {
            profile,
            saved: vec![],
            owner: Owner::default(),
            name: cx.new(|cx| {
                let mut field = TextInput::new(cx, "Profile name (e.g. PlayerCar)", false);
                field.text = name;
                field
            }),
            assign_to: cx.new(|cx| TextInput::new(cx, "Assign to scene object (optional, e.g. Player/Car)", false)),
            selected_point: 0,
            drive_sample: 0,
            track: TrackKind::Oval,
            track_scale: 1,
            track_width: 3,
            status: None,
            pending: HashSet::new(),
        }
    }
}

fn sid(parts: &[&dyn std::fmt::Display]) -> SharedString {
    SharedString::from(parts.iter().map(|p| p.to_string()).collect::<Vec<_>>().join("-"))
}

fn f2(v: f32) -> String {
    let s = format!("{v:.3}");
    s.trim_end_matches('0').trim_end_matches('.').to_owned()
}

/// Move the curve point nearest to `x` (rpm fraction) to `(x, y)`, keeping the curve sorted and
/// the ends pinned to 0 / 1 rpm. Returns the index of the moved point.
pub fn move_curve_point(curve: &mut Vec<[f32; 2]>, x: f32, y: f32) -> usize {
    let (x, y) = (x.clamp(0.0, 1.0), y.clamp(0.0, 1.0));
    if curve.is_empty() {
        curve.push([x, y]);
        return 0;
    }
    let i = curve.iter().enumerate().min_by(|a, b| (a.1[0] - x).abs().total_cmp(&(b.1[0] - x).abs())).map(|(i, _)| i).unwrap_or(0);
    curve[i] = [x, y];
    curve.sort_by(|a, b| a[0].total_cmp(&b[0]));
    curve.iter().position(|p| p[0] == x && p[1] == y).unwrap_or(i)
}

/// Insert a point halfway between `i` and its right neighbour (or before it, at the end).
pub fn add_curve_point(curve: &mut Vec<[f32; 2]>, i: usize) -> usize {
    if curve.len() < 2 {
        curve.push([1.0, curve.first().map(|p| p[1]).unwrap_or(1.0)]);
        curve.sort_by(|a, b| a[0].total_cmp(&b[0]));
        return curve.len() - 1;
    }
    let i = i.min(curve.len() - 1);
    let (a, b) = if i + 1 < curve.len() { (curve[i], curve[i + 1]) } else { (curve[i - 1], curve[i]) };
    let p = [(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0];
    let at = if i + 1 < curve.len() { i + 1 } else { i };
    curve.insert(at, p);
    at
}

impl StudioApp {
    pub(super) fn veh_track_project(
        &mut self,
        active: Option<&Arc<Studio>>,
        cx: &mut Context<Self>,
    ) {
        if self.veh_ui.owner.owns(active) {
            return;
        }
        self.veh_ui.owner.bind(active);
        self.veh_ui.name.update(cx, |field, _| {
            field.take();
        });
        self.veh_ui.assign_to.update(cx, |field, _| {
            field.take();
        });
        self.veh_set_profile(veh::preset("Sim-lite").unwrap_or_default(), cx);
        self.veh_ui.track = TrackKind::Oval;
        self.veh_ui.track_scale = 1;
        self.veh_ui.track_width = 3;
        self.veh_ui.saved = active.map_or_else(Vec::new, |s| veh::list(&s.paths.root));
    }

    fn veh_set_profile(&mut self, p: VehicleProfile, cx: &mut Context<Self>) {
        let name = p.name.clone();
        self.veh_ui.name.update(cx, |t, _| t.text = name);
        self.veh_ui.profile = p;
        self.veh_ui.selected_point = 0;
        self.veh_ui.drive_sample = 0;
        self.veh_ui.status = None;
    }

    fn veh_current(&self, cx: &Context<Self>) -> VehicleProfile {
        let mut p = self.veh_ui.profile.clone();
        let n = self.veh_ui.name.read(cx).text.trim().to_owned();
        if !n.is_empty() {
            p.name = n;
        }
        p
    }

    fn veh_apply(&mut self, target: &ProjectAction, cx: &mut Context<Self>) {
        let Some(s) = target.resolve(self) else { return };
        let root = s.paths.root.clone();
        let p = self.veh_current(cx);
        let object = self.veh_ui.assign_to.read(cx).text.trim().to_owned();
        if !self.veh_ui.pending.insert(root.clone()) {
            return;
        }
        let scope = target.clone();
        self.veh_ui.status = Some(("applying in Unity…".into(), MUTED));
        let handle = self.backend.rt.spawn(async move { s.vehicle_profile_apply(&p, None, if object.is_empty() { None } else { Some(object.as_str()) }).await });
        cx.spawn(async move |this, cx| {
            let r = handle.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
            let _ = this.update(cx, |app, cx| {
                app.veh_ui.pending.remove(&root);
                if scope.resolve(app).is_none() {
                    if app.backend.studio().is_some_and(|studio| scope.owns(&studio)) {
                        app.veh_ui.status = Some((
                            "Unity request ended after the project selection changed. Check Unity before retrying.".into(),
                            WARN,
                        ));
                    }
                    cx.notify();
                    return;
                }
                app.veh_ui.status = Some(match r {
                    Ok(v) => {
                        let unknown = v["unknown"].as_array().map(|a| a.len()).unwrap_or(0);
                        let assigned = v["assigned"]["component"].as_str().map(|c| format!(" — assigned to {} ({c})", v["assigned"]["object"].as_str().unwrap_or_default())).unwrap_or_default();
                        (
                            format!("{} {}{assigned}{}", if v["created"] == true { "created" } else { "updated" }, v["path"].as_str().unwrap_or_default(), if unknown > 0 { format!(" — the kit doesn't know {}: update the vehicles kit", v["unknown"]) } else { String::new() }),
                            if unknown > 0 { WARN } else { OK },
                        )
                    }
                    Err(e) => (format!("apply failed: {e:#}"), ERR),
                });
                cx.notify();
            });
        })
        .detach();
    }

    fn veh_build_track(&mut self, target: &ProjectAction, t: veh::TestTrack, width: usize, cx: &mut Context<Self>) {
        let Some(s) = target.resolve(self) else { return };
        let root = s.paths.root.clone();
        if !self.veh_ui.pending.insert(root.clone()) {
            return;
        }
        let scope = target.clone();
        self.veh_ui.status = Some((format!("building the {} test track…", t.kind.label()), MUTED));
        let handle = self.backend.rt.spawn(async move { s.vehicle_test_track_build(&t, width).await });
        cx.spawn(async move |this, cx| {
            let r = handle.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
            let _ = this.update(cx, |app, cx| {
                app.veh_ui.pending.remove(&root);
                if scope.resolve(app).is_none() {
                    if app.backend.studio().is_some_and(|studio| scope.owns(&studio)) {
                        app.veh_ui.status = Some((
                            "Unity request ended after the project selection changed. Check Unity before retrying.".into(),
                            WARN,
                        ));
                    }
                    cx.notify();
                    return;
                }
                app.veh_ui.status = Some(match r {
                    Ok(scene) => (format!("Test scene saved · {scene}"), OK),
                    Err(e) => (format!("track build failed: {e:#}"), ERR),
                });
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn vehicles_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        let active = self.backend.studio();
        self.veh_track_project(active.as_ref(), cx);
        let target = active.as_ref().map(|studio| ProjectAction::capture(self, studio));
        let apply_target = target.clone();
        let p = self.veh_ui.profile.clone();
        let est = veh::estimate(&p);
        let has_project = active.is_some();
        let busy = active.as_ref().is_some_and(|s| self.veh_ui.pending.contains(&s.paths.root));
        let mut root = div().flex().flex_col().gap_1().child(div().text_xs().text_color(rgb(MUTED)).child(
            "Tune cars, boats and hovercraft. The performance readouts are estimates from the same physics the kit uses (torque curve × gears, grip, drag). Apply to Unity writes a VehicleProfile asset (vehicles starter kit) — every value is [Tweakable], so keep tuning in Play Mode from the Tweak tab. Docs: docs/environment-and-vehicles.md.",
        ));

        // ------------------------------------------------------------ presets + saved + actions
        let mut presets = div().flex().flex_wrap().gap_1().items_center().child(div().text_xs().text_color(rgb(MUTED)).child("Start from:"));
        for (i, pr) in veh::presets().into_iter().enumerate() {
            let label = format!("{} ({})", pr.name, pr.kind.as_str());
            presets = presets.child(button(sid(&[&"veh-pre", &i]), label, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                this.veh_set_profile(pr.clone(), cx);
                cx.notify();
            })));
        }
        for (i, n) in self.veh_ui.saved.clone().into_iter().enumerate() {
            let target = target.clone();
            presets = presets.child(button(sid(&[&"veh-saved", &i]), format!("📄 {n}"), MUTED).on_click(cx.listener(move |this, _, _, cx| {
                if let Some(s) = target.as_ref().and_then(|target| target.resolve(this)) {
                    match veh::load(&s.paths.root, &n) {
                        Ok(p) => this.veh_set_profile(p, cx),
                        Err(e) => this.veh_ui.status = Some((format!("{e:#}"), ERR)),
                    }
                }
                cx.notify();
            })));
        }
        root = root.child(presets);
        let save_target = target.clone();
        root = root.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .flex_wrap()
                .items_center()
                .child(div().w(px(220.)).max_w_full().child(self.veh_ui.name.clone()))
                .child(div().w(px(300.)).max_w_full().child(self.veh_ui.assign_to.clone()))
                .child(button("veh-save", "Save", OK).on_click(cx.listener(move |this, _, _, cx| {
                    let p = this.veh_current(cx);
                    if let Some(s) = save_target.as_ref().and_then(|target| target.resolve(this)) {
                        this.veh_ui.status = Some(match veh::save(&s.paths.root, &p) {
                            Ok(rel) => (format!("saved {rel}"), OK),
                            Err(e) => (format!("{e:#}"), ERR),
                        });
                        this.veh_ui.profile.name = p.name;
                        this.veh_ui.saved = veh::list(&s.paths.root);
                    }
                    cx.notify();
                })))
                .child(primary("veh-apply", if busy { "Working…" } else { "Apply to Unity" }, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(target) = &apply_target {
                        this.veh_apply(target, cx);
                    }
                    cx.notify();
                })))
                .child(div().text_xs().text_color(rgb(MUTED)).child(veh::asset_path(&self.veh_current(cx).name))),
        );
        if let Some((m, c)) = &self.veh_ui.status {
            root = root.child(div().text_xs().text_color(rgb(*c)).child(m.clone()));
        }
        if !has_project {
            root = root.child(div().text_xs().text_color(rgb(MUTED)).child("Open a project to save or apply (the estimates work without one)."));
        }

        // ------------------------------------------------------------ kind / drivetrain toggles
        let mut kinds = div().flex().flex_wrap().gap_1().items_center().child(div().text_xs().text_color(rgb(MUTED)).child("Kind:"));
        for k in VehicleKind::ALL {
            kinds = kinds.child(button(sid(&[&"veh-kind", &k.as_str()]), k.as_str(), if p.kind == k { WARN } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.veh_ui.profile.kind = k;
                cx.notify();
            })));
        }
        if p.kind == VehicleKind::Car {
            kinds = kinds.child(div().text_xs().text_color(rgb(MUTED)).child("  Drive:"));
            for d in [Drivetrain::Fwd, Drivetrain::Rwd, Drivetrain::Awd] {
                kinds = kinds.child(button(sid(&[&"veh-dt", &d.as_str()]), d.as_str().to_uppercase(), if p.drivetrain == d { WARN } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    this.veh_ui.profile.drivetrain = d;
                    cx.notify();
                })));
            }
            kinds = kinds.child(button("veh-diff", if p.differential == Differential::Locked { "diff: locked" } else { "diff: open" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
                let d = &mut this.veh_ui.profile.differential;
                *d = if *d == Differential::Open { Differential::Locked } else { Differential::Open };
                cx.notify();
            })));
        }
        root = root.child(kinds);

        // ------------------------------------------------------------ fields | derived
        let mut inputs = div().flex().flex_col().gap_0p5();
        let mut group = "";
        for f in veh::fields_for(p.kind) {
            if f.group != group {
                group = f.group;
                inputs = inputs.child(section(f.group.to_uppercase()));
            }
            inputs = inputs.child(self.veh_row(f.key, cx));
        }

        let mut right = div().flex().flex_col().gap_1()
            .child(desk.heading("Acceleration", "Acceleration preview"))
            .child(self.veh_drive_preview(&p, cx));
        let rows: Vec<(&str, String)> = match p.kind {
            VehicleKind::Car => vec![
                ("Top speed", format!("{} km/h ({}{})", f2(est.top_speed_kmh), est.limited_by, est.top_speed_gear.map(|g| format!(", gear {g}")).unwrap_or_default())),
                ("0–100 km/h", est.zero_to_100_s.map(|s| format!("{} s{}", f2(s), if est.launch_traction_limited { " (wheelspin-limited launch)" } else { "" })).unwrap_or_else(|| "doesn't reach 100 km/h".into())),
                ("Peak power", format!("{} kW at {} rpm · {} N·m peak torque", f2(est.peak_power_kw), f2(est.peak_power_rpm), f2(est.peak_torque_nm))),
                ("Power to weight", format!("{} kW/t", f2(est.kw_per_tonne))),
                ("Weight front / rear", format!("{} kg / {} kg ({}% front)", f2(est.front_kg), f2(est.rear_kg), f2(p.weight_front * 100.0))),
                ("Gear top speeds", est.speed_per_gear_kmh.iter().enumerate().map(|(i, s)| format!("{}: {}", i + 1, f2(*s))).collect::<Vec<_>>().join(" · ")),
            ],
            _ => vec![
                ("Top speed", format!("{} km/h ({})", f2(est.top_speed_kmh), est.limited_by)),
                ("90% of top speed", est.time_to_90pct_top_s.map(|s| format!("{} s", f2(s))).unwrap_or_else(|| "—".into())),
                ("Power to weight", format!("{} kW/t", f2(est.kw_per_tonne))),
                ("Mass", format!("{} kg", f2(p.mass))),
            ],
        };
        let mut table = div().flex().flex_col().gap_0p5().child(desk.heading("Metrics", "Metrics"));
        for (k, v) in rows {
            table = table.child(div().flex().gap_2().child(div().w(px(140.)).text_xs().text_color(rgb(MUTED)).child(k)).child(div().flex_1().text_xs().text_color(rgb(TEXT)).child(v)));
        }


        if p.kind == VehicleKind::Car {
            // torque curve editor
            right = right.child(desk.heading("Torque", format!("TORQUE CURVE — {} N·m peak at {} rpm max (click a cell to move the selected point there)", f2(p.max_torque), f2(p.max_rpm))));
            right = right.child(self.veh_curve_editor(&p, cx));
            let sel = self.veh_ui.selected_point.min(p.torque_curve.len().saturating_sub(1));
            let mut pts = div().flex().flex_wrap().gap_1().items_center();
            for (i, pt) in p.torque_curve.iter().enumerate() {
                pts = pts.child(button(sid(&[&"veh-pt", &i]), format!("{} rpm → {}%", f2(pt[0] * p.max_rpm), f2(pt[1] * 100.0)), if i == sel { WARN } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    this.veh_ui.selected_point = i;
                    cx.notify();
                })));
            }
            pts = pts
                .child(button("veh-pt-add", "+ point", OK).on_click(cx.listener(move |this, _, _, cx| {
                    this.veh_ui.selected_point = add_curve_point(&mut this.veh_ui.profile.torque_curve, sel);
                    cx.notify();
                })))
                .child(button("veh-pt-del", "− point", ERR).on_click(cx.listener(move |this, _, _, cx| {
                    let c = &mut this.veh_ui.profile.torque_curve;
                    if c.len() > 2 && sel < c.len() {
                        c.remove(sel);
                        this.veh_ui.selected_point = sel.saturating_sub(1);
                    }
                    cx.notify();
                })));
            right = right.child(pts);

            // gears
            let mut gears = div().flex().flex_wrap().gap_1().items_center().child(desk.heading("Gears", "Gears"));
            for (i, g) in p.gears.iter().enumerate() {
                gears = gears.child(
                    div()
                        .flex()
                        .gap_0p5()
                        .items_center()
                        .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{}:", i + 1)))
                        .child(button(sid(&[&"veh-gd", &i]), "−", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(g) = this.veh_ui.profile.gears.get_mut(i) {
                                *g = ((*g - 0.05).max(0.3) * 100.0).round() / 100.0;
                            }
                            cx.notify();
                        })))
                        .child(div().min_w(px(30.)).text_xs().text_color(rgb(ACCENT)).child(f2(*g)))
                        .child(button(sid(&[&"veh-gi", &i]), "+", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            if let Some(g) = this.veh_ui.profile.gears.get_mut(i) {
                                *g = ((*g + 0.05).min(8.0) * 100.0).round() / 100.0;
                            }
                            cx.notify();
                        }))),
                );
            }
            gears = gears
                .child(button("veh-g-add", "+ gear", OK).on_click(cx.listener(|this, _, _, cx| {
                    let g = &mut this.veh_ui.profile.gears;
                    if g.len() < 10 {
                        let last = g.last().copied().unwrap_or(1.0);
                        g.push(((last * 0.8).max(0.3) * 100.0).round() / 100.0);
                    }
                    cx.notify();
                })))
                .child(button("veh-g-del", "− gear", ERR).on_click(cx.listener(|this, _, _, cx| {
                    if this.veh_ui.profile.gears.len() > 1 {
                        this.veh_ui.profile.gears.pop();
                    }
                    cx.notify();
                })));
            right = right.child(gears);
        }

        right = right.child(table);
        let issues = veh::review(&p);
        right = right.child(desk.heading("Notes", "Notes"));
        if issues.is_empty() {
            right = right.child(chip("no warnings", OK));
        }
        for i in issues {
            right = right.child(div().text_xs().text_color(rgb(WARN)).child(format!("• {i}")));
        }

        // test track
        right = right.child(desk.heading("Test track", "Test track"));
        let mut tk = div().flex().flex_wrap().gap_1().items_center();
        for k in TrackKind::ALL {
            tk = tk.child(button(sid(&[&"veh-tk", &k.as_str()]), k.label(), if self.veh_ui.track == k { WARN } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.veh_ui.track = k;
                cx.notify();
            })));
        }
        let (scale, width) = (self.veh_ui.track_scale, self.veh_ui.track_width);
        tk = tk
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("size {scale}")))
            .child(button("veh-ts-d", "−", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.veh_ui.track_scale = this.veh_ui.track_scale.saturating_sub(1).max(1);
                cx.notify();
            })))
            .child(button("veh-ts-i", "+", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.veh_ui.track_scale = (this.veh_ui.track_scale + 1).min(3);
                cx.notify();
            })))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("road {width} cells")))
            .child(button("veh-tw-d", "−", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.veh_ui.track_width = this.veh_ui.track_width.saturating_sub(1).max(2);
                cx.notify();
            })))
            .child(button("veh-tw-i", "+", MUTED).on_click(cx.listener(|this, _, _, cx| {
                this.veh_ui.track_width = (this.veh_ui.track_width + 1).min(6);
                cx.notify();
            })));
        right = right.child(tk);
        match veh::test_track(self.veh_ui.track, scale, width) {
            Ok(t) => {
                right = right.child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} × {} cells of {} m · {} ≈ {} m", t.sketch.width, t.sketch.height, f2(t.cell_size), if t.kind == TrackKind::HillClimb { "run" } else { "lap" }, f2(t.lap_cells as f32 * t.cell_size))));
                match LevelMap::new(&t.layout) {
                    Ok(map) => {
                        right = right.child(Arc::new(map).view(false, 184.));
                        let mut legend = div().flex().flex_wrap().gap_2();
                        for (tile, label) in [(b'.', "Road"), (b'#', "Barrier"), (b'/', "Ramp"), (b'S', "Start"), (b'G', "Finish")] {
                            if !t.sketch.rows.iter().any(|row| row.as_bytes().contains(&tile)) {
                                continue;
                            }
                            legend = legend.child(div().flex().items_center().gap_1()
                                .child(div().size(px(7.)).rounded_xs().bg(rgb(cell_color(tile, 0).unwrap_or(MUTED))))
                                .child(div().text_xs().text_color(rgb(MUTED)).child(label)));
                        }
                        right = right.child(legend)
                            .child(div().text_xs().text_color(rgb(TEXT)).child(t.scene_path(width)))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(
                                "Build opens a separate test scene in Unity. Save any open edits first.",
                            ));
                        if let Some(target) = target.filter(|_| !busy) {
                            right = right.child(primary("veh-track-build", "Build test scene", ACCENT)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.veh_build_track(&target, t.clone(), width, cx);
                                    cx.notify();
                                })));
                        }
                    }
                    Err(error) => right = right.child(div().text_xs().text_color(rgb(ERR)).child(format!("Track preview: {error:#}"))),
                }
            }
            Err(e) => right = right.child(div().text_xs().text_color(rgb(ERR)).child(format!("{e:#}"))),
        }

        root.child(
            div()
                .w_full()
                .min_w_0()
                .flex()
                .flex_wrap()
                .gap_3()
                .items_start()
                .child(right.w(px(400.)).max_w_full().min_w_0().flex_grow(1.))
                .child(inputs.w(px(400.)).max_w_full().min_w_0().flex_grow(1.)),
        )
    }

    fn veh_drive_preview(&self, profile: &VehicleProfile, cx: &mut Context<Self>) -> impl IntoElement {
        let samples = veh::drive_preview(profile);
        let selected = self.veh_ui.drive_sample.min(samples.len() - 1);
        let sample = samples[selected];
        let highest = samples.iter().map(|sample| sample.speed_kmh).fold(1.0f32, f32::max);
        let duration = veh::DRIVE_PREVIEW_SECONDS as f32;
        let max_speed = (highest / 20.0).ceil() * 20.0;
        let plot: Vec<_> = samples.iter()
            .map(|sample| (sample.time_s / duration, 1.0 - sample.speed_kmh / max_speed))
            .collect();
        let marker = plot[selected];
        let seek = |index: usize| cx.listener(move |app: &mut StudioApp, _: &gpui::ClickEvent, _, cx| {
            app.veh_ui.drive_sample = index;
            cx.notify();
        });
        let mut track = div().flex().gap_px().h(px(20.));
        for index in 0..samples.len() {
            track = track.child(div().id(("veh-drive-sample", index as u64))
                .flex_1().h_full().cursor_pointer()
                .bg(rgb(if index == selected { ACCENT } else { PANEL2 }))
                .on_click(seek(index)));
        }
        let gear = match sample.gear {
            Some(gear) if sample.shifting => format!(" · shifting to gear {gear}"),
            Some(gear) => format!(" · gear {gear}"),
            None => String::new(),
        };

        div().flex().flex_col().gap_1()
            .child(div().text_xs().text_color(rgb(MUTED))
                .child(format!("Full-throttle estimate · flat ground · 0–{} km/h", f2(max_speed))))
            .child(div().h(px(92.)).w_full().bg(rgb(BG)).rounded_md().overflow_hidden().child(
                canvas(|_, _, _| {}, move |bounds: Bounds<Pixels>, _, window, _| {
                    let inset = px(8.);
                    let at = |(x, y): (f32, f32)| point(
                        bounds.origin.x + inset + (bounds.size.width - inset * 2.).max(px(1.)) * x,
                        bounds.origin.y + inset + (bounds.size.height - inset * 2.).max(px(1.)) * y,
                    );
                    let mut stroke = |points: &[(f32, f32)], width: f32, color| {
                        let mut path = PathBuilder::stroke(px(width));
                        path.move_to(at(points[0]));
                        for point in &points[1..] {
                            path.line_to(at(*point));
                        }
                        if let Ok(path) = path.build() {
                            window.paint_path(path, rgb(color));
                        }
                    };
                    stroke(&[(0., 0.5), (1., 0.5)], 1., PANEL2);
                    stroke(&[(0., 1.), (1., 1.)], 1., PANEL2);
                    stroke(&plot, 2., ACCENT);
                    stroke(&[(marker.0, 0.), (marker.0, 1.)], 1., WARN);
                }).size_full(),
            ))
            .child(track)
            .child(div().flex().flex_wrap().gap_2().items_center()
                .child(button("veh-drive-start", "Start", MUTED).on_click(seek(0)))
                .child(button("veh-drive-mid", "6 s", MUTED).on_click(seek(samples.len() / 2)))
                .child(button("veh-drive-end", "12 s", MUTED).on_click(seek(samples.len() - 1)))
                .child(div().text_xs().text_color(rgb(TEXT))
                    .child(format!("{} s · {} km/h{gear}", f2(sample.time_s), f2(sample.speed_kmh)))))
    }

    fn veh_row(&self, key: &'static str, cx: &mut Context<Self>) -> impl IntoElement {
        let spec = FIELDS.iter().find(|f| f.key == key).expect("known field");
        let v = self.veh_ui.profile.get(key).unwrap_or(spec.min);
        let frac = ((v - spec.min) / (spec.max - spec.min)).clamp(0.0, 1.0);
        let set = |x: f32| {
            cx.listener(move |this: &mut StudioApp, _: &gpui::ClickEvent, _: &mut gpui::Window, cx: &mut Context<StudioApp>| {
                let _ = this.veh_ui.profile.set(key, x);
                cx.notify();
            })
        };
        let mut bar = div().flex().flex_1().h(px(14.)).gap(px(1.));
        for i in 0..CELLS {
            let at = (i as f32 + 0.5) / CELLS as f32;
            let target = spec.min + (spec.max - spec.min) * at;
            bar = bar.child(div().id(sid(&[&"veh-c", &key, &i])).flex_1().h_full().rounded_xs().bg(rgb(if at <= frac + 1e-6 { ACCENT } else { BORDER })).cursor_pointer().on_click(set(target)));
        }
        div()
            .flex()
            .gap_1()
            .items_center()
            .child(div().w(px(150.)).text_xs().text_color(rgb(TEXT)).child(spec.label))
            .child(button(sid(&[&"veh-d", &key]), "−", MUTED).on_click(set(v - spec.step)))
            .child(bar)
            .child(button(sid(&[&"veh-i", &key]), "+", MUTED).on_click(set(v + spec.step)))
            .child(div().w(px(90.)).text_xs().text_color(rgb(ACCENT)).child(format!("{} {}", f2(v), spec.unit)))
    }

    fn veh_curve_editor(&self, p: &VehicleProfile, cx: &mut Context<Self>) -> impl IntoElement {
        let torque: Vec<(f32, f32)> = (0..=60)
            .map(|i| {
                let x = i as f32 / 60.0;
                (x, CURVE_H - veh::curve(&p.torque_curve, x).clamp(0.0, 1.0) * (CURVE_H - 6.0) - 3.0)
            })
            .collect();
        // power = torque × rpm, normalised to its own peak
        let pw: Vec<f32> = (0..=60).map(|i| i as f32 / 60.0).map(|x| veh::curve(&p.torque_curve, x) * x).collect();
        let peak = pw.iter().copied().fold(1e-6f32, f32::max);
        let power: Vec<(f32, f32)> = pw.iter().enumerate().map(|(i, v)| (i as f32 / 60.0, CURVE_H - v / peak * (CURVE_H - 6.0) - 3.0)).collect();
        let points: Vec<(f32, f32)> = p.torque_curve.iter().map(|q| (q[0], CURVE_H - q[1].clamp(0.0, 1.0) * (CURVE_H - 6.0) - 3.0)).collect();
        let shift = (p.shift_up_rpm / p.max_rpm.max(1.0)).clamp(0.0, 1.0);
        let sel = self.veh_ui.selected_point;
        let mut grid = div().absolute().size_full().flex().flex_col();
        for r in 0..GRID_Y {
            let y = 1.0 - r as f32 / (GRID_Y - 1) as f32;
            let mut row = div().flex().flex_1();
            for c in 0..GRID_X {
                let x = c as f32 / (GRID_X - 1) as f32;
                row = row.child(div().id(sid(&[&"veh-cg", &r, &c])).flex_1().h_full().cursor_pointer().on_click(cx.listener(move |this, _, _, cx| {
                    let curve = &mut this.veh_ui.profile.torque_curve;
                    let i = this.veh_ui.selected_point.min(curve.len().saturating_sub(1));
                    // move the selected point; keep its rpm if it is an end point
                    let x = if curve.is_empty() || (i != 0 && i + 1 != curve.len()) { x } else { curve[i][0] };
                    if let Some(pt) = curve.get_mut(i) {
                        *pt = [x, y];
                        curve.sort_by(|a, b| a[0].total_cmp(&b[0]));
                        this.veh_ui.selected_point = curve.iter().position(|q| q[0] == x && q[1] == y).unwrap_or(i);
                    } else {
                        this.veh_ui.selected_point = move_curve_point(curve, x, y);
                    }
                    cx.notify();
                })));
            }
            grid = grid.child(row);
        }
        div()
            .flex()
            .flex_col()
            .gap_0p5()
            .child(
                div()
                    .relative()
                    .w_full()
                    .overflow_hidden()
                    .h(px(CURVE_H))
                    .bg(rgb(BG))
                    .rounded_md()
                    .border_1()
                    .border_color(rgb(BORDER))
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |b: Bounds<Pixels>, _, window, _| {
                                let width = f32::from(b.size.width);
                                let at = |p: (f32, f32)| point(b.origin.x + px(p.0 * width), b.origin.y + px(p.1));
                                let mut line = |pts: &[(f32, f32)], width: f32, color: u32| {
                                    if pts.len() < 2 {
                                        return;
                                    }
                                    let mut pb = PathBuilder::stroke(px(width));
                                    pb.move_to(at(pts[0]));
                                    for q in &pts[1..] {
                                        pb.line_to(at(*q));
                                    }
                                    if let Ok(path) = pb.build() {
                                        window.paint_path(path, rgb(color));
                                    }
                                };
                                for i in 1..4 {
                                    let x = i as f32 / 4.0;
                                    line(&[(x, 0.0), (x, CURVE_H)], 1.0, PANEL2);
                                }
                                line(&[(shift, 0.0), (shift, CURVE_H)], 1.0, ERR);
                                line(&power, 1.5, WARN);
                                line(&torque, 2.0, ACCENT);
                                for (i, q) in points.iter().enumerate() {
                                    let r = if i == sel { 5.0 } else { 3.0 };
                                    let dx = r / width.max(1.0);
                                    line(&[(q.0 - dx, q.1), (q.0 + dx, q.1)], 2.0, if i == sel { OK } else { TEXT });
                                    line(&[(q.0, q.1 - r), (q.0, q.1 + r)], 2.0, if i == sel { OK } else { TEXT });
                                }
                            },
                        )
                        .absolute()
                        .size_full(),
                    )
                    .child(grid),
            )
            .child(div().flex().flex_wrap().gap_2().child(div().text_xs().text_color(rgb(ACCENT)).child("━ torque")).child(div().text_xs().text_color(rgb(WARN)).child("━ power (relative)")).child(div().text_xs().text_color(rgb(ERR)).child("| shift-up rpm")).child(div().text_xs().text_color(rgb(OK)).child("+ selected point")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn curve_point_editing_keeps_the_curve_sorted() {
        let mut c = vec![[0.0, 0.5], [0.5, 1.0], [1.0, 0.7]];
        let i = move_curve_point(&mut c, 0.4, 0.9);
        assert_eq!(c[i], [0.4, 0.9]);
        assert!(c.windows(2).all(|w| w[0][0] <= w[1][0]));
        let j = add_curve_point(&mut c, 0);
        assert_eq!(c.len(), 4);
        assert!((c[j][0] - 0.2).abs() < 1e-6);
        let k = add_curve_point(&mut c, 3);
        assert_eq!(c.len(), 5);
        assert!(c.windows(2).all(|w| w[0][0] <= w[1][0]), "{c:?} (k={k})");
        let mut e = vec![];
        assert_eq!(move_curve_point(&mut e, 2.0, -1.0), 0);
        assert_eq!(e, vec![[1.0, 0.0]]);
    }
}
