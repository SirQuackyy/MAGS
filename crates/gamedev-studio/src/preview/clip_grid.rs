//! Sampling grid for local inspection. An imported clip may contain uneven key
//! intervals and an estimated rate. The UI never calls these authored frames.
#[derive(Clone, Copy, Debug)]
pub(super) struct Grid {
    fps: f64,
    duration: f32,
    last: u32,
    fallback: bool,
}

impl Grid {
    pub(super) fn new(duration: f32, rate: Option<f32>) -> Option<Self> {
        let rate = rate.filter(|r| r.is_finite() && (1.0..=240.0).contains(r));
        let fps = f64::from(rate.unwrap_or(30.));
        let count = f64::from(duration) * fps;
        if !(duration > 0.0 && count <= 4_000_000.) {
            return None;
        }
        let floor = count.floor() as u32;
        // Avoid a spurious short frame when the stored f32 duration *is*
        // the correctly rounded representation of the last sample.
        let last = if (f64::from(floor) / fps) as f32 == duration {
            floor
        } else {
            floor + 1
        };
        Some(Self {
            fps,
            duration,
            last,
            fallback: rate.is_none(),
        })
    }

    fn at(self, frame: u32) -> f32 {
        if frame >= self.last {
            self.duration
        } else {
            (f64::from(frame) / self.fps) as f32
        }
    }

    fn lower(self, t: f32) -> u32 {
        // Compare in the same precision as the renderer, including the
        // partial last interval. Avoid adding dt repeatedly at NTSC rates.
        let (mut lo, mut hi) = (0, self.last);
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if self.at(mid) <= t {
                lo = mid
            } else {
                hi = mid - 1
            }
        }
        lo
    }

    pub(super) fn step(self, t: f32, forward: bool) -> Option<f32> {
        if !t.is_finite() {
            return None;
        }
        let t = t.clamp(0., self.duration);
        let index = self.lower(t);
        let next = if forward {
            (index < self.last).then_some(index + 1)?
        } else if self.at(index) < t {
            index
        } else {
            index.checked_sub(1)?
        };
        Some(self.at(next))
    }

    /// Subsample the grid for display, keeping true spacing at a fractional
    /// endpoint. Never allocate or enumerate all samples of a long recording.
    pub(super) fn marks(self, width: f32) -> impl Iterator<Item = f32> {
        let capacity = (width / 8.).clamp(1., 96.) as u32;
        let stride = self.last.div_ceil(capacity.max(1)).max(1);
        (stride..self.last)
            .step_by(stride as usize)
            .map(move |i| self.at(i) / self.duration)
    }

    pub(super) fn label(self, time: f32) -> String {
        let index = self.lower(time);
        let at = if self.at(index) == time {
            format!("Sample {index}/{}", self.last)
        } else {
            format!("Between {}–{}", index, (index + 1).min(self.last))
        };
        let rate = if self.fallback {
            "30 fps fallback".into()
        } else {
            format!("{:.2} fps", self.fps)
        };
        format!("{at}  ·  Review grid {rate}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn sample_ticks_preserve_fractional_ends_and_bound_the_paint_work() {
        let grid = Grid::new(0.125, Some(20.)).unwrap();
        assert_eq!(grid.marks(480.).collect::<Vec<_>>(), vec![0.4, 0.8]);
        assert_eq!(grid.marks(0.).count(), 0);
        let long = Grid::new(15_000., Some(240.)).unwrap();
        for width in [63., 480., 40_000.] {
            let ticks = long.marks(width).collect::<Vec<_>>();
            assert!(ticks.len() <= 96 && ticks.len() as f32 <= width / 8.);
            assert!(ticks.windows(2).all(|w| w[0] < w[1]));
            assert!(ticks.iter().all(|t| *t > 0. && *t < 1.));
        }
    }

    #[test]
    fn partial_last_frame_and_exact_end_are_distinct_and_never_loop() {
        let g = Grid::new(0.125, Some(20.)).unwrap();
        assert_eq!(g.step(0., false), None);
        assert_eq!(g.step(0.1, true), Some(0.125));
        assert_eq!(g.step(0.125, true), None);
        assert_eq!(g.step(0.125, false), Some(0.1));
        assert_eq!(g.step(0.075, false), Some(0.05));
        assert_eq!(g.step(0.075, true), Some(0.1));
        assert!(g.label(0.075).starts_with("Between 1–2"));
    }
    #[test]
    fn stepping_forward_then_back_at_fractional_rates_stays_on_the_same_sample() {
        for rate in [23.976, 29.97, 59.94, 60., 120.] {
            let g = Grid::new((1200.0_f64 / rate) as f32, Some(rate as f32)).unwrap();
            let mut t = 0.;
            let mut count = 0;
            while let Some(n) = g.step(t, true) {
                assert!(n > t);
                assert_eq!(g.step(n, false), Some(t));
                t = n;
                count += 1;
                assert!(count <= 1201);
            }
            assert_eq!(t, g.duration);
            assert_eq!(count, g.last);
        }
    }
    #[test]
    fn missing_rates_are_labeled_and_invalid_or_oversized_clips_are_not_seekable() {
        for rate in [None, Some(0.), Some(f32::NAN), Some(500.)] {
            let g = Grid::new(1., rate).unwrap();
            assert!(g.label(0.).contains("fallback"));
            assert_eq!(g.step(0., true), Some(1. / 30.));
            assert_eq!(g.step(f32::NAN, true), None);
        }
        for d in [0., -1., f32::NAN, f32::INFINITY, 1e12] {
            assert!(Grid::new(d, None).is_none());
        }
    }
}
