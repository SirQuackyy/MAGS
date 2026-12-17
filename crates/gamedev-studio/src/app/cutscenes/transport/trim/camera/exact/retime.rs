//! Fit authored position keys into a shot-local interval. Unity pre-roll and
//! boundary holds belong to the planner and are never scaled into the draft.
use super::*;

pub(super) struct Timing {
    plan: Arc<CutscenePlan>,
    shot: usize,
    source: Frame,
    pub(super) by_distance: bool,
}

impl Timing {
    pub(super) fn capture(c: &Session) -> Self {
        Self {
            plan: c.original.clone(),
            shot: c.index,
            source: c.frame.clone(),
            by_distance: false,
        }
    }

    pub(super) fn bounds(&self) -> (f64, f64) {
        let keys = &self.source.keys;
        (keys[0].t, keys[keys.len() - 1].t)
    }

    // Match the actual transform values Unity can represent. Reject authored
    // holds, including positions that collapse after converting to Vector3.
    pub(super) fn distances(&self) -> Result<Vec<f64>> {
        let f = &self.source;
        ensure!(f.keys.len() >= 3, "By distance needs an interior key.");
        ensure!(
            f.interpolation == CameraInterpolation::Linear,
            "Choose Linear first. By distance preserves the path between keys."
        );
        ensure!(
            f.imported.as_ref().is_none_or(
                |r| r.position_curve.interpolation() == Some(CameraInterpolation::Linear)
            ),
            "By distance needs a verified linear Unity curve."
        );
        let mut lengths = Vec::with_capacity(f.keys.len());
        lengths.push(0.);
        let mut total = 0.;
        for (i, keys) in f.keys.windows(2).enumerate() {
            let distance = segment(&keys[0], &keys[1]);
            ensure!(
                distance.is_finite() && distance > 0.,
                "Keys {} and {} hold position. Keep timing or move one first.",
                i + 1,
                i + 2
            );
            total += distance;
            lengths.push(total);
        }
        Ok(lengths)
    }

    pub(super) fn check_source(&self, c: &Session) -> Result<()> {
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
        Ok(())
    }

    pub(super) fn preview(&self, c: &Session, start: f64, end: f64) -> Result<Preview> {
        self.check_source(c)?;
        let f = &self.source;
        ensure!(f.keys.len() >= 2, "Retime needs at least two keys.");
        ensure!(
            start >= 0. && start < end && end <= c.duration,
            "Enter a start before the end, within 0–{} seconds.",
            display(c.duration)
        );
        let (old_start, old_end) = self.bounds();
        let mut frame = f.clone();
        let lengths = self.by_distance.then(|| self.distances()).transpose()?;
        if lengths.is_none() && (start, end) == (old_start, old_end) {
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
            } else if let Some(lengths) = &lengths {
                let balanced = start + (lengths[i] / lengths[last]) * (end - start);
                // Do not create an Undo or perturb an already balanced key
                // solely because of floating-point roundoff.
                if (balanced - key.t).abs() < 1e-12 {
                    key.t
                } else {
                    balanced
                }
            } else {
                start + ((key.t - old_start) / span) * (end - start)
            };
        }
        if frame.keys == f.keys {
            return Ok(Preview {
                frame,
                projected: None,
            });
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
        if self.by_distance {
            let Some(projected) = &p.projected else {
                return "Already balanced. Change the span to adjust speed.".into();
            };
            let space = if self.plan.shots[self.shot].camera.space == "world" {
                "world"
            } else {
                "local"
            };
            let (slow, fast) = rates(projected);
            let format_rate = |v: f64| {
                if !(0.001..10000.).contains(&v) {
                    format!("{v:.2e}")
                } else {
                    format!("{v:.3}")
                }
            };
            let (lo, hi) = (format_rate(slow), format_rate(fast));
            let range = if lo == hi { lo } else { format!("{lo}–{hi}") };
            return format!("Projected {range} {space} u/s  ·  Draft only");
        }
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

fn segment(a: &CameraKey, b: &CameraKey) -> f64 {
    (0..3)
        .map(|axis| {
            let delta = b.offset[axis] as f32 as f64 - a.offset[axis] as f32 as f64;
            delta * delta
        })
        .sum::<f64>()
        .sqrt()
}

// The planner can add stationary first/last holds around the moving keys.
// Only the moving intervals count toward the displayed speed range.
fn rates(projected: &[CameraKey]) -> (f64, f64) {
    projected
        .windows(2)
        .filter_map(|pair| {
            let distance = segment(&pair[0], &pair[1]);
            let duration = pair[1].t as f32 as f64 - pair[0].t as f32 as f64;
            (distance > 0.).then(|| distance / duration)
        })
        .fold((f64::INFINITY, 0_f64), |(slow, fast), rate| {
            (slow.min(rate), fast.max(rate))
        })
}

#[cfg(test)]
mod tests;
