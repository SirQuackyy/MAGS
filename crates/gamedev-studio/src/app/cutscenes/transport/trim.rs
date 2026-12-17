//! A single-cue or camera edit session. The preview is rebuilt through the real
//! cutscene planner. Saving changes only the local script, never Unity.
mod camera;
#[cfg(debug_assertions)]
mod check;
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

struct Timing {
    source: Source,
    delta: [i32; 2],
    length: bool,
    undo: Vec<[i32; 2]>,
    redo: Vec<[i32; 2]>,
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
            delta: [0; 2],
            length: false,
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
        let mut delta = d.delta;
        match cmd {
            Command::Branch(right) => delta[d.length as usize] += if right { 1 } else { -1 },
            Command::Undo => {
                if let Some(v) = d.undo.last() {
                    delta = *v;
                } else {
                    return Ok(());
                }
            }
            Command::Redo => {
                if let Some(v) = d.redo.last() {
                    delta = *v;
                } else {
                    return Ok(());
                }
            }
            _ => return Ok(()),
        }
        let (_, plan) = d.source.render(delta)?;
        let key = d.source.key.clone();
        self.project(plan, &key)?;
        let Edit::Timing(d) = &mut self.draft.as_mut().unwrap().edit else {
            unreachable!()
        };
        match cmd {
            Command::Undo => {
                d.undo.pop();
                d.redo.push(d.delta);
            }
            Command::Redo => {
                d.redo.pop();
                d.undo.push(d.delta);
            }
            _ => {
                d.undo.push(d.delta);
                d.redo.clear();
                if d.undo.len() > 256 {
                    d.undo.remove(0);
                }
            }
        }
        d.delta = delta;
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
                ensure!(d.delta != [0; 2], "No timing changes to save.");
                d.source.render(d.delta)?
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
            Self::verify_camera_lab_save(root, rel, d.base(), &text, proof)?;
        }
        source::save(root, rel, d.base(), &text)?;
        self.draft = None;
        self.saved = Some(text.into());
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
        let (time, length) = d.source.times(d.delta);
        let m = self.selected_event().unwrap();
        let p = &self.source.as_ref().unwrap().2;
        let (kind, colour) = m.style();
        let title = m.title(p);
        let text = if d.length {
            format!(
                "Length    {:.3} → {:.3} s",
                old_length.unwrap(),
                length.unwrap()
            )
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
        if length.is_some() {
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
                .on_click(cx.listener(|s, _, w, cx| {
                    w.focus(&s.focus, cx);
                    s.cue_action(Act::Mode, cx);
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
                "Save timing".into(),
                Command::Save,
                !draft.stale && d.delta != [0; 2],
            ),
        ]
        .into_iter()
        .enumerate()
        {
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
                        if s.cutscene_ui
                            .transport
                            .draft
                            .as_ref()
                            .and_then(Draft::timing)
                            .is_none()
                        {
                            return;
                        }
                        w.focus(&s.focus, cx);
                        s.cue_action(Act::Command(cmd), cx);
                    }))
                })
                .when(!enabled, |b| b.opacity(0.45).cursor_default()),
            );
        }
        div().flex().flex_col().gap_1().child(header).child(actions)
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
        self.cue_checked(action, None, cx);
    }

    fn cue_checked(
        &mut self,
        action: Act,
        proof: Option<&cutscene::CameraValues>,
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
        if proof.is_none() && self.route_camera_read(action, cx) {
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
            Act::ReadUnity(_) => return,
            Act::Key(action) => t.adjust_camera(action),
            Act::Mode => {
                if let Some(Draft {
                    edit: Edit::Timing(d),
                    stale: false,
                }) = &mut t.draft
                {
                    if d.source.times(d.delta).1.is_some() {
                        d.length = !d.length;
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
                        && !owner.join("ProjectSettings").exists());
                if allowed {
                    let result = if let Some(proof) = proof {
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
