//! Store kit panel: record a trailer in Unity (Unity Recorder MP4, or a PNG sequence encoded
//! with ffmpeg), cut 30/60 s highlight reels with crossfades, export a size-capped GIF and
//! screenshot sets, and render Steam / itch.io store images (smart crop + optional title).
//! Everything lands in `Marketing/<date>/` of the open project. Nothing is uploaded.

mod review;

use super::{editor::{shortcuts::Command, PreviewScope}, StudioApp, Tab};
use review::MediaReview;
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;
use studio_core::guard::resolve_in_root;
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use anyhow::{bail, Context as _, Result};
use gpui::{div, img, prelude::*, px, rgb, Context, Entity, PathPromptOptions, SharedString, Window};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::time::Duration;
use studio_core::unity::{CallOptions, UnityBridge};
use studio_media::trailer::{self, Ffmpeg, HighlightOptions};

pub struct StoreKitUi {
    pub title: Entity<TextInput>,
    pub scene: Entity<TextInput>,
    pub duration: u32,
    pub replay: Option<String>,
    pub replays: Vec<String>,
    pub video: Option<PathBuf>,
    pub key_art: Option<PathBuf>,
    pub overlay_title: bool,
    pub store: &'static str,
    pub busy: Option<String>,
    pub log: Vec<String>,
    /// Newest first.
    pub outputs: Vec<PathBuf>,
    owner: Option<Weak<Studio>>,
    generation: u64,
    review: Option<Arc<MediaReview>>,
}

impl StoreKitUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        Self {
            title: cx.new(|cx| TextInput::new(cx, "Title for the overlay (default: project name)", false)),
            scene: cx.new(|cx| TextInput::new(cx, "Scene to record (Assets/…/Level.unity; empty = Play Mode start scene)", false)),
            duration: 30,
            replay: None,
            replays: vec![],
            video: None,
            key_art: None,
            overlay_title: true,
            store: "steam",
            busy: None,
            log: vec![],
            outputs: vec![],
            owner: None,
            generation: 0,
            review: None,
        }
    }
}

/// `Marketing/<YYYY-MM-DD>/` (local date); adds a `Marketing/.gitignore` for bulky media once.
pub fn marketing_dir(project: &Path) -> Result<PathBuf> {
    let (base, _) = resolve_in_root(project, "Marketing")?;
    let (d, _) = resolve_in_root(project, &format!("Marketing/{}", local_date()))?;
    std::fs::create_dir_all(&d)?;
    let gi = base.join(".gitignore");
    use std::io::Write;
    match std::fs::OpenOptions::new().create_new(true).write(true).open(gi) {
        Ok(mut file) => file.write_all(
            b"# Written by MAGS. Track large videos with Git LFS when needed.\n*.mp4\n*.mov\n*.webm\n*.gif\n*/trailer/frames/\n",
        )?,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    Ok(d)
}

/// Today's local date, `YYYY-MM-DD`.
pub fn local_date() -> String {
    jiff::Timestamp::now().to_zoned_datetime(jiff::tz::TimeZone::system()).strftime("%Y-%m-%d").to_string()
}

/// Replays usable for `trailer_capture`: `Tests/Replays/<name>.json` and `Tests/Replays/<name>/replay.json`.
pub fn list_replays(project: &Path) -> Vec<String> {
    let dir = project.join("Tests").join("Replays");
    let mut out = vec![];
    if let Ok(rd) = std::fs::read_dir(&dir) {
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().into_owned();
            let replay_dir = p.is_dir() && p.join("replay.json").is_file();
            if replay_dir || p.extension().and_then(|x| x.to_str()) == Some("json") {
                out.push(name);
            }
        }
    }
    out.sort();
    out
}

/// Record gameplay through the bridge; returns the MP4 (encoding a PNG sequence with ffmpeg
/// when Unity Recorder is not installed).
pub async fn capture_trailer(project: PathBuf, editor: Option<PathBuf>, scene: Option<String>, duration: u32, replay: Option<String>) -> Result<(PathBuf, String)> {
    let bridge = UnityBridge::new(&project, editor);
    if !bridge.is_online() {
        bail!("open the project in the Unity Editor first (recording needs a rendered Game view)");
    }
    let out = marketing_dir(&project)?.join("trailer");
    let (out, rel) = resolve_in_root(&project, &out.to_string_lossy())?;
    let mut args = json!({"durationSec": duration, "fps": 30, "resolution": "1920x1080", "outDir": rel, "name": "source"});
    if let Some(s) = scene.filter(|s| !s.trim().is_empty()) {
        args["scenePath"] = json!(s.trim());
    }
    if let Some(r) = replay {
        args["replay"] = json!(format!("Tests/Replays/{r}"));
    }
    let opts = CallOptions { timeout: Duration::from_secs(duration as u64 * 4 + 240), role: "studio".into(), allow_batch: false };
    let r = bridge.call_live("trailer_capture", args, &opts).await?.into_result()?;
    let mode = r.get("mode").and_then(Value::as_str).unwrap_or("?").to_string();
    if let Some(v) = r.get("video").and_then(Value::as_str) {
        let p = PathBuf::from(v);
        if p.is_file() {
            let msg = format!("Unity Recorder: {}", p.display());
            return Ok((p, msg));
        }
        bail!("Unity Recorder reported {v} but the file is missing");
    }
    let frames = r.get("framesDir").and_then(Value::as_str).context("trailer_capture returned neither a video nor frames")?;
    let n = r.get("frames").and_then(Value::as_u64).unwrap_or(0);
    if n < 2 {
        bail!("only {n} frame(s) were captured — is the Game view visible?");
    }
    let fps = r.get("fps").and_then(Value::as_u64).unwrap_or(30) as u32;
    let (frames, video) = (PathBuf::from(frames), out.join("source.mp4"));
    let v2 = video.clone();
    tokio::task::spawn_blocking(move || -> Result<()> {
        let ff = Ffmpeg::resolve(None)?;
        let caps = ff.capabilities();
        ff.run(&trailer::sequence_args(&frames, fps, &v2, caps), Duration::from_secs(1800))?;
        let _ = std::fs::remove_dir_all(&frames);
        Ok(())
    })
    .await??;
    Ok((video, format!("{mode}: {n} frames encoded with ffmpeg")))
}

#[derive(Clone, Copy)]
enum Job {
    Highlights(u32),
    Gif,
    Screenshots,
    StoreImages,
}

fn run_job(job: Job, video: Option<PathBuf>, key_art: Option<PathBuf>, out: PathBuf, store: &'static str, title: Option<String>) -> Result<(Vec<PathBuf>, String)> {
    let need_video = || video.clone().context("record a trailer or choose a video first");
    match job {
        Job::Highlights(secs) => {
            let ff = Ffmpeg::resolve(None)?;
            let o = out.join(format!("highlights_{secs}s.mp4"));
            let r = trailer::make_highlights(&ff, &need_video()?, &o, &HighlightOptions { target_sec: secs as f32, ..Default::default() })?;
            Ok((vec![o], format!("{:.0} s cut from {} segment(s) of a {:.0} s source ({}, {})", r.length_sec, r.segments.len(), r.source.duration, r.encoder, if r.crossfades { "crossfades" } else { "hard cuts — ffmpeg has no xfade" })))
        }
        Job::Gif => {
            let ff = Ffmpeg::resolve(None)?;
            let o = out.join("clips").join("highlight.gif");
            let r = trailer::make_gif(&ff, &need_video()?, &o, None, 6.0, 8 * 1024 * 1024)?;
            Ok((vec![o], format!("{:.1} s from {:.1} s, {} px @ {} fps, {:.1} MB{}", r.duration, r.start, r.width, r.fps, r.bytes as f64 / 1_048_576.0, if r.within_limit { "" } else { " (over the 8 MB target even at the smallest size)" })))
        }
        Job::Screenshots => {
            let ff = Ffmpeg::resolve(None)?;
            let dir = out.join("screenshots");
            let shots = trailer::grab_screenshots(&ff, &need_video()?, &dir, 6)?;
            let mut outs = shots.clone();
            for s in &shots {
                for o in studio_media::store_kit::export_presets(s, &dir.join("store"), None, &["steam_screenshot".into()])? {
                    let renamed = dir.join("store").join(format!("{}_{}", s.file_stem().and_then(|x| x.to_str()).unwrap_or("shot"), Path::new(&o.path).file_name().and_then(|x| x.to_str()).unwrap_or("1920x1080.png")));
                    std::fs::rename(&o.path, &renamed)?;
                    outs.push(renamed);
                }
            }
            Ok((outs, format!("{} gameplay moments (≥ 2 s apart), plus 1920×1080 store crops", shots.len())))
        }
        Job::StoreImages => {
            let src = match key_art {
                Some(k) => k,
                None => {
                    // best gameplay moment as a stand-in for key art
                    let ff = Ffmpeg::resolve(None)?;
                    let shots = trailer::grab_screenshots(&ff, &need_video()?, &out.join("screenshots"), 1)?;
                    shots.into_iter().next().context("no frame could be grabbed from the video")?
                }
            };
            let dir = out.join("store");
            let filter = if store == "all" { None } else { Some(store) };
            let made = studio_media::store_kit::export_presets(&src, &dir, filter, &[])?;
            let mut notes = vec![];
            let mut paths = vec![];
            for m in &made {
                let p = PathBuf::from(&m.path);
                let preset = studio_media::store_kit::preset(&m.preset);
                let allow_text = preset.is_some_and(|p| !p.no_text && !p.transparent && p.id != "steam_screenshot" && p.id != "itch_screenshot");
                if let (Some(t), true) = (title.as_deref(), allow_text) {
                    let ff = Ffmpeg::resolve(None)?;
                    let titled = p.with_file_name(format!("{}_title.png", p.file_stem().and_then(|x| x.to_str()).unwrap_or("img")));
                    match trailer::overlay_title(&ff, &p, &titled, t, None) {
                        Ok(()) => paths.push(titled),
                        Err(e) => notes.push(format!("{}: {e:#}", m.preset)),
                    }
                }
                if m.upscaled {
                    notes.push(format!("{} upscaled — use larger key art", m.preset));
                }
                paths.push(p);
            }
            notes.dedup();
            let source = src.file_name().unwrap_or(src.as_os_str()).to_string_lossy();
            Ok((paths, format!("{} image(s) from {}{}", made.len(), source, if notes.is_empty() { String::new() } else { format!(" · {}", notes.join(" · ")) })))
        }
    }
}

impl StudioApp {
    fn owns_store_kit(&self, studio: &Arc<Studio>, generation: u64) -> bool {
        self.backend.project_generation() == generation
            && self.store_kit.generation == generation
            && self.backend.studio().is_some_and(|current| Arc::ptr_eq(&current, studio))
            && self.store_kit.owner.as_ref().is_some_and(|owner| owner.ptr_eq(&Arc::downgrade(studio)))
    }

    fn sync_store_kit(&mut self, studio: &Arc<Studio>, generation: u64, cx: &mut Context<Self>) {
        if !self.owns_store_kit(studio, generation) {
            self.store_kit = StoreKitUi::new(cx);
            self.store_kit.owner = Some(Arc::downgrade(studio));
            self.store_kit.generation = generation;
            self.store_kit.replays = list_replays(&studio.paths.root);
        }
    }

    pub(in crate::app) fn open_store_kit_key_art(&mut self, root: &Path, source: &Path, w: &mut Window, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio().filter(|studio| studio.paths.root == root) else { return };
        let Some(relative) = source.to_str() else { return };
        let Ok((path, _)) = resolve_in_root(root, relative) else { return };
        if !path.is_file() {
            return;
        }
        let generation = self.backend.project_generation();
        self.sync_store_kit(&studio, generation, cx);
        if self.store_kit.busy.is_none() && self.store_kit.review.is_none() {
            self.store_kit.key_art = Some(path);
        } else {
            self.store_kit.log.insert(0, "Finish the current Store kit preview before changing its source.".into());
        }
        self.editor_command(Command::Page(Tab::StoreKit), cx);
        cx.on_next_frame(w, move |app, w, cx| {
            if app.tab == Tab::StoreKit && w.is_window_active()
                && app.owns_store_kit(&studio, generation) && app.editor_unobstructed()
            {
                if let Some(anchor) = app.nav.sections.anchor("Store images") {
                    anchor.scroll_to(w, cx);
                }
            }
        });
    }

    fn store_kit_spawn(&mut self, label: &str, job: Job, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if self.store_kit.busy.is_some() {
            return;
        }
        let generation = self.backend.project_generation();
        if !self.owns_store_kit(&s, generation) || self.store_kit.review.is_some() {
            return;
        }
        let k = &self.store_kit;
        let have_source = match job {
            Job::StoreImages => k.key_art.is_some() || k.video.is_some(),
            _ => k.video.is_some(),
        };
        if !have_source {
            self.store_kit.log.insert(0, "Choose source media before generating a preview.".into());
            cx.notify();
            return;
        }
        let k = &self.store_kit;
        let title = if k.overlay_title {
            let t = k.title.read(cx).text.trim().to_string();
            Some(if t.is_empty() { s.paths.root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Game".into()) } else { t })
        } else {
            None
        };
        let (video, key_art, store) = (k.video.clone(), k.key_art.clone(), k.store);
        self.store_kit.busy = Some(label.to_string());
        let label = label.to_string();
        let root = s.paths.root.clone();
        let h = self.backend.rt.spawn_blocking(move || -> Result<MediaReview> {
            let stage = MediaReview::stage(&root)?;
            let (paths, detail) = run_job(job, video, key_art, stage.path().to_owned(), store, title)?;
            MediaReview::new(stage, paths, label, detail)
        });
        cx.spawn(async move |this, cx| {
            let r = h.await.map_err(|e| anyhow::anyhow!("worker failed: {e}")).and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                if !app.owns_store_kit(&s, generation) {
                    return;
                }
                let k = &mut app.store_kit;
                k.busy = None;
                match r {
                    Ok(review) => k.review = Some(Arc::new(review)),
                    Err(error) => k.log.insert(0, format!("Preview failed · {error:#}")),
                }
                k.log.truncate(30);
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn store_kit_export(&mut self, cx: &mut Context<Self>) {
        let (Some(s), Some(review)) = (self.backend.studio(), self.store_kit.review.clone()) else { return };
        let generation = self.backend.project_generation();
        if self.store_kit.busy.is_some() || !self.owns_store_kit(&s, generation) {
            return;
        }
        self.store_kit.busy = Some("Exporting the reviewed files…".into());
        let root = s.paths.root.clone();
        let h = self.backend.rt.spawn_blocking(move || review.export(&root));
        cx.spawn(async move |this, cx| {
            let result = h.await.map_err(|e| anyhow::anyhow!("worker failed: {e}")).and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                if !app.owns_store_kit(&s, generation) {
                    return;
                }
                let kit = &mut app.store_kit;
                kit.busy = None;
                match result {
                    Ok(paths) => {
                        kit.review = None;
                        kit.log.insert(0, format!("Exported {} reviewed files to Marketing.", paths.len()));
                        kit.outputs.splice(0..0, paths);
                        kit.outputs.truncate(60);
                    }
                    Err(error) => kit.log.insert(0, format!("Export failed · {error:#}")),
                }
                kit.log.truncate(30);
                cx.notify();
            });
        }).detach();
        cx.notify();
    }

    fn store_kit_capture(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        if self.store_kit.busy.is_some() {
            return;
        }
        let generation = self.backend.project_generation();
        if !self.owns_store_kit(&s, generation) || self.store_kit.review.is_some() {
            return;
        }
        let scene = Some(self.store_kit.scene.read(cx).text.clone());
        let (project, editor) = (s.paths.root.clone(), s.config().unity.editor_path.clone());
        let (dur, replay) = (self.store_kit.duration, self.store_kit.replay.clone());
        self.store_kit.busy = Some(format!("Recording {dur} s in Unity…"));
        let h = self.backend.rt.spawn(capture_trailer(project, editor, scene, dur, replay));
        cx.spawn(async move |this, cx| {
            let r = h.await.map_err(|e| anyhow::anyhow!("worker failed: {e}")).and_then(|r| r);
            let _ = this.update(cx, |app, cx| {
                if !app.owns_store_kit(&s, generation) {
                    return;
                }
                let k = &mut app.store_kit;
                k.busy = None;
                match r {
                    Ok((video, msg)) => {
                        k.log.insert(0, format!("✓ Trailer recorded — {msg}"));
                        k.outputs.insert(0, video.clone());
                        k.video = Some(video);
                    }
                    Err(e) => k.log.insert(0, format!("✗ Trailer capture: {e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn store_kit_pick(&mut self, key_art: bool, cx: &mut Context<Self>) {
        let Some(studio) = self.backend.studio() else { return };
        let generation = self.backend.project_generation();
        if !self.owns_store_kit(&studio, generation) {
            return;
        }
        let prompt = if key_art { "Select key art (PNG/JPG, ideally ≥ 3840 px wide)" } else { "Select a gameplay video (MP4/MOV/WebM)" };
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(prompt.into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                if let Some(p) = paths.into_iter().next() {
                    let _ = this.update(cx, |app, cx| {
                        if !app.owns_store_kit(&studio, generation) {
                            return;
                        }
                        if key_art {
                            app.store_kit.key_art = Some(p);
                        } else {
                            app.store_kit.video = Some(p);
                        }
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    fn inspect_store_kit_item(
        &mut self,
        shown: &Weak<MediaReview>,
        index: usize,
        cx: &mut Context<Self>,
    ) {
        let Some(studio) = self.backend.studio() else { return };
        if !self.owns_store_kit(&studio, self.backend.project_generation())
            || self.output_root().as_deref() != Some(studio.paths.root.as_path())
        {
            return;
        }
        let Some(review) = self.store_kit.review.as_ref()
            .filter(|review| shown.ptr_eq(&Arc::downgrade(review)))
        else {
            return;
        };
        if let Ok(assets) = review.assets_for_selection(&studio.paths.root, index) {
            self.inspect_saved_capture(assets, "Store kit preview", cx);
        }
    }

    pub(in crate::app) fn store_kit_dock_preview(
        &self,
        scope: &PreviewScope,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let review = self.backend.studio()
            .filter(|studio| self.owns_store_kit(studio, self.backend.project_generation()))
            .and(self.store_kit.review.as_ref());
        let panel = div().flex().flex_col().min_w_0().gap_1().text_xs();
        let Some(review) = review else {
            return panel.text_color(rgb(MUTED))
                .child("Open Store kit controls to prepare local screenshots, store art or a trailer.");
        };
        let rows = review.paths();
        let shown = Arc::downgrade(review);
        let mut panel = panel
            .child(div().text_color(rgb(TEXT)).child(review.label.clone()))
            .child(div().text_color(rgb(MUTED)).child(format!(
                "{} staged for review", rows.len()
            )));
        for (index, path) in rows.iter().enumerate() {
            let Some(name) = path.file_name() else { continue };
            let scope = scope.clone();
            let shown = shown.clone();
            panel = panel.child(div().flex().items_center().min_w_0().gap_1()
                .child(div().flex_1().truncate().child(name.to_string_lossy().into_owned()))
                .child(button(("store-dock-inspect", index), "Inspect", ACCENT)
                    .on_click(cx.listener(move |app, _, w, cx| {
                        if scope.current(app, w, cx) {
                            app.inspect_store_kit_item(&shown, index, cx);
                        }
                    }))));
        }
        panel
    }

    pub(super) fn store_kit_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        let Some(studio) = self.backend.studio() else {
            return div().text_xs().text_color(rgb(MUTED)).child("Open a Unity project first.").into_any_element();
        };
        let root = studio.paths.root.clone();
        let generation = self.backend.project_generation();
        self.sync_store_kit(&studio, generation, cx);
        let online = UnityBridge::new(&root, None).is_online();
        let ffmpeg = studio_proc::Tool::Ffmpeg.resolve(None).is_some();
        let k = &self.store_kit;
        let busy = k.busy.is_some();
        let can_preview = !busy && k.review.is_none();
        let video_action = if can_preview && ffmpeg && k.video.is_some() { ACCENT } else { MUTED };
        let image_action = if can_preview && (k.key_art.is_some() || ffmpeg && k.video.is_some()) { ACCENT } else { MUTED };
        let name_of = |p: &Option<PathBuf>| p.as_ref().and_then(|p| p.file_name()).map(|n| n.to_string_lossy().into_owned());

        let mut body = div().flex().flex_col().gap_2();
        body = body
            .child(desk.heading("Media", "STORE KIT — trailer, GIFs, screenshots, Steam / itch.io images"))
            .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                "Output: {}/Marketing/<date>/ — nothing is uploaded. Sizes follow the Steamworks and itch.io docs.",
                root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
            )))
            .child(
                div()
                    .flex()
                    .gap_1()
                    .child(chip(if online { "Unity open" } else { "Unity closed" }, if online { OK } else { MUTED }))
                    .child(chip(if ffmpeg { "ffmpeg ✓" } else { "ffmpeg missing — install it from Setup" }, if ffmpeg { OK } else { WARN })),
            );
        if let Some(b) = &k.busy {
            body = body.child(div().text_xs().text_color(rgb(ACCENT)).child(format!("⏳ {b}")));
        }

        if let Some(review) = &k.review {
            let paths = review.paths();
            let title = format!("{} · {} files ready to review", review.label, paths.len());
            body = body
                .child(desk.heading("Review", title))
                .child(div().text_xs().text_color(rgb(MUTED)).child(review.detail.clone()));
            if !busy {
                body = body.child(div().flex().flex_wrap().gap_1()
                    .child(primary("sk-review-export", "Export reviewed files", OK).on_click(cx.listener(|app, _, _, cx| app.store_kit_export(cx))))
                    .child(button("sk-review-discard", "Discard preview", MUTED).on_click(cx.listener(|app, _, _, cx| {
                        app.store_kit.review = None;
                        cx.notify();
                    }))));
            }
            let mut variants = div().flex().flex_wrap().gap_1();
            for (index, path) in paths.iter().enumerate() {
                let label = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                let item = if self.editor_visible() {
                    let shown = Arc::downgrade(review);
                    button(("sk-review-item", index as u64), label, MUTED).on_click(cx.listener(move |app, _, _, cx| {
                        app.inspect_store_kit_item(&shown, index, cx);
                    }))
                } else {
                    let path = path.clone();
                    button(("sk-review-item", index as u64), label, MUTED).on_click(cx.listener(move |_, _, _, cx| cx.open_with_system(&path)))
                };
                let mut card = div().w(px(148.)).flex().flex_col().gap_1();
                if path.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("png")) {
                    card = card.child(img(path.clone()).w(px(146.)).max_h(px(90.)));
                }
                variants = variants.child(card.child(item));
            }
            body = body.child(variants);
        }

        // 1. trailer source
        body = body.child(desk.heading("Source", "Source")).child(self.store_kit.scene.clone());
        let mut dur = div().flex().flex_wrap().gap_1().items_center().child(div().text_xs().text_color(rgb(MUTED)).child("Length"));
        for d in [30u32, 60, 90] {
            dur = dur.child(button(SharedString::from(format!("sk-dur-{d}")), format!("{d} s"), if k.duration == d { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.store_kit.duration = d;
                cx.notify();
            })));
        }
        dur = dur.child(div().text_xs().text_color(rgb(MUTED)).child("Replay"));
        dur = dur.child(button("sk-rp-none", "none (record live play)", if k.replay.is_none() { ACCENT } else { MUTED }).on_click(cx.listener(|this, _, _, cx| {
            this.store_kit.replay = None;
            cx.notify();
        })));
        for (i, r) in k.replays.iter().enumerate().take(12) {
            let sel = k.replay.as_deref() == Some(r.as_str());
            let r2 = r.clone();
            dur = dur.child(button(SharedString::from(format!("sk-rp-{i}")), r.clone(), if sel { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.store_kit.replay = Some(r2.clone());
                cx.notify();
            })));
        }
        body = body.child(dur).child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(primary("sk-rec", "● Record in Unity", if online && can_preview { ERR } else { MUTED }).on_click(cx.listener(|this, _, _, cx| this.store_kit_capture(cx))))
                .child(button("sk-video", match name_of(&k.video) { Some(n) => format!("Video: {n}"), None => "Use a video…".into() }, ACCENT).on_click(cx.listener(|this, _, _, cx| this.store_kit_pick(false, cx)))),
        );

        // 2. cuts
        body = body.child(desk.heading("Cuts", "2 · CUTS (motion + scene-change scoring)")).child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .child(button("sk-h30", "Preview 30 s cut", video_action).on_click(cx.listener(|this, _, _, cx| this.store_kit_spawn("Highlights 30 s", Job::Highlights(30), cx))))
                .child(button("sk-h60", "Preview 60 s cut", video_action).on_click(cx.listener(|this, _, _, cx| this.store_kit_spawn("Highlights 60 s", Job::Highlights(60), cx))))
                .child(button("sk-gif", "Preview GIF (≤ 8 MB)", video_action).on_click(cx.listener(|this, _, _, cx| this.store_kit_spawn("GIF", Job::Gif, cx))))
                .child(button("sk-shots", "Preview screenshot set", video_action).on_click(cx.listener(|this, _, _, cx| this.store_kit_spawn("Screenshots", Job::Screenshots, cx)))),
        );

        // 3. store images
        let mut stores = div().flex().flex_wrap().gap_1().items_center();
        for (id, label) in [("steam", "Steam"), ("itch", "itch.io"), ("all", "Both")] {
            stores = stores.child(button(SharedString::from(format!("sk-st-{id}")), label, if k.store == id { ACCENT } else { MUTED }).on_click(cx.listener(move |this, _, _, cx| {
                this.store_kit.store = id;
                cx.notify();
            })));
        }
        stores = stores.child(button("sk-title", if k.overlay_title { "☑ Title overlay" } else { "☐ Title overlay" }, ACCENT).on_click(cx.listener(|this, _, _, cx| {
            this.store_kit.overlay_title = !this.store_kit.overlay_title;
            cx.notify();
        })));
        body = body
            .child(desk.heading("Store images", "3 · STORE IMAGES (saliency crop to every capsule size)"))
            .child(stores)
            .child(self.store_kit.title.clone())
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap_1()
                    .child(button("sk-art", match name_of(&k.key_art) { Some(n) => format!("Key art: {n}"), None => "Key art… (else best frame)".into() }, ACCENT).on_click(cx.listener(|this, _, _, cx| this.store_kit_pick(true, cx))))
                    .child(primary("sk-export", "Preview store images", image_action).on_click(cx.listener(|this, _, _, cx| this.store_kit_spawn("Store images", Job::StoreImages, cx)))),
            )
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                "Steam: header 920×430, small 462×174, main 1232×706, vertical 748×896, page background 1438×810, library capsule 600×900, \
                 library header 920×430, library hero 3840×1240 (no text), logo 1280×720 transparent · itch.io: cover 630×500 (315:250). \
                 Titles are not drawn on the hero, logo or screenshots.",
            ));

        // log + outputs
        if !k.log.is_empty() {
            body = body.child(desk.heading("Log", "Log")).children(k.log.iter().take(8).map(|l| div().text_xs().text_color(rgb(if l.starts_with('✗') { ERR } else { TEXT })).child(l.clone())));
        }
        if !k.outputs.is_empty() {
            let folder = k.outputs[0].parent().map(Path::to_path_buf);
            if self.editor_visible() {
                let outputs=k.outputs.clone();
                body=body.child(button("inspect-store","Compare store images",ACCENT)
                    .on_click(cx.listener(self.tool_result_click(outputs, "Store kit"))));
            }
            body = body.child(desk.heading("Outputs", "Outputs")).when_some(folder, |d, f| {
                d.child(button("sk-open", "Open folder", ACCENT).on_click(cx.listener(move |_this, _, _, cx| cx.reveal_path(&f))))
            });
            let images: Vec<PathBuf> = k.outputs.iter().filter(|p| p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("png"))).take(12).cloned().collect();
            body = body.child(div().flex().flex_wrap().gap_1().children(images.into_iter().map(|p| {
                let label = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                div().flex().flex_col().w(px(168.)).child(div().rounded_md().bg(rgb(BG)).p_0p5().child(img(p).w(px(164.)).max_h(px(110.)))).child(div().text_xs().text_color(rgb(MUTED)).truncate().child(label))
            })));
            for (i, p) in k.outputs.iter().filter(|p| !p.extension().and_then(|x| x.to_str()).is_some_and(|x| x.eq_ignore_ascii_case("png"))).take(8).enumerate() {
                let p2 = p.clone();
                body = body.child(
                    div()
                        .flex()
                        .gap_1()
                        .items_center()
                        .child(div().flex_1().min_w_0().font_family(MONO).text_xs().text_color(rgb(TEXT)).truncate().child(p.display().to_string()))
                        .child(button(SharedString::from(format!("sk-play-{i}")), "Open", ACCENT).on_click(cx.listener(move |_this, _, _, cx| cx.open_with_system(&p2)))),
                );
            }
        }
        body.into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fresh temp dir (the app crate has no tempfile dev-dependency).
    fn tmp(tag: &str) -> PathBuf {
        let n = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let d = std::env::temp_dir().join(format!("gds-storekit-{tag}-{}-{n}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn replays_and_marketing_dir() {
        let t = tmp("replays");
        let r = t.as_path();
        std::fs::create_dir_all(r.join("Tests/Replays/boss_fight")).unwrap();
        std::fs::write(r.join("Tests/Replays/boss_fight/replay.json"), "{}").unwrap();
        std::fs::write(r.join("Tests/Replays/dash.json"), "{}").unwrap();
        std::fs::create_dir_all(r.join("Tests/Replays/empty")).unwrap();
        assert_eq!(list_replays(r), vec!["boss_fight".to_string(), "dash.json".to_string()]);
        let d = marketing_dir(r).unwrap();
        let (resolved, rel) = resolve_in_root(r, &d.to_string_lossy()).unwrap();
        assert_eq!(resolved, d);
        assert_eq!(rel, format!("Marketing/{}", d.file_name().unwrap().to_string_lossy()));
        assert!(d.is_dir());
        assert!(std::fs::read_to_string(r.join("Marketing/.gitignore")).unwrap().contains("*.mp4"));
        let _ = std::fs::remove_dir_all(&t);
    }

    #[test]
    fn jobs_need_a_source() {
        let t = tmp("jobs");
        // no video and no key art: a clear error (before ffmpeg is even looked up for store images)
        let e = run_job(Job::StoreImages, None, None, t.clone(), "steam", None).unwrap_err();
        assert!(format!("{e:#}").contains("ffmpeg") || format!("{e:#}").contains("record a trailer"), "{e:#}");
        // key art only: store images work without ffmpeg when no title is requested
        let art = t.join("art.png");
        image::RgbaImage::from_pixel(1920, 1080, image::Rgba([20, 90, 160, 255])).save(&art).unwrap();
        let (paths, msg) = run_job(Job::StoreImages, None, Some(art), t.clone(), "itch", None).unwrap();
        assert_eq!(paths.len(), 2, "{msg}");
        assert!(paths.iter().all(|p| p.is_file()));
        let _ = std::fs::remove_dir_all(&t);
    }
}
