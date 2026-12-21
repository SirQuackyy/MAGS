//! The edit clock starts at the shot's cut. Plan keys use the clip clock
//! (including blend pre-roll), so they must never be copied into script edits.
#[cfg(debug_assertions)]
pub(super) mod check;
#[cfg(debug_assertions)]
pub(super) mod cue_replay;
mod cues;
mod drag;
#[cfg(debug_assertions)]
pub(super) mod drag_replay;
#[cfg(debug_assertions)]
pub(super) mod ease_replay;
mod easing;
mod exact;
#[cfg(debug_assertions)]
pub(super) mod exact_replay;
mod navigation;
mod panel;
pub(super) mod readback;
#[cfg(debug_assertions)]
pub(super) mod shortcut_replay;
#[cfg(test)]
mod tests;
use super::*;
use anyhow::Context as _;
use cutscene::{CameraInterpolation, CameraKey, MAX_CAMERA_KEYS};

#[derive(Clone, Copy)]
pub(super) enum Action {
    Command(Command),
    Seek(f64),
    Cue(usize),
    Select(usize),
    Insert,
    Move,
    Remove,
    Reset,
    Interpolation(CameraInterpolation),
    Nudge(usize, bool),
    Exact(f64, [f64; 3]),
    Step,
}

#[derive(Clone)]
struct Frame {
    ease_span: Option<f64>,
    keys: Vec<CameraKey>,
    custom: bool,
    interpolation: CameraInterpolation,
    selected: usize,
    cursor: f64,
    // Several lanes can share a timestamp. Restore the marker that actually
    // owned this view when Undo or Redo stored it, never a later look-alike.
    cue: Option<usize>,
    imported: Option<Arc<cutscene::CameraValues>>,
}

impl Frame {
    fn nearest(&self, time: f64) -> usize {
        self.keys
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| (a.t - time).abs().total_cmp(&(b.t - time).abs()))
            .map_or(0, |(i, _)| i)
    }

    fn select(&mut self, i: usize) -> Result<()> {
        self.cursor = self.keys.get(i).context("Key no longer available.")?.t;
        self.selected = i;
        Ok(())
    }

    fn free(&self, time: f64, moving: bool) -> bool {
        self.keys
            .iter()
            .enumerate()
            .all(|(i, k)| (moving && i == self.selected) || (k.t - time).abs() + 1e-12 >= 0.001)
    }

    fn put(&mut self, time: f64, moving: bool) -> Result<()> {
        ensure!(
            self.free(time, moving),
            "Choose an empty time at least 1 ms from another key."
        );
        let offset = if moving {
            self.keys.remove(self.selected).offset
        } else {
            ensure!(
                self.keys.len() < MAX_CAMERA_KEYS,
                "Camera key limit reached."
            );
            self.sample(time)
        };
        let i = self.keys.partition_point(|k| k.t < time);
        self.keys.insert(i, CameraKey { t: time, offset });
        self.select(i)
    }
}

pub(super) struct Session {
    pub(super) base: Arc<str>,
    pub(super) original: Arc<CutscenePlan>,
    index: usize,
    duration: f64,
    cues: Arc<[cues::Cue]>,
    initial: Frame,
    frame: Frame,
    undo: Vec<Frame>,
    redo: Vec<Frame>,
    step: usize,
    // Ignore events delivered to a control from an earlier render/session.
    revision: Arc<()>,
    drag: Option<drag::Drag>,
    exact: Option<exact::Form>,
    review: Option<readback::Review>,
    read_watch: Option<readback::Watch>,
    ruler: Rc<Cell<Option<Bounds<Pixels>>>>,
}

const STEPS: [f64; 3] = [0.1, 1., 0.01];

impl Session {
    fn open(
        base: Arc<str>,
        plan: Arc<CutscenePlan>,
        index: usize,
        position: f64,
        tracks: &Tracks,
        selected: Option<&tracks::Marker>,
    ) -> Result<Self> {
        let script = cutscene::parse(&base)?;
        ensure!(cutscene::plan(&script, &plan.name)? == *plan, STALE);
        let shot = script.shots.get(index).context(STALE)?;
        let planned = plan.shots.get(index).context(STALE)?;
        ensure!(shot.id == planned.id, STALE);
        ensure!(
            !planned.camera.follow,
            "Tracking follows the subject in Unity."
        );
        let keys = cutscene::editable_camera_keys(&script, index)?;
        ensure!(
            !keys.is_empty() && keys.len() <= MAX_CAMERA_KEYS,
            "No editable camera path."
        );
        let mut frame = Frame {
            ease_span: easing::ease_span(
                planned.start,
                planned.clip_start,
                planned.end,
                shot.duration,
            ),
            keys,
            custom: !shot.camera_keys.is_empty(),
            interpolation: shot.camera_interpolation,
            selected: 0,
            cue: None,
            imported: None,
            cursor: (position - planned.start).clamp(0., shot.duration),
        };
        let cues = cues::for_shot(&plan, index, shot.duration, tracks);
        frame.cue = selected.and_then(|m| {
            cues.iter().position(|c| {
                c.marker.index == m.index && c.marker.lane == m.lane && c.marker.time == m.time
            })
        });
        if let Some(i) = frame.cue {
            frame.cursor = cues[i].local;
        }
        frame.selected = frame.nearest(frame.cursor);
        Ok(Self {
            base,
            cues,
            original: plan,
            index,
            duration: shot.duration,
            initial: frame.clone(),
            frame,
            undo: vec![],
            redo: vec![],
            step: 0,
            revision: Arc::new(()),
            drag: None,
            exact: None,
            review: None,
            read_watch: None,
            ruler: Default::default(),
        })
    }

    fn modified(&self, frame: &Frame) -> bool {
        frame.custom != self.initial.custom
            || frame.interpolation != self.initial.interpolation
            || frame.keys != self.initial.keys
    }

    fn render(&self, frame: &Frame) -> Result<(String, CutscenePlan)> {
        let override_keys = if frame.custom {
            frame.keys.as_slice()
        } else {
            &[]
        };
        let text = cutscene::patch_camera_motion(
            &self.base,
            self.index,
            override_keys,
            frame.interpolation,
        )?;
        let script = cutscene::parse(&text)?;
        let shot = script.shots.get(self.index).context(STALE)?;
        ensure!(shot.id == self.original.shots[self.index].id, STALE);
        let plan = cutscene::plan(&script, &self.original.name)?;
        Ok((text, plan))
    }

    pub(super) fn changes(&self) -> Result<(String, CutscenePlan)> {
        ensure!(self.drag.is_none(), "Finish dragging the key first.");
        ensure!(self.exact.is_none(), "Apply or cancel exact values first.");
        ensure!(self.review.is_none(), "Finish the Unity comparison first.");
        ensure!(self.modified(&self.frame), "No camera changes to save.");
        self.render(&self.frame)
    }

    fn shifted(&self, forward: bool) -> Option<f64> {
        let t =
            self.frame.keys[self.frame.selected].t + if forward { 1. / RATE } else { -1. / RATE };
        (t >= -1e-10 && t <= self.duration + 1e-10).then(|| t.clamp(0., self.duration))
    }

    fn apply(&mut self, action: Action) -> Result<Option<Arc<CutscenePlan>>> {
        let mut next = self.frame.clone();
        match action {
            Action::Step => {
                self.step = (self.step + 1) % STEPS.len();
                return Ok(None);
            }
            Action::Seek(time) => {
                ensure!(time.is_finite(), "Invalid playhead position.");
                self.frame.cursor = time.clamp(0., self.duration);
                self.frame.cue = None;
                return Ok(None);
            }
            Action::Cue(i) => {
                let cue = self.cues.get(i).context("Cue no longer available.")?;
                self.frame.cursor = cue.local;
                self.frame.cue = Some(i);
                return Ok(None);
            }
            Action::Select(i) => {
                self.frame.select(i)?;
                self.frame.cue = self.current_cue();
                return Ok(None);
            }
            Action::Command(Command::Row(previous)) => {
                // Match the disabled Prev/Next buttons. Re-selecting the
                // endpoint would snap a separately positioned playhead to it.
                let Some(i) = (if previous {
                    next.selected.checked_sub(1)
                } else {
                    (next.selected + 1 < next.keys.len()).then_some(next.selected + 1)
                }) else {
                    return Ok(None);
                };
                self.frame.select(i)?;
                self.frame.cue = self.current_cue();
                return Ok(None);
            }
            Action::Command(Command::Undo) => {
                let Some(prior) = self.undo.last() else {
                    return Ok(None);
                };
                next = prior.clone();
            }
            Action::Command(Command::Redo) => {
                let Some(prior) = self.redo.last() else {
                    return Ok(None);
                };
                next = prior.clone();
            }
            Action::Command(Command::Branch(forward)) => {
                let time = self
                    .shifted(forward)
                    .context("Keep the key inside this shot.")?;
                next.put(time, true)?;
                next.custom = true;
            }
            Action::Command(_) => return Ok(None),
            Action::Insert | Action::Move => {
                let moving = matches!(action, Action::Move);
                if moving && next.cursor == next.keys[next.selected].t {
                    return Ok(None);
                }
                next.put(next.cursor, moving)?;
                next.custom = true;
            }
            Action::Exact(time, offset) => {
                let key = self.validate_exact(time, offset)?;
                if next.keys[next.selected] == key {
                    // Opening an existing preset is not itself a customization.
                    return Ok(None);
                }
                next.keys[next.selected] = key;
                next.cursor = time;
                next.custom = true;
            }
            Action::Interpolation(mode) => {
                if mode == next.interpolation {
                    return Ok(None);
                }
                next.interpolation = mode;
                // Capture the displayed preset keys when an interpolation is
                // chosen. Reset remains the only action that discards edits.
                next.custom = true;
            }
            Action::Nudge(axis, positive) => {
                let value = next.keys[next.selected]
                    .offset
                    .get_mut(axis)
                    .context("Invalid axis.")?;
                *value += STEPS[self.step] * if positive { 1. } else { -1. };
                next.cursor = next.keys[next.selected].t;
                next.custom = true;
            }
            Action::Remove => {
                ensure!(
                    next.keys.len() > 1,
                    "A single key holds for the shot. Reset to use the preset."
                );
                next.keys.remove(next.selected);
                next.select(next.selected.min(next.keys.len() - 1))?;
                next.custom = true;
            }
            Action::Reset => {
                if !next.custom {
                    return Ok(None);
                }
                let mut sc = cutscene::parse(&self.base)?;
                sc.shots[self.index].camera_keys.clear();
                sc.shots[self.index].camera_interpolation = CameraInterpolation::Auto;
                next.interpolation = CameraInterpolation::Auto;
                next.keys = cutscene::editable_camera_keys(&sc, self.index)?;
                ensure!(!next.keys.is_empty(), "Preset unavailable.");
                next.select(next.nearest(next.cursor))?;
                next.imported = None;
                next.custom = false;
            }
        }
        self.install(next, Some(action))
    }

    fn install(
        &mut self,
        next: Frame,
        action: Option<Action>,
    ) -> Result<Option<Arc<CutscenePlan>>> {
        // Rebuild the read-only preview first. A failed validation or patch
        // cannot consume Undo or leave the draft and inspector out of sync.
        let plan = if self.modified(&next) {
            Arc::new(self.render(&next)?.1)
        } else {
            self.original.clone()
        };
        let old = std::mem::replace(&mut self.frame, next);
        self.frame.cue = self.current_cue();
        match action {
            Some(Action::Command(Command::Undo)) => {
                self.undo.pop();
                self.redo.push(old);
            }
            Some(Action::Command(Command::Redo)) => {
                self.redo.pop();
                self.undo.push(old);
            }
            _ => {
                self.undo.push(old);
                if self.undo.len() > 256 {
                    self.undo.remove(0);
                }
                self.redo.clear();
            }
        }
        Ok(Some(plan))
    }
}

impl Transport {
    pub(super) fn arm_camera(&mut self, editor: Option<&str>) -> Result<()> {
        let base = self.editable_source(editor)?;
        let (_, _, plan) = self.source.as_ref().context(STALE)?;
        let mut session = Session::open(
            base,
            plan.clone(),
            self.camera_owner(),
            self.position(),
            &self.tracks,
            self.selected_event(),
        )?;
        if let Some(mark) = self.key_lane.current() {
            // The storyboard clock is rounded to milliseconds, while the
            // script can own much finer values. Only select the exact source.
            let key = session.frame.keys.get(mark.index).context(STALE)?;
            ensure!(
                session.frame.custom && key.t == mark.local && key.offset == mark.offset,
                STALE
            );
            session.frame.select(mark.index)?;
            session.initial = session.frame.clone();
        }
        self.start_draft(Edit::Camera(session));
        Ok(())
    }

    pub(super) fn adjust_camera(&mut self, action: Action) -> Result<()> {
        let Some(Draft {
            edit: Edit::Camera(session),
            stale,
        }) = &mut self.draft
        else {
            return Ok(());
        };
        ensure!(!*stale, STALE);
        ensure!(session.drag.is_none(), "Finish dragging the key first.");
        ensure!(
            session.exact.is_none(),
            "Apply or cancel exact values first."
        );
        ensure!(
            session.review.is_none(),
            "Finish the Unity comparison first."
        );
        let (_, _, plan) = self.source.as_mut().context(STALE)?;
        if let Some(updated) = session.apply(action)? {
            *plan = updated;
        }
        session.revision = Arc::new(());
        self.notice = None;
        Ok(())
    }
}
