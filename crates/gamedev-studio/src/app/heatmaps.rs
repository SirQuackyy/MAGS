//! Heatmaps tab: where playtesters (humans and the AI playtester) spend time, die and trigger
//! events, drawn over a top-down capture of the level. Data comes from the recorder's
//! `positions` / `telemetry` in `Tests/Replays/*/log.json`.

use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, img, prelude::*, px, rgb, Context, Entity, SharedString};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use studio_core::events::Level;
use studio_core::heatmap::{self, HeatFilter, HeatLayer, HeatSession, MapInfo, MapTransform};
use studio_media::heatmap::{Peak, RenderOptions};

#[derive(Debug, Clone)]
pub struct HeatResult {
    pub image: PathBuf,
    pub sessions: usize,
    pub points: usize,
    pub off_map: usize,
    pub total: f64,
    pub on_map: bool,
    pub hotspots: Vec<([f64; 2], f32)>,
}

pub struct HeatmapUi {
    sessions: Vec<HeatSession>,
    scene: Option<String>,
    layer: HeatLayer,
    since_days: Option<u32>,
    build: Option<Entity<TextInput>>,
    excluded: BTreeSet<String>,
    sigma: f32,
    opacity: f32,
    result: Option<HeatResult>,
    loaded_ms: i64,
    busy: Option<&'static str>,
}

impl Default for HeatmapUi {
    fn default() -> Self {
        Self { sessions: vec![], scene: None, layer: HeatLayer::Positions, since_days: None, build: None, excluded: BTreeSet::new(), sigma: 12.0, opacity: 0.75, result: None, loaded_ms: 0, busy: None }
    }
}

/// Render `layer` for the filtered sessions over the stored map (or a frame around the data).
pub fn render_heatmap(sessions: &[HeatSession], filter: &HeatFilter, layer: &HeatLayer, map: Option<&MapInfo>, sigma: f32, opacity: f32, out: &Path) -> anyhow::Result<HeatResult> {
    let c = heatmap::collect(sessions, filter, layer);
    let deaths = if *layer == HeatLayer::Positions { heatmap::collect(sessions, filter, &HeatLayer::Deaths).points } else { vec![] };
    let t: MapTransform = match map {
        Some(m) => m.transform,
        None => MapTransform::fit(&c.points, heatmap::guess_plane(&c.points), 1024, 0.08).ok_or_else(|| anyhow::anyhow!("no {} in the selected recordings", layer.label()))?,
    };
    let (px_points, off_map) = heatmap::to_pixels(&c.points, &t);
    let markers: Vec<(f64, f64)> = heatmap::to_pixels(&deaths, &t).0.into_iter().map(|p| (p.0, p.1)).collect();
    let opts = RenderOptions { sigma_px: sigma, opacity, ..Default::default() };
    let r = studio_media::heatmap::render(map.map(|m| m.image.as_path()), t.width, t.height, &px_points, &markers, opts, out)?;
    Ok(HeatResult {
        image: out.to_owned(),
        sessions: c.sessions.len(),
        points: c.points.len(),
        off_map,
        total: c.total,
        on_map: r.on_map,
        hotspots: r.peaks.iter().map(|p: &Peak| (t.pixel_to_world(p.x as f64 + 0.5, p.y as f64 + 0.5), p.value)).collect(),
    })
}

impl StudioApp {
    fn refresh_heatmaps(&mut self, force: bool) {
        let now = studio_core::db::now_ms();
        if !force && now - self.heatmap_ui.loaded_ms < 5000 {
            return;
        }
        self.heatmap_ui.loaded_ms = now;
        if let Some(s) = self.backend.studio() {
            self.heatmap_ui.sessions = s.heat_sessions();
            if self.heatmap_ui.scene.is_none() {
                self.heatmap_ui.scene = heatmap::busiest_scene(&self.heatmap_ui.sessions);
            }
        }
    }

    fn heat_filter(&self, cx: &Context<Self>) -> HeatFilter {
        let ui = &self.heatmap_ui;
        let build = ui.build.as_ref().map(|b| b.read(cx).text.trim().to_owned()).filter(|b| !b.is_empty());
        let names: Vec<String> = ui.sessions.iter().filter(|s| !ui.excluded.contains(&s.name)).map(|s| s.name.clone()).collect();
        HeatFilter {
            scene: ui.scene.clone(),
            since_ms: ui.since_days.map(|d| studio_core::db::now_ms() - d as i64 * 86_400_000),
            until_ms: None,
            build,
            // an explicit list only when the user excluded some
            sessions: if ui.excluded.is_empty() { vec![] } else { names },
        }
    }

    fn render_heat(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let filter = self.heat_filter(cx);
        let ui = &self.heatmap_ui;
        let (sessions, layer, sigma, opacity) = (ui.sessions.clone(), ui.layer.clone(), ui.sigma, ui.opacity);
        let root = s.paths.root.clone();
        let scene = ui.scene.clone().unwrap_or_default();
        // a new file per render (images are cached by path); the previous one is removed
        let out = root.join(heatmap::OUT_DIR).join(format!("{}-{}-{}.png", heatmap::map_key(&scene), layer.slug(), studio_core::db::now_ms()));
        self.heatmap_ui.busy = Some("rendering…");
        self.run_bg(
            "heatmap",
            async move {
                Ok(tokio::task::spawn_blocking(move || {
                    let map = heatmap::load_map(&root, &scene);
                    render_heatmap(&sessions, &filter, &layer, map.as_ref(), sigma, opacity, &out)
                })
                .await?)
            },
            cx,
            |app, r: anyhow::Result<HeatResult>| {
                app.heatmap_ui.busy = None;
                match r {
                    Ok(res) => {
                        if let Some(old) = app.heatmap_ui.result.replace(res) {
                            let _ = std::fs::remove_file(old.image);
                        }
                    }
                    Err(e) => app.backend.log(Level::Warn, "heatmap", format!("{e:#}")),
                }
            },
        );
    }

    fn capture_heat_map(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let Some(scene) = self.heatmap_ui.scene.clone() else {
            self.backend.log(Level::Warn, "heatmap", "no recording names a scene yet — record a playtest first");
            return;
        };
        self.heatmap_ui.busy = Some("capturing level…");
        self.run_bg("heatmap", async move { Ok(s.heatmap_capture_map(&scene, 1024).await) }, cx, |app, r: anyhow::Result<MapInfo>| {
            app.heatmap_ui.busy = None;
            match r {
                Ok(_) => {}
                Err(e) => app.backend.log(Level::Error, "heatmap", format!("{e:#}")),
            }
        });
    }

    fn export_heat(&mut self) {
        let (Some(s), Some(res)) = (self.backend.studio(), self.heatmap_ui.result.as_ref()) else { return };
        let stamp = jiff::Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y%m%d-%H%M").to_string();
        let rel = heatmap::export_rel(self.heatmap_ui.scene.as_deref().unwrap_or("level"), &self.heatmap_ui.layer, &stamp);
        let dst = s.paths.root.join(&rel);
        let r = dst.parent().map(std::fs::create_dir_all).transpose().and_then(|_| std::fs::copy(&res.image, &dst).map(|_| ()));
        match r {
            Ok(()) => self.backend.log(Level::Info, "heatmap", format!("exported {rel}")),
            Err(e) => self.backend.log(Level::Error, "heatmap", format!("export failed: {e}")),
        }
    }

    pub(super) fn heatmaps_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        self.refresh_heatmaps(false);
        if self.heatmap_ui.build.is_none() {
            self.heatmap_ui.build = Some(cx.new(|cx| TextInput::new(cx, "Build filter: commit prefix, branch or app version (empty = all)", false)));
        }
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        let filter = self.heat_filter(cx);
        let ui = &self.heatmap_ui;
        let map = root.as_ref().zip(ui.scene.as_ref()).and_then(|(r, s)| heatmap::load_map(r, s));
        let events = heatmap::event_names(&ui.sessions, &HeatFilter { sessions: vec![], ..filter.clone() });

        let mut scenes: Vec<String> = ui.sessions.iter().map(|s| s.scene.clone()).filter(|s| !s.is_empty()).collect::<BTreeSet<_>>().into_iter().collect();
        if scenes.is_empty() {
            scenes.extend(ui.scene.clone());
        }
        let scene_btns: Vec<_> = scenes
            .into_iter()
            .enumerate()
            .map(|(i, sc)| {
                let on = ui.scene.as_deref() == Some(sc.as_str());
                let label = Path::new(&sc).file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_else(|| sc.clone());
                button(("hm-scene", i as u64), label, if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    this.heatmap_ui.scene = Some(sc.clone());
                    cx.notify();
                }))
            })
            .collect();
        let mut layers: Vec<HeatLayer> = vec![HeatLayer::Positions, HeatLayer::Deaths];
        layers.extend(events.keys().filter(|n| !heatmap::is_death(n)).take(12).map(|n| HeatLayer::Event(n.clone())));
        let layer_btns: Vec<_> = layers
            .into_iter()
            .enumerate()
            .map(|(i, l)| {
                let on = ui.layer == l;
                let label = match &l {
                    HeatLayer::Event(n) => format!("{n} ({})", events.get(n).copied().unwrap_or(0)),
                    other => other.label(),
                };
                button(("hm-layer", i as u64), label, if on { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    this.heatmap_ui.layer = l.clone();
                    cx.notify();
                }))
            })
            .collect();
        let date_btns: Vec<_> = [(None, "all time"), (Some(1u32), "24 h"), (Some(7), "7 days"), (Some(30), "30 days")]
            .into_iter()
            .enumerate()
            .map(|(i, (d, label))| {
                button(("hm-date", i as u64), label, if ui.since_days == d { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                    this.heatmap_ui.since_days = d;
                    cx.notify();
                }))
            })
            .collect();
        let step = |id: &'static str, label: &'static str, f: fn(&mut HeatmapUi)| {
            button(id, label, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                f(&mut this.heatmap_ui);
                cx.notify();
            }))
        };

        let mut rows = vec![];
        for (ix, s) in ui.sessions.iter().filter(|s| ui.scene.as_deref().is_none_or(|sc| s.scene == sc)).enumerate() {
            let on = !ui.excluded.contains(&s.name);
            let deaths = s.events.iter().filter(|e| heatmap::is_death(&e.name)).count();
            let n = s.name.clone();
            rows.push(
                div()
                    .id(("hm-sess", ix as u64))
                    .flex()
                    .gap_2()
                    .items_center()
                    .cursor_pointer()
                    .child(div().text_xs().text_color(rgb(if on { ACCENT } else { MUTED })).child(if on { "●" } else { "○" }))
                    .child(div().text_xs().text_color(rgb(TEXT)).child(s.name.clone()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "{} · {:.0} s · {} samples · {} death(s){}",
                        crate::widgets::ts_label(s.started_utc_ms),
                        s.duration_s,
                        s.positions.len(),
                        deaths,
                        if s.build.label().is_empty() { String::new() } else { format!(" · {}", s.build.label()) }
                    )))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.heatmap_ui.excluded.remove(&n) {
                            this.heatmap_ui.excluded.insert(n.clone());
                        }
                        cx.notify();
                    })),
            );
        }
        let busy = ui.busy;
        let res = ui.result.clone();
        let build_input = ui.build.clone();

        div()
            .flex()
            .flex_col()
            .gap_3()
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Where players spend time, die and trigger events. Recordings (Playtests tab, AI playtests) store the Player-tagged object's position 4× a second plus StudioTelemetry.Event(...) calls (the starter Health reports damage and deaths). Capture the level once, then render; agents get the same with playtest_heatmap.",
            ))
            .child(sections.panel("Level")
                .child(div().flex().flex_wrap().gap_1().children(scene_btns))
                .child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .child(button("hm-capture", if map.is_some() { "Re-capture level map" } else { "Capture level map (Unity)" }, if map.is_some() { MUTED } else { WARN }).on_click(cx.listener(|this, _, _, cx| {
                        if this.heatmap_ui.busy.is_none() {
                            this.capture_heat_map(cx);
                        }
                        cx.notify();
                    })))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(match &map {
                        Some(m) => format!("map {}×{} px · {:.2} units/px · captured {}", m.transform.width, m.transform.height, m.transform.units_per_pixel(), crate::widgets::ts_label(m.captured_ms)),
                        None => "no level map yet — heatmaps are drawn on a grid around the data".into(),
                    })),
            ))
            .child(sections.panel("Layer")
                .child(div().flex().flex_wrap().gap_1().children(layer_btns)))
            .child(sections.panel("Filters")
                .child(div().flex().flex_wrap().gap_1().children(date_btns))
                .when_some(build_input, |d, b| d.child(b))
                .child(
                div()
                    .flex()
                    .gap_1()
                    .items_center()
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("radius {:.0} px", ui.sigma)))
                    .child(step("hm-s-", "−", |u| u.sigma = (u.sigma - 4.0).max(2.0)))
                    .child(step("hm-s+", "+", |u| u.sigma = (u.sigma + 4.0).min(64.0)))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("opacity {:.0}%", ui.opacity * 100.0)))
                    .child(step("hm-o-", "−", |u| u.opacity = (u.opacity - 0.1).max(0.1)))
                    .child(step("hm-o+", "+", |u| u.opacity = (u.opacity + 0.1).min(1.0))),
            )
                .child(
                div()
                    .flex()
                    .gap_2()
                    .child(primary("hm-render", if busy.is_some() { busy.unwrap_or("…") } else { "▶ Render heatmap" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        if this.heatmap_ui.busy.is_none() {
                            this.render_heat(cx);
                        }
                        cx.notify();
                    })))
                    .child(button("hm-export", "Export PNG → Docs/Playtests/", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.export_heat();
                        cx.notify();
                    })))
                    .child(button("hm-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_heatmaps(true);
                        cx.notify();
                    }))),
            )
                .when_some(res, |d, r| {
                d.child(div().text_xs().text_color(rgb(OK)).child(format!(
                    "{} session(s) · {} point(s){} · {}{}",
                    r.sessions,
                    r.points,
                    if r.off_map > 0 { format!(" ({} off the map)", r.off_map) } else { String::new() },
                    if matches!(self.heatmap_ui.layer, HeatLayer::Positions) { format!("{:.0} s of play", r.total) } else { format!("{:.0} event(s)", r.total) },
                    if r.on_map { "" } else { " · no level map" }
                )))
                .child(img(r.image.clone()).w(px(530.)))
                .child(section("HOT SPOTS (world coordinates)"))
                .children(r.hotspots.iter().map(|(w, v)| div().text_xs().text_color(rgb(TEXT)).child(format!("({:.1}, {:.1}) — {:.0}%", w[0], w[1], v * 100.0))))
            }))
            .child(sections.panel("Recordings")
                .child(section(SharedString::from(format!("RECORDINGS ({}) — click to include/exclude", rows.len()))))
                .when(rows.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No recordings with heatmap data for this level yet.")))
                .children(rows)
                .child(div().flex().gap_1().child(chip(format!("{} recording(s) total", ui.sessions.len()), MUTED))))
    }
}
