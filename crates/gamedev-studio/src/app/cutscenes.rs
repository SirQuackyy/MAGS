//! Cutscenes tab: shot-list scripts in `Design/cutscenes/*.toml` — validate/edit, a storyboard
//! strip (optionally generated per shot with the OpenAI Images API and the style bible),
//! "Build in Unity" (Timeline + Cinemachine via the bridge) and a contact sheet of the result.

mod animator;
mod document;
mod transport;
use document::{Editor, Retained, Revision};
use std::sync::{Arc, Weak};
use studio_core::engine::Studio;
use super::StudioApp;
use crate::widgets::{button, chip, primary, section, theme::*, TextInput};
use gpui::{div, img, prelude::*, px, rgb, Context, Entity, SharedString};
use serde_json::Value;
use std::path::{Path, PathBuf};
use studio_core::cutscene::{self, CutsceneScript, ScriptEntry};
use studio_core::events::Level;

/// At most this many storyboard images per click (each is a paid API call).
const STORYBOARD_BATCH: usize = 12;

#[derive(Default)]
pub struct CutsceneUi {
    transport: transport::Transport,
    animator_link: Option<animator::Draft>,
    loaded_root: Option<PathBuf>,
    loaded_script: Option<String>,
    list: Vec<ScriptEntry>,
    selected: Option<String>,
    owner: Option<Weak<Studio>>,
    epoch: Arc<()>,
    revision: Option<Arc<Revision>>,
    editor: Option<Editor>,
    retained: Retained,
    message: Option<String>,
    loaded_ms: i64,
    busy: Option<&'static str>,
    last_build: Option<Value>,
    sheet: Option<document::CameraReview>,
}

impl CutsceneUi {
    pub(in crate::app) fn transport_trim_armed(&self)->bool { self.transport.trim_active() }
}

const TEMPLATE: &str = r#"# Cutscene script — camera presets: wide | medium | close | over-shoulder | dolly-in | orbit | tracking
name = "NAME"
title = "New cutscene"
letterbox = 0.12
fade_in = 1.0
fade_out = 1.0
default_blend = 0.5

[[shot]]
id = "establish"
duration = 4.0
camera = "wide"
subject = "Player"
description = "Wide establishing shot of the level"

[[shot]]
id = "closeup"
duration = 3.0
camera = "close"
subject = "Player"
dialogue = [{ line = "intro_01", at = 0.5, speaker = "Hero", text = "Here we go." }]
"#;

fn storyboard_path(root: &Path, name: &str, shot: &cutscene::Shot) -> PathBuf {
    root.join(shot.storyboard.clone().unwrap_or_else(|| cutscene::storyboard_rel(name, &shot.id)))
}

/// Generate the missing storyboard frames of `script` (blocking: HTTPS calls).
fn generate_storyboard(root: &Path, script: &CutsceneScript, key: &str, check: impl Fn() -> anyhow::Result<()>) -> anyhow::Result<usize> {
    use studio_media::imagegen::{self, ImageRequest, Purpose};
    let hints = imagegen::load_hints(&root.join(".gamedev-agent/style-bible")).ok().flatten();
    let mut made = 0;
    for shot in script.shots.iter().filter(|s| !storyboard_path(root, &script.name, s).is_file()).take(STORYBOARD_BATCH) {
        check()?;
        let requested = storyboard_path(root, &script.name, shot);
        document::board_target(root, &requested)?;
        let prompt = imagegen::build_prompt(Purpose::Concept, &cutscene::storyboard_prompt(script, shot), hints.as_ref(), false, false);
        let req = ImageRequest { model: imagegen::DEFAULT_MODEL.into(), prompt: prompt.clone(), size: Purpose::Concept.default_size().into(), count: 1, quality: "medium".into(), transparent: false };
        let out = imagegen::generate(&req, key)?;
        check()?;
        let path = document::board_target(root, &requested)?;
        let png = out.png.first().ok_or_else(|| anyhow::anyhow!("No image was returned."))?;
        document::publish_new(&path, png)?;
        let sidecar = serde_json::json!({ "model": out.model.unwrap_or(req.model), "prompt": prompt, "createdUtcMs": studio_core::db::now_ms(), "shot": shot.id, "cutscene": script.name, "tool": "studio cutscene storyboard" });
        document::publish_new(&path.with_extension("png.json"), serde_json::to_string_pretty(&sidecar)?.as_bytes())?;
        made += 1;
    }
    Ok(made)
}

impl StudioApp {
    fn refresh_cutscenes(&mut self, force: bool, cx: &mut Context<Self>) {
        let root = self.output_root();
        let active = self.backend.studio();
        let now = studio_core::db::now_ms();
        let ui = &mut self.cutscene_ui;
        if ui.loaded_root != root || !ui.same_engine(active.as_ref()) {
            ui.switch_project(root.clone(), active.as_ref(), cx);
        }
        if force || now - ui.loaded_ms >= 3000 {
            ui.loaded_ms = now;
            ui.list = root.as_deref().map(cutscene::list).unwrap_or_default();
            if ui.selected.is_none() {
                ui.selected = ui.list.first().map(|e| e.path.clone());
            }
            ui.loaded_script = None;
        }
        if ui.selected != ui.loaded_script || ui.selected.is_none() {
            if let Some(root) = &root {
                let entry = ui.list.iter().find(|e| Some(&e.path) == ui.selected.as_ref());
                let revision = entry.and_then(|e| Revision::read(root, e).ok());
                ui.transport.load(root, entry.filter(|_| revision.is_some()));
                ui.install_revision(revision, cx);
            }
            ui.loaded_script.clone_from(&ui.selected);
        }
    }

    fn new_cutscene(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.cutscene_owner() else { return };
        match document::create(&s.paths.root, TEMPLATE) {
            Ok(path) => {
                self.backend.log(Level::Info, "cutscene", format!("created {path} — edit the subjects to match your hierarchy"));
                self.cutscene_ui.selected = Some(path);
            }
            Err(e) => self.backend.log(Level::Error, "cutscene", format!("{e:#}")),
        }
        self.refresh_cutscenes(true, cx);
    }

    fn save_cutscene(&mut self, revision: &Arc<Revision>, field: &Entity<TextInput>, cx: &mut Context<Self>) {
        if self.pending_animator(cx) { return; }
        #[cfg(debug_assertions)]
        if animator::check::reject_dispatch("save") { return; }
        let Some(s) = self.cutscene_action(revision) else { return };
        let Some(ed) = self.cutscene_ui.editor.as_ref().filter(|e| e.field.entity_id() == field.entity_id()) else { return };
        let text = field.read(cx).text.clone();
        let result = cutscene::parse(&text).and_then(|sc| {
            anyhow::ensure!(ed.base == *revision, "Script changed on disk. Your draft was kept.");
            let stem = Path::new(&revision.rel).file_stem().and_then(|s| s.to_str()).unwrap_or_default();
            let problems = cutscene::validate(&sc, stem);
            revision.save(&s.paths.root, &text)?;
            Ok(problems)
        });
        match result {
            Ok(problems) => {
                self.cutscene_ui.editor = None;
                self.refresh_cutscenes(true, cx);
                self.cutscene_ui.message = Some(if problems.is_empty() {
                    "Saved script · Unity unchanged".into()
                } else {
                    format!("Saved script · {} problem(s) to fix before building", problems.len())
                });
            }
            Err(e) => {
                self.refresh_cutscenes(true, cx);
                self.cutscene_ui.message = Some(if !revision.matches_disk() {
                    "Script changed on disk. Your draft was kept.".into()
                } else { format!("Not saved · {e:#}") });
            }
        }
    }

    fn run_cutscene_job<T: Send + 'static>(
        &mut self,
        revision: Arc<Revision>,
        busy: &'static str,
        fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut StudioApp, T) + 'static,
    ) {
        let ui = &mut self.cutscene_ui;
        let Some(id) = ui.retained.start(&revision.root, busy) else { return };
        ui.busy = Some(busy);
        ui.message = None;
        let handle = self.backend.rt.spawn(fut);
        cx.spawn(async move |this, cx| {
            let result = handle.await.unwrap_or_else(|e| Err(anyhow::anyhow!("Background task stopped: {e}")));
            let _ = this.update(cx, |app, cx| {
                let ui = &mut app.cutscene_ui;
                if !ui.retained.finish(&revision.root, &id) { return; }
                ui.busy = ui.retained.busy(ui.loaded_root.as_deref());
                cx.notify();
                if !ui.current(&revision) || app.cutscene_owner().is_none() { return; }
                if !revision.matches_disk() {
                    app.refresh_cutscenes(true, cx);
                    return;
                }
                match result {
                    Ok(v) => done(app, v),
                    Err(e) => {
                        app.cutscene_ui.message = Some(format!("{e:#}"));
                        app.backend.log(Level::Error, "cutscene", format!("{e:#}"));
                    }
                }
            });
        }).detach();
    }

    fn cutscene_job(&mut self, action: document::Action, revision: &Arc<Revision>, name: &str, cx: &mut Context<Self>) {
        if self.pending_animator(cx) { return; }
        #[cfg(debug_assertions)]
        if animator::check::reject_dispatch("job") { return; }
        use document::Action;
        let Some(s) = self.cutscene_action(revision) else { return };
        if self.cutscene_ui.editor.as_ref().is_some_and(|ed| ed.base != *revision || ed.field.read(cx).composition_pending()) {
            self.cutscene_ui.message = Some("Finish composing or reload the changed script before continuing.".into());
            return;
        }
        if self.cutscene_ui.editor.as_ref().is_some_and(|ed| ed.dirty(cx)) {
            self.cutscene_ui.message = Some("Save your script changes first.".into());
            return;
        }
        self.cutscene_ui.retire_preview(action);
        let source = revision.clone();
        let backend = Arc::downgrade(&self.backend);
        let studio = Arc::downgrade(&s);
        let check_owner = move || -> anyhow::Result<()> {
            anyhow::ensure!(backend.upgrade().and_then(|b| b.studio()).is_some_and(|v| studio.ptr_eq(&Arc::downgrade(&v))),
                "Project changed. No new request sent.");
            Ok(())
        };
        let name = name.to_owned();
        match action {
            Action::Build => self.run_cutscene_job(revision.clone(), "building…", async move {
                check_owner()?;
                let reviewed = source.reviewed(&name)?;
                s.cutscene_build_reviewed(&reviewed, check_owner).await
            }, cx, |app, v| app.cutscene_ui.last_build = Some(v)),
            Action::Contact => self.run_cutscene_job(revision.clone(), "rendering frames…", async move {
                check_owner()?;
                let reviewed = source.reviewed(&name)?;
                let r = s.cutscene_preview_reviewed(&reviewed, 0, 480, 270, check_owner).await?;
                let frames: Vec<PathBuf> = r["frames"].as_array().map(|f| f.iter().filter_map(|x| x["path"].as_str().map(PathBuf::from)).collect()).unwrap_or_default();
                anyhow::ensure!(!frames.is_empty(), "No camera frames were rendered.");
                let root = s.paths.root.clone();
                tokio::task::spawn_blocking(move || document::compose(&root, &frames)).await?
            }, cx, |app, sheet| app.cutscene_ui.sheet = Some(sheet)),
            Action::Storyboard => {
                let key = match self.backend.vault.get(studio_media::imagegen::KEY_ENV) {
                    Ok(Some(k)) => k.expose().to_owned(),
                    _ => {
                        self.cutscene_ui.message = Some("Add an OpenAI API key in Toolchain → Secrets vault to generate storyboards.".into());
                        return;
                    }
                };
                let root = s.paths.root.clone();
                self.run_cutscene_job(revision.clone(), "generating storyboard…", async move {
                    tokio::task::spawn_blocking(move || {
                        let check = || {
                            check_owner()?;
                            source.checked_script(&name)
                        };
                        let mut script = check()?;
                        if script.name.is_empty() { script.name = name.clone(); }
                        generate_storyboard(&root, &script, &key, || check().map(|_| ()))
                    }).await?
                }, cx, |app, count| app.cutscene_ui.message = Some(format!("Created {count} storyboard frame(s).")));
            }
        }
    }

    pub(super) fn cutscenes_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_cutscenes(false, cx);
        let root = self.cutscene_owner().map(|s| s.paths.root.clone());
        let entry = self.cutscene_ui.selected.as_ref().and_then(|n| self.cutscene_ui.list.iter().find(|e| &e.path == n)).cloned();
        if self.storyboard_trim_armed() {
            return div().flex().flex_col().gap_1().child(self.storyboard_transport(cx))
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                    "Save updates only the script. Cancel discards this draft. Build in Unity stays separate."));
        }
        let editor = root.as_ref().and_then(|_| self.cutscene_ui.editor_for_revision(cx));
        let timing = self.editor_visible().then(|| self.storyboard_transport(cx));
        let ui = &self.cutscene_ui;
        let busy = ui.busy;

        let mut list = vec![];
        for (ix, e) in ui.list.iter().enumerate() {
            let sel = ui.selected.as_deref() == Some(e.path.as_str());
            let duplicate = ui.list.iter().any(|other| other.name == e.name && other.path != e.path);
            let n = e.path.clone();
            let epoch = ui.epoch.clone();
            list.push(
                div()
                    .id(("cs-row", ix as u64))
                    .flex()
                    .gap_2()
                    .items_center()
                    .p_1()
                    .rounded_sm()
                    .bg(rgb(if sel { PANEL2 } else { PANEL }))
                    .cursor_pointer()
                    .child(div().text_sm().text_color(rgb(TEXT)).child(if duplicate {e.path.clone()} else {e.name.clone()}))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{:.1} s · {} shot(s)", e.duration_s, e.script.as_ref().map(|s| s.shots.len()).unwrap_or(0))))
                    .child(chip(if e.problems.is_empty() { "ok".to_owned() } else { format!("{} problem(s)", e.problems.len()) }, if e.problems.is_empty() { OK } else { ERR }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.cutscene_panel(&epoch) { return; }
                        this.cutscene_ui.selected = Some(n.clone());
                        cx.notify();
                    })),
            );
        }

        let mut detail = div().flex().flex_col().gap_1();
        if let Some(detached) = ui.animator_link.as_ref().and_then(|draft| draft.detached(ui, cx)) {
            detail = detail.child(detached);
        }
        if let (Some(e), Some(root), Some(revision)) = (entry.clone(), root.clone(), ui.revision.clone()) {
            for p in &e.problems {
                detail = detail.child(div().text_xs().text_color(rgb(ERR)).child(format!("• {p}")));
            }
            if let Some(sc) = e.script.clone() {
                let plan = cutscene::plan(&sc, &e.name).ok();
                let mut rows = vec![];
                let boards=sc.shots.iter().map(|shot|storyboard_path(&root,&e.name,shot)).filter(|p|p.is_file()).collect::<Vec<_>>();
                if self.editor_visible() && !boards.is_empty(){
                    let board_source = revision.clone();
                    detail=detail.child(button("inspect-boards","Browse storyboard shots",ACCENT)
                        .on_click(cx.listener(move|s,_,_,cx| {
                            if s.cutscene_action(&board_source).is_some() && board_source.matches_disk() {
                                s.inspect_tool_files_at(boards.clone(), None, "Storyboard shots", cx);
                            }
                        })));
                }
                let links = self.editor_visible().then(|| animator::Cards::new(ui, &revision, &sc, &e.name, cx));
                for (i, shot) in sc.shots.iter().enumerate() {
                    let p = plan.as_ref().and_then(|p| p.shots.get(i));
                    let sb = storyboard_path(&root, &e.name, shot);
                    rows.push(
                        div()
                            .flex()
                            .gap_2()
                            .p_1()
                            .rounded_sm()
                            .bg(rgb(PANEL2))
                            .child(if sb.is_file() {
                                div().w(px(112.)).h(px(63.)).rounded_sm().overflow_hidden().child(img(sb).w(px(112.)).h(px(63.)))
                            } else {
                                div().w(px(112.)).h(px(63.)).rounded_sm().bg(rgb(BG)).flex().items_center().justify_center().text_xs().text_color(rgb(MUTED)).child("no storyboard")
                            })
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .flex_1()
                                    .child(div().text_sm().text_color(rgb(TEXT)).child(format!("{} · {} · {:.1} s", shot.id, shot.camera.name(), shot.duration)))
                                    .child(div().text_xs().text_color(rgb(MUTED)).truncate().child(format!(
                                        "{}{}{}",
                                        shot.subject.clone().unwrap_or_else(|| "(world position)".into()),
                                        p.filter(|p| p.blend_in > 0.0).map(|p| format!(" · blend {:.1} s", p.blend_in)).unwrap_or_default(),
                                        if shot.dialogue.is_empty() { String::new() } else { format!(" · {} line(s)", shot.dialogue.len()) }
                                    )))
                                    .min_w_0()
                                    .when(!shot.description.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).truncate().child(shot.description.clone())))
                                    .when_some(ui.sheet.as_ref().filter(|r| self.editor_visible() && i < r.frames.len()), |d, review| {
                                        let snapshot = review.sheet.clone();
                                        let source = revision.clone();
                                        d.child(button(("inspect-unity-frame", i), format!("Inspect Unity frame {:02}", i + 1), ACCENT)
                                            .on_click(cx.listener(move |app, _, _, cx| {
                                                if app.cutscene_action(&source).is_none() || !source.matches_disk() { return; }
                                                if let Some(files) = app.cutscene_ui.sheet.as_ref().and_then(|r| r.files(&snapshot, i)) {
                                                    app.inspect_tool_files_at(files, Some(i), "Unity camera renders", cx);
                                                }
                                            })))
                                    })
                                    .when_some(links.as_ref(), |d, links| d.child(links.card(i, &shot.id, ui, cx))),
                            ),
                    );
                }
                let missing = sc.shots.iter().filter(|s| !storyboard_path(&root, &e.name, s).is_file()).count();
                let (n_build, n_sheet, n_sb) = (e.name.clone(), e.name.clone(), e.name.clone());
                let (build, sheet, storyboard) = (revision.clone(), revision.clone(), revision.clone());
                detail = detail
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(primary("cs-build", if busy == Some("building…") { "Building…" } else { "▶ Build in Unity" }, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                                if this.cutscene_ui.busy.is_none() {
                                    this.cutscene_job(document::Action::Build, &build, &n_build, cx);
                                }
                                cx.notify();
                            })))
                            .child(button("cs-sheet", "Contact sheet", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                if this.cutscene_ui.busy.is_none() {
                                    this.cutscene_job(document::Action::Contact, &sheet, &n_sheet, cx);
                                }
                                cx.notify();
                            })))
                            .when(missing > 0, |d| {
                                d.child(button("cs-sb", format!("Generate storyboard ({} image(s), OpenAI API)", missing.min(STORYBOARD_BATCH)), WARN).on_click(cx.listener(move |this, _, _, cx| {
                                    if this.cutscene_ui.busy.is_none() {
                                        this.cutscene_job(document::Action::Storyboard, &storyboard, &n_sb, cx);
                                    }
                                    cx.notify();
                                })))
                            }),
                    )
                    .when_some(plan.as_ref(), |d, p| {
                        d.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                            "{:.1} s · {} shot(s) · {} voice clip(s) · {} signal(s){}{} → {}",
                            p.duration,
                            p.shots.len(),
                            p.audio.len(),
                            p.signals.len(),
                            if p.letterbox > 0.0 { format!(" · letterbox {:.0}%", p.letterbox * 100.0) } else { String::new() },
                            if p.fade_keys.is_empty() { "" } else { " · fades" },
                            p.timeline_path
                        )))
                    })
                    .child(section("SHOTS"))
                    .children(rows);
            }
            if let Some(b) = &ui.last_build {
                let warns: Vec<String> = b["warnings"].as_array().map(|w| w.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default();
                detail = detail.child(div().text_xs().text_color(rgb(OK)).child(format!(
                    "built {} in {} ({} cameras, {} track(s), {} trigger(s) wired){}",
                    b["timeline"].as_str().unwrap_or("?"),
                    b["scene"].as_str().unwrap_or("?"),
                    b["cameraMode"].as_str().unwrap_or("?"),
                    b["tracks"],
                    b["triggersWired"],
                    if b["saved"].as_bool() == Some(true) { " — scene saved" } else { "" }
                )));
                for w in warns {
                    detail = detail.child(div().text_xs().text_color(rgb(WARN)).child(format!("⚠ {w}")));
                }
            }
            if let Some(sheet) = ui.sheet.as_ref().filter(|r| r.sheet.is_file()).map(|r| r.sheet.clone()) {
                let sheet_source = revision.clone();
                detail = detail.child(section("UNITY CAMERA RENDERS · SAVED SCRIPT")).child(img(sheet.clone()).w(px(530.)))
                    .when(self.editor_visible(),|d|d.child(button("inspect-shots","Inspect full contact sheet",ACCENT)
                        .on_click(cx.listener(move|s,_,_,cx| {
                            if s.cutscene_action(&sheet_source).is_some() && sheet_source.matches_disk()
                                && s.cutscene_ui.sheet.as_ref().is_some_and(|r| r.sheet == sheet) {
                                s.inspect_tool_files_at(vec![sheet.clone()], None, "Unity camera renders", cx);
                            }
                        }))));
            }
            if let Some(ed) = editor {
                let field = ed.clone();
                if ui.editor.as_ref().is_some_and(|ed| ed.base != revision) {
                    let old = revision.clone();
                    let original = field.entity_id();
                    detail = detail.child(div().text_xs().text_color(rgb(WARN)).child("The file changed on disk. Your draft is still here. Copy any edits you want to keep before reloading."))
                        .child(button("cs-discard-stale", "Discard draft and reload saved text", WARN).on_click(cx.listener(move |this, _, _, cx| {
                            if this.pending_animator(cx) { return; }
                            if this.cutscene_action(&old).is_some() && old.matches_disk()
                                && this.cutscene_ui.editor.as_ref().is_some_and(|ed| ed.field.entity_id() == original && ed.base != old) {
                                this.cutscene_ui.editor = None;
                                this.cutscene_ui.message = None;
                                cx.notify();
                            }
                        })));
                }
                detail = detail
                    .child(section(SharedString::from(format!("SCRIPT ({})", e.path))))
                    .child(div().min_h(px(160.)).child({
                        #[cfg(debug_assertions)]
                        let ed = animator::check::field("cs-trigger-script", ed, cx);
                        ed
                    }))
                    .child(button("cs-save", "Save script", OK).on_click(cx.listener(move |this, _, _, cx| {
                        this.save_cutscene(&revision, &field, cx);
                        cx.notify();
                    })));
            }
        }

        if root.is_some() && entry.is_some() && ui.revision.is_none() {
            detail = detail.child(div().text_xs().text_color(rgb(WARN)).child("Script unavailable. Refresh after checking its location and file access. Any draft has been kept."));
        }
        let new_epoch = ui.epoch.clone();
        let reload_epoch = ui.epoch.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .when_some(ui.message.clone(), |d, message| d.child(div().text_xs().text_color(rgb(WARN)).child(message)))
            .when_some(timing, |d, t| d.child(t))
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                if root.is_some() { "Select a shot list to edit its script. Build in Unity creates a Timeline in the open scene." }
                else { "Preview only. Choose a saved shot list, then click a shot to jump to its first frame." },
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .when(root.is_some(), |d| d.child(button("cs-new", "+ New cutscene", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                        if !this.cutscene_panel(&new_epoch) { return; }
                        this.new_cutscene(cx);
                        cx.notify();
                    }))))
                    .child(button("cs-refresh", "Refresh", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                        if !this.cutscene_panel(&reload_epoch) { return; }
                        this.refresh_cutscenes(true, cx);
                        cx.notify();
                    })))
                    .when_some(busy, |d, b| d.child(div().text_xs().text_color(rgb(WARN)).child(b))),
            )
            .child(crate::app::desk::pair(
                self.nav.window_width >= 1200.,
                self.nav.sections.panel("Scripts")
                    .when(ui.list.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).child("No scripts under Design/cutscenes/ yet — click New cutscene, or ask the ideation agent to write one.")))
                    .children(list), self.nav.sections.panel("Shot editor").child(detail),
            ))
    }
}
