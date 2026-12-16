//! Cutscenes tab: shot-list scripts in `Design/cutscenes/*.toml` — validate/edit, a storyboard
//! strip (optionally generated per shot with the OpenAI Images API and the style bible),
//! "Build in Unity" (Timeline + Cinemachine via the bridge) and a contact sheet of the result.

mod transport;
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
    loaded_root: Option<PathBuf>,
    loaded_script: Option<String>,
    list: Vec<ScriptEntry>,
    selected: Option<String>,
    editor: Option<Entity<TextInput>>,
    editor_for: Option<String>,
    loaded_ms: i64,
    busy: Option<&'static str>,
    last_build: Option<Value>,
    sheet: Option<PathBuf>,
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
fn generate_storyboard(root: &Path, script: &CutsceneScript, key: &str) -> anyhow::Result<usize> {
    use studio_media::imagegen::{self, ImageRequest, Purpose};
    let hints = imagegen::load_hints(&root.join(".gamedev-agent/style-bible")).ok().flatten();
    let mut made = 0;
    for shot in script.shots.iter().filter(|s| !storyboard_path(root, &script.name, s).is_file()).take(STORYBOARD_BATCH) {
        let prompt = imagegen::build_prompt(Purpose::Concept, &cutscene::storyboard_prompt(script, shot), hints.as_ref(), false, false);
        let req = ImageRequest { model: imagegen::DEFAULT_MODEL.into(), prompt: prompt.clone(), size: Purpose::Concept.default_size().into(), count: 1, quality: "medium".into(), transparent: false };
        let out = imagegen::generate(&req, key)?;
        let path = storyboard_path(root, &script.name, shot);
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(&path, &out.png[0])?;
        let sidecar = serde_json::json!({ "model": out.model.unwrap_or(req.model), "prompt": prompt, "createdUtcMs": studio_core::db::now_ms(), "shot": shot.id, "cutscene": script.name, "tool": "studio cutscene storyboard" });
        std::fs::write(path.with_extension("png.json"), serde_json::to_string_pretty(&sidecar)?)?;
        made += 1;
    }
    Ok(made)
}

impl StudioApp {
    fn refresh_cutscenes(&mut self, force: bool) {
        let root = self.output_root();
        let now = studio_core::db::now_ms();
        let ui = &mut self.cutscene_ui;
        if ui.loaded_root != root {
            *ui = CutsceneUi::default();
            ui.loaded_root = root.clone();
        }
        if force || now - ui.loaded_ms >= 3000 {
            ui.loaded_ms = now;
            ui.list = root.as_deref().map(cutscene::list).unwrap_or_default();
            if ui.selected.is_none() {
                ui.selected = ui.list.first().map(|e| e.name.clone());
            }
            ui.loaded_script = None;
        }
        if ui.selected != ui.loaded_script || ui.selected.is_none() {
            if let Some(root) = &root {
                let entry = ui.list.iter().find(|e| Some(&e.name) == ui.selected.as_ref());
                ui.transport.load(root, entry);
            }
            ui.loaded_script.clone_from(&ui.selected);
        }
    }

    fn cutscene_editor(&mut self, entry: &ScriptEntry, cx: &mut Context<Self>) -> Entity<TextInput> {
        if self.cutscene_ui.editor_for.as_deref() != Some(entry.path.as_str()) || self.cutscene_ui.editor.is_none() {
            let text = self.backend.studio().and_then(|s| std::fs::read_to_string(s.paths.root.join(&entry.path)).ok()).unwrap_or_default();
            self.cutscene_ui.editor = Some(cx.new(|cx| {
                let mut t = TextInput::new(cx, "TOML shot list (Shift+Enter for a new line)", true);
                t.text = text;
                t
            }));
            self.cutscene_ui.editor_for = Some(entry.path.clone());
        }
        self.cutscene_ui.editor.clone().expect("editor")
    }

    fn new_cutscene(&mut self) {
        let Some(s) = self.backend.studio() else { return };
        let root = s.paths.root.clone();
        let name = (1..1000).map(|i| format!("cutscene-{i}")).find(|n| !root.join(cutscene::script_rel(n)).exists()).unwrap_or_else(|| "cutscene".into());
        let path = root.join(cutscene::script_rel(&name));
        let r = path.parent().map(std::fs::create_dir_all).transpose().and_then(|_| std::fs::write(&path, TEMPLATE.replace("NAME", &name)));
        match r {
            Ok(()) => {
                self.backend.log(Level::Info, "cutscene", format!("created {} — edit the subjects to match your hierarchy", cutscene::script_rel(&name)));
                self.cutscene_ui.selected = Some(name);
                self.cutscene_ui.editor_for = None;
            }
            Err(e) => self.backend.log(Level::Error, "cutscene", format!("{e:#}")),
        }
        self.refresh_cutscenes(true);
    }

    /// Validate the editor text and write it back to the script file.
    fn save_cutscene(&mut self, entry: &ScriptEntry, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let Some(text) = self.cutscene_ui.editor.as_ref().map(|e| e.read(cx).text.clone()) else { return };
        let stem = Path::new(&entry.path).file_stem().map(|x| x.to_string_lossy().into_owned()).unwrap_or_default();
        match cutscene::parse(&text) {
            Ok(sc) => {
                let problems = cutscene::validate(&sc, &stem);
                if !problems.is_empty() {
                    self.backend.log(Level::Warn, "cutscene", format!("{}: {} problem(s) — saved anyway: {}", entry.path, problems.len(), problems.join("; ")));
                }
                match std::fs::write(s.paths.root.join(&entry.path), &text) {
                    Ok(()) => self.backend.log(Level::Info, "cutscene", format!("saved {} ({} shot(s))", entry.path, sc.shots.len())),
                    Err(e) => self.backend.log(Level::Error, "cutscene", format!("{e:#}")),
                }
            }
            Err(e) => self.backend.log(Level::Error, "cutscene", format!("{} not saved — {e:#}", entry.path)),
        }
        self.refresh_cutscenes(true);
    }

    /// Run `fut` in the background with `busy` shown; the marker is cleared on success and error.
    fn run_cutscene_job<T: Send + 'static>(
        &mut self,
        busy: &'static str,
        fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut StudioApp, T) + 'static,
    ) {
        self.cutscene_ui.busy = Some(busy);
        self.run_bg("cutscene", async move { Ok(fut.await) }, cx, move |app, r: anyhow::Result<T>| {
            app.cutscene_ui.busy = None;
            match r {
                Ok(v) => done(app, v),
                Err(e) => app.backend.log(Level::Error, "cutscene", format!("{e:#}")),
            }
        });
    }

    fn build_cutscene(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        self.run_cutscene_job("building…", async move { s.cutscene_build(&name).await }, cx, |app, v: Value| {
            app.cutscene_ui.last_build = Some(v);
        });
    }

    fn cutscene_contact_sheet(&mut self, name: String, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        // a new file name per render: images are cached by path
        let out = cutscene::contact_sheet_path(&s.paths.root, &format!("{name}-{}", studio_core::db::now_ms()));
        self.run_cutscene_job(
            "rendering frames…",
            async move {
                let r = s.cutscene_preview(&name, 0, 480, 270).await?;
                let frames: Vec<PathBuf> = r["frames"].as_array().map(|f| f.iter().filter_map(|x| x["path"].as_str().map(PathBuf::from)).collect()).unwrap_or_default();
                if frames.is_empty() {
                    anyhow::bail!("no frames were rendered: {}", r["frames"]);
                }
                let o = out.clone();
                tokio::task::spawn_blocking(move || studio_media::contact_sheet::compose(&frames, 4, 1600, &o)).await??;
                Ok(out)
            },
            cx,
            |app, p: PathBuf| {
                if let Some(old) = app.cutscene_ui.sheet.replace(p) {
                    let _ = std::fs::remove_file(old);
                }
            },
        );
    }

    fn cutscene_storyboard(&mut self, script: CutsceneScript, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let key = match self.backend.vault.get(studio_media::imagegen::KEY_ENV) {
            Ok(Some(k)) => k.expose().to_owned(),
            _ => {
                self.backend.log(Level::Warn, "cutscene", "save OPENAI_API_KEY (an OpenAI API key, not the ChatGPT sign-in) in Toolchain → Secrets vault to generate storyboards");
                return;
            }
        };
        let root = s.paths.root.clone();
        self.run_cutscene_job(
            "generating storyboard…",
            async move { tokio::task::spawn_blocking(move || generate_storyboard(&root, &script, &key)).await? },
            cx,
            |app, n: usize| {
                app.backend.log(Level::Info, "cutscene", format!("storyboard: {n} new frame(s)"));
            },
        );
    }

    pub(super) fn cutscenes_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.refresh_cutscenes(false);
        let root = self.backend.studio().map(|s| s.paths.root.clone());
        let entry = self.cutscene_ui.selected.as_ref().and_then(|n| self.cutscene_ui.list.iter().find(|e| &e.name == n)).cloned();
        if self.storyboard_trim_armed() {
            return div().flex().flex_col().gap_1().child(self.storyboard_transport(cx))
                .child(div().text_xs().text_color(rgb(MUTED)).child(
                    "Save timing updates only the script. Cancel discards this draft. Build in Unity stays separate."));
        }
        let editor = entry.as_ref().filter(|_| root.is_some()).map(|e| self.cutscene_editor(e, cx));
        let timing = self.editor_visible().then(|| self.storyboard_transport(cx));
        let ui = &self.cutscene_ui;
        let busy = ui.busy;

        let mut list = vec![];
        for (ix, e) in ui.list.iter().enumerate() {
            let sel = ui.selected.as_deref() == Some(e.name.as_str());
            let n = e.name.clone();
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
                    .child(div().text_sm().text_color(rgb(TEXT)).child(e.name.clone()))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!("{:.1} s · {} shot(s)", e.duration_s, e.script.as_ref().map(|s| s.shots.len()).unwrap_or(0))))
                    .child(chip(if e.problems.is_empty() { "ok".to_owned() } else { format!("{} problem(s)", e.problems.len()) }, if e.problems.is_empty() { OK } else { ERR }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.cutscene_ui.selected = Some(n.clone());
                        cx.notify();
                    })),
            );
        }

        let mut detail = div().flex().flex_col().gap_1();
        if let (Some(e), Some(root)) = (entry.clone(), root.clone()) {
            for p in &e.problems {
                detail = detail.child(div().text_xs().text_color(rgb(ERR)).child(format!("• {p}")));
            }
            if let Some(sc) = e.script.clone() {
                let plan = cutscene::plan(&sc, &e.name).ok();
                let mut rows = vec![];
                let boards=sc.shots.iter().map(|shot|storyboard_path(&root,&e.name,shot)).filter(|p|p.is_file()).collect::<Vec<_>>();
                if self.editor_visible() && !boards.is_empty(){
                    detail=detail.child(button("inspect-boards","Browse storyboard shots",ACCENT)
                        .on_click(cx.listener(move|s,_,_,cx|s.inspect_tool_files(boards.clone(),cx))));
                }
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
                                    .when(!shot.description.is_empty(), |d| d.child(div().text_xs().text_color(rgb(MUTED)).truncate().child(shot.description.clone()))),
                            ),
                    );
                }
                let missing = sc.shots.iter().filter(|s| !storyboard_path(&root, &e.name, s).is_file()).count();
                let (n_build, n_sheet, sc_sb) = (e.name.clone(), e.name.clone(), sc.clone());
                detail = detail
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_2()
                            .child(primary("cs-build", if busy == Some("building…") { "Building…" } else { "▶ Build in Unity" }, ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                                if this.cutscene_ui.busy.is_none() {
                                    this.build_cutscene(n_build.clone(), cx);
                                }
                                cx.notify();
                            })))
                            .child(button("cs-sheet", "Contact sheet", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                if this.cutscene_ui.busy.is_none() {
                                    this.cutscene_contact_sheet(n_sheet.clone(), cx);
                                }
                                cx.notify();
                            })))
                            .when(missing > 0, |d| {
                                d.child(button("cs-sb", format!("Generate storyboard ({} image(s), OpenAI API)", missing.min(STORYBOARD_BATCH)), WARN).on_click(cx.listener(move |this, _, _, cx| {
                                    if this.cutscene_ui.busy.is_none() {
                                        this.cutscene_storyboard(sc_sb.clone(), cx);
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
            if let Some(sheet) = ui.sheet.clone().filter(|p| p.is_file()) {
                detail = detail.child(section("CONTACT SHEET (camera renders only)")).child(img(sheet.clone()).w(px(530.)))
                    .when(self.editor_visible(),|d|d.child(button("inspect-shots","Inspect camera renders",ACCENT)
                        .on_click(cx.listener(move|s,_,_,cx|s.inspect_tool_files(vec![sheet.clone()],cx)))));
            }
            if let Some(ed) = editor {
                let ent = e.clone();
                detail = detail
                    .child(section(SharedString::from(format!("SCRIPT ({})", e.path))))
                    .child(div().min_h(px(160.)).child(ed))
                    .child(button("cs-save", "Save script", OK).on_click(cx.listener(move |this, _, _, cx| {
                        this.save_cutscene(&ent, cx);
                        cx.notify();
                    })));
            }
        }

        div()
            .flex()
            .flex_col()
            .gap_1()
            .when_some(timing, |d, t| d.child(t))
            .child(div().text_xs().text_color(rgb(MUTED)).child(
                if root.is_some() { "Select a shot list to edit its script. Build in Unity creates a Timeline in the open scene." }
                else { "Preview only. Choose a saved shot list, then click a shot to jump to its first frame." },
            ))
            .child(
                div()
                    .flex()
                    .gap_2()
                    .when(root.is_some(), |d| d.child(button("cs-new", "+ New cutscene", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                        this.new_cutscene();
                        cx.notify();
                    }))))
                    .child(button("cs-refresh", "Refresh", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.refresh_cutscenes(true);
                        this.cutscene_ui.editor_for = None;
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
