//! 2D animation tab: frame-animation sets in `Design/anim2d/<Name>.toml`. Generate an action's
//! frames from the base sprite (paid OpenAI image edits after a confirmed image count), re-process
//! them for free (align on the shared pivot, palette-lock to the base), check the filmstrip and
//! onion skin, tweak fps / holds, pack a spritesheet into the project and import it (sliced sprites,
//! one AnimationClip per action, Animator states), and build a cut-out rig prefab (mesh-deform rigs
//! get a checklist). Agents have the same actions: sprite_frames_generate / spritesheet_pack /
//! spritesheet_import / rig2d_setup.

use super::{nav::Tab, StudioApp};
use crate::widgets::{button, chip, primary, theme::*, TextInput};
use gpui::{div, img, prelude::*, px, rgb, Context, Entity, ObjectFit, SharedString};
use serde_json::Value;
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Weak},
};
use studio_core::anim2d::{self, Action, Anim2dSpec, SpecEntry};
use studio_core::{engine::Studio, events::Level};

mod sheet;

/// Paid images one confirmed run may make from the app.
pub const MAX_IMAGES_PER_RUN: usize = 48;

#[derive(Default)]
pub struct Anim2dUi {
    owner: Option<Weak<Studio>>,
    frame: Option<PathBuf>,
    packed_sheet: Option<sheet::PackedSheet>,
    sheet_pending: Option<String>,
    sheet_staging: Option<String>,
    sheet_error: Option<(String, String)>,
    list: Vec<SpecEntry>,
    selected: Option<String>,
    action: Option<String>,
    loaded_ms: i64,
    busy: Option<&'static str>,
    status: Option<String>,
    /// (set, actions, images) waiting for the paid-run confirmation.
    confirm: Option<(String, Vec<String>, usize)>,
    onion: Option<PathBuf>,
    last: Option<Value>,
    checklist: Vec<String>,
    name_input: Option<Entity<TextInput>>,
    base_input: Option<Entity<TextInput>>,
    editor: Option<Entity<TextInput>>,
    editor_for: Option<String>,
    editor_open: bool,
}

/// Playback length of one pass of `a` (holds included), seconds.
pub fn action_seconds(a: &Action) -> f32 {
    let ticks: u32 = (0..a.frames as usize).map(|i| a.hold(i)).sum();
    ticks as f32 / a.fps.max(0.1)
}

/// "6 frames · 12 fps · 0.50 s loop".
pub fn timing_label(a: &Action) -> String {
    format!("{} frame(s) · {:.0} fps · {:.2} s{}", a.frames, a.fps, action_seconds(a), if a.looping { " loop" } else { " once" })
}

/// fps nudged by `delta`, kept within 1..60 and on whole numbers.
pub fn step_fps(fps: f32, delta: f32) -> f32 {
    (fps + delta).round().clamp(1.0, 60.0)
}

/// Holds with frame `i`'s hold cycled 1 → 2 → 3 → 4 → 1 (list padded to the frame count).
pub fn cycle_hold(a: &Action, i: usize) -> Vec<u32> {
    let mut h: Vec<u32> = (0..a.frames as usize).map(|k| a.hold(k)).collect();
    if let Some(x) = h.get_mut(i) {
        *x = if *x >= 4 { 1 } else { *x + 1 };
    }
    if h.iter().all(|&x| x == 1) {
        h.clear();
    }
    h
}

/// A fresh onion-skin preview path (images are cached by path, so every render gets a new name).
pub fn onion_path(root: &Path, set: &str, action: &str, ms: i64) -> PathBuf {
    root.join(".gamedev-studio/anim2d").join(format!("{set}-{action}-onion-{ms}.png"))
}

/// Render the onion skin (previous red, next green) of the middle frame, scaled up for the UI.
pub fn render_onion(frames: &[PathBuf], out: &Path) -> anyhow::Result<()> {
    let imgs: Vec<image::RgbaImage> = frames.iter().map(|f| studio_media::sprite_ops::load(f)).collect::<anyhow::Result<_>>()?;
    anyhow::ensure!(!imgs.is_empty(), "no frames yet");
    let o = studio_media::anim2d::onion_skin(&imgs, imgs.len() / 2, 1, 1, 0.45)?;
    let scale = (256 / o.width().max(o.height()).max(1)).max(1);
    let big = image::imageops::resize(&o, o.width() * scale, o.height() * scale, image::imageops::FilterType::Nearest);
    std::fs::create_dir_all(out.parent().unwrap_or(Path::new(".")))?;
    big.save(out)?;
    Ok(())
}

impl StudioApp {
    fn refresh_anim2d(&mut self, force: bool) {
        let studio = self.backend.studio();
        let owner = studio.as_ref().map(Arc::downgrade);
        let same = match (&self.anim2d_ui.owner, &owner) {
            (Some(old), Some(new)) => old.ptr_eq(new),
            (None, None) => true,
            _ => false,
        };
        if !same {
            self.anim2d_ui = Anim2dUi {
                owner,
                ..Default::default()
            };
        }
        let now = studio_core::db::now_ms();
        if same && !force && now - self.anim2d_ui.loaded_ms < 3000 {
            return;
        }
        self.anim2d_ui.loaded_ms = now;
        if let Some(s) = studio {
            self.anim2d_ui.list = s.anim2d_specs();
            if self
                .anim2d_ui
                .selected
                .as_ref()
                .is_none_or(|n| !self.anim2d_ui.list.iter().any(|e| &e.name == n))
            {
                self.anim2d_ui.selected = self.anim2d_ui.list.first().map(|e| e.name.clone());
                self.anim2d_ui.action = None;
                self.anim2d_ui.frame = None;
            }
        }
    }

    fn anim2d_frame_current(&self, studio: &Weak<Studio>, set: &str, action: &str) -> bool {
        self.tab == Tab::Anim2d
            && self
                .backend
                .studio()
                .is_some_and(|s| studio.ptr_eq(&Arc::downgrade(&s)))
            && self.anim2d_ui.selected.as_deref() == Some(set)
            && self
                .anim2d_ui
                .list
                .iter()
                .find(|entry| entry.name == set)
                .and_then(|entry| entry.spec.as_ref())
                .is_some_and(|spec| {
                    self.anim2d_ui
                        .action
                        .as_deref()
                        .or_else(|| spec.actions.first().map(|first| first.name.as_str()))
                        == Some(action)
                })
    }

    fn anim2d_inputs(&mut self, cx: &mut Context<Self>) -> (Entity<TextInput>, Entity<TextInput>) {
        let name = self.anim2d_ui.name_input.get_or_insert_with(|| cx.new(|cx| TextInput::new(cx, "Name (e.g. Hero)", false))).clone();
        let base = self.anim2d_ui.base_input.get_or_insert_with(|| cx.new(|cx| TextInput::new(cx, "Base sprite PNG (Assets/… or _Staging/…)", false))).clone();
        (name, base)
    }

    fn anim2d_new_set(&mut self, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let (ni, bi) = self.anim2d_inputs(cx);
        let name = ni.read(cx).text.trim().to_owned();
        let base = bi.read(cx).text.trim().replace('\\', "/");
        if !s.paths.root.join(&base).is_file() || !base.to_ascii_lowercase().ends_with(".png") {
            self.anim2d_ui.status = Some(format!("base sprite `{base}` is not a PNG in the project"));
            return;
        }
        if s.paths.root.join(anim2d::spec_rel(&name)).exists() {
            self.anim2d_ui.status = Some(format!("{} already exists", anim2d::spec_rel(&name)));
            return;
        }
        match anim2d::save(&s.paths.root, &anim2d::new_spec(&name, &base, &["idle", "walk", "attack"])) {
            Ok(rel) => {
                self.backend.log(Level::Info, "anim2d", format!("created {rel} (idle, walk, attack) — Plan, then Generate"));
                self.anim2d_ui.selected = Some(name);
                self.anim2d_ui.action = None;
                self.anim2d_ui.status = None;
            }
            Err(e) => self.anim2d_ui.status = Some(format!("{e:#}")),
        }
        self.refresh_anim2d(true);
    }

    fn anim2d_save_spec(&mut self, spec: &Anim2dSpec) {
        let Some(s) = self.backend.studio() else { return };
        match anim2d::save(&s.paths.root, spec) {
            Ok(_) => self.anim2d_ui.editor_for = None,
            Err(e) => self.anim2d_ui.status = Some(format!("{e:#}")),
        }
        self.refresh_anim2d(true);
    }

    fn anim2d_ask_generate(&mut self, spec: &Anim2dSpec, actions: Vec<String>) {
        match anim2d::gen_plan(spec, &actions) {
            Ok(p) if p.images > MAX_IMAGES_PER_RUN => self.anim2d_ui.status = Some(format!("{} images is over the {MAX_IMAGES_PER_RUN}-image cap per run — generate fewer actions at a time", p.images)),
            Ok(p) => self.anim2d_ui.confirm = Some((spec.name.clone(), actions, p.images)),
            Err(e) => self.anim2d_ui.status = Some(format!("{e:#}")),
        }
    }

    fn anim2d_generate(&mut self, spec: Anim2dSpec, actions: Vec<String>, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let key = match self.backend.vault.get(studio_media::imagegen::KEY_ENV) {
            Ok(Some(k)) => k.expose().to_owned(),
            _ => {
                self.backend.log(Level::Warn, "anim2d", "save OPENAI_API_KEY (an OpenAI API key, not the ChatGPT sign-in) in Toolchain → Secrets vault to generate frames");
                return;
            }
        };
        let root = s.paths.root.clone();
        self.anim2d_ui.busy = Some("generating frames…");
        self.run_bg(
            "anim2d",
            async move {
                tokio::task::spawn_blocking(move || {
                    let hints = studio_media::imagegen::load_hints(&root.join(".gamedev-agent/style-bible")).ok().flatten();
                    let acts = if actions.is_empty() { spec.actions.iter().map(|a| a.name.clone()).collect() } else { actions };
                    let mut n = 0;
                    for a in &acts {
                        n += anim2d::generate_action(&root, &spec, a, &key, studio_media::imagegen::DEFAULT_MODEL, "medium", hints.as_ref(), None)?.frames.len();
                    }
                    anyhow::Ok((acts, n))
                })
                .await?
            },
            cx,
            |app, (acts, n): (Vec<String>, usize)| {
                app.anim2d_ui.busy = None;
                app.anim2d_ui.status = Some(format!("{n} frame(s) for {} — check the onion skin", acts.join(", ")));
                app.anim2d_ui.action = acts.first().cloned();
                app.anim2d_ui.onion = None;
                app.refresh_anim2d(true);
            },
        );
    }

    fn anim2d_reprocess(&mut self, spec: Anim2dSpec, action: String, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let root = s.paths.root.clone();
        self.anim2d_ui.busy = Some("re-processing…");
        self.run_bg(
            "anim2d",
            async move { tokio::task::spawn_blocking(move || anim2d::reprocess(&root, &spec, &action, None)).await? },
            cx,
            |app, r: anim2d::ProcessReport| {
                app.anim2d_ui.busy = None;
                app.anim2d_ui.status = Some(format!("{}: {} frame(s), cell {}×{}, {} colour(s)", r.action, r.frames.len(), r.cell[0], r.cell[1], r.palette));
                app.anim2d_ui.onion = None;
                app.refresh_anim2d(true);
            },
        );
    }

    fn anim2d_onion(&mut self, set: &str, action: &str) {
        let Some(s) = self.backend.studio() else { return };
        let frames = anim2d::frames_on_disk(&s.paths.root, set, action);
        let out = onion_path(&s.paths.root, set, action, studio_core::db::now_ms());
        match render_onion(&frames, &out) {
            Ok(()) => {
                if let Some(old) = self.anim2d_ui.onion.replace(out) {
                    let _ = std::fs::remove_file(old);
                }
            }
            Err(e) => self.anim2d_ui.status = Some(format!("{e:#}")),
        }
    }

    /// Pack into the set's import folder (under Assets) and import it through the bridge.
    fn anim2d_pack_import(&mut self, spec: Anim2dSpec, import: bool, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let root = s.paths.root.clone();
        let dir = if spec.import_dir.is_empty() { anim2d::default_import_dir(&spec.name) } else { spec.import_dir.clone() };
        self.anim2d_ui.busy = Some(if import { "packing & importing…" } else { "packing…" });
        self.run_bg(
            "anim2d",
            async move {
                let name = spec.name.clone();
                let (rep, doc) = tokio::task::spawn_blocking(move || anim2d::pack_sheet(&root, &spec, &dir)).await??;
                if !import {
                    return Ok(serde_json::to_value(&rep)?);
                }
                let plan = anim2d::import_plan(&doc, &rep.sheet, &format!("Assets/_Project/Art/Animations/{name}"), Some(&format!("Assets/_Project/Art/Animations/{name}/{name}.controller")))?;
                s.anim2d_import(plan).await
            },
            cx,
            |app, v: Value| {
                app.anim2d_ui.busy = None;
                app.anim2d_ui.last = Some(v);
            },
        );
    }

    fn anim2d_rig_template(&mut self, mut spec: Anim2dSpec) {
        if spec.rig.as_ref().is_some_and(|r| !r.parts.is_empty()) {
            self.anim2d_ui.status = Some("this set already has a [rig] — edit it in the TOML".into());
            return;
        }
        spec.rig = Some(anim2d::humanoid_template());
        self.anim2d_save_spec(&spec);
        self.anim2d_ui.status = Some("added a 10-part humanoid [rig] — set each part's sprite, joint and position in the TOML, then Build cut-out rig".into());
    }

    fn anim2d_rig_build(&mut self, spec: Anim2dSpec, cx: &mut Context<Self>) {
        let Some(s) = self.backend.studio() else { return };
        let Some(rig) = spec.rig.clone() else {
            self.anim2d_ui.status = Some("no [rig] yet — Add rig template first".into());
            return;
        };
        if rig.mode == anim2d::RigMode::Skeletal {
            let root = &s.paths.root;
            self.anim2d_ui.checklist = anim2d::skeletal_checklist(&rig.psd, anim2d::has_package(root, "com.unity.2d.animation"), anim2d::has_package(root, "com.unity.2d.psdimporter"));
            self.anim2d_ui.status = Some("skeletal (mesh-deform) rigs can't be weighted from code — follow the checklist in the Skinning Editor".into());
            return;
        }
        let prefab = format!("Assets/_Project/Art/Characters/{0}/{0}_Rig.prefab", spec.name);
        let plan = match anim2d::rig_plan(&spec, &rig, &prefab) {
            Ok(p) => p,
            Err(e) => {
                self.anim2d_ui.status = Some(format!("{e:#}"));
                return;
            }
        };
        self.anim2d_ui.busy = Some("building rig…");
        self.run_bg("anim2d", async move { s.anim2d_rig(plan).await }, cx, |app, v: Value| {
            app.anim2d_ui.busy = None;
            app.anim2d_ui.last = Some(v);
        });
    }

    fn anim2d_editor(&mut self, e: &SpecEntry, cx: &mut Context<Self>) -> Entity<TextInput> {
        if self.anim2d_ui.editor_for.as_deref() != Some(e.path.as_str()) || self.anim2d_ui.editor.is_none() {
            let text = self.backend.studio().and_then(|s| std::fs::read_to_string(s.paths.root.join(&e.path)).ok()).unwrap_or_default();
            self.anim2d_ui.editor = Some(cx.new(|cx| {
                let mut t = TextInput::new(cx, "anim2d set TOML (Shift+Enter for a new line)", true);
                t.text = text;
                t
            }));
            self.anim2d_ui.editor_for = Some(e.path.clone());
        }
        self.anim2d_ui.editor.clone().expect("editor")
    }

    fn anim2d_save_toml(&mut self, cx: &mut Context<Self>) {
        let Some(text) = self.anim2d_ui.editor.as_ref().map(|e| e.read(cx).text.clone()) else { return };
        match anim2d::parse(&text) {
            Ok(spec) => {
                self.anim2d_ui.selected = Some(spec.name.clone());
                self.anim2d_save_spec(&spec);
            }
            Err(e) => self.anim2d_ui.status = Some(format!("{e:#}")),
        }
    }

    fn anim2d_frames(
        &self,
        studio: &Arc<Studio>,
        entry: &SpecEntry,
        spec: &Anim2dSpec,
        action: &Action,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let paths = anim2d::frames_on_disk(&studio.paths.root, &spec.name, &action.name);
        let Some(first) = paths.first() else {
            return div().p_2().text_xs().text_color(rgb(MUTED)).child(
                "No frames in this action. Re-process local source images or generate frames.",
            );
        };
        let frame = self
            .anim2d_ui
            .frame
            .as_ref()
            .filter(|path| paths.contains(path))
            .unwrap_or(first);
        let index = paths
            .iter()
            .position(|path| path == frame)
            .unwrap_or_default();
        let owner = Arc::downgrade(studio);
        let set = entry.name.clone();
        let action_name = action.name.clone();
        let mut filmstrip = div().flex().flex_wrap().gap_1();
        for (i, path) in paths.iter().enumerate() {
            let path = path.clone();
            let (owner, set, action_name) = (owner.clone(), set.clone(), action_name.clone());
            filmstrip = filmstrip.child(
                div()
                    .id(("a2-frame", i))
                    .flex()
                    .flex_col()
                    .items_center()
                    .p_1()
                    .rounded_sm()
                    .bg(rgb(if index == i { 0x284e9c } else { BG }))
                    .hover(|d| d.bg(rgb(PANEL2)))
                    .cursor_pointer()
                    .tooltip(crate::app::perf::tip(format!("Select frame {}", i + 1)))
                    .child(
                        img(path.clone())
                            .size(px(58.))
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(
                        div()
                            .text_xs()
                            .child(format!("{}  ×{}", i + 1, action.hold(i))),
                    )
                    .on_click(cx.listener(move |app, _, _, cx| {
                        if app.anim2d_frame_current(&owner, &set, &action_name) && path.is_file() {
                            app.anim2d_ui.frame = Some(path.clone());
                            cx.notify();
                        }
                    })),
            );
        }
        let mut controls = div().flex().flex_wrap().gap_1();
        for (id, label, index) in [
            ("a2-prev-frame", "Previous frame", index.checked_sub(1)),
            (
                "a2-next-frame",
                "Next frame",
                (index + 1 < paths.len()).then_some(index + 1),
            ),
        ] {
            if let Some(target) = index.and_then(|index| paths.get(index)).cloned() {
                let (owner, set, action_name) = (owner.clone(), set.clone(), action_name.clone());
                controls = controls.child(button(id, label, MUTED).on_click(cx.listener(
                    move |app, _, _, cx| {
                        if app.anim2d_frame_current(&owner, &set, &action_name) && target.is_file()
                        {
                            app.anim2d_ui.frame = Some(target.clone());
                            cx.notify();
                        }
                    },
                )));
            } else {
                controls = controls.child(button(id, label, MUTED).opacity(0.45)
                    .cursor_default());
            }
        }

        if self.editor_visible() {
            let (owner, set, action_name) = (owner.clone(), set.clone(), action_name.clone());
            let (paths, name, root) = (paths.clone(), spec.name.clone(), studio.paths.root.clone());
            controls = controls.child(
                button("inspect-sprites", "Inspect selected frame", ACCENT).on_click(cx.listener(
                    move |app, _, _, cx| {
                        if app.anim2d_frame_current(&owner, &set, &action_name)
                            && app.output_root().as_ref() == Some(&root)
                            && paths == anim2d::frames_on_disk(&root, &name, &action_name)
                        {
                            app.inspect_tool_files_at(
                                paths.clone(),
                                Some(index),
                                "2D animation",
                                cx,
                            );
                        }
                    },
                )),
            );
        }

        if index < action.frames as usize
            && entry.name == spec.name
            && entry.problems.is_empty()
            && self.anim2d_ui.busy.is_none()
        {
            let (owner, set, action_name) = (owner.clone(), set.clone(), action_name.clone());
            let original = spec.clone();
            let displayed_frames = paths.clone();
            let root = studio.paths.root.clone();
            let path = root.join(&entry.path);
            controls = controls.child(
                button("a2-frame-hold", "Cycle frame hold", MUTED).on_click(cx.listener(
                    move |app, _, _, cx| {
                        if !app.anim2d_frame_current(&owner, &set, &action_name)
                            || app.anim2d_ui.busy.is_some()
                        {
                            return;
                        }
                        let latest_frames =
                            anim2d::frames_on_disk(&root, &original.name, &action_name);
                        let active = app
                            .anim2d_ui
                            .frame
                            .as_ref()
                            .filter(|path| latest_frames.contains(path))
                            .or_else(|| latest_frames.first());
                        let current = std::fs::read_to_string(&path)
                            .ok()
                            .and_then(|text| anim2d::parse(&text).ok());
                        if displayed_frames != latest_frames
                            || active != displayed_frames.get(index)
                            || current.as_ref() != Some(&original)
                        {
                            app.refresh_anim2d(true);
                            app.anim2d_ui.status = Some(
                                "The animation changed. Review the current frame and timing."
                                    .into(),
                            );
                        } else {
                            let mut edited = original.clone();
                            if let Some(action) = edited
                                .actions
                                .iter_mut()
                                .find(|action| action.name == action_name)
                            {
                                action.holds = cycle_hold(action, index);
                                app.anim2d_save_spec(&edited);
                            }
                        }
                        cx.notify();
                    },
                )),
            );
        }
        let name = spec.name.clone();
        controls = controls.child(
            button("a2-onion", "Onion skin", MUTED).on_click(cx.listener(move |app, _, _, cx| {
                if app.anim2d_frame_current(&owner, &set, &action_name) {
                    app.anim2d_onion(&name, &action_name);
                    cx.notify();
                }
            })),
        );

        let start = (0..index).map(|i| action.hold(i)).sum::<u32>() as f32 / action.fps.max(0.1);
        let duration = action.hold(index) as f32 / action.fps.max(0.1);
        div()
            .flex()
            .flex_col()
            .gap_2()
            .p_2()
            .bg(rgb(PANEL))
            .rounded_md()
            .child(div().text_sm().child(format!(
                "{}  ·  Frame {} of {}  ·  {:.3}s  ·  Hold {:.3}s",
                action.name,
                index + 1,
                paths.len(),
                start,
                duration,
            )))
            .child(
                img(frame.clone())
                    .w_full()
                    .h(px(154.))
                    .object_fit(ObjectFit::Contain),
            )
            .child(controls)
            .child(filmstrip)
            .when_some(self.anim2d_ui.onion.as_ref(), |d, path| {
                d.child(
                    div()
                        .text_xs()
                        .text_color(rgb(MUTED))
                        .child("Onion skin of the middle frame · red previous · green next"),
                )
                .child(img(path.clone()).w(px(256.)))
            })
    }

    pub(super) fn anim2d_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        let desk = self.nav.sections.clone();
        self.refresh_anim2d(false);
        let (ni, bi) = self.anim2d_inputs(cx);
        let studio = self.backend.studio();
        let root = studio.as_ref().map(|s| s.paths.root.clone());
        let entry = self.anim2d_ui.selected.as_ref().and_then(|n| self.anim2d_ui.list.iter().find(|e| &e.name == n)).cloned();
        let editor = if self.anim2d_ui.editor_open { entry.as_ref().map(|e| self.anim2d_editor(e, cx)) } else { None };
        let busy = self.anim2d_ui.busy;

        let mut list = div().flex().flex_wrap().gap_1();
        for (ix, e) in self.anim2d_ui.list.iter().enumerate() {
            let sel = self.anim2d_ui.selected.as_deref() == Some(e.name.as_str());
            let n = e.name.clone();
            let total: usize = e.frames.iter().map(|(_, k)| k).sum();
            list = list.child(
                div()
                    .id(("a2-row", ix as u64))
                    .flex()
                    .gap_2()
                    .items_center()
                    .p_1()
                    .rounded_sm()
                    .bg(rgb(if sel { PANEL2 } else { PANEL }))
                    .cursor_pointer()
                    .child(div().text_sm().text_color(rgb(TEXT)).child(e.name.clone()))
                    .child(chip(if e.problems.is_empty() { format!("{total} frame(s)") } else { format!("{} problem(s)", e.problems.len()) }, if e.problems.is_empty() { OK } else { ERR }))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.anim2d_ui.selected = Some(n.clone());
                        this.anim2d_ui.action = None;
                        this.anim2d_ui.frame = None;
                        this.anim2d_ui.onion = None;
                        cx.notify();
                    })),
            );
        }
        let new_set = div().flex().flex_col().gap_1().max_w(px(420.))
            .child(ni)
            .child(bi)
            .child(primary("a2-new", "Create (idle, walk, attack)", ACCENT).on_click(cx.listener(|this, _, _, cx| {
                this.anim2d_new_set(cx);
                cx.notify();
            })));

        let mut detail = div().flex().flex_col().gap_2().min_w_0();
        if let Some(e) = entry {
            for p in &e.problems {
                detail = detail.child(div().text_xs().text_color(rgb(ERR)).child(p.clone()));
            }
            if let Some(spec) = e.spec.clone() {
                let cur = self.anim2d_ui.action.clone().or_else(|| spec.actions.first().map(|a| a.name.clone()));
                let mut actions = div().flex().flex_wrap().gap_1();
                for (i, action) in spec.actions.iter().enumerate() {
                    let name = action.name.clone();
                    let selected = cur.as_deref() == Some(name.as_str());
                    actions = actions.child(button(
                        SharedString::from(format!("a2-action-{i}")),
                        name.clone(),
                        if selected { ACCENT } else { MUTED },
                    ).on_click(cx.listener(move |app, _, _, cx| {
                        app.anim2d_ui.action = Some(name.clone());
                        app.anim2d_ui.frame = None;
                        app.anim2d_ui.onion = None;
                        cx.notify();
                    })));
                }
                if let (Some(act), Some(studio)) = (
                    cur.as_ref().and_then(|name| spec.actions.iter().find(|a| &a.name == name)),
                    studio.as_ref(),
                ) {
                    detail = detail
                        .child(desk.heading("Frames", "Frames"))
                        .child(actions)
                        .child(self.anim2d_frames(studio, &e, &spec, act, cx));
                }

                detail = detail
                    .child(desk.heading("Timing", "Timing and generation"))
                    .child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                        "{}  ·  {:?}  ·  {} px/unit",
                        spec.base, spec.pivot, spec.pixels_per_unit,
                    )));
                for (ai, a) in spec.actions.iter().enumerate() {
                    let on_disk = e.frames.iter().find(|(n, _)| n == &a.name).map(|(_, k)| *k).unwrap_or(0);
                    let sel = cur.as_deref() == Some(a.name.as_str());
                    let (n2, n3, n4) = (a.name.clone(), a.name.clone(), a.name.clone());
                    let (s1, s2, s3, s4, s5) = (spec.clone(), spec.clone(), spec.clone(), spec.clone(), spec.clone());
                    detail = detail.child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .items_center()
                            .p_1()
                            .rounded_sm()
                            .bg(rgb(if sel { PANEL2 } else { PANEL }))
                            .child(div().text_sm().child(a.name.clone()))
                            .child(div().text_xs().text_color(rgb(MUTED)).child(timing_label(a)))
                            .child(chip(format!("{on_disk}/{}", a.frames), if on_disk as u32 == a.frames { OK } else if on_disk == 0 { ERR } else { WARN }))
                            .child(button(SharedString::from(format!("a2-fps-{ai}")), "fps −", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                let mut sp = s1.clone();
                                if let Some(x) = sp.actions.iter_mut().find(|x| x.name == n2) {
                                    x.fps = step_fps(x.fps, -2.0);
                                }
                                this.anim2d_save_spec(&sp);
                                cx.notify();
                            })))
                            .child(button(SharedString::from(format!("a2-fpsp-{ai}")), "fps +", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                let mut sp = s2.clone();
                                if let Some(x) = sp.actions.iter_mut().find(|x| x.name == n3) {
                                    x.fps = step_fps(x.fps, 2.0);
                                }
                                this.anim2d_save_spec(&sp);
                                cx.notify();
                            })))
                            .child(button(SharedString::from(format!("a2-loop-{ai}")), if a.looping { "loop ✓" } else { "loop ✗" }, MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                let mut sp = s3.clone();
                                if let Some(x) = sp.actions.iter_mut().find(|x| x.name == n4) {
                                    x.looping = !x.looping;
                                }
                                this.anim2d_save_spec(&sp);
                                cx.notify();
                            })))
                            .child(button(SharedString::from(format!("a2-gen-{ai}")), "Generate…", WARN).on_click(cx.listener({
                                let n = a.name.clone();
                                move |this, _, _, cx| {
                                    this.anim2d_ask_generate(&s4, vec![n.clone()]);
                                    cx.notify();
                                }
                            })))
                            .child(button(SharedString::from(format!("a2-rep-{ai}")), "Re-process", OK).on_click(cx.listener({
                                let n = a.name.clone();
                                move |this, _, _, cx| {
                                    this.anim2d_reprocess(s5.clone(), n.clone(), cx);
                                    cx.notify();
                                }
                            }))),
                    );
                }

                let (source, preview_spec) = (PathBuf::from(&e.path), spec.clone());
                detail = detail.child(desk.heading("Sheet preview", "Sheet preview"))
                    .child(button("a2-preview-pack", "Prepare sheet preview", ACCENT).on_click(cx.listener(move |app, _, _, cx| {
                        app.prepare_animation_sheet(source.clone(), preview_spec.clone(), cx);
                        cx.notify();
                    })))
                    .child(self.animation_sheet_preview(&spec, cx));
                let (p1, p2, p3, p4) = (spec.clone(), spec.clone(), spec.clone(), spec.clone());
                let has_rig = spec.rig.as_ref().is_some_and(|r| !r.parts.is_empty());
                detail = detail.child(desk.heading("Sheet and rig", "Sheet and rig")).child(
                    div()
                        .flex()
                        .flex_wrap()
                        .gap_2()
                        .child(button("a2-pack", "Pack sheet", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                            this.anim2d_pack_import(p1.clone(), false, cx);
                            cx.notify();
                        })))
                        .child(primary("a2-import", "Pack & import into Unity", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                            this.anim2d_pack_import(p2.clone(), true, cx);
                            cx.notify();
                        })))
                        .when(!has_rig, |d| {
                            d.child(button("a2-rig-t", "Add rig template", MUTED).on_click(cx.listener(move |this, _, _, cx| {
                                this.anim2d_rig_template(p3.clone());
                                cx.notify();
                            })))
                        })
                        .when(has_rig, |d| {
                            d.child(button("a2-rig", "Build rig", ACCENT).on_click(cx.listener(move |this, _, _, cx| {
                                this.anim2d_rig_build(p4.clone(), cx);
                                cx.notify();
                            })))
                        })
                        .child(button("a2-toml", if self.anim2d_ui.editor_open { "Hide TOML" } else { "Edit TOML" }, MUTED).on_click(cx.listener(|this, _, _, cx| {
                            this.anim2d_ui.editor_open = !this.anim2d_ui.editor_open;
                            this.anim2d_ui.editor_for = None;
                            cx.notify();
                        }))),
                );
                detail = detail.child(div().text_xs().text_color(rgb(MUTED)).child(format!(
                    "Pack writes {}/{}_sheet.png + .json; import slices it (per-frame pivots) and creates one clip per action plus an Animator controller under Assets/_Project/Art/Animations/{}.",
                    if spec.import_dir.is_empty() { anim2d::default_import_dir(&spec.name) } else { spec.import_dir.clone() },
                    spec.name,
                    spec.name
                )));
            }
        } else if root.is_some() {
            detail = detail.child(div().text_xs().text_color(rgb(MUTED)).child("Create an animation set from a base sprite."));
        }

        if let Some((set, acts, n)) = self.anim2d_ui.confirm.clone() {
            let spec = self.anim2d_ui.list.iter().find(|e| e.name == set).and_then(|e| e.spec.clone());
            detail = detail.child(
                div()
                    .flex()
                    .gap_2()
                    .items_center()
                    .p_1()
                    .rounded_sm()
                    .bg(rgb(PANEL2))
                    .child(div().text_xs().text_color(rgb(WARN)).child(format!("{n} paid OpenAI image edit(s) for {} ({}), billed per image by your OpenAI account.", set, acts.join(", "))))
                    .child(primary("a2-go", "Generate", WARN).on_click(cx.listener(move |this, _, _, cx| {
                        this.anim2d_ui.confirm = None;
                        if let Some(sp) = spec.clone() {
                            this.anim2d_generate(sp, acts.clone(), cx);
                        }
                        cx.notify();
                    })))
                    .child(button("a2-cancel", "Cancel", MUTED).on_click(cx.listener(|this, _, _, cx| {
                        this.anim2d_ui.confirm = None;
                        cx.notify();
                    }))),
            );
        }
        if let Some(b) = busy {
            detail = detail.child(div().text_xs().text_color(rgb(WARN)).child(b));
        }
        if let Some(st) = &self.anim2d_ui.status {
            detail = detail.child(div().text_xs().text_color(rgb(MUTED)).child(st.clone()));
        }
        for (i, c) in self.anim2d_ui.checklist.iter().enumerate() {
            detail = detail.child(div().text_xs().text_color(rgb(TEXT)).child(format!("{}. {c}", i + 1)));
        }
        if let Some(v) = &self.anim2d_ui.last {
            detail = detail.child(div().text_xs().text_color(rgb(MUTED)).child(serde_json::to_string(v).unwrap_or_default().chars().take(400).collect::<String>()));
        }
        if let Some(ed) = editor {
            detail = detail.child(div().min_h(px(200.)).child(ed)).child(button("a2-save", "Validate & save", OK).on_click(cx.listener(|this, _, _, cx| {
                this.anim2d_save_toml(cx);
                cx.notify();
            })));
        }

        div().flex().flex_col().gap_2()
            .child(list)
            .child(detail)
            .child(desk.heading("New set", "New set"))
            .child(new_set)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_and_holds() {
        let mut a = anim2d::action_preset("walk").unwrap();
        a.frames = 4;
        a.fps = 8.0;
        a.holds = vec![];
        assert!((action_seconds(&a) - 0.5).abs() < 1e-6);
        assert!(timing_label(&a).contains("4 frame(s) · 8 fps · 0.50 s"));
        a.holds = cycle_hold(&a, 1);
        assert_eq!(a.holds, vec![1, 2, 1, 1]);
        assert!((action_seconds(&a) - 0.625).abs() < 1e-6);
        a.holds = vec![1, 4, 1, 1];
        assert!(cycle_hold(&a, 1).is_empty(), "back to all ×1 → no holds list");
        assert_eq!(step_fps(59.0, 4.0), 60.0);
        assert_eq!(step_fps(2.0, -4.0), 1.0);
    }

    #[test]
    fn onion_preview_renders() {
        let dir = tempfile::tempdir().unwrap();
        let mut frames = vec![];
        for i in 0..3u32 {
            let mut im = image::RgbaImage::new(16, 16);
            im.put_pixel(4 + i, 8, image::Rgba([10, 10, 10, 255]));
            let p = dir.path().join(format!("f{i}.png"));
            im.save(&p).unwrap();
            frames.push(p);
        }
        let out = onion_path(dir.path(), "Hero", "walk", 7);
        assert!(out.ends_with(".gamedev-studio/anim2d/Hero-walk-onion-7.png"));
        render_onion(&frames, &out).unwrap();
        let im = image::open(&out).unwrap();
        assert_eq!(im.width(), 256, "scaled up for the UI");
        assert!(render_onion(&[], &out).is_err());
    }
}
