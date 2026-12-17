//! Music tab: adaptive music projects (`Design/music/<name>.toml`).
//!
//! Layout: projects/cues/stingers on the left, the cue editor (stem lanes on a bar grid,
//! mute/solo/volume, a big intensity slider that previews the mix live) and the state graph in
//! the middle, the inspector and the live Play Mode panel on the right, actions on top.
//! Every edit is saved to the TOML right away; Build into Unity turns it into the adaptive-music
//! kit's assets. View-model math lives in `studio_core::music::view` (unit-tested).

mod editor;
mod graph;
mod inspector;
mod keys;
#[cfg(debug_assertions)]
mod navigation_check;
mod layout;
mod live;
mod preview_mix;
mod outputs;
mod session;
mod waveforms;
mod sidebar;

use super::StudioApp;
use crate::backend::music as mb;
use crate::widgets::{theme::*, InputEvent, TextInput};
use gpui::{prelude::*, Context, Entity, FocusHandle};
use std::collections::BTreeMap;
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};
use studio_core::events::Level;
use studio_core::music::{self, mix, studio::LiveStatus, Issue, MusicProject, Template};

/// What the inspector shows.
#[derive(Debug, Clone, PartialEq)]
pub enum Sel {
    Project,
    Cue(String),
    Layer(String, String),
    State(String),
    Transition(usize),
    Stinger(String),
    Parameter(String),
}

/// What the shared text box sets when you press Enter.
#[derive(Debug, Clone, PartialEq)]
pub enum TextTarget {
    NewProject(Template),
    AddCue,
    AddLayer(String),
    AddState,
    AddStinger,
    AddParameter,
    CueTitle(String),
    CueKey(String),
    CueMood(String),
    LayerPrompt(String, String),
    StingerPrompt(String),
    Rename(Sel),
}

impl TextTarget {
    pub fn label(&self) -> &'static str {
        match self {
            TextTarget::NewProject(_) => "Name of the new music project (e.g. Main) — Enter to create",
            TextTarget::AddCue => "Name of the new cue (e.g. Combat) — Enter to add",
            TextTarget::AddLayer(_) => "Name of the new layer (e.g. drums) — Enter to add",
            TextTarget::AddState => "Name of the new state (e.g. combat) — Enter to add",
            TextTarget::AddStinger => "Name of the new stinger (e.g. alert) — Enter to add",
            TextTarget::AddParameter => "Name of the new parameter (e.g. danger) — Enter to add",
            TextTarget::CueTitle(_) => "Display title — Enter to set",
            TextTarget::CueKey(_) => "Musical key, e.g. D minor — Enter to set",
            TextTarget::CueMood(_) => "Mood words for the generator, e.g. tense, low strings, heartbeat drums — Enter to set",
            TextTarget::LayerPrompt(..) | TextTarget::StingerPrompt(_) => "Extra words for the AI generator — Enter to set",
            TextTarget::Rename(_) => "New name — Enter to rename (references update too)",
        }
    }
}

/// Something that needs a second click.
#[derive(Debug, Clone, PartialEq)]
pub enum Confirm {
    GenerateLayer(String, String),
    GenerateMissing(String),
    GenerateStinger(String),
    ForceBuild(Vec<String>),
    Delete(Sel),
}

pub struct MusicUi {
    pub(in crate::app) loaded_root: Option<std::path::PathBuf>,
    pub projects: Option<Vec<String>>,
    pub project: Option<MusicProject>,
    pub issues: Vec<Issue>,
    pub sel: Sel,
    pub cue: Option<String>,
    pub lanes: BTreeMap<String, mix::LaneState>,
    owner: Option<Weak<studio_core::engine::Studio>>,
    revision: session::Revision,
    busy_job: session::Pending,
    preview_request: session::Pending,
    playback: Option<waveforms::Playback>,
    waves: waveforms::Waves,
    pub intensity: f32,
    pub params: BTreeMap<String, f32>,
    pub player: Option<studio_media::player::MixPlayer>,
    pub playing: Option<String>,
    pub analysis: Option<mb::CueAnalysis>,
    pub busy: Option<String>,
    pub status: Option<(String, u32)>,
    pub confirm: Option<Confirm>,
    pub editing: Option<TextTarget>,
    pub text: Entity<TextInput>,
    pub focus: FocusHandle,
    pub live: Option<LiveStatus>,
    pub live_error: Option<String>,
    pub live_in_flight: bool,
    pub live_last: Option<Instant>,
    pub ticking: bool,
    pub saved_at: Option<Instant>,
}

impl MusicUi {
    pub fn new(cx: &mut Context<StudioApp>) -> Self {
        let text = cx.new(|cx| TextInput::new(cx, "", false));
        Self {
            loaded_root: None,
            projects: None,
            project: None,
            issues: vec![],
            sel: Sel::Project,
            cue: None,
            lanes: BTreeMap::new(),
            owner: None,
            revision: Default::default(),
            busy_job: Default::default(),
            preview_request: Default::default(),
            playback: None,
            waves: Default::default(),
            intensity: 0.5,
            params: BTreeMap::new(),
            player: None,
            playing: None,
            analysis: None,
            busy: None,
            status: None,
            confirm: None,
            editing: None,
            text,
            focus: cx.focus_handle().tab_stop(crate::app::editor::enabled()),
            live: None,
            live_error: None,
            live_in_flight: false,
            live_last: None,
            ticking: false,
            saved_at: None,
        }
    }
}

impl StudioApp {
    fn music_root(&self) -> Option<std::path::PathBuf> {
        self.music_session().map(|s| s.paths.root.clone())
    }

    /// Run blocking/async work on the runtime; `done` gets the result (errors → status line).
    fn music_bg<T: Send + 'static>(
        &mut self,
        busy: &str,
        fut: impl std::future::Future<Output = anyhow::Result<T>> + Send + 'static,
        cx: &mut Context<Self>,
        done: impl FnOnce(&mut StudioApp, T, &mut Context<StudioApp>) + 'static,
    ) {
        if self.music_session().is_none() { return; }
        let revision = self.music_ui.revision.receipt();
        let job = (!busy.is_empty()).then(|| {
            self.music_ui.busy = Some(busy.to_owned());
            self.music_ui.busy_job.start()
        });
        let handle = self.backend.rt.spawn(fut);
        cx.spawn(async move |this, cx| {
            let r = handle.await.unwrap_or_else(|e| Err(anyhow::anyhow!("background task failed: {e}")));
            let _ = this.update(cx, |app, cx| {
                if app.music_session().is_none() { return; }
                let owns_status = job.as_ref().is_some_and(|id| app.music_ui.busy_job.finish(id));
                if owns_status { app.music_ui.busy = None; }
                if !app.music_ui.revision.accepts(&revision) {
                    if owns_status {
                        app.music_say("Music changed during the task. Review its files before applying changes.", WARN);
                        cx.notify();
                    }
                    return;
                }
                match r {
                    Ok(v) => done(app, v, cx),
                    Err(e) => app.music_ui.status = Some((format!("{e:#}"), ERR)),
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn music_say(&mut self, msg: impl Into<String>, color: u32) {
        self.music_ui.status = Some((msg.into(), color));
    }

    // ------------------------------------------------------------------ projects

    fn music_projects(&mut self) -> Vec<String> {
        if self.music_ui.projects.is_none() {
            self.music_ui.projects = Some(self.music_root().map(|r| music::list_projects(&r)).unwrap_or_default());
            if self.music_ui.project.is_none() {
                if let Some(first) = self.music_ui.projects.as_ref().and_then(|p| p.first().cloned()) {
                    self.music_open(&first);
                }
            }
        }
        self.music_ui.projects.clone().unwrap_or_default()
    }

    fn music_open(&mut self, name: &str) {
        let Some(root) = self.music_root() else { return };
        self.music_stop();
        match music::load(&root, name) {
            Ok(p) if p.name != name => {
                self.music_say("Music project name differs from its file name. Correct it before editing.", ERR);
            }
            Ok(p) => {
                self.music_ui.revision = Default::default();
                self.music_ui.busy_job.cancel();
                self.music_ui.busy = None;
                self.music_ui.confirm = None;
                self.music_ui.editing = None;
                self.music_ui.status = None;
                self.music_ui.saved_at = None;
                self.music_ui.waves = Default::default();
                self.music_ui.cue = p.cues.first().map(|c| c.id.clone());
                self.music_ui.params = p.parameters.iter().map(|q| (q.id.clone(), q.default)).collect();
                self.music_ui.sel = Sel::Project;
                self.music_ui.lanes.clear();
                self.music_ui.analysis = None;
                self.music_ui.loaded_root = Some(root);
                self.music_ui.project = Some(p);
                self.music_revalidate();
            }
            Err(e) => self.music_say(format!("{e:#}"), ERR),
        }
    }

    fn music_revalidate(&mut self) {
        let root = self.music_root();
        if let Some(p) = &self.music_ui.project {
            self.music_ui.issues = music::validate(p, root.as_deref());
        }
    }

    /// Change the open project, save it, re-check it and update the preview mix.
    pub(super) fn music_edit(&mut self, f: impl FnOnce(&mut MusicProject)) {
        let Some(root) = self.music_root() else { return };
        let Some(p) = self.music_ui.project.as_mut() else { return };
        let cue = self.music_ui.cue.as_deref();
        let previous = waveforms::bindings(p, cue);
        f(p);
        let changed = previous != waveforms::bindings(p, cue);
        self.music_ui.revision = Default::default();
        self.music_ui.preview_request.cancel();
        self.music_ui.saved_at = None;
        match music::save(&root, p) {
            Ok(_) => self.music_ui.saved_at = Some(Instant::now()),
            Err(e) => self.music_say(format!("not saved: {e:#}"), ERR),
        }
        if changed {
            self.music_stop();
            self.music_ui.waves.refresh();
        }
        self.music_revalidate();
        self.music_push_gains();
    }

    fn music_apply_text(&mut self, t: TextTarget, v: String, cx: &mut Context<Self>) {
        if v.is_empty() {
            return;
        }
        let Some(root) = self.music_root() else {
            self.music_say("open a game project first", WARN);
            return;
        };
        match t {
            TextTarget::NewProject(kind) => match music::sanitize_name(&v) {
                Ok(name) if music::project_path(&root, &name).map(|p| p.exists()).unwrap_or(false) => self.music_say(format!("a project called {name} already exists"), WARN),
                Ok(name) => match music::save(&root, &music::template(kind, &name)) {
                    Ok(_) => {
                        self.music_ui.projects = None;
                        self.music_open(&name);
                        self.music_say(format!("created {name} — next: give each layer a sound (Generate with AI or Import files)"), OK);
                    }
                    Err(e) => self.music_say(format!("{e:#}"), ERR),
                },
                Err(e) => self.music_say(format!("{e:#}"), WARN),
            },
            TextTarget::AddCue => {
                let id = self.music_new_id(&v, |p| p.cues.iter().map(|c| c.id.clone()).collect());
                let title = v.clone();
                self.music_edit(|p| {
                    let mut c = music::Cue::new(&id, p.cues.last().map(|c| c.bpm).unwrap_or(120.0), 8);
                    c.title = title;
                    c.layers.push(music::Layer::new("main", "other", 0.0, 1.0));
                    p.cues.push(c);
                });
                self.music_stop();
                self.music_ui.cue = Some(id.clone());
                self.music_ui.sel = Sel::Cue(id);
            }
            TextTarget::AddLayer(cue) => {
                let taken: Vec<String> = self.music_ui.project.as_ref().and_then(|p| p.cue(&cue)).map(|c| c.layers.iter().map(|l| l.id.clone()).collect()).unwrap_or_default();
                let id = music::unique_id(&v, &taken.iter().map(String::as_str).collect::<Vec<_>>());
                let role = mb::guess_role(&v).to_owned();
                let cue2 = cue.clone();
                let id2 = id.clone();
                self.music_edit(|p| {
                    if let Some(c) = p.cue_mut(&cue2) {
                        c.layers.push(music::Layer::new(&id2, &role, 0.0, 1.0));
                    }
                });
                self.music_ui.sel = Sel::Layer(cue, id);
            }
            TextTarget::AddState => {
                let id = self.music_new_id(&v, |p| p.states.iter().map(|s| s.id.clone()).collect());
                let cue = self.music_ui.cue.clone().unwrap_or_default();
                let id2 = id.clone();
                self.music_edit(|p| {
                    p.states.push(music::MusicState { id: id2.clone(), cue, intensity: None, min: 0.0, max: 1.0 });
                    if p.default_state.is_empty() {
                        p.default_state = id2;
                    }
                });
                self.music_ui.sel = Sel::State(id);
            }
            TextTarget::AddStinger => {
                let id = self.music_new_id(&v, |p| p.stingers.iter().map(|s| s.id.clone()).collect());
                let id2 = id.clone();
                self.music_edit(|p| p.stingers.push(music::Stinger { id: id2, file: String::new(), sync: music::Sync::NextBeat, volume_db: 0.0, prompt: String::new() }));
                self.music_ui.sel = Sel::Stinger(id);
            }
            TextTarget::AddParameter => {
                let id = self.music_new_id(&v, |p| p.parameter_ids());
                let id2 = id.clone();
                self.music_edit(|p| p.parameters.push(music::Parameter { id: id2, default: 0.0, smoothing_s: 1.5 }));
                self.music_ui.params.insert(id.clone(), 0.0);
                self.music_ui.sel = Sel::Parameter(id);
            }
            TextTarget::CueTitle(c) => self.music_edit(|p| {
                if let Some(c) = p.cue_mut(&c) {
                    c.title = v;
                }
            }),
            TextTarget::CueKey(c) => self.music_edit(|p| {
                if let Some(c) = p.cue_mut(&c) {
                    c.key = v;
                }
            }),
            TextTarget::CueMood(c) => self.music_edit(|p| {
                if let Some(c) = p.cue_mut(&c) {
                    c.mood = v;
                }
            }),
            TextTarget::LayerPrompt(c, l) => self.music_edit(|p| {
                if let Some(l) = p.cue_mut(&c).and_then(|c| c.layers.iter_mut().find(|x| x.id == l)) {
                    l.prompt = v;
                }
            }),
            TextTarget::StingerPrompt(s) => self.music_edit(|p| {
                if let Some(s) = p.stingers.iter_mut().find(|x| x.id == s) {
                    s.prompt = v;
                }
            }),
            TextTarget::Rename(sel) => self.music_rename(sel, &v),
        }
        let _ = cx;
    }

    fn music_new_id(&self, name: &str, taken: impl Fn(&MusicProject) -> Vec<String>) -> String {
        let t = self.music_ui.project.as_ref().map(taken).unwrap_or_default();
        music::unique_id(name, &t.iter().map(String::as_str).collect::<Vec<_>>())
    }

    /// Rename an item and every reference to it.
    fn music_rename(&mut self, sel: Sel, name: &str) {
        let new = music::slug(name);
        match sel.clone() {
            Sel::Cue(old) => {
                if self.music_ui.project.as_ref().is_some_and(|p| p.cue(&new).is_some()) {
                    return self.music_say(format!("there is already a cue called {new}"), WARN);
                }
                let (o, n) = (old.clone(), new.clone());
                self.music_edit(move |p| {
                    if let Some(c) = p.cue_mut(&o) {
                        c.id = n.clone();
                    }
                    for s in &mut p.states {
                        if s.cue == o {
                            s.cue = n.clone();
                        }
                    }
                    for t in &mut p.transitions {
                        if t.via_segment.as_deref() == Some(o.as_str()) {
                            t.via_segment = Some(n.clone());
                        }
                    }
                });
                if self.music_ui.cue.as_deref() == Some(old.as_str()) {
                    self.music_ui.cue = Some(new.clone());
                }
                self.music_ui.sel = Sel::Cue(new);
            }
            Sel::Layer(cue, old) => {
                let (c2, o, n) = (cue.clone(), old, new.clone());
                self.music_edit(move |p| {
                    if let Some(l) = p.cue_mut(&c2).and_then(|c| c.layers.iter_mut().find(|l| l.id == o)) {
                        l.id = n;
                    }
                });
                self.music_ui.sel = Sel::Layer(cue, new);
            }
            Sel::State(old) => {
                let (o, n) = (old, new.clone());
                self.music_edit(move |p| {
                    for s in &mut p.states {
                        if s.id == o {
                            s.id = n.clone();
                        }
                    }
                    if p.default_state == o {
                        p.default_state = n.clone();
                    }
                    for t in &mut p.transitions {
                        if t.from == o {
                            t.from = n.clone();
                        }
                        if t.to == o {
                            t.to = n.clone();
                        }
                    }
                });
                self.music_ui.sel = Sel::State(new);
            }
            Sel::Stinger(old) => {
                let (o, n) = (old, new.clone());
                self.music_edit(move |p| {
                    for s in &mut p.stingers {
                        if s.id == o {
                            s.id = n.clone();
                        }
                    }
                    for t in &mut p.transitions {
                        if t.via_stinger.as_deref() == Some(o.as_str()) {
                            t.via_stinger = Some(n.clone());
                        }
                    }
                });
                self.music_ui.sel = Sel::Stinger(new);
            }
            Sel::Parameter(old) => {
                let (o, n) = (old.clone(), new.clone());
                self.music_edit(move |p| {
                    for q in &mut p.parameters {
                        if q.id == o {
                            q.id = n.clone();
                        }
                    }
                    for c in &mut p.cues {
                        for l in &mut c.layers {
                            if l.param == o {
                                l.param = n.clone();
                            }
                        }
                    }
                });
                if let Some(v) = self.music_ui.params.remove(&old) {
                    self.music_ui.params.insert(new.clone(), v);
                }
                self.music_ui.sel = Sel::Parameter(new);
            }
            Sel::Project | Sel::Transition(_) => {}
        }
    }

    fn music_delete(&mut self, sel: Sel) {
        match sel {
            Sel::Cue(id) => {
                self.music_stop();
                let i2 = id.clone();
                self.music_edit(move |p| {
                    p.cues.retain(|c| c.id != i2);
                    for t in &mut p.transitions {
                        if t.via_segment.as_deref() == Some(i2.as_str()) {
                            t.via_segment = None;
                        }
                    }
                });
                if self.music_ui.cue.as_deref() == Some(id.as_str()) {
                    self.music_ui.cue = self.music_ui.project.as_ref().and_then(|p| p.cues.first().map(|c| c.id.clone()));
                }
            }
            Sel::Layer(cue, id) => {
                self.music_stop();
                self.music_edit(move |p| {
                    if let Some(c) = p.cue_mut(&cue) {
                        c.layers.retain(|l| l.id != id);
                    }
                });
            }
            Sel::State(id) => self.music_edit(move |p| {
                p.states.retain(|s| s.id != id);
                p.transitions.retain(|t| t.from != id && t.to != id);
                if p.default_state == id {
                    p.default_state = p.states.first().map(|s| s.id.clone()).unwrap_or_default();
                }
            }),
            Sel::Transition(i) => self.music_edit(move |p| {
                if i < p.transitions.len() {
                    p.transitions.remove(i);
                }
            }),
            Sel::Stinger(id) => self.music_edit(move |p| {
                p.stingers.retain(|s| s.id != id);
                for t in &mut p.transitions {
                    if t.via_stinger.as_deref() == Some(id.as_str()) {
                        t.via_stinger = None;
                    }
                }
            }),
            Sel::Parameter(id) => self.music_edit(move |p| {
                p.parameters.retain(|q| q.id != id);
                for c in &mut p.cues {
                    for l in &mut c.layers {
                        if l.param == id {
                            l.param = music::INTENSITY.into();
                        }
                    }
                }
            }),
            Sel::Project => {}
        }
        self.music_ui.sel = Sel::Project;
    }

    fn music_begin_text(&mut self, target: TextTarget, initial: &str, w: &mut gpui::Window, cx: &mut Context<Self>) {
        // Each form owns its input and its window. A delayed cancel or submit
        // from an earlier form must not close a new one, even for the same cue.
        let field = cx.new(|cx| {
            let mut input = TextInput::new(cx, "", false);
            input.text = initial.to_owned();
            input
        });
        cx.subscribe_in(&field, w, |s, field, event: &InputEvent, w, cx| {
            if s.tab != super::Tab::Music || !w.is_window_active()
                || !field.read(cx).focus_handle().is_focused(w) || field.read(cx).composition_pending()
            {
                return;
            }
            s.music_sync_session(cx);
            if field.entity_id() != s.music_ui.text.entity_id() {
                return;
            }
            match event {
                InputEvent::Submit(value) => s.music_close_text(Some(value.trim().to_owned()), w, cx),
                InputEvent::Cancel => s.music_close_text(None, w, cx),
                _ => {}
            }
        }).detach();
        self.music_ui.editing = Some(target);
        self.music_ui.text = field;
        w.focus(&self.music_ui.text.read(cx).focus_handle(), cx);
    }

    fn music_close_text(&mut self, value: Option<String>, w: &mut gpui::Window, cx: &mut Context<Self>) {
        let Some(target) = self.music_ui.editing.take() else { return };
        self.music_ui.text.update(cx, |input, _| { let _ = input.take(); });
        if let Some(value) = value {
            self.music_apply_text(target, value, cx);
        }
        // A focused handle may outlive its element. Without this handoff,
        // the next Tab targets a removed field and never reaches the mix.
        if self.tab == super::Tab::Music && w.is_window_active()
            && (!self.editor_visible() || self.editor_unobstructed())
        {
            let ui = &self.music_ui;
            let has_mix = ui.cue.as_deref().and_then(|id| ui.project.as_ref()?.cue(id)).is_some();
            w.focus(if has_mix { &ui.focus } else { &self.focus }, cx);
        }
        cx.notify();
    }

    // ------------------------------------------------------------------ waveforms

    fn music_forget_peaks(&mut self, rel: &str) {
        self.music_ui.waves.forget(rel);
    }

    // ------------------------------------------------------------------ preview

    pub(super) fn music_gains(&self) -> Vec<f32> {
        let (Some(p), Some(cue)) = (self.music_ui.project.as_ref(), self.music_ui.playing.as_ref().or(self.music_ui.cue.as_ref())) else { return vec![] };
        let Some(c) = p.cue(cue) else { return vec![] };
        let lanes: Vec<mix::LaneState> = c.layers.iter().map(|l| self.music_ui.lanes.get(&l.id).copied().unwrap_or_default()).collect();
        let params = mix::param_values(p, self.music_ui.intensity, &self.music_ui.params);
        mix::preview_gains(c, &params, &lanes, 1.0)
    }

    fn music_push_gains(&mut self) {
        let g = self.music_gains();
        if let Some(pl) = &self.music_ui.player {
            pl.set_gains(&g);
        }
    }

    pub(in crate::app) fn music_stop(&mut self) {
        self.music_ui.preview_request.cancel();
        self.music_ui.playback = None;
        if let Some(pl) = self.music_ui.player.as_mut() {
            pl.stop();
        }
        self.music_ui.playing = None;
    }

    pub(super) fn music_toggle_play(&mut self, cx: &mut Context<Self>) {
        if self.music_ui.playing.is_some() || self.music_ui.preview_request.active() {
            self.music_stop();
            return;
        }
        let (Some(root), Some(p), Some(cue)) = (self.music_root(), self.music_ui.project.clone(), self.music_ui.cue.clone()) else { return };
        let looped = p.cue(&cue).map(|c| c.looped).unwrap_or(true);
        let request = self.music_ui.preview_request.start();
        let c2 = cue.clone();
        let load = self.backend.rt.spawn_blocking(move || waveforms::load(&root, &p, &c2));
        cx.spawn(async move |this, cx| {
            let result = load.await.unwrap_or_else(|e| Err(anyhow::anyhow!("loading stems failed: {e}")));
            let _ = this.update(cx, |app, cx| {
                if !app.music_ui.preview_request.finish(&request) { return; }
                cx.notify();
                if app.tab != super::Tab::Music || app.palette_open || app.music_session().is_none()
                    || app.music_ui.cue.as_ref() != Some(&cue) {
                    return;
                }
                let (mixbuf, playback) = match result {
                    Ok(ready) => ready,
                    Err(e) => {
                        app.music_say(format!("preview unavailable: {e:#}"), WARN);
                        return;
                    }
                };
                if app.music_ui.player.is_none() {
                    match studio_media::player::MixPlayer::new() {
                        Ok(pl) => app.music_ui.player = Some(pl),
                        Err(e) => {
                            app.music_say(format!("preview unavailable: {e:#}"), WARN);
                            return;
                        }
                    }
                }
                let gains = app.music_gains();
                if let Some(pl) = app.music_ui.player.as_mut() {
                    if let Err(e) = pl.play(mixbuf, &gains, looped) {
                        app.music_say(format!("{e:#}"), ERR);
                        return;
                    }
                    app.music_ui.playing = Some(cue);
                    app.music_ui.playback = Some(playback);
                }
                app.music_ensure_ticker(cx);
            });
        }).detach();
    }

    fn music_position(&self) -> Option<f64> {
        let pl = self.music_ui.player.as_ref()?;
        self.music_ui.playing.as_ref()?;
        pl.is_playing().then(|| pl.position_s())
    }

    /// Redraw the playhead and poll the live status while the tab is open.
    fn music_ensure_ticker(&mut self, cx: &mut Context<Self>) {
        if self.music_ui.ticking {
            return;
        }
        self.music_ui.ticking = true;
        cx.spawn(async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            let alive = this
                .update(cx, |app, cx| {
                    app.music_sync_session(cx);
                    if app.tab != super::Tab::Music {
                        app.music_stop();
                        app.music_ui.ticking = false;
                        return false;
                    }
                    if app.music_ui.playing.is_some() && !app.music_ui.player.as_ref().is_some_and(|p| p.is_playing()) {
                        app.music_stop(); // one-shot cue ended
                    }
                    app.music_ensure_peaks(cx);
                    app.music_live_poll(false, cx);
                    // redraw only for the moving playhead; live results and jobs notify themselves
                    if app.music_ui.playing.is_some() {
                        cx.notify();
                    }
                    true
                })
                .unwrap_or(false);
            if !alive {
                break;
            }
        })
        .detach();
    }

    // ------------------------------------------------------------------ tools

    pub(super) fn music_analyze(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Some(p), Some(cue)) = (self.music_root(), self.music_ui.project.clone(), self.music_ui.cue.clone()) else { return };
        self.music_bg("analyzing stems…", async move { tokio::task::spawn_blocking(move || mb::analyze_cue(&root, &p, &cue)).await? }, cx, |app, a, _| {
            let n = a.notes.len();
            app.music_say(if n == 0 { format!("{} stem(s) analyzed — tempo, length and loops look right", a.stems.len()) } else { format!("{n} thing(s) to look at below — each has a fix button") }, if n == 0 { OK } else { WARN });
            app.music_ui.analysis = Some(a);
        });
    }

    pub(super) fn music_apply_fix(&mut self, cue: String, layer: Option<String>, fix: studio_media::music::Fix, cx: &mut Context<Self>) {
        use studio_media::music::Fix;
        match fix {
            Fix::UseTempo { bpm } => {
                self.music_edit(|p| {
                    if let Some(c) = p.cue_mut(&cue) {
                        c.bpm = (bpm * 10.0).round() / 10.0;
                    }
                });
                self.music_say(format!("tempo set to {} BPM", music::fmt_num(bpm)), OK);
                self.music_ui.analysis = None;
            }
            Fix::UseBars { bars } => {
                self.music_edit(|p| {
                    if let Some(c) = p.cue_mut(&cue) {
                        c.bars = bars;
                    }
                });
                self.music_say(format!("cue length set to {bars} bars"), OK);
                self.music_ui.analysis = None;
            }
            Fix::FitLength { .. } | Fix::Declick => {
                let (Some(root), Some(p), Some(layer)) = (self.music_root(), self.music_ui.project.clone(), layer) else { return };
                let (c2, l2) = (cue.clone(), layer.clone());
                let old = p.cue(&cue).and_then(|c| c.layers.iter().find(|l| l.id == layer)).map(|l| l.file.clone()).unwrap_or_default();
                self.music_stop();
                self.music_bg("fixing stem…", async move { tokio::task::spawn_blocking(move || mb::fix_layer(&root, &p, &c2, &l2, &fix)).await? }, cx, move |app, out: String, cx| {
                    app.music_forget_peaks(&old);
                    app.music_forget_peaks(&out);
                    if out != old {
                        let o2 = out.clone();
                        app.music_edit(|p| {
                            if let Some(l) = p.cue_mut(&cue).and_then(|c| c.layers.iter_mut().find(|l| l.id == layer)) {
                                l.file = o2;
                            }
                        });
                    }
                    app.music_say(format!("fixed {out}"), OK);
                    app.music_analyze(cx);
                });
            }
        }
    }

    fn music_key(&mut self) -> Option<String> {
        match self.backend.vault.get(studio_media::audiogen::KEY_ENV) {
            Ok(Some(k)) => Some(k.expose().to_owned()),
            _ => {
                self.music_say("save ELEVENLABS_API_KEY in Toolchain → API keys to generate music (or Import files you already have)", WARN);
                None
            }
        }
    }

    pub(super) fn music_generate_layers(&mut self, cue: String, layers: Vec<String>, cx: &mut Context<Self>) {
        let (Some(root), Some(p)) = (self.music_root(), self.music_ui.project.clone()) else { return };
        let Some(key) = self.music_key() else { return };
        self.music_stop();
        let label = if layers.len() == 1 { format!("generating {}… (about a minute)", layers[0]) } else { format!("generating {} layers… (about a minute each)", layers.len()) };
        let c2 = cue.clone();
        self.music_bg(&label, async move {
            tokio::task::spawn_blocking(move || {
                let mut out = vec![];
                for l in &layers {
                    let extra = p.cue(&c2).and_then(|c| c.layers.iter().find(|x| &x.id == l)).map(|x| x.prompt.clone()).unwrap_or_default();
                    out.push((l.clone(), mb::generate_layer(&root, &p, &c2, l, &extra, &key)));
                }
                Ok(out)
            })
            .await?
        }, cx, move |app, results, cx| {
            let mut ok = 0;
            let mut errs = vec![];
            for (layer, r) in results {
                match r {
                    Ok(path) => {
                        ok += 1;
                        app.music_forget_peaks(&path);
                        let (c3, l3) = (cue.clone(), layer.clone());
                        app.music_edit(move |p| {
                            if let Some(l) = p.cue_mut(&c3).and_then(|c| c.layers.iter_mut().find(|l| l.id == l3)) {
                                l.file = path;
                            }
                        });
                    }
                    Err(e) => errs.push(format!("{layer}: {e:#}")),
                }
            }
            if errs.is_empty() {
                app.music_say(format!("generated {ok} layer(s) — press Play to hear them, Analyze to check they line up"), OK);
            } else {
                app.music_say(format!("generated {ok}; failed: {}", errs.join(" · ")), ERR);
            }
            app.backend.log(Level::Info, "music", format!("generated {ok} stem(s) with ElevenLabs"));
            app.music_ensure_peaks(cx);
        });
    }

    pub(super) fn music_generate_stinger(&mut self, id: String, cx: &mut Context<Self>) {
        let (Some(root), Some(p)) = (self.music_root(), self.music_ui.project.clone()) else { return };
        let Some(key) = self.music_key() else { return };
        let i2 = id.clone();
        self.music_bg("generating stinger…", async move {
            tokio::task::spawn_blocking(move || {
                let extra = p.stinger(&i2).map(|s| s.prompt.clone()).unwrap_or_default();
                mb::generate_stinger(&root, &p, &i2, &extra, &key)
            })
            .await?
        }, cx, move |app, path, _| {
            app.music_forget_peaks(&path);
            let p2 = path.clone();
            app.music_edit(move |p| {
                if let Some(s) = p.stingers.iter_mut().find(|s| s.id == id) {
                    s.file = p2;
                }
            });
            app.music_say(format!("stinger saved to {path}"), OK);
        });
    }

    pub(super) fn music_import(&mut self, files: Vec<std::path::PathBuf>, cx: &mut Context<Self>) {
        let (Some(root), Some(mut p), Some(cue)) = (self.music_root(), self.music_ui.project.clone(), self.music_ui.cue.clone()) else {
            self.music_say("pick (or add) a cue first, then import its stems", WARN);
            return;
        };
        self.music_bg("importing…", async move {
            tokio::task::spawn_blocking(move || {
                let added = mb::import_files(&root, &mut p, &cue, &files)?;
                Ok((p, added))
            })
            .await?
        }, cx, |app, (p, added), cx| {
            let n = added.len();
            app.music_edit(move |old| *old = p);
            app.music_say(format!("imported {n} file(s) as layers — set each layer's intensity range in the inspector, then Analyze"), OK);
            app.music_ensure_peaks(cx);
        });
    }

    pub(super) fn music_pick_files(&mut self, cx: &mut Context<Self>) {
        let revision = self.music_ui.revision.receipt();
        let cue = self.music_ui.cue.clone();
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Import stems (WAV / OGG / MP3 / FLAC)".into()) });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let _ = this.update(cx, |app, cx| {
                    if !app.music_ui.revision.accepts(&revision) || app.music_ui.cue != cue || app.tab != super::Tab::Music { return; }
                    app.music_import(paths, cx);
                    cx.notify();
                });
            }
        })
        .detach();
    }

    pub(super) fn music_master(&mut self, cx: &mut Context<Self>) {
        let (Some(root), Some(p), Some(cue)) = (self.music_root(), self.music_ui.project.clone(), self.music_ui.cue.clone()) else { return };
        self.music_stop();
        let files: Vec<String> = p.cue(&cue).map(|c| c.layers.iter().map(|l| l.file.clone()).collect()).unwrap_or_default();
        self.music_bg("mastering…", async move { tokio::task::spawn_blocking(move || mb::master_cue(&root, &p, &cue)).await? }, cx, move |app, lines, cx| {
            for f in &files {
                app.music_forget_peaks(f);
            }
            app.music_say(format!("mastered: {}", lines.join(" · ")), OK);
            app.music_ensure_peaks(cx);
        });
    }

    pub(super) fn music_relink(&mut self) {
        let Some(root) = self.music_root() else { return };
        let Some(mut p) = self.music_ui.project.clone() else { return };
        let changes = music::relink(&root, &mut p);
        if changes.is_empty() {
            self.music_say("nothing to relink — every file is where the project expects it (or wasn't found under Assets/)", MUTED);
        } else {
            let n = changes.len();
            self.music_edit(move |old| *old = p);
            self.music_say(format!("relinked {n} file(s)"), OK);
        }
    }

    pub(super) fn music_build(&mut self, force: bool, cx: &mut Context<Self>) {
        let (Some(s), Some(p)) = (self.music_session(), self.music_ui.project.clone()) else { return };
        let name = p.name.clone();
        self.music_bg("building into Unity…", async move { s.music_build(&name, force).await }, cx, |app, r, _| {
            if r["needsForce"].as_bool() == Some(true) {
                let edited: Vec<String> = r["edited"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_owned)).collect();
                app.music_ui.confirm = Some(Confirm::ForceBuild(edited));
                return;
            }
            let n = ["created", "updated"].iter().map(|k| r[*k].as_array().map(Vec::len).unwrap_or(0)).sum::<usize>();
            let missing = r["missingClips"].as_array().map(Vec::len).unwrap_or(0);
            let msg = format!(
                "built {n} asset(s) → {}{} · next: add a MusicDirector to your first scene, assign the set, and Copy gameplay hooks",
                r["set"].as_str().unwrap_or(""),
                if missing > 0 { format!(" · {missing} clip(s) missing (import them in Unity first)") } else { String::new() }
            );
            app.music_say(msg, if missing > 0 { WARN } else { OK });
        });
    }

    pub(super) fn music_copy_hooks(&mut self, cx: &mut Context<Self>) {
        if let Some(p) = &self.music_ui.project {
            cx.write_to_clipboard(gpui::ClipboardItem::new_string(music::hooks::snippet(p)));
            self.music_say("gameplay hooks copied — paste them into your game code (SetState, SetIntensity, TriggerStinger, OnBeat…)", OK);
        }
    }

    // ------------------------------------------------------------------ live

    fn music_live_poll(&mut self, force: bool, cx: &mut Context<Self>) {
        let ui = &self.music_ui;
        let every = if ui.live.as_ref().is_some_and(|l| l.playing) { 250 } else { 2000 };
        if ui.live_in_flight || (!force && ui.live_last.is_some_and(|t| t.elapsed() < Duration::from_millis(every))) {
            return;
        }
        let Some(s) = self.music_session() else { return };
        let owner = Arc::downgrade(&s);
        self.music_ui.live_in_flight = true;
        self.music_ui.live_last = Some(Instant::now());
        let handle = self.backend.rt.spawn(async move { s.music_live("status", serde_json::json!({})).await });
        cx.spawn(async move |this, cx| {
            let r = handle.await.unwrap_or_else(|e| Err(anyhow::anyhow!("{e}")));
            let _ = this.update(cx, |app, cx| {
                if !app.music_session().is_some_and(|s| owner.ptr_eq(&Arc::downgrade(&s))) { return; }
                app.music_ui.live_in_flight = false;
                match r {
                    Ok(st) => {
                        app.music_ui.live = Some(st);
                        app.music_ui.live_error = None;
                    }
                    Err(e) => {
                        app.music_ui.live = None;
                        app.music_ui.live_error = Some(format!("{e:#}"));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn music_live_send(&mut self, action: &'static str, args: serde_json::Value, cx: &mut Context<Self>) {
        let Some(s) = self.music_session() else { return };
        self.music_bg("", async move { s.music_live(action, args).await }, cx, |app, st, _| {
            app.music_ui.live = Some(st);
        });
    }
}

impl StudioApp {
    pub(super) fn music_tab(&mut self, cx: &mut Context<Self>) -> impl IntoElement {
        self.music_sync_session(cx);
        self.music_ensure_ticker(cx);
        let projects = self.music_projects();
        self.music_ensure_peaks(cx);
        self.music_view(projects, cx)
    }
}
