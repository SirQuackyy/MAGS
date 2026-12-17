//! A pointer move previews one coordinate or one key time. Only a held,
//! validated release on this graph can enter the local script history.
use super::*;
use gpui::{AnyWindowHandle, Point, Subscription, Window};

const THRESHOLD: f32 = 4.;
const PIXELS_PER_STEP: f32 = 8.;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Direction {
    Time,
    Axis(usize),
}

impl Direction {
    fn lock(axis: usize, dx: f32, dy: f32) -> Option<Self> {
        if axis >= 3 || !dx.is_finite() || !dy.is_finite() || dx.abs().max(dy.abs()) < THRESHOLD {
            return None;
        }
        Some(if dx.abs() >= dy.abs() {
            Self::Time
        } else {
            Self::Axis(axis)
        })
    }
}

impl Session {
    // Always measure from the pointer-down pose. Repeated move events do
    // not accumulate rounding drift, edits or a new channel scale.
    fn drag_preview(
        &self,
        axis: Direction,
        dx: f32,
        dy: f32,
        span: f32,
    ) -> Result<Option<exact::Preview>> {
        ensure!(
            span.is_finite() && span > 0. && dx.is_finite() && dy.is_finite(),
            "Invalid graph bounds."
        );
        let original = &self.frame.keys[self.frame.selected];
        let mut candidate = original.clone();
        match axis {
            Direction::Time if dx.abs() < THRESHOLD => return Ok(None),
            Direction::Time => {
                let raw = original.t + f64::from(dx) * self.duration / f64::from(span);
                // Both endpoints, including a partial final frame, stay reachable.
                candidate.t = if raw >= self.duration {
                    self.duration
                } else {
                    ((raw * RATE).round() / RATE).clamp(0., self.duration)
                };
            }
            Direction::Axis(axis) => {
                let v = candidate
                    .offset
                    .get_mut(axis)
                    .context("Invalid camera axis.")?;
                *v -= f64::from((dy / PIXELS_PER_STEP).round()) * STEPS[self.step];
            }
        }
        if &candidate == original {
            return Ok(None);
        }
        self.preview_exact(self.validate_exact(candidate.t, candidate.offset)?)
            .map(Some)
    }
}

#[cfg(test)]
mod tests;

pub(super) struct Drag {
    revision: Arc<()>,
    document: Arc<Revision>,
    window: AnyWindowHandle,
    origin: Point<Pixels>,
    span: f32,
    axis: usize,
    direction: Option<Direction>,
    pub(super) preview: Option<exact::Preview>,
    pub(super) error: Option<String>,
    #[cfg(debug_assertions)]
    pub(super) painted: Rc<Cell<bool>>,
    _guards: [Subscription; 2],
}

impl Drag {
    pub(super) fn hint(&self, original: &CameraKey) -> Option<(String, u32)> {
        if let Some(message) = &self.error {
            return Some((format!("{message} Release to cancel."), WARN));
        }
        let Some(preview) = &self.preview else {
            return self
                .direction
                .map(|_| ("No change · Release to keep the original key".into(), MUTED));
        };
        let next = &preview.frame.keys[preview.frame.selected];
        let label = match self.direction? {
            Direction::Time => format!(
                "Time   {:.4} → {:.4} s   ·   {}",
                original.t,
                next.t,
                panel::frame_badge(next.t)
            ),
            Direction::Axis(axis) => format!(
                "{}   {:.4} → {:.4}",
                ["X", "Y", "Z"][axis],
                original.offset[axis],
                next.offset[axis]
            ),
        };
        Some((
            format!("{label}   ·   Release to apply   ·   Esc cancels"),
            ACCENT,
        ))
    }

    fn update(&mut self, session: &Session, point: Point<Pixels>) {
        let dx = f32::from(point.x - self.origin.x);
        let dy = f32::from(point.y - self.origin.y);
        self.direction = self
            .direction
            .or_else(|| Direction::lock(self.axis, dx, dy));
        let Some(direction) = self.direction else {
            return;
        };
        #[cfg(debug_assertions)]
        {
            // A prior queued paint must never count for a newer pointer position.
            self.painted = Rc::default();
        }
        match session.drag_preview(direction, dx, dy, self.span) {
            Ok(preview) => {
                self.preview = preview;
                self.error = None;
            }
            Err(e) => {
                self.preview = None;
                self.error = Some(e.to_string());
            }
        }
    }
}

// The lab can lose an actual native focus or button event while holding
// the synthetic pointer for a screenshot. Report only the cancellation path.
#[cfg(debug_assertions)]
fn trace_cancel(reason: &'static str) {
    if std::env::var("MAGS_CAMERA_CUES").as_deref() == Ok("drag") {
        eprintln!("MAGS_CAMERA_CANCEL {reason}");
    }
}

impl Transport {
    pub(in crate::app::cutscenes::transport) fn cancel_key_drag(&mut self, _reason: &'static str) -> bool {
        let Some(Draft {
            edit: Edit::Camera(c),
            ..
        }) = &mut self.draft
        else {
            return false;
        };
        if c.drag.take().is_none() {
            return false;
        }
        #[cfg(debug_assertions)]
        trace_cancel(_reason);
        c.revision = Arc::new(());
        true
    }
}

type Ruler = Rc<Cell<Option<Bounds<Pixels>>>>;

impl StudioApp {
    fn key_drag_owner(&self, w: &Window, cx: &Context<Self>) -> bool {
        let ui = &self.cutscene_ui;
        w.is_window_active()
            && self.focus.is_focused(w)
            && self.tab == crate::app::Tab::Cutscenes
            && self.editor_visible()
            && self.editor_unobstructed()
            && !self.build_picker_open()
            && ui.busy.is_none()
            && ui.animator_link.is_none()
            && ui.loaded_root == self.output_root()
            && ui.same_engine(self.backend.studio().as_ref())
            && ui
                .editor
                .as_ref()
                .is_none_or(|ed| !ed.dirty(cx) && !ed.field.read(cx).composition_pending())
    }

    pub(super) fn begin_key_drag(
        &mut self,
        previous: &Arc<()>,
        selected: usize,
        axis: usize,
        span: f32,
        origin: Point<Pixels>,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if !self.key_drag_owner(w, cx) || axis >= 3 || !span.is_finite() || span <= 0. {
            return;
        }
        let ui = &mut self.cutscene_ui;
        let Some(document) = ui.revision.clone().filter(|r| ui.current(r)) else {
            return;
        };
        let Some(Draft {
            edit: Edit::Camera(c),
            stale: false,
        }) = &mut ui.transport.draft
        else {
            return;
        };
        // A successful Select renews the ticket. A refused Select must
        // never arm a drag against the previously selected key.
        if Arc::ptr_eq(previous, &c.revision)
            || c.frame.selected != selected
            || c.review.is_some()
            || c.exact.is_some()
            || c.drag.is_some()
            || document.bytes != c.base
        {
            return;
        }
        let active = cx.observe_window_activation(w, |app, w, cx| {
            if !w.is_window_active() && app.cutscene_ui.transport.cancel_key_drag("window-blur") {
                cx.notify();
            }
        });
        let focus = cx.on_blur(&self.focus, w, |app, _, cx| {
            if app.cutscene_ui.transport.cancel_key_drag("field-blur") {
                cx.notify();
            }
        });
        c.drag = Some(Drag {
            revision: c.revision.clone(),
            document,
            window: w.window_handle(),
            origin,
            span,
            axis,
            direction: None,
            preview: None,
            error: None,
            #[cfg(debug_assertions)]
            painted: Rc::default(),
            _guards: [active, focus],
        });
    }

    // An outside release, loss of the held button or loss of ownership
    // only drops the transient preview. The script and Redo stay untouched.
    pub(super) fn drag_key(
        &mut self,
        ruler: &Ruler,
        position: Option<Point<Pixels>>,
        release: bool,
        w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let ui = &self.cutscene_ui;
        let Some(c) = ui
            .transport
            .draft
            .as_ref()
            .and_then(Draft::camera)
            .filter(|c| Rc::ptr_eq(ruler, &c.ruler))
        else {
            return;
        };
        let Some(drag) = c.drag.as_ref() else { return };
        if drag.window != w.window_handle() {
            return;
        }
        let valid = self.key_drag_owner(w, cx)
            && ui.current(&drag.document)
            && Arc::ptr_eq(&drag.revision, &c.revision)
            && c.review.is_none()
            && c.exact.is_none();
        let t = &mut self.cutscene_ui.transport;
        let Some(Draft {
            edit: Edit::Camera(c),
            stale,
        }) = &mut t.draft
        else {
            return;
        };
        let Some(mut drag) = c.drag.take() else {
            return;
        };
        cx.notify();
        let Some(position) =
            position.filter(|p| valid && !*stale && ruler.get().is_some_and(|b| b.contains(p)))
        else {
            #[cfg(debug_assertions)]
            trace_cancel(if !valid {
                "owner-or-document"
            } else if *stale {
                "stale"
            } else if position.is_none() {
                if release { "outside-release" } else { "button-lost" }
            } else if ruler.get().is_none() {
                "canvas-lost"
            } else {
                "outside-canvas"
            });
            c.revision = Arc::new(());
            return;
        };
        cx.stop_propagation();
        if !release {
            drag.update(c, position);
            c.drag = Some(drag);
            return;
        }
        let Some(previous) = drag.preview.take() else {
            if let Some(message) = drag.error {
                t.notice = Some(message);
            }
            return;
        };
        // Don't commit a fast release at a different point that was
        // never previewed, or a move onto an invalid neighbor.
        drag.update(c, position);
        let Some(last) = drag.preview else {
            t.notice = drag.error;
            return;
        };
        if previous.frame.keys != last.frame.keys {
            t.notice = Some("Release at the previewed point. Key unchanged.".into());
            return;
        }
        if drag.document.bytes != c.base || !drag.document.matches_disk() {
            *stale = true;
            t.notice = Some(STALE.into());
            c.revision = Arc::new(());
            return;
        }
        let key = &last.frame.keys[last.frame.selected];
        self.cue_action(Act::Key(Action::Exact(key.t, key.offset)), cx);
    }
}
