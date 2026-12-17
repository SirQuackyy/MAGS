//! A single-cue or camera edit session. The preview is rebuilt through the real
//! cutscene planner. Saving changes only the local script, never Unity.
mod align;
mod camera;
#[cfg(debug_assertions)]
pub(super) mod check;
mod cue_read;
pub(in crate::app::cutscenes) mod source;
pub(super) fn script_bytes(root: &Path, rel: &str) -> Option<Arc<str>> {
    source::read(root, rel).ok()
}
#[cfg(test)]
mod tests;
use super::*;
use anyhow::{ensure, Context as _, Result};
use source::{Key, Source, STALE};
use tracks::Lane;

pub(super) struct Draft {
    edit: Edit,
    stale: bool,
}

enum Edit {
    Timing(Timing),
    Camera(camera::Session),
}

#[derive(Clone, Default)]
struct TimingFrame {
    part: cue_read::Part,
    delta: [i32; 2],
    // Each aligned boundary keeps an exact origin for subsequent ±1f edits.
    // This is separate from the unchanged Unity receipt used at save time.
    anchor: [Option<f64>; 2],
    imported: Option<Arc<cutscene::CueValues>>,
}

struct Timing {
    source: Source,
    frame: TimingFrame,
    length: bool,
    aligning: bool,
    undo: Vec<TimingFrame>,
    redo: Vec<TimingFrame>,
    review: Option<Arc<cutscene::CueValues>>,
    choices: Option<cue_read::Choices>,
    pair: Option<cue_read::Pair>,
    revision: Arc<()>,
    read_watch: Option<camera::readback::Watch>,
}

impl Draft {
    fn base(&self) -> &str {
        match &self.edit {
            Edit::Timing(d) => &d.source.base,
            Edit::Camera(d) => &d.base,
        }
    }

    fn timing(&self) -> Option<&Timing> {
        match &self.edit {
            Edit::Timing(d) => Some(d),
            Edit::Camera(_) => None,
        }
    }

    fn camera(&self) -> Option<&camera::Session> {
        match &self.edit {
            Edit::Camera(d) => Some(d),
            Edit::Timing(_) => None,
        }
    }
}

#[derive(Clone, Copy)]
enum Act {
    Edit,
    Camera,
    ReadUnity(bool),
    CuePart(cue_read::Part),
    CueSide(cue_read::Side),
    Align(Option<bool>),
    CameraChannel(Option<usize>),
    CameraKeys(camera::readback::KeyPick),
    CameraInspect(usize),
    Key(camera::Action),
    Mode,
    Command(Command),
}

impl Transport {
    // Periodic script discovery must never install a new revision over a
    // working draft. Compare bytes, including changes ignored by the planner.
    pub(super) fn editing(&mut self, root: &Path) -> bool {
        let (Some(d), Some((owner, rel, _))) = (&mut self.draft, &self.source) else {
            return false;
        };
        if root.canonicalize().ok().as_ref() != Some(owner) {
            return false;
        }
        if source::read(owner, rel).ok().as_deref() != Some(d.base()) {
            d.stale = true;
            self.cancel_key_drag("source-changed");
            self.captions = captions::State::default();
            self.notice = Some(STALE.into());
        }
        true
    }

    pub(super) fn remember(&mut self) {
        self.saved = self
            .source
            .as_ref()
            .and_then(|(root, rel, _)| source::read(root, rel).ok());
    }

    fn editable_source(&self, editor: Option<&str>) -> Result<Arc<str>> {
        ensure!(
            self.draft.is_none() && !self.mix.open,
            "Finish the current preview first."
        );
        let (root, rel, _) = self.source.as_ref().context(STALE)?;
        let saved = self
            .saved
            .clone()
            .context("Open this script in the text editor.")?;
        ensure!(
            editor.is_none_or(|text| text == saved.as_ref()),
            "Save or reload your script edits first."
        );
        ensure!(source::read(root, rel)? == saved, STALE);
        Ok(saved)
    }

    fn arm(&mut self, editor: Option<&str>) -> Result<()> {
        let saved = self.editable_source(editor)?;
        let (_, _, p) = self.source.as_ref().context(STALE)?;
        let source = Source::open(
            saved,
            p,
            self.selected_event().context("Select a cue first.")?,
        )?;
        self.start_draft(Edit::Timing(Timing {
            source,
            frame: TimingFrame::default(),
            review: None,
            choices: None,
            pair: None,
            revision: Arc::new(()),
            read_watch: None,
            length: false,
            aligning: false,
            undo: vec![],
            redo: vec![],
        }));
        Ok(())
    }

    fn start_draft(&mut self, edit: Edit) {
        self.started = None;
        self.dragging = false;
        self.draft = Some(Draft { edit, stale: false });
        self.notice = None;
    }

    fn cancel_draft(&mut self) {
        if let Some(d) = self.draft.take() {
            match d.edit {
                Edit::Timing(d) => {
                    if let Ok((_, plan)) = d.source.render([0; 2]) {
                        let _ = self.project(plan, &d.source.key);
                    }
                }
                Edit::Camera(c) => {
                    if let Some((_, _, plan)) = &mut self.source {
                        *plan = c.original;
                    }
                }
            }
            self.notice = None;
        }
    }

    fn project(&mut self, plan: CutscenePlan, key: &Key) -> Result<()> {
        let tracks = Tracks::from_plan(&plan);
        let selected = key.select(&plan, &tracks)?;
        self.source.as_mut().context(STALE)?.2 = Arc::new(plan);
        self.tracks = Arc::new(tracks);
        self.select(selected);
        Ok(())
    }

    fn adjust(&mut self, cmd: Command) -> Result<()> {
        let d = self.draft.as_mut().context("No active cue.")?;
        ensure!(!d.stale, STALE);
        let Edit::Timing(d) = &d.edit else {
            return self.adjust_camera(camera::Action::Command(cmd));
        };
        let mut frame = d.frame.clone();
        match cmd {
            Command::Branch(right) => frame.delta[d.length as usize] += if right { 1 } else { -1 },
            Command::Undo => {
                if let Some(v) = d.undo.last() {
                    frame = v.clone();
                } else {
                    return Ok(());
                }
            }
            Command::Redo => {
                if let Some(v) = d.redo.last() {
                    frame = v.clone();
                } else {
                    return Ok(());
                }
            }
            _ => return Ok(()),
        }
        self.install_timing(frame, Some(cmd))
    }

    fn install_timing(&mut self, frame: TimingFrame, cmd: Option<Command>) -> Result<()> {
        self.install_at(frame, cmd, None)
    }

    fn install_at(
        &mut self,
        frame: TimingFrame,
        cmd: Option<Command>,
        target: Option<f64>,
    ) -> Result<()> {
        let d = self.draft.as_ref().and_then(Draft::timing).context(STALE)?;
        let (_, plan) = d.render(&frame)?;
        if let Some(target) = target {
            let tracks = Tracks::from_plan(&plan);
            let event = tracks.events[d.source.key.select(&plan, &tracks)?];
            let until = if d.length {
                plan.animations
                    .get(event.index)
                    .and_then(|a| a.duration)
                    .context(STALE)?
            } else {
                0.
            };
            ensure!(
                (event.time + until - target).abs() < 1e-9,
                "This edit cannot align with the selected key on the Timeline."
            );
        }
        let key = d.source.key.clone();
        self.project(plan, &key)?;
        let Edit::Timing(d) = &mut self.draft.as_mut().unwrap().edit else {
            unreachable!()
        };
        match cmd {
            Some(Command::Undo) => {
                d.undo.pop();
                d.redo.push(d.frame.clone());
            }
            Some(Command::Redo) => {
                d.redo.pop();
                d.undo.push(d.frame.clone());
            }
            _ => {
                d.undo.push(d.frame.clone());
                d.redo.clear();
                if d.undo.len() > 256 {
                    d.undo.remove(0);
                }
            }
        }
        d.frame = frame;
        // Undo of a first trim restores the source-driven clip. It has no
        // editable duration token until the imported trim is redone.
        if d.times().1.is_none() {
            d.length = false;
        }
        d.revision = Arc::new(());
        d.review = None;
        d.choices = None;
        d.pair = None;
        self.notice = None;
        Ok(())
    }

    fn commit(&mut self, owner: &Path, editor: Option<&str>) -> Result<()> {
        self.commit_checked(owner, editor, None)
    }

    fn commit_checked(
        &mut self,
        owner: &Path,
        editor: Option<&str>,
        proof: Option<&cutscene::CameraValues>,
    ) -> Result<()> {
        self.commit_reviewed(owner, editor, proof, None)
    }

    fn commit_reviewed(
        &mut self,
        owner: &Path,
        editor: Option<&str>,
        proof: Option<&cutscene::CameraValues>,
        cue: Option<&cutscene::CueValues>,
    ) -> Result<()> {
        let (root, rel, p) = self.source.as_ref().context(STALE)?;
        ensure!(owner.canonicalize()? == *root, STALE);
        let d = self.draft.as_ref().context(STALE)?;
        ensure!(!d.stale, STALE);
        ensure!(
            editor.is_none_or(|text| text == d.base()),
            "The script editor has unsaved changes."
        );
        let (text, plan) = match &d.edit {
            Edit::Timing(d) => {
                ensure!(
                    d.review.is_none() && d.frame.imported.as_deref() == cue,
                    "Recheck the saved Unity cue before saving."
                );
                ensure!(d.modified(), "No timing changes to save.");
                let (text, plan) = d.render(&d.frame)?;
                ensure!(text != d.source.base.as_ref(), "No timing changes to save.");
                (text, plan)
            }
            Edit::Camera(c) => {
                ensure!(
                    c.imported() == proof,
                    "Recheck the saved Unity source before saving."
                );
                c.changes()?
            }
        };
        ensure!(plan == **p, STALE);
        #[cfg(debug_assertions)]
        if std::env::var("MAGS_CHECK_INPUT").as_deref() == Ok("story-camera-read") {
            Self::verify_camera_lab_save(root, rel, d.base(), &text, proof, cue)?;
        }
        source::save(root, rel, d.base(), &text)?;
        self.draft = None;
        self.saved = Some(text.into());
        self.key_lane = Default::default();
        self.notice = Some("Saved to script · Unity unchanged".into());
        Ok(())
    }

    pub(super) fn target(&self, _slot: usize) -> impl IntoElement {
        #[cfg(debug_assertions)]
        let cell = self.targets[_slot].clone();
        gpui::canvas(
            |_, _, _| {},
            move |_bounds, _, _, _| {
                #[cfg(debug_assertions)]
                cell.set(Some(_bounds));
            },
        )
        .absolute()
        .top_0()
        .left_0()
        .size_full()
    }

    pub(super) fn edit_cue(&self, row: Div, cx: &mut Context<StudioApp>) -> Div {
        if self.selected_event().is_none_or(|m| m.lane == Lane::Camera) {
            return row;
        }
        row.child(
            button("story-trim", "Edit cue", ACCENT)
                .relative()
                .child(self.target(0))
                .on_click(cx.listener(|s, _, w, cx| {
                    w.focus(&s.focus, cx);
                    s.cue_action(Act::Edit, cx)
                })),
        )
    }

    pub(super) fn trim_controls(&self, cx: &mut Context<StudioApp>) -> Div {
        let draft = self.draft.as_ref().unwrap();
        let d = draft.timing().unwrap();
        let (orig, old_length) = d.source.times([0; 2]);
        let (time, length) = d.display_times();
        let m = self.selected_event().unwrap();
        let p = &self.source.as_ref().unwrap().2;
        let (kind, colour) = m.style();
        let title = m.title(p);
        let text = if let (true, Some(length)) = (d.length, length) {
            if let Some(original) = old_length {
                format!("Length    {original:.3} → {length:.3} s")
            } else {
                format!("Length    Source → {length:.3} s")
            }
        } else if let (None, Some(n)) = (old_length, length) {
            format!("In shot   {time:.3} s   ·   Length   {n:.3} s")
        } else {
            format!("In shot    {orig:.3} → {time:.3} s")
        };
        let linked = matches!(m.lane, Lane::Voice | Lane::Dialogue)
            && p.audio.iter().any(|a| {
                a.time == m.time && (a.line == title || format!("Line.{}", a.line) == title)
            });
        let mut header = div()
            .flex()
            .items_center()
            .gap_2()
            .text_xs()
            .text_color(rgb(TEXT))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_color(rgb(colour))
                    .child(format!(
                        "{} · {}",
                        if linked { "Line + voice" } else { kind },
                        title
                    )),
            )
            .child(text);
        if let Some(review) = &d.review {
            return self.cue_review(header, d, review, draft.stale, cx);
        }
        if length.is_some() {
            let ticket = d.revision.clone();
            header = header.child(
                button(
                    "trim-mode",
                    if d.length {
                        "Edit start"
                    } else {
                        "Edit length"
                    },
                    ACCENT,
                )
                .relative()
                .child(self.target(1))
                .on_click(cx.listener(move |s, _, w, cx| {
                    s.timeline_read_click(&ticket, Act::Mode, w, cx);
                })),
            );
        }
        let mut actions = div().flex().items_center().gap_1().flex_wrap();
        for (slot, (name, cmd, enabled)) in [
            (
                format!("{}  −1f", key(Command::Branch(false))),
                Command::Branch(false),
                !draft.stale,
            ),
            (
                format!("+1f  {}", key(Command::Branch(true))),
                Command::Branch(true),
                !draft.stale,
            ),
            (
                "Undo".into(),
                Command::Undo,
                !draft.stale && !d.undo.is_empty(),
            ),
            (
                "Redo".into(),
                Command::Redo,
                !draft.stale && !d.redo.is_empty(),
            ),
            ("Cancel".into(), Command::Cancel, true),
            (
                if d.frame.imported.is_some() {
                    "Recheck & save"
                } else {
                    "Save timing"
                }
                .into(),
                Command::Save,
                !draft.stale && d.modified(),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            let ticket = d.revision.clone();
            actions = actions.child(
                button(
                    SharedString::from(format!("trim-action-{slot}")),
                    name,
                    if cmd == Command::Save { OK } else { MUTED },
                )
                .relative()
                .child(self.target(slot + 2))
                .when(enabled, |b| {
                    b.on_click(cx.listener(move |s, _, w, cx| {
                        s.timeline_read_click(&ticket, Act::Command(cmd), w, cx);
                    }))
                })
                .when(!enabled, |b| b.opacity(0.45).cursor_default()),
            );
        }
        if !d.modified() && !draft.stale {
            let ticket = d.revision.clone();
            actions = actions.child(
                button("trim-read", "Read Unity timing", LILAC)
                    .relative()
                    .child(self.target(26))
                    .on_click(cx.listener(move |s, _, w, cx| {
                        s.timeline_read_click(&ticket, Act::ReadUnity(false), w, cx);
                    })),
            );
        }
        self.alignment_controls(header, actions, d, draft.stale, cx)
    }
}

impl StudioApp {
    pub(in crate::app) fn storyboard_trim_armed(&self) -> bool {
        self.cutscene_ui.transport.draft.is_some()
    }
    pub(in crate::app) fn storyboard_trim_command(&mut self, cmd: Command, cx: &mut Context<Self>) {
        self.cue_action(Act::Command(cmd), cx);
    }

    #[cfg(debug_assertions)]
    pub(in crate::app::cutscenes) fn try_animator_camera(&mut self, cx: &mut Context<Self>) {
        self.cue_action(Act::Camera, cx);
    }

    fn cue_action(&mut self, action: Act, cx: &mut Context<Self>) {
        self.cue_checked(action, None, None, cx);
    }

    fn cue_checked(
        &mut self,
        action: Act,
        proof: Option<&cutscene::CameraValues>,
        cue: Option<&cutscene::CueValues>,
        cx: &mut Context<Self>,
    ) {
        if self.tab != crate::app::Tab::Cutscenes || self.palette_open {
            return;
        }
        if self.pending_animator(cx) {
            return;
        }
        let root = self.output_root();
        if !self.cutscene_ui.same_engine(self.backend.studio().as_ref()) {
            return;
        }
        let ui = &mut self.cutscene_ui;
        if ui.loaded_root != root || ui.busy.is_some() {
            return;
        }
        if ui.transport.cancel_key_drag("command") {
            // Escape, Undo, Save and other commands cancel only the gesture.
            cx.notify();
            return;
        }
        if proof.is_none() && cue.is_none() && self.route_timeline_read(action, cx) {
            return;
        }
        let ui = &mut self.cutscene_ui;
        let t = &mut ui.transport;
        // While the numeric form is open only its own controls may change the
        // key. A menu action or a late key event cannot save or discard the shot.
        if t.exact_open() {
            if matches!(action, Act::Command(Command::Cancel)) && !t.exact_composing(cx) {
                t.close_exact();
                cx.notify();
            }
            return;
        }
        let editor = ui.editor.as_ref().map(|e| e.field.read(cx).text.as_str());
        let mut reload = false;
        let result = match action {
            Act::Edit => t.arm(editor),
            Act::Camera => t.arm_camera(editor),
            Act::ReadUnity(_)
            | Act::CuePart(_)
            | Act::CueSide(_)
            | Act::CameraChannel(_)
            | Act::CameraKeys(_)
            | Act::CameraInspect(_) => return,
            Act::Key(action) => t.adjust_camera(action),
            Act::Align(direction) => t.align_cue(direction),
            Act::Mode => {
                if let Some(Draft {
                    edit: Edit::Timing(d),
                    stale: false,
                }) = &mut t.draft
                {
                    if d.times().1.is_some() {
                        d.length = !d.length;
                        d.revision = Arc::new(());
                        t.notice = None;
                    }
                }
                Ok(())
            }
            Act::Command(Command::Cancel) => {
                reload = t.draft.is_some();
                t.cancel_draft();
                Ok(())
            }
            Act::Command(Command::Save) => {
                let Some(owner) = root else {
                    return;
                };
                // A disconnected UI lab is read-only unless its dedicated
                // disposable replay explicitly opted into script saving.
                let allowed = self.backend.studio().is_some_and(|s| s.paths.root == owner)
                    || (cfg!(debug_assertions)
                        && owner.join(".mags-disposable").is_file()
                        && owner.join(".mags-trim-test").is_file()
                        && std::env::var_os("MAGS_CUE_ALIGN").is_none()
                        && std::env::var("MAGS_CAMERA_CUES").as_deref() != Ok("shortcuts")
                        && std::env::var_os("MAGS_SHOT_REPLAY").is_none()
                        && !owner.join("ProjectSettings").exists());
                if allowed {
                    let result = if let Some(cue) = cue {
                        t.commit_reviewed(&owner, editor, None, Some(cue))
                    } else if let Some(proof) = proof {
                        t.commit_checked(&owner, editor, Some(proof))
                    } else {
                        t.commit(&owner, editor)
                    };
                    reload = result.is_ok();
                    result
                } else {
                    Err(anyhow::anyhow!(
                        "Preview only · Open a project to save the script."
                    ))
                }
            }
            Act::Command(cmd) => t.adjust(cmd),
        };
        if let Err(e) = result {
            if e.to_string() == STALE {
                if let Some(d) = &mut t.draft {
                    d.stale = true;
                }
            }
            t.notice = Some(e.to_string());
        }
        if reload {
            // If the field received a late edit while trimming, let the
            // revision transition retain it instead of discarding it.
            if ui.editor.as_ref().is_some_and(|ed| !ed.dirty(cx)) {
                ui.editor = None;
            }
            self.refresh_cutscenes(true, cx);
        }
        cx.notify();
    }
}
