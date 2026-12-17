//! Fit authored position keys into a shot-local interval. Unity pre-roll and
//! boundary holds belong to the planner and are never scaled into the draft.
use super::*;

pub(super) struct Timing {
    plan: Arc<CutscenePlan>,
    shot: usize,
    source: Frame,
}

impl Timing {
    pub(super) fn capture(c: &Session) -> Self {
        Self {
            plan: c.original.clone(),
            shot: c.index,
            source: c.frame.clone(),
        }
    }

    pub(super) fn bounds(&self) -> (f64, f64) {
        let keys = &self.source.keys;
        (keys[0].t, keys[keys.len() - 1].t)
    }

    pub(super) fn preview(&self, c: &Session, start: f64, end: f64) -> Result<Preview> {
        let f = &self.source;
        let same_receipt = match (&f.imported, &c.frame.imported) {
            (None, None) => true,
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            _ => false,
        };
        ensure!(
            self.shot == c.index
                && Arc::ptr_eq(&self.plan, &c.original)
                && f.keys == c.frame.keys
                && f.selected == c.frame.selected
                && f.cursor == c.frame.cursor
                && f.cue == c.frame.cue
                && f.custom == c.frame.custom
                && f.interpolation == c.frame.interpolation
                && same_receipt,
            "Camera path changed. Cancel and reopen Retime."
        );
        ensure!(f.keys.len() >= 2, "Retime needs at least two keys.");
        ensure!(
            start >= 0. && start < end && end <= c.duration,
            "Enter a start before the end, within 0–{} seconds.",
            display(c.duration)
        );
        let (old_start, old_end) = self.bounds();
        let mut frame = f.clone();
        if (start, end) == (old_start, old_end) {
            return Ok(Preview {
                frame,
                projected: None,
            });
        }
        let shot = &self.plan.shots[self.shot];
        ensure!(
            f.custom || shot.project_camera_keys(&f.keys, c.duration)? == shot.camera.keys,
            "This preset uses different blend timing. Customize a key before retiming the path."
        );
        let span = old_end - old_start;
        ensure!(span > 0., "The source path has no time span.");
        let last = f.keys.len() - 1;
        for (i, key) in frame.keys.iter_mut().enumerate() {
            // Preserve both typed endpoints exactly. Rounding the endpoints or
            // the interior to frames here would lose subframe cue alignment.
            key.t = if i == 0 {
                start
            } else if i == last {
                end
            } else {
                start + ((key.t - old_start) / span) * (end - start)
            };
        }
        // Check both clocks. A fractional shot end can round up in the
        // actual clip, masking a collision in the source millisecond grid.
        for (i, pair) in frame.keys.windows(2).enumerate() {
            let (a, b) = (pair[0].t, pair[1].t);
            ensure!(
                b - a >= 0.001 - 1e-12 && (b * 1000.).round() > (a * 1000.).round(),
                "Keys {} and {} are too close. {NEIGHBOR}",
                i + 1,
                i + 2
            );
        }
        let projected = shot.project_camera_keys(&frame.keys, c.duration)?;
        frame.custom = true;
        // Keep a parked playhead or named cue at its original time for
        // comparison. When following the selected key, follow its new time.
        if f.cue.is_none() && f.cursor == f.keys[f.selected].t {
            frame.cursor = frame.keys[f.selected].t;
        }
        Ok(Preview {
            frame,
            projected: Some(projected),
        })
    }

    pub(super) fn summary(&self, p: &Preview) -> String {
        let (start, end) = self.bounds();
        let keys = &p.frame.keys;
        let span = keys[keys.len() - 1].t - keys[0].t;
        let ratio = (end - start) / span;
        let speed = if ratio < 0.01 || ratio > 1000. {
            format!("{ratio:.2e}")
        } else {
            format!("{ratio:.3}")
        };
        format!("{span:.4} s span  ·  {speed}× key rate  ·  Draft only")
    }
}

#[cfg(test)]
mod tests;
