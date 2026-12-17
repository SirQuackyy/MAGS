//! Preview the shape of generated two-key position curves. Unity's bridge
//! only leaves both endpoint slopes at zero when there are two effective
//! Auto keys. More keys (including holds) use Unity's clamped-auto solver.
use super::{CameraInterpolation, Frame};

/// The shot ruler excludes blend pre-roll and displays unrounded script
/// times. Only use the ease preview when the two clocks actually coincide.
pub(super) fn ease_span(start: f64, clip_start: f64, end: f64, duration: f64) -> Option<f64> {
    (start == clip_start && duration > 0. && (end - start - duration).abs() <= 1e-9)
        .then_some(duration)
}

pub(super) fn ease(u: f64) -> f64 {
    u * u * (3. - 2. * u)
}

impl Frame {
    pub(super) fn eased(&self) -> bool {
        let [a, b] = self.keys.as_slice() else {
            return false;
        };
        self.interpolation == CameraInterpolation::Auto
            && a.t == 0.
            && self.ease_span == Some(b.t)
            && a.offset.map(|x| x as f32) != b.offset.map(|x| x as f32)
            && self
                .imported
                .as_ref()
                .is_none_or(|snapshot| snapshot.position_curve.interpolation().is_some())
    }

    // These fractions deliberately do not snap to project frames. They
    // inspect the interval after the selected key (before the last key).
    pub(super) fn interval(&self) -> Option<(usize, [f64; 3])> {
        let i = self.selected.min(self.keys.len().checked_sub(2)?);
        let start = self.keys[i].t;
        let span = self.keys[i + 1].t - start;
        Some((i, [0.25, 0.5, 0.75].map(|fraction| start + span * fraction)))
    }

    pub(super) fn sample(&self, t: f64) -> [f64; 3] {
        let i = self.keys.partition_point(|k| k.t <= t);
        let a = &self.keys[i.saturating_sub(1)];
        let Some(b) = self.keys.get(i) else {
            return a.offset;
        };
        if i == 0 || self.interpolation == CameraInterpolation::Hold {
            return a.offset;
        }
        let u = (t - a.t) / (b.t - a.t);
        // Hermite with zero slopes. The graph's cubic Bézier uses the
        // same shape. Keep all arithmetic on the full-precision draft.
        let f = if self.eased() { ease(u) } else { u };
        std::array::from_fn(|axis| a.offset[axis] + (b.offset[axis] - a.offset[axis]) * f)
    }
}

#[cfg(test)]
mod tests {
    use super::super::CameraKey;
    use super::*;

    fn moving() -> Frame {
        Frame {
            keys: vec![
                CameraKey {
                    t: 0.,
                    offset: [-8., 0., 0.],
                },
                CameraKey {
                    t: 2.,
                    offset: [8., 64., -64.],
                },
            ],
            cue: None,
            ease_span: ease_span(3., 3., 5., 2.),
            interpolation: CameraInterpolation::Auto,
            cursor: 0.,
            selected: 0,
            custom: true,
            imported: None,
        }
    }

    #[test]
    fn auto_quarters_use_the_zero_slope_bridge_curve() {
        let f = moving();
        assert!(f.eased());
        let (index, times) = f.interval().unwrap();
        assert_eq!(index, 0);
        assert_eq!(times, [0.5, 1., 1.5]);
        assert_eq!(
            times.map(|t| f.sample(t)),
            [[-5.5, 10., -10.], [0., 32., -32.], [5.5, 54., -54.]]
        );
        for i in 0..=120 {
            let u = i as f64 / 120.;
            // Cubic Bézier ordinate with horizontal handles at 1/3 and 2/3.
            let drawn = 64. * (3. * (1. - u) * u * u + u * u * u);
            assert!((f.sample(2. * u)[1] - drawn).abs() < 1e-10);
        }
        assert_eq!(f.sample(-1.), f.keys[0].offset);
        assert_eq!(f.sample(2.), f.keys[1].offset);
    }

    #[test]
    fn quarters_follow_the_next_key_and_look_back_at_the_end() {
        let mut f = moving();
        f.keys.insert(
            1,
            CameraKey {
                t: 0.375,
                offset: [1., 2., 3.],
            },
        );
        assert!(!f.eased());
        assert_eq!(f.interval(), Some((0, [0.09375, 0.1875, 0.28125])));
        f.selected = 1;
        let second = Some((1, [0.78125, 1.1875, 1.59375]));
        assert_eq!(f.interval(), second);
        f.selected = 2;
        assert_eq!(f.interval(), second);
        f.keys.truncate(1);
        f.selected = 0;
        assert!(f.interval().is_none());
        assert_eq!(f.sample(0.5), f.keys[0].offset);
    }

    #[test]
    fn linear_hold_and_blended_or_padded_auto_do_not_infer_easing() {
        let mut f = moving();
        f.interpolation = CameraInterpolation::Linear;
        assert_eq!(f.sample(0.5), [-4., 16., -16.]);
        f.interpolation = CameraInterpolation::Hold;
        assert_eq!(f.sample(1.999), f.keys[0].offset);
        assert_eq!(f.sample(2.), f.keys[1].offset);
        f.interpolation = CameraInterpolation::Auto;
        for span in [ease_span(1., 0.8, 3., 2.), ease_span(1., 1., 3., 2.0001)] {
            f.ease_span = span;
            assert!(!f.eased());
            assert_eq!(f.sample(0.5), [-4., 16., -16.]);
        }
        f.ease_span = Some(2.);
        f.keys[0].t = 0.1;
        assert!(!f.eased());
        f.keys[0].t = 0.;
        f.keys[1].t = 1.9;
        assert!(!f.eased());
        f.keys[1].t = 2.;
        f.keys[1].offset = f.keys[0].offset;
        assert!(!f.eased());
    }
}
