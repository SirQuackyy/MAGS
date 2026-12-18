//! Surface audio tab: the surfaces × events matrix of `Design/audio/surfaces.toml` (imported /
//! staged / target takes per cell), audition, "Generate missing" (free procedural takes written
//! straight into the map's clips folder) or "Ask the audio agent" (paid ElevenLabs takes after a
//! confirmed budget), "Build in Unity" (the SurfaceAudioMap asset) and reverb zones from the
//! latest level layout. Agents have the same actions: surface_audio_map / surface_audio_build /
//! reverb_zones_build.

use super::{editor::PreviewScope, StudioApp};
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, prelude::*, px, rgb, App, ClickEvent, Context, Entity, SharedString, Window};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;
use studio_core::events::Level;
use studio_core::surface_audio::{self as sa, Cell, CellStatus, SurfaceAudioMap, SurfaceEvent, ALL_EVENTS};

#[derive(Default)]
pub struct SurfaceAudioUi {
    owner: Option<Weak<Studio>>,
    visit: Arc<()>,
    map: Option<SurfaceAudioMap>,
    exists: bool,
    cells: Vec<Cell>,
    selected: Option<(String, SurfaceEvent)>,
    loaded_ms: i64,
    pending: Vec<SurfaceJob>,
    last: Option<Value>,
    zones: Option<(PathBuf, Vec<sa::ReverbZone>)>,
    player: Option<studio_media::player::AudioPlayer>,
    status: Option<String>,
    /// Paid-takes budget waiting for confirmation.
    confirm_ai: Option<(usize, Arc<()>)>,
    editor: Option<Entity<TextInput>>,
    editor_open: bool,
}

struct SurfaceJob {
    root: PathBuf,
    receipt: Arc<()>,
    label: &'static str,
}

impl SurfaceAudioUi {
    fn busy(&self, root: &Path) -> Option<&'static str> {
        self.pending.iter().find(|job| job.root == root).map(|job| job.label)
    }

    fn take_approval(&mut self, approval: &Arc<()>) -> Option<usize> {
        self.confirm_ai.as_ref().filter(|(_, token)| Arc::ptr_eq(token, approval))?;
        self.confirm_ai.take().map(|(limit, _)| limit)
    }
}

/// Matrix cell text: "4+1/6" (imported + staged / target).
pub fn cell_label(c: &Cell) -> String {
    if c.staged.is_empty() {
        format!("{}/{}", c.imported.len(), c.target)
    } else {
        format!("{}+{}/{}", c.imported.len(), c.staged.len(), c.target)
    }
}

pub fn status_color(s: CellStatus) -> u32 {
    match s {
        CellStatus::Ok => OK,
        CellStatus::Thin => WARN,
        CellStatus::Missing => ERR,
    }
}

/// Where the level generator and sketch tab write built layouts (`<Name>.level.json`).
pub const LAYOUT_DIR: &str = "Assets/_Project/Levels";

/// Most recently modified built layout (`Assets/_Project/Levels/*.level.json`).
pub fn latest_layout(root: &Path) -> Option<PathBuf> {
    let mut best: Option<(std::time::SystemTime, PathBuf)> = None;
    let rd = std::fs::read_dir(root.join(LAYOUT_DIR)).ok()?;
    for e in rd.flatten() {
        let p = e.path();
        if !p.to_string_lossy().ends_with(".level.json") {
            continue;
        }
        let Ok(t) = e.metadata().and_then(|m| m.modified()) else { continue };
        if best.as_ref().is_none_or(|(bt, _)| t > *bt) {
            best = Some((t, p));
        }
    }
    best.map(|(_, p)| p)
}

fn same_project<T>(owner: Option<&Weak<T>>, active: Option<&Arc<T>>) -> bool {
    match (owner, active) {
        (Some(owner), Some(active)) => owner.ptr_eq(&Arc::downgrade(active)),
        (None, None) => true,
        _ => false,
    }
}

impl StudioApp {
    pub(super) fn sync_surface_audio(&mut self) {
        let studio = self.backend.studio();
        if !same_project(self.surface_ui.owner.as_ref(), studio.as_ref()) {
            self.stop_surface_playback();
            self.surface_ui = SurfaceAudioUi {
                owner: studio.as_ref().map(Arc::downgrade),
                pending: std::mem::take(&mut self.surface_ui.pending),
                ..Default::default()
            };
        } else if self.tab != super::Tab::SurfaceAudio {
            self.stop_surface_playback();
            self.surface_ui.confirm_ai = None;
        }
    }

    fn stop_surface_playback(&mut self) {
        if let Some(mut player) = self.surface_ui.player.take() {
            player.stop();
        }
    }

    fn surface_session(&self) -> Option<Arc<Studio>> {
        let studio = self.backend.studio()?;
        same_project(self.surface_ui.owner.as_ref(), Some(&studio)).then_some(studio)
    }

    fn surface_busy(&self) -> Option<&'static str> {
        self.surface_session().and_then(|studio| self.surface_ui.busy(&studio.paths.root))
    }

    fn surface_click(
        &self,
        cx: &Context<Self>,
        action: impl Fn(&mut Self, &ClickEvent, &mut Window, &mut Context<Self>) + 'static,
    ) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        let owner = self.surface_ui.owner.clone();
        let visit = Arc::downgrade(&self.surface_ui.visit);
        let view = cx.weak_entity();
        move |event, window, cx| {
            let _ = view.update(cx, |app, cx| {
                if app.tab == super::Tab::SurfaceAudio
                    && !app.palette_open
                    && visit.ptr_eq(&Arc::downgrade(&app.surface_ui.visit))
                    && (!app.editor_visible() || app.editor_unobstructed())
                    && owner.as_ref().is_some_and(|owner| {
                        same_project(Some(owner), app.surface_session().as_ref())
                    })
                {
                    action(app, event, window, cx);
                }
            });
        }
    }

    fn surface_job<T: Send + 'static>(
        &mut self,
        status: &'static str,
        job: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut Self, T) + 'static,
    ) {
        let Some(studio) = self.surface_session() else { return };
        let root = studio.paths.root.clone();
        if self.surface_ui.busy(&root).is_some() {
            return;
        }
        let owner = Arc::downgrade(&studio);
        let visit = Arc::downgrade(&self.surface_ui.visit);
        let receipt = Arc::new(());
        self.surface_ui.pending.push(SurfaceJob { root, receipt: receipt.clone(), label: status });
        let handle = self.backend.rt.spawn(job);
        cx.spawn(async move |this, cx| {
            let result = handle.await;
            let _ = this.update(cx, |app, cx| {
                app.surface_ui.pending.retain(|job| !Arc::ptr_eq(&job.receipt, &receipt));
                if !same_project(Some(&owner), app.surface_session().as_ref())
                    || !visit.ptr_eq(&Arc::downgrade(&app.surface_ui.visit))
                {
                    cx.notify();
                    return;
                }
                match result {
                    Ok(Ok(value)) => done(app, value),
                    Ok(Err(error)) => {
                        app.backend.log(Level::Error, "surface-audio", format!("{error:#}"));
                        app.surface_ui.status = Some(format!("Surface Audio operation failed · {error}"));
                    }
                    Err(error) => {
                        app.backend.log(Level::Error, "surface-audio", format!("Background task failed: {error}"));
                        app.surface_ui.status = Some("Surface Audio operation failed.".into());
                    }
                }
                cx.notify();
            });
        }).detach();
    }
}

impl StudioApp {
    fn refresh_surface_audio(&mut self, force: bool) {
        let now = studio_core::db::now_ms();
        if !force && now - self.surface_ui.loaded_ms < 4000 {
            return;
        }
        self.surface_ui.loaded_ms = now;
        let Some(s) = self.surface_session() else { return };
        let (map, exists, cells) = s.surface_audio_state();
        self.surface_ui.map = Some(map);
        self.surface_ui.exists = exists;
        self.surface_ui.cells = cells;
    }

    fn surface_default(&mut self) {
        if self.surface_busy().is_some() {
            return;
        }
        let Some(s) = self.surface_session() else { return };
        match sa::save(&s.paths.root, &sa::default_map()) {
            Ok(rel) => self.backend.log(Level::Info, "surface-audio", format!("created {rel} (8 surfaces)")),
            Err(e) => self.backend.log(Level::Error, "surface-audio", format!("{e:#}")),
        }
        self.refresh_surface_audio(true);
    }

    /// Free procedural takes for every missing variation, written into the map's clips folder.
    fn surface_generate_procedural(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(map)) = (self.surface_session(), self.surface_ui.map.clone()) else { return };
        let jobs = sa::generation_jobs(&self.surface_ui.cells, &[], &[], None);
        if jobs.is_empty() {
            self.surface_ui.status = Some("nothing missing".into());
            return;
        }
        let root = s.paths.root.clone();
        self.surface_job(
            "Synthesizing takes…",
            async move {
                tokio::task::spawn_blocking(move || {
                    let (assets, staged) = sa::scan(&root);
                    let mut files: Vec<String> = assets.into_iter().chain(staged).collect();
                    let raw = root.join(".gamedev-studio/surface-audio/raw");
                    let out = root.join(&map.clips_dir);
                    let mut n = 0usize;
                    for j in &jobs {
                        let start = sa::next_index(&files, &j.stem);
                        for r in sa::generate_procedural(j, start, 0, &raw, &out)? {
                            files.push(r.output.to_string_lossy().replace('\\', "/"));
                            n += 1;
                        }
                    }
                    anyhow::Ok(n)
                })
                .await?
            },
            cx,
            |app, n: usize| {
                app.surface_ui.status = Some(format!("{n} procedural take(s) written — Build in Unity to use them"));
                app.refresh_surface_audio(true);
            },
        );
    }

    fn surface_ask_agent(&mut self, budget: usize, cx: &mut Context<Self>) {
        let Some(s) = self.surface_session() else { return };
        let Some((prompt, bp)) = sa::agent_task(&self.surface_ui.cells, budget) else {
            self.surface_ui.status = Some("nothing missing".into());
            return;
        };
        self.surface_job(
            "Starting audio workflow…",
            async move { s.start_quick_task(bp, &prompt, Some("surface-audio:takes".into())).map(|_| ()) },
            cx,
            move |app, ()| {
                app.surface_ui.status = Some(format!(
                    "Audio workflow started with a limit of {budget} ElevenLabs takes. Outputs appear in Review."
                ));
            },
        );
    }

    fn surface_build(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.surface_session() else { return };
        self.surface_job("Building the surface map…", async move { s.surface_audio_build().await }, cx, |app, v: Value| {
            app.surface_ui.last = Some(v);
        });
    }

    fn surface_plan_zones(&mut self) {
        let Some(s) = self.surface_session() else { return };
        let Some(path) = latest_layout(&s.paths.root) else {
            self.surface_ui.status = Some(format!("no built level yet ({LAYOUT_DIR}/*.level.json — Build a level from the Level generator or Sketch tab)"));
            return;
        };
        let res = (|| -> anyhow::Result<Vec<sa::ReverbZone>> {
            let layout: studio_core::levelgen::Layout = serde_json::from_str(&std::fs::read_to_string(&path)?)?;
            sa::reverb_plan(&sa::rooms_from_layout(&layout, 2.0, 3.0, "stone"))
        })();
        match res {
            Ok(z) => self.surface_ui.zones = Some((path, z)),
            Err(e) => self.surface_ui.status = Some(format!("{}: {e:#}", path.display())),
        }
    }

    fn surface_place_zones(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some((path, _))) = (self.surface_session(), self.surface_ui.zones.clone()) else { return };
        self.surface_job(
            "Placing reverb zones…",
            async move {
                let layout: studio_core::levelgen::Layout = serde_json::from_str(&std::fs::read_to_string(&path)?)?;
                let rooms = sa::rooms_from_layout(&layout, 2.0, 3.0, "stone");
                s.reverb_zones_build(&rooms, "ReverbZones").await
            },
            cx,
            |app, v: Value| {
                app.surface_ui.last = Some(v);
            },
        );
    }

    fn surface_play(&mut self, rel: &str) {
        let Some(s) = self.surface_session() else { return };
        if self.surface_ui.player.is_none() {
            match studio_media::player::AudioPlayer::new() {
                Ok(p) => self.surface_ui.player = Some(p),
                Err(e) => {
                    self.surface_ui.status = Some(format!("playback unavailable: {e:#}"));
                    return;
                }
            }
        }
        if let Some(p) = self.surface_ui.player.as_mut() {
            if let Err(e) = p.play(&s.paths.root.join(rel), false) {
                self.surface_ui.status = Some(format!("{e:#}"));
            }
        }
    }

    fn surface_editor(&mut self, cx: &mut Context<Self>) -> Option<Entity<TextInput>> {
        if self.surface_ui.editor.is_none() {
            let text = self.surface_ui.map.as_ref().and_then(|m| sa::to_toml(m).ok()).unwrap_or_default();
            self.surface_ui.editor = Some(cx.new(|cx| {
                let mut t = TextInput::new(cx, "surfaces.toml (Shift+Enter for a new line)", true);
                t.text = text;
                t
            }));
        }
        self.surface_ui.editor.clone()
    }

    fn surface_save_toml(&mut self, cx: &mut Context<Self>) {
        if self.surface_busy().is_some() {
            return;
        }
        let (Some(s), Some(ed)) = (self.surface_session(), self.surface_ui.editor.clone()) else { return };
        let text = ed.read(cx).text.clone();
        match sa::parse(&text).and_then(|m| sa::save(&s.paths.root, &m)) {
            Ok(rel) => {
                self.backend.log(Level::Info, "surface-audio", format!("saved {rel}"));
                self.surface_ui.editor = None;
                self.refresh_surface_audio(true);
            }
            Err(e) => self.surface_ui.status = Some(format!("{e:#}")),
        }
    }

    fn selected_surface(&self) -> Option<&Cell> {
        let (surface, event) = self.surface_ui.selected.as_ref()?;
        self.surface_ui.cells.iter().find(|cell| &cell.surface == surface && cell.event == *event)
    }

    fn inspect_surface_take(&mut self, expected: &Cell, selected: usize, cx: &mut Context<Self>) {
        let Some(studio) = self.surface_session() else { return };
        if self.output_root().as_ref() != Some(&studio.paths.root) || self.selected_surface() != Some(expected) {
            return;
        }
        let mut files: Vec<PathBuf> = expected.imported.iter().chain(&expected.staged).map(PathBuf::from).collect();
        if selected >= files.len() {
            return;
        }
        // Keep the requested file within the Review viewer's bounded list.
        let focus = selected.min(511);
        files.swap(focus, selected);
        self.stop_surface_playback();
        self.inspect_tool_files_at(files, Some(focus), "Surface Audio takes", cx);
    }

    pub(in crate::app) fn surface_dock_preview(&self, scope: &PreviewScope, cx: &Context<Self>) -> gpui::Div {
        let Some(cell) = self.selected_surface().filter(|_| self.surface_session().is_some()) else {
            return div().text_xs().text_color(rgb(MUTED)).child("Open Surface audio controls to choose a surface and event.");
        };
        let expected = Arc::new(cell.clone());
        let mut takes = div().flex().flex_col().gap_1().min_w_0();
        for (index, rel) in cell.imported.iter().chain(&cell.staged).take(512).enumerate() {
            let source = Path::new(rel).file_name().and_then(|name| name.to_str()).unwrap_or(rel);
            let staged = index >= cell.imported.len();
            let scope = scope.clone();
            let expected = expected.clone();
            takes = takes.child(div().flex().items_center().min_w_0().gap_1()
                .child(div().flex_1().truncate().child(source.to_owned()))
                .child(chip(if staged { "Staged" } else { "Imported" }, if staged { WARN } else { MUTED }))
                .child(button(("surface-dock-take", index), "Inspect", ACCENT)
                    .on_click(cx.listener(move |app, _, w, cx| {
                        if scope.current(app, w, cx) {
                            app.inspect_surface_take(&expected, index, cx);
                        }
                    }))));
        }
        div().flex().flex_col().gap_1().min_w_0().text_xs()
            .child(div().truncate().text_color(rgb(TEXT)).child(format!("{} · {}", cell.surface, cell.event.label())))
            .child(div().text_color(rgb(MUTED)).child(format!(
                "{} imported · {} staged · {} target", cell.imported.len(), cell.staged.len(), cell.target,
            )))
            .when(cell.imported.is_empty() && cell.staged.is_empty(), |d| {
                d.child(div().text_color(rgb(MUTED)).child("No takes for this surface and event."))
            })
            .child(takes)
    }

    pub(super) fn surface_audio_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.sync_surface_audio();
        self.refresh_surface_audio(false);
        let busy = self.surface_busy();
        let summary = sa::summarize(&self.surface_ui.cells);
        let map = self.surface_ui.map.clone();

        // matrix: header row + one row per surface
        let mut grid = div().flex().flex_col().gap(px(2.));
        let mut head = div().flex().gap(px(2.)).child(div().w(px(110.)));
        for ev in ALL_EVENTS {
            head = head.child(div().w(px(96.)).text_xs().text_color(rgb(MUTED)).child(ev.label()));
        }
        grid = grid.child(head);
        if let Some(m) = &map {
            for (si, sf) in m.surfaces.iter().enumerate() {
                let mut row = div().flex().gap(px(2.)).items_center().child(div().w(px(110.)).text_sm().text_color(rgb(TEXT)).child(if sf.name.is_empty() { sf.id.clone() } else { sf.name.clone() }));
                for (ei, ev) in ALL_EVENTS.iter().enumerate() {
                    let Some(c) = self.surface_ui.cells.iter().find(|c| c.surface == sf.id && c.event == *ev) else { continue };
                    let sel = self.surface_ui.selected.as_ref() == Some(&(sf.id.clone(), *ev));
                    let key = (sf.id.clone(), *ev);
                    row = row.child(
                        div()
                            .id(SharedString::from(format!("sa-cell-{si}-{ei}")))
                            .w(px(96.))
                            .px_1()
                            .py(px(3.))
                            .rounded_sm()
                            .bg(rgb(if sel { PANEL2 } else { PANEL }))
                            .border_1()
                            .border_color(rgb(status_color(c.status)))
                            .cursor_pointer()
                            .text_xs()
                            .text_color(rgb(status_color(c.status)))
                            .child(cell_label(c))
                            .on_click(self.surface_click(cx, move |this, _, _, cx| {
                                this.surface_ui.selected = Some(key.clone());
                                cx.notify();
                            })),
                    );
                }
                grid = grid.child(row);
            }
        }

        let mut detail = div().flex().flex_col().gap_1();
        if let Some((sid, ev)) = self.surface_ui.selected.clone() {
            if let Some(c) = self.surface_ui.cells.iter().find(|c| c.surface == sid && c.event == ev).cloned() {
                detail = detail.child(section(SharedString::from(format!("{} · {} — files named {}_NN", sid, ev.label(), c.stem))));
                let expected = Arc::new(c.clone());
                for (i, p) in c.imported.iter().chain(c.staged.iter()).enumerate() {
                    let staged = i >= c.imported.len();
                    let rel = p.clone();
                    let expected = expected.clone();
                    let auditioned = expected.clone();
                    detail = detail.child(
                        div()
                            .flex()
                            .gap_2()
                            .items_center()
                            .child(button(SharedString::from(format!("sa-play-{i}")), "▶", ACCENT).on_click(self.surface_click(cx, move |this, _, _, cx| {
                                if this.selected_surface() == Some(auditioned.as_ref()) {
                                    this.surface_play(&rel);
                                    cx.notify();
                                }
                            })))
                            .when(self.editor_visible(), |d| d.child(button(("surface-inspect-take", i), "Inspect", MUTED)
                                .on_click(self.surface_click(cx, move |app, _, _, cx| {
                                    app.inspect_surface_take(&expected, i, cx);
                                }))))
                            .child(div().text_xs().text_color(rgb(if staged { WARN } else { TEXT })).child(p.clone()))
                            .when(staged, |d| d.child(chip("staged — accept in review", WARN))),
                    );
                }
                if c.imported.is_empty() && c.staged.is_empty() {
                    detail = detail.child(div().text_xs().text_color(rgb(MUTED)).child("No takes yet — Generate missing, or drop files named like the stem into the clips folder."));
                }
            }
        }

        let mut actions = div().flex().flex_wrap().gap_2();
        if !self.surface_ui.exists {
            actions = actions.child(primary("sa-default", "Create the 8-surface map", ACCENT).on_click(self.surface_click(cx, |this, _, _, cx| {
                this.surface_default();
                cx.notify();
            })));
        }
        actions = actions
            .child(button("sa-gen", SharedString::from(format!("Generate missing — free ({} take(s))", summary.clips_needed)), OK).on_click(self.surface_click(cx, |this, _, _, cx| {
                this.surface_generate_procedural(cx);
                cx.notify();
            })))
            .child(button("sa-ai", "Ask the audio agent (ElevenLabs)…", WARN).on_click(self.surface_click(cx, move |this, _, _, cx| {
                if this.surface_busy().is_none() && summary.clips_needed > 0 {
                    this.surface_ui.confirm_ai = Some((summary.clips_needed.min(24), Arc::new(())));
                }
                cx.notify();
            })))
            .child(button("sa-build", "Build in Unity", ACCENT).on_click(self.surface_click(cx, |this, _, _, cx| {
                this.surface_build(cx);
                cx.notify();
            })))
            .child(button("sa-zones", "Reverb zones from latest level…", MUTED).on_click(self.surface_click(cx, |this, _, _, cx| {
                this.surface_plan_zones();
                cx.notify();
            })))
            .child(button("sa-refresh", "Refresh", MUTED).on_click(self.surface_click(cx, |this, _, _, cx| {
                this.refresh_surface_audio(true);
                cx.notify();
            })))
            .child(button("sa-edit", if self.surface_ui.editor_open { "Hide TOML" } else { "Edit TOML" }, MUTED).on_click(self.surface_click(cx, |this, _, _, cx| {
                this.surface_ui.editor_open = !this.surface_ui.editor_open;
                this.surface_ui.editor = None;
                cx.notify();
            })));

        let mut root = div()
            .flex()
            .flex_col()
            .gap_1()
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Footsteps, landings and impacts per surface (Design/audio/surfaces.toml). Cells show imported + staged / target takes: red = none, amber = too few to avoid repetition, green = enough. Build writes the SurfaceAudioMap asset for the surface-audio starter kit (Footsteps, ImpactAudio, AudioOcclusion).",
            ))
            .child(actions)
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{} ok · {} thin · {} missing · {} take(s) needed{}", summary.ok, summary.thin, summary.missing, summary.clips_needed, busy.map(|b| format!(" · {b}")).unwrap_or_default())));
        if let Some((n, confirmation)) = self.surface_ui.confirm_ai.clone() {
            root = root.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .p_1()
                    .rounded_sm()
                    .bg(rgb(PANEL2))
                    .child(div().text_xs().text_color(rgb(WARN)).child(format!("Up to {n} paid ElevenLabs sound-effect call(s) (credits per call). The takes arrive in review.")))
                    .child(button("sa-ai-less", "−", MUTED).on_click(self.surface_click(cx, |this, _, _, cx| {
                        if let Some((n, token)) = this.surface_ui.confirm_ai.as_mut() {
                            *n = n.saturating_sub(6).max(1);
                            *token = Arc::new(());
                        }
                        cx.notify();
                    })))
                    .child(button("sa-ai-more", "+", MUTED).on_click(self.surface_click(cx, |this, _, _, cx| {
                        if let Some((n, token)) = this.surface_ui.confirm_ai.as_mut() {
                            *n = (*n + 6).min(64);
                            *token = Arc::new(());
                        }
                        cx.notify();
                    })))
                    .child(primary("sa-ai-go", "Confirm", WARN).on_click(self.surface_click(cx, move |this, _, _, cx| {
                        if this.surface_busy().is_none() {
                            if let Some(limit) = this.surface_ui.take_approval(&confirmation) {
                                this.surface_ask_agent(limit, cx);
                                cx.notify();
                            }
                        }
                    })))
                    .child(button("sa-ai-cancel", "Cancel", MUTED).on_click(self.surface_click(cx, |this, _, _, cx| {
                        this.surface_ui.confirm_ai = None;
                        cx.notify();
                    }))),
            );
        }
        if let Some(st) = &self.surface_ui.status {
            root = root.child(div().text_xs().text_color(rgb(MUTED)).child(st.clone()));
        }
        root = root.child(self.nav.sections.heading("Surface matrix", "SURFACES × EVENTS")).child(grid).child(detail);
        if let Some((path, zones)) = self.surface_ui.zones.clone() {
            let mut z = div().flex().flex_col().gap(px(2.)).child(self.nav.sections.heading("Reverb zones", SharedString::from(format!("REVERB ZONES ({} from {})", zones.len(), path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_default()))));
            for r in zones.iter().take(24) {
                z = z.child(div().text_xs().text_color(rgb(TEXT)).child(format!("{} — {} · min {:.1} m · max {:.1} m", r.name, r.preset, r.min_distance, r.max_distance)));
            }
            z = z.child(button("sa-zones-go", "Place in the open scene", ACCENT).on_click(self.surface_click(cx, |this, _, _, cx| {
                this.surface_place_zones(cx);
                cx.notify();
            })));
            root = root.child(z);
        }
        if let Some(v) = &self.surface_ui.last {
            root = root.child(div().text_xs().text_color(rgb(MUTED)).child(serde_json::to_string(v).unwrap_or_default().chars().take(400).collect::<String>()));
        }
        if self.surface_ui.editor_open {
            if let Some(ed) = self.surface_editor(cx) {
                root = root
                    .child(section(SharedString::from(sa::MAP_REL)))
                    .child(div().min_h(px(180.)).child(ed))
                    .child(button("sa-save", "Validate & save", OK).on_click(self.surface_click(cx, |this, _, _, cx| {
                        this.surface_save_toml(cx);
                        cx.notify();
                    })));
            }
        }
        root
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn owner_changes_and_replaced_approvals_invalidate_old_controls() {
        let original = Arc::new(());
        let replacement = Arc::new(());
        let owner = Arc::downgrade(&original);
        assert!(same_project(Some(&owner), Some(&original)));
        assert!(!same_project(Some(&owner), Some(&replacement)));
        assert!(!same_project(Some(&owner), None));
        let old = Arc::new(());
        let accepted = Arc::new(());
        let mut ui = SurfaceAudioUi { confirm_ai: Some((6, accepted.clone())), ..Default::default() };
        assert_eq!(ui.take_approval(&old), None);
        assert_eq!(ui.take_approval(&accepted), Some(6));
        assert_eq!(ui.take_approval(&accepted), None);
    }

    #[test]
    fn labels_colors_and_layout_pick() {
        let c = Cell { surface: "grass".into(), event: SurfaceEvent::Footstep, stem: "SFX_Grass_Footstep".into(), imported: vec!["a".into(); 4], staged: vec!["b".into()], target: 6, status: CellStatus::Thin };
        assert_eq!(cell_label(&c), "4+1/6");
        assert_eq!(cell_label(&Cell { staged: vec![], ..c.clone() }), "4/6");
        assert_eq!(status_color(CellStatus::Missing), ERR);
        assert_eq!(status_color(CellStatus::Ok), OK);
        let dir = tempfile::tempdir().unwrap();
        assert!(latest_layout(dir.path()).is_none());
        let lv = dir.path().join(LAYOUT_DIR);
        std::fs::create_dir_all(&lv).unwrap();
        std::fs::write(lv.join("notes.json"), "{}").unwrap();
        std::fs::write(lv.join("Dungeon.level.json"), "{}").unwrap();
        assert_eq!(latest_layout(dir.path()).unwrap().file_name().unwrap(), "Dungeon.level.json");
    }
}
