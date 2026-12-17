//! Inspect exact saved local orientations without a live scene or a Unity write.
use super::*;
use gpui::PathBuilder;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
enum Mode {
    Before,
    #[default]
    Overlay,
    After,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub(super) struct View {
    index: Option<usize>,
    mode: Mode,
    turns: i32,
}

#[derive(Clone, Copy)]
enum Action {
    Toggle,
    Show(Mode),
    Orbit(i32),
    Reset,
}

impl View {
    fn update(&mut self, index: usize, action: Action) {
        if matches!(action, Action::Toggle) {
            *self = Self {
                index: (self.index != Some(index)).then_some(index),
                ..Default::default()
            };
        } else if self.index == Some(index) {
            match action {
                Action::Show(mode) => self.mode = mode,
                Action::Orbit(delta) => self.turns = (self.turns + delta).rem_euclid(12),
                Action::Reset => {
                    self.mode = Mode::Overlay;
                    self.turns = 0;
                }
                Action::Toggle => unreachable!(),
            }
        }
    }

    #[cfg(debug_assertions)]
    pub(super) fn lab_state(self) -> serde_json::Value {
        serde_json::json!({"index": self.index, "mode":format!("{:?}",self.mode),"turns":self.turns})
    }
}

// Columns of the normalized quaternion's rotation matrix in Unity XYZ order.
fn axes([x, y, z, w]: [f64; 4]) -> Option<[[f64; 3]; 3]> {
    let norm = x * x + y * y + z * z + w * w;
    if !norm.is_finite() || (norm - 1.).abs() >= 1e-5 {
        return None;
    }
    let k = 2. / norm;
    Some([
        [
            1. - k * (y * y + z * z),
            k * (x * y + z * w),
            k * (x * z - y * w),
        ],
        [
            k * (x * y - z * w),
            1. - k * (x * x + z * z),
            k * (y * z + x * w),
        ],
        [
            k * (x * z + y * w),
            k * (y * z - x * w),
            1. - k * (x * x + y * y),
        ],
    ])
}

fn project([x, y, z]: [f64; 3], turns: i32) -> (f32, f32) {
    let (sy, cy) = (28. + 30. * f64::from(turns)).to_radians().sin_cos();
    let (sp, cp) = 27_f64.to_radians().sin_cos();
    (
        (x * cy + z * sy) as f32,
        -(y * cp + (z * cy - x * sy) * sp) as f32,
    )
}

const INKS: [u32; 3] = [0xff7e84, 0x6fdaab, 0x78aaff];

fn diagram(before: [[f64; 3]; 3], after: [[f64; 3]; 3], view: View) -> impl IntoElement {
    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let center = bounds.center();
            let radius = bounds.size.width.min(bounds.size.height) * 0.41;
            let pos = |v, scale: f32| {
                let (x, y) = project(v, view.turns);
                point(
                    center.x + radius * (scale * x),
                    center.y + radius * (scale * y),
                )
            };
            let mut line = |a, b, ink, width| {
                let mut path = PathBuilder::stroke(px(width));
                path.move_to(a);
                path.line_to(b);
                if let Ok(shape) = path.build() {
                    window.paint_path(shape, rgb(ink));
                }
            };
            for i in -3..=3 {
                let t = f64::from(i) * 0.24;
                line(
                    pos([t, 0., -0.72], 1.),
                    pos([t, 0., 0.72], 1.),
                    0x293445,
                    1.,
                );
                line(
                    pos([-0.72, 0., t], 1.),
                    pos([0.72, 0., t], 1.),
                    0x293445,
                    1.,
                );
            }
            if view.mode == Mode::Overlay {
                for v in before {
                    for i in 0..8 {
                        let t = i as f32 / 8.;
                        line(pos(v, t), pos(v, t + 0.072), 0xb4bed1, 1.8);
                    }
                }
            }
            let shown = if view.mode == Mode::Before {
                before
            } else {
                after
            };
            for (v, ink) in shown.into_iter().zip(INKS) {
                line(center, pos(v, 1.), ink, 2.5);
                line(pos(v, 0.92), pos(v, 1.), ink, 5.);
            }
        },
    )
    .h(px(142.))
    .w_full()
    .flex_none()
}

pub(super) fn render(
    app: &StudioApp,
    rv: &ReviewUi,
    index: usize,
    pair: [[f64; 4]; 2],
    cx: &mut Context<StudioApp>,
) -> gpui::Div {
    let (Some(before), Some(after)) = (axes(pair[0]), axes(pair[1])) else {
        return div();
    };
    let view = rv.rotation;
    let expanded = view.index == Some(index);
    let generation = rv.generation;
    let file = rv.sel;
    let mut controls = div().flex().flex_wrap().items_center().gap_1();
    for (id, label, action, active) in [
        (
            "rv-axes",
            if expanded {
                "Hide axes"
            } else {
                "Compare axes"
            },
            Action::Toggle,
            expanded,
        ),
        (
            "rv-axis-before",
            "Before",
            Action::Show(Mode::Before),
            view.mode == Mode::Before,
        ),
        (
            "rv-axis-overlay",
            "Overlay",
            Action::Show(Mode::Overlay),
            view.mode == Mode::Overlay,
        ),
        (
            "rv-axis-after",
            "After",
            Action::Show(Mode::After),
            view.mode == Mode::After,
        ),
        ("rv-axis-left", "Orbit −30°", Action::Orbit(-1), false),
        ("rv-axis-right", "Orbit +30°", Action::Orbit(1), false),
        ("rv-axis-reset", "Reset view", Action::Reset, false),
    ] {
        if !expanded && !matches!(action, Action::Toggle) {
            break;
        }
        let control = button((id, index), label, if active { ACCENT } else { MUTED });
        let control = if index == 0 {
            measure_review(app, id, control)
        } else {
            control
        };
        controls = controls.child(control.on_click(cx.listener(move |this, _, _, cx| {
            if let Some(current) = this
                .diff_review
                .as_mut()
                .filter(|r| r.generation == generation && r.sel == file && r.rotation == view)
            {
                current.rotation.update(index, action);
                cx.notify();
            }
        })));
    }
    let mut card = div().flex().flex_col().min_w_0().gap_1().child(controls);
    if expanded {
        let mut legend = div().flex().flex_wrap().items_center().gap_2().text_xs();
        for (label, ink) in ["X", "Y", "Z"].into_iter().zip(INKS) {
            legend = legend.child(div().text_color(rgb(ink)).child(label));
        }
        let note = match view.mode {
            Mode::Overlay => "Local axes · dashed before, solid after",
            Mode::Before => "Local axes · before",
            Mode::After => "Local axes · after",
        };
        card = card
            .child(
                div()
                    .rounded_md()
                    .bg(rgb(BG))
                    .child(diagram(before, after, view)),
            )
            .child(legend.child(div().text_color(rgb(MUTED)).child(note)));
    }
    card
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn quaternion_basis_uses_saved_axes_and_rejects_invalid_input() {
        assert_eq!(
            axes([0., 0., 0., 1.]).unwrap(),
            [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]
        );
        let q = [0.16953203, 0.21315141, -0.037584346, 0.96146387];
        let basis = axes(q).unwrap();
        assert_eq!(Some(basis), axes(q.map(|v| -v)));
        let [x, y, z] = basis[2];
        assert!(
            (x - 0.3971313).abs() < 1e-6
                && (y + 0.3420201).abs() < 1e-6
                && (z - 0.8516507).abs() < 1e-6
        );
        for bad in [[0.; 4], [f64::NAN, 0., 0., 0.], [1., 2., 3., 4.]] {
            assert!(axes(bad).is_none());
        }
    }
    #[test]
    fn diagram_only_orbits_the_open_row_and_restarts_on_a_new_target() {
        let mut v = View::default();
        v.update(1, Action::Toggle);
        v.update(1, Action::Orbit(-1));
        assert_eq!(v.turns, 11);
        v.update(1, Action::Orbit(1));
        assert_eq!(v.turns, 0);
        v.update(1, Action::Show(Mode::After));
        v.update(2, Action::Toggle);
        assert_eq!(v.mode, Mode::Overlay);
        assert_eq!(v.index, Some(2));
        v.update(1, Action::Show(Mode::Before));
        assert_eq!(v.mode, Mode::Overlay);
        v.update(2, Action::Toggle);
        assert_eq!(v, View::default());
    }
}
