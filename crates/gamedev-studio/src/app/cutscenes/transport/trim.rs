//! A single-cue edit session. The preview is rebuilt through the real
//! cutscene planner. Saving changes only the local script, never Unity.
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
    source: Source,
    delta: [i32; 2],
    length: bool,
    undo: Vec<[i32; 2]>,
    redo: Vec<[i32; 2]>,
    stale: bool,
}

#[derive(Clone, Copy)]
enum Act {
    Edit,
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
        if source::read(owner, rel).ok().as_deref() != Some(d.source.base.as_ref()) {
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

    fn arm(&mut self, editor: Option<&str>) -> Result<()> {
        ensure!(self.draft.is_none(), "Finish the open draft first.");
        let (root, rel, p) = self.source.as_ref().context(STALE)?;
        let saved = self
            .saved
            .clone()
            .context("Open this script in the text editor.")?;
        ensure!(
            editor.is_none_or(|text| text == saved.as_ref()),
            "Save or reload your script edits first."
        );
        ensure!(source::read(root, rel)? == saved, STALE);
        let source = Source::open(
            saved,
            p,
            self.selected_event().context("Select a cue first.")?,
        )?;
        self.started = None;
        self.dragging = false;
        self.draft = Some(Draft {
            source,
            delta: [0; 2],
            length: false,
            undo: vec![],
            redo: vec![],
            stale: false,
        });
        self.notice = None;
        Ok(())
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
        let d = self.draft.as_mut().unwrap();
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
        let (root, rel, p) = self.source.as_ref().context(STALE)?;
        ensure!(owner.canonicalize()? == *root, STALE);
        let d = self.draft.as_ref().context(STALE)?;
        ensure!(!d.stale, STALE);
        ensure!(d.delta != [0; 2], "No timing changes to save.");
        ensure!(
            editor.is_none_or(|text| text == d.source.base.as_ref()),
            "The script editor has unsaved changes."
        );
        let (text, plan) = d.source.render(d.delta)?;
        ensure!(plan == **p, STALE);
        source::save(root, rel, &d.source.base, &text)?;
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
        let d = self.draft.as_ref().unwrap();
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
                !d.stale,
            ),
            (
                format!("+1f  {}", key(Command::Branch(true))),
                Command::Branch(true),
                !d.stale,
            ),
            ("Undo".into(), Command::Undo, !d.stale && !d.undo.is_empty()),
            ("Redo".into(), Command::Redo, !d.stale && !d.redo.is_empty()),
            ("Cancel".into(), Command::Cancel, true),
            (
                "Save timing".into(),
                Command::Save,
                !d.stale && d.delta != [0; 2],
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

    fn cue_action(&mut self, action: Act, cx: &mut Context<Self>) {
        if self.tab != crate::app::Tab::Cutscenes || self.palette_open {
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
        let t = &mut ui.transport;
        let editor = ui.editor.as_ref().map(|e| e.field.read(cx).text.as_str());
        let mut reload = false;
        let result = match action {
            Act::Edit => t.arm(editor),
            Act::Mode => {
                if let Some(d) = &mut t.draft {
                    if !d.stale && d.source.times(d.delta).1.is_some() {
                        d.length = !d.length;
                        t.notice = None;
                    }
                }
                Ok(())
            }
            Act::Command(Command::Cancel) => {
                if let Some(d) = t.draft.take() {
                    if let Ok((_, plan)) = d.source.render([0; 2]) {
                        let _ = t.project(plan, &d.source.key);
                    }
                    t.notice = None;
                    reload = true;
                }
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
                    let result = t.commit(&owner, editor);
                    reload = result.is_ok();
                    result
                } else {
                    Err(anyhow::anyhow!(
                        "Preview only · Open a project to save timing."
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
