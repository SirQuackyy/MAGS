//! Heatmaps tab: where playtesters (humans and the AI playtester) spend time, die and trigger
//! events, drawn over a top-down capture of the level. Data comes from the recorder's
//! `positions` / `telemetry` in `Tests/Replays/*/log.json`.

use super::{StudioApp, editor::PreviewScope, workspace::draft_owner::Owner};
use crate::widgets::{TextInput, button, chip, primary, section, theme::*};
use gpui::{Context, Div, Entity, ObjectFit, SharedString, Window, div, img, prelude::*, px, rgb};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use studio_core::heatmap::{self, HeatFilter, HeatLayer, HeatSession, MapInfo, MapTransform};
use studio_core::{engine::Studio, events::Level, guard::resolve_in_root};
use studio_media::heatmap::{Peak, RenderOptions};

#[derive(Debug)]
struct HeatResult {
    pub image: PathBuf,
    pub sessions: usize,
    pub points: usize,
    pub off_map: usize,
    pub total: f64,
    pub on_map: bool,
    pub hotspots: Vec<([f64; 2], f32)>,
}

struct RenderedHeatmap {
    scene: String,
    layer: HeatLayer,
    data: HeatResult,
    _files: tempfile::TempDir,
}

impl RenderedHeatmap {
    fn summary(&self) -> String {
        let r = &self.data;
        let volume = match self.layer {
            HeatLayer::Positions => format!("{:.0} s of play", r.total),
            _ => format!("{:.0} event(s)", r.total),
        };
        let map = if r.on_map {
            "Level map"
        } else {
            "Telemetry grid"
        };
        format!(
            "{} · {} recording(s) · {} point(s) · {} off map · {volume}",
            map, r.sessions, r.points, r.off_map
        )
    }
}

pub struct HeatmapUi {
    owner: Owner<Studio>,
    sessions: Vec<HeatSession>,
    scene: Option<String>,
    layer: HeatLayer,
    since_days: Option<u32>,
    build: Option<Entity<TextInput>>,
    excluded: BTreeSet<String>,
    sigma: f32,
    opacity: f32,
    result: Option<Arc<RenderedHeatmap>>,
    hotspot: Option<usize>,
    job: Option<Arc<()>>,
    error: Option<String>,
    loaded_ms: i64,
    busy: Option<&'static str>,
}

impl Default for HeatmapUi {
    fn default() -> Self {
        Self {
            owner: Owner::default(),
            hotspot: None,
            job: None,
            error: None,
            sessions: vec![],
            scene: None,
            layer: HeatLayer::Positions,
            since_days: None,
            build: None,
            excluded: BTreeSet::new(),
            sigma: 12.0,
            opacity: 0.75,
            result: None,
            loaded_ms: 0,
            busy: None,
        }
    }
}

/// Render `layer` for the filtered sessions over the stored map (or a frame around the data).
fn render_heatmap(
    sessions: &[HeatSession],
    filter: &HeatFilter,
    layer: &HeatLayer,
    map: Option<&MapInfo>,
    sigma: f32,
    opacity: f32,
    out: &Path,
) -> anyhow::Result<HeatResult> {
    let c = heatmap::collect(sessions, filter, layer);
    anyhow::ensure!(
        !c.points.is_empty(),
        "No {} in the selected recordings.",
        layer.label()
    );
    let deaths = if *layer == HeatLayer::Positions {
        heatmap::collect(sessions, filter, &HeatLayer::Deaths).points
    } else {
        vec![]
    };
    let t: MapTransform = match map {
        Some(m) => m.transform,
        None => MapTransform::fit(&c.points, heatmap::guess_plane(&c.points), 1024, 0.08)
            .ok_or_else(|| anyhow::anyhow!("no {} in the selected recordings", layer.label()))?,
    };
    let (px_points, off_map) = heatmap::to_pixels(&c.points, &t);
    let markers: Vec<(f64, f64)> = heatmap::to_pixels(&deaths, &t)
        .0
        .into_iter()
        .map(|p| (p.0, p.1))
        .collect();
    let opts = RenderOptions {
        sigma_px: sigma,
        opacity,
        ..Default::default()
    };
    let r = studio_media::heatmap::render(
        map.map(|m| m.image.as_path()),
        t.width,
        t.height,
        &px_points,
        &markers,
        opts,
        out,
    )?;
    Ok(HeatResult {
        image: out.to_owned(),
        sessions: c.sessions.len(),
        points: c.points.len(),
        off_map,
        total: c.total,
        on_map: r.on_map,
        hotspots: r
            .peaks
            .iter()
            .map(|p: &Peak| {
                (
                    t.pixel_to_world(p.x as f64 + 0.5, p.y as f64 + 0.5),
                    p.value,
                )
            })
            .collect(),
    })
}

impl StudioApp {
    fn refresh_heatmaps(&mut self, force: bool) {
        let active = self.backend.studio();
        if !self.heatmap_ui.owner.owns(active.as_ref()) {
            self.heatmap_ui = HeatmapUi::default();
            self.heatmap_ui.owner.bind(active.as_ref());
        }
        let now = studio_core::db::now_ms();
        if !force && now - self.heatmap_ui.loaded_ms < 5000 {
            return;
        }
        self.heatmap_ui.loaded_ms = now;
        if let Some(s) = active {
            self.heatmap_ui.sessions = s.heat_sessions();
            if self.heatmap_ui.scene.is_none() {
                self.heatmap_ui.scene = heatmap::busiest_scene(&self.heatmap_ui.sessions);
            }
        }
    }

    fn heat_filter(&self, cx: &Context<Self>) -> HeatFilter {
        let ui = &self.heatmap_ui;
        let build = ui
            .build
            .as_ref()
            .map(|b| b.read(cx).text.trim().to_owned())
            .filter(|b| !b.is_empty());
        HeatFilter {
            scene: ui.scene.clone(),
            since_ms: ui
                .since_days
                .map(|d| studio_core::db::now_ms() - d as i64 * 86_400_000),
            until_ms: None,
            build,
            sessions: vec![],
        }
    }

    fn start_heat_job(&mut self, label: &'static str) -> Arc<()> {
        let job = Arc::new(());
        self.heatmap_ui.busy = Some(label);
        self.heatmap_ui.error = None;
        self.heatmap_ui.job = Some(job.clone());
        job
    }

    fn finish_heat_job(&mut self, job: &Arc<()>) -> bool {
        let ui = &mut self.heatmap_ui;
        if !ui.owner.owns(self.backend.studio().as_ref())
            || !ui
                .job
                .as_ref()
                .is_some_and(|current| Arc::ptr_eq(current, job))
        {
            return false;
        }
        ui.job = None;
        ui.busy = None;
        true
    }

    fn render_heat(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self
            .backend
            .studio()
            .filter(|s| self.heatmap_ui.owner.owns(Some(s)))
        else {
            return;
        };
        let filter = self.heat_filter(cx);
        let ui = &self.heatmap_ui;
        let sessions = selected_recordings(&ui.sessions, &ui.excluded, &filter);
        if sessions.is_empty() {
            self.heatmap_ui.error =
                Some("No included recordings match the current filters.".into());
            return;
        }
        let (layer, sigma, opacity) = (ui.layer.clone(), ui.sigma, ui.opacity);
        let root = s.paths.root.clone();
        let scene = ui.scene.clone().unwrap_or_default();
        let job = self.start_heat_job("Rendering…");
        self.run_bg(
            "heatmap",
            async move {
                let rendered = tokio::task::spawn_blocking(move || {
                    let map = heatmap::load_map(&root, &scene);
                    let (dir, _) = resolve_in_root(&root, heatmap::OUT_DIR)?;
                    std::fs::create_dir_all(&dir)?;
                    let files = tempfile::Builder::new()
                        .prefix("desktop-")
                        .tempdir_in(dir)?;
                    let data = render_heatmap(
                        &sessions,
                        &filter,
                        &layer,
                        map.as_ref(),
                        sigma,
                        opacity,
                        &files.path().join("heatmap.png"),
                    )?;
                    Ok::<_, anyhow::Error>(RenderedHeatmap {
                        scene,
                        layer,
                        data,
                        _files: files,
                    })
                })
                .await
                .unwrap_or_else(|error| Err(error.into()));
                Ok(rendered)
            },
            cx,
            move |app, rendered| {
                if !app.finish_heat_job(&job) {
                    return;
                }
                match rendered {
                    Ok(result) => {
                        app.heatmap_ui.result = Some(Arc::new(result));
                        app.heatmap_ui.hotspot = None;
                    }
                    Err(error) => {
                        app.heatmap_ui.error = Some(error.to_string());
                        app.backend
                            .log(Level::Warn, "heatmap", format!("{error:#}"));
                    }
                }
            },
        );
    }

    fn capture_heat_map(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self
            .backend
            .studio()
            .filter(|s| self.heatmap_ui.owner.owns(Some(s)))
        else {
            return;
        };
        let Some(scene) = self.heatmap_ui.scene.clone() else {
            self.backend.log(
                Level::Warn,
                "heatmap",
                "No recording names a scene yet. Record a playtest first.",
            );
            return;
        };
        let job = self.start_heat_job("Capturing level…");
        self.run_bg(
            "heatmap",
            async move { Ok(s.heatmap_capture_map(&scene, 1024).await) },
            cx,
            move |app, result| {
                if app.finish_heat_job(&job) {
                    if let Err(error) = result {
                        app.backend
                            .log(Level::Error, "heatmap", format!("{error:#}"));
                    }
                }
            },
        );
    }

    fn export_heat(&mut self, res: &Arc<RenderedHeatmap>) {
        let Some(s) = self
            .backend
            .studio()
            .filter(|s| self.heatmap_ui.owner.owns(Some(s)))
        else {
            return;
        };
        if !self
            .heatmap_ui
            .result
            .as_ref()
            .is_some_and(|current| Arc::ptr_eq(current, res))
        {
            return;
        }
        let stamp = jiff::Timestamp::now()
            .to_zoned_datetime(jiff::tz::TimeZone::system())
            .strftime("%Y%m%d-%H%M%S")
            .to_string();
        let rel = heatmap::export_rel(&res.scene, &res.layer, &stamp);
        let r = (|| -> anyhow::Result<()> {
            let (dst, _) = resolve_in_root(&s.paths.root, &rel)?;
            let parent = dst
                .parent()
                .ok_or_else(|| anyhow::anyhow!("Missing export folder."))?;
            std::fs::create_dir_all(parent)?;
            let mut preview = std::fs::File::open(&res.data.image)?;
            let mut draft = tempfile::NamedTempFile::new_in(parent)?;
            std::io::copy(&mut preview, draft.as_file_mut())?;
            draft.persist_noclobber(dst)?;
            Ok(())
        })();
        match r {
            Ok(()) => self
                .backend
                .log(Level::Info, "heatmap", format!("exported {rel}")),
            Err(e) => self
                .backend
                .log(Level::Error, "heatmap", format!("export failed: {e}")),
        }
    }

    fn heatmap_preview(
        &self,
        result: &Arc<RenderedHeatmap>,
        scope: Option<&PreviewScope>,
        cx: &mut Context<Self>,
    ) -> Div {
        let result_for_click = result.clone();
        let scope = scope.cloned();
        let selected = self.heatmap_ui.hotspot.and_then(|i| {
            result.data.hotspots.get(i).map(|&(world, value)| {
                format!(
                    "Hot spot {} · ({:.1}, {:.1}) world units · {:.0}% of peak",
                    i + 1,
                    world[0],
                    world[1],
                    value * 100.0
                )
            })
        });
        let choices = result.data.hotspots.iter().enumerate().map(|(i, _)| {
            let result = result_for_click.clone();
            let scope = scope.clone();
            button(
                ("heatmap-hotspot", i),
                format!("Hot spot {}", i + 1),
                if self.heatmap_ui.hotspot == Some(i) {
                    ACCENT
                } else {
                    MUTED
                },
            )
            .on_click(cx.listener(move |app, _, window: &mut Window, cx| {
                let visible = scope.as_ref().map_or_else(
                    || app.tab == super::Tab::Heatmaps,
                    |scope| scope.current(app, window, cx),
                );
                let ui = &mut app.heatmap_ui;
                if visible
                    && ui.owner.owns(app.backend.studio().as_ref())
                    && ui
                        .result
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &result))
                {
                    ui.hotspot = Some(i);
                    cx.notify();
                }
            }))
        });
        div()
            .flex()
            .flex_col()
            .gap_2()
            .text_xs()
            .child(div().text_color(rgb(MUTED)).child("Last rendered preview"))
            .child(div().text_color(rgb(TEXT)).child(format!(
                "{} · {}",
                if result.scene.is_empty() {
                    "All recordings"
                } else {
                    &result.scene
                },
                result.layer.label()
            )))
            .child(div().text_color(rgb(MUTED)).child(result.summary()))
            .child(
                img(result.data.image.clone())
                    .w_full()
                    .h(px(if scope.is_some() { 204. } else { 300. }))
                    .object_fit(ObjectFit::Contain),
            )
            .child(div().flex().flex_wrap().gap_1().children(choices))
            .when_some(selected, |d, text| {
                d.child(div().text_color(rgb(TEXT)).child(text))
            })
    }

    pub(in crate::app) fn heatmap_dock_preview(
        &self,
        scope: &PreviewScope,
        cx: &mut Context<Self>,
    ) -> Div {
        let ui = &self.heatmap_ui;
        if ui.owner.owns(self.backend.studio().as_ref()) {
            if let Some(result) = &ui.result {
                return self.heatmap_preview(result, Some(scope), cx);
            }
        }
        div()
            .text_xs()
            .text_color(rgb(MUTED))
            .child("Render a recording in Heatmaps to compare it beside Scene.")
    }

    pub(super) fn heatmaps_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let sections = self.nav.sections.clone();
        self.refresh_heatmaps(false);
        if self.heatmap_ui.build.is_none() {
            self.heatmap_ui.build = Some(cx.new(|cx| {
                TextInput::new(
                    cx,
                    "Build filter: commit prefix, branch or app version (empty = all)",
                    false,
                )
            }));
        }
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        let filter = self.heat_filter(cx);
        let ui = &self.heatmap_ui;
        let map = root
            .as_ref()
            .zip(ui.scene.as_ref())
            .and_then(|(r, s)| heatmap::load_map(r, s));
        let events = heatmap::event_names(&ui.sessions, &filter);

        let mut scenes: Vec<String> = ui
            .sessions
            .iter()
            .map(|s| s.scene.clone())
            .filter(|s| !s.is_empty())
            .collect::<BTreeSet<_>>()
            .into_iter()
            .collect();
        if scenes.is_empty() {
            scenes.extend(ui.scene.clone());
        }
        let scene_btns: Vec<_> = scenes
            .into_iter()
            .enumerate()
            .map(|(i, sc)| {
                let on = ui.scene.as_deref() == Some(sc.as_str());
                let label = Path::new(&sc)
                    .file_stem()
                    .map(|x| x.to_string_lossy().into_owned())
                    .unwrap_or_else(|| sc.clone());
                button(
                    ("hm-scene", i as u64),
                    label,
                    if on { ACCENT } else { MUTED },
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.heatmap_ui.scene = Some(sc.clone());
                    cx.notify();
                }))
            })
            .collect();
        let mut layers: Vec<HeatLayer> = vec![HeatLayer::Positions, HeatLayer::Deaths];
        layers.extend(
            events
                .keys()
                .filter(|n| !heatmap::is_death(n))
                .take(12)
                .map(|n| HeatLayer::Event(n.clone())),
        );
        let layer_btns: Vec<_> = layers
            .into_iter()
            .enumerate()
            .map(|(i, l)| {
                let on = ui.layer == l;
                let label = match &l {
                    HeatLayer::Event(n) => format!("{n} ({})", events.get(n).copied().unwrap_or(0)),
                    other => other.label(),
                };
                button(
                    ("hm-layer", i as u64),
                    label,
                    if on { ACCENT } else { MUTED },
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.heatmap_ui.layer = l.clone();
                    cx.notify();
                }))
            })
            .collect();
        let date_btns: Vec<_> = [
            (None, "all time"),
            (Some(1u32), "24 h"),
            (Some(7), "7 days"),
            (Some(30), "30 days"),
        ]
        .into_iter()
        .enumerate()
        .map(|(i, (d, label))| {
            button(
                ("hm-date", i as u64),
                label,
                if ui.since_days == d { ACCENT } else { MUTED },
            )
            .on_click(cx.listener(move |this, _, _, cx| {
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
        for (ix, s) in ui
            .sessions
            .iter()
            .filter(|s| ui.scene.as_deref().is_none_or(|sc| s.scene == sc))
            .enumerate()
        {
            let on = !ui.excluded.contains(&s.name);
            let deaths = s
                .events
                .iter()
                .filter(|e| heatmap::is_death(&e.name))
                .count();
            let n = s.name.clone();
            rows.push(
                div()
                    .id(("hm-sess", ix as u64))
                    .flex()
                    .gap_2()
                    .items_center()
                    .cursor_pointer()
                    .child(
                        div()
                            .text_xs()
                            .text_color(rgb(if on { ACCENT } else { MUTED }))
                            .child(if on { "●" } else { "○" }),
                    )
                    .child(div().text_xs().text_color(rgb(TEXT)).child(s.name.clone()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "{} · {:.0} s · {} samples · {} death(s){}",
                        crate::widgets::ts_label(s.started_utc_ms),
                        s.duration_s,
                        s.positions.len(),
                        deaths,
                        if s.build.label().is_empty() {
                            String::new()
                        } else {
                            format!(" · {}", s.build.label())
                        }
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
        let error = ui.error.clone();
        let res = ui.result.clone();
        let preview = res
            .as_ref()
            .map(|result| self.heatmap_preview(result, None, cx));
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
                    .when_some(res, |d, result| d.child(button("hm-export", "Export preview PNG", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        this.export_heat(&result);
                        cx.notify();
                    }))))
                    .child(button("hm-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_heatmaps(true);
                        cx.notify();
                    }))),
            )
                .when_some(error, |d, error| d.child(div().text_xs().text_color(rgb(WARN)).child(error)))
                .children(preview)
            )
            .child(sections.panel("Recordings")
                .child(section(SharedString::from(format!("RECORDINGS ({}) — click to include/exclude", rows.len()))))
                .when(rows.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No recordings with heatmap data for this level yet.")))
                .children(rows)
                .child(div().flex().gap_1().child(chip(format!("{} recording(s) total", ui.sessions.len()), MUTED))))
    }
}

fn selected_recordings(
    sessions: &[HeatSession],
    excluded: &BTreeSet<String>,
    filter: &HeatFilter,
) -> Vec<HeatSession> {
    sessions
        .iter()
        .filter(|session| !excluded.contains(&session.name) && filter.matches(session))
        .cloned()
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn excluded_recordings_never_fall_back_to_all() {
        let one = heatmap::parse_session("one", "Tests/Replays/one", r#"{}"#).unwrap();
        let two = heatmap::parse_session("two", "Tests/Replays/two", r#"{}"#).unwrap();
        let sessions = [one, two];
        let filter = HeatFilter::default();
        assert_eq!(
            selected_recordings(&sessions, &BTreeSet::from(["one".into()]), &filter)[0].name,
            "two"
        );
        assert!(
            selected_recordings(
                &sessions,
                &BTreeSet::from(["one".into(), "two".into()]),
                &filter
            )
            .is_empty()
        );
    }
}
